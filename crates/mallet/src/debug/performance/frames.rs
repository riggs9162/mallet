//! The frames drawn lately, taken apart into the timed work inside them, and the slow ones
//! among them, which are kept longer.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::debug::timing::Span;

/// How many frames are kept.
pub const RECENT: usize = 240;
/// How many slow frames are kept once they are no longer among the recent ones.
const SLOW_KEPT: usize = 40;
/// How many pieces of work on other threads are kept.
const BACKGROUND_KEPT: usize = 4000;
/// How many timed parts one frame keeps, which is far more than a frame has.
const PARTS_KEPT: usize = 2000;
/// How long a frame may take before it counts as slow, unless `slow` says otherwise.
const SLOW_MS: f64 = 50.0;
/// The shortest time between two lines about slow frames in the log.
const LOG_EVERY: Duration = Duration::from_secs(2);
/// How many parts of a slow frame the log names.
const LOG_PARTS: usize = 3;

/// The scope around everything a frame does itself.
const FRAME: &str = "frame";
/// What stands for the part of a scope that no scope inside it covers.
pub const REST: &str = "everything else";
/// What stands for the part of a frame after its own work: turning the interface into
/// triangles, handing them to the graphics card, and waiting for other threads to let go
/// of the map.
pub const OUTSIDE: &str = "painting and waiting";

/// One timed piece of a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub name: &'static str,
    pub depth: u32,
    /// Milliseconds after the frame began.
    pub start: f64,
    pub ms: f64,
}

/// A piece of work on another thread that ran during a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Beside {
    pub name: &'static str,
    pub thread: String,
    /// Milliseconds after the frame began, below 0 for work begun before it.
    pub start: f64,
    pub ms: f64,
}

/// One frame that was drawn.
#[derive(Clone, Debug)]
pub struct Frame {
    /// Which frame it was, counted from Mallet's start.
    pub number: u64,
    pub began: Instant,
    /// The work on the main thread in the order it began, whatever holds it first.
    pub parts: Vec<Part>,
    /// Milliseconds the processor spent on the whole frame, painting included, which is
    /// only known once the next one begins.
    pub whole: Option<f64>,
    pub slow: bool,
    /// The work on other threads meanwhile, filled in when the frame outlives the list of
    /// recent ones.
    beside: Vec<Beside>,
}

impl Frame {
    /// Milliseconds its timed work took, debug windows drawn after it included.
    fn own_ms(&self) -> f64 {
        let outermost = self.parts.iter().filter(|part| part.depth == 0);
        outermost.map(|part| part.ms).sum()
    }

    /// Milliseconds the frame took, as far as is known by now.
    pub fn ms(&self) -> f64 {
        self.whole.unwrap_or(0.0).max(self.own_ms())
    }

    /// Where its time went.
    pub fn tree(&self) -> Tree {
        let mut tree = Tree::default();
        let mut open: Vec<(u32, usize)> = Vec::new();
        for part in &self.parts {
            while open.last().is_some_and(|(depth, _)| *depth >= part.depth) {
                open.pop();
            }
            let node = tree.child(open.last().map(|(_, node)| *node), part.name);
            tree.nodes[node].ms += part.ms;
            open.push((part.depth, node));
        }
        tree.add_rests();
        if let Some(whole) = self.whole {
            let known: f64 = tree.nodes.iter().filter(|node| node.parent.is_none()).map(|node| node.ms).sum();
            let outside = tree.child(None, OUTSIDE);
            tree.nodes[outside].ms = (whole - known).max(0.0);
        }
        tree
    }

    /// The parts that took longest themselves, without the scopes inside them, as the log
    /// names them.
    pub fn longest(&self) -> String {
        let tree = self.tree();
        let mut leaves: Vec<(String, f64)> = (0..tree.nodes.len())
            .filter(|node| !tree.nodes.iter().any(|other| other.parent == Some(*node)))
            .map(|node| (tree.describe(node), tree.nodes[node].ms))
            .filter(|(_, ms)| *ms >= 0.1)
            .collect();
        leaves.sort_by(|a, b| b.1.total_cmp(&a.1));
        leaves.truncate(LOG_PARTS);
        let named: Vec<String> = leaves.iter().map(|(name, ms)| format!("{name} {ms:.1} ms")).collect();
        named.join(", ")
    }
}

/// One scope of a [`Tree`]: everything of that name inside the same parent.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: &'static str,
    parent: Option<usize>,
    pub depth: usize,
    pub ms: f64,
}

/// Where the time of a frame went, each scope with those inside it. A parent always comes
/// before its children.
#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub nodes: Vec<Node>,
}

