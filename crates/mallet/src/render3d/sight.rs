//! Which lights can reach the props in each cell of the lighting preview's light grid.
//!
//! A prop has no luxels, so every pixel of it adds up the lights its cell lists. On a
//! street of a city that is every lamp within reach, most of them behind buildings: they
//! cost as much as the rest and give no light, or shine through the walls when they have
//! no shadow map. A worker thread sends rays from each light to points in and around the
//! props of each cell, and a cell's props then add up only the lights that reach one of
//! those points. The grid's cells are large, so each is cut into parts that are looked at
//! one by one: what reaches the props on one side of a house is not added up on the other.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use glam::Vec3;

use super::bounce::{parallel, Kind, Tracer, Triangle};

/// How far around a prop's box light is looked for, in units, so a prop that lies flat
/// on a wall has points in front of the wall.
const AROUND: f32 = 2.0;

/// The longest side, in units, of a piece of a prop's box that gets its own set of
/// points.
const PIECE: f32 = 128.0;

/// The spacing, in units, of the lattice points are counted on: two that round to the
/// same place on it count as one.
const APART: f32 = 16.0;

/// The most points one part of a cell sends rays to, unless it holds more pieces of
/// props than that: the middle of every piece is kept, and the other points are thinned
/// out evenly to fill what is left.
const MOST_POINTS: usize = 96;

/// How near a ray's ends a triangle is left out, in units: the surface a light or a prop
/// sits on.
const MARGIN: f32 = 1.0;

/// The longest side, in units, a part of a cell is meant to have.
const PART: f32 = 160.0;

/// The most parts a cell is cut into along each axis.
const MOST_PARTS: u32 = 4;

/// The lighting preview's light grid, and how its cells are cut into parts for the sight
/// of its lights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SightGrid {
    pub origin: Vec3,
    pub cell: f32,
    pub size: [u32; 3],
    /// The parts each cell is cut into along each axis.
    pub parts: u32,
}

impl SightGrid {
    /// The grid with cells of `cell` units, each cut into parts no longer than [`PART`]
    /// where [`MOST_PARTS`] allows.
    pub(super) fn new(origin: Vec3, cell: f32, size: [u32; 3]) -> Self {
        Self {
            origin,
            cell,
            size,
            parts: ((cell / PART).ceil() as u32).clamp(1, MOST_PARTS),
        }
    }

    /// The length of a part's sides.
    fn part(&self) -> f32 {
        self.cell / self.parts as f32
    }

    /// The part a point is in along each axis, counted across the whole grid and kept
    /// inside it.
    fn part_of(&self, point: Vec3) -> [u32; 3] {
        let at = ((point - self.origin) / self.part()).floor();
        [0, 1, 2].map(|axis| (at[axis].max(0.0) as u32).min((self.size[axis] * self.parts).saturating_sub(1)))
    }

    /// A part's number among all the grid's parts.
    fn number(&self, [x, y, z]: [u32; 3]) -> u32 {
        let across = [self.size[0] * self.parts, self.size[1] * self.parts];
        x + across[0] * (y + across[1] * z)
    }

    /// The corner of a part with the lowest coordinates.
    fn corner(&self, part: [u32; 3]) -> Vec3 {
        self.origin + Vec3::from(part.map(|at| at as f32)) * self.part()
    }

    /// The cell a part belongs to, by the cell's number among the grid's cells, and the
    /// part's number among the parts of that cell.
    pub(super) fn cell_of(&self, part: u32) -> (u32, u32) {
        let across = [self.size[0] * self.parts, self.size[1] * self.parts];
        let at = [part % across[0], part / across[0] % across[1], part / (across[0] * across[1])];
        let cell = at.map(|side| side / self.parts);
        let within = at.map(|side| side % self.parts);
        (
            cell[0] + self.size[0] * (cell[1] + self.size[1] * cell[2]),
            within[0] + self.parts * (within[1] + self.parts * within[2]),
        )
    }
}

