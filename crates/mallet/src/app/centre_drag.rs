//! Dragging the centre of the 3D gizmo in its move and rotate modes.
//!
//! In the move mode the centre carries the selection over the surfaces under the mouse
//! and sets it down on them the way a paste is set down: its box rests on the surface and
//! keeps to the grid along it. The move is applied live through a [`LiveMove`], so Shift
//! drags a copy, Escape takes it back and letting go leaves one undo step.
//!
//! The mouse does not carry the selection by its middle but by its foot, the side that
//! rests on a surface. The ray that looks for a surface goes through the mouse moved by
//! the distance on screen between the press and the foot, so something that already
//! stands on a floor stays where it is when the drag starts, and does not jump to
//! whatever lies behind its middle.
//!
//! In the rotate mode the centre is the pivot the rings turn around, and dragging it puts
//! the pivot on whatever the mouse points at, the selection's own faces included.

use eframe::egui::{Pos2, Rect, Vec2};
use glam::DVec3;

use super::select_3d::{LiveMove, Site};
use super::{MalletApp, PointerState};
use crate::editor::{Editor, Seat};
use crate::gizmo::Part as GizmoPart;
use crate::translation_plane::{Constraint, TranslationPlane};

/// How a live move follows the mouse over surfaces.
#[derive(Clone, Copy, Debug)]
pub(super) struct SurfaceFollow {
    /// What the selection is set down by, as it stood when the drag started.
    seat: Seat,
    /// From the mouse to where on screen the ray that looks for a surface goes through.
    offset: Vec2,
}

impl SurfaceFollow {
    /// Moves the selection of a live move onto what lies under the mouse at `position`
    /// in the 3D view in `slot`. Over nothing it stays where it is.
    pub fn follow(self, live: &mut LiveMove, slot: usize, rect: Rect, position: Pos2, editor: &mut Editor) {
        let (origin, direction) = editor.camera.build_ray(rect, position + self.offset);
        match editor.surface_move(slot, origin, direction, &self.seat) {
            Some(wanted) => live.move_to(editor, wanted),
            None => editor.message = "Point at a surface to set the selection down on it".to_owned(),
        }
    }
}

impl MalletApp {
    /// Starts dragging the selection over surfaces from a press at `press` on the move
    /// gizmo's centre. Shift drags a copy.
    pub(super) fn begin_surface_move(
        &mut self,
        slot: usize,
        rect: Rect,
        press: Pos2,
        editor: &mut Editor,
        pointer: &PointerState,
    ) {
        let Some(seat) = editor.selection_seat() else {
            return;
        };
        let (origin, direction) = editor.camera.build_ray(rect, press);
        let normal = editor
            .resting_side(slot, &seat)
            .or_else(|| editor.surface_normal(slot, origin, direction))
            .unwrap_or(DVec3::Z);
        let offset = editor
            .camera
            .project(rect, seat.foot(normal))
            .map_or(Vec2::ZERO, |foot| foot - press);
        let plane = TranslationPlane::facing(seat.foot(normal), editor.camera.forward());
        let live = LiveMove::begin(
            editor,
            Site::Slot(slot),
            plane,
            Constraint::Free,
            pointer.modifiers.shift,
            Some(GizmoPart::Center),
        );
        self.live_move = live.map(|mut live| {
            live.surface = Some(SurfaceFollow { seat, offset });
            live
        });
        if self.live_move.is_some() {
            editor.message = "Drag over a surface to set the selection down on it".to_owned();
        }
    }

    /// Follows a drag of the rotate gizmo's centre in the 3D view in `slot`: the pivot
    /// goes onto what the mouse points at, and letting go leaves it there.
    pub(super) fn drag_pivot(&mut self, slot: usize, rect: Rect, editor: &mut Editor, pointer: &PointerState) {
        if let Some(position) = pointer.position {
            let (origin, direction) = editor.camera.build_ray(rect, position);
            match editor.pivot_on_surface(slot, origin, direction) {
                Some(pivot) => {
                    editor.set_pivot(Some(pivot));
                    editor.message = format!("Pivot at {}", mallet_vmf::format_vec3(editor.pivot()));
                }
                None => editor.message = "Point at a surface to put the pivot on it".to_owned(),
            }
        }
        if !pointer.primary_down {
            self.gizmo_drag = None;
            self.pivot_before = None;
        }
    }
}
