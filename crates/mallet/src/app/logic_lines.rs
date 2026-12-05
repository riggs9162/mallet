//! Show Connections: lines in the views between the selected entities and the entities
//! their outputs reach, and from the entities whose outputs reach them. Outgoing lines
//! have the colour of outputs and incoming ones the colour of inputs, each with an arrow
//! at the end the input arrives at, so a glance shows which way the logic runs.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Stroke};
use glam::DVec3;

use super::properties::{INPUT_COLOR, OUTPUT_COLOR};
use crate::editor::Editor;
use crate::logic::LogicIndex;
use crate::scene::Owner;
use crate::view2d::View2D;
use crate::view3d::Camera3D;

/// Most selected entities whose connections are drawn; more would hide the map.
const MAX_SOURCES: usize = 200;
/// Most lines drawn at once.
const MAX_LINES: usize = 1500;
/// Most lines that still get their output and input written beside them.
const MAX_LABELLED: usize = 14;
const LINE_WIDTH: f32 = 1.6;
const ARROW_PIXELS: f32 = 10.0;
/// Colour of a line whose output has something wrong with it.
const BROKEN_COLOR: Color32 = Color32::from_rgb(235, 110, 90);

/// One line from the entity that fires an output to an entity it reaches.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    from: DVec3,
    to: DVec3,
    /// Whether a selected entity fires it; otherwise one receives it.
    outgoing: bool,
    broken: bool,
    /// The output and input it carries, with how many when several share the line.
    label: String,
}

/// The lines last worked out and what they were worked out for: the map's logic, the
/// selection and the geometry.
#[derive(Default)]
pub(super) struct LineCache {
    logic: Option<Arc<LogicIndex>>,
    generations: (u64, u64),
    lines: Arc<Vec<Line>>,
}

impl LineCache {
    /// The lines for the editor's selection, worked out again only after the map or the
    /// selection changed.
    pub(super) fn lines(&mut self, editor: &Editor) -> Arc<Vec<Line>> {
        if !editor.selection.iter().any(|owner| matches!(owner, Owner::Entity(_))) {
            return Arc::default();
        }
        let logic = editor.logic();
        let generations = (editor.scene.selection_generation, editor.scene.geometry_generation);
        let same = self.logic.as_ref().is_some_and(|known| Arc::ptr_eq(known, &logic));
        if !same || generations != self.generations {
            self.generations = generations;
            self.lines = Arc::new(selection_lines(editor, &logic));
            self.logic = Some(logic);
        }
        Arc::clone(&self.lines)
    }
}

/// Where a line to each of `ids` ends: a point entity's origin, or the middle of a brush
/// entity's brushes.
fn anchors(editor: &Editor, ids: &HashSet<u32>) -> HashMap<u32, DVec3> {
    let mut found = HashMap::new();
    let mut boxes: HashMap<u32, (DVec3, DVec3)> = HashMap::new();
    for mesh in &editor.scene.meshes {
        let Some(Owner::Entity(id)) = mesh.owner else { continue };
        if !ids.contains(&id) || mesh.geometry_bounds.is_empty() {
            continue;
        }
        let bounds = boxes.entry(id).or_insert((mesh.geometry_bounds.min, mesh.geometry_bounds.max));
        bounds.0 = bounds.0.min(mesh.geometry_bounds.min);
        bounds.1 = bounds.1.max(mesh.geometry_bounds.max);
    }
    for id in ids {
        let Some(entity) = editor.entity(*id) else { continue };
        let point = entity.solids().next().is_none().then(|| entity.origin()).flatten();
        let middle = boxes.get(id).map(|(min, max)| (*min + *max) * 0.5);
        if let Some(at) = point.or(middle).or_else(|| entity.origin()) {
            found.insert(*id, at);
        }
    }
    found
}

