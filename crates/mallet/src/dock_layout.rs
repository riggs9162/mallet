//! Where the panes of the object panel sit.
//!
//! The object panel is made of panes: Selection, Texture, Transform, New objects and
//! VisGroups. A [`DockLayout`] says where each one is. The window has a dock on its left
//! and one on its right, and each dock is a stack of [`TabGroup`]s from top to bottom. A
//! group holds one pane, or several that share its place as tabs. A group can also float
//! over the window in a window of its own, and a pane can be hidden.
//!
//! Mallet starts with every pane in a group of its own in the right dock, which looks as
//! the object panel always did.

use serde::{Deserialize, Serialize};

use crate::config::{DEFAULT_SIDE_PANEL_WIDTH, SIDE_PANEL_WIDTHS};

/// A pane of the object panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockPane {
    Selection,
    Texture,
    Transform,
    NewObjects,
    Visgroups,
    /// A pane this version does not have, read from settings a newer one wrote. It is
    /// dropped as the settings load, so they still open.
    #[serde(other)]
    Unknown,
}

impl DockPane {
    /// Every pane, in the order the object panel starts with.
    pub const ALL: [DockPane; 5] = [
        Self::Selection,
        Self::Texture,
        Self::Transform,
        Self::NewObjects,
        Self::Visgroups,
    ];

    /// The pane's name on its tab and in menus.
    pub fn label(self) -> &'static str {
        match self {
            Self::Selection => "Selection",
            Self::Texture => "Texture",
            Self::Transform => "Transform",
            Self::NewObjects => "New objects",
            Self::Visgroups => "VisGroups",
            Self::Unknown => "",
        }
    }
}

/// A side of the window with a dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockSide {
    Left,
    Right,
}

impl DockSide {
    pub const BOTH: [DockSide; 2] = [Self::Left, Self::Right];

    /// The side's name in menus and Mallet Options.
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }
}

/// Where a pane is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanePlace {
    Docked(DockSide),
    Floating,
    Hidden,
}

impl PanePlace {
    pub const ALL: [PanePlace; 4] = [
        Self::Docked(DockSide::Left),
        Self::Docked(DockSide::Right),
        Self::Floating,
        Self::Hidden,
    ];

    /// The place's name in menus and Mallet Options.
    pub fn label(self) -> &'static str {
        match self {
            Self::Docked(side) => side.label(),
            Self::Floating => "Floating",
            Self::Hidden => "Hidden",
        }
    }
}

/// Panes that share one place. The first is on show unless another tab was picked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabGroup {
    /// A number no other group has had, which names the group's window while it floats and
    /// keeps whether it is folded. A number is never given out twice, so a new floating
    /// window never takes over the place an old one was left in.
    pub id: u32,
    pub tabs: Vec<DockPane>,
    /// Which of the tabs is on show.
    pub shown: usize,
}

impl TabGroup {
    fn single(id: u32, pane: DockPane) -> Self {
        Self {
            id,
            tabs: vec![pane],
            shown: 0,
        }
    }

    /// The pane on show.
    pub fn shown_pane(&self) -> Option<DockPane> {
        self.tabs.get(self.shown).or(self.tabs.first()).copied()
    }
}

/// Where every pane of the object panel is, and how wide the two docks are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockLayout {
    /// The groups of the left dock, from top to bottom.
    pub left: Vec<TabGroup>,
    /// The groups of the right dock, from top to bottom.
    pub right: Vec<TabGroup>,
    /// The groups floating over the window, each in a window of its own.
    pub floating: Vec<TabGroup>,
    /// The panes that are not shown.
    pub hidden: Vec<DockPane>,
    /// Width of the left dock, in points.
    pub left_width: f32,
    /// Width of the right dock, in points.
    pub right_width: f32,
    /// The number the next new group gets.
    pub next_id: u32,
}

impl Default for DockLayout {
    fn default() -> Self {
        Self::starting(1)
    }
}

impl DockLayout {
    /// The layout Mallet starts with, its groups numbered from `first_id`.
    fn starting(first_id: u32) -> Self {
        let first_id = first_id.max(1);
        let right: Vec<TabGroup> = DockPane::ALL
            .into_iter()
            .zip(first_id..)
            .map(|(pane, id)| TabGroup::single(id, pane))
            .collect();
        Self {
            left: Vec::new(),
            next_id: first_id + right.len() as u32,
            right,
            floating: Vec::new(),
            hidden: Vec::new(),
            left_width: DEFAULT_SIDE_PANEL_WIDTH,
            right_width: DEFAULT_SIDE_PANEL_WIDTH,
        }
    }

    /// Puts every pane back where Mallet starts with it and gives the docks their starting
    /// widths. The groups get new numbers, so they are unfolded and no floating window
    /// comes back where an earlier one was left.
    pub fn reset(&mut self) {
        *self = Self::starting(self.next_id);
    }

