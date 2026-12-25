//! How the viewport area is divided among the viewports.
//!
//! Mallet has four viewport slots, each with a view type of its own. A [`ViewportLayout`]
//! says which of them are shown and where: its [`Pane`] tree divides the area in two again
//! and again, side by side or one above the other, until each part holds one slot. A slot
//! that is in no part is closed, and keeps its view type for when it comes back.
//!
//! Dragging a line between two viewports changes one division's share, splitting a viewport
//! puts a closed slot beside it, closing one gives its room to its neighbour, and dragging
//! a viewport's label onto another one swaps the two or docks it against an edge.

use eframe::egui::{Pos2, Rect};
use serde::{Deserialize, Serialize};

use super::{ViewMode, MIN_VIEWPORT_SIZE};

/// How many viewport slots there are.
pub const SLOTS: usize = 4;
/// The smallest and largest share of its area the first part of a division can take.
const SHARES: std::ops::RangeInclusive<f32> = 0.05..=0.95;
/// The share the larger viewport of a three-viewport preset takes.
const LARGE_SHARE: f32 = 0.6;

/// Which way a division cuts its area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitAxis {
    /// Two parts side by side, with an upright line between them.
    Columns,
    /// Two parts one above the other, with a level line between them.
    Rows,
}

impl SplitAxis {
    /// The range of `rect` this axis divides: its width for columns, its height for rows.
    fn range(self, rect: Rect) -> (f32, f32) {
        match self {
            Self::Columns => (rect.min.x, rect.max.x),
            Self::Rows => (rect.min.y, rect.max.y),
        }
    }

    /// `rect` with the range this axis divides replaced.
    fn with_range(self, rect: Rect, min: f32, max: f32) -> Rect {
        match self {
            Self::Columns => Rect::from_min_max(Pos2::new(min, rect.min.y), Pos2::new(max, rect.max.y)),
            Self::Rows => Rect::from_min_max(Pos2::new(rect.min.x, min), Pos2::new(rect.max.x, max)),
        }
    }

    /// The coordinate of `point` this axis divides along: x for columns, y for rows.
    pub fn along(self, point: Pos2) -> f32 {
        match self {
            Self::Columns => point.x,
            Self::Rows => point.y,
        }
    }
}

/// A side of a viewport another viewport can be docked against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    /// The division that puts a viewport on this side, and whether the docked viewport
    /// comes first in it.
    fn division(self) -> (SplitAxis, bool) {
        match self {
            Self::Left => (SplitAxis::Columns, true),
            Self::Right => (SplitAxis::Columns, false),
            Self::Top => (SplitAxis::Rows, true),
            Self::Bottom => (SplitAxis::Rows, false),
        }
    }

    /// The half of `rect` on this side.
    pub fn half(self, rect: Rect) -> Rect {
        let center = rect.center();
        match self {
            Self::Left => Rect::from_min_max(rect.min, Pos2::new(center.x, rect.max.y)),
            Self::Right => Rect::from_min_max(Pos2::new(center.x, rect.min.y), rect.max),
            Self::Top => Rect::from_min_max(rect.min, Pos2::new(rect.max.x, center.y)),
            Self::Bottom => Rect::from_min_max(Pos2::new(rect.min.x, center.y), rect.max),
        }
    }
}

/// A part of the viewport area: one viewport slot, or two parts with a line between them.
///
/// In the settings a slot is its number and a division is a list of its axis, its share
/// and its two parts, such as `["columns", 0.5, 0, ["rows", 0.5, 1, 3]]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedPane", into = "SavedPane")]
pub enum Pane {
    Slot(usize),
    Split {
        axis: SplitAxis,
        /// The share of the area the first part takes.
        share: f32,
        first: Box<Pane>,
        second: Box<Pane>,
    },
}

/// How a [`Pane`] is written in the settings.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum SavedPane {
    Slot(usize),
    Split(SplitAxis, f32, Box<SavedPane>, Box<SavedPane>),
}

impl From<SavedPane> for Pane {
    fn from(saved: SavedPane) -> Self {
        match saved {
            SavedPane::Slot(slot) => Self::Slot(slot),
            SavedPane::Split(axis, share, first, second) => Self::split(axis, share, (*first).into(), (*second).into()),
        }
    }
}

impl From<Pane> for SavedPane {
    fn from(pane: Pane) -> Self {
        match pane {
            Pane::Slot(slot) => Self::Slot(slot),
            Pane::Split {
                axis,
                share,
                first,
                second,
            } => Self::Split(axis, share, Box::new((*first).into()), Box::new((*second).into())),
        }
    }
}

