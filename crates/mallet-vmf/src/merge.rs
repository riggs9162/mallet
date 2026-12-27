//! Merging brushes into one: exactly, when together they already fill a convex shape, or
//! as the convex hull around them, the shape a convex collision model would give them.
//!
//! An exact merge is built from the sides of the brushes that lie on the outside of the
//! whole set, so every face keeps its material, texture alignment and plane points. It
//! counts as exact only when the brushes cover every bit of the shape those sides enclose.

use std::collections::HashMap;
use std::fmt;

use glam::DVec3;

use crate::build::{new_side, plane_points};
use crate::carve::{volume, Carver};
use crate::geometry::{faces_bounds, solid_faces, Bounds, Face, Plane};
use crate::hull::convex_hull;
use crate::texture::face_axes;
use crate::{IdAllocator, Side, Solid, SolidItem};

/// The most sides the convex hull of brushes that do not merge exactly gets; rounded
/// shapes are flattened to fit.
pub const MAX_HULL_SIDES: usize = 64;

/// How far a point may lie in front of a side's plane and still count as on or behind it.
const PLANE_REACH: f64 = 0.02;

/// How closely two normals must agree for their planes to be the same.
const SAME_DIRECTION: f64 = 1.0 - 1.0e-6;

/// Cubic units of the merged shape the brushes may leave uncovered and still merge
/// exactly, so rounding in their plane points does not stop a merge.
const MIN_GAP_VOLUME: f64 = 1.0;

/// The share of the merged shape's volume the brushes may leave uncovered, for large
/// brushes whose rounding adds up to more than [`MIN_GAP_VOLUME`].
const GAP_SHARE: f64 = 1.0e-6;

/// Why brushes could not be merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeError {
    /// Merging needs at least two brushes.
    TooFew,
    /// A brush has displacements, which merging would destroy.
    Displacement,
    /// A brush's planes do not enclose a volume.
    Invalid,
    /// The brushes do not fill a convex shape together.
    NotConvex,
    /// No two of the brushes fill a convex shape together.
    NothingFits,
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooFew => "select two or more brushes to merge",
            Self::Displacement => "brushes with displacements cannot be merged",
            Self::Invalid => "one of the brushes has a gap or no thickness; Map > Check for Problems can find it",
            Self::NotConvex => "the brushes do not form a convex shape together",
            Self::NothingFits => "none of the brushes form a convex shape together",
        })
    }
}

/// A brush made from several.
#[derive(Clone, Debug)]
pub struct Merged {
    /// The new brush, with a fresh id.
    pub solid: Solid,
    /// Cubic units of space the new brush fills that none of the old ones did: zero, or
    /// next to it, for an exact merge.
    pub added: f64,
}

/// Merges `solids` into one brush.
///
/// When together they fill a convex shape, the brush is exactly that shape. Its sides are
/// the old brushes' outer sides, keeping their ids, materials and texture alignment;
/// sides lying in one plane become the side with the largest face. Keys and blocks other
/// than sides, such as the editor block with its group and VisGroups, come from the first
/// brush. Otherwise, with `hull`, the brush is the convex hull of all their corners, with
/// at most [`MAX_HULL_SIDES`] sides: the old outer sides where they lie on it, and new
/// sides with the material most of the old sides use across the gaps. Without `hull` such
/// brushes give [`MergeError::NotConvex`].
pub fn merge_solids(solids: &[Solid], hull: bool, ids: &mut IdAllocator) -> Result<Merged, MergeError> {
    let shapes = shapes(solids)?;
    let points: Vec<DVec3> = shapes
        .iter()
        .flatten()
        .flat_map(|face| face.vertices.iter().copied())
        .collect();
    let outer = outer_sides(solids, &shapes, &points);
    let mut scratch = ids.clone();
    let exact = assemble(&solids[0], outer.iter().map(|(_, side)| side.clone()).collect(), &mut scratch);
    if let Some(solid) = exact {
        if uncovered(&solid, solids, &scratch) <= gap_allowance(&solid) {
            *ids = scratch;
            return Ok(Merged { solid, added: 0.0 });
        }
    }
    if !hull {
        return Err(MergeError::NotConvex);
    }
    let shell = convex_hull(&points).ok_or(MergeError::Invalid)?;
    let material = main_material(solids);
    let center = shell.center();
    let mut sides: Vec<Side> = outer.iter().map(|(_, side)| side.clone()).collect();
    for plane in shell.brush_planes(MAX_HULL_SIDES) {
        if outer.iter().any(|(existing, _)| same_plane(existing, &plane)) {
            continue;
        }
        let (u, v) = face_axes(plane.normal);
        sides.push(new_side(ids.side(), plane_points(&plane, center), &material, u, v));
    }
    let solid = assemble(&solids[0], sides, ids).ok_or(MergeError::Invalid)?;
    let added = uncovered(&solid, solids, ids);
    Ok(Merged { solid, added })
}