    /// The groups of a dock, from top to bottom.
    pub fn groups(&self, side: DockSide) -> &[TabGroup] {
        match side {
            DockSide::Left => &self.left,
            DockSide::Right => &self.right,
        }
    }

    fn groups_mut(&mut self, side: DockSide) -> &mut Vec<TabGroup> {
        match side {
            DockSide::Left => &mut self.left,
            DockSide::Right => &mut self.right,
        }
    }

    fn all_groups(&self) -> impl Iterator<Item = &TabGroup> {
        self.left.iter().chain(&self.right).chain(&self.floating)
    }

    fn group(&self, id: u32) -> Option<&TabGroup> {
        self.all_groups().find(|group| group.id == id)
    }

    fn group_mut(&mut self, id: u32) -> Option<&mut TabGroup> {
        self.left
            .iter_mut()
            .chain(&mut self.right)
            .chain(&mut self.floating)
            .find(|group| group.id == id)
    }

    /// The group a pane is in, unless it is hidden.
    fn group_of(&self, pane: DockPane) -> Option<&TabGroup> {
        self.all_groups().find(|group| group.tabs.contains(&pane))
    }

    /// Where a pane is.
    pub fn place_of(&self, pane: DockPane) -> PanePlace {
        let holds = |groups: &[TabGroup]| groups.iter().any(|group| group.tabs.contains(&pane));
        if holds(&self.left) {
            PanePlace::Docked(DockSide::Left)
        } else if holds(&self.right) {
            PanePlace::Docked(DockSide::Right)
        } else if holds(&self.floating) {
            PanePlace::Floating
        } else {
            PanePlace::Hidden
        }
    }

    /// The width of a dock, kept within [`SIDE_PANEL_WIDTHS`].
    pub fn width(&self, side: DockSide) -> f32 {
        clean_width(match side {
            DockSide::Left => self.left_width,
            DockSide::Right => self.right_width,
        })
    }

    /// Sets the width of a dock, kept within [`SIDE_PANEL_WIDTHS`].
    pub fn set_width(&mut self, side: DockSide, width: f32) {
        let width = clean_width(width);
        match side {
            DockSide::Left => self.left_width = width,
            DockSide::Right => self.right_width = width,
        }
    }

    fn new_id(&mut self) -> u32 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    /// Takes a pane out of wherever it is. A group left without panes goes with it.
    fn take(&mut self, pane: DockPane) {
        for groups in [&mut self.left, &mut self.right, &mut self.floating] {
            for group in groups.iter_mut() {
                if let Some(at) = group.tabs.iter().position(|tab| *tab == pane) {
                    group.tabs.remove(at);
                    if group.shown > at || group.shown >= group.tabs.len() {
                        group.shown = group.shown.saturating_sub(1);
                    }
                }
            }
            groups.retain(|group| !group.tabs.is_empty());
        }
        self.hidden.retain(|hidden| *hidden != pane);
    }

    /// Makes a pane a tab of a group, before the tab at `index`, and shows it. Within its
    /// own group this moves the tab. Returns whether anything changed.
    pub fn tab_into(&mut self, pane: DockPane, group: u32, index: usize) -> bool {
        let Some(target) = self.group(group) else {
            return false;
        };
        let own = target.tabs.iter().position(|tab| *tab == pane);
        let index = match own {
            Some(at) if at < index => index - 1,
            _ => index,
        };
        if own == Some(index.min(target.tabs.len().saturating_sub(1))) {
            return false;
        }
        self.take(pane);
        let Some(target) = self.group_mut(group) else {
            return false;
        };
        let index = index.min(target.tabs.len());
        target.tabs.insert(index, pane);
        target.shown = index;
        true
    }

    /// Gives a pane a group of its own in a dock, above the group `before`, or at the
    /// bottom of the dock without one. Returns whether anything changed.
    pub fn stack(&mut self, pane: DockPane, side: DockSide, before: Option<u32>) -> bool {
        let own = self.group_of(pane).filter(|group| group.tabs.len() == 1).map(|group| group.id);
        if let Some(own) = own {
            let groups = self.groups(side);
            if let Some(at) = groups.iter().position(|group| group.id == own) {
                let next = groups.get(at + 1).map(|group| group.id);
                if before == Some(own) || before == next {
                    return false;
                }
            }
        }
        self.take(pane);
        let id = own.unwrap_or_else(|| self.new_id());
        let groups = self.groups_mut(side);
        let at = before
            .and_then(|before| groups.iter().position(|group| group.id == before))
            .unwrap_or(groups.len());
        groups.insert(at, TabGroup::single(id, pane));
        true
    }

