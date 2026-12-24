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
//! The keys reach the client as the game sends them: whole numbers where the game keeps
//! them whole, `Slack` in 12 bits and the length in 15, `Subdiv` in 4 and `TextureScale`
//! held between 0.1 and 10, and the springs' length divided out in whole units. A rope
//! with `Collide` set falls against the world's brushes as `CPhysicsDelegate` makes it:
//! each node is swept as a box 4 units across from where it was to where it is, and one
//! that hits a brush is slowed and pushed out of it.
//!
//! What is left out: wind, the shaking of ropes that are shot or hit, collisions with
//! displacements, and breaking (`Breakable`). The game draws a rope as a flat
//! strip that always faces the camera and shades it round with a bump map; here it is a
//! six-sided tube, so it holds still as the camera moves and takes light like any other
//! surface, or two crossed strips for a chain, whose links are cut out of the texture.
//!
//! [simulate]: Rope::nodes

use std::collections::HashMap;

use eframe::egui::Color32;
use glam::DVec3;
use mallet_vmf::geometry::{faces_bounds, solid_faces, Bounds, Plane};
use mallet_vmf::{Entity, Solid, TexAxis, Vmf};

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

/// The bits the game sends `Slack` in, as a signed number.
const SLACK_BITS: u32 = 12;

/// The bits the game sends a rope's length in, as a signed number.
const LENGTH_BITS: u32 = 15;

/// The bits the game sends `Subdiv` in, as a number without a sign.
const SUBDIV_BITS: u32 = 4;

/// The range the game sends `TextureScale` in.
const TEXTURE_SCALES: (f64, f64) = (0.1, 10.0);

/// Half the size of the box each node of a colliding rope is swept as.
const NODE_HALF_SIZE: f64 = 2.0;

/// How far out of a brush a colliding node is put, past the plane it hit.
const PUSH_OUT: f64 = 2.2;

/// How much of its last move a colliding node loses when it hits a brush.
const FRICTION: f64 = 0.3;

/// How often a colliding node is swept again after it is pushed out of a brush.
const SWEEPS: usize = 10;

/// How far a sweep stops short of the brush it hits, as the engine's `DIST_EPSILON`.
const SWEEP_EPSILON: f64 = 0.03125;

/// Tool materials that the game's ropes pass through: those of brushes that are not
/// solid, and clips, which stop only players and NPCs.
const PASSABLE_TOOLS: [&str; 15] = [
    "toolstrigger",
    "toolsplayerclip",
    "toolsnpcclip",
    "toolsclip",
    "toolshint",
    "toolsskip",
    "toolsareaportal",
    "toolsoccluder",
    "toolsorigin",
    "toolsfog",
    "toolsblock_los",
    "toolsblocklight",
    "toolsskyfog",
    "toolsinvisibleladder",
    "toolsdotted",
];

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

/// What a map's ropes hang between and fall against: where every named entity is, and
/// the world's brushes near the ropes that collide.
pub struct Ends {
    /// Every named entity's origin, by its name in lower case, in the map's order.
    named: Vec<(String, DVec3)>,
    /// The first of [`Ends::named`] with each name.
    first: HashMap<String, DVec3>,
    /// The solid world brushes a colliding rope of the map could reach.
    walls: Vec<Wall>,
}

impl Ends {
    /// Reads the named entities of `vmf`, but none of its brushes until
    /// [`Ends::gather_walls`] is called. An entity without an origin is where the game
    /// puts it, at the map's origin.
    pub fn of(vmf: &Vmf) -> Self {
        let mut named = Vec::new();
        let mut first = HashMap::new();
        for entity in vmf.entities() {
            let name = entity.get("targetname").map(str::trim).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let origin = entity.origin().unwrap_or(DVec3::ZERO);
            let name = name.to_ascii_lowercase();
            first.entry(name.clone()).or_insert(origin);
            named.push((name, origin));
        }
        Self {
            named,
            first,
            walls: Vec::new(),
        }
    }

    /// Reads the world brushes of `vmf` that its colliding ropes can reach, which those
    /// ropes fall against once [`Rope::read`] reads them again.
    pub fn gather_walls(&mut self, vmf: &Vmf) {
        let reaches: Vec<Bounds> = vmf
            .entities()
            .filter_map(|entity| Rope::read_keys(entity, self).filter(|rope| rope.collides))
            .map(|rope| rope.reach())
            .collect();
        self.walls = if reaches.is_empty() { Vec::new() } else { walls(vmf, &reaches) };
    }

