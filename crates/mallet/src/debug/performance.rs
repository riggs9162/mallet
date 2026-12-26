//! Where the time and the memory go: what each frame was made of, the slow ones among
//! them, how much memory Mallet uses, and a report of it all for bug reports.

mod frames;
mod memory;
mod system;
mod timeline;

use std::time::Instant;

use eframe::egui;

use super::{log, timing, Area, Command, Item};
use crate::editor::Editor;
use frames::{Recorder, Row, Times, RECENT};
use memory::{bytes_text, Memory};
use system::{Fact, Screen};
use timeline::Timeline;

/// What the log calls this part of debug mode.
const SOURCE: &str = "performance";
/// The milliseconds `slow` takes.
const SLOW_RANGE: std::ops::RangeInclusive<f64> = 1.0..=60_000.0;

/// The performance windows' state. Nothing is measured or read until debug mode is on.
#[derive(Default)]
pub struct Performance {
    recorder: Recorder,
    timeline: Timeline,
    memory: Memory,
    screen: Screen,
    /// The system's name, once something asked for it.
    os: Option<String>,
}

impl Area for Performance {
    fn windows(&self) -> &'static [Item] {
        &[
            Item {
                name: "timings",
                label: "Timings",
                about: "How long each part of a frame and each piece of background work took",
            },
            Item {
                name: "frames",
                label: "Frame History",
                about: "A graph of recent frames, the slow ones, and what a picked one did when",
            },
            Item {
                name: "memory",
                label: "Memory",
                about: "The memory Mallet uses, what the computer has left, and what Mallet holds",
            },
            Item {
                name: "system",
                label: "System",
                about: "What Mallet runs on, and a report to paste into a bug report",
            },
        ]
    }

    fn window(&mut self, window: &'static str, ui: &mut egui::Ui, editor: &mut Editor) {
        let _time = timing::scope("performance windows");
        match window {
            "timings" => timings_window(ui, &self.recorder),
            "frames" => self.timeline.show(ui, &self.recorder),
            "memory" => {
                self.memory.refresh(editor);
                memory_window(ui, &self.memory);
            }
            _ => self.system_window(ui, editor),
        }
    }

    fn frame(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        self.screen = Screen::read(ctx);
        let previous = f64::from(editor.timings.previous_frame_cpu_ms);
        let line = self
            .recorder
            .take(editor.frames_drawn, previous, timing::take(), Instant::now());
        if let Some(line) = line {
            log::warn(SOURCE, line);
        }
    }

    fn commands(&self) -> &'static [Command] {
        &[
            Command {
                name: "report",
                arguments: "[copy]",
                about: "Print the report for bug reports, or copy it as well",
            },
            Command {
                name: "slow",
                arguments: "[milliseconds]",
                about: "Set how long a frame takes to count as slow",
            },
        ]
    }

    fn run(&mut self, command: &'static str, arguments: &[&str], editor: &mut Editor) -> Result<String, String> {
        match (command, arguments) {
            ("report", []) => Ok(self.report(editor)),
            ("report", ["copy"]) => {
                let report = self.report(editor);
                editor.system_clipboard = Some(report.clone());
                Ok(report)
            }
            ("slow", []) => Ok(format!("Frames of {} ms and more count as slow", self.recorder.slow_ms())),
            ("slow", [milliseconds]) => {
                let ms = read_slow(milliseconds)?;
                self.recorder.set_slow_ms(ms);
                Ok(format!("Frames of {ms} ms and more now count as slow"))
            }
            ("report", _) => Err("Use: report [copy]".to_owned()),
            _ => Err("Use: slow [milliseconds]".to_owned()),
        }
    }
}

impl Performance {
    fn facts(&mut self, editor: &Editor) -> Vec<Fact> {
        let os = self.os.get_or_insert_with(system::os_name);
        system::facts(editor, &self.screen, os)
    }

    fn report(&mut self, editor: &Editor) -> String {
        self.memory.refresh(editor);
        let facts = self.facts(editor);
        system::report(&facts, &self.memory, &self.recorder)
    }

    fn system_window(&mut self, ui: &mut egui::Ui, editor: &mut Editor) {
        let facts = self.facts(editor);
        facts_grid(ui, "debug system", &facts);
        ui.separator();
        let copy = ui
            .button("Copy report")
            .on_hover_text("Copies the report below. It names no maps, folders or people.");
        if copy.clicked() {
            editor.system_clipboard = Some(self.report(editor));
            editor.message = "Copied the report for a bug report".to_owned();
            ui.ctx().request_repaint();
        }
        ui.collapsing("The report", |ui| {
            let report = self.report(editor);
            egui::ScrollArea::both()
                .max_height(260.0)
                .show(ui, |ui| ui.add(egui::Label::new(egui::RichText::new(report).monospace()).extend()));
        });
    }
}

/// Reads the argument of `slow`.
fn read_slow(text: &str) -> Result<f64, String> {
    let number = text.trim_end_matches("ms").parse::<f64>().ok();
    number.filter(|ms| SLOW_RANGE.contains(ms)).ok_or_else(|| {
        format!(
            "\"{text}\" is not a number of milliseconds from {} to {}",
            SLOW_RANGE.start(),
            SLOW_RANGE.end()
        )
    })
}

