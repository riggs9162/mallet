//! Telling whether another program wrote a map's file since Mallet read or saved it.
//!
//! Every open map remembers the version of its file it stands for, a [`FileVersion`] that
//! is taken again with each save, so nothing Mallet writes itself ever looks like a change
//! from outside. The thread started with [`start`] looks at the files of the open maps,
//! waits until a changed one is complete, reads it without holding the editor up and hands
//! it to [`Editor::take_disk_version`], which decides what becomes of it. As the thread
//! does not depend on the window drawing, this goes on while the window is minimized.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hasher};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::document::Document;
use crate::editor::{self, Editor};

/// How often the files of the open maps are looked at.
const CHECK_EVERY: Duration = Duration::from_millis(500);
/// How long a changed file has to stay the same before it is read, so a file that is
/// still being written and several quick writes in a row end in one reading.
const SETTLE: Duration = Duration::from_secs(1);

/// When a file was last written and how long it is, to tell when it changes.
pub type Stamp = (SystemTime, u64);

/// The stamp of the file at `path`, or `None` when there is no such file.
pub fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// One version of a file: its stamp and a hash of its bytes. The hash tells a file that
/// was written again with the same bytes from one that really changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileVersion {
    pub stamp: Stamp,
    hash: u64,
}

impl FileVersion {
    /// The version of a file with this stamp and these bytes.
    pub fn new(stamp: Stamp, bytes: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        hasher.write(bytes);
        Self {
            stamp,
            hash: hasher.finish(),
        }
    }

    /// The version the file at `path` has now, or `None` when it cannot be read.
    pub fn of_file(path: &Path) -> Option<Self> {
        let stamp = stamp(path)?;
        Some(Self::new(stamp, &fs::read(path).ok()?))
    }

    /// Whether both versions hold the same bytes, whenever they were written.
    pub fn same_bytes(&self, other: &Self) -> bool {
        self.stamp.1 == other.stamp.1 && self.hash == other.hash
    }
}

/// How the file of an open map stands to the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileState {
    /// The file is as Mallet read or saved it.
    Same,
    /// Another program wrote a version the open map does not have.
    Newer,
    /// Another program wrote something that cannot be read as a map.
    Unreadable,
    /// The file was deleted or moved away.
    Missing,
}

impl FileState {
    /// The name MCP tools use for this state.
    pub fn key(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Newer => "newer",
            Self::Unreadable => "unreadable",
            Self::Missing => "missing",
        }
    }
}

/// What an open map knows about its file on disk.
#[derive(Clone, Debug, Default)]
pub struct FileNotes {
    /// The version the map was read from or last saved as. `None` for a map whose file it
    /// was not made from.
    pub version: Option<FileVersion>,
    /// A complete version another program wrote while the map had unsaved changes.
    pub newer: Option<Stamp>,
    /// The version the user chose to keep their changes over, so they are not asked about
    /// it again.
    pub kept: Option<Stamp>,
    /// A version that cannot be read as a map.
    pub unreadable: Option<Stamp>,
}

impl FileNotes {
    /// The notes of a map that is as this version of its file.
    pub fn of(version: FileVersion) -> Self {
        Self {
            version: Some(version),
            ..Self::default()
        }
    }

    /// How a file with the stamp `now` stands to the map.
    pub fn state(&self, now: Option<Stamp>) -> FileState {
        match now {
            None => FileState::Missing,
            Some(now) if self.version.is_some_and(|version| version.stamp == now) => FileState::Same,
            Some(now) if self.unreadable == Some(now) => FileState::Unreadable,
            Some(_) => FileState::Newer,
        }
    }

    /// Whether the user still has to be asked what becomes of their changes.
    pub fn asks(&self) -> bool {
        self.newer.is_some() && self.newer != self.kept
    }
}

/// An open map whose file is watched.
pub struct WatchedMap {
    /// The document, as [`Document::serial`] numbers it.
    pub document: u64,
    pub path: PathBuf,
    /// The stamp of the version the map stands for.
    pub known: Option<Stamp>,
    /// Whether the user is in the middle of a drag or mouselook in this map, which
    /// reading it again would disturb.
    pub busy: bool,
}

/// What to do about one map's file after a look at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    /// Nothing changed, or what changed has been dealt with.
    Rest,
    /// The file changed and has to stay the same for a while first.
    Wait,
    /// The file is no longer there.
    Gone,
    /// The file is as Mallet left it again, after it had changed or was gone.
    Back,
    /// The file changed and has settled, so it can be read.
    Read,
}

