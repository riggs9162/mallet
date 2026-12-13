//! The texture tool's Displacement tab and painting displacements in the 3D view, as
//! Hammer's Face Edit sheet does them: Create, Destroy, Paint Geometry, Paint Alpha,
//! Invert Alpha, Sculpt, Subdivide, Noise and Sew, with the settings of the tool in use,
//! and the vertices Displacement Edge Collapse shows.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, PointerButton, Pos2, Rect, Response, Stroke};
use egui_phosphor::regular as icon;
use glam::{DVec2, DVec3};
use mallet_vmf::displacement::{
    BlendMeasure, BlendTarget, Effect, Falloff, StrokeMemory, CARVE_PROFILE, FLAG_NO_HULL, FLAG_NO_PHYSICS,
    FLAG_NO_RAY, MAX_POWER, MIN_POWER,
};

use super::sheet_ui::{card, hint, icon_button, row, segmented, LABEL_WIDTH};
use super::{MalletApp, PointerState};
use crate::editor::{
    effect_label, AxisChoice, DisplacementMode, Editor, SculptDirection, SculptSettings, SculptTool, Tool,
    MAX_SMOOTH_PASSES,
};
use crate::faces::FaceInfo;
use crate::scene::next_generation;
use crate::view3d::Camera3D;

/// How often a brush held still applies again.
const PAINT_INTERVAL: Duration = Duration::from_millis(60);
/// How far a dragged brush moves, as a share of its radius, before it applies again.
const PAINT_SPACING: f64 = 0.25;
const BRUSH_COLOR: Color32 = Color32::from_rgb(255, 220, 60);
const BRUSH_SEGMENTS: usize = 48;
/// How far, in points, a sculpt brush moves before it applies again.
const SCULPT_SPACING: f32 = 3.0;
/// The smallest and largest sculpt brush radius, in points.
const SCULPT_RADII: std::ops::RangeInclusive<f64> = 4.0..=1000.0;
/// The colour of the vertices Displacement Edge Collapse shows, Hammer's pink.
const COLLAPSED_COLOR: Color32 = Color32::from_rgb(255, 0, 255);
/// Half the size, in points, of a collapsed vertex's square.
const COLLAPSED_HALF_SIZE: f32 = 3.0;

/// A sculpt stroke in progress in a 3D view.
#[derive(Debug)]
pub(super) struct SculptStroke {
    slot: usize,
    /// The undo group of the stroke's steps.
    group: u64,
    /// Ctrl was held when it began: pull, or take the texture away.
    reverse: bool,
    /// Shift was held when it began: smooth.
    smooth: bool,
    /// Where the brush last applied, and when.
    last: Option<(Instant, Pos2)>,
    /// How far Attenuated has moved each vertex this stroke.
    memory: StrokeMemory,
}

/// A right-button drag resizing the sculpt brush: where it began and the radius then.
#[derive(Clone, Copy, Debug)]
pub(super) struct BrushResize {
    slot: usize,
    start: Pos2,
    radius: f64,
}

/// A paint stroke in progress in a 3D view.
#[derive(Clone, Copy, Debug)]
pub(super) struct PaintStroke {
    slot: usize,
    /// The undo group of the stroke's dabs.
    group: u64,
    /// Painted with the right button, so raising lowers.
    reverse: bool,
    /// When and where the brush last applied.
    last: Option<(Instant, DVec3)>,
}

/// Where the paint brush sits on the selected displacements under the mouse.
#[derive(Clone, Copy, Debug)]
pub(super) struct BrushSpot {
    slot: usize,
    point: DVec3,
    normal: DVec3,
}

/// What the Displacement tab keeps between frames: the numbers typed for the
/// Elevation and Scale attributes.
#[derive(Clone, Debug)]
pub(super) struct DisplacementDrafts {
    elevation: f64,
    scale: f64,
}

impl Default for DisplacementDrafts {
    fn default() -> Self {
        Self {
            elevation: 0.0,
            scale: 1.0,
        }
    }
}