/// What the worker is given.
pub(super) struct SightInput {
    pub grid: SightGrid,
    /// The corners of the triangles that block light, three to a triangle, in as many
    /// lists as the shadow casters keep them in.
    pub blockers: Vec<Arc<Vec<[f32; 3]>>>,
    /// The box around each prop.
    pub props: Vec<(Vec3, Vec3)>,
    /// Each light's key and where it is, by its number among the preview's lights.
    pub lights: Vec<(u64, Vec3)>,
    /// For each cell, where its lights start in `indices` and how many there are.
    pub cells: Vec<[u32; 2]>,
    pub indices: Vec<u32>,
}

/// Which lights reach the props of each cell, as the worker found it.
pub(super) struct Sight {
    /// The grid the cells are counted in.
    pub grid: SightGrid,
    /// For each cell with a part that was looked at, by the cell's number among the
    /// grid's cells, the keys of the lights the cell listed then, sorted. A light with
    /// another key has not been looked at for that cell: it is new, or the cell did not
    /// list it. It counts as reaching all the cell's props until it has been.
    pub listed: HashMap<u32, Vec<u64>>,
    /// For each part of a cell that holds part of a prop, by the part's number among
    /// all parts, the keys of the cell's lights that reach one of its points, sorted.
    pub parts: HashMap<u32, Vec<u64>>,
}

impl Sight {
    /// Works out which of each cell's lights reach the props in each of its parts.
    /// `None` when `cancel` stopped it early.
    pub(super) fn find(input: SightInput, cancel: &AtomicBool) -> Option<Self> {
        let triangles = input
            .blockers
            .iter()
            .flat_map(|list| list.as_chunks::<3>().0)
            .map(|corners| {
                let corners = corners.map(Vec3::from);
                Triangle {
                    corners,
                    normal: (corners[1] - corners[0]).cross(corners[2] - corners[0]).normalize_or_zero(),
                    face: 0,
                    kind: Kind::Blocker,
                }
            })
            .collect();
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let tracer = Tracer::new(triangles);
        let grid = input.grid;
        let lights_of = |part: u32| {
            let [start, count] = input.cells.get(grid.cell_of(part).0 as usize).copied().unwrap_or_default();
            input.indices.get(start as usize..(start + count) as usize).unwrap_or_default()
        };
        let lit = |part: u32| !lights_of(part).is_empty();
        let cells: Vec<(u32, Vec<Vec3>)> = points_by_part(&grid, &input.props, &lit, cancel).into_iter().collect();
        let found = parallel(cells.len(), cancel, |index| {
            let (cell, points) = &cells[index];
            if cancel.load(Ordering::Relaxed) {
                return (*cell, Vec::new());
            }
            let listed = lights_of(*cell);
            let mut seen: Vec<u64> = listed
                .iter()
                .filter_map(|light| input.lights.get(*light as usize))
                .filter(|(_, origin)| points.iter().any(|point| !tracer.blocked(*origin, *point, MARGIN)))
                .map(|(key, _)| *key)
                .collect();
            seen.sort_unstable();
            seen.dedup();
            (*cell, seen)
        });
        if cancel.load(Ordering::Relaxed) || found.len() != cells.len() {
            return None;
        }
        let mut listed: HashMap<u32, Vec<u64>> = HashMap::new();
        for (part, _) in &cells {
            listed.entry(grid.cell_of(*part).0).or_insert_with(|| {
                let lights = lights_of(*part).iter().filter_map(|light| input.lights.get(*light as usize));
                let mut keys: Vec<u64> = lights.map(|(key, _)| *key).collect();
                keys.sort_unstable();
                keys.dedup();
                keys
            });
        }
        Some(Self {
            grid,
            listed,
            parts: found.into_iter().collect(),
        })
    }
}

