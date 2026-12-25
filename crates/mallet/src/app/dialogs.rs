//! Where a tool dialog is drawn: in its own window, or in a dock.
//!
//! A dialog that can be docked draws itself through [`show`] instead of showing an
//! `egui::Window` itself. While the dialog is in no group of the dock layout, [`show`]
//! shows that window, as the dialog always did, and notes when the user drags it, so the
//! docks can offer to take it. While the dialog is in a group, the docks keep room for it
//! where its tab is on show, and [`show`] draws the dialog's contents into that room, on
//! the same layer as what is around it.
//!
//! The dialog's own function runs once a frame wherever the dialog is, so what it does
//! around its window, such as following a job or stopping a sound when it closes, goes on
//! as before. Behind another tab, or in a group that is folded away, only its contents are
//! left out, as they are in a window that is rolled up.
//!
//! The docks are drawn before the dialogs, so the two tell each other what they know
//! through [`Hosts`], which is kept with egui's own data from one frame to the next: the
//! docks say which dialogs are in a group and where each one has room, and [`show`] says
//! which dialogs are open, which have just opened and which window is being dragged.

use std::collections::BTreeMap;

use eframe::egui::{self, Id, InnerResponse, LayerId, Pos2, Rect, Sense};

use crate::dock_layout::DockPane;

/// How far the contents of a docked dialog stay from the edges of their room, in points.
const MARGIN: egui::Vec2 = egui::vec2(4.0, 2.0);

/// The room a dock keeps for a dialog whose tab is on show.
#[derive(Clone, Copy)]
pub(super) struct Slot {
    pub rect: Rect,
    /// What of the room can be seen, where the dock around it scrolls.
    pub clip: Rect,
    /// The layer the dock is drawn on, which the dialog's contents join.
    pub layer: LayerId,
    /// Whether contents taller than the room scroll in it. Off where the room is as tall
    /// as the contents want, and for contents that fit themselves to their room.
    pub scroll: bool,
}

/// A dialog's own window while the user drags it, and when they let go of it.
#[derive(Clone, Copy)]
pub(super) struct DraggedWindow {
    pub pane: DockPane,
    pub pointer: Pos2,
    pub released: bool,
    /// The window's layer, which is on top where the pointer is.
    pub layer: LayerId,
}

/// What the docks and the dialogs tell each other.
#[derive(Clone, Default)]
struct Hosts {
    /// The dialogs that are in a group of the dock layout, as of the docks' latest frame.
    grouped: Vec<DockPane>,
    /// The room each dialog on show in a group has, as of the docks' latest frame.
    slots: BTreeMap<DockPane, Slot>,
    /// The frame each dialog was last open in.
    seen: BTreeMap<DockPane, u64>,
    /// How tall the contents of each dialog that takes the room it needs last were.
    natural: BTreeMap<DockPane, f32>,
    /// How wide the side dock showing each dialog is in this frame.
    dock_widths: BTreeMap<DockPane, f32>,
    /// How wide a side dock has to be for each such dialog's contents to fit, learnt when
    /// they did not.
    needed: BTreeMap<DockPane, f32>,
    /// Dialogs whose tab's cross was clicked, until they have closed themselves.
    closing: Vec<DockPane>,
    /// Dialogs that opened since the docks last asked.
    opened: Vec<DockPane>,
    /// Where the own window of a dialog that was dragged out of a dock goes, once.
    float_at: BTreeMap<DockPane, Pos2>,
    /// The dialog whose own window is being dragged, since the docks last asked.
    dragged: Option<DraggedWindow>,
}

fn with_hosts<R>(ctx: &egui::Context, read: impl FnOnce(&mut Hosts) -> R) -> R {
    ctx.data_mut(|data| read(data.get_temp_mut_or_default::<Hosts>(Id::new("dialog_hosts"))))
}

/// Starts a frame of the docks: `grouped` are the dialogs in a group of the layout, and
/// the room kept in the frame before is forgotten.
pub(super) fn begin(ctx: &egui::Context, grouped: Vec<DockPane>) {
    with_hosts(ctx, |hosts| {
        hosts.grouped = grouped;
        hosts.slots.clear();
        hosts.dock_widths.clear();
    });
}