    /// Lets a pane float over the window in a new group of its own, and returns the
    /// group's number.
    pub fn float(&mut self, pane: DockPane) -> u32 {
        self.take(pane);
        let id = self.new_id();
        self.floating.push(TabGroup::single(id, pane));
        id
    }

    /// Hides a pane.
    pub fn hide(&mut self, pane: DockPane) {
        self.take(pane);
        self.hidden.push(pane);
    }

    /// Shows a pane's tab in its group.
    pub fn show_tab(&mut self, pane: DockPane) {
        let group = self
            .left
            .iter_mut()
            .chain(&mut self.right)
            .chain(&mut self.floating)
            .find(|group| group.tabs.contains(&pane));
        if let Some(group) = group {
            group.shown = group.tabs.iter().position(|tab| *tab == pane).unwrap_or(0);
        }
    }

    /// Moves a pane to a place picked from a menu: the bottom of a dock, a floating group
    /// of its own, or hidden. Returns the number of the new floating group, if it made one.
    pub fn put(&mut self, pane: DockPane, place: PanePlace) -> Option<u32> {
        if self.place_of(pane) == place {
            return None;
        }
        match place {
            PanePlace::Docked(side) => {
                self.stack(pane, side, None);
                None
            }
            PanePlace::Floating => Some(self.float(pane)),
            PanePlace::Hidden => {
                self.hide(pane);
                None
            }
        }
    }

    /// Moves every pane of the right dock to the left one, for settings that had the whole
    /// object panel on the left.
    pub fn move_all_left(&mut self) {
        let moved = std::mem::take(&mut self.right);
        self.left.extend(moved);
    }

    /// Hides every pane, for settings that had the whole object panel hidden.
    pub fn hide_all(&mut self) {
        for pane in DockPane::ALL {
            if self.place_of(pane) != PanePlace::Hidden {
                self.hide(pane);
            }
        }
    }

    /// This layout in a state Mallet can show: every pane it knows is in exactly one
    /// place, no group is empty, every group has a number of its own and the widths are
    /// in range. A pane the layout does not mention, such as one a later version adds,
    /// gets a group of its own at the bottom of the right dock.
    pub fn sanitized(mut self) -> Self {
        let mut seen: Vec<DockPane> = Vec::new();
        let mut first = |pane: &DockPane| {
            let keep = *pane != DockPane::Unknown && !seen.contains(pane);
            if keep {
                seen.push(*pane);
            }
            keep
        };
        for groups in [&mut self.left, &mut self.right, &mut self.floating] {
            for group in groups.iter_mut() {
                group.tabs.retain(&mut first);
                group.shown = group.shown.min(group.tabs.len().saturating_sub(1));
            }
            groups.retain(|group| !group.tabs.is_empty());
        }
        self.hidden.retain(&mut first);
        for pane in DockPane::ALL {
            if !seen.contains(&pane) {
                self.right.push(TabGroup::single(0, pane));
            }
        }
        let highest = self.all_groups().map(|group| group.id).max().unwrap_or(0);
        let mut next_id = self.next_id.max(highest + 1).max(1);
        let mut ids: Vec<u32> = Vec::new();
        for group in self.left.iter_mut().chain(&mut self.right).chain(&mut self.floating) {
            if group.id == 0 || ids.contains(&group.id) {
                group.id = next_id;
                next_id += 1;
            }
            ids.push(group.id);
        }
        self.next_id = next_id;
        self.left_width = clean_width(self.left_width);
        self.right_width = clean_width(self.right_width);
        self
    }
}

