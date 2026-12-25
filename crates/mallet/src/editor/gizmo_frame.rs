//! The axes the 3D gizmo works along in its local space: those of the selection itself.
//!
//! A point entity has its `angles`. A brush stores no direction of its own, so its axes
//! are read off its faces: the three directions square to each other that the most of
//! its surface faces, which for a box that has been turned are the box's own. Several
//! selected objects share axes only when they all agree; otherwise the gizmo falls back
//! on the world's.
//!
//! Axes are named for the world axis they point most along, and point its way, so the
//! gizmo's red arm stays the one nearest X however the selection was made.

use std::collections::BTreeMap;

use glam::{DMat3, DVec3};
use mallet_vmf::geometry::Bounds;
use mallet_vmf::parse_vec3;
use mallet_vmf::transform::angles_matrix;

use super::Editor;
use crate::scene::{Owner, SceneFace, WireMesh};
use crate::transform::GizmoSpace;

/// The least two unit directions' dot product can be for them to count as the same.
const SAME: f64 = 1.0 - 1e-6;
/// The most two unit directions' dot product can be for them to count as square.
const SQUARE: f64 = 1e-4;

/// The area of a convex polygon.
fn area(vertices: &[DVec3]) -> f64 {
    let Some((first, rest)) = vertices.split_first() else {
        return 0.0;
    };
    rest.windows(2)
        .map(|pair| (pair[0] - first).cross(pair[1] - first))
        .sum::<DVec3>()
        .length()
        * 0.5
}

/// How near a set of axes is to the world's: the sum of each axis's largest part.
fn levelness(axes: &DMat3) -> f64 {
    (0..3).map(|axis| axes.col(axis).abs().max_element()).sum()
}

/// The same three axes named and pointed by the world axes they are nearest: the one
/// most along X first and pointing towards +X, and so on. Axes that differ only in which
/// is called which, or which way one points, come out equal.
pub(crate) fn named_by_world(axes: DMat3) -> DMat3 {
    let mut columns = [DVec3::ZERO; 3];
    let mut free = [true; 3];
    for _ in 0..3 {
        let mut best = (0, 0, -1.0);
        for from in (0..3).filter(|from| free[*from]) {
            for to in (0..3).filter(|to| columns[*to] == DVec3::ZERO) {
                let along = axes.col(from)[to].abs();
                if along > best.2 {
                    best = (from, to, along);
                }
            }
        }
        let (from, to, _) = best;
        free[from] = false;
        let column = axes.col(from);
        columns[to] = if column[to] < 0.0 { -column } else { column };
    }
    let named = DMat3::from_cols(columns[0], columns[1], columns[2]);
    if named.determinant() >= 0.0 {
        return named;
    }
    let weakest = (0..3)
        .min_by(|a, b| columns[*a][*a].abs().total_cmp(&columns[*b][*b].abs()))
        .unwrap_or(2);
    columns[weakest] = -columns[weakest];
    DMat3::from_cols(columns[0], columns[1], columns[2])
}

/// Whether two sets of axes from [`named_by_world`] are the same.
fn agree(a: &DMat3, b: &DMat3) -> bool {
    (0..3).all(|axis| a.col(axis).dot(b.col(axis)) >= SAME)
}

/// The axes of a brush, read off its faces: the three directions square to each other
/// that the most of its surface faces, and among equals the ones nearest the world's.
/// `None` when no two of its faces are square to each other.
pub(crate) fn brush_axes<'a>(faces: impl Iterator<Item = &'a SceneFace>) -> Option<DMat3> {
    let mut directions: Vec<(DVec3, f64)> = Vec::new();
    for face in faces.filter(|face| !face.decal) {
        let size = area(&face.vertices);
        match directions
            .iter_mut()
            .find(|(normal, _)| normal.dot(face.normal).abs() >= SAME)
        {
            Some((_, total)) => *total += size,
            None => directions.push((face.normal, size)),
        }
    }
    let covered = |along: DVec3| {
        directions
            .iter()
            .find(|(normal, _)| normal.dot(along).abs() >= SAME)
            .map_or(0.0, |(_, size)| *size)
    };
    let mut best: Option<(f64, f64, DMat3)> = None;
    for (index, (first, first_size)) in directions.iter().enumerate() {
        for (second, second_size) in &directions[index + 1..] {
            if first.dot(*second).abs() > SQUARE {
                continue;
            }
            let second = (*second - *first * first.dot(*second)).normalize();
            let third = first.cross(second);
            let axes = named_by_world(DMat3::from_cols(*first, second, third));
            let surface = first_size + second_size + covered(third);
            let level = levelness(&axes);
            let better = best.is_none_or(|(most, nearest, _)| {
                surface > most * (1.0 + 1e-9) || (surface >= most * (1.0 - 1e-9) && level > nearest)
            });
            if better {
                best = Some((surface, level, axes));
            }
        }
    }
    best.map(|(_, _, axes)| axes)
}

