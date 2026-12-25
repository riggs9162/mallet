//! The texture tool's Face Edit Sheet, with Hammer++'s controls laid out in the cards of
//! the Options window: the current texture, the selected faces' scale, shift, rotation
//! and luxel scale, justify and alignment, then the UV vectors, click mode and smoothing
//! groups folded away; and Hammer's Replace Textures dialog. Values apply as you change
//! them.

use std::collections::BTreeSet;

use eframe::egui::{self, Color32, RichText};
use egui_phosphor::regular as icon;
use glam::DVec3;
use mallet_vmf::displacement::{polygon_corners, DEFAULT_LIGHTMAP_SCALE};
use mallet_vmf::lightmap::{displacement_luxels, smallest_displacement_scale, MAX_DISPLACEMENT_LUXELS};
use mallet_vmf::texture::Justify;
use mallet_vmf::{Side, TexAxis};

use super::chrome::material_preview;
use super::sheet_ui::{card, folding_card, hint, icon_button, muted, row, segmented, LABEL_WIDTH};
use super::texture_browser::Pick;
use super::MalletApp;
use crate::dock_layout::DockPane;
use crate::editor::{Editor, Tool};
use crate::faces::{FaceInfo, FaceValues, ReplaceAction, ReplaceOptions, TextureMode};

const MIXED: Color32 = Color32::from_rgb(230, 170, 60);
/// How wide the Face Edit Sheet's contents are, in points.
const SHEET_WIDTH: f32 = 430.0;

/// What Face Edit remembers between frames.
#[derive(Default)]
pub(super) struct FaceEditState {
    tab: FaceTab,
    /// The selected faces, cached until the map or the selection changes.
    cache: Option<((u64, u64), Vec<FaceInfo>)>,
    treat_as_one: bool,
    /// The Replace Textures dialog.
    pub(super) replace_open: bool,
    pub(super) find: String,
    pub(super) replace: String,
    marked_only: bool,
    action: ReplaceAction,
    mark_only: bool,
    rescale: bool,
    /// The Displacement tab's attribute values.
    displacement: super::displacement_tool::DisplacementDrafts,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FaceTab {
    #[default]
    Material,
    Displacement,
}

impl MalletApp {
    /// Face Edit, shown while the texture tool is active. Closing it leaves the tool.
    pub(super) fn face_edit_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        self.replace_window(ctx, editor);
        if editor.tool != Tool::Texture {
            self.face_edit.cache = None;
            return;
        }
        let key = (editor.scene.geometry_generation, editor.scene.selection_generation);
        if self.face_edit.cache.as_ref().is_none_or(|(cached, _)| *cached != key) {
            let faces = editor.faces(&editor.face_selection);
            self.face_edit.cache = Some((key, faces));
        }
        let faces = self
            .face_edit
            .cache
            .as_ref()
            .map(|(_, faces)| faces.clone())
            .unwrap_or_default();
        let current = editor.material.clone();
        let preview = material_preview(ctx, &mut self.texture_previews, editor, &current);
        let hotspots = editor.hotspots(&current).len();
        let mut open = true;
        let mut browse = false;
        super::dialogs::show(
            ctx,
            DockPane::FaceEdit,
            format!("{} Face Edit Sheet", icon::PAINT_BRUSH),
            Some(&mut open),
            |window| {
                window
                    .id(egui::Id::new("face_edit_sheet"))
                    .default_pos(ctx.screen_rect().right_top() + egui::vec2(-600.0, 110.0))
                    .auto_sized()
                    .collapsible(true)
            },
            |ui| {
                ui.set_width(SHEET_WIDTH);
                let state = &mut self.face_edit;
                let tabs = [
                    (FaceTab::Material, "Material", "Texture, scale, shift, justify and alignment"),
                    (FaceTab::Displacement, "Displacement", "Create, sculpt and blend displacements"),
                ];
                if let Some(tab) = segmented(ui, Some(state.tab), &tabs) {
                    state.tab = tab;
                }
                if state.tab != FaceTab::Displacement {
                    editor.displacement.mode = crate::editor::DisplacementMode::Select;
                }
                ui.add_space(6.0);
                let tallest = ctx.screen_rect().height() - 220.0;
                egui::ScrollArea::vertical().max_height(tallest).show(ui, |ui| match state.tab {
                    FaceTab::Material => {
                        browse = texture_card(ui, editor, state, &faces, preview.as_ref(), hotspots);
                        ui.add_space(6.0);
                        values_card(ui, editor, &faces);
                        ui.add_space(6.0);
                        justify_card(ui, editor, state, &faces);
                        ui.add_space(6.0);
                        more_card(ui, editor, &faces);
                        ui.add_space(4.0);
                        hint(
                            ui,
                            "Right-click a face to apply the texture with the lifted face's values, Alt+right-click \
                             to wrap it on around the edge, Shift+right-click to keep the face's own alignment. \
                             Ctrl+click adds faces, clicking a brush in a 2D view takes all its faces, Alt+click lifts.",
                        );
                    }
                    FaceTab::Displacement => {
                        super::displacement_tool::displacement_tab(ui, editor, &faces, &mut state.displacement);
                    }
                });
            },
        );
        if browse {
            self.open_texture_browser(editor, Pick::Current);
        }
        if !open {
            editor.set_tool(Tool::Select);
        }
    }

