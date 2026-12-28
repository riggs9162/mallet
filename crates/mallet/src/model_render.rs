//! Draws a studio model to a picture on the CPU, for the model browser's thumbnails and
//! its preview. Background threads call it, so browsing never waits on the graphics card
//! and a thumbnail needs nothing the 3D views own.

use glam::{Vec2, Vec3};
use mallet_content::{
    AlphaMode, EmissiveMaps, GlowFresnel, GlowMask, Material, MaterialLoader, Model, ModelDetails, ModelVariant, Texture,
};

use crate::srgb::{from_linear, value_to_linear};

/// The camera's vertical field of view, in degrees.
const FIELD_OF_VIEW: f32 = 36.0;
/// How much room a model that fits the picture leaves around itself.
const FIT_MARGIN: f32 = 1.08;
/// The colour of a mesh whose material or texture is missing.
const UNTEXTURED: [f32; 3] = [0.72, 0.72, 0.76];
/// Texels a blended material must cover before they draw at all.
const FAINTEST_ALPHA: f32 = 0.02;

/// Where the camera orbits a model from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Orbit {
    /// Degrees around the model's up axis; 0 looks at its front.
    pub yaw: f32,
    /// Degrees above the horizon.
    pub pitch: f32,
    /// Distance in multiples of the one that fits the whole model in the picture.
    pub distance: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            yaw: 35.0,
            pitch: 18.0,
            distance: 1.0,
        }
    }
}

impl Orbit {
    /// The orbit kept within what the camera can show: any yaw, never over the poles,
    /// and no closer than a tenth of the fitting distance.
    pub fn clamped(self) -> Self {
        Self {
            yaw: self.yaw.rem_euclid(360.0),
            pitch: self.pitch.clamp(-89.0, 89.0),
            distance: self.distance.clamp(0.1, 6.0),
        }
    }
}

/// A finished picture: RGBA pixels with straight alpha, row by row from the top. Where
/// nothing was drawn it is clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// How one mesh of a model is painted.
#[derive(Debug, Clone)]
pub struct MeshPaint {
    /// The material's name, as the model names it.
    pub material: String,
    pub texture: Option<Texture>,
    pub alpha: AlphaMode,
    /// The material or its texture could not be found.
    pub missing: bool,
    /// The mesh shows from behind too, as the material's `$nocull` says.
    pub two_sided: bool,
    /// How the mesh glows by itself; `None` for one that does not.
    pub glow: Option<Box<MeshGlow>>,
}

/// The light a mesh gives off, which the picture's light does not touch.
#[derive(Debug, Clone, Default)]
pub struct MeshGlow {
    self_illum: Option<SelfIllum>,
    emissive: Option<Emissive>,
    clouds: Option<[Texture; 3]>,
}

/// Where and how a `$selfillum` mesh shows its own colour instead of the light on it.
#[derive(Debug, Clone)]
struct SelfIllum {
    tint: [f32; 3],
    mask: GlowMask,
    /// The texture `mask` names.
    picture: Option<Texture>,
    fresnel: Option<GlowFresnel>,
}

/// The light an emissive blend adds, as it is when the game starts.
#[derive(Debug, Clone)]
struct Emissive {
    maps: EmissiveMaps<Texture>,
    light: [f32; 3],
    offset: Vec2,
}

impl MeshGlow {
    /// How a mesh with `material` glows, with the textures that takes loaded at most
    /// `texture_side` pixels across.
    fn load(loader: &MaterialLoader, name: &str, material: &Material, texture_side: u32) -> Option<Box<Self>> {
        let glows = material.self_illum.filter(|_| !material.unlit);
        if glows.is_none() && material.emissive.is_none() && !material.clouds {
            return None;
        }
        let pictures = loader.load_glow(name, texture_side);
        let moved = material.motion.as_ref().map(|motion| motion.at(0.0)).unwrap_or_default();
        let self_illum = glows
            .filter(|_| material.glow_mask != GlowMask::EnvmapMaskAlpha || pictures.mask.is_some())
            .map(|tint| SelfIllum {
                tint: moved.glow.unwrap_or(tint),
                mask: material.glow_mask,
                picture: pictures.mask,
                fresnel: material.self_illum_fresnel,
            });
        let emissive = material.emissive.zip(pictures.emissive).map(|(blend, maps)| {
            let blend = blend.driven_by(&moved);
            Emissive {
                maps,
                light: blend.light(),
                offset: Vec2::from_array(blend.offset(moved.time.unwrap_or(0.0))),
            }
        });
        Some(Box::new(Self {
            self_illum,
            emissive,
            clouds: pictures.clouds,
        }))
    }
}

