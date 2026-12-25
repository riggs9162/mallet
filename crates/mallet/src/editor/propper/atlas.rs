//! Propper's lightmap atlas: one texture for a whole model, with texture coordinates of
//! its own in which no two triangles overlap.
//!
//! The model's triangles are gathered into charts, flat pieces that can be laid out in
//! the plane: each brush face and displacement is one, and so is each connected piece of
//! a prop's own texture layout. The charts are scaled to the same texel density, packed
//! into the atlas with padding between them, and painted from the materials they showed,
//! displacement blends and tints included. The padding is then filled outward from the
//! charts' edges, so filtering and mip levels do not pull in the empty atlas around them.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use glam::{DVec2, DVec3, Vec3};
use mallet_content::vtf::Image;
use mallet_content::{AlphaMode, FourWayMix, Material, MaterialLoader, Surface};
use mallet_vmf::displacement::Surface as Displacement;

use super::ao::Tree;
use super::{flat_material, model_look, smooth_normals, PropperOptions};
use crate::editor::Editor;
use crate::gltf_export::{add_face, add_model, decals_on, face_uv, material_name, textured, Primitive, Space};
use crate::scene::{Owner, SceneFace};
use crate::srgb;

/// The longest side, in pixels, of a texture the atlas is painted from.
const MAX_SOURCE_SIDE: u32 = 2048;

/// How much smaller the charts get each time they do not fit.
const SHRINK: f64 = 0.94;

/// How often the charts are shrunk before the atlas is called too small.
const MAX_FITS: usize = 120;

/// How often the scale is then refined between one that fits and one that does not.
const FINE_FITS: usize = 10;

/// How far outside a triangle, in pixels, a texel's middle may lie and still be painted
/// by it, so neighbouring triangles leave no unpainted seam between them.
const EDGE_REACH: f64 = 0.71;

/// How many of a flat piece's triangles are looked at for the edge it lies squarest to.
const MAX_EDGE_TRIANGLES: usize = 64;

/// How finely positions and texture coordinates are compared when triangles of a prop
/// are joined into charts.
const WELD_POSITION: f32 = 64.0;
const WELD_UV: f32 = 4096.0;

/// A model's atlas: its single mesh and the texture it shows, painted but not yet
/// finished by [`Atlas::finish`].
pub(super) struct Atlas {
    pub primitive: Primitive,
    pub width: u32,
    pub height: u32,
    canvas: Canvas,
    /// Where each triangle of the mesh lies in the atlas and on the model.
    placed: Vec<Placed>,
    padding: usize,
    /// Whether any material baked in cuts holes with its alpha.
    pub cutout: bool,
    /// Whether any material baked in is see-through.
    pub translucent: bool,
    pub charts: usize,
    /// How many texels of the atlas a unit of the model gets.
    pub texels_per_unit: f64,
}

/// A triangle of the model in the atlas: its corners in pixels and on the model.
struct Placed {
    pixels: [DVec2; 3],
    positions: [Vec3; 3],
}

impl Placed {
    /// Where a point in the triangle's plane is in the atlas, in pixels: the triangle's
    /// own mapping carried on past its edges, which holds for the whole flat face it is
    /// part of.
    fn pixel_of(&self, point: Vec3) -> DVec2 {
        let [a, b, c] = self.positions;
        let (first, second, to) = (b - a, c - a, point - a);
        let (d00, d01, d11) = (first.dot(first), first.dot(second), second.dot(second));
        let (d20, d21) = (to.dot(first), to.dot(second));
        let scale = d00 * d11 - d01 * d01;
        let along = f64::from((d11 * d20 - d01 * d21) / scale);
        let across = f64::from((d00 * d21 - d01 * d20) / scale);
        self.pixels[0] * (1.0 - along - across) + self.pixels[1] * along + self.pixels[2] * across
    }
}

/// How ambient occlusion is baked onto an atlas.
#[derive(Clone, Copy, Debug)]
pub(super) struct AoSettings {
    /// Rays cast from each texel.
    pub samples: u32,
    /// How far, in units, the model shades itself.
    pub radius: f32,
    /// How many texels the shading is carried past the edges of the atlas's pieces.
    pub margin: u32,
    /// How much of the shading shows, from 0 to 1.
    pub opacity: f32,
}

/// A finished atlas texture: its pixels, row by row from the top, and the ambient
/// occlusion baked into it as a picture of its own, white for open.
pub(super) struct Baked {
    pub rgba: Vec<u8>,
    pub occlusion: Option<Vec<u8>>,
}

impl Atlas {
    /// The share of the atlas its pieces cover, from 0 to 1.
    pub(super) fn filled(&self) -> f64 {
        let painted = self.canvas.cover.iter().filter(|cover| **cover != Cover::Empty).count();
        painted as f64 / self.canvas.cover.len().max(1) as f64
    }

    /// Finishes the texture: bakes ambient occlusion onto it when asked, then fills the
    /// padding between its pieces. `progress` counts up to 1000 as the baking goes, and
    /// setting `cancel` stops it.
    pub(super) fn finish(mut self, ao: Option<AoSettings>, progress: &AtomicUsize, cancel: &AtomicBool) -> Result<Baked, String> {
        let occlusion = match ao {
            Some(settings) => Some(self.bake_occlusion(settings, progress, cancel)?),
            None => None,
        };
        self.canvas.spread(self.padding + 2);
        Ok(Baked {
            rgba: self.canvas.finish(),
            occlusion,
        })
    }