/// What was last seen of one map's file.
struct Seen {
    stamp: Option<Stamp>,
    since: Instant,
    /// Whether this version has been dealt with.
    done: bool,
}

impl Seen {
    fn new(stamp: Option<Stamp>, now: Instant) -> Self {
        Self {
            stamp,
            since: now,
            done: false,
        }
    }

    /// Takes in the stamp `current` the file has at `now` and says what to do, given the
    /// stamp the map stands for. Every answer but [`Look::Wait`] and [`Look::Rest`] comes
    /// again with each look until [`Seen::done`] is set.
    fn look(&mut self, known: Option<Stamp>, current: Option<Stamp>, now: Instant) -> Look {
        if current != self.stamp {
            *self = Self::new(current, now);
        }
        if self.done {
            return Look::Rest;
        }
        if current == known {
            return Look::Back;
        }
        if now.duration_since(self.since) < SETTLE {
            return Look::Wait;
        }
        if current.is_some() {
            Look::Read
        } else {
            Look::Gone
        }
    }
}

/// Whether another program still has the file at `path` open for writing. Windows says so
/// when the file is opened without letting others write; it is closed again at once.
#[cfg(windows)]
fn being_written(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARE_READ_AND_DELETE: u32 = 0x1 | 0x4;
    const SHARING_VIOLATION: i32 = 32;
    fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_AND_DELETE)
        .open(path)
        .is_err_and(|error| error.raw_os_error() == Some(SHARING_VIOLATION))
}

#[cfg(not(windows))]
fn being_written(_path: &Path) -> bool {
    false
}

/// Looks at the files of the open maps and hands the editor every complete new version.
#[derive(Default)]
struct Watch {
    seen: HashMap<u64, Seen>,
}

impl Watch {
    /// One round over the open maps. The files are looked at and read while the editor is
    /// not locked. Returns whether anything changed that the window has to show.
    fn round(&mut self, editor: &Mutex<Editor>, now: Instant) -> bool {
        let maps = editor::lock(editor).watched_maps();
        let open: HashSet<u64> = maps.iter().map(|map| map.document).collect();
        self.seen.retain(|document, _| open.contains(document));
        let mut changed = false;
        for map in maps {
            let current = stamp(&map.path);
            let seen = self.seen.entry(map.document).or_insert_with(|| Seen::new(current, now));
            match seen.look(map.known, current, now) {
                Look::Rest | Look::Wait => {}
                Look::Back => {
                    seen.done = true;
                    changed |= editor::lock(editor).file_as_known(map.document);
                }
                Look::Gone => {
                    seen.done = true;
                    changed |= editor::lock(editor).file_gone(map.document);
                }
                Look::Read if map.busy || being_written(&map.path) => {}
                Look::Read => {
                    let read = Document::load(&map.path).map_err(|error| error.to_string());
                    if stamp(&map.path) != current {
                        continue;
                    }
                    let Some(current) = current else { continue };
                    seen.done = editor::lock(editor).take_disk_version(map.document, current, read);
                    changed |= seen.done;
                }
            }
        }
        changed
    }
}

