//! The Overlay tool in the 3D view: the picture shown faded under the cursor before it is
//! placed, and the handles on the corners of the selected overlay, dragged across the
//! overlay's plane.

use eframe::egui::{self, Color32, PointerButton, Pos2, Rect, Response};
use glam::DVec3;
use mallet_vmf::overlay::Overlay;

use super::{MalletApp, PointerState};
use crate::canvas::{Canvas, PainterCanvas};
use crate::decals::{CornerDrag, OverlayAim};
use crate::editor::{Editor, Tool};
use crate::scene::next_generation;
use crate::view3d::Camera3D;

/// How close, in pixels, a press has to be to a corner handle to grab it.
const REACH_PIXELS: f32 = 7.0;
/// Half the side length, in pixels, of a corner handle.
const HANDLE_HALF_SIZE: f32 = 3.5;
const HANDLE_COLOR: Color32 = Color32::from_rgb(240, 240, 240);
const HOT_COLOR: Color32 = Color32::from_rgb(255, 200, 60);

/// A corner of an overlay being dragged in a 3D view.
#[derive(Clone, Copy, Debug)]
pub(super) struct CornerPointer {
    slot: usize,
    entity: u32,
    corner: usize,
    /// The undo group of the drag's steps.
    group: u64,
    /// Whether only this corner moves, because Shift was held when the drag began.
    free: bool,
}

/// The corner handle under a screen position, if any: the nearest within reach.
fn corner_at(camera: &Camera3D, rect: Rect, placed: &Overlay, at: Pos2) -> Option<usize> {
    placed
        .world_corners()
        .iter()
        .enumerate()
        .filter_map(|(index, corner)| Some((index, camera.project(rect, *corner)?.distance(at))))
        .filter(|(_, distance)| *distance <= REACH_PIXELS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// Where a mouse ray meets an overlay's plane.
fn on_plane(placed: &Overlay, origin: DVec3, direction: DVec3) -> Option<DVec3> {
    let facing = direction.dot(placed.normal);
    if facing.abs() < 1e-6 {
        return None;
    }
    let distance = (placed.origin - origin).dot(placed.normal) / facing;
    (distance > 0.0).then(|| origin + direction * distance)
}

impl MalletApp {
    /// Runs the Overlay tool in a 3D view: the corner handles of the selected overlay
    /// and the picture shown under the cursor. Returns whether the mouse is on a handle
    /// or dragging one, so the click does not also place an overlay.
    pub(super) fn overlay_tool_3d(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        if editor.tool != Tool::Overlay {
            self.overlay_drag = None;
            return false;
        }
        if editor.camera.mouse_look() {
            self.overlay_drag = None;
            self.preview_overlay(rect, rect.center(), response, editor, pointer);
            return false;
        }
        let handled = editor.handled_overlay();
        if response.drag_started_by(PointerButton::Primary) {
            self.begin_overlay_drag(slot, rect, editor, pointer, handled.as_ref());
        }
        match (self.overlay_drag, handled) {
            (Some(drag), Some((entity, placed))) if drag.slot == slot && drag.entity == entity => {
                self.drag_overlay_corner(drag, &placed, rect, response, editor, pointer);
                return true;
            }
            (Some(_), None) => self.overlay_drag = None,
            _ => {}
        }
        let Some(position) = response.hover_pos() else {
            return false;
        };
        let on_corner = handled.is_some_and(|(_, placed)| corner_at(&editor.camera, rect, &placed, position).is_some());
        if on_corner {
            response.ctx.set_cursor_icon(egui::CursorIcon::Grab);
            return true;
        }
        self.preview_overlay(rect, position, response, editor, pointer);
        false
    }

    /// Begins the drag a press of the Overlay tool starts on the corner handle under it.
    fn begin_overlay_drag(
        &mut self,
        slot: usize,
        rect: Rect,
        editor: &Editor,
        pointer: &PointerState,
        handled: Option<&(u32, Overlay)>,
    ) {
        let Some(origin) = pointer.press_origin else {
            return;
        };
        let grabbed = handled
            .and_then(|(entity, placed)| Some((*entity, corner_at(&editor.camera, rect, placed, origin)?)));
        if let Some((entity, corner)) = grabbed {
            self.overlay_drag = Some(CornerPointer {
                slot,
                entity,
                corner,
                group: next_generation(),
                free: pointer.modifiers.shift,
            });
        }
    }

    /// Moves the dragged corner of the selected overlay to where the mouse points on the
    /// overlay's plane.
    fn drag_overlay_corner(
        &mut self,
        drag: CornerPointer,
        placed: &Overlay,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) {
        response.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        if let Some(position) = pointer.position {
            let (origin, direction) = editor.camera.build_ray(rect, position);
            if let Some(point) = on_plane(placed, origin, direction) {
                let how = if drag.free {
                    CornerDrag::Free
                } else {
                    CornerDrag::Rectangle
                };
                if let Err(error) = editor.move_overlay_corner(drag.entity, drag.corner, point, how, drag.group) {
                    editor.message = error;
                }
            }
        }
        if response.drag_stopped() {
            self.overlay_drag = None;
        }
    }

    /// Shows the overlay a click would place on the brush face at `position`, faded: under
    /// the mouse, or under the crosshair during mouselook. Nothing is shown where a click
    /// does something else: with Ctrl or Shift held, and on an overlay's node, which a
    /// click selects.
    fn preview_overlay(
        &mut self,
        rect: Rect,
        position: Pos2,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) {
        if pointer.modifiers.ctrl || pointer.modifiers.shift || pointer.primary_down {
            return;
        }
        let (origin, direction) = editor.camera.build_ray(rect, position);
        let spot = match editor.overlay_aim(origin, direction) {
            OverlayAim::Node(_) => {
                response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                return;
            }
            OverlayAim::Face(spot) if !editor.material.trim().is_empty() => spot,
            OverlayAim::Face(_) | OverlayAim::Nothing => return,
        };
        let placed = editor.clicked_overlay(&spot);
        editor.overlay.picture = Some(editor.overlay_ghost(&spot, &placed, false));
        self.picture_shown = true;
    }
}

/// Draws a handle on each corner of the overlay the Overlay tool has selected.
pub(super) fn draw_overlay_handles(painter: &egui::Painter, camera: &Camera3D, rect: Rect, editor: &Editor) {
    if editor.tool != Tool::Overlay {
        return;
    }
    let Some((_, placed)) = editor.handled_overlay() else {
        return;
    };
    let hot = painter
        .ctx()
        .pointer_hover_pos()
        .filter(|position| rect.contains(*position))
        .and_then(|position| corner_at(camera, rect, &placed, position));
    let canvas = &mut PainterCanvas(painter);
    for (index, corner) in placed.world_corners().iter().enumerate() {
        let Some(at) = camera.project(rect, *corner) else {
            continue;
        };
        let color = if hot == Some(index) { HOT_COLOR } else { HANDLE_COLOR };
        canvas.fill(
            Rect::from_center_size(at, egui::Vec2::splat(HANDLE_HALF_SIZE * 2.0 + 2.0)),
            Color32::BLACK,
        );
        canvas.fill(
            Rect::from_center_size(at, egui::Vec2::splat(HANDLE_HALF_SIZE * 2.0)),
            color,
        );
    }
}
