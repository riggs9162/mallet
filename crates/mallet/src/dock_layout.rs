//! Where the panes of the window sit: the parts of the object panel and the tool
//! dialogs.
//!
//! The object panel is made of parts: Selection, Texture, Transform, New objects and
//! VisGroups. The dialogs are panes too: the tool dialogs, such as Object Properties,
//! Entity Report and the browsers, and the questions and forms, such as Make Hollow, Paste
//! Special and Mallet Options. A [`DockLayout`] says where each pane is. The window has a dock on its
//! left, one on its right and one along its bottom, and each dock is a row of
//! [`TabGroup`]s: from top to bottom at the sides, from left to right along the bottom. A
//! group holds one pane, or several that share its place as tabs. A group can also float
//! over the window in a window of its own.
//!
//! A part of the object panel that is in no group is listed as hidden. A dialog that is
//! in no group has its own window, as dialogs always had, and whether it shows at all is
//! the dialog's own business: a docked dialog takes room only while it is open.
//!
//! Mallet starts with every part of the object panel in a group of its own in the right
//! dock, which looks as the object panel always did, and with every dialog in its own
//! window.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{DEFAULT_SIDE_PANEL_WIDTH, SIDE_PANEL_WIDTHS};

/// Height the bottom dock starts at, in points.
pub const DEFAULT_BOTTOM_HEIGHT: f32 = 320.0;
/// Lowest and tallest the bottom dock can be dragged, in points.
pub const BOTTOM_HEIGHTS: std::ops::RangeInclusive<f32> = 140.0..=900.0;
/// Lowest and tallest the box of a dialog in a side dock can be dragged, in points.
pub const PANE_HEIGHTS: std::ops::RangeInclusive<f32> = 120.0..=1600.0;

/// A pane: a part of the object panel, or a tool dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockPane {
    Selection,
    Texture,
    Transform,
    NewObjects,
    Visgroups,
    Properties,
    FaceEdit,
    EntityReport,
    Problems,
    Logic,
    Cordons,
    Leak,
    EditVisgroups,
    Propper,
    Compile,
    Textures,
    Models,
    Sounds,
    Soundscapes,
    Skies,
    Instances,
    Particles,
    Multiplayer,
    GoToBrush,
    GoToCoordinates,
    MapInformation,
    MergeBrushes,
    MakeHollow,
    Arch,
    MoveToVisgroup,
    AtlasPreview,
    CloseUnsaved,
    Update,
    Recovery,
    QuitUnsaved,
    ChangedOnDisk,
    PasteSpecial,
    TieToEntity,
    About,
    ReplaceTextures,
    RunMap,
    TransformDialog,
    MergeVertices,
    Options,
    /// A pane this version does not have, read from settings a newer one wrote. It is
    /// dropped as the settings load, so they still open.
    #[serde(other)]
    Unknown,
}

impl DockPane {
    /// The parts of the object panel, in the order it starts with.
    pub const ALL: [DockPane; 5] = [
        Self::Selection,
        Self::Texture,
        Self::Transform,
        Self::NewObjects,
        Self::Visgroups,
    ];

    /// The dialogs, all of which can be docked, in the order menus list them: the tool
    /// dialogs first, then the ones that inform or take a few settings, then the questions.
    pub const DIALOGS: [DockPane; 39] = [
        Self::Properties,
        Self::FaceEdit,
        Self::EntityReport,
        Self::Problems,
        Self::Logic,
        Self::Cordons,
        Self::Leak,
        Self::EditVisgroups,
        Self::Propper,
        Self::Compile,
        Self::Textures,
        Self::Models,
        Self::Sounds,
        Self::Soundscapes,
        Self::Skies,
        Self::Instances,
        Self::Particles,
        Self::Multiplayer,
        Self::Options,
        Self::TransformDialog,
        Self::PasteSpecial,
        Self::ReplaceTextures,
        Self::MapInformation,
        Self::AtlasPreview,
        Self::Update,
        Self::About,
        Self::RunMap,
        Self::GoToBrush,
        Self::GoToCoordinates,
        Self::MakeHollow,
        Self::Arch,
        Self::MergeBrushes,
        Self::MergeVertices,
        Self::MoveToVisgroup,
        Self::TieToEntity,
        Self::CloseUnsaved,
        Self::QuitUnsaved,
        Self::ChangedOnDisk,
        Self::Recovery,
    ];

