//! What the editor is doing, as names and values for the State window and `state`.

use eframe::egui::{self, RichText};

use super::commands::{name_of, PICKS, TOOLS};
use crate::editor::{Editor, Tool};
use crate::mcp;
use crate::scene::Owner;

/// The width of the names in the window.
const NAME_WIDTH: f32 = 130.0;

/// Values that belong together, under a heading.
struct Section {
    title: &'static str,
    values: Vec<(&'static str, String)>,
}

fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.to_owned()
}

/// Everything there is to show.
fn sections(editor: &Editor) -> Vec<Section> {
    let section = |title, values| Section { title, values };
    vec![
        section("Editing", editing(editor)),
        section("Map", map(editor)),
        section("Selection", selection(editor)),
        section("Grid", grid(editor)),
        section("Camera", camera(editor)),
        section("Scene", scene(editor)),
        section("Background work", work(editor)),
    ]
}

fn editing(editor: &Editor) -> Vec<(&'static str, String)> {
    let slot = editor.active_slot;
    let options = &editor.config.transform;
    let rotation = if options.snap_rotation && options.rotation_snap > 0.0 {
        format!("{} degrees", options.rotation_snap)
    } else {
        on_off(false)
    };
    let gizmo = if options.gizmo {
        format!("{}, {}", options.gizmo_mode.label(), options.gizmo_space.label())
    } else {
        on_off(false)
    };
    let mut values = vec![
        ("tool", name_of(&TOOLS, editor.tool).to_owned()),
        ("active view", format!("{}: {}", slot + 1, editor.layout.mode(slot).label())),
        ("maximized", on_off(editor.maximized.is_some())),
        ("a click selects", name_of(&PICKS, editor.pick_mode).to_owned()),
        ("texture lock", on_off(options.texture_lock)),
        ("texture scale lock", on_off(options.texture_scale_lock)),
        ("rotation snap", rotation),
        ("gizmo", gizmo),
        ("mouselook", on_off(editor.camera.mouse_look())),
        ("cordons", on_off(editor.cordoned())),
        ("mouse button held", on_off(editor.autosave.pointer_held)),
    ];
    if editor.tool == Tool::Texture {
        values.push(("displacement mode", format!("{:?}", editor.displacement.mode)));
    }
    values
}

fn map(editor: &Editor) -> Vec<(&'static str, String)> {
    let mut values = vec![("open maps", editor.tabs().len().to_string())];
    let Some(document) = &editor.document else {
        return values;
    };
    let history = &document.history;
    let backup = match &document.backup {
        Some(backup) if document.dirty => backup.file.display().to_string(),
        _ => "none".to_owned(),
    };
    values.extend([
        ("map", document.display_path()),
        ("unsaved changes", if document.dirty { "yes" } else { "no" }.to_owned()),
        ("autosaved copy", backup),
        ("undo steps", history.undo_steps().to_string()),
        ("can redo", if history.can_redo() { "yes" } else { "no" }.to_owned()),
        ("changes made", history.changes().to_string()),
    ]);
    values
}

fn selection(editor: &Editor) -> Vec<(&'static str, String)> {
    let brushes = editor.selection.iter().filter(|owner| matches!(owner, Owner::Solid(_)));
    let brushes = brushes.count();
    let mut values = vec![
        ("brushes", brushes.to_string()),
        ("entities", (editor.selection.len() - brushes).to_string()),
        ("faces", editor.face_selection.len().to_string()),
    ];
    if editor.tool == Tool::Vertex {
        let handles = editor.vertex.handles();
        let picked = handles.iter().filter(|handle| handle.selected);
        let (edges, vertices): (Vec<_>, Vec<_>) = picked.partition(|handle| handle.picked.is_edge());
        values.push(("vertices", vertices.len().to_string()));
        values.push(("edges", edges.len().to_string()));
    }
    values
}

fn grid(editor: &Editor) -> Vec<(&'static str, String)> {
    let snap = match (editor.snap_to_grid, editor.snap_suspended) {
        (true, true) => "on, but Alt is held".to_owned(),
        (on, _) => on_off(on),
    };
    vec![
        ("size", editor.grid.to_string()),
        ("snap", snap),
        ("half grid snap", on_off(editor.config.transform.half_grid_snap)),
        ("smallest step", editor.snap_step().to_string()),
        ("shown in 2D", on_off(editor.show_grid)),
        ("shown in 3D", on_off(editor.show_grid_3d)),
    ]
}

