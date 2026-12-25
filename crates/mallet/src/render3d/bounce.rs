//! Light bounced between surfaces for the lighting preview, worked out as VRAD's
//! radiosity works it out. Lit faces are cut into patches; each patch sends rays over the
//! half of the world it faces and remembers which patches they hit. Once the direct light
//! on every patch is known, the light each patch reflects is passed along those rays again
//! and again until it settles. Patches of faces with luxels sit in an atlas the shader
//! reads like their luxels; models and displacements read the bounced light from a grid
//! of ambient cubes, as the game lights props from the ambient cubes VRAD stores.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use glam::{Vec3, Vec4};

/// Rays each patch sends to find the patches it sees.
pub(super) const PATCH_RAYS: usize = 128;
/// Rays each ambient cube sends.
const CUBE_RAYS: usize = 96;
/// Triangles in a leaf of the ray tree.
const LEAF_TRIANGLES: usize = 4;
/// Cores left alone while rays are traced, so the window and the game keep running smoothly.
const SPARE_CORES: usize = 2;
/// How far rays reach.
const RAY_REACH: f32 = 65536.0;
/// How far above a surface its rays start, so they do not hit it.
const RAY_START: f32 = 0.5;
/// The most bounces worked out; the light has long settled by then.
const MAX_BOUNCES: usize = 64;
/// Bouncing stops once no patch changes by more than this.
const SETTLED: f32 = 1.0e-3;
/// Units across the patches of faces without luxels, such as displacements.
pub(super) const LOOSE_PATCH: f32 = 64.0;
/// The most cells of ambient cubes.
const MAX_CUBES: usize = 32768;
/// The most texels along a side of the ambient cubes' 3D texture, which holds six cubes
/// side by side along x.
const MAX_CUBE_TEXELS: f32 = 2048.0;
/// The smallest cell of ambient cubes, in units.
const MIN_CUBE_CELL: f32 = 64.0;
/// A cube whose rays hit the back of faces this often is inside a wall, and takes its
/// light from its open neighbours instead.
const BURIED: f32 = 0.4;

/// What a triangle is to the light: sky lets nothing bounce back, a blocker stops rays
/// without reflecting, and a lit face reflects light from its patches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Sky,
    Blocker,
    Lit,
}

/// A triangle the bounce's rays test against.
#[derive(Clone, Copy, Debug)]
pub(super) struct Triangle {
    pub corners: [Vec3; 3],
    /// The way the face looks out.
    pub normal: Vec3,
    /// The face's number among the scene's faces.
    pub face: u32,
    pub kind: Kind,
}

/// Where a lit face's patches sit in the patch atlas: its patch grid directions, each
/// with the texel position of its first patch in w, as the shader reads them, and the
/// rectangle of its patches.
#[derive(Clone, Copy, Debug)]
pub(super) struct AtlasFace {
    pub s: Vec4,
    pub t: Vec4,
    pub rect: [u32; 4],
}

/// Everything the bounce needs from the scene, copied for its worker thread.
pub(super) struct BounceInput {
    pub triangles: Vec<Triangle>,
    /// The share of light each lit face reflects, by face number.
    pub reflectivity: HashMap<u32, Vec3>,
    /// The patch atlas of faces with luxels: its size, the point each texel lights with
    /// its face's number plus one (0 for none), and where each face's patches are.
    pub atlas_size: [u32; 2],
    pub atlas_points: Vec<(Vec3, u32)>,
    pub atlas_faces: HashMap<u32, AtlasFace>,
    /// The face normals of the atlas faces.
    pub atlas_normals: HashMap<u32, Vec3>,
    /// The space the map takes, for the ambient cubes.
    pub bounds: (Vec3, Vec3),
}

/// The patches, the rays between them and the grid of ambient cubes, made once for the
/// scene's geometry and used for every change of its lights.
pub(super) struct BounceSetup {
    pub patches: Vec<Patch>,
    /// The patch of each atlas texel; `u32::MAX` for texels without one.
    pub atlas_texel: Vec<u32>,
    pub atlas_size: [u32; 2],
    /// For each patch, where its hits start in `hit_patches` and `hit_shares`.
    starts: Vec<u32>,
    hit_patches: Vec<u32>,
    hit_shares: Vec<f32>,
    pub cubes: CubeGrid,
    /// For each cube side, where its hits start in `cube_patches` and `cube_shares`.
    cube_starts: Vec<u32>,
    cube_patches: Vec<u32>,
    cube_shares: Vec<f32>,
    /// The open cube each buried cube takes its light from, by cube.
    cube_source: Vec<u32>,
}

/// A piece of a lit face that receives and reflects light.
#[derive(Clone, Copy, Debug)]
pub(super) struct Patch {
    pub point: Vec3,
    pub normal: Vec3,
    pub reflectivity: Vec3,
    /// The face's number among the scene's faces.
    pub face: u32,
}

