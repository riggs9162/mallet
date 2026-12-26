//! What the 3D renderer does with the map: what it draws, what it leaves out and why, what
//! that costs, and how the lighting preview shares out its lights.
//!
//! The 2D views show what the first 3D view on show does. `freeze` keeps the results of one
//! moment, so one can fly around and look at what was left out; the renderer itself goes on
//! as always.

mod draw;
mod lights;
mod window;

use eframe::egui::{self, Color32, Stroke};
use glam::DVec3;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::light::LightKind;

use self::draw::{
    cost_at, cost_share, distance_to, grouped, label_place, legend, nearest, ramp, Labels, LegendLine, Sheet,
};
use self::lights::{Lamp, LightGrid};
use super::view::Kind;
use super::{timing, Area, Command, Item, View};
use crate::editor::{Editor, SLOTS};
use crate::render3d::debug_info::{ChunkInfo, Fate, LightInfo, PropInfo, ShadowMap};
use crate::render3d::{CameraStyle, ViewFilter};
use crate::view3d::Camera3D;

/// The most boxes an overlay draws in one 3D view, the nearest first.
const MOST_BOXES: usize = 600;
/// The most boxes an overlay draws in one 2D view, where a box takes a single shape.
const MOST_FLAT_BOXES: usize = 6000;
/// The most labels an overlay writes in one view.
const MOST_LABELS: usize = 32;
/// How near a chunk and a prop are labelled, in units.
const CHUNK_LABELS: f64 = 2048.0;
const PROP_LABELS: f64 = 768.0;
/// How far away boxes are as faint as they get.
const FAINT: f64 = 2048.0;
/// The most lights drawn in one view.
const MOST_LIGHTS: usize = 80;
/// The most lights whose reach a 3D view shows, where the circles of many cannot be told
/// apart; the others are dots.
const MOST_REACHES: usize = 12;
/// Corners of the circles that show a light's reach.
const CIRCLE: usize = 40;
/// How many grid cells around the camera's the 3D view counts lights in.
const CELLS_AROUND: usize = 2;
/// How wide a grid cell has to be on screen for its count to fit.
const CELL_TEXT: f64 = 24.0;

const DRAWN: Color32 = Color32::from_rgb(60, 220, 90);
const HIDDEN: Color32 = Color32::from_rgb(255, 80, 70);
const OUT_OF_VIEW: Color32 = Color32::from_rgb(130, 140, 160);
const FADED: Color32 = Color32::from_rgb(90, 160, 255);
const FRUSTUM: Color32 = Color32::from_rgb(255, 210, 60);
const FROZEN: Color32 = Color32::from_rgb(120, 220, 255);
const OWN_SHADOW: Color32 = Color32::from_rgb(255, 210, 60);
const SMALL_SHADOW: Color32 = Color32::from_rgb(90, 220, 220);
const NO_SHADOW: Color32 = Color32::from_rgb(170, 170, 170);

fn fate_color(fate: Fate) -> Color32 {
    match fate {
        Fate::Drawn => DRAWN,
        Fate::Occluded => HIDDEN,
        Fate::OutOfView => OUT_OF_VIEW,
        Fate::Faded => FADED,
    }
}

/// Which comes first when boxes lie over each other: what is drawn covers what is not.
fn fate_order(fate: Fate) -> u8 {
    match fate {
        Fate::OutOfView => 0,
        Fate::Faded => 1,
        Fate::Occluded => 2,
        Fate::Drawn => 3,
    }
}

/// What the draw cost overlays count.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cost {
    Triangles,
    Calls,
}

/// Where a camera stands and what it takes in.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    position: DVec3,
    forward: DVec3,
    right: DVec3,
    up: DVec3,
    /// Half the width and height of the view one unit ahead of the camera.
    half: [f64; 2],
    far: f64,
}

impl Pose {
    fn new(camera: &Camera3D, aspect: f64) -> Self {
        let half = (camera.fov.clamp(1.0, 179.0).to_radians() * 0.5).tan();
        Self {
            position: camera.position,
            forward: camera.forward(),
            right: camera.right(),
            up: camera.up(),
            half: [half, half / aspect.max(1e-3)],
            far: camera.far,
        }
    }

    /// The corners of the view at the camera's draw distance, going around it.
    fn far_corners(&self) -> [DVec3; 4] {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(across, upward)| {
            let aside = self.right * (across * self.half[0]) + self.up * (upward * self.half[1]);
            self.position + (self.forward + aside) * self.far
        })
    }
}

