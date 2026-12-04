//! The Walkable Displacement Triangles view on the editor's side: which triangles of the
//! map's displacements a player cannot walk on, and which of those Hammer also tags too
//! steep to build on.

use std::sync::Arc;

use glam::DVec3;
use mallet_vmf::displacement::{self, tag_for, TAG_BUILDABLE, TAG_WALKABLE};

use super::Editor;

/// How steep a displacement triangle is, when a player cannot walk on it or cannot build
/// on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slope {
    /// Too steep to walk on.
    TooSteep,
    /// Walkable, but too steep to build on.
    NotBuildable,
}

/// A displacement triangle the Walkable Displacement Triangles view shows: its corners in
/// world space, and how steep it is.
pub type SlopeTriangle = ([DVec3; 3], Slope);

impl Editor {
    /// The triangles of every displacement in the map that a player cannot walk on, and the
    /// walkable ones too steep to build on. Triangles that are both walkable and buildable
    /// are left out. They are worked out again only when the map's shape changes.
    pub fn walkable_triangle_overlay(&mut self) -> Arc<Vec<SlopeTriangle>> {
        let generation = self.scene.geometry_generation;
        if let Some((built, triangles)) = &self.walkable_triangles {
            if *built == generation {
                return Arc::clone(triangles);
            }
        }
        let triangles: Vec<SlopeTriangle> = self
            .scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .filter_map(|face| face.displacement.as_deref())
            .flat_map(slope_triangles)
            .collect();
        let triangles = Arc::new(triangles);
        self.walkable_triangles = Some((generation, Arc::clone(&triangles)));
        triangles
    }
}

/// The triangles of one displacement that are too steep to walk on or to build on, with
/// their corners in world space.
fn slope_triangles(surface: &displacement::Surface) -> impl Iterator<Item = SlopeTriangle> + '_ {
    surface.triangles().into_iter().filter_map(move |[a, b, c]| {
        let corners = [a, b, c].map(|index| surface.positions[index]);
        let normal = (corners[1] - corners[0])
            .cross(corners[2] - corners[0])
            .normalize_or_zero();
        slope_of(normal).map(|slope| (corners, slope))
    })
}

/// How steep a triangle with this unit normal is, as Hammer's walkable and buildable tags
/// rate it, or `None` when it is both walkable and buildable.
fn slope_of(normal: DVec3) -> Option<Slope> {
    let tag = tag_for(normal);
    if tag & TAG_WALKABLE == 0 {
        Some(Slope::TooSteep)
    } else if tag & TAG_BUILDABLE == 0 {
        Some(Slope::NotBuildable)
    } else {
        None
    }
}