impl SelfIllum {
    /// A pixel that shows `own` in the picture's light as `lit`, once it glows, where
    /// `alpha` is the base texture's and `facing` how squarely the camera sees it.
    fn shown(&self, lit: [f32; 3], own: [f32; 3], alpha: f32, uv: Vec2, facing: f32) -> [f32; 3] {
        let mask = || self.picture.as_ref().map_or([1.0; 4], |picture| sample(picture, uv));
        let (amount, brightness) = match (self.fresnel, self.mask) {
            (Some(fresnel), _) => {
                let term = facing.clamp(0.0, 1.0).powf(fresnel.exponent) * fresnel.scale + fresnel.bias;
                ([alpha * term.clamp(0.0, 1.0); 3], fresnel.brightness)
            }
            (None, GlowMask::BaseAlpha) => ([alpha; 3], 1.0),
            (None, GlowMask::Texture) => {
                let [red, green, blue, _] = mask();
                ([red, green, blue], 1.0)
            }
            (None, GlowMask::EnvmapMaskAlpha) => ([8.0 * mask()[3]; 3], 1.0),
        };
        [0, 1, 2].map(|channel| {
            let share = amount[channel];
            let glow = value_to_linear(own[channel]) * self.tint[channel] * brightness;
            let shown = value_to_linear(lit[channel]) * (1.0 - share).max(0.0) + glow * share;
            from_linear(shown).min(1.0)
        })
    }
}

impl Emissive {
    /// The light added at a texture coordinate, as an amount of light.
    fn at(&self, uv: Vec2) -> [f32; 3] {
        let base = sample(&self.maps.base, uv);
        let flow = sample(&self.maps.flow, uv);
        let second = sample(&self.maps.second, Vec2::new(flow[0], flow[1]) + self.offset);
        [0, 1, 2].map(|channel| value_to_linear(base[channel]) * value_to_linear(second[channel]) * self.light[channel])
    }
}

/// How a `VolumeClouds` mesh looks at a texture coordinate, seen along `slant` in the
/// directions the coordinates grow in, as it is when the game starts: its colour and its
/// opacity. `render3d/clouds.wgsl` draws the same in the 3D views.
fn cloud_color(pictures: &[Texture; 3], uv: Vec2, slant: Vec2) -> [f32; 4] {
    const LAYERS: usize = 10;
    let mut light = [0.0; 3];
    let mut clear = 1.0;
    for layer in (0..LAYERS).rev() {
        let place = (uv + slant * 0.005 * layer as f32).clamp(Vec2::ZERO, Vec2::ONE);
        let texels = pictures.each_ref().map(|picture| sample(picture, place));
        let opacity = 1.0 - texels.iter().map(|texel| 1.0 - texel[3]).product::<f32>();
        let power = 5.0 + (0.8625 - 5.0) * layer as f32 / (LAYERS - 1) as f32;
        let covered = opacity.max(0.0).powf(power).clamp(0.0, 1.0);
        for (channel, light) in light.iter_mut().enumerate() {
            let shown: f32 = texels.iter().map(|texel| value_to_linear(texel[channel]) * texel[3]).sum();
            *light = shown + *light * (1.0 - covered);
        }
        clear *= 1.0 - covered;
    }
    let [red, green, blue] = light.map(|channel| from_linear(channel).min(1.0));
    [red, green, blue, 1.0 - clear]
}

/// The directions along a triangle in which its texture coordinates grow, seen from the
/// camera.
fn texture_directions([a, b, c]: &[Corner; 3]) -> [Vec3; 2] {
    let (first, second) = (b.view - a.view, c.view - a.view);
    let (across, down) = (b.uv - a.uv, c.uv - a.uv);
    let side = across.perp_dot(down).signum();
    [
        (first * down.y - second * across.y).normalize_or_zero() * side,
        (second * across.x - first * down.x).normalize_or_zero() * side,
    ]
}