impl Tree {
    /// The node called `name` inside `parent`, made when there is none.
    fn child(&mut self, parent: Option<usize>, name: &'static str) -> usize {
        let found = self
            .nodes
            .iter()
            .position(|node| node.parent == parent && node.name == name);
        found.unwrap_or_else(|| {
            let depth = parent.map_or(0, |parent| self.nodes[parent].depth + 1);
            self.nodes.push(Node {
                name,
                parent,
                depth,
                ms: 0.0,
            });
            self.nodes.len() - 1
        })
    }

    /// Gives every scope with others inside it a child for what those leave over.
    fn add_rests(&mut self) {
        for parent in 0..self.nodes.len() {
            let mut children = self.nodes.iter().filter(|node| node.parent == Some(parent)).peekable();
            if children.peek().is_none() {
                continue;
            }
            let inside: f64 = children.map(|node| node.ms).sum();
            let rest = self.child(Some(parent), REST);
            self.nodes[rest].ms = (self.nodes[parent].ms - inside).max(0.0);
        }
    }

    /// The name of a node, with its parent's where its own says too little.
    fn describe(&self, node: usize) -> String {
        let Node { name, parent, .. } = self.nodes[node];
        match parent {
            Some(parent) if name == REST => format!("{name} in {}", self.nodes[parent].name),
            _ => name.to_owned(),
        }
    }

    /// The nodes in reading order: each followed by those inside it, what is left over
    /// last.
    pub fn reading_order(&self) -> Vec<usize> {
        let mut order = Vec::with_capacity(self.nodes.len());
        self.list_children(None, &mut order);
        order
    }

    fn list_children(&self, parent: Option<usize>, order: &mut Vec<usize>) {
        for last in [false, true] {
            for (index, node) in self.nodes.iter().enumerate() {
                if node.parent == parent && matches!(node.name, REST | OUTSIDE) == last {
                    order.push(index);
                    self.list_children(Some(index), order);
                }
            }
        }
    }
}

/// How long something took over a number of times.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Times {
    /// In the latest frame, or the last time it ran for background work. `None` when the
    /// latest frame did not do it.
    pub latest: Option<f64>,
    sum: f64,
    pub worst: f64,
    /// How often it ran, or in how many frames.
    pub count: usize,
}

impl Times {
    fn add(&mut self, ms: f64) {
        self.latest = Some(ms);
        self.sum += ms;
        self.worst = self.worst.max(ms);
        self.count += 1;
    }

    /// The average of the times it ran.
    pub fn average(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.sum / self.count as f64
        }
    }
}

/// One line of the timings.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: &'static str,
    /// The thread of background work; empty for the main one.
    pub thread: String,
    pub depth: usize,
    pub times: Times,
}

/// A piece of work on another thread.
#[derive(Clone, Debug)]
struct Job {
    name: &'static str,
    thread: String,
    depth: u32,
    began: Instant,
    duration: Duration,
}

/// Collects the timings of every frame.
pub struct Recorder {
    /// The latest frames, oldest first.
    pub recent: VecDeque<Frame>,
    /// Slow frames from before those, oldest first.
    kept: VecDeque<Frame>,
    background: VecDeque<Job>,
    slow_ms: f64,
    /// When the log last had a line about a slow frame, and how many it did not mention
    /// since.
    logged: Option<Instant>,
    unlogged: usize,
}

impl Default for Recorder {
    fn default() -> Self {
        Self {
            recent: VecDeque::new(),
            kept: VecDeque::new(),
            background: VecDeque::new(),
            slow_ms: SLOW_MS,
            logged: None,
            unlogged: 0,
        }
    }
}

impl Recorder {
    /// Milliseconds from which a frame counts as slow.
    pub fn slow_ms(&self) -> f64 {
        self.slow_ms
    }

    /// Sets what counts as slow, for the recent frames as well.
    pub fn set_slow_ms(&mut self, ms: f64) {
        self.slow_ms = ms;
        for frame in &mut self.recent {
            frame.slow = frame.ms() >= ms;
        }
    }

