//! What the 3D renderer does with the map: what it draws, and what it leaves out and why.

use eframe::egui::{Color32, Stroke};

use super::view::Kind;
use super::{Area, Item, View};
use crate::editor::Editor;
use crate::render3d::debug_info::Fate;

/// The rendering overlays' state.
#[derive(Default)]
pub struct Rendering;

impl Area for Rendering {
    fn overlays(&self) -> &'static [Item] {
        &[Item {
            name: "chunks",
            label: "Render Chunks",
            about: "The boxes brush faces are drawn in: green drawn, red hidden behind something",
        }]
    }

    fn draw(&mut self, _overlay: &'static str, view: &View<'_>, editor: &Editor) {
        let (Kind::Camera(camera, _), Some(gpu)) = (view.kind, &editor.gpu) else {
            return;
        };
        for chunk in gpu.chunk_info(view.slot, camera, view.rect.aspect_ratio()) {
            let color = match chunk.fate {
                Fate::Drawn => Color32::GREEN,
                Fate::Occluded => Color32::RED,
                Fate::OutOfView => continue,
            };
            view.outline(&chunk.bounds, Stroke::new(1.0_f32, color));
        }
    }
}
