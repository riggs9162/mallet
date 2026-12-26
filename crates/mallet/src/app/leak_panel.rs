//! The Leak panel, shown while a leak line is loaded: the entity that leaks, the hole it
//! gets out through, a walk along the line and the way to check again. Also draws the
//! line over the 2D and 3D views, on top of the map so walls do not hide it, with arrows
//! the way the leak runs and markers at both ends.

use eframe::egui::{self, Align2, Color32, FontId, Painter, Pos2, Rect, RichText, Stroke};
use egui_phosphor::regular as icon;
use glam::DVec3;

use super::MalletApp;
use crate::dock_layout::DockPane;
use crate::editor::Editor;
use crate::keymap::Action;
use crate::leak::{point_text, Leak};
use crate::view2d::View2D;
use crate::view3d::Camera3D;

/// The leak line, red as in Hammer.
const LINE: Color32 = Color32::from_rgb(255, 40, 40);
/// The leak line when it may be out of date.
const STALE_LINE: Color32 = Color32::from_rgb(230, 150, 50);
/// The segment the walk is on.
const WALK: Color32 = Color32::from_rgb(255, 220, 60);
/// The marker at the entity that leaks.
const SOURCE: Color32 = Color32::from_rgb(90, 200, 110);
/// The marker at the hole.
const HOLE: Color32 = Color32::WHITE;
const MUTED: Color32 = Color32::from_gray(150);
/// How wide the line is drawn, in pixels.
const LINE_WIDTH: f32 = 2.5;
/// How long a segment must be on screen, in pixels, to carry an arrow.
const ARROW_ROOM: f32 = 40.0;
/// Half the length of an arrow, in pixels.
const ARROW_SIZE: f32 = 6.0;
/// The panel's width.
const PANEL_WIDTH: f32 = 320.0;

/// What a button in the Leak panel asks for.
enum Command {
    Action(Action),
    SelectSource,
    SelectAround,
}

impl MalletApp {
    /// Draws the Leak panel while a leak line is loaded.
    pub(super) fn leak_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let Some(leak) = &editor.pointfile else { return };
        let stale = editor.leak_stale();
        let mut commands = Vec::new();
        let start = ctx.screen_rect().right_top() + egui::vec2(-PANEL_WIDTH - 24.0, 64.0);
        super::dialogs::show(
            ctx,
            DockPane::Leak,
            format!("{} Leak", icon::DROP),
            None,
            |window| {
                window
                    .id(egui::Id::new("leak_panel"))
                    .default_pos(start)
                    .default_width(PANEL_WIDTH)
                    .resizable(false)
                    .collapsible(true)
            },
            |ui| leak_contents(ui, leak, stale, &mut commands),
        );
        for command in commands {
            match command {
                Command::Action(action) => self.dispatch(action, editor),
                Command::SelectSource => editor.select_leak_source(),
                Command::SelectAround => editor.select_hole_brushes(),
            }
        }
    }
}

fn leak_contents(ui: &mut egui::Ui, leak: &Leak, stale: bool, commands: &mut Vec<Command>) {
    ui.label(RichText::new("The map leaks.").color(LINE).strong());
    if stale {
        ui.label(
            RichText::new("The map changed after this line was traced, so it may be out of date. Check again.")
                .color(STALE_LINE),
        );
    }
    ui.add_space(4.0);
    match &leak.source {
        Some(source) => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("From").color(MUTED));
                ui.label(source.label());
                if ui.small_button("Select").clicked() {
                    commands.push(Command::SelectSource);
                }
            });
            if !source.enclosed {
                ui.label(
                    RichText::new(
                        "The map's walls do not close around it: it most likely stands outside the map. Move it inside.",
                    )
                    .color(STALE_LINE),
                );
            }
        }
        None => {
            ui.label(RichText::new("No entity stands at the start of the line.").color(MUTED));
        }
    }
    match &leak.hole {
        Some(hole) => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Hole near").color(MUTED));
                ui.label(point_text(hole.point));
                if ui.small_button("Go to").clicked() {
                    commands.push(Command::Action(Action::GoToLeak));
                }
            });
            if !hole.around.is_empty() {
                let text = format!("Select the {} brushes around it", hole.around.len());
                if ui.small_button(text).clicked() {
                    commands.push(Command::SelectAround);
                }
            }
            for note in &hole.notes {
                ui.label(RichText::new(format!("{} {note}", icon::INFO)).color(STALE_LINE));
            }
        }
        None if leak.source.as_ref().is_some_and(|source| !source.enclosed) => {}
        None => {
            ui.label(
                RichText::new(
                    "Mallet could not find the hole itself. Follow the line in the 3D view \
                     from the entity: the hole is where the line leaves the map.",
                )
                .color(MUTED),
            );
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        let first = leak.step == 0;
        let last = leak.step + 1 >= leak.points.len();
        if ui
            .add_enabled(!first, egui::Button::new(icon::CARET_LEFT))
            .on_hover_text("Back towards the entity (Alt+Page Up)")
            .clicked()
        {
            commands.push(Command::Action(Action::PreviousLeakPoint));
        }
        ui.label(format!("Point {} of {}", leak.step + 1, leak.points.len()));
        if ui
            .add_enabled(!last, egui::Button::new(icon::CARET_RIGHT))
            .on_hover_text("Out towards the void (Alt+Page Down)")
            .clicked()
        {
            commands.push(Command::Action(Action::NextLeakPoint));
        }
    });
    ui.horizontal(|ui| {
        if ui
            .button(format!("{} Check again", icon::ARROW_CLOCKWISE))
            .on_hover_text("Run VBSP alone on the map (Ctrl+F9)")
            .clicked()
        {
            commands.push(Command::Action(Action::CheckForLeaks));
        }
        if ui.button(format!("{} Unload", icon::EYE_SLASH)).clicked() {
            commands.push(Command::Action(Action::UnloadPointfile));
        }
    });
}