    /// Works out how open each painted texel is, on every processor, darkens the atlas by
    /// it and returns it as a grey picture.
    fn bake_occlusion(&mut self, settings: AoSettings, progress: &AtomicUsize, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        let (width, height) = (self.canvas.width, self.canvas.height);
        let tree = Tree::new(self.placed.iter().map(|placed| placed.positions).collect());
        let mut seen = vec![false; width * height];
        let mut points: Vec<(usize, Vec3, Vec3)> = Vec::new();
        for placed in &self.placed {
            let [a, b, c] = placed.positions;
            let normal = (b - a).cross(c - a).normalize_or(Vec3::Z);
            inside_texels(placed.pixels, width, height, |at, weights| {
                if !std::mem::replace(&mut seen[at], true) {
                    let point = a * weights[0] as f32 + b * weights[1] as f32 + c * weights[2] as f32;
                    points.push((at, point, normal));
                }
            });
        }
        let workers = thread::available_parallelism().map_or(1, usize::from);
        let share = points.len().div_ceil(workers).max(1);
        let done = AtomicUsize::new(0);
        let total = points.len().max(1);
        let parts: Vec<Vec<f32>> = thread::scope(|scope| {
            let workers: Vec<_> = points
                .chunks(share)
                .map(|part| {
                    let (tree, done) = (&tree, &done);
                    scope.spawn(move || {
                        part.iter()
                            .enumerate()
                            .map(|(number, (at, point, normal))| {
                                if cancel.load(Ordering::Relaxed) {
                                    return 1.0;
                                }
                                if number % 256 == 0 {
                                    let finished = done.fetch_add(256, Ordering::Relaxed);
                                    progress.store((finished * 1000 / total).min(1000), Ordering::Relaxed);
                                }
                                tree.openness(*point, *normal, settings.samples.max(1), settings.radius.max(0.01), *at as u32)
                            })
                            .collect()
                    })
                })
                .collect();
            workers.into_iter().map(|worker| worker.join().unwrap_or_default()).collect()
        });
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".to_owned());
        }
        let mut open = vec![f32::NAN; width * height];
        for ((at, _, _), value) in points.iter().zip(parts.iter().flatten()) {
            open[*at] = *value;
        }
        for _ in 0..settings.margin {
            let before = open.clone();
            for y in 0..height {
                for x in 0..width {
                    let at = y * width + x;
                    if !before[at].is_nan() {
                        continue;
                    }
                    let near = [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)]
                        .into_iter()
                        .filter(|(x, y)| *x < width && *y < height)
                        .map(|(x, y)| before[y * width + x])
                        .filter(|value| !value.is_nan());
                    let (sum, count) = near.fold((0.0, 0.0), |(sum, count), value| (sum + value, count + 1.0));
                    if count > 0.0 {
                        open[at] = sum / count;
                    }
                }
            }
        }
        let opacity = settings.opacity.clamp(0.0, 1.0);
        for (color, value) in self.canvas.colors.iter_mut().zip(&open) {
            if !value.is_nan() {
                let shade = 1.0 - opacity * (1.0 - value);
                for channel in &mut color[..3] {
                    *channel *= shade;
                }
            }
        }
        progress.store(1000, Ordering::Relaxed);
        Ok(open
            .iter()
            .flat_map(|value| {
                let grey = if value.is_nan() { 255 } else { (value * 255.0).round().clamp(0.0, 255.0) as u8 };
                [grey, grey, grey, 255]
            })
            .collect())
    }
}

/// Calls `visit` for every texel whose middle lies in a triangle with corners at
/// `pixels`, with the texel's number and the weight of each corner there.
fn inside_texels(pixels: [DVec2; 3], width: usize, height: usize, mut visit: impl FnMut(usize, [f64; 3])) {
    let [a, b, c] = pixels;
    let area = (b - a).perp_dot(c - a);
    if area.abs() < 1e-9 {
        return;
    }
    let (low, high) = (a.min(b).min(c), a.max(b).max(c));
    for y in (low.y.floor().max(0.0) as usize)..(high.y.ceil().max(0.0) as usize).min(height) {
        for x in (low.x.floor().max(0.0) as usize)..(high.x.ceil().max(0.0) as usize).min(width) {
            let point = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
            let weights = [(c - b).perp_dot(point - b), (a - c).perp_dot(point - c), (b - a).perp_dot(point - a)]
                .map(|edge| edge / area);
            if weights.iter().all(|weight| *weight >= 0.0) {
                visit(y * width + x, weights);
            }
        }
    }
}

/// What is painted on a displacement at one point.
#[derive(Clone, Copy, Default)]
struct Painted {
    /// How much of a blended material's second texture shows, from 0 to 1.
    blend: f32,
    /// The weights of a four-texture material's textures, each from 0 to 1.
    weights: [f32; 4],
}

impl Painted {
    /// What is painted inside a triangle, or just outside it, by the weight of each of its
    /// corners there.
    fn between(corners: [Self; 3], weights: [f64; 3]) -> Self {
        let mixed = |value: fn(&Self, usize) -> f32, at: usize| {
            let sum: f64 = (0..3).map(|corner| f64::from(value(&corners[corner], at)) * weights[corner]).sum();
            sum.clamp(0.0, 1.0) as f32
        };
        Self {
            blend: mixed(|painted, _| painted.blend, 0),
            weights: [0, 1, 2, 3].map(|at| mixed(|painted, at| painted.weights[at], at)),
        }
    }
}

/// One corner of a triangle on its way into the atlas.
#[derive(Clone, Copy)]
struct Corner {
    position: [f32; 3],
    normal: [f32; 3],
    /// Where the corner is in the texture of its material.
    uv: [f32; 2],
    painted: Painted,
    /// Where the corner is in its chart, in the chart's own units.
    place: DVec2,
}

struct Triangle {
    corners: [Corner; 3],
    material: usize,
    /// The number of the brush face the triangle is part of, when it is.
    face: Option<usize>,
}

/// Triangles that lie flat together.
struct Chart {
    triangles: Vec<Triangle>,
    min: DVec2,
    size: DVec2,
}

impl Chart {
    fn new(triangles: Vec<Triangle>) -> Self {
        let places = || triangles.iter().flat_map(|triangle| triangle.corners.iter().map(|corner| corner.place));
        let min = places().fold(DVec2::INFINITY, DVec2::min);
        let max = places().fold(DVec2::NEG_INFINITY, DVec2::max);
        Self {
            min,
            size: (max - min).max(DVec2::ZERO),
            triangles,
        }
    }
}

/// A texture with its smaller versions, largest first.
struct Mips {
    levels: Vec<(usize, usize, Vec<u8>)>,
}

impl Mips {
    fn new(image: &Image) -> Self {
        let mut levels = vec![(image.pixel_width as usize, image.pixel_height as usize, image.rgba.clone())];
        while let Some((width, height, pixels)) = levels.last().filter(|(width, height, _)| *width > 1 || *height > 1) {
            let (half_width, half_height) = ((width / 2).max(1), (height / 2).max(1));
            let mut half = Vec::with_capacity(half_width * half_height * 4);
            for y in 0..half_height {
                for x in 0..half_width {
                    for channel in 0..4 {
                        let at = |x: usize, y: usize| u32::from(pixels[(y.min(height - 1) * width + x.min(width - 1)) * 4 + channel]);
                        let sum = at(x * 2, y * 2) + at(x * 2 + 1, y * 2) + at(x * 2, y * 2 + 1) + at(x * 2 + 1, y * 2 + 1);
                        half.push((sum / 4) as u8);
                    }
                }
            }
            levels.push((half_width, half_height, half));
        }
        Self { levels }
    }

