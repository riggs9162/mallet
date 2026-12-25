//! Pushing and pulling brush faces: the Selection tool's Shift drag on a face of a
//! selected brush in a 3D view.
//!
//! The face moves along its normal and the brush's other faces stay in their planes.
//! Faces of other selected brushes that lie in the same plane and face the same way move
//! with it, so a wall built from several brushes stays flush. Every step rebuilds from
//! the brushes as they were when the push began, and the steps share one undo group, so
//! the whole drag undoes at once.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::{DMat4, DVec3};
use mallet_vmf::edit::Edit;
use mallet_vmf::geometry::Plane;
use mallet_vmf::overlay::{follow_keys, OVERLAY_CLASS};
use mallet_vmf::push::push_side;
use mallet_vmf::transform::TextureLock;
use mallet_vmf::Solid;

use super::Editor;
use crate::scene::{FaceHit, Owner};

/// How close to a world axis a face's normal has to point for the face to count as square
/// to it, and how alike two normals have to be to count as the same direction.
const SAME_DIRECTION: f64 = 1.0 - 1e-6;
/// How far apart, in world units, two planes facing the same way may be and still count
/// as one plane.
const SAME_PLANE: f64 = 0.01;

/// Undo group keys for face pushes, apart from the keys other drags use.
static NEXT_GROUP: AtomicU64 = AtomicU64::new(0x7655_0000_0000_0000);

/// Why a face cannot be pushed or pulled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushRefusal {
    /// The face is not a face of a selected brush.
    NotSelected,
    /// The face's brush has displacements.
    Displacement,
}

/// Faces being pushed or pulled together.
#[derive(Clone, Debug)]
pub struct FacePush {
    group: u64,
    /// Each brush as it was when the push began, with the id of its side that moves.
    brushes: Vec<(Solid, u32)>,
    /// The outward normal the faces move along.
    normal: DVec3,
    /// The faces' distance from the map's origin along the normal when the push began.
    dist: f64,
    /// Where the pressed face was hit.
    anchor: DVec3,
    /// How far along the normal the faces have been moved so far.
    applied: f64,
    /// Whether any move has been applied, which leaves an undo step even when the faces
    /// are back where they began.
    stepped: bool,
}

impl FacePush {
    /// The outward normal the faces move along.
    pub fn normal(&self) -> DVec3 {
        self.normal
    }

    /// Where the pressed face was hit, which the drag is measured from.
    pub fn anchor(&self) -> DVec3 {
        self.anchor
    }

    /// How far along the normal the faces have been moved so far.
    pub fn applied(&self) -> f64 {
        self.applied
    }

    /// The ids of the sides that move.
    pub fn sides(&self) -> impl Iterator<Item = u32> + '_ {
        self.brushes.iter().map(|(_, side)| *side)
    }

    /// The distance to move for a mouse that has travelled `raw` units along the normal.
    /// Faces square to a world axis land on grid lines, so a face that started off the
    /// grid ends on it. A sloping face moves in steps that carry it one grid step along
    /// the world axis it faces most, which keeps its corners on the grid where they were.
    pub fn snapped(&self, raw: f64, grid: f64) -> f64 {
        let step = self.step(grid);
        let snap = |value: f64| (value / step).round() * step;
        if self.normal.abs().max_element() >= SAME_DIRECTION {
            snap(self.dist + raw) - self.dist
        } else {
            snap(raw)
        }
    }

    /// The distance along the normal between two places the faces snap to: the grid step
    /// for faces square to a world axis, and for sloping ones the part of it that lies
    /// along the normal when the face moves one grid step along the axis it faces most.
    pub fn step(&self, grid: f64) -> f64 {
        let lean = self.normal.abs().max_element();
        if lean >= SAME_DIRECTION {
            grid
        } else {
            grid * lean
        }
    }
}

