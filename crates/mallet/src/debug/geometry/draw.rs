//! Draws the geometry overlays over one view.

use std::collections::HashSet;

use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, Vec2};
use glam::{DMat4, DVec3};
use mallet_vmf::displacement::Surface;
use mallet_vmf::geometry::Bounds;

use super::check::Finding;
use super::focus::Focus;
use super::shape::{self, Seat};
use crate::debug::view::{Kind, View};
use crate::editor::Editor;
use crate::scene::{Owner, Remap, SceneFace, WireMesh};
use crate::view3d::NEAR;

/// The most lines one overlay draws in a view.
const MOST_LINES: usize = 12_000;
/// The most labels one overlay writes in a view.
const MOST_LABELS: usize = 160;
/// How many meshes get the details of their faces when they are only near the camera.
const DETAILED: usize = 10;
/// How large a face near the camera has to be in the view, in points, for its details.
const SMALLEST_FACE: f64 = 28.0;
/// The most suspect places marked in a view.
const MOST_SUSPECTS: usize = 300;

const BRUSH: Color32 = Color32::WHITE;
const ENTITY: Color32 = Color32::from_rgb(150, 255, 150);
const SIDE: Color32 = Color32::from_rgb(255, 214, 120);
const NORMAL: Color32 = Color32::from_rgb(90, 220, 255);
const U_AXIS: Color32 = Color32::from_rgb(255, 90, 90);
const V_AXIS: Color32 = Color32::from_rgb(110, 240, 110);
const GRID: Color32 = Color32::from_rgb(70, 200, 190);
const START: Color32 = Color32::YELLOW;
const SUSPECT: Color32 = Color32::from_rgb(255, 80, 220);

/// The colour of a corner by how it sits on the grid.
fn seat_color(seat: Seat) -> Color32 {
    match seat {
        Seat::OnGrid => Color32::WHITE,
        Seat::OffGrid => Color32::from_rgb(255, 190, 40),
        Seat::OffUnits => Color32::from_rgb(255, 70, 70),
    }
}

/// The places of the labels already written in a view this frame, which the next ones
/// keep off, whatever overlay they are from.
#[derive(Default)]
pub struct Labels {
    /// The viewport and frame the places are about.
    of: Option<(usize, u64)>,
    taken: Vec<Rect>,
}

/// How points of the map get into the view, worked out once for the many an overlay has.
enum Lens {
    Camera {
        matrix: DMat4,
        eye: DVec3,
        forward: DVec3,
        /// How large something one unit wide is at one unit's distance, in points.
        focal: f64,
    },
    Flat,
}

/// One overlay being drawn over one view, with what is left of what it may draw.
pub struct Pen<'a> {
    view: &'a View<'a>,
    editor: &'a Editor,
    lens: Lens,
    labels: &'a mut Labels,
    lines_left: usize,
    labels_left: usize,
}

/// A face where the view shows it, moved along with a drag.
struct Shape {
    middle: DVec3,
    normal: DVec3,
    /// The length of a square's side with the face's area.
    size: f64,
}

impl Shape {
    fn of(face: &SceneFace, remap: Option<&Remap>) -> Self {
        let points: Vec<DVec3> = face.vertices.iter().map(|&point| moved(remap, point)).collect();
        let normal = match remap {
            Some(_) => shape::moved_normal(&face.vertices, &points, face.normal),
            None => face.normal,
        };
        let middle = match &face.displacement {
            Some(surface) => moved(remap, surface.positions[surface.positions.len() / 2]),
            None => shape::middle(&points),
        };
        Self {
            middle,
            normal,
            size: shape::area(&points).sqrt(),
        }
    }
}

fn moved(remap: Option<&Remap>, point: DVec3) -> DVec3 {
    remap.map_or(point, |remap| remap.apply(point))
}

/// The faces of a mesh the overlays are about, leaving out pictures and the flat boxes of
/// entities.
fn faces<'a>(mesh: &'a WireMesh, focus: &Focus) -> impl Iterator<Item = &'a SceneFace> {
    let picked_only = focus.faces_only;
    mesh.faces
        .iter()
        .filter(move |face| face.material.is_some() && !face.decal && (face.selected || !picked_only))
}