impl Editor {
    /// The axes the 3D gizmo works along, as columns: the world's in world space, and
    /// in local space the selection's own when it has any (see the module's
    /// description), which are the world's again when its objects do not agree.
    pub fn gizmo_axes(&self) -> DMat3 {
        if self.config.transform.gizmo_space == GizmoSpace::World {
            return DMat3::IDENTITY;
        }
        self.selection_axes().unwrap_or(DMat3::IDENTITY)
    }

    /// The axes every selected object shares. `None` when two of them differ, when one
    /// has none, or when nothing is selected.
    fn selection_axes(&self) -> Option<DMat3> {
        let vmf = &self.document.as_ref()?.vmf;
        let mut shared: Option<DMat3> = None;
        let mut join = |axes: DMat3| match &shared {
            Some(known) => agree(known, &axes),
            None => {
                shared = Some(axes);
                true
            }
        };
        let turned: BTreeMap<u32, DMat3> = vmf
            .entities()
            .filter(|entity| entity.solids().next().is_none())
            .filter_map(|entity| Some((entity.id()?, entity)))
            .filter(|(id, _)| self.selection.contains(&Owner::Entity(*id)))
            .map(|(id, entity)| {
                let angles = entity.get("angles").and_then(parse_vec3).unwrap_or(DVec3::ZERO);
                (id, named_by_world(angles_matrix(angles)))
            })
            .collect();
        for mesh in self.scene.meshes.iter().filter(|mesh| mesh.selected && !mesh.instanced) {
            let axes = match (mesh.origin, mesh.owner) {
                (Some(_), Some(Owner::Entity(id))) => *turned.get(&id)?,
                _ => brush_axes(mesh.faces.iter())?,
            };
            if !join(axes) {
                return None;
            }
        }
        shared
    }

    /// The box around the selection along `axes`, in their coordinates: what the gizmo's
    /// resize handles sit on and its scale cubes measure. Along the world's axes it is
    /// the selection's bounds. Brushes are measured by their corners and everything else
    /// by its outline, which for a prop is its model's own box, turned with it.
    pub fn selection_extent(&self, axes: DMat3) -> Bounds {
        if axes == DMat3::IDENTITY {
            return self.scene.selection_bounds();
        }
        let to_axes = axes.transpose();
        let mut extent = Bounds::EMPTY;
        for mesh in self.scene.meshes.iter().filter(|mesh| mesh.selected) {
            if is_brush(mesh) {
                for vertex in mesh.faces.iter().flat_map(|face| &face.vertices) {
                    extent.add_point(to_axes * *vertex);
                }
            } else if mesh.edges.is_empty() {
                for corner in box_corners(&mesh.geometry_bounds) {
                    extent.add_point(to_axes * corner);
                }
            } else {
                for end in mesh.edges.iter().flatten() {
                    extent.add_point(to_axes * *end);
                }
            }
        }
        extent
    }
}

/// The eight corners of a box.
fn box_corners(bounds: &Bounds) -> impl Iterator<Item = DVec3> + '_ {
    (0..8).map(|corner| {
        let pick = |bit: usize, axis: usize| {
            if corner & bit == 0 {
                bounds.min[axis]
            } else {
                bounds.max[axis]
            }
        };
        DVec3::new(pick(1, 0), pick(2, 1), pick(4, 2))
    })
}

/// Whether a mesh draws a brush, whose corners are its faces' own.
fn is_brush(mesh: &WireMesh) -> bool {
    mesh.solid.is_some() && mesh.origin.is_none() && !mesh.faces.is_empty()
}

#[cfg(test)]
mod tests {
    use glam::DMat4;
    use mallet_vmf::transform::around;

    use super::*;
    use crate::editor::SelectMode;

    fn block(editor: &mut Editor, min: DVec3, max: DVec3) -> u32 {
        editor.create_block(min, max).unwrap();
        let Some(Owner::Solid(id)) = editor.selection.iter().next().copied() else {
            panic!("the new block is selected");
        };
        id
    }