/// A model with everything drawing it needs.
#[derive(Debug, Clone)]
pub struct LoadedModel {
    pub model: Model,
    pub details: ModelDetails,
    /// One entry per mesh of `model`.
    pub paints: Vec<MeshPaint>,
    /// The middle of the drawn geometry.
    center: Vec3,
    /// How far the drawn geometry reaches from `center`.
    radius: f32,
}

impl LoadedModel {
    /// Loads a model and the textures of its meshes, each at most `texture_side` pixels
    /// across.
    pub fn load(loader: &MaterialLoader, path: &str, variant: ModelVariant, texture_side: u32) -> Result<Self, String> {
        let (model, details) = loader.model_variant(path, variant)?;
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        let drawn = || {
            model
                .meshes
                .iter()
                .flat_map(|mesh| &mesh.indices)
                .filter_map(|index| model.vertices.get(*index as usize))
                .map(|vertex| Vec3::from_array(vertex.position))
        };
        for position in drawn() {
            min = min.min(position);
            max = max.max(position);
        }
        if !min.is_finite() || !max.is_finite() {
            return Err(format!("{path} has nothing to draw"));
        }
        let center = (min + max) * 0.5;
        let radius = drawn()
            .map(|position| position.distance(center))
            .fold(0.0, f32::max)
            .max(0.5);
        let paints = model
            .meshes
            .iter()
            .map(|mesh| {
                let material = loader.load_small(&mesh.material, texture_side);
                MeshPaint {
                    glow: MeshGlow::load(loader, &mesh.material, &material, texture_side),
                    material: mesh.material.clone(),
                    missing: material.texture.is_none(),
                    texture: material.texture,
                    alpha: material.alpha,
                    two_sided: material.two_sided,
                }
            })
            .collect();
        Ok(Self {
            model,
            details,
            paints,
            center,
            radius,
        })
    }

    /// The size of the drawn geometry's box: along the model's forward, left and up axes.
    pub fn size(&self) -> [f32; 3] {
        let model = &self.model;
        [0, 1, 2].map(|axis| model.max[axis] - model.min[axis])
    }
}

/// A corner of a triangle after the camera has looked at it.
#[derive(Debug, Clone, Copy)]
struct Corner {
    /// Sideways, upwards and into the picture, in world units from the camera.
    view: Vec3,
    normal: Vec3,
    uv: Vec2,
}

impl Corner {
    fn mix(self, other: Self, amount: f32) -> Self {
        Self {
            view: self.view.lerp(other.view, amount),
            normal: self.normal.lerp(other.normal, amount),
            uv: self.uv.lerp(other.uv, amount),
        }
    }
}

/// The picture while it is drawn, at the larger size that is averaged down afterwards.
struct Canvas {
    width: usize,
    height: usize,
    /// Colour times alpha, and alpha.
    color: Vec<[f32; 4]>,
    /// One over the distance of what was drawn last; 0 where nothing was.
    depth: Vec<f32>,
    /// Half the picture's size over the tangent of half the field of view.
    focal: f32,
    near: f32,
    light: Vec3,
    /// Leave out faces seen from behind, but for two-sided materials.
    one_sided: bool,
}