fn selection_lines(editor: &Editor, logic: &LogicIndex) -> Vec<Line> {
    let selected: Vec<u32> = editor
        .selection
        .iter()
        .filter_map(|owner| match owner {
            Owner::Entity(id) => Some(*id),
            Owner::Solid(_) => None,
        })
        .filter(|id| logic.involves(*id))
        .take(MAX_SOURCES)
        .collect();
    if selected.is_empty() {
        return Vec::new();
    }
    let chosen: HashSet<u32> = selected.iter().copied().collect();
    let mut pairs: Vec<(u32, u32, bool, bool, String)> = Vec::new();
    let mut add = |from: u32, to: u32, outgoing: bool, broken: bool, text: String| {
        if from == to {
            return;
        }
        match pairs.iter_mut().find(|pair| pair.0 == from && pair.1 == to) {
            Some(pair) => {
                pair.3 |= broken;
                if !pair.4.ends_with('…') {
                    pair.4.push_str(" …");
                }
            }
            None => pairs.push((from, to, outgoing, broken, text)),
        }
    };
    for id in &selected {
        for wire in logic.outputs_of(*id) {
            let text = format!("{} > {}", wire.connection.output.trim(), wire.connection.input.trim());
            for target in &wire.targets {
                add(*id, *target, true, !wire.issues.is_empty(), text.clone());
            }
        }
        for wire in logic.inputs_of(*id).filter(|wire| !chosen.contains(&wire.source)) {
            let text = format!("{} > {}", wire.connection.output.trim(), wire.connection.input.trim());
            add(wire.source, *id, false, !wire.issues.is_empty(), text);
        }
    }
    pairs.truncate(MAX_LINES);
    let ends: HashSet<u32> = pairs.iter().flat_map(|pair| [pair.0, pair.1]).collect();
    let at = anchors(editor, &ends);
    pairs
        .into_iter()
        .filter_map(|(from, to, outgoing, broken, label)| {
            Some(Line {
                from: *at.get(&from)?,
                to: *at.get(&to)?,
                outgoing,
                broken,
                label,
            })
        })
        .collect()
}

fn color(line: &Line) -> Color32 {
    if line.broken {
        BROKEN_COLOR
    } else if line.outgoing {
        OUTPUT_COLOR
    } else {
        INPUT_COLOR
    }
}

/// Draws one line on screen with its arrow, and its label when there is room for labels.
fn draw_line(painter: &Painter, [a, b]: [Pos2; 2], line: &Line, labelled: bool) {
    let color = color(line);
    let stroke = Stroke::new(LINE_WIDTH, color);
    painter.line_segment([a, b], stroke);
    let along = b - a;
    let length = along.length();
    if length < ARROW_PIXELS * 1.5 {
        return;
    }
    let forward = along / length;
    let side = egui::vec2(-forward.y, forward.x);
    for tip in [b, a + along * 0.5] {
        let back = tip - forward * ARROW_PIXELS;
        painter.add(egui::Shape::convex_polygon(
            vec![tip, back + side * ARROW_PIXELS * 0.4, back - side * ARROW_PIXELS * 0.4],
            color,
            Stroke::NONE,
        ));
    }
    painter.circle_filled(a, 2.5, color);
    if labelled && length > 90.0 {
        let at = a + along * 0.5 + side * 9.0 + egui::vec2(0.0, -7.0);
        let font = egui::FontId::proportional(11.0);
        let galley = painter.layout_no_wrap(line.label.clone(), font, color);
        let rect = Rect::from_min_size(at, galley.size()).expand(2.0);
        painter.rect_filled(rect, 3.0, Color32::from_black_alpha(170));
        painter.galley(at, galley, color);
    }
}

/// Draws the selection's connections in a 2D view.
pub(super) fn draw_2d(painter: &Painter, view: &View2D, rect: Rect, lines: &[Line]) {
    let labelled = lines.len() <= MAX_LABELLED;
    for line in lines {
        let a = view.to_screen(rect, view.axis.project(line.from));
        let b = view.to_screen(rect, view.axis.project(line.to));
        if rect.expand(4000.0).contains(a) && rect.expand(4000.0).contains(b) {
            draw_line(painter, [a, b], line, labelled);
        }
    }
}

/// Draws the selection's connections in a 3D view.
pub(super) fn draw_3d(painter: &Painter, camera: &Camera3D, rect: Rect, lines: &[Line]) {
    let labelled = lines.len() <= MAX_LABELLED;
    for line in lines {
        if let Some(ends) = camera.project_segment(rect, line.from, line.to) {
            draw_line(painter, ends, line, labelled);
        }
    }
}