/// What a 3D view drew and left out.
#[derive(Clone)]
struct Culled {
    /// What this was worked out from; it is worked out again when that changes.
    key: Option<(u64, [u32; 2], ViewFilter, Pose)>,
    chunks: Vec<ChunkInfo>,
    props: Vec<PropInfo>,
    /// The geometry the props' numbers belong to.
    generation: u64,
}

/// The results kept by `freeze`.
struct Frozen {
    culled: Culled,
    pose: Pose,
    /// The tab they were taken in; the others go on live.
    tab: u64,
}

/// The lights sorted by place, and what they were sorted from.
struct SortedLights {
    generation: u64,
    options: crate::config::LightingOptions,
    grid: LightGrid,
    /// The columns of the grid along X, Y and Z.
    columns: [Vec<([usize; 3], u16)>; 3],
}

/// The rendering overlays' state.
#[derive(Default)]
pub struct Rendering {
    /// What each viewport slot's 3D view did in its latest draw.
    live: [Option<Culled>; SLOTS],
    frozen: Option<Frozen>,
    lights: Option<SortedLights>,
    window: window::Window,
}

/// The first 3D view on show that draws faces, and how it looks at the map.
fn camera_slot(editor: &Editor) -> Option<usize> {
    let draws = |slot: usize| {
        let style = editor.layout.mode(slot).camera_style();
        editor.slot_rect(slot).is_some() && style.is_some_and(|style| style != CameraStyle::Wireframe)
    };
    (0..SLOTS).find(|slot| draws(*slot))
}

fn pose_of(editor: &Editor, slot: usize) -> Pose {
    let [width, height] = editor.slot_pixels(slot);
    Pose::new(&editor.camera, f64::from(width) / f64::from(height.max(1)))
}

/// What the camera in `slot` drew and left out in its latest draw.
fn cull(editor: &Editor, slot: usize) -> Option<Culled> {
    let gpu = editor.gpu.as_ref()?;
    let size = editor.slot_pixels(slot);
    let filter = editor.view_filter();
    let camera = &editor.camera;
    Some(Culled {
        key: Some((gpu.culling_stamp(slot), size, filter, pose_of(editor, slot))),
        chunks: gpu.chunk_info(slot, camera, size[0] as f32 / size[1].max(1) as f32),
        props: gpu.prop_info(slot, &editor.scene, camera, size, filter),
        generation: editor.scene.geometry_generation,
    })
}

/// Where the colours for `costs` end: at what all but the dearest fiftieth stay under, so
/// that one huge model does not make everything else look cheap.
fn high_end(mut costs: Vec<f64>) -> f64 {
    costs.sort_by(f64::total_cmp);
    let rank = (costs.len() as f64 * 0.98).ceil() as usize;
    costs.get(rank.saturating_sub(1)).copied().unwrap_or(1.0).max(1.0)
}

/// How strongly a box is drawn for an eye at `eye`: fainter the farther away it is, so that
/// hundreds of boxes behind each other can still be told apart. In 2D views, without an
/// eye, all are drawn the same.
fn nearness(eye: Option<DVec3>, bounds: &Bounds) -> f32 {
    let far = eye.map_or(0.0, |eye| distance_to(bounds, eye) / FAINT);
    (1.0 - far).clamp(0.15, 1.0) as f32
}

/// The last part of a model's path, without its ending.
fn short_name(key: &str) -> &str {
    let name = key.rsplit('/').next().unwrap_or(key);
    name.split(".mdl").next().unwrap_or(name)
}

/// How many of `fates` are drawn, hidden, out of view and faded, as lines of a legend.
fn fate_lines(fates: impl Iterator<Item = Fate>, kinds: &[(Fate, &str)]) -> Vec<LegendLine> {
    let mut counts = [0; 4];
    for fate in fates {
        counts[usize::from(fate_order(fate))] += 1;
    }
    kinds
        .iter()
        .map(|(fate, name)| {
            let count = counts[usize::from(fate_order(*fate))];
            (Some(fate_color(*fate)), format!("{name}: {}", grouped(count)))
        })
        .collect()
}

/// A corner of a circle around `center` in the plane of `across` and `upward`.
fn circle(center: DVec3, across: DVec3, upward: DVec3) -> Vec<DVec3> {
    (0..CIRCLE)
        .map(|step| {
            let (sin, cos) = (step as f64 / CIRCLE as f64 * std::f64::consts::TAU).sin_cos();
            center + across * cos + upward * sin
        })
        .collect()
}

impl Rendering {
    /// Whether the kept results of `freeze` belong to the map on show.
    fn is_frozen(&self, editor: &Editor) -> bool {
        self.frozen.as_ref().is_some_and(|frozen| frozen.tab == editor.active_tab_id())
    }

