//! The docks on the left, on the right and along the bottom of the window, and the groups
//! floating over it. They hold the parts of the object panel (Selection, Texture,
//! Transform, New objects and VisGroups) and the tool dialogs that were docked.
//!
//! A side dock stacks its groups from top to bottom and scrolls when they are taller than
//! the window; the bottom dock sets its groups side by side. A group with one pane shows
//! its name, and one with several a tab for each and the pane of the tab that was picked.
//! A group of a side dock folds away with the arrow before its names.
//!
//! Dragging a pane's name moves the pane: onto another group's names to share its place
//! as a tab, between two groups to stand on its own there, onto an edge of the viewports
//! to start a dock, and anywhere else to float, a part of the object panel in a group of
//! its own and a dialog in its own window again. A dialog's own window docks the same way
//! when it is dragged by its title bar and let go on a group's names or an edge of the
//! viewports; let go anywhere else, it has only moved. What a drag would do is drawn while
//! it lasts, and it is done when the button is let go, once everything has been drawn.
//!
//! A part of the object panel is drawn by the docks themselves. A dialog draws itself,
//! through `dialogs::show`, into the room its group keeps for it, and takes that room only
//! while it is open.

use eframe::egui::collapsing_header::CollapsingState;
use eframe::egui::{self, Color32, CursorIcon, Id, LayerId, Order, Pos2, Rect, Sense, Stroke, StrokeKind};
use egui_phosphor::regular as icon;

use super::dialogs::{self, Slot};
use super::MalletApp;
use crate::config::{DEFAULT_SIDE_PANEL_WIDTH, SIDE_PANEL_WIDTHS};
use crate::dock_layout::{DockLayout, DockPane, DockSide, PanePlace, TabGroup, BOTTOM_HEIGHTS};
use crate::editor::Editor;

/// How far into a dock the edge it turns to the viewports can be grabbed to resize it, in
/// points.
const EDGE_GRAB: f32 = 5.0;
/// How far a group's pane is indented under its name, in points.
const PANE_INDENT: f32 = 6.0;
/// How wide the band at an edge of the viewports is that starts a dock, in points.
const BAND: f32 = 34.0;
/// The share of the window's width one side dock can take, and each of two.
const WIDEST_ALONE: f32 = 0.6;
const WIDEST_OF_TWO: f32 = 0.3;
/// The share of the window's height the bottom dock can take.
const TALLEST_BOTTOM: f32 = 0.6;
/// How tall a floating group starts, in points.
const FLOATING_HEIGHT: f32 = 300.0;
/// How tall the room of a dialog that takes the room it needs is until it was drawn once,
/// in points.
const UNMEASURED_HEIGHT: f32 = 160.0;
/// How wide the cross on a dialog's tab is, in points.
const CROSS_WIDTH: f32 = 16.0;
/// The room kept beside the names of a floating part for the cross that hides it, in
/// points.
const HIDE_CROSS_ROOM: f32 = 22.0;
/// The least width a name is cut down to in a group that is narrower still, in points.
const SHORTEST_NAME: f32 = 24.0;
/// Where under the pointer the corner of a newly floating group goes, so its name stays
/// in the hand.
const FLOAT_GRIP: egui::Vec2 = egui::vec2(40.0, 14.0);
const SHOWN_TAB: Color32 = Color32::from_gray(58);
const HOVERED_TAB: Color32 = Color32::from_gray(44);
const HOT_COLOR: Color32 = Color32::from_rgb(90, 150, 220);
const DROP_FILL: Color32 = Color32::from_rgba_premultiplied(36, 60, 88, 110);

/// Where a group is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupPlace {
    Docked(DockSide),
    Floating,
}

/// A group as it is drawn: its panes that are on show, which are the parts of the object
/// panel and the dialogs that are open, and the one in front. A question that waits for
/// an answer is in front whichever tab was picked: the one that presses most, and of
/// several that press alike the one that was picked.
struct Shown<'a> {
    group: &'a TabGroup,
    tabs: Vec<DockPane>,
    front: DockPane,
}

/// The groups among `groups` that have a pane on show.
fn shown_groups<'a>(ctx: &egui::Context, groups: &'a [TabGroup]) -> Vec<Shown<'a>> {
    groups
        .iter()
        .filter_map(|group| {
            let tabs: Vec<DockPane> = group
                .tabs
                .iter()
                .copied()
                .filter(|pane| !pane.is_dialog() || dialogs::is_open(ctx, *pane))
                .collect();
            let picked = group.shown_pane().filter(|pane| tabs.contains(pane));
            let pressing = tabs.iter().map(|pane| pane.urgency()).max().filter(|urgency| *urgency > 0);
            let question = pressing.and_then(|urgency| {
                let asks = |pane: &DockPane| pane.urgency() == urgency;
                picked.filter(asks).or(tabs.iter().copied().find(asks))
            });
            let front = question.or(picked).or(tabs.first().copied())?;
            Some(Shown { group, tabs, front })
        })
        .collect()
}

