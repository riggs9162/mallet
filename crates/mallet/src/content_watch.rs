//! Notices when game files change while the editor runs, so edited materials, textures,
//! models, sound scripts and hotspot `.rect` files show without restarting, materials and
//! models added to or removed from a loose folder appear in the browsers, and a new addon
//! folder can be mounted.
//!
//! Files already read are polled for changes. The `materials`, `models` and `scripts`
//! folders of every mounted loose folder are also watched through the operating system's change
//! notifications, which cost no disk reads while nothing changes.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use mallet_content::GameFs;
use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// How often the files read so far are looked at.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// How many polls pass between looks for new addon folders. Listing `addons` is cheap, but
/// a new addon is rare and mounting it can wait a few seconds.
const ADDED_EVERY: u32 = 5;

/// The longest a burst of change notifications is held back waiting for it to end, so a
/// folder that keeps changing still shows its changes.
const SETTLE_AT_MOST: Duration = Duration::from_secs(5);

/// The folders of a loose mount whose changes are watched.
const WATCHED_FOLDERS: [&str; 3] = ["materials", "models", "scripts"];

/// Game files that changed, as one batch.
#[derive(Debug, Default)]
pub struct ContentChanges {
    /// The game paths of files saved, replaced, added or deleted, such as
    /// `materials/brick/brickwall001a.vtf`.
    pub files: HashSet<String>,
    /// Whether materials were added, removed or renamed, so the list of materials changed.
    pub materials_listed: bool,
    /// Whether models were added, removed or renamed, so the list of models changed.
    pub models_listed: bool,
}

impl ContentChanges {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && !self.materials_listed && !self.models_listed
    }

    fn merge(&mut self, other: ContentChanges) {
        self.files.extend(other.files);
        self.materials_listed |= other.materials_listed;
        self.models_listed |= other.models_listed;
    }
}

/// A background thread watching the loose files of one mounted game. It stops once the
/// game's files are let go of or this is dropped.
pub struct ContentWatch {
    changes: Receiver<ContentChanges>,
    added: Receiver<Vec<PathBuf>>,
}

impl ContentWatch {
    /// Starts watching the loose files `filesystem` reads, and the materials, models and
    /// scripts of its loose folders.
    pub fn start(filesystem: &Arc<GameFs>) -> Self {
        let (sender, changes) = mpsc::channel();
        let (added_sender, added) = mpsc::channel();
        let roots = filesystem.loose_roots();
        let filesystem: Weak<GameFs> = Arc::downgrade(filesystem);
        let _ = thread::Builder::new()
            .name("mallet content watch".to_owned())
            .spawn(move || {
                let mut folders = FolderWatch::start(roots);
                let mut polls = 0u32;
                let mut reported = false;
                loop {
                    thread::sleep(POLL_INTERVAL);
                    let Some(filesystem) = filesystem.upgrade() else {
                        return;
                    };
                    let mut changes = ContentChanges {
                        files: filesystem.changed_files().into_iter().collect(),
                        ..ContentChanges::default()
                    };
                    if let Some(settled) = folders.as_mut().and_then(FolderWatch::take_settled) {
                        if settled.created {
                            filesystem.forget_missing_directories();
                        }
                        changes.merge(settled.changes);
                    }
                    polls = polls.wrapping_add(1);
                    let new_folders = if reported || polls % ADDED_EVERY != 0 {
                        Vec::new()
                    } else {
                        filesystem.added_folders()
                    };
                    drop(filesystem);
                    if !changes.is_empty() && sender.send(changes).is_err() {
                        return;
                    }
                    if !new_folders.is_empty() {
                        reported = true;
                        if added_sender.send(new_folders).is_err() {
                            return;
                        }
                    }
                }
            });
        Self { changes, added }
    }

    /// What changed since this was last asked.
    pub fn take(&self) -> ContentChanges {
        let mut changes = ContentChanges::default();
        for batch in self.changes.try_iter() {
            changes.merge(batch);
        }
        changes
    }

    /// The folders that appeared in an `addons/*` style search path since the game was
    /// mounted, reported once per mount.
    pub fn take_added(&self) -> Vec<PathBuf> {
        self.added.try_iter().flatten().collect()
    }
}

/// Changes a [`FolderWatch`] gathered once they stopped coming.
struct Settled {
    changes: ContentChanges,
    /// Whether anything was made, so directories found missing before may be there now.
    created: bool,
}

/// Change notifications for the [`WATCHED_FOLDERS`] of every loose mount,
/// gathered until they stop coming, so copying a whole folder in counts as one change.
struct FolderWatch {
    watcher: RecommendedWatcher,
    events: Receiver<notify::Result<Event>>,
    roots: Vec<PathBuf>,
    /// The folders watched with everything below them.
    watched: HashSet<PathBuf>,
    pending: ContentChanges,
    created: bool,
    /// When the oldest pending change came in.
    since: Option<Instant>,
}

