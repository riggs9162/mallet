//! What debug mode's overlays and windows ask the renderer. Nothing here changes what it
//! draws, and nothing calls it while debug mode is off.

use mallet_vmf::geometry::Bounds;
use mallet_vmf::light::LightKind;

use super::*;
use crate::config::LightingOptions;

/// The longest side textures are loaded at; larger ones start at a smaller size of theirs.
const LOADED_SIDE: u32 = 512;
/// The widest a spotlight's cone can be, in degrees from its middle, for a single shadow
/// map to cover it.
const SINGLE_MAP_CONE: f64 = 60.0;

/// What became of something the renderer could have drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    Drawn,
    /// Outside what the camera sees.
    OutOfView,
    /// In view, but hidden behind something.
    Occluded,
    /// In view, but farther away than the prop shows.
    Faded,
}

/// One box of the world whose brush faces are drawn together.
#[derive(Clone, Copy, Debug)]
pub struct ChunkInfo {
    pub bounds: Bounds,
    pub triangles: usize,
    /// Draw calls it takes, one for each of its textures.
    pub batches: usize,
    pub fate: Fate,
}

/// One prop whose model is loaded.
#[derive(Clone, Copy, Debug)]
pub struct PropInfo {
    /// The prop's number among the scene's meshes.
    pub mesh: u32,
    pub bounds: Bounds,
    pub fate: Fate,
    /// The level of detail its distance asks for, 0 being the full model.
    pub level: usize,
    /// How many levels of detail the model has below the full one.
    pub levels: usize,
    /// Triangles of that level.
    pub triangles: usize,
    /// The prop's share of the draw calls its model takes: all copies of a model at one
    /// level of detail are drawn together. Zero for a prop that is not drawn.
    pub draw_calls: f32,
}

/// Which kind of shadow map a light has in the lighting preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowMap {
    /// The light casts no shadows, or there are no maps left for it.
    None,
    /// A small map, shared with other lights in one large picture.
    Small,
    /// Full maps of its own.
    Own,
}

/// One of the map's lights as the lighting preview takes it.
#[derive(Clone, Debug)]
pub struct LightInfo {
    /// The light's number among the map's lights.
    pub index: usize,
    pub origin: DVec3,
    /// How far it reaches before it is too dim to count.
    pub reach: f64,
    /// The brightest of its three colours.
    pub brightness: f64,
    /// Whether it is a sun, which lights everything.
    pub everywhere: bool,
    pub shadow: ShadowMap,
}

/// A texture on the graphics card.
#[derive(Clone, Debug)]
pub struct TextureInfo {
    /// The material it was loaded for.
    pub key: String,
    /// The size its file has.
    pub size: [u32; 2],
    /// Pictures the material takes: animation frames, bump maps, blend layers and so on.
    pub pictures: usize,
    /// Roughly how much graphics memory they take.
    pub bytes: u64,
}

/// A model on the graphics card.
#[derive(Clone, Debug)]
pub struct ModelInfo {
    pub key: String,
    pub triangles: usize,
    /// Levels of detail below the full one.
    pub levels: usize,
    /// Graphics memory its corners and triangles take, lower levels included.
    pub bytes: u64,
}

/// What one draw of a camera view left out, to judge boxes by just as that draw did.
struct Culling<'a> {
    planes: [Vec4; 6],
    matrix: Mat4,
    hidden: Option<&'a HashSet<occlusion::Occludee>>,
}

impl<'a> Culling<'a> {
    fn new(camera: &Camera3D, aspect: f32, hidden: Option<&'a HashSet<occlusion::Occludee>>) -> Self {
        let matrix = view_projection(camera, aspect);
        Self {
            planes: frustum_planes(matrix),
            matrix,
            hidden,
        }
    }

    /// Whether any of a box, with the margin culling adds, is nearer than the near plane.
    /// Such a box always counts as showing.
    fn crosses_near(&self, min: Vec3, max: Vec3) -> bool {
        let (low, high) = (min - occlusion::MARGIN, max + occlusion::MARGIN);
        (0..8).any(|corner| {
            let side = |axis: usize| if corner >> axis & 1 == 0 { low[axis] } else { high[axis] };
            let point = Vec4::new(side(0), side(1), side(2), 1.0);
            (self.matrix * point).w < crate::view3d::NEAR as f32
        })
    }

    fn occluded(&self, occludee: occlusion::Occludee, min: Vec3, max: Vec3) -> bool {
        self.hidden.is_some_and(|hidden| hidden.contains(&occludee)) && !self.crosses_near(min, max)
    }
}

fn bounds_of(min: Vec3, max: Vec3) -> Bounds {
    Bounds {
        min: min.as_dvec3(),
        max: max.as_dvec3(),
    }
}