/// Starts the thread that watches the files of the open maps. `wake` is called after a
/// change the window has to show.
pub fn start(editor: Arc<Mutex<Editor>>, wake: impl Fn() + Send + 'static) {
    let spawned = thread::Builder::new().name("map file watch".to_owned()).spawn(move || {
        let mut watch = Watch::default();
        loop {
            thread::sleep(CHECK_EVERY);
            let changed = panic::catch_unwind(AssertUnwindSafe(|| watch.round(&editor, Instant::now())));
            if changed.unwrap_or(true) {
                wake();
            }
        }
    });
    if let Err(error) = spawned {
        crate::debug::log::error("files", format!("The files of open maps could not be watched: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;

    fn at(seconds: u64, length: u64) -> Option<Stamp> {
        Some((SystemTime::UNIX_EPOCH + Duration::from_secs(seconds), length))
    }

    #[test]
    fn a_changed_file_is_read_once_it_has_settled() {
        let start = Instant::now();
        let after = |milliseconds| start + Duration::from_millis(milliseconds);
        let known = at(1, 100);
        let mut seen = Seen::new(known, start);
        assert_eq!(seen.look(known, known, after(0)), Look::Back);
        seen.done = true;
        assert_eq!(seen.look(known, known, after(500)), Look::Rest);
        assert_eq!(seen.look(known, at(2, 0), after(1000)), Look::Wait, "just emptied to be written");
        assert_eq!(seen.look(known, at(2, 40), after(1500)), Look::Wait);
        assert_eq!(seen.look(known, at(3, 80), after(2000)), Look::Wait, "every write starts the wait again");
        assert_eq!(seen.look(known, at(3, 80), after(2500)), Look::Wait);
        assert_eq!(seen.look(known, at(3, 80), after(3000)), Look::Read);
        assert_eq!(seen.look(known, at(3, 80), after(3500)), Look::Read, "again until it is dealt with");
        seen.done = true;
        assert_eq!(seen.look(known, at(3, 80), after(4000)), Look::Rest);
        assert_eq!(seen.look(known, at(4, 80), after(4500)), Look::Wait, "a further change counts anew");
        assert_eq!(seen.look(known, known, after(5000)), Look::Back, "the old file was put back");
    }

    #[test]
    fn a_missing_file_is_noted_once_and_may_come_back() {
        let start = Instant::now();
        let known = at(1, 100);
        let mut seen = Seen::new(known, start);
        seen.done = true;
        assert_eq!(seen.look(known, None, start), Look::Wait, "a file is gone for a moment when it is replaced");
        assert_eq!(seen.look(known, None, start + SETTLE), Look::Gone);
        seen.done = true;
        assert_eq!(seen.look(known, None, start + SETTLE * 2), Look::Rest);
        assert_eq!(seen.look(known, known, start + SETTLE * 3), Look::Back);
    }

    #[test]
    fn the_notes_say_how_a_file_stands_to_its_map() {
        let (known, newer) = (at(1, 3).unwrap(), at(2, 3).unwrap());
        let mut notes = FileNotes::of(FileVersion::new(known, b"map"));
        assert_eq!(notes.state(Some(known)), FileState::Same);
        assert_eq!(notes.state(Some(newer)), FileState::Newer);
        assert_eq!(notes.state(None), FileState::Missing);
        assert!(!notes.asks());
        notes.newer = Some(newer);
        assert!(notes.asks());
        notes.kept = Some(newer);
        assert!(!notes.asks(), "an answered question does not come back");
        notes.newer = at(3, 3);
        assert!(notes.asks(), "until the file changes again");
        notes.unreadable = Some(newer);
        assert_eq!(notes.state(Some(newer)), FileState::Unreadable);
        let version = FileVersion::new(known, b"map");
        assert!(version.same_bytes(&FileVersion::new(newer, b"map")));
        assert!(!version.same_bytes(&FileVersion::new(newer, b"pam")));
    }

    /// An editor behind a lock, a watch over it and a clock that the test moves on.
    struct Bench {
        editor: Mutex<Editor>,
        watch: Watch,
        now: Instant,
        folder: PathBuf,
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("mallet-disk-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self {
                editor: Mutex::new(Editor::default()),
                watch: Watch::default(),
                now: Instant::now(),
                folder,
            }
        }

        /// Looks at the files, and again once a change would have settled.
        fn settle(&mut self) -> bool {
            let first = self.watch.round(&self.editor, self.now);
            self.now += SETTLE;
            let second = self.watch.round(&self.editor, self.now);
            self.now += SETTLE;
            first | second
        }

        fn solids(&self) -> usize {
            editor::lock(&self.editor).scene.solid_count
        }

        fn message(&self) -> String {
            editor::lock(&self.editor).message.clone()
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.folder);
        }
    }

    /// The text of a map with this many brushes.
    fn map_of(blocks: u32) -> String {
        let mut editor = Editor::default();
        editor.new_map();
        for block in 0..blocks {
            let low = DVec3::new(f64::from(block) * 128.0, 0.0, 0.0);
            editor.create_block(low, low + DVec3::splat(64.0)).unwrap();
        }
        editor.document.unwrap().vmf.to_text()
    }

    #[test]
    fn a_half_written_or_deleted_file_leaves_the_open_map_alone() {
        let mut bench = Bench::new("half");
        let file = bench.folder.join("map.vmf");
        fs::write(&file, map_of(1)).unwrap();
        bench.editor.get_mut().unwrap().open(&file).unwrap();
        assert!(!bench.settle(), "a file nobody touched changes nothing");

        let whole = map_of(3);
        fs::write(&file, "").unwrap();
        assert!(bench.settle());
        assert_eq!(bench.solids(), 1);
        assert!(bench.message().contains("cannot be read"), "{}", bench.message());
        fs::write(&file, &whole[..whole.len() / 2]).unwrap();
        bench.settle();
        assert_eq!(bench.solids(), 1, "half a map does not replace a whole one");
        assert!(!bench.settle(), "it is not read or reported again while it stays the same");

        fs::remove_file(&file).unwrap();
        bench.settle();
        assert_eq!(bench.solids(), 1);
        assert!(bench.message().contains("no longer on disk"));
        assert_eq!(editor::lock(&bench.editor).tabs().len(), 1);

        fs::write(&file, &whole).unwrap();
        assert!(bench.settle());
        assert_eq!(bench.solids(), 3);
        assert!(bench.message().starts_with("Reloaded map.vmf"));
    }

    #[test]
    fn mallets_own_saves_are_not_changes_from_outside() {
        let mut bench = Bench::new("own");
        let file = bench.folder.join("map.vmf");
        {
            let mut editor = editor::lock(&bench.editor);
            editor.new_map();
            editor.create_block(DVec3::ZERO, DVec3::splat(64.0)).unwrap();
            editor.save(Some(file.clone())).unwrap();
        }
        assert!(!bench.settle());
        {
            let mut editor = editor::lock(&bench.editor);
            editor.create_block(DVec3::splat(128.0), DVec3::splat(192.0)).unwrap();
            editor.save(None).unwrap();
            editor.export_copy(&file).unwrap();
        }
        assert!(!bench.settle());
        assert!(editor::lock(&bench.editor).document.as_ref().unwrap().history.can_undo(), "nothing was read again");
        let bytes = fs::read(&file).unwrap();
        thread::sleep(Duration::from_millis(20));
        fs::write(&file, bytes).unwrap();
        bench.settle();
        let mut editor = editor::lock(&bench.editor);
        assert!(editor.document.as_ref().unwrap().history.can_undo(), "the same bytes are no change");
        assert_eq!(editor.file_states(), [Some(FileState::Same)]);
        assert!(!editor.saves_over_newer(None));
    }

    #[cfg(windows)]
    #[test]
    fn a_file_still_open_for_writing_is_waited_for() {
        use std::io::Write as _;

        let mut bench = Bench::new("open");
        let file = bench.folder.join("map.vmf");
        fs::write(&file, map_of(1)).unwrap();
        bench.editor.get_mut().unwrap().open(&file).unwrap();
        bench.settle();
        let mut writer = fs::File::create(&file).unwrap();
        writer.write_all(map_of(2).as_bytes()).unwrap();
        writer.flush().unwrap();
        bench.settle();
        assert_eq!(bench.solids(), 1, "the program that writes it has not let go of it");
        drop(writer);
        bench.settle();
        assert_eq!(bench.solids(), 2);
    }

    #[test]
    fn both_a_tab_and_the_maps_that_place_it_show_the_new_version() {
        let mut bench = Bench::new("instance");
        let tile = bench.folder.join("tile.vmf");
        fs::write(&tile, map_of(1)).unwrap();
        let shown = |editor: &Editor| editor.scene.meshes.iter().filter(|mesh| mesh.instanced).count();
        {
            let mut editor = editor::lock(&bench.editor);
            editor.open(&tile).unwrap();
            editor.new_tab();
            let file = ("file".to_owned(), "tile.vmf".to_owned());
            editor.create_entity("func_instance", DVec3::ZERO, &[file]).unwrap();
            editor.save(Some(bench.folder.join("city.vmf"))).unwrap();
            assert_eq!(shown(&editor), 1);
        }
        bench.settle();
        fs::write(&tile, map_of(4)).unwrap();
        bench.settle();
        let mut editor = editor::lock(&bench.editor);
        assert_eq!(editor.message, "Reloaded tile.vmf, which another program changed");
        thread::sleep(Duration::from_millis(1100));
        editor.take_instance_changes();
        assert_eq!(shown(&editor), 4, "the map in front places the new version");
        editor.switch_tab(0).unwrap();
        assert_eq!(editor.scene.solid_count, 4, "and its own tab shows it");
    }
}
