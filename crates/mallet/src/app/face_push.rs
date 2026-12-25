//! Pushing and pulling brush faces in the 3D views. With the Selection tool, a Shift drag
//! that starts on a face of a brush that was already selected moves that face along its
//! normal, snapped to the grid, and the brush changes as the mouse moves. While Shift is
//! held over such a face, the face is outlined to show what a drag would move.

use eframe::egui::{self, Color32, Pos2, Rect, Response, Stroke};
use glam::DVec3;

use super::select_3d::Press3D;
use super::{MalletApp, PointerState};
use crate::editor::{Editor, FacePush, PushRefusal, Tool};
use crate::view3d::Camera3D;

/// The least of the ray through the press that has to run across a face's normal for a
/// drag to say how far along the normal the mouse is, as the squared sine of the angle
/// between them. Below it the view looks almost straight at the face.
const MIN_SIDE_VIEW: f64 = 0.03;
/// The least a mouse ray may lean out of the drag plane, as the cosine of its angle to
/// the plane's normal, for the drag to follow it.
const MIN_PLANE_FACING: f64 = 0.02;
/// How many times a refused move is halved towards where the faces are, so a face that
/// cannot go all the way still goes as far as it can.
const NEARER_TRIES: usize = 16;
/// Length on screen, in pixels, of the arrow that shows which way a face moves.
const ARROW_PIXELS: f64 = 28.0;
/// The outline of a face that a push moves. White, as selected brushes already have
/// yellow edges.
const OUTLINE_COLOR: Color32 = Color32::WHITE;
/// The wash laid over such a face, so it stands out from the brush's other faces.
const FILL_COLOR: Color32 = Color32::from_rgba_premultiplied(70, 70, 70, 70);
/// The dark line drawn under the outline and the arrow, to keep them readable on light
/// textures.
const SHADOW_COLOR: Color32 = Color32::from_black_alpha(140);

/// The plane a face push is dragged on: through the point that was hit on the face, along
/// the face's normal, and turned about that normal to face the camera as squarely as it
/// can. The mouse ray meets it at one point however far the mouse goes, where the line
/// along the normal alone would be passed closest behind the camera once the mouse is
/// beyond the line's vanishing point.
#[derive(Clone, Copy, Debug)]
struct DragPlane {
    /// The point that was hit on the face.
    anchor: DVec3,
    /// The face's outward normal, which lies in the plane.
    normal: DVec3,
    /// The plane's own normal, across the face's.
    facing: DVec3,
}

impl DragPlane {
    /// The plane for a push pressed along the ray `direction`. `None` when the ray runs
    /// too nearly along the face's normal, which is the view straight at the face.
    fn new(push: &FacePush, direction: DVec3) -> Option<Self> {
        let normal = push.normal();
        let across = direction - normal * normal.dot(direction);
        (across.length_squared() >= MIN_SIDE_VIEW).then(|| Self {
            anchor: push.anchor(),
            normal,
            facing: across.normalize(),
        })
    }

    /// How far along the face's normal from the hit point a mouse ray meets the plane.
    /// `None` when the ray runs along the plane or meets it behind the camera.
    fn along(&self, origin: DVec3, direction: DVec3) -> Option<f64> {
        let leaning = direction.dot(self.facing);
        if leaning.abs() < MIN_PLANE_FACING {
            return None;
        }
        let distance = (self.anchor - origin).dot(self.facing) / leaning;
        (distance > 0.0).then(|| (origin + direction * distance - self.anchor).dot(self.normal))
    }
}

/// A face push being dragged in a 3D view.
pub(super) struct PushDrag {
    slot: usize,
    push: FacePush,
    plane: DragPlane,
    /// Where along the normal the press was, which later positions are measured from.
    start: f64,
}

impl PushDrag {
    /// Whether the face is being pushed in the 3D view in `slot`.
    pub(super) fn in_slot(&self, slot: usize) -> bool {
        self.slot == slot
    }
}

/// What the hover outline was worked out for: the slot, the mouse position, the scene's
/// geometry and selection generations, and the camera's position, yaw and pitch.
type HoverKey = (usize, Pos2, u64, u64, [f64; 5]);

