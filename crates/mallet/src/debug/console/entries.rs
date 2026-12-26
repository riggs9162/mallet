//! The log as the console shows it: what is kept, what the filters let through, and the
//! rows on show.

use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;
use std::time::Instant;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, FontId};

use super::level_color;
use super::log::{self, Entry, Level};

/// How many entries the console holds, as many as the log keeps.
const HELD: usize = 2000;
/// How far the later lines of an entry are set in, to stand below its first line's text.
const INDENT: usize = 16;

/// An entry with the moment the console saw it; none for what was logged before that.
pub struct Held {
    pub entry: Entry,
    pub seen: Option<Instant>,
}

/// Which entries the console shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// Whether errors, warnings and the rest are hidden, in that order.
    pub hidden: [bool; 3],
    /// The one source to show.
    pub source: Option<String>,
    /// Text the entry or its source has to have, in any case.
    pub text: String,
}

/// The place of a level in [`Filter::hidden`] and [`Entries::counts`].
fn level_index(level: Level) -> usize {
    match level {
        Level::Error => 0,
        Level::Warn => 1,
        _ => 2,
    }
}

/// The part of a source a filter goes by: `wgpu_core` for `wgpu_core::device`.
fn source_group(source: &str) -> &str {
    source.split("::").next().unwrap_or(source)
}

impl Filter {
    /// Whether an entry shows. `needle` is [`Self::text`] in lower case.
    fn lets_through(&self, entry: &Entry, needle: &str) -> bool {
        !self.hidden[level_index(entry.level)]
            && self
                .source
                .as_deref()
                .is_none_or(|source| source == source_group(&entry.source))
            && (needle.is_empty()
                || entry.text.to_lowercase().contains(needle)
                || entry.source.to_lowercase().contains(needle))
    }
}

/// An entry as text, the way the terminal shows it.
pub fn written(entry: &Entry) -> String {
    let seconds = entry.at.as_secs_f64();
    format!("[{seconds:9.3}] {:<5} {}: {}", entry.level, entry.source, entry.text)
}

/// One line of an entry's text, which is one row of the list.
struct Row {
    entry: usize,
    text: Range<usize>,
}

/// The log's entries and the rows the filters leave of them.
#[derive(Default)]
pub struct Entries {
    held: VecDeque<Held>,
    /// The number the next new entry has at least.
    next: u64,
    filter: Filter,
    rows: Vec<Row>,
    counts: [usize; 3],
    sources: BTreeSet<String>,
}

impl Entries {
    /// Takes the entries logged since the last call, seen at `seen`. Returns whether there
    /// were any.
    pub fn take(&mut self, seen: Option<Instant>) -> bool {
        self.add(log::since(self.next), seen)
    }

    fn add(&mut self, new: Vec<Entry>, seen: Option<Instant>) -> bool {
        let Some(last) = new.last() else {
            return false;
        };
        self.next = last.number + 1;
        self.held.extend(new.into_iter().map(|entry| Held { entry, seen }));
        let extra = self.held.len().saturating_sub(HELD);
        self.held.drain(..extra);
        self.arrange();
        true
    }

    /// Works out the rows, counts and sources again.
    fn arrange(&mut self) {
        self.rows.clear();
        self.counts = [0; 3];
        self.sources.clear();
        let needle = self.filter.text.to_lowercase();
        for (index, Held { entry, .. }) in self.held.iter().enumerate() {
            self.counts[level_index(entry.level)] += 1;
            let source = source_group(&entry.source);
            if !self.sources.contains(source) {
                self.sources.insert(source.to_owned());
            }
            if !self.filter.lets_through(entry, &needle) {
                continue;
            }
            let mut start = 0;
            for line in entry.text.split('\n') {
                let text = start..start + line.trim_end_matches('\r').len();
                self.rows.push(Row { entry: index, text });
                start += line.len() + 1;
            }
        }
    }

    pub fn clear(&mut self) {
        self.held.clear();
        self.arrange();
    }

    /// Every entry held, oldest first.
    pub fn all(&self) -> &VecDeque<Held> {
        &self.held
    }

    /// How many errors, warnings and other entries there are, whatever the filters hide.
    pub fn counts(&self) -> [usize; 3] {
        self.counts
    }

    /// The sources a filter can choose.
    pub fn sources(&self) -> &BTreeSet<String> {
        &self.sources
    }

    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    pub fn set_filter(&mut self, filter: Filter) {
        if filter != self.filter {
            self.filter = filter;
            self.arrange();
        }
    }

    /// The entries the filters let through, as text.
    pub fn shown_text(&self) -> String {
        let mut out = String::new();
        for row in self.rows.iter().filter(|row| row.text.start == 0) {
            out.push_str(&written(&self.held[row.entry].entry));
            out.push('\n');
        }
        out
    }