    /// Hammer's Replace Textures dialog.
    fn replace_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if !self.face_edit.replace_open {
            return;
        }
        let find = self.face_edit.find.clone();
        let replace = self.face_edit.replace.clone();
        let find_preview = material_preview(ctx, &mut self.texture_previews, editor, &find);
        let replace_preview = material_preview(ctx, &mut self.texture_previews, editor, &replace);
        let mut open = true;
        let mut browse = None;
        let mut finished = false;
        super::dialogs::show(
            ctx,
            DockPane::ReplaceTextures,
            format!("{} Replace Textures", icon::SWAP),
            Some(&mut open),
            |window| window.id(egui::Id::new("replace_textures")).resizable(false).collapsible(false),
            |ui| {
                let state = &mut self.face_edit;
                ui.horizontal_top(|ui| {
                    for (label, text, preview, pick) in [
                        ("Find", &mut state.find, &find_preview, Pick::Find),
                        ("Replace", &mut state.replace, &replace_preview, Pick::Replace),
                    ] {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(label).strong());
                            ui.add(egui::TextEdit::singleline(text).desired_width(200.0));
                            ui.horizontal(|ui| {
                                swatch(ui, preview.as_ref(), 72.0);
                                if ui.button("Browse").clicked() {
                                    browse = Some(pick);
                                }
                            });
                        });
                        ui.add_space(8.0);
                    }
                });
                ui.add_space(6.0);
                ui.horizontal_top(|ui| {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Replace in").strong());
                            ui.radio_value(&mut state.marked_only, true, "Selected objects")
                                .on_hover_text("The selected faces, or every face of the selected brushes");
                            ui.radio_value(&mut state.marked_only, false, "Everything");
                            ui.add_enabled(false, egui::Checkbox::new(&mut false, "Hidden objects too"))
                                .on_disabled_hover_text("Hidden objects are left out. Show them to replace textures on them.");
                        });
                    });
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Action").strong());
                            ui.radio_value(&mut state.action, ReplaceAction::Exact, "Replace exact matches");
                            ui.radio_value(&mut state.action, ReplaceAction::Partial, "Replace partial matches")
                                .on_hover_text("Materials containing the text become the replacement");
                            ui.radio_value(
                                &mut state.action,
                                ReplaceAction::Substitute,
                                "Substitute partial matches",
                            )
                            .on_hover_text("Only the matching part of each name is swapped, such as brick to concrete");
                        });
                    });
                });
                ui.checkbox(&mut state.mark_only, "Do not replace textures (mark found faces)");
                ui.checkbox(
                    &mut state.rescale,
                    "Rescale texture coordinates for the new texture size",
                )
                .on_hover_text("Keep the texture the same size in the world when the new one has another resolution");
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("OK").strong()).clicked() {
                        let within = state.marked_only.then(|| editor.texture_targets());
                        let options = ReplaceOptions {
                            action: state.action,
                            within,
                            mark_only: state.mark_only,
                            rescale: state.rescale,
                        };
                        let replacement = if state.replace.trim().is_empty() {
                            editor.material.clone()
                        } else {
                            state.replace.clone()
                        };
                        match editor.replace_materials(&state.find, &replacement, &options) {
                            Ok(_) => finished = true,
                            Err(error) => editor.message = error,
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        finished = true;
                    }
                });
            },
        );
        if let Some(pick) = browse {
            self.open_texture_browser(editor, pick);
        }
        if !open || finished {
            self.face_edit.replace_open = false;
        }
    }

    /// Opens Replace Textures, searching for a material.
    pub(super) fn open_replace(&mut self, find: &str) {
        self.face_edit.replace_open = true;
        if !find.is_empty() {
            self.face_edit.find = find.to_owned();
        }
    }
}