/// Whether a dialog is open: it drew itself, or would have, in this frame or the one
/// before.
pub(super) fn is_open(ctx: &egui::Context, pane: DockPane) -> bool {
    let now = ctx.cumulative_pass_nr();
    with_hosts(ctx, |hosts| hosts.seen.get(&pane).is_some_and(|seen| seen + 1 >= now))
}

/// Whether the pointer is over room a dock kept for a dialog in the frame before, where
/// the wheel belongs to the dialog's own lists rather than to the dock.
pub(super) fn pointer_over_slot(ctx: &egui::Context) -> bool {
    let Some(pointer) = ctx.pointer_hover_pos() else {
        return false;
    };
    with_hosts(ctx, |hosts| hosts.slots.values().any(|slot| slot.rect.contains(pointer)))
}

/// Keeps room for a dialog whose tab is on show.
pub(super) fn reserve(ctx: &egui::Context, pane: DockPane, slot: Slot) {
    with_hosts(ctx, |hosts| {
        hosts.slots.insert(pane, slot);
    });
}

/// How tall the contents of a dialog that takes the room it needs were when last drawn in
/// a dock.
pub(super) fn natural_height(ctx: &egui::Context, pane: DockPane) -> Option<f32> {
    with_hosts(ctx, |hosts| hosts.natural.get(&pane).copied())
}

/// How wide a side dock has to be for a dialog's contents to fit, or nothing while they
/// have never been cut off. It is learnt only from contents that reached past their room,
/// such as a row of fields that does not wrap, so a dock that was made wider can always be
/// made narrower again.
pub(super) fn needed_width(ctx: &egui::Context, pane: DockPane) -> f32 {
    with_hosts(ctx, |hosts| hosts.needed.get(&pane).copied().unwrap_or(0.0))
}

/// Says how wide the side dock is that shows a dialog in front in this frame.
pub(super) fn dock_width(ctx: &egui::Context, pane: DockPane, width: f32) {
    with_hosts(ctx, |hosts| {
        hosts.dock_widths.insert(pane, width);
    });
}

/// Asks a docked dialog to close, as the cross of its own window would.
pub(super) fn close(ctx: &egui::Context, pane: DockPane) {
    with_hosts(ctx, |hosts| {
        if !hosts.closing.contains(&pane) {
            hosts.closing.push(pane);
        }
    });
    ctx.request_repaint();
}

/// Says where the own window of a dialog goes the next time it is shown, for one that was
/// just dragged out of a dock.
pub(super) fn float_at(ctx: &egui::Context, pane: DockPane, at: Pos2) {
    with_hosts(ctx, |hosts| {
        hosts.float_at.insert(pane, at);
    });
}

/// The dialogs that opened and the window that was dragged since this was last asked.
///
/// Room a dock kept in this frame for a dialog that then did not draw itself, because it
/// has closed, would stay empty on screen until something else made Mallet draw again, so
/// another frame is asked for when there is such room.
pub(super) fn take_news(ctx: &egui::Context) -> (Vec<DockPane>, Option<DraggedWindow>) {
    let now = ctx.cumulative_pass_nr();
    let (opened, dragged, left_empty) = with_hosts(ctx, |hosts| {
        let left_empty = hosts.slots.keys().any(|pane| hosts.seen.get(pane) != Some(&now));
        (std::mem::take(&mut hosts.opened), hosts.dragged.take(), left_empty)
    });
    if left_empty {
        ctx.request_repaint();
    }
    (opened, dragged)
}