/// The points light is looked for at, for each part of a cell that holds part of a prop
/// and that `lit` says has lights to look for: in each piece of each prop's box inside
/// the part, the middle and eight points half way to its corners. A prop blocks no ray,
/// so points inside it stand for its surfaces. A part with more than [`MOST_POINTS`]
/// keeps the middle of every piece, so no prop is left without one, and as many of the
/// others as fit. Stops early once `cancel` is set.
fn points_by_part(
    grid: &SightGrid,
    props: &[(Vec3, Vec3)],
    lit: &dyn Fn(u32) -> bool,
    cancel: &AtomicBool,
) -> HashMap<u32, Vec<Vec3>> {
    let mut parts: HashMap<u32, [Vec<Vec3>; 2]> = HashMap::new();
    for (min, max) in props {
        let (min, max) = (*min - Vec3::splat(AROUND), *max + Vec3::splat(AROUND));
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if !(min.is_finite() && max.is_finite()) {
            continue;
        }
        let (from, to) = (grid.part_of(min), grid.part_of(max));
        for z in from[2]..=to[2] {
            for y in from[1]..=to[1] {
                for x in from[0]..=to[0] {
                    let number = grid.number([x, y, z]);
                    let corner = grid.corner([x, y, z]);
                    let (low, high) = (min.max(corner), max.min(corner + Vec3::splat(grid.part())));
                    if low.cmpgt(high).any() || !lit(number) {
                        continue;
                    }
                    let [middles, others] = parts.entry(number).or_default();
                    let pieces = ((high - low) / PIECE).ceil().max(Vec3::ONE);
                    let step = (high - low) / pieces;
                    for piece_z in 0..pieces.z as u32 {
                        for piece_y in 0..pieces.y as u32 {
                            for piece_x in 0..pieces.x as u32 {
                                let piece = Vec3::new(piece_x as f32, piece_y as f32, piece_z as f32);
                                let middle = low + (piece + Vec3::splat(0.5)) * step;
                                middles.push(middle);
                                for corner in 0..8u32 {
                                    let side = |axis: u32| if corner >> axis & 1 == 0 { -0.25 } else { 0.25 };
                                    others.push(middle + Vec3::new(side(0), side(1), side(2)) * step);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    parts
        .into_iter()
        .map(|(number, [mut points, mut others])| {
            let mut taken = HashSet::new();
            let mut fresh = |point: &Vec3| taken.insert((*point / APART).round().as_ivec3().to_array());
            points.retain(&mut fresh);
            others.retain(&mut fresh);
            let room = MOST_POINTS.saturating_sub(points.len());
            if others.len() > room {
                let every = others.len() as f32 / room.max(1) as f32;
                others = (0..room).map(|index| others[(index as f32 * every) as usize]).collect();
            }
            points.extend(others);
            (number, points)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two triangles of a wall in the plane x = 0, from -200 to 200 along y and z.
    fn wall() -> Vec<[f32; 3]> {
        let corner = |y: f32, z: f32| [0.0, y, z];
        vec![
            corner(-200.0, -200.0),
            corner(200.0, -200.0),
            corner(200.0, 200.0),
            corner(-200.0, -200.0),
            corner(200.0, 200.0),
            corner(-200.0, 200.0),
        ]
    }

    #[test]
    fn a_light_behind_a_wall_does_not_reach_a_prop() {
        let grid = SightGrid {
            origin: Vec3::splat(-512.0),
            cell: 1024.0,
            size: [1, 1, 1],
            parts: 1,
        };
        let input = SightInput {
            grid,
            blockers: vec![Arc::new(wall())],
            props: vec![(Vec3::new(40.0, -16.0, -16.0), Vec3::new(72.0, 16.0, 16.0))],
            lights: vec![
                (1, Vec3::new(-100.0, 0.0, 0.0)),
                (2, Vec3::new(150.0, 0.0, 0.0)),
                (3, Vec3::new(-100.0, 0.0, 900.0)),
            ],
            cells: vec![[0, 3]],
            indices: vec![0, 1, 2],
        };
        let sight = Sight::find(input, &AtomicBool::new(false)).expect("nothing stops it");
        assert_eq!(sight.parts[&0], [2, 3], "the light behind the wall is left out, the one above it is not");
        assert_eq!(sight.listed[&0], [1, 2, 3], "all three were looked at for the cell");
    }

    #[test]
    fn each_part_of_a_cell_has_its_own_lights() {
        let grid = SightGrid::new(Vec3::new(-256.0, -256.0, -256.0), 512.0, [1, 1, 1]);
        assert_eq!(grid.parts, 4);
        let prop = |x: f32| (Vec3::new(x - 8.0, -8.0, -8.0), Vec3::new(x + 8.0, 8.0, 8.0));
        let input = SightInput {
            grid,
            blockers: vec![Arc::new(wall())],
            props: vec![prop(-100.0), prop(100.0)],
            lights: vec![(1, Vec3::new(-200.0, 0.0, 0.0)), (2, Vec3::new(200.0, 0.0, 0.0))],
            cells: vec![[0, 2]],
            indices: vec![0, 1],
        };
        let sight = Sight::find(input, &AtomicBool::new(false)).expect("nothing stops it");
        let part_at = |x: f32| grid.number(grid.part_of(Vec3::new(x, 0.0, 0.0)));
        assert_eq!(sight.parts[&part_at(-100.0)], [1], "left of the wall only the left light reaches");
        assert_eq!(sight.parts[&part_at(100.0)], [2], "right of the wall only the right light reaches");
        assert_eq!(grid.cell_of(part_at(100.0)).0, 0);
        assert_ne!(grid.cell_of(part_at(100.0)).1, grid.cell_of(part_at(-100.0)).1);
    }

    #[test]
    fn only_parts_with_props_and_lights_get_points() {
        let grid = SightGrid {
            origin: Vec3::ZERO,
            cell: 256.0,
            size: [4, 4, 1],
            parts: 1,
        };
        let props = [(Vec3::new(200.0, 10.0, 10.0), Vec3::new(300.0, 40.0, 40.0))];
        let go = AtomicBool::new(false);
        assert_eq!(points_by_part(&grid, &props, &|part| part != 1, &go).len(), 1, "a part without lights is left out");
        assert!(points_by_part(&grid, &props, &|_| true, &AtomicBool::new(true)).is_empty(), "stopped before it began");
        let cells = points_by_part(&grid, &props, &|_| true, &go);
        let mut numbers: Vec<u32> = cells.keys().copied().collect();
        numbers.sort_unstable();
        assert_eq!(numbers, [0, 1], "the box lies in the first two cells along x");
        for points in cells.values() {
            assert!(!points.is_empty() && points.len() <= MOST_POINTS);
            for point in points {
                assert!(point.x > 190.0 && point.x < 310.0 && point.y > 0.0 && point.y < 50.0);
            }
        }
    }

    /// A grid of one cell in one part, and `count` props of 40 units in rows of twenty.
    fn crowd(count: usize) -> (SightGrid, Vec<(Vec3, Vec3)>) {
        let grid = SightGrid {
            origin: Vec3::ZERO,
            cell: 1024.0,
            size: [1, 1, 1],
            parts: 1,
        };
        let props = (0..count)
            .map(|index| {
                let min = Vec3::new((index % 20) as f32 * 48.0, (index / 20) as f32 * 48.0, 0.0);
                (min, min + Vec3::splat(40.0))
            })
            .collect();
        (grid, props)
    }

    #[test]
    fn a_part_with_a_few_props_keeps_no_more_points_than_it_may() {
        let (grid, props) = crowd(30);
        let cells = points_by_part(&grid, &props, &|_| true, &AtomicBool::new(false));
        assert_eq!(cells[&0].len(), MOST_POINTS);
    }

    #[test]
    fn every_prop_in_a_crowded_part_keeps_a_point() {
        let (grid, props) = crowd(400);
        let cells = points_by_part(&grid, &props, &|_| true, &AtomicBool::new(false));
        let points = &cells[&0];
        assert_eq!(points.len(), 400, "one for each prop and no room for more");
        for (min, max) in &props {
            let inside = |point: &Vec3| point.cmpge(*min).all() && point.cmple(*max).all();
            assert!(points.iter().any(inside), "the prop at {min} has no point");
        }
    }
}