impl Pane {
    fn split(axis: SplitAxis, share: f32, first: Pane, second: Pane) -> Self {
        Self::Split {
            axis,
            share,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// Hammer's four views: `slots` top-left, top-right, bottom-left and bottom-right,
    /// meeting at the shares of the area's width and height in `shares`.
    fn quad(slots: [usize; 4], shares: [f32; 2]) -> Self {
        let column = |top: usize, bottom: usize| {
            Self::split(SplitAxis::Rows, shares[1], Self::Slot(top), Self::Slot(bottom))
        };
        Self::split(
            SplitAxis::Columns,
            shares[0],
            column(slots[0], slots[2]),
            column(slots[1], slots[3]),
        )
    }

    fn collect_slots(&self, slots: &mut Vec<usize>) {
        match self {
            Self::Slot(slot) => slots.push(*slot),
            Self::Split { first, second, .. } => {
                first.collect_slots(slots);
                second.collect_slots(slots);
            }
        }
    }

    /// The least room this part needs along `axis` for each of its viewports to stay
    /// [`MIN_VIEWPORT_SIZE`] across.
    fn needed(&self, axis: SplitAxis, gap: f32) -> f32 {
        match self {
            Self::Slot(_) => MIN_VIEWPORT_SIZE,
            Self::Split {
                axis: own,
                first,
                second,
                ..
            } => {
                let (first, second) = (first.needed(axis, gap), second.needed(axis, gap));
                if *own == axis {
                    first + gap + second
                } else {
                    first.max(second)
                }
            }
        }
    }

    /// Where the line of a division of `rect` lies, kept far enough from both ends that
    /// every viewport stays [`MIN_VIEWPORT_SIZE`] across when there is room for that.
    fn line(axis: SplitAxis, share: f32, first: &Pane, second: &Pane, rect: Rect, gap: f32) -> f32 {
        let (min, max) = axis.range(rect);
        let half = gap * 0.5;
        let share = if share.is_finite() { share } else { 0.5 };
        let at = min + (max - min) * share;
        let low = min + first.needed(axis, gap) + half;
        let high = max - second.needed(axis, gap) - half;
        if low <= high {
            at.clamp(low, high)
        } else {
            (min + max) * 0.5
        }
    }

    fn place(&self, rect: Rect, gap: f32, rects: &mut [Option<Rect>; SLOTS], splitters: &mut Vec<Splitter>) {
        match self {
            Self::Slot(slot) => {
                if let Some(place) = rects.get_mut(*slot) {
                    *place = Some(rect);
                }
            }
            Self::Split {
                axis,
                share,
                first,
                second,
            } => {
                let at = Self::line(*axis, *share, first, second, rect, gap);
                let (min, max) = axis.range(rect);
                let half = gap * 0.5;
                splitters.push(Splitter {
                    split: splitters.len(),
                    axis: *axis,
                    at,
                    area: rect,
                });
                first.place(axis.with_range(rect, min, at - half), gap, rects, splitters);
                second.place(axis.with_range(rect, at + half, max), gap, rects, splitters);
            }
        }
    }

    /// The share of the division numbered `split`, counting divisions from `next` in the
    /// order [`Self::place`] meets them.
    fn share_mut(&mut self, split: usize, next: &mut usize) -> Option<&mut f32> {
        let Self::Split {
            share, first, second, ..
        } = self
        else {
            return None;
        };
        let index = *next;
        *next += 1;
        if index == split {
            return Some(share);
        }
        if let Some(found) = first.share_mut(split, next) {
            return Some(found);
        }
        second.share_mut(split, next)
    }

    fn for_each_share(&mut self, set: &mut impl FnMut(&mut f32)) {
        if let Self::Split {
            share, first, second, ..
        } = self
        {
            set(share);
            first.for_each_share(set);
            second.for_each_share(set);
        }
    }

    fn leaf_mut(&mut self, slot: usize) -> Option<&mut Pane> {
        match self {
            Self::Slot(own) => (*own == slot).then_some(self),
            Self::Split { first, second, .. } => {
                if let Some(found) = first.leaf_mut(slot) {
                    return Some(found);
                }
                second.leaf_mut(slot)
            }
        }
    }

    /// This part without the viewport `slot`, whose neighbour takes its room. `None` when
    /// this part is that viewport alone.
    fn without(self, slot: usize) -> Option<Pane> {
        match self {
            Self::Slot(own) => (own != slot).then_some(Self::Slot(own)),
            Self::Split {
                axis,
                share,
                first,
                second,
            } => match (first.without(slot), second.without(slot)) {
                (Some(first), Some(second)) => Some(Self::split(axis, share, first, second)),
                (Some(left), None) | (None, Some(left)) => Some(left),
                (None, None) => None,
            },
        }
    }
}

/// A line between two parts of the viewport area, which drags to resize them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Splitter {
    /// Which division of the layout the line belongs to, for [`ViewportLayout::set_line`].
    pub split: usize,
    pub axis: SplitAxis,
    /// Where the line is: its x when it divides columns, its y when it divides rows.
    pub at: f32,
    /// The area the division cuts in two. The line runs across all of it.
    pub area: Rect,
}

impl Splitter {
    /// The two ends of the line.
    pub fn ends(&self) -> [Pos2; 2] {
        match self.axis {
            SplitAxis::Columns => [Pos2::new(self.at, self.area.min.y), Pos2::new(self.at, self.area.max.y)],
            SplitAxis::Rows => [Pos2::new(self.area.min.x, self.at), Pos2::new(self.area.max.x, self.at)],
        }
    }

