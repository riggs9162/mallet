//! The 3D skybox in the camera views, as the game shows it: the room around the
//! sky_camera, drawn behind the map from where the camera would stand in it, so it looks
//! the sky camera's scale times larger than it is built. The map's sky faces open onto
//! it, as they do in the game, and the 2D skybox shows behind it.

use glam::{DMat4, DQuat, DVec3, Mat4, Vec3, Vec4};
use mallet_content::Surface;
use mallet_vmf::geometry::Bounds;

use super::{
    box_visible, frustum_planes, lit, FaceMesh, FacePipelines, Renderer3D, RenderStats, TranslucentFace, WHITE_KEY,
};
use crate::scene::Scene;
use crate::view3d::Camera3D;

/// The scale a sky_camera without one of its own uses.
const DEFAULT_SCALE: f64 = 16.0;

/// How much further than the far corner of the 3D skybox's room its far plane is put, for
/// the props that stand in the room and reach out of it.
const REACH_MARGIN: f64 = 1.25;

/// The 3D skybox's faces, kept apart from the map's so they can be drawn from the sky
/// camera, rebuilt when the map or a texture changes.
pub(super) struct SkyboxFaces {
    /// The geometry generation and textures version these were built from.
    key: (u64, u64),
    /// The room the sky_camera stands in; `None` without a sky_camera or a room around it.
    bounds: Option<Bounds>,
    pub(super) opaque: Option<FaceMesh>,
    pub(super) translucent: Vec<TranslucentFace>,
}

impl SkyboxFaces {
    /// The room the sky_camera stands in.
    pub(super) fn room(&self) -> Option<&Bounds> {
        self.bounds.as_ref()
    }
}

/// Where the 3D skybox is seen from in one frame.
pub(super) struct SkyboxView {
    /// The camera's view and projection, with the skybox moved and scaled to where the
    /// game shows it, and the far plane behind the whole skybox whatever the draw
    /// distance is.
    pub(super) matrix: Mat4,
    /// Where the camera stands in the skybox.
    pub(super) eye: Vec3,
    /// The clipping planes of `matrix`, in the skybox's own coordinates.
    pub(super) planes: [Vec4; 6],
    pub(super) bounds: Bounds,
    /// How many times larger than it is built the skybox looks.
    pub(super) scale: f64,
    /// How far the view reaches, in the map's units.
    pub(super) far: f64,
}

impl Renderer3D {
    /// Keeps [`Self::skybox`] matching the map: finds the room around the sky_camera
    /// and triangulates the brushes whose middles are in it.
    pub(super) fn update_skybox_faces(&mut self, scene: &Scene) {
        let key = (scene.geometry_generation, self.textures_version);
        if self.skybox.as_ref().is_some_and(|faces| faces.key == key) {
            return;
        }
        let bounds = lit::skybox_bounds(scene);
        let (opaque, translucent) = match &bounds {
            Some(room) => {
                let inside = scene
                    .meshes
                    .iter()
                    .filter(|mesh| mesh.model.is_none() && !mesh.bounds.is_empty() && contains(room, mesh.bounds.center()));
                let cells = self.cell_faces(inside, None, 0.0, true);
                let translucent = cells
                    .values()
                    .flat_map(|cell| cell.translucent.iter().cloned())
                    .collect();
                (Some(self.upload_cells(&cells)), translucent)
            }
            None => (None, Vec::new()),
        };
        self.skybox = Some(SkyboxFaces {
            key,
            bounds,
            opaque,
            translucent,
        });
    }

    /// Where the 3D skybox is seen from by `camera`, or `None` when the map has none or
    /// the camera is inside it, where the skybox is drawn as it is built. The draw
    /// distance does not cut the skybox short, as it is the backdrop of the map rather
    /// than part of it: its far plane is put behind the far corner of its room instead,
    /// which the depth buffer cleared between the skybox and the map allows.
    pub(super) fn skybox_view(&self, scene: &Scene, camera: &Camera3D, aspect: f32) -> Option<SkyboxView> {
        let bounds = self.skybox.as_ref()?.bounds?;
        let origin = scene.lighting.sky.camera?;
        if contains(&bounds, camera.position) {
            return None;
        }
        let scale = camera_scale(scene);
        let eye = origin + camera.position / scale;
        let far = reach(&bounds, eye, scale, camera);
        let to_map = DMat4::from_scale_rotation_translation(DVec3::splat(scale), DQuat::IDENTITY, -origin * scale);
        let matrix = (camera.view_projection_reaching(f64::from(aspect), far) * to_map).as_mat4();
        Some(SkyboxView {
            matrix,
            eye: eye.as_vec3(),
            planes: frustum_planes(matrix),
            bounds,
            scale,
            far,
        })
    }

