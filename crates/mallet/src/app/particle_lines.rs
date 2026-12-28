//! Lines in the views from a selected `info_particle_system` to the entities its
//! `cpointN` keys name, with the number of the control point at the far end. They show
//! and hide with Show Connections.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke};
use glam::DVec3;

use crate::editor::Editor;
use crate::scene::Owner;
use crate::view2d::View2D;
use crate::view3d::Camera3D;

/// Most lines drawn at once.
const MAX_LINES: usize = 500;
const LINE_WIDTH: f32 = 1.4;
const LINE_COLOR: Color32 = Color32::from_rgb(205, 140, 240);

/// One line from a particle system to a place it reads, with the numbers of the control
/// points that are there.
pub(super) struct Line {
    from: DVec3,
    to: DVec3,
    label: String,
}

/// The lines last worked out, and the selection and geometry generations they were worked
/// out for.
#[derive(Default)]
pub(super) struct LineCache {
    generations: Option<(u64, u64)>,
    lines: Arc<Vec<Line>>,
}

impl LineCache {
    /// The lines for the editor's selection, worked out again only after the map or the
    /// selection changed.
    pub(super) fn lines(&mut self, editor: &Editor) -> Arc<Vec<Line>> {
        let generations = Some((editor.scene.selection_generation, editor.scene.geometry_generation));
        if generations != self.generations {
            self.generations = generations;
            self.lines = Arc::new(selection_lines(editor));
        }
        Arc::clone(&self.lines)
    }
}

/// The lines of the selected particle systems. Systems that instances place get none,
/// since they cannot be selected on their own.
fn selection_lines(editor: &Editor) -> Vec<Line> {
    if editor.scene.particles.is_empty() || editor.selection.is_empty() {
        return Vec::new();
    }
    let selected: HashSet<u32> = editor
        .selection
        .iter()
        .filter_map(|owner| match owner {
            Owner::Entity(id) => Some(*id),
            Owner::Solid(_) => None,
        })
        .collect();
    let mut lines = Vec::new();
    for system in &editor.scene.particles {
        if system.instance.is_some() || !selected.contains(&system.entity) {
            continue;
        }
        let mut ends: BTreeMap<[u64; 3], (DVec3, Vec<String>)> = BTreeMap::new();
        for point in &system.points {
            if let Some(anchor) = &point.anchor {
                let place = anchor.origin.to_array().map(f64::to_bits);
                ends.entry(place).or_insert((anchor.origin, Vec::new())).1.push(point.index.to_string());
            }
        }
        lines.extend(ends.into_values().map(|(to, numbers)| Line {
            from: system.anchor.origin,
            to,
            label: numbers.join(", "),
        }));
        if lines.len() >= MAX_LINES {
            break;
        }
    }
    lines.truncate(MAX_LINES);
    lines
}

fn draw_line(painter: &Painter, [a, b]: [Pos2; 2], label: &str) {
    painter.line_segment([a, b], Stroke::new(LINE_WIDTH, LINE_COLOR));
    painter.circle_filled(b, 3.0, LINE_COLOR);
    let galley = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(12.0), LINE_COLOR);
    let at = b + egui::vec2(6.0, -galley.size().y - 2.0);
    let backdrop = Rect::from_min_size(at, galley.size()).expand(2.0);
    painter.rect_filled(backdrop, 3.0, Color32::from_black_alpha(170));
    painter.galley(at, galley, LINE_COLOR);
}

/// Draws the lines in a 2D view.
pub(super) fn draw_2d(painter: &Painter, view: &View2D, rect: Rect, lines: &[Line]) {
    for line in lines {
        let a = view.to_screen(rect, view.axis.project(line.from));
        let b = view.to_screen(rect, view.axis.project(line.to));
        if rect.expand(4000.0).contains(a) && rect.expand(4000.0).contains(b) {
            draw_line(painter, [a, b], &line.label);
        }
    }
}

/// Draws the lines in a 3D view.
pub(super) fn draw_3d(painter: &Painter, camera: &Camera3D, rect: Rect, lines: &[Line]) {
    for line in lines {
        if let Some(ends) = camera.project_segment(rect, line.from, line.to) {
            draw_line(painter, ends, &line.label);
        }
    }
}