/// A group as it was drawn this frame, for finding what a dragged pane is over.
struct DrawnGroup {
    id: u32,
    place: GroupPlace,
    /// The whole group: its names and its pane.
    rect: Rect,
    /// The row of names, as wide as the group.
    strip: Rect,
    /// Each name in the row, with the pane it stands for.
    tabs: Vec<(DockPane, Rect)>,
    layer: LayerId,
}

/// A pane being dragged, or let go of, this frame: by its name, or a dialog by the title
/// bar of its own window.
struct DraggedPane {
    pane: DockPane,
    pointer: Pos2,
    released: bool,
    /// The layer of the dialog's own window, when that is what is dragged.
    window: Option<LayerId>,
}

/// A change to the docks asked for while they were drawn.
pub(super) enum DockChange {
    /// Show a pane's tab in its group.
    Show(DockPane),
    /// Move a pane to a place picked from a menu.
    Put(DockPane, PanePlace),
    /// Fold a docked group away, or unfold it.
    Fold(u32),
    /// Close a dialog from the cross on its tab.
    Close(DockPane),
}

/// What was drawn and asked for in one frame of the docks, kept until the dialogs are
/// drawn too.
#[derive(Default)]
pub(super) struct DockFrame {
    groups: Vec<DrawnGroup>,
    /// Where each dock on show lies.
    docks: Vec<(DockSide, Rect)>,
    dragged: Option<DraggedPane>,
    changes: Vec<DockChange>,
}

/// What letting go of a dragged pane would do.
#[derive(Clone, Copy, PartialEq)]
enum Drop {
    /// Join a group as a tab, before the tab of `before` or after the last one.
    Tab { group: u32, before: Option<DockPane> },
    /// Stand on its own in a dock, before the group `before` or at the end.
    Stack { side: DockSide, before: Option<u32> },
    /// Float: a part of the object panel in a group of its own, a dialog in its own
    /// window.
    Float,
}

