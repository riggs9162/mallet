//! Drawing for the rendering overlays: many boxes at once, colours from cheap to
//! expensive, and legends.

use eframe::egui::{epaint, pos2, vec2, Align2, Color32, FontId, Id, Mesh, Pos2, Rect, Shape, Stroke, StrokeKind};
use glam::{DMat4, DVec3};
use mallet_vmf::geometry::Bounds;

use crate::debug::view::{Kind, View};

/// Size of a legend's text, in points.
const LEGEND_TEXT: f32 = 12.0;
/// Height of a line of a legend.
const LEGEND_LINE: f32 = 15.0;
/// Space around a legend and between two of them.
const LEGEND_GAP: f32 = 6.0;
/// Height the tool's hints take along the bottom of a 3D view, which legends stay above.
const HINTS: f32 = 26.0;
/// How far ahead of the camera a label is put on a box whose middle is not in sight.
const LABEL_AHEAD: f64 = 256.0;
/// Boxes smaller than this on screen are drawn as dots.
const SMALLEST_BOX: f32 = 2.0;

/// The four corners of each side of a box, going around it: the low and high side across
/// X, then Y, then Z. Each corner's bits are its X, Y and Z.
const BOX_SIDES: [[usize; 4]; 6] = [
    [0, 2, 6, 4],
    [1, 3, 7, 5],
    [0, 1, 5, 4],
    [2, 3, 7, 6],
    [0, 1, 3, 2],
    [4, 5, 7, 6],
];

/// Corners of a box joined by its twelve edges.
const BOX_EDGES: [[usize; 2]; 12] = [
    [0, 1],
    [2, 3],
    [4, 5],
    [6, 7],
    [0, 2],
    [1, 3],
    [4, 6],
    [5, 7],
    [0, 4],
    [1, 5],
    [2, 6],
    [3, 7],
];

/// The corners of a box, each one's bits being its X, Y and Z.
fn corners(bounds: &Bounds) -> [DVec3; 8] {
    std::array::from_fn(|corner| {
        let side = |axis: usize| {
            if corner >> axis & 1 == 0 {
                bounds.min[axis]
            } else {
                bounds.max[axis]
            }
        };
        DVec3::new(side(0), side(1), side(2))
    })
}

/// How far a point is from a box; zero inside it.
pub fn distance_to(bounds: &Bounds, point: DVec3) -> f64 {
    point.distance(point.clamp(bounds.min, bounds.max))
}

/// Where on a box its label goes: its middle, or when that is not in sight, the part of the
/// box nearest to what the camera looks at.
pub fn label_place(view: &View<'_>, bounds: &Bounds) -> DVec3 {
    let middle = bounds.center();
    match view.kind {
        Kind::Camera(camera, _) if !view.project(middle).is_some_and(|at| view.rect.contains(at)) => {
            let ahead = camera.position + camera.forward() * LABEL_AHEAD;
            ahead.clamp(bounds.min, bounds.max)
        }
        _ => middle,
    }
}

/// The labels written in a view so far, to leave out those that would cover another.
#[derive(Default)]
pub struct Labels {
    taken: Vec<Rect>,
}

impl Labels {
    /// Takes the room for `letters` letters at `at`, when no other label is in it.
    fn fits(&mut self, at: Pos2, letters: usize) -> bool {
        const LETTER: f32 = 6.7;
        const LINE: f32 = 13.0;
        let room = Rect::from_min_size(at, vec2(letters as f32 * LETTER, LINE));
        let free = !self.taken.iter().any(|taken| taken.intersects(room));
        if free {
            self.taken.push(room);
        }
        free
    }

    /// Writes `text` at a point of the map, unless another label is in the way.
    pub fn write(&mut self, view: &View<'_>, point: DVec3, text: &str, color: Color32) {
        let at = view.project(point).filter(|at| view.rect.contains(*at));
        if at.is_some_and(|at| self.fits(at, text.chars().count())) {
            view.label(point, text, color);
        }
    }
}

