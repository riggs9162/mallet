//! Ropes and cables: what a `move_rope` or `keyframe_rope` hangs towards the entity its
//! `NextKey` names, drawn the way the game hangs it.
//!
//! The shape follows the game's own code. `CRopeKeyframe` on the server gives a rope as
//! many nodes as its `Type` says, a length equal to the distance between its two ends,
//! and its `Slack`. `C_RopeKeyframe` on the client then joins the nodes with springs of
//! `(length + slack - 100) / (nodes - 1)` units that only ever pull, drops them under a
//! gravity of 1500 units a second squared with [`CSimplePhysics`'s][simulate] integrator,
//! and draws a Catmull-Rom curve through them, cut into `Subdiv` more points between
//! each pair of nodes. The springs are solved loosely, so a rope sags under gravity even
//! when its slack says it is shorter than the gap it spans; the same loose solve is run
//! here until the rope has come to rest, which is the shape the game settles into.
//!
//! What is left out: wind, the shaking of ropes that are shot or hit, collisions with
//! the world (`Collide`), and breaking (`Breakable`). The game draws a rope as a flat
//! strip that always faces the camera and shades it round with a bump map; here it is a
//! six-sided tube, so it holds still as the camera moves and takes light like any other
//! surface, or two crossed strips for a chain, whose links are cut out of the texture.
//!
//! [simulate]: Rope::nodes

use std::collections::HashMap;

use eframe::egui::Color32;
use glam::DVec3;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::{Entity, TexAxis, Vmf};

use crate::scene::{decal_key, DecalSizes, Owner, SceneFace, WireMesh};

/// The entity classes that hang a rope; both are the game's `CRopeKeyframe`.
const CLASSES: [&str; 2] = ["move_rope", "keyframe_rope"];

/// The material of a rope that names none, as `CRopeKeyframe::Activate` falls back to.
const DEFAULT_MATERIAL: &str = "cable/cable";

/// The materials the legacy `RopeShader` key picks, by its value.
const SHADER_MATERIALS: [&str; 3] = [DEFAULT_MATERIAL, "cable/rope", "cable/chain"];

/// What comes before a rope material's [`decal_key`] in [`DecalSizes`], which holds the
/// texture's size in texels there.
pub const SIZE_PREFIX: &str = "rope:";

/// The game's `ROPESLACK_FUDGEFACTOR`, added to every rope's slack so that a slack of
/// zero does not dangle low.
const SLACK_FUDGE: f64 = -100.0;

/// The game's `ROPE_GRAVITY`, in units a second squared.
const GRAVITY: DVec3 = DVec3::new(0.0, 0.0, -1500.0);

/// The time step of the game's rope simulation, in seconds.
const TIME_STEP: f64 = 1.0 / 50.0;

/// How much of its speed a node keeps from one step to the next.
const DAMPING: f64 = 0.98;

/// How often each step pulls the springs tight and puts the ends back.
const SPRING_PASSES: usize = 3;

/// The steps the game simulates before it first shows a rope: five seconds.
const FIRST_HANG_STEPS: usize = 250;

/// The most steps a rope is given to come to rest.
const MOST_STEPS: usize = 3000;

/// A rope whose nodes all move less than this in a step, in units, has come to rest.
const AT_REST: f64 = 1e-4;

/// The most points the game puts between two nodes, one less than `MAX_ROPE_SUBDIVS`.
const MOST_SUBDIVISIONS: usize = 7;

/// Where along a segment a barbed rope's three extra points lie. Two of them lie
/// outside the segment, which is what makes the wire zigzag.
const BARBS: [f64; 3] = [1.5, -0.5, 0.5];

/// The sides of the tube a rope is drawn as.
const TUBE_SIDES: usize = 6;

/// The height in texels assumed for a rope texture that cannot be found.
const UNKNOWN_HEIGHT: f64 = 64.0;

/// Whether an entity is of a class that hangs a rope.
pub fn is_rope(entity: &Entity) -> bool {
    CLASSES
        .iter()
        .any(|class| entity.classname().eq_ignore_ascii_case(class))
}