/// The Displacement tab: which tool clicks in the 3D view use, then for Select the cards
/// of Create, the attributes, shape and blend, or the settings of the paint tool in use.
pub(super) fn displacement_tab(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    faces: &[FaceInfo],
    drafts: &mut DisplacementDrafts,
) {
    let sides: BTreeSet<u32> = faces.iter().map(|face| face.side.id).collect();
    let displaced: Vec<&FaceInfo> = faces.iter().filter(|face| face.side.dispinfo().is_some()).collect();
    let any_displacement = !displaced.is_empty();
    let modes = [
        (
            DisplacementMode::Select,
            "Select",
            "Click faces to select them, as the texture tool does",
        ),
        (
            DisplacementMode::PaintGeometry,
            "Paint geometry",
            "Drag over the selected displacements in the 3D view to raise them; the right button lowers",
        ),
        (
            DisplacementMode::PaintAlpha,
            "Paint alpha",
            "Drag over the selected displacements in the 3D view to blend in a two-texture material's second \
             texture; the right button takes it away",
        ),
        (
            DisplacementMode::Sculpt,
            "Sculpt",
            "Push, carve, smooth or blend the selected displacements with a brush that is a circle on the screen",
        ),
    ];
    ui.horizontal(|ui| {
        if let Some(mode) = segmented(ui, Some(editor.displacement.mode), &modes) {
            editor.displacement.mode = mode;
        }
    });
    ui.add_space(6.0);
    match editor.displacement.mode {
        DisplacementMode::Select => {
            create_card(ui, editor, &sides, !faces.is_empty(), any_displacement);
            ui.add_space(6.0);
            attributes(ui, editor, &sides, &displaced, drafts);
            ui.add_space(6.0);
            shape_card(ui, editor, &sides, any_displacement);
            ui.add_space(6.0);
            blend_card(ui, editor, &sides, any_displacement);
        }
        DisplacementMode::PaintGeometry => {
            card(ui, icon::MOUNTAINS, "Paint geometry", |ui| paint_settings(ui, editor, false));
        }
        DisplacementMode::PaintAlpha => {
            card(ui, icon::DROP_HALF, "Paint alpha", |ui| paint_settings(ui, editor, true));
        }
        DisplacementMode::Sculpt => {
            card(ui, icon::HAND_GRABBING, "Sculpt", |ui| {
                sculpt_settings(ui, &mut editor.displacement.sculpt);
            });
        }
    }
    ui.add_space(4.0);
    let summary = match (faces.len(), displaced.len()) {
        (0, _) => "No faces selected. Click faces in the 3D view; Ctrl+click adds more.".to_owned(),
        (1, 1) => "1 face selected, a displacement.".to_owned(),
        (1, _) => "1 face selected, not a displacement.".to_owned(),
        (count, 0) => format!("{count} faces selected, none of them displacements."),
        (count, shown) => format!("{count} faces selected, {shown} of them displacements."),
    };
    hint(ui, &summary);
    let mut result = None;
    ui.add_enabled_ui(any_displacement, |ui| {
        if icon_button(
            ui,
            icon::SELECTION_PLUS,
            "Select adjacent",
            "Add every displacement that meets a selected one, along any of its four edges or at a corner; \
             click again to grow the selection further",
        ) {
            result = Some(editor.select_adjacent_displacements(&sides));
        }
    });
    report(editor, result);
}

/// Shows an error a tool returned in the status bar.
fn report(editor: &mut Editor, result: Option<Result<usize, String>>) {
    if let Some(Err(error)) = result {
        editor.message = error;
    }
}

/// Create and Destroy, with the power Create uses.
fn create_card(ui: &mut egui::Ui, editor: &mut Editor, sides: &BTreeSet<u32>, any_face: bool, any_displacement: bool) {
    let mut result = None;
    card(ui, icon::PLUS_SQUARE, "Create", |ui| {
        row(ui, "Power", |ui| {
            let options: Vec<(u32, String, String)> = (MIN_POWER..=MAX_POWER)
                .map(|power| {
                    let size = (1 << power) + 1;
                    (power, power.to_string(), format!("{size} by {size} vertices"))
                })
                .collect();
            let borrowed: Vec<(u32, &str, &str)> =
                options.iter().map(|(power, text, hint)| (*power, text.as_str(), hint.as_str())).collect();
            if let Some(power) = segmented(ui, Some(editor.displacement.power), &borrowed) {
                editor.displacement.power = power;
            }
        });
        ui.horizontal(|ui| {
            ui.add_space(LABEL_WIDTH + ui.spacing().item_spacing.x);
            let power = editor.displacement.power;
            if ui
                .add_enabled(any_face, egui::Button::new(format!("{} Create", icon::PLUS)))
                .on_hover_text("Make each selected four-sided face a flat displacement of this power")
                .on_disabled_hover_text("Select some four-sided faces first")
                .clicked()
            {
                result = Some(editor.create_displacements(sides, power));
            }
            if ui
                .add_enabled(any_displacement, egui::Button::new(format!("{} Destroy", icon::TRASH)))
                .on_hover_text("Turn the selected displacements back into plain faces")
                .clicked()
            {
                result = Some(editor.destroy_displacements(sides));
            }
        });
    });
    report(editor, result);
}