    /// Works out what the 3D view in `slot` did again, when it has drawn something else
    /// since.
    fn refresh(&mut self, editor: &Editor, slot: usize) {
        let Some(gpu) = &editor.gpu else {
            return;
        };
        let key = (
            gpu.culling_stamp(slot),
            editor.slot_pixels(slot),
            editor.view_filter(),
            pose_of(editor, slot),
        );
        if self.live[slot].as_ref().is_none_or(|live| live.key != Some(key)) {
            let _time = timing::scope("look up what was drawn");
            self.live[slot] = cull(editor, slot);
        }
    }

    /// What `view` shows the results of: the frozen ones, or those of the 3D view itself or
    /// of the first one on show for a 2D view. `None` when there is no such view.
    fn results(&mut self, view: &View<'_>, editor: &Editor) -> Option<&Culled> {
        if self.is_frozen(editor) {
            return self.frozen.as_ref().map(|frozen| &frozen.culled);
        }
        let slot = match view.kind {
            Kind::Camera(_, CameraStyle::Wireframe) => return None,
            Kind::Camera(..) => view.slot,
            Kind::Flat(_) => camera_slot(editor)?,
        };
        self.refresh(editor, slot);
        self.live[slot].as_ref()
    }

    /// Keeps the results of the first 3D view on show, or lets them go.
    fn freeze(&mut self, on: bool, editor: &Editor) -> Result<String, String> {
        if !on {
            self.frozen = None;
            return Ok("Culling results follow the camera again".to_owned());
        }
        let slot = camera_slot(editor).ok_or("No 3D view that draws faces is on show")?;
        let culled = cull(editor, slot).ok_or("There is no 3D renderer")?;
        let drawn = culled.chunks.iter().filter(|chunk| chunk.fate == Fate::Drawn).count();
        let props = culled.props.iter().filter(|prop| prop.fate == Fate::Drawn).count();
        self.frozen = Some(Frozen {
            culled,
            pose: pose_of(editor, slot),
            tab: editor.active_tab_id(),
        });
        Ok(format!(
            "Kept what the camera sees now: {} chunks and {} props drawn. freeze off lets it go",
            grouped(drawn),
            grouped(props)
        ))
    }

    fn draw_chunks(&mut self, view: &View<'_>, editor: &Editor) {
        let frozen = self.is_frozen(editor);
        let Some(culled) = self.results(view, editor) else {
            return;
        };
        let mut sheet = Sheet::new(view);
        let everything = sheet.flat() || frozen;
        let shown = culled.chunks.iter().filter(|chunk| everything || chunk.fate != Fate::OutOfView);
        let eye = sheet.eye();
        let boxes = if let Some(eye) = eye {
            nearest(shown, MOST_BOXES, |chunk| distance_to(&chunk.bounds, eye)).0
        } else {
            let mut boxes: Vec<&ChunkInfo> = shown.collect();
            boxes.sort_by_key(|chunk| fate_order(chunk.fate));
            boxes
        };
        for chunk in &boxes {
            let color = fate_color(chunk.fate);
            if sheet.flat() && chunk.fate != Fate::OutOfView {
                sheet.fill(&chunk.bounds, color.gamma_multiply(0.08));
            }
            sheet.outline(&chunk.bounds, Stroke::new(1.0_f32, color));
        }
        sheet.finish();
        if let Some(eye) = eye {
            let near = boxes.iter().rev().filter(|chunk| distance_to(&chunk.bounds, eye) <= CHUNK_LABELS);
            let mut labels = Labels::default();
            for chunk in near.take(MOST_LABELS) {
                let text = format!("{} tris, {} calls", grouped(chunk.triangles), chunk.batches);
                labels.write(view, label_place(view, &chunk.bounds), &text, fate_color(chunk.fate));
            }
        }
        let kinds = [
            (Fate::Drawn, "Drawn"),
            (Fate::Occluded, "Hidden behind something"),
            (Fate::OutOfView, "Out of view"),
        ];
        let title = if frozen { "Chunks (frozen)" } else { "Chunks" };
        legend(view, title, None, &fate_lines(culled.chunks.iter().map(|chunk| chunk.fate), &kinds));
    }

