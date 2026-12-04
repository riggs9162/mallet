//! Tools that work on many displacements at once as one stretch of terrain: smoothing
//! the whole of it, and blending textures in by how steep or how high it is.

use std::collections::{HashMap, HashSet};

use glam::DVec3;

use super::{sew, weld_key, FourWayBlend, Patch};

/// Smooths the patches as one surface, `iterations` times: each vertex moves towards the
/// average of the vertices around it by `strength`, from 0 to 1, along its face's
/// normal, as the Smooth paint effect does under the brush. Vertices on an edge two
/// patches share count the vertices of both. Vertices on the outer edge of the
/// selection stay where they are, so the terrain keeps meeting the walls around it. The
/// patches are sewn afterwards. Returns the indices of the patches that changed.
pub fn relax(patches: &mut [Patch], strength: f64, iterations: usize) -> Vec<usize> {
    let strength = strength.clamp(0.0, 1.0);
    if patches.is_empty() || strength <= 0.0 || iterations == 0 {
        return Vec::new();
    }
    let locked = locked_vertices(patches);
    let before: Vec<Vec<DVec3>> = patches.iter().map(|patch| patch.surface.positions.clone()).collect();
    for _ in 0..iterations {
        let mut shared: HashMap<[i64; 3], (DVec3, f64)> = HashMap::new();
        let local: Vec<Vec<(DVec3, f64)>> = patches.iter().map(neighbour_sums).collect();
        for (patch, sums) in patches.iter().zip(&local) {
            let size = patch.surface.size;
            for (vertex, sum) in sums.iter().enumerate() {
                let (row, column) = (vertex / size, vertex % size);
                if row == 0 || column == 0 || row == size - 1 || column == size - 1 {
                    let entry = shared.entry(weld_key(patch.surface.flat[vertex])).or_default();
                    entry.0 += sum.0;
                    entry.1 += sum.1;
                }
            }
        }
        for (index, patch) in patches.iter_mut().enumerate() {
            let surface = patch.surface.clone();
            let size = surface.size;
            for (vertex, &(sum, count)) in local[index].iter().enumerate() {
                if locked[index].contains(&vertex) {
                    continue;
                }
                let (row, column) = (vertex / size, vertex % size);
                let border = row == 0 || column == 0 || row == size - 1 || column == size - 1;
                let (sum, count) = if border {
                    shared.get(&weld_key(surface.flat[vertex])).copied().unwrap_or((sum, count))
                } else {
                    (sum, count)
                };
                if count <= 0.0 {
                    continue;
                }
                let position = surface.positions[vertex];
                let shift = (sum / count - position).dot(surface.normal) * strength;
                patch
                    .displacement
                    .move_vertex(&surface, vertex, position + surface.normal * shift);
            }
            patch.refresh();
        }
    }
    sew(patches);
    patches
        .iter()
        .zip(&before)
        .enumerate()
        .filter(|(_, (patch, old))| {
            patch
                .surface
                .positions
                .iter()
                .zip(old.iter())
                .any(|(new, old)| new.distance_squared(*old) > 1e-12)
        })
        .map(|(index, _)| index)
        .collect()
}

/// The sum of the positions of the up to eight vertices around each vertex of a patch,
/// with how many there are.
fn neighbour_sums(patch: &Patch) -> Vec<(DVec3, f64)> {
    let surface = &patch.surface;
    let size = surface.size;
    let mut sums = Vec::with_capacity(size * size);
    for row in 0..size {
        for column in 0..size {
            let mut sum = DVec3::ZERO;
            let mut count = 0.0;
            for next_row in row.saturating_sub(1)..=(row + 1).min(size - 1) {
                for next_column in column.saturating_sub(1)..=(column + 1).min(size - 1) {
                    if (next_row, next_column) != (row, column) {
                        sum += surface.positions[next_row * size + next_column];
                        count += 1.0;
                    }
                }
            }
            sums.push((sum, count));
        }
    }
    sums
}

/// For each patch, the vertices on its edges that no other patch shares: the outer edge
/// of the selection, which smoothing leaves in place.
fn locked_vertices(patches: &[Patch]) -> Vec<HashSet<usize>> {
    let edge_key = |patch: &Patch, edge: usize| {
        let from = weld_key(patch.surface.corners[edge]);
        let to = weld_key(patch.surface.corners[(edge + 1) % 4]);
        if from <= to {
            (from, to)
        } else {
            (to, from)
        }
    };
    let mut users: HashMap<([i64; 3], [i64; 3]), usize> = HashMap::new();
    for patch in patches {
        for edge in 0..4 {
            *users.entry(edge_key(patch, edge)).or_default() += 1;
        }
    }
    patches
        .iter()
        .map(|patch| {
            (0..4)
                .filter(|edge| users.get(&edge_key(patch, *edge)).copied().unwrap_or(0) < 2)
                .flat_map(|edge| patch.surface.edge_vertices(edge))
                .collect()
        })
        .collect()
}