/// Shows a dialog where the dock layout has it.
///
/// In no group, it is `egui::Window::new(title)` as `configure` sets it up, with `open`
/// as the flag its cross clears, and the result is what `egui::Window::show` gives. A
/// dialog that opens centred is put in the middle of the Mallet window when it opens. In a
/// group, the contents are drawn into the room the docks kept and the result's rectangle
/// is that room; `None` comes back, and the contents are not drawn, while the dialog's
/// tab is not on show. `open` is also cleared when the cross of the dialog's tab was
/// clicked. A docked question whose room lies under a window is shown in its own window
/// for as long, so that it is never asked out of sight.
pub(super) fn show<'open, R>(
    ctx: &egui::Context,
    pane: DockPane,
    title: impl Into<egui::WidgetText>,
    mut open: Option<&'open mut bool>,
    configure: impl FnOnce(egui::Window<'open>) -> egui::Window<'open>,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<InnerResponse<Option<R>>> {
    let title = title.into();
    let now = ctx.cumulative_pass_nr();
    let (grouped, slot, closing, float_at, was_open) = with_hosts(ctx, |hosts| {
        let was_open = hosts.seen.insert(pane, now).is_some_and(|seen| seen + 1 >= now);
        if !was_open {
            hosts.opened.push(pane);
        }
        let closing = hosts.closing.iter().position(|closed| *closed == pane);
        if let Some(at) = closing {
            hosts.closing.remove(at);
        }
        (
            hosts.grouped.contains(&pane),
            hosts.slots.get(&pane).copied(),
            closing.is_some(),
            hosts.float_at.remove(&pane),
            was_open,
        )
    });
    if grouped {
        if let (true, Some(open)) = (closing, open.as_deref_mut()) {
            *open = false;
        }
        let Some(slot) = slot else {
            if !was_open {
                ctx.request_repaint();
            }
            return None;
        };
        if !(pane.is_question() && is_covered(ctx, &slot)) {
            return Some(show_docked(ctx, pane, title, slot, add_contents));
        }
    }
    let window = configure(egui::Window::new(title));
    let window = match open {
        Some(open) => window.open(open),
        None => window,
    };
    let window = if pane.opens_centred() {
        let middle = ctx.screen_rect().center();
        let window = window.pivot(egui::Align2::CENTER_CENTER).default_pos(middle);
        if was_open { window } else { window.current_pos(middle) }
    } else {
        window
    };
    let window = match float_at {
        Some(at) => window.current_pos(at),
        None => window,
    };
    let shown = window.show(ctx, add_contents);
    if let Some(shown) = &shown {
        let response = &shown.response;
        let pointer = ctx.input(|input| input.pointer.interact_pos());
        if let (true, Some(pointer)) = (response.dragged() || response.drag_stopped(), pointer) {
            let dragged = DraggedWindow {
                pane,
                pointer,
                released: response.drag_stopped(),
                layer: response.layer_id,
            };
            with_hosts(ctx, |hosts| hosts.dragged = Some(dragged));
        }
    }
    shown
}

/// Whether a window lies over the middle of the room a dock kept, so what is drawn there
/// would not be seen. Menus and other pop-ups do not count: they close by themselves.
fn is_covered(ctx: &egui::Context, slot: &Slot) -> bool {
    let middle = slot.rect.intersect(slot.clip).center();
    ctx.layer_id_at(middle)
        .is_some_and(|top| top != slot.layer && top.order == egui::Order::Middle)
}

/// Draws a dialog's contents into the room a dock kept for it. A browser's title, which
/// says what a pick is for, heads its contents.
fn show_docked<R>(
    ctx: &egui::Context,
    pane: DockPane,
    title: egui::WidgetText,
    slot: Slot,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> InnerResponse<Option<R>> {
    let room = slot.rect.shrink2(MARGIN);
    let builder = egui::UiBuilder::new().layer_id(slot.layer).max_rect(room);
    let mut ui = egui::Ui::new(ctx.clone(), Id::new(("docked_dialog", pane)), builder);
    ui.set_clip_rect(slot.rect.intersect(slot.clip));
    let response = ui.interact(slot.rect, ui.id().with("room"), Sense::hover());
    if pane.is_browser() {
        ui.label(egui::RichText::new(title.text()).small().weak());
    }
    let inner = if slot.scroll {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut ui, add_contents)
            .inner
    } else {
        add_contents(&mut ui)
    };
    if !pane.fills() {
        let lacking = ui.min_rect().width() - room.width();
        let height = ui.min_rect().height() + MARGIN.y * 2.0;
        with_hosts(ctx, |hosts| {
            hosts.natural.insert(pane, height);
            if let (false, true, Some(dock)) = (slot.scroll, lacking > 0.5, hosts.dock_widths.get(&pane).copied()) {
                let needed = hosts.needed.entry(pane).or_insert(0.0);
                *needed = needed.max(dock + lacking);
            }
        });
    }
    InnerResponse::new(Some(inner), response)
}