/// The material an entity's rope is drawn with: its `RopeMaterial` without the `.vmt`
/// the game adds, or what the legacy `RopeShader` key picks, or the plain black cable.
pub fn material(entity: &Entity) -> String {
    let named = entity
        .get("RopeMaterial")
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if let Some(name) = named {
        let cut = name.len().saturating_sub(4);
        let name = match name.get(cut..) {
            Some(end) if end.eq_ignore_ascii_case(".vmt") => &name[..cut],
            _ => name,
        };
        return name.replace('\\', "/");
    }
    let shader = entity.get("RopeShader").and_then(|value| value.trim().parse::<i64>().ok());
    match shader {
        Some(1) => SHADER_MATERIALS[1].to_owned(),
        Some(shader) if shader != 0 => SHADER_MATERIALS[2].to_owned(),
        _ => DEFAULT_MATERIAL.to_owned(),
    }
}

/// The key of a rope material's texture size in [`DecalSizes`].
pub fn size_key(material: &str) -> String {
    format!("{SIZE_PREFIX}{}", decal_key(material))
}

/// Where every named entity of a map is, by its name in lower case. The game ends a rope
/// at the first entity that has the name, whatever its class.
pub struct Ends(HashMap<String, DVec3>);

impl Ends {
    /// Reads the named entities of `vmf` that have an origin.
    pub fn of(vmf: &Vmf) -> Self {
        let mut ends = HashMap::new();
        for entity in vmf.entities() {
            let name = entity.get("targetname").map(str::trim).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            if let Some(origin) = entity.origin() {
                ends.entry(name.to_ascii_lowercase()).or_insert(origin);
            }
        }
        Self(ends)
    }

    fn named(&self, name: &str) -> Option<DVec3> {
        self.0.get(&name.trim().to_ascii_lowercase()).copied()
    }
}

/// One rope as the game sets it up from its entity's keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Rope {
    /// Where the rope starts: its entity's origin.
    pub start: DVec3,
    /// Where the entity `NextKey` names is, if there is one.
    pub end: Option<DVec3>,
    /// Whether the far end hangs free (`Dangling`) instead of staying at `end`.
    pub dangling: bool,
    /// `Slack`: how much longer than the gap between its ends the rope is, less 100.
    pub slack: f64,
    /// `Width`: how thick the rope is drawn, in units.
    pub width: f64,
    /// `TextureScale`: how often the texture repeats along the rope.
    pub texture_scale: f64,
    /// `Subdiv`: the points drawn between each pair of nodes.
    pub subdivisions: usize,
    /// The nodes the game simulates, which `Type` sets: 10 for a rope, 4 for a
    /// semi-rigid one and 2 for a rigid one.
    pub nodes: usize,
    /// `Barbed`: drawn zigzag, like barbed wire.
    pub barbed: bool,
    /// The rope's material.
    pub material: String,
}

impl Rope {
    /// The rope `entity` hangs, with `ends` to find the entity its `NextKey` names.
    /// `None` for an entity that is no rope or hangs none: as in the game, a rope
    /// without a far end is only there when it is `Dangling`.
    pub fn read(entity: &Entity, ends: &Ends) -> Option<Self> {
        if !is_rope(entity) {
            return None;
        }
        let start = entity.origin()?;
        let number = |key: &str| entity.get(key).and_then(|value| value.trim().parse::<f64>().ok());
        let flag = |key: &str| number(key).is_some_and(|value| value.trunc() == 1.0);
        let end = entity.get("NextKey").and_then(|name| ends.named(name));
        let dangling = flag("Dangling");
        if end.is_none() && !dangling {
            return None;
        }
        let nodes = match number("Type").map(f64::trunc) {
            None => 5,
            Some(kind) if kind == 0.0 => 10,
            Some(kind) if kind == 1.0 => 4,
            Some(_) => 2,
        };
        let subdivisions = number("Subdiv").map_or(2.0, f64::trunc).clamp(0.0, MOST_SUBDIVISIONS as f64);
        Some(Self {
            start,
            end,
            dangling,
            slack: number("Slack").map_or(0.0, f64::trunc),
            width: number("Width").unwrap_or(2.0).max(0.0),
            texture_scale: number("TextureScale").unwrap_or(4.0),
            subdivisions: subdivisions as usize,
            nodes,
            barbed: flag("Barbed"),
            material: material(entity),
        })
    }