/// A square texture preview.
fn swatch(ui: &mut egui::Ui, preview: Option<&(egui::TextureHandle, [u32; 2])>, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::click());
    match preview {
        Some((texture, _)) => {
            let full = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            ui.painter().image(texture.id(), rect, full, Color32::WHITE);
        }
        None => {
            ui.painter().rect_filled(rect, 2, Color32::from_gray(20));
        }
    }
    response
}

/// A number field with spin arrows. Dragging, typing, the arrows and the mouse wheel all
/// change it; a held arrow repeats as `repeat` says. An orange dot shows that the selected
/// faces disagree. Returns whether the value changed.
fn spin(ui: &mut egui::Ui, value: &mut f64, step: f64, speed: f64, decimals: usize, mixed: bool, repeat: Repeat) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let drag = egui::DragValue::new(value).speed(speed).max_decimals(decimals);
        let response = ui.add_sized([58.0, 20.0], drag);
        changed |= response.changed();
        if response.hovered() {
            let scroll = ui.input(|input| input.raw_scroll_delta.y);
            if scroll != 0.0 {
                *value += step * f64::from(scroll.signum());
                changed = true;
            }
        }
        if mixed {
            ui.painter()
                .circle_filled(response.rect.right_top() + egui::vec2(-3.0, 3.0), 2.5, MIXED);
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let arrow = |glyph| {
                egui::Button::new(RichText::new(glyph).size(9.0))
                    .frame(false)
                    .min_size(egui::vec2(14.0, 10.0))
                    .sense(egui::Sense::click_and_drag())
            };
            let up = ui.add(arrow(icon::CARET_UP));
            let up = held_steps(ui, &up, repeat);
            let down = ui.add(arrow(icon::CARET_DOWN));
            let down = held_steps(ui, &down, repeat);
            if up != down {
                *value += step * (f64::from(up) - f64::from(down));
                changed = true;
            }
        });
    });
    changed
}

/// How a held spin arrow repeats.
#[derive(Clone, Copy)]
struct Repeat {
    /// Seconds the arrow has to be held before it starts repeating.
    delay: f64,
    /// Steps a second when it starts repeating.
    rate: f64,
}