    /// The entity the game finds by `name`, as `FindEntityByName` does: the first with
    /// the name, or with one that starts with what comes before a closing `*`.
    fn named(&self, name: &str) -> Option<DVec3> {
        let name = name.trim().to_ascii_lowercase();
        match name.strip_suffix('*') {
            Some(start) => self
                .named
                .iter()
                .find(|(named, _)| named.starts_with(start))
                .map(|(_, origin)| *origin),
            None => self.first.get(&name).copied(),
        }
    }
}

/// Whether an entity is a rope with `Collide` set.
pub fn collides(entity: &Entity) -> bool {
    is_rope(entity) && entity.get("Collide").is_some_and(|value| atoi(value) == 1)
}

/// A world brush a colliding rope falls against, as the planes a node's box is stopped
/// by: the brush's own planes moved out by the box's reach along each, and the six
/// planes of its bounds moved out by the box's half size, which VBSP adds as bevels.
#[derive(Debug, Clone, PartialEq)]
pub struct Wall {
    /// The brush's own planes, which a node is pushed out of.
    planes: Vec<Plane>,
    /// How far each plane of `planes` is moved out for a node's box.
    reaches: Vec<f64>,
    /// The brush's bounds.
    bounds: Bounds,
}

impl Wall {
    /// Every plane the box's centre is stopped by, with the plane of the brush it is.
    fn grown(&self) -> impl Iterator<Item = (Plane, Plane)> + '_ {
        let own = self.planes.iter().zip(&self.reaches).map(|(plane, reach)| {
            let grown = Plane {
                normal: plane.normal,
                dist: plane.dist + reach,
            };
            (grown, *plane)
        });
        let bevels = (0..3).flat_map(move |axis| {
            [1.0, -1.0].map(|sign| {
                let normal = DVec3::AXES[axis] * sign;
                let edge = if sign > 0.0 { self.bounds.max[axis] } else { -self.bounds.min[axis] };
                let plane = Plane { normal, dist: edge };
                let grown = Plane {
                    normal,
                    dist: edge + NODE_HALF_SIZE,
                };
                (grown, plane)
            })
        });
        own.chain(bevels)
    }
}

/// Where a node's box is stopped on its way from one point to another.
enum Sweep {
    /// It goes the whole way.
    Clear,
    /// It starts inside a brush, or is stopped where it starts.
    Stuck,
    /// It is stopped part of the way by a brush's plane.
    Hit(Plane),
}

/// Sweeps a node's box from `from` to `to` against `walls`, as the engine traces a box
/// against brushes: each brush is a convex hull grown by the box, which the centre
/// enters through the plane it crosses last on the way in.
fn sweep(from: DVec3, to: DVec3, walls: &[Wall]) -> Sweep {
    let mut nearest: Option<(f64, Plane)> = None;
    for wall in walls {
        let mut enter = -1.0f64;
        let mut exit = 1.0f64;
        let mut entered = None;
        let mut starts_inside = true;
        let mut missed = false;
        for (grown, plane) in wall.grown() {
            let start = grown.distance(from);
            let end = grown.distance(to);
            if start > 0.0 {
                starts_inside = false;
            }
            if start > 0.0 && (end >= SWEEP_EPSILON || end >= start) {
                missed = true;
                break;
            }
            if start <= 0.0 && end <= 0.0 {
                continue;
            }
            if start > end {
                let fraction = ((start - SWEEP_EPSILON) / (start - end)).max(0.0);
                if fraction > enter {
                    enter = fraction;
                    entered = Some(plane);
                }
            } else {
                exit = exit.min((start + SWEEP_EPSILON) / (start - end));
            }
        }
        if missed {
            continue;
        }
        if starts_inside {
            return Sweep::Stuck;
        }
        if let Some(plane) = entered.filter(|_| enter < exit) {
            if nearest.as_ref().map_or(true, |(fraction, _)| enter < *fraction) {
                nearest = Some((enter, plane));
            }
        }
    }
    match nearest {
        None => Sweep::Clear,
        Some((fraction, _)) if fraction <= 0.0 => Sweep::Stuck,
        Some((_, plane)) => Sweep::Hit(plane),
    }
}