    /// A texture with the smaller versions its own file holds, as the game draws it.
    /// Making them from the largest one instead would darken them, which a mix that goes
    /// by brightness shows.
    fn stored(loader: &MaterialLoader, texture: &str) -> Option<Self> {
        let mut levels: Vec<(usize, usize, Vec<u8>)> = Vec::new();
        let mut side = MAX_SOURCE_SIDE;
        while side > 0 {
            let image = loader.texture_image(texture, side)?;
            side = image.pixel_width.max(image.pixel_height).min(side) / 2;
            levels.push((image.pixel_width as usize, image.pixel_height as usize, image.rgba));
        }
        Some(Self { levels })
    }

    /// The level whose texels are about as large as the atlas's, where one texel of the
    /// atlas covers `area` of the texture.
    fn level_for(&self, area: f64) -> usize {
        let (width, height, _) = &self.levels[0];
        (area * (width * height) as f64).sqrt().log2().floor().max(0.0) as usize
    }

    /// The colour at texture coordinates that wrap, from the level `level`, blended
    /// between the four nearest texels or taken from the nearest one.
    fn sample(&self, uv: [f64; 2], level: usize, bilinear: bool) -> [f32; 4] {
        self.sample_as(uv, level, bilinear, |pixel| pixel.map(f32::from))
    }

    /// The colour [`Self::sample`] gives, in linear light with every channel from 0 to 1,
    /// blended there too, as graphics cards do.
    fn sample_light(&self, uv: [f64; 2], level: usize, bilinear: bool) -> [f32; 4] {
        self.sample_as(uv, level, bilinear, |[red, green, blue, alpha]| {
            [srgb::to_linear(red), srgb::to_linear(green), srgb::to_linear(blue), f32::from(alpha) / 255.0]
        })
    }

    /// The colour at texture coordinates, with `read` making a colour of each pixel before
    /// they are blended.
    fn sample_as(&self, uv: [f64; 2], level: usize, bilinear: bool, read: impl Fn([u8; 4]) -> [f32; 4]) -> [f32; 4] {
        let (width, height, pixels) = &self.levels[level.min(self.levels.len() - 1)];
        let texel = |x: i64, y: i64| {
            let x = x.rem_euclid(*width as i64) as usize;
            let y = y.rem_euclid(*height as i64) as usize;
            let at = (y * width + x) * 4;
            read([pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]])
        };
        let x = uv[0] * *width as f64 - 0.5;
        let y = uv[1] * *height as f64 - 0.5;
        if !bilinear {
            return texel(x.round() as i64, y.round() as i64);
        }
        let (left, top) = (x.floor(), y.floor());
        let (across, down) = ((x - left) as f32, (y - top) as f32);
        let (left, top) = (left as i64, top as i64);
        let mix = |a: [f32; 4], b: [f32; 4], share: f32| [0, 1, 2, 3].map(|channel| a[channel] + (b[channel] - a[channel]) * share);
        mix(
            mix(texel(left, top), texel(left + 1, top), across),
            mix(texel(left, top + 1), texel(left + 1, top + 1), across),
            down,
        )
    }
}

/// The textures a four-texture material lays over its first, those that load, and how.
struct Layers {
    mix: FourWayMix,
    textures: [Option<Mips>; 3],
}

impl Layers {
    /// The colour of the mix at the first texture's coordinates `uv`.
    fn color(&self, first: &Mips, uv: [f64; 2], weights: [f32; 4], levels: Levels, bilinear: bool) -> [f32; 4] {
        let others = [0, 1, 2].map(|at| {
            let [across, down] = self.mix.scale[at].map(f64::from);
            let texture = self.textures[at].as_ref()?;
            Some(texture.sample_light([uv[0] * across, uv[1] * down], levels.layers[at], bilinear))
        });
        let [red, green, blue, alpha] = self.mix.mixed(first.sample_light(uv, levels.first, bilinear), others, weights);
        let [red, green, blue] = [red, green, blue].map(|channel| srgb::from_linear(channel.min(1.0)));
        [red, green, blue, alpha.min(1.0)].map(|channel| channel * 255.0)
    }
}

/// The mip levels a triangle is painted from: the first texture's, which a second one
/// shares, and those of a four-texture mix's others.
#[derive(Clone, Copy, Default)]
struct Levels {
    first: usize,
    layers: [usize; 3],
}

/// What a material paints into the atlas.
struct Paint {
    first: Option<Mips>,
    /// The texture a blended material fades into on displacements.
    second: Option<Mips>,
    /// The other textures of a `Lightmapped_4WayBlend` material.
    layers: Option<Layers>,
    tint: [f32; 3],
    alpha: AlphaMode,
    /// The full size of the first texture, which texture coordinates are measured in.
    size: DVec2,
    /// Whether the material multiplies what is under it by twice its colour, as stains,
    /// cracks and scorch marks do, rather than covering it.
    modulates: bool,
}

impl Paint {
    fn new(loader: &MaterialLoader, name: &str, blended: bool) -> Self {
        let look: Material = loader.load_small(name, MAX_SOURCE_SIDE);
        let block = flat_material(loader, name, 0);
        let key = |key: &str| block.as_ref().and_then(|block| block.get(key));
        let layers = look.four_way_mix.map(|mix| Layers {
            mix,
            textures: ["$basetexture2", "$basetexture3", "$basetexture4"]
                .map(|texture| key(texture).and_then(|texture| Mips::stored(loader, texture))),
        });
        let second = (blended && layers.is_none())
            .then(|| key("$basetexture2"))
            .flatten()
            .and_then(|texture| loader.texture_image(texture, MAX_SOURCE_SIDE))
            .map(|image| Mips::new(&image));
        let modulates = block
            .as_ref()
            .is_some_and(|block| block.name.eq_ignore_ascii_case("decalmodulate") || block.name.eq_ignore_ascii_case("modulate"));
        let shown_instead = key("%tooltexture").is_some() || modulates;
        let base = shown_instead
            .then(|| key("$basetexture"))
            .flatten()
            .and_then(|texture| loader.texture_image(texture, MAX_SOURCE_SIDE));
        let size = match &base {
            Some(image) => Some([image.width, image.height]),
            None => look.size,
        };
        let stored = layers
            .as_ref()
            .and_then(|_| key("$basetexture"))
            .and_then(|texture| Mips::stored(loader, texture));
        Self {
            first: stored.or_else(|| match &base {
                Some(image) => Some(Mips::new(image)),
                None => look.texture.as_deref().map(Mips::new),
            }),
            second,
            layers,
            tint: key("$color2").or_else(|| key("$color")).and_then(parse_tint).unwrap_or([1.0; 3]),
            alpha: look.alpha,
            modulates,
            size: size.map_or(DVec2::splat(128.0), |[width, height]| DVec2::new(f64::from(width.max(1)), f64::from(height.max(1)))),
        }
    }