    fn draw_props(&mut self, view: &View<'_>, editor: &Editor) {
        let frozen = self.is_frozen(editor);
        let Some(culled) = self.results(view, editor) else {
            return;
        };
        let mut sheet = Sheet::new(view);
        let everything = sheet.flat() || frozen;
        let shown = culled.props.iter().filter(|prop| everything || prop.fate != Fate::OutOfView);
        let eye = sheet.eye();
        let (boxes, total) = if let Some(eye) = eye {
            nearest(shown, MOST_BOXES, |prop| distance_to(&prop.bounds, eye))
        } else {
            let on_show = shown.filter(|prop| {
                let ends = view.project(prop.bounds.min).zip(view.project(prop.bounds.max));
                ends.is_some_and(|(a, b)| view.rect.intersects(egui::Rect::from_two_pos(a, b)))
            });
            nearest(on_show, MOST_FLAT_BOXES, |prop| -f64::from(fate_order(prop.fate)))
        };
        let in_order = |flat: bool, boxes: Vec<&PropInfo>| -> Vec<PropInfo> {
            let mut boxes: Vec<PropInfo> = boxes.into_iter().copied().collect();
            if flat {
                boxes.sort_by_key(|prop| fate_order(prop.fate));
            }
            boxes
        };
        let boxes = in_order(sheet.flat(), boxes);
        for prop in &boxes {
            let color = fate_color(prop.fate).gamma_multiply(nearness(eye, &prop.bounds));
            sheet.outline(&prop.bounds, Stroke::new(1.0_f32, color));
        }
        sheet.finish();
        if let Some(eye) = eye {
            let near = boxes.iter().rev().filter(|prop| distance_to(&prop.bounds, eye) <= PROP_LABELS);
            let mut labels = Labels::default();
            for prop in near.take(MOST_LABELS) {
                let mesh = (culled.generation == editor.scene.geometry_generation)
                    .then(|| editor.scene.meshes.get(prop.mesh as usize))
                    .flatten();
                let name = mesh.and_then(|mesh| mesh.model.as_ref()).map_or("", |model| short_name(&model.key));
                let text = format!("{name} LOD {}/{}, {} tris", prop.level, prop.levels, grouped(prop.triangles));
                labels.write(view, label_place(view, &prop.bounds), text.trim_start(), fate_color(prop.fate));
            }
        }
        let kinds = [
            (Fate::Drawn, "Drawn"),
            (Fate::Occluded, "Hidden behind something"),
            (Fate::Faded, "Faded out by distance"),
            (Fate::OutOfView, "Out of view"),
        ];
        let mut lines = fate_lines(culled.props.iter().map(|prop| prop.fate), &kinds);
        if boxes.len() < total {
            lines.push((None, format!("Shows {} of {}", grouped(boxes.len()), grouped(total))));
        }
        let title = if frozen { "Props (frozen)" } else { "Props" };
        legend(view, title, None, &lines);
    }

    fn draw_cost(&mut self, view: &View<'_>, editor: &Editor, cost: Cost) {
        let frozen = self.is_frozen(editor);
        let Some(culled) = self.results(view, editor) else {
            return;
        };
        let chunk_cost = |chunk: &ChunkInfo| match cost {
            Cost::Triangles => chunk.triangles as f64,
            Cost::Calls => chunk.batches as f64,
        };
        let prop_cost = |prop: &PropInfo| match cost {
            Cost::Triangles => prop.triangles as f64,
            Cost::Calls => f64::from(prop.draw_calls),
        };
        let chunks = culled.chunks.iter().filter(|chunk| chunk.fate == Fate::Drawn);
        let props = culled.props.iter().filter(|prop| prop.fate == Fate::Drawn);
        let chunk_total: f64 = chunks.clone().map(chunk_cost).sum();
        let prop_total: f64 = props.clone().map(prop_cost).sum();
        let priced = chunks
            .map(|chunk| (chunk.bounds, chunk_cost(chunk), true))
            .chain(props.map(|prop| (prop.bounds, prop_cost(prop), false)));
        let most = high_end(priced.clone().map(|(_, cost, _)| cost).collect());
        let mut sheet = Sheet::new(view);
        let eye = sheet.eye();
        let (boxes, total) = match eye {
            Some(eye) => nearest(priced, MOST_BOXES, |(bounds, ..)| distance_to(bounds, eye)),
            None => nearest(priced, MOST_FLAT_BOXES, |(_, cost, _)| -cost),
        };
        for (bounds, cost, chunk) in &boxes {
            let share = cost_share(*cost, most);
            let color = ramp(share).gamma_multiply(nearness(eye, bounds));
            sheet.fill(bounds, color.gamma_multiply(share * share * if *chunk { 0.10 } else { 0.30 }));
            sheet.outline(bounds, Stroke::new(1.0_f32, color.gamma_multiply(0.25 + 0.75 * share)));
        }
        sheet.finish();
        let amount = |price: f64| match cost {
            Cost::Calls if price < 9.95 => format!("{price:.1}"),
            _ => grouped(price.round() as usize),
        };
        let unit = match cost {
            Cost::Triangles => "triangles",
            Cost::Calls => "draw calls",
        };
        if let Some(eye) = eye {
            let near = boxes.iter().rev().filter(|(bounds, _, chunk)| {
                distance_to(bounds, eye) <= if *chunk { CHUNK_LABELS } else { PROP_LABELS }
            });
            let mut labels = Labels::default();
            for (bounds, price, _) in near.take(MOST_LABELS) {
                let color = ramp(cost_share(*price, most));
                labels.write(view, label_place(view, bounds), &amount(*price), color);
            }
        }
        let sum = |name: &str, amount: f64| (None, format!("{name}: {} {unit}", grouped(amount.round() as usize)));
        let mut lines = vec![sum("Chunks", chunk_total), sum("Props", prop_total)];
        if cost == Cost::Calls {
            lines.push((None, "Copies of a model share its calls".to_owned()));
        }
        if boxes.len() < total {
            lines.push((None, format!("Shows {} of {}", grouped(boxes.len()), grouped(total))));
        }
        let [start, middle, end] = [0.0, 0.5, 1.0].map(|share| amount(cost_at(share, most)));
        let scale = [start, middle, format!("{end}+")];
        let title = format!("Cost in {unit}{}", if frozen { " (frozen)" } else { "" });
        legend(view, &title, Some(scale), &lines);
    }

