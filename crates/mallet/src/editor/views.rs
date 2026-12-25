//! Hammer's View menu and viewport keys: centring the views on the selection, going to
//! a brush or a point, switching, maximizing, splitting, closing and moving viewports and
//! preset 2D zooms.

use std::collections::BTreeSet;

use glam::DVec3;
use mallet_vmf::geometry::Bounds;

use super::{Edge, Editor, LayoutPreset, SelectMode, SplitAxis, ViewMode, ViewportLayout};
use crate::scene::Owner;

/// How far around a point Go to Coordinates frames the 3D view.
const GO_TO_REACH: f64 = 128.0;
/// The factor 1 and 2 change the 3D view's draw distance by, as Hammer's far clipping
/// plane keys do.
const DRAW_DISTANCE_STEP: f64 = 1.25;
/// The range of the 3D view's draw distance.
const DRAW_DISTANCE_RANGE: (f64, f64) = (256.0, 65536.0);

/// Counts for Hammer's Map > Show Information dialog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MapInformation {
    pub solids: usize,
    pub faces: usize,
    pub point_entities: usize,
    pub solid_entities: usize,
    pub unique_textures: usize,
    /// The materials the map's faces use, sorted.
    pub textures: Vec<String>,
}

impl Editor {
    /// Hammer's Center Views on Selection (Ctrl+E): pans every 2D view to the middle of
    /// the selection, keeping its zoom. With nothing selected it fits the whole map.
    pub fn center_2d_on_selection(&mut self) {
        let bounds = self.scene.selection_bounds();
        if bounds.is_empty() {
            self.fit_2d();
        } else {
            self.center_2d_on(bounds.center());
        }
    }

    /// Hammer's Center 3D Views on Selection: points the camera at the selection from far
    /// enough back to see it all. With nothing selected it frames the whole map.
    pub fn center_3d_on_selection(&mut self) {
        let bounds = self.scene.selection_bounds();
        if bounds.is_empty() {
            self.fit_3d();
        } else {
            self.camera.look_at(&bounds);
        }
    }

    /// Hammer's Go to Brush Number: selects the brush with this id, or the brush entity
    /// it belongs to, and centres every view on it.
    pub fn go_to_brush(&mut self, id: u32) -> Result<(), String> {
        let document = self.document.as_ref().ok_or("no map is open")?;
        let owner = document
            .vmf
            .all_entities()
            .find_map(|entity| {
                entity.solids().find(|solid| solid.id() == Some(id))?;
                match entity.classname() {
                    "worldspawn" => Some(Owner::Solid(id)),
                    _ => entity.id().map(Owner::Entity),
                }
            })
            .ok_or_else(|| format!("no brush has number {id}"))?;
        self.select([owner], SelectMode::Replace);
        self.center_2d_on_selection();
        self.center_3d_on_selection();
        self.message = format!("Brush {id}");
        Ok(())
    }

    /// Hammer's Go to Coordinates: centres the 2D views on a point and points the camera
    /// at it.
    pub fn go_to_point(&mut self, point: DVec3) {
        self.center_2d_on(point);
        self.camera.look_at(&Bounds {
            min: point - DVec3::splat(GO_TO_REACH),
            max: point + DVec3::splat(GO_TO_REACH),
        });
        self.message = format!("Centred on {} {} {}", point.x, point.y, point.z);
    }

    /// Shows a view type in a viewport slot, as F2 to F5 do in Hammer, and keeps it for
    /// the next time Mallet starts.
    pub fn set_slot_mode(&mut self, slot: usize, mode: ViewMode) {
        self.layout.set_mode(slot, mode);
        self.save_layout();
    }

    /// Hammer's Tab in a 2D view: the next 2D view type, top, front then side.
    pub fn cycle_2d_view(&mut self, slot: usize) {
        let next = match self.layout.mode(slot) {
            ViewMode::Top => ViewMode::Front,
            ViewMode::Front => ViewMode::Side,
            ViewMode::Side => ViewMode::Top,
            _ => return,
        };
        self.set_slot_mode(slot, next);
    }

    /// Hammer's Maximize/Restore Active View (Shift+Z): a viewport fills the viewport
    /// area, or the others come back when one is maximized already. A closed viewport, or
    /// the only one on show, cannot be maximized.
    pub fn toggle_maximized(&mut self, slot: usize) {
        self.maximized = match self.maximized {
            Some(_) => None,
            None => Some(slot),
        };
        self.place_viewports();
    }