/// The faces a Shift drag would move under the mouse, by side id, remembered while
/// nothing they depend on changes.
pub(super) type PushHover = (HoverKey, Vec<u32>);

/// Moves a push to `wanted`, or when that is refused, as near to it as the brushes allow:
/// the distance between where the faces are and the refused one is halved, in whole steps
/// of the push back from the refused one, until the last allowed step is found. Returns
/// the refusal either way.
fn reach(editor: &mut Editor, push: &mut FacePush, wanted: f64, grid: f64) -> Result<(), String> {
    let refusal = match editor.push_faces(push, wanted) {
        Ok(()) => return Ok(()),
        Err(refusal) => refusal,
    };
    let step = push.step(grid.max(1.0));
    let mut refused = wanted;
    for _ in 0..NEARER_TRIES {
        let steps = ((refused - push.applied()) / step / 2.0).trunc();
        if steps == 0.0 {
            break;
        }
        let between = refused - steps * step;
        if editor.push_faces(push, between).is_err() {
            refused = between;
        }
    }
    Err(refusal)
}

impl MalletApp {
    /// Starts pushing or pulling the brush face under a press at `press`, when it is a
    /// face of a selected brush that can be moved from this angle.
    pub(super) fn begin_face_push(&mut self, slot: usize, rect: Rect, press: Pos2, editor: &mut Editor) {
        let (origin, direction) = editor.camera.build_ray(rect, press);
        let Some(hit) = editor.pick_face_in(slot, origin, direction) else {
            return;
        };
        let push = match editor.face_push_at(&hit) {
            Ok(push) => push,
            Err(PushRefusal::Displacement) => {
                editor.message = "A brush with displacements cannot have its faces pushed or pulled".to_owned();
                return;
            }
            Err(PushRefusal::NotSelected) => return,
        };
        let plane = DragPlane::new(&push, direction);
        let Some((plane, start)) = plane.and_then(|plane| Some((plane, plane.along(origin, direction)?))) else {
            editor.message = "That face points at the camera; turn the view to push or pull it".to_owned();
            return;
        };
        editor.message = "Drag to push or pull the face; Escape cancels".to_owned();
        self.face_push = Some(PushDrag {
            slot,
            push,
            plane,
            start,
        });
    }

    /// Follows a face push being dragged in a 3D view, ending it when the left button
    /// comes up or another tool is picked. Returns whether one is going on in this slot.
    pub(super) fn face_push_3d(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        let Some(drag) = self.face_push.as_mut().filter(|drag| drag.slot == slot) else {
            return false;
        };
        response.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        let along = pointer.position.and_then(|position| {
            let (origin, direction) = editor.camera.build_ray(rect, position);
            drag.plane.along(origin, direction)
        });
        if let Some(along) = along {
            let grid = editor.snap_step();
            let wanted = drag.push.snapped(along - drag.start, grid);
            if wanted != drag.push.applied() {
                let refusal = reach(editor, &mut drag.push, wanted, grid).err();
                let moved = drag.push.applied();
                editor.message = match refusal {
                    Some(refusal) => format!("Face moved {moved} units: {refusal}"),
                    None => format!("Face moved {moved} units; Escape cancels"),
                };
            }
        }
        if !pointer.primary_down || editor.tool != Tool::Select {
            if let Some(drag) = self.face_push.take() {
                editor.end_face_push(drag.push);
            }
        }
        true
    }

    /// Cancels a face push being dragged, putting the brushes back as they were.
    pub(super) fn cancel_face_push(&mut self, editor: &mut Editor) {
        if let Some(drag) = self.face_push.take() {
            editor.cancel_face_push(drag.push);
        }
    }

