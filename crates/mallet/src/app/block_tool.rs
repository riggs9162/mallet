//! The Block tool in the 3D views: a drag on a brush face draws the pending box on that
//! face, a drag over no face draws it on the ground, and white handles on the pending box
//! resize it as the 2D views' handles do.

use eframe::egui::{self, PointerButton, Pos2, Rect, Response, Stroke};
use glam::{DMat3, DVec3};
use mallet_vmf::geometry::{Bounds, MAP_LIMIT};

use super::{MalletApp, PointerState};
use crate::editor::{Editor, Tool};
use crate::gizmo::{BoxDrag, BoxHandle};
use crate::view3d::Camera3D;

/// The least of a mouse ray that has to run across the work plane for the drag to follow
/// it. Rays flatter than this meet the plane too far away to place a corner.
const MIN_PLANE_FACING: f64 = 0.02;
/// How close to a world axis a face's normal has to point for the face to count as square
/// to it.
const SQUARE_NORMAL: f64 = 1.0 - 1e-6;
/// What the height of a face square to a world axis is rounded to, which takes out the
/// error of the ray that found it.
const FLUSH_STEP: f64 = 0.001;
/// The least length on screen, in pixels, of an arm of the cross that marks where a new
/// box would start.
const MARK_PIXELS: f64 = 7.0;

/// The plane a block is drawn on in a 3D view: across one world axis, at the surface
/// under the press. The box grows out of it on the side the surface faces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WorkPlane {
    /// The world axis the plane lies across.
    axis: usize,
    /// Where the plane is along that axis.
    at: f64,
    /// Which way the box grows out of the plane along the axis: 1 or -1.
    side: f64,
}

impl WorkPlane {
    /// The plane of a face hit at `point` whose outward normal is `normal`: across the
    /// world axis the normal points most along. A face square to that axis keeps its own
    /// height, so the box sits flush on it wherever it is, and a sloping face gives the
    /// grid line nearest the hit.
    fn on_surface(point: DVec3, normal: DVec3, grid: f64) -> Self {
        let axis = (0..3)
            .max_by(|a, b| normal[*a].abs().total_cmp(&normal[*b].abs()))
            .unwrap_or(2);
        let step = if normal[axis].abs() >= SQUARE_NORMAL {
            FLUSH_STEP
        } else {
            grid
        };
        Self {
            axis,
            at: snap(point[axis], step),
            side: if normal[axis] < 0.0 { -1.0 } else { 1.0 },
        }
    }

    /// The ground, for a press over no face: the level plane through the map's origin,
    /// with the box on the side of it the camera at `eye` is on.
    fn ground(eye: DVec3) -> Self {
        Self {
            axis: 2,
            at: 0.0,
            side: if eye.z < 0.0 { -1.0 } else { 1.0 },
        }
    }

    /// Where a mouse ray meets the plane, snapped to the grid along the plane and kept
    /// inside the map border. `None` when the ray runs along the plane or away from it.
    fn corner(&self, origin: DVec3, direction: DVec3, grid: f64) -> Option<DVec3> {
        let facing = direction[self.axis];
        if facing.abs() < MIN_PLANE_FACING {
            return None;
        }
        let distance = (self.at - origin[self.axis]) / facing;
        if distance <= 0.0 {
            return None;
        }
        let hit = origin + direction * distance;
        let mut corner = ((hit / grid).round() * grid).clamp(DVec3::splat(-MAP_LIMIT), DVec3::splat(MAP_LIMIT));
        corner[self.axis] = self.at;
        Some(corner)
    }

    /// The box between two corners on the plane that reaches `reach` units out of it.
    /// `None` when it has no area.
    fn block(&self, a: DVec3, b: DVec3, reach: f64) -> Option<Bounds> {
        let far = self.at + self.side * reach;
        let mut min = a.min(b);
        let mut max = a.max(b);
        min[self.axis] = self.at.min(far);
        max[self.axis] = self.at.max(far);
        let bounds = Bounds { min, max };
        (bounds.size().min_element() > 0.0).then_some(bounds)
    }
}