impl<'a> Pen<'a> {
    pub fn new(view: &'a View<'a>, editor: &'a Editor, labels: &'a mut Labels) -> Self {
        let of = Some((view.slot, view.painter.ctx().cumulative_pass_nr()));
        if labels.of != of {
            labels.of = of;
            labels.taken.clear();
        }
        let lens = match view.kind {
            Kind::Camera(camera, _) => Lens::Camera {
                matrix: camera.view_projection(f64::from(view.rect.aspect_ratio())),
                eye: camera.position,
                forward: camera.forward(),
                focal: camera.focal(view.rect),
            },
            Kind::Flat(_) => Lens::Flat,
        };
        Self {
            view,
            editor,
            lens,
            labels,
            lines_left: MOST_LINES,
            labels_left: MOST_LABELS,
        }
    }

    /// Where a point is in the window, or `None` behind the camera.
    fn place(&self, point: DVec3) -> Option<Pos2> {
        let Lens::Camera {
            matrix, eye, forward, ..
        } = &self.lens else {
            return self.view.project(point);
        };
        if (point - *eye).dot(*forward) < NEAR {
            return None;
        }
        let clip = *matrix * point.extend(1.0);
        let at = Vec2::new((clip.x / clip.w) as f32 + 1.0, 1.0 - (clip.y / clip.w) as f32) * 0.5;
        Some(self.view.rect.min + at * self.view.rect.size())
    }

    /// Where a point is in the window, when the view shows it.
    fn seen(&self, point: DVec3) -> Option<Pos2> {
        self.place(point).filter(|at| self.view.rect.contains(*at))
    }

    /// Draws a line while there are any left. Those out of view cost nothing.
    fn line(&mut self, a: DVec3, b: DVec3, stroke: Stroke) {
        if self.lines_left == 0 {
            return;
        }
        match (self.place(a), self.place(b)) {
            (Some(a), Some(b)) => {
                if self.view.rect.intersects(Rect::from_two_pos(a, b)) {
                    self.lines_left -= 1;
                    self.view.painter.line_segment([a, b], stroke);
                }
            }
            (None, None) => {}
            _ => {
                self.lines_left -= 1;
                self.view.line(a, b, stroke);
            }
        }
    }

    fn dot(&self, point: DVec3, radius: f32, color: Color32) {
        if let Some(at) = self.seen(point) {
            self.view.painter.circle_filled(at, radius + 1.0, Color32::from_black_alpha(180));
            self.view.painter.circle_filled(at, radius, color);
        }
    }

    /// Writes text at a point, or beside it where another label is in the way; not at all
    /// when there is no room.
    fn label(&mut self, point: DVec3, text: String, color: Color32) {
        if let Some(at) = self.seen(point) {
            self.write(at, text, color);
        }
    }

    fn write(&mut self, at: Pos2, text: String, color: Color32) {
        if self.labels_left == 0 {
            return;
        }
        let painter = self.view.painter;
        let galley = painter.layout_no_wrap(text, FontId::monospace(11.0), color);
        let size = galley.size() + Vec2::new(4.0, 0.0);
        let free = [Align2::LEFT_TOP, Align2::LEFT_BOTTOM, Align2::RIGHT_TOP, Align2::RIGHT_BOTTOM]
            .into_iter()
            .map(|corner| {
                let gap = Vec2::new(-corner.x().to_sign(), -corner.y().to_sign()) * 4.0;
                corner.anchor_size(at + gap, size)
            })
            .find(|place| !self.labels.taken.iter().any(|taken| taken.intersects(*place)));
        let Some(place) = free else { return };
        self.labels_left -= 1;
        self.labels.taken.push(place);
        painter.rect_filled(place, 2.0, Color32::from_black_alpha(170));
        painter.galley(place.min + Vec2::new(2.0, 0.0), galley, color);
    }

    /// How much a face is turned towards the view, from -1 to 1. In a 2D view both sides
    /// of the map count as towards it.
    fn facing(&self, shape: &Shape) -> f64 {
        match (&self.lens, self.view.kind) {
            (Lens::Camera { eye, .. }, _) => (*eye - shape.middle).normalize_or_zero().dot(shape.normal),
            (Lens::Flat, Kind::Flat(flat)) => shape.normal[flat.axis.axes()[2]].abs(),
            (Lens::Flat, Kind::Camera(..)) => 0.0,
        }
    }

    /// Whether a face is turned towards the view and, unless it is of the selection, large
    /// enough there to write on.
    fn readable(&self, focus: &Focus, shape: &Shape) -> bool {
        let scale = match (&self.lens, self.view.kind) {
            (Lens::Camera { eye, focal, .. }, _) => focal / eye.distance(shape.middle).max(NEAR),
            (Lens::Flat, Kind::Flat(flat)) => flat.scale,
            (Lens::Flat, Kind::Camera(..)) => 0.0,
        };
        self.facing(shape) > 0.05 && (focus.selected || shape.size * scale >= SMALLEST_FACE)
    }