/// Draws a loaded model from an orbiting camera. `samples` is how many times larger the
/// picture is drawn before it is averaged down, which smooths its edges; 2 is plenty.
/// With `one_sided`, faces seen from behind are left out as in the game, unless their
/// material shows both sides.
pub fn render(
    model: &LoadedModel,
    orbit: Orbit,
    width: u32,
    height: u32,
    samples: u32,
    one_sided: bool,
) -> Picture {
    let orbit = orbit.clamped();
    let samples = samples.clamp(1, 4) as usize;
    let (width, height) = (width.max(1) as usize, height.max(1) as usize);
    let (yaw, pitch) = (orbit.yaw.to_radians(), orbit.pitch.to_radians());
    let outward = Vec3::new(pitch.cos() * yaw.cos(), pitch.cos() * yaw.sin(), pitch.sin());
    let half_height = (FIELD_OF_VIEW * 0.5).to_radians();
    let aspect = width as f32 / height as f32;
    let narrowest = (half_height.tan() * aspect.min(1.0)).atan();
    let fitting = model.radius * FIT_MARGIN / narrowest.sin();
    let eye = model.center + outward * fitting * orbit.distance;
    let forward = -outward;
    let right = forward.cross(Vec3::Z).normalize_or(Vec3::Y);
    let up = right.cross(forward);

    let mut canvas = Canvas {
        width: width * samples,
        height: height * samples,
        color: vec![[0.0; 4]; width * samples * height * samples],
        depth: vec![0.0; width * samples * height * samples],
        focal: (height * samples) as f32 * 0.5 / half_height.tan(),
        near: (model.radius * 0.01).max(0.05),
        light: Vec3::new(0.4, -0.6, 0.7).normalize(),
        one_sided,
    };
    let corners: Vec<Corner> = model
        .model
        .vertices
        .iter()
        .map(|vertex| {
            let offset = Vec3::from_array(vertex.position) - eye;
            let normal = Vec3::from_array(vertex.normal);
            Corner {
                view: Vec3::new(offset.dot(right), offset.dot(up), offset.dot(forward)),
                normal: Vec3::new(normal.dot(right), normal.dot(up), normal.dot(forward)),
                uv: Vec2::from_array(vertex.uv),
            }
        })
        .collect();

    let blended = |paint: &MeshPaint| paint.alpha.see_through();
    for see_through in [false, true] {
        for (mesh, paint) in model.model.meshes.iter().zip(&model.paints) {
            if blended(paint) != see_through {
                continue;
            }
            for triangle in mesh.indices.as_chunks::<3>().0 {
                let corner = |index: u32| corners.get(index as usize).copied();
                if let (Some(a), Some(b), Some(c)) = (corner(triangle[0]), corner(triangle[1]), corner(triangle[2])) {
                    canvas.triangle([a, b, c], paint);
                }
            }
        }
    }
    canvas.finish(samples)
}

impl Canvas {
    /// Draws a triangle, cut where it passes behind the camera.
    fn triangle(&mut self, corners: [Corner; 3], paint: &MeshPaint) {
        let mut shape: Vec<Corner> = Vec::with_capacity(4);
        for index in 0..3 {
            let (from, to) = (corners[index], corners[(index + 1) % 3]);
            let (inside, next_inside) = (from.view.z >= self.near, to.view.z >= self.near);
            if inside {
                shape.push(from);
            }
            if inside != next_inside {
                shape.push(from.mix(to, (self.near - from.view.z) / (to.view.z - from.view.z)));
            }
        }
        for index in 1..shape.len().saturating_sub(1) {
            self.fill([shape[0], shape[index], shape[index + 1]], paint);
        }
    }

    /// Where a corner lands in the picture, in pixels.
    fn project(&self, corner: &Corner) -> Vec2 {
        let scale = self.focal / corner.view.z;
        Vec2::new(
            self.width as f32 * 0.5 + corner.view.x * scale,
            self.height as f32 * 0.5 - corner.view.y * scale,
        )
    }