impl MalletApp {
    /// Draws the docks and the floating groups. What the user asked of them is done by
    /// [`Self::finish_docks`], once the dialogs are drawn too.
    pub(super) fn docks(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let layout = editor.config.interface.docks.clone();
        let wheel_free = !dialogs::pointer_over_slot(ctx);
        let grouped = DockPane::DIALOGS
            .into_iter()
            .filter(|pane| layout.is_grouped(*pane))
            .collect();
        dialogs::begin(ctx, grouped);
        let mut frame = DockFrame::default();
        let screen = ctx.screen_rect();

        let bottom = shown_groups(ctx, &layout.bottom);
        if !bottom.is_empty() {
            let tallest = (screen.height() * TALLEST_BOTTOM).max(*BOTTOM_HEIGHTS.start());
            let shown = egui::TopBottomPanel::bottom("dock_bottom")
                .resizable(false)
                .exact_height(layout.size(DockSide::Bottom).min(tallest))
                .show(ctx, |ui| {
                    dock_edge(ui, editor, DockSide::Bottom, tallest);
                    ui.add_space(EDGE_GRAB);
                    ui.columns(bottom.len(), |columns| {
                        for (column, shown) in columns.iter_mut().zip(&bottom) {
                            let place = GroupPlace::Docked(DockSide::Bottom);
                            let (strip, tabs) = self.boxed_group(column, shown, place, &layout, editor, &mut frame);
                            let rect = column.max_rect();
                            frame.groups.push(DrawnGroup {
                                id: shown.group.id,
                                place,
                                rect,
                                strip: Rect::from_x_y_ranges(rect.x_range(), strip.y_range()),
                                tabs,
                                layer: column.layer_id(),
                            });
                        }
                    });
                });
            frame.docks.push((DockSide::Bottom, shown.response.rect));
        }

        let sides: Vec<(DockSide, Vec<Shown<'_>>)> = DockSide::SIDES
            .into_iter()
            .map(|side| (side, shown_groups(ctx, layout.groups(side))))
            .filter(|(_, groups)| !groups.is_empty())
            .collect();
        let share = if sides.len() == 2 { WIDEST_OF_TWO } else { WIDEST_ALONE };
        let widest = (screen.width() * share).max(*SIDE_PANEL_WIDTHS.start());
        for (side, groups) in &sides {
            let needed = groups
                .iter()
                .map(|shown| shown.front.min_width().max(dialogs::needed_width(ctx, shown.front)))
                .fold(0.0, f32::max);
            let width = layout.size(*side).max(needed).min(widest);
            for shown in groups {
                dialogs::dock_width(ctx, shown.front, width);
            }
            let panel = match side {
                DockSide::Left => egui::SidePanel::left("dock_left"),
                _ => egui::SidePanel::right("dock_right"),
            };
            let shown = panel
                .resizable(false)
                .exact_width(width)
                .show(ctx, |ui| {
                    dock_edge(ui, editor, *side, widest);
                    egui::ScrollArea::vertical()
                        .id_salt(("dock_scroll", *side == DockSide::Left))
                        .auto_shrink([false, false])
                        .enable_scrolling(wheel_free)
                        .show(ui, |ui| {
                            ui.add_space(4.0);
                            for shown in groups {
                                self.stacked_group(ui, shown, *side, &layout, editor, &mut frame);
                            }
                        });
                });
            frame.docks.push((*side, shown.response.rect));
        }

        for shown in shown_groups(ctx, &layout.floating) {
            self.floating_group(ctx, &shown, &layout, editor, &mut frame);
        }
        self.dock_frame = Some(frame);
    }

    /// A group of a side dock: its names with the arrow that folds it away, and under
    /// them the pane in front. A group whose pane in front is a question cannot be folded.
    fn stacked_group(
        &mut self,
        ui: &mut egui::Ui,
        shown: &Shown<'_>,
        side: DockSide,
        layout: &DockLayout,
        editor: &mut Editor,
        frame: &mut DockFrame,
    ) {
        ui.spacing_mut().indent = PANE_INDENT;
        let place = GroupPlace::Docked(side);
        let pane = shown.front;
        let mut tabs = Vec::new();
        let mut fold = CollapsingState::load_with_default_open(ui.ctx(), fold_id(shown.group.id), true);
        if pane.is_question() {
            fold.set_open(true);
        }
        let (_, header, body) = fold
            .show_header(ui, |ui| pane_names(ui, shown, place, layout, frame, &mut tabs))
            .body(|ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                if pane.is_dialog() {
                    stacked_dialog(ui, pane, layout, editor);
                } else {
                    self.dock_pane(ui, pane, editor);
                }
            });
        ui.add_space(2.0);
        let across = ui.max_rect().x_range();
        let strip = Rect::from_x_y_ranges(across, header.response.rect.y_range());
        let rect = body.map_or(strip, |body| strip.union(body.response.rect));
        frame.groups.push(DrawnGroup {
            id: shown.group.id,
            place,
            rect: Rect::from_x_y_ranges(across, rect.y_range()),
            strip,
            tabs,
            layer: ui.layer_id(),
        });
    }