/// How many steps a spin arrow takes this frame. Pressing it takes one step at once; holding
/// it past the repeat delay keeps stepping, starting at the repeat rate and speeding up to
/// five times that after a few seconds.
fn held_steps(ui: &egui::Ui, response: &egui::Response, repeat: Repeat) -> u32 {
    let id = response.id.with("held_steps");
    if !response.is_pointer_button_down_on() {
        ui.data_mut(|data| data.remove::<(f64, u32)>(id));
        return 0;
    }
    let now = ui.input(|input| input.time);
    ui.ctx().request_repaint();
    let Some((start, taken)) = ui.data(|data| data.get_temp::<(f64, u32)>(id)) else {
        ui.data_mut(|data| data.insert_temp(id, (now, 1_u32)));
        return 1;
    };
    let total = 1 + repeats_after(now - start - repeat.delay, repeat.rate);
    ui.data_mut(|data| data.insert_temp(id, (start, total)));
    total.saturating_sub(taken)
}

/// Repeated steps taken in `held` seconds of repeating, at a rate that climbs from `rate`
/// to five times `rate` steps a second over the first four seconds.
fn repeats_after(held: f64, rate: f64) -> u32 {
    if held <= 0.0 {
        return 0;
    }
    let ramp = held.min(4.0);
    let steps = rate * (ramp + ramp * ramp / 2.0) + 5.0 * rate * (held - 4.0).max(0.0);
    steps as u32
}

/// Whether the selected faces disagree on a value.
fn mixed(faces: &[FaceInfo], value: impl Fn(&FaceInfo) -> f64) -> bool {
    let Some(first) = faces.first() else { return false };
    let first = value(first);
    faces.iter().any(|face| (value(face) - first).abs() > 1e-6)
}

/// A small fixed-width button.
fn small(ui: &mut egui::Ui, text: &str, hint: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(text).size(11.0)).min_size(egui::vec2(22.0, 20.0)))
        .on_hover_text(hint)
        .clicked()
}

/// Under the luxel scale of a displaced face: how many luxels its lightmap has each way,
/// and a warning when that is more than VBSP allows, with the finest scale that fits.
fn displacement_luxels_label(ui: &mut egui::Ui, face: &FaceInfo) {
    if face.side.dispinfo().is_none() {
        return;
    }
    let corners = polygon_corners(&face.polygon);
    let scale = face.side.lightmap_scale.unwrap_or(DEFAULT_LIGHTMAP_SCALE);
    let (Some([width, height]), Some(smallest)) =
        (displacement_luxels(&corners, scale), smallest_displacement_scale(&corners))
    else {
        return;
    };
    let text = format!("{width} × {height} luxels");
    let fits = width.max(height) <= MAX_DISPLACEMENT_LUXELS;
    let label = if fits {
        ui.weak(text)
    } else {
        ui.colored_label(ui.visuals().warn_fg_color, format!("{text}, too big"))
    };
    label.on_hover_text(format!(
        "The displacement's lightmap at this luxel scale. VBSP allows at most {MAX_DISPLACEMENT_LUXELS} luxels a side \
         and stretches bigger ones to fit, blurring their shadows. The finest scale that fits this face is {smallest}; \
         setting a finer one gives it {smallest} instead."
    ));
}

