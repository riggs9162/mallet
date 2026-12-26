//! How many of the map's lights share a place, counted as the lighting preview sorts them.

use glam::DVec3;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::light::Falloff;

/// The most cells the lighting preview's grid has along an axis, and how small its cells
/// can get.
const MOST_CELLS: f64 = 64.0;
const SMALLEST_CELL: f64 = 64.0;

/// A light as the grid sorts it.
#[derive(Clone, Copy, Debug)]
pub struct Lamp {
    pub origin: DVec3,
    pub reach: f64,
    pub brightness: f64,
    pub falloff: Falloff,
}

/// The map split into cubes, each with how many lights reach it.
pub struct LightGrid {
    pub low: DVec3,
    pub cell: f64,
    pub size: [usize; 3],
    pub counts: Vec<u16>,
    /// The most lights any cell has.
    pub busiest: u16,
}

/// The share of a grid along one axis that a span from `low` to `high` touches, as the
/// first and last cell; `None` when it lies beside the grid.
fn cells_touched(low: f64, high: f64, cell: f64, count: usize) -> Option<(usize, usize)> {
    if high < 0.0 || low > cell * count as f64 {
        return None;
    }
    let number = |at: f64| (at / cell).floor().clamp(0.0, count as f64 - 1.0) as usize;
    Some((number(low), number(high)))
}

impl LightGrid {
    /// Sorts `lamps` into the cells of a map inside `bounds`: a cell counts every light
    /// that reaches its nearest corner brighter than `cutoff`, and at most `cap` of them.
    pub fn new(bounds: &Bounds, lamps: &[Lamp], cutoff: f64, cap: usize) -> Self {
        let (low, high) = if bounds.is_empty() {
            (DVec3::splat(-64.0), DVec3::splat(64.0))
        } else {
            (bounds.min - DVec3::splat(8.0), bounds.max + DVec3::splat(8.0))
        };
        let extent = (high - low).max(DVec3::ONE);
        let cell = (extent.max_element() / MOST_CELLS).max(SMALLEST_CELL);
        let size = (extent / cell).ceil().clamp(DVec3::ONE, DVec3::splat(MOST_CELLS));
        let size = size.to_array().map(|side| side as usize);
        let mut grid = Self {
            low,
            cell,
            size,
            counts: vec![0; size[0] * size[1] * size[2]],
            busiest: 0,
        };
        for lamp in lamps {
            let span = |axis: usize| {
                let middle = lamp.origin[axis] - low[axis];
                cells_touched(middle - lamp.reach, middle + lamp.reach, cell, size[axis])
            };
            let (Some(x), Some(y), Some(z)) = (span(0), span(1), span(2)) else {
                continue;
            };
            for index in (z.0..=z.1)
                .flat_map(|z| (y.0..=y.1).map(move |y| (y, z)))
                .flat_map(|(y, z)| (x.0..=x.1).map(move |x| [x, y, z]))
            {
                let bounds = grid.cell_bounds(index);
                let distance = lamp.origin.distance(lamp.origin.clamp(bounds.min, bounds.max));
                if distance <= lamp.reach && lamp.brightness * lamp.falloff.at(distance) >= cutoff {
                    let at = grid.at(index);
                    grid.counts[at] = (grid.counts[at] + 1).min(cap as u16);
                }
            }
        }
        grid.busiest = grid.counts.iter().copied().max().unwrap_or(0);
        grid
    }

    fn at(&self, [x, y, z]: [usize; 3]) -> usize {
        x + self.size[0] * (y + self.size[1] * z)
    }

    pub fn cell_bounds(&self, index: [usize; 3]) -> Bounds {
        let min = self.low + DVec3::from_array(index.map(|number| number as f64)) * self.cell;
        Bounds {
            min,
            max: min + DVec3::splat(self.cell),
        }
    }

    pub fn count(&self, index: [usize; 3]) -> u16 {
        self.counts[self.at(index)]
    }

