//! The lines between the four viewports, which drag to resize them: the upright line
//! moves the split between the left and right viewports, the level line the split between
//! the top and bottom ones, and the point where they cross moves both. Double-clicking one
//! puts it back in the middle. Where they meet is kept in the interface options, so the
//! layout comes back the next time Mallet starts.

use eframe::egui::{self, Color32, CursorIcon, Id, Pos2, Rect, Sense, Stroke};

use crate::editor::{self, Editor, VIEWPORT_GAP};

/// How far either side of a line the pointer can grab it, in points.
const LINE_GRAB: f32 = 4.0;
/// How far either side of the crossing point the pointer can grab both lines, in points.
const CROSSING_GRAB: f32 = 9.0;
/// The colour a line takes while the pointer is over it or drags it.
const HOT_COLOR: Color32 = Color32::from_rgb(90, 150, 220);

/// Which split a handle moves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    Columns,
    Rows,
    Both,
}

impl Handle {
    fn moves_columns(self) -> bool {
        matches!(self, Handle::Columns | Handle::Both)
    }

    fn moves_rows(self) -> bool {
        matches!(self, Handle::Rows | Handle::Both)
    }

    fn cursor(self) -> CursorIcon {
        match self {
            Handle::Columns => CursorIcon::ResizeHorizontal,
            Handle::Rows => CursorIcon::ResizeVertical,
            Handle::Both => CursorIcon::Move,
        }
    }
}

/// Lets the lines between the viewports of `area` be dragged, and draws them lit while
/// they are under the pointer. Call it after the viewports themselves, so the handles sit
/// on top of them.
pub(super) fn viewport_splitters(ui: &mut egui::Ui, area: Rect, editor: &mut Editor) {
    let mid = editor::split_point(area, VIEWPORT_GAP, editor.config.interface.split());
    let crossing = Rect::from_center_size(mid, egui::Vec2::splat(CROSSING_GRAB * 2.0));
    let columns = |y_range: egui::Rangef| Rect::from_x_y_ranges(mid.x - LINE_GRAB..=mid.x + LINE_GRAB, y_range);
    let rows = |x_range: egui::Rangef| Rect::from_x_y_ranges(x_range, mid.y - LINE_GRAB..=mid.y + LINE_GRAB);
    let handles = [
        (
            Handle::Columns,
            0,
            columns(egui::Rangef::new(area.top(), crossing.top())),
        ),
        (
            Handle::Columns,
            1,
            columns(egui::Rangef::new(crossing.bottom(), area.bottom())),
        ),
        (Handle::Rows, 0, rows(egui::Rangef::new(area.left(), crossing.left()))),
        (Handle::Rows, 1, rows(egui::Rangef::new(crossing.right(), area.right()))),
        (Handle::Both, 0, crossing),
    ];
    let mut hot = None;
    for (handle, part, rect) in handles {
        let response = ui.interact(
            rect,
            Id::new(("viewport_splitter", handle as u8, part)),
            Sense::click_and_drag(),
        );
        if response.hovered() || response.dragged() {
            hot = Some(handle);
        }
        if response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                move_split(editor, area, handle, pointer);
            }
        }
        if response.double_clicked() {
            let split = &mut editor.config.interface.viewport_split;
            if handle.moves_columns() {
                split[0] = 0.5;
            }
            if handle.moves_rows() {
                split[1] = 0.5;
            }
            editor.save_config();
        } else if response.drag_stopped() {
            editor.save_config();
        }
    }
    let Some(handle) = hot else { return };
    ui.ctx().set_cursor_icon(handle.cursor());
    let painter = ui.painter_at(area);
    let stroke = Stroke::new(VIEWPORT_GAP, HOT_COLOR);
    if handle.moves_columns() {
        painter.vline(mid.x, area.y_range(), stroke);
    }
    if handle.moves_rows() {
        painter.hline(area.x_range(), mid.y, stroke);
    }
}

/// Moves the split `handle` controls so the lines meet under `pointer`.
fn move_split(editor: &mut Editor, area: Rect, handle: Handle, pointer: Pos2) {
    let share = |at: f32, min: f32, size: f32| {
        if size > 0.0 {
            ((at - min) / size).clamp(0.0, 1.0)
        } else {
            0.5
        }
    };
    let split = &mut editor.config.interface.viewport_split;
    if handle.moves_columns() {
        split[0] = share(pointer.x, area.min.x, area.width());
    }
    if handle.moves_rows() {
        split[1] = share(pointer.y, area.min.y, area.height());
    }
}
