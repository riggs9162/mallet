//! The Frame History window: a graph of the recent frames, the slow ones by name, and one
//! frame laid out over time.

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use super::frames::{Beside, Frame, Recorder, RECENT};

const GRAPH_HEIGHT: f32 = 80.0;
/// How many times the length of a slow frame the graph is high. Longer frames are cut off.
const GRAPH_TOP: f64 = 2.0;
/// The height of one line of blocks on the timeline.
const LANE: f32 = 18.0;
/// The room between the main thread's lines and those of other threads, for a heading.
const HEADING: f32 = 18.0;
/// The most lines for other threads, which can be many while a map loads.
const LANES: usize = 8;
const SLOW_HEIGHT: f32 = 90.0;
const PARTS_HEIGHT: f32 = 170.0;

const FAST: Color32 = Color32::from_rgb(96, 158, 206);
const SLOW: Color32 = Color32::from_rgb(230, 96, 72);
/// Colours of the timeline's blocks, light enough for dark text.
const BLOCKS: [Color32; 7] = [
    Color32::from_rgb(134, 182, 222),
    Color32::from_rgb(236, 176, 110),
    Color32::from_rgb(142, 200, 150),
    Color32::from_rgb(222, 156, 190),
    Color32::from_rgb(180, 166, 224),
    Color32::from_rgb(214, 204, 120),
    Color32::from_rgb(130, 200, 200),
];

/// The Frame History window's state.
#[derive(Default)]
pub struct Timeline {
    /// The number of the frame picked in the graph or the list; `None` for the latest.
    picked: Option<u64>,
}

impl Timeline {
    pub fn show(&mut self, ui: &mut egui::Ui, recorder: &Recorder) {
        let Some(latest) = recorder.recent.back() else {
            ui.weak("No frame has been timed yet.");
            return;
        };
        if self.picked.is_some_and(|picked| recorder.frame(picked).is_none()) {
            self.picked = None;
        }
        let shown = self.picked.unwrap_or(latest.number);
        self.graph(ui, recorder, shown);
        ui.separator();
        self.slow_list(ui, recorder);
        ui.separator();
        let Some(frame) = recorder.frame(self.picked.unwrap_or(latest.number)) else {
            return;
        };
        ui.horizontal(|ui| {
            let ago = frame.began.elapsed().as_secs_f64();
            ui.strong(format!("Frame {}", frame.number));
            ui.label(format!("{:.1} ms, {ago:.0} s ago", frame.ms()));
            let following = self.picked.is_none();
            if ui.selectable_label(following, "Follow the latest").clicked() {
                self.picked = if following { Some(frame.number) } else { None };
            }
        });
        draw_timeline(ui, frame, &recorder.beside(frame));
        draw_parts(ui, frame);
    }

    /// The bars of the recent frames, the newest on the right. A click picks one.
    fn graph(&mut self, ui: &mut egui::Ui, recorder: &Recorder, shown: u64) {
        let size = Vec2::new(ui.available_width(), GRAPH_HEIGHT);
        let (response, painter) = ui.allocate_painter(size, Sense::click());
        let rect = response.rect;
        painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
        let top = recorder.slow_ms() * GRAPH_TOP;
        for (index, frame) in recorder.recent.iter().enumerate() {
            let bar = bar(rect, index, recorder.recent.len(), frame.ms(), top);
            let color = if frame.slow { SLOW } else { FAST };
            painter.rect_filled(bar, 0.0, color);
            if frame.number == shown {
                let column = Rect::from_x_y_ranges(bar.x_range(), rect.y_range());
                painter.rect_filled(column, 0.0, Color32::from_white_alpha(50));
            }
        }
        let middle = rect.bottom() - rect.height() / GRAPH_TOP as f32;
        let line = Stroke::new(1.0_f32, ui.visuals().weak_text_color());
        painter.hline(rect.x_range(), middle, line);
        painter.text(
            Pos2::new(rect.left() + 4.0, middle - 1.0),
            Align2::LEFT_BOTTOM,
            format!("{} ms", recorder.slow_ms()),
            FontId::proportional(11.0),
            ui.visuals().text_color(),
        );
        let under = response
            .hover_pos()
            .and_then(|at| bar_at(rect, recorder.recent.len(), at.x))
            .and_then(|index| recorder.recent.get(index));
        let Some(frame) = under else {
            return;
        };
        if response.clicked() {
            self.picked = Some(frame.number);
        }
        response.on_hover_text_at_pointer(format!(
            "Frame {}: {:.1} ms\n{}",
            frame.number,
            frame.ms(),
            frame.longest()
        ));
    }