    /// Outlines the faces a push moves in a 3D view: those being dragged, or, while Shift
    /// is held over a face of a selected brush with the Selection tool, those a drag from
    /// there would move, with an arrow along the way they go.
    pub(super) fn draw_face_push_3d(
        &mut self,
        painter: &egui::Painter,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &Editor,
        pointer: &PointerState,
    ) {
        let dragged = self.face_push.as_ref().filter(|drag| drag.slot == slot);
        let sides: Vec<u32> = match dragged {
            Some(drag) => drag.push.sides().collect(),
            None => {
                let hovered = self.hovered_push(slot, rect, response, editor, pointer);
                if !hovered.is_empty() {
                    response.ctx.set_cursor_icon(egui::CursorIcon::Grab);
                }
                hovered
            }
        };
        if sides.is_empty() {
            return;
        }
        let stroke = Stroke::new(2.0_f32, OUTLINE_COLOR);
        let shadow = Stroke::new(4.0_f32, SHADOW_COLOR);
        for (outline, normal) in editor.face_outlines(sides.into_iter()) {
            let corners: Option<Vec<Pos2>> = outline
                .iter()
                .map(|corner| editor.camera.project(rect, *corner))
                .collect();
            if let Some(corners) = corners {
                painter.add(egui::Shape::convex_polygon(corners, FILL_COLOR, Stroke::NONE));
            }
            let edges: Vec<[Pos2; 2]> = (0..outline.len())
                .filter_map(|index| {
                    let next = outline[(index + 1) % outline.len()];
                    editor.camera.project_segment(rect, outline[index], next)
                })
                .collect();
            for line in [shadow, stroke] {
                for edge in &edges {
                    painter.line_segment(*edge, line);
                }
            }
            draw_arrow(painter, &editor.camera, rect, &outline, normal, stroke, shadow);
        }
    }

    /// The faces a Shift drag from under the mouse would push, by side id: none unless
    /// the Selection tool is free, Shift is held without Ctrl, and the mouse is over a
    /// face of a selected brush and off the gizmo.
    fn hovered_push(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &Editor,
        pointer: &PointerState,
    ) -> Vec<u32> {
        let free = editor.tool == Tool::Select
            && !editor.camera.mouse_look()
            && pointer.modifiers.shift
            && !pointer.modifiers.ctrl
            && self.live_move.is_none()
            && self.gizmo_drag.is_none()
            && self.gizmo_press.is_none()
            && !matches!(self.press_3d, Some(Press3D::Empty { .. } | Press3D::Marquee { .. }));
        let Some(position) = response.hover_pos().filter(|_| free) else {
            return Vec::new();
        };
        let on_gizmo = self
            .gizmo_for(slot, rect, editor)
            .is_some_and(|gizmo| gizmo.hit(&editor.camera, rect, position).is_some());
        if on_gizmo {
            return Vec::new();
        }
        let camera = &editor.camera;
        let key: HoverKey = (
            slot,
            position,
            editor.scene.geometry_generation,
            editor.scene.selection_generation,
            [
                camera.position.x,
                camera.position.y,
                camera.position.z,
                camera.yaw,
                camera.pitch,
            ],
        );
        if let Some((at, sides)) = &self.push_hover {
            if *at == key {
                return sides.clone();
            }
        }
        let (origin, direction) = camera.build_ray(rect, position);
        let sides: Vec<u32> = editor
            .pick_face_in(slot, origin, direction)
            .and_then(|hit| editor.face_push_at(&hit).ok())
            .map(|push| push.sides().collect())
            .unwrap_or_default();
        self.push_hover = Some((key, sides.clone()));
        sides
    }
}

/// Draws an arrow from the middle of a face out along its normal, the way a pull moves it.
fn draw_arrow(
    painter: &egui::Painter,
    camera: &Camera3D,
    rect: Rect,
    outline: &[DVec3],
    normal: DVec3,
    stroke: Stroke,
    shadow: Stroke,
) {
    if outline.is_empty() {
        return;
    }
    let middle = outline.iter().sum::<DVec3>() / outline.len() as f64;
    let length = camera.depth(middle) * ARROW_PIXELS / camera.focal(rect);
    let (Some(from), Some(to)) = (
        camera.project(rect, middle),
        camera.project(rect, middle + normal * length),
    ) else {
        return;
    };
    if from.distance(to) < 6.0 {
        return;
    }
    let along = (to - from).normalized();
    let across = egui::vec2(-along.y, along.x) * 4.0;
    let base = to - along * 9.0;
    painter.line_segment([from, to], shadow);
    painter.line_segment([from, to], stroke);
    painter.add(egui::Shape::convex_polygon(
        vec![to, base + across, base - across],
        stroke.color,
        Stroke::new(1.0_f32, shadow.color),
    ));
}