    /// The pane's name on its tab and in menus.
    pub fn label(self) -> &'static str {
        match self {
            Self::Selection => "Selection",
            Self::Texture => "Texture",
            Self::Transform => "Transform",
            Self::NewObjects => "New objects",
            Self::Visgroups => "VisGroups",
            Self::Properties => "Object Properties",
            Self::FaceEdit => "Face Edit",
            Self::EntityReport => "Entity Report",
            Self::Problems => "Check for Problems",
            Self::Logic => "Map Logic",
            Self::Cordons => "Cordons",
            Self::Leak => "Leak",
            Self::EditVisgroups => "Edit VisGroups",
            Self::Propper => "Propper",
            Self::Compile => "Compile",
            Self::Textures => "Textures",
            Self::Models => "Models",
            Self::Sounds => "Sounds",
            Self::Soundscapes => "Soundscapes",
            Self::Skies => "Skies",
            Self::Instances => "Instances",
            Self::Particles => "Particles",
            Self::Multiplayer => "Multiplayer",
            Self::GoToBrush => "Go to Brush Number",
            Self::GoToCoordinates => "Go to Coordinates",
            Self::MapInformation => "Map Information",
            Self::MergeBrushes => "Merge Brushes",
            Self::MakeHollow => "Make Hollow",
            Self::Arch => "Arch Properties",
            Self::MoveToVisgroup => "Move Selection to VisGroup",
            Self::AtlasPreview => "Atlas preview",
            Self::CloseUnsaved => "Unsaved changes on close",
            Self::Update => "Update Mallet",
            Self::Recovery => "Restore unsaved maps",
            Self::QuitUnsaved => "Unsaved changes on exit",
            Self::ChangedOnDisk => "Map changed on disk",
            Self::PasteSpecial => "Paste Special",
            Self::TieToEntity => "Tie to Entity",
            Self::About => "About Mallet",
            Self::ReplaceTextures => "Replace Textures",
            Self::RunMap => "Run Map",
            Self::TransformDialog => "Transform Dialog",
            Self::MergeVertices => "Merge vertices",
            Self::Options => "Mallet Options",
            Self::Unknown => "",
        }
    }

    /// Whether the pane is a dialog rather than a part of the object panel.
    pub fn is_dialog(self) -> bool {
        Self::DIALOGS.contains(&self)
    }

    /// Whether the pane is one of the seven browsers, whose title says what a pick is for.
    pub fn is_browser(self) -> bool {
        matches!(
            self,
            Self::Textures
                | Self::Models
                | Self::Sounds
                | Self::Soundscapes
                | Self::Skies
                | Self::Instances
                | Self::Particles
        )
    }

    /// Whether the pane needs more width than a side dock has, so it docks only along the
    /// bottom of the window: Compile, Mallet Options and the browsers, which lay their
    /// contents out in columns.
    pub fn is_wide(self) -> bool {
        self.is_browser() || matches!(self, Self::Compile | Self::Options)
    }

    /// Whether the dialog's window has a cross that closes it, which its tab then has
    /// too. The others close through their own buttons, or with what they show.
    pub fn has_cross(self) -> bool {
        self.is_browser()
            || matches!(
                self,
                Self::Properties
                    | Self::Multiplayer
                    | Self::FaceEdit
                    | Self::EntityReport
                    | Self::Problems
                    | Self::Logic
                    | Self::Cordons
                    | Self::EditVisgroups
                    | Self::Propper
                    | Self::Compile
                    | Self::MapInformation
                    | Self::AtlasPreview
                    | Self::Update
                    | Self::PasteSpecial
                    | Self::About
                    | Self::ReplaceTextures
                    | Self::TransformDialog
                    | Self::Options
            )
    }

    /// Whether the dialog is a question that waits for an answer, such as Make Hollow or
    /// the one about unsaved changes. While one is open it stays in front of its group,
    /// so it cannot be lost behind another tab.
    pub fn is_question(self) -> bool {
        self.is_dialog() && !self.has_cross() && self != Self::Leak
    }

    /// How much a question presses, which decides the one in front when a group holds
    /// several open ones: quitting first, then closing a tab, then a map that changed on
    /// disk, then the maps to restore, then the rest. Nothing else presses at all.
    pub fn urgency(self) -> u8 {
        match self {
            Self::QuitUnsaved => 5,
            Self::CloseUnsaved => 4,
            Self::ChangedOnDisk => 3,
            Self::Recovery => 2,
            _ => u8::from(self.is_question()),
        }
    }

    /// Whether the dialog's own window opens in the middle of the Mallet window each
    /// time, as the questions do. It can be dragged from there, which is how it is docked.
    pub fn opens_centred(self) -> bool {
        self.is_question() || matches!(self, Self::Update | Self::About)
    }

    /// The dialogs as the Panels menu lists them, a submenu for each kind: the tool
    /// dialogs, the ones that inform or take a few settings, and the questions.
    pub fn dialog_menus() -> [(&'static str, &'static [DockPane]); 3] {
        const DIALOGS: &[DockPane; 39] = &DockPane::DIALOGS;
        [("Tool dialogs", &DIALOGS[..18]), ("Other dialogs", &DIALOGS[18..26]), ("Questions", &DIALOGS[26..])]
    }

    /// Whether the pane's contents fill whatever room they are given, as a resizable
    /// dialog's do, rather than take the room they need. In a side dock such a pane gets a
    /// box of a height of its own.
    pub fn fills(self) -> bool {
        self.is_wide() || matches!(self, Self::Properties | Self::EntityReport | Self::Logic)
    }

    /// The least width the pane's contents need, in points. A side dock showing the pane
    /// is at least this wide. The parts of the object panel and the small dialogs have
    /// none: their rows wrap, and a row that does not is measured when it is cut off.
    pub fn min_width(self) -> f32 {
        match self {
            Self::Logic => 530.0,
            Self::Properties => 470.0,
            Self::Propper => 460.0,
            Self::FaceEdit => 446.0,
            Self::EntityReport => 440.0,
            Self::Problems => 420.0,
            Self::EditVisgroups => 360.0,
            Self::Cordons => 350.0,
            Self::Leak => 330.0,
            Self::Multiplayer => 264.0,
            _ => 0.0,
        }
    }

    /// The places the pane can be put from a menu. A dialog has its own window where a
    /// part of the object panel can float or be hidden, and a wide pane docks only along
    /// the bottom.
    pub fn places(self) -> Vec<PanePlace> {
        let mut places: Vec<PanePlace> = DockSide::ALL
            .into_iter()
            .filter(|side| self.docks_at(*side))
            .map(PanePlace::Docked)
            .collect();
        places.push(PanePlace::Floating);
        if !self.is_dialog() {
            places.push(PanePlace::Hidden);
        }
        places
    }

    /// Whether the pane can be docked on a side of the window.
    pub fn docks_at(self, side: DockSide) -> bool {
        side == DockSide::Bottom || !self.is_wide()
    }
}