    /// The cell a point is in; `None` outside the grid.
    pub fn cell_of(&self, point: DVec3) -> Option<[usize; 3]> {
        let place = ((point - self.low) / self.cell).floor();
        let inside = |axis: usize| place[axis] >= 0.0 && place[axis] < self.size[axis] as f64;
        (inside(0) && inside(1) && inside(2)).then(|| place.to_array().map(|number| number as usize))
    }

    /// The most lights any cell of each column along axis `depth` has, with the column's
    /// first cell.
    pub fn columns(&self, depth: usize) -> Vec<([usize; 3], u16)> {
        let [across, down] = match depth {
            0 => [1, 2],
            1 => [0, 2],
            _ => [0, 1],
        };
        let mut columns = Vec::with_capacity(self.size[across] * self.size[down]);
        for b in 0..self.size[down] {
            for a in 0..self.size[across] {
                let mut index = [0; 3];
                (index[across], index[down]) = (a, b);
                let most = (0..self.size[depth]).map(|step| {
                    let mut index = index;
                    index[depth] = step;
                    self.count(index)
                });
                columns.push((index, most.max().unwrap_or(0)));
            }
        }
        columns
    }
}

#[cfg(test)]
mod tests {
    use mallet_vmf::light::QUADRATIC;

    use super::*;

    fn lamp(origin: DVec3, reach: f64) -> Lamp {
        Lamp {
            origin,
            reach,
            brightness: 1e9,
            falloff: QUADRATIC,
        }
    }

    fn room() -> Bounds {
        Bounds {
            min: DVec3::splat(8.0),
            max: DVec3::splat(248.0),
        }
    }

    #[test]
    fn debug_lights_are_counted_where_they_reach() {
        let lamps = [lamp(DVec3::splat(32.0), 16.0), lamp(DVec3::splat(32.0), 60.0)];
        let grid = LightGrid::new(&room(), &lamps, 0.004, 64);
        assert_eq!((grid.size, grid.cell), ([4; 3], 64.0));
        assert_eq!(grid.count([0, 0, 0]), 2);
        assert_eq!(grid.count([1, 0, 0]), 1);
        assert_eq!(grid.count([1, 1, 1]), 1, "its near corner is 55.4 units away");
        assert_eq!(grid.count([2, 0, 0]), 0);
        assert_eq!(grid.busiest, 2);
    }

    #[test]
    fn debug_a_cell_counts_no_more_lights_than_the_preview_adds_up() {
        let lamps = [lamp(DVec3::splat(32.0), 16.0); 5];
        assert_eq!(LightGrid::new(&room(), &lamps, 0.004, 3).busiest, 3);
    }

    #[test]
    fn debug_dim_and_distant_lights_are_not_counted() {
        let dim = Lamp {
            brightness: 1.0,
            ..lamp(DVec3::splat(32.0), 200.0)
        };
        let grid = LightGrid::new(&room(), &[dim, lamp(DVec3::splat(900.0), 50.0)], 0.004, 64);
        assert_eq!(grid.count([0, 0, 0]), 1);
        assert_eq!(grid.count([3, 3, 3]), 0);
    }

    #[test]
    fn debug_columns_take_the_busiest_cell_along_the_view() {
        let lamps = [lamp(DVec3::new(32.0, 96.0, 160.0), 8.0)];
        let grid = LightGrid::new(&room(), &lamps, 0.004, 64);
        for (depth, column) in [(0, [0, 1, 2]), (1, [0, 0, 2]), (2, [0, 1, 0])] {
            let lit: Vec<_> = grid.columns(depth).into_iter().filter(|(_, count)| *count > 0).collect();
            assert_eq!(lit, [(column, 1)]);
        }
    }

    #[test]
    fn debug_points_find_their_cell() {
        let grid = LightGrid::new(&room(), &[], 0.004, 64);
        assert_eq!(grid.cell_of(DVec3::new(1.0, 65.0, 255.0)), Some([0, 1, 3]));
        assert_eq!(grid.cell_of(DVec3::splat(-1.0)), None);
    }
}
