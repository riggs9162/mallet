//! What the 3D views outline under a resting mouse: the lines around what a click there
//! would select, or around the face the texture tool would pick.

use std::collections::BTreeSet;

use glam::DVec3;
use mallet_vmf::geometry::Bounds;

use super::Editor;
use crate::scene::{Owner, WireMesh};

/// The most lines an outline is drawn with. What has more, such as an instance of a
/// whole building or a large group, is outlined only by the piece under the mouse: the
/// box around all of it would put lines right across the view.
const MOST_EDGES: usize = 1500;

/// Whether lines box in a point: whether it lies inside the box around them. An outline
/// like that, such as the box of a tree the camera stands under, would run right across
/// the view and outline nothing the eye can make out.
fn boxes_in(edges: &[[DVec3; 2]], point: DVec3) -> bool {
    let mut bounds = Bounds::EMPTY;
    for end in edges.iter().flatten() {
        bounds.add_point(*end);
    }
    !edges.is_empty() && (0..3).all(|axis| (bounds.min[axis]..=bounds.max[axis]).contains(&point[axis]))
}

impl Editor {
    /// The lines that outline what a click along a ray from the 3D view in `slot` on
    /// `owner` would select: the object itself, and in Groups mode its whole group with
    /// it. A brush shows its edges and a prop the box of its model. Past [`MOST_EDGES`]
    /// lines, only the piece the ray meets is outlined, and an outline that would box in
    /// the eye at `origin` is left out altogether.
    pub fn click_outline(&self, slot: usize, owner: Owner, origin: DVec3, direction: DVec3) -> Vec<[DVec3; 2]> {
        let owners = self.with_groups(BTreeSet::from([owner]));
        let picked = |mesh: &WireMesh| {
            mesh.owner.is_some_and(|owner| owners.contains(&owner))
                || mesh.solid.is_some_and(|solid| owners.contains(&Owner::Solid(solid)))
        };
        let mut edges = Vec::new();
        for mesh in self.scene.meshes.iter().filter(|mesh| picked(mesh)) {
            edges.extend_from_slice(&mesh.edges);
            if edges.len() > MOST_EDGES {
                break;
            }
        }
        if edges.len() > MOST_EDGES {
            edges = self.with_sight(slot, |sight| {
                self.scene
                    .first_mesh_seen(origin, direction, &self.models, sight, picked)
                    .map(|mesh| mesh.edges.clone())
                    .unwrap_or_default()
            });
        }
        if boxes_in(&edges, origin) {
            return Vec::new();
        }
        edges
    }

    /// The lines around one face of a brush, by the ids of its side and its brush: the
    /// flat face, also where a displacement is sculpted on it. Empty when the views show
    /// no such face.
    pub fn face_outline(&self, solid: u32, side: u32) -> Vec<[DVec3; 2]> {
        let face = self
            .scene
            .meshes
            .iter()
            .filter(|mesh| mesh.solid == Some(solid))
            .flat_map(|mesh| &mesh.faces)
            .find(|face| face.side == Some(side) && !face.decal);
        let Some(face) = face else {
            return Vec::new();
        };
        let corners = &face.vertices;
        (0..corners.len())
            .map(|index| [corners[index], corners[(index + 1) % corners.len()]])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{PickMode, SelectMode};

    fn block(editor: &mut Editor, min: DVec3, max: DVec3) -> u32 {
        editor.create_block(min, max).unwrap();
        let Some(Owner::Solid(id)) = editor.selection.iter().next().copied() else {
            panic!("the new block is selected");
        };
        id
    }

    #[test]
    fn a_brush_is_outlined_by_its_own_edges() {
        let mut editor = Editor::default();
        editor.new_map();
        let near = block(&mut editor, DVec3::ZERO, DVec3::splat(64.0));
        block(&mut editor, DVec3::splat(128.0), DVec3::splat(192.0));
        let outline = editor.click_outline(0, Owner::Solid(near), DVec3::splat(-64.0), DVec3::ONE.normalize());
        assert_eq!(outline.len(), 12);
        assert!(outline.iter().flatten().all(|point| point.max_element() <= 64.0));
    }

    #[test]
    fn an_outline_around_the_eye_is_left_out() {
        let mut editor = Editor::default();
        editor.new_map();
        let id = block(&mut editor, DVec3::ZERO, DVec3::splat(64.0));
        let inside = editor.click_outline(0, Owner::Solid(id), DVec3::splat(32.0), DVec3::X);
        assert!(inside.is_empty());
    }

    #[test]
    fn a_group_is_outlined_whole_only_in_groups_mode() {
        let mut editor = Editor::default();
        editor.new_map();
        let first = block(&mut editor, DVec3::ZERO, DVec3::splat(64.0));
        let second = block(&mut editor, DVec3::splat(128.0), DVec3::splat(192.0));
        editor.select([Owner::Solid(first), Owner::Solid(second)], SelectMode::Replace);
        editor.group_selection().unwrap();
        let (eye, toward) = (DVec3::splat(-64.0), DVec3::ONE.normalize());
        editor.pick_mode = PickMode::Groups;
        assert_eq!(editor.click_outline(0, Owner::Solid(first), eye, toward).len(), 24);
        editor.pick_mode = PickMode::Objects;
        assert_eq!(editor.click_outline(0, Owner::Solid(first), eye, toward).len(), 12);
    }

    #[test]
    fn a_very_large_group_is_outlined_by_the_piece_under_the_mouse() {
        let mut editor = Editor::default();
        editor.new_map();
        let mut ids = Vec::new();
        for index in 0..130 {
            let corner = DVec3::new(f64::from(index % 13) * 128.0, f64::from(index / 13) * 128.0, 0.0);
            ids.push(block(&mut editor, corner, corner + DVec3::splat(64.0)));
        }
        editor.select(ids.iter().map(|id| Owner::Solid(*id)), SelectMode::Replace);
        editor.group_selection().unwrap();
        editor.pick_mode = PickMode::Groups;
        let between = DVec3::new(96.0, 32.0, 32.0);
        let ahead = editor.click_outline(0, Owner::Solid(ids[0]), between, DVec3::X);
        assert_eq!(ahead.len(), 12);
        assert!(ahead.iter().flatten().all(|point| (128.0..=192.0).contains(&point.x)));
        let behind = editor.click_outline(0, Owner::Solid(ids[0]), between, DVec3::NEG_X);
        assert_eq!(behind.len(), 12);
        assert!(behind.iter().flatten().all(|point| (0.0..=64.0).contains(&point.x)));
    }

    #[test]
    fn a_face_is_outlined_by_its_corners() {
        let mut editor = Editor::default();
        editor.new_map();
        let id = block(&mut editor, DVec3::ZERO, DVec3::splat(64.0));
        let side = editor
            .scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .find(|face| face.normal == DVec3::Z)
            .and_then(|face| face.side)
            .unwrap();
        let outline = editor.face_outline(id, side);
        assert_eq!(outline.len(), 4);
        assert!(outline.iter().flatten().all(|point| point.z == 64.0));
        assert!(editor.face_outline(id, u32::MAX).is_empty());
    }
}