/// The world's brushes the game's ropes collide with that lie within any of `reaches`:
/// those of the world and of `func_detail`, which VBSP makes part of it, that are not
/// displacements, not made only of tool materials ropes pass through, and not water.
fn walls(vmf: &Vmf, reaches: &[Bounds]) -> Vec<Wall> {
    let detail = vmf
        .entities()
        .filter(|entity| entity.classname().eq_ignore_ascii_case("func_detail"));
    let world = vmf.world().into_iter().chain(detail);
    world
        .flat_map(Entity::solids)
        .filter(|solid| blocks_ropes(solid))
        .filter_map(|solid| {
            let bounds = faces_bounds(&solid_faces(solid));
            let near = reaches.iter().any(|reach| overlaps(reach, &bounds));
            if bounds.is_empty() || !near {
                return None;
            }
            let planes: Vec<Plane> = solid.sides().filter_map(|side| Plane::from_points(side.plane)).collect();
            let reaches = planes
                .iter()
                .map(|plane| plane.normal.abs().element_sum() * NODE_HALF_SIZE)
                .collect();
            (planes.len() >= 4).then_some(Wall {
                planes,
                reaches,
                bounds,
            })
        })
        .collect()
}

/// Whether a brush stops a rope: one that is no displacement and has a face of a
/// material that is neither water nor a tool material ropes pass through.
fn blocks_ropes(solid: &Solid) -> bool {
    let mut sides = solid.sides().peekable();
    if sides.peek().is_none() || solid.sides().any(|side| side.dispinfo().is_some()) {
        return false;
    }
    let liquid = solid
        .sides()
        .any(|side| side.material.to_ascii_lowercase().contains("water"));
    let solid_face = solid.sides().any(|side| {
        let name = side.material.replace('\\', "/").to_ascii_lowercase();
        let file = name.rsplit('/').next().unwrap_or_default();
        !PASSABLE_TOOLS.contains(&file)
    });
    solid_face && !liquid
}

/// Whether two boxes share any point.
fn overlaps(a: &Bounds, b: &Bounds) -> bool {
    (0..3).all(|axis| a.min[axis] <= b.max[axis] && b.min[axis] <= a.max[axis])
}

/// A whole number read from the start of a key's value, as C's `atoi` reads it: zero
/// for a value that does not start with one, and wrapped as the game's 32-bit `int`.
fn atoi(text: &str) -> i64 {
    let text = text.trim_start();
    let (sign, digits) = match text.as_bytes().first() {
        Some(b'-') => (-1, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, text),
    };
    let value = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |value, digit| value.saturating_mul(10).saturating_add(i64::from(digit - b'0')));
    i64::from((sign * value) as i32)
}

/// A number read from a key's value, as C's `atof` reads it: zero for one that is no
/// number.
fn atof(text: &str) -> f64 {
    let text = text.trim();
    (1..=text.len())
        .rev()
        .filter(|end| text.is_char_boundary(*end))
        .find_map(|end| text[..end].parse::<f64>().ok().filter(|value| value.is_finite()))
        .unwrap_or(0.0)
}

/// A whole number as the game sends it in `bits` bits with a sign: only its lowest bits
/// arrive, so a larger number comes round to a negative one.
fn wrap_signed(value: i64, bits: u32) -> i64 {
    let span = 1i64 << bits;
    let half = span / 2;
    (value + half).rem_euclid(span) - half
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
    /// `Collide`: falls against the world's brushes.
    pub collides: bool,
    /// The rope's material.
    pub material: String,
    /// The world's brushes the rope can reach, when it collides.
    pub walls: Vec<Wall>,
}

impl Rope {
    /// The rope `entity` hangs, with `ends` to find the entity its `NextKey` names.
    /// `None` for an entity that is no rope or hangs none: as in the game, a rope
    /// without a far end is only there when it is `Dangling`.
    pub fn read(entity: &Entity, ends: &Ends) -> Option<Self> {
        let mut rope = Self::read_keys(entity, ends)?;
        if rope.collides {
            let reach = rope.reach();
            rope.walls = ends
                .walls
                .iter()
                .filter(|wall| overlaps(&reach, &wall.bounds))
                .cloned()
                .collect();
        }
        Some(rope)
    }

