//! Fitting a displacement to a smaller face cut out of the one it was made on, as the
//! clipping tool needs when it splits a displaced brush.
//!
//! The new face lies in the old face's plane, so each vertex of its flat grid has a place
//! on the old grid. The new vertex takes the position, alpha and blend the old surface
//! has there, read from the triangle of the old surface that covers that place, so the
//! cut surface keeps the shape the old one was drawn with. Two faces cut from one
//! displacement along a shared edge read the same places along it and meet without a
//! seam.

use glam::DVec3;

use super::{Displacement, FourWayBlend, Surface, WELD};

/// How many steps of Newton's method find a point's place on a four-sided face.
const LOCATE_STEPS: usize = 16;
/// Corners whose turn is smaller than this, as the sine of the angle, lie on a straight
/// edge and are not corners.
const STRAIGHT: f64 = 1e-6;

/// The corners of a convex polygon: its points without the ones that repeat the point
/// before them or lie on a straight line between their neighbours.
pub fn polygon_corners(polygon: &[DVec3]) -> Vec<DVec3> {
    let mut points: Vec<DVec3> = Vec::with_capacity(polygon.len());
    for point in polygon {
        if points.last().is_none_or(|last| last.distance(*point) > WELD) {
            points.push(*point);
        }
    }
    while points.len() > 1 && points[0].distance(points[points.len() - 1]) <= WELD {
        points.pop();
    }
    let mut changed = true;
    while changed && points.len() > 3 {
        changed = false;
        for index in 0..points.len() {
            let before = points[(index + points.len() - 1) % points.len()];
            let after = points[(index + 1) % points.len()];
            let (a, b) = (points[index] - before, after - points[index]);
            if a.cross(b).length() <= STRAIGHT * a.length() * b.length() {
                points.remove(index);
                changed = true;
                break;
            }
        }
    }
    points
}

/// Whether two polygons have the same corners, in any order and winding.
pub fn same_corners(a: &[DVec3], b: &[DVec3]) -> bool {
    let (a, b) = (polygon_corners(a), polygon_corners(b));
    a.len() == b.len() && a.iter().all(|corner| b.iter().any(|other| other.distance(*corner) <= WELD))
}

/// `displacement`, which makes `surface` on its old face, fitted at `power` to a face with
/// this polygon and outward normal that lies inside the old one, or is the old one. The
/// new displacement keeps the flags, elevation and unknown keys; its vertices take the
/// positions, alphas and four-texture blend the old surface has at their places, with no
/// Subdivide offsets. Its rows start at the corner nearest the old start. `None` unless
/// the polygon has four corners.
pub fn resample(
    displacement: &Displacement,
    surface: &Surface,
    polygon: &[DVec3],
    normal: DVec3,
    power: u32,
) -> Option<Displacement> {
    let corners = polygon_corners(polygon);
    if corners.len() != 4 {
        return None;
    }
    let start = corners
        .iter()
        .copied()
        .min_by(|a, b| a.distance_squared(displacement.start).total_cmp(&b.distance_squared(displacement.start)))?;
    let mut fitted = Displacement::new(power, start, normal);
    fitted.flags = displacement.flags;
    fitted.elevation = displacement.elevation;
    fitted.extra.clone_from(&displacement.extra);
    let mut target = Surface::new(&fitted, &corners, normal)?;
    let count = target.flat.len();
    let mut blend = displacement.multiblend.as_ref().map(|_| FourWayBlend::new(count));
    for index in 0..count {
        let weights = surface.weights_at(target.flat[index]);
        let position = weights.iter().map(|(at, weight)| surface.positions[*at] * *weight).sum();
        fitted.move_vertex(&target, index, position);
        fitted.alphas[index] = weights
            .iter()
            .map(|(at, weight)| displacement.alphas.get(*at).copied().unwrap_or(0.0) * weight)
            .sum();
        if let (Some(blend), Some(old)) = (blend.as_mut(), displacement.multiblend.as_ref()) {
            blend.weights[index] = mix_quads(&old.weights, &weights);
            blend.alphas[index] = mix_quads(&old.alphas, &weights);
            for (colors, old_colors) in blend.colors.iter_mut().zip(&old.colors) {
                colors[index] = weights
                    .iter()
                    .map(|(at, weight)| old_colors.get(*at).copied().unwrap_or(DVec3::ONE) * *weight)
                    .sum();
            }
        }
    }
    fitted.multiblend = blend;
    target.refresh(&fitted);
    fitted.update_tags(&target);
    Some(fitted)
}

/// The weighted sum of four numbers kept per vertex.
fn mix_quads(values: &[[f64; 4]], weights: &[(usize, f64); 3]) -> [f64; 4] {
    let mut mixed = [0.0; 4];
    for (at, weight) in weights {
        let value = values.get(*at).copied().unwrap_or_default();
        for (into, part) in mixed.iter_mut().zip(value) {
            *into += part * weight;
        }
    }
    mixed
}

impl Surface {
    /// Where a point on the flat face lies on the grid, as a fractional row and column,
    /// kept inside the grid.
    pub fn grid_place(&self, point: DVec3) -> (f64, f64) {
        let [first, second, third, fourth] = self.corners;
        let at = |along: f64, across: f64| {
            let left = first.lerp(second, along);
            let right = fourth.lerp(third, along);
            left.lerp(right, across)
        };
        let (mut along, mut across) = (0.5, 0.5);
        for _ in 0..LOCATE_STEPS {
            let miss = at(along, across) - point;
            let d_along = (second - first).lerp(third - fourth, across);
            let d_across = (fourth - first).lerp(third - second, along);
            let (aa, ab, bb) = (d_along.dot(d_along), d_along.dot(d_across), d_across.dot(d_across));
            let determinant = aa * bb - ab * ab;
            if determinant.abs() < 1e-12 {
                break;
            }
            let (ra, rb) = (d_along.dot(miss), d_across.dot(miss));
            along -= (bb * ra - ab * rb) / determinant;
            across -= (aa * rb - ab * ra) / determinant;
        }
        let last = (self.size - 1) as f64;
        ((along * last).clamp(0.0, last), (across * last).clamp(0.0, last))
    }

    /// The three vertices of the triangle that covers a point on the flat face, each with
    /// its share of the point, following the diagonals [`Surface::triangles`] draws.
    pub fn weights_at(&self, point: DVec3) -> [(usize, f64); 3] {
        let (row, column) = self.grid_place(point);
        let last = self.size - 1;
        let (r, c) = ((row.floor() as usize).min(last - 1), (column.floor() as usize).min(last - 1));
        let (fr, fc) = (row - r as f64, column - c as f64);
        let corner = self.index(r, c);
        let (across, up) = (corner + 1, corner + self.size);
        let diagonal = up + 1;
        if corner % 2 == 1 {
            if fr + fc <= 1.0 {
                [(corner, 1.0 - fr - fc), (across, fc), (up, fr)]
            } else {
                [(diagonal, fr + fc - 1.0), (up, 1.0 - fc), (across, 1.0 - fr)]
            }
        } else if fc >= fr {
            [(corner, 1.0 - fc), (across, fc - fr), (diagonal, fr)]
        } else {
            [(corner, 1.0 - fr), (up, fr - fc), (diagonal, fc)]
        }
    }
}