/// The current texture: its preview, name and size, the field to type or pick a recent
/// one, Browse, Mark and Replace, and Apply. Returns whether the texture browser should
/// open.
fn texture_card(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    state: &mut FaceEditState,
    faces: &[FaceInfo],
    preview: Option<&(egui::TextureHandle, [u32; 2])>,
    hotspots: usize,
) -> bool {
    let mut browse = false;
    let selected: BTreeSet<u32> = faces.iter().map(|face| face.side.id).collect();
    card(ui, icon::IMAGE, "Texture", |ui| {
        ui.horizontal_top(|ui| {
            if swatch(ui, preview, 72.0).on_hover_text("Browse materials").clicked() {
                browse = true;
            }
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let width = ui.available_width() - 26.0;
                    ui.add(egui::TextEdit::singleline(&mut editor.material).desired_width(width));
                    ui.add_enabled_ui(!editor.recent_materials.is_empty(), |ui| {
                        ui.menu_button(icon::CARET_DOWN, |ui| {
                            for material in editor.recent_materials.clone() {
                                if ui
                                    .selectable_label(material.eq_ignore_ascii_case(&editor.material), &material)
                                    .clicked()
                                {
                                    editor.material = material;
                                    ui.close_menu();
                                }
                            }
                        })
                        .response
                        .on_hover_text("Recently used textures");
                    });
                });
                let size = preview.map_or_else(String::new, |(_, [width, height])| format!("{width} × {height}"));
                let details = match hotspots {
                    0 => size,
                    count => format!("{size}  ·  hotspot texture, {count} rectangles: apply it, then Fit"),
                };
                if !details.is_empty() {
                    hint(ui, &details);
                }
                ui.horizontal(|ui| {
                    if icon_button(ui, icon::MAGNIFYING_GLASS, "Browse", "Pick a texture in the texture browser") {
                        browse = true;
                    }
                    if icon_button(ui, icon::CHECK_SQUARE, "Mark", "Select every face that uses this texture") {
                        let material = editor.material.clone();
                        editor.mark_material(&material);
                    }
                    if icon_button(ui, icon::SWAP, "Replace", "Replace one texture with another across the map") {
                        state.replace_open = true;
                        if let Some(face) = faces.first() {
                            state.find = face.side.material.clone();
                        }
                    }
                });
            });
        });
        ui.add_space(2.0);
        ui.add_enabled_ui(!faces.is_empty(), |ui| {
            ui.horizontal(|ui| {
                let apply = egui::Button::new(RichText::new(format!("{} Apply", icon::PAINT_ROLLER)).strong());
                if ui
                    .add(apply)
                    .on_hover_text("Put this texture on the selected faces")
                    .clicked()
                {
                    let material = editor.material.clone();
                    if let Err(error) = editor.apply_material(&selected, &material) {
                        editor.message = error;
                    }
                }
                if icon_button(
                    ui,
                    icon::EYE_SLASH,
                    "Apply nodraw",
                    "Put tools/toolsnodraw on the selected faces, keeping the current texture",
                ) {
                    if let Err(error) = editor.apply_material(&selected, "TOOLS/TOOLSNODRAW") {
                        editor.message = error;
                    }
                }
            });
        });
    });
    browse
}

