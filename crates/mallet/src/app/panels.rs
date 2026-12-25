//! Moving, floating and hiding the bars around the viewports.
//!
//! The toolbar and the map tabs sit along the top or the bottom of the window, and the
//! tool palette along its left or right side; any of them can be hidden, and the toolbar
//! and the tool palette can also float over the window. Each has a grip that drags to
//! where it should go, a right-click menu, and an entry under View > Panels, which is also
//! where a hidden one is brought back. The same menu lists the panes of the object panel,
//! whose docks are in `docks`. Mallet keeps the places in its settings.

use eframe::egui::{self, Color32, CursorIcon, Id, LayerId, Order, Pos2, Rect, RichText, Sense, Stroke, StrokeKind};
use egui_phosphor::regular as icon;

use super::docks;
use crate::config::{PanelOptions, PanelPlace};
use crate::dock_layout::DockPane;
use crate::editor::Editor;

/// How thick the band is that shows where a dragged bar would go, in points.
const BAND: f32 = 34.0;
const BAND_FILL: Color32 = Color32::from_rgba_premultiplied(36, 60, 88, 110);
const BAND_STROKE: Color32 = Color32::from_rgb(90, 150, 220);
/// The colour of a grip at rest and under the pointer.
const GRIP_COLOR: Color32 = Color32::from_gray(110);
const GRIP_HOT_COLOR: Color32 = Color32::from_gray(210);
/// How far from an edge of the window, as a share of its size, a bar that can float is
/// docked against that edge when its grip is let go. Further in, it floats.
const DOCK_SHARE: f32 = 0.25;
/// The outline drawn under the pointer where a bar would float, in points.
const FLOAT_OUTLINE: egui::Vec2 = egui::vec2(120.0, 40.0);

/// A bar the user can move or hide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Panel {
    Toolbar,
    Tabs,
    ToolPalette,
}

/// Where a bar can be put: against a side of the window, hidden, or floating over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    At(PanelPlace),
    Floating,
}

impl Spot {
    /// The spot's name in menus and Mallet Options.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::At(place) => place.label(),
            Self::Floating => "Floating",
        }
    }
}

impl Panel {
    pub(crate) const ALL: [Panel; 3] = [Self::Toolbar, Self::Tabs, Self::ToolPalette];

    /// The panel's name in menus.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Toolbar => "Toolbar",
            Self::Tabs => "Map Tabs",
            Self::ToolPalette => "Tool Palette",
        }
    }

    /// Whether the panel runs across the window rather than down it.
    fn is_bar(self) -> bool {
        matches!(self, Self::Toolbar | Self::Tabs)
    }

    /// Whether the panel can float over the window.
    fn can_float(self) -> bool {
        matches!(self, Self::Toolbar | Self::ToolPalette)
    }

    /// The spots the panel can take, in the order menus list them.
    pub(crate) fn spots(self) -> Vec<Spot> {
        let sides = if self.is_bar() {
            PanelPlace::BAR
        } else {
            PanelPlace::SIDE
        };
        let mut spots: Vec<Spot> = sides.into_iter().map(Spot::At).collect();
        if self.can_float() {
            spots.insert(spots.len() - 1, Spot::Floating);
        }
        spots
    }

    /// Whether the panel floats over the window now.
    pub(super) fn floats(self, panels: &PanelOptions) -> bool {
        match self {
            Self::Toolbar => panels.toolbar_floating,
            Self::ToolPalette => panels.tool_palette_floating,
            Self::Tabs => false,
        }
    }

    /// Where the panel is now.
    pub(crate) fn spot(self, panels: &PanelOptions) -> Spot {
        if self.floats(panels) {
            return Spot::Floating;
        }
        Spot::At(match self {
            Self::Toolbar => panels.toolbar(),
            Self::Tabs => panels.tabs(),
            Self::ToolPalette => panels.tool_palette(),
        })
    }

    /// Puts the panel in a spot. A floating panel keeps the side it was docked on last,
    /// which is where a version of Mallet without floating bars shows it.
    pub(crate) fn set_spot(self, panels: &mut PanelOptions, spot: Spot) {
        let floating = spot == Spot::Floating && self.can_float();
        match self {
            Self::Toolbar => panels.toolbar_floating = floating,
            Self::ToolPalette => panels.tool_palette_floating = floating,
            Self::Tabs => {}
        }
        let Spot::At(place) = spot else { return };
        match self {
            Self::Toolbar => panels.toolbar = place,
            Self::Tabs => panels.tabs = place,
            Self::ToolPalette => panels.tool_palette = place,
        }
    }

    /// Where letting go of the panel's grip at `pointer` puts it: against the side of the
    /// window the pointer is nearest, or floating when the panel can float and the pointer
    /// is further than [`DOCK_SHARE`] from both of its sides.
    fn spot_at(self, screen: Rect, pointer: Pos2) -> Spot {
        let (along, first, second) = if self.is_bar() {
            (
                (pointer.y - screen.top()) / screen.height().max(1.0),
                PanelPlace::Top,
                PanelPlace::Bottom,
            )
        } else {
            (
                (pointer.x - screen.left()) / screen.width().max(1.0),
                PanelPlace::Left,
                PanelPlace::Right,
            )
        };
        let edge = if self.can_float() { DOCK_SHARE } else { 0.5 };
        if along < edge {
            Spot::At(first)
        } else if along >= 1.0 - edge {
            Spot::At(second)
        } else {
            Spot::Floating
        }
    }
}