/// Where the ambient cubes are: the lowest corner, the cell size and the cells along each
/// axis, each with a cube at its middle.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CubeGrid {
    pub origin: Vec3,
    pub cell: f32,
    pub size: [u32; 3],
}

impl CubeGrid {
    fn count(&self) -> usize {
        self.size.iter().map(|&side| side as usize).product()
    }

    fn center(&self, index: usize) -> Vec3 {
        let [x, y, _] = self.size.map(|side| side as usize);
        let at = [index % x, (index / x) % y, index / (x * y)];
        self.origin + (Vec3::new(at[0] as f32, at[1] as f32, at[2] as f32) + 0.5) * self.cell
    }
}

/// The bounced light worked out for one set of lights: the light arriving at every atlas
/// texel, as the atlas lays them out, and the six sides of every ambient cube, +X, -X,
/// +Y, -Y, +Z, -Z.
pub(super) struct Bounced {
    pub atlas: Vec<Vec3>,
    pub cubes: Vec<[Vec3; 6]>,
    /// The average over the patches of the bounced light arriving, by its brightest colour.
    pub average: f32,
}

/// The directions the six sides of an ambient cube face.
const CUBE_SIDES: [Vec3; 6] = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z];

#[derive(Clone, Copy)]
struct Node {
    min: Vec3,
    max: Vec3,
    /// A leaf's first triangle, or an inner node's first child; the second follows it.
    first: u32,
    /// A leaf's triangles; 0 for an inner node.
    count: u32,
}

/// The triangles in a bounding volume tree, for finding what a ray hits first.
pub(super) struct Tracer {
    nodes: Vec<Node>,
    triangles: Vec<Triangle>,
}

/// What a ray hits first: the triangle, and whether it hit the side its face looks out of.
#[derive(Clone, Copy, Debug)]
pub(super) struct Hit {
    pub triangle: u32,
    pub point: Vec3,
    pub front: bool,
}

impl Tracer {
    pub(super) fn new(mut triangles: Vec<Triangle>) -> Self {
        let mut nodes = vec![Node {
            min: Vec3::ZERO,
            max: Vec3::ZERO,
            first: 0,
            count: triangles.len() as u32,
        }];
        let mut stack = vec![0usize];
        while let Some(index) = stack.pop() {
            let Node { first, count, .. } = nodes[index];
            let range = first as usize..(first + count) as usize;
            let (min, max) = triangles[range.clone()].iter().fold(
                (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
                |(min, max), triangle| {
                    let low = triangle.corners[0].min(triangle.corners[1]).min(triangle.corners[2]);
                    let high = triangle.corners[0].max(triangle.corners[1]).max(triangle.corners[2]);
                    (min.min(low), max.max(high))
                },
            );
            nodes[index].min = min;
            nodes[index].max = max;
            if range.len() <= LEAF_TRIANGLES {
                continue;
            }
            let middle = |triangle: &Triangle| triangle.corners[0] + triangle.corners[1] + triangle.corners[2];
            let (low, high) = triangles[range.clone()].iter().fold(
                (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
                |(low, high), triangle| (low.min(middle(triangle)), high.max(middle(triangle))),
            );
            let extent = high - low;
            let axis = if extent.x >= extent.y && extent.x >= extent.z {
                0
            } else if extent.y >= extent.z {
                1
            } else {
                2
            };
            let half = range.len() / 2;
            triangles[range.clone()].select_nth_unstable_by(half, |a, b| middle(a)[axis].total_cmp(&middle(b)[axis]));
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
            stack.push(children as usize);
            stack.push(children as usize + 1);
        }
        Self { nodes, triangles }
    }

    pub(super) fn triangle(&self, index: u32) -> &Triangle {
        &self.triangles[index as usize]
    }

    /// The first triangle a ray from `origin` along the unit `direction` hits.
    pub(super) fn trace(&self, origin: Vec3, direction: Vec3) -> Option<Hit> {
        if self.triangles.is_empty() {
            return None;
        }
        let inverse = direction.recip();
        let mut nearest = RAY_REACH;
        let mut found = None;
        let mut stack = [0u32; 64];
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let node = self.nodes[stack[depth] as usize];
            if !box_hit(node.min, node.max, origin, inverse, nearest) {
                continue;
            }
            if node.count == 0 {
                if depth + 2 > stack.len() {
                    continue;
                }
                stack[depth] = node.first;
                stack[depth + 1] = node.first + 1;
                depth += 2;
                continue;
            }
            for index in node.first..node.first + node.count {
                if let Some(distance) = triangle_hit(&self.triangles[index as usize], origin, direction) {
                    if distance < nearest {
                        nearest = distance;
                        found = Some(index);
                    }
                }
            }
        }
        found.map(|index| Hit {
            triangle: index,
            point: origin + direction * nearest,
            front: direction.dot(self.triangles[index as usize].normal) < 0.0,
        })
    }

    /// Whether a triangle stands between `from` and `to`, leaving out what is within
    /// `margin` of either end, such as the surface a point lies on.
    pub(super) fn blocked(&self, from: Vec3, to: Vec3, margin: f32) -> bool {
        let offset = to - from;
        let length = offset.length();
        if self.triangles.is_empty() || length <= margin * 2.0 {
            return false;
        }
        let direction = offset / length;
        let inverse = direction.recip();
        let reach = length - margin;
        let mut stack = [0u32; 64];
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let node = self.nodes[stack[depth] as usize];
            if !box_hit(node.min, node.max, from, inverse, reach) {
                continue;
            }
            if node.count == 0 {
                if depth + 2 > stack.len() {
                    continue;
                }
                stack[depth] = node.first;
                stack[depth + 1] = node.first + 1;
                depth += 2;
                continue;
            }
            let triangles = &self.triangles[node.first as usize..(node.first + node.count) as usize];
            let between = |distance: f32| distance > margin && distance < reach;
            if triangles
                .iter()
                .any(|triangle| triangle_hit(triangle, from, direction).is_some_and(between))
            {
                return true;
            }
        }
        false
    }
}

