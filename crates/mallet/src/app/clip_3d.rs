//! The Clip tool's two-point line in the 3D views.
//!
//! A drag that starts on a brush face draws the clip line on that face: it begins where
//! the press landed and its end follows the mouse across the face's plane, on the grid.
//! The editor holds the line as it is drawn, so the views preview the cut the whole time,
//! and letting go leaves the line for Enter. A press that does not become a drag is still
//! the click that switches which side is kept, and three-point clipping keeps its clicks.

use eframe::egui::{self, PointerButton, Rect, Response};

use super::{MalletApp, PointerState};
use crate::editor::{Editor, Tool};

/// A clip line being drawn on a face in a 3D view.
#[derive(Clone, Copy, Debug)]
pub(super) struct ClipDrag {
    slot: usize,
}

impl ClipDrag {
    /// Whether the line is being drawn in the 3D view in `slot`.
    pub(super) fn in_slot(&self, slot: usize) -> bool {
        self.slot == slot
    }
}

impl MalletApp {
    /// Runs the Clip tool's two-point line for one frame of a 3D view: a drag from a
    /// brush face starts a line there and its end follows the mouse until the button
    /// comes up. Returns whether a line is being drawn in this view, so nothing else
    /// takes the mouse meanwhile.
    pub(super) fn clip_tool_3d(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        let drawing_here = self.clip_drag.is_some_and(|drag| drag.in_slot(slot));
        let usable = editor.tool == Tool::Clip && !editor.clipper.three_point && !editor.camera.mouse_look();
        if !usable {
            if drawing_here {
                self.clip_drag = None;
            }
            return false;
        }
        if response.drag_started_by(PointerButton::Primary) {
            if let Some(press) = pointer.press_origin {
                let (origin, direction) = editor.camera.build_ray(rect, press);
                if editor.start_clip_line_on_face(slot, origin, direction) {
                    self.clip_drag = Some(ClipDrag { slot });
                }
            }
        }
        if !self.clip_drag.is_some_and(|drag| drag.in_slot(slot)) {
            return false;
        }
        if !editor.clip_line_on_face() {
            self.clip_drag = None;
            return false;
        }
        response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        if let Some(position) = pointer.position {
            let (origin, direction) = editor.camera.build_ray(rect, position);
            editor.drag_clip_line_on_face(origin, direction);
        }
        if !pointer.primary_down {
            self.clip_drag = None;
            editor.finish_clip_line_on_face();
        }
        true
    }
}