/// The nearest `most` of `items` by the distance `distance` gives, farthest first so that
/// what is near is drawn over what is far, and how many there were.
pub fn nearest<T>(items: impl Iterator<Item = T>, most: usize, distance: impl Fn(&T) -> f64) -> (Vec<T>, usize) {
    let mut found: Vec<(f64, T)> = items.map(|item| (distance(&item), item)).collect();
    let total = found.len();
    if most == 0 {
        return (Vec::new(), total);
    }
    if total > most {
        found.select_nth_unstable_by(most - 1, |a, b| a.0.total_cmp(&b.0));
        found.truncate(most);
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    (found.into_iter().map(|(_, item)| item).collect(), total)
}

/// A colour from cheap to expensive for `share` from 0 to 1: green, yellow, red.
pub fn ramp(share: f32) -> Color32 {
    let share = share.clamp(0.0, 1.0);
    let level = |amount: f32| (amount.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(level(share * 2.0), level((1.0 - share) * 2.0), 40)
}

/// How many doublings the colours from cheap to expensive span.
const COST_DOUBLINGS: f64 = 6.0;

/// Where `value` lies on the scale that ends at `most`, from 0 to 1, each doubling counting
/// the same, as costs range from a dozen to a hundred thousand. What costs less than a
/// 64th of `most` is all at 0.
pub fn cost_share(value: f64, most: f64) -> f32 {
    if value <= 0.0 || most <= 0.0 {
        return 0.0;
    }
    ((value / most).log2() / COST_DOUBLINGS + 1.0).clamp(0.0, 1.0) as f32
}

/// What costs `share` of the way up the scale that ends at `most`, the other way around.
pub fn cost_at(share: f64, most: f64) -> f64 {
    most * ((share - 1.0) * COST_DOUBLINGS).exp2()
}

/// The corners of the smallest convex outline around `points`, in order.
pub fn hull(points: &[Pos2]) -> Vec<Pos2> {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    sorted.dedup();
    if sorted.len() < 3 {
        return sorted;
    }
    let turns = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x) > 0.0;
    let mut outline: Vec<Pos2> = Vec::with_capacity(sorted.len() + 1);
    let there = sorted.iter();
    let back = sorted.iter().rev().skip(1);
    let mut start = 2;
    for (step, point) in there.chain(back).enumerate() {
        if step == sorted.len() {
            start = outline.len() + 1;
        }
        while outline.len() >= start && !turns(outline[outline.len() - 2], outline[outline.len() - 1], *point) {
            outline.pop();
        }
        outline.push(*point);
    }
    outline.pop();
    outline
}

/// A number with its thousands apart.
pub fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A view whose camera matrix is worked out once, for drawing thousands of boxes, and the
/// shapes gathered for it so far.
pub struct Sheet<'a> {
    pub view: &'a View<'a>,
    matrix: DMat4,
    fills: Mesh,
    lines: Vec<Shape>,
}

impl<'a> Sheet<'a> {
    pub fn new(view: &'a View<'a>) -> Self {
        let matrix = match view.kind {
            Kind::Camera(camera, _) => camera.view_projection(f64::from(view.rect.aspect_ratio())),
            Kind::Flat(_) => DMat4::IDENTITY,
        };
        Self {
            view,
            matrix,
            fills: Mesh::default(),
            lines: Vec::new(),
        }
    }

    /// The eye of a 3D view; `None` in a 2D view.
    pub fn eye(&self) -> Option<DVec3> {
        match self.view.kind {
            Kind::Camera(camera, _) => Some(camera.position),
            Kind::Flat(_) => None,
        }
    }

    /// Whether this is one of the 2D views.
    pub fn flat(&self) -> bool {
        self.eye().is_none()
    }

    fn place(&self, point: DVec3) -> Option<Pos2> {
        if self.flat() {
            return self.view.project(point);
        }
        let clip = self.matrix * point.extend(1.0);
        let rect = self.view.rect;
        (clip.w >= crate::view3d::NEAR).then(|| {
            pos2(
                rect.left() + ((clip.x / clip.w + 1.0) * 0.5) as f32 * rect.width(),
                rect.top() + ((1.0 - clip.y / clip.w) * 0.5) as f32 * rect.height(),
            )
        })
    }