/// Hammer's attributes: the selection's power, which a click changes, its elevation and
/// scale with Apply, and its collision flags.
fn attributes(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    sides: &BTreeSet<u32>,
    displaced: &[&FaceInfo],
    drafts: &mut DisplacementDrafts,
) {
    let key = |name: &str| -> BTreeSet<u32> {
        displaced
            .iter()
            .filter_map(|face| face.side.dispinfo()?.get(name)?.trim().parse().ok())
            .collect()
    };
    let powers = key("power");
    let flag_sets = key("flags");
    let mut result = None;
    card(ui, icon::SLIDERS_HORIZONTAL, "Attributes", |ui| {
        ui.add_enabled_ui(!displaced.is_empty(), |ui| {
            row(ui, "Power", |ui| {
                let options: Vec<(u32, String, String)> = (MIN_POWER..=MAX_POWER)
                    .map(|power| {
                        let size = (1 << power) + 1;
                        let hint = format!(
                            "Give the selected displacements power {power}, {size} by {size} vertices, keeping \
                             their shape; a lower power keeps only what its coarser grid can hold"
                        );
                        (power, power.to_string(), hint)
                    })
                    .collect();
                let borrowed: Vec<(u32, &str, &str)> =
                    options.iter().map(|(power, text, hint)| (*power, text.as_str(), hint.as_str())).collect();
                let current = (powers.len() == 1).then(|| powers.iter().next().copied()).flatten();
                if let Some(power) = segmented(ui, current, &borrowed).filter(|power| Some(*power) != current) {
                    result = Some(editor.set_displacement_power(sides, power));
                }
                if powers.len() > 1 {
                    ui.weak("mixed");
                }
            });
            row(ui, "Elevation", |ui| {
                ui.add(egui::DragValue::new(&mut drafts.elevation).speed(0.5));
                if ui
                    .button("Apply")
                    .on_hover_text("Lift the selected displacements this far off their faces")
                    .clicked()
                {
                    result = Some(editor.set_displacement_elevation(sides, drafts.elevation));
                }
            });
            row(ui, "Scale", |ui| {
                ui.add(egui::DragValue::new(&mut drafts.scale).speed(0.01));
                if ui
                    .button("Apply")
                    .on_hover_text("Multiply how far every vertex of the selected displacements is moved")
                    .clicked()
                {
                    result = Some(editor.scale_displacements(sides, drafts.scale));
                }
            });
            row(ui, "Collision", |ui| {
                for (flag, name, hint) in [
                    (FLAG_NO_PHYSICS, "No physics", "Physics objects fall through the selected displacements"),
                    (FLAG_NO_HULL, "No hull", "Players and NPCs walk through the selected displacements"),
                    (FLAG_NO_RAY, "No ray", "Bullets and other traces pass through the selected displacements"),
                ] {
                    let all = !flag_sets.is_empty() && flag_sets.iter().all(|flags| flags & flag != 0);
                    let some = flag_sets.iter().any(|flags| flags & flag != 0);
                    let mut on = all;
                    let checkbox = egui::Checkbox::new(&mut on, name).indeterminate(some && !all);
                    if ui.add(checkbox).on_hover_text(hint).changed() {
                        let (set, clear) = if on { (flag, 0) } else { (0, flag) };
                        result = Some(editor.set_displacement_flags(sides, set, clear));
                    }
                }
            });
        });
    });
    report(editor, result);
}

/// The tools that change the selection's shape: Subdivide, Sew and Reset shape, then
/// Noise and Smooth with their settings.
fn shape_card(ui: &mut egui::Ui, editor: &mut Editor, sides: &BTreeSet<u32>, enabled: bool) {
    let mut result = None;
    card(ui, icon::WAVE_SINE, "Shape", |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                if icon_button(
                    ui,
                    icon::CIRCLE_DASHED,
                    "Subdivide",
                    "Round the selected displacements off as one smooth surface, such as a box into a boulder",
                ) {
                    result = Some(editor.subdivide_displacements(sides));
                }
                if icon_button(
                    ui,
                    icon::NEEDLE,
                    "Sew",
                    "Join the edges and corners the selected displacements share, so no gaps open between them",
                ) {
                    result = Some(editor.sew_displacements(sides));
                }
                if icon_button(
                    ui,
                    icon::ARROW_COUNTER_CLOCKWISE,
                    "Reset shape",
                    "Flatten the selected displacements onto their faces, keeping their alpha",
                ) {
                    result = Some(editor.reset_displacement_shape(sides));
                }
            });
            ui.add_space(4.0);
            let tool = &mut editor.displacement;
            row(ui, "Noise", |ui| {
                ui.add(egui::DragValue::new(&mut tool.noise_min).speed(0.5).prefix("min "));
                ui.add(egui::DragValue::new(&mut tool.noise_max).speed(0.5).prefix("max "));
                ui.add(
                    egui::DragValue::new(&mut tool.rockiness)
                        .speed(0.01)
                        .range(0.0..=1.0)
                        .prefix("rocky "),
                )
                .on_hover_text("Rockiness, from 0, broad and gentle, to 1, small and rough");
            });
            let (min, max, rockiness) = (tool.noise_min, tool.noise_max, tool.rockiness);
            ui.horizontal(|ui| {
                ui.add_space(LABEL_WIDTH + ui.spacing().item_spacing.x);
                if icon_button(
                    ui,
                    icon::DICE_FIVE,
                    "Add noise",
                    "Raise the selected displacements by a smooth random amount between min and max",
                ) {
                    result = Some(editor.displacement_noise(sides, min, max, rockiness));
                }
            });
            let tool = &mut editor.displacement;
            row(ui, "Smooth", |ui| {
                ui.add(
                    egui::DragValue::new(&mut tool.smooth_strength)
                        .speed(0.01)
                        .range(0.0..=1.0)
                        .prefix("strength "),
                )
                .on_hover_text("How far each vertex moves towards its neighbours each pass, from 0 to 1");
                ui.add(
                    egui::DragValue::new(&mut tool.smooth_passes)
                        .speed(0.2)
                        .range(1..=MAX_SMOOTH_PASSES)
                        .prefix("passes "),
                );
            });
            let (strength, passes) = (editor.displacement.smooth_strength, editor.displacement.smooth_passes);
            ui.horizontal(|ui| {
                ui.add_space(LABEL_WIDTH + ui.spacing().item_spacing.x);
                if icon_button(
                    ui,
                    icon::DROP,
                    "Smooth",
                    "Smooth the selected displacements as one surface, across the edges they share, keeping the \
                     outer edge of the selection where it is",
                ) {
                    result = Some(editor.smooth_displacements(sides, strength, passes));
                }
            });
        });
    });
    report(editor, result);
}