/// Whether a ray meets a box before `reach`.
fn box_hit(min: Vec3, max: Vec3, origin: Vec3, inverse: Vec3, reach: f32) -> bool {
    let a = (min - origin) * inverse;
    let b = (max - origin) * inverse;
    let near = a.min(b).max_element().max(0.0);
    let far = a.max(b).min_element().min(reach);
    near <= far
}

/// How far along a ray it meets a triangle, from either side.
fn triangle_hit(triangle: &Triangle, origin: Vec3, direction: Vec3) -> Option<f32> {
    let [a, b, c] = triangle.corners;
    let edge1 = b - a;
    let edge2 = c - a;
    let p = direction.cross(edge2);
    let determinant = edge1.dot(p);
    if determinant.abs() < 1.0e-9 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let offset = origin - a;
    let u = offset.dot(p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = offset.cross(edge1);
    let v = direction.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = edge2.dot(q) * inverse;
    (distance > 1.0e-3).then_some(distance)
}

/// A number from 0 to 1 that looks random, the same for the same `seed`.
fn scramble(seed: u32) -> f32 {
    let mut value = seed.wrapping_mul(0x9e37_79b9) ^ 0x85eb_ca6b;
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^= value >> 16;
    (value >> 8) as f32 / (1u32 << 24) as f32
}

/// Two directions at right angles to `normal` and each other.
fn tangents(normal: Vec3) -> (Vec3, Vec3) {
    let helper = if normal.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
    let first = normal.cross(helper).normalize();
    (first, normal.cross(first))
}

/// `count` directions over the half of the world `normal` faces, more of them the nearer
/// they are to it, as light arriving at a surface counts by the cosine of its angle; set
/// in a jittered grid, turned by `seed`.
fn cosine_directions(normal: Vec3, count: usize, seed: u32) -> Vec<Vec3> {
    let side = (count as f32).sqrt().ceil() as usize;
    let (first, second) = tangents(normal);
    let turn = scramble(seed) * std::f32::consts::TAU;
    let mut out = Vec::with_capacity(side * side);
    for row in 0..side {
        for column in 0..side {
            let index = (row * side + column) as u32;
            let u = (row as f32 + scramble(seed ^ index.wrapping_mul(2654435761))) / side as f32;
            let v = (column as f32 + scramble(seed.wrapping_add(index).wrapping_mul(40503))) / side as f32;
            let radius = u.sqrt();
            let angle = v * std::f32::consts::TAU + turn;
            let (sin, cos) = angle.sin_cos();
            let up = (1.0 - u).max(0.0).sqrt();
            out.push((first * (radius * cos) + second * (radius * sin) + normal * up).normalize());
        }
    }
    out
}

/// `count` directions spread evenly over the whole sphere, turned by `seed`.
fn sphere_directions(count: usize, seed: u32) -> Vec<Vec3> {
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    let turn = scramble(seed) * std::f32::consts::TAU;
    (0..count)
        .map(|index| {
            let z = 1.0 - (index as f32 + 0.5) / count as f32 * 2.0;
            let radius = (1.0 - z * z).max(0.0).sqrt();
            let angle = index as f32 * golden + turn;
            Vec3::new(radius * angle.cos(), radius * angle.sin(), z)
        })
        .collect()
}

/// Finds which patch a point on a face lies in, by the atlas for faces with luxels and by
/// cells of [`LOOSE_PATCH`] units for the others.
struct PatchFinder<'a> {
    atlas_faces: &'a HashMap<u32, AtlasFace>,
    atlas_width: u32,
    atlas_texel: &'a [u32],
    loose: HashMap<(u32, [i32; 3]), u32>,
}