    /// Where a box lies in a 2D view.
    fn flat_rect(&self, bounds: &Bounds) -> Option<Rect> {
        let rect = Rect::from_two_pos(self.view.project(bounds.min)?, self.view.project(bounds.max)?);
        self.view.rect.intersects(rect).then_some(rect)
    }

    fn quad(&mut self, points: [Pos2; 4], color: Color32) {
        let first = self.fills.vertices.len() as u32;
        for point in points {
            self.fills.colored_vertex(point, color);
        }
        self.fills.add_triangle(first, first + 1, first + 2);
        self.fills.add_triangle(first, first + 2, first + 3);
    }

    /// Draws the edges of a box, or a dot where it is too small to have any.
    pub fn outline(&mut self, bounds: &Bounds, stroke: Stroke) {
        if self.flat() {
            let Some(rect) = self.flat_rect(bounds) else {
                return;
            };
            if rect.width().max(rect.height()) < SMALLEST_BOX {
                let dot = Rect::from_center_size(rect.center(), vec2(SMALLEST_BOX, SMALLEST_BOX));
                self.fill_rect(dot, stroke.color);
            } else {
                self.lines.push(Shape::rect_stroke(rect, 0.0, stroke, StrokeKind::Middle));
            }
            return;
        }
        let corners = corners(bounds);
        let placed = corners.map(|corner| self.place(corner));
        if let [Some(_), Some(_), Some(_), Some(_), Some(_), Some(_), Some(_), Some(_)] = placed {
            let around = Rect::from_points(&placed.map(|point| point.unwrap_or_default()));
            if !self.view.rect.intersects(around) {
                return;
            }
            if around.width().max(around.height()) < SMALLEST_BOX {
                let dot = Rect::from_center_size(around.center(), vec2(SMALLEST_BOX, SMALLEST_BOX));
                self.fill_rect(dot, stroke.color);
                return;
            }
        }
        for [a, b] in BOX_EDGES {
            match (placed[a], placed[b]) {
                (Some(a), Some(b)) => self.lines.push(Shape::line_segment([a, b], stroke)),
                (None, None) => {}
                _ => self.line(corners[a], corners[b], stroke),
            }
        }
    }

    /// Draws a straight line, cut where it passes behind the camera.
    pub fn line(&mut self, a: DVec3, b: DVec3, stroke: Stroke) {
        let ends = match self.view.kind {
            Kind::Camera(camera, _) => camera.project_segment(self.view.rect, a, b),
            Kind::Flat(_) => self.place(a).zip(self.place(b)).map(|(a, b)| [a, b]),
        };
        if let Some(ends) = ends.filter(|ends| self.view.rect.intersects(Rect::from_two_pos(ends[0], ends[1]))) {
            self.lines.push(Shape::line_segment(ends, stroke));
        }
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Color32) {
        self.quad([rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()], color);
    }

    /// Tints a box: its rectangle in a 2D view, or its sides that face the camera. A side
    /// that reaches behind the camera is left out.
    pub fn fill(&mut self, bounds: &Bounds, color: Color32) {
        let Some(eye) = self.eye() else {
            if let Some(rect) = self.flat_rect(bounds) {
                self.fill_rect(rect.expand(0.5), color);
            }
            return;
        };
        let placed = corners(bounds).map(|corner| self.place(corner));
        for (side, points) in BOX_SIDES.iter().enumerate() {
            let axis = side / 2;
            let faces = if side % 2 == 0 {
                eye[axis] < bounds.min[axis]
            } else {
                eye[axis] > bounds.max[axis]
            };
            if !faces {
                continue;
            }
            if let [Some(a), Some(b), Some(c), Some(d)] = points.map(|corner| placed[corner]) {
                if self.view.rect.intersects(Rect::from_points(&[a, b, c, d])) {
                    self.quad([a, b, c, d], color);
                }
            }
        }
    }

