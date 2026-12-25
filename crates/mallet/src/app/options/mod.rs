//! Mallet Options (Edit > Mallet Options...): every setting in one window. Pages are
//! listed by topic on the left, under a search box that finds any setting by its name or
//! explanation. Changes apply at once and are saved to `config.json`.

mod form;
mod pages;

use std::path::PathBuf;

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;

use super::compile_window::open_folder;
use super::MalletApp;
use crate::config;
use crate::dock_layout::DockPane;
use crate::editor::Editor;
use crate::keymap::KeyMap;
use form::{confirm_button, muted, Form};
pub(super) use pages::{camera_quick_settings, lighting_quick_settings};

/// The width of the list of pages.
const SIDEBAR_WIDTH: f32 = 210.0;
/// The height of each page in the list of pages.
const NAV_ITEM_HEIGHT: f32 = 30.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Game,
    Tools,
    Compiling,
    Viewports,
    Lighting,
    Sound,
    Colors,
    Editing,
    Files,
    TextureBrowser,
    Interface,
    Keyboard,
    Agents,
}

/// The pages, grouped under a heading each, in the order the list shows them.
const GROUPS: [(&str, &[Section]); 4] = [
    ("Game and compiling", &[Section::Game, Section::Tools, Section::Compiling]),
    (
        "Views",
        &[Section::Viewports, Section::Lighting, Section::Sound, Section::Colors],
    ),
    (
        "Editing",
        &[Section::Editing, Section::TextureBrowser, Section::Files],
    ),
    ("Mallet", &[Section::Interface, Section::Keyboard, Section::Agents]),
];

impl Section {
    const ALL: [Section; 13] = [
        Section::Game,
        Section::Tools,
        Section::Compiling,
        Section::Viewports,
        Section::Lighting,
        Section::Sound,
        Section::Colors,
        Section::Editing,
        Section::Files,
        Section::TextureBrowser,
        Section::Interface,
        Section::Keyboard,
        Section::Agents,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|section| *section == self).unwrap_or(0)
    }

    fn glyph(self) -> &'static str {
        match self {
            Section::Game => icon::GAME_CONTROLLER,
            Section::Tools => icon::WRENCH,
            Section::Compiling => icon::HAMMER,
            Section::Viewports => icon::MONITOR,
            Section::Lighting => icon::SUN,
            Section::Sound => icon::SPEAKER_HIGH,
            Section::Colors => icon::PALETTE,
            Section::Editing => icon::CUBE,
            Section::Files => icon::FILES,
            Section::TextureBrowser => icon::IMAGES,
            Section::Interface => icon::APP_WINDOW,
            Section::Keyboard => icon::KEYBOARD,
            Section::Agents => icon::PLUGS_CONNECTED,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Section::Game => "Game",
            Section::Tools => "Compile tools",
            Section::Compiling => "Compiling",
            Section::Viewports => "Viewports",
            Section::Lighting => "Lighting preview",
            Section::Sound => "Sound preview",
            Section::Colors => "Colours",
            Section::Editing => "Editing",
            Section::Files => "Files",
            Section::TextureBrowser => "Texture browser",
            Section::Interface => "Interface",
            Section::Keyboard => "Keyboard",
            Section::Agents => "Automation",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Section::Game => "The game whose textures, models and entity classes Mallet uses, and that maps compile for.",
            Section::Tools => "The programs that compile maps. Mallet finds them next to the game unless you choose others.",
            Section::Compiling => "How compiles run. Presets and their steps are edited in the compile window (F9).",
            Section::Viewports => "How the views look and how the 3D camera moves.",
            Section::Lighting => {
                "How the 3D Lighting Preview lights the map. Click a 3D view's label and pick 3D Lighting Preview to see it."
            }
            Section::Sound => "Hear what a player standing at the 3D camera would hear, by the game's own rules.",
            Section::Colors => "The colours the views are drawn with. The defaults are Hammer's.",
            Section::Editing => "What new brushes and entities start with, and how selections move, turn and scale.",
            Section::Files => "How maps are saved and autosaved, and how Windows opens them.",
            Section::TextureBrowser => "How the texture browser scrolls and loads its thumbnails.",
            Section::Interface => "How Mallet's window looks and draws, what Discord shows, and whether Mallet looks for updates.",
            Section::Keyboard => "Every shortcut. Search above for an action or a key to find one. Rebinding comes later.",
            Section::Agents => {
                "A local MCP server lets AI assistants and other programs on this computer inspect, edit and compile maps."
            }
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "game" => Section::Game,
            "tools" => Section::Tools,
            "compiling" => Section::Compiling,
            "viewports" => Section::Viewports,
            "lighting" => Section::Lighting,
            "sound" => Section::Sound,
            "colors" => Section::Colors,
            "editing" => Section::Editing,
            "files" => Section::Files,
            "texture_browser" => Section::TextureBrowser,
            "interface" => Section::Interface,
            "keyboard" => Section::Keyboard,
            "agents" => Section::Agents,
            _ => return None,
        })
    }

    /// Puts the page's settings back to their defaults, or returns false for a page with
    /// nothing to put back.
    fn reset(self, editor: &mut Editor) -> bool {
        let config = &mut editor.config;
        match self {
            Section::Game | Section::Keyboard => return false,
            Section::Tools => {
                for tool in config::ToolKind::ALL {
                    config.tools.set(tool, None);
                }
            }
            Section::Compiling => config.compile = config::CompileOptions::default(),
            Section::Viewports => {
                config.view = config::ViewOptions {
                    texture_scroll: config.view.texture_scroll,
                    ..config::ViewOptions::default()
                };
            }
            Section::Lighting => config.lighting = config::LightingOptions::default(),
            Section::Sound => config.sound = config::SoundOptions::default(),
            Section::Colors => config.colors = config::ColorOptions::default(),
            Section::Editing => {
                config.editing = config::EditingOptions::default();
                config.transform = config::TransformOptions::default();
            }
            Section::Files => {
                config.files = config::FileOptions::default();
                config.autosave = config::AutosaveOptions::default();
            }
            Section::TextureBrowser => {
                config.texture_browser = config::TextureBrowserOptions::default();
                config.view.texture_scroll = config::ViewOptions::default().texture_scroll;
            }
            Section::Interface => {
                let viewports = std::mem::take(&mut config.interface.viewports);
                let mut docks = std::mem::take(&mut config.interface.docks);
                docks.reset();
                config.interface = config::InterfaceOptions::default();
                config.interface.viewports = viewports;
                config.interface.docks = docks;
                config.discord = config::DiscordOptions::default();
                config.updates.check_on_start = config::UpdateOptions::default().check_on_start;
            }
            Section::Agents => config.agents = config::AgentOptions::default(),
        }
        true
    }

    /// Whether the page has something to put back, for showing its reset button.
    fn can_reset(self) -> bool {
        !matches!(self, Section::Game | Section::Keyboard)
    }
}