    /// The range the line runs over, across the way it moves.
    pub fn span(&self) -> (f32, f32) {
        match self.axis {
            SplitAxis::Columns => (self.area.min.y, self.area.max.y),
            SplitAxis::Rows => (self.area.min.x, self.area.max.x),
        }
    }
}

/// A ready-made arrangement of the viewports, as the View menu offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutPreset {
    One,
    SideBySide,
    Stacked,
    LargeLeft,
    LargeTop,
    Four,
}

impl LayoutPreset {
    pub const ALL: [LayoutPreset; 6] = [
        Self::Four,
        Self::LargeLeft,
        Self::LargeTop,
        Self::SideBySide,
        Self::Stacked,
        Self::One,
    ];

    /// The entry in the View menu.
    pub fn label(self) -> &'static str {
        match self {
            Self::One => "One View",
            Self::SideBySide => "Two Views Side by Side",
            Self::Stacked => "Two Views Stacked",
            Self::LargeLeft => "Three Views, Large Left",
            Self::LargeTop => "Three Views, Large Top",
            Self::Four => "Four Views",
        }
    }

    fn panes(self, slots: [usize; SLOTS]) -> Pane {
        let [a, b, c, _] = slots.map(Pane::Slot);
        match self {
            Self::One => a,
            Self::SideBySide => Pane::split(SplitAxis::Columns, 0.5, a, b),
            Self::Stacked => Pane::split(SplitAxis::Rows, 0.5, a, b),
            Self::LargeLeft => Pane::split(
                SplitAxis::Columns,
                LARGE_SHARE,
                a,
                Pane::split(SplitAxis::Rows, 0.5, b, c),
            ),
            Self::LargeTop => Pane::split(
                SplitAxis::Rows,
                LARGE_SHARE,
                a,
                Pane::split(SplitAxis::Columns, 0.5, b, c),
            ),
            Self::Four => Pane::quad(slots, [0.5, 0.5]),
        }
    }
}

/// Which viewports are shown, where, and what each of the four slots shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewportLayout {
    /// What each slot shows, also while it is closed.
    pub modes: [ViewMode; SLOTS],
    /// How the shown slots divide the viewport area.
    pub panes: Pane,
}

impl Default for ViewportLayout {
    fn default() -> Self {
        Self::quad([0.5, 0.5])
    }
}

impl ViewportLayout {
    /// Hammer's layout: the camera top-left, then the top, front and side views, meeting at
    /// the shares of the area's width and height in `shares`.
    pub fn quad(shares: [f32; 2]) -> Self {
        Self {
            modes: [ViewMode::Shaded, ViewMode::Top, ViewMode::Front, ViewMode::Side],
            panes: Pane::quad([0, 1, 2, 3], shares.map(clean_share)),
        }
    }

    /// This layout if it can be used as it is, and Hammer's otherwise: every part has to
    /// hold a slot that exists, and no slot can be shown twice. Shares out of range are
    /// brought back into it.
    pub fn sanitized(mut self) -> Self {
        let slots = self.shown();
        let mut seen = [false; SLOTS];
        let valid = slots
            .iter()
            .all(|slot| *slot < SLOTS && !std::mem::replace(&mut seen[*slot], true));
        if !valid {
            return Self {
                modes: self.modes,
                ..Self::default()
            };
        }
        self.panes.for_each_share(&mut |share| *share = clean_share(*share));
        self
    }