/// Texture scale (with halve and double), shift (with random shift), rotation and luxel
/// scale, which apply as they change.
fn values_card(ui: &mut egui::Ui, editor: &mut Editor, faces: &[FaceInfo]) {
    let interface = &editor.config.interface;
    let repeat = Repeat {
        delay: interface.spin_delay_seconds(),
        rate: interface.spin_repeat_rate(),
    };
    let selected: BTreeSet<u32> = faces.iter().map(|face| face.side.id).collect();
    let side = faces.first().map_or_else(empty_side, |face| face.side.clone());
    let mut values = FaceValues::default();
    let mut group = None;
    let mut random = None;
    let mut rescale = None;
    card(ui, icon::ARROWS_OUT, "Scale and shift", |ui| {
        ui.add_enabled_ui(!faces.is_empty(), |ui| {
            egui::Grid::new("face_values")
                .num_columns(3)
                .spacing([10.0, 6.0])
                .min_col_width(0.0)
                .show(ui, |ui| {
                    ui.label("");
                    ui.label(RichText::new("X").color(muted(ui)));
                    ui.label(RichText::new("Y").color(muted(ui)));
                    ui.end_row();
                    ui.label(RichText::new("Scale").color(muted(ui)));
                    for index in 0..2 {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let mut scale = [side.uaxis.scale, side.vaxis.scale][index];
                            let differ = mixed(faces, |face| [face.side.uaxis.scale, face.side.vaxis.scale][index]);
                            if spin(ui, &mut scale, 0.05, 0.005, 4, differ, repeat) {
                                values.scale[index] = Some(scale);
                                group = Some(["scale_x", "scale_y"][index]);
                            }
                            let axis = if index == 0 { "width" } else { "height" };
                            if small(
                                ui,
                                "½",
                                &format!("Halve the {axis}: the texture repeats twice as often, pinned at the face's corner"),
                            ) {
                                rescale = Some((index == 0, 0.5));
                            }
                            if small(
                                ui,
                                "×2",
                                &format!("Double the {axis}: the texture repeats half as often, pinned at the face's corner"),
                            ) {
                                rescale = Some((index == 0, 2.0));
                            }
                        });
                    }
                    ui.end_row();
                    ui.label(RichText::new("Shift").color(muted(ui)));
                    for index in 0..2 {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let mut shift = [side.uaxis.offset, side.vaxis.offset][index];
                            let differ = mixed(faces, |face| [face.side.uaxis.offset, face.side.vaxis.offset][index]);
                            if spin(ui, &mut shift, 1.0, 1.0, 2, differ, repeat) {
                                values.shift[index] = Some(shift);
                                group = Some(["shift_x", "shift_y"][index]);
                            }
                            if small(
                                ui,
                                icon::DICE_FIVE,
                                "Shift each selected face by a random amount, so repeated faces such as stair steps differ",
                            ) {
                                random = Some(index == 0);
                            }
                        });
                    }
                    ui.end_row();
                    ui.label(RichText::new("Rotation").color(muted(ui)));
                    let mut rotation = side.rotation.unwrap_or(0.0);
                    let differ = mixed(faces, |face| face.side.rotation.unwrap_or(0.0));
                    if spin(ui, &mut rotation, 1.0, 1.0, 2, differ, repeat) {
                        values.rotation = Some(rotation);
                        group = Some("rotation");
                    }
                    ui.label("");
                    ui.end_row();
                    ui.label(RichText::new("Luxel scale").color(muted(ui))).on_hover_text(
                        "World units per luxel of the lightmap: lower is sharper shadows and a bigger lightmap",
                    );
                    let mut luxels = f64::from(side.lightmap_scale.unwrap_or(DEFAULT_LIGHTMAP_SCALE));
                    let differ = mixed(faces, |face| f64::from(face.side.lightmap_scale.unwrap_or(DEFAULT_LIGHTMAP_SCALE)));
                    if spin(ui, &mut luxels, 1.0, 0.2, 0, differ, repeat) {
                        values.lightmap_scale = Some(luxels.round().clamp(1.0, 1024.0) as u32);
                        group = Some("lightmap");
                    }
                    match faces.first() {
                        Some(face) => displacement_luxels_label(ui, face),
                        None => {
                            ui.label("");
                        }
                    }
                    ui.end_row();
                });
        });
    });
    if let Some(group) = group {
        if let Err(error) = editor.set_face_values(&selected, values, Some(group)) {
            editor.message = error;
        }
    }
    if let Some(horizontal) = random {
        if let Err(error) = editor.random_shift(&selected, horizontal) {
            editor.message = error;
        }
    }
    if let Some((horizontal, factor)) = rescale {
        if let Err(error) = editor.scale_axis(&selected, horizontal, factor) {
            editor.message = error;
        }
    }
}