    /// The length the game works with: the gap between the ends, cut to a whole number
    /// as it is sent to the client, with the slack and the game's fudge added.
    fn length(&self) -> f64 {
        let gap = self.end.map_or(0.0, |end| self.start.distance(end)).trunc();
        gap + self.slack + SLACK_FUDGE
    }

    /// The rope's nodes at rest, simulated as the game simulates them: each step moves
    /// every node on by its damped speed and by gravity, then three times over pulls
    /// together every pair of neighbours that is further apart than a spring's length
    /// and puts the ends back where they are held. The game shows a rope after 250
    /// steps and keeps simulating; here it is simulated until it stops moving.
    pub fn nodes(&self) -> Vec<DVec3> {
        let count = self.nodes.max(2);
        let end = self.end.unwrap_or(self.start);
        let spring = (self.length() / (count - 1) as f64).max(0.0);
        let mut nodes: Vec<DVec3> = (0..count)
            .map(|index| self.start.lerp(end, index as f64 / (count - 1) as f64))
            .collect();
        let mut before = nodes.clone();
        let fall = GRAVITY * (TIME_STEP * TIME_STEP * 0.5);
        for step in 0..MOST_STEPS {
            let mut moved: f64 = 0.0;
            for (node, before) in nodes.iter_mut().zip(&mut before) {
                let now = *node;
                *node = now + (now - *before) * DAMPING + fall;
                *before = now;
            }
            for _ in 0..SPRING_PASSES {
                for index in 0..count - 1 {
                    let apart = nodes[index] - nodes[index + 1];
                    let distance = apart.length();
                    if distance * distance > spring * spring {
                        let pull = apart * (1.0 - spring / distance) * 0.5;
                        nodes[index] -= pull;
                        nodes[index + 1] += pull;
                    }
                }
                nodes[0] = self.start;
                if !self.dangling {
                    nodes[count - 1] = end;
                }
            }
            for (node, before) in nodes.iter().zip(&before) {
                moved = moved.max(node.distance(*before));
            }
            if step >= FIRST_HANG_STEPS && moved < AT_REST {
                break;
            }
        }
        nodes
    }

    /// The points the rope is drawn through, as `C_RopeKeyframe::BuildRope` works them
    /// out: every node, and between each pair of nodes the points of the Catmull-Rom
    /// curve through them and their neighbours. A barbed rope takes three points per
    /// pair, two of them beyond the pair's ends.
    pub fn points(&self) -> Vec<DVec3> {
        let nodes = self.nodes();
        let last = nodes.len() - 1;
        let steps: Vec<f64> = if self.barbed {
            BARBS.to_vec()
        } else {
            (1..=self.subdivisions)
                .map(|index| index as f64 / (self.subdivisions + 1) as f64)
                .collect()
        };
        let mut points = Vec::with_capacity(nodes.len() + last * steps.len());
        let mut previous = 0;
        for (index, node) in nodes.iter().enumerate() {
            points.push(*node);
            if index == last {
                break;
            }
            let (p1, p2) = (nodes[previous], *node);
            let (p3, p4) = (nodes[index + 1], nodes[(index + 2).min(last)]);
            let cubic = 0.5 * (-p1 + 3.0 * p2 - 3.0 * p3 + p4);
            let square = 0.5 * (2.0 * p1 - 5.0 * p2 + 4.0 * p3 - p4);
            let linear = 0.5 * (p3 - p1);
            points.extend(
                steps
                    .iter()
                    .map(|t| p2 + linear * *t + square * (t * t) + cubic * (t * t * t)),
            );
            previous = index;
        }
        points
    }

