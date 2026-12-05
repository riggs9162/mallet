//! The graph view of Map > Map Logic: every entity that takes part in the map's logic as
//! a card, and every output as an arrow from the entity that fires it to the entities it
//! reaches. Cards are laid out in columns so the logic reads from left to right, from
//! what starts a chain to what it ends in, and chains that have nothing to do with each
//! other sit one under the other. Drag to pan, scroll to zoom.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use egui_phosphor::regular as icon;

use super::logic_window::Click;
use super::properties::OUTPUT_COLOR;
use crate::logic::{self, LogicIndex, Severity, Wire};

const NODE_SIZE: Vec2 = Vec2::new(190.0, 46.0);
/// Space between the columns, which the arrows cross.
const COLUMN_GAP: f32 = 170.0;
const ROW_GAP: f32 = 18.0;
/// Space between chains that are not connected to each other.
const CHAIN_GAP: f32 = 44.0;
/// Room left around a fitted graph, wider at the sides where arrows that point back
/// swing out past the cards.
const FIT_MARGIN: Vec2 = Vec2::new(90.0, 30.0);
const MIN_ZOOM: f32 = 0.08;
const MAX_ZOOM: f32 = 2.0;
/// Zoom below which cards show no text, as it could not be read.
const TEXT_ZOOM: f32 = 0.32;
/// Zoom from which arrows are labelled with their output and input.
const LABEL_ZOOM: f32 = 0.85;
/// How near the pointer has to be to an arrow, in pixels, to be on it.
const EDGE_REACH: f32 = 6.0;
/// Times the columns are put in order by where their neighbours are.
const ORDER_SWEEPS: usize = 6;
const BROKEN_COLOR: Color32 = Color32::from_rgb(235, 110, 90);
const CAUTION_COLOR: Color32 = Color32::from_rgb(235, 190, 80);

/// What a card stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum NodeKind {
    /// An entity in the map.
    Entity(u32),
    /// A target only the game knows, such as `!activator`, or one inside an instance.
    Elsewhere(String),
    /// A target nothing in the map is called.
    Missing(String),
}

struct Node {
    kind: NodeKind,
    title: String,
    subtitle: String,
    /// Top-left corner, in the graph's own units.
    at: Pos2,
    /// The worst issue among the outputs the entity fires.
    severity: Option<Severity>,
    fires: usize,
    receives: usize,
    /// Outputs the entity sends to itself.
    loops: usize,
}

/// One output an arrow carries.
struct Carried {
    source: u32,
    row: usize,
    label: String,
    sentence: String,
    issues: String,
}

/// An arrow: every output one card sends to another.
struct Edge {
    from: usize,
    to: usize,
    carried: Vec<Carried>,
    broken: bool,
}

#[derive(Default)]
struct Layout {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    size: Vec2,
}

/// What the graph remembers between frames.
pub(super) struct GraphState {
    logic: Option<Arc<LogicIndex>>,
    /// The outputs the layout was made for.
    shown: Vec<(u32, usize)>,
    layout: Layout,
    pan: Vec2,
    zoom: f32,
    /// Keep the whole graph fitted in the view, until it is panned or zoomed by hand.
    fit: bool,
    /// The size of the view the graph was last fitted to.
    fitted: Vec2,
}

impl Default for GraphState {
    fn default() -> Self {
        Self {
            logic: None,
            shown: Vec::new(),
            layout: Layout::default(),
            pan: Vec2::ZERO,
            zoom: 1.0,
            fit: true,
            fitted: Vec2::ZERO,
        }
    }
}

/// Finds or adds the card for `kind`.
fn node(nodes: &mut Vec<Node>, places: &mut HashMap<NodeKind, usize>, kind: NodeKind, logic: &LogicIndex) -> usize {
    if let Some(found) = places.get(&kind) {
        return *found;
    }
    let (title, subtitle) = match &kind {
        NodeKind::Entity(id) => match logic.label(*id) {
            Some(label) if !label.name.is_empty() => (label.name.clone(), label.classname.clone()),
            Some(label) => (label.classname.clone(), format!("#{id}, no name")),
            None => (format!("entity {id}"), String::new()),
        },
        NodeKind::Elsewhere(name) => (name.clone(), "decided in game".to_owned()),
        NodeKind::Missing(name) => (name.clone(), "nothing has this name".to_owned()),
    };
    places.insert(kind.clone(), nodes.len());
    nodes.push(Node {
        kind,
        title,
        subtitle,
        at: Pos2::ZERO,
        severity: None,
        fires: 0,
        receives: 0,
        loops: 0,
    });
    nodes.len() - 1
}

