//! The 3D transform gizmo Hammer++ draws on the selection: arrows and squares that move
//! it, rings that rotate it and cubes that scale it, depending on its mode. In the move
//! and scale modes it also puts the 2D views' white resize handles on the selection's
//! box: one in the middle of each face and one on each corner.
//!
//! The gizmo keeps the same size on screen wherever the selection is. It is drawn with
//! egui on top of the 3D view's image. Moves are dragged live along a translation plane by
//! the window; a rotate or scale drag previews its transform through the overlay, like the
//! 2D handles, before it is applied as one undoable edit.
//!
//! The gizmo works along the world's axes or, in its local space, along the axes of the
//! selection itself (see `editor/gizmo_frame.rs`): its arrows, squares, rings and cubes
//! point along those axes, and the resize handles sit on the selection's box as measured
//! along them. Everything about that box is then in the coordinates of those axes.
//!
//! The centre does something different in each mode, and the window carries all three
//! out: in the move mode it drags the selection over the surfaces under the mouse and
//! sets it down on them, in the rotate mode it drags the pivot the rings turn around, and
//! in the scale mode it scales evenly.

use std::f64::consts::{PI, TAU};

use eframe::egui::{self, Color32, Pos2, Rect, Stroke};
use glam::{DMat3, DMat4, DVec3};
use mallet_vmf::geometry::Bounds;
use mallet_vmf::transform::around;

use crate::scene::{Remap, HANDLE_GRAB_PIXELS, HANDLE_HALF_SIZE};
use crate::transform::{snap_angle, GizmoMode};
use crate::view3d::Camera3D;

/// Length of an arm on screen, in pixels.
const ARM_PIXELS: f64 = 90.0;
/// How far beyond a drawn part, in pixels, the mouse still grabs it.
const GRAB_PIXELS: f32 = 6.0;
/// How close, in pixels, the mouse has to be to an arm or ring line to grab it: half the
/// line's width and the grab margin.
const REACH_PIXELS: f32 = 1.0 + GRAB_PIXELS;
/// Radius of the rotation rings, as a share of the arm.
const RING_RADIUS: f64 = 0.85;
/// Where the plane squares start and end along their two axes, as a share of the arm.
const PLANE_SPAN: [f64; 2] = [0.22, 0.42];
/// Half the size of the scale cubes, in pixels.
const CUBE_PIXELS: f32 = 5.0;
/// Radius of the centre marker, in pixels.
const CENTER_PIXELS: f32 = 6.0;
/// Segments drawn per ring.
const RING_SEGMENTS: usize = 64;
/// Arms shorter than this on screen point almost at the camera and cannot be dragged.
const MIN_ARM_PIXELS: f32 = 12.0;
/// Pixels of vertical mouse movement that double or halve the size in an even scale.
const UNIFORM_PIXELS: f64 = 150.0;

/// The least a mouse ray may lean out of a resize handle's drag plane, as the cosine of
/// its angle to the plane's normal, for the handle to be dragged from this angle.
const MIN_PLANE_FACING: f64 = 0.05;

const AXIS_COLORS: [Color32; 3] = [
    Color32::from_rgb(230, 70, 70),
    Color32::from_rgb(90, 205, 90),
    Color32::from_rgb(80, 135, 250),
];
const HOT_COLOR: Color32 = Color32::from_rgb(255, 220, 60);
/// The centre of the move gizmo, which sets the selection down on surfaces.
const SURFACE_COLOR: Color32 = Color32::from_rgb(200, 130, 255);
const AXES: [DVec3; 3] = [DVec3::X, DVec3::Y, DVec3::Z];

/// A part of the gizmo that can be hovered and dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The centre: clicking it switches mode; dragging it sets the selection down on
    /// surfaces, moves the rotation pivot or scales evenly, depending on the mode.
    Center,
    /// The arrow, or scale cube, along a world axis.
    Axis(usize),
    /// The square for moving in the plane across a world axis.
    Plane(usize),
    /// The ring for rotating around a world axis.
    Ring(usize),
    /// A resize handle on the selection's box.
    Box(BoxHandle),
}