/// A side of the window with a dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

impl DockSide {
    /// The two docks that run down the window.
    pub const SIDES: [DockSide; 2] = [Self::Left, Self::Right];
    pub const ALL: [DockSide; 3] = [Self::Left, Self::Right, Self::Bottom];

    /// The side's name in menus and Mallet Options.
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Bottom => "Bottom",
        }
    }
}

/// Where a pane is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanePlace {
    Docked(DockSide),
    /// Floating over the window: a part of the object panel in a floating group, a dialog
    /// in its own window or as a tab of a floating group.
    Floating,
    /// Not shown. Only parts of the object panel are hidden this way; a dialog is closed
    /// instead.
    Hidden,
}

impl PanePlace {
    /// The place's name in menus and Mallet Options, for a pane.
    pub fn label_for(self, pane: DockPane) -> &'static str {
        match self {
            Self::Docked(side) => side.label(),
            Self::Floating if pane.is_dialog() => "Own window",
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

/// Where every pane is, and how large the docks are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockLayout {
    /// The groups of the left dock, from top to bottom.
    pub left: Vec<TabGroup>,
    /// The groups of the right dock, from top to bottom.
    pub right: Vec<TabGroup>,
    /// The groups of the bottom dock, from left to right.
    pub bottom: Vec<TabGroup>,
    /// The groups floating over the window, each in a window of its own.
    pub floating: Vec<TabGroup>,
    /// The parts of the object panel that are not shown.
    pub hidden: Vec<DockPane>,
    /// Width of the left dock, in points.
    pub left_width: f32,
    /// Width of the right dock, in points.
    pub right_width: f32,
    /// Height of the bottom dock, in points.
    pub bottom_height: f32,
    /// The height of the box each dialog that fills its room has in a side dock, in
    /// points, for the ones whose box was dragged to another height.
    pub heights: BTreeMap<DockPane, f32>,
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
            bottom: Vec::new(),
            floating: Vec::new(),
            hidden: Vec::new(),
            left_width: DEFAULT_SIDE_PANEL_WIDTH,
            right_width: DEFAULT_SIDE_PANEL_WIDTH,
            bottom_height: DEFAULT_BOTTOM_HEIGHT,
            heights: BTreeMap::new(),
        }
    }

    /// Puts every pane back where Mallet starts with it, the dialogs in their own windows,
    /// and gives the docks their starting sizes. The groups get new numbers, so they are
    /// unfolded and no floating window comes back where an earlier one was left.
    pub fn reset(&mut self) {
        *self = Self::starting(self.next_id);
    }

    /// The groups of a dock: from top to bottom at the sides, from left to right along
    /// the bottom.
    pub fn groups(&self, side: DockSide) -> &[TabGroup] {
        match side {
            DockSide::Left => &self.left,
            DockSide::Right => &self.right,
            DockSide::Bottom => &self.bottom,
        }
    }

    fn groups_mut(&mut self, side: DockSide) -> &mut Vec<TabGroup> {
        match side {
            DockSide::Left => &mut self.left,
            DockSide::Right => &mut self.right,
            DockSide::Bottom => &mut self.bottom,
        }
    }

    fn all_groups(&self) -> impl Iterator<Item = &TabGroup> {
        self.left
            .iter()
            .chain(&self.right)
            .chain(&self.bottom)
            .chain(&self.floating)
    }

    fn all_groups_mut(&mut self) -> impl Iterator<Item = &mut TabGroup> {
        self.left
            .iter_mut()
            .chain(&mut self.right)
            .chain(&mut self.bottom)
            .chain(&mut self.floating)
    }

    fn group(&self, id: u32) -> Option<&TabGroup> {
        self.all_groups().find(|group| group.id == id)
    }

    fn group_mut(&mut self, id: u32) -> Option<&mut TabGroup> {
        self.all_groups_mut().find(|group| group.id == id)
    }

    /// The dock a group is in, unless it floats.
    fn dock_of_group(&self, id: u32) -> Option<DockSide> {
        DockSide::ALL
            .into_iter()
            .find(|side| self.groups(*side).iter().any(|group| group.id == id))
    }

    /// Whether a pane is in a group: docked, or a tab of a floating one. A dialog that is
    /// not has its own window.
    pub fn is_grouped(&self, pane: DockPane) -> bool {
        self.group_of(pane).is_some()
    }

    /// The group a pane is in, unless it is hidden.
    fn group_of(&self, pane: DockPane) -> Option<&TabGroup> {
        self.all_groups().find(|group| group.tabs.contains(&pane))
    }

    /// Where a pane is. A dialog in no group is floating, in its own window.
    pub fn place_of(&self, pane: DockPane) -> PanePlace {
        let holds = |groups: &[TabGroup]| groups.iter().any(|group| group.tabs.contains(&pane));
        match DockSide::ALL.into_iter().find(|side| holds(self.groups(*side))) {
            Some(side) => PanePlace::Docked(side),
            None if holds(&self.floating) || pane.is_dialog() => PanePlace::Floating,
            None => PanePlace::Hidden,
        }
    }

    /// The size of a dock across the way its groups run: the width of a side dock, kept
    /// within [`SIDE_PANEL_WIDTHS`], or the height of the bottom dock, kept within
    /// [`BOTTOM_HEIGHTS`].
    pub fn size(&self, side: DockSide) -> f32 {
        match side {
            DockSide::Left => clean_width(self.left_width),
            DockSide::Right => clean_width(self.right_width),
            DockSide::Bottom => clean(self.bottom_height, BOTTOM_HEIGHTS, DEFAULT_BOTTOM_HEIGHT),
        }
    }

    /// Sets the size of a dock, kept within its range.
    pub fn set_size(&mut self, side: DockSide, size: f32) {
        match side {
            DockSide::Left => self.left_width = clean_width(size),
            DockSide::Right => self.right_width = clean_width(size),
            DockSide::Bottom => self.bottom_height = clean(size, BOTTOM_HEIGHTS, DEFAULT_BOTTOM_HEIGHT),
        }
    }

    /// The size a dock starts with.
    pub fn starting_size(side: DockSide) -> f32 {
        match side {
            DockSide::Bottom => DEFAULT_BOTTOM_HEIGHT,
            DockSide::Left | DockSide::Right => DEFAULT_SIDE_PANEL_WIDTH,
        }
    }

    /// The height of the box a dialog that fills its room has in a side dock.
    pub fn height(&self, pane: DockPane) -> f32 {
        let height = self.heights.get(&pane).copied().unwrap_or(DEFAULT_PANE_HEIGHT);
        clean(height, PANE_HEIGHTS, DEFAULT_PANE_HEIGHT)
    }

    /// Sets the height of the box a dialog has in a side dock, kept within
    /// [`PANE_HEIGHTS`].
    pub fn set_height(&mut self, pane: DockPane, height: f32) {
        self.heights.insert(pane, clean(height, PANE_HEIGHTS, DEFAULT_PANE_HEIGHT));
    }

    fn new_id(&mut self) -> u32 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    /// Takes a pane out of wherever it is. A group left without panes goes with it.
    fn take(&mut self, pane: DockPane) {
        for groups in [&mut self.left, &mut self.right, &mut self.bottom, &mut self.floating] {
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
        if self.dock_of_group(group).is_some_and(|side| !pane.docks_at(side)) {
            return false;
        }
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

    /// Makes a pane a tab of a group, before the tab of the pane `before`, or after the
    /// last tab without one, and shows it. Returns whether anything changed.
    pub fn tab_before(&mut self, pane: DockPane, group: u32, before: Option<DockPane>) -> bool {
        let Some(target) = self.group(group) else {
            return false;
        };
        let index = before
            .and_then(|before| target.tabs.iter().position(|tab| *tab == before))
            .unwrap_or(target.tabs.len());
        self.tab_into(pane, group, index)
    }

    /// Gives a pane a group of its own in a dock, before the group `before`, or at the end
    /// of the dock without one. A pane too wide for a side dock is not put in one. Returns
    /// whether anything changed.
    pub fn stack(&mut self, pane: DockPane, side: DockSide, before: Option<u32>) -> bool {
        if !pane.docks_at(side) {
            return false;
        }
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

    /// Lets a pane float over the window. A part of the object panel gets a new group of
    /// its own, whose number is returned. A dialog goes back to its own window.
    pub fn float(&mut self, pane: DockPane) -> Option<u32> {
        self.take(pane);
        if pane.is_dialog() {
            return None;
        }
        let id = self.new_id();
        self.floating.push(TabGroup::single(id, pane));
        Some(id)
    }

    /// Hides a part of the object panel. A dialog goes back to its own window instead,
    /// as closing it is what hides a dialog.
    pub fn hide(&mut self, pane: DockPane) {
        self.take(pane);
        if !pane.is_dialog() {
            self.hidden.push(pane);
        }
    }

    /// Shows a pane's tab in its group, and returns the group's number.
    pub fn show_tab(&mut self, pane: DockPane) -> Option<u32> {
        let group = self.all_groups_mut().find(|group| group.tabs.contains(&pane))?;
        group.shown = group.tabs.iter().position(|tab| *tab == pane).unwrap_or(0);
        Some(group.id)
    }

    /// Moves a pane to a place picked from a menu: the end of a dock, floating, or
    /// hidden. Returns the number of the new floating group, if it made one.
    pub fn put(&mut self, pane: DockPane, place: PanePlace) -> Option<u32> {
        let leaves_group = place == PanePlace::Floating && pane.is_dialog() && self.is_grouped(pane);
        if self.place_of(pane) == place && !leaves_group {
            return None;
        }
        match place {
            PanePlace::Docked(side) => {
                self.stack(pane, side, None);
                None
            }
            PanePlace::Floating => self.float(pane),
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

    /// Hides every part of the object panel, for settings that had the whole object panel
    /// hidden.
    pub fn hide_all(&mut self) {
        for pane in DockPane::ALL {
            if self.place_of(pane) != PanePlace::Hidden {
                self.hide(pane);
            }
        }
    }

    /// This layout in a state Mallet can show: every pane it knows is in at most one
    /// place, no pane is in a dock too narrow for it, no group is empty, every group has
    /// a number of its own and the sizes are in range. A part of the object panel the
    /// layout does not mention, such as one a later version adds, gets a group of its
    /// own at the bottom of the right dock. A dialog it does not mention keeps its own
    /// window.
    pub fn sanitized(mut self) -> Self {
        let mut seen: Vec<DockPane> = Vec::new();
        let mut first = |pane: &DockPane| {
            let keep = *pane != DockPane::Unknown && !seen.contains(pane);
            if keep {
                seen.push(*pane);
            }
            keep
        };
        let docks = [
            (Some(DockSide::Left), &mut self.left),
            (Some(DockSide::Right), &mut self.right),
            (Some(DockSide::Bottom), &mut self.bottom),
            (None, &mut self.floating),
        ];
        for (side, groups) in docks {
            for group in groups.iter_mut() {
                group
                    .tabs
                    .retain(|pane| side.is_none_or(|side| pane.docks_at(side)) && first(pane));
                group.shown = group.shown.min(group.tabs.len().saturating_sub(1));
            }
            groups.retain(|group| !group.tabs.is_empty());
        }
        self.hidden.retain(|pane| !pane.is_dialog() && first(pane));
        for pane in DockPane::ALL {
            if !seen.contains(&pane) {
                self.right.push(TabGroup::single(0, pane));
            }
        }
        let highest = self.all_groups().map(|group| group.id).max().unwrap_or(0);
        let mut next_id = self.next_id.max(highest + 1).max(1);
        let mut ids: Vec<u32> = Vec::new();
        for group in self.all_groups_mut() {
            if group.id == 0 || ids.contains(&group.id) {
                group.id = next_id;
                next_id += 1;
            }
            ids.push(group.id);
        }
        self.next_id = next_id;
        self.left_width = clean_width(self.left_width);
        self.right_width = clean_width(self.right_width);
        self.bottom_height = clean(self.bottom_height, BOTTOM_HEIGHTS, DEFAULT_BOTTOM_HEIGHT);
        self.heights.retain(|pane, _| pane.is_dialog());
        for height in self.heights.values_mut() {
            *height = clean(*height, PANE_HEIGHTS, DEFAULT_PANE_HEIGHT);
        }
        self
    }
}

/// Height the box of a dialog in a side dock starts at, in points.
const DEFAULT_PANE_HEIGHT: f32 = 460.0;

/// A width a side dock can have: within [`SIDE_PANEL_WIDTHS`], and the starting width
/// when it is no number.
fn clean_width(width: f32) -> f32 {
    clean(width, SIDE_PANEL_WIDTHS, DEFAULT_SIDE_PANEL_WIDTH)
}

/// A size kept within `range`, or `fallback` when it is no number.
fn clean(size: f32, range: std::ops::RangeInclusive<f32>, fallback: f32) -> f32 {
    if size.is_finite() {
        size.clamp(*range.start(), *range.end())
    } else {
        fallback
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
        let first = layout.float(Transform).unwrap();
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
        assert!(layout.float(Selection).unwrap() > second, "also after a reset");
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
            hidden: vec![Selection, Transform],
            left_width: f32::NAN,
            right_width: 9000.0,
            next_id: 2,
            ..DockLayout::default()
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
    fn dialogs_dock_and_go_back_to_their_own_windows() {
        use DockPane::{Compile, Properties, Textures};
        let mut layout = DockLayout::default();
        assert_eq!(layout.place_of(Properties), PanePlace::Floating);
        assert!(!layout.is_grouped(Properties));
        assert_eq!(layout.clone().sanitized(), layout, "dialogs are not put in a dock unasked");

        let texture = layout.right[1].id;
        assert!(layout.tab_into(Properties, texture, 1));
        assert_eq!(layout.place_of(Properties), PanePlace::Docked(DockSide::Right));
        assert_eq!(layout.put(Properties, PanePlace::Floating), None);
        assert!(!layout.is_grouped(Properties));
        assert!(layout.hidden.is_empty(), "a dialog is never listed as hidden");

        assert!(!layout.stack(Textures, DockSide::Left, None), "too wide for a side dock");
        assert!(!layout.tab_into(Compile, texture, 0));
        assert!(layout.stack(Textures, DockSide::Bottom, None));
        let browsers = layout.bottom[0].id;
        assert!(layout.tab_into(Compile, browsers, 1));
        assert!(layout.stack(Selection, DockSide::Bottom, Some(browsers)));
        assert_eq!(tabs(&layout.bottom), [vec![Selection], vec![Textures, Compile]]);
        assert_eq!(Textures.places(), [PanePlace::Docked(DockSide::Bottom), PanePlace::Floating]);
        assert_eq!(Selection.places().len(), 5);

        layout.set_height(Properties, 5.0);
        layout.set_size(DockSide::Bottom, 5000.0);
        assert_eq!(layout.height(Properties), *PANE_HEIGHTS.start());
        assert_eq!(layout.size(DockSide::Bottom), *BOTTOM_HEIGHTS.end());

        let text = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<DockLayout>(&text).unwrap().sanitized(), layout);

        let misplaced = DockLayout {
            left: vec![TabGroup::single(40, Textures)],
            hidden: vec![Compile],
            ..DockLayout::default()
        };
        let fixed = misplaced.sanitized();
        assert!(fixed.left.is_empty() && fixed.hidden.is_empty());
        layout.reset();
        assert!(layout.bottom.is_empty() && layout.heights.is_empty());
    }

    #[test]
    fn every_dialog_docks_and_questions_have_no_cross() {
        let mut names: Vec<String> = DockPane::DIALOGS
            .iter()
            .map(|pane| serde_json::to_string(pane).unwrap())
            .collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), DockPane::DIALOGS.len(), "every dialog has a name of its own");
        for pane in DockPane::DIALOGS {
            assert!(pane.is_dialog() && !pane.label().is_empty());
            assert_eq!(pane.docks_at(DockSide::Left), !pane.is_wide(), "{}", pane.label());
            assert!(!(pane.is_question() && pane.has_cross()));
        }
        let questions = DockPane::DIALOGS.into_iter().filter(|pane| pane.is_question()).count();
        assert_eq!(questions, 13);
        let [(_, tools), (_, others), (_, asked)] = DockPane::dialog_menus();
        assert_eq!(tools.len() + others.len() + asked.len(), DockPane::DIALOGS.len());
        assert!(asked.iter().all(|pane| pane.is_question()));
        assert!(!tools.iter().chain(others).any(|pane| pane.is_question() && *pane != DockPane::Leak));
        assert!(DockPane::QuitUnsaved.urgency() > DockPane::CloseUnsaved.urgency());
        assert!(DockPane::Recovery.urgency() > DockPane::MakeHollow.urgency());
        assert_eq!(DockPane::Options.urgency(), 0);
        assert!(DockPane::About.opens_centred() && !DockPane::PasteSpecial.opens_centred());
        assert!(!DockPane::Leak.is_question() && !DockPane::Leak.has_cross());
        assert!(DockPane::Options.is_wide() && !DockPane::Selection.is_dialog());

        let mut layout = DockLayout::default();
        assert!(layout.stack(DockPane::MakeHollow, DockSide::Left, None));
        assert!(layout.stack(DockPane::Options, DockSide::Bottom, None));
        assert_eq!(layout.place_of(DockPane::TransformDialog), PanePlace::Floating);
        assert_eq!(layout.place_of(DockPane::Transform), PanePlace::Docked(DockSide::Right));
        assert_eq!(layout.clone().sanitized(), layout);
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
