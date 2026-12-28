//! The particle browser: every particle system of the game and the open map, laid out
//! like the other browsers. A sidebar narrows the list to one particle file, the list
//! can show only the effects the map plays, the starred ones or those the game loads,
//! and the pane on the right plays the picked effect by itself and says what it is made
//! of. Double-clicking one puts it on the selected `info_particle_system` entities or
//! makes it the effect of new ones.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use eframe::egui::{self, Color32, RichText};
use eframe::egui_wgpu::RenderState;
use egui_phosphor::regular as icon;
use mallet_particles::sim::Program;
use mallet_vmf::particles::PARTICLE_CLASS;

use super::asset_browser::{
    accent, muted, thousands, toggle_chip, toggle_favourite, warning, Search, SearchBox,
};
use super::model_browser::Pick;
use super::soundscape_browser::list_steps;
use super::MalletApp;
use crate::config::ParticleBrowserView;
use crate::dock_layout::DockPane;
use crate::editor::{Editor, Tool};
use crate::particle_preview::{control_points, ParticlePreview, PreviewAngle};
use crate::particles::{Effects, LoadedBy};
use crate::render3d::ParticlePlayback;

const SIDEBAR_WIDTH: f32 = 220.0;
const DETAILS_WIDTH: f32 = 460.0;
const ROW_HEIGHT: f32 = 20.0;
/// The key of `info_particle_system` that names its effect.
const EFFECT_KEY: &str = "effect_name";
/// Seconds an effect that has ended waits before it plays again.
const REPLAY_DELAY: f64 = 0.7;
/// How slow and how fast the preview can play.
const SPEEDS: std::ops::RangeInclusive<f64> = 0.1..=4.0;
/// The least and most room the settings give the window when it opens.
const WINDOW_SIZES: [[f32; 2]; 2] = [[760.0, 380.0], [4000.0, 3000.0]];

/// One effect of the list.
struct Entry {
    /// The name as the particle file writes it, which `effect_name` takes.
    name: String,
    /// The name in lower case, which searches and the map's entities are matched on.
    key: String,
    file: Arc<str>,
    loaded_by: LoadedBy,
}

/// The effects sorted by name, built again when the particle files are read again.
struct EffectList {
    generation: u64,
    entries: Vec<Entry>,
    /// The files that hold them, with how many each holds and who loads it.
    files: Vec<(Arc<str>, usize, LoadedBy)>,
}

impl EffectList {
    fn new(generation: u64, effects: &Effects) -> Self {
        let entries: Vec<Entry> = effects
            .iter()
            .map(|effect| Entry {
                name: effect.definition.name.clone(),
                key: effect.definition.name.to_ascii_lowercase(),
                file: Arc::clone(&effect.file),
                loaded_by: effect.loaded_by,
            })
            .collect();
        let mut files: BTreeMap<Arc<str>, (usize, LoadedBy)> = BTreeMap::new();
        for entry in &entries {
            files.entry(Arc::clone(&entry.file)).or_insert((0, entry.loaded_by)).0 += 1;
        }
        Self {
            generation,
            entries,
            files: files.into_iter().map(|(file, (count, loaded_by))| (file, count, loaded_by)).collect(),
        }
    }

    fn row(&self, key: &str) -> Option<&Entry> {
        self.entries.binary_search_by(|entry| entry.key.as_str().cmp(key)).ok().map(|at| &self.entries[at])
    }
}

/// What the picked effect will be used for, worked out each frame.
struct Target {
    /// The effect in use now, in lower case, to highlight it.
    current: Option<String>,
    /// What the Use button does, such as "Use on 3 entities".
    action: String,
}

/// Something the browser asks for once it is drawn.
enum Command {
    Use(String),
    Copy(String),
    Reload,
}