/// One of the resize handles on the selection's box in a 3D view: -1, 0 or 1 along each
/// axis of the box, where -1 is the minimum face and 1 the maximum. A handle in the middle
/// of a face has one side set, and a corner has all three.
///
/// The box may be turned: its corners are then given along its own axes, the columns of
/// a `frame` that takes those coordinates to the world's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoxHandle {
    pub sides: [i8; 3],
}

impl BoxHandle {
    /// The six face middles and the eight corners.
    pub fn all() -> impl Iterator<Item = BoxHandle> {
        (0..27_i8)
            .map(|index| BoxHandle {
                sides: [index % 3 - 1, index / 3 % 3 - 1, index / 9 - 1],
            })
            .filter(|handle| matches!(handle.sides.iter().filter(|side| **side != 0).count(), 1 | 3))
    }

    /// Where the handle sits on a box, along the box's own axes.
    pub fn position(self, bounds: &Bounds) -> DVec3 {
        let center = bounds.center();
        DVec3::from_array(std::array::from_fn(|axis| match self.sides[axis] {
            -1 => bounds.min[axis],
            1 => bounds.max[axis],
            _ => center[axis],
        }))
    }

    /// Where a mouse ray carries the handle from `position`, all along the box's own
    /// axes. A face handle slides along its axis. A corner slides on the plane through it
    /// across the axis most along `forward`, so it resizes the two axes that face the
    /// view. `None` when the ray runs along that axis or plane.
    fn follow(self, position: DVec3, forward: DVec3, origin: DVec3, direction: DVec3) -> Option<DVec3> {
        let mut active = (0..3).filter(|axis| self.sides[*axis] != 0);
        if let (Some(axis), None) = (active.next(), active.next()) {
            let along = along_axis(position, AXES[axis], origin, direction)?;
            return Some(position + AXES[axis] * along);
        }
        let across = (0..3).max_by(|a, b| forward[*a].abs().total_cmp(&forward[*b].abs()))?;
        if direction[across].abs() < MIN_PLANE_FACING {
            return None;
        }
        let distance = (position[across] - origin[across]) / direction[across];
        (distance > 0.0).then(|| origin + direction * distance)
    }

    /// The box after dragging this handle by `delta`. Moved faces stop one grid step short
    /// of the opposite face, as the 2D handles do. With `on_grid` they land on grid
    /// lines, which suits a box along the world's axes; without it they move in whole
    /// grid steps from where they were, which suits a turned box, whose faces lie on no
    /// grid lines.
    pub fn resize(self, bounds: &Bounds, delta: DVec3, grid: f64, on_grid: bool) -> Bounds {
        let moved = |from: f64, by: f64| if on_grid { snap(from + by, grid) } else { from + snap(by, grid) };
        let mut resized = *bounds;
        for axis in 0..3 {
            match self.sides[axis] {
                -1 => resized.min[axis] = moved(bounds.min[axis], delta[axis]).min(bounds.max[axis] - grid),
                1 => resized.max[axis] = moved(bounds.max[axis], delta[axis]).max(bounds.min[axis] + grid),
                _ => {}
            }
        }
        resized
    }

    /// The handles of a box with where they are on screen, leaving out those behind the
    /// camera.
    fn on_screen(bounds: &Bounds, frame: DMat3, camera: &Camera3D, rect: Rect) -> Vec<(BoxHandle, Pos2)> {
        BoxHandle::all()
            .filter_map(|handle| Some((handle, camera.project(rect, frame * handle.position(bounds))?)))
            .collect()
    }

    /// The handle of a box nearest a screen point, within reach of it.
    pub fn at(bounds: &Bounds, frame: DMat3, camera: &Camera3D, rect: Rect, pointer: Pos2) -> Option<BoxHandle> {
        let reach = HANDLE_HALF_SIZE + HANDLE_GRAB_PIXELS;
        Self::on_screen(bounds, frame, camera, rect)
            .into_iter()
            .map(|(handle, at)| (handle, (at - pointer).abs().max_elem()))
            .filter(|(_, distance)| *distance <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(handle, _)| handle)
    }

