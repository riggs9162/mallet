//! The Walkable Displacement Triangles view on the window's side: tints, over a 3D viewport,
//! the displacement triangles a player cannot walk on, as Hammer's walkable and buildable
//! tags rate them.

use eframe::egui::{self, Color32, Mesh, Rect};
use glam::DVec3;

use crate::editor::walkable::{Slope, SlopeTriangle};
use crate::view3d::Camera3D;

/// How far from the camera a triangle can be and still be tinted, in units.
const MAX_DISTANCE: f64 = 8192.0;

/// Tints the displacement triangles in `triangles` that the camera can see in the viewport
/// `rect`: translucent red where a triangle is too steep to walk on, translucent yellow where
/// it is walkable but too steep to build on. Triangles facing away from the camera, further
/// than `MAX_DISTANCE`, or with a corner that does not project are left out. The rest are
/// drawn as one mesh.
pub(super) fn draw_walkable_triangles(
    painter: &egui::Painter,
    camera: &Camera3D,
    rect: Rect,
    triangles: &[SlopeTriangle],
) {
    let too_steep = Color32::from_rgba_unmultiplied(255, 40, 40, 90);
    let not_buildable = Color32::from_rgba_unmultiplied(255, 210, 0, 70);
    let mut mesh = Mesh::default();
    for (corners, slope) in triangles {
        let offset = triangle_centre(corners) - camera.position;
        if offset.length() > MAX_DISTANCE {
            continue;
        }
        let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
        if normal.dot(offset) >= 0.0 {
            continue;
        }
        let [Some(a), Some(b), Some(c)] = corners.map(|corner| camera.project(rect, corner)) else {
            continue;
        };
        let color = match slope {
            Slope::TooSteep => too_steep,
            Slope::NotBuildable => not_buildable,
        };
        let first = mesh.vertices.len() as u32;
        mesh.colored_vertex(a, color);
        mesh.colored_vertex(b, color);
        mesh.colored_vertex(c, color);
        mesh.add_triangle(first, first + 1, first + 2);
    }
    if !mesh.is_empty() {
        painter.add(mesh);
    }
}

/// The point halfway between a triangle's three corners.
fn triangle_centre(corners: &[DVec3; 3]) -> DVec3 {
    (corners[0] + corners[1] + corners[2]) / 3.0
}
