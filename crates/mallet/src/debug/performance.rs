//! Where the time goes: how long each part of a frame and each piece of background work
//! took.

use std::collections::HashMap;

use eframe::egui;

use super::{timing, Area, Item};
use crate::editor::Editor;

/// The performance windows' state.
#[derive(Default)]
pub struct Performance {
    /// The latest timing of each scope, by thread and name, in milliseconds.
    latest: HashMap<(String, &'static str), f64>,
}

impl Area for Performance {
    fn windows(&self) -> &'static [Item] {
        &[Item {
            name: "timings",
            label: "Timings",
            about: "How long each part of a frame and each piece of background work took",
        }]
    }

    fn window(&mut self, _window: &'static str, ui: &mut egui::Ui, _editor: &mut Editor) {
        let mut rows: Vec<_> = self.latest.iter().collect();
        rows.sort_by(|a, b| b.1.total_cmp(a.1));
        egui::Grid::new("debug timings").num_columns(3).striped(true).show(ui, |ui| {
            for ((thread, name), milliseconds) in rows {
                ui.label(*name);
                ui.monospace(format!("{milliseconds:8.2} ms"));
                ui.weak(thread);
                ui.end_row();
            }
        });
    }

    fn frame(&mut self, _ctx: &egui::Context, _editor: &mut Editor) {
        for span in timing::take() {
            self.latest
                .insert((span.thread, span.name), span.duration.as_secs_f64() * 1000.0);
        }
    }
}
