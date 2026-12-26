//! Looks for brushes that compile badly although Check for Problems has nothing to say
//! about them: lost and tiny faces, very short edges, plane points that do not belong to
//! their face, and shapes that were not convex when they were saved.
//!
//! What a brush is made of is always worked out from its planes, and the space behind a
//! set of planes is always convex. So the last two checks look at the points the map file
//! keeps, which still say what shape was meant.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use glam::DVec3;
use mallet_vmf::geometry::{faces_bounds, solid_faces, Plane};
use mallet_vmf::kv::Item;
use mallet_vmf::vertex::WELD_DISTANCE;
use mallet_vmf::{parse_vec3, Side, Solid, Vmf};

use super::shape;
use crate::scene::{Scene, WireMesh};

/// Edges shorter and faces narrower than this are reported. The compiler drops what is
/// smaller than a fifth of a unit, which leaves cracks.
const SMALLEST: f64 = 0.25;

/// How far apart two points of the map file may be and still mean the same corner, and how
/// far a corner may be in front of a plane.
const SAME_CORNER: f64 = 0.1;

/// How far outside its face all of a side's three points must be to be reported, as a
/// share of the distance between them. The farther off they are, the more a rounded
/// decimal place moves the face. Many tools, Mallet's Carve among them, write points around
/// the middle of the brush, which are off a face at its corner by less than this.
const OFF_FACE: f64 = 2.0;

/// What is suspect about a brush.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    NotConvex,
    LostFace,
    TinyFace,
    ShortEdge,
    PlanePoints,
}

impl Kind {
    /// Every kind, worst first.
    pub const ALL: [Self; 5] = [
        Self::NotConvex,
        Self::LostFace,
        Self::TinyFace,
        Self::ShortEdge,
        Self::PlanePoints,
    ];

    /// What the list and the views call it.
    pub fn label(self) -> &'static str {
        match self {
            Self::NotConvex => "Not convex",
            Self::LostFace => "Lost face",
            Self::TinyFace => "Tiny face",
            Self::ShortEdge => "Short edge",
            Self::PlanePoints => "Points off face",
        }
    }

    /// What it means, for the tooltip.
    pub fn about(self) -> &'static str {
        match self {
            Self::NotConvex => "Two sides were saved cutting into each other, so the brush lost part of its shape",
            Self::LostFace => {
                "A side of the brush makes no face: its points are in one line, or other sides cut it all away"
            }
            Self::TinyFace => "A face narrower than a quarter of a unit",
            Self::ShortEdge => "An edge shorter than a quarter of a unit",
            Self::PlanePoints => {
                "The points saved for a side are far off its face, or the corners Hammer++ saved are not its corners"
            }
        }
    }
}

/// One suspect thing about a brush.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub kind: Kind,
    pub solid: u32,
    pub side: Option<u32>,
    /// Where it is.
    pub at: DVec3,
    /// The lines that show it in the views.
    pub lines: Vec<[DVec3; 2]>,
    pub detail: String,
}

/// The corners Hammer++ saved for a side in its `vertices_plus` block, or none.
fn saved_corners(side: &Side) -> Vec<DVec3> {
    let block = side.extra.iter().find_map(|item| match item {
        Item::Block(block) if block.name.eq_ignore_ascii_case("vertices_plus") => Some(block),
        _ => None,
    });
    block.map_or_else(Vec::new, |block| {
        block
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Pair(pair) if pair.key.eq_ignore_ascii_case("v") => parse_vec3(&pair.value),
                _ => None,
            })
            .collect()
    })
}

/// Whether `points` has one at the same corner as `point`.
fn has_corner(points: &[DVec3], point: DVec3) -> bool {
    points.iter().any(|other| other.distance(point) <= SAME_CORNER)
}