    /// Draws the handles of a box over a 3D view, with the hovered or dragged one
    /// highlighted.
    pub fn draw_all(
        painter: &egui::Painter,
        camera: &Camera3D,
        rect: Rect,
        bounds: &Bounds,
        frame: DMat3,
        hot: Option<BoxHandle>,
    ) {
        for (handle, at) in Self::on_screen(bounds, frame, camera, rect) {
            let fill = if hot == Some(handle) {
                HOT_COLOR
            } else {
                crate::style::current().handles
            };
            painter.rect(
                Rect::from_center_size(at, egui::Vec2::splat(HANDLE_HALF_SIZE * 2.0)),
                0.0,
                fill,
                Stroke::new(1.0_f32, Color32::from_black_alpha(160)),
                egui::StrokeKind::Outside,
            );
        }
    }
}

/// A drag of one resize handle of a box in a 3D view.
#[derive(Clone, Copy, Debug)]
pub struct BoxDrag {
    pub handle: BoxHandle,
    /// The box when the drag started, along its own axes.
    bounds: Bounds,
    /// The box's axes, as columns.
    frame: DMat3,
    /// Where the press carried the handle to, which later positions are measured from.
    start_point: DVec3,
}

impl BoxDrag {
    /// Starts dragging a handle of `bounds`, a box along the axes of `frame`, from a
    /// press at `pointer`. `None` when the handle cannot be dragged from this angle.
    pub fn begin(
        handle: BoxHandle,
        bounds: Bounds,
        frame: DMat3,
        camera: &Camera3D,
        rect: Rect,
        pointer: Pos2,
    ) -> Option<Self> {
        let drag = Self {
            handle,
            bounds,
            frame,
            start_point: DVec3::ZERO,
        };
        let start_point = drag.carried(camera, rect, pointer)?;
        Some(Self { start_point, ..drag })
    }

    /// Where the mouse at `pointer` carries the handle, along the box's own axes.
    fn carried(&self, camera: &Camera3D, rect: Rect, pointer: Pos2) -> Option<DVec3> {
        let (origin, direction) = camera.build_ray(rect, pointer);
        let to_box = self.frame.transpose();
        let position = self.handle.position(&self.bounds);
        self.handle
            .follow(position, to_box * camera.forward(), to_box * origin, to_box * direction)
    }

    /// The box with the mouse at `pointer`, along its own axes, its moved faces snapped
    /// to the grid. `None` when the mouse ray cannot be followed from this angle.
    pub fn resized(&self, camera: &Camera3D, rect: Rect, pointer: Pos2, grid: f64) -> Option<Bounds> {
        let point = self.carried(camera, rect, pointer)?;
        let on_grid = self.frame == DMat3::IDENTITY;
        Some(self.handle.resize(&self.bounds, point - self.start_point, grid, on_grid))
    }
}

/// The gizmo as placed for one frame of one 3D view.
#[derive(Clone, Copy, Debug)]
pub struct Gizmo {
    pub center: DVec3,
    pub mode: GizmoMode,
    /// Length of an arm in world units at the centre's distance.
    arm: f64,
    /// The axes the gizmo works along, as columns: the world's, or the selection's own in
    /// local space.
    frame: DMat3,
    /// The selection's box along those axes, which carries the resize handles, when
    /// there is one to resize.
    bounds: Option<Bounds>,
}

/// The two world axes across the one given.
fn others(axis: usize) -> (usize, usize) {
    ((axis + 1) % 3, (axis + 2) % 3)
}