    /// A group that fills the room it is given, in the bottom dock or a floating window:
    /// its names, and under them the pane in front, which scrolls when it is taller than
    /// the room. Returns where the names were drawn.
    fn boxed_group(
        &mut self,
        ui: &mut egui::Ui,
        shown: &Shown<'_>,
        place: GroupPlace,
        layout: &DockLayout,
        editor: &mut Editor,
        frame: &mut DockFrame,
    ) -> (Rect, Vec<(DockPane, Rect)>) {
        let pane = shown.front;
        let mut tabs = Vec::new();
        let names = ui.horizontal(|ui| {
            pane_names(ui, shown, place, layout, frame, &mut tabs);
            if place == GroupPlace::Floating && !pane.is_dialog() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let cross = egui::Button::new(egui::RichText::new(icon::X).size(12.0)).frame(false);
                    let hint = format!("Hide {}; View > Panels brings it back", pane.label());
                    if ui.add(cross).on_hover_text(hint).clicked() {
                        frame.changes.push(DockChange::Put(pane, PanePlace::Hidden));
                    }
                });
            }
        });
        ui.separator();
        if pane.is_dialog() {
            let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
            let slot = Slot {
                rect,
                clip: ui.clip_rect(),
                layer: ui.layer_id(),
                scroll: !pane.fills(),
            };
            dialogs::reserve(ui.ctx(), pane, slot);
        } else {
            egui::ScrollArea::vertical()
                .id_salt(("boxed_pane", shown.group.id))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    self.dock_pane(ui, pane, editor);
                });
        }
        (names.response.rect, tabs)
    }

    /// A group floating over the window in a window of its own.
    fn floating_group(
        &mut self,
        ctx: &egui::Context,
        shown: &Shown<'_>,
        layout: &DockLayout,
        editor: &mut Editor,
        frame: &mut DockFrame,
    ) {
        let area = editor.viewport_area();
        let id = shown.group.id;
        let start = match self.float_at {
            Some((group, at)) if group == id => at,
            _ => area.center() - egui::vec2(DEFAULT_SIDE_PANEL_WIDTH, FLOATING_HEIGHT) * 0.5,
        };
        let window = egui::Window::new(shown.front.label())
            .id(Id::new(("dock_window", id)))
            .title_bar(false)
            .collapsible(false)
            .resizable(true)
            .default_pos(start)
            .default_size([DEFAULT_SIDE_PANEL_WIDTH.max(shown.front.min_width()), FLOATING_HEIGHT])
            .min_width(*SIDE_PANEL_WIDTHS.start())
            .show(ctx, |ui| {
                let (strip, tabs) = self.boxed_group(ui, shown, GroupPlace::Floating, layout, editor, frame);
                (strip, tabs, ui.layer_id())
            });
        let Some(window) = window else { return };
        let Some((strip, tabs, layer)) = window.inner else { return };
        let rect = window.response.rect;
        frame.groups.push(DrawnGroup {
            id,
            place: GroupPlace::Floating,
            rect,
            strip: Rect::from_x_y_ranges(rect.x_range(), strip.y_range()),
            tabs,
            layer,
        });
    }

    /// Draws a part of the object panel.
    fn dock_pane(&mut self, ui: &mut egui::Ui, pane: DockPane, editor: &mut Editor) {
        match pane {
            DockPane::Selection => super::chrome::selection_section(ui, editor),
            DockPane::Texture => self.texture_section(ui, editor),
            DockPane::Transform => super::chrome::transform_section(ui, editor),
            DockPane::NewObjects => self.new_objects_section(ui, editor),
            DockPane::Visgroups => self.visgroups_section(ui, editor),
            _ => {}
        }
    }

    /// Does what the user asked of the docks in this frame, once the docks and the dialogs
    /// are drawn: a tab picked, a group folded, a dialog closed from its tab, a pane moved
    /// from its menu or by a drag. A docked dialog that has just opened comes to the front
    /// of its group. What a pane being dragged would do is drawn until it is let go.
    pub(super) fn finish_docks(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let Some(frame) = self.dock_frame.take() else {
            return;
        };
        let (opened, window) = dialogs::take_news(ctx);
        let before = editor.config.interface.docks.clone();
        for pane in opened {
            if let Some(group) = editor.config.interface.docks.show_tab(pane) {
                let mut fold = CollapsingState::load_with_default_open(ctx, fold_id(group), true);
                if !fold.is_open() {
                    fold.set_open(true);
                    fold.store(ctx);
                }
                ctx.request_repaint();
            }
        }
        for change in frame.changes {
            match change {
                DockChange::Show(pane) => {
                    editor.config.interface.docks.show_tab(pane);
                }
                DockChange::Put(pane, place) => {
                    put_pane(editor, pane, place);
                }
                DockChange::Close(pane) => dialogs::close(ctx, pane),
                DockChange::Fold(group) => {
                    let mut fold = CollapsingState::load_with_default_open(ctx, fold_id(group), true);
                    fold.set_open(!fold.is_open());
                    fold.store(ctx);
                    ctx.request_repaint();
                }
            }
        }
        let window = window.map(|window| DraggedPane {
            pane: window.pane,
            pointer: window.pointer,
            released: window.released,
            window: Some(window.layer),
        });
        if let Some(dragged) = frame.dragged.or(window) {
            let area = editor.viewport_area();
            let layout = &mut editor.config.interface.docks;
            let drop = drop_at(ctx, &frame.groups, &frame.docks, area, layout, &dragged);
            if !dragged.released {
                draw_drop(ctx, &frame.groups, &frame.docks, area, drop, &dragged);
            } else {
                match drop {
                    Drop::Tab { group, before } => {
                        layout.tab_before(dragged.pane, group, before);
                    }
                    Drop::Stack { side, before } => {
                        layout.stack(dragged.pane, side, before);
                    }
                    Drop::Float if dragged.window.is_some() => {}
                    Drop::Float => match layout.float(dragged.pane) {
                        Some(group) => self.float_at = Some((group, dragged.pointer - FLOAT_GRIP)),
                        None => dialogs::float_at(ctx, dragged.pane, dragged.pointer - FLOAT_GRIP),
                    },
                }
            }
        }
        if editor.config.interface.docks != before {
            editor.save_config();
            ctx.request_repaint();
        }
    }
}

