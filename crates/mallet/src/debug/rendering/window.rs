//! The Renderer window: what the latest frame drew, what the lighting preview used, and
//! what is loaded on the graphics card.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32};

use super::draw::grouped;
use crate::editor::Editor;
use crate::render3d::debug_info::{ModelInfo, TextureInfo};
use crate::render3d::{LightingStats, RenderStats};

/// How often the lists of what is loaded are made again.
const REFRESH: Duration = Duration::from_secs(1);
/// Height of the longer lists.
const LIST_HEIGHT: f32 = 220.0;

/// What is loaded, as last looked up.
struct Loaded {
    at: Instant,
    textures: Vec<TextureInfo>,
    models: Vec<ModelInfo>,
    loading_materials: Vec<String>,
    failed_materials: Vec<String>,
    missing_layers: Vec<String>,
    loading_models: Vec<String>,
    failed_models: Vec<String>,
}

impl Loaded {
    fn look_up(editor: &Editor) -> Option<Self> {
        let gpu = editor.gpu.as_ref()?;
        let mut textures = gpu.texture_info();
        textures.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.key.cmp(&b.key)));
        let mut models = gpu.model_info();
        models.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.key.cmp(&b.key)));
        let awaited: BTreeSet<&str> = editor.scene.meshes.iter().filter_map(|mesh| mesh.awaited_model()).collect();
        let mut failed_models: Vec<String> = editor
            .models
            .iter()
            .filter(|(_, model)| model.is_none())
            .map(|(key, _)| match editor.model_errors.get(key) {
                Some(error) => format!("{key}: {error}"),
                None => key.clone(),
            })
            .collect();
        failed_models.sort();
        let [failed_materials, missing_layers] = gpu.failed_materials();
        Some(Self {
            at: Instant::now(),
            textures,
            models,
            loading_materials: gpu.loading_materials(),
            failed_materials,
            missing_layers,
            loading_models: awaited.into_iter().map(str::to_owned).collect(),
            failed_models,
        })
    }
}

/// The state of the Renderer window.
#[derive(Default)]
pub struct Window {
    loaded: Option<Loaded>,
    /// The part of a name the lists are narrowed to.
    filter: String,
}

/// An amount of memory in the unit that suits it.
fn memory(bytes: u64) -> String {
    let amount = bytes as f64;
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.0} KB", amount / 1024.0),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", amount / 1_048_576.0),
        _ => format!("{:.2} GB", amount / 1_073_741_824.0),
    }
}

/// `part` of `whole` as a percentage; 0 of nothing.
fn percent(part: usize, whole: usize) -> String {
    let share = if whole == 0 { 0.0 } else { part as f64 / whole as f64 * 100.0 };
    format!("{share:.0}%")
}

/// The counts of the latest textured frame, by what they count.
fn frame_rows(stats: &RenderStats) -> Vec<(&'static str, String)> {
    let of = |part: usize, whole: usize| format!("{} of {} ({})", grouped(part), grouped(whole), percent(part, whole));
    let aside = |all: usize, drawn: usize, hidden: usize| all.saturating_sub(drawn + hidden);
    vec![
        ("Triangles drawn", grouped(stats.triangles_drawn)),
        ("Chunks drawn", of(stats.chunks_drawn, stats.chunks)),
        ("Chunks hidden behind something", grouped(stats.chunks_occluded)),
        (
            "Chunks out of view",
            grouped(aside(stats.chunks, stats.chunks_drawn, stats.chunks_occluded)),
        ),
        ("Props drawn", of(stats.models_drawn, stats.models)),
        ("Props hidden behind something", grouped(stats.models_occluded)),
        (
            "Props out of view or faded",
            grouped(aside(stats.models, stats.models_drawn, stats.models_occluded)),
        ),
        ("Boxes asked about", grouped(stats.occlusion_asked)),
        ("Boxes too many to ask about", grouped(stats.occlusion_unasked)),
    ]
}

/// What the latest lighting preview frame used, by what it counts.
fn lighting_rows(stats: &LightingStats) -> Vec<(&'static str, String)> {
    let yes = |yes: bool| if yes { "yes" } else { "no" }.to_owned();
    vec![
        ("Lights", grouped(stats.lights)),
        ("Of these, texture light patches", grouped(stats.texture_lights)),
        ("Lights every pixel adds up", grouped(stats.everywhere)),
        ("Grid cells", grouped(stats.grid_cells)),
        ("Most lights in a cell", grouped(stats.busiest_cell)),
        ("Lights with own shadow maps", grouped(stats.shadowed)),
        ("Lights with small shadow maps", grouped(stats.small_shadowed)),
        ("Shadow maps waiting to be drawn", grouped(stats.waiting)),
        ("Room for shadow maps", grouped(stats.shadow_layers)),
        ("Shadow maps drawn this frame", grouped(stats.shadow_maps_drawn)),
        ("Glows", grouped(stats.glows)),
        ("Luxels", format!("{} at {:.1} times the asked size", grouped(stats.luxels), stats.luxel_scale)),
        ("Baked luxels on show", yes(stats.luxels_shown)),
        (
            "Bake",
            stats.baking.map_or("not running".to_owned(), |done| format!("{:.0}%", done * 100.0)),
        ),
        ("Bounced light patches", grouped(stats.bounce_patches)),
        ("Bounced light cubes", grouped(stats.bounce_cubes)),
        ("Bounced light on show", yes(stats.bounce_shown)),
        ("Bounced light being worked out", yes(stats.bounce_working)),
    ]
}