    /// The slow frames, latest first, each with what took longest.
    fn slow_list(&mut self, ui: &mut egui::Ui, recorder: &Recorder) {
        let slow: Vec<&Frame> = recorder.slow().collect();
        ui.label(format!("Slow frames, {} ms and more: {}", recorder.slow_ms(), slow.len()))
            .on_hover_text("The console command \"slow\" sets how long a frame takes to count as slow");
        let height = ui.text_style_height(&egui::TextStyle::Body) + 2.0 * ui.spacing().button_padding.y;
        egui::ScrollArea::vertical()
            .id_salt("debug slow frames")
            .auto_shrink([false, true])
            .max_height(SLOW_HEIGHT)
            .show_rows(ui, height, slow.len(), |ui, range| {
                for frame in &slow[range] {
                    let text = format!("{:.0} ms   {}", frame.ms(), frame.longest());
                    let picked = self.picked == Some(frame.number);
                    let label = egui::Button::new(text).selected(picked).frame(picked).truncate();
                    if ui.add(label).clicked() {
                        self.picked = Some(frame.number);
                    }
                }
            });
    }
}

/// The bar of frame `index` of `count`, `top` milliseconds being as high as the graph.
fn bar(graph: Rect, index: usize, count: usize, ms: f64, top: f64) -> Rect {
    let width = graph.width() / RECENT as f32;
    let left = graph.right() - width * (count - index) as f32;
    let height = graph.height() * (ms / top).clamp(0.0, 1.0) as f32;
    Rect::from_min_max(
        Pos2::new(left, graph.bottom() - height),
        Pos2::new(left + width, graph.bottom()),
    )
}

/// The frame whose bar is at `x`, as [`bar`] places it.
fn bar_at(graph: Rect, count: usize, x: f32) -> Option<usize> {
    let from_right = ((graph.right() - x) / graph.width() * RECENT as f32).floor();
    if from_right < 0.0 {
        return None;
    }
    count.checked_sub(1 + from_right as usize)
}

/// Puts pieces of work, given as start and length in the order they start, on as few lines
/// as let none overlap, and returns the line of each.
fn lanes(work: impl Iterator<Item = (f64, f64)>) -> Vec<usize> {
    let mut ends: Vec<f64> = Vec::new();
    work.map(|(start, length)| {
        let free = ends.iter().position(|end| *end <= start);
        let lane = free.unwrap_or_else(|| {
            ends.push(0.0);
            ends.len() - 1
        });
        ends[lane] = start + length;
        lane
    })
    .collect()
}

/// Where a piece of work lies between `left` and `right`, which stand for 0 and `length`
/// milliseconds. It is cut to them and at least one pixel wide.
fn extent(left: f32, right: f32, length: f64, start: f64, ms: f64) -> [f32; 2] {
    let at = |time: f64| left + (right - left) * (time / length).clamp(0.0, 1.0) as f32;
    let from = at(start).min(right - 1.0);
    [from, at(start + ms).max(from + 1.0)]
}

/// The colour of a scope, which is the same in every frame.
fn block_color(name: &str) -> Color32 {
    let hash = name.bytes().fold(17_usize, |hash, byte| hash.wrapping_mul(31).wrapping_add(byte.into()));
    BLOCKS[hash % BLOCKS.len()]
}

/// One frame laid out over time: the main thread's scopes under those they ran in, and
/// below them what other threads did meanwhile.
fn draw_timeline(ui: &mut egui::Ui, frame: &Frame, beside: &[Beside]) {
    let length = frame
        .parts
        .iter()
        .map(|part| part.start + part.ms)
        .fold(0.1_f64, f64::max);
    let deep = frame.parts.iter().map(|part| part.depth + 1).max().unwrap_or(1) as usize;
    let places = lanes(beside.iter().map(|work| (work.start, work.ms)));
    let wide = places.iter().map(|lane| lane + 1).max().unwrap_or(0).min(LANES);
    let below = if wide == 0 { 0.0 } else { HEADING + LANE * wide as f32 };
    let size = Vec2::new(ui.available_width(), LANE * deep as f32 + below);
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let rect = response.rect;
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    let pointer = response.hover_pos();
    let mut under: Option<String> = None;
    let mut block = |name: &str, thread: Option<&str>, start: f64, ms: f64, top: f32| {
        let [left, right] = extent(rect.left(), rect.right(), length, start, ms);
        let place = Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, top + LANE - 1.0));
        painter.rect_filled(place, 1.0, block_color(name));
        if place.width() > 24.0 {
            painter.with_clip_rect(place.shrink2(Vec2::new(3.0, 0.0))).text(
                Pos2::new(left + 3.0, place.center().y),
                Align2::LEFT_CENTER,
                format!("{name}  {ms:.1}"),
                FontId::proportional(11.0),
                Color32::BLACK,
            );
        }
        if pointer.is_some_and(|at| place.contains(at)) {
            painter.rect_stroke(place, 1.0, Stroke::new(1.0_f32, Color32::WHITE), StrokeKind::Inside);
            let thread = thread.map_or(String::new(), |thread| format!(", on {thread}"));
            under = Some(format!("{name}{thread}\n{ms:.2} ms, from {start:.2} ms"));
        }
    };
    for part in &frame.parts {
        block(part.name, None, part.start, part.ms, rect.top() + LANE * part.depth as f32);
    }
    let heading = rect.top() + LANE * deep as f32;
    for (work, lane) in beside.iter().zip(&places).filter(|(_, lane)| **lane < LANES) {
        let top = heading + HEADING + LANE * *lane as f32;
        block(work.name, Some(&work.thread), work.start, work.ms, top);
    }
    if wide > 0 {
        let hidden = places.iter().filter(|lane| **lane >= LANES).count();
        let more = if hidden > 0 { format!(", {hidden} more not shown") } else { String::new() };
        painter.text(
            Pos2::new(rect.left() + 3.0, heading + HEADING / 2.0),
            Align2::LEFT_CENTER,
            format!("Other threads{more}"),
            FontId::proportional(11.0),
            ui.visuals().text_color(),
        );
    }
    if let Some(text) = under {
        response.on_hover_text_at_pointer(text);
    }
}