    /// The mip levels whose texels are about the atlas's size in a triangle with corners
    /// at `uvs` in the texture that covers `area` pixels of the atlas.
    fn levels(&self, uvs: [DVec2; 3], area: f64) -> Levels {
        let covered = (uvs[1] - uvs[0]).perp_dot(uvs[2] - uvs[0]);
        let texels = (covered * self.size.x * self.size.y).abs();
        let shrink = self.first.as_ref().map_or(1.0, |first| self.size.x / first.levels[0].0 as f64);
        Levels {
            first: ((texels / area.abs()).sqrt() / shrink).log2().floor().max(0.0) as usize,
            layers: self.layers.as_ref().map_or([0; 3], |layers| {
                [0, 1, 2].map(|at| {
                    let [across, down] = layers.mix.scale[at].map(f64::from);
                    let texture = layers.textures[at].as_ref();
                    texture.map_or(0, |texture| texture.level_for((covered * across * down / area).abs()))
                })
            }),
        }
    }

    /// The colour the material shows at texture coordinates where `painted` is painted.
    fn color(&self, uv: [f64; 2], painted: Painted, levels: Levels, bilinear: bool) -> [f32; 4] {
        let Some(first) = &self.first else {
            return [255.0, 0.0, 255.0, 255.0];
        };
        let mut color = match &self.layers {
            Some(layers) => layers.color(first, uv, painted.weights, levels, bilinear),
            None => first.sample(uv, levels.first, bilinear),
        };
        if let Some(second) = self.second.as_ref().filter(|_| painted.blend > 0.0) {
            let other = second.sample(uv, levels.first, bilinear);
            for channel in 0..3 {
                color[channel] += (other[channel] - color[channel]) * painted.blend.min(1.0);
            }
        }
        for channel in 0..3 {
            color[channel] *= self.tint[channel];
        }
        color[3] = match self.alpha {
            AlphaMode::Opaque => 255.0,
            AlphaMode::Test(_) => color[3],
            AlphaMode::Blend(opacity) | AlphaMode::Add { opacity, .. } => color[3] * opacity,
        };
        color
    }
}

/// A material's `$color`: `[r g b]` from 0 to 1, `{r g b}` from 0 to 255, or one number
/// for all three.
fn parse_tint(text: &str) -> Option<[f32; 3]> {
    let text = text.trim();
    let scale = if text.starts_with('{') { 1.0 / 255.0 } else { 1.0 };
    let numbers: Vec<f32> = text
        .trim_matches(|character| matches!(character, '[' | ']' | '{' | '}'))
        .split_whitespace()
        .filter_map(|number| number.parse().ok())
        .collect();
    match numbers.as_slice() {
        [shade] => Some([*shade * scale; 3]),
        [red, green, blue, ..] => Some([*red * scale, *green * scale, *blue * scale]),
        _ => None,
    }
}

/// A brush face's place in the primitive its material's faces were gathered into.
struct FaceRange<'a> {
    /// The face in the scene.
    scene: &'a SceneFace,
    material: String,
    first_index: usize,
    index_count: usize,
    first_vertex: usize,
    displacement: Option<Arc<Displacement>>,
}