/// The first two sides that were saved cutting into each other, by their places in
/// `sides`.
///
/// With Hammer++'s corners for every side, any corner in front of another side tells.
/// Without them only the three points of each plane are left. Those need not be corners,
/// so a point counts only when another side has it too, and both sides have to reach in
/// front of each other, as they do at a dent. A side that was clipped keeps points beyond
/// the cut, but the cut has none beyond the side.
fn dent(sides: &[&Side], planes: &[Option<Plane>], saved: &[Vec<DVec3>]) -> Option<(usize, usize)> {
    let listed = saved.iter().zip(planes).all(|(corners, plane)| {
        !corners.is_empty()
            && plane.is_some_and(|plane| corners.iter().all(|corner| plane.distance(*corner).abs() <= SAME_CORNER))
    });
    let shared = |from: usize, point: DVec3| {
        listed
            || sides
                .iter()
                .enumerate()
                .any(|(index, side)| index != from && has_corner(&side.plane, point))
    };
    let in_front = |from: usize, of: usize| {
        let points: &[DVec3] = if listed { &saved[from] } else { &sides[from].plane };
        planes[of].is_some_and(|plane| {
            points
                .iter()
                .any(|point| plane.distance(*point) > SAME_CORNER && shared(from, *point))
        })
    };
    (0..sides.len()).find_map(|first| {
        (first + 1..sides.len())
            .find(|&second| {
                if listed {
                    in_front(first, second) || in_front(second, first)
                } else {
                    in_front(first, second) && in_front(second, first)
                }
            })
            .map(|second| (first, second))
    })
}

/// Everything suspect about a brush. A brush that makes fewer than four faces is left to
/// Check for Problems, which reports and deletes it.
pub fn check(solid: &Solid) -> Vec<Finding> {
    let faces = solid_faces(solid);
    let Some(id) = solid.id().filter(|_| faces.len() >= 4) else {
        return Vec::new();
    };
    let sides: Vec<&Side> = solid.sides().collect();
    let planes: Vec<Option<Plane>> = sides.iter().map(|side| Plane::from_points(side.plane)).collect();
    let saved: Vec<Vec<DVec3>> = sides.iter().map(|side| saved_corners(side)).collect();
    let mut findings = Vec::new();
    let mut find = |kind, side: Option<u32>, at, lines, detail| {
        findings.push(Finding {
            kind,
            solid: id,
            side,
            at,
            lines,
            detail,
        });
    };
    if let Some((first, second)) = dent(&sides, &planes, &saved) {
        let outlines: [&[DVec3]; 2] = [first, second].map(|index| match saved[index].as_slice() {
            [] => &sides[index].plane[..],
            corners => corners,
        });
        find(
            Kind::NotConvex,
            Some(sides[first].id),
            shape::middle(&outlines.map(shape::middle)),
            outlines.into_iter().flat_map(shape::sides).collect(),
            format!("sides {} and {} cut into each other", sides[first].id, sides[second].id),
        );
    }
    let mut polygons: Vec<Vec<DVec3>> = vec![Vec::new(); sides.len()];
    for face in &faces {
        polygons[face.side] = shape::welded(&face.vertices);
    }
    let center = faces_bounds(&faces).center();
    let mut tiny = Vec::new();
    for ((side, polygon), plane) in sides.iter().zip(&polygons).zip(&planes) {
        if polygon.len() < 3 {
            let reason = match plane {
                None => "its three points are in one line",
                Some(_) => "the other sides cut all of it away",
            };
            find(Kind::LostFace, Some(side.id), center, Vec::new(), format!("side {}: {reason}", side.id));
        } else if shape::width(polygon) < SMALLEST {
            tiny.extend(shape::sides(polygon));
            find(
                Kind::TinyFace,
                Some(side.id),
                shape::middle(polygon),
                shape::sides(polygon).collect(),
                format!("side {} is {} wide", side.id, shape::number(shape::width(polygon))),
            );
        }
    }
    let same = |[a, b]: [DVec3; 2], [c, d]: [DVec3; 2]| {
        (has_end(a, c) && has_end(b, d)) || (has_end(a, d) && has_end(b, c))
    };
    let mut short: Vec<[DVec3; 2]> = Vec::new();
    for edge in polygons.iter().flat_map(|polygon| shape::sides(polygon)) {
        let known = |edges: &[[DVec3; 2]]| edges.iter().any(|other| same(edge, *other));
        if edge[0].distance(edge[1]) < SMALLEST && !known(&tiny) && !known(&short) {
            short.push(edge);
        }
    }
    if let Some(&[a, b]) = short.iter().min_by(|a, b| a[0].distance(a[1]).total_cmp(&b[0].distance(b[1]))) {
        let shortest = shape::number(a.distance(b));
        let detail = match short.len() {
            1 => format!("an edge is {shortest} long"),
            count => format!("{count} edges, the shortest {shortest} long"),
        };
        find(Kind::ShortEdge, None, a.midpoint(b), short, detail);
    }
    let (mut far, mut stale) = (Vec::new(), Vec::new());
    for ((side, polygon), corners) in sides.iter().zip(&polygons).zip(&saved) {
        if polygon.len() < 3 {
            continue;
        }
        if corners.is_empty() {
            let apart = shape::sides(&side.plane).map(|[a, b]| a.distance(b)).fold(0.0, f64::max);
            if side.plane.iter().all(|point| shape::outside(polygon, *point) > apart * OFF_FACE) {
                far.push((side.id, shape::middle(polygon), &side.plane[..]));
            }
        } else if !polygon.iter().all(|point| has_corner(corners, *point)) {
            stale.push((side.id, shape::middle(polygon), corners.as_slice()));
        }
    }
    for (off, what) in [
        (far, "the three points are far off the face"),
        (stale, "the corners Hammer++ saved are not the face's"),
    ] {
        let Some(&(first, at, _)) = off.first() else { continue };
        let ids: Vec<String> = off.iter().map(|(id, ..)| id.to_string()).collect();
        let noun = if ids.len() == 1 { "side" } else { "sides" };
        find(
            Kind::PlanePoints,
            Some(first),
            at,
            off.iter().flat_map(|(_, _, points)| shape::sides(points)).collect(),
            format!("{noun} {}: {what}", ids.join(", ")),
        );
    }
    findings
}