    /// What `slot` shows.
    pub fn mode(&self, slot: usize) -> ViewMode {
        self.modes.get(slot).copied().unwrap_or(ViewMode::Shaded)
    }

    /// Changes what `slot` shows.
    pub fn set_mode(&mut self, slot: usize, mode: ViewMode) {
        if let Some(current) = self.modes.get_mut(slot) {
            *current = mode;
        }
    }

    /// The shown slots, from the first part of the area to the last: left before right and
    /// top before bottom.
    pub fn shown(&self) -> Vec<usize> {
        let mut slots = Vec::with_capacity(SLOTS);
        self.panes.collect_slots(&mut slots);
        slots
    }

    /// Whether `slot` is shown.
    pub fn is_shown(&self, slot: usize) -> bool {
        self.shown().contains(&slot)
    }

    /// A closed slot, the lowest-numbered one.
    pub fn closed_slot(&self) -> Option<usize> {
        let shown = self.shown();
        (0..SLOTS).find(|slot| !shown.contains(slot))
    }

    /// Where each shown slot lies in `area`, with `gap` between neighbours.
    pub fn rects(&self, area: Rect, gap: f32) -> [Option<Rect>; SLOTS] {
        self.placed(area, gap).0
    }

    /// The lines between the viewports in `area`.
    pub fn splitters(&self, area: Rect, gap: f32) -> Vec<Splitter> {
        self.placed(area, gap).1
    }

    fn placed(&self, area: Rect, gap: f32) -> ([Option<Rect>; SLOTS], Vec<Splitter>) {
        let mut rects = [None; SLOTS];
        let mut splitters = Vec::new();
        self.panes.place(area, gap, &mut rects, &mut splitters);
        (rects, splitters)
    }

    /// Moves the line of `splitter` to `at`, a coordinate along the way the line moves.
    pub fn set_line(&mut self, splitter: &Splitter, at: f32) {
        let (min, max) = splitter.axis.range(splitter.area);
        let share = if max > min { (at - min) / (max - min) } else { 0.5 };
        self.set_share(splitter.split, share);
    }

    /// Sets the share the first part of a division takes.
    pub fn set_share(&mut self, split: usize, share: f32) {
        if let Some(current) = self.panes.share_mut(split, &mut 0) {
            *current = clean_share(share);
        }
    }

    /// Gives both parts of every division the same room.
    pub fn even_out(&mut self) {
        self.panes.for_each_share(&mut |share| *share = 0.5);
    }

    /// Splits the viewport `slot` in two along `axis` and shows a closed slot in the new
    /// half, which comes second. Returns the slot that was opened, or `None` when `slot` is
    /// not shown or every slot is.
    ///
    /// The opened slot keeps its view type unless a shown viewport has that view already
    /// and another view is not shown at all, which it then takes.
    pub fn split(&mut self, slot: usize, axis: SplitAxis) -> Option<usize> {
        let opened = self.closed_slot()?;
        let spare = self.spare_mode(opened);
        let leaf = self.panes.leaf_mut(slot)?;
        *leaf = Pane::split(axis, 0.5, Pane::Slot(slot), Pane::Slot(opened));
        self.modes[opened] = spare;
        Some(opened)
    }

    /// The view type a slot about to be opened should show: its own, unless that is on
    /// show already and the camera or one of the 2D views is not.
    fn spare_mode(&self, opened: usize) -> ViewMode {
        let shown: Vec<ViewMode> = self.shown().into_iter().map(|slot| self.mode(slot)).collect();
        let same_view = |a: ViewMode, b: ViewMode| match (a.view_index(), b.view_index()) {
            (None, None) => true,
            (a, b) => a == b,
        };
        let own = self.mode(opened);
        if !shown.iter().any(|mode| same_view(*mode, own)) {
            return own;
        }
        [ViewMode::Shaded, ViewMode::Top, ViewMode::Front, ViewMode::Side]
            .into_iter()
            .find(|choice| !shown.iter().any(|mode| same_view(*mode, *choice)))
            .unwrap_or(own)
    }