    fn draw_frustum(&mut self, view: &View<'_>, editor: &Editor) {
        let mut sheet = Sheet::new(view);
        let kept = self.frozen.as_ref().filter(|frozen| frozen.tab == editor.active_tab_id());
        let mut poses: Vec<(Pose, Color32)> = kept.map(|frozen| (frozen.pose, FROZEN)).into_iter().collect();
        let mut lines = Vec::new();
        if kept.is_some() {
            lines.push((Some(FROZEN), "Frozen camera".to_owned()));
        }
        if sheet.flat() {
            let on_show = (0..SLOTS).find(|slot| {
                editor.slot_rect(*slot).is_some() && editor.layout.mode(*slot).camera_style().is_some()
            });
            if let Some(slot) = on_show {
                poses.push((pose_of(editor, slot), FRUSTUM));
                let reach = grouped(editor.camera.far.round().max(0.0) as usize);
                lines.push((Some(FRUSTUM), format!("3D camera, draws up to {reach} units away")));
            }
        }
        for (pose, color) in poses {
            let far = pose.far_corners();
            if sheet.flat() {
                let [a, b, c, d] = far;
                sheet.fill_outline(&[pose.position, a, b, c, d], color.gamma_multiply(0.06));
            }
            let stroke = Stroke::new(1.5_f32, color);
            for corner in far {
                sheet.line(pose.position, corner, stroke);
            }
            sheet.ring(&far, stroke);
        }
        sheet.finish();
        if !lines.is_empty() {
            legend(view, "Camera frustum", None, &lines);
        }
    }

    /// The lights as the lighting preview shows them for the camera of `view`, or of the
    /// first 3D view on show for a 2D view.
    fn lights(view: &View<'_>, editor: &Editor) -> Vec<LightInfo> {
        let slot = match view.kind {
            Kind::Camera(..) => Some(view.slot),
            Kind::Flat(_) => camera_slot(editor),
        };
        let aspect = slot.map_or(1.0, |slot| {
            let [width, height] = editor.slot_pixels(slot);
            width as f32 / height.max(1) as f32
        });
        editor.gpu.as_ref().map_or_else(Vec::new, |gpu| {
            gpu.light_info(&editor.scene, &editor.config.lighting, &editor.camera, aspect)
        })
    }

