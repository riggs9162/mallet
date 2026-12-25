//! The docks on the left and right of the window, and the groups floating over it, which
//! hold the panes of the object panel: Selection, Texture, Transform, New objects and
//! VisGroups.
//!
//! A dock stacks its groups from top to bottom and scrolls when they are taller than the
//! window. A group with one pane is drawn as a section that folds away; one with several
//! shows a tab for each and the pane of the tab that was picked. Dragging a pane's name
//! moves the pane: onto another group's names to share its place as a tab, between two
//! groups to stand on its own there, onto the edge of the viewports to start a dock, and
//! anywhere else to float in a window of its own. What the drag would do is drawn while it
//! lasts, and it is done when the button is let go, once everything has been drawn.

use eframe::egui::collapsing_header::CollapsingState;
use eframe::egui::{self, Color32, CursorIcon, Id, LayerId, Order, Pos2, Rect, Sense, Stroke, StrokeKind};
use egui_phosphor::regular as icon;

use super::MalletApp;
use crate::config::{DEFAULT_SIDE_PANEL_WIDTH, SIDE_PANEL_WIDTHS};
use crate::dock_layout::{DockLayout, DockPane, DockSide, PanePlace, TabGroup};
use crate::editor::Editor;

/// How far into a dock the edge it turns to the viewports can be grabbed to resize it, in
/// points.
const EDGE_GRAB: f32 = 5.0;
/// How far a group's pane is indented under its name, in points.
const PANE_INDENT: f32 = 6.0;
/// How wide the band at the edge of the viewports is that starts a dock, in points.
const BAND: f32 = 34.0;
/// The share of the window's width one dock can take, and each of two.
const WIDEST_ALONE: f32 = 0.6;
const WIDEST_OF_TWO: f32 = 0.3;
/// How tall a floating group starts, in points.
const FLOATING_HEIGHT: f32 = 300.0;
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

/// A group as it was drawn this frame, for finding what a dragged pane is over.
struct DrawnGroup {
    id: u32,
    place: GroupPlace,
    /// The whole group: its names and its pane.
    rect: Rect,
    /// The row of names, as wide as the group.
    strip: Rect,
    /// Each name in the row.
    tabs: Vec<Rect>,
    layer: LayerId,
}

/// A pane whose name is being dragged, or was let go of, this frame.
struct DraggedPane {
    pane: DockPane,
    pointer: Pos2,
    released: bool,
}

/// A change to the docks asked for while they were drawn.
pub(super) enum DockChange {
    /// Show a pane's tab in its group.
    Show(DockPane),
    /// Move a pane to a place picked from a menu.
    Put(DockPane, PanePlace),
    /// Fold a docked group away, or unfold it.
    Fold(u32),
}

/// What was drawn and asked for in one frame of the docks.
#[derive(Default)]
struct DockFrame {
    groups: Vec<DrawnGroup>,
    /// Where each dock on show lies.
    docks: Vec<(DockSide, Rect)>,
    dragged: Option<DraggedPane>,
    changes: Vec<DockChange>,
}

/// What letting go of a dragged pane would do.
#[derive(Clone, Copy, PartialEq)]
enum Drop {
    /// Join a group as a tab, before the tab at `index`.
    Tab { group: u32, index: usize },
    /// Stand on its own in a dock, above the group `before` or at the bottom.
    Stack { side: DockSide, before: Option<u32> },
    /// Float in a window of its own.
    Float,
}