    /// The meshes of `focus` with where a drag has moved them.
    fn meshes(&self, focus: &Focus) -> Vec<(&'a WireMesh, Option<Remap>)> {
        let editor = self.editor;
        focus
            .meshes
            .iter()
            .filter_map(|&index| editor.scene.meshes.get(index))
            .map(|mesh| (mesh, mesh.appearance(&editor.overlay).1))
            .collect()
    }

    /// How many of the meshes get the details of their faces.
    fn detailed(focus: &Focus) -> usize {
        if focus.selected {
            usize::MAX
        } else {
            DETAILED
        }
    }

    /// The boxes around selected meshes.
    pub fn bounds(&mut self, meshes: impl Iterator<Item = usize>) {
        let editor = self.editor;
        for mesh in meshes.filter_map(|index| editor.scene.meshes.get(index)) {
            if self.lines_left == 0 {
                break;
            }
            let (_, remap) = mesh.appearance(&editor.overlay);
            let boxes = [
                (mesh.mapped_bounds(remap.as_ref()), Color32::YELLOW),
                (mesh.mapped_geometry_bounds(remap.as_ref()), Color32::LIGHT_BLUE),
            ];
            for (bounds, color) in boxes {
                self.outline(&bounds, Stroke::new(1.0_f32, color));
            }
        }
    }

    fn outline(&mut self, bounds: &Bounds, stroke: Stroke) {
        for [a, b] in crate::scene::box_edges(bounds) {
            self.line(a, b, stroke);
        }
    }

    /// Brush and entity ids in the middle of each object, then side ids on the faces.
    pub fn ids(&mut self, focus: &Focus) {
        let meshes = self.meshes(focus);
        let vmf = self.editor.document.as_ref().map(|document| &document.vmf);
        let mut named = HashSet::new();
        for (mesh, remap) in &meshes {
            let middle = mesh.mapped_geometry_bounds(remap.as_ref()).center();
            if self.seen(middle).is_none() {
                continue;
            }
            let mut color = BRUSH;
            let mut lines = Vec::new();
            if let Some(Owner::Entity(id)) = mesh.owner.filter(|owner| named.insert(*owner)) {
                let class = vmf.and_then(|vmf| vmf.entity_by_id(id)).map_or("entity", |entity| entity.classname());
                lines.push(format!("{class} {id}"));
                color = ENTITY;
            }
            lines.extend(mesh.solid.map(|id| format!("brush {id}")));
            if !lines.is_empty() {
                self.label(middle, lines.join("\n"), color);
            }
        }
        for (mesh, remap) in meshes.iter().take(Self::detailed(focus)) {
            for face in faces(mesh, focus) {
                let Some(side) = face.side else { continue };
                let shape = Shape::of(face, remap.as_ref());
                if self.readable(focus, &shape) {
                    self.label(shape.middle, format!("side {side}"), SIDE);
                }
            }
        }
    }

    /// A line from the middle of each face along its normal.
    pub fn normals(&mut self, focus: &Focus) {
        for (mesh, remap) in self.meshes(focus) {
            for face in faces(mesh, focus) {
                let shape = Shape::of(face, remap.as_ref());
                if !focus.selected && self.facing(&shape) < 0.0 {
                    continue;
                }
                let tip = shape.middle + shape.normal * (shape.size * 0.3).clamp(4.0, 32.0);
                self.line(shape.middle, tip, Stroke::new(1.5_f32, NORMAL));
                self.dot(tip, 2.0, NORMAL);
            }
        }
    }

    /// Each brush's corners with their numbers, coloured by how they sit on the grid. Those
    /// of one brush that a view shows in the same place share a marker, which has the colour
    /// of the worst of them.
    pub fn vertices(&mut self, focus: &Focus) {
        let mut marks: Vec<(Pos2, Seat, String)> = Vec::new();
        for (order, (mesh, remap)) in self.meshes(focus).into_iter().enumerate() {
            if faces(mesh, focus).next().is_none() {
                continue;
            }
            let start = marks.len();
            for (number, corner) in shape::corners(mesh).0.into_iter().enumerate() {
                let point = moved(remap.as_ref(), corner);
                let Some(at) = self.seen(point) else { continue };
                let seat = shape::seat(point, self.editor.grid);
                let text = match seat {
                    Seat::OffUnits if focus.selected => format!("{number}: {}", shape::triple(point)),
                    _ if order < Self::detailed(focus) => number.to_string(),
                    _ => String::new(),
                };
                match marks[start..].iter_mut().find(|(other, ..)| other.distance(at) < 2.0) {
                    Some((_, worst, texts)) => {
                        *worst = seat.max(*worst);
                        texts.push_str(", ");
                        texts.push_str(&text);
                    }
                    None => marks.push((at, seat, text)),
                }
            }
        }
        marks.sort_by_key(|(_, seat, _)| *seat);
        for (at, seat, _) in &marks {
            self.view.painter.circle_filled(*at, 3.5, Color32::from_black_alpha(180));
            self.view.painter.circle_filled(*at, 2.5, seat_color(*seat));
        }
        for (at, seat, text) in marks.into_iter().rev() {
            if !text.trim_matches([',', ' ']).is_empty() {
                self.write(at, text, seat_color(seat));
            }
        }
    }

