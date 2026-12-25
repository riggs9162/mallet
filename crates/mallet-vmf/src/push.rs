//! Pushing and pulling a face of a brush: the side's plane moves along its normal while
//! the other sides stay where they are, so the brush grows or shrinks on that side and
//! the faces around it get longer or shorter.

use std::fmt;

use crate::geometry::{faces_bounds, solid_faces, Face, Plane, MAP_LIMIT};
use crate::vertex::{drop_precise_vertices, plane_points};
use crate::Solid;

/// Why a face could not be pushed or pulled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushError {
    /// The brush has no side with that id, or the side's points do not span a plane.
    NoSide,
    /// The brush has displacements, which would not fit its new shape.
    Displacement,
    /// The move would leave the brush without one of its faces, or with no volume.
    Collapsed,
    /// The move would carry the brush past the map border.
    OutsideMap,
}

impl fmt::Display for PushError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoSide => "the brush has no such face",
            Self::Displacement => "a brush with displacements cannot have its faces pushed or pulled",
            Self::Collapsed => "the face cannot go further without closing the brush or one of its faces",
            Self::OutsideMap => "the face cannot go past the map border",
        })
    }
}

impl std::error::Error for PushError {}

/// The brush with the side whose id is `side` moved `distance` units along that side's
/// outward normal: out of the brush when positive, into it when negative. Only the
/// side's plane moves, and it is written through three of the face's corners as they come
/// out, so a face whose corners land on whole units is saved exactly. Every other side
/// keeps its plane, and every side keeps its texture axes, so textures stay where they are
/// in the world.
///
/// A move is refused when a side that had a face would be left without one, which stops
/// a pushed face short of the far side of the brush and a pulled face short of where
/// sloping neighbours meet, and when the brush would reach past the map border.
/// Hammer++'s `vertices_plus` is dropped from every side, as the corners it lists move.
pub fn push_side(solid: &Solid, side: u32, distance: f64) -> Result<Solid, PushError> {
    if solid.sides().any(|side| side.dispinfo().is_some()) {
        return Err(PushError::Displacement);
    }
    let mut pushed = solid.clone();
    let moved = pushed
        .sides_mut()
        .find(|candidate| candidate.id == side)
        .ok_or(PushError::NoSide)?;
    let offset = Plane::from_points(moved.plane).ok_or(PushError::NoSide)?.normal * distance;
    moved.plane = moved.plane.map(|point| point + offset);
    for side in pushed.sides_mut() {
        drop_precise_vertices(side);
    }
    let before = faced_sides(&solid_faces(solid));
    let faces = solid_faces(&pushed);
    if before.len() < 4 || faced_sides(&faces) != before {
        return Err(PushError::Collapsed);
    }
    let bounds = faces_bounds(&faces);
    if bounds.min.min_element() < -MAP_LIMIT || bounds.max.max_element() > MAP_LIMIT {
        return Err(PushError::OutsideMap);
    }
    let seated = pushed
        .sides()
        .position(|candidate| candidate.id == side)
        .and_then(|index| {
            let face = faces.iter().find(|face| face.side == index)?;
            plane_points(&face.vertices, face.plane.normal)
        });
    if let (Some(seated), Some(moved)) = (seated, pushed.sides_mut().find(|candidate| candidate.id == side)) {
        moved.plane = seated;
    }
    Ok(pushed)
}

