//! The lines between the viewports, which drag to resize them.
//!
//! Every division of the viewport layout has a line of its own. Two lines that continue
//! each other across a third, as the level lines of Hammer's four views do, move together,
//! and the point where they cross the third moves all three; holding Shift moves the one
//! line under the pointer alone, and a line dragged close to the one it used to continue
//! joins it again. Double-clicking a line puts it back in the middle. The layout is kept
//! once a drag ends, so it comes back the next time Mallet starts.

use eframe::egui::{self, Color32, CursorIcon, Id, Pos2, Rect, Sense, Stroke};

use crate::editor::{Editor, SplitAxis, Splitter, VIEWPORT_GAP};

/// How far either side of a line the pointer can grab it, in points.
const LINE_GRAB: f32 = 4.0;
/// How far either side of a crossing point the pointer can grab its lines, in points.
const CROSSING_GRAB: f32 = 9.0;
/// How close two lines have to be to count as one continuing the other, in points.
const ALIGNED: f32 = 0.75;
/// How close a line dragged on its own has to come to the one it could continue to join
/// it, in points.
const JOIN_REACH: f32 = 6.0;
/// The colour a line takes while the pointer is over it or drags it.
const HOT_COLOR: Color32 = Color32::from_rgb(90, 150, 220);

/// Something the pointer can grab: part of a line, or a point where lines cross.
struct Handle {
    /// A name that stays the same from frame to frame while the handle is dragged, also
    /// when a crossing at the end of its line comes or goes as lines join or part. The
    /// parts of a line are counted, so a line that ends at a crossing keeps the name it
    /// has without one.
    id: Id,
    rect: Rect,
    /// The lines the handle moves, by their place in the list of splitters.
    lines: Vec<usize>,
    cursor: CursorIcon,
}

/// The lines a drag moves, kept from the press to the release so they stay together even
/// where one of them is held back by the smallest size of a viewport.
#[derive(Clone, Default)]
struct Dragged {
    lines: Vec<usize>,
}

/// Lets the lines between the viewports of `area` be dragged, and draws them lit while
/// they are under the pointer. Call it after the viewports themselves, so the handles sit
/// on top of them.
pub(super) fn viewport_splitters(ui: &mut egui::Ui, area: Rect, editor: &mut Editor) {
    let splitters = editor.layout.splitters(area, VIEWPORT_GAP);
    if splitters.is_empty() {
        return;
    }
    let alone = ui.input(|input| input.modifiers.shift);
    let drag_id = Id::new("viewport_splitter_drag");
    let mut hot: Option<(Vec<usize>, CursorIcon)> = None;
    for handle in handles(&splitters) {
        let response = ui.interact(handle.rect, handle.id, Sense::click_and_drag());
        let lines = if alone && handle.lines.len() == 2 {
            vec![handle.lines[0]]
        } else {
            handle.lines.clone()
        };
        if response.drag_started() {
            ui.data_mut(|data| data.insert_temp(drag_id, Dragged { lines: lines.clone() }));
        }
        if response.dragged() {
            let dragged = ui.data(|data| data.get_temp::<Dragged>(drag_id)).unwrap_or_default();
            if let Some(pointer) = response.interact_pointer_pos() {
                move_lines(editor, &splitters, &dragged.lines, pointer, alone);
            }
            hot = Some((dragged.lines, handle.cursor));
        } else if response.hovered() && hot.is_none() {
            hot = Some((lines, handle.cursor));
        }
        if response.double_clicked() {
            for line in &handle.lines {
                editor.layout.set_share(splitters[*line].split, 0.5);
            }
            editor.place_viewports();
            editor.save_layout();
        } else if response.drag_stopped() {
            editor.place_viewports();
            editor.save_layout();
        }
    }
    let Some((lines, cursor)) = hot else { return };
    ui.ctx().set_cursor_icon(cursor);
    let painter = ui.painter_at(area);
    for splitter in editor.layout.splitters(area, VIEWPORT_GAP) {
        if lines.iter().any(|line| splitters[*line].split == splitter.split) {
            painter.line_segment(splitter.ends(), Stroke::new(VIEWPORT_GAP, HOT_COLOR));
        }
    }
}