/// What the particle browser remembers between frames.
#[derive(Default)]
pub(super) struct ParticleBrowserState {
    pick: Pick,
    /// Whether the window was open last frame, to tell when it opens.
    was_open: bool,
    /// The filters, saved to the settings when they change.
    view: ParticleBrowserView,
    /// Whether `view` has been read from the settings yet.
    view_loaded: bool,
    /// The editor's count of game changes when the search was last dropped for one.
    game_changes: u32,
    list: Option<EffectList>,
    /// The picked effect, in lower case.
    selected: Option<String>,
    /// The effects the map's entities play, in lower case, per geometry generation.
    used: Option<(u64, Arc<HashSet<String>>)>,
    /// The preview's own renderer and map; dropped when the window closes.
    preview: Option<ParticlePreview>,
    texture: Option<egui::TextureId>,
    /// Why the picked effect cannot be shown, if it cannot.
    preview_error: Option<String>,
    angle: PreviewAngle,
    paused: bool,
    /// The effect the preview was last drawn for, so that another one plays.
    shown_key: Option<String>,
    /// When the effect on show was found to have ended, in the window's time.
    ended_at: Option<f64>,
    /// The functions of the picked effect that Mallet does not run, per effect and
    /// reading of the files.
    unsupported: Option<(String, u64, Vec<String>)>,
    file_search: String,
    focus_search: bool,
    /// Scroll the list to the selected effect this frame.
    reveal: bool,
    /// Bring the selected row into view, scrolling no further than needed.
    follow: bool,
    /// Where the window was last frame, so the keys act only while the mouse is over it.
    window: Option<egui::Rect>,
    /// The window was dragged larger or smaller, so its size is to be saved.
    resized: bool,
}

impl MalletApp {
    /// Opens the particle browser to pick an effect for `pick`, on the one it has.
    pub(super) fn open_particle_browser(&mut self, editor: &mut Editor, pick: Pick) {
        editor.particle_browser_open = true;
        let state = &mut self.particle_browser;
        state.was_open = true;
        state.focus_search = true;
        state.pick = pick;
        let current = match &state.pick {
            Pick::Keys { ids, key } => ids
                .first()
                .and_then(|id| editor.entity(*id))
                .and_then(|entity| entity.get(key))
                .map(str::to_owned),
            Pick::NewEntity => Some(editor.new_particle.clone()),
        };
        if let Some(current) = current.map(|name| name.trim().to_ascii_lowercase()).filter(|name| !name.is_empty()) {
            state.selected = Some(current);
            state.reveal = true;
        }
    }

