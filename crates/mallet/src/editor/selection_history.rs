//! Undo and redo for the selection, kept beside the map's edit history. The selection
//! here is both the selected objects and the faces the texture tool has selected.
//!
//! Selecting is not an edit: it never marks the map as changed and never adds to the
//! edit history. The steps here remember what was selected before each change and how
//! many edits could be undone at that moment, which is what puts them in order with
//! the edits when Undo and Redo walk back and forth through both.

use std::collections::BTreeSet;

use super::Editor;
use crate::scene::Owner;

/// The most selection steps kept for one map; the oldest go first.
const MAX_STEPS: usize = 256;

/// What is selected: objects, and the faces the texture tool has selected.
#[derive(Clone, Default, PartialEq, Eq)]
struct Picked {
    objects: BTreeSet<Owner>,
    faces: BTreeSet<u32>,
}

/// A selection to go back to.
struct Step {
    /// How many edits could be undone when the selection changed.
    depth: usize,
    selection: Picked,
}

/// The selections one map's Undo and Redo step through.
#[derive(Default)]
pub struct SelectionHistory {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The selection when it was last looked at.
    seen: Picked,
    /// The edit history's change count when the selection was last looked at.
    seen_changes: u64,
}

impl SelectionHistory {
    /// The history of a map that was just read with this already selected, which is where
    /// its steps begin. `changes` is the count its edit history starts from.
    pub(super) fn starting_with(objects: &BTreeSet<Owner>, faces: &BTreeSet<u32>, changes: u64) -> Self {
        Self {
            seen: Picked {
                objects: objects.clone(),
                faces: faces.clone(),
            },
            seen_changes: changes,
            ..Self::default()
        }
    }
}

impl Editor {
    /// What is selected now, objects and faces.
    fn picked(&self) -> Picked {
        Picked {
            objects: self.selection.clone(),
            faces: self.face_selection.clone(),
        }
    }

    /// Notes a change of the selection since the last call as one step for Undo. The
    /// window calls this once a frame while no mouse button is held, so a whole box
    /// drag is one step. A selection that changed together with the map, as cloning,
    /// pasting and deleting change it, belongs to that edit and adds no step.
    pub fn observe_selection(&mut self) {
        let (changes, depth) = self.history_position();
        let picked = self.picked();
        let journal = &mut self.selection_history;
        if changes != journal.seen_changes {
            journal.seen_changes = changes;
            journal.seen = picked;
            journal.redo.clear();
        } else if picked != journal.seen {
            let before = std::mem::replace(&mut journal.seen, picked);
            journal.undo.push(Step {
                depth,
                selection: before,
            });
            if journal.undo.len() > MAX_STEPS {
                journal.undo.remove(0);
            }
            journal.redo.clear();
        }
    }

    /// Edit > Undo: goes back to the previous selection when the selection changed
    /// after the latest edit, and undoes that edit otherwise. Returns whether anything
    /// changed.
    pub fn undo(&mut self) -> Result<bool, String> {
        self.step_timeline(false)
    }

    /// Edit > Redo: the reverse of [`Editor::undo`].
    pub fn redo(&mut self) -> Result<bool, String> {
        self.step_timeline(true)
    }

    fn step_timeline(&mut self, redo: bool) -> Result<bool, String> {
        self.observe_selection();
        while let Some(step) = self.take_due_step(redo) {
            if self.restore_selection(step, redo) {
                self.message = if redo {
                    "Forward to the next selection".to_owned()
                } else {
                    "Back to the previous selection".to_owned()
                };
                return Ok(true);
            }
        }
        let result = self.step_history(redo);
        let (changes, _) = self.history_position();
        self.selection_history.seen_changes = changes;
        self.selection_history.seen = self.picked();
        result
    }

    /// The selection step that comes before the next edit step in the direction asked
    /// for, taken off its stack.
    fn take_due_step(&mut self, redo: bool) -> Option<Step> {
        let (_, depth) = self.history_position();
        let journal = &mut self.selection_history;
        if redo {
            journal.redo.pop_if(|step| step.depth <= depth)
        } else {
            journal.undo.pop_if(|step| step.depth >= depth)
        }
    }

