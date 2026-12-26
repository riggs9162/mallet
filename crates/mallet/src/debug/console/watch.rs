//! Notices what happens in the editor by comparing it from frame to frame, and logs it.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use eframe::egui;
use mallet_vmf::edit::{Edit, Touched};

use super::commands::{name_of, TOOLS};
use super::{log, state};
use crate::compile::{CompileJob, Outcome};
use crate::editor::{Editor, TabInfo, Tool};
use crate::scene::Owner;

/// How long nothing may load before loading counts as finished, as models bring textures
/// of their own to load.
const SETTLED: Duration = Duration::from_millis(500);
/// Loading that took less than this is not worth an entry.
const WORTH_NOTING: Duration = Duration::from_millis(250);

/// The state of an undo history.
#[derive(Clone, Debug, Default, PartialEq)]
struct Steps {
    undo: usize,
    changes: u64,
    /// Whether anything can be redone, and what the next redo reaches.
    can_redo: bool,
    redo_reaches: Option<Touched>,
}

/// What the watch compares.
struct Seen {
    tool: Tool,
    tabs: Vec<TabInfo>,
    front: u64,
    /// Which document the front tab has; another one in the same tab is another map.
    document: Option<u64>,
    selection: BTreeSet<Owner>,
    faces: BTreeSet<u32>,
    steps: Steps,
}

/// Content that is loading.
struct Loading {
    since: Instant,
    /// Since when nothing loads any more.
    quiet: Option<Instant>,
}

/// What the watch saw last.
#[derive(Default)]
pub struct Watch {
    /// The frame it looked in last; see [`Editor::frames_drawn`].
    frame: Option<u64>,
    seen: Option<Seen>,
    loading: Option<Loading>,
    /// The latest compile it knows, and whether that still ran.
    compile: Option<(u64, bool)>,
}

impl Watch {
    /// Compares the editor with the last frame and logs what happened. After a pause, such
    /// as debug mode having been off, it only takes note of how things are. Returns whether
    /// that was the case.
    pub fn look(&mut self, ctx: &egui::Context, editor: &Editor, now: Instant) -> bool {
        let frame = editor.frames_drawn;
        let resumed = self.frame.is_none_or(|last| frame > last + 1);
        self.frame = Some(frame);
        if resumed {
            self.seen = None;
            self.loading = None;
            let job = editor.compiles.current();
            self.compile = job.map(|job| (job.id(), job.is_running()));
        }
        self.look_at_compile(editor);
        self.look_at_loading(ctx, editor, now);
        if !dragging(editor) {
            self.look_at_map(editor);
        }
        resumed
    }

    fn look_at_map(&mut self, editor: &Editor) {
        let Some(seen) = &mut self.seen else {
            self.seen = Some(Seen::of(editor));
            return;
        };
        if seen.tool != editor.tool {
            seen.tool = editor.tool;
            log::info("tool", format!("Switched to the {} tool", name_of(&TOOLS, editor.tool)));
        }
        let tabs = editor.tabs();
        let front = editor.active_tab_id();
        let document = editor.document.as_ref().map(|document| document.serial());
        let replaced = seen.front == front && seen.document != document;
        for text in map_events(&seen.tabs, &tabs, (seen.front, front), replaced) {
            log::info("map", text);
        }
        let same_map = seen.front == front && !replaced;
        seen.tabs = tabs;
        seen.front = front;
        seen.document = document;
        if seen.selection != editor.selection || seen.faces != editor.face_selection {
            seen.selection.clone_from(&editor.selection);
            seen.faces.clone_from(&editor.face_selection);
            if same_map {
                log::info("selection", selection_text(editor));
            }
        }
        let history = editor.document.as_ref().map(|document| &document.history);
        let changes = history.map_or(0, |history| history.changes());
        if !same_map || seen.steps.changes != changes {
            let steps = Steps::of(editor);
            if same_map {
                let undone = history.and_then(|history| history.next_undo());
                if let Some(text) = history_event(&seen.steps, &steps, || undone.and_then(Edit::touched)) {
                    log::info("history", text);
                }
            }
            seen.steps = steps;
        }
        if let Some(history) = history {
            seen.steps.undo = history.undo_steps();
        }
    }