    /// Fills a triangle that lies wholly in front of the camera. Rows run downwards, so
    /// one that shows its front, whose corners run counter-clockwise, has a negative area.
    fn fill(&mut self, corners: [Corner; 3], paint: &MeshPaint) {
        let points = [
            self.project(&corners[0]),
            self.project(&corners[1]),
            self.project(&corners[2]),
        ];
        let area = (points[1] - points[0]).perp_dot(points[2] - points[0]);
        if area.abs() < 1e-6 || (area > 0.0 && self.one_sided && !paint.two_sided) {
            return;
        }
        let low = points[0].min(points[1]).min(points[2]);
        let high = points[0].max(points[1]).max(points[2]);
        let first_column = low.x.floor().max(0.0) as usize;
        let first_row = low.y.floor().max(0.0) as usize;
        let last_column = (high.x.ceil() as isize).min(self.width as isize - 1);
        let last_row = (high.y.ceil() as isize).min(self.height as isize - 1);
        if last_column < first_column as isize || last_row < first_row as isize {
            return;
        }
        let nearness = [0, 1, 2].map(|index| 1.0 / corners[index].view.z);
        let (cutoff, opacity, writes_depth) = match paint.alpha {
            AlphaMode::Opaque => (None, 1.0, true),
            AlphaMode::Test(reference) => (Some(reference), 1.0, true),
            AlphaMode::Blend(opacity) | AlphaMode::Add { opacity, .. } => (Some(FAINTEST_ALPHA), opacity, false),
        };
        let added = matches!(paint.alpha, AlphaMode::Add { .. });
        let clouds = paint.glow.as_deref().and_then(|glow| glow.clouds.as_ref());
        let directions = clouds.map(|_| texture_directions(&corners));
        for row in first_row..=last_row as usize {
            for column in first_column..=last_column as usize {
                let pixel = Vec2::new(column as f32 + 0.5, row as f32 + 0.5);
                let weights = [
                    (points[1] - pixel).perp_dot(points[2] - pixel) / area,
                    (points[2] - pixel).perp_dot(points[0] - pixel) / area,
                    (points[0] - pixel).perp_dot(points[1] - pixel) / area,
                ];
                if weights.iter().any(|weight| *weight < 0.0) {
                    continue;
                }
                let near = weights[0] * nearness[0] + weights[1] * nearness[1] + weights[2] * nearness[2];
                let slot = row * self.width + column;
                if near <= self.depth[slot] {
                    continue;
                }
                // Texture coordinates run evenly over the surface, not over the picture.
                let shares = [0, 1, 2].map(|index| weights[index] * nearness[index] / near);
                let uv = corners[0].uv * shares[0] + corners[1].uv * shares[1] + corners[2].uv * shares[2];
                let seen = || corners[0].view * shares[0] + corners[1].view * shares[1] + corners[2].view * shares[2];
                let [red, green, blue, texture_alpha] = match (clouds.zip(directions), &paint.texture) {
                    (Some((pictures, [along_u, along_v])), _) => {
                        let sight = seen().normalize_or_zero();
                        cloud_color(pictures, uv, Vec2::new(sight.dot(along_u), sight.dot(along_v)))
                    }
                    (None, Some(texture)) => sample(texture, uv),
                    (None, None) => [UNTEXTURED[0], UNTEXTURED[1], UNTEXTURED[2], 1.0],
                };
                let alpha = match paint.alpha {
                    AlphaMode::Opaque => 1.0,
                    AlphaMode::Test(_) => texture_alpha,
                    AlphaMode::Add {
                        texture_alpha: false, ..
                    } => opacity,
                    AlphaMode::Blend(_) | AlphaMode::Add { .. } => texture_alpha * opacity,
                };
                if cutoff.is_some_and(|cutoff| alpha < cutoff) {
                    continue;
                }
                let normal =
                    (corners[0].normal * shares[0] + corners[1].normal * shares[1] + corners[2].normal * shares[2])
                        .normalize_or_zero();
                let facing = normal.dot(-self.light) * 0.5 + 0.5;
                let light = if clouds.is_some() { 1.0 } else { 0.28 + 0.86 * facing * facing };
                let mut lit = [red * light, green * light, blue * light].map(|channel| channel.min(1.0));
                let glow = paint.glow.as_deref();
                if let Some(self_illum) = glow.and_then(|glow| glow.self_illum.as_ref()) {
                    let facing = normal.dot(-seen().normalize_or_zero());
                    lit = self_illum.shown(lit, [red, green, blue], texture_alpha, uv, facing);
                }
                if writes_depth {
                    self.color[slot] = [lit[0], lit[1], lit[2], 1.0];
                    self.depth[slot] = near;
                } else {
                    let under = self.color[slot];
                    let (keep, cover) = if added {
                        (1.0, lit.into_iter().fold(0.0, f32::max) * alpha)
                    } else {
                        (1.0 - alpha, alpha)
                    };
                    self.color[slot] = [
                        lit[0] * alpha + under[0] * keep,
                        lit[1] * alpha + under[1] * keep,
                        lit[2] * alpha + under[2] * keep,
                        (cover + under[3] * (1.0 - cover)).min(1.0),
                    ];
                }
                if let Some(emissive) = glow.and_then(|glow| glow.emissive.as_ref()) {
                    let [red, green, blue, cover] = &mut self.color[slot];
                    for (channel, light) in [red, green, blue].into_iter().zip(emissive.at(uv)) {
                        *channel = from_linear(value_to_linear(*channel) + light).min(1.0);
                        *cover = cover.max(*channel);
                    }
                }
            }
        }
    }

