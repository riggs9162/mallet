//! The Entity tool's ghost in the 3D views: what a click would make, shown where it would
//! stand under the cursor, or under the crosshair in mouselook. It is worked out anew
//! only when something it depends on changes, so a still mouse costs nothing, and it
//! stays away after a click until the mouse or the camera moves, so the new entity is
//! not hidden behind a ghost of the next one.

use eframe::egui::{Pos2, Rect};

use super::MalletApp;
use crate::editor::{Editor, Tool};

/// Where the Entity tool points in a 3D view: the slot, the point of the viewport the
/// ray goes through, the viewport's rectangle and the camera's position, yaw, pitch and
/// field of view.
type Aim = (usize, Pos2, Rect, [u64; 6]);

/// What the ghost under the cursor was worked out for.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct GhostKey {
    aim: Aim,
    /// The scene's geometry generation and the model cache's, which change when the map
    /// does and when a model that was loading arrives.
    generations: [u64; 2],
    /// The step the ghost snaps to.
    step: u64,
    class: String,
    keys: Vec<(String, String)>,
}

/// Where the Entity tool points through `aim` in the viewport `rect` of `slot`.
fn aim_of(slot: usize, rect: Rect, aim: Pos2, editor: &Editor) -> Aim {
    let camera = &editor.camera;
    let position = camera.position;
    let view = [position.x, position.y, position.z, camera.yaw, camera.pitch, camera.fov];
    (slot, aim, rect, view.map(f64::to_bits))
}

impl MalletApp {
    /// Shows the Entity tool's ghost where the ray through `aim` lands in a 3D view, for
    /// this frame. Does nothing with another tool, without an aim, or while the ghost is
    /// held back after a click.
    pub(super) fn entity_ghost_3d(&mut self, slot: usize, rect: Rect, aim: Option<Pos2>, editor: &mut Editor) {
        let Some(aim) = aim.filter(|_| editor.tool == Tool::Entity) else {
            return;
        };
        let aim = aim_of(slot, rect, aim, editor);
        if self.ghost_hold == Some(aim) {
            return;
        }
        self.ghost_hold = None;
        self.ghost_shown = true;
        let key = GhostKey {
            aim,
            generations: [editor.scene.geometry_generation, editor.models.generation()],
            step: editor.snap_step().to_bits(),
            class: editor.entity_class.clone(),
            keys: editor.entity_tool_keys(),
        };
        if self.ghost_key.as_ref() == Some(&key) {
            return;
        }
        let (origin, direction) = editor.camera.build_ray(rect, aim.1);
        editor.overlay.entity_ghost = editor.entity_tool_ghost(slot, origin, direction);
        self.ghost_key = Some(key);
    }

    /// Holds the ghost back after a click through `aim` made an entity, until the mouse
    /// or the camera moves.
    pub(super) fn hold_entity_ghost(&mut self, slot: usize, rect: Rect, aim: Pos2, editor: &mut Editor) {
        self.ghost_hold = Some(aim_of(slot, rect, aim, editor));
        self.ghost_key = None;
        editor.overlay.entity_ghost = None;
    }

    /// Takes the ghost away when no 3D view showed it this frame. Returns whether there
    /// was one to take away.
    pub(super) fn clear_unshown_entity_ghost(&mut self, editor: &mut Editor) -> bool {
        if self.ghost_shown {
            return false;
        }
        self.ghost_key = None;
        editor.overlay.entity_ghost.take().is_some()
    }
}
