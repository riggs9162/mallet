//! What debug mode's overlays ask the renderer. Nothing here changes what it draws, and
//! nothing calls it while debug mode is off.

use mallet_vmf::geometry::Bounds;

use super::*;

/// What became of something the renderer could have drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    Drawn,
    /// Outside what the camera sees.
    OutOfView,
    /// In view, but hidden behind something.
    Occluded,
}

/// One box of the world whose brush faces are drawn together.
#[derive(Clone, Copy, Debug)]
pub struct ChunkInfo {
    pub bounds: Bounds,
    pub triangles: usize,
    /// Draw calls it takes, one for each of its textures.
    pub batches: usize,
    pub fate: Fate,
}

impl Renderer3D {
    /// The chunks of the map's opaque faces and what became of each in camera slot `slot`,
    /// for `camera` in a viewport `aspect` times as wide as it is high. What is hidden lags
    /// the camera by a frame or two, as it does in the view.
    pub fn chunk_info(&self, slot: usize, camera: &Camera3D, aspect: f32) -> Vec<ChunkInfo> {
        let planes = frustum_planes(view_projection(camera, aspect));
        let hidden = self.seen.get(slot).and_then(Option::as_ref).map(|seen| &*seen.hidden);
        let mut chunks = Vec::new();
        for (mesh, skipped) in self.opaque_faces() {
            for chunk in &mesh.chunks {
                if skipped.is_some_and(|cells| cells.contains(&chunk.cell)) {
                    continue;
                }
                let occluded = hidden.is_some_and(|hidden| hidden.contains(&occlusion::Occludee::Chunk(chunk.cell)));
                let fate = if !box_visible(&planes, chunk.min, chunk.max) {
                    Fate::OutOfView
                } else if occluded {
                    Fate::Occluded
                } else {
                    Fate::Drawn
                };
                chunks.push(ChunkInfo {
                    bounds: Bounds {
                        min: chunk.min.as_dvec3(),
                        max: chunk.max.as_dvec3(),
                    },
                    triangles: chunk.triangles,
                    batches: chunk.batches.len(),
                    fate,
                });
            }
        }
        chunks
    }
}
