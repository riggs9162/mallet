//! Open maps and their files: what happens when another program writes the file of a map
//! that is open in a tab, in front or not.
//!
//! A map without unsaved changes is replaced by the new version where it stands. A map
//! with unsaved changes is left alone and [`Editor::disk_question`] tells the window to
//! ask. Whatever the answer, [`Editor::save`] refuses to replace a version the map does
//! not have, and only [`Editor::save_over`] does it.

use std::path::{Path, PathBuf};

use mallet_vmf::edit::History;
use mallet_vmf::visgroup;

use super::selection_history::SelectionHistory;
use super::Editor;
use crate::disk::{FileState, FileVersion, Stamp, WatchedMap};
use crate::document::Document;
use crate::scene::Overlay;

/// What goes on once a map has been saved over a newer version of its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterSave {
    Nothing,
    /// Compile with this preset.
    Compile(String),
    /// Compile with the choices of the Run Map dialog.
    RunMap,
}

/// A save the window has to ask about first, as it would replace a version of the file
/// that the open map does not have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveOver {
    /// The tab of the map, by its lasting id.
    pub tab: u64,
    pub then: AfterSave,
}

/// A map whose file changed while the map has unsaved changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskQuestion {
    /// The tab of the map, by its lasting id.
    pub tab: u64,
    pub title: String,
    pub path: PathBuf,
}

/// Reads the map at `path` in place of `open`. A file without a world, as an empty one is
/// while another program has only begun to write it, is refused when the open map has one.
fn checked(open: &Document, read: Result<Document, String>) -> Result<Document, String> {
    read.and_then(|document| {
        if document.vmf.world().is_none() && open.vmf.world().is_some() {
            Err("it holds no map".to_owned())
        } else {
            Ok(document)
        }
    })
}

/// What stays of a tab's overlay when its map is read again: the block and the marker
/// that wait for Enter, which are places in the world rather than objects of the map.
fn kept_overlay(overlay: &mut Overlay) -> Overlay {
    Overlay {
        block: overlay.block,
        entity: overlay.entity,
        pivot: overlay.pivot,
        ..Overlay::default()
    }
}

impl Editor {
    /// The open maps that have a file, for the thread that watches the files.
    pub fn watched_maps(&self) -> Vec<WatchedMap> {
        let front = self.document.as_ref().map(Document::serial);
        let held = self.autosave.pointer_held || self.camera.mouse_look();
        self.documents()
            .filter_map(|document| {
                Some(WatchedMap {
                    document: document.serial(),
                    path: document.path.clone()?,
                    known: document.file.version.map(|version| version.stamp),
                    busy: held && front == Some(document.serial()),
                })
            })
            .collect()
    }

    fn document_of(&mut self, serial: u64) -> Option<&mut Document> {
        self.documents_mut().find(|document| document.serial() == serial)
    }

    /// The tab that holds the document with this serial number.
    fn tab_of_document(&self, serial: u64) -> Option<usize> {
        self.tabs.iter().enumerate().position(|(index, parked)| {
            let document = match parked {
                Some(map) if index != self.active_tab => map.document.as_ref(),
                _ => self.document.as_ref(),
            };
            document.is_some_and(|document| document.serial() == serial)
        })
    }

    pub(crate) fn tab_document(&self, id: u64) -> Option<&Document> {
        self.document_in(self.tab_ids.iter().position(|tab| *tab == id)?)
    }

    fn document_in(&self, index: usize) -> Option<&Document> {
        match self.tabs.get(index)? {
            Some(map) if index != self.active_tab => map.document.as_ref(),
            _ => self.document.as_ref(),
        }
    }

    /// Notes that a map's file is as Mallet left it again. Returns whether that takes back
    /// anything the window shows.
    pub fn file_as_known(&mut self, serial: u64) -> bool {
        let Some(document) = self.document_of(serial) else {
            return false;
        };
        let shown = document.file.newer.is_some();
        document.file.newer = None;
        document.file.kept = None;
        document.file.unreadable = None;
        shown
    }