/// Whether two ends of edges are the same corner, near enough to tell edges apart that are
/// themselves very short.
fn has_end(a: DVec3, b: DVec3) -> bool {
    a.distance(b) < WELD_DISTANCE
}

/// Checks a map's brushes a few at a time, and after an edit only those it changed.
#[derive(Default)]
pub struct Scan {
    /// The scene's geometry generation the brushes were listed from.
    generation: Option<u64>,
    /// The brushes still to check.
    waiting: Vec<u32>,
    found: BTreeMap<u32, Vec<Finding>>,
    /// How many brushes the map shows.
    pub brushes: usize,
}

impl Scan {
    /// Catches up with the scene: lists the brushes that changed since it was last looked
    /// at, or all of them when that cannot be told, and forgets those that are gone.
    pub fn follow(&mut self, scene: &Scene) {
        if self.generation == Some(scene.geometry_generation) {
            return;
        }
        let brush = |mesh: &WireMesh| mesh.solid.filter(|_| !mesh.instanced);
        let shown: HashSet<u32> = scene.meshes.iter().filter_map(brush).collect();
        self.brushes = shown.len();
        match self.generation.and_then(|generation| changed_since(scene, generation)) {
            Some(changed) => {
                let changed = changed.into_iter().filter_map(|index| scene.meshes.get(index));
                self.waiting.extend(changed.filter_map(brush));
                self.waiting.sort_unstable();
                self.waiting.dedup();
                self.waiting.retain(|id| shown.contains(id));
                self.found.retain(|id, _| shown.contains(id));
            }
            None => {
                self.found.clear();
                self.waiting = shown.into_iter().collect();
                self.waiting.sort_unstable_by(|a, b| b.cmp(a));
            }
        }
        self.generation = Some(scene.geometry_generation);
    }