impl PatchFinder<'_> {
    fn find(&self, face: u32, point: Vec3) -> Option<u32> {
        if let Some(entry) = self.atlas_faces.get(&face) {
            let [x, y, width, height] = entry.rect;
            let s = point.dot(entry.s.truncate()) + entry.s.w;
            let t = point.dot(entry.t.truncate()) + entry.t.w;
            let column = (s.floor() as i64).clamp(i64::from(x), i64::from(x + width.max(1) - 1)) as u32;
            let row = (t.floor() as i64).clamp(i64::from(y), i64::from(y + height.max(1) - 1)) as u32;
            let patch = *self.atlas_texel.get((row * self.atlas_width + column) as usize)?;
            return (patch != u32::MAX).then_some(patch);
        }
        self.loose.get(&(face, loose_cell(point))).copied()
    }
}

/// A triangle cut into pieces no wider than about half a [`LOOSE_PATCH`], each as its
/// middle and area, so a large one spreads over the cells it covers.
fn pieces([a, b, c]: [Vec3; 3]) -> Vec<(Vec3, f32)> {
    let longest = (b - a).length().max((c - b).length()).max((a - c).length());
    let cuts = ((longest / (LOOSE_PATCH * 0.5)).ceil() as usize).clamp(1, 64);
    let area = (b - a).cross(c - a).length() * 0.5 / (cuts * cuts) as f32;
    if area <= 0.0 {
        return Vec::new();
    }
    let at = |i: usize, j: usize| a + (b - a) * (i as f32 / cuts as f32) + (c - a) * (j as f32 / cuts as f32);
    let mut out = Vec::with_capacity(cuts * cuts);
    for i in 0..cuts {
        for j in 0..cuts - i {
            out.push(((at(i, j) + at(i + 1, j) + at(i, j + 1)) / 3.0, area));
            if i + j + 1 < cuts {
                out.push(((at(i + 1, j) + at(i + 1, j + 1) + at(i, j + 1)) / 3.0, area));
            }
        }
    }
    out
}

fn loose_cell(point: Vec3) -> [i32; 3] {
    (point / LOOSE_PATCH).floor().as_ivec3().to_array()
}

