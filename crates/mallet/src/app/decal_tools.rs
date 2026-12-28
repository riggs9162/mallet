//! The Overlay tool in the 3D view: the picture shown faded under the cursor before it is
//! placed, dragging a new overlay to size, and the handles on the corners of the selected
//! overlay, dragged across the overlay's plane. The Decal tool shows its picture under
//! the cursor the same way.

use eframe::egui::{self, Color32, PointerButton, Pos2, Rect, Response};
use glam::DVec3;
use mallet_vmf::overlay::Overlay;

use super::{MalletApp, PointerState};
use crate::canvas::{Canvas, PainterCanvas};
use crate::decals::{CornerDrag, DecalAim, OverlayAim, OverlaySpot};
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

/// A new overlay being dragged to size in a 3D view.
#[derive(Clone, Copy, Debug)]
pub(super) struct SizePointer {
    slot: usize,
    /// Where on a brush face the drag began.
    spot: OverlaySpot,
}

/// The corner handle under a screen position, if any: the nearest within reach of the
/// corners as they are drawn.
fn corner_at(camera: &Camera3D, rect: Rect, corners: &[DVec3; 4], at: Pos2) -> Option<usize> {
    corners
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
    /// Runs the Overlay tool in a 3D view: the corner handles of the selected overlay,
    /// the drag that sizes a new one, and the picture shown under the cursor. Returns
    /// whether the mouse is on a handle or dragging, so the click does not also place an
    /// overlay.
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
            self.overlay_sizing = None;
            return false;
        }
        if editor.camera.mouse_look() {
            self.overlay_drag = None;
            self.overlay_sizing = None;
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
        if let Some(sizing) = self.overlay_sizing.filter(|sizing| sizing.slot == slot) {
            self.size_new_overlay(sizing, rect, response, editor, pointer);
            return true;
        }
        let Some(position) = response.hover_pos() else {
            return false;
        };
        let on_corner = handled.is_some_and(|(entity, placed)| {
            let corners = editor.drawn_corners(entity, &placed);
            corner_at(&editor.camera, rect, &corners, position).is_some()
        });
        if on_corner {
            response.ctx.set_cursor_icon(egui::CursorIcon::Grab);
            return true;
        }
        self.preview_overlay(rect, position, response, editor, pointer);
        false
    }

    /// Begins the drag a press of the Overlay tool starts: of the corner handle under it,
    /// or else, on a brush face, of a new overlay to size.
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
        let grabbed = handled.and_then(|(entity, placed)| {
            let corners = editor.drawn_corners(*entity, placed);
            Some((*entity, corner_at(&editor.camera, rect, &corners, origin)?))
        });
        if let Some((entity, corner)) = grabbed {
            self.overlay_drag = Some(CornerPointer {
                slot,
                entity,
                corner,
                group: next_generation(),
                free: pointer.modifiers.shift,
            });
            return;
        }
        if pointer.modifiers.ctrl {
            return;
        }
        let (from, direction) = editor.camera.build_ray(rect, origin);
        self.overlay_sizing = editor
            .overlay_spot(from, direction)
            .map(|spot| SizePointer { slot, spot });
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
            let point = editor
                .scene
                .flat_under(placed.origin, placed.normal, origin, direction)
                .or_else(|| on_plane(placed, origin, direction));
            if let Some(point) = point {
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

    /// Follows the drag that sizes a new overlay: shows the rectangle between where it
    /// began and the mouse, with the picture in it, and places the overlay when the
    /// button is let go. Shift keeps the picture's proportions; Escape or the right
    /// button gives the drag up.
    fn size_new_overlay(
        &mut self,
        sizing: SizePointer,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) {
        let ctx = &response.ctx;
        let given_up = ctx.input(|input| input.key_pressed(egui::Key::Escape) || input.pointer.secondary_down());
        let held = response.dragged_by(PointerButton::Primary) || response.drag_stopped_by(PointerButton::Primary);
        if given_up || !held {
            self.overlay_sizing = None;
            return;
        }
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        let proportions = pointer.modifiers.shift.then(|| {
            let material = editor.material.clone();
            editor.overlay_size(&material)
        });
        let placed = pointer.position.and_then(|position| {
            let (origin, direction) = editor.camera.build_ray(rect, position);
            let spot = &sizing.spot;
            let to = editor
                .scene
                .flat_under(spot.anchor, spot.normal, origin, direction)
                .or_else(|| spot.meet(origin, direction))?;
            editor.dragged_overlay(spot, to, proportions)
        });
        if response.drag_stopped() {
            self.overlay_sizing = None;
            if let Some(placed) = placed {
                let material = editor.material.clone();
                if let Err(error) = editor.place_overlay(sizing.spot.side, &placed, &material) {
                    editor.message = error;
                }
            }
            return;
        }
        if let Some(placed) = placed {
            let size = (placed.corners[2] - placed.corners[0]).abs();
            editor.message = format!("New overlay: {}w {}h", size.x, size.y);
            editor.overlay.picture = Some(editor.overlay_ghost(&sizing.spot, &placed, true));
            self.picture_shown = true;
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

    /// Shows the decal a click of the Decal tool would place, faded, on the brush face
    /// under the mouse, or under the crosshair during mouselook. Nothing is shown where
    /// a click does something else: with Shift held, and on a decal's node, which a
    /// click selects.
    pub(super) fn decal_tool_3d(
        &mut self,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) {
        if editor.tool != Tool::Decal || pointer.modifiers.shift || pointer.primary_down {
            return;
        }
        let position = if editor.camera.mouse_look() {
            Some(rect.center())
        } else {
            response.hover_pos()
        };
        let Some(position) = position.filter(|_| !editor.material.trim().is_empty()) else {
            return;
        };
        let (origin, direction) = editor.camera.build_ray(rect, position);
        match editor.decal_aim(origin, direction) {
            DecalAim::Node(_) => response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand),
            DecalAim::Face(point) => {
                editor.overlay.picture = Some(editor.decal_ghost(point));
                self.picture_shown = true;
            }
            DecalAim::Nothing => {}
        }
    }
}

/// Draws a handle on each corner of the overlay the Overlay tool has selected, and the
/// lengths of the sides of that overlay or of the one being dragged to size.
pub(super) fn draw_overlay_handles(painter: &egui::Painter, camera: &Camera3D, rect: Rect, editor: &Editor) {
    if editor.tool != Tool::Overlay {
        return;
    }
    let canvas = &mut PainterCanvas(painter);
    let color = crate::style::current().tool;
    if let Some(ghost) = editor.overlay.picture.as_ref().filter(|ghost| ghost.outlined) {
        draw_side_lengths(canvas, camera, rect, &ghost.quad, ghost.sides, color);
    }
    let Some((entity, placed)) = editor.handled_overlay() else {
        return;
    };
    let corners = editor.drawn_corners(entity, &placed);
    let lengths = std::array::from_fn(|index| placed.corners[index].distance(placed.corners[(index + 1) % 4]));
    draw_side_lengths(canvas, camera, rect, &corners, lengths, color);
    let hot = painter
        .ctx()
        .pointer_hover_pos()
        .filter(|position| rect.contains(*position))
        .and_then(|position| corner_at(camera, rect, &corners, position));
    for (index, corner) in corners.iter().enumerate() {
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

/// Labels a quad's width and height on the one of each pair of opposite sides that is
/// nearer to the camera.
fn draw_side_lengths(
    canvas: &mut dyn Canvas,
    camera: &Camera3D,
    rect: Rect,
    quad: &[DVec3; 4],
    lengths: [f64; 4],
    color: Color32,
) {
    let side = |index: usize| [quad[index], quad[(index + 1) % 4]];
    let depth = |[a, b]: [DVec3; 2]| camera.depth((a + b) * 0.5);
    for pair in [[(0, side(0)), (2, side(2))], [(1, side(1)), (3, side(3))]] {
        let nearer = usize::from(depth(pair[0].1) > depth(pair[1].1));
        let (index, [a, b]) = pair[nearer];
        camera.draw_length(canvas, rect, a, b, lengths[index], color);
    }
}
