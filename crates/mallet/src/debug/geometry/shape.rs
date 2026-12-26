//! The arithmetic behind the geometry overlays: polygons, corners, the grid and texture
//! axes.

use glam::DVec3;
use mallet_vmf::vertex::WELD_DISTANCE;
use mallet_vmf::TexAxis;

use crate::scene::WireMesh;

/// How far a corner may be off a grid line or a whole unit and still count as on it, half
/// the last decimal place the coordinates are shown with.
const ON_GRID: f64 = 0.000_5;

/// How a corner sits on the grid, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Seat {
    OnGrid,
    /// On whole units but not on the grid.
    OffGrid,
    /// Neither on the grid nor on whole units.
    OffUnits,
}

/// How a point sits on a grid of `grid` units.
pub fn seat(point: DVec3, grid: f64) -> Seat {
    let on = |step: f64| {
        point
            .to_array()
            .iter()
            .all(|value| (value - (value / step).round() * step).abs() <= ON_GRID)
    };
    if grid > 0.0 && on(grid) {
        Seat::OnGrid
    } else if on(1.0) {
        Seat::OffGrid
    } else {
        Seat::OffUnits
    }
}

/// The mean of a polygon's corners.
pub fn middle(points: &[DVec3]) -> DVec3 {
    points.iter().copied().sum::<DVec3>() / points.len().max(1) as f64
}

/// A vector square to a polygon, twice as long as its area.
fn area_vector(points: &[DVec3]) -> DVec3 {
    let Some(&first) = points.first() else {
        return DVec3::ZERO;
    };
    points
        .windows(2)
        .map(|pair| (pair[0] - first).cross(pair[1] - first))
        .sum()
}

/// The area of a flat polygon.
pub fn area(points: &[DVec3]) -> f64 {
    area_vector(points).length() * 0.5
}

/// The outward normal of a polygon whose corners were moved from `before`, where its
/// normal was `normal`.
pub fn moved_normal(before: &[DVec3], after: &[DVec3], normal: DVec3) -> DVec3 {
    let turned = area_vector(after) * area_vector(before).dot(normal).signum();
    turned.try_normalize().unwrap_or(normal)
}

/// A polygon's sides as pairs of corners.
pub fn sides(points: &[DVec3]) -> impl Iterator<Item = [DVec3; 2]> + '_ {
    (0..points.len()).map(|index| [points[index], points[(index + 1) % points.len()]])
}

/// How wide a convex polygon is where it is narrowest: the smallest distance between a
/// side and the corner farthest from it.
pub fn width(points: &[DVec3]) -> f64 {
    sides(points)
        .filter_map(|[a, b]| {
            let along = (b - a).try_normalize()?;
            let reach = points.iter().map(|point| (*point - a).reject_from_normalized(along).length());
            Some(reach.fold(0.0, f64::max))
        })
        .reduce(f64::min)
        .unwrap_or(0.0)
}

/// How far a point in a convex polygon's plane is outside it; zero or less inside.
pub fn outside(points: &[DVec3], point: DVec3) -> f64 {
    let middle = middle(points);
    sides(points)
        .filter_map(|[a, b]| {
            let along = (b - a).try_normalize()?;
            let out = (a - middle).reject_from_normalized(along).try_normalize()?;
            Some((point - a).dot(out))
        })
        .reduce(f64::max)
        .unwrap_or(f64::INFINITY)
}

/// A polygon without the corners that repeat the one before them.
pub fn welded(points: &[DVec3]) -> Vec<DVec3> {
    let mut out: Vec<DVec3> = Vec::with_capacity(points.len());
    for &point in points {
        if out.last().is_none_or(|last| last.distance(point) >= WELD_DISTANCE) {
            out.push(point);
        }
    }
    while out.len() > 1 && out[0].distance(out[out.len() - 1]) < WELD_DISTANCE {
        out.pop();
    }
    out
}

/// The number of `point` in `corners`, added at the end when it is new.
fn corner_number(corners: &mut Vec<DVec3>, point: DVec3) -> usize {
    let known = corners.iter().position(|corner| corner.distance(point) < WELD_DISTANCE);
    known.unwrap_or_else(|| {
        corners.push(point);
        corners.len() - 1
    })
}

/// The corners of a brush, each once, in the order its faces meet them, and the numbers of
/// each face's corners. The overlay and the inspector number them alike.
pub fn corners(mesh: &WireMesh) -> (Vec<DVec3>, Vec<Vec<usize>>) {
    let mut corners = Vec::new();
    let faces = mesh
        .faces
        .iter()
        .map(|face| face.vertices.iter().map(|&vertex| corner_number(&mut corners, vertex)).collect())
        .collect();
    (corners, faces)
}