/// A width a dock can have: within [`SIDE_PANEL_WIDTHS`], and the starting width when it
/// is no number.
fn clean_width(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(*SIDE_PANEL_WIDTHS.start(), *SIDE_PANEL_WIDTHS.end())
    } else {
        DEFAULT_SIDE_PANEL_WIDTH
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DockPane::{NewObjects, Selection, Texture, Transform, Visgroups};

    fn tabs(groups: &[TabGroup]) -> Vec<Vec<DockPane>> {
        groups.iter().map(|group| group.tabs.clone()).collect()
    }

    #[test]
    fn mallet_starts_with_every_pane_stacked_on_the_right() {
        let layout = DockLayout::default();
        assert!(layout.left.is_empty() && layout.floating.is_empty() && layout.hidden.is_empty());
        assert_eq!(
            tabs(&layout.right),
            [[Selection], [Texture], [Transform], [NewObjects], [Visgroups]]
        );
        assert_eq!(layout.clone().sanitized(), layout);
    }

    #[test]
    fn panes_become_tabs_and_move_within_their_group() {
        let mut layout = DockLayout::default();
        let texture = layout.right[1].id;
        assert!(layout.tab_into(Selection, texture, 1));
        assert_eq!(tabs(&layout.right), [vec![Texture, Selection], vec![Transform], vec![NewObjects], vec![Visgroups]]);
        assert_eq!(layout.right[0].shown_pane(), Some(Selection));

        assert!(layout.tab_into(Selection, texture, 0));
        assert_eq!(layout.right[0].tabs, [Selection, Texture]);
        assert!(!layout.tab_into(Selection, texture, 0), "it is there already");
        assert!(!layout.tab_into(Selection, texture, 1), "before the next tab is where it is");

        layout.show_tab(Texture);
        assert_eq!(layout.right[0].shown_pane(), Some(Texture));
        assert!(!layout.tab_into(Transform, 999, 0));
    }

    #[test]
    fn panes_stack_in_either_dock() {
        let mut layout = DockLayout::default();
        let [selection, texture, transform] = [layout.right[0].id, layout.right[1].id, layout.right[2].id];
        assert!(!layout.stack(Texture, DockSide::Right, Some(texture)), "above itself");
        assert!(!layout.stack(Texture, DockSide::Right, Some(transform)), "above its neighbour below");
        assert!(layout.stack(Texture, DockSide::Right, Some(selection)));
        assert_eq!(layout.right[0].tabs, [Texture]);
        assert_eq!(layout.right[0].id, texture, "a pane alone in its group keeps the group");

        assert!(layout.stack(Visgroups, DockSide::Left, None));
        assert!(layout.stack(Selection, DockSide::Left, None));
        assert_eq!(tabs(&layout.left), [[Visgroups], [Selection]]);
        assert_eq!(layout.place_of(Selection), PanePlace::Docked(DockSide::Left));
        assert_eq!(tabs(&layout.right), [[Texture], [Transform], [NewObjects]]);
    }

    #[test]
    fn floating_groups_never_reuse_a_number() {
        let mut layout = DockLayout::default();
        let first = layout.float(Transform);
        assert_eq!(layout.place_of(Transform), PanePlace::Floating);
        assert!(layout.tab_into(Texture, first, 1));
        assert_eq!(layout.floating[0].tabs, [Transform, Texture]);

        assert_eq!(layout.put(Transform, PanePlace::Docked(DockSide::Right)), None);
        assert_eq!(layout.put(Texture, PanePlace::Hidden), None);
        assert!(layout.floating.is_empty());
        assert_eq!(layout.hidden, [Texture]);

        let second = layout.put(Texture, PanePlace::Floating).unwrap();
        assert!(second > first);
        layout.reset();
        assert_eq!(tabs(&layout.right).len(), 5);
        assert!(layout.float(Selection) > second, "also after a reset");
    }

    #[test]
    fn a_broken_layout_is_put_right() {
        let broken = DockLayout {
            left: vec![
                TabGroup {
                    id: 4,
                    tabs: vec![Texture, Texture, DockPane::Unknown],
                    shown: 9,
                },
                TabGroup::default(),
            ],
            right: vec![TabGroup::single(4, Texture), TabGroup::single(0, Selection)],
            floating: Vec::new(),
            hidden: vec![Selection, Transform],
            left_width: f32::NAN,
            right_width: 9000.0,
            next_id: 2,
        };
        let fixed = broken.sanitized();
        assert_eq!(tabs(&fixed.left), [[Texture]]);
        assert_eq!(fixed.left[0].shown, 0);
        assert_eq!(tabs(&fixed.right), [[Selection], [NewObjects], [Visgroups]]);
        assert_eq!(fixed.hidden, [Transform]);
        let mut ids: Vec<u32> = fixed.all_groups().map(|group| group.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 4);
        assert!(ids.iter().all(|id| *id > 0 && *id < fixed.next_id));
        assert_eq!((fixed.left_width, fixed.right_width), (DEFAULT_SIDE_PANEL_WIDTH, 720.0));
    }

    #[test]
    fn a_layout_survives_being_saved_and_a_pane_from_a_later_version() {
        let mut layout = DockLayout::default();
        layout.float(Visgroups);
        layout.hide(Texture);
        let text = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<DockLayout>(&text).unwrap(), layout);

        let later = r#"{ "right": [{ "id": 1, "tabs": ["selection", "outliner"] }], "hidden": ["texture"] }"#;
        let read = serde_json::from_str::<DockLayout>(later).unwrap().sanitized();
        assert_eq!(read.right[0].tabs, [Selection]);
        assert_eq!(read.place_of(Texture), PanePlace::Hidden);
        assert_eq!(read.place_of(Transform), PanePlace::Docked(DockSide::Right));
    }

    #[test]
    fn the_old_object_panel_places_carry_over() {
        let mut left = DockLayout::default();
        left.move_all_left();
        assert_eq!(left.left.len(), 5);
        assert!(left.right.is_empty());

        let mut hidden = DockLayout::default();
        hidden.hide_all();
        assert_eq!(hidden.hidden, DockPane::ALL);
        assert!(hidden.right.is_empty());
    }
}