/// The tools that change which texture shows: Invert alpha, Reset alpha and Blend by
/// rule.
fn blend_card(ui: &mut egui::Ui, editor: &mut Editor, sides: &BTreeSet<u32>, enabled: bool) {
    let mut result = None;
    card(ui, icon::PAINT_BUCKET, "Blend", |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                if icon_button(
                    ui,
                    icon::SWAP,
                    "Invert alpha",
                    "Swap the two textures of a blended material on the selected displacements",
                ) {
                    result = Some(editor.invert_displacement_alpha(sides));
                }
                if icon_button(
                    ui,
                    icon::ARROW_COUNTER_CLOCKWISE,
                    "Reset alpha",
                    "Show the first texture all over the selected displacements again, keeping their shape",
                ) {
                    result = Some(editor.reset_displacement_alpha(sides));
                }
            });
            ui.add_space(4.0);
            blend_rule(ui, editor, sides, &mut result);
        });
    });
    report(editor, result);
}

/// Blend by rule's settings and its Apply button.
fn blend_rule(
    ui: &mut egui::Ui,
    editor: &mut Editor,
    sides: &BTreeSet<u32>,
    result: &mut Option<Result<usize, String>>,
) {
    let rule = &mut editor.displacement.blend_rule;
    row(ui, "Paint where", |ui| {
        let options = [
            (
                BlendMeasure::Slope,
                "Steep",
                "Paint where the surface is steep, in degrees from level ground",
            ),
            (
                BlendMeasure::Height,
                "High",
                "Paint where the surface is high, in world units",
            ),
        ];
        if let Some(measure) = segmented(ui, Some(rule.measure), &options) {
            rule.measure = measure;
        }
    });
    let unit = match rule.measure {
        BlendMeasure::Slope => "°",
        BlendMeasure::Height => " u",
    };
    row(ui, "Range", |ui| {
        ui.add(egui::DragValue::new(&mut rule.from).speed(0.5).prefix("from ").suffix(unit))
            .on_hover_text("Nothing is painted below this");
        ui.add(egui::DragValue::new(&mut rule.to).speed(0.5).prefix("to ").suffix(unit))
            .on_hover_text(
                "Full strength from here on, fading in between; set it below From to paint low or level ground instead",
            );
    });
    let mut choice = match rule.target {
        BlendTarget::Alpha { second: false } => 0,
        BlendTarget::Alpha { second: true } => 1,
        BlendTarget::FourWay(texture) => 2 + texture.min(3),
    };
    let names = ["First texture", "Second texture", "Texture 1", "Texture 2", "Texture 3", "Texture 4"];
    row(ui, "Texture", |ui| {
        egui::ComboBox::from_id_salt("blend_rule_target")
            .selected_text(names[choice])
            .width(120.0)
            .show_ui(ui, |ui| {
                for (index, name) in names.iter().enumerate() {
                    let hint = if index < 2 {
                        "A texture of a two-texture blend material, painted with alpha"
                    } else {
                        "A texture of a four-texture blend material such as Lightmapped_4WayBlend"
                    };
                    ui.selectable_value(&mut choice, index, *name).on_hover_text(hint);
                }
            });
        ui.add(
            egui::DragValue::new(&mut rule.strength)
                .speed(0.01)
                .range(0.0..=1.0)
                .prefix("strength "),
        );
    });
    rule.target = match choice {
        0 => BlendTarget::Alpha { second: false },
        1 => BlendTarget::Alpha { second: true },
        texture => BlendTarget::FourWay(texture - 2),
    };
    let mut apply = false;
    ui.horizontal(|ui| {
        ui.add_space(LABEL_WIDTH + ui.spacing().item_spacing.x);
        apply = icon_button(
            ui,
            icon::PAINT_BRUSH_BROAD,
            "Blend",
            "Paint the texture on the selected displacements where the rule holds, over what is painted already, \
             so rules can be layered: rock on the slopes, then snow up high",
        );
    });
    if apply {
        let rule = *rule;
        *result = Some(editor.blend_displacements(sides, &rule));
    }
}