    /// Closes the viewport `slot`, whose neighbour takes its room. The last viewport stays.
    /// Returns whether it was closed.
    pub fn close(&mut self, slot: usize) -> bool {
        if !self.is_shown(slot) {
            return false;
        }
        let panes = std::mem::replace(&mut self.panes, Pane::Slot(slot));
        match panes.without(slot) {
            Some(rest) => {
                self.panes = rest;
                true
            }
            None => false,
        }
    }

    /// Makes two shown viewports change places.
    pub fn swap(&mut self, a: usize, b: usize) -> bool {
        if a == b || !self.is_shown(a) || !self.is_shown(b) {
            return false;
        }
        const HELD: usize = usize::MAX;
        for (from, to) in [(a, HELD), (b, a), (HELD, b)] {
            if let Some(leaf) = self.panes.leaf_mut(from) {
                *leaf = Pane::Slot(to);
            }
        }
        true
    }

    /// Takes the viewport `slot` out of its place and puts it against `edge` of the
    /// viewport `target`, which gives up half its room.
    pub fn dock(&mut self, slot: usize, target: usize, edge: Edge) -> bool {
        if slot == target || !self.is_shown(target) || !self.close(slot) {
            return false;
        }
        let Some(leaf) = self.panes.leaf_mut(target) else {
            return false;
        };
        let (axis, docked_first) = edge.division();
        let (first, second) = if docked_first { (slot, target) } else { (target, slot) };
        *leaf = Pane::split(axis, 0.5, Pane::Slot(first), Pane::Slot(second));
        true
    }

    /// Arranges the viewports as `preset` does. The viewport `lead` takes the first and
    /// largest place, the other shown viewports follow in the order they are in now, and
    /// closed ones fill the places left.
    pub fn arrange(&mut self, preset: LayoutPreset, lead: usize) {
        let mut order: Vec<usize> = Vec::with_capacity(SLOTS);
        let shown = self.shown();
        let lead = if shown.contains(&lead) { lead } else { shown.first().copied().unwrap_or(0) };
        for slot in std::iter::once(lead).chain(shown).chain(0..SLOTS) {
            if slot < SLOTS && !order.contains(&slot) {
                order.push(slot);
            }
        }
        let slots = [order[0], order[1], order[2], order[3]];
        let was_shown = self.shown();
        self.panes = preset.panes(slots);
        for slot in self.shown() {
            if !was_shown.contains(&slot) {
                let others = Self {
                    modes: self.modes,
                    panes: self.panes.clone().without(slot).unwrap_or(Pane::Slot(slot)),
                };
                self.modes[slot] = others.spare_mode(slot);
            }
        }
    }
}

