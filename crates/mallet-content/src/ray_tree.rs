//! A model's triangles sorted into a tree of boxes, so finding where a ray meets the model
//! looks at a handful of triangles instead of all of them. A prop can have tens of
//! thousands of triangles, and a sight line or a click asks about every prop it passes.

use std::fmt;
use std::sync::OnceLock;

use glam::DVec3;

use crate::model::{ModelMesh, ModelVertex};

/// The most triangles a leaf of the tree holds.
const LEAF_TRIANGLES: usize = 4;
/// Room on the stack a ray walks the tree with. Every split halves a node's triangles and
/// a model has fewer than 2^32 of them, so the tree is never deeper than 32 levels and the
/// stack never holds more than one node a level and one more.
const STACK: usize = 64;
/// How far a node's box is grown past its triangles, plus [`PAD_SHARE`] of its largest
/// coordinate, so rounding in the box test never drops a triangle the ray meets.
const PAD: f32 = 1.0e-3;
const PAD_SHARE: f32 = 1.0e-5;

/// One box of the tree.
#[derive(Clone, Copy, Debug)]
struct Node {
    min: [f32; 3],
    max: [f32; 3],
    /// A leaf's first triangle, or an inner node's first child; the second follows it.
    first: u32,
    /// A leaf's triangles; 0 for an inner node.
    count: u32,
}

/// A triangle of a model.
#[derive(Clone, Copy, Debug)]
struct Triangle {
    corners: [[f32; 3]; 3],
    /// Which of the model's meshes it is part of.
    mesh: u32,
}

/// The triangles of a model's highest level of detail, leaf by leaf.
#[derive(Clone, Debug)]
struct Tree {
    nodes: Vec<Node>,
    triangles: Vec<Triangle>,
}

impl Tree {
    /// Sorts the triangles of `meshes` over `vertices` into a tree. Triangles that name a
    /// vertex the model lacks are left out.
    fn new(vertices: &[ModelVertex], meshes: &[ModelMesh]) -> Self {
        let corner = |index: u32| vertices.get(index as usize).map(|vertex| vertex.position);
        let mut triangles: Vec<Triangle> = meshes
            .iter()
            .zip(0..)
            .flat_map(|(mesh, number)| mesh.indices.as_chunks::<3>().0.iter().map(move |corners| (*corners, number)))
            .filter_map(|([a, b, c], mesh)| {
                Some(Triangle {
                    corners: [corner(a)?, corner(b)?, corner(c)?],
                    mesh,
                })
            })
            .collect();
        let mut nodes = vec![Node {
            min: [0.0; 3],
            max: [0.0; 3],
            first: 0,
            count: triangles.len() as u32,
        }];
        let mut pending = vec![0usize];
        while let Some(index) = pending.pop() {
            let Node { first, count, .. } = nodes[index];
            let range = first as usize..(first + count) as usize;
            let (min, max) = bounds(triangles[range.clone()].iter().flat_map(|triangle| triangle.corners));
            nodes[index].min = min;
            nodes[index].max = max;
            if range.len() <= LEAF_TRIANGLES {
                continue;
            }
            let (low, high) = bounds(triangles[range.clone()].iter().map(middle));
            let axis = (0..3)
                .max_by(|a, b| (high[*a] - low[*a]).total_cmp(&(high[*b] - low[*b])))
                .unwrap_or(0);
            let half = range.len() / 2;
            triangles[range].select_nth_unstable_by(half, |a, b| middle(a)[axis].total_cmp(&middle(b)[axis]));
            let children = nodes.len() as u32;
            nodes[index].first = children;
            nodes[index].count = 0;
            nodes.push(Node {
                min,
                max,
                first,
                count: half as u32,
            });
            nodes.push(Node {
                min,
                max,
                first: first + half as u32,
                count: count - half as u32,
            });
            pending.push(children as usize);
            pending.push(children as usize + 1);
        }
        for node in &mut nodes {
            let largest = node.min.iter().chain(&node.max).fold(0.0f32, |largest, value| largest.max(value.abs()));
            let pad = PAD + PAD_SHARE * largest;
            node.min = node.min.map(|value| value - pad);
            node.max = node.max.map(|value| value + pad);
        }
        Self { nodes, triangles }
    }