    /// Takes in what was timed up to the end of frame `number`, with the milliseconds the
    /// frame before it took as a whole. Returns a line for the log when one of the two was
    /// slow and the log has not just had such a line.
    ///
    /// Work timed after a frame's end is only handed over with the next one, so it goes
    /// where its start says. While debug mode is being switched on there is no whole frame
    /// yet, and its parts are dropped.
    pub fn take(&mut self, number: u64, previous_whole: f64, spans: Vec<Span>, now: Instant) -> Option<String> {
        let mut lines = Vec::new();
        let follows = number.checked_sub(1);
        if let Some(previous) = self.recent.back_mut().filter(|frame| Some(frame.number) == follows) {
            previous.whole = Some(previous_whole);
            if !previous.slow && previous.ms() >= self.slow_ms {
                previous.slow = true;
                lines.push(slow_line(previous));
            }
        }
        let (mut main, others): (Vec<Span>, Vec<Span>) = spans.into_iter().partition(|span| span.thread == "main");
        for span in others {
            push_capped(
                &mut self.background,
                BACKGROUND_KEPT,
                Job {
                    name: span.name,
                    thread: span.thread,
                    depth: span.depth,
                    began: span.start,
                    duration: span.duration,
                },
            );
        }
        main.sort_by_key(|span| (span.start, span.depth));
        if let Some(began) = main.iter().find(|span| is_frame(span)).map(|span| span.start) {
            let inside = main.partition_point(|span| span.start < began);
            if let Some(previous) = self.recent.back_mut() {
                let began = previous.began;
                let late = main[..inside].iter().filter(|span| span.start >= began);
                add_parts(previous, late);
            }
            let mut frame = Frame {
                number,
                began,
                parts: Vec::new(),
                whole: None,
                slow: false,
                beside: Vec::new(),
            };
            add_parts(&mut frame, main[inside..].iter());
            if frame.ms() >= self.slow_ms {
                frame.slow = true;
                lines.push(slow_line(&frame));
            }
            self.push(frame);
        }
        let mut shown = None;
        for line in lines {
            shown = shown.or(self.limit(line, now));
        }
        shown
    }

    /// Adds a frame and lets go of the oldest, unless it was slow.
    fn push(&mut self, frame: Frame) {
        if self.recent.len() == RECENT {
            if let Some(mut oldest) = self.recent.pop_front().filter(|oldest| oldest.slow) {
                oldest.beside = self.beside(&oldest);
                push_capped(&mut self.kept, SLOW_KEPT, oldest);
            }
        }
        self.recent.push_back(frame);
    }

    /// Lets a line through when the last one was long enough ago, saying how many slow
    /// frames had none.
    fn limit(&mut self, line: String, now: Instant) -> Option<String> {
        if self.logged.is_some_and(|logged| now.saturating_duration_since(logged) < LOG_EVERY) {
            self.unlogged += 1;
            return None;
        }
        self.logged = Some(now);
        match std::mem::take(&mut self.unlogged) {
            0 => Some(line),
            more => Some(format!("{line} ({more} more slow since the last line)")),
        }
    }

    /// The frame called `number`, while it is kept.
    pub fn frame(&self, number: u64) -> Option<&Frame> {
        self.kept.iter().chain(&self.recent).find(|frame| frame.number == number)
    }

    /// Every slow frame that is kept, latest first.
    pub fn slow(&self) -> impl Iterator<Item = &Frame> {
        self.recent.iter().rev().chain(self.kept.iter().rev()).filter(|frame| frame.slow)
    }

    /// What other threads did while `frame` was drawn, in the order it began.
    pub fn beside(&self, frame: &Frame) -> Vec<Beside> {
        if !frame.beside.is_empty() {
            return frame.beside.clone();
        }
        let length = Duration::from_secs_f64(frame.ms().max(0.0) / 1000.0);
        let end = frame.began + length;
        let mut beside: Vec<Beside> = self
            .background
            .iter()
            .filter(|job| job.depth == 0 && job.began < end && job.began + job.duration > frame.began)
            .map(|job| Beside {
                name: job.name,
                thread: job.thread.clone(),
                start: signed_ms(frame.began, job.began),
                ms: ms(job.duration),
            })
            .collect();
        beside.sort_by(|a, b| a.start.total_cmp(&b.start));
        beside
    }

    /// The recent frames whose whole time is known, oldest first: all but the one just
    /// drawn, as a rule.
    fn finished(&self) -> impl Iterator<Item = &Frame> {
        self.recent.iter().filter(|frame| frame.whole.is_some())
    }

    /// Latest, average and worst of the finished frames.
    pub fn whole(&self) -> Times {
        let mut times = Times::default();
        for frame in self.finished() {
            times.add(frame.ms());
        }
        times
    }