/// The parts of one frame as a list, with the share of the frame each took.
fn draw_parts(ui: &mut egui::Ui, frame: &Frame) {
    let tree = frame.tree();
    let whole = frame.ms().max(0.001);
    egui::ScrollArea::vertical()
        .id_salt("debug frame parts")
        .auto_shrink([false, false])
        .max_height(PARTS_HEIGHT)
        .show(ui, |ui| {
            egui::Grid::new("debug frame parts").num_columns(3).striped(true).show(ui, |ui| {
                for index in tree.reading_order() {
                    let node = &tree.nodes[index];
                    ui.horizontal(|ui| {
                        ui.add_space(14.0 * node.depth as f32);
                        ui.label(node.name);
                    });
                    ui.monospace(format!("{:8.2} ms", node.ms));
                    ui.monospace(format!("{:3.0}%", node.ms / whole * 100.0));
                    ui.end_row();
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::super::frames::tests::span;
    use super::*;

    fn graph() -> Rect {
        Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(RECENT as f32 * 2.0, 80.0))
    }

    #[test]
    fn bars_are_found_where_they_are_drawn() {
        for count in [1, 7, RECENT] {
            for index in [0, count / 2, count - 1] {
                let bar = bar(graph(), index, count, 25.0, 100.0);
                assert_eq!(bar.height(), 20.0);
                assert_eq!(bar_at(graph(), count, bar.center().x), Some(index));
            }
        }
        assert_eq!(bar_at(graph(), 1, graph().left() + 1.0), None);
        assert_eq!(bar_at(graph(), 1, graph().right() + 5.0), None);
        assert_eq!(bar(graph(), 0, 1, 900.0, 100.0).height(), 80.0);
    }

    #[test]
    fn a_click_picks_a_frame_until_it_is_gone() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        for number in 1..=10 {
            let length = if number == 4 { 80 } else { 20 };
            let spans = vec![
                span(base, "main", "frame", 0, number * 100, length),
                span(base, "loader", "load", 0, number * 100 + 5, 40),
            ];
            recorder.take(number, 25.0, spans, base);
        }
        let mut timeline = Timeline::default();
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0));
        let mut graph = Rect::NOTHING;
        let mut show = |events: Vec<egui::Event>, timeline: &mut Timeline| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    graph = Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), GRAPH_HEIGHT));
                    timeline.show(ui, &recorder);
                });
            });
            graph
        };
        let graph = show(Vec::new(), &mut timeline);
        let at = bar(graph, 3, 10, 80.0, 100.0).center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        show(vec![egui::Event::PointerMoved(at)], &mut timeline);
        show(vec![button(true)], &mut timeline);
        show(vec![button(false)], &mut timeline);
        assert_eq!(timeline.picked, Some(4));
        timeline.picked = Some(99);
        show(Vec::new(), &mut timeline);
        assert_eq!(timeline.picked, None);
    }

    #[test]
    fn overlapping_work_gets_lines_of_its_own() {
        let work = [(-5.0, 10.0), (0.0, 3.0), (3.0, 4.0), (6.0, 1.0)];
        assert_eq!(lanes(work.into_iter()), [0, 1, 1, 0]);
        assert!(lanes(std::iter::empty()).is_empty());
    }

    #[test]
    fn blocks_stay_inside_the_timeline() {
        assert_eq!(extent(0.0, 100.0, 50.0, 12.5, 25.0), [25.0, 75.0]);
        assert_eq!(extent(0.0, 100.0, 50.0, -10.0, 100.0), [0.0, 100.0]);
        assert_eq!(extent(0.0, 100.0, 50.0, 50.0, 0.0), [99.0, 100.0]);
    }
}