impl MalletApp {
    /// Draws the two docks and the floating groups, then does what the user asked of
    /// them: a tab picked, a group folded, a pane moved from its menu or by a drag.
    pub(super) fn docks(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let layout = editor.config.interface.docks.clone();
        let mut frame = DockFrame::default();
        let both = DockSide::BOTH.iter().all(|side| !layout.groups(*side).is_empty());
        let share = if both { WIDEST_OF_TWO } else { WIDEST_ALONE };
        let widest = (ctx.screen_rect().width() * share).max(*SIDE_PANEL_WIDTHS.start());
        for side in DockSide::BOTH {
            let groups = layout.groups(side);
            if groups.is_empty() {
                continue;
            }
            let panel = match side {
                DockSide::Left => egui::SidePanel::left("dock_left"),
                DockSide::Right => egui::SidePanel::right("dock_right"),
            };
            let shown = panel
                .resizable(false)
                .exact_width(layout.width(side).min(widest))
                .show(ctx, |ui| {
                    dock_edge(ui, editor, side, widest);
                    egui::ScrollArea::vertical()
                        .id_salt(("dock_scroll", side == DockSide::Left))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_space(4.0);
                            for group in groups {
                                self.docked_group(ui, group, side, editor, &mut frame);
                            }
                        });
                });
            frame.docks.push((side, shown.response.rect));
        }
        for group in &layout.floating {
            self.floating_group(ctx, group, editor, &mut frame);
        }
        self.finish_docks(ctx, editor, frame);
    }

    /// A group of a dock: its names with the arrow that folds it away, and under them the
    /// pane on show.
    fn docked_group(
        &mut self,
        ui: &mut egui::Ui,
        group: &TabGroup,
        side: DockSide,
        editor: &mut Editor,
        frame: &mut DockFrame,
    ) {
        let Some(pane) = group.shown_pane() else {
            return;
        };
        ui.spacing_mut().indent = PANE_INDENT;
        let place = GroupPlace::Docked(side);
        let mut tabs = Vec::new();
        let (_, header, body) = CollapsingState::load_with_default_open(ui.ctx(), fold_id(group.id), true)
            .show_header(ui, |ui| pane_names(ui, group, place, &editor.config.interface.docks, frame, &mut tabs))
            .body(|ui| {
                ui.spacing_mut().item_spacing.y = 5.0;
                self.dock_pane(ui, pane, editor);
            });
        ui.add_space(2.0);
        let across = ui.max_rect().x_range();
        let strip = Rect::from_x_y_ranges(across, header.response.rect.y_range());
        let rect = body.map_or(strip, |body| strip.union(body.response.rect));
        frame.groups.push(DrawnGroup {
            id: group.id,
            place,
            rect: Rect::from_x_y_ranges(across, rect.y_range()),
            strip,
            tabs,
            layer: ui.layer_id(),
        });
    }

    /// A group floating over the window in a window of its own: its names, a button that
    /// hides the pane on show, and that pane, which scrolls when the window is short.
    fn floating_group(&mut self, ctx: &egui::Context, group: &TabGroup, editor: &mut Editor, frame: &mut DockFrame) {
        let Some(pane) = group.shown_pane() else {
            return;
        };
        let area = editor.viewport_area();
        let start = match self.float_at {
            Some((id, at)) if id == group.id => at,
            _ => area.center() - egui::vec2(DEFAULT_SIDE_PANEL_WIDTH, FLOATING_HEIGHT) * 0.5,
        };
        let shown = egui::Window::new(pane.label())
            .id(Id::new(("dock_window", group.id)))
            .title_bar(false)
            .collapsible(false)
            .resizable(true)
            .default_pos(start)
            .default_size([DEFAULT_SIDE_PANEL_WIDTH, FLOATING_HEIGHT])
            .min_width(*SIDE_PANEL_WIDTHS.start())
            .show(ctx, |ui| {
                let mut tabs = Vec::new();
                let names = ui.horizontal(|ui| {
                    pane_names(
                        ui,
                        group,
                        GroupPlace::Floating,
                        &editor.config.interface.docks,
                        frame,
                        &mut tabs,
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let close = egui::Button::new(egui::RichText::new(icon::X).size(12.0)).frame(false);
                        let hint = format!("Hide {}; View > Panels brings it back", pane.label());
                        if ui.add(close).on_hover_text(hint).clicked() {
                            frame.changes.push(DockChange::Put(pane, PanePlace::Hidden));
                        }
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("floating_pane")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;
                        self.dock_pane(ui, pane, editor);
                    });
                (names.response.rect, tabs)
            });
        let Some(shown) = shown else { return };
        let Some((names, tabs)) = shown.inner else { return };
        let rect = shown.response.rect;
        frame.groups.push(DrawnGroup {
            id: group.id,
            place: GroupPlace::Floating,
            rect,
            strip: Rect::from_x_y_ranges(rect.x_range(), names.y_range()),
            tabs,
            layer: shown.response.layer_id,
        });
    }

    /// Draws a pane.
    fn dock_pane(&mut self, ui: &mut egui::Ui, pane: DockPane, editor: &mut Editor) {
        match pane {
            DockPane::Selection => super::chrome::selection_section(ui, editor),
            DockPane::Texture => self.texture_section(ui, editor),
            DockPane::Transform => super::chrome::transform_section(ui, editor),
            DockPane::NewObjects => self.new_objects_section(ui, editor),
            DockPane::Visgroups => self.visgroups_section(ui, editor),
            DockPane::Unknown => {}
        }
    }

    /// Makes the changes asked for while the docks were drawn, draws what a pane being
    /// dragged would do, and does it once the pane is let go.
    fn finish_docks(&mut self, ctx: &egui::Context, editor: &mut Editor, frame: DockFrame) {
        let mut changed = false;
        for change in frame.changes {
            match change {
                DockChange::Show(pane) => {
                    editor.config.interface.docks.show_tab(pane);
                    changed = true;
                }
                DockChange::Put(pane, place) => changed |= put_pane(editor, pane, place),
                DockChange::Fold(group) => {
                    let mut fold = CollapsingState::load_with_default_open(ctx, fold_id(group), true);
                    fold.set_open(!fold.is_open());
                    fold.store(ctx);
                    ctx.request_repaint();
                }
            }
        }
        if let Some(dragged) = frame.dragged {
            let area = editor.viewport_area();
            let layout = &mut editor.config.interface.docks;
            let drop = drop_at(ctx, &frame.groups, &frame.docks, area, layout, dragged.pointer);
            if !dragged.released {
                draw_drop(ctx, &frame.groups, &frame.docks, area, drop, &dragged);
            } else {
                changed |= match drop {
                    Drop::Tab { group, index } => layout.tab_into(dragged.pane, group, index),
                    Drop::Stack { side, before } => layout.stack(dragged.pane, side, before),
                    Drop::Float => {
                        let group = layout.float(dragged.pane);
                        self.float_at = Some((group, dragged.pointer - FLOAT_GRIP));
                        true
                    }
                };
            }
        }
        if changed {
            editor.save_config();
            ctx.request_repaint();
        }
    }
}