    fn look_at_compile(&mut self, editor: &Editor) {
        if let Some((id, true)) = self.compile {
            if let Some(job) = editor.compiles.job(id).filter(|job| !job.is_running()) {
                self.compile = Some((id, false));
                log_compile_end(job);
            }
        }
        let Some(job) = editor.compiles.current() else {
            return;
        };
        if self.compile.is_some_and(|(id, _)| id == job.id()) {
            return;
        }
        let started = {
            let job = job.lock();
            format!("Started compiling {} with {}", job.title(), job.preset)
        };
        log::info("compile", started);
        let running = job.is_running();
        if !running {
            log_compile_end(job);
        }
        self.compile = Some((job.id(), running));
    }

    fn look_at_loading(&mut self, ctx: &egui::Context, editor: &Editor, now: Instant) {
        let count = editor.models.loading() + state::textures_loading(editor);
        if let Some(took) = self.follow_loading(count, now) {
            let models = editor.models.values().filter(|model| model.is_some()).count();
            let seconds = took.as_secs_f64();
            log::info(
                "content",
                format!("Finished loading textures and models in {seconds:.1} s; {models} models are loaded"),
            );
        }
        if self.loading.as_ref().is_some_and(|loading| loading.quiet.is_some()) {
            ctx.request_repaint_after(SETTLED);
        }
    }

    /// Follows how much is loading. Returns how long it took once it has finished.
    fn follow_loading(&mut self, count: usize, now: Instant) -> Option<Duration> {
        if count > 0 {
            let loading = self.loading.get_or_insert(Loading { since: now, quiet: None });
            loading.quiet = None;
            return None;
        }
        let loading = self.loading.as_mut()?;
        let quiet = *loading.quiet.get_or_insert(now);
        if now.duration_since(quiet) < SETTLED {
            return None;
        }
        let took = quiet.duration_since(loading.since);
        self.loading = None;
        (took >= WORTH_NOTING).then_some(took)
    }
}

impl Steps {
    fn of(editor: &Editor) -> Self {
        let Some(document) = &editor.document else {
            return Self::default();
        };
        let history = &document.history;
        Self {
            undo: history.undo_steps(),
            changes: history.changes(),
            can_redo: history.can_redo(),
            redo_reaches: history.next_redo().and_then(Edit::touched),
        }
    }
}

impl Seen {
    fn of(editor: &Editor) -> Self {
        Self {
            tool: editor.tool,
            tabs: editor.tabs(),
            front: editor.active_tab_id(),
            document: editor.document.as_ref().map(|document| document.serial()),
            selection: editor.selection.clone(),
            faces: editor.face_selection.clone(),
            steps: Steps::of(editor),
        }
    }
}

/// Whether something is being dragged or placed, so what changes is not final yet.
fn dragging(editor: &Editor) -> bool {
    editor.autosave.pointer_held
        || editor.overlay.transform.is_some()
        || editor.overlay.marquee.is_some()
        || editor.paste_placing.is_some()
}

/// Logs how a compile ended and how long it took.
fn log_compile_end(job: &CompileJob) {
    let job = job.lock();
    let title = job.title();
    let seconds = job.elapsed().as_secs_f64();
    let leak = if job.leaked { "; the map leaks" } else { "" };
    match &job.outcome {
        Some(Outcome::Succeeded) if job.leaked => {
            log::warn("compile", format!("Compiled {title} in {seconds:.1} s{leak}"));
        }
        Some(Outcome::Succeeded) => log::info("compile", format!("Compiled {title} in {seconds:.1} s")),
        Some(Outcome::Failed(error)) => log::error(
            "compile",
            format!("Compiling {title} failed after {seconds:.1} s: {error}{leak}"),
        ),
        Some(Outcome::Cancelled) => {
            log::warn("compile", format!("Compiling {title} was cancelled after {seconds:.1} s"));
        }
        None => {}
    }
}