    /// The rope as [`Rope::read`] reads it, without the brushes it falls against.
    fn read_keys(entity: &Entity, ends: &Ends) -> Option<Self> {
        if !is_rope(entity) {
            return None;
        }
        let start = entity.origin()?;
        let whole = |key: &str| entity.get(key).map(atoi);
        let number = |key: &str| entity.get(key).map(atof);
        let flag = |key: &str| whole(key) == Some(1);
        let end = entity.get("NextKey").and_then(|name| ends.named(name));
        let dangling = flag("Dangling");
        if end.is_none() && !dangling {
            return None;
        }
        let nodes = match whole("Type") {
            None => 5,
            Some(0) => 10,
            Some(1) => 4,
            Some(_) => 2,
        };
        let sent = whole("Subdiv").unwrap_or(2) & ((1 << SUBDIV_BITS) - 1);
        let (lowest, highest) = TEXTURE_SCALES;
        Some(Self {
            start,
            end,
            dangling,
            slack: wrap_signed(whole("Slack").unwrap_or(0), SLACK_BITS) as f64,
            width: number("Width").unwrap_or(2.0).max(0.0),
            texture_scale: number("TextureScale").unwrap_or(4.0).clamp(lowest, highest),
            subdivisions: (sent as usize).min(MOST_SUBDIVISIONS),
            nodes,
            barbed: flag("Barbed"),
            collides: flag("Collide"),
            material: material(entity),
            walls: Vec::new(),
        })
    }

    /// The length the game works with: the gap between the ends, cut to a whole number
    /// and sent to the client in [`LENGTH_BITS`], with the slack and the game's fudge
    /// added.
    fn length(&self) -> f64 {
        let gap = self.end.map_or(0.0, |end| self.start.distance(end)).trunc();
        wrap_signed(gap as i64, LENGTH_BITS) as f64 + self.slack + SLACK_FUDGE
    }

    /// The length of each spring between two nodes, as `RecomputeSprings` works it
    /// out: the length shared out over the springs in whole units, and never below
    /// nothing.
    fn spring(&self) -> f64 {
        let springs = (self.nodes.max(2) - 1) as i64;
        ((self.length() as i64 / springs) as f64).max(0.0)
    }

    /// Whether the rope could touch anything in `bounds`: it collides, and `bounds`
    /// overlaps the box it cannot leave.
    pub fn may_touch(&self, bounds: &Bounds) -> bool {
        self.collides && overlaps(&self.reach(), bounds)
    }

    /// The box the rope cannot leave: no node gets further from either end than the
    /// whole rope is long.
    fn reach(&self) -> Bounds {
        let end = self.end.unwrap_or(self.start);
        let long = (self.spring() * (self.nodes.max(2) - 1) as f64).max(self.start.distance(end));
        let margin = DVec3::splat(long + NODE_HALF_SIZE + PUSH_OUT);
        let mut reach = Bounds::EMPTY;
        reach.add_point(self.start - margin);
        reach.add_point(self.start + margin);
        let mut around_end = Bounds::EMPTY;
        around_end.add_point(end - margin);
        around_end.add_point(end + margin);
        if self.dangling {
            return reach;
        }
        for axis in 0..3 {
            reach.min[axis] = reach.min[axis].max(around_end.min[axis]);
            reach.max[axis] = reach.max[axis].min(around_end.max[axis]);
        }
        reach
    }

    /// Moves each node that a step has swept into a brush back out, as the game's
    /// `CPhysicsDelegate::ApplyConstraints` does before it holds the ends: a node that
    /// starts inside a brush, or is stopped where it starts, goes back to where it was;
    /// one stopped part of the way loses some of its move and is put just outside the
    /// plane it hit; and one that is still being stopped after ten sweeps goes back.
    fn collide(&self, nodes: &mut [DVec3], before: &[DVec3]) {
        for (node, before) in nodes.iter_mut().zip(before) {
            let mut sweeps = 0;
            while sweeps < SWEEPS {
                match sweep(*before, *node, &self.walls) {
                    Sweep::Clear => break,
                    Sweep::Stuck => {
                        *node = *before;
                        break;
                    }
                    Sweep::Hit(plane) => {
                        *node -= (*node - *before) * FRICTION;
                        let behind = plane.distance(*node);
                        *node += plane.normal * (-behind + PUSH_OUT);
                    }
                }
                sweeps += 1;
            }
            if sweeps == SWEEPS {
                *node = *before;
            }
        }
    }

    /// The rope's nodes at rest, simulated as the game simulates them: each step moves
    /// every node on by its damped speed and by gravity, then three times over pulls
    /// together every pair of neighbours that is further apart than a spring's length,
    /// moves a colliding rope's nodes out of the brushes they were swept into, and puts
    /// the ends back where they are held. The game shows a rope after 250 steps and
    /// keeps simulating; here it is simulated until it stops moving.
    pub fn nodes(&self) -> Vec<DVec3> {
        let count = self.nodes.max(2);
        let end = self.end.unwrap_or(self.start);
        let spring = self.spring();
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
                if !self.walls.is_empty() {
                    self.collide(&mut nodes, &before);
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
        4.0 / self.texture_scale * self.length() / counted / height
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
            awaited: None,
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