/// The direction a texture coordinate grows in along a face, or `None` when its axis is
/// square to the face or has no scale, which smears the texture into lines.
pub fn along_face(axis: &TexAxis, normal: DVec3) -> Option<DVec3> {
    let flat = axis.axis.reject_from_normalized(normal);
    let direction = (flat.length() > 1e-3).then(|| flat.normalize())?;
    (axis.scale != 0.0).then(|| direction * axis.scale.signum())
}

/// A number with at most three decimals and no zeros at the end.
pub fn number(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    format!("{}", if rounded == 0.0 { 0.0 } else { rounded })
}

/// A point or direction as three numbers.
pub fn triple(point: DVec3) -> String {
    format!("{} {} {}", number(point.x), number(point.y), number(point.z))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(width: f64, height: f64) -> Vec<DVec3> {
        vec![
            DVec3::ZERO,
            DVec3::new(0.0, height, 0.0),
            DVec3::new(width, height, 0.0),
            DVec3::new(width, 0.0, 0.0),
        ]
    }

    #[test]
    fn corners_are_told_apart_by_the_grid() {
        assert_eq!(seat(DVec3::new(-64.0, 32.0, 0.0), 32.0), Seat::OnGrid);
        assert_eq!(seat(DVec3::new(-64.0, 33.0, 0.0), 32.0), Seat::OffGrid);
        assert_eq!(seat(DVec3::new(-64.0, 32.5, 0.0), 32.0), Seat::OffUnits);
        assert_eq!(seat(DVec3::new(-64.0, 32.5, 0.0), 0.5), Seat::OnGrid);
        assert_eq!(seat(DVec3::new(3.0, 0.0, 0.0), 0.0), Seat::OffGrid);
    }

    #[test]
    fn polygons_are_measured() {
        let face = rectangle(64.0, 0.125);
        assert!((area(&face) - 8.0).abs() < 1e-9);
        assert!((width(&face) - 0.125).abs() < 1e-9);
        assert_eq!(middle(&face), DVec3::new(32.0, 0.0625, 0.0));
        assert_eq!(width(&[DVec3::ZERO; 3]), 0.0);
    }

    #[test]
    fn points_are_inside_or_outside_a_polygon() {
        let face = rectangle(64.0, 32.0);
        assert!(outside(&face, DVec3::new(10.0, 10.0, 0.0)) < 0.0);
        assert!(outside(&face, DVec3::new(64.0, 32.0, 0.0)).abs() < 1e-9);
        assert!((outside(&face, DVec3::new(70.0, 10.0, 0.0)) - 6.0).abs() < 1e-9);
    }

    #[test]
    fn repeated_corners_are_dropped() {
        let mut face = rectangle(8.0, 8.0);
        face.insert(1, DVec3::new(0.0, 0.001, 0.0));
        face.push(DVec3::new(0.001, 0.0, 0.0));
        assert_eq!(welded(&face), rectangle(8.0, 8.0));
    }

    #[test]
    fn normals_follow_a_mirrored_face() {
        let face = rectangle(8.0, 8.0);
        let up: Vec<DVec3> = face.iter().map(|point| *point + DVec3::X).collect();
        assert_eq!(moved_normal(&face, &up, DVec3::NEG_Z), DVec3::NEG_Z);
        let turned: Vec<DVec3> = face.iter().map(|point| DVec3::new(point.x, 0.0, point.y)).collect();
        assert_eq!(moved_normal(&face, &turned, DVec3::NEG_Z), DVec3::Y);
    }

    #[test]
    fn texture_directions_lie_on_the_face() {
        let axis = |axis, scale| TexAxis { axis, offset: 0.0, scale };
        assert_eq!(along_face(&axis(DVec3::X, 0.25), DVec3::Z), Some(DVec3::X));
        assert_eq!(along_face(&axis(DVec3::X, -0.25), DVec3::Z), Some(DVec3::NEG_X));
        assert_eq!(along_face(&axis(DVec3::Z, 0.25), DVec3::Z), None);
        assert_eq!(along_face(&axis(DVec3::X, 0.0), DVec3::Z), None);
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!(number(0.25), "0.25");
        assert_eq!(number(-0.000_01), "0");
        assert_eq!(triple(DVec3::new(1.0, -2.5, 1.0 / 3.0)), "1 -2.5 0.333");
    }
}
