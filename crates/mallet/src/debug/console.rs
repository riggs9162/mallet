//! The debug console: the log, a line to type commands on, an overlay with the latest log
//! entries, and a window with what the editor is doing.

mod commands;
mod entries;
mod events;
mod line;
mod state;
mod watch;

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use super::{log, Area, Command, Item, View};
use crate::editor::Editor;
use entries::Entries;
use log::Level;

/// The command line's id, which it keeps between frames.
const LINE_ID: &str = "debug console line";
/// The narrowest the console window gets, which leaves room to search and to read.
const NARROWEST: f32 = 580.0;
/// How soon a new log entry shows when nothing else draws the window. The pause keeps
/// something that logs in every frame from making Mallet draw without end.
const SHOW_SOON: Duration = Duration::from_millis(100);
const WARNING: Color32 = Color32::from_rgb(230, 180, 70);
const ERROR: Color32 = Color32::from_rgb(235, 90, 80);

/// The console area's state.
#[derive(Default)]
pub struct Console {
    entries: Entries,
    line: String,
    history: line::History,
    /// What the last Tab could have meant, shown until the line changes.
    choices: Vec<&'static str>,
    /// Whether Escape was pressed in an empty field, which leaves it once the key is up.
    leaving: bool,
    requests: Vec<String>,
    watch: watch::Watch,
    /// The frame the console window was last drawn in, by [`Editor::frames_drawn`].
    drawn: Option<u64>,
}

/// The colour a level's entries have; none for those that are only for information.
fn level_color(level: Level) -> Option<Color32> {
    match level {
        Level::Error => Some(ERROR),
        Level::Warn => Some(WARNING),
        _ => None,
    }
}

impl Area for Console {
    fn overlays(&self) -> &'static [Item] {
        &[Item {
            name: "events",
            label: "Events",
            about: "The latest log entries, fading out in the top right corner of the active 3D view",
        }]
    }

    fn draw(&mut self, _overlay: &'static str, view: &View<'_>, editor: &Editor) {
        if events::shows_in(view, editor) {
            events::draw(view, &self.entries);
        }
    }

    fn windows(&self) -> &'static [Item] {
        &[
            Item {
                name: "console",
                label: "Console",
                about: "The log, and a line to type commands on",
            },
            Item {
                name: "state",
                label: "State",
                about: "What the editor is doing: tool, modes, selection, camera, loading, compile and more",
            },
        ]
    }

    fn window(&mut self, window: &'static str, ui: &mut egui::Ui, editor: &mut Editor) {
        if window == "state" {
            state::show(ui, editor);
        } else {
            self.show(ui, editor);
        }
    }

    fn frame(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let now = Instant::now();
        let resumed = self.watch.look(ctx, editor, now);
        if self.entries.take((!resumed).then_some(now)) {
            ctx.request_repaint_after(SHOW_SOON);
        }
    }

    fn commands(&self) -> &'static [Command] {
        commands::COMMANDS
    }

    fn run(&mut self, command: &'static str, arguments: &[&str], editor: &mut Editor) -> Result<String, String> {
        if command == "clear" {
            self.entries.clear();
            return Ok(String::new());
        }
        commands::run(command, arguments, editor)
    }

    fn requests(&mut self) -> Vec<String> {
        std::mem::take(&mut self.requests)
    }
}

impl Console {
    /// Fills the console window. A window opened while Mallet runs starts with the command
    /// line ready to type on; one that is there from the start leaves the keys to the views.
    fn show(&mut self, ui: &mut egui::Ui, editor: &Editor) {
        let frame = editor.frames_drawn;
        let opened = frame > 1 && self.drawn.is_none_or(|drawn| drawn + 1 < frame);
        self.drawn = Some(frame);
        ui.set_min_width(NARROWEST);
        self.show_filters(ui);
        ui.separator();
        let spacing = ui.spacing().item_spacing.y;
        let small = ui.text_style_height(&egui::TextStyle::Small);
        let below = ui.spacing().interact_size.y + small + spacing * 3.0;
        self.entries.show(ui, (ui.available_height() - below).max(60.0));
        let hint = if self.choices.is_empty() {
            "Enter runs, Tab completes, Up and Down go through earlier lines, help lists the commands".to_owned()
        } else {
            self.choices.join("   ")
        };
        ui.add(egui::Label::new(RichText::new(hint).small().weak()).truncate());
        self.show_line(ui, opened);
    }