    /// Draws a closed curve through `points`.
    pub fn ring(&mut self, points: &[DVec3], stroke: Stroke) {
        for (index, point) in points.iter().enumerate() {
            self.line(*point, points[(index + 1) % points.len()], stroke);
        }
    }

    /// Fills the outline of `points` in a 2D view.
    pub fn fill_outline(&mut self, points: &[DVec3], color: Color32) {
        let placed: Vec<Pos2> = points.iter().filter_map(|point| self.place(*point)).collect();
        let outline = hull(&placed);
        let first = self.fills.vertices.len() as u32;
        for point in &outline {
            self.fills.colored_vertex(*point, color);
        }
        for corner in 1..(outline.len() as u32).saturating_sub(1) {
            self.fills.add_triangle(first, first + corner, first + corner + 1);
        }
    }

    /// Shows what was gathered: the tints, and the lines over them.
    pub fn finish(self) {
        self.view.painter.add(Shape::mesh(self.fills));
        self.view.painter.extend(self.lines);
    }
}

/// One line of a legend: a coloured mark, if it has one, and what it means.
pub type LegendLine = (Option<Color32>, String);

/// Where the next legend of a view goes: the frame and how much of the view's height the
/// ones before it take.
#[derive(Clone, Copy, Default)]
struct LegendStack {
    frame: u64,
    height: f32,
}