/// The justify pad, alignment to the world or the face, and Treat as one.
fn justify_card(ui: &mut egui::Ui, editor: &mut Editor, state: &mut FaceEditState, faces: &[FaceInfo]) {
    let selected: BTreeSet<u32> = faces.iter().map(|face| face.side.id).collect();
    card(ui, icon::ALIGN_CENTER_HORIZONTAL, "Justify and align", |ui| {
        ui.add_enabled_ui(!faces.is_empty(), |ui| {
            ui.horizontal_top(|ui| {
                let mut justify = None;
                egui::Grid::new("justify_pad").spacing([2.0, 2.0]).show(ui, |ui| {
                    let pad = [
                        [
                            Some((Justify::Fit, "Fit", "Fit the texture once across the face. On a hotspot texture, \
                                each face gets the rectangle that suits its shape best; press again for another pick, or hold \
                                Alt for the alternate rectangles")),
                            Some((Justify::Top, icon::ARROW_UP, "Top")),
                            None,
                        ],
                        [
                            Some((Justify::Left, icon::ARROW_LEFT, "Left")),
                            Some((Justify::Center, icon::CROSSHAIR_SIMPLE, "Center")),
                            Some((Justify::Right, icon::ARROW_RIGHT, "Right")),
                        ],
                        [None, Some((Justify::Bottom, icon::ARROW_DOWN, "Bottom")), None],
                    ];
                    for line in pad {
                        for cell in line {
                            match cell {
                                Some((how, text, hint)) => {
                                    if square(ui, text, hint) {
                                        justify = Some(how);
                                    }
                                }
                                None => {
                                    ui.label("");
                                }
                            }
                        }
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        if icon_button(ui, icon::ARROWS_HORIZONTAL, "Fit width", "Fit the texture once across the width, keeping its proportions") {
                            justify = Some(Justify::FitWidth);
                        }
                        if icon_button(ui, icon::ARROWS_VERTICAL, "Fit height", "Fit the texture once down the height, keeping its proportions") {
                            justify = Some(Justify::FitHeight);
                        }
                    });
                    ui.checkbox(&mut state.treat_as_one, "Treat as one")
                        .on_hover_text("Justify the selected faces together, so the texture runs across them");
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Align to").color(muted(ui)));
                        let (world, face) = alignment_of(faces);
                        let current = if world {
                            Some(false)
                        } else if face {
                            Some(true)
                        } else {
                            None
                        };
                        let options = [
                            (false, "World", "Line the texture up with the world axes, as walls and floors usually are"),
                            (true, "Face", "Line the texture up with the face, so it follows a slope or a turned brush"),
                        ];
                        if let Some(to_face) = segmented(ui, current, &options) {
                            if let Err(error) = editor.align_faces(&selected, to_face) {
                                editor.message = error;
                            }
                        }
                    });
                });
                if let Some(how) = justify {
                    let alternates = ui.input(|input| input.modifiers.alt);
                    if let Err(error) = editor.justify_faces(&selected, how, state.treat_as_one, alternates) {
                        editor.message = error;
                    }
                }
            });
        });
    });
}

/// A square button of the justify pad.
fn square(ui: &mut egui::Ui, text: &str, hint: &str) -> bool {
    ui.add(egui::Button::new(text).min_size(egui::vec2(28.0, 24.0)))
        .on_hover_text(hint)
        .clicked()
}

/// What is used less often, folded away: the UV vectors, the click mode, smoothing
/// groups and the selection tint.
fn more_card(ui: &mut egui::Ui, editor: &mut Editor, faces: &[FaceInfo]) {
    folding_card(ui, icon::DOTS_THREE, "UV vectors, click mode and smoothing", |ui| {
        uv_section(ui, editor, faces);
        ui.add_space(4.0);
        row(ui, "Click mode", |ui| {
            egui::ComboBox::from_id_salt("texture_mode")
                .selected_text(editor.texture_mode.label())
                .width(170.0)
                .show_ui(ui, |ui| {
                    for mode in TextureMode::ALL {
                        ui.selectable_value(&mut editor.texture_mode, mode, mode.label())
                            .on_hover_text(mode.description());
                    }
                })
                .response
                .on_hover_text(editor.texture_mode.description());
        });
        ui.horizontal(|ui| {
            ui.add_space(LABEL_WIDTH + ui.spacing().item_spacing.x);
            ui.add_enabled_ui(!faces.is_empty(), |ui| smoothing_groups(ui, editor, faces));
            ui.toggle_value(&mut editor.overlay.hide_face_mask, "Hide tint")
                .on_hover_text("Draw the selected faces without their red tint");
        });
    });
}

