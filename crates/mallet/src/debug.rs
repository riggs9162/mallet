//! Mallet's debug mode: extra overlays in the views, windows with measurements, a console
//! and a log in the terminal. It is part of every build and does nothing until it is on.
//!
//! It turns on by itself when Mallet is started from a terminal, with `--debug` or
//! `MALLET_DEBUG=1`, or from Help > Debug Mode while Mallet runs; see [`launch`].
//!
//! Each kind of tool is an [`Area`] in a file of its own, which lists the overlays, windows
//! and commands it adds. [`Debug`] shows them in the Debug menu and runs them.

mod console;
mod geometry;
pub mod launch;
pub mod log;
mod performance;
mod rendering;
#[cfg(windows)]
mod terminal;
pub mod timing;
mod view;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;

use crate::editor::Editor;
pub use view::{Kind, View};

/// Whether debug mode is on.
static ON: AtomicBool = AtomicBool::new(false);

/// Whether debug mode is on. Cheap enough to ask anywhere, on any thread.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Turns debug mode on or off.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

/// Something that can be switched on by name: an overlay in the views, or a window.
pub struct Item {
    /// The name commands and `--overlays` use: short, lower case, no spaces.
    pub name: &'static str,
    /// What the Debug menu calls it.
    pub label: &'static str,
    /// What the menu says about it when hovered, and `help` in the console.
    pub about: &'static str,
}

/// A console command.
pub struct Command {
    pub name: &'static str,
    /// The arguments as `help` shows them, such as `<id>`; empty for none.
    pub arguments: &'static str,
    pub about: &'static str,
}