/// The settings of Paint Geometry, or of Paint Alpha with `alpha`, as Hammer's dialogs
/// lay them out.
fn paint_settings(ui: &mut egui::Ui, editor: &mut Editor, alpha: bool) {
    let tool = &mut editor.displacement;
    egui::Grid::new("displacement_paint")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label("Effect");
            egui::ComboBox::from_id_salt("paint_effect")
                .selected_text(effect_label(tool.effect))
                .show_ui(ui, |ui| {
                    for effect in [Effect::Raise, Effect::RaiseTo, Effect::Smooth] {
                        ui.selectable_value(&mut tool.effect, effect, effect_label(effect));
                    }
                });
            ui.end_row();
            if !alpha {
                ui.label("Axis");
                egui::ComboBox::from_id_salt("paint_axis")
                    .selected_text(tool.axis.label())
                    .show_ui(ui, |ui| {
                        for axis in AxisChoice::ALL {
                            ui.selectable_value(&mut tool.axis, axis, axis.label());
                        }
                    });
                ui.end_row();
            }
            ui.label("Brush");
            ui.horizontal(|ui| {
                ui.radio_value(&mut tool.falloff, Falloff::Soft, "Soft edge");
                ui.radio_value(&mut tool.falloff, Falloff::Hard, "Hard edge");
            });
            ui.end_row();
            if alpha {
                ui.label("Value");
                ui.add(egui::Slider::new(&mut tool.alpha, 0.0..=255.0).step_by(1.0));
            } else {
                ui.label("Distance");
                ui.add(egui::Slider::new(&mut tool.distance, 0.0..=256.0).logarithmic(true));
            }
            ui.end_row();
            ui.label("Radius");
            ui.add(egui::Slider::new(&mut tool.radius, 1.0..=1024.0).logarithmic(true));
            ui.end_row();
        });
    if !alpha {
        ui.checkbox(&mut tool.autosew, "Autosew")
            .on_hover_text("Keep the edges of neighbouring selected displacements joined while painting");
    }
    let hint = match (alpha, tool.effect) {
        (_, Effect::Smooth) => "Drag over the selected displacements in the 3D view to smooth them.",
        (false, Effect::RaiseTo) => {
            "Drag over the selected displacements in the 3D view to move them to the distance from their faces."
        }
        (true, Effect::RaiseTo) => {
            "Drag over the selected displacements in the 3D view to set their alpha to the value."
        }
        (false, Effect::Raise) => {
            "Drag over the selected displacements in the 3D view: the left button raises them, the right lowers them."
        }
        (true, Effect::Raise) => {
            "Drag over the selected displacements in the 3D view: the left button blends in the second texture, \
             the right takes it away."
        }
    };
    super::sheet_ui::hint(ui, hint);
}

