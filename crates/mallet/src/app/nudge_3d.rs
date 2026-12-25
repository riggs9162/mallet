//! Nudging the selection with the arrow keys in a 3D view, for those who switch it on in
//! Mallet Options.
//!
//! The arrows move the selection the way they point on screen, along the two world axes
//! most square to the view: across the floor when the camera looks down, up and sideways
//! when it looks level. One press is one grid step, Ctrl makes it one unit and Shift
//! moves a copy, as in the 2D views.
//!
//! By default the arrows turn the camera, and with the option on they still do while
//! nothing is selected. So an arrow is one or the other from the moment it goes down
//! until it is let go: a key that went down as a nudge keeps nudging as it repeats and is
//! kept from the camera, and a key that went down as a turn keeps turning and never
//! nudges, even when something gets selected meanwhile.

use std::collections::HashSet;

use eframe::egui::{self, Key, Modifiers};

use super::{arrow_directions, nudge_by, nudge_step, nudgeable, MalletApp, PointerState, ARROWS};
use crate::editor::Editor;

/// One arrow key event of a frame: the key, whether it went down, whether that is the
/// key repeating while held, and the modifiers held with it.
type ArrowEvent = (Key, bool, bool, Modifiers);

/// Works out which of a frame's arrow events nudge. `held` is the set of arrows that
/// went down as nudges and are still down, kept from frame to frame, and `active` says
/// whether an arrow that goes down now nudges. Returns the presses and repeats that
/// nudge, and the keys that were taken this frame, which the camera must be kept from.
///
/// An arrow goes down as a nudge only while `active`, and not with Alt, which is never
/// part of a nudge. Its repeats nudge as long as `active` holds. An arrow that went down
/// otherwise is the camera's until it is let go. Every fresh press decides anew, so a
/// key whose release was never seen here, because the mouse had left the view, cannot
/// carry an old answer over.
fn owned_presses(events: &[ArrowEvent], active: bool, held: &mut HashSet<Key>) -> (Vec<(Key, Modifiers)>, Vec<Key>) {
    let (mut presses, mut taken) = (Vec::new(), Vec::new());
    for &(key, pressed, repeat, modifiers) in events {
        if !pressed || !repeat {
            held.remove(&key);
        }
        if !pressed {
            continue;
        }
        if !repeat && active && !modifiers.alt {
            held.insert(key);
            taken.push(key);
        }
        if active && held.contains(&key) {
            presses.push((key, modifiers));
        }
    }
    (presses, taken)
}

impl MalletApp {
    /// Whether an arrow that goes down over a 3D view now nudges: the option is on, the
    /// arrows have something to move, and nothing else has the mouse or the view.
    fn nudges_in_3d(&self, editor: &Editor, pointer: &PointerState) -> bool {
        let picking = editor.active_face_pick().is_some()
            || editor.active_position_pick().is_some()
            || editor.propper.picking_origin
            || editor.paste_placing.is_some();
        editor.config.transform.arrow_nudge_3d
            && nudgeable(editor)
            && !editor.camera.mouse_look()
            && !picking
            && self.hover_is_quiet(pointer)
    }

