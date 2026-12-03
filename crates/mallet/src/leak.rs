//! Leak lines: VBSP's pointfile turned into the entity that leaks, the hole it gets out
//! through and a walk along the way between them.
//!
//! VBSP writes the line from the void to the entity whose space reached it. Mallet turns
//! it round, so it runs the way the leak goes: from the entity, out through the hole, to
//! the void. The hole is found without the BSP: walking out from the entity, it is where the number of rays that get past
//! every sealing brush rises most sharply. The result is an estimate; the line itself is
//! VBSP's.

use std::fs;
use std::path::{Path, PathBuf};

use glam::DVec3;
use mallet_vmf::geometry::{faces_bounds, solid_faces, Bounds, Plane};
use mallet_vmf::{Entity, Solid, Vmf};

/// How close, in units, an entity's origin must be to the end of the line to be taken for
/// the entity that leaks. VBSP writes the origin itself, rounded to six decimals.
const SOURCE_REACH: f64 = 1.0;
/// How far around the hole, in units, sealing brushes count as the ones around it.
const AROUND_REACH: f64 = 64.0;
/// How far around the hole, in units, a brush that does not seal counts as sitting in it.
const IN_HOLE_REACH: f64 = 8.0;
/// The most brushes listed as around the hole.
const AROUND_LIMIT: usize = 16;
/// Of the 26 rays [`escaped_rays`] casts, how many must escape for an entity to count as
/// standing outside the map: more than half.
const OUTSIDE_MAP_RAYS: usize = 14;
/// How far apart, in units, the hole search first looks along the line.
const WALK_STEP: f64 = 8.0;
/// The most points the first look takes, so a long line is looked at further apart.
const MAX_WALK_SAMPLES: f64 = 400.0;
/// How far apart, in units, it then looks around the biggest jump.
const FINE_STEP: f64 = 2.0;
/// Slack, in units, for points that lie on a brush face, as the line's points do.
const ON_FACE: f64 = 0.01;

/// Tool materials whose brushes do not seal the map, by the name after the last slash.
/// A world brush made only of these lets the leak through.
const UNSEALING_TOOLS: &[&str] = &[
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
    "toolsblockbullets",
    "toolsskyfog",
    "toolsinvisibleladder",
    "toolscontrolclip",
];

/// The entity whose space reaches the void.
#[derive(Clone, Debug, PartialEq)]
pub struct LeakSource {
    pub entity: u32,
    pub classname: String,
    /// Its `targetname`, when it has one.
    pub name: Option<String>,
    /// Whether the map's sealing brushes wall it in on every side. When they do not, it
    /// most likely stands outside the map.
    pub enclosed: bool,
}

impl LeakSource {
    /// How the entity is named in messages: its class, id and name.
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("{} {} \"{name}\"", self.classname, self.entity),
            None => format!("{} {}", self.classname, self.entity),
        }
    }
}

/// Where the line leaves the sealed map.
#[derive(Clone, Debug, PartialEq)]
pub struct LeakHole {
    /// The point where the line stops being walled in.
    pub point: DVec3,
    /// The index of the point the line's segment through the hole starts from.
    pub segment: usize,
    /// The sealing world brushes near the hole, by solid id, nearest first: the ones to
    /// look at for the gap.
    pub around: Vec<u32>,
    /// Brushes that sit in the hole but do not seal the map, each said in a sentence.
    pub notes: Vec<String>,
}

/// A leak line shown in the views, and what was worked out from it.
#[derive(Clone, Debug, PartialEq)]
pub struct Leak {
    /// The line, from the entity that leaks out to the void.
    pub points: Vec<DVec3>,
    /// The pointfile it was read from, if it came from one.
    pub file: Option<PathBuf>,
    /// Whether the pointfile is older than the map file, so the map was saved after the
    /// line was traced.
    pub older_than_map: bool,
    /// How many changes the map had seen when the line was loaded, as the undo history
    /// counts them; any change since may have sealed the leak or moved it.
    pub changes: Option<u64>,
    pub source: Option<LeakSource>,
    pub hole: Option<LeakHole>,
    /// The point of the line the walk is at.
    pub step: usize,
}