/// Roughly how many bytes a picture of `size` takes with all its smaller sizes: DXT blocks
/// take half a byte a pixel without see-through parts and a byte with them, and pixels
/// kept whole take four.
fn picture_bytes(size: [u32; 2], see_through: bool, blocks: bool) -> u64 {
    let [mut width, mut height] = size.map(|side| side.max(1));
    while width.max(height) > LOADED_SIDE {
        (width, height) = ((width / 2).max(1), (height / 2).max(1));
    }
    let mut bytes = 0;
    loop {
        let (across, down) = (u64::from(width), u64::from(height));
        bytes += match (blocks, see_through) {
            (true, false) => across.div_ceil(4) * down.div_ceil(4) * 8,
            (true, true) => across.div_ceil(4) * down.div_ceil(4) * 16,
            (false, _) => across * down * 4,
        };
        if width == 1 && height == 1 {
            return bytes;
        }
        (width, height) = ((width / 2).max(1), (height / 2).max(1));
    }
}

/// Hands out shadow maps: the lights in `scored`, each with how much it matters, how many
/// full maps it needs and its place in the answer, get their own while fewer than `own`
/// have some and `layers` are left, and the next `small` a small one. The renderer also
/// lets lights keep the maps they have for a while, which this does not know about.
fn share_shadow_maps(
    mut scored: Vec<(f64, u32, usize)>,
    (own, small): (usize, usize),
    mut layers: u32,
) -> Vec<(usize, ShadowMap)> {
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (mut owned, mut shared) = (0, 0);
    let mut given = Vec::new();
    for (_, needs, index) in scored {
        if owned < own && needs <= layers {
            owned += 1;
            layers -= needs;
            given.push((index, ShadowMap::Own));
        } else if shared < small {
            shared += 1;
            given.push((index, ShadowMap::Small));
        }
    }
    given
}

impl Renderer3D {
    /// Changes whenever [`Self::chunk_info`] or [`Self::prop_info`] of camera slot `slot`
    /// may answer differently for the same view settings.
    pub fn culling_stamp(&self, slot: usize) -> u64 {
        signature(|hasher| {
            (self.seen_stamp(slot), self.face_stamp.get(), self.textures_version).hash(hasher);
            (self.mesh_lists.generation, self.mesh_lists.selection, self.gpu_models.len()).hash(hasher);
            self.drag_faces.as_ref().map(|drag| drag.key).hash(hasher);
        })
    }