impl Editor {
    /// What pushing or pulling the brush face at `hit` would move: that face and every
    /// face of the other selected brushes in the same plane. The face has to belong to a
    /// selected brush, or to a selected brush entity, without displacements.
    pub fn face_push_at(&self, hit: &FaceHit) -> Result<FacePush, PushRefusal> {
        let vmf = &self.document.as_ref().ok_or(PushRefusal::NotSelected)?.vmf;
        let (selected, _) = self.selection_parts().map_err(|_| PushRefusal::NotSelected)?;
        if !selected.contains(&hit.solid) {
            return Err(PushRefusal::NotSelected);
        }
        let displaced = |solid: &Solid| solid.sides().any(|side| side.dispinfo().is_some());
        let pressed = vmf.solid_by_id(hit.solid).ok_or(PushRefusal::NotSelected)?;
        if displaced(pressed) {
            return Err(PushRefusal::Displacement);
        }
        let plane = pressed
            .sides()
            .find(|side| side.id == hit.side)
            .and_then(|side| Plane::from_points(side.plane))
            .ok_or(PushRefusal::NotSelected)?;
        let in_plane = |solid: &Solid| {
            solid.sides().find_map(|side| {
                let other = Plane::from_points(side.plane)?;
                let same =
                    other.normal.dot(plane.normal) >= SAME_DIRECTION && (other.dist - plane.dist).abs() <= SAME_PLANE;
                same.then_some(side.id)
            })
        };
        let brushes = selected
            .iter()
            .filter_map(|id| vmf.solid_by_id(*id))
            .filter(|solid| !displaced(solid))
            .filter_map(|solid| Some((solid.clone(), in_plane(solid)?)))
            .collect();
        Ok(FacePush {
            group: NEXT_GROUP.fetch_add(1, Ordering::Relaxed),
            brushes,
            normal: plane.normal,
            dist: plane.dist,
            anchor: hit.point,
            applied: 0.0,
            stepped: false,
        })
    }

    /// Moves the pushed faces to `distance` units along their normal from where they
    /// were when the push began. A move that would close a brush, lose one of its faces
    /// or leave the map is refused, and the faces stay where they were moved last.
    pub fn push_faces(&mut self, push: &mut FacePush, distance: f64) -> Result<(), String> {
        if distance == push.applied {
            return Ok(());
        }
        let moved = push
            .brushes
            .iter()
            .map(|(solid, side)| push_side(solid, *side, distance))
            .collect::<Result<Vec<Solid>, _>>()
            .map_err(|error| error.to_string())?;
        self.apply_edit_grouped(&Edit::ReplaceSolids(moved), push.group)?;
        push.applied = distance;
        push.stepped = true;
        Ok(())
    }

    /// Ends a push where the faces are. With texture lock on, overlays that lie only on
    /// moved faces go with them, in the same undo step. A push that ends where it began
    /// takes back the undo step its moves made.
    pub fn end_face_push(&mut self, push: FacePush) {
        if push.applied == 0.0 {
            if push.stepped {
                let _ = self.step_history(false);
                self.message = "The face is back where it was".to_owned();
            }
            return;
        }
        let riding = self.pushed_overlay_edits(&push);
        if !riding.is_empty() && self.apply_edit(&Edit::Batch(riding)).is_ok() {
            self.commit_live_steps(2);
        }
        let (count, way) = (push.brushes.len(), if push.applied > 0.0 { "Pulled" } else { "Pushed" });
        let faces = if count == 1 {
            "a face".to_owned()
        } else {
            format!("{count} faces")
        };
        self.message = format!("{way} {faces} by {} units", push.applied.abs());
    }

    /// Cancels a push: the brushes go back to how they were when it began.
    pub fn cancel_face_push(&mut self, push: FacePush) {
        if push.stepped {
            if let Err(error) = self.step_history(false) {
                self.message = error;
                return;
            }
        }
        self.message = "Drag cancelled".to_owned();
    }

    /// The corners of the brush faces with these side ids as the views show them now,
    /// one loop per face, each with the face's outward normal.
    pub fn face_outlines(&self, sides: impl Iterator<Item = u32>) -> Vec<(Vec<DVec3>, DVec3)> {
        let wanted: HashSet<u32> = sides.collect();
        self.scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .filter(|face| face.side.is_some_and(|side| wanted.contains(&side)))
            .map(|face| (face.vertices.clone(), face.normal))
            .collect()
    }