fn camera(editor: &Editor) -> Vec<(&'static str, String)> {
    let camera = &editor.camera;
    let at = camera.position;
    let yaw = camera.yaw.rem_euclid(360.0);
    vec![
        ("position", format!("{:.1} {:.1} {:.1}", at.x, at.y, at.z)),
        ("angles", format!("pitch {:.1}, yaw {yaw:.1}", camera.pitch)),
        ("field of view", format!("{} degrees", camera.fov)),
        ("draw distance", camera.far.to_string()),
        ("top speed", camera.move_speed.to_string()),
    ]
}

fn scene(editor: &Editor) -> Vec<(&'static str, String)> {
    let scene = &editor.scene;
    vec![
        ("brushes", scene.solid_count.to_string()),
        ("entities", scene.entity_count.to_string()),
        ("geometry version", scene.geometry_generation.to_string()),
        ("selection version", scene.selection_generation.to_string()),
        ("instances version", scene.instances_read.to_string()),
        ("models version", editor.models.generation().to_string()),
        ("frames drawn", editor.frames_drawn.to_string()),
    ]
}

fn work(editor: &Editor) -> Vec<(&'static str, String)> {
    let loaded = editor.models.values().filter(|model| model.is_some()).count();
    let missing = editor.models.len() - loaded;
    let autosave = &editor.config.autosave;
    let autosave = if autosave.enabled {
        format!("every {} minutes", autosave.interval().as_secs() / 60)
    } else {
        on_off(false)
    };
    let port = match mcp::configured_port(&editor.config.agents) {
        Ok(Some(port)) => port.to_string(),
        Ok(None) => on_off(false),
        Err(error) => error,
    };
    let game = editor.game_dir().map_or("none".to_owned(), |game| game.display().to_string());
    let mut values = vec![
        ("game", game),
        ("textures loading", textures_loading(editor).to_string()),
        ("models loading", editor.models.loading().to_string()),
        ("models", format!("{loaded} loaded, {missing} missing")),
        ("compile", compile(editor)),
        ("autosave", autosave),
        ("MCP port set", port),
    ];
    let waiting = editor.compiles.waiting().len();
    if waiting > 0 {
        values.push(("compiles waiting", waiting.to_string()));
    }
    values
}

/// How many textures and other pictures the renderer still loads.
pub fn textures_loading(editor: &Editor) -> usize {
    editor.gpu.as_ref().map_or(0, |gpu| gpu.textures_loading())
}

fn compile(editor: &Editor) -> String {
    let Some(job) = editor.compiles.current().filter(|job| job.is_running()) else {
        return "none".to_owned();
    };
    let job = job.lock();
    format!(
        "{} with {}, {:.0}% after {:.0} s",
        job.title(),
        job.preset,
        job.progress() * 100.0,
        job.elapsed().as_secs_f64()
    )
}

/// The values as text, a line each.
pub fn text(editor: &Editor) -> String {
    let mut out = String::from("State:");
    for section in sections(editor) {
        out.push_str(&format!("\n{}", section.title));
        for (name, value) in section.values {
            out.push_str(&format!("\n  {name:<20} {value}"));
        }
    }
    out
}

/// Fills the State window.
pub fn show(ui: &mut egui::Ui, editor: &Editor) {
    if ui.button("Copy").on_hover_text("Copy it all as text").clicked() {
        ui.ctx().copy_text(text(editor));
    }
    ui.separator();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for section in sections(editor) {
            egui::CollapsingHeader::new(section.title)
                .id_salt(("debug state", section.title))
                .default_open(true)
                .show(ui, |ui| show_values(ui, section.values));
        }
    });
}

/// The values of one section, below each other. One too long for the window is cut and
/// shown whole when hovered.
fn show_values(ui: &mut egui::Ui, values: Vec<(&'static str, String)>) {
    for (name, value) in values {
        ui.horizontal(|ui| {
            let size = egui::vec2(NAME_WIDTH, ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(NAME_WIDTH);
                ui.weak(name);
            });
            ui.add(egui::Label::new(RichText::new(value).monospace()).truncate());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_follows_the_editor() {
        let mut editor = Editor::default();
        assert!(text(&editor).contains("tool                 select"));
        editor.new_map();
        editor.set_tool(Tool::Vertex);
        editor.grid = 8.0;
        let state = text(&editor);
        assert!(state.contains("tool                 vertex"));
        assert!(state.contains("size                 8"));
        assert!(state.contains("vertices             0"));
        assert!(state.contains("undo steps           0"));
    }
}