    /// How camera slot `slot`'s latest draw left things out. What is hidden lags the
    /// camera by a frame or two, as it does in the view.
    fn culling(&self, slot: usize, camera: &Camera3D, aspect: f32) -> Culling<'_> {
        let hidden = self.seen.get(slot).and_then(Option::as_ref).map(|seen| &*seen.hidden);
        Culling::new(camera, aspect, hidden)
    }

    /// The chunks of the map's opaque faces and what became of each in camera slot `slot`,
    /// for `camera` in a viewport `aspect` times as wide as it is high.
    pub fn chunk_info(&self, slot: usize, camera: &Camera3D, aspect: f32) -> Vec<ChunkInfo> {
        let culling = self.culling(slot, camera, aspect);
        let mut chunks = Vec::new();
        for (mesh, skipped) in self.opaque_faces() {
            for chunk in &mesh.chunks {
                if skipped.is_some_and(|cells| cells.contains(&chunk.cell)) {
                    continue;
                }
                let fate = if !box_visible(&culling.planes, chunk.min, chunk.max) {
                    Fate::OutOfView
                } else if culling.occluded(occlusion::Occludee::Chunk(chunk.cell), chunk.min, chunk.max) {
                    Fate::Occluded
                } else {
                    Fate::Drawn
                };
                chunks.push(ChunkInfo {
                    bounds: bounds_of(chunk.min, chunk.max),
                    triangles: chunk.triangles,
                    batches: chunk.batches.len(),
                    fate,
                });
            }
        }
        chunks
    }

    /// The props with a loaded model and what became of each in camera slot `slot`, for
    /// `camera` in a viewport of `size` pixels that shows what `filter` lets through.
    /// Empty when the slot has not drawn this scene yet. A prop being dragged is judged
    /// where the map still has it.
    pub fn prop_info(
        &self,
        slot: usize,
        scene: &Scene,
        camera: &Camera3D,
        size: [u32; 2],
        filter: ViewFilter,
    ) -> Vec<PropInfo> {
        let lists = &self.mesh_lists;
        if lists.generation != scene.geometry_generation {
            return Vec::new();
        }
        let [width, height] = size.map(|side| side.max(1));
        let culling = self.culling(slot, camera, width as f32 / height as f32);
        let detail = PropDetail::new(filter, camera, width);
        let model_of = |key: &str| self.gpu_models.get(key).and_then(Option::as_ref);
        let models: Vec<Option<&GpuModel>> = lists.models.iter().map(|key| model_of(key)).collect();
        let mut copies: HashMap<(u32, usize), (usize, usize)> = HashMap::new();
        let mut props = Vec::with_capacity(lists.props.len());
        let mut kinds = Vec::with_capacity(lists.props.len());
        for prop in lists.props.iter().filter(|prop| filter.helpers || !prop.helper) {
            let Some(model) = models.get(prop.model as usize).copied().flatten() else {
                continue;
            };
            let distance = prop.origin.distance(detail.eye);
            let level = if detail.lod_per_unit > 0.0 {
                lod_level(model.lods.iter().map(|(switch, _)| switch), distance * detail.lod_per_unit)
            } else {
                0
            };
            let selected = || scene.meshes.get(prop.mesh as usize).is_some_and(|mesh| mesh.selected);
            let cell = occlusion::Occludee::Props(occlusion::cell(prop.min, prop.max));
            let fate = if !box_visible(&culling.planes, prop.min, prop.max) {
                Fate::OutOfView
            } else if detail.fades && faded(prop.fade_max, distance) {
                Fate::Faded
            } else if culling.occluded(cell, prop.min, prop.max) && !selected() {
                Fate::Occluded
            } else {
                Fate::Drawn
            };
            let shown = match level {
                0 => model,
                level => model_of(&model.lods[level - 1].1).unwrap_or(model),
            };
            if fate == Fate::Drawn {
                copies.entry((prop.model, level)).or_insert((0, shown.meshes.len())).0 += 1;
            }
            kinds.push((prop.model, level));
            props.push(PropInfo {
                mesh: prop.mesh,
                bounds: bounds_of(prop.min, prop.max),
                fate,
                level,
                levels: model.lods.len(),
                triangles: shown.triangles,
                draw_calls: 0.0,
            });
        }
        for (prop, kind) in props.iter_mut().zip(&kinds).filter(|(prop, _)| prop.fate == Fate::Drawn) {
            if let Some((count, calls)) = copies.get(kind) {
                prop.draw_calls = *calls as f32 / *count as f32;
            }
        }
        props
    }

    /// The map's own lights that the lighting preview shows under `options`, with the
    /// shadow maps they get for `camera` in a viewport `aspect` times as wide as it is
    /// high. The shadow maps are worked out anew by the renderer's rule, as the lights'
    /// own state is out of reach here, so near the limit they can differ from what it
    /// keeps. Lights being dragged count where the map has them, and the lights of glowing
    /// textures are left out.
    pub fn light_info(
        &self,
        scene: &Scene,
        options: &LightingOptions,
        camera: &Camera3D,
        aspect: f32,
    ) -> Vec<LightInfo> {
        let planes = frustum_planes(view_projection(camera, aspect));
        let cutoff = options.light_cutoff();
        let mut scored = Vec::new();
        let mut lights = Vec::new();
        for (index, light) in scene.lighting.lights.iter().enumerate() {
            let everywhere = light.kind == LightKind::Directional;
            let brightness = light.color(options.hdr).max_element();
            let left_out = (everywhere && !options.sun)
                || (light.dynamic && !options.dynamic_lights)
                || (light.starts_dark && !options.dark_lights)
                || brightness <= 0.0;
            let reach = light.reach(options.hdr, cutoff);
            if left_out || (!everywhere && reach <= 1.0) {
                continue;
            }
            if light.shadows && options.light_shadows && !everywhere {
                let distance = light.origin.distance(camera.position).max(64.0);
                let (low, high) = ((light.origin - reach).as_vec3(), (light.origin + reach).as_vec3());
                let in_view = if box_visible(&planes, low, high) { 1.0 } else { 0.1 };
                let single = match light.kind {
                    LightKind::Projected | LightKind::Surface => true,
                    LightKind::Spot => light.cone.is_some_and(|cone| cone.outer_degrees() <= SINGLE_MAP_CONE),
                    _ => false,
                };
                let score = brightness * light.falloff.at(distance) * in_view;
                scored.push((score, if single { 1 } else { 6 }, lights.len()));
            }
            lights.push(LightInfo {
                index,
                origin: light.origin,
                reach,
                brightness,
                everywhere,
                shadow: if everywhere && light.shadows && options.sun_shadows {
                    ShadowMap::Own
                } else {
                    ShadowMap::None
                },
            });
        }
        let budgets = (options.shadowed_light_count(), options.more_shadowed_count());
        let layers = self.device.limits().max_texture_array_layers.clamp(6, 256);
        for (index, shadow) in share_shadow_maps(scored, budgets, layers) {
            lights[index].shadow = shadow;
        }
        lights
    }

    /// Every texture on the graphics card, with roughly what it takes there.
    pub fn texture_info(&self) -> Vec<TextureInfo> {
        self.textures
            .iter()
            .filter(|(key, _)| key.as_str() != WHITE_KEY && key.as_str() != world_text::TEXTURE_KEY)
            .filter_map(|(key, texture)| Some((key, texture.as_ref()?)))
            .map(|(key, texture)| {
                let facts = &texture.facts;
                let extra = [
                    facts.diffuse_bump || facts.gloss.is_some_and(|gloss| gloss.bumped) || facts.four_way_bumps[0],
                    facts.four_way_bumps[1],
                    facts.detail.is_some(),
                    facts.two_textures,
                ];
                let layers = if facts.four_way_mix.is_some() { 3 } else { 0 };
                let pictures = texture.frames.len().max(1) + extra.into_iter().filter(|there| *there).count() + layers;
                let size = [texture.width as u32, texture.height as u32];
                TextureInfo {
                    key: key.clone(),
                    size,
                    pictures,
                    bytes: picture_bytes(size, texture.alpha.see_through(), self.blocks) * pictures as u64,
                }
            })
            .collect()
    }

    /// The materials without a texture that could be loaded, in order; then the second to
    /// fourth layers of blends without one. Displacements ask for every layer, whether or not
    /// their material has it, so most of those are no mistake.
    pub fn failed_materials(&self) -> [Vec<String>; 2] {
        let failed = self.textures.iter().filter(|(_, texture)| texture.is_none());
        let named = failed.map(|(key, _)| key.clone()).filter(|key| key != WHITE_KEY);
        let (mut layers, mut keys): (Vec<String>, Vec<String>) = named.partition(|key| split_layer_key(key).is_some());
        layers.sort();
        keys.sort();
        [keys, layers]
    }

    /// The materials whose textures are still on their way, in order.
    pub fn loading_materials(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.loading.iter().cloned().collect();
        keys.sort();
        keys
    }

    /// Every model on the graphics card with what it takes there.
    pub fn model_info(&self) -> Vec<ModelInfo> {
        let lower: HashSet<&str> = self
            .gpu_models
            .values()
            .flatten()
            .flat_map(|model| model.lods.iter().map(|(_, key)| key.as_str()))
            .collect();
        self.gpu_models
            .iter()
            .filter(|(key, _)| !lower.contains(key.as_str()))
            .filter_map(|(key, model)| Some((key, model.as_ref()?)))
            .map(|(key, model)| {
                let levels = model.lods.iter().filter_map(|(_, key)| self.gpu_models.get(key)?.as_ref());
                ModelInfo {
                    key: key.clone(),
                    triangles: model.triangles,
                    levels: model.lods.len(),
                    bytes: model.vertices.size()
                        + model.indices.size()
                        + levels.map(|level| level.indices.size()).sum::<u64>(),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_picture_bytes_count_every_size() {
        assert_eq!(picture_bytes([4, 4], false, true), 24);
        assert_eq!(picture_bytes([4, 4], true, true), 48);
        assert_eq!(picture_bytes([4, 4], true, false), 84);
        assert_eq!(picture_bytes([2048, 2048], false, true), picture_bytes([512, 512], false, true));
        assert_eq!(picture_bytes([0, 0], false, false), 4);
    }

    #[test]
    fn debug_shadow_maps_go_to_the_lights_that_matter_most() {
        let scored = vec![(1.0, 1, 0), (9.0, 6, 1), (5.0, 6, 2), (4.0, 1, 3), (0.5, 1, 4)];
        let given = share_shadow_maps(scored, (2, 2), 7);
        assert_eq!(
            given,
            [
                (1, ShadowMap::Own),
                (2, ShadowMap::Small),
                (3, ShadowMap::Own),
                (0, ShadowMap::Small),
            ],
            "a light that does not fit the layers left makes way for the next"
        );
    }

    #[test]
    fn debug_culling_shows_boxes_that_reach_the_camera() {
        let mut camera = Camera3D::new();
        camera.position = DVec3::ZERO;
        camera.yaw = 0.0;
        camera.pitch = 0.0;
        let chunk = occlusion::Occludee::Chunk([0, 0, 0]);
        let hidden = HashSet::from([chunk]);
        let culling = Culling::new(&camera, 1.0, Some(&hidden));
        assert!(culling.occluded(chunk, Vec3::new(100.0, -8.0, -8.0), Vec3::new(200.0, 8.0, 8.0)));
        assert!(!culling.occluded(chunk, Vec3::new(2.0, -8.0, -8.0), Vec3::new(200.0, 8.0, 8.0)));
        let other = occlusion::Occludee::Chunk([1, 0, 0]);
        assert!(!culling.occluded(other, Vec3::new(100.0, -8.0, -8.0), Vec3::new(200.0, 8.0, 8.0)));
    }
}