    /// Notes that a map's file was deleted or moved away. The map stays open as it is, and
    /// saving writes the file again.
    pub fn file_gone(&mut self, serial: u64) -> bool {
        let Some(document) = self.document_of(serial) else {
            return false;
        };
        document.file.newer = None;
        document.file.unreadable = None;
        let title = document.file_name();
        self.message = format!("{title} is no longer on disk. The map stays open, and saving writes it again.");
        true
    }

    /// Takes the version `read` that another program wrote of an open map's file, which
    /// had the stamp `stamp` before and after it was read.
    ///
    /// A map without unsaved changes is replaced by it; for one with unsaved changes it is
    /// only noted, so the window asks. A version with the bytes the map was read from or
    /// saved as changes nothing, and one that is not a readable map is reported and left
    /// alone. Returns `false` when the user is in the middle of a drag in the map, so the
    /// version has to be handed over again later.
    pub fn take_disk_version(&mut self, serial: u64, stamp: Stamp, read: Result<Document, String>) -> bool {
        let Some(index) = self.tab_of_document(serial) else {
            return true;
        };
        let held = self.autosave.pointer_held || self.camera.mouse_look();
        if held && index == self.active_tab {
            return false;
        }
        let Some(open) = self.document_of(serial) else {
            return true;
        };
        let title = open.file_name();
        let read = match checked(open, read) {
            Ok(document) => document,
            Err(error) => {
                open.file.newer = None;
                open.file.unreadable = Some(stamp);
                self.message = format!(
                    "Another program changed {title}, but the new file cannot be read, so Mallet keeps the map \
                     you have open. Use Save As to keep yours in another file. ({error})"
                );
                return true;
            }
        };
        let same = match (open.file.version, read.file.version) {
            (Some(known), Some(now)) => now.same_bytes(&known),
            _ => false,
        };
        if same {
            open.file = read.file;
        } else if open.dirty {
            open.file.unreadable = None;
            open.file.newer = Some(stamp);
        } else {
            self.replace_map(index, read);
            self.message = format!("Reloaded {title}, which another program changed");
        }
        true
    }

    /// Puts a map read again from its file in the place of the one in a tab. The camera,
    /// the 2D views, the grid and what the VisGroups and QuickHide hide stay as they are,
    /// and so does the selection where its objects are still in the map. The undo history
    /// starts over, as its steps belong to the map before, but its count of changes goes on,
    /// so a leak line or portals loaded before count as out of date. A tab in the background
    /// builds its scene when it comes to the front.
    pub(super) fn replace_map(&mut self, index: usize, mut document: Document) {
        if let Some(open) = self.document_in(index) {
            if let Some(edit) = visgroup::keep_visibility(&open.vmf, &document.vmf) {
                let _ = edit.apply(&mut document.vmf);
            }
            document.history = History::after(open.history.changes());
        }
        let changes = document.history.changes();
        if index == self.active_tab {
            self.document = Some(document);
        } else if let Some(Some(map)) = self.tabs.get_mut(index) {
            map.document = Some(document);
        }
        self.refresh_replaced_tab(index, changes);
    }

    /// Reuse one editable tab per published path across all placements of a child.
    pub(crate) fn open_shared_instance(&mut self, file: &str) -> Result<(), String> {
        let doc = self.document.as_ref().ok_or("Open a map first")?;
        let bundle = doc.bundle.clone().ok_or("No shared instances")?;
        let link = doc.shared_child.as_ref();
        let parent = link.map_or(doc.serial(), |link| link.parent);
        if parent == 0 {
            return Err("The shared map no longer contains this instance.".into());
        }
        let name = bundle
            .child_name(link.map(|link| link.name.as_str()), file)
            .ok_or_else(|| format!("{file} is missing. Use Share linked VMFs on the parent first."))?;
        let existing = (0..self.tabs.len()).find(|&index| {
            self.document_in(index)
                .and_then(|d| d.shared_child.as_ref())
                .is_some_and(|link| link.parent == parent && link.name == name)
        });
        if let Some(index) = existing {
            return self.switch_tab(index);
        }
        let mut child = Document::untitled();
        child.vmf = bundle.child(&name)?;
        child.bundle = Some(bundle);
        child.shared_child = Some(crate::shared_instances::ChildLink {
            parent,
            name,
            synced: child.history.changes(),
        });
        self.new_tab();
        self.show_document(child);
        Ok(())
    }