/// The name under which the place a bar was just let go of to float is kept until its
/// window is drawn there.
fn float_at_id(panel: Panel) -> Id {
    Id::new(("bar_float_at", panel))
}

/// Where a bar that was just dropped to float should put its window, once.
pub(super) fn take_float_at(ctx: &egui::Context, panel: Panel) -> Option<Pos2> {
    ctx.data_mut(|data| data.remove_temp::<Pos2>(float_at_id(panel)))
}

/// Moves a panel and keeps its place for the next time Mallet starts.
fn move_panel(editor: &mut Editor, panel: Panel, spot: Spot) {
    if panel.spot(&editor.config.interface.panels) == spot {
        return;
    }
    panel.set_spot(&mut editor.config.interface.panels, spot);
    editor.message = match spot {
        Spot::At(PanelPlace::Hidden) => format!("{} hidden; View > Panels brings it back", panel.label()),
        Spot::Floating => format!("{} floats over the window", panel.label()),
        Spot::At(place) => format!("{}: {}", panel.label(), place.label().to_lowercase()),
    };
    editor.save_config();
}

/// The spots a panel can take, as menu entries with the current one ticked.
pub(super) fn place_entries(ui: &mut egui::Ui, panel: Panel, editor: &mut Editor) {
    let current = panel.spot(&editor.config.interface.panels);
    for spot in panel.spots() {
        if ui.radio(current == spot, spot.label()).clicked() {
            move_panel(editor, panel, spot);
            ui.close_menu();
        }
    }
}

/// The View menu's Panels entries: a submenu of places for each bar, for each part of the
/// object panel and, under Dialogs, for each dialog by its kind, and a reset.
pub(super) fn panels_menu(ui: &mut egui::Ui, editor: &mut Editor) {
    for panel in Panel::ALL {
        ui.menu_button(panel.label(), |ui| place_entries(ui, panel, editor));
    }
    ui.separator();
    let mut changes = Vec::new();
    for pane in DockPane::ALL {
        ui.menu_button(pane.label(), |ui| {
            docks::place_entries(ui, pane, &editor.config.interface.docks, &mut changes);
        });
    }
    ui.menu_button("Dialogs", |ui| {
        for (kind, panes) in DockPane::dialog_menus() {
            ui.menu_button(kind, |ui| {
                for pane in panes {
                    ui.menu_button(pane.label(), |ui| {
                        docks::place_entries(ui, *pane, &editor.config.interface.docks, &mut changes);
                    });
                }
            });
        }
    });
    let mut changed = false;
    for change in changes {
        if let docks::DockChange::Put(pane, place) = change {
            changed |= docks::put_pane(editor, pane, place);
        }
    }
    if changed {
        editor.save_config();
    }
    ui.separator();
    if ui.button("Reset Panels").clicked() {
        editor.config.interface.panels = PanelOptions::default();
        editor.config.interface.docks.reset();
        editor.message = "Panels back in their starting places".to_owned();
        editor.save_config();
        ui.close_menu();
    }
}

/// Makes the empty parts of a panel open its menu of places on a right-click. Call it
/// before the panel's contents, so their own clicks win.
pub(super) fn background_menu(ui: &mut egui::Ui, panel: Panel, editor: &mut Editor) {
    let response = ui.interact(ui.max_rect(), ui.id().with("panel_background"), Sense::click());
    response.context_menu(|ui| {
        ui.label(RichText::new(panel.label()).strong());
        place_entries(ui, panel, editor);
    });
}

