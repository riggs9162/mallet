//! The debug console: the log, and a line to type commands on.

use eframe::egui;

use super::{log, Area, Item};
use crate::editor::Editor;

/// The console window's state.
#[derive(Default)]
pub struct Console {
    line: String,
    requests: Vec<String>,
}

impl Area for Console {
    fn windows(&self) -> &'static [Item] {
        &[Item {
            name: "console",
            label: "Console",
            about: "The log, and a line to type commands on",
        }]
    }

    fn window(&mut self, _window: &'static str, ui: &mut egui::Ui, _editor: &mut Editor) {
        egui::ScrollArea::vertical().max_height(260.0).stick_to_bottom(true).show(ui, |ui| {
            for entry in log::since(0) {
                ui.monospace(format!("{:9.3} {}: {}", entry.at.as_secs_f64(), entry.source, entry.text));
            }
        });
        let field = ui.add(egui::TextEdit::singleline(&mut self.line).desired_width(f32::INFINITY));
        if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
            let line = std::mem::take(&mut self.line);
            log::info("console", format!("> {line}"));
            self.requests.push(line);
            field.request_focus();
        }
    }

    fn requests(&mut self) -> Vec<String> {
        std::mem::take(&mut self.requests)
    }
}