    fn draw_lights(&mut self, view: &View<'_>, editor: &Editor) {
        let lights = Self::lights(view, editor);
        let mut sheet = Sheet::new(view);
        let color = |light: &LightInfo| match light.shadow {
            ShadowMap::Own => OWN_SHADOW,
            ShadowMap::Small => SMALL_SHADOW,
            ShadowMap::None => NO_SHADOW,
        };
        let local = lights.iter().filter(|light| !light.everywhere);
        let eye = sheet.eye();
        let (near, total) = match (eye, view.kind) {
            (None, Kind::Flat(flat)) => {
                let middle = flat.center;
                let from = |light: &&LightInfo| flat.axis.project(light.origin).distance(middle);
                nearest(local, MOST_LIGHTS, from)
            }
            _ => nearest(local, MOST_LIGHTS, |light| light.origin.distance(eye.unwrap_or_default())),
        };
        let dots = if sheet.flat() { 0 } else { near.len().saturating_sub(MOST_REACHES) };
        for (index, light) in near.iter().enumerate() {
            let heart = DVec3::splat(4.0);
            let bulb = Bounds {
                min: light.origin - heart,
                max: light.origin + heart,
            };
            sheet.fill(&bulb, color(light));
            if index < dots {
                continue;
            }
            let Some(source) = editor.scene.lighting.lights.get(light.index) else {
                continue;
            };
            let stroke = Stroke::new(1.0_f32, color(light));
            let across = source.direction.any_orthonormal_vector();
            let upward = source.direction.cross(across);
            let half = match (source.kind, source.cone, &source.projection) {
                (LightKind::Spot, Some(cone), _) => Some(cone.outer_degrees()),
                (LightKind::Projected, _, Some(projection)) => Some(projection.fov * 0.5),
                _ => None,
            };
            if let Some(half) = half.filter(|half| *half < 89.0) {
                let (sin, cos) = half.to_radians().sin_cos();
                let end = light.origin + source.direction * (light.reach * cos);
                let rim = circle(end, across * (light.reach * sin), upward * (light.reach * sin));
                for corner in rim.iter().step_by(CIRCLE / 4) {
                    sheet.line(light.origin, *corner, stroke);
                }
                sheet.ring(&rim, stroke);
            } else {
                let [x, y, z] = [DVec3::X, DVec3::Y, DVec3::Z].map(|axis| axis * light.reach);
                let planes = match view.kind {
                    Kind::Flat(flat) => {
                        let [across, down, _] = flat.axis.axes();
                        let sides = [x, y, z];
                        vec![(sides[across], sides[down])]
                    }
                    Kind::Camera(..) => vec![(x, y), (y, z), (x, z)],
                };
                for (across, upward) in planes {
                    sheet.ring(&circle(light.origin, across, upward), stroke);
                }
            }
        }
        sheet.finish();
        let mut labels = Labels::default();
        for light in near.iter().rev().take(MOST_LABELS) {
            let source = editor.scene.lighting.lights.get(light.index);
            let name = source.map_or("", |source| source.classname.as_str());
            let text = format!("{name}, reaches {}", grouped(light.reach.round() as usize));
            labels.write(view, light.origin, &text, color(light));
        }
        let count = |shadow: ShadowMap| lights.iter().filter(|light| light.shadow == shadow).count();
        let mut lines = vec![
            (Some(OWN_SHADOW), format!("Own shadow maps: {}", grouped(count(ShadowMap::Own)))),
            (Some(SMALL_SHADOW), format!("Small shadow map: {}", grouped(count(ShadowMap::Small)))),
            (Some(NO_SHADOW), format!("No shadow map: {}", grouped(count(ShadowMap::None)))),
        ];
        let suns = lights.iter().filter(|light| light.everywhere).count();
        if suns > 0 {
            lines.push((None, format!("Suns, not drawn here: {}", grouped(suns))));
        }
        if near.len() < total {
            lines.push((None, format!("Shows {} of {}", grouped(near.len()), grouped(total))));
        }
        if dots > 0 {
            lines.push((None, format!("Reach shown for the nearest {MOST_REACHES}")));
        }
        match editor.gpu.as_ref().and_then(|gpu| gpu.lighting_stats()) {
            Some(stats) => {
                let (own, small) = (grouped(stats.shadowed), grouped(stats.small_shadowed));
                lines.push((None, format!("Latest lit frame: {own} own, {small} small")));
                if stats.texture_lights > 0 {
                    let patches = grouped(stats.texture_lights);
                    lines.push((None, format!("Texture light patches, not drawn here: {patches}")));
                }
            }
            None => lines.push((None, "The lighting preview has not been shown yet".to_owned())),
        }
        legend(view, "Lights", None, &lines);
    }

    /// Sorts the lights by place again, when the map or the settings changed.
    fn sort_lights(&mut self, view: &View<'_>, editor: &Editor) -> &SortedLights {
        let generation = editor.scene.geometry_generation;
        let options = &editor.config.lighting;
        let kept = self
            .lights
            .take()
            .filter(|sorted| sorted.generation == generation && sorted.options == *options);
        self.lights.insert(kept.unwrap_or_else(|| {
            let _time = timing::scope("count lights per place");
            let lamps: Vec<Lamp> = Self::lights(view, editor)
                .iter()
                .filter(|light| !light.everywhere)
                .filter_map(|light| {
                    Some(Lamp {
                        origin: light.origin,
                        reach: light.reach,
                        brightness: light.brightness,
                        falloff: editor.scene.lighting.lights.get(light.index)?.falloff,
                    })
                })
                .collect();
            let grid = LightGrid::new(&editor.scene.bounds, &lamps, options.light_cutoff(), options.lights_per_spot());
            SortedLights {
                generation,
                options: options.clone(),
                columns: [0, 1, 2].map(|axis| grid.columns(axis)),
                grid,
            }
        }))
    }

