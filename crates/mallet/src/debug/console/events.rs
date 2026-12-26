//! The Events overlay: the latest log entries, fading out in a corner of a 3D view.

use std::time::Duration;

use eframe::egui::text::LayoutJob;
use eframe::egui::{Align, Color32, FontId, Vec2};

use super::super::{Kind, View};
use super::entries::Entries;
use super::level_color;
use super::log::{Entry, Level};
use crate::editor::{Editor, SLOTS};

/// How long an entry takes to fade away at the end of its time.
const FADE: Duration = Duration::from_millis(1500);
/// How often the view is drawn again while an entry fades.
const FADE_STEP: Duration = Duration::from_millis(50);
/// The most entries on show.
const MOST: usize = 12;
/// The room kept free at the top, for the view's label and buttons.
const TOP: f32 = 28.0;
/// The room kept free at the bottom, for the Net Graph.
const BOTTOM: f32 = 152.0;
const MARGIN: f32 = 8.0;
const WIDTH: f32 = 460.0;

/// How long an entry stays, fading included. What went wrong stays longer.
fn lifetime(level: Level) -> Duration {
    Duration::from_secs(match level {
        Level::Error => 20,
        Level::Warn => 12,
        _ => 6,
    })
}

/// How strongly an entry shows at `age`, from 1 down to 0; `None` once it is gone.
fn strength(level: Level, age: Duration) -> Option<f32> {
    let left = lifetime(level).checked_sub(age).filter(|left| !left.is_zero())?;
    Some((left.as_secs_f32() / FADE.as_secs_f32()).min(1.0))
}

/// The first line of an entry, and how many more it has.
fn summary(entry: &Entry) -> String {
    let more = entry.text.matches('\n').count();
    let first = entry.text.lines().next().unwrap_or_default();
    match more {
        0 => format!("{}: {first}", entry.source),
        1 => format!("{}: {first} (1 more line)", entry.source),
        _ => format!("{}: {first} ({more} more lines)", entry.source),
    }
}

/// Whether a view is the one 3D view that shows the overlay: the one the mouse was over
/// last, or the first when that is a 2D view.
pub fn shows_in(view: &View<'_>, editor: &Editor) -> bool {
    let rects = editor.slot_rects();
    let camera = |slot: usize| rects[slot].is_some() && editor.layout.mode(slot).camera_style().is_some();
    let chosen = Some(editor.active_slot)
        .filter(|slot| *slot < SLOTS && camera(*slot))
        .or_else(|| (0..SLOTS).find(|slot| camera(*slot)));
    matches!(view.kind, Kind::Camera(..)) && chosen == Some(view.slot)
}

/// Draws the latest entries below each other, newest first, and asks to be drawn again when
/// one has to fade.
pub fn draw(view: &View<'_>, entries: &Entries) {
    let font = FontId::monospace(11.0);
    let width = WIDTH.min(view.rect.width() - 2.0 * MARGIN);
    let bottom = view.rect.bottom() - BOTTOM;
    let mut at = view.rect.right_top() + Vec2::new(-MARGIN, TOP);
    let mut again: Option<Duration> = None;
    let recent = entries.all().iter().rev();
    let recent = recent.map_while(|held| held.seen.map(|seen| (&held.entry, seen.elapsed())));
    let longest = lifetime(Level::Error);
    let alive = recent
        .take_while(|(_, age)| *age < longest)
        .filter_map(|(entry, age)| strength(entry.level, age).map(|strength| (entry, age, strength)));
    for (entry, age, strength) in alive.take(MOST) {
        let mut job = LayoutJob::simple(summary(entry), font.clone(), Color32::PLACEHOLDER, width);
        job.wrap.max_rows = 2;
        job.wrap.break_anywhere = true;
        job.halign = Align::RIGHT;
        let galley = view.painter.layout_job(job);
        let height = galley.size().y;
        if at.y + height > bottom {
            break;
        }
        let color = level_color(entry.level).unwrap_or(Color32::from_gray(230));
        let shadow = Color32::from_black_alpha(200).gamma_multiply(strength);
        view.painter
            .galley_with_override_text_color(at + Vec2::splat(1.0), galley.clone(), shadow);
        view.painter
            .galley_with_override_text_color(at, galley, color.gamma_multiply(strength));
        at.y += height + 2.0;
        let wait = (lifetime(entry.level) - FADE).saturating_sub(age).max(FADE_STEP);
        again = Some(again.map_or(wait, |again| again.min(wait)));
    }
    if let Some(wait) = again {
        view.painter.ctx().request_repaint_after(wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_fade_at_the_end_and_errors_stay_longest() {
        let seconds = Duration::from_secs_f32;
        assert_eq!(strength(Level::Info, seconds(1.0)), Some(1.0));
        assert!(strength(Level::Info, seconds(5.5)).is_some_and(|strength| strength < 0.5));
        assert_eq!(strength(Level::Info, seconds(6.0)), None);
        assert_eq!(strength(Level::Warn, seconds(6.0)), Some(1.0));
        assert_eq!(strength(Level::Warn, seconds(12.0)), None);
        assert_eq!(strength(Level::Error, seconds(12.0)), Some(1.0));
    }

    #[test]
    fn long_entries_are_cut_to_their_first_line() {
        let entry = |text: &str| Entry {
            number: 0,
            at: Duration::ZERO,
            level: Level::Info,
            source: "test".to_owned(),
            text: text.to_owned(),
        };
        assert_eq!(summary(&entry("one")), "test: one");
        assert_eq!(summary(&entry("one\ntwo\nthree")), "test: one (2 more lines)");
    }
}