impl Leak {
    /// Works out a leak from the points of a pointfile and the map they were traced from.
    pub fn new(points: Vec<DVec3>, vmf: &Vmf) -> Self {
        let points = orient(points, vmf);
        let brushes = sealing_brushes(vmf);
        let source = find_source(&points, vmf, &brushes);
        let hole = if source.as_ref().is_some_and(|source| !source.enclosed) {
            None
        } else {
            find_hole(&points, &brushes, vmf)
        };
        Self {
            points,
            file: None,
            older_than_map: false,
            changes: None,
            source,
            hole,
            step: 0,
        }
    }

    /// Whether the line may no longer match the map: it was traced before the map was
    /// last saved, or the map has changed since it was loaded.
    pub fn stale(&self, changes: u64) -> bool {
        self.older_than_map || self.changes.is_some_and(|loaded| loaded != changes)
    }

    /// The direction the line runs at a point, out towards the void. At the last point it
    /// is the direction of the segment before it.
    pub fn direction_at(&self, index: usize) -> DVec3 {
        let last = self.points.len() - 1;
        let (from, to) = if index < last {
            (index, index + 1)
        } else {
            (last - 1, last)
        };
        (self.points[to] - self.points[from]).normalize_or_zero()
    }

    /// One sentence on what leaks and where, for the status bar and the problem list.
    pub fn summary(&self) -> String {
        let source = self
            .source
            .as_ref()
            .map_or_else(|| "An entity".to_owned(), LeakSource::label);
        match (&self.hole, &self.source) {
            (Some(hole), _) => format!("{source} leaks out through a hole near {}", point_text(hole.point)),
            (None, Some(source)) if !source.enclosed => {
                format!(
                    "{} is not walled in on every side: it may stand outside the map",
                    source.label()
                )
            }
            _ => format!("{source} leaks; follow the line to find the hole"),
        }
    }
}

/// A point as messages write it, in whole units.
pub fn point_text(point: DVec3) -> String {
    let whole = point.round() + DVec3::ZERO;
    format!("({} {} {})", whole.x, whole.y, whole.z)
}

/// Reads a VBSP pointfile (`.lin`): one point per line, tracing the leak between the void
/// and the entity that reached it.
pub fn read_pointfile(path: &Path) -> Option<Vec<DVec3>> {
    let text = fs::read_to_string(path).ok()?;
    let points: Vec<DVec3> = text
        .lines()
        .filter_map(|line| {
            let numbers: Vec<f64> = line.split_whitespace().filter_map(|part| part.parse().ok()).collect();
            (numbers.len() == 3).then(|| DVec3::new(numbers[0], numbers[1], numbers[2]))
        })
        .collect();
    (points.len() >= 2).then_some(points)
}

/// A world brush that seals the map, as its planes and box.
struct SealingBrush {
    id: u32,
    planes: Vec<Plane>,
    bounds: Bounds,
}

/// Puts the line in the order the leak runs: from the entity out to the void. VBSP
/// writes it the other way, so it is turned round unless its first point is already an
/// entity's origin and its last is not.
fn orient(mut points: Vec<DVec3>, vmf: &Vmf) -> Vec<DVec3> {
    let at_entity = |point: DVec3| {
        vmf.entities()
            .filter_map(Entity::origin)
            .any(|origin| origin.distance(point) <= SOURCE_REACH)
    };
    let first = points.first().copied().is_some_and(at_entity);
    let last = points.last().copied().is_some_and(at_entity);
    if !(first && !last) {
        points.reverse();
    }
    points
}