fn snap(value: f64, step: f64) -> f64 {
    (value / step).round() * step
}

/// What a left-button drag of the Block tool does in a 3D view.
#[derive(Clone, Copy, Debug)]
enum BlockDragKind {
    /// Drawing a new box on `plane` from the corner at `start`, `reach` units deep.
    Draw { plane: WorkPlane, start: DVec3, reach: f64 },
    /// Resizing the pending box by one of its handles.
    Resize(BoxDrag),
}

/// A left-button drag of the Block tool in a 3D view.
#[derive(Clone, Copy, Debug)]
pub(super) struct BlockDrag {
    slot: usize,
    kind: BlockDragKind,
    /// The pending box as the drag left it last. Once the editor holds another, something
    /// else has changed or dropped the box, such as Escape, and the drag ends.
    shown: Option<Bounds>,
}

impl BlockDrag {
    /// Whether a new box is being drawn in the 3D view in `slot`, and not a handle of the
    /// pending one dragged.
    pub(super) fn draws_in(&self, slot: usize) -> bool {
        self.slot == slot && matches!(self.kind, BlockDragKind::Draw { .. })
    }
}

/// The plane a block drawn from a mouse ray in the 3D view in `slot` lies on: that of
/// the brush face the ray meets first among those the view draws, faces placed by
/// instances included, or the ground when it meets none.
fn work_plane(editor: &Editor, slot: usize, origin: DVec3, direction: DVec3) -> WorkPlane {
    match editor.face_under(slot, origin, direction) {
        Some(face) => WorkPlane::on_surface(face.point, face.normal, editor.snap_step()),
        None => WorkPlane::ground(editor.camera.position),
    }
}

/// The drag a press at `press` starts: of a handle of the pending box when it lands on
/// one, and otherwise of a new box on the surface under it. `None`, with a message, when
/// the view looks along the surface or the handle.
fn begin_drag(slot: usize, rect: Rect, press: Pos2, editor: &mut Editor) -> Option<BlockDrag> {
    let pending = editor.overlay.block;
    let handle = pending.and_then(|bounds| Some((bounds, BoxHandle::at(&bounds, DMat3::IDENTITY, &editor.camera, rect, press)?)));
    if let Some((bounds, handle)) = handle {
        let Some(drag) = BoxDrag::begin(handle, bounds, DMat3::IDENTITY, &editor.camera, rect, press) else {
            editor.message = "That handle points at the camera; turn the view to drag it".to_owned();
            return None;
        };
        return Some(BlockDrag {
            slot,
            kind: BlockDragKind::Resize(drag),
            shown: pending,
        });
    }
    let (origin, direction) = editor.camera.build_ray(rect, press);
    let plane = work_plane(editor, slot, origin, direction);
    let Some(start) = plane.corner(origin, direction, editor.snap_step()) else {
        editor.message = "Drag on a brush face or on the ground to draw a block".to_owned();
        return None;
    };
    Some(BlockDrag {
        slot,
        kind: BlockDragKind::Draw {
            plane,
            start,
            reach: editor.block_reach(plane.axis),
        },
        shown: pending,
    })
}