fn table(ui: &mut egui::Ui, name: &str, rows: &[(&str, String)]) {
    egui::Grid::new(name).num_columns(2).striped(true).show(ui, |ui| {
        for (label, value) in rows {
            ui.label(*label);
            ui.monospace(value);
            ui.end_row();
        }
    });
}

/// Shows a long list of which only the rows in sight are made.
fn list(ui: &mut egui::Ui, name: &str, count: usize, row: impl Fn(usize) -> String) {
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both()
        .id_salt(name)
        .max_height(LIST_HEIGHT)
        .auto_shrink([false, true])
        .show_rows(ui, height, count, |ui, range| {
            for index in range {
                ui.add(egui::Label::new(egui::RichText::new(row(index)).monospace()).extend());
            }
        });
}

/// A list of names under a heading that says how many there are; nothing when there are
/// none.
fn names(ui: &mut egui::Ui, title: &str, names: &[&String], color: Option<Color32>) {
    if names.is_empty() {
        return;
    }
    let heading = egui::RichText::new(format!("{title}: {}", grouped(names.len())));
    let heading = match color {
        Some(color) => heading.color(color),
        None => heading,
    };
    egui::CollapsingHeader::new(heading)
        .id_salt(title)
        .default_open(color.is_some())
        .show(ui, |ui| list(ui, title, names.len(), |index| names[index].clone()));
}

impl Window {
    /// Fills the window.
    pub fn show(&mut self, ui: &mut egui::Ui, editor: &Editor) {
        let Some(gpu) = &editor.gpu else {
            ui.label("There is no 3D renderer.");
            return;
        };
        if self.loaded.as_ref().is_none_or(|loaded| loaded.at.elapsed() >= REFRESH) {
            self.loaded = Loaded::look_up(editor);
        }
        ui.ctx().request_repaint_after(REFRESH);
        egui::CollapsingHeader::new("Latest textured frame")
            .default_open(true)
            .show(ui, |ui| {
                table(ui, "debug render stats", &frame_rows(&gpu.stats));
                ui.weak("With what is drawn again for the 3D skybox, which the overlays leave out.");
            });
        egui::CollapsingHeader::new("Lighting preview").show(ui, |ui| match gpu.lighting_stats() {
            Some(stats) => table(ui, "debug lighting stats", &lighting_rows(&stats)),
            None => {
                ui.weak("No view has shown it yet.");
            }
        });
        let Some(loaded) = &self.loaded else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label("Find:");
            ui.text_edit_singleline(&mut self.filter);
        });
        let wanted = self.filter.trim().to_ascii_lowercase();
        let matches = |key: &str| key.to_ascii_lowercase().contains(&wanted);
        let textures: Vec<&TextureInfo> = loaded.textures.iter().filter(|texture| matches(&texture.key)).collect();
        let bytes = textures.iter().map(|texture| texture.bytes).sum();
        egui::CollapsingHeader::new(format!("Textures: {}, about {}", grouped(textures.len()), memory(bytes)))
            .id_salt("debug textures")
            .default_open(true)
            .show(ui, |ui| {
                list(ui, "debug texture list", textures.len(), |index| {
                    let TextureInfo { key, size: [width, height], pictures, bytes } = textures[index];
                    let size = format!("{width}x{height}");
                    let more = if *pictures > 1 { format!(" ({pictures} pictures)") } else { String::new() };
                    format!("{:>9} {size:>9}  {key}{more}", memory(*bytes))
                });
            })
            .header_response
            .on_hover_text("Estimated from each texture's size, at most 512 pixels a side as Mallet loads them");
        let models: Vec<&ModelInfo> = loaded.models.iter().filter(|model| matches(&model.key)).collect();
        let bytes = models.iter().map(|model| model.bytes).sum();
        egui::CollapsingHeader::new(format!("Models: {}, {}", grouped(models.len()), memory(bytes)))
            .id_salt("debug models")
            .show(ui, |ui| {
                list(ui, "debug model list", models.len(), |index| {
                    let model = models[index];
                    let triangles = grouped(model.triangles);
                    let size = memory(model.bytes);
                    format!("{size:>9} {triangles:>8} tris, {} lower levels  {}", model.levels, model.key)
                });
            });
        let listed = [
            ("Materials loading", &loaded.loading_materials, None),
            ("Models loading", &loaded.loading_models, None),
            ("Materials that failed to load", &loaded.failed_materials, Some(Color32::LIGHT_RED)),
            ("Models that failed to load", &loaded.failed_models, Some(Color32::LIGHT_RED)),
            ("Blend layers without a texture", &loaded.missing_layers, None),
        ];
        for (title, keys, color) in listed {
            let keys: Vec<&String> = keys.iter().filter(|key| matches(key)).collect();
            names(ui, title, &keys, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_memory_reads_in_the_unit_that_suits() {
        assert_eq!(memory(512), "512 B");
        assert_eq!(memory(2048), "2 KB");
        assert_eq!(memory(3 << 19), "1.5 MB");
        assert_eq!(memory(5 << 29), "2.50 GB");
    }

    #[test]
    fn debug_percentages_of_nothing_are_zero() {
        assert_eq!(percent(1, 4), "25%");
        assert_eq!(percent(3, 0), "0%");
    }

    #[test]
    fn debug_what_was_neither_drawn_nor_hidden_was_out_of_view() {
        let stats = RenderStats {
            chunks: 10,
            chunks_drawn: 3,
            chunks_occluded: 2,
            ..RenderStats::default()
        };
        let rows = frame_rows(&stats);
        assert!(rows.contains(&("Chunks out of view", "5".to_owned())));
        assert!(rows.contains(&("Chunks drawn", "3 of 10 (30%)".to_owned())));
    }
}
