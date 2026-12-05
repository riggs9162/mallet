//! Ambient occlusion for Propper's atlas: how much of the sky each point of a model sees
//! past the model itself, which darkens its creases and corners.
//!
//! Rays are cast from each point over the half of space its face looks into, further
//! ones counting for less, against a tree of boxes around the model's triangles.

use glam::Vec3;

/// The most triangles a leaf of the tree holds.
const LEAF_TRIANGLES: usize = 4;

/// How far along its face's normal a ray starts, in units, so it does not hit the face
/// it leaves.
const LIFT: f32 = 0.05;

/// A box around some of a model's triangles, with the two boxes inside it or, for a
/// leaf, its triangles.
struct Node {
    min: Vec3,
    max: Vec3,
    /// A leaf's first triangle and how many it has; otherwise the second of the node's
    /// children, the first following the node itself, and zero.
    start: u32,
    count: u32,
}

/// A model's triangles in a tree of boxes, to cast rays against.
pub(super) struct Tree {
    nodes: Vec<Node>,
    triangles: Vec<[Vec3; 3]>,
}

impl Tree {
    pub(super) fn new(mut triangles: Vec<[Vec3; 3]>) -> Self {
        let mut nodes = Vec::new();
        if !triangles.is_empty() {
            let count = triangles.len();
            split(&mut nodes, &mut triangles, 0, count);
        }
        Self { nodes, triangles }
    }

    /// How far along a ray, up to `reach`, it first meets the model; `None` when it gets
    /// that far untouched. `direction` is one unit long.
    fn hit(&self, origin: Vec3, direction: Vec3, reach: f32) -> Option<f32> {
        let inverse = direction.recip();
        let mut nearest = reach;
        let mut found = false;
        let mut stack = [0u32; 64];
        let mut depth = 0;
        if self.nodes.is_empty() {
            return None;
        }
        stack[0] = 0;
        depth += 1;
        while depth > 0 {
            depth -= 1;
            let index = stack[depth] as usize;
            let node = &self.nodes[index];
            let near = (node.min - origin) * inverse;
            let far = (node.max - origin) * inverse;
            let enter = near.min(far).max_element().max(0.0);
            let leave = near.max(far).min_element().min(nearest);
            if enter > leave {
                continue;
            }
            if node.count > 0 {
                let first = node.start as usize;
                for [a, b, c] in &self.triangles[first..first + node.count as usize] {
                    if let Some(distance) = ray_triangle(origin, direction, *a, *b, *c).filter(|distance| *distance < nearest) {
                        nearest = distance;
                        found = true;
                    }
                }
            } else if depth + 2 <= stack.len() {
                stack[depth] = index as u32 + 1;
                stack[depth + 1] = node.start;
                depth += 2;
            }
        }
        found.then_some(nearest)
    }

    /// How open a point is, from 0 for shut in to 1 for open sky: the share of `samples`
    /// rays over the half of space around `normal` that get `radius` far, with nearer
    /// hits counting for more. `seed` turns the rays, so neighbouring points differ.
    pub(super) fn openness(&self, point: Vec3, normal: Vec3, samples: u32, radius: f32, seed: u32) -> f32 {
        let (across, up) = normal.any_orthonormal_pair();
        let origin = point + normal * LIFT;
        let turn = hash(seed) * std::f32::consts::TAU;
        let rings = (samples as f32).sqrt().ceil().max(1.0) as u32;
        let mut shut = 0.0;
        let mut cast = 0.0;
        for ring in 0..rings {
            for spoke in 0..rings {
                let number = ring * rings + spoke;
                let out = ((ring as f32 + hash(seed ^ number.wrapping_mul(0x9E37_79B9))) / rings as f32).sqrt();
                let around = turn + (spoke as f32 + hash(seed.wrapping_add(number))) / rings as f32 * std::f32::consts::TAU;
                let height = (1.0 - out * out).max(0.0).sqrt();
                let direction = across * (out * around.cos()) + up * (out * around.sin()) + normal * height;
                if let Some(distance) = self.hit(origin, direction, radius) {
                    shut += 1.0 - distance / radius;
                }
                cast += 1.0;
            }
        }
        1.0 - shut / cast
    }
}

/// Builds the node around `count` triangles from `first` and the nodes inside it, cutting
/// the triangles in two halves along the longest side of the box around their middles.
fn split(nodes: &mut Vec<Node>, triangles: &mut [[Vec3; 3]], first: usize, count: usize) {
    let own = &mut triangles[first..first + count];
    let corners = || own.iter().flatten().copied();
    let (min, max) = (corners().fold(Vec3::INFINITY, Vec3::min), corners().fold(Vec3::NEG_INFINITY, Vec3::max));
    let index = nodes.len();
    nodes.push(Node {
        min,
        max,
        start: first as u32,
        count: count as u32,
    });
    if count <= LEAF_TRIANGLES {
        return;
    }
    let middle = |triangle: &[Vec3; 3]| (triangle[0] + triangle[1] + triangle[2]) / 3.0;
    let low = own.iter().map(middle).fold(Vec3::INFINITY, Vec3::min);
    let high = own.iter().map(middle).fold(Vec3::NEG_INFINITY, Vec3::max);
    let size = high - low;
    let axis = if size.x >= size.y && size.x >= size.z {
        0
    } else if size.y >= size.z {
        1
    } else {
        2
    };
    let half = count / 2;
    own.select_nth_unstable_by(half, |a, b| middle(a)[axis].total_cmp(&middle(b)[axis]));
    split(nodes, triangles, first, half);
    nodes[index].start = nodes.len() as u32;
    nodes[index].count = 0;
    split(nodes, triangles, first + half, count - half);
}

/// How far along a ray it meets a triangle, from either side.
fn ray_triangle(origin: Vec3, direction: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (first, second) = (b - a, c - a);
    let across = direction.cross(second);
    let facing = first.dot(across);
    if facing.abs() < 1e-9 {
        return None;
    }
    let from = origin - a;
    let u = from.dot(across) / facing;
    let along = from.cross(first);
    let v = direction.dot(along) / facing;
    if u < 0.0 || v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = second.dot(along) / facing;
    (distance > 0.0).then_some(distance)
}

/// A number from 0 up to 1 that looks random and is always the same for `seed`.
fn hash(seed: u32) -> f32 {
    let mut value = seed.wrapping_add(0x9E37_79B9);
    value = (value ^ (value >> 16)).wrapping_mul(0x85EB_CA6B);
    value = (value ^ (value >> 13)).wrapping_mul(0xC2B2_AE35);
    value ^= value >> 16;
    (value >> 8) as f32 / (1u32 << 24) as f32
}