/// One kind of debug tool. Everything but its names is optional. Nothing here is called
/// while debug mode is off.
pub trait Area {
    /// The overlays it can draw over the 3D and 2D views.
    fn overlays(&self) -> &'static [Item] {
        &[]
    }

    /// Draws one of its overlays, when it is switched on, over a view that was just drawn.
    fn draw(&mut self, _overlay: &'static str, _view: &View<'_>, _editor: &Editor) {}

    /// The windows it can open.
    fn windows(&self) -> &'static [Item] {
        &[]
    }

    /// Fills one of its windows, when it is open.
    fn window(&mut self, _window: &'static str, _ui: &mut egui::Ui, _editor: &mut Editor) {}

    /// Runs once at the end of every frame, whether or not anything of it shows.
    fn frame(&mut self, _ctx: &egui::Context, _editor: &mut Editor) {}

    /// The commands it adds to the console.
    fn commands(&self) -> &'static [Command] {
        &[]
    }

    /// Runs one of its commands. The answer goes to the log, and so does an error.
    fn run(&mut self, _command: &'static str, _arguments: &[&str], _editor: &mut Editor) -> Result<String, String> {
        Ok(String::new())
    }

    /// Command lines it wants run, such as those typed into the console; asked for after
    /// [`Self::frame`].
    fn requests(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// Debug mode's commands that belong to no area.
const COMMANDS: &[Command] = &[
    Command {
        name: "help",
        arguments: "",
        about: "List the commands, overlays and windows",
    },
    Command {
        name: "overlay",
        arguments: "<name> [on|off]",
        about: "Show or hide an overlay in the views",
    },
    Command {
        name: "window",
        arguments: "<name> [on|off]",
        about: "Open or close a debug window",
    },
    Command {
        name: "overlays",
        arguments: "off",
        about: "Hide every overlay",
    },
];

/// The state of debug mode: its areas, and which overlays and windows show.
pub struct Debug {
    areas: Vec<Box<dyn Area>>,
    overlays: BTreeSet<&'static str>,
    windows: BTreeSet<&'static str>,
    /// The status line last written to the log.
    message: String,
}

impl Debug {
    /// Every area with the overlays and windows in `launch` switched on.
    pub fn new(launch: &launch::Launch) -> Self {
        let mut debug = Self {
            areas: vec![
                Box::<performance::Performance>::default(),
                Box::<rendering::Rendering>::default(),
                Box::<geometry::Geometry>::default(),
                Box::<console::Console>::default(),
            ],
            overlays: BTreeSet::new(),
            windows: BTreeSet::new(),
            message: String::new(),
        };
        let wanted = [(&launch.overlays, false), (&launch.windows, true)];
        for (names, windows) in wanted {
            for name in names {
                if let Err(error) = debug.switch(windows, name, Some(true)) {
                    log::warn("debug", error);
                }
            }
        }
        debug
    }

    fn items(&self, windows: bool) -> impl Iterator<Item = &'static Item> + '_ {
        self.areas
            .iter()
            .flat_map(move |area| if windows { area.windows() } else { area.overlays() })
    }

    /// Switches the overlay or window called `name` on or off, or over when `on` is `None`.
    fn switch(&mut self, windows: bool, name: &str, on: Option<bool>) -> Result<String, String> {
        let kind = if windows { "window" } else { "overlay" };
        let Some(item) = self.items(windows).find(|item| item.name == name) else {
            let known: Vec<&str> = self.items(windows).map(|item| item.name).collect();
            return Err(format!("There is no {kind} \"{name}\". There are: {}", known.join(", ")));
        };
        let shown = if windows { &mut self.windows } else { &mut self.overlays };
        let on = on.unwrap_or(!shown.contains(item.name));
        if on {
            shown.insert(item.name);
        } else {
            shown.remove(item.name);
        }
        Ok(format!("{} {}", item.label, if on { "on" } else { "off" }))
    }

    /// The Debug menu, which the menu bar has while debug mode is on.
    pub fn menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Debug", |ui| {
            for windows in [false, true] {
                ui.label(egui::RichText::new(if windows { "Windows" } else { "Overlays" }).weak());
                let items: Vec<&'static Item> = self.items(windows).collect();
                let shown = if windows { &mut self.windows } else { &mut self.overlays };
                for item in items {
                    let mut on = shown.contains(item.name);
                    if ui.checkbox(&mut on, item.label).on_hover_text(item.about).changed() {
                        if on {
                            shown.insert(item.name);
                        } else {
                            shown.remove(item.name);
                        }
                    }
                }
                ui.separator();
            }
            if ui.button("Hide All Overlays").clicked() {
                self.overlays.clear();
                ui.close_menu();
            }
        });
    }

    /// Draws the overlays that are on over a view.
    pub fn draw(&mut self, view: &View<'_>, editor: &Editor) {
        if !on() || self.overlays.is_empty() {
            return;
        }
        let _time = timing::scope("debug overlays");
        for area in &mut self.areas {
            for item in area.overlays() {
                if self.overlays.contains(item.name) {
                    area.draw(item.name, view, editor);
                }
            }
        }
    }

    /// Shows the open windows, runs what the areas do every frame and the commands they
    /// asked for, and notes a new status line in the log.
    pub fn frame(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if !on() {
            return;
        }
        if editor.message != self.message {
            self.message.clone_from(&editor.message);
            if !self.message.is_empty() {
                log::info("status", &self.message);
            }
        }
        let mut requests = Vec::new();
        for area in &mut self.areas {
            for item in area.windows() {
                let mut open = self.windows.contains(item.name);
                if !open {
                    continue;
                }
                egui::Window::new(format!("Debug: {}", item.label))
                    .id(egui::Id::new(("debug window", item.name)))
                    .open(&mut open)
                    .default_width(420.0)
                    .show(ctx, |ui| area.window(item.name, ui, editor));
                if !open {
                    self.windows.remove(item.name);
                }
            }
            area.frame(ctx, editor);
            requests.append(&mut area.requests());
        }
        for line in requests {
            match self.execute(&line, editor) {
                Ok(answer) if answer.is_empty() => {}
                Ok(answer) => log::info("console", answer),
                Err(error) => log::error("console", error),
            }
            ctx.request_repaint();
        }
    }

    /// Runs one command line.
    pub fn execute(&mut self, line: &str, editor: &mut Editor) -> Result<String, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some((&name, arguments)) = words.split_first() else {
            return Ok(String::new());
        };
        match (name, arguments) {
            ("help", _) => return Ok(self.help()),
            ("overlays", ["off"]) => {
                self.overlays.clear();
                return Ok("Every overlay is off".to_owned());
            }
            ("overlay" | "window", [item]) => return self.switch(name == "window", item, None),
            ("overlay" | "window", [item, state @ ("on" | "off")]) => {
                return self.switch(name == "window", item, Some(*state == "on"));
            }
            _ => {}
        }
        if let Some(command) = COMMANDS.iter().find(|command| command.name == name) {
            return Err(format!("Use: {} {}", command.name, command.arguments));
        }
        for area in &mut self.areas {
            if let Some(command) = area.commands().iter().find(|command| command.name == name) {
                return area.run(command.name, arguments, editor);
            }
        }
        Err(format!("There is no command \"{name}\". Type help for the list."))
    }

    fn help(&self) -> String {
        let mut out = String::from("Commands:");
        let areas = self.areas.iter().flat_map(|area| area.commands());
        for command in COMMANDS.iter().chain(areas) {
            let usage = format!("{} {}", command.name, command.arguments);
            out.push_str(&format!("\n  {usage:<28} {}", command.about));
        }
        for windows in [false, true] {
            out.push_str(if windows { "\nWindows:" } else { "\nOverlays:" });
            for item in self.items(windows) {
                out.push_str(&format!("\n  {:<28} {}", item.name, item.about));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_can_be_typed() {
        let debug = Debug::new(&launch::Launch::default());
        for windows in [false, true] {
            let mut seen = BTreeSet::new();
            for item in debug.items(windows) {
                assert!(seen.insert(item.name), "{} is there twice", item.name);
                assert!(!item.name.contains([' ', ',']), "{} cannot be typed", item.name);
            }
        }
        let mut seen = BTreeSet::new();
        let areas = debug.areas.iter().flat_map(|area| area.commands());
        for command in COMMANDS.iter().chain(areas) {
            assert!(seen.insert(command.name), "{} is there twice", command.name);
        }
    }

    #[test]
    fn overlays_switch_by_name() {
        let mut debug = Debug::new(&launch::Launch::default());
        let mut editor = Editor::default();
        assert!(debug.execute("overlay chunks on", &mut editor).is_ok());
        assert!(debug.overlays.contains("chunks"));
        assert!(debug.execute("overlay chunks", &mut editor).is_ok());
        assert!(debug.overlays.is_empty());
        assert!(debug.execute("overlay nonsense", &mut editor).is_err());
        assert!(debug.execute("nonsense", &mut editor).is_err());
    }
}