fn distance_to_segment(point: Pos2, a: Pos2, b: Pos2) -> f32 {
    let along = b - a;
    let length = along.length_sq();
    let t = if length > 0.0 {
        ((point - a).dot(along) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    point.distance(a + along * t)
}

fn inside_polygon(point: Pos2, corners: &[Pos2]) -> bool {
    let mut sign = 0.0_f32;
    for (index, &a) in corners.iter().enumerate() {
        let b = corners[(index + 1) % corners.len()];
        let cross = (b - a).x * (point - a).y - (b - a).y * (point - a).x;
        if cross != 0.0 {
            if sign != 0.0 && cross.signum() != sign {
                return false;
            }
            sign = cross.signum();
        }
    }
    true
}

impl Gizmo {
    /// Places the gizmo at `center`, sized for the view. `None` when the centre is behind
    /// the camera.
    pub fn new(camera: &Camera3D, rect: Rect, center: DVec3, mode: GizmoMode) -> Option<Self> {
        let depth = camera.depth(center);
        (depth > 4.0).then(|| Self {
            center,
            mode,
            arm: depth * ARM_PIXELS / camera.focal(rect),
            frame: DMat3::IDENTITY,
            bounds: None,
        })
    }

    /// The gizmo working along the axes of `frame`, its columns, instead of the world's.
    pub fn in_frame(mut self, frame: DMat3) -> Self {
        self.frame = frame;
        self
    }

    /// The gizmo with resize handles on `bounds`, the selection's box along the gizmo's
    /// axes. The rotate mode has none, like the 2D views' rotate handles.
    pub fn with_box(mut self, bounds: Bounds) -> Self {
        self.bounds = (self.mode != GizmoMode::Rotate).then_some(bounds);
        self
    }

    /// The selection's box along the gizmo's axes, when the gizmo has resize handles.
    pub fn bounds(&self) -> Option<Bounds> {
        self.bounds
    }

    /// The axes the gizmo works along, as columns.
    pub fn frame(&self) -> DMat3 {
        self.frame
    }

    /// One of the three axes the gizmo works along.
    pub fn axis(&self, axis: usize) -> DVec3 {
        self.frame.col(axis)
    }

    /// The resize handle nearest a screen point, within reach of it.
    fn box_hit(&self, camera: &Camera3D, rect: Rect, pointer: Pos2) -> Option<Part> {
        BoxHandle::at(&self.bounds?, self.frame, camera, rect, pointer).map(Part::Box)
    }

    fn tip(&self, axis: usize) -> DVec3 {
        self.center + self.axis(axis) * self.arm
    }

    /// The screen ends of an arm, when it is long enough on screen to grab.
    fn arm_on_screen(&self, camera: &Camera3D, rect: Rect, axis: usize) -> Option<(Pos2, Pos2)> {
        let start = camera.project(rect, self.center)?;
        let end = camera.project(rect, self.tip(axis))?;
        (start.distance(end) >= MIN_ARM_PIXELS).then_some((start, end))
    }

    fn plane_corners(&self, camera: &Camera3D, rect: Rect, axis: usize) -> Option<[Pos2; 4]> {
        let (u, v) = others(axis);
        let [near, far] = PLANE_SPAN.map(|share| share * self.arm);
        let corner = |a: f64, b: f64| camera.project(rect, self.center + self.axis(u) * a + self.axis(v) * b);
        let corners = [
            corner(near, near)?,
            corner(far, near)?,
            corner(far, far)?,
            corner(near, far)?,
        ];
        let area = (corners[2] - corners[0]).length() * (corners[3] - corners[1]).length();
        (area > 40.0).then_some(corners)
    }

    /// Ring points in world space, closing back on the first.
    fn ring(&self, axis: usize) -> Vec<DVec3> {
        let (u, v) = others(axis);
        (0..=RING_SEGMENTS)
            .map(|step| {
                let angle = step as f64 / RING_SEGMENTS as f64 * TAU;
                self.center + (self.axis(u) * angle.cos() + self.axis(v) * angle.sin()) * self.arm * RING_RADIUS
            })
            .collect()
    }

    /// The part under a screen point, if any. The gizmo's own parts come before the
    /// resize handles on the selection's box.
    pub fn hit(&self, camera: &Camera3D, rect: Rect, pointer: Pos2) -> Option<Part> {
        self.own_hit(camera, rect, pointer)
            .or_else(|| self.box_hit(camera, rect, pointer))
    }

    fn own_hit(&self, camera: &Camera3D, rect: Rect, pointer: Pos2) -> Option<Part> {
        let center = camera.project(rect, self.center)?;
        if center.distance(pointer) <= CENTER_PIXELS * 0.8 + GRAB_PIXELS {
            return Some(Part::Center);
        }
        match self.mode {
            GizmoMode::Move => {
                let plane = (0..3).find(|axis| {
                    self.plane_corners(camera, rect, *axis)
                        .is_some_and(|corners| inside_polygon(pointer, &corners))
                });
                if let Some(axis) = plane {
                    return Some(Part::Plane(axis));
                }
                self.nearest_arm(camera, rect, pointer)
            }
            GizmoMode::Scale => {
                let cube = (0..3).find(|axis| {
                    self.arm_on_screen(camera, rect, *axis)
                        .is_some_and(|(_, end)| (end - pointer).abs().max_elem() <= CUBE_PIXELS + GRAB_PIXELS)
                });
                cube.map(Part::Axis).or_else(|| self.nearest_arm(camera, rect, pointer))
            }
            GizmoMode::Rotate => {
                let mut best: Option<(f32, usize)> = None;
                for axis in 0..3 {
                    let points: Vec<Option<Pos2>> = self
                        .ring(axis)
                        .into_iter()
                        .map(|point| camera.project(rect, point))
                        .collect();
                    for pair in points.windows(2) {
                        if let [Some(a), Some(b)] = pair {
                            let distance = distance_to_segment(pointer, *a, *b);
                            if distance <= REACH_PIXELS && best.is_none_or(|(closest, _)| distance < closest) {
                                best = Some((distance, axis));
                            }
                        }
                    }
                }
                best.map(|(_, axis)| Part::Ring(axis))
            }
        }
    }

    fn nearest_arm(&self, camera: &Camera3D, rect: Rect, pointer: Pos2) -> Option<Part> {
        (0..3)
            .filter_map(|axis| {
                let (start, end) = self.arm_on_screen(camera, rect, axis)?;
                let distance = distance_to_segment(pointer, start, end);
                (distance <= REACH_PIXELS).then_some((distance, axis))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, axis)| Part::Axis(axis))
    }

    /// Draws the gizmo, with the hovered or dragged part highlighted.
    pub fn draw(&self, painter: &egui::Painter, camera: &Camera3D, rect: Rect, hot: Option<Part>) {
        if let Some(bounds) = &self.bounds {
            let hot_handle = match hot {
                Some(Part::Box(handle)) => Some(handle),
                _ => None,
            };
            BoxHandle::draw_all(painter, camera, rect, bounds, self.frame, hot_handle);
        }
        let Some(center) = camera.project(rect, self.center) else {
            return;
        };
        let color = |part: Part, axis: usize| {
            if hot == Some(part) {
                HOT_COLOR
            } else {
                AXIS_COLORS[axis]
            }
        };
        let width = |part: Part| if hot == Some(part) { 3.5_f32 } else { 2.0_f32 };
        let shadow = Stroke::new(4.5_f32, Color32::from_black_alpha(120));
        match self.mode {
            GizmoMode::Move | GizmoMode::Scale => {
                if self.mode == GizmoMode::Move {
                    for axis in 0..3 {
                        if let Some(corners) = self.plane_corners(camera, rect, axis) {
                            let part = Part::Plane(axis);
                            let base = color(part, axis);
                            let fill = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 70);
                            painter.add(egui::Shape::convex_polygon(
                                corners.to_vec(),
                                fill,
                                Stroke::new(width(part) * 0.6, base),
                            ));
                        }
                    }
                }
                for axis in 0..3 {
                    let Some((start, end)) = self.arm_on_screen(camera, rect, axis) else {
                        continue;
                    };
                    let part = Part::Axis(axis);
                    let stroke = Stroke::new(width(part), color(part, axis));
                    painter.line_segment([start, end], shadow);
                    painter.line_segment([start, end], stroke);
                    let direction = (end - start).normalized();
                    if self.mode == GizmoMode::Move {
                        let side = egui::vec2(-direction.y, direction.x) * 6.0;
                        let base = end - direction * 14.0;
                        painter.add(egui::Shape::convex_polygon(
                            vec![end + direction * 4.0, base + side, base - side],
                            stroke.color,
                            Stroke::new(1.0_f32, Color32::from_black_alpha(160)),
                        ));
                    } else {
                        painter.rect(
                            Rect::from_center_size(end, egui::Vec2::splat(CUBE_PIXELS * 2.0)),
                            1.0,
                            stroke.color,
                            Stroke::new(1.0_f32, Color32::from_black_alpha(160)),
                            egui::StrokeKind::Outside,
                        );
                    }
                }
            }
            GizmoMode::Rotate => {
                let toward_camera = camera.position - self.center;
                for axis in 0..3 {
                    let part = Part::Ring(axis);
                    let base = color(part, axis);
                    let behind = Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 70);
                    let points = self.ring(axis);
                    for pair in points.windows(2) {
                        let (Some(a), Some(b)) = (camera.project(rect, pair[0]), camera.project(rect, pair[1])) else {
                            continue;
                        };
                        let front = ((pair[0] + pair[1]) * 0.5 - self.center).dot(toward_camera) >= 0.0;
                        let stroke = if front {
                            Stroke::new(width(part), base)
                        } else {
                            Stroke::new(1.5_f32, behind)
                        };
                        if front {
                            painter.line_segment([a, b], shadow);
                        }
                        painter.line_segment([a, b], stroke);
                    }
                }
            }
        }
        let center_color = match (hot == Some(Part::Center), self.mode) {
            (true, _) => HOT_COLOR,
            (false, GizmoMode::Move) => SURFACE_COLOR,
            (false, GizmoMode::Rotate | GizmoMode::Scale) => Color32::WHITE,
        };
        let outline = Stroke::new(1.0_f32, Color32::from_black_alpha(160));
        match self.mode {
            GizmoMode::Scale => {
                painter.rect(
                    Rect::from_center_size(center, egui::Vec2::splat(CENTER_PIXELS * 1.6)),
                    1.0,
                    center_color,
                    outline,
                    egui::StrokeKind::Outside,
                );
            }
            GizmoMode::Move => {
                painter.circle(center, CENTER_PIXELS, center_color, outline);
                painter.circle_filled(center, CENTER_PIXELS * 0.35, Color32::WHITE);
            }
            GizmoMode::Rotate => {
                let arm = CENTER_PIXELS * 1.5;
                for reach in [egui::vec2(arm, 0.0), egui::vec2(0.0, arm)] {
                    painter.line_segment([center - reach, center + reach], Stroke::new(3.0_f32, outline.color));
                    painter.line_segment([center - reach, center + reach], Stroke::new(1.5_f32, center_color));
                }
                painter.circle(center, CENTER_PIXELS * 0.7, center_color, outline);
            }
        }
    }
}