impl FolderWatch {
    /// Watches each root itself, to see one of the [`WATCHED_FOLDERS`] appear, and the
    /// ones it has with everything below them. `None` when the system offers no change
    /// notifications.
    fn start(roots: Vec<PathBuf>) -> Option<Self> {
        let (sender, events) = mpsc::channel();
        let watcher = notify::recommended_watcher(sender).ok()?;
        let mut watch = Self {
            watcher,
            events,
            roots: Vec::new(),
            watched: HashSet::new(),
            pending: ContentChanges::default(),
            created: false,
            since: None,
        };
        for root in roots {
            if watch.watcher.watch(&root, RecursiveMode::NonRecursive).is_err() {
                continue;
            }
            for folder in WATCHED_FOLDERS {
                watch.watch_folder(&root.join(folder));
            }
            watch.roots.push(root);
        }
        Some(watch)
    }

    /// Watches a folder with everything below it, once, when it exists.
    fn watch_folder(&mut self, folder: &Path) {
        if self.watched.contains(folder) || !folder.is_dir() {
            return;
        }
        if self.watcher.watch(folder, RecursiveMode::Recursive).is_ok() {
            self.watched.insert(folder.to_owned());
        }
    }

    /// Takes in the notifications that came since the last call, and hands over the
    /// gathered changes once a call finds none new, or once they have kept coming for
    /// [`SETTLE_AT_MOST`].
    fn take_settled(&mut self) -> Option<Settled> {
        let events: Vec<Event> = self.events.try_iter().filter_map(Result::ok).collect();
        let quiet = events.is_empty();
        for event in events {
            self.note(&event);
        }
        if self.pending.is_empty() {
            self.since = None;
            return None;
        }
        let since = *self.since.get_or_insert_with(Instant::now);
        if !quiet && since.elapsed() < SETTLE_AT_MOST {
            return None;
        }
        self.since = None;
        Some(Settled {
            changes: std::mem::take(&mut self.pending),
            created: std::mem::take(&mut self.created),
        })
    }

    /// Adds one notification to the pending changes.
    fn note(&mut self, event: &Event) {
        if event.need_rescan() {
            self.pending.materials_listed = true;
            self.pending.models_listed = true;
            self.created = true;
            return;
        }
        let listing = match event.kind {
            EventKind::Create(_) => {
                self.created = true;
                true
            }
            EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_)) => true,
            EventKind::Modify(ModifyKind::Metadata(_)) | EventKind::Access(_) => return,
            _ => false,
        };
        for path in &event.paths {
            let Some((root, relative)) = self.game_path(path) else {
                continue;
            };
            if let Some(folder) = WATCHED_FOLDERS.iter().find(|folder| **folder == relative) {
                if listing {
                    self.watch_folder(&root.join(folder));
                    self.mark_listed(folder);
                }
                continue;
            }
            let Some((folder, _)) = relative.split_once('/') else {
                continue;
            };
            if !WATCHED_FOLDERS.contains(&folder) {
                continue;
            }
            if listing && lists(&relative) {
                self.mark_listed(folder);
            }
            self.pending.files.insert(relative);
        }
    }

    fn mark_listed(&mut self, folder: &str) {
        match folder {
            "materials" => self.pending.materials_listed = true,
            "models" => self.pending.models_listed = true,
            _ => {}
        }
    }

    /// The mount a changed file lies in and its game path, lower case with forward
    /// slashes, such as `materials/brick/brickwall001a.vmt`. The deepest mount holding it
    /// wins, as an addon's folder lies inside the game's own.
    fn game_path(&self, path: &Path) -> Option<(PathBuf, String)> {
        let (root, relative) = self
            .roots
            .iter()
            .filter_map(|root| Some((root, path.strip_prefix(root).ok()?)))
            .min_by_key(|(_, relative)| relative.components().count())?;
        let text = relative.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        (!text.is_empty()).then(|| (root.clone(), text))
    }
}

/// Whether adding or removing a game file changes what the browsers list: a material, a
/// model, a model's collision, or a folder that may hold them.
fn lists(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    [".vmt", ".mdl", ".phy"].iter().any(|extension| name.ends_with(extension)) || !name.contains('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materials_models_and_folders_change_the_listing() {
        assert!(lists("materials/brick/new.vmt"));
        assert!(lists("models/props/crate.mdl"));
        assert!(lists("materials/newfolder"));
        assert!(!lists("materials/brick/new.vtf"));
        assert!(lists("models/props/crate.phy"));
        assert!(!lists("models/props/crate.vvd"));
    }
}