/// Merges as many of `solids` as merge exactly, leaving the rest alone: all of them when
/// they fill a convex shape together, otherwise any two brushes, or brushes already
/// merged, that do, again and again until no more do.
///
/// Returns each merged brush with the indices into `solids` of the brushes it replaces,
/// in their order there. Brushes that merge with nothing are left out.
pub fn merge_parts(solids: &[Solid], ids: &mut IdAllocator) -> Result<Vec<(Vec<usize>, Merged)>, MergeError> {
    match merge_solids(solids, false, ids) {
        Ok(merged) => return Ok(vec![((0..solids.len()).collect(), merged)]),
        Err(MergeError::NotConvex) => {}
        Err(error) => return Err(error),
    }
    let mut groups: Vec<(Vec<usize>, Solid, Bounds)> = solids
        .iter()
        .enumerate()
        .map(|(index, solid)| (vec![index], solid.clone(), faces_bounds(&solid_faces(solid))))
        .collect();
    while let Some((first, second, merged)) = first_pair(&groups, ids) {
        let (members, _, _) = groups.remove(second);
        let bounds = faces_bounds(&solid_faces(&merged));
        let group = &mut groups[first];
        group.0.extend(members);
        group.0.sort_unstable();
        group.1 = merged;
        group.2 = bounds;
    }
    let merged: Vec<(Vec<usize>, Merged)> = groups
        .into_iter()
        .filter(|(members, _, _)| members.len() > 1)
        .map(|(members, solid, _)| (members, Merged { solid, added: 0.0 }))
        .collect();
    if merged.is_empty() {
        return Err(MergeError::NothingFits);
    }
    Ok(merged)
}

/// Where each side of `sources` went in `merged`, for lists of side ids such as an
/// overlay's `sides`: a side the merged brush kept is left out, a side that lay in the
/// same plane as one of its sides maps to that side, and a side that ended up inside it
/// maps to nothing.
pub fn side_remap(sources: &[Solid], merged: &Solid) -> HashMap<u32, Vec<u32>> {
    let kept: Vec<(u32, Plane)> = merged
        .sides()
        .filter_map(|side| Some((side.id, Plane::from_points(side.plane)?)))
        .collect();
    let mut faces = HashMap::new();
    for side in sources.iter().flat_map(Solid::sides) {
        if kept.iter().any(|(id, _)| *id == side.id) {
            continue;
        }
        let plane = Plane::from_points(side.plane);
        let target = kept
            .iter()
            .find(|(_, other)| plane.is_some_and(|plane| same_plane(&plane, other)))
            .map(|(id, _)| *id);
        faces.insert(side.id, target.into_iter().collect());
    }
    faces
}

/// The faces of each brush, after checking there are at least two brushes, that none has
/// displacements and that each is closed.
fn shapes(solids: &[Solid]) -> Result<Vec<Vec<Face>>, MergeError> {
    if solids.len() < 2 {
        return Err(MergeError::TooFew);
    }
    if solids.iter().flat_map(Solid::sides).any(|side| side.dispinfo().is_some()) {
        return Err(MergeError::Displacement);
    }
    solids
        .iter()
        .map(|solid| {
            let faces = solid_faces(solid);
            if faces.len() < 4 {
                Err(MergeError::Invalid)
            } else {
                Ok(faces)
            }
        })
        .collect()
}

/// The sides of the brushes with every one of `points` on or behind them, one per plane:
/// the side with the largest face where several share a plane.
fn outer_sides(solids: &[Solid], shapes: &[Vec<Face>], points: &[DVec3]) -> Vec<(Plane, Side)> {
    let mut outer: Vec<(Plane, Side, f64)> = Vec::new();
    for (solid, faces) in solids.iter().zip(shapes) {
        let sides: Vec<&Side> = solid.sides().collect();
        for face in faces {
            if points.iter().any(|point| face.plane.distance(*point) > PLANE_REACH) {
                continue;
            }
            let area = polygon_area(&face.vertices);
            let side = sides[face.side];
            match outer.iter_mut().find(|(plane, _, _)| same_plane(plane, &face.plane)) {
                Some(existing) if existing.2 < area => *existing = (face.plane, side.clone(), area),
                Some(_) => {}
                None => outer.push((face.plane, side.clone(), area)),
            }
        }
    }
    outer.into_iter().map(|(plane, side, _)| (plane, side)).collect()
}