/// Moves a pane to a place picked from a menu and keeps the docks for the next time
/// Mallet starts. Returns whether anything changed.
pub(super) fn put_pane(editor: &mut Editor, pane: DockPane, place: PanePlace) -> bool {
    let docks = &mut editor.config.interface.docks;
    if docks.place_of(pane) == place {
        return false;
    }
    docks.put(pane, place);
    editor.message = match place {
        PanePlace::Hidden => format!("{} hidden; View > Panels brings it back", pane.label()),
        PanePlace::Floating => format!("{} floats over the window", pane.label()),
        PanePlace::Docked(side) => format!("{}: {} dock", pane.label(), side.label().to_lowercase()),
    };
    true
}

/// The places a pane can take, as menu entries with the current one ticked. Picking one
/// is added to `changes`.
pub(super) fn place_entries(ui: &mut egui::Ui, pane: DockPane, docks: &DockLayout, changes: &mut Vec<DockChange>) {
    let current = docks.place_of(pane);
    for place in PanePlace::ALL {
        if ui.radio(current == place, place.label()).clicked() {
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
        DockPane::Visgroups => icon::STACK,
        DockPane::Unknown => "",
    }
}

/// The names of a group's panes in a row: the one name of a group with a single pane, or a
/// tab for each. A click shows a pane's tab, or folds a docked group whose pane is on show
/// already; a drag moves the pane; a right-click opens the menu of its places. Where each
/// name was drawn is added to `rects`.
///
/// Every name answers to the pane it stands for, wherever it is drawn, so a drag is not
/// lost when the row is laid out anew under it.
fn pane_names(
    ui: &mut egui::Ui,
    group: &TabGroup,
    place: GroupPlace,
    docks: &DockLayout,
    frame: &mut DockFrame,
    rects: &mut Vec<Rect>,
) {
    let alone = group.tabs.len() == 1;
    let padding = if alone {
        egui::Vec2::ZERO
    } else {
        egui::vec2(6.0, 2.0)
    };
    ui.spacing_mut().item_spacing.x = 2.0;
    let font = egui::TextStyle::Body.resolve(ui.style());
    for pane in group.tabs.iter().copied() {
        let shown = group.shown_pane() == Some(pane);
        let color = if shown {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().text_color()
        };
        let text = format!("{}  {}", glyph(pane), pane.label());
        let galley = ui.painter().layout_no_wrap(text, font.clone(), color);
        let (rect, _) = ui.allocate_exact_size(galley.size() + padding * 2.0, Sense::hover());
        let response = ui.interact(rect, Id::new(("dock_tab", pane)), Sense::click_and_drag());
        if !alone && (shown || response.hovered()) {
            let fill = if shown { SHOWN_TAB } else { HOVERED_TAB };
            ui.painter().rect_filled(rect, 3.0, fill);
        }
        ui.painter().galley(rect.min + padding, galley, color);
        rects.push(rect);
        if response.clicked() {
            frame.changes.push(match place {
                GroupPlace::Docked(_) if shown => DockChange::Fold(group.id),
                _ => DockChange::Show(pane),
            });
        }
        if response.dragged() || response.drag_stopped() {
            if let Some(pointer) = ui.input(|input| input.pointer.interact_pos()) {
                frame.dragged = Some(DraggedPane {
                    pane,
                    pointer,
                    released: response.drag_stopped(),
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
}

/// The edge a dock turns to the viewports, which drags to set the dock's width, up to
/// `widest`, and goes back to the starting width on a double-click. The width is saved
/// once the drag ends.
fn dock_edge(ui: &mut egui::Ui, editor: &mut Editor, side: DockSide, widest: f32) {
    let panel = ui.clip_rect();
    let (grab, line) = match side {
        DockSide::Left => (panel.right() - EDGE_GRAB..=panel.right(), panel.right() - 1.0),
        DockSide::Right => (panel.left()..=panel.left() + EDGE_GRAB, panel.left() + 1.0),
    };
    let edge = Rect::from_x_y_ranges(grab, panel.y_range());
    let response = ui
        .interact(edge, ui.id().with("dock_edge"), Sense::click_and_drag())
        .on_hover_text("Drag to resize the dock; double-click for the starting width");
    let docks = &mut editor.config.interface.docks;
    if response.dragged() {
        if let Some(pointer) = response.interact_pointer_pos() {
            let dragged = match side {
                DockSide::Left => pointer.x - panel.left(),
                DockSide::Right => panel.right() - pointer.x,
            };
            docks.set_width(side, dragged.min(widest));
        }
    }
    if response.double_clicked() {
        docks.set_width(side, DEFAULT_SIDE_PANEL_WIDTH);
        editor.save_config();
    } else if response.drag_stopped() {
        editor.save_config();
    }
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        ui.painter().vline(line, panel.y_range(), Stroke::new(2.0_f32, HOT_COLOR));
    }
}

/// What letting go of a pane at `pointer` would do, from where the groups and docks were
/// drawn. A floating group counts only where it is on top, and a dock only where nothing
/// floats over it.
fn drop_at(
    ctx: &egui::Context,
    groups: &[DrawnGroup],
    docks: &[(DockSide, Rect)],
    area: Rect,
    layout: &DockLayout,
    pointer: Pos2,
) -> Drop {
    let top = ctx.layer_id_at(pointer);
    let uncovered = top.is_none_or(|layer| layer.order == Order::Background);
    let under = groups.iter().find(|group| {
        group.rect.contains(pointer)
            && match group.place {
                GroupPlace::Floating => top == Some(group.layer),
                GroupPlace::Docked(_) => uncovered,
            }
    });
    if let Some(group) = under {
        match group.place {
            GroupPlace::Docked(side) if !group.strip.contains(pointer) => {
                let stack = layout.groups(side);
                let below = stack
                    .iter()
                    .position(|other| other.id == group.id)
                    .and_then(|at| stack.get(at + 1))
                    .map(|next| next.id);
                let before = if pointer.y < group.rect.center().y {
                    Some(group.id)
                } else {
                    below
                };
                return Drop::Stack { side, before };
            }
            _ => {
                let index = group.tabs.iter().filter(|tab| tab.center().x < pointer.x).count();
                return Drop::Tab { group: group.id, index };
            }
        }
    }
    if uncovered {
        if let Some((side, _)) = docks.iter().find(|(_, rect)| rect.contains(pointer)) {
            return Drop::Stack {
                side: *side,
                before: None,
            };
        }
        if area.contains(pointer) {
            let side = if pointer.x < area.left() + BAND {
                Some(DockSide::Left)
            } else if pointer.x > area.right() - BAND {
                Some(DockSide::Right)
            } else {
                None
            };
            if let Some(side) = side {
                return Drop::Stack { side, before: None };
            }
        }
    }
    Drop::Float
}

/// Draws what letting go of the dragged pane would do: a line where its tab or its group
/// would go, a band where it would start a dock, or the outline of the window it would
/// float in.
fn draw_drop(
    ctx: &egui::Context,
    groups: &[DrawnGroup],
    docks: &[(DockSide, Rect)],
    area: Rect,
    drop: Drop,
    dragged: &DraggedPane,
) {
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("dock_drop")));
    let line = Stroke::new(2.0_f32, HOT_COLOR);
    let hint = match drop {
        Drop::Tab { group, index } => {
            let Some(group) = groups.iter().find(|drawn| drawn.id == group) else {
                return;
            };
            painter.rect_filled(group.strip, 0.0, DROP_FILL);
            let at = match (group.tabs.get(index), group.tabs.last()) {
                (Some(tab), _) => tab.left() - 1.0,
                (None, Some(last)) => last.right() + 1.0,
                (None, None) => group.strip.left(),
            };
            painter.vline(at, group.strip.y_range(), line);
            "Share this place as a tab"
        }
        Drop::Stack { side, before } => {
            let dock = docks.iter().find(|(shown, _)| *shown == side).map(|(_, rect)| *rect);
            let above = before.and_then(|before| groups.iter().find(|group| group.id == before));
            let lowest = groups
                .iter()
                .filter(|group| group.place == GroupPlace::Docked(side))
                .map(|group| group.rect.bottom())
                .reduce(f32::max);
            match (dock, above.map(|group| group.rect.top()).or(lowest)) {
                (Some(dock), Some(at)) => {
                    painter.hline(dock.x_range(), at, line);
                }
                _ => {
                    let band = match side {
                        DockSide::Left => Rect::from_min_max(area.min, Pos2::new(area.min.x + BAND, area.max.y)),
                        DockSide::Right => Rect::from_min_max(Pos2::new(area.max.x - BAND, area.min.y), area.max),
                    };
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
            "Float here"
        }
    };
    let text = format!("{}: {hint}", dragged.pane.label());
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::WHITE);
    let at = dragged.pointer + egui::vec2(14.0, 18.0);
    let back = Rect::from_min_size(at, galley.size()).expand2(egui::vec2(6.0, 3.0));
    painter.rect_filled(back, 3.0, Color32::from_black_alpha(200));
    painter.galley(at, galley, Color32::WHITE);
}