    /// Selects what `step` holds and keeps the current selection for the opposite
    /// direction. Returns `false`, changing nothing, when that is what is selected
    /// already, as it is when the objects of the step are no longer in the map.
    fn restore_selection(&mut self, step: Step, redo: bool) -> bool {
        let selectable = self.scene.selectable();
        let sides: BTreeSet<u32> = self
            .scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .filter_map(|face| face.side)
            .collect();
        let wanted = Picked {
            objects: step
                .selection
                .objects
                .into_iter()
                .filter(|owner| selectable.contains(owner))
                .collect(),
            // Faces are only selected in the texture tool, which lets go of them on leaving.
            faces: if self.tool == super::Tool::Texture {
                step.selection.faces.intersection(&sides).copied().collect()
            } else {
                BTreeSet::new()
            },
        };
        let previous = self.picked();
        if wanted == previous {
            return false;
        }
        let (_, depth) = self.history_position();
        let objects_changed = wanted.objects != previous.objects;
        self.selection.clone_from(&wanted.objects);
        self.face_selection.clone_from(&wanted.faces);
        let journal = &mut self.selection_history;
        let other = if redo { &mut journal.undo } else { &mut journal.redo };
        other.push(Step {
            depth,
            selection: previous,
        });
        journal.seen = wanted;
        if objects_changed {
            self.show_selection(true);
        }
        self.refresh_face_marks();
        true
    }