    /// Splits a viewport in two, side by side or one above the other, and shows a closed
    /// viewport in the new half. There are four viewports at most.
    pub fn split_viewport(&mut self, slot: usize, axis: SplitAxis) {
        self.maximized = None;
        match self.layout.split(slot, axis) {
            Some(opened) => {
                self.message = format!("Opened a {} viewport", self.layout.mode(opened).label());
                self.changed_layout();
            }
            None => self.message = "All four viewports are on show already".to_owned(),
        }
    }

    /// Closes a viewport, whose neighbour takes its room. The last one stays.
    pub fn close_viewport(&mut self, slot: usize) {
        if self.layout.close(slot) {
            self.maximized = None;
            self.changed_layout();
        } else {
            self.message = "The last viewport cannot be closed".to_owned();
        }
    }

    /// Makes two viewports change places.
    pub fn swap_viewports(&mut self, slot: usize, other: usize) {
        if self.layout.swap(slot, other) {
            self.changed_layout();
        }
    }

    /// Moves a viewport against an edge of another one, which gives up half its room.
    pub fn dock_viewport(&mut self, slot: usize, target: usize, edge: Edge) {
        if self.layout.dock(slot, target, edge) {
            self.changed_layout();
        }
    }

    /// Arranges the viewports as one of the View menu's layouts does, with the active
    /// viewport in the first and largest place.
    pub fn arrange_viewports(&mut self, preset: LayoutPreset) {
        self.maximized = None;
        self.layout.arrange(preset, self.active_slot);
        self.message = format!("Viewport layout: {}", preset.label());
        self.changed_layout();
    }

    /// Hammer's Autosize 4 Views (Ctrl+A): gives the viewports on both sides of every line
    /// between them the same room.
    pub fn even_out_viewports(&mut self) {
        self.layout.even_out();
        self.changed_layout();
    }

    /// Brings back Hammer's four views, each with its own view type and the same room.
    pub fn reset_viewports(&mut self) {
        self.maximized = None;
        self.layout = ViewportLayout::default();
        self.message = "Viewport layout reset".to_owned();
        self.changed_layout();
    }

    /// Places the viewports again after the layout changed and keeps the layout for the
    /// next time Mallet starts.
    fn changed_layout(&mut self) {
        self.place_viewports();
        self.save_layout();
    }

    /// Hammer's preset 2D zooms on the number keys: 1 shows a sixteenth of a pixel per
    /// unit, each key after it doubles that, 5 is one pixel per unit and 0 the closest.
    pub fn preset_zoom(&mut self, view: usize, digit: u32) {
        let power = if digit == 0 { 5 } else { digit as i32 - 5 };
        if let Some(view) = self.views.get_mut(view) {
            view.set_scale(2f64.powi(power));
        }
    }

    /// Hammer's 1 and 2 in the 3D view: draw less or more of the map.
    pub fn step_draw_distance(&mut self, further: bool) {
        let distance = &mut self.config.view.draw_distance;
        *distance = if further {
            *distance * DRAW_DISTANCE_STEP
        } else {
            *distance / DRAW_DISTANCE_STEP
        }
        .clamp(DRAW_DISTANCE_RANGE.0, DRAW_DISTANCE_RANGE.1)
        .round();
        self.message = format!("3D draw distance {}", self.config.view.draw_distance);
    }