    /// How far the texture moves on from one drawn point to the next, in repeats of a
    /// texture `height` texels high. The game spreads `4 / TextureScale` texels for
    /// every unit of the rope's length over its points, which it counts as one for each
    /// subdivision between two nodes and one more.
    fn texture_step(&self, height: f64) -> f64 {
        let subdivisions = if self.barbed { BARBS.len() } else { self.subdivisions };
        let counted = ((self.nodes.max(2) - 1) * subdivisions + 1) as f64;
        let scale = if self.texture_scale == 0.0 { 1.0 } else { self.texture_scale };
        4.0 / scale * self.length() / counted / height
    }

    /// Whether the rope is drawn as two crossed strips that each show the whole width
    /// of its texture, as suits a chain whose links are cut out of it, and not as a tube.
    fn flat(&self) -> bool {
        self.material.to_ascii_lowercase().contains("chain")
    }

    /// Whether `mesh`, built for this entity's rope before, still starts and ends where
    /// this rope does.
    pub fn spans(&self, mesh: &WireMesh) -> bool {
        let (Some(first), Some(last)) = (mesh.edges.first(), mesh.edges.last()) else {
            return false;
        };
        let held = |point: DVec3, at: DVec3| point.distance_squared(at) < 1e-12;
        held(first[0], self.start) && (self.dangling || self.end.is_some_and(|end| held(last[1], end)))
    }

    /// The rope's mesh for `entity`, which hangs it: its faces in the rope's material,
    /// and the line through its middle as its edges, which the 2D views draw. The mesh
    /// is drawn and outlined with its entity but is not clicked, measured or moved by
    /// handles on its own; the entity's box is. `sizes` gives the texture's height.
    pub fn mesh(&self, entity: &Entity, sizes: &DecalSizes, color: Color32) -> Option<WireMesh> {
        let mut points = self.points();
        points.dedup_by(|a, b| a.distance_squared(*b) < 1e-12);
        if points.len() < 2 || points.iter().any(|point| !point.is_finite()) {
            return None;
        }
        let height = sizes
            .get(&size_key(&self.material))
            .copied()
            .flatten()
            .map_or(UNKNOWN_HEIGHT, |size| size.y.max(1.0));
        let step = self.texture_step(height);
        let radius = self.width * 0.5;
        let frames = frames(&points);
        let mut faces = Vec::new();
        for index in 0..points.len() - 1 {
            let along = [index as f64 * step, (index + 1) as f64 * step];
            let ends = [(points[index], frames[index]), (points[index + 1], frames[index + 1])];
            if self.flat() {
                strips(&self.material, ends, radius, along, &mut faces);
            } else {
                tube(&self.material, ends, radius, along, &mut faces);
            }
        }
        let mut bounds = Bounds::EMPTY;
        for point in &points {
            bounds.add_point(*point - DVec3::splat(radius));
            bounds.add_point(*point + DVec3::splat(radius));
        }
        Some(WireMesh {
            color,
            edges: points.windows(2).map(|pair| [pair[0], pair[1]]).collect(),
            faces,
            bounds,
            geometry_bounds: Bounds::EMPTY,
            planes: Vec::new(),
            owner: entity.id().map(Owner::Entity),
            solid: None,
            selected: false,
            model: None,
            sprite: None,
            text: None,
            origin: entity.origin(),
            first_face: None,
            shadowless: true,
            decal: true,
            instanced: false,
        })
    }
}

/// The two directions across the rope at each of its points, at right angles to the
/// rope and to each other: one level, one as near to straight up as the rope allows. A
/// stretch that runs straight up or down takes its neighbour's, so the rope never twists.
fn frames(points: &[DVec3]) -> Vec<[DVec3; 2]> {
    let last = points.len() - 1;
    let mut level = DVec3::X;
    let mut frames: Vec<Option<[DVec3; 2]>> = (0..points.len())
        .map(|index| {
            let along = (points[(index + 1).min(last)] - points[index.saturating_sub(1)]).try_normalize()?;
            let side = along.cross(DVec3::Z).try_normalize().filter(|_| along.z.abs() < 0.999)?;
            Some([side, side.cross(along)])
        })
        .collect();
    if let Some(Some([side, _])) = frames.iter().find(|frame| frame.is_some()) {
        level = *side;
    }
    for index in 0..frames.len() {
        if let Some([side, _]) = frames[index] {
            level = side;
            continue;
        }
        let along = (points[(index + 1).min(last)] - points[index.saturating_sub(1)])
            .try_normalize()
            .unwrap_or(DVec3::Z);
        let side = (level - along * level.dot(along)).try_normalize().unwrap_or(DVec3::X);
        frames[index] = Some([side, side.cross(along)]);
    }
    frames.into_iter().flatten().collect()
}