/// Writes a legend in the bottom left corner of a view, above those already there. With
/// `scale`, a bar of colours from cheap to expensive stands under its title, with that
/// text for its start, middle and end.
pub fn legend(view: &View<'_>, title: &str, scale: Option<[String; 3]>, lines: &[LegendLine]) {
    const BAR: f32 = 160.0;
    let painter = view.painter;
    let frame = painter.ctx().cumulative_pass_nr();
    let id = Id::new(("debug rendering legend", view.slot));
    let mut stack: LegendStack = painter.ctx().data(|data| data.get_temp(id)).unwrap_or_default();
    if stack.frame != frame {
        stack = LegendStack { frame, height: 0.0 };
    }
    let font = FontId::proportional(LEGEND_TEXT);
    let title = painter.layout_no_wrap(title.to_owned(), font.clone(), Color32::WHITE);
    let rows: Vec<_> = lines
        .iter()
        .map(|(mark, text)| (*mark, painter.layout_no_wrap(text.clone(), font.clone(), Color32::LIGHT_GRAY)))
        .collect();
    let mark_width = LEGEND_LINE;
    let widest = rows
        .iter()
        .map(|(mark, text)| text.size().x + if mark.is_some() { mark_width } else { 0.0 })
        .fold(title.size().x.max(if scale.is_some() { BAR + 24.0 } else { 0.0 }), f32::max);
    let bar_lines = if scale.is_some() { 2 } else { 0 };
    let height = LEGEND_LINE * (1 + bar_lines + rows.len()) as f32 + LEGEND_GAP;
    let hints = if matches!(view.kind, Kind::Camera(..)) { HINTS } else { 0.0 };
    let bottom = view.rect.bottom() - LEGEND_GAP - hints - stack.height;
    let area = Rect::from_min_size(
        pos2(view.rect.left() + LEGEND_GAP, bottom - height),
        vec2(widest + 2.0 * LEGEND_GAP, height),
    );
    painter.rect_filled(area, 3.0, Color32::from_black_alpha(190));
    let mut at = area.left_top() + vec2(LEGEND_GAP, LEGEND_GAP / 2.0);
    painter.galley(at, title, Color32::WHITE);
    at.y += LEGEND_LINE;
    if let Some([start, middle, end]) = scale {
        let mut bar = Mesh::default();
        for step in 0..=8_u32 {
            let share = step as f32 / 8.0;
            let x = at.x + share * BAR;
            bar.colored_vertex(pos2(x, at.y + 2.0), ramp(share));
            bar.colored_vertex(pos2(x, at.y + LEGEND_LINE - 2.0), ramp(share));
            if step > 0 {
                let first = step * 2 - 2;
                bar.add_triangle(first, first + 1, first + 2);
                bar.add_triangle(first + 1, first + 2, first + 3);
            }
        }
        painter.add(Shape::mesh(bar));
        at.y += LEGEND_LINE;
        let marks = [
            (0.0, start, Align2::LEFT_TOP),
            (0.5, middle, Align2::CENTER_TOP),
            (1.0, end, Align2::CENTER_TOP),
        ];
        for (share, text, align) in marks {
            painter.text(pos2(at.x + share * BAR, at.y), align, text, font.clone(), Color32::LIGHT_GRAY);
        }
        at.y += LEGEND_LINE;
    }
    for (mark, text) in rows {
        let mut x = at.x;
        if let Some(color) = mark {
            let center = pos2(x + 5.0, at.y + LEGEND_LINE / 2.0);
            painter.add(epaint::RectShape::filled(Rect::from_center_size(center, vec2(9.0, 9.0)), 1.0, color));
            x += mark_width;
        }
        painter.galley(pos2(x, at.y), text, Color32::LIGHT_GRAY);
        at.y += LEGEND_LINE;
    }
    stack.height += height + LEGEND_GAP / 2.0;
    painter.ctx().data_mut(|data| data.insert_temp(id, stack));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_costs_share_the_scale_by_doublings() {
        assert_eq!(cost_share(0.0, 640.0), 0.0);
        assert_eq!(cost_share(5.0, 640.0), 0.0);
        assert_eq!(cost_share(10.0, 640.0), 0.0);
        assert!((cost_share(80.0, 640.0) - 0.5).abs() < 1e-6);
        assert_eq!(cost_share(640.0, 640.0), 1.0);
        assert_eq!(cost_share(900.0, 640.0), 1.0);
        assert_eq!(cost_share(5.0, 0.0), 0.0);
        assert!((cost_at(0.5, 640.0) - 80.0).abs() < 1e-9);
    }

    #[test]
    fn debug_labels_that_would_cover_another_are_left_out() {
        let mut labels = Labels::default();
        assert!(labels.fits(pos2(10.0, 10.0), 10));
        assert!(!labels.fits(pos2(40.0, 15.0), 10));
        assert!(labels.fits(pos2(10.0, 30.0), 10));
    }

    #[test]
    fn debug_ramp_goes_from_green_over_yellow_to_red() {
        assert_eq!(ramp(-1.0), Color32::from_rgb(0, 255, 40));
        assert_eq!(ramp(0.5), Color32::from_rgb(255, 255, 40));
        assert_eq!(ramp(2.0), Color32::from_rgb(255, 0, 40));
    }

    #[test]
    fn debug_nearest_keeps_the_near_ones_and_draws_them_last() {
        let (kept, total) = nearest([5.0, 1.0, 3.0, 9.0].into_iter(), 2, |value| *value);
        assert_eq!((kept, total), (vec![3.0, 1.0], 4));
        let (none, total) = nearest([1.0].into_iter(), 0, |value| *value);
        assert_eq!((none.len(), total), (0, 1));
    }

    #[test]
    fn debug_hull_leaves_out_points_inside() {
        let points = [(0.0, 0.0), (4.0, 0.0), (2.0, 1.0), (4.0, 4.0), (0.0, 4.0), (0.0, 0.0)].map(|(x, y)| pos2(x, y));
        let outline = hull(&points);
        assert_eq!(outline.len(), 4);
        assert!(!outline.contains(&pos2(2.0, 1.0)));
        assert_eq!(hull(&points[..2]).len(), 2);
    }

    #[test]
    fn debug_numbers_are_grouped() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1234), "1,234");
        assert_eq!(grouped(123_456), "123,456");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    #[test]
    fn debug_distance_to_a_box_is_zero_inside() {
        let bounds = Bounds {
            min: DVec3::ZERO,
            max: DVec3::splat(10.0),
        };
        assert_eq!(distance_to(&bounds, DVec3::splat(5.0)), 0.0);
        assert_eq!(distance_to(&bounds, DVec3::new(13.0, 14.0, 5.0)), 5.0);
    }
}