/// What happened to the open maps. `front` is the tab in front before and now, and
/// `replaced` whether that tab has another document than before.
fn map_events(before: &[TabInfo], after: &[TabInfo], front: (u64, u64), replaced: bool) -> Vec<String> {
    let mut events = Vec::new();
    let mut arrived = false;
    let opened = |tab: &TabInfo| match tab.path.as_str() {
        "" | "untitled" => "Started a new map".to_owned(),
        path => format!("Opened {path}"),
    };
    for tab in before {
        if !after.iter().any(|now| now.id == tab.id) {
            events.push(format!("Closed {}", tab.title));
        }
    }
    for tab in after {
        let in_front = tab.id == front.1;
        let Some(was) = before.iter().find(|was| was.id == tab.id) else {
            arrived |= in_front;
            events.push(opened(tab));
            continue;
        };
        if in_front && replaced {
            events.push(if was.path == tab.path && was.path != "untitled" {
                format!("Read {} again from its file", tab.title)
            } else {
                opened(tab)
            });
        } else if was.path != tab.path {
            events.push(format!("Saved the map as {}", tab.path));
        } else if was.dirty && !tab.dirty {
            events.push(format!("Saved {}", tab.title));
        }
    }
    if front.0 != front.1 && !arrived {
        if let Some(tab) = after.iter().find(|tab| tab.id == front.1) {
            events.push(format!("Switched to {}", tab.title));
        }
    }
    events
}

/// Whether the history went back or forward. Redoing the last step that can be redone
/// leaves the same counts as a new edit, so then what the two reach has to tell them apart,
/// and when it does not, the entry says so. `latest` is what the step undone next reaches.
fn history_event(before: &Steps, after: &Steps, latest: impl FnOnce() -> Option<Touched>) -> Option<String> {
    let changes = after.changes.checked_sub(before.changes).filter(|changes| *changes > 0)?;
    let left = format!(
        "{} {} left to undo",
        after.undo,
        if after.undo == 1 { "step" } else { "steps" }
    );
    let steps = |verb: &str, count: u64| match count {
        1 => format!("{verb} a step; {left}"),
        _ => format!("{verb} {count} steps; {left}"),
    };
    let moved = after.undo.abs_diff(before.undo) as u64;
    if moved != changes {
        return None;
    }
    if after.undo < before.undo {
        return Some(steps("Undid", changes));
    }
    if !before.can_redo {
        return None;
    }
    if after.can_redo {
        return Some(steps("Redid", changes));
    }
    let reached = before.redo_reaches.is_some() && before.redo_reaches == latest();
    (changes == 1 && reached).then(|| format!("Redid a step, or edited the same objects again; {left}"))
}