    pub(super) fn particle_browser_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame, editor: &mut Editor) {
        let state = &mut self.particle_browser;
        if !state.view_loaded {
            state.view = editor.config.particle_browser_view.clone();
            state.view_loaded = true;
            state.game_changes = editor.game_changes;
        }
        if state.game_changes != editor.game_changes {
            state.game_changes = editor.game_changes;
            state.view.clear_search();
            state.selected = None;
        }
        if let Some(filter) = editor.particle_browser_filter.take() {
            state.view.filter = filter;
        }
        let render_state = frame.wgpu_render_state();
        if !editor.particle_browser_open {
            if state.was_open {
                state.was_open = false;
                state.preview = None;
                state.paused = false;
                state.ended_at = None;
                if let (Some(texture), Some(render_state)) = (state.texture.take(), render_state) {
                    render_state.renderer.write().free_texture(&texture);
                }
                if state.view != editor.config.particle_browser_view {
                    editor.config.particle_browser_view = state.view.clone();
                    editor.save_config();
                }
            }
            return;
        }
        if editor.materials.is_none() {
            editor.particle_browser_open = false;
            editor.message = "Choose a game folder first, so there are particle effects to browse".to_owned();
            return;
        }
        if !state.was_open {
            let ids = editor.particle_targets();
            let pick = if ids.is_empty() {
                Pick::NewEntity
            } else {
                Pick::Keys {
                    ids,
                    key: EFFECT_KEY.to_owned(),
                }
            };
            self.open_particle_browser(editor, pick);
        }
        let state = &mut self.particle_browser;
        state.list_effects(editor);
        let used = state.used_effects(editor);
        let target = state.target(editor);
        let shown = state.filtered(&used);
        let over_window = ctx
            .pointer_hover_pos()
            .zip(state.window)
            .is_some_and(|(pointer, window)| window.contains(pointer));
        let mut commands = Vec::new();
        let keys = over_window && !ctx.wants_keyboard_input();
        let steps = if keys { list_steps(ctx) } else { 0 };
        if keys {
            state.read_keys(ctx, &mut commands);
        }
        let title = match &state.pick {
            Pick::NewEntity => format!("{} Particles: pick the effect for new entities", icon::SPARKLE),
            Pick::Keys { ids, .. } if ids.len() == 1 => {
                format!("{} Particles: pick the entity's effect", icon::SPARKLE)
            }
            Pick::Keys { ids, .. } => format!("{} Particles: pick the effect of {} entities", icon::SPARKLE, ids.len()),
        };
        let size = std::array::from_fn::<f32, 2, _>(|axis| {
            state.view.size[axis].clamp(WINDOW_SIZES[0][axis], WINDOW_SIZES[1][axis])
        });
        let floating = !editor.config.interface.docks.is_grouped(DockPane::Particles);
        let mut content = None;
        let mut open = true;
        let window = super::dialogs::show(
            ctx,
            DockPane::Particles,
            title,
            Some(&mut open),
            |window| {
                window
                    .id(egui::Id::new("particle_browser"))
                    .default_size(size)
                    .max_height(ctx.screen_rect().height() - 60.0)
                    .min_width(WINDOW_SIZES[0][0])
                    .min_height(WINDOW_SIZES[0][1])
                    .resizable(true)
                    .collapsible(false)
            },
            |ui| {
                content = Some(ui.available_size());
                egui::TopBottomPanel::top("particle_browser_tools")
                    .show_inside(ui, |ui| state.toolbar(ui, used.len(), &mut commands));
                egui::TopBottomPanel::bottom("particle_browser_status")
                    .show_inside(ui, |ui| state.status(ui, editor, shown.len(), &target, &mut commands));
                egui::SidePanel::left("particle_browser_files")
                    .resizable(true)
                    .default_width(SIDEBAR_WIDTH)
                    .width_range(160.0..=360.0)
                    .show_inside(ui, |ui| state.sidebar(ui));
                egui::SidePanel::right("particle_browser_details")
                    .resizable(true)
                    .default_width(DETAILS_WIDTH)
                    .width_range(320.0..=900.0)
                    .show_inside(ui, |ui| state.details(ui, editor, render_state, &target, &mut commands));
                egui::CentralPanel::default()
                    .show_inside(ui, |ui| state.list_pane(ui, editor, &shown, &target, steps, &mut commands));
            },
        );
        let shown_at = window.map(|window| window.response.rect);
        let pressed = ctx.input(|input| input.pointer.any_down());
        if floating && pressed && state.window.zip(shown_at).is_some_and(|(old, new)| old.size() != new.size()) {
            state.resized = true;
        }
        state.window = shown_at;
        if let Some(content) = content.filter(|_| floating && !pressed && state.resized) {
            state.view.size = [content.x.round(), content.y.round()];
            state.resized = false;
        }
        if state.view != editor.config.particle_browser_view
            && !ctx.wants_keyboard_input()
            && !ctx.input(|input| input.pointer.any_down())
        {
            editor.config.particle_browser_view = state.view.clone();
            editor.save_config();
        }
        for command in commands {
            match command {
                Command::Use(name) => {
                    let pick = self.particle_browser.pick.clone();
                    if let Err(error) = use_effect(editor, &pick, &name) {
                        editor.message = error;
                    }
                    editor.particle_browser_open = false;
                }
                Command::Copy(name) => {
                    editor.message = format!("Copied {name}");
                    editor.system_clipboard = Some(name);
                }
                Command::Reload => editor.particles.forget(),
            }
        }
        if !open {
            editor.particle_browser_open = false;
        }
    }
}

/// Puts a picked effect where `pick` says: on the entities' key, or on the entity tool,
/// which switches to `info_particle_system`.
fn use_effect(editor: &mut Editor, pick: &Pick, name: &str) -> Result<(), String> {
    match pick {
        Pick::Keys { ids, key } => {
            editor.set_key_on(ids, key, name)?;
            editor.message = match ids.len() {
                1 => format!("Set the effect to {name}"),
                count => format!("Set the effect of {count} entities to {name}"),
            };
        }
        Pick::NewEntity => {
            editor.new_particle = name.to_owned();
            editor.entity_class = PARTICLE_CLASS.to_owned();
            editor.set_tool(Tool::Entity);
            editor.message = format!("The entity tool now places {PARTICLE_CLASS} with {name}");
        }
    }
    Ok(())
}

/// A particle file's name without its folder and extension.
fn short_file(file: &str) -> &str {
    let name = file.rsplit('/').next().unwrap_or(file);
    name.strip_suffix(".pcf").unwrap_or(name)
}