    /// The open map's edit history: how many changes it has applied and how many edits
    /// can be undone.
    fn history_position(&self) -> (u64, usize) {
        self.document.as_ref().map_or((0, 0), |document| {
            (document.history.changes(), document.history.undo_steps())
        })
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;
    use crate::editor::SelectMode;

    fn editor_with_two_blocks() -> (Editor, Owner, Owner) {
        let mut editor = Editor::default();
        editor.new_map();
        let first = editor.create_block(DVec3::splat(-64.0), DVec3::splat(64.0)).unwrap();
        let second = editor.create_block(DVec3::splat(128.0), DVec3::splat(192.0)).unwrap();
        editor.clear_selection();
        editor.observe_selection();
        (editor, Owner::Solid(first), Owner::Solid(second))
    }

    fn selected(editor: &Editor) -> Vec<Owner> {
        editor.selection.iter().copied().collect()
    }

    fn pick(editor: &mut Editor, owner: Owner) {
        editor.select([owner], SelectMode::Replace);
        editor.observe_selection();
    }

    fn block_floor(editor: &Editor, owner: Owner) -> f64 {
        editor
            .scene
            .meshes
            .iter()
            .find(|mesh| mesh.owner == Some(owner))
            .map(|mesh| mesh.bounds.min.z)
            .unwrap()
    }

    #[test]
    fn undo_and_redo_walk_through_selections_and_edits_in_order() {
        let (mut editor, first, second) = editor_with_two_blocks();
        let floor = block_floor(&editor, first);

        pick(&mut editor, first);
        editor.move_selection(DVec3::new(0.0, 0.0, 64.0)).unwrap();
        editor.observe_selection();
        pick(&mut editor, second);
        let dirty_changes = editor.document.as_ref().unwrap().history.changes();

        assert!(editor.undo().unwrap());
        assert_eq!(selected(&editor), [first]);
        assert_eq!(block_floor(&editor, first), floor + 64.0, "the move is still there");
        assert_eq!(
            editor.document.as_ref().unwrap().history.changes(),
            dirty_changes,
            "going back to a selection is not an edit"
        );

        assert!(editor.undo().unwrap());
        assert_eq!(block_floor(&editor, first), floor, "the move is undone");
        assert_eq!(selected(&editor), [first]);

        assert!(editor.undo().unwrap());
        assert!(editor.selection.is_empty());

        assert!(editor.redo().unwrap());
        assert_eq!(selected(&editor), [first]);
        assert!(editor.redo().unwrap());
        assert_eq!(block_floor(&editor, first), floor + 64.0);
        assert!(editor.redo().unwrap());
        assert_eq!(selected(&editor), [second]);
        assert!(!editor.redo().unwrap());
    }

    #[test]
    fn undo_and_redo_step_through_face_selections() {
        let (mut editor, first, _) = editor_with_two_blocks();
        editor.set_tool(super::super::Tool::Texture);
        let Owner::Solid(solid) = first else { unreachable!() };
        let sides: Vec<u32> = editor.brush_faces(&[solid]).iter().map(|face| face.side.id).collect();
        editor.observe_selection();

        editor.select_faces([sides[0]], SelectMode::Replace);
        editor.observe_selection();
        editor.select_faces([sides[1]], SelectMode::Add);
        editor.observe_selection();
        let owners = editor.scene.owners().len();

        assert!(editor.undo().unwrap());
        assert_eq!(editor.face_selection, BTreeSet::from([sides[0]]));
        assert!(editor.undo().unwrap());
        assert!(editor.face_selection.is_empty());
        assert_eq!(editor.scene.owners().len(), owners, "no edit was undone");

        assert!(editor.redo().unwrap());
        assert!(editor.redo().unwrap());
        assert_eq!(editor.face_selection, BTreeSet::from([sides[0], sides[1]]));
    }

    #[test]
    fn a_clone_takes_one_undo() {
        let (mut editor, first, _) = editor_with_two_blocks();
        pick(&mut editor, first);
        let owners = editor.scene.owners().len();

        editor.clone_selection(DVec3::new(0.0, 0.0, 256.0)).unwrap();
        editor.observe_selection();
        assert_eq!(editor.scene.owners().len(), owners + 1);

        assert!(editor.undo().unwrap());
        assert_eq!(editor.scene.owners().len(), owners);
    }

    #[test]
    fn a_selection_of_deleted_objects_is_skipped() {
        let (mut editor, first, second) = editor_with_two_blocks();
        pick(&mut editor, first);
        pick(&mut editor, second);
        editor.select([first], SelectMode::Replace);
        editor.delete_selection().unwrap();
        editor.observe_selection();
        pick(&mut editor, second);

        assert!(editor.undo().unwrap());
        assert!(editor.selection.is_empty(), "back to nothing selected after the delete");
        assert!(editor.undo().unwrap());
        assert!(editor.scene.owners().contains(&first), "the delete is undone");
    }

    #[test]
    fn a_new_selection_drops_the_selections_to_redo() {
        let (mut editor, first, second) = editor_with_two_blocks();
        pick(&mut editor, first);
        assert!(editor.undo().unwrap());
        pick(&mut editor, second);
        assert!(!editor.redo().unwrap());
        assert_eq!(selected(&editor), [second]);
    }

    #[test]
    fn each_tab_keeps_its_own_selections() {
        let (mut editor, first, _) = editor_with_two_blocks();
        pick(&mut editor, first);
        editor.new_tab();
        editor.observe_selection();
        assert!(!editor.undo().unwrap(), "the new tab has nothing to undo");

        editor.switch_tab(0).unwrap();
        editor.observe_selection();
        assert_eq!(selected(&editor), [first]);
        assert!(editor.undo().unwrap());
        assert!(editor.selection.is_empty());
    }

    #[test]
    fn an_agent_selecting_in_its_own_view_adds_no_step() {
        let (mut editor, first, _) = editor_with_two_blocks();
        editor.with_agent_view(|agent| agent.select([first], SelectMode::Replace));
        editor.observe_selection();
        assert!(editor.selection.is_empty(), "the window's selection is its own");
        let owners = editor.scene.owners().len();
        assert!(editor.undo().unwrap());
        assert_eq!(editor.scene.owners().len(), owners - 1, "undo reaches the latest edit");
    }
}