    /// Averages the drawing down by `samples` each way.
    fn finish(self, samples: usize) -> Picture {
        let (width, height) = (self.width / samples, self.height / samples);
        let mut rgba = Vec::with_capacity(width * height * 4);
        let count = (samples * samples) as f32;
        for row in 0..height {
            for column in 0..width {
                let mut sum = [0.0_f32; 4];
                for y in 0..samples {
                    for x in 0..samples {
                        let pixel = self.color[(row * samples + y) * self.width + column * samples + x];
                        for (total, channel) in sum.iter_mut().zip(pixel) {
                            *total += channel;
                        }
                    }
                }
                let alpha = sum[3] / count;
                for channel in &sum[..3] {
                    let straight = if alpha > 0.0 { channel / count / alpha } else { 0.0 };
                    rgba.push((straight.clamp(0.0, 1.0) * 255.0).round() as u8);
                }
                rgba.push((alpha.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        Picture {
            width: width as u32,
            height: height as u32,
            rgba,
        }
    }
}

/// A texture's colour and alpha at a texture coordinate, blended from the four texels
/// around it; the texture repeats.
fn sample(texture: &Texture, uv: Vec2) -> [f32; 4] {
    let (width, height) = (texture.pixel_width as usize, texture.pixel_height as usize);
    if width == 0 || height == 0 || texture.rgba.len() < width * height * 4 || !uv.is_finite() {
        return [UNTEXTURED[0], UNTEXTURED[1], UNTEXTURED[2], 1.0];
    }
    let x = uv.x.rem_euclid(1.0) * width as f32 - 0.5;
    let y = uv.y.rem_euclid(1.0) * height as f32 - 0.5;
    let (left, top) = (x.floor(), y.floor());
    let (across, down) = (x - left, y - top);
    let texel = |column: f32, row: f32| {
        let column = (column as isize).rem_euclid(width as isize) as usize;
        let row = (row as isize).rem_euclid(height as isize) as usize;
        let start = (row * width + column) * 4;
        [0, 1, 2, 3].map(|channel| f32::from(texture.rgba[start + channel]) / 255.0)
    };
    let corners = [
        texel(left, top),
        texel(left + 1.0, top),
        texel(left, top + 1.0),
        texel(left + 1.0, top + 1.0),
    ];
    [0, 1, 2, 3].map(|channel| {
        let upper = corners[0][channel] * (1.0 - across) + corners[1][channel] * across;
        let lower = corners[2][channel] * (1.0 - across) + corners[3][channel] * across;
        upper * (1.0 - down) + lower * down
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mallet_content::model::{ModelMesh, ModelVertex};

    /// A box with sides of 32 units whose triangles show outwards, or a part of its six
    /// sides: the one towards -X first, then +X, -Y, +Y, -Z and +Z.
    fn boxed(sides: std::ops::Range<usize>, two_sided: bool) -> LoadedModel {
        let corners = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
        let vertices = (0..8)
            .map(|corner| {
                let position = std::array::from_fn(|axis| if corner >> axis & 1 == 1 { 16.0 } else { -16.0 });
                ModelVertex {
                    position,
                    normal: position.map(|value: f32| value.signum() * 0.577),
                    uv: [0.0, 0.0],
                }
            })
            .collect();
        let mesh = ModelMesh {
            material: "tin".to_owned(),
            indices: corners[sides].iter().flat_map(|[a, b, c, d]| [*a, *b, *c, *a, *c, *d]).collect(),
        };
        LoadedModel {
            model: Model {
                vertices,
                meshes: vec![mesh],
                lods: Vec::new(),
                min: [-16.0; 3],
                max: [16.0; 3],
                rays: Default::default(),
            },
            details: ModelDetails::default(),
            paints: vec![MeshPaint {
                material: "tin".to_owned(),
                texture: None,
                alpha: AlphaMode::Opaque,
                missing: false,
                two_sided,
                glow: None,
            }],
            center: Vec3::ZERO,
            radius: 28.0,
        }
    }

    /// How many pixels of a picture taken from `yaw` degrees show the model.
    fn covered(model: &LoadedModel, yaw: f32, pitch: f32, one_sided: bool) -> usize {
        let orbit = Orbit {
            yaw,
            pitch,
            distance: 1.0,
        };
        let picture = render(model, orbit, 64, 64, 1, one_sided);
        picture.rgba.as_chunks::<4>().0.iter().filter(|pixel| pixel[3] > 0).count()
    }

    #[test]
    fn a_closed_model_looks_the_same_with_its_back_faces_left_out() {
        let whole = boxed(0..6, false);
        for (yaw, pitch) in [(35.0, 18.0), (200.0, -40.0), (90.0, 80.0)] {
            let orbit = Orbit {
                yaw,
                pitch,
                distance: 1.0,
            };
            let [as_game, both] = [true, false].map(|one_sided| render(&whole, orbit, 64, 64, 1, one_sided));
            assert!(as_game == both, "from yaw {yaw} and pitch {pitch}");
            assert!(covered(&whole, yaw, pitch, true) > 500);
        }
    }

    /// A picture of one colour, for a texture.
    fn plain(color: [u8; 4]) -> Texture {
        std::sync::Arc::new(mallet_content::vtf::Image {
            width: 1,
            height: 1,
            pixel_width: 1,
            pixel_height: 1,
            rgba: color.to_vec(),
        })
    }

    /// The colour in the middle of a picture of a box's side facing +X, painted in one
    /// colour with `glow`.
    fn painted(color: [u8; 4], glow: MeshGlow) -> [u8; 4] {
        let mut model = boxed(1..2, false);
        model.paints[0].texture = Some(plain(color));
        model.paints[0].glow = Some(Box::new(glow));
        let front = Orbit {
            yaw: 0.0,
            pitch: 0.0,
            distance: 1.0,
        };
        let picture = render(&model, front, 33, 33, 1, true);
        picture.rgba.as_chunks::<4>().0[33 * 16 + 16]
    }

    #[test]
    fn a_glowing_mesh_shows_its_own_colour_whatever_the_light() {
        let glow = |mask: GlowMask, picture: Option<Texture>| MeshGlow {
            clouds: None,
            self_illum: Some(SelfIllum {
                tint: [1.0; 3],
                mask,
                picture,
                fresnel: None,
            }),
            emissive: None,
        };
        let dark = painted([200, 100, 50, 255], MeshGlow::default());
        assert!(dark[0] < 190, "the light leaves {dark:?} of it");
        assert_eq!(painted([200, 100, 50, 255], glow(GlowMask::BaseAlpha, None)), [200, 100, 50, 255]);
        assert_eq!(painted([200, 100, 50, 0], glow(GlowMask::BaseAlpha, None)), dark);
        let by_red = painted([200, 100, 50, 0], glow(GlowMask::Texture, Some(plain([255, 0, 0, 255]))));
        assert_eq!((by_red[0], by_red[1], by_red[2]), (200, dark[1], dark[2]), "each colour has its own share");
        let by_alpha = |alpha: u8| painted([90, 60, 30, 0], glow(GlowMask::EnvmapMaskAlpha, Some(plain([0, 0, 0, alpha]))));
        assert!(by_alpha(32)[0].abs_diff(90) <= 1, "an eighth is the full glow");
        assert!(by_alpha(128)[0] > 150, "and half is brighter still");
    }

    #[test]
    fn an_emissive_blend_adds_its_light() {
        let glow = |second: [u8; 4], light: f32| MeshGlow {
            clouds: None,
            self_illum: None,
            emissive: Some(Emissive {
                maps: EmissiveMaps {
                    base: plain([0, 128, 255, 255]),
                    flow: plain([255; 4]),
                    second: plain(second),
                },
                light: [light; 3],
                offset: Vec2::ZERO,
            }),
        };
        let black = [0, 0, 0, 255];
        assert_eq!(painted(black, glow([255; 4], 1.0)), [0, 128, 255, 255]);
        assert_eq!(painted(black, glow([255, 0, 255, 255], 1.0)), [0, 0, 255, 255], "one texture times the other");
        assert_eq!(painted(black, glow([255; 4], 0.0)), black);
        let bright = painted(black, glow([255; 4], 8.0));
        assert_eq!((bright[0], bright[1], bright[2]), (0, 255, 255), "a strong tint leaves black alone");
    }

    #[test]
    fn a_face_seen_from_behind_shows_only_when_it_is_two_sided() {
        let toward_x = boxed(1..2, false);
        assert!(covered(&toward_x, 0.0, 0.0, true) > 500, "from the front");
        assert_eq!(covered(&toward_x, 180.0, 0.0, true), 0, "from behind");
        assert!(covered(&toward_x, 180.0, 0.0, false) > 500, "with the option off");
        assert!(covered(&boxed(1..2, true), 180.0, 0.0, true) > 500, "with a two-sided material");
    }
}