/// The cards and arrows of `wires`, not yet placed.
fn collect(logic: &LogicIndex, wires: &[&Wire]) -> Layout {
    let mut nodes = Vec::new();
    let mut places = HashMap::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut edge_places: HashMap<(usize, usize), usize> = HashMap::new();
    for wire in wires {
        let from = node(&mut nodes, &mut places, NodeKind::Entity(wire.source), logic);
        nodes[from].fires += 1;
        nodes[from].severity = nodes[from].severity.max(wire.severity());
        let target = wire.connection.target.trim().to_owned();
        let ends: Vec<usize> = if !wire.targets.is_empty() {
            wire.targets
                .iter()
                .map(|id| node(&mut nodes, &mut places, NodeKind::Entity(*id), logic))
                .collect()
        } else if target.is_empty() {
            Vec::new()
        } else if wire.runtime || wire.instanced {
            vec![node(&mut nodes, &mut places, NodeKind::Elsewhere(target.to_ascii_lowercase()), logic)]
        } else {
            vec![node(&mut nodes, &mut places, NodeKind::Missing(target.to_ascii_lowercase()), logic)]
        };
        for to in ends {
            if to == from {
                nodes[from].loops += 1;
                continue;
            }
            nodes[to].receives += 1;
            let at = *edge_places.entry((from, to)).or_insert_with(|| {
                edges.push(Edge {
                    from,
                    to,
                    carried: Vec::new(),
                    broken: false,
                });
                edges.len() - 1
            });
            edges[at].broken |= !wire.issues.is_empty();
            edges[at].carried.push(Carried {
                source: wire.source,
                row: wire.row,
                label: format!("{} > {}", wire.connection.output.trim(), wire.connection.input.trim()),
                sentence: logic::sentence(&wire.connection),
                issues: wire.issue_text(),
            });
        }
    }
    Layout {
        nodes,
        edges,
        size: Vec2::ZERO,
    }
}

/// The chain each card belongs to: cards joined by arrows, whichever way they point,
/// share a number.
fn chains(count: usize, edges: &[Edge]) -> Vec<usize> {
    let mut parent: Vec<usize> = (0..count).collect();
    fn root(parent: &mut [usize], mut at: usize) -> usize {
        while parent[at] != at {
            parent[at] = parent[parent[at]];
            at = parent[at];
        }
        at
    }
    for edge in edges {
        let (a, b) = (root(&mut parent, edge.from), root(&mut parent, edge.to));
        parent[a] = b;
    }
    (0..count).map(|at| root(&mut parent, at)).collect()
}

/// Which arrows point back along a chain, so the rest can be put in columns: found by
/// walking the arrows from the cards nothing points at.
fn backward_edges(count: usize, edges: &[Edge]) -> Vec<bool> {
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut incoming = vec![0usize; count];
    for (index, edge) in edges.iter().enumerate() {
        out[edge.from].push(index);
        incoming[edge.to] += 1;
    }
    let mut starts: Vec<usize> = (0..count).collect();
    starts.sort_by_key(|at| incoming[*at]);
    let mut state = vec![0u8; count];
    let mut backward = vec![false; edges.len()];
    for start in starts {
        if state[start] != 0 {
            continue;
        }
        let mut stack = vec![(start, 0usize)];
        state[start] = 1;
        while let Some((at, next)) = stack.last_mut() {
            let Some(index) = out[*at].get(*next).copied() else {
                state[*at] = 2;
                stack.pop();
                continue;
            };
            *next += 1;
            let to = edges[index].to;
            match state[to] {
                0 => {
                    state[to] = 1;
                    stack.push((to, 0));
                }
                1 => backward[index] = true,
                _ => {}
            }
        }
    }
    backward
}