fn facts_grid(ui: &mut egui::Ui, id: &str, facts: &[Fact]) {
    egui::Grid::new(id).num_columns(2).striped(true).show(ui, |ui| {
        for (what, value) in facts {
            ui.label(*what);
            ui.label(value);
            ui.end_row();
        }
    });
}

/// The Timings window: the main thread's scopes inside each other, then the work of the
/// other threads.
fn timings_window(ui: &mut egui::Ui, recorder: &Recorder) {
    let whole = recorder.whole();
    egui::ScrollArea::vertical().max_height(460.0).show(ui, |ui| {
        ui.strong("Main thread");
        let rows = recorder.main_rows();
        egui::Grid::new("debug timings").num_columns(5).striped(true).show(ui, |ui| {
            times_heading(ui, "Part of a frame", "Frames", &format!("How many of the last {RECENT} frames did it"));
            ui.strong("whole frame");
            times_cells(ui, &whole);
            ui.end_row();
            for row in &rows {
                times_row(ui, row);
            }
        });
        let rows = recorder.background_rows();
        if rows.is_empty() {
            return;
        }
        ui.add_space(8.0);
        ui.strong("Other threads");
        egui::Grid::new("debug background").num_columns(6).striped(true).show(ui, |ui| {
            times_heading(ui, "Work", "Times", "How often it ran lately");
            for row in &rows {
                times_row(ui, row);
            }
        });
    });
}

fn times_heading(ui: &mut egui::Ui, first: &str, last: &str, about_last: &str) {
    ui.weak(first);
    ui.weak("Latest ms").on_hover_text("The last time it ran");
    ui.weak("Average ms").on_hover_text("The average of the times it ran");
    ui.weak("Worst ms");
    ui.weak(last).on_hover_text(about_last);
    ui.end_row();
}

fn times_row(ui: &mut egui::Ui, row: &Row) {
    ui.horizontal(|ui| {
        ui.add_space(14.0 * row.depth as f32);
        if row.name == frames::REST || row.name == frames::OUTSIDE {
            ui.weak(row.name);
        } else {
            ui.label(row.name);
        }
    });
    times_cells(ui, &row.times);
    if !row.thread.is_empty() {
        ui.weak(&row.thread);
    }
    ui.end_row();
}

fn times_cells(ui: &mut egui::Ui, times: &Times) {
    match times.latest {
        Some(ms) => ui.monospace(format!("{ms:9.2}")),
        None => ui.monospace("        -"),
    };
    ui.monospace(format!("{:9.2}", times.average()));
    ui.monospace(format!("{:9.2}", times.worst));
    ui.monospace(format!("{:6}", times.count));
}

/// The Memory window.
fn memory_window(ui: &mut egui::Ui, memory: &Memory) {
    facts_grid(ui, "debug memory", &system::memory_facts(memory));
    ui.add_space(8.0);
    ui.strong("What Mallet holds");
    egui::Grid::new("debug held").num_columns(3).striped(true).show(ui, |ui| {
        for held in &memory.held {
            ui.label(held.what);
            ui.monospace(format!("{:>9}", held.count));
            match held.bytes {
                Some(bytes) => ui.label(format!("about {}", bytes_text(bytes as u64))),
                None => ui.label(""),
            };
            ui.end_row();
        }
    });
    ui.weak("The map in front only. Read at most once a second, whenever Mallet draws.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_takes_milliseconds() {
        let mut area = Performance::default();
        let mut editor = Editor::default();
        assert!(area.run("slow", &["33.5"], &mut editor).is_ok());
        assert_eq!(area.recorder.slow_ms(), 33.5);
        assert!(area.run("slow", &["20ms"], &mut editor).is_ok());
        for wrong in ["0", "-5", "nan", "inf", "fast"] {
            assert!(area.run("slow", &[wrong], &mut editor).is_err(), "{wrong}");
        }
        assert_eq!(area.recorder.slow_ms(), 20.0);
        assert!(area.run("slow", &["1", "2"], &mut editor).is_err());
    }

    #[test]
    fn the_report_is_only_copied_when_asked() {
        let mut area = Performance::default();
        let mut editor = Editor::default();
        let printed = area.run("report", &[], &mut editor).unwrap();
        assert!(printed.starts_with("Mallet: "));
        assert_eq!(editor.system_clipboard, None);
        area.run("report", &["copy"], &mut editor).unwrap();
        assert!(editor.system_clipboard.is_some());
    }

    #[test]
    fn windows_draw_and_never_ask_for_another_frame() {
        let mut area = Performance::default();
        let mut editor = Editor::default();
        let ctx = egui::Context::default();
        for _ in 0..4 {
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                editor.frames_drawn += 1;
                area.frame(ctx, &mut editor);
            });
            drop(output);
        }
        for item in area.windows() {
            for _ in 0..4 {
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| area.window(item.name, ui, &mut editor));
                });
            }
            assert!(!ctx.has_requested_repaint(), "{}", item.name);
        }
    }
}