/// What a finished rotate or scale gizmo drag does to the selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// A rotation: entity angles turn with it.
    Rotate(DMat4),
    /// A scale: entity angles stay.
    Scale(DMat4),
    /// A resize from a handle on the selection's box, to the box given, along the
    /// gizmo's axes.
    Resize(Bounds),
}

impl Change {
    /// The transform the change makes to a selection whose box along the axes of `frame`
    /// is `bounds`.
    pub fn matrix(&self, frame: DMat3, bounds: &Bounds) -> DMat4 {
        match *self {
            Self::Rotate(matrix) | Self::Scale(matrix) => matrix,
            Self::Resize(to) => {
                DMat4::from_mat3(frame) * Remap::boxes(bounds, &to).matrix() * DMat4::from_mat3(frame.transpose())
            }
        }
    }
}

/// A gizmo drag in progress: the part, and where it started.
#[derive(Clone, Copy, Debug)]
pub struct GizmoDrag {
    pub slot: usize,
    pub part: Part,
    pub gizmo: Gizmo,
    /// The selection's box along the gizmo's axes when the drag started.
    pub bounds: Bounds,
    start_pointer: Pos2,
    /// Where the press landed on the dragged axis, in units from the centre.
    start_along: f64,
    /// Where the press carried a resize handle to, which later positions are measured from.
    start_point: DVec3,
}