/// Keeps room in a side dock for the dialog in front of its group: a box of the height
/// the dialog was given when it fills its room, with an edge under it that drags to
/// change that height, and otherwise as much room as its contents last took.
fn stacked_dialog(ui: &mut egui::Ui, pane: DockPane, layout: &DockLayout, editor: &mut Editor) {
    let ctx = ui.ctx().clone();
    let height = if pane.fills() {
        layout.height(pane)
    } else {
        dialogs::natural_height(&ctx, pane).unwrap_or(UNMEASURED_HEIGHT)
    };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
    let slot = Slot {
        rect,
        clip: ui.clip_rect(),
        layer: ui.layer_id(),
        scroll: false,
    };
    dialogs::reserve(&ctx, pane, slot);
    if !pane.fills() {
        return;
    }
    let (edge, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), EDGE_GRAB), Sense::hover());
    let response = ui
        .interact(edge, Id::new(("dock_pane_edge", pane)), Sense::click_and_drag())
        .on_hover_text("Drag to make this taller or shorter");
    let docks = &mut editor.config.interface.docks;
    if response.dragged() {
        if let Some(pointer) = response.interact_pointer_pos() {
            docks.set_height(pane, pointer.y - rect.top());
        }
    }
    if response.drag_stopped() {
        editor.save_config();
    }
    let hot = response.hovered() || response.dragged();
    if hot {
        ctx.set_cursor_icon(CursorIcon::ResizeVertical);
    }
    let color = if hot { HOT_COLOR } else { Color32::from_gray(52) };
    ui.painter().hline(edge.x_range(), edge.center().y, Stroke::new(2.0_f32, color));
}

/// Moves a pane to a place picked from a menu. Returns whether anything changed.
pub(super) fn put_pane(editor: &mut Editor, pane: DockPane, place: PanePlace) -> bool {
    let docks = &mut editor.config.interface.docks;
    let before = docks.clone();
    docks.put(pane, place);
    if *docks == before {
        return false;
    }
    editor.message = match place {
        PanePlace::Hidden => format!("{} hidden; View > Panels brings it back", pane.label()),
        PanePlace::Floating if pane.is_dialog() => format!("{} has its own window again", pane.label()),
        PanePlace::Floating => format!("{} floats over the window", pane.label()),
        PanePlace::Docked(side) => format!("{}: {} dock", pane.label(), side.label().to_lowercase()),
    };
    true
}

/// The places a pane can take, as menu entries with the current one ticked. Picking one
/// is added to `changes`.
pub(super) fn place_entries(ui: &mut egui::Ui, pane: DockPane, docks: &DockLayout, changes: &mut Vec<DockChange>) {
    let current = docks.place_of(pane);
    for place in pane.places() {
        let own_window = place == PanePlace::Floating && pane.is_dialog();
        let ticked = current == place && !(own_window && docks.is_grouped(pane));
        if ui.radio(ticked, place.label_for(pane)).clicked() {
            changes.push(DockChange::Put(pane, place));
            ui.close_menu();
        }
    }
}

/// The name under which a group's folded state is kept.
fn fold_id(group: u32) -> Id {
    Id::new(("dock_fold", group))
}

/// The icon before a pane's name.
fn glyph(pane: DockPane) -> &'static str {
    match pane {
        DockPane::Selection => icon::CURSOR,
        DockPane::Texture => icon::IMAGE_SQUARE,
        DockPane::Transform => icon::ARROWS_OUT_CARDINAL,
        DockPane::NewObjects => icon::PLUS_SQUARE,
        DockPane::Visgroups | DockPane::EditVisgroups => icon::STACK,
        DockPane::Properties => icon::LIST_BULLETS,
        DockPane::FaceEdit => icon::PAINT_BRUSH,
        DockPane::EntityReport => icon::LIST_MAGNIFYING_GLASS,
        DockPane::Problems => icon::WARNING,
        DockPane::Logic => icon::GRAPH,
        DockPane::Cordons => icon::BOUNDING_BOX,
        DockPane::Leak => icon::DROP,
        DockPane::Propper => icon::CUBE,
        DockPane::Compile => icon::HAMMER,
        DockPane::Textures => icon::IMAGES,
        DockPane::Models => icon::CUBE_FOCUS,
        DockPane::Sounds => icon::SPEAKER_HIGH,
        DockPane::Soundscapes => icon::WAVEFORM,
        DockPane::Skies => icon::CLOUD_SUN,
        DockPane::Instances => icon::PUZZLE_PIECE,
        DockPane::Particles => icon::SPARKLE,
        DockPane::Options => icon::GEAR,
        DockPane::TransformDialog => icon::ARROWS_OUT_CARDINAL,
        DockPane::PasteSpecial => icon::CLIPBOARD_TEXT,
        DockPane::ReplaceTextures => icon::SWAP,
        DockPane::MapInformation | DockPane::About => icon::INFO,
        DockPane::AtlasPreview => icon::IMAGE,
        DockPane::Update => icon::ARROW_CIRCLE_UP,
        DockPane::Multiplayer => icon::USERS,
        DockPane::RunMap => icon::PLAY,
        DockPane::GoToBrush | DockPane::GoToCoordinates => icon::MAP_PIN,
        DockPane::MakeHollow => icon::CUBE_TRANSPARENT,
        DockPane::Arch => icon::BRIDGE,
        DockPane::MergeBrushes | DockPane::MergeVertices => icon::ARROWS_MERGE,
        DockPane::MoveToVisgroup => icon::STACK,
        DockPane::TieToEntity => icon::LINK,
        DockPane::CloseUnsaved | DockPane::QuitUnsaved => icon::FLOPPY_DISK,
        DockPane::ChangedOnDisk => icon::FILE_ARROW_DOWN,
        DockPane::Recovery => icon::ARROW_COUNTER_CLOCKWISE,
        DockPane::Unknown => "",
    }
}