    /// The directions a face's texture runs in, with its scales.
    pub fn axes(&mut self, focus: &Focus) {
        for (mesh, remap) in self.meshes(focus).into_iter().take(Self::detailed(focus).saturating_mul(2)) {
            for face in faces(mesh, focus) {
                let still = Shape::of(face, None);
                let shape = Shape::of(face, remap.as_ref());
                if !self.readable(focus, &shape) {
                    continue;
                }
                let length = (still.size * 0.35).clamp(4.0, 64.0);
                let mut flat = Vec::new();
                for (axis, name, color) in [(&face.uaxis, "U", U_AXIS), (&face.vaxis, "V", V_AXIS)] {
                    match shape::along_face(axis, face.normal) {
                        Some(direction) => {
                            let start = match &face.displacement {
                                Some(_) => shape::middle(&face.vertices),
                                None => still.middle,
                            };
                            let ends = [start, start + direction * length].map(|point| moved(remap.as_ref(), point));
                            self.line(ends[0], ends[1], Stroke::new(2.0_f32, color));
                            if let Some(at) = self.seen(ends[1]) {
                                let font = FontId::monospace(12.0);
                                self.view.painter.text(at, Align2::CENTER_CENTER, name, font, Color32::WHITE);
                            }
                        }
                        None => flat.push(name),
                    }
                }
                let mut text = format!(
                    "{} x {}  lm {}",
                    shape::number(face.uaxis.scale),
                    shape::number(face.vaxis.scale),
                    shape::number(face.lightmap_scale)
                );
                if !flat.is_empty() {
                    text.push_str(&format!("\n{} not on the face", flat.join(" and ")));
                }
                self.label(shape.middle, text, if flat.is_empty() { Color32::WHITE } else { U_AXIS });
            }
        }
    }

    /// Displacements' triangles, start corners and powers. Those there are no lines left
    /// for show only their outline.
    pub fn displacements(&mut self, focus: &Focus) {
        for (mesh, remap) in self.meshes(focus) {
            for face in faces(mesh, focus) {
                let Some(surface) = &face.displacement else { continue };
                let edges = surface.edges();
                let fits = edges.len() * 2 <= self.lines_left;
                for [a, b] in if fits { edges } else { surface.outline() } {
                    self.line(moved(remap.as_ref(), a), moved(remap.as_ref(), b), Stroke::new(1.0_f32, GRID));
                }
                let start = moved(remap.as_ref(), surface.positions[surface.corner_vertex(0)]);
                self.dot(start, 4.0, START);
                self.label(start, format!("start, power {}", power(surface)), START);
            }
        }
    }

    /// The suspect places, nearest first.
    pub fn suspects<'f>(&mut self, findings: impl Iterator<Item = &'f Finding>) {
        let middle = self.view.rect.center();
        let mut seen: Vec<(f64, &Finding)> = findings
            .filter_map(|finding| {
                let at = self.seen(finding.at)?;
                let distance = match &self.lens {
                    Lens::Camera { eye, .. } => eye.distance(finding.at),
                    Lens::Flat => f64::from(at.distance(middle)),
                };
                Some((distance, finding))
            })
            .collect();
        seen.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, finding) in seen.into_iter().take(MOST_SUSPECTS) {
            for &[a, b] in &finding.lines {
                self.line(a, b, Stroke::new(2.0_f32, SUSPECT));
            }
            self.dot(finding.at, 3.5, SUSPECT);
            self.label(finding.at, format!("{} {}", finding.kind.label(), finding.solid), SUSPECT);
        }
    }
}

/// The power of a displacement: how many times its sides are halved.
pub fn power(surface: &Surface) -> u32 {
    (surface.size.max(2) - 1).ilog2()
}