/// The Sculpt panel, laid out like Hammer's: the tool, the brush, how far it moves
/// vertices and which way, and Push's falloff, Carve's profile or Blend's texture.
fn sculpt_settings(ui: &mut egui::Ui, settings: &mut SculptSettings) {
    ui.horizontal(|ui| {
        for (tool, name, hint) in [
            (
                SculptTool::Push,
                "Push",
                "Push the vertices under the brush out, most in the middle",
            ),
            (
                SculptTool::Carve,
                "Carve",
                "Carve the profile below along the stroke, as for a road or a ditch",
            ),
            (
                SculptTool::Blend,
                "Blend",
                "Paint one of the textures of a four-texture blend material, such as a Lightmapped_4WayBlend",
            ),
        ] {
            ui.selectable_value(&mut settings.tool, tool, name).on_hover_text(hint);
        }
    });
    egui::Grid::new("sculpt_settings")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label("Brush size");
            ui.add(
                egui::Slider::new(&mut settings.radius, SCULPT_RADII)
                    .logarithmic(true)
                    .suffix(" px"),
            )
            .on_hover_text("The brush's radius on the screen; right-drag sideways in the 3D view to change it");
            ui.end_row();
            if settings.tool == SculptTool::Blend {
                ui.label("Texture");
                ui.horizontal(|ui| {
                    for texture in 0..4 {
                        ui.radio_value(&mut settings.texture, texture, (texture + 1).to_string());
                    }
                });
                ui.end_row();
                ui.label("Amount");
                ui.add(egui::Slider::new(&mut settings.blend_amount, 0.0..=100.0).suffix(" %"))
                    .on_hover_text("How much of the texture each step paints in the middle of the brush");
                ui.end_row();
                return;
            }
            ui.label("Offset mode");
            ui.horizontal(|ui| {
                ui.radio_value(&mut settings.adaptive, false, "Absolute")
                    .on_hover_text("Move vertices by the distance below");
                ui.radio_value(&mut settings.adaptive, true, "Adaptive").on_hover_text(
                    "Move vertices by a share of the brush's size in the world, so near and far feel alike",
                );
            });
            ui.end_row();
            if settings.adaptive {
                ui.label("Offset percent");
                ui.add(egui::Slider::new(&mut settings.percent, 0.0..=100.0).suffix(" %"));
            } else {
                ui.label("Offset distance");
                ui.add(egui::Slider::new(&mut settings.distance, 0.0..=128.0).logarithmic(true));
            }
            ui.end_row();
            ui.label("Smoothing");
            ui.add(egui::Slider::new(&mut settings.smoothing, 0.0..=100.0).suffix(" %"))
                .on_hover_text("How much the moved vertices are evened out with their neighbours");
            ui.end_row();
            ui.label("Density");
            ui.horizontal(|ui| {
                ui.radio_value(&mut settings.attenuated, false, "Additive")
                    .on_hover_text("Every pass of the brush moves the vertices again");
                ui.radio_value(&mut settings.attenuated, true, "Attenuated")
                    .on_hover_text("A stroke moves each vertex once, however often the brush passes over it");
            });
            ui.end_row();
            ui.label("Normal direction");
            egui::ComboBox::from_id_salt("sculpt_direction")
                .selected_text(settings.direction.label())
                .show_ui(ui, |ui| {
                    for direction in SculptDirection::ALL {
                        ui.selectable_value(&mut settings.direction, direction, direction.label());
                    }
                })
                .response
                .on_hover_text(
                    "Brush Center follows the surface under the middle of the brush, Screen moves towards the \
                     camera, and Selected uses the face picked with Alt+right-click",
                );
            ui.end_row();
            if settings.tool == SculptTool::Push {
                ui.label("Falloff position");
                ui.add(egui::Slider::new(&mut settings.falloff_position, 0.0..=100.0).suffix(" %"))
                    .on_hover_text("How much of the brush, from its middle, moves vertices the whole way");
                ui.end_row();
                ui.label("Falloff final");
                ui.add(egui::Slider::new(&mut settings.falloff_final, 0.0..=100.0).suffix(" %"))
                    .on_hover_text("How much of the way vertices at the brush's edge still move");
                ui.end_row();
            }
        });
    if settings.tool == SculptTool::Carve {
        ui.label("Profile across the stroke, left to right; drag the points:");
        profile_graph(ui, &mut settings.profile);
        ui.horizontal(|ui| {
            for (name, profile) in [
                ("Trench", CARVE_PROFILE.to_vec()),
                ("V", vec![0.0, 0.25, 0.5, 0.75, 1.0, 0.75, 0.5, 0.25, 0.0]),
                (
                    "Round",
                    (0..9)
                        .map(|step| (std::f64::consts::PI * f64::from(step) / 8.0).sin())
                        .collect(),
                ),
                ("Ledge", vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0]),
            ] {
                if ui.small_button(name).clicked() {
                    settings.profile = profile;
                }
            }
        });
    }
    if settings.tool != SculptTool::Blend {
        ui.checkbox(&mut settings.autosew, "Autosew")
            .on_hover_text("Keep the edges of neighbouring selected displacements joined while sculpting");
    }
    hint(
        ui,
        "Drag over the selected displacements in the 3D view. Ctrl pulls (or takes the texture away), Shift \
         smooths, right-drag sideways resizes the brush, and Alt+right-click picks the Selected direction.",
    );
}

/// Carve's profile as a graph whose points can be dragged up and down: the middle of
/// the stroke in the middle, its edges at the sides, full depth at the top.
fn profile_graph(ui: &mut egui::Ui, profile: &mut Vec<f64>) {
    if profile.len() < 2 {
        *profile = CARVE_PROFILE.to_vec();
    }
    let (rect, response) = ui.allocate_exact_size(egui::vec2(260.0, 90.0), egui::Sense::click_and_drag());
    let last = (profile.len() - 1) as f32;
    let point = |index: usize, value: f64| {
        egui::pos2(
            rect.left() + rect.width() * index as f32 / last,
            rect.bottom() - rect.height() * value as f32,
        )
    };
    if response.clicked() || response.dragged() {
        if let Some(position) = response.interact_pointer_pos() {
            let index = ((position.x - rect.left()) / rect.width() * last)
                .round()
                .clamp(0.0, last) as usize;
            profile[index] = f64::from(((rect.bottom() - position.y) / rect.height()).clamp(0.0, 1.0));
        }
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, Color32::from_gray(24));
    painter.line_segment(
        [
            egui::pos2(rect.center().x, rect.top()),
            egui::pos2(rect.center().x, rect.bottom()),
        ],
        Stroke::new(1.0_f32, Color32::from_gray(60)),
    );
    let points: Vec<Pos2> = profile
        .iter()
        .enumerate()
        .map(|(index, value)| point(index, *value))
        .collect();
    painter.add(egui::Shape::line(points.clone(), Stroke::new(1.5_f32, BRUSH_COLOR)));
    for at in points {
        painter.circle_filled(at, 3.5, Color32::WHITE);
    }
}