/// The names of a group's panes on show, in a row: the one name of a group with a single
/// pane, or a tab for each. A click shows a pane's tab, or folds a group of a side dock
/// whose pane is in front already; a drag moves the pane; a right-click opens the menu of
/// its places. A dialog's name ends in a cross when its window has one, which closes the
/// dialog. Where each name was drawn is added to `rects`.
///
/// The names never take more width than the group has: they go on to a further row when
/// one is full, and a name longer than a whole row is cut short. A row that reached past
/// its group would make the dock lay itself out wider than it is drawn.
///
/// Every name answers to the pane it stands for, wherever it is drawn, so a drag is not
/// lost when the row is laid out anew under it.
fn pane_names(
    group: &mut egui::Ui,
    shown: &Shown<'_>,
    place: GroupPlace,
    docks: &DockLayout,
    frame: &mut DockFrame,
    rects: &mut Vec<(DockPane, Rect)>,
) {
    let alone = shown.tabs.len() == 1;
    let padding = if alone {
        egui::Vec2::ZERO
    } else {
        egui::vec2(6.0, 2.0)
    };
    group.spacing_mut().item_spacing.x = 2.0;
    let hides = place == GroupPlace::Floating && !shown.front.is_dialog();
    let room = group.available_rect_before_wrap();
    let width = (room.width() - if hides { HIDE_CROSS_ROOM } else { 0.0 }).max(0.0);
    let rows = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
    let across = Rect::from_min_size(room.min, egui::vec2(width, 0.0));
    let mut names = group.new_child(egui::UiBuilder::new().max_rect(across).layout(rows));
    names.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
    let ui = &mut names;
    let font = egui::TextStyle::Body.resolve(ui.style());
    for pane in shown.tabs.iter().copied() {
        let front = pane == shown.front;
        let color = if front {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().text_color()
        };
        let closes = pane.has_cross();
        let cross = if closes { CROSS_WIDTH } else { 0.0 };
        let text = format!("{}  {}", glyph(pane), pane.label());
        let mut job = egui::text::LayoutJob::simple_singleline(text, font.clone(), color);
        let longest = (width - padding.x * 2.0 - cross).max(SHORTEST_NAME);
        job.wrap = egui::text::TextWrapping::truncate_at_width(longest);
        let galley = ui.fonts(|fonts| fonts.layout_job(job));
        let size = galley.size() + padding * 2.0 + egui::vec2(cross, 0.0);
        let row = egui::vec2(size.x, size.y.max(ui.spacing().interact_size.y));
        let (row, _) = ui.allocate_exact_size(row, Sense::hover());
        let rect = Rect::from_center_size(row.center(), size);
        let response = ui.interact(rect, Id::new(("dock_tab", pane)), Sense::click_and_drag());
        if !alone && (front || response.hovered()) {
            let fill = if front { SHOWN_TAB } else { HOVERED_TAB };
            ui.painter().rect_filled(rect, 3.0, fill);
        }
        ui.painter().galley(rect.min + padding, galley, color);
        rects.push((pane, rect));

        if closes {
            let button = Rect::from_min_max(Pos2::new(rect.right() - cross - padding.x * 0.5, rect.top()), rect.max);
            let close = ui
                .interact(button, Id::new(("dock_tab_close", pane)), Sense::click())
                .on_hover_text(format!("Close {}", pane.label()));
            let tint = if close.hovered() {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            ui.painter().text(
                button.center(),
                egui::Align2::CENTER_CENTER,
                icon::X,
                egui::FontId::proportional(11.0),
                tint,
            );
            if close.clicked() {
                frame.changes.push(DockChange::Close(pane));
            }
        }
        if response.clicked() {
            frame.changes.push(match place {
                GroupPlace::Docked(DockSide::Left | DockSide::Right) if front => DockChange::Fold(shown.group.id),
                _ => DockChange::Show(pane),
            });
        }
        if response.dragged() || response.drag_stopped() {
            if let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) {
                frame.dragged = Some(DraggedPane {
                    pane,
                    pointer,
                    released: response.drag_stopped(),
                    window: None,
                });
            }
        }
        if response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        response.context_menu(|ui| {
            ui.label(egui::RichText::new(pane.label()).strong());
            place_entries(ui, pane, docks, &mut frame.changes);
        });
    }
    let used = names.min_rect().size();
    group.allocate_rect(Rect::from_min_size(room.min, egui::vec2(used.x.min(width), used.y)), Sense::hover());
}

