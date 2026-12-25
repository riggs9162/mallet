//! What the mouse is over in a 3D view, and the outline drawn around it.
//!
//! One pick per place serves both the cursor and the outline: what a ray from the mouse
//! hits is worked out again only when the mouse, the camera, the map or what the view
//! shows changes. The outline is what a click there would act on. With the Selection and
//! Vertex tools that is the object a click would select, its whole group with it in
//! Groups mode; with the texture tool it is the face a click would pick. Objects that are
//! already selected show as selected and get no outline. Nothing is looked up while the
//! camera moves or in mouselook, so flying never pays for it.
//!
//! The outline is drawn with egui over the view's picture, so a moving mouse never makes
//! the 3D view draw itself again, and it is left out of pictures other programs take.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke};
use glam::DVec3;

use super::{MalletApp, PointerState};
use crate::editor::{Editor, PickMode, Tool};
use crate::render3d::ViewFilter;
use crate::scene::Owner;
use crate::view3d::Camera3D;

/// The colour of the outline: a light blue that stands apart from the yellow of the
/// selection, the white of a face about to be pushed and the grid's lines.
const OUTLINE: Color32 = Color32::from_rgb(110, 215, 255);
/// The dark line under the outline that keeps it readable on light textures.
const OUTLINE_SHADOW: Color32 = Color32::from_black_alpha(130);

/// Everything that decides what a ray from a place in a 3D view hits.
#[derive(Clone, Copy, PartialEq)]
struct Aim {
    slot: usize,
    at: Pos2,
    /// The camera's position, yaw, pitch and field of view.
    camera: [u64; 6],
    geometry: u64,
    models: u64,
    filter: ViewFilter,
    pick_mode: PickMode,
}

impl Aim {
    fn new(slot: usize, at: Pos2, editor: &Editor) -> Self {
        let camera = &editor.camera;
        let pose = [
            camera.position.x,
            camera.position.y,
            camera.position.z,
            camera.yaw,
            camera.pitch,
            camera.fov,
        ];
        Self {
            slot,
            at,
            camera: pose.map(f64::to_bits),
            geometry: editor.scene.geometry_generation,
            models: editor.models.generation(),
            filter: editor.view_filter(),
            pick_mode: editor.pick_mode,
        }
    }
}

/// What is known of the place the mouse was last at, each part worked out when it is
/// first asked for.
pub(super) struct Hovered {
    aim: Aim,
    /// The object a click would pick, or `None` inside when there is none.
    owner: Option<Option<Owner>>,
    /// The lines around what a click would select.
    object: Option<Vec<[DVec3; 2]>>,
    /// The lines around the face the texture tool would pick.
    face: Option<Vec<[DVec3; 2]>>,
}

/// Draws lines that lie in the map over a 3D view, each on a dark line of its own.
fn stroke_edges(painter: &egui::Painter, camera: &Camera3D, rect: Rect, edges: &[[DVec3; 2]]) {
    let on_screen: Vec<[Pos2; 2]> = edges
        .iter()
        .filter_map(|[a, b]| camera.project_segment(rect, *a, *b))
        .collect();
    for ends in &on_screen {
        painter.line_segment(*ends, Stroke::new(3.5_f32, OUTLINE_SHADOW));
    }
    for ends in &on_screen {
        painter.line_segment(*ends, Stroke::new(1.5_f32, OUTLINE));
    }
}

impl MalletApp {
    /// What is known of the place the mouse is at in a 3D view, started over when
    /// anything that decides it has changed.
    fn hovered_at(&mut self, slot: usize, at: Pos2, editor: &Editor) -> &mut Hovered {
        let aim = Aim::new(slot, at, editor);
        if self.hovered.as_ref().is_none_or(|hovered| hovered.aim != aim) {
            self.hovered = Some(Hovered {
                aim,
                owner: None,
                object: None,
                face: None,
            });
        }
        self.hovered.as_mut().expect("the place was just filled in")
    }

    /// The object a click at `at` in a 3D view would pick.
    pub(super) fn hovered_owner(&mut self, slot: usize, rect: Rect, at: Pos2, editor: &Editor) -> Option<Owner> {
        let hovered = self.hovered_at(slot, at, editor);
        *hovered.owner.get_or_insert_with(|| {
            let (origin, direction) = editor.camera.build_ray(rect, at);
            editor.pick_ray_in(slot, origin, direction)
        })
    }

    /// Whether the mouse rests in a 3D view with nothing pressed or dragged, so that what
    /// is under it may be outlined.
    pub(super) fn hover_is_quiet(&self, pointer: &PointerState) -> bool {
        !pointer.primary_down
            && self.press_3d.is_none()
            && self.live_move.is_none()
            && self.gizmo_press.is_none()
            && self.gizmo_drag.is_none()
            && self.face_push.is_none()
            && self.paint_select.is_none()
            && self.texture_paint.is_none()
    }

    /// Outlines what the mouse is over in a 3D view: what a click with the Selection or
    /// Vertex tool would select, or the face the texture tool would pick. `aim` is where
    /// the mouse is, and `None` when it is off the view, on something of its own such as
    /// the gizmo, or the camera is moving.
    pub(super) fn draw_hover_3d(
        &mut self,
        painter: &egui::Painter,
        slot: usize,
        rect: Rect,
        aim: Option<Pos2>,
        editor: &Editor,
        pointer: &PointerState,
    ) {
        let shown = editor.config.view.hover_highlight && self.hover_is_quiet(pointer);
        let Some(at) = aim.filter(|_| shown) else {
            return;
        };
        let (origin, direction) = editor.camera.build_ray(rect, at);
        match editor.tool {
            Tool::Select | Tool::Vertex => {
                let owner = self.hovered_owner(slot, rect, at, editor);
                let Some(owner) = owner.filter(|owner| !editor.selection.contains(owner)) else {
                    return;
                };
                let hovered = self.hovered_at(slot, at, editor);
                let edges = hovered
                    .object
                    .get_or_insert_with(|| editor.click_outline(slot, owner, origin, direction));
                stroke_edges(painter, &editor.camera, rect, edges);
            }
            Tool::Texture => {
                let hovered = self.hovered_at(slot, at, editor);
                let edges = hovered.face.get_or_insert_with(|| {
                    editor
                        .pick_face_in(slot, origin, direction)
                        .map(|hit| editor.face_outline(hit.solid, hit.side))
                        .unwrap_or_default()
                });
                stroke_edges(painter, &editor.camera, rect, edges);
            }
            Tool::Block
            | Tool::Entity
            | Tool::Clip
            | Tool::Overlay
            | Tool::Decal
            | Tool::Camera
            | Tool::Magnify
            | Tool::Cordon => {}
        }
    }
}
