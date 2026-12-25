//! Moving and hiding the bars around the viewports.
//!
//! The toolbar and the map tabs sit along the top or the bottom of the window, and the
//! tool palette along its left or right side; any of them can be hidden. Each has a grip
//! that drags to the other side, a right-click menu, and an entry under View > Panels,
//! which is also where a hidden one is brought back. The same menu lists the panes of the
//! object panel, whose docks are in `docks`. Mallet keeps the places in its settings.

use eframe::egui::{self, Color32, CursorIcon, Id, LayerId, Order, Pos2, Rect, RichText, Sense, Stroke, StrokeKind};
use egui_phosphor::regular as icon;

use super::docks;
use crate::config::{PanelOptions, PanelPlace};
use crate::dock_layout::DockPane;
use crate::editor::Editor;

/// How thick the band is that shows where a dragged bar or panel would go, in points.
const BAND: f32 = 34.0;
const BAND_FILL: Color32 = Color32::from_rgba_premultiplied(36, 60, 88, 110);
const BAND_STROKE: Color32 = Color32::from_rgb(90, 150, 220);
/// The colour of a grip at rest and under the pointer.
const GRIP_COLOR: Color32 = Color32::from_gray(110);
const GRIP_HOT_COLOR: Color32 = Color32::from_gray(210);

/// A bar the user can move or hide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Panel {
    Toolbar,
    Tabs,
    ToolPalette,
}

impl Panel {
    pub(super) const ALL: [Panel; 3] = [Self::Toolbar, Self::Tabs, Self::ToolPalette];

    /// The panel's name in menus.
    pub(super) fn label(self) -> &'static str {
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

    /// The places the panel can take.
    fn places(self) -> [PanelPlace; 3] {
        if self.is_bar() {
            PanelPlace::BAR
        } else {
            PanelPlace::SIDE
        }
    }

    /// Where the panel is now.
    pub(super) fn place(self, panels: &PanelOptions) -> PanelPlace {
        match self {
            Self::Toolbar => panels.toolbar(),
            Self::Tabs => panels.tabs(),
            Self::ToolPalette => panels.tool_palette(),
        }
    }

    fn set_place(self, panels: &mut PanelOptions, place: PanelPlace) {
        match self {
            Self::Toolbar => panels.toolbar = place,
            Self::Tabs => panels.tabs = place,
            Self::ToolPalette => panels.tool_palette = place,
        }
    }

    /// The side of the window `pointer` is on, among the sides the panel can take.
    fn place_at(self, screen: Rect, pointer: Pos2) -> PanelPlace {
        let center = screen.center();
        match (self.is_bar(), pointer.y < center.y, pointer.x < center.x) {
            (true, true, _) => PanelPlace::Top,
            (true, false, _) => PanelPlace::Bottom,
            (false, _, true) => PanelPlace::Left,
            (false, _, false) => PanelPlace::Right,
        }
    }
}

/// Moves a panel and keeps its place for the next time Mallet starts.
fn move_panel(editor: &mut Editor, panel: Panel, place: PanelPlace) {
    if panel.place(&editor.config.interface.panels) == place {
        return;
    }
    panel.set_place(&mut editor.config.interface.panels, place);
    editor.message = match place {
        PanelPlace::Hidden => format!("{} hidden; View > Panels brings it back", panel.label()),
        _ => format!("{}: {}", panel.label(), place.label().to_lowercase()),
    };
    editor.save_config();
}

/// The places a panel can take, as menu entries with the current one ticked.
pub(super) fn place_entries(ui: &mut egui::Ui, panel: Panel, editor: &mut Editor) {
    let current = panel.place(&editor.config.interface.panels);
    for place in panel.places() {
        if ui.radio(current == place, place.label()).clicked() {
            move_panel(editor, panel, place);
            ui.close_menu();
        }
    }
}

/// The View menu's Panels entries: a submenu of places for each bar and for each pane of
/// the object panel, and a reset.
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

/// The grip of a panel: a few dots that drag to the other side of the window to move the
/// panel there, and open its menu of places on a right-click. `area` is the part of the
/// window the viewports take, whose edge is lit where the panel would go.
pub(super) fn grip(ui: &mut egui::Ui, panel: Panel, area: Rect, editor: &mut Editor) {
    let glyph = if panel.is_bar() { icon::DOTS_SIX_VERTICAL } else { icon::DOTS_SIX };
    let size = if panel.is_bar() { egui::vec2(12.0, 22.0) } else { egui::vec2(22.0, 12.0) };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let response = response.on_hover_text(format!(
        "Drag to the other side of the window to move the {}; right-click to move or hide it",
        panel.label().to_lowercase()
    ));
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
        .map(|pointer| panel.place_at(ui.ctx().screen_rect(), pointer));
    if let (true, Some(place)) = (response.dragged(), target) {
        draw_band(ui.ctx(), area, place);
    }
    if let (true, Some(place)) = (response.drag_stopped(), target) {
        move_panel(editor, panel, place);
    }
    response.context_menu(|ui| {
        ui.label(RichText::new(panel.label()).strong());
        place_entries(ui, panel, editor);
    });
}

/// Lights the edge of the viewport area a dragged panel would sit against.
fn draw_band(ctx: &egui::Context, area: Rect, place: PanelPlace) {
    let band = match place {
        PanelPlace::Top => Rect::from_min_max(area.min, Pos2::new(area.max.x, area.min.y + BAND)),
        PanelPlace::Bottom => Rect::from_min_max(Pos2::new(area.min.x, area.max.y - BAND), area.max),
        PanelPlace::Left => Rect::from_min_max(area.min, Pos2::new(area.min.x + BAND, area.max.y)),
        PanelPlace::Right => Rect::from_min_max(Pos2::new(area.max.x - BAND, area.min.y), area.max),
        PanelPlace::Hidden => return,
    };
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("panel_drop")));
    painter.rect_filled(band, 0.0, BAND_FILL);
    painter.rect_stroke(band.shrink(1.0), 0.0, Stroke::new(2.0_f32, BAND_STROKE), StrokeKind::Inside);
}
