//! The Texture tool's texture painting in the 3D views: while Shift and the right mouse
//! button are held, every face the cursor passes over takes the current material, keeping
//! its alignment, without the face selection changing. Shift has to be down when the
//! button goes down, so the press paints instead of starting mouselook; letting go of the
//! button ends the stroke, and a whole stroke undoes as one step.
//!
//! In mouselook the crosshair paints instead of the cursor. With mouselook toggled on, a
//! Shift+right press starts a stroke that lasts while the button is held. While the right
//! button itself holds mouselook, holding Shift paints and letting go of Shift ends the
//! stroke.

use std::collections::BTreeSet;

use eframe::egui::{self, PointerButton, Rect, Response};
use glam::DVec3;

use super::{MalletApp, PointerState};
use crate::editor::{Editor, Tool};

/// How far apart, in radians, a stroke picks between the ray it last picked along and the
/// one it picks along now, so a quick swipe or turn does not jump over thin faces.
const STEP_RADIANS: f64 = 0.01;
/// How far apart, in units, a stroke picks while the camera flies between frames.
const STEP_UNITS: f64 = 8.0;
/// The most faces a stroke picks for in one frame; each pick casts a ray at the map.
const MOST_PICKS: usize = 12;

/// A ray into the map: where it starts and which way it points.
type Ray = (DVec3, DVec3);

/// A texture paint stroke in progress.
pub(super) struct TexturePaint {
    /// The viewport slot the stroke started in.
    slot: usize,
    /// The ray the stroke picked along on the previous frame.
    last: Ray,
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

    /// Runs texture painting in a 3D view for one frame. Outside mouselook a stroke starts
    /// when the right button goes down with Shift held over the view, and in mouselook as
    /// the module describes; it paints until the button comes up. Returns whether a stroke
    /// is going on in this view, including the frame it ends on, so the view's
    /// right-click apply leaves that press alone.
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
        let looking = editor.camera.mouse_look();
        let held_look = editor.camera.held_look();
        let (pressed, down) = if looking {
            (self.look_clicks[1], self.look_buttons.down()[1])
        } else {
            response.ctx.input(|input| {
                (
                    input.pointer.button_pressed(PointerButton::Secondary),
                    input.pointer.button_down(PointerButton::Secondary),
                )
            })
        };
        let aim = if looking {
            Some(rect.center())
        } else {
            pointer.position.filter(|position| rect.contains(*position))
        };
        let ray = aim.map(|aim| editor.camera.build_ray(rect, aim));
        match &self.texture_paint {
            Some(stroke) if stroke.slot != slot => return false,
            Some(_) => {}
            None => {
                let starts = if held_look {
                    down && response.hovered() && Self::texture_paint_press(editor, pointer)
                } else {
                    pressed && response.hovered() && Self::texture_paint_press(editor, pointer)
                };
                let Some(ray) = ray.filter(|_| starts) else {
                    return false;
                };
                if looking {
                    self.look_clicks[1] = false;
                }
                self.texture_strokes = self.texture_strokes.wrapping_add(1);
                self.texture_paint = Some(TexturePaint {
                    slot,
                    last: ray,
                    visited: BTreeSet::new(),
                    painted: 0,
                    group: texture_paint_group(self.texture_strokes),
                });
                self.paint_along(slot, editor, ray, ray);
                return true;
            }
        }
        if !down || (held_look && !pointer.modifiers.shift) {
            self.finish_texture_paint(editor);
            return true;
        }
        if let Some(ray) = ray {
            let last = self.texture_paint.as_ref().map_or(ray, |stroke| stroke.last);
            self.paint_along(slot, editor, last, ray);
        }
        if !looking {
            response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        true
    }

    /// Paints the faces along the rays between `from` and `to`, picking often enough that
    /// no face a sweep or a turn passes over is skipped, and remembers `to` as the ray
    /// last picked along.
    fn paint_along(&mut self, slot: usize, editor: &mut Editor, from: Ray, to: Ray) {
        let Some(stroke) = self.texture_paint.as_mut() else { return };
        stroke.last = to;
        let turned = from.1.angle_between(to.1);
        let flown = from.0.distance(to.0);
        let steps = (turned / STEP_RADIANS).max(flown / STEP_UNITS).ceil();
        let steps = if steps.is_finite() { (steps as usize).clamp(1, MOST_PICKS) } else { 1 };
        for step in 1..=steps {
            let along = step as f64 / steps as f64;
            let origin = from.0.lerp(to.0, along);
            let direction = from.1.lerp(to.1, along).normalize_or(to.1);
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