    /// How far along a ray, in lengths of `direction`, it meets a triangle nearer than
    /// `reach`, and which triangle that is: the nearest one, or with `first` the first one
    /// found, which is enough to know that the ray is blocked. A triangle met from behind
    /// counts when `behind` says so of its mesh.
    fn hit(
        &self,
        origin: DVec3,
        direction: DVec3,
        reach: f64,
        first: bool,
        behind: impl Fn(u32) -> bool,
    ) -> Option<(f64, usize)> {
        if self.triangles.is_empty() {
            return None;
        }
        let mut nearest = reach;
        let mut found = None;
        let mut stack = [0u32; STACK];
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let node = &self.nodes[stack[depth] as usize];
            if !crosses(node, origin, direction, nearest) {
                continue;
            }
            if node.count == 0 {
                stack[depth] = node.first;
                stack[depth + 1] = node.first + 1;
                depth += 2;
                continue;
            }
            let leaf = node.first as usize..(node.first + node.count) as usize;
            for index in leaf {
                let [a, b, c] = self.corners(index);
                if let Some(distance) = ray_triangle(origin, direction, a, b, c).filter(|distance| *distance < nearest) {
                    let from_behind = (b - a).cross(c - a).dot(direction) > 0.0;
                    if from_behind && !behind(self.triangles[index].mesh) {
                        continue;
                    }
                    if first {
                        return Some((distance, index));
                    }
                    nearest = distance;
                    found = Some((distance, index));
                }
            }
        }
        found
    }

    /// The corners of the triangle numbered `index`.
    fn corners(&self, index: usize) -> [DVec3; 3] {
        self.triangles[index]
            .corners
            .map(|corner| DVec3::from_array(corner.map(f64::from)))
    }

    /// The unit normal of the triangle numbered `index`, on the side a ray along
    /// `direction` meets it from. `None` for a triangle without an area.
    fn normal_towards(&self, index: usize, direction: DVec3) -> Option<DVec3> {
        let [a, b, c] = self.corners(index);
        let normal = (b - a).cross(c - a).try_normalize()?;
        Some(if normal.dot(direction) > 0.0 { -normal } else { normal })
    }
}

/// The smallest and largest coordinates of `points`.
fn bounds(points: impl Iterator<Item = [f32; 3]>) -> ([f32; 3], [f32; 3]) {
    points.fold(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]), |(min, max), point| {
        (
            std::array::from_fn(|axis| min[axis].min(point[axis])),
            std::array::from_fn(|axis| max[axis].max(point[axis])),
        )
    })
}

/// Three times the middle of a triangle, which sorts triangles as their middles do.
fn middle(triangle: &Triangle) -> [f32; 3] {
    let [a, b, c] = triangle.corners;
    std::array::from_fn(|axis| a[axis] + b[axis] + c[axis])
}

/// Whether a ray passes through a node's box nearer than `reach`.
fn crosses(node: &Node, origin: DVec3, direction: DVec3, reach: f64) -> bool {
    let mut near = 0.0f64;
    let mut far = reach;
    for axis in 0..3 {
        let (low, high) = (f64::from(node.min[axis]), f64::from(node.max[axis]));
        let (start, step) = (origin[axis], direction[axis]);
        if step == 0.0 {
            if start < low || start > high {
                return false;
            }
            continue;
        }
        let (first, second) = ((low - start) / step, (high - start) / step);
        near = near.max(first.min(second));
        far = far.min(first.max(second));
        if near > far {
            return false;
        }
    }
    true
}