/// The edge a dock turns to the viewports, which drags to set the dock's size, up to
/// `largest`, and goes back to the starting size on a double-click. The size is saved
/// once the drag ends.
fn dock_edge(ui: &mut egui::Ui, editor: &mut Editor, side: DockSide, largest: f32) {
    let panel = ui.clip_rect();
    let edge = match side {
        DockSide::Left => Rect::from_x_y_ranges(panel.right() - EDGE_GRAB..=panel.right(), panel.y_range()),
        DockSide::Right => Rect::from_x_y_ranges(panel.left()..=panel.left() + EDGE_GRAB, panel.y_range()),
        DockSide::Bottom => Rect::from_x_y_ranges(panel.x_range(), panel.top()..=panel.top() + EDGE_GRAB),
    };
    let response = ui
        .interact(edge, ui.id().with("dock_edge"), Sense::click_and_drag())
        .on_hover_text("Drag to resize the dock; double-click for the starting size");
    let docks = &mut editor.config.interface.docks;
    if response.dragged() {
        if let Some(pointer) = response.interact_pointer_pos() {
            let dragged = match side {
                DockSide::Left => pointer.x - panel.left(),
                DockSide::Right => panel.right() - pointer.x,
                DockSide::Bottom => panel.bottom() - pointer.y,
            };
            docks.set_size(side, dragged.min(largest));
        }
    }
    if response.double_clicked() {
        docks.set_size(side, DockLayout::starting_size(side));
        editor.save_config();
    } else if response.drag_stopped() {
        editor.save_config();
    }
    if response.hovered() || response.dragged() {
        let line = Stroke::new(2.0_f32, HOT_COLOR);
        match side {
            DockSide::Left => {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                ui.painter().vline(panel.right() - 1.0, panel.y_range(), line);
            }
            DockSide::Right => {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                ui.painter().vline(panel.left() + 1.0, panel.y_range(), line);
            }
            DockSide::Bottom => {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
                ui.painter().hline(panel.x_range(), panel.top() + 1.0, line);
            }
        }
    }
}

/// The band at an edge of the viewport `area` that starts the dock on `side`.
fn band(area: Rect, side: DockSide) -> Rect {
    match side {
        DockSide::Left => Rect::from_min_max(area.min, Pos2::new(area.min.x + BAND, area.max.y)),
        DockSide::Right => Rect::from_min_max(Pos2::new(area.max.x - BAND, area.min.y), area.max),
        DockSide::Bottom => Rect::from_min_max(Pos2::new(area.min.x, area.max.y - BAND), area.max),
    }
}

/// What letting go of the dragged pane would do, from where the groups and docks were
/// drawn.
///
/// A pane dragged by its name is taken by whatever it is over: a floating group where
/// that is on top, and a dock where nothing floats over it. A dialog dragged by the title
/// bar of its own window is taken only by a row of names or an edge of the viewports, so
/// that moving a window across a dock does not dock it; its own window, which is on top
/// under the pointer, is looked through. A pane too wide for a side dock is not taken by
/// one.
fn drop_at(
    ctx: &egui::Context,
    groups: &[DrawnGroup],
    docks: &[(DockSide, Rect)],
    area: Rect,
    layout: &DockLayout,
    dragged: &DraggedPane,
) -> Drop {
    let (pane, pointer) = (dragged.pane, dragged.pointer);
    let by_name = dragged.window.is_none();
    let top = ctx.layer_id_at(pointer).filter(|layer| Some(*layer) != dragged.window);
    let uncovered = top.is_none_or(|layer| layer.order == Order::Background);
    let over = |group: &&DrawnGroup| group.rect.contains(pointer);
    let floating = groups
        .iter()
        .filter(|group| group.place == GroupPlace::Floating)
        .find(|group| over(group) && (top == Some(group.layer) || !by_name));
    let docked = groups
        .iter()
        .filter(|group| group.place != GroupPlace::Floating && uncovered)
        .find(over);
    if let Some(group) = floating.or(docked) {
        let side = match group.place {
            GroupPlace::Docked(side) => Some(side),
            GroupPlace::Floating => None,
        };
        let fits = side.is_none_or(|side| pane.docks_at(side));
        let on_names = group.strip.contains(pointer);
        if fits && (on_names || (side.is_none() && by_name)) {
            let before = group
                .tabs
                .iter()
                .find(|(_, tab)| pointer.y < tab.top() || (pointer.y <= tab.bottom() && pointer.x < tab.center().x))
                .map(|(pane, _)| *pane);
            return Drop::Tab {
                group: group.id,
                before,
            };
        }
        if let (true, true, Some(side)) = (fits, by_name, side) {
            let row = layout.groups(side);
            let after = row
                .iter()
                .position(|other| other.id == group.id)
                .and_then(|at| row.get(at + 1))
                .map(|next| next.id);
            let first_half = match side {
                DockSide::Bottom => pointer.x < group.rect.center().x,
                DockSide::Left | DockSide::Right => pointer.y < group.rect.center().y,
            };
            let before = if first_half { Some(group.id) } else { after };
            return Drop::Stack { side, before };
        }
    }
    if uncovered {
        let in_dock = docks
            .iter()
            .find(|(side, rect)| by_name && rect.contains(pointer) && pane.docks_at(*side));
        if let Some((side, _)) = in_dock {
            return Drop::Stack {
                side: *side,
                before: None,
            };
        }
        let at_edge = DockSide::ALL
            .into_iter()
            .find(|side| pane.docks_at(*side) && area.contains(pointer) && band(area, *side).contains(pointer));
        if let Some(side) = at_edge {
            return Drop::Stack { side, before: None };
        }
    }
    Drop::Float
}