/// The indices of the sides that these faces of a brush came from, in order.
fn faced_sides(faces: &[Face]) -> Vec<usize> {
    let mut sides: Vec<usize> = faces.iter().map(|face| face.side).collect();
    sides.sort_unstable();
    sides
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;
    use crate::build::box_solid;
    use crate::geometry::Bounds;
    use crate::primitive::{primitive_solid, Shape};
    use crate::{IdAllocator, Vmf};

    fn bounds_of(solid: &Solid) -> Bounds {
        faces_bounds(&solid_faces(solid))
    }

    fn side_facing(solid: &Solid, normal: DVec3) -> u32 {
        solid
            .sides()
            .find(|side| Plane::from_points(side.plane).is_some_and(|plane| plane.normal.dot(normal) > 0.999))
            .map(|side| side.id)
            .expect("the brush has a side facing that way")
    }

    fn cube() -> Solid {
        let mut ids = IdAllocator::for_map(&Vmf::new_map());
        box_solid(DVec3::ZERO, DVec3::splat(64.0), "DEV/DEV_MEASUREGENERIC01B", &mut ids).expect("a box")
    }

    #[test]
    fn pulling_a_face_grows_the_brush_on_that_side_only() {
        let cube = cube();
        let top = side_facing(&cube, DVec3::Z);
        let pulled = push_side(&cube, top, 32.0).expect("the top can be pulled");
        let bounds = bounds_of(&pulled);
        assert_eq!(bounds.min, DVec3::ZERO);
        assert_eq!(bounds.max, DVec3::new(64.0, 64.0, 96.0));
        assert_eq!(pulled.sides().count(), 6);
    }

    #[test]
    fn pushing_a_face_shrinks_the_brush_and_stops_at_the_far_side() {
        let cube = cube();
        let top = side_facing(&cube, DVec3::Z);
        let pushed = push_side(&cube, top, -48.0).expect("the top can be pushed in");
        assert_eq!(bounds_of(&pushed).max.z, 16.0);
        assert_eq!(push_side(&cube, top, -64.0), Err(PushError::Collapsed));
        assert_eq!(push_side(&cube, top, -128.0), Err(PushError::Collapsed));
    }

    #[test]
    fn textures_stay_where_they_are_in_the_world() {
        let cube = cube();
        let top = side_facing(&cube, DVec3::Z);
        let pulled = push_side(&cube, top, 32.0).expect("the top can be pulled");
        for (before, after) in cube.sides().zip(pulled.sides()) {
            assert_eq!(before.uaxis, after.uaxis);
            assert_eq!(before.vaxis, after.vaxis);
        }
    }

    #[test]
    fn a_face_between_sloping_neighbours_stops_where_they_meet() {
        let mut ids = IdAllocator::for_map(&Vmf::new_map());
        let wedge = primitive_solid(
            Shape::Wedge,
            DVec3::ZERO,
            DVec3::splat(64.0),
            8,
            "DEV/DEV_MEASUREGENERIC01B",
            &mut ids,
        )
        .expect("a wedge");
        let faces = solid_faces(&wedge);
        let slope = faces
            .iter()
            .find(|face| face.plane.normal.abs().max_element() < 0.999)
            .expect("a wedge has a sloping face");
        let id = wedge.sides().nth(slope.side).expect("the face has a side").id;
        let pulled = push_side(&wedge, id, 16.0).expect("the slope can be pulled out");
        assert!(crate::geometry::solid_volume(&pulled) > crate::geometry::solid_volume(&wedge));
        assert_eq!(push_side(&wedge, id, -4096.0), Err(PushError::Collapsed));
    }

    #[test]
    fn a_sloping_face_moved_onto_the_grid_is_saved_through_whole_units() {
        let mut ids = IdAllocator::for_map(&Vmf::new_map());
        let wedge = primitive_solid(
            Shape::Wedge,
            DVec3::ZERO,
            DVec3::splat(64.0),
            8,
            "DEV/DEV_MEASUREGENERIC01B",
            &mut ids,
        )
        .expect("a wedge");
        let faces = solid_faces(&wedge);
        let slope = faces
            .iter()
            .find(|face| face.plane.normal.abs().max_element() < 0.999)
            .expect("a wedge has a sloping face");
        let id = wedge.sides().nth(slope.side).expect("the face has a side").id;
        let lean = slope.plane.normal.abs().max_element();
        let pulled = push_side(&wedge, id, 32.0 * lean).expect("the slope can be pulled out");
        let moved = pulled.sides().find(|side| side.id == id).expect("the side is kept");
        for point in moved.plane {
            assert_eq!(point, point.round());
        }
        let bounds = bounds_of(&pulled);
        assert_eq!(bounds.min, bounds.min.round());
        assert_eq!(bounds.max, bounds.max.round());
    }

    #[test]
    fn a_face_does_not_leave_the_map() {
        let cube = cube();
        let top = side_facing(&cube, DVec3::Z);
        assert_eq!(push_side(&cube, top, 2.0 * MAP_LIMIT), Err(PushError::OutsideMap));
    }

    #[test]
    fn an_unknown_side_is_refused() {
        assert_eq!(push_side(&cube(), 9999, 16.0), Err(PushError::NoSide));
    }
}