/// A share a division can use: within [`SHARES`], and a half when it is no number.
fn clean_share(share: f32) -> f32 {
    if share.is_finite() {
        share.clamp(*SHARES.start(), *SHARES.end())
    } else {
        0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1000.0, 800.0));
    const GAP: f32 = 4.0;

    #[test]
    fn the_default_layout_is_hammers_four_views() {
        let layout = ViewportLayout::default();
        let rects = layout.rects(AREA, GAP).map(Option::unwrap);
        assert_eq!(rects[0], Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(498.0, 398.0)));
        assert_eq!(rects[1], Rect::from_min_max(Pos2::new(502.0, 0.0), Pos2::new(1000.0, 398.0)));
        assert_eq!(rects[2], Rect::from_min_max(Pos2::new(0.0, 402.0), Pos2::new(498.0, 800.0)));
        assert_eq!(rects[3], Rect::from_min_max(Pos2::new(502.0, 402.0), Pos2::new(1000.0, 800.0)));
        assert_eq!(layout.splitters(AREA, GAP).len(), 3);
    }

    #[test]
    fn closing_and_splitting_viewports_keeps_the_rest_in_place() {
        let mut layout = ViewportLayout::default();
        assert!(layout.close(1));
        assert_eq!(layout.shown(), vec![0, 2, 3]);
        let rects = layout.rects(AREA, GAP);
        assert_eq!(rects[1], None);
        assert_eq!(rects[3].unwrap().min.y, 0.0);
        assert!(layout.close(0) && layout.close(2));
        assert!(!layout.close(3), "the last viewport stays");
        assert_eq!(layout.rects(AREA, GAP)[3], Some(AREA));

        assert_eq!(layout.split(3, SplitAxis::Rows), Some(0));
        assert_eq!(layout.shown(), vec![3, 0]);
        assert_eq!(layout.mode(0), ViewMode::Shaded);
        assert_eq!(layout.split(0, SplitAxis::Columns), Some(1));
        assert_eq!(layout.split(1, SplitAxis::Columns), Some(2));
        assert_eq!(layout.split(2, SplitAxis::Columns), None, "all four are shown");
    }

    #[test]
    fn a_viewport_opened_beside_its_own_view_shows_a_missing_one() {
        let mut layout = ViewportLayout::default();
        layout.close(1);
        layout.set_mode(1, ViewMode::Front);
        assert_eq!(layout.split(0, SplitAxis::Columns), Some(1));
        assert_eq!(layout.mode(1), ViewMode::Top);
    }

    #[test]
    fn viewports_swap_and_dock() {
        let mut layout = ViewportLayout::default();
        assert!(layout.swap(0, 3));
        assert_eq!(layout.shown(), vec![3, 2, 1, 0]);
        assert!(!layout.swap(0, 0));

        assert!(layout.dock(0, 3, Edge::Left));
        assert_eq!(layout.shown(), vec![0, 3, 2, 1]);
        let rects = layout.rects(AREA, GAP).map(Option::unwrap);
        assert!(rects[0].max.x < rects[3].min.x && rects[0].min.y == rects[3].min.y);
        assert_eq!(rects[1].height(), 800.0, "the side view got the whole right column");
        assert!(!layout.dock(0, 0, Edge::Top));
    }

    #[test]
    fn lines_move_and_stay_clear_of_the_edges() {
        let mut layout = ViewportLayout::default();
        let splitters = layout.splitters(AREA, GAP);
        let columns = splitters.iter().find(|splitter| splitter.axis == SplitAxis::Columns).unwrap();
        layout.set_line(columns, 700.0);
        assert_eq!(layout.rects(AREA, GAP)[0].unwrap().max.x, 698.0);
        layout.set_line(columns, 0.0);
        assert_eq!(layout.rects(AREA, GAP)[0].unwrap().width(), MIN_VIEWPORT_SIZE);
        layout.even_out();
        assert_eq!(layout, ViewportLayout::default());
    }

    #[test]
    fn presets_keep_the_lead_viewport_first() {
        let mut layout = ViewportLayout::default();
        layout.arrange(LayoutPreset::One, 2);
        assert_eq!(layout.shown(), vec![2]);
        layout.arrange(LayoutPreset::LargeLeft, 2);
        assert_eq!(layout.shown(), vec![2, 0, 1]);
        assert_eq!(layout.rects(AREA, GAP)[2].unwrap().height(), 800.0);
        layout.arrange(LayoutPreset::Four, 0);
        assert_eq!(layout.shown().len(), 4);
        let counts = [4, 3, 3, 2, 2, 1];
        for (preset, count) in LayoutPreset::ALL.into_iter().zip(counts) {
            layout.arrange(preset, 0);
            assert_eq!(layout.shown().len(), count, "{}", preset.label());
        }
    }

    #[test]
    fn a_broken_layout_falls_back_to_the_default() {
        let twice = ViewportLayout {
            modes: [ViewMode::Top; SLOTS],
            panes: Pane::split(SplitAxis::Rows, f32::NAN, Pane::Slot(1), Pane::Slot(1)),
        };
        let fixed = twice.sanitized();
        assert_eq!(fixed.panes, ViewportLayout::default().panes);
        assert_eq!(fixed.modes, [ViewMode::Top; SLOTS]);

        let beyond = ViewportLayout {
            panes: Pane::Slot(7),
            ..ViewportLayout::default()
        };
        assert_eq!(beyond.sanitized(), ViewportLayout::default());

        let wild = ViewportLayout {
            panes: Pane::split(SplitAxis::Rows, 4.0, Pane::Slot(0), Pane::Slot(2)),
            ..ViewportLayout::default()
        };
        assert_eq!(wild.sanitized().splitters(AREA, GAP)[0].at, 800.0 - MIN_VIEWPORT_SIZE - 2.0);
    }

    #[test]
    fn a_layout_survives_being_saved() {
        let mut layout = ViewportLayout::default();
        layout.close(2);
        layout.set_mode(0, ViewMode::Lighting);
        let text = serde_json::to_string(&layout).unwrap();
        assert_eq!(
            text,
            r#"{"modes":["lighting","top","front","side"],"panes":["columns",0.5,0,["rows",0.5,1,3]]}"#
        );
        assert_eq!(serde_json::from_str::<ViewportLayout>(&text).unwrap(), layout);
    }
}