    /// The timings of the main thread over the finished frames, in reading order.
    pub fn main_rows(&self) -> Vec<Row> {
        let mut all = Tree::default();
        let mut times: Vec<Times> = Vec::new();
        for frame in self.finished() {
            let tree = frame.tree();
            let mut places: Vec<usize> = Vec::with_capacity(tree.nodes.len());
            for time in &mut times {
                time.latest = None;
            }
            for node in &tree.nodes {
                let place = all.child(node.parent.map(|parent| places[parent]), node.name);
                places.push(place);
                times.resize(all.nodes.len(), Times::default());
                times[place].add(node.ms);
            }
        }
        let row = |index: usize| Row {
            name: all.nodes[index].name,
            thread: String::new(),
            depth: all.nodes[index].depth,
            times: times[index],
        };
        all.reading_order().into_iter().map(row).collect()
    }

    /// The timings of the work on other threads, by thread.
    pub fn background_rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        for job in &self.background {
            let depth = job.depth as usize;
            let found = rows
                .iter()
                .position(|row| row.name == job.name && row.depth == depth && row.thread == job.thread);
            let index = found.unwrap_or_else(|| {
                rows.push(Row {
                    name: job.name,
                    thread: job.thread.clone(),
                    depth,
                    times: Times::default(),
                });
                rows.len() - 1
            });
            rows[index].times.add(ms(job.duration));
        }
        rows.sort_by(|a, b| (&a.thread, a.depth, a.name).cmp(&(&b.thread, b.depth, b.name)));
        rows
    }
}

fn is_frame(span: &Span) -> bool {
    span.name == FRAME && span.depth == 0
}

/// Adds the work in `spans` to a frame, up to [`PARTS_KEPT`].
fn add_parts<'a>(frame: &mut Frame, spans: impl Iterator<Item = &'a Span>) {
    let room = PARTS_KEPT.saturating_sub(frame.parts.len());
    let began = frame.began;
    frame.parts.extend(spans.take(room).map(|span| Part {
        name: span.name,
        depth: span.depth,
        start: signed_ms(began, span.start),
        ms: ms(span.duration),
    }));
}

/// What the log says about a slow frame.
fn slow_line(frame: &Frame) -> String {
    format!("Frame {} took {:.0} ms. Longest: {}", frame.number, frame.ms(), frame.longest())
}