    fn draw_shared_lights(&mut self, view: &View<'_>, editor: &Editor) {
        let sorted = self.sort_lights(view, editor);
        let grid = &sorted.grid;
        let most = f64::from(grid.busiest);
        let share = |count: u16| (f64::from(count) / most.max(1.0)) as f32;
        let mut sheet = Sheet::new(view);
        let mut counts = Vec::new();
        let mut lines = Vec::new();
        match view.kind {
            Kind::Flat(flat) => {
                let [_, _, depth] = flat.axis.axes();
                let readable = grid.cell * flat.scale >= CELL_TEXT;
                for (index, count) in sorted.columns[depth].iter().filter(|(_, count)| *count > 0) {
                    let bounds = grid.cell_bounds(*index);
                    sheet.fill(&bounds, ramp(share(*count)).gamma_multiply(0.30));
                    if readable {
                        counts.push((bounds.center(), *count));
                    }
                }
                lines.push((None, "The busiest cell along the view".to_owned()));
            }
            Kind::Camera(camera, _) => {
                if let Some(here) = grid.cell_of(camera.position) {
                    let around = |axis: usize| {
                        here[axis].saturating_sub(CELLS_AROUND)..(here[axis] + CELLS_AROUND + 1).min(grid.size[axis])
                    };
                    for x in around(0) {
                        for y in around(1) {
                            for z in around(2) {
                                let count = grid.count([x, y, z]);
                                if count > 0 {
                                    let bounds = grid.cell_bounds([x, y, z]);
                                    let color = ramp(share(count)).gamma_multiply(0.5);
                                    sheet.outline(&bounds, Stroke::new(1.0_f32, color));
                                    counts.push((bounds.center(), count));
                                }
                            }
                        }
                    }
                    lines.push((None, format!("Where the camera is: {}", grid.count(here))));
                }
            }
        }
        sheet.finish();
        let mut labels = Labels::default();
        for (center, count) in counts {
            labels.write(view, center, &count.to_string(), ramp(share(count)));
        }
        lines.push((None, format!("The most anywhere: {}", grid.busiest)));
        if usize::from(grid.busiest) >= editor.config.lighting.lights_per_spot() {
            lines.push((None, "Which is all the preview adds up in one place".to_owned()));
        }
        lines.push((None, format!("Cells are {:.0} units wide", grid.cell)));
        legend(view, "Lights sharing a place", None, &lines);
    }
}