impl Editor {
    /// Builds the atlas of the model made from `owners`: its mesh with texture
    /// coordinates of its own, and the texture painted from its materials.
    pub(super) fn propper_atlas(
        &self,
        owners: &[Owner],
        options: &PropperOptions,
        space: Space,
        loader: &MaterialLoader,
    ) -> Result<Atlas, String> {
        let (width, height) = (options.atlas_width.max(4), options.atlas_height.max(4));
        if !width.is_power_of_two() || !height.is_power_of_two() || width > 8192 || height > 8192 {
            return Err("the atlas needs a width and height that are powers of two, at most 8192".to_owned());
        }
        let mut looks: HashMap<String, Material> = HashMap::new();
        let mut brushes: BTreeMap<String, Primitive> = BTreeMap::new();
        let mut faces: Vec<FaceRange> = Vec::new();
        let mut props: BTreeMap<String, Primitive> = BTreeMap::new();
        for mesh in self.owned_meshes(owners) {
            if let Some((model, transform)) = self.mesh_model(mesh) {
                add_model(&mut props, model, &model.meshes, transform, space);
                continue;
            }
            for face in mesh.faces.iter().filter(|face| textured(face)) {
                let name = material_name(face.material.as_deref().unwrap_or_default());
                let look = looks.entry(name.clone()).or_insert_with(|| model_look(loader, &name));
                if options.skip_nodraw && look.surface != Surface::Normal {
                    continue;
                }
                let primitive = brushes.entry(name.clone()).or_default();
                let (first_index, first_vertex) = (primitive.indices.len(), primitive.positions.len());
                add_face(primitive, face, look, space);
                faces.push(FaceRange {
                    scene: face,
                    material: name,
                    first_index,
                    index_count: primitive.indices.len() - first_index,
                    first_vertex,
                    displacement: face.displacement.clone(),
                });
            }
        }
        if options.smoothing > 0.0 {
            smooth_normals(&mut brushes, options.smoothing);
        }
        let mut names: Vec<String> = Vec::new();
        let mut blended: Vec<bool> = Vec::new();
        let mut number = |name: &str, blends: bool| {
            let index = names.iter().position(|known| known == name).unwrap_or_else(|| {
                names.push(name.to_owned());
                blended.push(false);
                names.len() - 1
            });
            blended[index] |= blends;
            index
        };
        let mut charts: Vec<Chart> = Vec::new();
        let mut loose: Vec<Triangle> = Vec::new();
        for (face_number, face) in faces.iter().enumerate() {
            let primitive = &brushes[&face.material];
            let alphas = face.displacement.as_ref().map(|surface| &surface.alphas);
            let weights = face.displacement.as_ref().and_then(|surface| surface.weights.as_ref());
            let blends = alphas.is_some_and(|alphas| alphas.iter().any(|alpha| *alpha > 0.0));
            let material = number(&face.material, blends);
            let corner = |index: u32| {
                let index = index as usize;
                Corner {
                    position: primitive.positions[index],
                    normal: primitive.normals[index],
                    uv: primitive.uvs[index],
                    painted: Painted {
                        blend: alphas.map_or(0.0, |alphas| (alphas[index - face.first_vertex] / 255.0) as f32),
                        weights: weights.map_or([0.0; 4], |weights| {
                            weights[index - face.first_vertex].map(|weight| weight as f32)
                        }),
                    },
                    place: DVec2::ZERO,
                }
            };
            let mut triangles: Vec<Triangle> = primitive.indices[face.first_index..face.first_index + face.index_count]
                .as_chunks::<3>()
                .0
                .iter()
                .map(|triangle| Triangle {
                    corners: triangle.map(corner),
                    material,
                    face: Some(face_number),
                })
                .collect();
            if options.atlas_old_algorithm {
                loose.append(&mut triangles);
                continue;
            }
            let flat: Vec<DVec3> = match &face.displacement {
                Some(surface) => surface.flat.iter().map(|point| DVec3::from_array(space.point(*point).map(f64::from))).collect(),
                None => Vec::new(),
            };
            let on_face = |triangle: &Triangle, corner: usize, index: u32| match flat.get(index as usize - face.first_vertex) {
                Some(point) => *point,
                None => Vec3::from_array(triangle.corners[corner].position).as_dvec3(),
            };
            let indices = &primitive.indices[face.first_index..face.first_index + face.index_count];
            let Some(first) = triangles.first() else { continue };
            let [a, b, c] = [0, 1, 2].map(|corner| on_face(first, corner, indices[corner]));
            let normal = (b - a).cross(c - a).normalize_or(DVec3::Z);
            let points: Vec<DVec3> = triangles
                .iter()
                .zip(indices.as_chunks::<3>().0)
                .flat_map(|(triangle, indices)| [0, 1, 2].map(|corner| on_face(triangle, corner, indices[corner])))
                .collect();
            let across = squarest(&points, normal);
            let up = normal.cross(across);
            for (corner, point) in triangles.iter_mut().flat_map(|triangle| &mut triangle.corners).zip(&points) {
                corner.place = DVec2::new(point.dot(across), point.dot(up));
            }
            charts.push(Chart::new(triangles));
        }
        for (name, primitive) in &props {
            let material = number(name, false);
            for triangle in primitive.indices.as_chunks::<3>().0 {
                loose.push(Triangle {
                    corners: triangle.map(|index| Corner {
                        position: primitive.positions[index as usize],
                        normal: primitive.normals[index as usize],
                        uv: primitive.uvs[index as usize],
                        painted: Painted::default(),
                        place: DVec2::ZERO,
                    }),
                    material,
                    face: None,
                });
            }
        }
        let paints: Vec<Paint> = names
            .iter()
            .zip(&blended)
            .map(|(name, blended)| Paint::new(loader, name, *blended))
            .collect();
        charts.extend(islands(loose, &paints, !options.atlas_old_algorithm));
        if charts.is_empty() {
            return Err("the selection has nothing to bake into an atlas".to_owned());
        }
        let padding = options.atlas_padding.min(64);
        let (spots, scale) = fit(&charts, width, height, padding)?;
        let mut canvas = Canvas::new(width as usize, height as usize);
        let mut primitive = Primitive::default();
        let mut placed: Vec<Placed> = Vec::new();
        let mut anchors: HashMap<usize, usize> = HashMap::new();
        let texel = DVec2::new(1.0 / f64::from(width), 1.0 / f64::from(height));
        for (chart, spot) in charts.iter().zip(&spots) {
            for triangle in &chart.triangles {
                let pixels = triangle.corners.map(|corner| spot.pixel((corner.place - chart.min) * scale));
                canvas.paint(triangle, pixels, &paints[triangle.material], options.atlas_bilinear);
                let positions = triangle.corners.map(|corner| Vec3::from_array(corner.position));
                let flat = (positions[1] - positions[0]).cross(positions[2] - positions[0]).length_squared() < 1e-6;
                if let Some(face) = triangle.face.filter(|_| !flat) {
                    anchors.entry(face).or_insert(placed.len());
                }
                placed.push(Placed { pixels, positions });
                for (corner, pixel) in triangle.corners.iter().zip(pixels) {
                    let uv = pixel * texel;
                    let index = primitive.positions.len() as u32;
                    primitive.positions.push(corner.position);
                    primitive.normals.push(corner.normal);
                    primitive.uvs.push([uv.x as f32, uv.y as f32]);
                    primitive.indices.push(index);
                }
            }
        }
        if options.bake_decals {
            let targets: Vec<&SceneFace> = faces.iter().map(|face| face.scene).collect();
            let mut pictures: HashMap<String, (Material, Paint)> = HashMap::new();
            for piece in decals_on(&self.scene.meshes, &targets).pieces {
                let Some(anchor) = anchors.get(&piece.target).map(|index| &placed[*index]) else {
                    continue;
                };
                let name = material_name(piece.face.material.as_deref().unwrap_or_default());
                let (look, paint) = pictures
                    .entry(name.clone())
                    .or_insert_with(|| (model_look(loader, &name), Paint::new(loader, &name, false)));
                let corners: Vec<(DVec2, DVec2)> = piece
                    .face
                    .vertices
                    .iter()
                    .map(|vertex| {
                        let uv = face_uv(piece.face, look, *vertex);
                        let on_model = Vec3::from_array(space.point(*vertex));
                        (anchor.pixel_of(on_model), DVec2::new(f64::from(uv[0]), f64::from(uv[1])))
                    })
                    .collect();
                for index in 1..corners.len().saturating_sub(1) {
                    let triangle = [corners[0], corners[index], corners[index + 1]];
                    canvas.paint_over(triangle.map(|corner| corner.0), triangle.map(|corner| corner.1), paint, options.atlas_bilinear);
                }
            }
        }
        Ok(Atlas {
            primitive,
            width,
            height,
            canvas,
            placed,
            padding: padding as usize,
            cutout: paints.iter().any(|paint| matches!(paint.alpha, AlphaMode::Test(_))),
            translucent: paints.iter().any(|paint| paint.alpha.see_through()),
            charts: charts.len(),
            texels_per_unit: scale,
        })
    }
}

