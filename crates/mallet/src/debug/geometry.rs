//! What the map is made of: the boxes, ids and faces of its brushes and entities.

use eframe::egui::{Color32, Stroke};

use super::{Area, Item, View};
use crate::editor::Editor;

/// The geometry overlays' state.
#[derive(Default)]
pub struct Geometry;

impl Area for Geometry {
    fn overlays(&self) -> &'static [Item] {
        &[Item {
            name: "bounds",
            label: "Selection Bounds",
            about: "The boxes around everything selected: yellow what culling uses, blue what moves and snaps use",
        }]
    }

    fn draw(&mut self, _overlay: &'static str, view: &View<'_>, editor: &Editor) {
        for mesh in editor.scene.meshes.iter().filter(|mesh| mesh.selected) {
            view.outline(&mesh.bounds, Stroke::new(1.0_f32, Color32::YELLOW));
            view.outline(&mesh.geometry_bounds, Stroke::new(1.0_f32, Color32::LIGHT_BLUE));
        }
    }
}