impl Area for Rendering {
    fn overlays(&self) -> &'static [Item] {
        &[
            Item {
                name: "chunks",
                label: "Render Chunks",
                about: "The boxes brush faces are drawn in: drawn, hidden behind something or out of view",
            },
            Item {
                name: "props",
                label: "Prop Culling",
                about: "Boxes around props by what became of them, with the level of detail shown",
            },
            Item {
                name: "cost-triangles",
                label: "Draw Cost: Triangles",
                about: "Chunks and props tinted from cheap to expensive by their triangles",
            },
            Item {
                name: "cost-calls",
                label: "Draw Cost: Draw Calls",
                about: "Chunks and props tinted from cheap to expensive by the draw calls they take",
            },
            Item {
                name: "frustum",
                label: "Camera Frustum",
                about: "What the 3D camera takes in, in the 2D views, and the frozen camera in every view",
            },
            Item {
                name: "light-count",
                label: "Lights per Place",
                about: "How many lights share a place, which the lighting preview adds up for each pixel there",
            },
            Item {
                name: "lights",
                label: "Light Reach",
                about: "How far each light of the lighting preview reaches, and which get shadow maps",
            },
        ]
    }

    fn draw(&mut self, overlay: &'static str, view: &View<'_>, editor: &Editor) {
        match overlay {
            "chunks" => self.draw_chunks(view, editor),
            "props" => self.draw_props(view, editor),
            "cost-triangles" => self.draw_cost(view, editor, Cost::Triangles),
            "cost-calls" => self.draw_cost(view, editor, Cost::Calls),
            "frustum" => self.draw_frustum(view, editor),
            "lights" => self.draw_lights(view, editor),
            "light-count" => self.draw_shared_lights(view, editor),
            _ => {}
        }
    }

    fn windows(&self) -> &'static [Item] {
        &[Item {
            name: "renderer",
            label: "Renderer",
            about: "What the latest frame drew, and the textures and models on the graphics card",
        }]
    }

    fn window(&mut self, _window: &'static str, ui: &mut egui::Ui, editor: &mut Editor) {
        egui::ScrollArea::vertical().max_height(620.0).show(ui, |ui| {
            let mut frozen = self.is_frozen(editor);
            let about = "Keep what the camera draws and leaves out now, for the overlays to show as you fly around";
            if ui.checkbox(&mut frozen, "Freeze culling results").on_hover_text(about).changed() {
                if let Err(error) = self.freeze(frozen, editor) {
                    super::log::error("rendering", error);
                }
            }
            self.window.show(ui, editor);
        });
    }

    fn commands(&self) -> &'static [Command] {
        &[Command {
            name: "freeze",
            arguments: "[on|off]",
            about: "Keep what the camera draws and leaves out now, for the overlays to show",
        }]
    }

    fn run(&mut self, _command: &'static str, arguments: &[&str], editor: &mut Editor) -> Result<String, String> {
        match arguments {
            [] => self.freeze(!self.is_frozen(editor), editor),
            ["on"] => self.freeze(true, editor),
            ["off"] => self.freeze(false, editor),
            _ => Err("Use: freeze [on|off]".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_the_frustum_opens_as_wide_as_the_camera_sees() {
        let mut camera = Camera3D::new();
        camera.position = DVec3::new(10.0, 0.0, 0.0);
        (camera.yaw, camera.pitch, camera.fov, camera.far) = (0.0, 0.0, 90.0, 100.0);
        let corners = Pose::new(&camera, 2.0).far_corners();
        for corner in corners {
            assert!((corner.x - 110.0).abs() < 1e-6);
            assert!((corner.y.abs() - 100.0).abs() < 1e-6);
            assert!((corner.z.abs() - 50.0).abs() < 1e-6);
        }
        assert!((corners[0].distance(corners[1]) - 200.0).abs() < 1e-6, "the corners go around the view");
    }

    #[test]
    fn debug_fates_are_counted_by_kind() {
        let fates = [Fate::Drawn, Fate::Faded, Fate::Drawn, Fate::OutOfView];
        let lines = fate_lines(fates.into_iter(), &[(Fate::Drawn, "Drawn"), (Fate::Occluded, "Hidden")]);
        assert_eq!(lines, [(Some(DRAWN), "Drawn: 2".to_owned()), (Some(HIDDEN), "Hidden: 0".to_owned())]);
    }

    #[test]
    fn debug_one_huge_cost_does_not_set_the_scale() {
        let mut costs = vec![10.0; 99];
        costs.push(100_000.0);
        assert_eq!(high_end(costs), 10.0);
        assert_eq!(high_end(vec![3.0, 7.0]), 7.0);
        assert_eq!(high_end(Vec::new()), 1.0);
    }

    #[test]
    fn debug_boxes_far_away_are_fainter() {
        let bounds = Bounds {
            min: DVec3::ZERO,
            max: DVec3::splat(10.0),
        };
        assert_eq!(nearness(None, &bounds), 1.0);
        assert_eq!(nearness(Some(DVec3::splat(5.0)), &bounds), 1.0);
        assert_eq!(nearness(Some(DVec3::new(1034.0, 0.0, 0.0)), &bounds), 0.5);
        assert_eq!(nearness(Some(DVec3::new(9e4, 0.0, 0.0)), &bounds), 0.15);
    }

    #[test]
    fn debug_circles_keep_their_distance() {
        let center = DVec3::new(1.0, 2.0, 3.0);
        let points = circle(center, DVec3::X * 50.0, DVec3::Z * 50.0);
        assert_eq!(points.len(), CIRCLE);
        assert!(points.iter().all(|point| (point.distance(center) - 50.0).abs() < 1e-9));
    }

    #[test]
    fn debug_model_names_are_shortened() {
        assert_eq!(short_name("models/props_c17/bench01a.mdl"), "bench01a");
        assert_eq!(short_name("models/props/crate.mdl#2"), "crate");
    }

    #[test]
    fn debug_freezing_needs_a_3d_view() {
        let mut rendering = Rendering::default();
        let mut editor = Editor::default();
        assert!(rendering.run("freeze", &["on"], &mut editor).is_err());
        assert!(rendering.run("freeze", &["off"], &mut editor).is_ok());
        assert!(rendering.run("freeze", &["maybe"], &mut editor).is_err());
    }
}
