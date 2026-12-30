//! The menus that open on a right-click in a viewport. With the selection tool, like
//! Hammer's: what can be done to the selection, the clipboard, plus Mesh to Geometry and
//! Carve with Props for props and Export Selection for geometry. With the block tool: creating or cancelling the box being drawn.

use std::path::{Path, PathBuf};

use eframe::egui::{self, Response};

use super::{menu_item, MalletApp};
use crate::editor::{Editor, PasteAt, PasteOptions, SelectMode};
use crate::gltf_export::{GltfOptions, GltfOrigin};
use crate::keymap::Action;
use crate::prop_brushes::{PropBrushOptions, PropCut, PropShape};
use crate::scene::Owner;

/// What the menu's Mesh to Geometry and Export Selection entries remember between uses.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ContextMenuState {
    pub options: PropBrushOptions,
    pub export: GltfOptions,
    /// Where the menu's Paste puts objects: where the menu was opened.
    pub paste_at: Option<PasteAt>,
}

impl MalletApp {
    /// Opens the selection menu on a right-click in a viewport. Right-clicking something
    /// that is not selected selects it first, as Hammer does; right-clicking empty space
    /// keeps the selection.
    pub(super) fn selection_context_menu(&mut self, response: &Response, hit: Option<Owner>, editor: &mut Editor) {
        if response.secondary_clicked() {
            self.context_menu.paste_at = Some(editor.paste_point());
            if let Some(owner) = hit.filter(|owner| !editor.selection.contains(owner)) {
                editor.select([owner], SelectMode::Replace);
            }
        }
        let mut chosen = None;
        let mut convert = None;
        let mut cut = None;
        let mut carve_options = editor.prop_carve;
        let mut paste = false;
        let mut export = None;
        let can_paste = !editor.clipboard.is_empty();
        let selected = !editor.selection.is_empty();
        let options = &mut self.context_menu.options;
        let export_options = &mut self.context_menu.export;
        let keymap = &self.keymap;
        response.context_menu(|ui| {
            ui.set_min_width(180.0);
            let props = editor.selected_props().len();
            let mesh_menu = |ui: &mut egui::Ui| {
                let collision = ui
                    .button("From Collision Model")
                    .on_hover_text("One brush per convex piece of the prop's collision model (.phy): few brushes, shaped like what players bump into.");
                if collision.clicked() {
                    convert = Some(PropShape::Collision);
                    ui.close_menu();
                }
                let mesh = ui
                    .button("From Visual Mesh")
                    .on_hover_text("Splits the model you see into nearly convex parts: closer to its look, with more brushes.");
                if mesh.clicked() {
                    convert = Some(PropShape::Mesh);
                    ui.close_menu();
                }
                ui.separator();
                ui.checkbox(&mut options.detail, "Put in func_detail");
                ui.checkbox(&mut options.keep_props, "Keep the props");
            };
            ui.add_enabled_ui(props > 0, |ui| {
                let label = if props > 1 {
                    format!("Mesh to Geometry ({props} props)")
                } else {
                    "Mesh to Geometry".to_owned()
                };
                ui.menu_button(label, mesh_menu)
                    .response
                    .on_disabled_hover_text("Select a prop with a model to rebuild it as brushes.");
            });
            let carve_menu = |ui: &mut egui::Ui| {
                let bounds = ui
                    .button("With Bounding Box")
                    .on_hover_text("Cuts the box around the model out of the brushes it reaches into: a clean, square hole for a door or a window. The prop stays.");
                if bounds.clicked() {
                    cut = Some(PropCut::Box);
                    ui.close_menu();
                }
                let collision = ui
                    .button("With Collision Model")
                    .on_hover_text("Cuts the prop's collision model (.phy) out instead: a hole that follows its shape, as for a pipe through a wall.");
                if collision.clicked() {
                    cut = Some(PropCut::Collision);
                    ui.close_menu();
                }
                ui.separator();
                ui.checkbox(&mut carve_options.through, "Cut all the way through")
                    .on_hover_text("Carries the cut on through each brush, so a thin door opens a doorway in a thicker wall. A flat prop cuts along its own thin direction, any other where the brush is thinnest. Off leaves a pocket the size of the prop.");
                ui.checkbox(&mut carve_options.snap, "Snap box to grid")
                    .on_hover_text("Moves the sides of the box onto grid lines within 2 units of them while Snap to Grid is on, trying finer grids down to whole units, so a door 48.5 units wide gets a doorway of 48. A prop turned off the grid's axes is cut where it stands.");
                ui.horizontal(|ui| {
                    ui.label("Padding");
                    ui.add(egui::DragValue::new(&mut carve_options.padding).speed(0.25).range(-64.0..=256.0))
                        .on_hover_text("How far, in units, the box is grown past the model on every side, as for a door frame wider than its door.");
                });
            };
            ui.add_enabled_ui(props > 0, |ui| {
                let label = if props > 1 {
                    format!("Carve with Props ({props} props)")
                } else {
                    "Carve with Prop".to_owned()
                };
                ui.menu_button(label, carve_menu).response.on_disabled_hover_text(
                    "Select a prop with a model to cut a hole that fits it into the brushes around it.",
                );
            });
            let export_menu = |ui: &mut egui::Ui| {
                let binary = ui
                    .button("glTF Binary (.glb)...")
                    .on_hover_text("One file holding the geometry and its textures, for Blender and other modelling programs.");
                if binary.clicked() {
                    export = Some("glb");
                    ui.close_menu();
                }
                let text = ui
                    .button("glTF (.gltf)...")
                    .on_hover_text("A text file with the geometry in a .bin and the textures as PNG files beside it.");
                if text.clicked() {
                    export = Some("gltf");
                    ui.close_menu();
                }
                ui.separator();
                ui.checkbox(&mut export_options.textures, "Include textures");
                ui.checkbox(&mut export_options.decals, "Include overlays and decals")
                    .on_hover_text("Takes along the overlays and decals that lie on the exported brushes, without selecting them.");
                ui.checkbox(&mut export_options.metres, "Scale to metres")
                    .on_hover_text("Sixteen units to the foot, as in the game. Off keeps one unit as one unit.");
                ui.separator();
                ui.label("Origin");
                ui.radio_value(&mut export_options.origin, GltfOrigin::Center, "Center")
                    .on_hover_text("The middle of the selection.");
                ui.radio_value(&mut export_options.origin, GltfOrigin::Base, "Bottom center")
                    .on_hover_text("The middle of the selection's underside, so the model stands on the ground.");
                ui.radio_value(&mut export_options.origin, GltfOrigin::Map, "Map origin")
                    .on_hover_text("Keeps the selection where it is in the map.");
            };
            ui.add_enabled_ui(editor.can_export_geometry(), |ui| {
                ui.menu_button("Export Selection", export_menu)
                    .response
                    .on_disabled_hover_text("Select brushes, displacements or props to export them as a model.");
            });
            ui.separator();
            ui.add_enabled_ui(selected, |ui| {
                menu_item(ui, keymap, "Cut", Action::Cut, &mut chosen);
                menu_item(ui, keymap, "Copy", Action::Copy, &mut chosen);
            });
            ui.add_enabled_ui(can_paste, |ui| {
                let button = egui::Button::new("Paste").shortcut_text(keymap.label(Action::Paste));
                if ui.add(button).on_hover_text("Paste where the menu was opened").clicked() {
                    paste = true;
                    ui.close_menu();
                }
                menu_item(ui, keymap, "Paste Special...", Action::PasteSpecial, &mut chosen);
            });
            ui.separator();
            ui.add_enabled_ui(selected, |ui| {
                menu_item(ui, keymap, "Transform...", Action::Transform, &mut chosen);
                menu_item(ui, keymap, "Snap Selected to Grid", Action::SnapToGrid, &mut chosen);
                menu_item(ui, keymap, "Group", Action::Group, &mut chosen);
                menu_item(ui, keymap, "Ungroup", Action::Ungroup, &mut chosen);
                menu_item(ui, keymap, "Move to VisGroup...", Action::MoveToVisGroup, &mut chosen);
                menu_item(ui, keymap, "Carve", Action::Carve, &mut chosen);
                menu_item(ui, keymap, "Make Hollow...", Action::MakeHollow, &mut chosen);
                menu_item(ui, keymap, "Merge Brushes...", Action::MergeBrushes, &mut chosen);
                menu_item(ui, keymap, "Tie to Entity", Action::TieToEntity, &mut chosen);
                menu_item(ui, keymap, "Move to World", Action::MoveToWorld, &mut chosen);
                menu_item(ui, keymap, "Drop to Floor", Action::DropToFloor, &mut chosen);
                super::instance_browser::instance_menu(ui, editor);
                menu_item(ui, keymap, "Propper...", Action::Propper, &mut chosen);
                menu_item(ui, keymap, "Delete", Action::DeleteSelection, &mut chosen);
                menu_item(ui, keymap, "Select None", Action::ClearSelection, &mut chosen);
                ui.separator();
                menu_item(ui, keymap, "Properties", Action::Properties, &mut chosen);
            });
        });
        if let Some(shape) = convert {
            if let Err(error) = editor.props_to_brushes(shape, self.context_menu.options) {
                editor.message = format!("Mesh to Geometry: {error}");
            }
        }
        editor.prop_carve = carve_options;
        if let Some(cut) = cut {
            editor.prop_carve.cut = cut;
            if let Err(error) = editor.carve_with_props(editor.prop_carve) {
                editor.message = format!("Carve with Props: {error}");
            }
        }
        if let Some(extension) = export {
            if let Some(path) = export_dialog(editor, extension) {
                if let Err(error) = editor.export_selection_gltf(&path, self.context_menu.export) {
                    editor.message = format!("Export Selection: {error}");
                }
            }
        }
        if paste {
            let at = self.context_menu.paste_at.unwrap_or_else(|| editor.paste_point());
            if let Err(error) = editor.paste(at, &PasteOptions::default()) {
                editor.message = error;
            }
        }
        if let Some(action) = chosen {
            self.dispatch(action, editor);
        }
    }