    /// Find edits in both the active child and any parked tabs.
    pub(crate) fn edited_children(&self, parent: u64) -> impl Iterator<Item = &Document> {
        self.documents().filter(move |doc| {
            doc.shared_child
                .as_ref()
                .is_some_and(|link| link.parent == parent && link.synced != doc.history.changes())
        })
    }

    /// Keep a private copy of edits that could not safely enter the shared map.
    fn recovery_copy(doc: &Document) -> Document {
        let mut copy = Document::untitled();
        copy.vmf = doc.vmf.clone();
        copy.bundle = doc.bundle.clone();
        copy.shared_child = doc.shared_child.as_ref().map(|link| crate::shared_instances::ChildLink {
            parent: 0,
            name: link.name.clone(),
            synced: 0,
        });
        copy.recovery_name = Some(format!("Recovered-{}", doc.file_name()));
        copy.dirty = true;
        copy
    }

    /// Install the server state plus any independent local edits still awaiting upload.
    pub(crate) fn receive_shared(
        &mut self,
        serial: u64,
        map: &crate::shared_instances::SharedMap,
        base: Option<&mallet_vmf::Vmf>,
        sent: &[(u64, u64)],
    ) -> Result<bool, String> {
        let parent = self.document_of(serial).ok_or("Shared tab closed")?;
        let mut copies = Vec::new();
        let changed = match (&parent.bundle, &map.bundle) {
            (Some(old), Some(new)) => !std::sync::Arc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        let merged = base.map(|base| crate::shared_merge::merge(base, &parent.vmf, &map.vmf));
        if merged.as_ref().is_some_and(|m| m.recover) {
            copies.push(Self::recovery_copy(parent));
        }
        let target = merged.as_ref().map_or(&map.vmf, |m| &m.map);
        let retry = target != &map.vmf;
        let replace = sent.is_empty() && parent.vmf != *target;
        if replace {
            parent.vmf = merged.map_or_else(|| map.vmf.clone(), |m| m.map);
            parent.dirty = true;
            parent.history = History::after(parent.history.changes());
        }
        parent.bundle = map.bundle.clone();
        let mut refresh = vec![(serial, parent.history.changes(), replace)];
        if changed {
            for doc in self.documents_mut() {
                let id = doc.serial();
                let Some(link) = doc.shared_child.as_ref().filter(|link| link.parent == serial) else {
                    continue;
                };
                let Some(bundle) = map.bundle.as_ref().filter(|b| b.entry(&link.name).is_some()) else {
                    doc.recovery_name = Some(format!("Recovered-{}", doc.file_name()));
                    if let Some(link) = &mut doc.shared_child {
                        link.parent = 0;
                    }
                    doc.dirty = true;
                    continue;
                };
                let different = doc.bundle.as_ref().and_then(|b| b.entry(&link.name)) != bundle.entry(&link.name);
                let mut replaced = false;
                let mut synced = link.synced;
                if let Some((_, stamp)) = sent.iter().find(|(child, _)| *child == id) {
                    synced = *stamp;
                } else if different {
                    let child = bundle.child(&link.name)?;
                    let mut target = child;
                    let mut pending = false;
                    if synced != doc.history.changes() {
                        let old = doc.bundle.as_ref().ok_or("Missing instance baseline")?.child(&link.name)?;
                        let merged = crate::shared_merge::merge(&old, &doc.vmf, &target);
                        if merged.recover {
                            copies.push(Self::recovery_copy(doc));
                        }
                        pending = merged.map != target;
                        target = merged.map;
                    }
                    if target != doc.vmf {
                        doc.vmf = target;
                        doc.history = History::after(doc.history.changes());
                        doc.dirty = true;
                        replaced = true;
                    }
                    if !pending {
                        synced = doc.history.changes();
                    }
                }
                if let Some(link) = &mut doc.shared_child {
                    link.synced = synced;
                }
                doc.bundle = Some(bundle.clone());
                if replaced || doc.vmf.entities().any(mallet_vmf::instance::is_instance) {
                    refresh.push((id, doc.history.changes(), replaced));
                }
            }
        }
        for (id, changes, replaced) in refresh {
            let Some(index) = self.tab_of_document(id) else {
                continue;
            };
            if replaced {
                self.refresh_replaced_tab(index, changes);
            } else if index == self.active_tab {
                self.rebuild_scene();
            } else if let Some(Some(map)) = self.tabs.get_mut(index) {
                map.stale = true;
            }
        }
        for copy in copies {
            let active = self.active_tab;
            self.new_tab();
            self.show_document(copy);
            self.switch_tab(active)?;
            self.message = "Shared edits conflicted. Your local version is in a Recovered tab.".into();
        }
        Ok(retry)
    }

    fn refresh_replaced_tab(&mut self, index: usize, changes: u64) {
        if index == self.active_tab {
            self.overlay = kept_overlay(&mut self.overlay);
            self.reload_texture_lights();
            self.rebuild_scene();
            self.selection_history = SelectionHistory::starting_with(&self.selection, &self.face_selection, changes);
        } else if let Some(Some(map)) = self.tabs.get_mut(index) {
            map.overlay = kept_overlay(&mut map.overlay);
            map.selection_history = SelectionHistory::starting_with(&map.selection, &map.face_selection, changes);
            map.stale = true;
        }
    }

    /// Reads the open map's file again in place of what is open, as another program left
    /// it, and loses unsaved changes. What stays is said at [`Editor::replace_map`].
    /// Returns the file.
    pub fn reload(&mut self) -> Result<PathBuf, String> {
        self.reload_tab(self.active_tab)
    }

    /// Reads the file of the map in a tab again, as [`Editor::reload`] does for the tab in
    /// front. A file that cannot be read, or holds no map, leaves the open map alone.
    fn reload_tab(&mut self, index: usize) -> Result<PathBuf, String> {
        let open = self.document_in(index).ok_or("no map is open")?;
        let path = open
            .path
            .clone()
            .ok_or("the map has never been saved, so there is no file to read it from")?;
        let read = Document::load(&path).map_err(|error| error.to_string());
        match checked(open, read) {
            Ok(document) => {
                self.replace_map(index, document);
                self.message = format!("Read {} again", path.display());
                Ok(path)
            }
            Err(error) => {
                self.message = format!("Could not read {} again: {error}", path.display());
                Err(self.message.clone())
            }
        }
    }

    /// The first map, in the order of the tabs, whose file changed while it has unsaved
    /// changes and whose user has not answered yet.
    pub fn disk_question(&self) -> Option<DiskQuestion> {
        self.tab_ids.iter().enumerate().find_map(|(index, tab)| {
            let document = self.document_in(index)?;
            if !document.dirty || !document.file.asks() {
                return None;
            }
            Some(DiskQuestion {
                tab: *tab,
                title: document.file_name(),
                path: document.path.clone()?,
            })
        })
    }

    /// Answers the question about a map with its unsaved changes: they stay, and the user
    /// is asked again only when the file changes once more or a save would replace it.
    pub fn keep_changes(&mut self, tab: u64) {
        let Some(index) = self.tab_ids.iter().position(|id| *id == tab) else {
            return;
        };
        let serial = self.document_in(index).map(Document::serial);
        let Some(document) = serial.and_then(|serial| self.document_of(serial)) else {
            return;
        };
        document.file.kept = document.file.newer;
        self.message = format!(
            "Kept your changes to {}. Mallet asks before saving them over the version on disk.",
            document.file_name()
        );
    }

    /// Answers the question about a map with the version on disk: its unsaved changes are
    /// lost.
    pub fn load_disk_version(&mut self, tab: u64) -> Result<(), String> {
        let index = self
            .tab_ids
            .iter()
            .position(|id| *id == tab)
            .ok_or("the tab was closed")?;
        self.reload_tab(index).map(|_| ())
    }

    /// Answers the question about a map with both: its unsaved changes go to `copy`, and
    /// the tab then shows the version on disk. Nothing is lost when the copy cannot be
    /// written.
    pub fn save_changes_apart(&mut self, tab: u64, copy: &Path) -> Result<(), String> {
        let index = self
            .tab_ids
            .iter()
            .position(|id| *id == tab)
            .ok_or("the tab was closed")?;
        let document = self.document_in(index).ok_or("no map is open")?;
        if document.path.as_deref().is_some_and(|path| same_file(path, copy)) {
            self.message = format!("{} is the file that changed. Choose another name.", copy.display());
            return Err(self.message.clone());
        }
        if let Err(error) = document.export(copy) {
            self.message = format!("Could not save your changes to {}: {error}", copy.display());
            return Err(self.message.clone());
        }
        self.reload_tab(index)?;
        self.message = format!("Saved your changes to {} and loaded the version on disk", copy.display());
        Ok(())
    }

    /// Whether saving the open map to `path`, or to its own file, would replace a version
    /// another program wrote and the map does not have. The file itself is looked at, so
    /// this also knows of a change the watch has not come to yet.
    pub fn saves_over_newer(&mut self, path: Option<&Path>) -> bool {
        let Some(document) = &mut self.document else {
            return false;
        };
        let own = match (path, document.path.as_deref()) {
            (None, _) => true,
            (Some(path), Some(open)) => same_file(path, open),
            (Some(_), None) => false,
        };
        own && document.changed_on_disk()
    }

    /// Refuses to save over a version the open map does not have.
    pub(super) fn check_save(&mut self, path: Option<&Path>) -> Result<(), String> {
        if !self.saves_over_newer(path) {
            return Ok(());
        }
        let title = self.document.as_ref().map(Document::file_name).unwrap_or_default();
        self.message =
            format!("Did not save {title}: its file has changed on disk, and saving would replace that version");
        Err(self.message.clone())
    }

    /// Has the window ask before the open map is saved over a version it does not have,
    /// when it would be. Returns whether it asks.
    pub fn ask_before_saving_over(&mut self, then: AfterSave) -> bool {
        if !self.saves_over_newer(None) {
            return false;
        }
        self.save_over = Some(SaveOver {
            tab: self.active_tab_id(),
            then,
        });
        true
    }

    /// How the file of the map in each tab stands to it right now, in the order of the
    /// tabs; `None` for a map that has never been saved.
    pub fn file_states(&self) -> Vec<Option<FileState>> {
        (0..self.tabs.len())
            .map(|index| self.document_in(index).and_then(Document::file_state))
            .collect()
    }

    /// The version a map restored from an autosaved copy stands for: its own file as it is
    /// now, unless that was saved after the copy. Then saving warns first, but nothing is
    /// asked right away, as the user has just chosen the copy.
    pub(super) fn restored_file(document: &mut Document, copy: &Path) {
        let Some(path) = document.path.as_deref() else {
            document.file = Default::default();
            return;
        };
        let now = FileVersion::of_file(path);
        let copied = crate::disk::stamp(copy).map(|(time, _)| time);
        document.file = Default::default();
        match now {
            Some(now) if copied.is_some_and(|copied| now.stamp.0 > copied) => {
                document.file.newer = Some(now.stamp);
                document.file.kept = Some(now.stamp);
            }
            now => document.file.version = now,
        }
    }
}

/// Whether two paths name the same file, however they are written.
pub(super) fn same_file(first: &Path, second: &Path) -> bool {
    let full = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    first == second || full(first) == full(second)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use glam::DVec3;

    use super::*;
    use crate::editor::SelectMode;
    use crate::scene::Owner;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("mallet-changed-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn map(&self) -> PathBuf {
            self.0.join("map.vmf")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn add_block(editor: &mut Editor, x: f64) -> u32 {
        let low = DVec3::new(x, 0.0, 0.0);
        editor.create_block(low, low + DVec3::splat(64.0)).unwrap()
    }

    /// Writes a map with this many brushes as another program would.
    fn write_outside(path: &Path, blocks: u32) {
        let mut generator = Editor::default();
        generator.new_map();
        for block in 0..blocks {
            add_block(&mut generator, f64::from(block) * 128.0);
        }
        fs::write(path, generator.document.unwrap().vmf.to_text()).unwrap();
    }

    /// An editor with a map of one brush open from its file.
    fn opened(folder: &Folder) -> Editor {
        write_outside(&folder.map(), 1);
        let mut editor = Editor::default();
        editor.open(&folder.map()).unwrap();
        editor
    }

    /// Hands the file as it is now to the editor, as the watch does.
    fn hand_over(editor: &mut Editor, tab: usize) -> bool {
        let document = editor.document_in(tab).unwrap();
        let (serial, path) = (document.serial(), document.path.clone().unwrap());
        let read = Document::load(&path).map_err(|error| error.to_string());
        editor.take_disk_version(serial, crate::disk::stamp(&path).unwrap(), read)
    }

    #[test]
    fn a_map_without_changes_is_replaced_where_it_stands() {
        let folder = Folder::new("clean");
        let mut editor = opened(&folder);
        let brush = editor.scene.meshes[0].owner.unwrap();
        editor.camera.position = DVec3::new(1.0, 2.0, 3.0);
        editor.views[0].center = glam::DVec2::new(40.0, 50.0);
        editor.grid = 16.0;
        editor.select([brush, Owner::Entity(900)], SelectMode::Replace);

        write_outside(&folder.map(), 3);
        assert!(hand_over(&mut editor, 0));
        assert_eq!(editor.scene.solid_count, 3);
        assert_eq!(editor.camera.position, DVec3::new(1.0, 2.0, 3.0));
        assert_eq!(editor.views[0].center, glam::DVec2::new(40.0, 50.0));
        assert_eq!(editor.grid, 16.0);
        assert_eq!(editor.selection.iter().copied().collect::<Vec<_>>(), [brush]);
        assert!(!editor.document.as_ref().unwrap().dirty);
        assert!(editor.disk_question().is_none());
        editor.observe_selection();
        assert!(!editor.undo().unwrap(), "undo starts over with what is selected");
        editor.show_leak(vec![DVec3::ZERO, DVec3::splat(8.0)], None, false);
        assert!(!editor.leak_stale());
        write_outside(&folder.map(), 2);
        hand_over(&mut editor, 0);
        assert!(editor.leak_stale(), "a leak line from before the reload is out of date");
        assert_eq!(editor.selection.len(), 1);
    }

    #[test]
    fn hidden_visgroups_stay_hidden_without_marking_the_map_changed() {
        let folder = Folder::new("groups");
        let mut editor = Editor::default();
        editor.new_map();
        let brush = add_block(&mut editor, 0.0);
        editor.select([Owner::Solid(brush)], SelectMode::Replace);
        let group = editor.create_visgroup("roofs", None).unwrap();
        let options = super::super::MoveOptions {
            leave_others: true,
            hide: false,
        };
        editor.selection_to_visgroup(group, options).unwrap();
        let shown = editor.document.as_ref().unwrap().vmf.to_text();
        editor.set_visgroup_shown(group, false).unwrap();
        editor.save(Some(folder.map())).unwrap();
        assert_eq!(editor.scene.solid_count, 0);

        fs::write(folder.map(), shown).unwrap();
        hand_over(&mut editor, 0);
        assert_eq!(editor.visgroups.user[0].state, super::super::GroupState::Hidden);
        assert_eq!(editor.scene.solid_count, 0);
        assert!(!editor.document.as_ref().unwrap().dirty);
    }

    #[test]
    fn a_tab_in_the_background_shows_the_new_version_when_it_comes_to_the_front() {
        let folder = Folder::new("background");
        let mut editor = opened(&folder);
        editor.new_tab();
        add_block(&mut editor, 0.0);
        write_outside(&folder.map(), 4);
        hand_over(&mut editor, 0);
        assert_eq!(editor.active_tab(), 1, "the tab in front stays in front");
        assert_eq!(editor.scene.solid_count, 1);
        assert_eq!(editor.message, "Reloaded map.vmf, which another program changed");
        editor.switch_tab(0).unwrap();
        assert_eq!(editor.scene.solid_count, 4);
    }

    #[test]
    fn unsaved_changes_are_kept_until_the_user_answers() {
        let folder = Folder::new("dirty");
        let mut editor = opened(&folder);
        add_block(&mut editor, 512.0);
        write_outside(&folder.map(), 4);
        hand_over(&mut editor, 0);
        assert_eq!(editor.scene.solid_count, 2, "nothing is replaced");
        let question = editor.disk_question().unwrap();
        assert_eq!((question.title.as_str(), &question.path), ("map.vmf", &folder.map()));
        assert!(editor.tabs()[0].newer_on_disk);

        editor.keep_changes(question.tab);
        assert!(editor.disk_question().is_none());
        assert!(editor.tabs()[0].newer_on_disk, "the tab still says so");
        assert!(editor.save(None).is_err(), "a save does not replace the newer file unasked");
        assert!(editor.document.as_ref().unwrap().dirty);
        assert!(editor.ask_before_saving_over(AfterSave::Nothing));

        write_outside(&folder.map(), 5);
        hand_over(&mut editor, 0);
        let question = editor.disk_question().expect("a further change asks again");
        editor.load_disk_version(question.tab).unwrap();
        assert_eq!(editor.scene.solid_count, 5);
        assert!(editor.disk_question().is_none());
        assert!(!editor.ask_before_saving_over(AfterSave::Nothing));

        add_block(&mut editor, 1024.0);
        write_outside(&folder.map(), 1);
        editor.save_over(None).unwrap();
        assert_eq!(Document::load(&folder.map()).unwrap().vmf.world().unwrap().solids().count(), 6);
        assert_eq!(editor.file_states(), [Some(FileState::Same)]);
    }

    #[test]
    fn changes_can_go_to_another_file_before_the_newer_one_is_loaded() {
        let folder = Folder::new("apart");
        let mut editor = opened(&folder);
        add_block(&mut editor, 512.0);
        write_outside(&folder.map(), 4);
        hand_over(&mut editor, 0);
        let tab = editor.disk_question().unwrap().tab;
        assert!(editor.save_changes_apart(tab, &folder.map()).is_err(), "not over the newer file");
        assert_eq!(editor.scene.solid_count, 2);
        let copy = folder.0.join("mine.vmf");
        editor.save_changes_apart(tab, &copy).unwrap();
        assert_eq!(editor.scene.solid_count, 4);
        assert_eq!(editor.document.as_ref().unwrap().path.as_ref(), Some(&folder.map()));
        assert_eq!(Document::load(&copy).unwrap().vmf.world().unwrap().solids().count(), 2);
    }

    #[test]
    fn a_drag_in_the_map_is_not_disturbed() {
        let folder = Folder::new("drag");
        let mut editor = opened(&folder);
        write_outside(&folder.map(), 2);
        editor.autosave.pointer_held = true;
        assert!(editor.watched_maps()[0].busy);
        assert!(!hand_over(&mut editor, 0), "it has to be handed over again");
        assert_eq!(editor.scene.solid_count, 1);
        editor.autosave.pointer_held = false;
        assert!(hand_over(&mut editor, 0));
        assert_eq!(editor.scene.solid_count, 2);
    }

    #[test]
    fn an_agents_tab_and_selection_live_through_a_reload() {
        let folder = Folder::new("agent");
        let mut editor = opened(&folder);
        let brush = editor.scene.meshes[0].owner.unwrap();
        editor.new_tab();
        editor.agent_switch_tab(0).unwrap();
        editor.with_agent_view(|editor| editor.select([brush], SelectMode::Replace));
        write_outside(&folder.map(), 3);
        hand_over(&mut editor, 0);
        let (solids, selected) = editor.with_agent_view(|editor| (editor.scene.solid_count, editor.selection.clone()));
        assert_eq!(solids, 3);
        assert!(selected.contains(&brush));
        assert_eq!(editor.active_tab(), 1);
    }
}