    /// The list, `height` high. Only the rows in sight are laid out.
    pub fn show(&self, ui: &mut egui::Ui, height: f32) {
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::ScrollArea::both()
            .id_salt("debug console entries")
            .auto_shrink([false, false])
            .max_height(height)
            .stick_to_bottom(true)
            .show_rows(ui, row_height, self.rows.len(), |ui, rows| {
                for row in &self.rows[rows] {
                    let entry = &self.held[row.entry].entry;
                    let label = egui::Label::new(self.row_text(ui, row))
                        .extend()
                        .selectable(false)
                        .sense(egui::Sense::click());
                    ui.add(label).context_menu(|ui| {
                        if ui.button("Copy Entry").clicked() {
                            ui.ctx().copy_text(written(entry));
                            ui.close_menu();
                        }
                    });
                }
            });
    }

    /// A row in the colours of its entry: the first of an entry has the time and source.
    fn row_text(&self, ui: &egui::Ui, row: &Row) -> LayoutJob {
        let entry = &self.held[row.entry].entry;
        let font = ui
            .style()
            .text_styles
            .get(&egui::TextStyle::Monospace)
            .cloned()
            .unwrap_or_else(|| FontId::monospace(12.0));
        let weak = ui.visuals().weak_text_color();
        let color = level_color(entry.level);
        let mut job = LayoutJob::default();
        let mut add = |text: &str, color| job.append(text, 0.0, TextFormat::simple(font.clone(), color));
        if row.text.start == 0 {
            let level = format!("{:<5} ", entry.level);
            add(&format!("{:9.3} ", entry.at.as_secs_f64()), weak);
            add(&level, color.unwrap_or(weak));
            add(&format!("{}: ", entry.source), weak);
        } else {
            add(&" ".repeat(INDENT), weak);
        }
        add(&entry.text[row.text.clone()], color.unwrap_or(ui.visuals().text_color()));
        job
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn entry(number: u64, level: Level, source: &str, text: &str) -> Entry {
        Entry {
            number,
            at: Duration::from_millis(number),
            level,
            source: source.to_owned(),
            text: text.to_owned(),
        }
    }

    fn sample() -> Entries {
        let mut entries = Entries::default();
        entries.add(
            vec![
                entry(0, Level::Info, "map", "Opened a.vmf"),
                entry(1, Level::Warn, "wgpu_core::device", "Slow\nvery slow"),
                entry(2, Level::Error, "wgpu_hal", "Lost the Device"),
            ],
            None,
        );
        entries
    }

    fn shown(entries: &Entries) -> Vec<u64> {
        let mut numbers: Vec<u64> = entries
            .rows
            .iter()
            .map(|row| entries.held[row.entry].entry.number)
            .collect();
        numbers.dedup();
        numbers
    }

    #[test]
    fn filters_go_by_level_source_and_text() {
        let mut entries = sample();
        assert_eq!(shown(&entries), [0, 1, 2]);
        assert_eq!(entries.counts(), [1, 1, 1]);
        let mut show = |filter: Filter| {
            entries.set_filter(filter);
            shown(&entries)
        };
        let hidden = [false, false, true];
        assert_eq!(show(Filter { hidden, ..Filter::default() }), [1, 2]);
        let source = Some("wgpu_core".to_owned());
        assert_eq!(show(Filter { source, ..Filter::default() }), [1]);
        let text = "DEVICE".to_owned();
        assert_eq!(show(Filter { text, ..Filter::default() }), [1, 2]);
        assert_eq!(entries.counts(), [1, 1, 1]);
        assert_eq!(entries.sources().len(), 3);
    }

    #[test]
    fn each_line_of_an_entry_is_a_row_and_copies_once() {
        let entries = sample();
        assert_eq!(entries.rows.len(), 4);
        let row = &entries.rows[2];
        assert_eq!(&entries.held[row.entry].entry.text[row.text.clone()], "very slow");
        assert_eq!(entries.shown_text().matches("Slow").count(), 1);
        assert!(entries.shown_text().contains("very slow"));
    }

    #[test]
    fn old_entries_make_room_and_clearing_keeps_the_place() {
        let mut entries = Entries::default();
        let many = (0..2500).map(|number| entry(number, Level::Info, "test", "x")).collect();
        assert!(entries.add(many, None));
        assert_eq!(entries.held.len(), HELD);
        assert_eq!(entries.held[0].entry.number, 500);
        entries.clear();
        assert!(entries.rows.is_empty());
        assert_eq!(entries.next, 2500);
        assert!(!entries.add(Vec::new(), None));
    }
}