/// The handles of `splitters`: each line, shortened where a crossing handle sits on it,
/// and after them the crossing handles.
fn handles(splitters: &[Splitter]) -> Vec<Handle> {
    let crossings = crossings(splitters);
    let mut handles = Vec::new();
    for (index, splitter) in splitters.iter().enumerate() {
        let mut lines = vec![index];
        lines.extend(continuation(splitters, index));
        let cursor = match splitter.axis {
            SplitAxis::Columns => CursorIcon::ResizeHorizontal,
            SplitAxis::Rows => CursorIcon::ResizeVertical,
        };
        let mut cuts: Vec<f32> = crossings
            .iter()
            .filter(|crossing| crossing.lines.contains(&index))
            .map(|crossing| match splitter.axis {
                SplitAxis::Columns => crossing.at.y,
                SplitAxis::Rows => crossing.at.x,
            })
            .collect();
        cuts.sort_by(f32::total_cmp);
        let (mut from, to) = splitter.span();
        let mut piece = 0;
        for cut in cuts.into_iter().chain(std::iter::once(f32::INFINITY)) {
            let until = (cut - CROSSING_GRAB).min(to);
            if until > from {
                handles.push(Handle {
                    id: Id::new(("viewport_splitter", splitter.split, piece)),
                    rect: line_rect(splitter, from, until),
                    lines: lines.clone(),
                    cursor,
                });
                piece += 1;
            }
            from = from.max(cut + CROSSING_GRAB);
        }
    }
    handles.extend(crossings.into_iter().map(|crossing| Handle {
        id: Id::new(("viewport_crossing", splitters[crossing.lines[1]].split, splitters[crossing.lines[2]].split)),
        rect: Rect::from_center_size(crossing.at, egui::Vec2::splat(CROSSING_GRAB * 2.0)),
        lines: crossing.lines,
        cursor: CursorIcon::Move,
    }));
    handles
}

/// The part of a line's grab area between `from` and `to` along the line.
fn line_rect(splitter: &Splitter, from: f32, to: f32) -> Rect {
    let across = splitter.at - LINE_GRAB..=splitter.at + LINE_GRAB;
    match splitter.axis {
        SplitAxis::Columns => Rect::from_x_y_ranges(across, from..=to),
        SplitAxis::Rows => Rect::from_x_y_ranges(from..=to, across),
    }
}

/// A point where two lines that continue each other cross a third.
struct Crossing {
    at: Pos2,
    /// The line that is crossed, then the two that continue each other.
    lines: Vec<usize>,
}

fn crossings(splitters: &[Splitter]) -> Vec<Crossing> {
    let mut crossings = Vec::new();
    for (first, splitter) in splitters.iter().enumerate() {
        for second in continuation(splitters, first) {
            if second < first {
                continue;
            }
            let Some(crossed) = between(splitters, first, second) else {
                continue;
            };
            let at = match splitter.axis {
                SplitAxis::Columns => Pos2::new(splitter.at, splitters[crossed].at),
                SplitAxis::Rows => Pos2::new(splitters[crossed].at, splitter.at),
            };
            crossings.push(Crossing {
                at,
                lines: vec![crossed, first, second],
            });
        }
    }
    crossings
}

/// The lines that continue the line `index` on the other side of a line that crosses it:
/// they run the same way at the same place, and one starts where the other ends.
fn continuation(splitters: &[Splitter], index: usize) -> Vec<usize> {
    let line = &splitters[index];
    (0..splitters.len())
        .filter(|other| *other != index && could_continue(line, &splitters[*other]))
        .filter(|other| (splitters[*other].at - line.at).abs() <= ALIGNED)
        .collect()
}

/// Whether two lines run the same way and one starts where the other ends, with only the
/// width of a line between them, wherever each of them lies.
fn could_continue(a: &Splitter, b: &Splitter) -> bool {
    if a.axis != b.axis {
        return false;
    }
    let (a_from, a_to) = a.span();
    let (b_from, b_to) = b.span();
    let reach = VIEWPORT_GAP + 1.0;
    (b_from - a_to).abs() <= reach || (a_from - b_to).abs() <= reach
}

/// The line that runs between the ends of two lines continuing each other.
fn between(splitters: &[Splitter], first: usize, second: usize) -> Option<usize> {
    let (a, b) = (&splitters[first], &splitters[second]);
    let (a_from, a_to) = a.span();
    let (b_from, b_to) = b.span();
    let meeting = if (b_from - a_to).abs() <= (a_from - b_to).abs() {
        (a_to + b_from) * 0.5
    } else {
        (b_to + a_from) * 0.5
    };
    (0..splitters.len()).find(|index| {
        let crossed = &splitters[*index];
        let (from, to) = crossed.span();
        crossed.axis != a.axis && (crossed.at - meeting).abs() <= VIEWPORT_GAP && from <= a.at && a.at <= to
    })
}

/// Moves `lines` so they pass under `pointer`. A line dragged on its own joins a line it
/// could continue once it comes within [`JOIN_REACH`] of it, unless `alone` keeps it free.
fn move_lines(editor: &mut Editor, splitters: &[Splitter], lines: &[usize], pointer: Pos2, alone: bool) {
    for line in lines {
        let splitter = &splitters[*line];
        let mut at = splitter.axis.along(pointer);
        if lines.len() == 1 && !alone {
            let joined = splitters
                .iter()
                .filter(|other| other.split != splitter.split && could_continue(splitter, other))
                .map(|other| other.at)
                .find(|other| (other - at).abs() <= JOIN_REACH);
            at = joined.unwrap_or(at);
        }
        editor.layout.set_line(splitter, at);
    }
    editor.place_viewports();
}