/// The U and V axis vectors, which can skew or turn a texture freely.
fn uv_section(ui: &mut egui::Ui, editor: &mut Editor, faces: &[FaceInfo]) {
    let Some(first) = faces.first() else {
        hint(ui, "Select a face to see its UV vectors.");
        return;
    };
    let selected: BTreeSet<u32> = faces.iter().map(|face| face.side.id).collect();
    let mut values = FaceValues::default();
    let mut group = None;
    for (row_index, (name, axis)) in [("U vector", first.side.uaxis.axis), ("V vector", first.side.vaxis.axis)]
        .into_iter()
        .enumerate()
    {
        row(ui, name, |ui| {
            let mut vector = axis.to_array();
            let mut row_changed = false;
            for component in &mut vector {
                let drag = egui::DragValue::new(component).speed(0.01).max_decimals(4);
                row_changed |= ui.add_sized([70.0, 20.0], drag).changed();
            }
            if row_changed {
                values.axes[row_index] = Some(DVec3::from_array(vector));
                group = Some(["u_vector", "v_vector"][row_index]);
            }
        });
    }
    if let Some(group) = group {
        if let Err(error) = editor.set_face_values(&selected, values, Some(group)) {
            editor.message = error;
        }
    }
}

/// Which alignments the faces have now: (all world aligned, all face aligned).
fn alignment_of(faces: &[FaceInfo]) -> (bool, bool) {
    if faces.is_empty() {
        return (false, false);
    }
    let matches = |face: &FaceInfo, to_face: bool| {
        let mut aligned = face.side.clone();
        aligned.align(to_face);
        aligned
            .uaxis
            .axis
            .abs_diff_eq(face.side.uaxis.axis.normalize_or_zero(), 1e-3)
            && aligned
                .vaxis
                .axis
                .abs_diff_eq(face.side.vaxis.axis.normalize_or_zero(), 1e-3)
    };
    (
        faces.iter().all(|face| matches(face, false)),
        faces.iter().all(|face| matches(face, true)),
    )
}

/// A menu of the 24 smoothing groups, set on every selected face.
fn smoothing_groups(ui: &mut egui::Ui, editor: &mut Editor, faces: &[FaceInfo]) {
    let groups = faces.first().and_then(|face| face.side.smoothing_groups).unwrap_or(0);
    let mut changed = None;
    ui.menu_button("Smoothing groups", |ui| {
        hint(ui, "Faces in a shared group get smooth lighting across their edges.");
        egui::Grid::new("smoothing_groups")
            .num_columns(6)
            .spacing([6.0, 4.0])
            .show(ui, |ui| {
                for group in 0..24u32 {
                    let mut on = groups & (1 << group) != 0;
                    if ui.checkbox(&mut on, format!("{}", group + 1)).changed() {
                        changed = Some(if on {
                            groups | (1 << group)
                        } else {
                            groups & !(1 << group)
                        });
                    }
                    if group % 6 == 5 {
                        ui.end_row();
                    }
                }
            });
        if ui.button("Clear all").clicked() {
            changed = Some(0);
        }
    });
    if let Some(groups) = changed {
        let selected: BTreeSet<u32> = faces.iter().map(|face| face.side.id).collect();
        let values = FaceValues {
            smoothing_groups: Some(groups),
            ..FaceValues::default()
        };
        if let Err(error) = editor.set_face_values(&selected, values, None) {
            editor.message = error;
        }
    }
}

/// A side with default values, so the fields can show while no face is selected.
fn empty_side() -> Side {
    let axis = |axis: DVec3| TexAxis {
        axis,
        offset: 0.0,
        scale: 0.25,
    };
    Side {
        id: 0,
        plane: [DVec3::ZERO; 3],
        material: String::new(),
        uaxis: axis(DVec3::X),
        vaxis: axis(DVec3::NEG_Y),
        rotation: Some(0.0),
        lightmap_scale: Some(16),
        smoothing_groups: Some(0),
        extra: Vec::new(),
        extra_slots: Vec::new(),
    }
}