/// What is selected now.
fn selection_text(editor: &Editor) -> String {
    let faces = editor.face_selection.len();
    match (editor.selection_summary(), editor.selection.first()) {
        (Some(summary), Some(owner)) if editor.selection.len() == 1 => match owner {
            Owner::Solid(id) => format!("{summary}: brush {id}"),
            Owner::Entity(id) => format!("{summary}: entity {id}"),
        },
        (Some(summary), _) => summary,
        _ if faces == 1 => "1 face selected".to_owned(),
        _ if faces > 1 => format!("{faces} faces selected"),
        _ => "Nothing is selected".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;

    fn tab(id: u64, path: &str, dirty: bool) -> TabInfo {
        TabInfo {
            id,
            title: path.to_owned(),
            path: path.to_owned(),
            dirty,
            backup: None,
            newer_on_disk: false,
        }
    }

    #[test]
    fn notices_what_happens_to_maps() {
        let one = [tab(0, "a.vmf", true)];
        let both = [tab(0, "a.vmf", true), tab(1, "b.vmf", false)];
        assert_eq!(map_events(&one, &both, (0, 1), false), ["Opened b.vmf"]);
        assert_eq!(map_events(&both, &both, (1, 0), false), ["Switched to a.vmf"]);
        assert_eq!(
            map_events(&both, &one, (1, 0), false),
            ["Closed b.vmf", "Switched to a.vmf"]
        );
        let saved = [tab(0, "a.vmf", false)];
        assert_eq!(map_events(&one, &saved, (0, 0), false), ["Saved a.vmf"]);
        let renamed = [tab(0, "c.vmf", false)];
        assert_eq!(map_events(&one, &renamed, (0, 0), false), ["Saved the map as c.vmf"]);
        assert_eq!(map_events(&one, &renamed, (0, 0), true), ["Opened c.vmf"]);
        assert_eq!(map_events(&one, &saved, (0, 0), true), ["Read a.vmf again from its file"]);
        assert!(map_events(&one, &one, (0, 0), false).is_empty());
    }

    #[test]
    fn tells_undo_and_redo_from_edits() {
        let mut editor = Editor::default();
        editor.new_map();
        let mut before = Steps::of(&editor);
        let mut event = |editor: &Editor| {
            let after = Steps::of(editor);
            let next = editor.document.as_ref().unwrap().history.next_undo();
            let text = history_event(&before, &after, || next.and_then(Edit::touched));
            before = after;
            text.map(|text| text.split(' ').next().unwrap_or_default().to_owned())
        };
        for x in [0.0, 128.0] {
            let corner = DVec3::new(x, 0.0, 0.0);
            editor.create_block(corner, corner + DVec3::splat(64.0)).unwrap();
            assert_eq!(event(&editor), None);
        }
        editor.step_history(false).unwrap();
        assert_eq!(event(&editor).as_deref(), Some("Undid"));
        editor.step_history(false).unwrap();
        assert_eq!(event(&editor).as_deref(), Some("Undid"));
        editor.step_history(true).unwrap();
        assert_eq!(event(&editor).as_deref(), Some("Redid"));
        editor.step_history(true).unwrap();
        assert_eq!(event(&editor).as_deref(), Some("Redid"));
        editor.create_block(DVec3::splat(256.0), DVec3::splat(320.0)).unwrap();
        assert_eq!(event(&editor), None);
    }

    #[test]
    fn loading_is_finished_once_it_stays_quiet() {
        let mut watch = Watch::default();
        let start = Instant::now();
        let at = |milliseconds| start + Duration::from_millis(milliseconds);
        assert_eq!(watch.follow_loading(0, at(0)), None);
        assert_eq!(watch.follow_loading(5, at(0)), None);
        assert_eq!(watch.follow_loading(0, at(1000)), None);
        assert_eq!(watch.follow_loading(2, at(1200)), None);
        assert_eq!(watch.follow_loading(0, at(2000)), None);
        assert_eq!(watch.follow_loading(0, at(2500)), Some(Duration::from_secs(2)));
        assert_eq!(watch.follow_loading(0, at(9000)), None);
        assert_eq!(watch.follow_loading(1, at(9100)), None);
        assert_eq!(watch.follow_loading(0, at(9200)), None);
        assert_eq!(watch.follow_loading(0, at(9900)), None);
    }

    #[test]
    fn stays_quiet_while_something_is_dragged() {
        let mut editor = Editor::default();
        editor.new_map();
        let ctx = egui::Context::default();
        let mut watch = Watch::default();
        assert!(watch.look(&ctx, &editor, Instant::now()));
        editor.autosave.pointer_held = true;
        editor.frames_drawn += 1;
        editor.create_block(DVec3::ZERO, DVec3::splat(64.0)).unwrap();
        assert!(!watch.look(&ctx, &editor, Instant::now()));
        assert_ne!(watch.seen.as_ref().unwrap().selection, editor.selection);
        editor.autosave.pointer_held = false;
        assert!(!watch.look(&ctx, &editor, Instant::now()));
        assert_eq!(watch.seen.as_ref().unwrap().selection, editor.selection);
        editor.frames_drawn += 5;
        assert!(watch.look(&ctx, &editor, Instant::now()));
    }
}