    /// Whether faces of material `key` are left out of the 3D skybox, as the game leaves
    /// them out: sky, tool and nodraw faces and editor helpers. Water is drawn after the
    /// rest, by a pass of its own.
    pub(super) fn hidden_in_skybox(&self, key: &str) -> bool {
        let texture = self.texture_for(key);
        key == WHITE_KEY
            || texture.is_water()
            || matches!(texture.surface, Surface::Sky | Surface::Tool | Surface::Nodraw)
    }

    /// Draws the 3D skybox's opaque faces with the textured view's pipeline.
    pub(super) fn draw_skybox_faces<'a>(
        &'a self,
        pass: &mut eframe::wgpu::RenderPass<'a>,
        planes: &[Vec4; 6],
        stats: &mut RenderStats,
    ) {
        let Some(mesh) = self.skybox.as_ref().and_then(|faces| faces.opaque.as_ref()) else {
            return;
        };
        draw_chunks(self, pass, &self.face_pipeline, mesh, planes, stats);
    }

    /// Writes the depth of the map's sky faces without drawing them, so the 3D skybox
    /// drawn before shows through them while anything behind them stays hidden.
    pub(super) fn draw_sky_masks<'a>(&'a self, pass: &mut eframe::wgpu::RenderPass<'a>, planes: &[Vec4; 6]) {
        pass.set_pipeline(&self.sky_mask_pipeline);
        for (mesh, skipped) in self.opaque_faces() {
            for chunk in mesh.chunks.iter().filter(|chunk| {
                skipped.is_none_or(|cells| !cells.contains(&chunk.cell)) && box_visible(planes, chunk.min, chunk.max)
            }) {
                let sky = chunk
                    .batches
                    .iter()
                    .filter(|(key, _)| key != WHITE_KEY && self.texture_for(key).surface == Surface::Sky);
                let mut bound = false;
                for (key, range) in sky {
                    if !bound {
                        pass.set_vertex_buffer(0, mesh.buffer_of(chunk).slice(..));
                        bound = true;
                    }
                    pass.set_bind_group(1, &self.texture_for(key).bind_group, &[]);
                    pass.draw(range.clone(), 0..1);
                }
            }
        }
    }
}

/// Draws the chunks of `mesh` inside `planes` with `pipelines`, leaving out what the 3D
/// skybox does not show.
pub(super) fn draw_chunks<'a>(
    renderer: &'a Renderer3D,
    pass: &mut eframe::wgpu::RenderPass<'a>,
    pipelines: &FacePipelines,
    mesh: &'a FaceMesh,
    planes: &[Vec4; 6],
    stats: &mut RenderStats,
) {
    let mut set = None;
    for chunk in mesh.chunks.iter().filter(|chunk| box_visible(planes, chunk.min, chunk.max)) {
        pass.set_vertex_buffer(0, mesh.buffer_of(chunk).slice(..));
        stats.chunks_drawn += 1;
        stats.triangles_drawn += chunk.triangles;
        for (key, range) in chunk.batches.iter().filter(|(key, _)| !renderer.hidden_in_skybox(key)) {
            pipelines.set_for(pass, renderer.texture_for(key), &mut set);
            pass.draw(range.clone(), 0..1);
        }
    }
}

/// How many times larger than it is built the map's 3D skybox looks.
fn camera_scale(scene: &Scene) -> f64 {
    Some(scene.lighting.sky.camera_scale)
        .filter(|scale| *scale > 0.0)
        .unwrap_or(DEFAULT_SCALE)
}

/// How far a view from `eye` in the skybox has to reach for all of it to show.
fn reach(bounds: &Bounds, eye: DVec3, scale: f64, camera: &Camera3D) -> f64 {
    (farthest_corner(bounds, eye) * scale * REACH_MARGIN).max(camera.far)
}

/// How far the corner of `bounds` furthest from `point` is from it.
fn farthest_corner(bounds: &Bounds, point: DVec3) -> f64 {
    (point - bounds.min).abs().max((point - bounds.max).abs()).length()
}

/// Whether `point` is in `bounds`, give or take a unit.
pub(super) fn contains(bounds: &Bounds, point: DVec3) -> bool {
    point.cmpge(bounds.min - DVec3::ONE).all() && point.cmple(bounds.max + DVec3::ONE).all()
}