    /// Checks waiting brushes until `time` is up.
    pub fn step(&mut self, vmf: &Vmf, time: Duration) {
        let started = Instant::now();
        while let Some(id) = self.waiting.pop() {
            let findings = vmf.solid_by_id(id).map(check).unwrap_or_default();
            if findings.is_empty() {
                self.found.remove(&id);
            } else {
                self.found.insert(id, findings);
            }
            if started.elapsed() >= time {
                break;
            }
        }
    }

    /// How many brushes are still to be checked.
    pub fn left(&self) -> usize {
        self.waiting.len()
    }

    /// Everything found so far, by brush.
    pub fn findings(&self) -> impl Iterator<Item = &Finding> {
        self.found.values().flatten()
    }
}

/// The places of the meshes that changed since `generation`, or `None` when the scene no
/// longer knows.
fn changed_since(scene: &Scene, generation: u64) -> Option<Vec<usize>> {
    let start = scene.retextures.iter().position(|step| step.from == generation)?;
    let mut at = generation;
    let mut changed = Vec::new();
    for step in &scene.retextures[start..] {
        if step.from != at {
            return None;
        }
        at = step.to;
        changed.extend(&step.meshes);
    }
    (at == scene.geometry_generation).then_some(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Retexture;

    /// A brush with a side for each three points.
    fn solid(planes: &[[[f64; 3]; 3]]) -> Solid {
        let sides: String = planes
            .iter()
            .enumerate()
            .map(|(index, plane)| {
                let [a, b, c] = plane.map(|[x, y, z]| format!("({x} {y} {z})"));
                format!(
                    "side {{ \"id\" \"{}\" \"plane\" \"{a} {b} {c}\" \"material\" \"DEV/A\" \
                     \"uaxis\" \"[1 0 0 0] 0.25\" \"vaxis\" \"[0 -1 0 0] 0.25\" }}",
                    index + 1
                )
            })
            .collect();
        let text = format!("world {{ \"id\" \"1\" \"classname\" \"worldspawn\" solid {{ \"id\" \"9\" {sides} }} }}");
        let vmf = Vmf::parse(&text).unwrap();
        let solid = vmf.world().unwrap().solids().next().unwrap().clone();
        solid
    }

    /// The six sides of a box from the origin to `size`, with corners for points.
    fn block([x, y, z]: [f64; 3]) -> Vec<[[f64; 3]; 3]> {
        vec![
            [[0.0, y, z], [x, y, z], [x, 0.0, z]],
            [[0.0, 0.0, 0.0], [x, 0.0, 0.0], [x, y, 0.0]],
            [[0.0, y, z], [0.0, 0.0, z], [0.0, 0.0, 0.0]],
            [[x, y, 0.0], [x, 0.0, 0.0], [x, 0.0, z]],
            [[x, y, z], [0.0, y, z], [0.0, y, 0.0]],
            [[x, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, z]],
        ]
    }

    fn kinds(solid: &Solid) -> Vec<Kind> {
        check(solid).iter().map(|finding| finding.kind).collect()
    }

    #[test]
    fn sound_brushes_are_left_alone() {
        assert_eq!(kinds(&solid(&block([64.0, 64.0, 64.0]))), []);
        assert_eq!(kinds(&solid(&block([64.0, 64.0, 0.5]))), []);
    }

    #[test]
    fn brushes_mallet_makes_and_clips_are_left_alone() {
        let mut ids = mallet_vmf::IdAllocator::for_map(&Vmf::new_map());
        let normals = [DVec3::X, DVec3::Y, DVec3::Z, DVec3::NEG_X, DVec3::NEG_Y, DVec3::NEG_Z];
        let mut planes: Vec<Plane> = normals.map(|normal| Plane { normal, dist: 8.0 }).to_vec();
        planes.push(Plane {
            normal: DVec3::ONE.normalize(),
            dist: 10.0,
        });
        let made = mallet_vmf::build::convex_solid(&planes, DVec3::ZERO, "DEV/A", &mut ids).unwrap();
        assert_eq!(kinds(&made), []);
        let cut = [DVec3::new(32.0, 0.0, 0.0), DVec3::new(0.0, 32.0, 0.0), DVec3::new(0.0, 32.0, 64.0)];
        let halves = mallet_vmf::clip::split_solid(&solid(&block([64.0; 3])), cut, "DEV/A", &mut ids).unwrap();
        assert_eq!(kinds(&halves.front), []);
        assert_eq!(kinds(&halves.back), []);
    }

    #[test]
    fn sides_without_a_face_are_lost() {
        let mut planes = block([64.0; 3]);
        planes.push([[0.0, 0.0, 0.0], [8.0, 0.0, 0.0], [16.0, 0.0, 0.0]]);
        assert_eq!(kinds(&solid(&planes)), [Kind::LostFace]);
        planes[6] = [[0.0, 64.0, 80.0], [64.0, 64.0, 80.0], [64.0, 0.0, 80.0]];
        assert_eq!(kinds(&solid(&planes)), [Kind::LostFace]);
    }

    #[test]
    fn thin_brushes_have_tiny_faces_and_no_short_edges_besides() {
        let found = check(&solid(&block([64.0, 64.0, 0.125])));
        assert_eq!(found.len(), 4);
        assert!(found.iter().all(|finding| finding.kind == Kind::TinyFace));
        assert_eq!(found[0].detail, "side 3 is 0.125 wide");
    }

    #[test]
    fn a_very_short_ridge_is_a_short_edge() {
        let (west, east) = ([31.95, 32.0, 64.0], [32.05, 32.0, 64.0]);
        let [a, b, c, d] = [[0.0, 0.0, 0.0], [64.0, 0.0, 0.0], [64.0, 64.0, 0.0], [0.0, 64.0, 0.0]];
        let found = check(&solid(&[[a, b, c], [b, a, west], [c, b, east], [d, c, east], [a, d, west]]));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].kind, found[0].detail.as_str()), (Kind::ShortEdge, "an edge is 0.1 long"));
    }

    #[test]
    fn points_far_off_their_face_are_reported() {
        let mut planes = block([64.0; 3]);
        planes[0] = [[500.0, 540.0, 64.0], [540.0, 540.0, 64.0], [540.0, 500.0, 64.0]];
        assert_eq!(kinds(&solid(&planes)), [Kind::PlanePoints]);
    }

    #[test]
    fn a_dented_brush_is_not_convex() {
        let mut planes = block([64.0; 3]);
        planes[0] = [[0.0, 64.0, 64.0], [32.0, 64.0, 32.0], [32.0, 0.0, 32.0]];
        planes.push([[32.0, 64.0, 32.0], [64.0, 64.0, 64.0], [64.0, 0.0, 64.0]]);
        let found = check(&solid(&planes));
        let first = found.first().unwrap();
        assert_eq!((first.kind, first.detail.as_str()), (Kind::NotConvex, "sides 1 and 7 cut into each other"));
    }

    #[test]
    fn saved_corners_are_compared_with_the_face() {
        let mut brush = solid(&block([64.0; 3]));
        let mut save = |height: f64| {
            let text = format!(
                "vertices_plus {{ \"v\" \"0 64 {height}\" \"v\" \"64 64 {height}\" \"v\" \"64 0 {height}\" \"v\" \"0 0 {height}\" }}"
            );
            let side = brush.sides_mut().next().unwrap();
            side.extra = mallet_vmf::kv::parse(&text).unwrap();
            kinds(&brush)
        };
        assert_eq!(save(64.0), []);
        assert_eq!(save(72.0), [Kind::PlanePoints]);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn edits_are_followed_from_step_to_step() {
        let step = |from, to, mesh| Retexture {
            from,
            to,
            meshes: vec![mesh],
            previous: Vec::new(),
            places: Vec::new(),
        };
        let mut scene = Scene::default();
        scene.geometry_generation = 7;
        scene.retextures = vec![step(1, 3, 10), step(3, 5, 11), step(5, 7, 12)];
        assert_eq!(changed_since(&scene, 3), Some(vec![11, 12]));
        assert_eq!(changed_since(&scene, 2), None);
    }
}