#[derive(Default)]
pub(super) struct OptionsState {
    section: Section,
    /// What the search box holds; while it has words, every page's matching settings show.
    query: String,
    /// Settings changed since they were last written; saved once the mouse is released.
    dirty: bool,
    /// How many settings of each page the search matched when last drawn.
    matches: [usize; Section::ALL.len()],
}

/// Something to do once the window is drawn.
pub(super) enum Command {
    ChooseGame(PathBuf),
    DetectGame,
    ChooseFgds(Vec<PathBuf>),
    /// Read these FGD files after the ones already read.
    AddFgds(Vec<PathBuf>),
    /// Stop reading the FGD file at this place in the list.
    RemoveFgd(usize),
    /// Mount the game folder again, after the mounted games changed.
    Remount,
}

impl MalletApp {
    pub(super) fn options_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if let Some(section) = editor.options_section.take() {
            if let Some(section) = Section::from_key(&section) {
                self.options.section = section;
                self.options.query.clear();
            }
        }
        if let Some(query) = editor.options_search.take() {
            self.options.query = query;
        }
        if !editor.options_open {
            return;
        }
        let state = &mut self.options;
        let keymap = &self.keymap;
        let mcp_url = self.mcp_url.clone();
        let mut open = true;
        let mut commands = Vec::new();
        super::dialogs::show(
            ctx,
            DockPane::Options,
            format!("{} Mallet Options", icon::GEAR),
            Some(&mut open),
            |window| {
                window
                    .id(egui::Id::new("mallet_options"))
                    .default_size([940.0, 640.0])
                    .min_width(720.0)
                    .min_height(420.0)
                    .resizable(true)
                    .collapsible(false)
            },
            |ui| {
                egui::TopBottomPanel::bottom("options_footer")
                    .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 4)))
                    .show_inside(ui, footer);
                egui::SidePanel::left("options_sidebar_panel")
                    .resizable(false)
                    .exact_width(SIDEBAR_WIDTH)
                    .frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 10, top: 0, bottom: 0 }))
                    .show_inside(ui, |ui| sidebar(ui, state, editor));
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 0, top: 0, bottom: 0 }))
                    .show_inside(ui, |ui| {
                        let page = Page {
                            commands: &mut commands,
                            keymap,
                            mcp_url: mcp_url.as_deref(),
                        };
                        content_area(ui, state, editor, page);
                    });
            },
        );
        if !open {
            editor.options_open = false;
        }
        for command in commands {
            let result = match command {
                Command::ChooseGame(folder) => editor.choose_game(&folder).map(|_| ()),
                Command::DetectGame => match config::detect_game_dir(editor.config.steam_dir.as_deref()) {
                    Some(folder) => editor.choose_game(&folder).map(|_| ()),
                    None => Err("No known Source game was found in the Steam libraries".to_owned()),
                },
                Command::ChooseFgds(paths) => editor.choose_fgds(paths).map(|_| ()),
                Command::AddFgds(paths) => editor.add_fgds(paths).map(|_| ()),
                Command::RemoveFgd(index) => editor.remove_fgd(index).map(|_| ()),
                Command::Remount => match editor.game_dir().map(PathBuf::from) {
                    Some(folder) => {
                        let fgds = editor.config.fgds.clone();
                        editor.save_config();
                        editor.set_game_dir(&folder).map(|_| ()).and_then(|()| {
                            if fgds.is_empty() {
                                Ok(())
                            } else {
                                editor.set_fgds(&fgds).map(|_| ())
                            }
                        })
                    }
                    None => Ok(()),
                },
            };
            if let Err(error) = result {
                editor.message = error;
            }
        }
        let busy = ctx.input(|input| input.pointer.any_down()) || ctx.wants_keyboard_input();
        if self.options.dirty && (!busy || !editor.options_open) {
            editor.save_config();
            self.options.dirty = false;
        }
    }
}