/// Runs `work` over `0..count` on all cores but [`SPARE_CORES`], each thread taking a run of
/// indices, and returns the results in order. Stops early, with what it has, once `cancel` is set.
pub(super) fn parallel<T: Send>(count: usize, cancel: &AtomicBool, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism()
        .map_or(4, |count| count.get())
        .saturating_sub(SPARE_CORES)
        .max(1);
    let run = count.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..count)
            .step_by(run)
            .map(|start| {
                let work = &work;
                scope.spawn(move || {
                    let mut out = Vec::with_capacity(run);
                    for index in start..(start + run).min(count) {
                        if index % 256 == 0 && cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        out.push(work(index));
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    })
}

/// The patches a set of rays hit, each with the share of the rays that hit it. Rays that
/// hit the back of a face are left out of the count, so a patch tucked into a corner is
/// lit by what its open side sees; `None` when every ray did.
fn shares(hits: &mut [u32], total: usize, back: usize) -> Option<Vec<(u32, f32)>> {
    let counted = total.saturating_sub(back);
    if counted == 0 {
        return None;
    }
    hits.sort_unstable();
    let mut out: Vec<(u32, f32)> = Vec::new();
    for &patch in hits.iter() {
        match out.last_mut() {
            Some((last, share)) if *last == patch => *share += 1.0,
            _ => out.push((patch, 1.0)),
        }
    }
    for (_, share) in &mut out {
        *share /= counted as f32;
    }
    Some(out)
}

impl BounceSetup {
    /// Makes the patches and traces the rays between them, and from the ambient cubes.
    /// Returns `None` when `cancel` was set before it finished.
    pub(super) fn build(input: BounceInput, cancel: &AtomicBool) -> Option<Self> {
        let [width, height] = input.atlas_size;
        let mut patches = Vec::new();
        let mut atlas_texel = vec![u32::MAX; width as usize * height as usize];
        for (texel, &(point, face)) in input.atlas_points.iter().enumerate() {
            if face == 0 {
                continue;
            }
            let face = face - 1;
            let normal = input.atlas_normals.get(&face).copied().unwrap_or(Vec3::Z);
            let reflectivity = input.reflectivity.get(&face).copied().unwrap_or(Vec3::ZERO);
            atlas_texel[texel] = patches.len() as u32;
            patches.push(Patch {
                point,
                normal,
                reflectivity,
                face,
            });
        }
        let mut gathering: HashMap<(u32, [i32; 3]), (Vec3, Vec3, f32)> = HashMap::new();
        for triangle in &input.triangles {
            if triangle.kind != Kind::Lit || input.atlas_faces.contains_key(&triangle.face) {
                continue;
            }
            for (middle, area) in pieces(triangle.corners) {
                let entry =
                    gathering
                        .entry((triangle.face, loose_cell(middle)))
                        .or_insert((Vec3::ZERO, Vec3::ZERO, 0.0));
                entry.0 += middle * area;
                entry.1 += triangle.normal * area;
                entry.2 += area;
            }
        }
        let mut loose = HashMap::with_capacity(gathering.len());
        let mut keys: Vec<(u32, [i32; 3])> = gathering.keys().copied().collect();
        keys.sort_unstable();
        for key in keys {
            let (point, normal, area) = gathering[&key];
            loose.insert(key, patches.len() as u32);
            patches.push(Patch {
                point: point / area,
                normal: normal.normalize_or(Vec3::Z),
                reflectivity: input.reflectivity.get(&key.0).copied().unwrap_or(Vec3::ZERO),
                face: key.0,
            });
        }
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let tracer = Tracer::new(input.triangles);
        let finder = PatchFinder {
            atlas_faces: &input.atlas_faces,
            atlas_width: width,
            atlas_texel: &atlas_texel,
            loose,
        };
        let land = |hit: Option<Hit>, out: &mut Vec<u32>, back: &mut usize| {
            let Some(hit) = hit else {
                return;
            };
            if !hit.front {
                *back += 1;
                return;
            }
            let triangle = tracer.triangle(hit.triangle);
            if triangle.kind == Kind::Lit {
                if let Some(patch) = finder.find(triangle.face, hit.point) {
                    out.push(patch);
                }
            }
        };
        let traced = parallel(patches.len(), cancel, |index| {
            let patch = &patches[index];
            let start = patch.point + patch.normal * RAY_START;
            let mut hits = Vec::with_capacity(PATCH_RAYS);
            let mut back = 0;
            let directions = cosine_directions(patch.normal, PATCH_RAYS, index as u32);
            for direction in &directions {
                land(tracer.trace(start, *direction), &mut hits, &mut back);
            }
            shares(&mut hits, directions.len(), back).unwrap_or_default()
        });
        if cancel.load(Ordering::Relaxed) || traced.len() != patches.len() {
            return None;
        }
        let (starts, hit_patches, hit_shares) = flatten(traced);

        let (low, high) = input.bounds;
        let extent = (high - low).max(Vec3::splat(1.0));
        let volume = extent.x * extent.y * extent.z;
        let mut cell = (volume / MAX_CUBES as f32).cbrt().max(MIN_CUBE_CELL);
        let fits = |cell: f32| {
            let size = (extent / cell).ceil();
            size.x * 6.0 <= MAX_CUBE_TEXELS && size.y <= MAX_CUBE_TEXELS && size.z <= MAX_CUBE_TEXELS
        };
        while !fits(cell) {
            cell *= 1.25;
        }
        let size = (extent / cell).ceil().max(Vec3::ONE).as_uvec3().to_array();
        let cubes = CubeGrid {
            origin: low,
            cell,
            size,
        };
        let cube_count = cubes.count();
        let cube_traced = parallel(cube_count, cancel, |index| {
            let center = cubes.center(index);
            let directions = sphere_directions(CUBE_RAYS, index as u32);
            let mut sides: [Vec<(u32, f32)>; 6] = Default::default();
            let mut weights = [0.0f32; 6];
            let mut back = 0;
            for direction in &directions {
                let Some(hit) = tracer.trace(center, *direction) else {
                    continue;
                };
                if !hit.front {
                    back += 1;
                    continue;
                }
                let triangle = tracer.triangle(hit.triangle);
                let patch = (triangle.kind == Kind::Lit)
                    .then(|| finder.find(triangle.face, hit.point))
                    .flatten();
                for (side, axis) in CUBE_SIDES.iter().enumerate() {
                    let weight = direction.dot(*axis).max(0.0);
                    if weight <= 0.0 {
                        continue;
                    }
                    weights[side] += weight;
                    if let Some(patch) = patch {
                        sides[side].push((patch, weight));
                    }
                }
            }
            let buried = back as f32 > BURIED * directions.len() as f32;
            for (side, list) in sides.iter_mut().enumerate() {
                list.sort_unstable_by_key(|(patch, _)| *patch);
                let mut merged: Vec<(u32, f32)> = Vec::with_capacity(list.len());
                for &(patch, weight) in list.iter() {
                    match merged.last_mut() {
                        Some((last, total)) if *last == patch => *total += weight,
                        _ => merged.push((patch, weight)),
                    }
                }
                let total = weights[side].max(1.0e-6);
                for (_, weight) in &mut merged {
                    *weight /= total;
                }
                *list = merged;
            }
            (buried, sides)
        });
        if cancel.load(Ordering::Relaxed) || cube_traced.len() != cube_count {
            return None;
        }
        let buried: Vec<bool> = cube_traced.iter().map(|(buried, _)| *buried).collect();
        let cube_source = nearest_open(&cubes, &buried);
        let (cube_starts, cube_patches, cube_shares) =
            flatten(cube_traced.into_iter().flat_map(|(_, sides)| sides).collect());
        Some(Self {
            patches,
            atlas_texel,
            atlas_size: input.atlas_size,
            starts,
            hit_patches,
            hit_shares,
            cubes,
            cube_starts,
            cube_patches,
            cube_shares,
            cube_source,
        })
    }

    /// The patches' average share of light reflected, by its brightest colour.
    pub(super) fn average_reflectivity(&self) -> f32 {
        let total: f32 = self.patches.iter().map(|patch| patch.reflectivity.max_element()).sum();
        total / self.patches.len().max(1) as f32
    }

    /// Bounces the light: `direct` is the light arriving straight from the lights at every
    /// patch. Returns the bounced light arriving at the atlas texels and the ambient cubes,
    /// or `None` when `cancel` was set first.
    pub(super) fn solve(&self, direct: &[Vec3], cancel: &AtomicBool) -> Option<Bounced> {
        let count = self.patches.len();
        let mut arriving = vec![Vec3::ZERO; count];
        let mut sent: Vec<Vec3> = (0..count)
            .map(|index| self.patches[index].reflectivity * direct.get(index).copied().unwrap_or_default())
            .collect();
        for _ in 0..MAX_BOUNCES {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let next: Vec<Vec3> = (0..count)
                .map(|index| {
                    let range = self.starts[index] as usize..self.starts[index + 1] as usize;
                    self.hit_patches[range.clone()]
                        .iter()
                        .zip(&self.hit_shares[range])
                        .map(|(&patch, &share)| sent[patch as usize] * share)
                        .sum::<Vec3>()
                })
                .collect();
            let change = next
                .iter()
                .zip(&arriving)
                .map(|(new, old)| (*new - *old).abs().max_element())
                .fold(0.0f32, f32::max);
            arriving = next;
            sent = (0..count)
                .map(|index| {
                    let light = direct.get(index).copied().unwrap_or_default() + arriving[index];
                    self.patches[index].reflectivity * light
                })
                .collect();
            if change < SETTLED {
                break;
            }
        }
        let [width, height] = self.atlas_size;
        let mut atlas = vec![Vec3::ZERO; width as usize * height as usize];
        let mut filled = vec![false; atlas.len()];
        for (texel, &patch) in self.atlas_texel.iter().enumerate() {
            if patch != u32::MAX {
                atlas[texel] = arriving[patch as usize];
                filled[texel] = true;
            }
        }
        dilate(&mut atlas, &filled, width as usize, height as usize);
        let sides: Vec<Vec3> = (0..self.cube_starts.len() - 1)
            .map(|side| {
                let range = self.cube_starts[side] as usize..self.cube_starts[side + 1] as usize;
                self.cube_patches[range.clone()]
                    .iter()
                    .zip(&self.cube_shares[range])
                    .map(|(&patch, &share)| sent[patch as usize] * share)
                    .sum::<Vec3>()
            })
            .collect();
        let cubes = self
            .cube_source
            .iter()
            .map(|&source| std::array::from_fn(|side| sides[source as usize * 6 + side]))
            .collect();
        let average = arriving.iter().map(|light| light.max_element()).sum::<f32>() / count.max(1) as f32;
        Some(Bounced { atlas, cubes, average })
    }
}

/// Packs lists of hits into one run each of patches and shares, with where each list
/// starts and, last, where the final one ends.
fn flatten(lists: Vec<Vec<(u32, f32)>>) -> (Vec<u32>, Vec<u32>, Vec<f32>) {
    let mut starts = Vec::with_capacity(lists.len() + 1);
    let mut patches = Vec::new();
    let mut shares = Vec::new();
    for list in lists {
        starts.push(patches.len() as u32);
        for (patch, share) in list {
            patches.push(patch);
            shares.push(share);
        }
    }
    starts.push(patches.len() as u32);
    (starts, patches, shares)
}

/// For each cube, itself when it is open, or else the nearest open cube found by
/// spreading out from the open ones; itself when no cube is open.
fn nearest_open(grid: &CubeGrid, buried: &[bool]) -> Vec<u32> {
    let [x, y, z] = grid.size.map(|side| side as i64);
    let mut source: Vec<u32> = (0..buried.len())
        .map(|index| if buried[index] { u32::MAX } else { index as u32 })
        .collect();
    let mut frontier: Vec<usize> = (0..buried.len()).filter(|&index| !buried[index]).collect();
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for &index in &frontier {
            let at = [index as i64 % x, (index as i64 / x) % y, index as i64 / (x * y)];
            for (axis, step) in [(0, -1), (0, 1), (1, -1), (1, 1), (2, -1), (2, 1)] {
                let mut near = at;
                near[axis] += step;
                if near[0] < 0 || near[1] < 0 || near[2] < 0 || near[0] >= x || near[1] >= y || near[2] >= z {
                    continue;
                }
                let neighbour = (near[0] + x * (near[1] + y * near[2])) as usize;
                if source[neighbour] == u32::MAX {
                    source[neighbour] = source[index];
                    next.push(neighbour);
                }
            }
        }
        frontier = next;
    }
    source
        .iter()
        .enumerate()
        .map(|(index, &from)| if from == u32::MAX { index as u32 } else { from })
        .collect()
}

/// Gives texels no patch fills the average of their filled neighbours, so filtering at
/// the edge of a face's patches does not darken it.
fn dilate(values: &mut [Vec3], filled: &[bool], width: usize, height: usize) {
    let source = values.to_vec();
    for row in 0..height {
        for column in 0..width {
            let index = row * width + column;
            if filled[index] {
                continue;
            }
            let mut total = Vec3::ZERO;
            let mut count = 0;
            for (dx, dy) in [
                (-1i64, 0i64),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ] {
                let (nx, ny) = (column as i64 + dx, row as i64 + dy);
                if nx < 0 || ny < 0 || nx >= width as i64 || ny >= height as i64 {
                    continue;
                }
                let near = ny as usize * width + nx as usize;
                if filled[near] {
                    total += source[near];
                    count += 1;
                }
            }
            if count > 0 {
                values[index] = total / count as f32;
            }
        }
    }
}

/// A half-precision float's bits, for uploading light to `Rgba16Float` textures.
pub(super) fn half(value: f32) -> u16 {
    let bits = value.clamp(0.0, 65504.0).to_bits();
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x7f_ffff;
    if exponent <= 0 {
        if exponent < -10 {
            return 0;
        }
        let full = mantissa | 0x80_0000;
        return (full >> (14 - exponent)) as u16;
    }
    if exponent >= 31 {
        return 0x7bff;
    }
    ((exponent as u32) << 10 | (mantissa >> 13)) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(corners: [Vec3; 4], normal: Vec3, face: u32, kind: Kind) -> [Triangle; 2] {
        [
            Triangle {
                corners: [corners[0], corners[1], corners[2]],
                normal,
                face,
                kind,
            },
            Triangle {
                corners: [corners[0], corners[2], corners[3]],
                normal,
                face,
                kind,
            },
        ]
    }

    #[test]
    fn a_triangle_between_two_points_blocks_them() {
        let wall = quad(
            [
                Vec3::new(-8.0, -8.0, 10.0),
                Vec3::new(8.0, -8.0, 10.0),
                Vec3::new(8.0, 8.0, 10.0),
                Vec3::new(-8.0, 8.0, 10.0),
            ],
            Vec3::NEG_Z,
            1,
            Kind::Blocker,
        );
        let tracer = Tracer::new(wall.to_vec());
        assert!(tracer.blocked(Vec3::ZERO, Vec3::new(0.0, 0.0, 20.0), 1.0));
        assert!(tracer.blocked(Vec3::new(0.0, 0.0, 20.0), Vec3::ZERO, 1.0), "from either side");
        assert!(!tracer.blocked(Vec3::ZERO, Vec3::new(0.0, 0.0, 8.0), 1.0), "the wall lies past the end");
        assert!(!tracer.blocked(Vec3::ZERO, Vec3::new(0.0, 0.0, 10.5), 1.0), "the end lies on the wall");
        assert!(!tracer.blocked(Vec3::new(0.0, 0.0, 9.5), Vec3::new(0.0, 0.0, 30.0), 1.0), "the start lies on the wall");
        assert!(!tracer.blocked(Vec3::ZERO, Vec3::new(100.0, 0.0, 20.0), 1.0), "the line passes beside the wall");
        assert!(!Tracer::new(Vec::new()).blocked(Vec3::ZERO, Vec3::new(0.0, 0.0, 20.0), 1.0));
    }

    #[test]
    fn rays_find_the_nearest_triangle() {
        let mut triangles = Vec::new();
        for (height, face) in [(10.0, 1), (20.0, 2), (5.0, 3)] {
            triangles.extend(quad(
                [
                    Vec3::new(-8.0, -8.0, height),
                    Vec3::new(8.0, -8.0, height),
                    Vec3::new(8.0, 8.0, height),
                    Vec3::new(-8.0, 8.0, height),
                ],
                Vec3::NEG_Z,
                face,
                Kind::Lit,
            ));
        }
        for index in 0..40 {
            let x = index as f32 * 100.0;
            triangles.extend(quad(
                [
                    Vec3::new(x, 0.0, 0.0),
                    Vec3::new(x + 1.0, 0.0, 0.0),
                    Vec3::new(x + 1.0, 1.0, 0.0),
                    Vec3::new(x, 1.0, 0.0),
                ],
                Vec3::Z,
                100 + index,
                Kind::Blocker,
            ));
        }
        let tracer = Tracer::new(triangles);
        let hit = tracer.trace(Vec3::ZERO, Vec3::Z).expect("hit");
        assert_eq!(tracer.triangle(hit.triangle).face, 3);
        assert!(hit.front);
        assert!((hit.point.z - 5.0).abs() < 1.0e-4);
        let back = tracer.trace(Vec3::new(0.0, 0.0, 30.0), Vec3::NEG_Z).expect("hit");
        assert_eq!(tracer.triangle(back.triangle).face, 2);
        assert!(!back.front);
        assert!(tracer.trace(Vec3::ZERO, Vec3::NEG_Z).is_none());
    }

    #[test]
    fn cosine_directions_face_the_normal() {
        let normal = Vec3::new(0.3, -0.2, 0.9).normalize();
        let directions = cosine_directions(normal, PATCH_RAYS, 7);
        assert!(directions.len() >= PATCH_RAYS);
        assert!(directions.iter().all(|direction| direction.dot(normal) >= -1.0e-4));
        let mean: f32 = directions.iter().map(|direction| direction.dot(normal)).sum::<f32>() / directions.len() as f32;
        assert!((mean - 2.0 / 3.0).abs() < 0.05, "{mean}");
    }

    #[test]
    fn half_floats_round_trip() {
        assert_eq!(half(0.0), 0);
        assert_eq!(half(1.0), 0x3c00);
        assert_eq!(half(2.0), 0x4000);
        assert_eq!(half(0.5), 0x3800);
        assert_eq!(half(-3.0), 0);
        assert_eq!(half(1.0e9), 0x7bff);
    }

    /// Two facing walls: light on one bounces onto the other, and back again.
    #[test]
    fn light_bounces_between_facing_walls() {
        let mut triangles = Vec::new();
        let wall = |x: f32| {
            [
                Vec3::new(x, -256.0, -256.0),
                Vec3::new(x, 256.0, -256.0),
                Vec3::new(x, 256.0, 256.0),
                Vec3::new(x, -256.0, 256.0),
            ]
        };
        triangles.extend(quad(wall(-32.0), Vec3::X, 1, Kind::Lit));
        triangles.extend(quad(wall(32.0), Vec3::NEG_X, 2, Kind::Lit));
        let input = BounceInput {
            triangles,
            reflectivity: HashMap::from([(1, Vec3::splat(0.5)), (2, Vec3::splat(0.5))]),
            atlas_size: [1, 1],
            atlas_points: vec![(Vec3::ZERO, 0)],
            atlas_faces: HashMap::new(),
            atlas_normals: HashMap::new(),
            bounds: (Vec3::splat(-300.0), Vec3::splat(300.0)),
        };
        let cancel = AtomicBool::new(false);
        let setup = BounceSetup::build(input, &cancel).expect("setup");
        let direct: Vec<Vec3> = setup
            .patches
            .iter()
            .map(|patch| if patch.normal.x > 0.0 { Vec3::ONE } else { Vec3::ZERO })
            .collect();
        let bounced = setup.solve(&direct, &cancel).expect("solved");
        assert!(bounced
            .cubes
            .iter()
            .all(|cube| cube.iter().all(|side| side.is_finite())));
        let middle = setup
            .patches
            .iter()
            .enumerate()
            .filter(|(_, patch)| patch.point.y.abs() < 64.0 && patch.point.z.abs() < 64.0)
            .collect::<Vec<_>>();
        assert!(!middle.is_empty());
        let mut lit = 0;
        for (index, patch) in middle {
            let range = setup.starts[index] as usize..setup.starts[index + 1] as usize;
            let seen: f32 = setup.hit_shares[range].iter().sum();
            assert!(seen > 0.5 && seen <= 1.0001, "{seen}");
            if patch.normal.x < 0.0 {
                lit += 1;
            }
        }
        assert!(lit > 0);
    }
}