/// Möller-Trumbore: distance along a ray to a triangle, hit from either side.
fn ray_triangle(origin: DVec3, direction: DVec3, a: DVec3, b: DVec3, c: DVec3) -> Option<f64> {
    let edge1 = b - a;
    let edge2 = c - a;
    let p = direction.cross(edge2);
    let determinant = edge1.dot(p);
    if determinant.abs() < 1e-12 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let s = origin - a;
    let u = s.dot(p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(edge1);
    let v = direction.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = edge2.dot(q) * inverse;
    (t > 0.0).then_some(t)
}

/// What a model works out about its shape the first time a ray asks and keeps from then
/// on: the tree of its triangles and the box around all its vertices. A copy of a model
/// starts without them, and two models are the same whatever they have worked out.
#[derive(Default)]
pub struct RayCache {
    tree: OnceLock<Tree>,
    extent: OnceLock<([f32; 3], [f32; 3])>,
}

impl RayCache {
    /// How far along a ray, in lengths of `direction`, it first meets a triangle of
    /// `meshes` over `vertices`, nearer than `reach`. The triangles of the materials that
    /// `behind` names count from both sides, the others only from the front.
    pub(crate) fn nearest(
        &self,
        vertices: &[ModelVertex],
        meshes: &[ModelMesh],
        origin: DVec3,
        direction: DVec3,
        reach: f64,
        behind: impl Fn(&str) -> bool,
    ) -> Option<f64> {
        self.tree(vertices, meshes)
            .hit(origin, direction, reach, false, of_mesh(meshes, behind))
            .map(|(distance, _)| distance)
    }

    /// As [`RayCache::nearest`], with the unit normal of the triangle the ray meets, on
    /// the side the ray comes from.
    pub(crate) fn nearest_face(
        &self,
        vertices: &[ModelVertex],
        meshes: &[ModelMesh],
        origin: DVec3,
        direction: DVec3,
        reach: f64,
        behind: impl Fn(&str) -> bool,
    ) -> Option<(f64, DVec3)> {
        let tree = self.tree(vertices, meshes);
        let (distance, triangle) = tree.hit(origin, direction, reach, false, of_mesh(meshes, behind))?;
        Some((distance, tree.normal_towards(triangle, direction)?))
    }

    /// Whether a ray meets any triangle of `meshes` over `vertices` nearer than `reach`,
    /// with `behind` as in [`RayCache::nearest`].
    pub(crate) fn blocked(
        &self,
        vertices: &[ModelVertex],
        meshes: &[ModelMesh],
        origin: DVec3,
        direction: DVec3,
        reach: f64,
        behind: impl Fn(&str) -> bool,
    ) -> bool {
        self.tree(vertices, meshes)
            .hit(origin, direction, reach, true, of_mesh(meshes, behind))
            .is_some()
    }

    /// The smallest and largest coordinates of `vertices`.
    pub(crate) fn extent(&self, vertices: &[ModelVertex]) -> ([f32; 3], [f32; 3]) {
        *self
            .extent
            .get_or_init(|| bounds(vertices.iter().map(|vertex| vertex.position)))
    }

    fn tree(&self, vertices: &[ModelVertex], meshes: &[ModelMesh]) -> &Tree {
        self.tree.get_or_init(|| Tree::new(vertices, meshes))
    }
}

/// `behind`, which is asked of a material, asked of a mesh by its number instead.
fn of_mesh<'a>(meshes: &'a [ModelMesh], behind: impl Fn(&str) -> bool + 'a) -> impl Fn(u32) -> bool + 'a {
    move |mesh| meshes.get(mesh as usize).is_some_and(|mesh| behind(&mesh.material))
}

impl Clone for RayCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for RayCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl fmt::Debug for RayCache {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RayCache")
            .field("tree", &self.tree.get().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A number from 0 up to 1 that looks random and is always the same for `seed`.
    fn noise(seed: u32) -> f32 {
        let mut bits = seed.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
        bits ^= bits >> 16;
        bits = bits.wrapping_mul(0x7FEB_352D);
        bits ^= bits >> 15;
        bits = bits.wrapping_mul(0x846C_A68B);
        bits ^= bits >> 16;
        (bits >> 8) as f32 / (1u32 << 24) as f32
    }

    /// A cloud of small triangles in a 200-unit cube, with a few that name vertices the
    /// model lacks.
    fn cloud(triangles: u32) -> (Vec<ModelVertex>, Vec<ModelMesh>) {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for triangle in 0..triangles {
            let seed = triangle * 12;
            let at: [f32; 3] = std::array::from_fn(|axis| noise(seed + axis as u32) * 200.0 - 100.0);
            for corner in 0..3 {
                let position = std::array::from_fn(|axis| at[axis] + noise(seed + 3 + corner * 3 + axis as u32) * 24.0 - 12.0);
                indices.push(vertices.len() as u32);
                vertices.push(ModelVertex {
                    position,
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.0, 0.0],
                });
            }
        }
        indices.extend([0, 1, u32::MAX]);
        let meshes = indices
            .chunks(300)
            .map(|indices| ModelMesh {
                material: "cloud".to_owned(),
                indices: indices.to_vec(),
            })
            .collect();
        (vertices, meshes)
    }

    /// The nearest hit found by trying every triangle, as models were traced before, those
    /// met from behind included when `behind` is set.
    fn nearest_of_all(
        vertices: &[ModelVertex],
        meshes: &[ModelMesh],
        origin: DVec3,
        direction: DVec3,
        behind: bool,
    ) -> Option<f64> {
        let corner = |index: u32| {
            vertices
                .get(index as usize)
                .map(|vertex| DVec3::from_array(vertex.position.map(f64::from)))
        };
        meshes
            .iter()
            .flat_map(|mesh| mesh.indices.as_chunks::<3>().0)
            .filter_map(|&[a, b, c]| Some([corner(a)?, corner(b)?, corner(c)?]))
            .filter(|[a, b, c]| behind || (*b - *a).cross(*c - *a).dot(direction) <= 0.0)
            .filter_map(|[a, b, c]| ray_triangle(origin, direction, a, b, c))
            .min_by(f64::total_cmp)
    }

    #[test]
    fn the_tree_finds_what_trying_every_triangle_finds() {
        let (vertices, meshes) = cloud(700);
        let cache = RayCache::default();
        let both = |_: &str| true;
        let (mut hits, mut passed) = (0, 0);
        for ray in 0..4000u32 {
            let seed = 100_000 + ray * 6;
            let origin = DVec3::from_array(std::array::from_fn(|axis| f64::from(noise(seed + axis as u32)) * 500.0 - 250.0));
            let toward = DVec3::from_array(std::array::from_fn(|axis| f64::from(noise(seed + 3 + axis as u32)) * 200.0 - 100.0));
            let mut direction = (toward - origin).normalize() * (0.25 + f64::from(noise(seed)) * 3.0);
            if ray % 7 == 0 {
                direction[(ray % 3) as usize] = 0.0;
            }
            let expected = nearest_of_all(&vertices, &meshes, origin, direction, true);
            assert_eq!(cache.nearest(&vertices, &meshes, origin, direction, f64::INFINITY, both), expected);
            hits += usize::from(expected.is_some());
            for reach in [0.5, 40.0, 150.0, 900.0] {
                let within = expected.filter(|distance| *distance < reach);
                assert_eq!(cache.nearest(&vertices, &meshes, origin, direction, reach, both), within);
                assert_eq!(cache.blocked(&vertices, &meshes, origin, direction, reach, both), within.is_some());
            }
            let from_front = nearest_of_all(&vertices, &meshes, origin, direction, false);
            assert_eq!(cache.nearest(&vertices, &meshes, origin, direction, f64::INFINITY, |_| false), from_front);
            passed += usize::from(from_front != expected);
        }
        assert!(hits > 500, "only {hits} rays hit the cloud");
        assert!(passed > 200, "only {passed} rays went through a triangle seen from behind");
    }

    #[test]
    fn a_closed_box_is_met_from_outside_only() {
        let vertices: Vec<ModelVertex> = (0..8)
            .map(|corner| ModelVertex {
                position: std::array::from_fn(|axis| if corner >> axis & 1 == 1 { 16.0 } else { -16.0 }),
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 0.0],
            })
            .collect();
        let sides = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
        let mesh = |material: &str, sides: &[[u32; 4]]| ModelMesh {
            material: material.to_owned(),
            indices: sides.iter().flat_map(|[a, b, c, d]| [*a, *b, *c, *a, *c, *d]).collect(),
        };
        let meshes = vec![mesh("tin", &sides[..1]), mesh("leaf", &sides[1..2]), mesh("tin", &sides[2..])];
        let cache = RayCache::default();
        let leaf = |material: &str| material == "leaf";
        for direction in [DVec3::X, DVec3::NEG_X, DVec3::Y, DVec3::NEG_Y, DVec3::Z, DVec3::NEG_Z] {
            let start = DVec3::new(3.0, 5.0, 7.0) - direction * 50.0;
            let outside = cache.nearest(&vertices, &meshes, start, direction, f64::INFINITY, |_| false);
            assert!(outside.is_some_and(|distance| distance < 50.0), "from outside along {direction}");
            assert!(cache.blocked(&vertices, &meshes, start, direction, f64::INFINITY, |_| false));
            let inside = |behind: &dyn Fn(&str) -> bool| {
                cache.nearest(&vertices, &meshes, DVec3::ZERO, direction, f64::INFINITY, behind)
            };
            assert_eq!(inside(&|_| false), None, "from inside along {direction}");
            assert_eq!(inside(&|_| true), Some(16.0));
            assert_eq!(inside(&leaf), (direction == DVec3::X).then_some(16.0));
            assert_eq!(
                cache.blocked(&vertices, &meshes, DVec3::ZERO, direction, f64::INFINITY, leaf),
                direction == DVec3::X
            );
        }
    }

    #[test]
    fn flat_and_empty_models_are_traced() {
        let vertex = |position: [f32; 3]| ModelVertex {
            position,
            normal: [1.0, 0.0, 0.0],
            uv: [0.0, 0.0],
        };
        let vertices = vec![
            vertex([0.0, -32.0, 0.0]),
            vertex([0.0, 0.0, 0.0]),
            vertex([0.0, -32.0, 32.0]),
        ];
        let meshes = vec![ModelMesh {
            material: "fence".to_owned(),
            indices: vec![0, 1, 2],
        }];
        let cache = RayCache::default();
        let both = |_: &str| true;
        let hit = cache.nearest(&vertices, &meshes, DVec3::new(-10.0, -24.0, 4.0), DVec3::X, f64::INFINITY, both);
        assert_eq!(hit, Some(10.0));
        assert!(!cache.blocked(&vertices, &meshes, DVec3::new(-10.0, -24.0, 4.0), DVec3::X, 10.0, both));
        assert!(cache.blocked(&vertices, &meshes, DVec3::new(-10.0, -24.0, 4.0), DVec3::X, 10.5, both));
        let aside = DVec3::new(-10.0, 8.0, 4.0);
        assert_eq!(cache.nearest(&vertices, &meshes, aside, DVec3::X, f64::INFINITY, both), None);
        let front = cache.nearest_face(&vertices, &meshes, DVec3::new(-10.0, -24.0, 4.0), DVec3::X, f64::INFINITY, both);
        assert_eq!(front, Some((10.0, DVec3::NEG_X)));
        let back = cache.nearest_face(&vertices, &meshes, DVec3::new(10.0, -24.0, 4.0), DVec3::NEG_X, f64::INFINITY, both);
        assert_eq!(back, Some((10.0, DVec3::X)));
        assert_eq!(cache.extent(&vertices), ([0.0, -32.0, 0.0], [0.0, 0.0, 32.0]));
        let empty = RayCache::default();
        assert_eq!(empty.nearest(&[], &[], DVec3::ZERO, DVec3::X, f64::INFINITY, both), None);
        assert_eq!(cache.clone(), empty);
    }
}