    /// The counts Hammer's Map > Show Information lists.
    pub fn map_information(&self) -> MapInformation {
        let Some(document) = &self.document else {
            return MapInformation::default();
        };
        let mut info = MapInformation::default();
        let mut textures = BTreeSet::new();
        for entity in document.vmf.all_entities() {
            let solids = entity.solids().count();
            if entity.classname() != "worldspawn" {
                if solids == 0 {
                    info.point_entities += 1;
                } else {
                    info.solid_entities += 1;
                }
            }
            for solid in entity.solids() {
                info.solids += 1;
                for side in solid.sides() {
                    info.faces += 1;
                    textures.insert(side.material.to_ascii_uppercase());
                }
            }
        }
        info.unique_textures = textures.len();
        info.textures = textures.into_iter().collect();
        info
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_to_brush_selects_it_and_information_counts_it() {
        let mut editor = Editor::default();
        editor.new_map();
        let id = editor.create_block(DVec3::ZERO, DVec3::splat(64.0)).unwrap();
        editor.clear_selection();
        editor.go_to_brush(id).unwrap();
        assert!(editor.selection.contains(&Owner::Solid(id)));
        assert!(editor.go_to_brush(id + 100).is_err());
        let info = editor.map_information();
        assert_eq!((info.solids, info.faces, info.unique_textures), (1, 6, 1));
        editor.preset_zoom(0, 5);
        assert_eq!(editor.views[0].scale, 1.0);
    }

    #[test]
    fn each_tab_keeps_its_own_3d_view_types() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.set_slot_mode(0, ViewMode::Lighting);
        editor.new_tab();
        assert_eq!(editor.layout.mode(0), ViewMode::Lighting, "a new tab starts as the one it came from");
        editor.set_slot_mode(0, ViewMode::Textured);
        editor.switch_tab(0).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Lighting);
        assert_eq!(editor.config.interface.viewports, editor.layout, "the types on show are the ones kept");
        editor.switch_tab(1).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Textured);

        editor.set_slot_mode(1, ViewMode::Side);
        editor.set_slot_mode(2, ViewMode::Wireframe);
        editor.switch_tab(0).unwrap();
        assert_eq!(editor.layout.mode(1), ViewMode::Side, "2D view types are the same in every tab");
        assert_eq!(editor.layout.mode(2), ViewMode::Wireframe, "and so is which viewports show the camera");
        editor.set_slot_mode(0, ViewMode::Top);
        editor.switch_tab(1).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Top, "a viewport turned into a 2D view stays one");
        editor.set_slot_mode(0, ViewMode::Shaded);
        editor.set_slot_mode(2, ViewMode::Lighting);
        editor.switch_tab(0).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Shaded, "the first tab had no 3D type for it");
        assert_eq!(editor.layout.mode(2), ViewMode::Wireframe);

        editor.close_tab(0).unwrap();
        assert_eq!(editor.layout.mode(2), ViewMode::Lighting, "closing a tab shows the next one's types");
        editor.close_tab(0).unwrap();
        assert_eq!(editor.layout.mode(2), ViewMode::Lighting, "the last tab keeps its types for its new map");
    }

    #[test]
    fn a_map_file_keeps_its_3d_view_types() {
        let folder = std::env::temp_dir().join(format!("mallet-view-types-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let (lit, plain) = (folder.join("lit.vmf"), folder.join("plain.vmf"));

        let mut editor = Editor::default();
        editor.new_map();
        editor.save(Some(plain.clone())).unwrap();
        let text = std::fs::read_to_string(&plain).unwrap();
        assert!(text.contains("\"mallet3DViewTypes\" \"shaded - - -\""), "{text}");
        std::fs::write(&plain, text.replace("mallet3DViewTypes", "unknownSetting")).unwrap();

        editor.new_tab();
        editor.set_slot_mode(0, ViewMode::Lighting);
        editor.save(Some(lit.clone())).unwrap();
        let text = std::fs::read_to_string(&lit).unwrap();
        assert!(text.contains("\"mallet3DViewTypes\" \"lighting - - -\""), "{text}");

        let mut editor = Editor::default();
        editor.new_map();
        editor.set_slot_mode(0, ViewMode::Wireframe);
        editor.open_in_tab(&lit).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Lighting, "the map opens with the type it was saved with");
        assert_eq!(editor.config.interface.viewports, editor.layout, "the types on show are the ones kept");
        editor.open_in_tab(&plain).unwrap();
        assert_eq!(editor.tabs().len(), 2);
        assert_eq!(editor.layout.mode(0), ViewMode::Lighting, "a map without types takes the ones on show");
        editor.set_slot_mode(0, ViewMode::Textured);
        editor.switch_tab(0).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Lighting);

        editor.set_slot_mode(0, ViewMode::Top);
        editor.set_slot_mode(2, ViewMode::Shaded);
        editor.close_tab(1).unwrap();
        editor.close_tab(0).unwrap();
        editor.open_in_tab(&lit).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Top, "a viewport that shows a 2D view keeps it");
        assert_eq!(editor.layout.mode(2), ViewMode::Lighting, "another camera viewport takes the map's type");
        editor.save(None).unwrap();
        let text = std::fs::read_to_string(&lit).unwrap();
        assert!(text.contains("\"mallet3DViewTypes\" \"- - lighting -\""), "{text}");

        editor.set_slot_mode(2, ViewMode::Front);
        editor.save(None).unwrap();
        let text = std::fs::read_to_string(&lit).unwrap();
        assert!(text.contains("\"- - lighting -\""), "no camera viewport leaves the map's types alone: {text}");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