/// The entity at the start of the line, and whether the sealing brushes wall it in.
fn find_source(points: &[DVec3], vmf: &Vmf, brushes: &[SealingBrush]) -> Option<LeakSource> {
    let start = *points.first()?;
    let entity = vmf
        .entities()
        .filter_map(|entity| Some((entity, entity.origin()?.distance(start))))
        .filter(|(_, distance)| *distance <= SOURCE_REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    Some(LeakSource {
        entity: entity.id()?,
        classname: entity.classname().to_owned(),
        name: entity
            .get("targetname")
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        enclosed: escaped_rays(start, brushes) < OUTSIDE_MAP_RAYS,
    })
}

/// Walks the line out from the entity and puts the hole where the most rays start to
/// escape: crossing a wall through a gap, the rays that get past every sealing brush jump
/// from a few to many. Where two jumps are as big, the one nearer the void wins: a room
/// with a whole wall missing lets more rays out well before its wall. The walk stops once
/// the line is clearly outside the map. It looks every [`WALK_STEP`] units first, or
/// further apart on a long line, then every [`FINE_STEP`] units around the biggest jump.
fn find_hole(points: &[DVec3], brushes: &[SealingBrush], vmf: &Vmf) -> Option<LeakHole> {
    if brushes.is_empty() {
        return None;
    }
    let length: f64 = points.windows(2).map(|pair| pair[0].distance(pair[1])).sum();
    let step = WALK_STEP.max(length / MAX_WALK_SAMPLES);
    let coarse = walk(points, 0, points.len() - 1, step, brushes, true);
    let (from, to) = biggest_rise(&coarse)?;
    let fine = walk_between(&coarse[from], &coarse[to], points, FINE_STEP, brushes);
    let (inside, outside) = biggest_rise(&fine).map_or((&coarse[from], &coarse[to]), |(a, b)| (&fine[a], &fine[b]));
    let point = (inside.point + outside.point) * 0.5;
    let segment = inside.segment;
    Some(LeakHole {
        point,
        segment,
        around: brushes_around(point, brushes),
        notes: unsealing_notes(point, vmf),
    })
}

/// A point the hole search looked at: where it is, the segment of the line it lies on and
/// how many rays escape from it.
struct Sample {
    point: DVec3,
    segment: usize,
    escaped: usize,
}

/// Samples the line every `step` units from segment `first` to segment `last`, ending at
/// the first sample clearly outside the map when `stop_outside` is set.
fn walk(
    points: &[DVec3],
    first: usize,
    last: usize,
    step: f64,
    brushes: &[SealingBrush],
    stop_outside: bool,
) -> Vec<Sample> {
    let mut samples = Vec::new();
    for segment in first..last {
        let (a, b) = (points[segment], points[segment + 1]);
        let count = ((b - a).length() / step).ceil().max(1.0) as usize;
        for index in 0..count {
            let point = a.lerp(b, index as f64 / count as f64);
            let escaped = escaped_rays(point, brushes);
            samples.push(Sample {
                point,
                segment,
                escaped,
            });
            if stop_outside && escaped >= OUTSIDE_MAP_RAYS {
                return samples;
            }
        }
    }
    let end = points[last];
    samples.push(Sample {
        point: end,
        segment: last.saturating_sub(1),
        escaped: escaped_rays(end, brushes),
    });
    samples
}

/// Samples the line every `step` units between two samples of a coarser walk.
fn walk_between(from: &Sample, to: &Sample, points: &[DVec3], step: f64, brushes: &[SealingBrush]) -> Vec<Sample> {
    let mut stops = vec![from.point];
    stops.extend(points[from.segment + 1..=to.segment].iter().copied());
    stops.push(to.point);
    let mut samples = walk(&stops, 0, stops.len() - 1, step, brushes, false);
    for sample in &mut samples {
        sample.segment += from.segment;
    }
    samples
}

/// The pair of neighbouring samples between which the most rays start to escape, the last
/// such pair on a tie, when any more do at all.
fn biggest_rise(samples: &[Sample]) -> Option<(usize, usize)> {
    let index = (0..samples.len().saturating_sub(1))
        .filter(|&index| samples[index + 1].escaped > samples[index].escaped)
        .max_by_key(|&index| samples[index + 1].escaped - samples[index].escaped)?;
    Some((index, index + 1))
}

/// The sealing brushes whose box comes within reach of a point, nearest first.
fn brushes_around(point: DVec3, brushes: &[SealingBrush]) -> Vec<u32> {
    let mut near: Vec<(u32, f64)> = brushes
        .iter()
        .map(|brush| (brush.id, box_distance(&brush.bounds, point)))
        .filter(|(_, distance)| *distance <= AROUND_REACH)
        .collect();
    near.sort_by(|a, b| a.1.total_cmp(&b.1));
    near.into_iter().take(AROUND_LIMIT).map(|(id, _)| id).collect()
}

/// What sits in the hole but does not seal the map: brush entities such as `func_detail`,
/// displacements and tool brushes in the world.
fn unsealing_notes(point: DVec3, vmf: &Vmf) -> Vec<String> {
    let reaches = |solid: &Solid| box_distance(&faces_bounds(&solid_faces(solid)), point) <= IN_HOLE_REACH;
    let mut notes = Vec::new();
    if let Some(world) = vmf.world() {
        for solid in world.solids().filter(|solid| reaches(solid)) {
            let id = solid.id().unwrap_or(0);
            if is_displacement(solid) {
                notes.push(format!(
                    "Brush {id} is a displacement, and displacements do not seal the map."
                ));
            } else if let Some(tool) = unsealing_tool(solid) {
                notes.push(format!("Brush {id} is {tool}, which does not seal the map."));
            }
        }
    }
    for entity in vmf.entities() {
        if !entity.solids().any(|solid| reaches(solid)) {
            continue;
        }
        let (class, id) = (entity.classname(), entity.id().unwrap_or(0));
        let note = if class.eq_ignore_ascii_case("func_detail") {
            format!("func_detail {id} sits in the hole, and detail brushes do not seal the map.")
        } else {
            format!("{class} {id} sits in the hole, and brush entities do not seal the map.")
        };
        notes.push(note);
    }
    notes
}

/// The world brushes that seal the map: not displacements, and not made only of tool
/// materials that let the leak through.
fn sealing_brushes(vmf: &Vmf) -> Vec<SealingBrush> {
    let Some(world) = vmf.world() else {
        return Vec::new();
    };
    world
        .solids()
        .filter(|solid| !is_displacement(solid) && unsealing_tool(solid).is_none())
        .filter_map(|solid| {
            let planes: Vec<Plane> = solid
                .sides()
                .filter_map(|side| Plane::from_points(side.plane))
                .collect();
            let bounds = faces_bounds(&solid_faces(solid));
            (planes.len() >= 4 && !bounds.is_empty()).then(|| SealingBrush {
                id: solid.id().unwrap_or(0),
                planes,
                bounds,
            })
        })
        .collect()
}

fn is_displacement(solid: &Solid) -> bool {
    solid.sides().any(|side| side.dispinfo().is_some())
}

/// The tool material a brush is made of when every face uses one that does not seal.
fn unsealing_tool(solid: &Solid) -> Option<String> {
    let mut found = None;
    for side in solid.sides() {
        let name = side.material.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
        if !UNSEALING_TOOLS.contains(&name.as_str()) {
            return None;
        }
        found.get_or_insert_with(|| side.material.to_ascii_lowercase());
    }
    found
}

/// How many of 26 rays from a point, along the axes and the diagonals between them, get
/// past every sealing brush. Inside a room few do, even through a missing wall; in the
/// void outside the map, at least those that face away from it do. A point inside a brush
/// lets none escape.
fn escaped_rays(point: DVec3, brushes: &[SealingBrush]) -> usize {
    ray_directions()
        .iter()
        .filter(|direction| !brushes.iter().any(|brush| ray_meets(point, **direction, brush)))
        .count()
}

/// The 26 directions from the middle of a cube to its faces, edges and corners.
fn ray_directions() -> Vec<DVec3> {
    const STEPS: [f64; 3] = [-1.0, 0.0, 1.0];
    STEPS
        .into_iter()
        .flat_map(|x| {
            STEPS
                .into_iter()
                .flat_map(move |y| STEPS.into_iter().map(move |z| DVec3::new(x, y, z)))
        })
        .filter(|direction| *direction != DVec3::ZERO)
        .map(DVec3::normalize)
        .collect()
}

/// Whether a ray meets a convex brush, counting an origin inside it or on its faces.
fn ray_meets(origin: DVec3, direction: DVec3, brush: &SealingBrush) -> bool {
    let (mut enter, mut exit) = (0.0_f64, f64::INFINITY);
    for axis in 0..3 {
        let (low, high) = (brush.bounds.min[axis] - ON_FACE, brush.bounds.max[axis] + ON_FACE);
        let (start, step) = (origin[axis], direction[axis]);
        if step.abs() < 1e-12 {
            if start < low || start > high {
                return false;
            }
            continue;
        }
        let (near, far) = ((low - start) / step, (high - start) / step);
        enter = enter.max(near.min(far));
        exit = exit.min(near.max(far));
        if enter > exit {
            return false;
        }
    }
    for plane in &brush.planes {
        let facing = plane.normal.dot(direction);
        let distance = plane.distance(origin) - ON_FACE;
        if facing.abs() < 1e-12 {
            if distance > 0.0 {
                return false;
            }
            continue;
        }
        let t = -distance / facing;
        if facing < 0.0 {
            enter = enter.max(t);
        } else {
            exit = exit.min(t);
        }
        if enter > exit {
            return false;
        }
    }
    true
}

/// How far a point is from a box; zero inside it.
fn box_distance(bounds: &Bounds, point: DVec3) -> f64 {
    let outside = (bounds.min - point).max(point - bounds.max).max(DVec3::ZERO);
    outside.length()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box brush in VMF text, with every face using `material`.
    fn block(id: u32, min: DVec3, max: DVec3, material: &str) -> String {
        let (a, b) = (min, max);
        let planes = [
            [(a.x, b.y, b.z), (b.x, b.y, b.z), (b.x, a.y, b.z)],
            [(a.x, a.y, a.z), (b.x, a.y, a.z), (b.x, b.y, a.z)],
            [(a.x, b.y, b.z), (a.x, a.y, b.z), (a.x, a.y, a.z)],
            [(b.x, b.y, a.z), (b.x, a.y, a.z), (b.x, a.y, b.z)],
            [(b.x, b.y, b.z), (a.x, b.y, b.z), (a.x, b.y, a.z)],
            [(b.x, a.y, a.z), (a.x, a.y, a.z), (a.x, a.y, b.z)],
        ];
        let sides: String =
            planes
                .iter()
                .enumerate()
                .map(|(index, [p, q, r])| {
                    format!(
                    "side {{ \"id\" \"{}\" \"plane\" \"({} {} {}) ({} {} {}) ({} {} {})\" \"material\" \"{material}\" \
                     \"uaxis\" \"[1 0 0 0] 0.25\" \"vaxis\" \"[0 -1 0 0] 0.25\" }}\n",
                    id * 10 + index as u32,
                    p.0, p.1, p.2, q.0, q.1, q.2, r.0, r.1, r.2
                )
                })
                .collect();
        format!("solid {{ \"id\" \"{id}\" {sides} }}\n")
    }

    /// A 512-unit room of six 16-unit walls around the origin, with the +x wall made of
    /// `east_material` and an `info_player_start` at `start`.
    fn room(east_material: &str, start: DVec3) -> Vmf {
        room_with(east_material, start, "")
    }

    /// Like [`room`], with more world brushes in VMF text.
    fn room_with(east_material: &str, start: DVec3, more: &str) -> Vmf {
        let (inner, outer) = (256.0, 272.0);
        let walls = [
            block(
                1,
                DVec3::new(-outer, -outer, -outer),
                DVec3::new(outer, outer, -inner),
                "dev/dev_blendmeasure",
            ),
            block(
                2,
                DVec3::new(-outer, -outer, inner),
                DVec3::new(outer, outer, outer),
                "dev/dev_blendmeasure",
            ),
            block(
                3,
                DVec3::new(-outer, -outer, -inner),
                DVec3::new(-inner, outer, inner),
                "dev/dev_blendmeasure",
            ),
            block(
                4,
                DVec3::new(inner, -outer, -inner),
                DVec3::new(outer, outer, inner),
                east_material,
            ),
            block(
                5,
                DVec3::new(-inner, -outer, -inner),
                DVec3::new(inner, -inner, inner),
                "dev/dev_blendmeasure",
            ),
            block(
                6,
                DVec3::new(-inner, inner, -inner),
                DVec3::new(inner, outer, inner),
                "dev/dev_blendmeasure",
            ),
        ];
        let text = format!(
            "world {{ \"id\" \"1\" \"classname\" \"worldspawn\" {} }}\n\
             entity {{ \"id\" \"7\" \"classname\" \"info_player_start\" \"targetname\" \"spawn\" \"origin\" \"{} {} {}\" }}\n",
            walls.concat() + more,
            start.x,
            start.y,
            start.z
        );
        Vmf::parse(&text).unwrap()
    }

    /// The line VBSP would write for a leak through the +x wall: from the void in to the
    /// entity.
    fn line_out_east(start: DVec3) -> Vec<DVec3> {
        vec![DVec3::new(600.0, 0.0, 0.0), DVec3::new(264.0, 0.0, 0.0), start]
    }

    #[test]
    fn turns_the_line_to_run_from_the_entity_and_finds_it() {
        let start = DVec3::new(-64.0, 32.0, 0.0);
        let leak = Leak::new(line_out_east(start), &room("tools/toolsclip", start));
        assert_eq!(leak.points[0], start);
        let source = leak.source.as_ref().unwrap();
        assert_eq!(source.entity, 7);
        assert_eq!(source.label(), "info_player_start 7 \"spawn\"");
        assert!(source.enclosed);
    }

    #[test]
    fn finds_the_hole_where_a_clip_brush_stands_in_for_a_wall() {
        let start = DVec3::new(-64.0, 0.0, 0.0);
        let leak = Leak::new(line_out_east(start), &room("tools/toolsclip", start));
        let hole = leak.hole.as_ref().expect("a hole");
        assert!((hole.point.x - 256.0).abs() < 32.0, "hole at {:?}", hole.point);
        assert!(!hole.around.contains(&4));
        assert!(hole
            .notes
            .iter()
            .any(|note| note.contains("Brush 4") && note.contains("toolsclip")));
    }

    #[test]
    fn finds_a_gap_that_opens_into_a_pocket_between_two_wings() {
        let start = DVec3::new(-64.0, 0.0, 0.0);
        let (inner, outer) = (256.0, 272.0);
        let gap = 16.0;
        let wall = "dev/dev_blendmeasure";
        let more = [
            block(
                10,
                DVec3::new(inner, -outer, -inner),
                DVec3::new(outer, -gap, inner),
                wall,
            ),
            block(
                11,
                DVec3::new(inner, gap, -inner),
                DVec3::new(outer, outer, inner),
                wall,
            ),
            block(
                12,
                DVec3::new(outer, 64.0, -1024.0),
                DVec3::new(1024.0, 1024.0, 1024.0),
                wall,
            ),
        ]
        .concat();
        let vmf = room_with("tools/toolsclip", start, &more);
        let points = vec![
            DVec3::new(400.0, -1200.0, 0.0),
            DVec3::new(400.0, 0.0, 0.0),
            DVec3::new(264.0, 0.0, 0.0),
            start,
        ];
        let leak = Leak::new(points, &vmf);
        let hole = leak.hole.as_ref().expect("a hole");
        assert_eq!(hole.segment, 1, "hole at {:?}", hole.point);
        assert!(hole.point.x < 320.0, "hole at {:?}", hole.point);
        assert!(hole.around.contains(&10) && hole.around.contains(&11));
    }

    #[test]
    fn says_when_the_entity_is_outside_the_map() {
        let start = DVec3::new(900.0, 0.0, 0.0);
        let points = vec![DVec3::new(2000.0, 0.0, 0.0), start];
        let leak = Leak::new(points, &room("dev/dev_blendmeasure", start));
        assert!(!leak.source.as_ref().unwrap().enclosed);
        assert!(leak.hole.is_none());
        assert!(leak.summary().contains("outside the map"));
    }

    #[test]
    fn is_stale_after_changes_or_an_older_file() {
        let start = DVec3::new(-64.0, 0.0, 0.0);
        let mut leak = Leak::new(line_out_east(start), &room("tools/toolsclip", start));
        leak.changes = Some(3);
        assert!(!leak.stale(3));
        assert!(leak.stale(4));
        leak.changes = None;
        leak.older_than_map = true;
        assert!(leak.stale(0));
    }

    #[test]
    fn walks_out_along_the_line() {
        let start = DVec3::new(-64.0, 0.0, 0.0);
        let leak = Leak::new(line_out_east(start), &room("tools/toolsclip", start));
        assert_eq!(leak.direction_at(0), DVec3::X);
        assert_eq!(leak.direction_at(2), DVec3::X);
    }
}