/// What a [`BlendRule`] measures at each vertex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMeasure {
    /// How steep the surface is there, in degrees from level ground.
    Slope,
    /// How high the vertex is, in world units.
    Height,
}

/// The texture a [`BlendRule`] paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendTarget {
    /// The alpha of a two-texture blend material: towards its second texture, or back
    /// towards its first.
    Alpha {
        /// Paint the second texture; otherwise the first.
        second: bool,
    },
    /// One texture of a four-texture blend material such as `Lightmapped_4WayBlend`, from
    /// 0 to 3.
    FourWay(usize),
}

/// Paints a texture on displacements where they are steep, or high, enough.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlendRule {
    /// What is measured at each vertex.
    pub measure: BlendMeasure,
    /// Below this the texture is not painted at all.
    pub from: f64,
    /// From this on the texture is painted at full strength; in between it fades in
    /// smoothly. When `to` is below `from`, the texture is painted below instead.
    pub to: f64,
    /// The texture painted.
    pub target: BlendTarget,
    /// How much of the texture full strength paints, from 0 to 1.
    pub strength: f64,
}

impl BlendRule {
    /// How strongly the rule paints a vertex at this position with this normal, from 0
    /// to 1.
    pub fn weight(&self, position: DVec3, normal: DVec3) -> f64 {
        let value = match self.measure {
            BlendMeasure::Slope => normal.normalize_or(DVec3::Z).z.clamp(-1.0, 1.0).acos().to_degrees(),
            BlendMeasure::Height => position.z,
        };
        let range = self.to - self.from;
        let along = if range.abs() < 1e-9 {
            f64::from(u8::from(value >= self.from))
        } else {
            ((value - self.from) / range).clamp(0.0, 1.0)
        };
        along * along * (3.0 - 2.0 * along) * self.strength.clamp(0.0, 1.0)
    }
}

/// Paints `rule`'s texture on every vertex of the patches by how strongly the rule holds
/// there, mixing it into what was painted before, so rules can be layered: rock on the
/// slopes, then snow on the peaks. A vertex two patches share takes the average of what
/// the rule gives it in each, so no line shows along their seam. Returns the indices of
/// the patches that changed.
pub fn blend_by_rule(patches: &mut [Patch], rule: &BlendRule) -> Vec<usize> {
    let own: Vec<Vec<f64>> = patches
        .iter()
        .map(|patch| {
            let surface = &patch.surface;
            surface
                .positions
                .iter()
                .zip(&surface.normals)
                .map(|(position, normal)| rule.weight(*position, *normal))
                .collect()
        })
        .collect();
    let mut shared: HashMap<[i64; 3], (f64, f64)> = HashMap::new();
    for (patch, weights) in patches.iter().zip(&own) {
        for (position, weight) in patch.surface.positions.iter().zip(weights) {
            let entry = shared.entry(weld_key(*position)).or_default();
            entry.0 += weight;
            entry.1 += 1.0;
        }
    }
    let mut changed = Vec::new();
    for (index, patch) in patches.iter_mut().enumerate() {
        let weights: Vec<f64> = patch
            .surface
            .positions
            .iter()
            .zip(&own[index])
            .map(|(position, weight)| {
                shared
                    .get(&weld_key(*position))
                    .map_or(*weight, |(sum, count)| sum / count)
            })
            .collect();
        if weights.iter().all(|weight| *weight <= 0.0) {
            continue;
        }
        let displacement = &mut patch.displacement;
        match rule.target {
            BlendTarget::Alpha { second } => {
                let goal = if second { 255.0 } else { 0.0 };
                for (alpha, weight) in displacement.alphas.iter_mut().zip(&weights) {
                    *alpha += (goal - *alpha) * weight;
                }
            }
            BlendTarget::FourWay(texture) => {
                let count = displacement.alphas.len();
                let blend = displacement.multiblend.get_or_insert_with(|| FourWayBlend::new(count));
                for (mix, weight) in blend.weights.iter_mut().zip(&weights) {
                    for (slot, value) in mix.iter_mut().enumerate() {
                        let goal = if slot == texture.min(3) { 1.0 } else { 0.0 };
                        *value += (goal - *value) * weight;
                    }
                }
            }
        }
        patch.refresh();
        changed.push(index);
    }
    changed
}