    /// The row of filters above the log.
    fn show_filters(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut filter = self.entries.filter().clone();
            let counts = self.entries.counts();
            for (index, (name, color)) in [("Errors", Some(ERROR)), ("Warnings", Some(WARNING)), ("Info", None)]
                .into_iter()
                .enumerate()
            {
                let mut text = RichText::new(format!("{name} {}", counts[index]));
                if let Some(color) = color.filter(|_| counts[index] > 0) {
                    text = text.color(color);
                }
                let mut shown = !filter.hidden[index];
                ui.toggle_value(&mut shown, text)
                    .on_hover_text("Show or hide these entries");
                filter.hidden[index] = !shown;
            }
            egui::ComboBox::from_id_salt("debug console source")
                .width(110.0)
                .selected_text(filter.source.as_deref().unwrap_or("All sources"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut filter.source, None, "All sources");
                    for source in self.entries.sources() {
                        ui.selectable_value(&mut filter.source, Some(source.clone()), source);
                    }
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Clear").on_hover_text("Empty this list; savelog still writes it all").clicked() {
                    self.entries.clear();
                }
                if ui.button("Copy").on_hover_text("Copy the entries on show").clicked() {
                    ui.ctx().copy_text(self.entries.shown_text());
                }
                let search = ui.add(
                    egui::TextEdit::singleline(&mut filter.text)
                        .hint_text("Search")
                        .desired_width(f32::INFINITY),
                );
                keep_escape(ui, search.id, false, &mut filter.text, &mut self.leaving);
            });
            self.entries.set_filter(filter);
        });
    }

    /// The command line. Its keys are taken before the field sees them, and it keeps Tab
    /// and Escape from the rest of the window while it has the focus.
    fn show_line(&mut self, ui: &mut egui::Ui, opened: bool) {
        let id = egui::Id::new(LINE_ID);
        if ui.memory(|memory| memory.has_focus(id)) {
            let pressed = |key| ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
            let older = pressed(egui::Key::ArrowUp);
            let newer = pressed(egui::Key::ArrowDown);
            let tab = pressed(egui::Key::Tab);
            let recalled = match (older, newer) {
                (true, _) => self.history.older(&self.line),
                (_, true) => self.history.newer(),
                _ => None,
            };
            if let Some(line) = recalled {
                self.set_line(ui, line);
                self.choices.clear();
            }
            if tab {
                let completion = line::complete(&self.line, line::options);
                self.set_line(ui, completion.line);
                self.choices = completion.choices;
            }
        }
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.line)
                .id(id)
                .font(egui::TextStyle::Monospace)
                .hint_text("Command")
                .desired_width(f32::INFINITY),
        );
        if field.changed() {
            self.choices.clear();
        }
        if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
            self.enter();
            field.request_focus();
        }
        if opened {
            field.request_focus();
        }
        keep_escape(ui, id, true, &mut self.line, &mut self.leaving);
    }

    /// Puts `line` on the command line with the cursor at its end.
    fn set_line(&mut self, ui: &egui::Ui, line: String) {
        let id = egui::Id::new(LINE_ID);
        let end = egui::text::CCursor::new(line.chars().count());
        self.line = line;
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ui.ctx(), id);
    }

    /// Asks for the typed line to be run, and empties it.
    fn enter(&mut self) {
        let line = std::mem::take(&mut self.line);
        let line = line.trim();
        self.choices.clear();
        if line.is_empty() {
            return;
        }
        log::info("console", format!("> {line}"));
        self.history.add(line);
        self.requests.push(line.to_owned());
    }
}

/// Makes Escape empty a text field, or leave it when it is empty, and with `tab` keeps Tab
/// in it too. egui alone drops the focus before Mallet's shortcuts look at the keys, so
/// that Escape would also clear the map's selection; for the same reason the field is left
/// only when the key comes up.
fn keep_escape(ui: &egui::Ui, id: egui::Id, tab: bool, text: &mut String, leaving: &mut bool) {
    if !ui.memory(|memory| memory.has_focus(id)) {
        return;
    }
    let filter = egui::EventFilter {
        tab,
        horizontal_arrows: true,
        vertical_arrows: true,
        escape: true,
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
    let (pressed, released) = ui.input(|input| {
        (
            input.key_pressed(egui::Key::Escape),
            input.key_released(egui::Key::Escape),
        )
    });
    if pressed && !*leaving {
        *leaving = text.is_empty();
        text.clear();
    }
    if released && std::mem::take(leaving) {
        ui.memory_mut(|memory| memory.surrender_focus(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs one frame with the console window in it.
    fn frame(ctx: &egui::Context, console: &mut Console, events: Vec<egui::Event>) {
        let mut editor = Editor::default();
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| console.show(ui, &editor));
            console.frame(ctx, &mut editor);
        });
    }

    fn key(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn typed(text: &str) -> egui::Event {
        egui::Event::Text(text.to_owned())
    }

    #[test]
    fn the_command_line_completes_runs_and_recalls() {
        let ctx = egui::Context::default();
        let mut console = Console::default();
        let id = egui::Id::new(LINE_ID);
        frame(&ctx, &mut console, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(id));
        frame(&ctx, &mut console, vec![]);
        frame(&ctx, &mut console, vec![typed("overlay eve")]);
        frame(&ctx, &mut console, vec![key(egui::Key::Tab, true)]);
        assert_eq!(console.line, "overlay events ");
        frame(&ctx, &mut console, vec![typed("on")]);
        assert_eq!(console.line, "overlay events on");
        frame(&ctx, &mut console, vec![key(egui::Key::Enter, true)]);
        assert_eq!(console.requests(), ["overlay events on"]);
        assert_eq!(console.line, "");
        frame(&ctx, &mut console, vec![key(egui::Key::ArrowUp, true)]);
        assert_eq!(console.line, "overlay events on");
        assert!(ctx.memory(|memory| memory.has_focus(id)));
    }

    #[test]
    fn escape_stays_in_the_command_line_until_it_is_let_go() {
        let ctx = egui::Context::default();
        let mut console = Console::default();
        let id = egui::Id::new(LINE_ID);
        let focused = || ctx.memory(|memory| memory.has_focus(id));
        frame(&ctx, &mut console, vec![]);
        ctx.memory_mut(|memory| memory.request_focus(id));
        frame(&ctx, &mut console, vec![]);
        frame(&ctx, &mut console, vec![typed("tabs")]);
        frame(&ctx, &mut console, vec![key(egui::Key::Escape, true)]);
        assert_eq!(console.line, "");
        frame(&ctx, &mut console, vec![key(egui::Key::Escape, false)]);
        assert!(focused());
        frame(&ctx, &mut console, vec![key(egui::Key::Escape, true)]);
        assert!(focused());
        frame(&ctx, &mut console, vec![key(egui::Key::Escape, false)]);
        assert!(!focused());
    }
}