    /// Reads this frame's arrow keys over a 3D view, before the camera does. Arrows that
    /// go down as nudges are kept from the camera, and each press or repeat of one moves
    /// the selection a step.
    pub(super) fn nudge_3d(&mut self, ui: &egui::Ui, editor: &mut Editor, pointer: &PointerState) {
        let events: Vec<ArrowEvent> = ui.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed,
                        repeat,
                        modifiers,
                        ..
                    } if ARROWS.iter().any(|(arrow, _)| arrow == key) => Some((*key, *pressed, *repeat, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        let down = ui.input(|input| input.keys_down.clone());
        self.nudge_keys.retain(|key| down.contains(key));
        if events.is_empty() {
            return;
        }
        let active = self.nudges_in_3d(editor, pointer);
        let (presses, taken) = owned_presses(&events, active, &mut self.nudge_keys);
        for &(key, pressed, repeat, _) in &events {
            if pressed && !repeat && !taken.contains(&key) {
                editor.camera.unblock_key(key);
            }
        }
        for key in taken {
            editor.camera.block_key(key);
        }
        let [right, up] = editor.camera.nudge_axes();
        for (direction, modifiers) in arrow_directions(&presses) {
            let offset = (right * direction.x + up * direction.y) * nudge_step(editor, modifiers);
            nudge_by(editor, None, offset, modifiers.shift);
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;
    use crate::editor::SelectMode;
    use crate::scene::Owner;

    const DOWN: (bool, bool) = (true, false);
    const REPEAT: (bool, bool) = (true, true);
    const UP: (bool, bool) = (false, false);

    fn event(key: Key, (pressed, repeat): (bool, bool), modifiers: Modifiers) -> ArrowEvent {
        (key, pressed, repeat, modifiers)
    }

    #[test]
    fn an_arrow_that_goes_down_as_a_nudge_keeps_nudging_and_is_kept_from_the_camera() {
        let mut held = HashSet::new();
        let (presses, taken) = owned_presses(&[event(Key::ArrowRight, DOWN, Modifiers::NONE)], true, &mut held);
        assert_eq!(presses, [(Key::ArrowRight, Modifiers::NONE)]);
        assert_eq!(taken, [Key::ArrowRight]);
        let (presses, taken) = owned_presses(&[event(Key::ArrowRight, REPEAT, Modifiers::NONE)], true, &mut held);
        assert_eq!(presses.len(), 1);
        assert!(taken.is_empty());
        let (presses, _) = owned_presses(&[event(Key::ArrowRight, UP, Modifiers::NONE)], true, &mut held);
        assert!(presses.is_empty());
        assert!(held.is_empty());
    }

    #[test]
    fn an_arrow_that_goes_down_as_a_turn_never_nudges() {
        let mut held = HashSet::new();
        let (presses, taken) = owned_presses(&[event(Key::ArrowLeft, DOWN, Modifiers::NONE)], false, &mut held);
        assert!(presses.is_empty() && taken.is_empty());
        let (presses, taken) = owned_presses(&[event(Key::ArrowLeft, REPEAT, Modifiers::NONE)], true, &mut held);
        assert!(presses.is_empty() && taken.is_empty());
        let (presses, taken) = owned_presses(&[event(Key::ArrowUp, DOWN, Modifiers::ALT)], true, &mut held);
        assert!(presses.is_empty() && taken.is_empty());
    }

    #[test]
    fn a_fresh_press_decides_anew_after_a_release_that_was_never_seen() {
        let mut held = HashSet::from([Key::ArrowRight]);
        let (presses, taken) = owned_presses(&[event(Key::ArrowRight, DOWN, Modifiers::NONE)], true, &mut held);
        assert_eq!(presses.len(), 1);
        assert_eq!(taken, [Key::ArrowRight], "the camera has to be told again");

        let mut held = HashSet::from([Key::ArrowLeft]);
        let (presses, taken) = owned_presses(&[event(Key::ArrowLeft, DOWN, Modifiers::NONE)], false, &mut held);
        assert!(presses.is_empty() && taken.is_empty());
        let (presses, _) = owned_presses(&[event(Key::ArrowLeft, REPEAT, Modifiers::NONE)], true, &mut held);
        assert!(
            presses.is_empty(),
            "a turn does not become a nudge when something gets selected"
        );
    }

    #[test]
    fn a_nudge_stops_repeating_while_something_else_has_the_view() {
        let mut held = HashSet::new();
        owned_presses(&[event(Key::ArrowUp, DOWN, Modifiers::SHIFT)], true, &mut held);
        let (presses, _) = owned_presses(&[event(Key::ArrowUp, REPEAT, Modifiers::SHIFT)], false, &mut held);
        assert!(presses.is_empty());
        assert!(held.contains(&Key::ArrowUp));
    }

    #[test]
    fn arrows_move_the_selection_the_way_they_point_in_the_view() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.grid = 16.0;
        let block = editor.create_block(DVec3::ZERO, DVec3::splat(64.0)).unwrap();
        editor.select([Owner::Solid(block)], SelectMode::Replace);
        editor.camera.set_yaw(0.0);
        editor.camera.set_pitch(-10.0);
        let [right, up] = editor.camera.nudge_axes();
        for (direction, modifiers) in
            arrow_directions(&[(Key::ArrowRight, Modifiers::NONE), (Key::ArrowUp, Modifiers::NONE)])
        {
            let offset = (right * direction.x + up * direction.y) * nudge_step(&editor, modifiers);
            nudge_by(&mut editor, None, offset, modifiers.shift);
        }
        assert_eq!(editor.scene.selection_bounds().min, DVec3::new(0.0, -16.0, 16.0));
        let one_unit = arrow_directions(&[(Key::ArrowLeft, Modifiers::CTRL)]);
        let (direction, modifiers) = one_unit[0];
        let offset = right * direction.x * nudge_step(&editor, modifiers);
        nudge_by(&mut editor, None, offset, false);
        assert_eq!(editor.scene.selection_bounds().min, DVec3::new(0.0, -15.0, 16.0));
    }
}