/// The direction in a flat piece's plane, along one of its triangles' edges, that the
/// piece lies squarest to: the one whose box around the piece is smallest. `points` are
/// its triangles' corners, three a triangle.
fn squarest(points: &[DVec3], normal: DVec3) -> DVec3 {
    let area = |across: DVec3| {
        let up = normal.cross(across);
        let places = || points.iter().map(|point| DVec2::new(point.dot(across), point.dot(up)));
        let size = places().fold(DVec2::NEG_INFINITY, DVec2::max) - places().fold(DVec2::INFINITY, DVec2::min);
        size.x * size.y
    };
    points
        .as_chunks::<3>()
        .0
        .iter()
        .take(MAX_EDGE_TRIANGLES)
        .flat_map(|[a, b, c]| [*b - *a, *c - *b, *a - *c])
        .filter_map(|edge| edge.try_normalize())
        .min_by(|a, b| area(*a).total_cmp(&area(*b)))
        .unwrap_or_else(|| normal.any_orthonormal_vector())
}

/// Joins loose triangles into charts where they share corners in space and in their
/// material's texture, keeping mirrored pieces apart so they do not fold onto each other.
/// A chart is laid out as its texture is; with `even`, it is scaled so its texels are as
/// large on the model as every other chart's.
fn islands(triangles: Vec<Triangle>, paints: &[Paint], even: bool) -> Vec<Chart> {
    type Key = (usize, bool, [i32; 3], [i32; 2]);
    let turn = |triangle: &Triangle| {
        let [a, b, c] = triangle.corners.map(|corner| DVec2::new(f64::from(corner.uv[0]), f64::from(corner.uv[1])));
        (b - a).perp_dot(c - a)
    };
    let mut nodes: HashMap<Key, usize> = HashMap::new();
    let mut parents: Vec<usize> = Vec::new();
    fn root(parents: &mut [usize], mut node: usize) -> usize {
        while parents[node] != node {
            parents[node] = parents[parents[node]];
            node = parents[node];
        }
        node
    }
    let mut firsts = Vec::with_capacity(triangles.len());
    for triangle in &triangles {
        let mirrored = turn(triangle) < 0.0;
        let corners = triangle.corners.map(|corner| {
            let key: Key = (
                triangle.material,
                mirrored,
                corner.position.map(|axis| (axis * WELD_POSITION).round() as i32),
                corner.uv.map(|axis| (axis * WELD_UV).round() as i32),
            );
            let next = parents.len();
            *nodes.entry(key).or_insert_with(|| {
                parents.push(next);
                next
            })
        });
        let first = root(&mut parents, corners[0]);
        for corner in &corners[1..] {
            let other = root(&mut parents, *corner);
            parents[other] = first;
        }
        firsts.push(corners[0]);
    }
    let mut groups: BTreeMap<usize, Vec<Triangle>> = BTreeMap::new();
    for (triangle, first) in triangles.into_iter().zip(firsts) {
        groups.entry(root(&mut parents, first)).or_default().push(triangle);
    }
    groups
        .into_values()
        .map(|mut triangles| {
            let size = paints[triangles[0].material].size;
            let (mut on_model, mut on_texture) = (0.0, 0.0);
            for triangle in &triangles {
                let [a, b, c] = triangle.corners.map(|corner| Vec3::from_array(corner.position).as_dvec3());
                on_model += (b - a).cross(c - a).length() * 0.5;
                on_texture += turn(triangle).abs() * 0.5 * size.x * size.y;
            }
            let scale = if even && on_texture > 0.0 { (on_model / on_texture).sqrt() } else { 1.0 };
            for corner in triangles.iter_mut().flat_map(|triangle| &mut triangle.corners) {
                corner.place = DVec2::new(f64::from(corner.uv[0]), f64::from(corner.uv[1])) * size * scale;
            }
            Chart::new(triangles)
        })
        .collect()
}

/// Where a chart goes in the atlas: its top left corner in pixels, and whether it lies on
/// its side there, across and down swapped.
#[derive(Clone, Copy)]
struct Spot {
    corner: DVec2,
    turned: bool,
}

impl Spot {
    /// Where a point of the chart, `along` from the chart's own corner, is in the atlas.
    fn pixel(self, along: DVec2) -> DVec2 {
        self.corner + if self.turned { DVec2::new(along.y, along.x) } else { along } + DVec2::splat(0.5)
    }
}

/// Finds the largest scale at which every chart fits the atlas with `padding` pixels
/// between them, and where each chart goes.
fn fit(charts: &[Chart], width: u32, height: u32, padding: u32) -> Result<(Vec<Spot>, f64), String> {
    let margin = padding / 2;
    let room = (width.saturating_sub(2 * margin).max(1), height.saturating_sub(2 * margin).max(1));
    let at = |scale: f64| {
        let sizes: Vec<(u32, u32)> = charts
            .iter()
            .map(|chart| ((chart.size.x * scale).ceil() as u32 + 1, (chart.size.y * scale).ceil() as u32 + 1))
            .collect();
        pack(&sizes, room, padding)
    };
    let area: f64 = charts.iter().map(|chart| chart.size.x.max(1e-6) * chart.size.y.max(1e-6)).sum();
    let mut high = (f64::from(width) * f64::from(height) / area).sqrt();
    let mut low = high;
    let mut best = None;
    for _ in 0..MAX_FITS {
        if let Some(spots) = at(low) {
            best = Some((spots, low));
            break;
        }
        high = low;
        low *= SHRINK;
    }
    let (mut spots, mut scale) = best.ok_or_else(|| {
        format!(
            "the {} pieces of the model do not fit an atlas of {width} by {height} with {padding} pixels of padding;              make the atlas larger or the padding smaller",
            charts.len()
        )
    })?;
    for _ in 0..FINE_FITS {
        let middle = (low + high) * 0.5;
        match at(middle) {
            Some(fitted) => {
                (spots, scale) = (fitted, middle);
                low = middle;
            }
            None => high = middle,
        }
    }
    let offset = DVec2::splat(f64::from(margin));
    for spot in &mut spots {
        spot.corner += offset;
    }
    Ok((spots, scale))
}