/// The column of each card: one further right than the furthest card that points at it.
fn columns(count: usize, edges: &[Edge], backward: &[bool]) -> Vec<usize> {
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut waiting = vec![0usize; count];
    for (edge, _) in edges.iter().zip(backward).filter(|(_, back)| !**back) {
        out[edge.from].push(edge.to);
        waiting[edge.to] += 1;
    }
    let mut column = vec![0usize; count];
    let mut ready: Vec<usize> = (0..count).filter(|at| waiting[*at] == 0).collect();
    while let Some(at) = ready.pop() {
        for to in &out[at] {
            column[*to] = column[*to].max(column[at] + 1);
            waiting[*to] -= 1;
            if waiting[*to] == 0 {
                ready.push(*to);
            }
        }
    }
    column
}

/// Places the cards: each chain in columns from left to right, the cards of a column
/// ordered to keep the arrows short, and the chains one under the other, largest first.
fn place(layout: &mut Layout) {
    let count = layout.nodes.len();
    let chain = chains(count, &layout.edges);
    let backward = backward_edges(count, &layout.edges);
    let column = columns(count, &layout.edges, &backward);
    let mut neighbours: Vec<Vec<usize>> = vec![Vec::new(); count];
    for edge in &layout.edges {
        neighbours[edge.from].push(edge.to);
        neighbours[edge.to].push(edge.from);
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for at in 0..count {
        groups.entry(chain[at]).or_default().push(at);
    }
    let mut groups: Vec<Vec<usize>> = groups.into_values().collect();
    groups.sort_by_key(|group| (std::cmp::Reverse(group.len()), group[0]));

    let mut top = 0.0f32;
    let mut width = 0.0f32;
    let mut row = vec![0.0f32; count];
    for group in groups {
        let depth = group.iter().map(|at| column[*at]).max().unwrap_or(0) + 1;
        let mut layers: Vec<Vec<usize>> = vec![Vec::new(); depth];
        for at in &group {
            layers[column[*at]].push(*at);
        }
        for layer in &layers {
            for (index, at) in layer.iter().enumerate() {
                row[*at] = index as f32;
            }
        }
        for sweep in 0..ORDER_SWEEPS {
            let order: Vec<usize> = if sweep % 2 == 0 {
                (0..depth).collect()
            } else {
                (0..depth).rev().collect()
            };
            for at_layer in order {
                let mut keyed: Vec<(f32, usize)> = layers[at_layer]
                    .iter()
                    .map(|at| {
                        let near: Vec<f32> = neighbours[*at]
                            .iter()
                            .filter(|other| column[**other] != at_layer)
                            .map(|other| row[*other])
                            .collect();
                        let key = if near.is_empty() {
                            row[*at]
                        } else {
                            near.iter().sum::<f32>() / near.len() as f32
                        };
                        (key, *at)
                    })
                    .collect();
                keyed.sort_by(|a, b| a.0.total_cmp(&b.0));
                layers[at_layer] = keyed.iter().map(|(_, at)| *at).collect();
                for (index, at) in layers[at_layer].iter().enumerate() {
                    row[*at] = index as f32;
                }
            }
        }
        let tallest = layers.iter().map(Vec::len).max().unwrap_or(1) as f32;
        let height = tallest * NODE_SIZE.y + (tallest - 1.0) * ROW_GAP;
        for (at_layer, layer) in layers.iter().enumerate() {
            let own = layer.len() as f32 * NODE_SIZE.y + (layer.len() as f32 - 1.0).max(0.0) * ROW_GAP;
            let start = top + (height - own) * 0.5;
            for (index, at) in layer.iter().enumerate() {
                layout.nodes[*at].at = Pos2::new(
                    at_layer as f32 * (NODE_SIZE.x + COLUMN_GAP),
                    start + index as f32 * (NODE_SIZE.y + ROW_GAP),
                );
            }
        }
        width = width.max(depth as f32 * NODE_SIZE.x + (depth as f32 - 1.0) * COLUMN_GAP);
        top += height + CHAIN_GAP;
    }
    layout.size = Vec2::new(width, (top - CHAIN_GAP).max(0.0));
}

impl GraphState {
    /// Lays the graph out again when the map's logic or the outputs shown changed.
    fn refresh(&mut self, logic: &Arc<LogicIndex>, wires: &[&Wire]) {
        let shown: Vec<(u32, usize)> = wires.iter().map(|wire| (wire.source, wire.row)).collect();
        let same = self.logic.as_ref().is_some_and(|known| Arc::ptr_eq(known, logic));
        if same && shown == self.shown {
            return;
        }
        let first = self.logic.is_none();
        let regrouped = shown != self.shown;
        let mut layout = collect(logic, wires);
        place(&mut layout);
        self.layout = layout;
        self.logic = Some(Arc::clone(logic));
        self.shown = shown;
        if first || regrouped {
            self.fit = true;
            self.fitted = Vec2::ZERO;
        }
    }

    fn fit_to(&mut self, rect: Rect) {
        let size = self.layout.size.max(Vec2::splat(1.0));
        let room = rect.size() - FIT_MARGIN * 2.0;
        self.zoom = (room.x / size.x).min(room.y / size.y).clamp(MIN_ZOOM, 1.0);
        self.pan = (rect.size() - size * self.zoom) * 0.5;
        self.fitted = rect.size();
    }
}

/// A point of the curve from `a` to `b` that leaves and arrives level, `t` of the way
/// along.
fn curve_point([a, b, c, d]: [Pos2; 4], t: f32) -> Pos2 {
    let u = 1.0 - t;
    (a.to_vec2() * (u * u * u) + b.to_vec2() * (3.0 * u * u * t) + c.to_vec2() * (3.0 * u * t * t) + d.to_vec2() * (t * t * t))
        .to_pos2()
}

/// The curve of an arrow between two cards on screen: out of the right of one and into
/// the left of the other, swinging wide when the arrow points back.
fn curve(from: Rect, to: Rect, zoom: f32) -> [Pos2; 4] {
    let a = from.right_center();
    let d = to.left_center();
    let reach = if d.x > a.x {
        ((d.x - a.x) * 0.5).max(30.0 * zoom)
    } else {
        (90.0 * zoom) + (a.x - d.x) * 0.25
    };
    let lift = if d.x > a.x { 0.0 } else { (NODE_SIZE.y * 0.9) * zoom };
    [a, a + Vec2::new(reach, -lift), d - Vec2::new(reach, lift), d]
}

/// Draws the graph of `wires` and returns what a click on it asks for.
pub(super) fn draw(
    ui: &mut egui::Ui,
    state: &mut GraphState,
    logic: &Arc<LogicIndex>,
    wires: &[&Wire],
    selected: &[u32],
    picked: &mut Option<(u32, usize)>,
    height: f32,
) -> Option<Click> {
    state.refresh(logic, wires);
    let size = egui::vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals().clone();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
    if state.layout.nodes.is_empty() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "No outputs to draw.",
            egui::FontId::proportional(13.0),
            visuals.weak_text_color(),
        );
        return None;
    }
    if state.fit && state.fitted != rect.size() {
        state.fit_to(rect);
    }
    if response.dragged() {
        state.pan += response.drag_delta();
        state.fit = false;
    }
    let pointer = response.hover_pos();
    if let Some(at) = pointer {
        let scroll = ui.input(|input| input.smooth_scroll_delta.y + input.zoom_delta().ln() * 240.0);
        if scroll != 0.0 {
            let zoom = (state.zoom * (scroll * 0.0025).exp()).clamp(MIN_ZOOM, MAX_ZOOM);
            let anchor = at - rect.min;
            state.pan = anchor - (anchor - state.pan) * (zoom / state.zoom);
            state.zoom = zoom;
            state.fit = false;
        }
    }
    let zoom = state.zoom;
    let origin = rect.min + state.pan;
    let layout = &state.layout;
    let card = |node: &Node| Rect::from_min_size(origin + node.at.to_vec2() * zoom, NODE_SIZE * zoom);
    let cards: Vec<Rect> = layout.nodes.iter().map(card).collect();
    let curves: Vec<[Pos2; 4]> = layout
        .edges
        .iter()
        .map(|edge| curve(cards[edge.from], cards[edge.to], zoom))
        .collect();

    let over_node = pointer.and_then(|at| cards.iter().position(|card| card.contains(at)));
    let over_edge = pointer.filter(|_| over_node.is_none()).and_then(|at| {
        curves.iter().position(|points| {
            Rect::from_points(points).expand(EDGE_REACH).contains(at)
                && (0..=24).any(|step| curve_point(*points, step as f32 / 24.0).distance(at) <= EDGE_REACH)
        })
    });
    let lit_edge = |index: usize| {
        let edge = &layout.edges[index];
        over_edge == Some(index)
            || over_node.is_some_and(|node| edge.from == node || edge.to == node)
            || edge.carried.iter().any(|carried| *picked == Some((carried.source, carried.row)))
    };
    let focused = over_node.is_some() || over_edge.is_some();

    let mut labels: Vec<(usize, Color32)> = Vec::new();
    for (index, (edge, points)) in layout.edges.iter().zip(&curves).enumerate() {
        if !rect.intersects(Rect::from_points(points)) {
            continue;
        }
        let lit = lit_edge(index);
        let base = if edge.broken { BROKEN_COLOR } else { OUTPUT_COLOR };
        let color = if focused && !lit { base.gamma_multiply(0.22) } else { base };
        let width = if lit { 2.4 } else { 1.4 } + (edge.carried.len().min(4) as f32 - 1.0) * 0.4;
        let stroke = Stroke::new(width, color);
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            *points,
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
        let tip = points[3];
        let back = (tip - curve_point(*points, 0.94)).normalized();
        let side = Vec2::new(-back.y, back.x);
        let length = (9.0 * zoom).clamp(4.0, 11.0);
        painter.add(egui::Shape::convex_polygon(
            vec![tip, tip - back * length + side * length * 0.45, tip - back * length - side * length * 0.45],
            color,
            Stroke::NONE,
        ));
        if lit || (zoom >= LABEL_ZOOM && !focused) {
            labels.push((index, color));
        }
    }

    for (index, (node, card)) in layout.nodes.iter().zip(&cards).enumerate() {
        if !rect.intersects(*card) {
            continue;
        }
        let near = over_node == Some(index)
            || over_node.is_some_and(|over| {
                layout
                    .edges
                    .iter()
                    .any(|edge| (edge.from == over && edge.to == index) || (edge.to == over && edge.from == index))
            })
            || over_edge.is_some_and(|edge| layout.edges[edge].from == index || layout.edges[edge].to == index);
        let fade = if focused && !near { 0.35 } else { 1.0 };
        let chosen = matches!(node.kind, NodeKind::Entity(id) if selected.contains(&id));
        let (fill, edge_color) = match (&node.kind, node.severity) {
            (NodeKind::Missing(_), _) => (BROKEN_COLOR.gamma_multiply(0.16), BROKEN_COLOR),
            (NodeKind::Elsewhere(_), _) => (visuals.faint_bg_color, visuals.weak_text_color()),
            (_, Some(Severity::Error)) => (visuals.window_fill, BROKEN_COLOR),
            (_, Some(Severity::Warning)) => (visuals.window_fill, CAUTION_COLOR),
            _ => (visuals.window_fill, visuals.widgets.noninteractive.bg_stroke.color),
        };
        let stroke = if chosen {
            Stroke::new(2.2_f32, visuals.selection.stroke.color)
        } else {
            Stroke::new(1.2_f32, edge_color.gamma_multiply(fade))
        };
        let rounding = 5.0 * zoom.min(1.0);
        painter.rect_filled(*card, rounding, fill.gamma_multiply(fade.max(0.6)));
        if chosen {
            painter.rect_filled(*card, rounding, visuals.selection.bg_fill.gamma_multiply(0.35));
        }
        painter.rect_stroke(*card, rounding, stroke, egui::StrokeKind::Inside);
        if zoom < TEXT_ZOOM {
            continue;
        }
        let inner = card.shrink2(Vec2::new(8.0, 5.0) * zoom);
        let clip = painter.with_clip_rect(inner.intersect(rect));
        let ghost = !matches!(node.kind, NodeKind::Entity(_));
        let title_color = match &node.kind {
            NodeKind::Missing(_) => BROKEN_COLOR,
            NodeKind::Elsewhere(_) => visuals.weak_text_color(),
            NodeKind::Entity(_) => visuals.strong_text_color(),
        };
        let mut title = egui::text::LayoutJob::single_section(
            node.title.clone(),
            egui::TextFormat {
                font_id: egui::FontId::proportional(13.0 * zoom),
                color: title_color.gamma_multiply(fade),
                italics: ghost,
                ..Default::default()
            },
        );
        title.wrap = egui::text::TextWrapping::truncate_at_width(inner.width());
        clip.galley(inner.left_top(), ui.fonts(|fonts| fonts.layout_job(title)), title_color);
        let small = egui::FontId::proportional(10.5 * zoom);
        let weak = visuals.weak_text_color().gamma_multiply(fade);
        let mut counts = String::new();
        if node.receives > 0 {
            counts.push_str(&format!("{} {}  ", icon::ARROW_SQUARE_IN, node.receives));
        }
        if node.fires > 0 {
            counts.push_str(&format!("{} {}", icon::ARROW_SQUARE_OUT, node.fires));
        }
        if node.loops > 0 {
            counts.push_str(&format!("  {} {}", icon::ARROW_COUNTER_CLOCKWISE, node.loops));
        }
        let counts = clip.layout_no_wrap(counts, small.clone(), weak);
        let counts_width = counts.size().x;
        clip.galley(inner.right_bottom() - counts.size(), counts, weak);
        let mut subtitle =
            egui::text::LayoutJob::single_section(node.subtitle.clone(), egui::TextFormat::simple(small, weak));
        subtitle.wrap = egui::text::TextWrapping::truncate_at_width((inner.width() - counts_width - 6.0 * zoom).max(1.0));
        let subtitle = ui.fonts(|fonts| fonts.layout_job(subtitle));
        clip.galley(Pos2::new(inner.left(), inner.bottom() - subtitle.size().y), subtitle, weak);
    }

    for (index, color) in labels {
        let (edge, points) = (&layout.edges[index], &curves[index]);
        let text = match edge.carried.as_slice() {
            [only] => only.label.clone(),
            [first, rest @ ..] => format!("{} +{}", first.label, rest.len()),
            [] => String::new(),
        };
        let at = curve_point(*points, 0.5);
        let font = egui::FontId::proportional((11.0 * zoom).clamp(10.0, 13.0));
        let galley = painter.layout_no_wrap(text, font, color);
        let place = at - galley.size() * 0.5;
        painter.rect_filled(
            Rect::from_min_size(place, galley.size()).expand(2.0),
            3.0,
            visuals.extreme_bg_color.gamma_multiply(0.92),
        );
        painter.galley(place, galley, color);
    }

    let mut click = None;
    if let Some(index) = over_node {
        let node = &layout.nodes[index];
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        let fired: Vec<&Carried> = layout
            .edges
            .iter()
            .filter(|edge| edge.from == index)
            .flat_map(|edge| &edge.carried)
            .collect();
        response.clone().on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(&node.title).strong());
            ui.label(RichText::new(&node.subtitle).weak());
            for carried in fired.iter().take(8) {
                ui.label(RichText::new(&carried.label).color(OUTPUT_COLOR));
            }
            if fired.len() > 8 {
                ui.label(RichText::new(format!("and {} more", fired.len() - 8)).weak());
            }
            if matches!(node.kind, NodeKind::Entity(_)) {
                ui.label(RichText::new("Click to select, double-click to edit its outputs").weak().small());
            }
        });
        if let NodeKind::Entity(id) = node.kind {
            if response.double_clicked() {
                click = Some(Click::Edit(id));
            } else if response.clicked() {
                click = Some(Click::Select(vec![id]));
            }
        }
    } else if let Some(index) = over_edge {
        let edge = &layout.edges[index];
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        response.clone().on_hover_ui_at_pointer(|ui| {
            for carried in edge.carried.iter().take(8) {
                ui.label(&carried.sentence);
                if !carried.issues.is_empty() {
                    ui.label(RichText::new(&carried.issues).color(BROKEN_COLOR));
                }
            }
            if edge.carried.len() > 8 {
                ui.label(RichText::new(format!("and {} more", edge.carried.len() - 8)).weak());
            }
        });
        if let (true, Some(first)) = (response.clicked(), edge.carried.first()) {
            *picked = Some((first.source, first.row));
            click = Some(Click::Select(vec![first.source]));
        }
    } else if response.double_clicked() {
        state.fit = true;
        state.fitted = Vec2::ZERO;
    }

    let legend = format!(
        "{} cards, {} arrows   drag to pan, scroll to zoom, double-click empty space to fit",
        layout.nodes.len(),
        layout.edges.len()
    );
    painter.text(
        rect.left_bottom() + Vec2::new(8.0, -6.0),
        egui::Align2::LEFT_BOTTOM,
        legend,
        egui::FontId::proportional(11.0),
        visuals.weak_text_color(),
    );
    click
}