/// What some pages need besides the editor.
struct Page<'a> {
    commands: &'a mut Vec<Command>,
    keymap: &'a KeyMap,
    mcp_url: Option<&'a str>,
}

/// Draws one page's settings into `form`.
fn draw_page(section: Section, ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor, page: &mut Page) {
    match section {
        Section::Game => pages::game(ui, form, editor, page.commands),
        Section::Tools => pages::tools(ui, form, editor),
        Section::Compiling => pages::compiling(ui, form, editor),
        Section::Viewports => pages::viewports(ui, form, editor),
        Section::Lighting => pages::lighting(ui, form, editor),
        Section::Sound => pages::sound(ui, form, editor),
        Section::Colors => pages::colors(ui, form, editor),
        Section::Editing => pages::editing(ui, form, editor),
        Section::Files => pages::files(ui, form, editor),
        Section::TextureBrowser => pages::texture_browser(ui, form, editor),
        Section::Interface => pages::interface(ui, form, editor),
        Section::Keyboard => pages::keyboard(ui, form, page.keymap),
        Section::Agents => pages::agents(ui, form, editor, page.mcp_url),
    }
}

/// The search box and the list of pages, grouped by topic.
fn sidebar(ui: &mut egui::Ui, state: &mut OptionsState, editor: &Editor) {
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        let clear = !state.query.is_empty();
        let width = ui.available_width() - if clear { 28.0 } else { 0.0 };
        ui.add(
            egui::TextEdit::singleline(&mut state.query)
                .hint_text(format!("{}  Search settings", icon::MAGNIFYING_GLASS))
                .desired_width(width),
        );
        if clear && ui.small_button(icon::X).on_hover_text("Clear the search").clicked() {
            state.query.clear();
        }
    });
    let searching = !state.query.trim().is_empty();
    egui::ScrollArea::vertical()
        .id_salt("options_sidebar")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (group, sections) in GROUPS {
                ui.add_space(12.0);
                ui.label(RichText::new(group.to_uppercase()).size(11.0).strong().color(muted(ui)));
                ui.add_space(2.0);
                for &section in sections {
                    let matches = searching.then(|| state.matches[section.index()]);
                    let attention = section == Section::Game && editor.game_dir().is_none();
                    let selected = !searching && state.section == section;
                    if nav_item(ui, section, selected, matches, attention).clicked() {
                        state.section = section;
                        state.query.clear();
                    }
                }
            }
        });
}