/// Where along the line `center + t * axis` the mouse ray passes closest. `None` when
/// the line points along the ray.
fn along_axis(center: DVec3, axis: DVec3, origin: DVec3, direction: DVec3) -> Option<f64> {
    let between = center - origin;
    let facing = axis.dot(direction);
    let denominator = 1.0 - facing * facing;
    (denominator > 1e-6).then(|| (facing * direction.dot(between) - axis.dot(between)) / denominator)
}

fn snap(value: f64, grid: f64) -> f64 {
    (value / grid).round() * grid
}

impl GizmoDrag {
    /// Starts a rotate, scale or resize drag of a part, or a drag of the rotate mode's
    /// centre, which moves the pivot; moves are dragged along a
    /// [`crate::translation_plane::TranslationPlane`] instead. `None` when the part cannot
    /// be dragged from this angle.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        slot: usize,
        gizmo: Gizmo,
        part: Part,
        camera: &Camera3D,
        rect: Rect,
        pointer: Pos2,
        bounds: Bounds,
    ) -> Option<Self> {
        let (origin, direction) = camera.build_ray(rect, pointer);
        let (start_along, start_point) = match (gizmo.mode, part) {
            (_, Part::Box(handle)) => {
                let drag = BoxDrag::begin(handle, bounds, gizmo.frame, camera, rect, pointer)?;
                (0.0, drag.start_point)
            }
            (GizmoMode::Move, _) => return None,
            (_, Part::Axis(axis)) => (along_axis(gizmo.center, gizmo.axis(axis), origin, direction)?, DVec3::ZERO),
            _ => (0.0, DVec3::ZERO),
        };
        Some(Self {
            slot,
            part,
            gizmo,
            bounds,
            start_pointer: pointer,
            start_along,
            start_point,
        })
    }

    /// Whether the drag moves the pivot rotations turn around and not the selection: a
    /// drag of the rotate mode's centre.
    pub fn places_pivot(&self) -> bool {
        self.gizmo.mode == GizmoMode::Rotate && self.part == Part::Center
    }

    /// The point a finished rotation or scale holds still: the gizmo's centre, except that
    /// stretching along an axis holds the selection's opposite face, the one at its
    /// minimum along that axis.
    pub fn pivot(&self) -> DVec3 {
        let center = self.gizmo.center;
        match (self.gizmo.mode, self.part) {
            (GizmoMode::Scale, Part::Axis(axis)) => {
                let along = self.gizmo.axis(axis);
                center + along * (self.bounds.min[axis] - center.dot(along))
            }
            _ => center,
        }
    }

    /// The point textures stay pinned at when a resize from a box handle keeps their
    /// scale: the box's minimum corner, as for the 2D handles.
    pub fn resize_anchor(&self) -> DVec3 {
        self.gizmo.frame * self.bounds.min
    }

    /// What the drag does with the mouse at `pointer`. Scales snap the selection's size to
    /// the grid, and rotations snap to `angle_step` degrees when it is given.
    pub fn change(
        &self,
        camera: &Camera3D,
        rect: Rect,
        pointer: Pos2,
        grid: f64,
        angle_step: Option<f64>,
    ) -> Option<Change> {
        let (origin, direction) = camera.build_ray(rect, pointer);
        let center = self.gizmo.center;
        match (self.gizmo.mode, self.part) {
            (_, Part::Box(handle)) => {
                let drag = BoxDrag {
                    handle,
                    bounds: self.bounds,
                    frame: self.gizmo.frame,
                    start_point: self.start_point,
                };
                drag.resized(camera, rect, pointer, grid).map(Change::Resize)
            }
            (GizmoMode::Rotate, Part::Ring(axis)) => {
                let middle = camera.project(rect, center)?;
                let angle = |at: Pos2| f64::from(-(at.y - middle.y)).atan2(f64::from(at.x - middle.x));
                let mut turned = angle(pointer) - angle(self.start_pointer);
                turned = (turned + PI).rem_euclid(TAU) - PI;
                let around_axis = self.gizmo.axis(axis);
                if around_axis.dot(center - camera.position) > 0.0 {
                    turned = -turned;
                }
                let mut degrees = turned.to_degrees();
                if let Some(step) = angle_step {
                    degrees = snap_angle(degrees, step);
                }
                let rotation = DMat3::from_axis_angle(around_axis, degrees.to_radians());
                Some(Change::Rotate(around(center, rotation)))
            }
            (GizmoMode::Scale, Part::Axis(axis)) => {
                let along = along_axis(center, self.gizmo.axis(axis), origin, direction)?;
                let size = self.bounds.size()[axis];
                if size <= 0.0 {
                    return None;
                }
                let wanted = size + along - self.start_along;
                let mut factors = DVec3::ONE;
                factors[axis] = snap(wanted, grid).max(grid) / size;
                let frame = self.gizmo.frame;
                let stretch = frame * DMat3::from_diagonal(factors) * frame.transpose();
                Some(Change::Scale(around(self.pivot(), stretch)))
            }
            (GizmoMode::Scale, Part::Center) => {
                let size = self.bounds.size();
                let largest = size.max_element();
                if largest <= 0.0 {
                    return None;
                }
                let raised = f64::from(self.start_pointer.y - pointer.y);
                let wanted = largest * 2f64.powf(raised / UNIFORM_PIXELS);
                let factor = snap(wanted, grid).max(grid) / largest;
                Some(Change::Scale(around(
                    center,
                    DMat3::from_diagonal(DVec3::splat(factor)),
                )))
            }
            _ => None,
        }
    }
}