/// Packs rectangles of `(width, height)` into `room` with `gap` between them, each where
/// it ends up lowest, upright or on its side: the skyline of what is already placed is
/// followed from the left. `None` when they do not all fit.
fn pack(sizes: &[(u32, u32)], room: (u32, u32), gap: u32) -> Option<Vec<Spot>> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|index| std::cmp::Reverse(sizes[*index].0.max(sizes[*index].1)));
    let mut skyline: Vec<(u32, u32, u32)> = vec![(0, 0, room.0 + gap)];
    let mut spots = vec![None; sizes.len()];
    for index in order {
        let (width, height) = sizes[index];
        let mut best: Option<(u32, u32, usize, u32, bool)> = None;
        for (turned, (width, height)) in [(false, (width + gap, height + gap)), (true, (height + gap, width + gap))] {
            for first in 0..skyline.len() {
                let left = skyline[first].0;
                if left + width > room.0 + gap {
                    break;
                }
                let mut top = 0;
                let mut covered = 0;
                for (_, level, span) in &skyline[first..] {
                    top = top.max(*level);
                    covered += span;
                    if covered >= width {
                        break;
                    }
                }
                if covered < width || top + height > room.1 + gap {
                    continue;
                }
                if best.is_none_or(|(low, x, ..)| (top + height, left) < (low, x)) {
                    best = Some((top + height, left, first, top, turned));
                }
            }
        }
        let (bottom, left, first, top, turned) = best?;
        let width = if turned { height } else { width } + gap;
        spots[index] = Some(Spot {
            corner: DVec2::new(f64::from(left), f64::from(top)),
            turned,
        });
        let right = left + width;
        let mut rest: Vec<(u32, u32, u32)> = skyline[..first].to_vec();
        rest.push((left, bottom, width));
        for (x, level, span) in &skyline[first..] {
            if x + span > right {
                let from = (*x).max(right);
                rest.push((from, *level, x + span - from));
            }
        }
        skyline = rest;
    }
    spots.into_iter().collect()
}

/// How a texel of the atlas got its colour.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cover {
    Empty,
    /// From a triangle whose edge it lies just outside.
    Edge,
    /// From a triangle it lies in.
    Inside,
    /// Spread from painted texels next to it.
    Spread,
}

/// The atlas while it is painted.
struct Canvas {
    width: usize,
    height: usize,
    colors: Vec<[f32; 4]>,
    cover: Vec<Cover>,
}