fn push_capped<T>(list: &mut VecDeque<T>, most: usize, item: T) {
    if list.len() == most {
        list.pop_front();
    }
    list.push_back(item);
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Milliseconds from `from` to `to`, below 0 when `to` is the earlier one.
fn signed_ms(from: Instant, to: Instant) -> f64 {
    ms(to.saturating_duration_since(from)) - ms(from.saturating_duration_since(to))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn span(base: Instant, thread: &str, name: &'static str, depth: u32, start: u64, length: u64) -> Span {
        Span {
            name,
            thread: thread.to_owned(),
            start: base + Duration::from_millis(start),
            duration: Duration::from_millis(length),
            depth,
        }
    }

    /// A frame of `length` milliseconds at `start`, two views and a panel in it.
    fn frame_spans(base: Instant, start: u64, length: u64) -> Vec<Span> {
        vec![
            span(base, "main", "panels", 1, start + 1, 4),
            span(base, "main", "overlays", 2, start + 6, 1),
            span(base, "main", "view", 1, start + 5, 3),
            span(base, "main", "view", 1, start + 8, 2),
            span(base, "main", FRAME, 0, start, length),
        ]
    }

    fn row<'a>(rows: &'a [Row], name: &str) -> &'a Row {
        rows.iter().find(|row| row.name == name).unwrap()
    }

    #[test]
    fn a_frame_is_taken_apart() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        assert!(recorder.take(1, 0.0, frame_spans(base, 0, 20), base).is_none());
        let tree = recorder.recent[0].tree();
        let read: Vec<(&str, usize, f64)> = tree
            .reading_order()
            .into_iter()
            .map(|index| (tree.nodes[index].name, tree.nodes[index].depth, tree.nodes[index].ms))
            .collect();
        assert_eq!(
            read,
            [
                (FRAME, 0, 20.0),
                ("panels", 1, 4.0),
                ("view", 1, 5.0),
                ("overlays", 2, 1.0),
                (REST, 2, 4.0),
                (REST, 1, 11.0),
            ]
        );
    }

    #[test]
    fn averages_count_the_frames_a_scope_ran_in() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        recorder.take(1, 0.0, frame_spans(base, 0, 20), base);
        recorder.take(2, 24.0, vec![span(base, "main", FRAME, 0, 100, 10)], base);
        recorder.take(3, 12.0, frame_spans(base, 200, 20), base);
        let rows = recorder.main_rows();
        let frame = row(&rows, FRAME).times;
        assert_eq!((frame.latest, frame.average(), frame.worst, frame.count), (Some(10.0), 15.0, 20.0, 2));
        let view = row(&rows, "view").times;
        assert_eq!((view.latest, view.average(), view.worst, view.count), (None, 5.0, 5.0, 1));
        let outside = row(&rows, OUTSIDE).times;
        assert_eq!((outside.latest, outside.average()), (Some(2.0), 3.0));
        assert_eq!(recorder.whole().worst, 24.0);
    }

    #[test]
    fn work_goes_to_the_frame_it_began_in() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        recorder.take(1, 0.0, vec![span(base, "main", "input", 0, 0, 1)], base);
        assert!(recorder.recent.is_empty());
        recorder.take(2, 0.0, vec![span(base, "main", FRAME, 0, 10, 10)], base);
        let spans = vec![
            span(base, "main", "late window", 0, 21, 2),
            span(base, "main", FRAME, 0, 30, 5),
        ];
        recorder.take(3, 14.0, spans, base);
        let names = |frame: &Frame| frame.parts.iter().map(|part| part.name).collect::<Vec<_>>();
        assert_eq!(names(&recorder.recent[0]), [FRAME, "late window"]);
        assert_eq!(names(&recorder.recent[1]), [FRAME]);
        let tree = recorder.recent[0].tree();
        assert_eq!(tree.nodes.iter().find(|node| node.name == OUTSIDE).unwrap().ms, 2.0);
    }

    #[test]
    fn a_gap_in_the_frames_leaves_the_earlier_one_alone() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        recorder.take(1, 0.0, frame_spans(base, 0, 20), base);
        recorder.take(9, 500.0, frame_spans(base, 900, 20), base);
        assert_eq!(recorder.recent[0].whole, None);
        assert_eq!(recorder.slow().count(), 0);
    }

    #[test]
    fn slow_frames_outlive_the_recent_ones() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        let mut spans = frame_spans(base, 0, 80);
        spans.push(span(base, "loader", "load", 0, 70, 30));
        spans.push(span(base, "loader", "load", 0, 300, 30));
        let line = recorder.take(1, 0.0, spans, base).unwrap();
        let longest = "everything else in frame 71.0 ms, panels 4.0 ms, everything else in view 4.0 ms";
        assert_eq!(line, format!("Frame 1 took 80 ms. Longest: {longest}"));
        for number in 2..2 + RECENT as u64 {
            recorder.take(number, 80.0, frame_spans(base, number * 1000, 20), base);
        }
        assert_eq!(recorder.recent.len(), RECENT);
        assert!(recorder.recent.iter().all(|frame| frame.number > 1));
        let kept = recorder.frame(1).unwrap();
        let beside = recorder.beside(kept);
        assert_eq!(beside.len(), 1);
        assert_eq!((beside[0].start, beside[0].ms), (70.0, 30.0));
    }

    #[test]
    fn painting_can_make_a_frame_slow() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        assert!(recorder.take(1, 0.0, frame_spans(base, 0, 20), base).is_none());
        let line = recorder.take(2, 220.0, frame_spans(base, 300, 20), base).unwrap();
        assert!(line.starts_with("Frame 1 took 220 ms. Longest: painting and waiting 200.0 ms"), "{line}");
        assert_eq!(recorder.slow().map(|frame| frame.number).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn the_log_is_not_flooded() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        let mut lines = Vec::new();
        for number in 1..=5 {
            let now = base + Duration::from_millis(number * 700);
            lines.extend(recorder.take(number, 90.0, frame_spans(base, number * 700, 90), now));
        }
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with("(2 more slow since the last line)"), "{}", lines[1]);
    }

    #[test]
    fn what_counts_as_slow_can_change() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        recorder.take(1, 0.0, frame_spans(base, 0, 20), base);
        recorder.set_slow_ms(15.0);
        assert_eq!(recorder.slow().count(), 1);
        recorder.set_slow_ms(30.0);
        assert_eq!(recorder.slow().count(), 0);
    }

    #[test]
    fn background_work_is_listed_by_thread() {
        let base = Instant::now();
        let mut recorder = Recorder::default();
        let spans = vec![
            span(base, "worker", "load", 0, 0, 10),
            span(base, "worker", "load", 0, 20, 30),
            span(base, "light", "bounce", 0, 0, 5),
        ];
        recorder.take(1, 0.0, spans, base);
        let rows = recorder.background_rows();
        assert_eq!(rows.iter().map(|row| row.thread.as_str()).collect::<Vec<_>>(), ["light", "worker"]);
        let load = rows[1].times;
        assert_eq!((load.latest, load.average(), load.worst, load.count), (Some(30.0), 20.0, 30.0, 2));
    }
}