/// Draws what letting go of the dragged pane would do: a line where its tab or its group
/// would go, a band where it would start a dock, or the outline of the window it would
/// float in. Nothing is drawn for a dialog's own window that would only move.
fn draw_drop(
    ctx: &egui::Context,
    groups: &[DrawnGroup],
    docks: &[(DockSide, Rect)],
    area: Rect,
    drop: Drop,
    dragged: &DraggedPane,
) {
    if drop == Drop::Float && dragged.window.is_some() {
        return;
    }
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("dock_drop")));
    let line = Stroke::new(2.0_f32, HOT_COLOR);
    let hint = match drop {
        Drop::Tab { group, before } => {
            let Some(group) = groups.iter().find(|drawn| drawn.id == group) else {
                return;
            };
            painter.rect_filled(group.strip, 0.0, DROP_FILL);
            let next = before.and_then(|before| group.tabs.iter().find(|(pane, _)| *pane == before));
            let (at, row) = match (next, group.tabs.last()) {
                (Some((_, tab)), _) => (tab.left() - 1.0, tab.y_range()),
                (None, Some((_, last))) => (last.right() + 1.0, last.y_range()),
                (None, None) => (group.strip.left(), group.strip.y_range()),
            };
            painter.vline(at, row, line);
            "Share this place as a tab"
        }
        Drop::Stack { side, before } => {
            let dock = docks.iter().find(|(shown, _)| *shown == side).map(|(_, rect)| *rect);
            let next = before.and_then(|before| groups.iter().find(|group| group.id == before));
            let row = || groups.iter().filter(|group| group.place == GroupPlace::Docked(side));
            match (dock, side) {
                (Some(dock), DockSide::Bottom) => {
                    let end = row().map(|group| group.rect.right()).reduce(f32::max);
                    let at = next.map(|group| group.rect.left()).or(end).unwrap_or(dock.left());
                    painter.vline(at.clamp(dock.left() + 1.0, dock.right() - 1.0), dock.y_range(), line);
                }
                (Some(dock), _) => {
                    let end = row().map(|group| group.rect.bottom()).reduce(f32::max);
                    let at = next.map(|group| group.rect.top()).or(end).unwrap_or(dock.top());
                    painter.hline(dock.x_range(), at, line);
                }
                (None, _) => {
                    let band = band(area, side);
                    painter.rect_filled(band, 0.0, DROP_FILL);
                    painter.rect_stroke(band.shrink(1.0), 0.0, line, StrokeKind::Inside);
                }
            }
            "Dock here on its own"
        }
        Drop::Float => {
            let size = egui::vec2(DEFAULT_SIDE_PANEL_WIDTH, FLOATING_HEIGHT * 0.5);
            let outline = Rect::from_min_size(dragged.pointer - FLOAT_GRIP, size);
            painter.rect_filled(outline, 4.0, DROP_FILL);
            painter.rect_stroke(outline, 4.0, line, StrokeKind::Inside);
            if dragged.pane.is_dialog() {
                "Give it its own window here"
            } else {
                "Float here"
            }
        }
    };
    let text = format!("{}: {hint}", dragged.pane.label());
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::WHITE);
    let at = dragged.pointer + egui::vec2(14.0, 18.0);
    let back = Rect::from_min_size(at, galley.size()).expand2(egui::vec2(6.0, 3.0));
    painter.rect_filled(back, 3.0, Color32::from_black_alpha(200));
    painter.galley(at, galley, Color32::WHITE);
}