    /// Key edits that carry the overlays lying on pushed faces along with them, while
    /// texture lock is on. An overlay follows when every face it lists moved, and
    /// selected overlays are left where they are.
    fn pushed_overlay_edits(&self, push: &FacePush) -> Vec<Edit> {
        let Some(document) = self.document.as_ref().filter(|_| self.config.transform.texture_lock) else {
            return Vec::new();
        };
        let moved: HashSet<u32> = push.sides().collect();
        let matrix = DMat4::from_translation(push.normal * push.applied);
        let rides = |sides: &str| {
            let mut listed = sides.split_whitespace().map(|word| word.parse::<u32>().ok()).peekable();
            listed.peek().is_some() && listed.all(|side| side.is_some_and(|side| moved.contains(&side)))
        };
        document
            .vmf
            .entities()
            .filter(|entity| entity.classname().eq_ignore_ascii_case(OVERLAY_CLASS))
            .filter(|entity| entity.get("sides").is_some_and(rides))
            .filter_map(|entity| Some((entity.id()?, entity)))
            .filter(|(id, _)| !self.selection.contains(&Owner::Entity(*id)))
            .flat_map(|(id, entity)| {
                follow_keys(entity, &matrix, TextureLock::Full)
                    .into_iter()
                    .map(move |(key, value)| Edit::SetKey {
                        entity: id,
                        key: key.to_owned(),
                        value,
                    })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use mallet_vmf::geometry::{faces_bounds, solid_faces, Bounds};

    use super::*;
    use crate::editor::SelectMode;

    /// An editor with one selected cube from the origin to 64 on every axis, the cube's
    /// id and a hit in the middle of its top face.
    fn editor_with_cube() -> (Editor, u32, FaceHit) {
        let mut editor = Editor::default();
        editor.new_map();
        let solid = editor.create_block(DVec3::ZERO, DVec3::splat(64.0)).unwrap();
        editor.select([Owner::Solid(solid)], SelectMode::Replace);
        let vmf = &editor.document.as_ref().unwrap().vmf;
        let side = vmf
            .solid_by_id(solid)
            .unwrap()
            .sides()
            .find(|side| Plane::from_points(side.plane).is_some_and(|plane| plane.normal.z > 0.999))
            .unwrap()
            .id;
        let hit = FaceHit {
            side,
            solid,
            point: DVec3::new(32.0, 32.0, 64.0),
        };
        (editor, solid, hit)
    }

    fn bounds(editor: &Editor, solid: u32) -> Bounds {
        let vmf = &editor.document.as_ref().unwrap().vmf;
        faces_bounds(&solid_faces(vmf.solid_by_id(solid).unwrap()))
    }

    #[test]
    fn a_push_in_several_steps_undoes_at_once() {
        let (mut editor, solid, hit) = editor_with_cube();
        let mut push = editor.face_push_at(&hit).unwrap();
        editor.push_faces(&mut push, 16.0).unwrap();
        editor.push_faces(&mut push, 48.0).unwrap();
        assert_eq!(bounds(&editor, solid).max.z, 112.0);
        editor.end_face_push(push);
        assert!(editor.step_history(false).unwrap());
        assert_eq!(bounds(&editor, solid).max.z, 64.0);
    }

    #[test]
    fn a_refused_step_leaves_the_last_allowed_one() {
        let (mut editor, solid, hit) = editor_with_cube();
        let mut push = editor.face_push_at(&hit).unwrap();
        editor.push_faces(&mut push, -32.0).unwrap();
        assert!(editor.push_faces(&mut push, -64.0).is_err());
        assert_eq!(push.applied(), -32.0);
        assert_eq!(bounds(&editor, solid).max.z, 32.0);
    }

    #[test]
    fn cancelling_puts_the_brush_back() {
        let (mut editor, solid, hit) = editor_with_cube();
        let mut push = editor.face_push_at(&hit).unwrap();
        editor.push_faces(&mut push, 32.0).unwrap();
        editor.push_faces(&mut push, 64.0).unwrap();
        editor.cancel_face_push(push);
        assert_eq!(bounds(&editor, solid).max.z, 64.0);
        assert_eq!(editor.message, "Drag cancelled");
    }

    #[test]
    fn faces_of_selected_brushes_in_the_same_plane_move_together() {
        let (mut editor, first, hit) = editor_with_cube();
        let second = editor
            .create_block(DVec3::new(64.0, 0.0, 0.0), DVec3::new(128.0, 64.0, 64.0))
            .unwrap();
        let lower = editor
            .create_block(DVec3::new(128.0, 0.0, 0.0), DVec3::new(192.0, 64.0, 32.0))
            .unwrap();
        let all = [first, second, lower].map(Owner::Solid);
        editor.select(all, SelectMode::Replace);
        let mut push = editor.face_push_at(&hit).unwrap();
        assert_eq!(push.sides().count(), 2);
        editor.push_faces(&mut push, 16.0).unwrap();
        assert_eq!(bounds(&editor, first).max.z, 80.0);
        assert_eq!(bounds(&editor, second).max.z, 80.0);
        assert_eq!(bounds(&editor, lower).max.z, 32.0);
    }

    #[test]
    fn a_push_that_ends_where_it_began_leaves_no_undo_step() {
        let (mut editor, solid, hit) = editor_with_cube();
        let mut push = editor.face_push_at(&hit).unwrap();
        editor.push_faces(&mut push, 16.0).unwrap();
        editor.push_faces(&mut push, 0.0).unwrap();
        editor.end_face_push(push);
        assert_eq!(bounds(&editor, solid).max.z, 64.0);
        assert!(editor.step_history(false).unwrap());
        assert!(editor.document.as_ref().unwrap().vmf.solid_by_id(solid).is_none());
    }

    #[test]
    fn a_sloping_face_keeps_its_corners_on_the_grid() {
        let mut editor = Editor::default();
        editor.new_map();
        let solid = editor
            .create_primitive(mallet_vmf::primitive::Shape::Wedge, DVec3::ZERO, DVec3::splat(128.0))
            .unwrap();
        editor.select([Owner::Solid(solid)], SelectMode::Replace);
        let vmf = &editor.document.as_ref().unwrap().vmf;
        let slope = vmf
            .solid_by_id(solid)
            .unwrap()
            .sides()
            .find(|side| Plane::from_points(side.plane).is_some_and(|plane| plane.normal.abs().max_element() < 0.999))
            .unwrap();
        let hit = FaceHit {
            side: slope.id,
            solid,
            point: (slope.plane[0] + slope.plane[1] + slope.plane[2]) / 3.0,
        };
        let mut push = editor.face_push_at(&hit).unwrap();
        let distance = push.snapped(20.0, 16.0);
        assert!((distance - 32.0 * push.normal().abs().max_element()).abs() < 1e-9);
        editor.push_faces(&mut push, distance).unwrap();
        let pulled = bounds(&editor, solid);
        assert_eq!(pulled.min, pulled.min.round());
        assert_eq!(pulled.max, pulled.max.round());
        assert_eq!(pulled.size().max_element(), 160.0);
    }

    #[test]
    fn a_face_of_an_unselected_brush_is_refused() {
        let (mut editor, _, hit) = editor_with_cube();
        editor.clear_selection();
        assert_eq!(editor.face_push_at(&hit).err(), Some(PushRefusal::NotSelected));
    }

    #[test]
    fn a_face_off_the_grid_lands_on_it() {
        let (mut editor, solid, mut hit) = editor_with_cube();
        let mut push = editor.face_push_at(&hit).unwrap();
        editor.push_faces(&mut push, 3.0).unwrap();
        editor.end_face_push(push);
        hit.point.z = 67.0;
        let push = editor.face_push_at(&hit).unwrap();
        assert_eq!(push.snapped(10.0, 16.0), 13.0);
        assert_eq!(push.snapped(-2.0, 16.0), -3.0);
        assert_eq!(bounds(&editor, solid).max.z, 67.0);
    }
}