/// A brush with `sides`, a fresh id and every key and block of `template` other than its
/// sides, without the sides that end up with no face and without the corners Hammer++
/// saved for the old brushes. `None` when the sides do not enclose a volume.
fn assemble(template: &Solid, sides: Vec<Side>, ids: &mut IdAllocator) -> Option<Solid> {
    let first_side = template
        .items
        .iter()
        .position(|item| matches!(item, SolidItem::Side(_)))
        .unwrap_or(template.items.len());
    let mut items: Vec<SolidItem> = template.items[..first_side]
        .iter()
        .filter(|item| !matches!(item, SolidItem::Side(_)))
        .cloned()
        .collect();
    items.extend(sides.into_iter().map(|side| SolidItem::Side(Box::new(side))));
    items.extend(
        template.items[first_side..]
            .iter()
            .filter(|item| !matches!(item, SolidItem::Side(_)))
            .cloned(),
    );
    let mut solid = Solid { items };
    solid.drop_saved_corners();
    let faces = solid_faces(&solid);
    if faces.len() < 4 {
        return None;
    }
    let mut side_index = 0;
    solid.items.retain(|item| {
        if !matches!(item, SolidItem::Side(_)) {
            return true;
        }
        let keep = faces.iter().any(|face| face.side == side_index);
        side_index += 1;
        keep
    });
    solid.set_id(ids.object());
    Some(solid)
}

/// Cubic units of `shape` that none of `solids` fills.
fn uncovered(shape: &Solid, solids: &[Solid], ids: &IdAllocator) -> f64 {
    let mut scratch = ids.clone();
    let mut pieces = vec![shape.clone()];
    for solid in solids {
        let Some(carver) = Carver::new(solid) else { continue };
        pieces = pieces
            .into_iter()
            .flat_map(|piece| match carver.carve(&piece, &mut scratch) {
                Ok(Some(rest)) => rest,
                _ => vec![piece],
            })
            .collect();
        if pieces.is_empty() {
            return 0.0;
        }
    }
    pieces.iter().map(volume).sum()
}

/// Cubic units a merged brush may have uncovered and still count as exact.
fn gap_allowance(solid: &Solid) -> f64 {
    MIN_GAP_VOLUME.max(volume(solid) * GAP_SHARE)
}

/// The first two groups, in order, whose brushes touch and merge exactly, with the brush
/// they merge into.
fn first_pair(groups: &[(Vec<usize>, Solid, Bounds)], ids: &mut IdAllocator) -> Option<(usize, usize, Solid)> {
    for first in 0..groups.len() {
        for second in first + 1..groups.len() {
            if !touching(&groups[first].2, &groups[second].2) {
                continue;
            }
            let pair = [groups[first].1.clone(), groups[second].1.clone()];
            if let Ok(merged) = merge_solids(&pair, false, ids) {
                return Some((first, second, merged.solid));
            }
        }
    }
    None
}

/// Whether two boxes overlap or touch.
fn touching(a: &Bounds, b: &Bounds) -> bool {
    (a.min - DVec3::splat(PLANE_REACH)).cmple(b.max).all() && (b.min - DVec3::splat(PLANE_REACH)).cmple(a.max).all()
}

/// Whether two planes are the same, facing the same way.
fn same_plane(a: &Plane, b: &Plane) -> bool {
    a.normal.dot(b.normal) >= SAME_DIRECTION && (a.dist - b.dist).abs() <= PLANE_REACH
}

/// The area of a flat convex polygon.
fn polygon_area(points: &[DVec3]) -> f64 {
    let Some(&first) = points.first() else { return 0.0 };
    points
        .windows(2)
        .skip(1)
        .map(|pair| (pair[0] - first).cross(pair[1] - first))
        .sum::<DVec3>()
        .length()
        * 0.5
}

/// The material most sides of the brushes use, the first of them on a tie.
fn main_material(solids: &[Solid]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for side in solids.iter().flat_map(Solid::sides) {
        match counts.iter_mut().find(|(material, _)| material.eq_ignore_ascii_case(&side.material)) {
            Some(entry) => entry.1 += 1,
            None => counts.push((side.material.as_str(), 1)),
        }
    }
    let mut best = counts.first().copied().unwrap_or(("TOOLS/TOOLSNODRAW", 0));
    for entry in &counts {
        if entry.1 > best.1 {
            best = *entry;
        }
    }
    best.0.to_owned()
}