/// The grip of a panel: a few dots that drag to a side of the window to put the panel
/// there, or into the middle to let it float where they are let go, and open its menu of
/// places on a right-click. `area` is the part of the window the viewports take, whose
/// edge is lit where the panel would go.
pub(super) fn grip(ui: &mut egui::Ui, panel: Panel, area: Rect, editor: &mut Editor) {
    let glyph = if panel.is_bar() { icon::DOTS_SIX_VERTICAL } else { icon::DOTS_SIX };
    let size = if panel.is_bar() { egui::vec2(12.0, 22.0) } else { egui::vec2(22.0, 12.0) };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let hint = if panel.can_float() {
        "Drag to a side of the window to put the {} there, or into the middle to let it float; \
         right-click to move or hide it"
    } else {
        "Drag to the other side of the window to move the {}; right-click to move or hide it"
    };
    let response = response.on_hover_text(hint.replace("{}", &panel.label().to_lowercase()));
    let hot = response.hovered() || response.dragged();
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional(14.0),
        if hot { GRIP_HOT_COLOR } else { GRIP_COLOR },
    );
    if hot {
        ui.ctx().set_cursor_icon(if response.dragged() {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        });
    }
    let pointer = ui.input(|input| input.pointer.interact_pos());
    let target = pointer
        .filter(|_| response.dragged() || response.drag_stopped())
        .map(|pointer| (panel.spot_at(ui.ctx().screen_rect(), pointer), pointer));
    if let (true, Some((spot, pointer))) = (response.dragged(), target) {
        draw_target(ui.ctx(), area, spot, pointer);
    }
    if let (true, Some((spot, pointer))) = (response.drag_stopped(), target) {
        if spot == Spot::Floating {
            let corner = pointer - rect.size() * 0.5;
            ui.ctx().data_mut(|data| data.insert_temp(float_at_id(panel), corner));
            ui.ctx().request_repaint();
        }
        move_panel(editor, panel, spot);
    }
    response.context_menu(|ui| {
        ui.label(RichText::new(panel.label()).strong());
        place_entries(ui, panel, editor);
    });
}

/// Lights the edge of the viewport area a dragged panel would sit against, or draws an
/// outline under the pointer where it would float.
fn draw_target(ctx: &egui::Context, area: Rect, spot: Spot, pointer: Pos2) {
    let target = match spot {
        Spot::At(PanelPlace::Top) => Rect::from_min_max(area.min, Pos2::new(area.max.x, area.min.y + BAND)),
        Spot::At(PanelPlace::Bottom) => Rect::from_min_max(Pos2::new(area.min.x, area.max.y - BAND), area.max),
        Spot::At(PanelPlace::Left) => Rect::from_min_max(area.min, Pos2::new(area.min.x + BAND, area.max.y)),
        Spot::At(PanelPlace::Right) => Rect::from_min_max(Pos2::new(area.max.x - BAND, area.min.y), area.max),
        Spot::At(PanelPlace::Hidden) => return,
        Spot::Floating => Rect::from_min_size(pointer - egui::vec2(8.0, 12.0), FLOAT_OUTLINE),
    };
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("panel_drop")));
    painter.rect_filled(target, 0.0, BAND_FILL);
    painter.rect_stroke(target.shrink(1.0), 0.0, Stroke::new(2.0_f32, BAND_STROKE), StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1600.0, 1000.0));

    #[test]
    fn a_grip_docks_near_a_side_and_floats_in_the_middle() {
        assert_eq!(Panel::Toolbar.spot_at(SCREEN, Pos2::new(800.0, 100.0)), Spot::At(PanelPlace::Top));
        assert_eq!(Panel::Toolbar.spot_at(SCREEN, Pos2::new(800.0, 500.0)), Spot::Floating);
        assert_eq!(Panel::Toolbar.spot_at(SCREEN, Pos2::new(800.0, 900.0)), Spot::At(PanelPlace::Bottom));
        assert_eq!(Panel::ToolPalette.spot_at(SCREEN, Pos2::new(100.0, 500.0)), Spot::At(PanelPlace::Left));
        assert_eq!(Panel::ToolPalette.spot_at(SCREEN, Pos2::new(900.0, 500.0)), Spot::Floating);
        assert_eq!(Panel::ToolPalette.spot_at(SCREEN, Pos2::new(1500.0, 500.0)), Spot::At(PanelPlace::Right));
        assert_eq!(Panel::Tabs.spot_at(SCREEN, Pos2::new(800.0, 450.0)), Spot::At(PanelPlace::Top));
        assert_eq!(Panel::Tabs.spot_at(SCREEN, Pos2::new(800.0, 550.0)), Spot::At(PanelPlace::Bottom));
    }

    #[test]
    fn a_floating_bar_keeps_the_side_it_was_docked_on() {
        let mut panels = PanelOptions::default();
        Panel::Toolbar.set_spot(&mut panels, Spot::At(PanelPlace::Bottom));
        Panel::Toolbar.set_spot(&mut panels, Spot::Floating);
        assert_eq!(Panel::Toolbar.spot(&panels), Spot::Floating);
        assert_eq!(panels.toolbar(), PanelPlace::Bottom);
        Panel::Toolbar.set_spot(&mut panels, Spot::At(PanelPlace::Hidden));
        assert_eq!(Panel::Toolbar.spot(&panels), Spot::At(PanelPlace::Hidden));

        Panel::Tabs.set_spot(&mut panels, Spot::Floating);
        assert_eq!(Panel::Tabs.spot(&panels), Spot::At(PanelPlace::Top), "the map tabs do not float");
        assert_eq!(Panel::Tabs.spots().len(), 3);
        assert_eq!(Panel::ToolPalette.spots()[2], Spot::Floating);
    }
}