    /// An editor in local space with one selected block, turned by `degrees` around Z
    /// about its own middle.
    fn editor_with_turned_block(degrees: f64) -> (Editor, u32) {
        let mut editor = Editor::default();
        editor.new_map();
        editor.config.transform.gizmo_space = GizmoSpace::Local;
        let id = block(&mut editor, DVec3::new(0.0, 0.0, 0.0), DVec3::new(128.0, 32.0, 64.0));
        let turn = around(
            DVec3::new(64.0, 16.0, 32.0),
            DMat3::from_rotation_z(degrees.to_radians()),
        );
        editor.transform_selection(turn, true, DVec3::ZERO).unwrap();
        (editor, id)
    }

    fn close(a: DVec3, b: DVec3) -> bool {
        (a - b).length() < 1e-6
    }

    /// Whether two sizes are the same but for the rounding of a turned brush's corners,
    /// which are saved to six decimals.
    fn nearly(a: DVec3, b: DVec3) -> bool {
        (a - b).length() < 1e-4
    }

    #[test]
    fn a_level_block_has_the_worlds_axes() {
        let (editor, _) = editor_with_turned_block(0.0);
        assert_eq!(editor.gizmo_axes(), DMat3::IDENTITY);
        let (editor, _) = editor_with_turned_block(90.0);
        assert!(agree(&editor.gizmo_axes(), &DMat3::IDENTITY));
    }

    #[test]
    fn a_turned_block_gives_its_own_axes_and_size() {
        let (editor, _) = editor_with_turned_block(30.0);
        let axes = editor.gizmo_axes();
        let turn = 30.0_f64.to_radians();
        assert!(close(axes.col(0), DVec3::new(turn.cos(), turn.sin(), 0.0)));
        assert!(close(axes.col(1), DVec3::new(-turn.sin(), turn.cos(), 0.0)));
        assert!(close(axes.col(2), DVec3::Z));
        let extent = editor.selection_extent(axes);
        assert!(nearly(extent.size(), DVec3::new(128.0, 32.0, 64.0)));
    }

    #[test]
    fn world_space_ignores_how_the_selection_is_turned() {
        let (mut editor, _) = editor_with_turned_block(30.0);
        editor.config.transform.gizmo_space = GizmoSpace::World;
        assert_eq!(editor.gizmo_axes(), DMat3::IDENTITY);
    }

    #[test]
    fn objects_that_do_not_agree_use_the_worlds_axes() {
        let (mut editor, turned) = editor_with_turned_block(30.0);
        let level = block(&mut editor, DVec3::new(256.0, 0.0, 0.0), DVec3::new(320.0, 64.0, 64.0));
        editor.select([Owner::Solid(turned), Owner::Solid(level)], SelectMode::Replace);
        assert_eq!(editor.gizmo_axes(), DMat3::IDENTITY);
        editor.select([Owner::Solid(turned)], SelectMode::Replace);
        assert_ne!(editor.gizmo_axes(), DMat3::IDENTITY);
    }

    #[test]
    fn a_point_entity_gives_the_axes_of_its_angles() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.config.transform.gizmo_space = GizmoSpace::Local;
        let keys = [("angles".to_owned(), "0 30 0".to_owned())];
        let id = editor
            .create_entity("info_target", DVec3::new(0.0, 0.0, 64.0), &keys)
            .unwrap();
        editor.select([Owner::Entity(id)], SelectMode::Replace);
        let axes = editor.gizmo_axes();
        let turn = 30.0_f64.to_radians();
        assert!(close(axes.col(0), DVec3::new(turn.cos(), turn.sin(), 0.0)));
        assert!(close(axes.col(2), DVec3::Z));
    }

    #[test]
    fn axes_are_named_by_the_world_axes_they_are_nearest() {
        let swapped = DMat3::from_cols(DVec3::NEG_Y, DVec3::X, DVec3::Z);
        assert_eq!(named_by_world(swapped), DMat3::IDENTITY);
        let tipped = DMat3::from_cols(DVec3::Z, DVec3::NEG_X, DVec3::NEG_Y);
        assert_eq!(named_by_world(tipped), DMat3::IDENTITY);
    }

    #[test]
    fn stretching_a_turned_block_along_its_own_axis_keeps_it_square() {
        let (mut editor, _) = editor_with_turned_block(30.0);
        let axes = editor.gizmo_axes();
        let stretch = axes * DMat3::from_diagonal(DVec3::new(1.5, 1.0, 1.0)) * axes.transpose();
        let matrix = DMat4::from_mat3(stretch);
        editor.transform_selection(matrix, false, DVec3::ZERO).unwrap();
        let after = editor.gizmo_axes();
        assert!(agree(&after, &axes));
        assert!(nearly(
            editor.selection_extent(after).size(),
            DVec3::new(192.0, 32.0, 64.0)
        ));
    }
}