/// What the preview says of the functions of the effect `key` and its children that
/// Mallet does not run or runs only in part, each once.
fn unsupported_functions(effects: &Effects, key: &str) -> Vec<String> {
    let program = Program::new(
        key,
        &|name| effects.get(name).map(|effect| Arc::clone(&effect.definition)),
        &|_| Vec::new(),
    );
    let mut names: Vec<String> = program
        .iter()
        .flat_map(|program| program.all())
        .flat_map(|program| {
            let partial = program.partial.iter().map(|function| (function, " in part"));
            program.unsupported.iter().map(|function| (function, "")).chain(partial)
        })
        .map(|((kind, name), how)| format!("{name} ({}{how})", kind.label()))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

impl ParticleBrowserState {
    /// Sorts the effects once the particle files are read, and again when they were read
    /// anew.
    fn list_effects(&mut self, editor: &Editor) {
        let generation = editor.particles.generation();
        if self.list.as_ref().is_some_and(|list| list.generation == generation) {
            return;
        }
        let list = EffectList::new(generation, editor.particles.effects());
        let gone = |file: &String| !list.files.iter().any(|(known, _, _)| &**known == file.as_str());
        if !list.entries.is_empty() && self.view.file.as_ref().is_some_and(gone) {
            self.view.file = None;
        }
        self.reveal = true;
        self.list = Some(list);
    }

    /// The effects the map's entities play, its instances among them.
    fn used_effects(&mut self, editor: &Editor) -> Arc<HashSet<String>> {
        let generation = editor.scene.geometry_generation;
        if let Some((cached, used)) = &self.used {
            if *cached == generation {
                return Arc::clone(used);
            }
        }
        let used: HashSet<String> = editor
            .scene
            .particles
            .iter()
            .map(|system| system.effect.to_ascii_lowercase())
            .filter(|name| !name.is_empty())
            .collect();
        let used = Arc::new(used);
        self.used = Some((generation, Arc::clone(&used)));
        used
    }

    fn target(&self, editor: &Editor) -> Target {
        match &self.pick {
            Pick::Keys { ids, key } => {
                let mut values = ids
                    .iter()
                    .filter_map(|id| editor.entity(*id))
                    .map(|entity| entity.get(key).unwrap_or_default().trim().to_ascii_lowercase());
                let first = values.next();
                let same = first.is_some() && values.all(|value| Some(&value) == first.as_ref());
                Target {
                    current: first.filter(|name| same && !name.is_empty()),
                    action: match ids.len() {
                        1 => "Use on the entity".to_owned(),
                        count => format!("Use on {count} entities"),
                    },
                }
            }
            Pick::NewEntity => Target {
                current: Some(editor.new_particle.trim().to_ascii_lowercase()).filter(|name| !name.is_empty()),
                action: "Use for new entities".to_owned(),
            },
        }
    }

    /// The rows passing every filter, as places in the list, in name order.
    fn filtered(&self, used: &HashSet<String>) -> Vec<usize> {
        let Some(list) = &self.list else {
            return Vec::new();
        };
        let search = Search::parse(&self.view.filter);
        let view = &self.view;
        let starred: HashSet<String> = view.favourites.iter().map(|name| name.to_ascii_lowercase()).collect();
        list.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| view.file.as_deref().is_none_or(|file| file == &*entry.file))
            .filter(|(_, entry)| !view.used_only || used.contains(&entry.key))
            .filter(|(_, entry)| !view.starred_only || starred.contains(&entry.key))
            .filter(|(_, entry)| !view.loaded_only || entry.loaded_by != LoadedBy::Nothing)
            .filter(|(_, entry)| search.matches(&entry.key))
            .map(|(index, _)| index)
            .collect()
    }

    /// Space pauses or goes on with the preview and Enter uses the effect, while the
    /// mouse is over the window.
    fn read_keys(&mut self, ctx: &egui::Context, commands: &mut Vec<Command>) {
        let pressed = |key| ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
        if pressed(egui::Key::Space) {
            self.paused = !self.paused;
        }
        if pressed(egui::Key::Enter) {
            if let Some(entry) = self.selected_entry() {
                commands.push(Command::Use(entry.name.clone()));
            }
        }
    }

    fn selected_entry(&self) -> Option<&Entry> {
        self.list.as_ref()?.row(self.selected.as_deref()?)
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, used: usize, commands: &mut Vec<Command>) {
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            SearchBox {
                hint: "such as smoke !burst",
                help: "Every word must be in the effect's name. Start a word with ! to leave out effects that \
                       have it. * stands for any text and ? for one character.",
                width: 220.0,
            }
            .show(ui, &mut self.view.filter, &mut self.view.filter_history, &mut self.focus_search);
            ui.separator();
            toggle_chip(
                ui,
                &mut self.view.starred_only,
                &format!("{} Starred", icon::STAR),
                Some(self.view.favourites.len()),
            )
            .on_hover_text("Show only the effects you starred");
            toggle_chip(ui, &mut self.view.used_only, "In the map", Some(used))
                .on_hover_text("Show only the effects the map's entities play");
            toggle_chip(ui, &mut self.view.loaded_only, "Loaded by the game", None).on_hover_text(
                "Show only the effects the game would find: those of the files its own list or the map's list loads",
            );
            ui.separator();
            if ui
                .button(icon::ARROWS_CLOCKWISE)
                .on_hover_text("Read the particle files again, after adding or changing one")
                .clicked()
            {
                commands.push(Command::Reload);
            }
        });
        ui.add_space(2.0);
    }

    /// The particle files, to narrow the list to one.
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        let Some(list) = &self.list else {
            return;
        };
        ui.label(RichText::new("Files").strong());
        ui.add(
            egui::TextEdit::singleline(&mut self.file_search)
                .hint_text(format!("{} Find a file", icon::MAGNIFYING_GLASS))
                .desired_width(f32::INFINITY),
        );
        ui.horizontal(|ui| {
            if ui.selectable_label(self.view.file.is_none(), "All files").clicked() {
                self.view.file = None;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(thousands(list.files.len())).small().color(muted(ui)));
            });
        });
        let term = self.file_search.trim().to_ascii_lowercase();
        let files: Vec<&(Arc<str>, usize, LoadedBy)> = list
            .files
            .iter()
            .filter(|(file, _, _)| term.is_empty() || file.contains(&term))
            .collect();
        egui::ScrollArea::vertical()
            .id_salt("particle_files")
            .auto_shrink([false, false])
            .show_rows(ui, ROW_HEIGHT, files.len(), |ui, rows| {
                for (file, count, loaded_by) in files[rows].iter().copied() {
                    let chosen = self.view.file.as_deref() == Some(&**file);
                    ui.horizontal(|ui| {
                        ui.set_height(ROW_HEIGHT);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(thousands(*count)).small().color(muted(ui)));
                            match loaded_by {
                                LoadedBy::Nothing => {
                                    ui.label(RichText::new(icon::WARNING).small().color(warning(ui)))
                                        .on_hover_text("The game does not load this file");
                                }
                                LoadedBy::Map => {
                                    ui.label(RichText::new("map").small().color(accent(ui)))
                                        .on_hover_text("The map's particle list loads this file");
                                }
                                LoadedBy::Game => {}
                            }
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                if ui.selectable_label(chosen, short_file(file)).on_hover_text(&**file).clicked() {
                                    self.view.file = (!chosen).then(|| file.to_string());
                                    self.reveal = true;
                                }
                            });
                        });
                    });
                }
            });
    }

    /// The list of effects: a click shows one, a double-click uses it, and `steps` rows
    /// down (or up, when negative) is where the arrow keys move.
    fn list_pane(
        &mut self,
        ui: &mut egui::Ui,
        editor: &Editor,
        shown: &[usize],
        target: &Target,
        steps: i32,
        commands: &mut Vec<Command>,
    ) {
        let Some(list) = &self.list else {
            return;
        };
        if list.entries.is_empty() {
            if editor.particles.is_loading() || list.generation == 0 {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the particle files...");
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            } else {
                ui.label(RichText::new("The game has no particle effects.").color(muted(ui)));
            }
            return;
        }
        if shown.is_empty() {
            ui.label(RichText::new("No effect matches.").color(muted(ui)));
            if ui.button("Show every effect").clicked() {
                self.view.clear_search();
                self.view.used_only = false;
                self.view.starred_only = false;
                self.view.loaded_only = false;
            }
            return;
        }
        let row_of = |selected: &Option<String>| {
            let selected = selected.as_ref()?;
            shown.iter().position(|index| list.entries[*index].key == *selected)
        };
        if steps != 0 {
            let last = shown.len() as i64 - 1;
            let row = match row_of(&self.selected) {
                Some(row) => (row as i64 + i64::from(steps)).clamp(0, last),
                None if steps > 0 => 0,
                None => last,
            };
            self.selected = Some(list.entries[shown[row as usize]].key.clone());
            self.follow = true;
        }
        let selected_row = row_of(&self.selected);
        let mut area = egui::ScrollArea::vertical().id_salt("particle_list").auto_shrink([false, false]);
        if std::mem::take(&mut self.reveal) {
            if let Some(row) = selected_row {
                let spacing = ui.spacing().item_spacing.y;
                area = area.vertical_scroll_offset((row as f32 * (ROW_HEIGHT + spacing) - 60.0).max(0.0));
            }
        }
        let follow = std::mem::take(&mut self.follow);
        let mut followed = false;
        let mut clicked = None;
        let mut starred = None;
        area.show_rows(ui, ROW_HEIGHT, shown.len(), |ui, rows| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for row in rows {
                let entry = &list.entries[shown[row]];
                let chosen = self.selected.as_deref() == Some(entry.key.as_str());
                let in_use = target.current.as_deref() == Some(entry.key.as_str());
                let favourite = self.view.favourites.iter().any(|name| name.eq_ignore_ascii_case(&entry.name));
                ui.horizontal(|ui| {
                    ui.set_height(ROW_HEIGHT);
                    let colour = if favourite { accent(ui) } else { muted(ui) };
                    let star = RichText::new(icon::STAR).color(colour);
                    if ui
                        .add(egui::Button::new(star).frame(false))
                        .on_hover_text(if favourite { "Take the star away" } else { "Star this effect" })
                        .clicked()
                    {
                        starred = Some(entry.name.clone());
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if in_use {
                            ui.label(RichText::new("in use").small().color(muted(ui)));
                        }
                        if entry.loaded_by == LoadedBy::Nothing {
                            ui.label(RichText::new(icon::WARNING).color(warning(ui)))
                                .on_hover_text("The game would not find it unless the map lists its file");
                        }
                        ui.label(RichText::new(short_file(&entry.file)).small().color(muted(ui)))
                            .on_hover_text(&*entry.file);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let mut text = RichText::new(&entry.name);
                            if in_use {
                                text = text.color(accent(ui)).strong();
                            }
                            let label = ui.selectable_label(chosen, text);
                            if follow && chosen {
                                label.scroll_to_me(None);
                                followed = true;
                            }
                            if label.double_clicked() {
                                commands.push(Command::Use(entry.name.clone()));
                            }
                            if label.clicked() {
                                clicked = Some(entry.key.clone());
                            }
                        });
                    });
                });
            }
        });
        if let Some(key) = clicked {
            self.selected = Some(key);
        }
        if let Some(name) = starred {
            toggle_favourite(&mut self.view.favourites, &name);
        }
        if follow && !followed && selected_row.is_some() {
            self.reveal = true;
            ui.ctx().request_repaint();
        }
    }

    /// The picked effect playing by itself, its controls and what it is made of.
    fn details(
        &mut self,
        ui: &mut egui::Ui,
        editor: &mut Editor,
        render_state: Option<&RenderState>,
        target: &Target,
        commands: &mut Vec<Command>,
    ) {
        ui.set_min_width(ui.available_width());
        let Some(entry) = self.selected_entry() else {
            ui.add_space(8.0);
            let text = match &self.selected {
                Some(name) if self.list.as_ref().is_some_and(|list| !list.entries.is_empty()) => {
                    format!("The particle files have no effect called {name}.")
                }
                _ => "Click an effect to watch it.".to_owned(),
            };
            ui.label(RichText::new(text).color(muted(ui)));
            return;
        };
        if self.shown_key.as_deref() != Some(entry.key.as_str()) {
            self.shown_key = Some(entry.key.clone());
            self.paused = false;
        }
        let Some(entry) = self.selected_entry() else {
            return;
        };
        let (name, key, file, loaded_by) =
            (entry.name.clone(), entry.key.clone(), Arc::clone(&entry.file), entry.loaded_by);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&name).strong().size(15.0));
            if ui.button(icon::COPY).on_hover_text("Copy the name").clicked() {
                commands.push(Command::Copy(name.clone()));
            }
            if ui.button(format!("{} {}", icon::CHECK, target.action)).clicked() {
                commands.push(Command::Use(name.clone()));
            }
        });
        let height = (ui.available_height() * 0.52).max(160.0);
        let size = egui::vec2(ui.available_width(), height);
        let count = self.show_preview(ui, editor, render_state, &name, size);
        ui.horizontal(|ui| {
            let (symbol, label) = if self.paused { (icon::PLAY, "Play") } else { (icon::PAUSE, "Pause") };
            if ui.button(format!("{symbol} {label}")).clicked() {
                self.paused = !self.paused;
            }
            if ui.button(format!("{} Restart", icon::ARROW_COUNTER_CLOCKWISE)).clicked() {
                if let Some(preview) = &mut self.preview {
                    preview.restart();
                    self.ended_at = None;
                }
            }
            ui.add(
                egui::Slider::new(&mut self.view.speed, SPEEDS)
                    .logarithmic(true)
                    .fixed_decimals(1)
                    .text("speed"),
            );
        });
        ui.label(RichText::new(format!("{} particles", thousands(count))).small().color(muted(ui)));
        egui::ScrollArea::vertical()
            .id_salt("particle_facts")
            .auto_shrink([false, false])
            .show(ui, |ui| self.facts(ui, editor, &key, &file, loaded_by));
    }

    /// Draws the effect `name` into a rectangle `size` large, turned and zoomed by the
    /// mouse, and draws again for as long as it moves. Returns how many particles there
    /// are.
    fn show_preview(
        &mut self,
        ui: &mut egui::Ui,
        editor: &mut Editor,
        render_state: Option<&RenderState>,
        name: &str,
        size: egui::Vec2,
    ) -> usize {
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
        let note = |text: &str, color: Color32| {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(14.0),
                color,
            );
        };
        let Some(render_state) = render_state else {
            note("The preview needs the graphics card", muted(ui));
            return 0;
        };
        if response.dragged() {
            let delta = response.drag_delta();
            self.angle.yaw -= f64::from(delta.x) * 0.4;
            self.angle.pitch = (self.angle.pitch + f64::from(delta.y) * 0.4).clamp(-89.0, 89.0);
        }
        if response.double_clicked() {
            self.angle = PreviewAngle::default();
        }
        if response.hovered() {
            let scroll = ui.input(|input| input.raw_scroll_delta.y);
            if scroll != 0.0 {
                self.angle.zoom = (self.angle.zoom * f64::from(scroll * 0.002).exp()).clamp(0.2, 12.0);
            }
        }
        let preview = self
            .preview
            .get_or_insert_with(|| ParticlePreview::new(super::new_renderer(render_state)));
        self.preview_error = preview.show(editor, name).err();
        if let Some(error) = &self.preview_error {
            note(error, warning(ui));
            return 0;
        }
        let scale = ui.ctx().pixels_per_point();
        let pixels = [
            (rect.width() * scale).round().max(1.0) as u32,
            (rect.height() * scale).round().max(1.0) as u32,
        ];
        let playback = ParticlePlayback {
            paused: self.paused,
            speed: self.view.speed.clamp(*SPEEDS.start(), *SPEEDS.end()),
            most: editor.config.view.particle_limit() as usize,
            ..ParticlePlayback::default()
        };
        let (view, recreated) = preview.draw_view(editor, self.angle, playback, pixels);
        let id = super::show_texture(render_state, &mut self.texture, view, recreated);
        let full = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        painter.image(id, rect, full, Color32::WHITE);
        painter.text(
            rect.left_bottom() + egui::vec2(8.0, -6.0),
            egui::Align2::LEFT_BOTTOM,
            "Drag to turn, wheel to zoom, double-click to look as before",
            egui::FontId::proportional(11.0),
            Color32::from_white_alpha(150),
        );
        let now = ui.input(|input| input.time);
        if preview.is_finished() && !self.paused {
            let left = *self.ended_at.get_or_insert(now) + REPLAY_DELAY - now;
            if left <= 0.0 {
                preview.replay();
                self.ended_at = None;
                ui.ctx().request_repaint();
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
        } else {
            self.ended_at = None;
        }
        if preview.is_moving() || preview.is_loading() {
            ui.ctx().request_repaint();
        }
        preview.particle_count()
    }

    /// The warnings and the file, material, children and control points of an effect.
    fn facts(&mut self, ui: &mut egui::Ui, editor: &Editor, key: &str, file: &str, loaded_by: LoadedBy) {
        let effects = editor.particles.effects();
        let Some(effect) = effects.get(key) else {
            return;
        };
        if loaded_by == LoadedBy::Nothing {
            ui.label(
                RichText::new(format!(
                    "{} The game would not find this effect. No list loads {file}, so the map has to name it in \
                     maps/<map name>_particles.txt.",
                    icon::WARNING
                ))
                .color(warning(ui)),
            );
        }
        let generation = editor.particles.generation();
        if self.unsupported.as_ref().is_none_or(|(known, read, _)| known != key || *read != generation) {
            self.unsupported = Some((key.to_owned(), generation, unsupported_functions(effects, key)));
        }
        if let Some((_, _, missing)) = self.unsupported.as_ref().filter(|(_, _, missing)| !missing.is_empty()) {
            ui.label(
                RichText::new(format!(
                    "{} Mallet does not run these functions, or only in part, so the game may show it differently: {}",
                    icon::WARNING,
                    missing.join(", ")
                ))
                .color(warning(ui)),
            );
        }
        ui.add_space(4.0);
        let mut chosen = None;
        egui::Grid::new("particle_facts_grid")
            .num_columns(2)
            .spacing([12.0, 2.0])
            .show(ui, |ui| {
                let label = |ui: &mut egui::Ui, text: &str| {
                    ui.label(RichText::new(text).color(muted(ui)));
                };
                label(ui, "File");
                let loads = match loaded_by {
                    LoadedBy::Nothing => "not loaded by the game",
                    LoadedBy::Game => "loaded by the game",
                    LoadedBy::Map => "loaded by the map",
                };
                ui.add(egui::Label::new(format!("{file} ({loads})")).wrap());
                ui.end_row();
                label(ui, "Material");
                ui.add(egui::Label::new(effect.definition.material()).wrap());
                ui.end_row();
                label(ui, "Children");
                ui.vertical(|ui| {
                    if effect.definition.children.is_empty() {
                        ui.label("none");
                    }
                    for child in &effect.definition.children {
                        let delay = match child.delay {
                            delay if delay > 0.0 => format!(", after {delay} s"),
                            _ => String::new(),
                        };
                        if effects.get(&child.system).is_none() {
                            ui.label(RichText::new(format!("{} (missing){delay}", child.system)).color(warning(ui)));
                        } else if ui.link(format!("{}{delay}", child.system)).clicked() {
                            chosen = Some(child.system.to_ascii_lowercase());
                        }
                    }
                });
                ui.end_row();
                label(ui, "Control points");
                let points = control_points(effects, key);
                let text = if points.is_empty() {
                    "only its own place".to_owned()
                } else {
                    let numbers: Vec<String> = points.iter().map(usize::to_string).collect();
                    let keys: Vec<String> = points.iter().map(|point| format!("cpoint{point}")).collect();
                    format!(
                        "also reads {}, which the entity sets with {}",
                        numbers.join(", "),
                        keys.join(", ")
                    )
                };
                ui.add(egui::Label::new(text).wrap());
                ui.end_row();
            });
        if let Some(child) = chosen {
            self.selected = Some(child);
            self.reveal = true;
        }
    }

    fn status(
        &mut self,
        ui: &mut egui::Ui,
        editor: &Editor,
        shown: usize,
        target: &Target,
        commands: &mut Vec<Command>,
    ) {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let total = self.list.as_ref().map_or(0, |list| list.entries.len());
            let counts = if editor.particles.is_loading() {
                "Reading the particle files...".to_owned()
            } else if total == shown {
                format!("{} effects", thousands(total))
            } else {
                format!("{} of {} effects", thousands(shown), thousands(total))
            };
            ui.label(RichText::new(counts).small().color(muted(ui)));
            if let Some(name) = self.selected_entry().map(|entry| entry.name.clone()) {
                ui.separator();
                ui.label(RichText::new(&name).monospace().small());
                if ui.small_button(&target.action).clicked() {
                    commands.push(Command::Use(name));
                }
            }
        });
    }
}