impl MalletApp {
    /// Runs the Block tool in a 3D view. A drag that starts on a handle of the pending
    /// box resizes it; any other drag draws a new box on the brush face under the press,
    /// or on the ground where there is none, as deep as the selection or the last block.
    /// Returns whether the tool has the mouse.
    pub(super) fn block_tool_3d(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        if editor.tool != Tool::Block || editor.camera.mouse_look() {
            self.block_drag = None;
            return false;
        }
        if self.block_drag.is_some_and(|drag| drag.shown != editor.overlay.block) {
            self.block_drag = None;
        }
        if self.block_drag.is_none() && response.drag_started_by(PointerButton::Primary) {
            if let Some(press) = pointer.press_origin {
                self.block_drag = begin_drag(slot, rect, press, editor);
            }
        }
        let Some(mut drag) = self.block_drag.filter(|drag| drag.slot == slot) else {
            let hovered = hovered_handle(rect, response, editor).is_some();
            if hovered {
                response.ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }
            return hovered;
        };
        let grid = editor.snap_step();
        match drag.kind {
            BlockDragKind::Draw { plane, start, reach } => {
                response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                let corner = pointer.position.and_then(|position| {
                    let (origin, direction) = editor.camera.build_ray(rect, position);
                    plane.corner(origin, direction, grid)
                });
                if let Some(corner) = corner {
                    editor.overlay.block = plane.block(start, corner, reach);
                }
            }
            BlockDragKind::Resize(resize) => {
                response.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                let resized = pointer
                    .position
                    .and_then(|position| resize.resized(&editor.camera, rect, position, grid));
                if let Some(resized) = resized {
                    editor.overlay.block = Some(resized);
                }
            }
        }
        drag.shown = editor.overlay.block;
        if response.drag_stopped() || !pointer.primary_down {
            self.block_drag = None;
            if editor.overlay.block.is_some() {
                editor.message = "Enter creates the block; drag a handle to resize it, Escape drops it".to_owned();
            }
        } else {
            self.block_drag = Some(drag);
        }
        true
    }

    /// Draws the Block tool's parts over a 3D view: the pending box's resize handles,
    /// and while nothing is dragged and the mouse is on none of them, a cross where a new
    /// box would start.
    pub(super) fn draw_block_3d(
        &self,
        painter: &egui::Painter,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &Editor,
    ) {
        if editor.tool != Tool::Block || editor.camera.mouse_look() {
            return;
        }
        let dragged = self.block_drag.filter(|drag| drag.slot == slot);
        let hot = match dragged.map(|drag| drag.kind) {
            Some(BlockDragKind::Resize(resize)) => Some(resize.handle),
            Some(BlockDragKind::Draw { .. }) => None,
            None => hovered_handle(rect, response, editor),
        };
        if let Some(bounds) = &editor.overlay.block {
            BoxHandle::draw_all(painter, &editor.camera, rect, bounds, DMat3::IDENTITY, hot);
        }
        if self.block_drag.is_some() || hot.is_some() {
            return;
        }
        if let Some(position) = response.hover_pos() {
            let (origin, direction) = editor.camera.build_ray(rect, position);
            let plane = work_plane(editor, slot, origin, direction);
            if let Some(corner) = plane.corner(origin, direction, editor.snap_step()) {
                draw_start_mark(painter, &editor.camera, rect, &plane, corner, editor.grid);
            }
        }
    }
}

/// The handle of the pending box under the mouse in a 3D view, if any.
fn hovered_handle(rect: Rect, response: &Response, editor: &Editor) -> Option<BoxHandle> {
    let bounds = editor.overlay.block?;
    BoxHandle::at(&bounds, DMat3::IDENTITY, &editor.camera, rect, response.hover_pos()?)
}

/// Draws a cross lying on the work plane at the corner a new box would start from. Its
/// arms run along the plane's two axes, one grid step long each way, or longer when that
/// would be too small to see.
fn draw_start_mark(
    painter: &egui::Painter,
    camera: &Camera3D,
    rect: Rect,
    plane: &WorkPlane,
    corner: DVec3,
    grid: f64,
) {
    let least = camera.depth(corner) * MARK_PIXELS / camera.focal(rect);
    let arm = grid.max(least);
    let stroke = Stroke::new(1.5_f32, crate::style::current().tool);
    for axis in (0..3).filter(|axis| *axis != plane.axis) {
        let mut reach = DVec3::ZERO;
        reach[axis] = arm;
        if let Some(segment) = camera.project_segment(rect, corner - reach, corner + reach) {
            painter.line_segment(segment, stroke);
        }
    }
}