    /// Opens the block tool's menu on a right-click in a view, before the box is made:
    /// Create Object makes the pending box (as Enter does) and Cancel Box drops it (as
    /// Escape does). Both need a box drawn first.
    pub(super) fn block_context_menu(&mut self, response: &Response, editor: &mut Editor) {
        let pending = editor.overlay.block.is_some();
        let mut chosen = None;
        let keymap = &self.keymap;
        response.context_menu(|ui| {
            ui.set_min_width(180.0);
            ui.add_enabled_ui(pending, |ui| {
                menu_item(ui, keymap, "Create Object", Action::CreateBlock, &mut chosen);
                menu_item(ui, keymap, "Cancel Box", Action::ClearSelection, &mut chosen);
            });
            if !pending {
                ui.label("Drag out a box in a view first.");
            }
        });
        if let Some(action) = chosen {
            self.dispatch(action, editor);
        }
    }
}

/// Asks where Export Selection writes its file, offering the map's name with `extension`.
/// A name typed without an extension gets it.
fn export_dialog(editor: &Editor, extension: &str) -> Option<PathBuf> {
    let name = editor.document.as_ref()?.file_name();
    let stem = Path::new(&name)
        .file_stem()
        .map_or_else(|| name.clone(), |stem| stem.to_string_lossy().into_owned());
    let filter = if extension == "glb" { "glTF Binary" } else { "glTF" };
    let path = rfd::FileDialog::new()
        .set_title("Export Selection")
        .add_filter(filter, &[extension])
        .set_file_name(format!("{stem}.{extension}"))
        .save_file()?;
    if path.extension().is_some() {
        Some(path)
    } else {
        Some(path.with_extension(extension))
    }
}
