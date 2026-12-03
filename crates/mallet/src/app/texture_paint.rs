//! The Texture tool's texture painting in the 3D views: while Shift and the right mouse
//! button are held, every face the cursor passes over takes the current material, keeping
//! its alignment, without the face selection changing. Shift has to be down when the
//! button goes down, so the press paints instead of starting mouselook; letting go of the
//! button ends the stroke, and a whole stroke undoes as one step.

use std::collections::BTreeSet;

use eframe::egui::{self, PointerButton, Pos2, Rect, Response};

use super::{MalletApp, PointerState};
use crate::editor::{Editor, Tool};

/// How far apart, in pixels, a stroke picks along the path the cursor took since the last
/// frame, so a quick swipe does not jump over thin faces.
const STEP_PIXELS: f32 = 6.0;
/// The most faces a stroke picks for in one frame; each pick casts a ray at the map.
const MOST_PICKS: usize = 12;

/// A texture paint stroke in progress.
pub(super) struct TexturePaint {
    /// The viewport slot the stroke started in.
    slot: usize,
    /// Where the cursor was on the previous frame.
    last: Pos2,
    /// The faces the stroke has already passed over, so each is painted only once.
    visited: BTreeSet<u32>,
    /// How many faces the stroke changed.
    painted: usize,
    /// The undo group every face of the stroke joins.
    group: u64,
}

impl MalletApp {
    /// Whether the right button press now in `slot` belongs to texture painting rather
    /// than to mouselook: the Texture tool with Shift held.
    pub(super) fn texture_paint_press(editor: &Editor, pointer: &PointerState) -> bool {
        editor.tool == Tool::Texture && pointer.modifiers.shift && !editor.displacement.painting()
    }

    /// Runs texture painting in a 3D view for one frame. A stroke starts when the right
    /// button goes down with Shift held over the view and paints until the button comes
    /// up. Returns whether a stroke is going on in this view, including the frame the
    /// button comes up on, so the view's right-click apply leaves that press alone.
    pub(super) fn texture_paint_3d(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        if editor.tool != Tool::Texture {
            self.texture_paint = None;
            return false;
        }
        let (pressed, down) = response.ctx.input(|input| {
            (
                input.pointer.button_pressed(PointerButton::Secondary),
                input.pointer.button_down(PointerButton::Secondary),
            )
        });
        match &self.texture_paint {
            Some(stroke) if stroke.slot != slot => return false,
            Some(_) => {}
            None => {
                let starts = pressed
                    && response.hovered()
                    && !editor.camera.mouse_look()
                    && Self::texture_paint_press(editor, pointer);
                let Some(start) = pointer.position.filter(|_| starts) else {
                    return false;
                };
                self.texture_strokes = self.texture_strokes.wrapping_add(1);
                self.texture_paint = Some(TexturePaint {
                    slot,
                    last: start,
                    visited: BTreeSet::new(),
                    painted: 0,
                    group: texture_paint_group(self.texture_strokes),
                });
                self.paint_along(slot, rect, editor, start, start);
                return true;
            }
        }
        if !down {
            self.finish_texture_paint(editor);
            return true;
        }
        if let Some(cursor) = pointer.position {
            let last = self.texture_paint.as_ref().map_or(cursor, |stroke| stroke.last);
            self.paint_along(slot, rect, editor, last, cursor);
        }
        response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        true
    }

    /// Paints the faces under the path from `from` to `to`, picking at points at most
    /// [`STEP_PIXELS`] apart, and remembers `to` as where the cursor last was.
    fn paint_along(&mut self, slot: usize, rect: Rect, editor: &mut Editor, from: Pos2, to: Pos2) {
        let Some(stroke) = self.texture_paint.as_mut() else { return };
        stroke.last = to;
        let steps = ((from.distance(to) / STEP_PIXELS).ceil() as usize).clamp(1, MOST_PICKS);
        for step in 1..=steps {
            let point = from.lerp(to, step as f32 / steps as f32);
            if !rect.contains(point) {
                continue;
            }
            let (origin, direction) = editor.camera.build_ray(rect, point);
            let Some(hit) = editor.pick_face_in(slot, origin, direction) else { continue };
            if !stroke.visited.insert(hit.side) {
                continue;
            }
            match editor.paint_texture(hit.side, stroke.group) {
                Ok(true) => stroke.painted += 1,
                Ok(false) => {}
                Err(error) => {
                    editor.message = error;
                    return;
                }
            }
        }
        if stroke.painted > 0 {
            editor.message = format!("Painted {} onto {} faces", editor.material.trim(), stroke.painted);
        }
    }

    /// Ends the stroke in progress.
    fn finish_texture_paint(&mut self, editor: &mut Editor) {
        let Some(stroke) = self.texture_paint.take() else { return };
        if stroke.painted == 0 && stroke.visited.is_empty() {
            editor.message = "Hold Shift and the right mouse button over faces to paint the current texture".to_owned();
        }
    }
}

/// The undo group key of the `count`th texture paint stroke, apart from the keys other
/// grouped face edits hash from their names.
fn texture_paint_group(count: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    ("texture paint", count).hash(&mut hasher);
    hasher.finish()
}