/// One stretch of a rope as a tube between two of its points, each given with its
/// [`frames`]. The texture's whole width shows on each half of the tube, so that from
/// any side the rope shows all of it, as the game's camera-facing strip does; `along`
/// is how often the texture has repeated at each end.
fn tube(material: &str, ends: [(DVec3, [DVec3; 2]); 2], radius: f64, along: [f64; 2], faces: &mut Vec<SceneFace>) {
    let half = TUBE_SIDES / 2;
    let corner = |(point, [side, up]): (DVec3, [DVec3; 2]), turn: usize| {
        let angle = std::f64::consts::TAU * turn as f64 / TUBE_SIDES as f64;
        point + (side * angle.cos() + up * angle.sin()) * radius
    };
    for turn in 0..TUBE_SIDES {
        let across = [(turn % half) as f64 / half as f64, (turn % half + 1) as f64 / half as f64];
        let corners = [
            corner(ends[0], turn),
            corner(ends[1], turn),
            corner(ends[1], turn + 1),
            corner(ends[0], turn + 1),
        ];
        let middle = (ends[0].0 + ends[1].0) * 0.5;
        let outward = corners.iter().sum::<DVec3>() * 0.25 - middle;
        faces.extend(face(material, corners, outward, across, along));
    }
}

/// One stretch of a rope as two strips crossing along its middle, each seen from both
/// sides and showing the texture's whole width.
fn strips(material: &str, ends: [(DVec3, [DVec3; 2]); 2], radius: f64, along: [f64; 2], faces: &mut Vec<SceneFace>) {
    for (across, facing) in [(0, 1), (1, 0)] {
        let corners = [
            ends[0].0 - ends[0].1[across] * radius,
            ends[1].0 - ends[1].1[across] * radius,
            ends[1].0 + ends[1].1[across] * radius,
            ends[0].0 + ends[0].1[across] * radius,
        ];
        let outward = ends[0].1[facing] + ends[1].1[facing];
        faces.extend(face(material, corners, outward, [0.0, 1.0], along));
        faces.extend(face(material, corners, -outward, [0.0, 1.0], along));
    }
}

/// A four-cornered face of a rope that faces `outward`. Its corners run along the rope
/// from the first to the second and across it from the first to the fourth; the texture
/// runs from `across[0]` to `across[1]` of its width over the face and from `along[0]`
/// to `along[1]` repeats along it. `None` for a face with no area.
///
/// The face is marked as a decal's: its texture axes give coordinates in repeats of the
/// texture and not in texels, and it takes its light where it is and not from a lightmap.
fn face(material: &str, corners: [DVec3; 4], outward: DVec3, across: [f64; 2], along: [f64; 2]) -> Option<SceneFace> {
    let flat = (corners[2] - corners[0]).cross(corners[3] - corners[1]).try_normalize()?;
    let normal = if flat.dot(outward) < 0.0 { -flat } else { flat };
    let axis = |to: DVec3, [from_value, to_value]: [f64; 2]| {
        let run = to - corners[0];
        let length = run.length();
        let direction = run.try_normalize()?;
        let change = to_value - from_value;
        let scale = if change.abs() < 1e-12 { 1e12 } else { length / change };
        Some(TexAxis {
            axis: direction,
            offset: from_value - corners[0].dot(direction) / scale,
            scale,
        })
    };
    Some(SceneFace {
        material: Some(material.to_owned()),
        vertices: corners.to_vec(),
        normal,
        uaxis: axis(corners[3], across)?,
        vaxis: axis(corners[1], along)?,
        side: None,
        solid: None,
        selected: false,
        lightmap_scale: 16.0,
        decal: true,
        displacement: None,
    })
}