/// One page in the list: its icon and name, highlighted when open. While searching it
/// shows how many settings matched, and is dimmed when none did. `attention` marks a page
/// that needs setting up.
fn nav_item(
    ui: &mut egui::Ui,
    section: Section,
    selected: bool,
    matches: Option<usize>,
    attention: bool,
) -> egui::Response {
    let size = egui::vec2(ui.available_width(), NAV_ITEM_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let response = response.on_hover_text(section.description());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let visuals = ui.visuals();
    let accent = visuals.selection.bg_fill;
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 6.0, accent.gamma_multiply(0.28));
        let bar = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 2.0, rect.center().y),
            egui::vec2(3.0, NAV_ITEM_HEIGHT * 0.55),
        );
        painter.rect_filled(bar, 1.5, accent);
    } else if response.hovered() {
        painter.rect_filled(rect, 6.0, visuals.widgets.hovered.weak_bg_fill);
    }
    let dimmed = matches == Some(0);
    let color = if selected || response.hovered() {
        visuals.strong_text_color()
    } else if dimmed {
        visuals.weak_text_color().gamma_multiply(0.6)
    } else {
        visuals.text_color()
    };
    let font = egui::FontId::proportional(14.0);
    painter.text(
        egui::pos2(rect.left() + 14.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        section.glyph(),
        egui::FontId::proportional(16.0),
        if selected { accent } else { color },
    );
    painter.text(
        egui::pos2(rect.left() + 40.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        section.name(),
        font.clone(),
        color,
    );
    let right = egui::pos2(rect.right() - 10.0, rect.center().y);
    if let Some(count) = matches.filter(|count| *count > 0) {
        let galley = painter.layout_no_wrap(count.to_string(), egui::FontId::proportional(11.0), visuals.strong_text_color());
        let pill = egui::Rect::from_center_size(
            right - egui::vec2(galley.size().x * 0.5 + 4.0, 0.0),
            galley.size() + egui::vec2(10.0, 2.0),
        );
        painter.rect_filled(pill, pill.height() * 0.5, accent.gamma_multiply(0.45));
        painter.galley(pill.center() - galley.size() * 0.5, galley, visuals.strong_text_color());
    } else if attention {
        painter.circle_filled(right - egui::vec2(4.0, 0.0), 4.0, pages::ERROR);
    }
    response
}

/// The open page, or every page's matching settings while searching.
fn content_area(ui: &mut egui::Ui, state: &mut OptionsState, editor: &mut Editor, mut page: Page) {
    let query = state.query.trim().to_owned();
    let mut form = Form::new(&query);
    let salt = if form.searching() {
        "search".to_owned()
    } else {
        format!("{:?}", state.section)
    };
    egui::ScrollArea::vertical()
        .id_salt(("options_page", salt))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width() - 12.0);
            if form.searching() {
                let total: usize = state.matches.iter().sum();
                page_header(
                    ui,
                    icon::MAGNIFYING_GLASS,
                    "Search results",
                    &match total {
                        1 => "1 setting matches.".to_owned(),
                        count => format!("{count} settings match."),
                    },
                    |_| {},
                );
                let mut found = 0;
                for section in Section::ALL {
                    form.begin_page(section.name());
                    draw_page(section, ui, &mut form, editor, &mut page);
                    state.matches[section.index()] = form.shown;
                    found += form.shown;
                }
                if found == 0 {
                    no_results(ui, &query);
                }
            } else {
                let section = state.section;
                let mut reset = false;
                page_header(ui, section.glyph(), section.name(), section.description(), |ui| {
                    if section.can_reset() {
                        reset = confirm_button(
                            ui,
                            &format!("{} Reset", icon::ARROW_COUNTER_CLOCKWISE),
                            &format!("Put every {} setting back to its default?", section.name().to_lowercase()),
                            "Reset",
                        );
                    }
                });
                if reset && section.reset(editor) {
                    form.dirty = true;
                    editor.message = format!("Reset the {} settings", section.name().to_lowercase());
                }
                form.begin_page(section.name());
                draw_page(section, ui, &mut form, editor, &mut page);
            }
        });
    state.dirty |= form.dirty;
}

/// A page's large icon, title and description, with `actions` drawn at the right.
fn page_header(ui: &mut egui::Ui, glyph: &str, title: &str, description: &str, actions: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(4.0);
    let accent = ui.visuals().selection.bg_fill;
    ui.horizontal_top(|ui| {
        ui.label(RichText::new(glyph).size(30.0).color(accent));
        ui.add_space(6.0);
        let text_width = (ui.available_width() - 110.0).max(200.0);
        ui.allocate_ui_with_layout(
            egui::vec2(text_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(text_width);
                ui.label(RichText::new(title).size(21.0).strong().color(ui.visuals().strong_text_color()));
                ui.add(egui::Label::new(RichText::new(description).color(muted(ui))).wrap());
            },
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), actions);
    });
    ui.add_space(14.0);
}

/// What the page shows when a search matches nothing.
fn no_results(ui: &mut egui::Ui, query: &str) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(icon::MAGNIFYING_GLASS).size(40.0).color(muted(ui)));
        ui.add_space(6.0);
        ui.label(RichText::new(format!("No settings match \u{201c}{query}\u{201d}")).size(16.0).strong());
        ui.label(RichText::new("Try another word, such as fov, autosave, shadow or grid.").color(muted(ui)));
    });
}

/// The bar along the bottom: a reminder that changes save themselves, and the settings
/// folder.
fn footer(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("{} Changes apply at once and are saved automatically.", icon::CHECK_CIRCLE))
                .size(12.0)
                .color(muted(ui)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(folder) = config::data_dir() {
                if ui
                    .small_button(format!("{} Open the settings folder", icon::FOLDER_OPEN))
                    .on_hover_text(folder.display().to_string())
                    .clicked()
                {
                    open_folder(&folder);
                }
            }
        });
    });
}