impl Canvas {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            colors: vec![[0.0; 4]; width * height],
            cover: vec![Cover::Empty; width * height],
        }
    }

    /// Paints a triangle whose corners are at `pixels`, from the texture it showed. The
    /// mip level of that texture is the one whose texels are about the atlas's size here.
    fn paint(&mut self, triangle: &Triangle, pixels: [DVec2; 3], paint: &Paint, bilinear: bool) {
        let [a, b, c] = pixels;
        let area = (b - a).perp_dot(c - a);
        if area.abs() < 1e-9 {
            return;
        }
        let uvs = triangle.corners.map(|corner| DVec2::new(f64::from(corner.uv[0]), f64::from(corner.uv[1])));
        let levels = paint.levels(uvs, area);
        let painted = triangle.corners.map(|corner| corner.painted);
        let lengths = [(c - b).length(), (a - c).length(), (b - a).length()];
        let low = a.min(b).min(c) - DVec2::splat(1.0);
        let high = a.max(b).max(c) + DVec2::splat(1.0);
        let columns = (low.x.floor().max(0.0) as usize)..(high.x.ceil().max(0.0) as usize).min(self.width);
        let rows = (low.y.floor().max(0.0) as usize)..(high.y.ceil().max(0.0) as usize).min(self.height);
        for y in rows {
            for x in columns.clone() {
                let point = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
                let edges = [(c - b).perp_dot(point - b), (a - c).perp_dot(point - c), (b - a).perp_dot(point - a)]
                    .map(|edge| edge * area.signum());
                let outside = (0..3)
                    .map(|edge| -edges[edge] / lengths[edge].max(1e-9))
                    .fold(f64::NEG_INFINITY, f64::max);
                let cover = if outside <= 0.0 {
                    Cover::Inside
                } else if outside <= EDGE_REACH {
                    Cover::Edge
                } else {
                    continue;
                };
                let at = y * self.width + x;
                if self.cover[at] == Cover::Inside || (cover == Cover::Edge && self.cover[at] == Cover::Edge) {
                    continue;
                }
                let weights = edges.map(|edge| edge / area.abs());
                let uv = uvs[0] * weights[0] + uvs[1] * weights[1] + uvs[2] * weights[2];
                self.colors[at] = paint.color([uv.x, uv.y], Painted::between(painted, weights), levels, bilinear);
                self.cover[at] = cover;
            }
        }
    }

    /// Paints an overlay's or decal's triangle over what is painted already, as much as its
    /// picture's alpha covers. `pixels` are its corners in the atlas and `uvs` in its
    /// picture. Texels no face has painted are left alone.
    fn paint_over(&mut self, pixels: [DVec2; 3], uvs: [DVec2; 3], paint: &Paint, bilinear: bool) {
        let [a, b, c] = pixels;
        let area = (b - a).perp_dot(c - a);
        if area.abs() < 1e-9 {
            return;
        }
        let levels = paint.levels(uvs, area);
        let lengths = [(c - b).length(), (a - c).length(), (b - a).length()];
        let low = a.min(b).min(c) - DVec2::splat(1.0);
        let high = a.max(b).max(c) + DVec2::splat(1.0);
        for y in (low.y.floor().max(0.0) as usize)..(high.y.ceil().max(0.0) as usize).min(self.height) {
            for x in (low.x.floor().max(0.0) as usize)..(high.x.ceil().max(0.0) as usize).min(self.width) {
                let at = y * self.width + x;
                if self.cover[at] == Cover::Empty {
                    continue;
                }
                let point = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
                let edges = [(c - b).perp_dot(point - b), (a - c).perp_dot(point - c), (b - a).perp_dot(point - a)]
                    .map(|edge| edge * area.signum());
                let outside = (0..3)
                    .map(|edge| -edges[edge] / lengths[edge].max(1e-9))
                    .fold(f64::NEG_INFINITY, f64::max);
                if outside > 0.5 {
                    continue;
                }
                let weights = edges.map(|edge| edge / area.abs());
                let uv = uvs[0] * weights[0] + uvs[1] * weights[1] + uvs[2] * weights[2];
                let within = [uv.x.clamp(0.0, 1.0), uv.y.clamp(0.0, 1.0)];
                if let Some(first) = paint.first.as_ref().filter(|_| paint.modulates) {
                    let picture = first.sample(within, levels.first, bilinear);
                    for channel in 0..3 {
                        self.colors[at][channel] = (self.colors[at][channel] * picture[channel] / 127.5).min(255.0);
                    }
                    continue;
                }
                let picture = paint.color(within, Painted::default(), levels, bilinear);
                let covers = match paint.alpha {
                    AlphaMode::Test(reference) => f32::from(u8::from(picture[3] / 255.0 >= reference)),
                    _ => (picture[3] / 255.0).clamp(0.0, 1.0),
                };
                for channel in 0..3 {
                    self.colors[at][channel] += (picture[channel] - self.colors[at][channel]) * covers;
                }
            }
        }
    }

    /// Fills the empty texels within `reach` of a painted one with the colours next to
    /// them, ring by ring.
    fn spread(&mut self, reach: usize) {
        for _ in 0..reach {
            let before = self.cover.clone();
            let mut any = false;
            for y in 0..self.height {
                for x in 0..self.width {
                    let at = y * self.width + x;
                    if before[at] != Cover::Empty {
                        continue;
                    }
                    let mut sum = [0.0; 4];
                    let mut count = 0.0;
                    for (across, down) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                        let (x, y) = (x as i64 + across, y as i64 + down);
                        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
                            continue;
                        }
                        let near = y as usize * self.width + x as usize;
                        if before[near] != Cover::Empty {
                            for channel in 0..4 {
                                sum[channel] += self.colors[near][channel];
                            }
                            count += 1.0;
                        }
                    }
                    if count > 0.0 {
                        self.colors[at] = sum.map(|channel| channel / count);
                        self.cover[at] = Cover::Spread;
                        any = true;
                    }
                }
            }
            if !any {
                break;
            }
        }
    }

    /// The atlas's pixels. Texels nothing reached take the average colour, so the smaller
    /// mip levels do not darken towards the charts' edges.
    fn finish(self) -> Vec<u8> {
        let mut sum = [0.0f64; 3];
        let mut count = 0.0f64;
        for (color, cover) in self.colors.iter().zip(&self.cover) {
            if *cover != Cover::Empty {
                for channel in 0..3 {
                    sum[channel] += f64::from(color[channel]);
                }
                count += 1.0;
            }
        }
        let average = sum.map(|channel| (channel / count.max(1.0)) as f32);
        self.colors
            .iter()
            .zip(&self.cover)
            .flat_map(|(color, cover)| {
                let color = if *cover == Cover::Empty {
                    [average[0], average[1], average[2], 255.0]
                } else {
                    *color
                };
                color.map(|channel| channel.round().clamp(0.0, 255.0) as u8)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALF: Painted = Painted {
        blend: 0.5,
        weights: [0.75, 0.25, 0.0, 0.0],
    };

    /// A texture of one colour, `side` pixels across.
    fn plain(color: [u8; 4], side: usize) -> Mips {
        let level = |side: usize| (side, side, color.repeat(side * side));
        Mips {
            levels: std::iter::successors(Some(side), |side| (*side > 1).then_some(side / 2)).map(level).collect(),
        }
    }

    fn grey(shade: u8) -> Mips {
        plain([shade, shade, shade, 255], 4)
    }

    fn paint(first: Mips, second: Option<Mips>, layers: Option<Layers>) -> Paint {
        Paint {
            size: DVec2::splat(first.levels[0].0 as f64),
            first: Some(first),
            second,
            layers,
            tint: [1.0; 3],
            alpha: AlphaMode::Opaque,
            modulates: false,
        }
    }

    fn assert_close(color: [f32; 4], expected: [f32; 4]) {
        let near = color.iter().zip(expected).all(|(channel, expected)| (channel - expected).abs() < 0.05);
        assert!(near, "{color:?} should be {expected:?}");
    }

    #[test]
    fn two_textures_fade_by_the_painted_alpha_as_they_are_stored() {
        let blended = paint(plain([100, 40, 0, 255], 4), Some(plain([200, 80, 60, 9], 4)), None);
        let color = blended.color([0.3, 0.7], HALF, Levels::default(), true);
        assert_eq!(color, [150.0, 60.0, 30.0, 255.0]);
        let bare = blended.color([0.3, 0.7], Painted::default(), Levels::default(), true);
        assert_eq!(bare, [100.0, 40.0, 0.0, 255.0]);
    }

    #[test]
    fn four_textures_mix_in_linear_light_by_their_weights_and_not_the_alpha() {
        let mut mix = FourWayMix::default();
        mix.lean[0] = 0.0;
        mix.luminance[0] = [1.0, 0.0];
        let layers = Layers {
            mix,
            textures: [Some(grey(255)), None, None],
        };
        let ground = paint(grey(0), None, Some(layers));
        let only_alpha = Painted {
            blend: 1.0,
            weights: [1.0, 0.0, 0.0, 0.0],
        };
        assert_close(ground.color([0.5; 2], only_alpha, Levels::default(), true), [0.0, 0.0, 0.0, 255.0]);
        let half_covered = Painted {
            blend: 0.0,
            weights: [0.5, 0.5, 0.0, 0.0],
        };
        assert_close(ground.color([0.5; 2], half_covered, Levels::default(), true), [187.516, 187.516, 187.516, 255.0]);
    }

    #[test]
    fn four_textures_are_read_at_their_own_scale_and_size() {
        let mut mix = FourWayMix::default();
        mix.scale = [[2.0, 1.0], [4.0, 4.0], [1.0, 1.0]];
        let stripes: Vec<u8> = [[255, 0, 0, 255], [0, 0, 255, 255]].concat();
        let layers = Layers {
            mix,
            textures: [Some(Mips { levels: vec![(2, 1, stripes)] }), Some(plain([0; 4], 16)), None],
        };
        let ground = paint(plain([0, 0, 0, 255], 8), None, Some(layers));
        let covered = Painted {
            blend: 0.0,
            weights: [0.0, 1.0, 0.0, 0.0],
        };
        assert_close(ground.color([0.125, 0.5], covered, Levels::default(), true), [255.0, 0.0, 0.0, 255.0]);
        assert_close(ground.color([0.375, 0.5], covered, Levels::default(), true), [0.0, 0.0, 255.0, 255.0]);
        let whole_texture = [DVec2::ZERO, DVec2::X, DVec2::Y];
        let levels = ground.levels(whole_texture, 64.0);
        assert_eq!((levels.first, levels.layers), (0, [0, 3, 0]));
        let levels = ground.levels(whole_texture, -4.0);
        assert_eq!((levels.first, levels.layers), (2, [0, 5, 0]));
    }

    #[test]
    fn what_is_painted_stays_in_range_just_outside_a_triangle() {
        let corner = |weight: f32| Painted {
            blend: weight,
            weights: [1.0 - weight, weight, 0.0, 0.0],
        };
        let outside = Painted::between([corner(0.0), corner(1.0), corner(1.0)], [-0.2, 0.6, 0.6]);
        assert_eq!((outside.blend, outside.weights), (1.0, [0.0, 1.0, 0.0, 0.0]));
        let middle = Painted::between([corner(0.0), corner(1.0), corner(1.0)], [0.5, 0.25, 0.25]);
        assert_eq!((middle.blend, middle.weights), (0.5, [0.5, 0.5, 0.0, 0.0]));
    }
}