/// Draws the leak line over a 3D view.
pub(super) fn draw_leak_3d(painter: &Painter, camera: &Camera3D, rect: Rect, editor: &Editor) {
    let Some(leak) = &editor.pointfile else { return };
    draw_leak(
        painter,
        leak,
        editor.leak_stale(),
        |a, b| camera.project_segment(rect, a, b),
        |point| camera.project(rect, point),
    );
}

/// Draws the leak line over a 2D view.
pub(super) fn draw_leak_2d(painter: &Painter, view: &View2D, rect: Rect, editor: &Editor) {
    let Some(leak) = &editor.pointfile else { return };
    let to_screen = |point: DVec3| view.to_screen(rect, view.axis.project(point));
    draw_leak(
        painter,
        leak,
        editor.leak_stale(),
        |a, b| Some([to_screen(a), to_screen(b)]),
        |point| Some(to_screen(point)),
    );
}

/// Draws the line, its arrows and the markers at its ends, the hole and the walk, through
/// whatever projection the view uses.
fn draw_leak(
    painter: &Painter,
    leak: &Leak,
    stale: bool,
    segment: impl Fn(DVec3, DVec3) -> Option<[Pos2; 2]>,
    point: impl Fn(DVec3) -> Option<Pos2>,
) {
    let color = if stale { STALE_LINE } else { LINE };
    for (index, pair) in leak.points.windows(2).enumerate() {
        let Some([a, b]) = segment(pair[0], pair[1]) else {
            continue;
        };
        let walked = index == leak.step;
        let stroke = Stroke::new(
            if walked { LINE_WIDTH + 1.0 } else { LINE_WIDTH },
            if walked { WALK } else { color },
        );
        painter.line_segment([a, b], stroke);
        draw_arrow(painter, a, b, stroke.color);
    }
    for at in leak.points.iter().filter_map(|at| point(*at)) {
        painter.circle_filled(at, 2.5, color);
    }
    if let Some(at) = leak.points.get(leak.step).and_then(|at| point(*at)) {
        painter.circle_stroke(at, 7.0, Stroke::new(1.5_f32, WALK));
    }
    if let Some(at) = leak.points.last().and_then(|at| point(*at)) {
        label(painter, at, "void", MUTED);
    }
    if let Some(at) = leak.points.first().and_then(|at| point(*at)) {
        painter.circle_filled(at, 6.0, SOURCE);
        let text = leak
            .source
            .as_ref()
            .map_or_else(|| "leak starts here".to_owned(), |source| source.label());
        label(painter, at, &text, SOURCE);
    }
    if let Some(at) = leak.hole.as_ref().and_then(|hole| point(hole.point)) {
        painter.circle_stroke(at, 11.0, Stroke::new(2.0_f32, HOLE));
        painter.circle_stroke(at, 14.0, Stroke::new(1.5_f32, color));
        label(painter, at, "hole", HOLE);
    }
}

/// An arrowhead halfway along a segment, pointing the way it runs, when the segment is
/// long enough on screen.
fn draw_arrow(painter: &Painter, a: Pos2, b: Pos2, color: Color32) {
    let along = b - a;
    let length = along.length();
    if length < ARROW_ROOM {
        return;
    }
    let forward = along / length;
    let side = egui::vec2(-forward.y, forward.x);
    let tip = a + along * 0.5 + forward * ARROW_SIZE;
    let back = tip - forward * ARROW_SIZE * 2.0;
    let stroke = Stroke::new(2.0_f32, color);
    painter.line_segment([tip, back + side * ARROW_SIZE], stroke);
    painter.line_segment([tip, back - side * ARROW_SIZE], stroke);
}

/// A label beside a marker, with a dark shadow so it reads over any texture.
fn label(painter: &Painter, at: Pos2, text: &str, color: Color32) {
    let font = FontId::proportional(12.0);
    let place = at + egui::vec2(12.0, -16.0);
    painter.text(
        place + egui::vec2(1.0, 1.0),
        Align2::LEFT_TOP,
        text,
        font.clone(),
        Color32::BLACK,
    );
    painter.text(place, Align2::LEFT_TOP, text, font, color);
}