impl MalletApp {
    /// Sculpts the selected displacements while the Sculpt tool of the Displacement tab
    /// is in use, as Hammer's: a left-button stroke applies the brush as it moves and
    /// again every [`PAINT_INTERVAL`] while held still, all as one undo step, with Ctrl
    /// reversing it and Shift smoothing; a right-button drag sideways resizes the brush;
    /// and Alt+right-click takes the face under the mouse as the Selected direction.
    fn sculpt_displacements_3d(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        let hovered = response
            .hover_pos()
            .or(pointer.position.filter(|_| response.is_pointer_button_down_on()));
        if response.secondary_clicked() && pointer.modifiers.alt {
            if let Some(position) = hovered {
                let (origin, direction) = editor.camera.build_ray(rect, position);
                match editor.scene.surface_face(origin, direction) {
                    Some((_, normal)) => {
                        editor.displacement.sculpt.direction = SculptDirection::Selected;
                        editor.displacement.sculpt.selected = normal;
                        editor.message = "Sculpting along the normal of the face picked".to_owned();
                    }
                    None => editor.message = "Alt+right-click a face to sculpt along its normal".to_owned(),
                }
            }
        }
        if response.drag_started_by(PointerButton::Secondary) && !pointer.modifiers.alt {
            self.brush_resize = pointer.press_origin.map(|start| BrushResize {
                slot,
                start,
                radius: editor.displacement.sculpt.radius,
            });
        }
        if let Some(resize) = self.brush_resize.filter(|resize| resize.slot == slot) {
            if response.dragged_by(PointerButton::Secondary) {
                if let Some(position) = pointer.position {
                    let radius = resize.radius + f64::from(position.x - resize.start.x);
                    editor.displacement.sculpt.radius = radius.clamp(*SCULPT_RADII.start(), *SCULPT_RADII.end());
                }
                self.sculpt_brush = Some((slot, resize.start));
                return true;
            }
            self.brush_resize = None;
        }
        if let Some(position) = hovered {
            self.sculpt_brush = Some((slot, position));
            response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let held = response.is_pointer_button_down_on()
            && response
                .ctx
                .input(|input| input.pointer.button_down(PointerButton::Primary));
        if !held {
            if self.sculpt_stroke.as_ref().is_some_and(|stroke| stroke.slot == slot) {
                self.sculpt_stroke = None;
            }
            return true;
        }
        let Some(position) = hovered else {
            return true;
        };
        let stroke = self.sculpt_stroke.get_or_insert_with(|| SculptStroke {
            slot,
            group: next_generation(),
            reverse: pointer.modifiers.ctrl,
            smooth: pointer.modifiers.shift,
            last: None,
            memory: StrokeMemory::default(),
        });
        if stroke.slot != slot {
            return true;
        }
        response.ctx.request_repaint_after(PAINT_INTERVAL);
        let settings = editor.displacement.sculpt.clone();
        let carving = settings.tool == SculptTool::Carve && !stroke.smooth;
        let previous = stroke.last.map_or(position, |(_, at)| at);
        let moved = previous.distance(position) >= SCULPT_SPACING;
        let due = match stroke.last {
            None => !carving,
            Some((when, _)) => moved || (!carving && when.elapsed() >= PAINT_INTERVAL),
        };
        if !due {
            if stroke.last.is_none() {
                stroke.last = Some((Instant::now(), position));
            }
            return true;
        }
        stroke.last = Some((Instant::now(), position));
        let to_point = |at: Pos2| DVec2::new(f64::from(at.x), f64::from(at.y));
        let sides = editor.displacement_sides();
        let result = editor.sculpt_step(
            &sides,
            &settings,
            rect,
            to_point(position),
            to_point(previous),
            stroke.reverse,
            stroke.smooth,
            &mut stroke.memory,
            stroke.group,
        );
        if let Err(error) = result {
            editor.message = error;
        }
        true
    }

    /// Paints the selected displacements while a paint tool of the Displacement tab is
    /// in use: pressing the left or right button over them starts a stroke, which
    /// applies the brush as it moves and again every [`PAINT_INTERVAL`] while held still,
    /// all as one undo step. Returns whether the 3D view's clicks belong to painting.
    pub(super) fn paint_displacements_3d(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        if self.brush_spot.is_some_and(|spot| spot.slot == slot) {
            self.brush_spot = None;
        }
        if self.sculpt_brush.is_some_and(|(at, _)| at == slot) {
            self.sculpt_brush = None;
        }
        let painting = editor.tool == Tool::Texture && editor.displacement.painting() && !editor.camera.mouse_look();
        let sculpting = painting && editor.displacement.mode == DisplacementMode::Sculpt;
        if !sculpting && self.sculpt_stroke.as_ref().is_some_and(|stroke| stroke.slot == slot) {
            self.sculpt_stroke = None;
        }
        if !painting || sculpting {
            if self.paint_stroke.is_some_and(|stroke| stroke.slot == slot) {
                self.paint_stroke = None;
            }
            return sculpting && self.sculpt_displacements_3d(slot, rect, response, editor, pointer);
        }
        let sides = editor.displacement_sides();
        let hovered = response
            .hover_pos()
            .or(pointer.position.filter(|_| response.is_pointer_button_down_on()));
        let spot = hovered.and_then(|position| {
            let (origin, direction) = editor.camera.build_ray(rect, position);
            editor.displacement_hit(&sides, origin, direction)
        });
        if let Some((point, normal)) = spot {
            self.brush_spot = Some(BrushSpot { slot, point, normal });
            response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let (left, right) = response.ctx.input(|input| {
            (
                input.pointer.button_down(PointerButton::Primary),
                input.pointer.button_down(PointerButton::Secondary),
            )
        });
        let held = response.is_pointer_button_down_on() && (left || right);
        if !held {
            if self.paint_stroke.is_some_and(|stroke| stroke.slot == slot) {
                self.paint_stroke = None;
            }
            return true;
        }
        let stroke = self.paint_stroke.get_or_insert(PaintStroke {
            slot,
            group: next_generation(),
            reverse: right && !left,
            last: None,
        });
        if stroke.slot != slot {
            return true;
        }
        response.ctx.request_repaint_after(PAINT_INTERVAL);
        let Some((point, _)) = spot else {
            return true;
        };
        let due = stroke.last.is_none_or(|(when, at)| {
            when.elapsed() >= PAINT_INTERVAL || at.distance(point) >= editor.displacement.radius * PAINT_SPACING
        });
        if !due {
            return true;
        }
        stroke.last = Some((Instant::now(), point));
        let dab = editor.displacement.dab(point, stroke.reverse);
        let autosew = editor.displacement.autosew && editor.displacement.mode == DisplacementMode::PaintGeometry;
        if let Err(error) = editor.paint_displacements(&sides, &dab, autosew, stroke.group) {
            editor.message = error;
        }
        true
    }
}

/// The sculpt brush under the mouse in viewport `slot`: a circle of its radius on the
/// screen.
pub(super) fn draw_sculpt_brush(painter: &egui::Painter, slot: usize, spot: Option<(usize, Pos2)>, radius: f64) {
    if let Some((_, center)) = spot.filter(|(at, _)| *at == slot) {
        painter.circle_stroke(center, radius as f32, Stroke::new(1.5_f32, BRUSH_COLOR));
        painter.circle_filled(center, 2.0, BRUSH_COLOR);
    }
}

/// The vertices the compiler collapses where displacements meet neighbours of a lower
/// power, as small pink squares, as Hammer's Displacement Edge Collapse shows them.
pub(super) fn draw_collapsed_vertices(painter: &egui::Painter, camera: &Camera3D, rect: Rect, points: &[DVec3]) {
    for point in points {
        if let Some(at) = camera.project(rect, *point) {
            let square = Rect::from_center_size(at, egui::Vec2::splat(COLLAPSED_HALF_SIZE * 2.0));
            painter.rect_filled(square, 0.0, COLLAPSED_COLOR);
        }
    }
}

/// The paint brush on the displacement under the mouse in viewport `slot`: a circle of
/// its radius around the spot, square to the surface there.
pub(super) fn draw_brush(
    painter: &egui::Painter,
    camera: &Camera3D,
    rect: Rect,
    slot: usize,
    spot: Option<BrushSpot>,
    radius: f64,
) {
    let Some(spot) = spot.filter(|spot| spot.slot == slot) else {
        return;
    };
    let normal = spot.normal.normalize_or(DVec3::Z);
    let side = if normal.z.abs() < 0.9 { DVec3::Z } else { DVec3::X };
    let first = normal.cross(side).normalize_or(DVec3::X);
    let second = normal.cross(first);
    let points: Vec<Option<Pos2>> = (0..=BRUSH_SEGMENTS)
        .map(|step| {
            let angle = std::f64::consts::TAU * step as f64 / BRUSH_SEGMENTS as f64;
            let point = spot.point + (first * angle.cos() + second * angle.sin()) * radius;
            camera.project(rect, point)
        })
        .collect();
    let stroke = Stroke::new(1.5_f32, BRUSH_COLOR);
    for pair in points.windows(2) {
        if let [Some(a), Some(b)] = pair {
            painter.line_segment([*a, *b], stroke);
        }
    }
    if let (Some(center), Some(tip)) = (
        camera.project(rect, spot.point),
        camera.project(rect, spot.point + normal * radius * 0.5),
    ) {
        painter.line_segment([center, tip], stroke);
        painter.circle_filled(center, 2.5, BRUSH_COLOR);
    }
}
