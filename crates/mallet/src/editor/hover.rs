//! What the 3D views outline under a resting mouse: the lines around what a click there
//! would select, or around the face the texture tool would pick.

use std::collections::BTreeSet;

use glam::DVec3;
use mallet_vmf::geometry::Bounds;

use super::Editor;
use crate::scene::{box_edges, Owner, WireMesh};

/// The most lines an outline is drawn with. What has more, such as an instance of a
/// whole building or a large group, is outlined by the box around it instead.
const MOST_EDGES: usize = 1500;

impl Editor {
    /// The lines that outline what a click on `owner` would select: the object itself,
    /// and in Groups mode its whole group with it. A brush shows its edges and a prop the
    /// box of its model. Past [`MOST_EDGES`] lines, the box around all of it stands in.
    pub fn click_outline(&self, owner: Owner) -> Vec<[DVec3; 2]> {
        let owners = self.with_groups(BTreeSet::from([owner]));
        let picked = |mesh: &&WireMesh| {
            mesh.owner.is_some_and(|owner| owners.contains(&owner))
                || mesh.solid.is_some_and(|solid| owners.contains(&Owner::Solid(solid)))
        };
        let mut edges = Vec::new();
        let mut bounds = Bounds::EMPTY;
        for mesh in self.scene.meshes.iter().filter(picked) {
            bounds.add_bounds(&mesh.bounds);
            if edges.len() <= MOST_EDGES {
                edges.extend_from_slice(&mesh.edges);
            }
        }
        if edges.len() > MOST_EDGES {
            return box_edges(&bounds);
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
        let outline = editor.click_outline(Owner::Solid(near));
        assert_eq!(outline.len(), 12);
        assert!(outline.iter().flatten().all(|point| point.max_element() <= 64.0));
    }

    #[test]
    fn a_group_is_outlined_whole_only_in_groups_mode() {
        let mut editor = Editor::default();
        editor.new_map();
        let first = block(&mut editor, DVec3::ZERO, DVec3::splat(64.0));
        let second = block(&mut editor, DVec3::splat(128.0), DVec3::splat(192.0));
        editor.select([Owner::Solid(first), Owner::Solid(second)], SelectMode::Replace);
        editor.group_selection().unwrap();
        editor.pick_mode = PickMode::Groups;
        assert_eq!(editor.click_outline(Owner::Solid(first)).len(), 24);
        editor.pick_mode = PickMode::Objects;
        assert_eq!(editor.click_outline(Owner::Solid(first)).len(), 12);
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
