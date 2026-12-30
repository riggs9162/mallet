//! The lighting preview: the camera view lit the way Source lights a map, from every
//! light entity, the sun and sky light, texture lights, self-illuminated materials,
//! projected textures, glows and fog. Tool textures stay full bright, as in Hammer++.
//!
//! Lights are gathered from the scene's lighting and the texture lights of `lights.rad`
//! whenever the map, the settings or a dragged light change, and are sorted into a grid
//! of world-space cells, so each pixel only adds up the lights that reach it. Shadows
//! come from shadow maps: one per sun covering the whole map, one per direction sky light
//! is traced from, and cube or spot maps for the lights nearest and brightest around the
//! camera, with small shadow maps in an atlas for many more lights past them, drawn a
//! few a frame. Lights stay where they are, so a shadow map is only drawn again when what
//! it shows changes. A map's 3D skybox gets its own sun shadows, so the map and the
//! skybox never shadow each other.
//!
//! With luxel detail, brush faces are lit the way the game lights them: once per luxel of
//! their lightmaps, at each face's lightmap scale. Every face's luxels sit in one atlas
//! texture, and lights are baked into it a batch each frame, every one with its own small
//! shadow maps, into a second texture shown once the bake is done. Moving the camera
//! needs no new lighting; faces are lit per pixel until the first bake is ready.
//!
//! Light bounced between surfaces is worked out on worker threads as VRAD's radiosity
//! does it (see [`super::bounce`]): the direct light at every patch is drawn on the
//! graphics card and read back, and the bounced light comes back as a patch atlas faces
//! read like their luxels and a grid of ambient cubes for models and displacements.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::f32::consts::FRAC_PI_2;
use std::hash::Hash;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32};
use eframe::wgpu::{self, util::DeviceExt};
use glam::{DVec3, Mat4, Vec2, Vec3, Vec4};
use mallet_content::{AlphaMode, MaterialLoader, Surface};
use mallet_vmf::geometry::Bounds;
use mallet_vmf::light::{
    pattern_brightness, texture_light_scale, Falloff, Light, LightKind, Receivers, MAX_REACH, QUADRATIC,
};
use mallet_vmf::lightmap::{pack_rows, LuxelGrid};

use super::bounce::{half, AtlasFace, BounceInput, BounceSetup, Bounced, Kind, Triangle};
use super::sight::{Sight, SightGrid, SightInput};
use super::{
    box_visible, frustum_planes, material_key, pipeline, signature, Batches, Depth, FaceMesh, FacePipelines, FaceVertex,
    GpuTexture, ModelInstanceData, ModelPipelines, RenderStats, Renderer3D, Translucent, COLOR_FORMAT, WHITE_KEY,
};
use crate::config::LightingOptions;
use crate::lighting::{HelperMode, LightingDetail, TextureLights, Tonemap};
use crate::scene::{Overlay, Owner, Scene, SceneFace, WireMesh};
use crate::view3d::Camera3D;

/// Depth format of shadow maps.
const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Pixels across each shadow map sky light is traced with.
const SKY_SHADOW_SIZE: u32 = 1024;
/// Pixels across the textures projected textures project, once scaled.
const COOKIE_SIZE: u32 = 256;
/// Texture lights are split into patches about this far apart, as VRAD chops faces.
const PATCH_SPACING: f64 = 128.0;
/// The most patches along one side of a texture light face.
const MAX_PATCH_SIDE: f64 = 8.0;
/// The widest spotlight cone, in degrees from its middle, that one shadow map covers;
/// wider ones get a cube of six.
const SINGLE_MAP_CONE: f64 = 60.0;
/// The most suns with shadows.
const MAX_SUNS: usize = 4;
/// The most light grid cells along one side.
const MAX_GRID_SIDE: f64 = 64.0;
/// The smallest light grid cell, in units.
const MIN_GRID_CELL: f64 = 64.0;
/// Stands for "no cap" in the shader, which has no infinity.
const NO_CAP: f32 = 1.0e30;
/// How much more a light that already has shadow maps counts when choosing which lights
/// get them, so the choice does not flicker between two lights.
const KEEP_BONUS: f64 = 1.5;
/// Depth format of the atlas of small shadow maps: half the memory of the others, and
/// enough to keep light from shining through walls.
const ATLAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth16Unorm;
/// Pixels along each side of a layer of the small shadow map atlas.
const ATLAS_SIDE: u32 = 2048;
/// The most small shadow maps drawn in one frame, so a map full of lights fills them in
/// over a few frames instead of stalling one.
const ATLAS_TILES_PER_FRAME: usize = 96;
/// Shadow casters are grouped into cubes this many units across, so the shadow maps of
/// small lights only draw the few around them.
const CASTER_CHUNK: f32 = 512.0;
/// How shadow caster positions are laid out for the shadow map shaders.
const POSITION_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];
/// Format of baked luxel light.
const LUXEL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The most luxels along one side of a face; bigger faces get coarser luxels.
const MAX_FACE_LUXELS: u32 = 256;
/// The most luxels the atlas holds; maps with more get coarser luxels everywhere.
const MAX_LUXELS: usize = 1 << 22;
/// Room the smallest face takes in the atlas at the coarsest luxels, three along each side
/// when its corners fall between them.
const LEAST_FACE_LUXELS: usize = 9;
/// Texels along each side of the largest luxel atlas.
const MAX_LUXEL_SIDE: u32 = 8192;
/// Faces with luxels are found by the cubes of this many units they touch.
const LUXEL_CELL: f32 = 1024.0;
/// Small shadow map tiles kept for the lights being baked into luxels.
const BAKE_TILES: u32 = 96;
/// The most lights baked into luxels in one frame.
const BAKE_LIGHTS: usize = 48;
/// How the rectangles of luxels a bake lights are laid out for the bake shader.
/// Luxels across the patches of bounced light on faces with luxels, VRAD's default chop.
const BOUNCE_PATCH: f64 = 4.0;
/// The most share of light any colour of a surface reflects, as VRAD clamps it.
const MOST_REFLECTIVITY: f32 = 0.99;
/// Patches of bounced light in the atlas before they get coarser.
const MAX_BOUNCE_PATCHES: usize = 1 << 16;
/// The most patches of bounced light in the atlas of a map with so many faces that
/// coarser patches alone do not fit them into [`MAX_BOUNCE_PATCHES`].
const MOST_BOUNCE_PATCHES: usize = 1 << 18;
/// Texels across a row of the target the direct light at each patch is drawn into.
const PATCH_ROW: u32 = 1024;
/// Format of the target the direct light at each patch is drawn into, read back.
const PATCH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// Bytes of one patch's vertex: its point, normal, place in clip space and face number.
const PATCH_VERTEX: u64 = 9 * 4;
const PATCH_ATTRIBUTES: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Uint32];

/// Where the shader reads the farthest sky faces of a sky cut, in its own bind group 2.
const SKY_CUT_BINDING: u32 = 20;

const RECT_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x4];
/// The six faces of a cube shadow map: the way each looks and its up direction, in the
/// order the shader picks them: +X, -X, +Y, -Y, +Z, -Z.
const CUBE_FACES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::Z),
    (Vec3::NEG_X, Vec3::Z),
    (Vec3::Y, Vec3::Z),
    (Vec3::NEG_Y, Vec3::Z),
    (Vec3::Z, Vec3::X),
    (Vec3::NEG_Z, Vec3::X),
];

/// What the lighting preview needs from the editor besides the scene.
#[derive(Clone, Copy)]
pub struct LightingInput<'a> {
    pub options: &'a LightingOptions,
    pub texture_lights: &'a Arc<TextureLights>,
}

/// What the latest lighting preview frame used, for the status and AI agents.
#[derive(Clone, Copy, Debug, Default)]
pub struct LightingStats {
    /// Lights lighting the preview, texture light patches included.
    pub lights: usize,
    pub texture_lights: usize,
    /// Suns and dragged lights, which every pixel adds up.
    pub everywhere: usize,
    pub grid_cells: usize,
    /// The most lights any grid cell holds.
    pub busiest_cell: usize,
    /// Lights with their own shadow maps, suns included.
    pub shadowed: usize,
    /// Lights with small shadow maps.
    pub small_shadowed: usize,
    /// Lights still waiting for their small shadow maps to be drawn.
    pub waiting: usize,
    /// Shadow map layers and small shadow maps there is room for.
    pub shadow_layers: usize,
    /// Shadow maps drawn for the latest frame, small ones included.
    pub shadow_maps_drawn: usize,
    pub glows: usize,
    /// Where the map's 3D skybox is, which gets its own sun shadows.
    pub skybox: Option<Bounds>,
    /// Luxels of the faces' lightmaps, 0 when faces are lit per pixel.
    pub luxels: usize,
    /// How many times coarser than the faces ask the luxels are, to fit the atlas.
    pub luxel_scale: f64,
    /// How much of a bake of luxel lighting is done, from 0 to 1, while one runs.
    pub baking: Option<f32>,
    /// Whether faces show their baked luxels.
    pub luxels_shown: bool,
    /// Patches and ambient cubes of bounced light.
    pub bounce_patches: usize,
    pub bounce_cubes: usize,
    /// Whether bounced light shows, and whether it is being worked out.
    pub bounce_shown: bool,
    pub bounce_working: bool,
    /// The patches' average share of light reflected, and the average bounced light
    /// arriving at them, as the latest bounce worked it out.
    pub bounce_reflectivity: f32,
    pub bounce_average: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuLight {
    position: [f32; 4],
    direction: [f32; 4],
    color: [f32; 4],
    falloff: [f32; 4],
    fade: [f32; 4],
    shadow: [f32; 4],
    extra: [f32; 4],
    routing: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuFrame {
    eye: [f32; 4],
    fill: [f32; 4],
    sky_light: [f32; 4],
    fog_color: [f32; 4],
    fog_color2: [f32; 4],
    fog_dir: [f32; 4],
    fog_range: [f32; 4],
    grid_origin: [f32; 4],
    grid_size: [u32; 4],
    options: [u32; 4],
    shadow: [f32; 4],
    sky_shadow: [f32; 4],
    atlas: [u32; 4],
    skybox_min: [f32; 4],
    skybox_max: [f32; 4],
    luxels: [u32; 4],
    bounce_origin: [f32; 4],
    bounce_size: [u32; 4],
    face_grid: [f32; 4],
}

/// Bytes in one glow vertex.
pub(super) const GLOW_VERTEX_SIZE: usize = std::mem::size_of::<GlowVertex>();

/// One corner of a glow or beam, drawn additively.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GlowVertex {
    position: [f32; 3],
    color: [f32; 4],
    shape: [f32; 3],
}

/// A light ready for the preview: its colour this frame, how far it reaches, and
/// whether every pixel adds it up instead of finding it through the grid.
#[derive(Clone)]
struct PreviewLight {
    light: Light,
    color: DVec3,
    reach: f64,
    everywhere: bool,
    casts: bool,
    /// Identifies the light's placement and shape, so its shadow maps are kept while it
    /// does not change.
    key: u64,
}

/// Where a cell's count of lights keeps how many of them are not baked into luxels,
/// above the count of all its lights. A cell lists at most 256 lights.
const CELL_LIVE_SHIFT: u32 = 16;

/// The part of a cell's count that is the count of all its lights.
const CELL_COUNT: u32 = (1 << CELL_LIVE_SHIFT) - 1;

/// What a part of a cell has for the number of lights that reach its props while
/// nobody has looked: props there add up every light the cell lists.
const NO_SIGHT: u32 = u32::MAX;

/// How long the lights, the props and what blocks light must stay as they are before a
/// search for the lights that reach props starts.
const SIGHT_DELAY: Duration = Duration::from_millis(400);

/// How long the map must stay as it is before bounced light's patches are made again.
const BOUNCE_DELAY: Duration = Duration::from_millis(400);

/// How many of the sun's and the sky light's shadow maps have their changed part drawn
/// again in one frame; the others follow in the next frames.
const REDRAW_FLAT: usize = 4;

/// How long the faces and their textures must stay as they are before the luxels are
/// laid out again, so that a run of edits lays them out once.
const LAYOUT_DELAY: Duration = Duration::from_millis(300);

/// How long a frame goes on drawing again the shadow maps of single lights that an edit
/// made stale, and how many of their small ones it draws again at most. The rest keep
/// their old picture for a few frames more, so an edit beside many lights does not hold
/// up the frame after it.
const REDRAW_TIME: Duration = Duration::from_millis(4);
const REDRAW_TILES: usize = 8;

/// How long, at most and at least, a frame is meant to spend drawing small shadow maps,
/// those of a bake among them, while the last bake is still on show: the lights baked
/// each frame are made fewer above the first and more below the second.
const BAKE_PACE: [Duration; 2] = [Duration::from_millis(6), Duration::from_millis(3)];

/// Lights sorted into world-space cells, each listing the lights that reach it.
#[derive(Default)]
struct Grid {
    origin: Vec3,
    cell: f32,
    size: [u32; 3],
    /// For each cell, where its lights start in `indices` and how many there are; the
    /// lights that are not baked into luxels come first, and their number is in the
    /// count from [`CELL_LIVE_SHIFT`] up, so a face that shows its luxels adds up only
    /// those.
    cells: Vec<[u32; 2]>,
    indices: Vec<u32>,
    busiest: usize,
}

impl Grid {
    /// The grid as the search for the lights that reach props counts its cells.
    fn sight_grid(&self) -> SightGrid {
        SightGrid::new(self.origin, self.cell, self.size)
    }
}

/// A storage buffer that grows as needed.
struct Storage {
    buffer: wgpu::Buffer,
    size: u64,
    label: &'static str,
}

impl Storage {
    fn new(device: &wgpu::Device, label: &'static str) -> Self {
        Self {
            buffer: storage_buffer(device, label, 256),
            size: 256,
            label,
        }
    }

    /// Writes `bytes` at the start, replacing the buffer with a larger one when they do
    /// not fit. Returns whether it was replaced.
    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) -> bool {
        let needed = (bytes.len() as u64).max(16);
        let replaced = needed > self.size;
        if replaced {
            self.size = needed.next_power_of_two();
            self.buffer = storage_buffer(device, self.label, self.size);
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, 0, bytes);
        }
        replaced
    }
}

fn storage_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// One shadow map of a [`ShadowSet`], with the camera matrix it is drawn from.
struct ShadowLayer {
    target: wgpu::TextureView,
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// What the layer was last drawn for, and the count of [`CasterChanges`] it was
    /// drawn at.
    content: Option<u64>,
    drawn: u64,
}

/// Shadow maps of one size in one texture array.
struct ShadowSet {
    size: u32,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    layers: Vec<ShadowLayer>,
}

impl ShadowSet {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, size: u32, count: u32, label: &str) -> Self {
        let count = count.max(1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: count,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SHADOW_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let layers = (0..count)
            .map(|layer| {
                let target = texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                });
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: std::mem::size_of::<[f32; 16]>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                });
                ShadowLayer {
                    target,
                    buffer,
                    group,
                    content: None,
                    drawn: 0,
                }
            })
            .collect();
        Self {
            size,
            _texture: texture,
            view,
            layers,
        }
    }
}

/// An RGBA texture array sampled by the shader: projected textures or skybox faces.
pub(super) struct ImageArray {
    _texture: wgpu::Texture,
    pub(super) view: wgpu::TextureView,
}

impl ImageArray {
    /// Uploads square layers of `size` pixels; at least one white layer when there are none.
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue, size: u32, layers: &[Vec<u8>], label: &str) -> Self {
        let white = vec![255u8; (size * size * 4) as usize];
        let layers: Vec<&[u8]> = if layers.is_empty() {
            vec![&white]
        } else {
            layers.iter().map(Vec::as_slice).collect()
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: layers.len() as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (layer, pixels) in layers.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * 4),
                    rows_per_image: Some(size),
                },
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        Self {
            _texture: texture,
            view,
        }
    }
}

/// Small shadow maps for the lights past the nearest few: square tiles packed into the
/// layers of one depth texture array, each drawn from its own camera.
struct ShadowAtlas {
    /// Pixels across one tile; 0 for an atlas with no tiles.
    tile: u32,
    /// Tiles along each side of a layer.
    per_row: u32,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// Each layer on its own, to draw into.
    targets: Vec<wgpu::TextureView>,
    tiles: Vec<AtlasTile>,
}

/// One small shadow map: its camera and what it was last drawn for.
struct AtlasTile {
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
    /// What the tile was last drawn for, and the count of [`CasterChanges`] it was drawn
    /// at.
    content: Option<u64>,
    drawn: u64,
}

impl ShadowAtlas {
    /// An atlas of `layers` layers of tiles `tile` pixels across; with no tiles or no
    /// layers, a tiny one that holds nothing.
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, tile: u32, layers: u32) -> Self {
        let (tile, per_row, layers) = if tile == 0 || layers == 0 {
            (0, 1, 1)
        } else {
            (tile, (ATLAS_SIDE / tile).max(1), layers)
        };
        let side = (per_row * tile).max(1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mallet small shadows"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ATLAS_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let targets = (0..layers)
            .map(|layer| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let count = if tile == 0 { 0 } else { per_row * per_row * layers };
        let tiles = (0..count)
            .map(|_| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("mallet small shadow"),
                    size: std::mem::size_of::<[f32; 16]>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("mallet small shadow"),
                    layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                });
                AtlasTile {
                    buffer,
                    group,
                    content: None,
                    drawn: 0,
                }
            })
            .collect();
        Self {
            tile,
            per_row,
            _texture: texture,
            view,
            targets,
            tiles,
        }
    }

    /// Tiles in one layer.
    fn per_layer(&self) -> u32 {
        self.per_row * self.per_row
    }

    /// The tile size and layer count it was made with: zeros when it holds nothing.
    fn shape(&self) -> (u32, u32) {
        if self.tile == 0 {
            (0, 0)
        } else {
            (self.tile, self.targets.len() as u32)
        }
    }
}

/// Which part of the map something is in: the map itself, or its 3D skybox, which the
/// game draws behind the sky and lights on its own, so neither shadows the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Zone {
    Map,
    Skybox,
}

/// Where the 3D skybox is, and how far the rest of the map reaches.
#[derive(Clone, Copy, Debug)]
struct Zones {
    skybox: Option<Bounds>,
    map: Bounds,
}

/// Where shadow casters changed lately, so that only the shadow maps that look at those
/// places are drawn again after an edit, where every one of them used to be.
struct CasterChanges {
    /// The scene's geometry generation the list has followed the changes to.
    generation: u64,
    /// Counts the edits followed. A shadow map remembers the count it was drawn at.
    revision: u64,
    /// A shadow map drawn before this count may have missed a change the list no longer
    /// holds, and is drawn again whatever it looks at.
    floor: u64,
    /// The boxes that changed, each with the count it changed at, oldest first.
    boxes: Vec<(u64, Vec3, Vec3)>,
}

impl CasterChanges {
    /// The most boxes kept; past that the older half is forgotten.
    const MOST: usize = 512;
    /// An edit that changes more boxes than this is noted as the one box around them
    /// all, so that moving a whole instance does not push every older edit off the list.
    const MERGED: usize = 64;
    /// How far a changed box is widened, in units, to make up for rounding.
    const SLACK: f32 = 1.0;
    /// How far the changed part of a shadow map is widened, in its pixels.
    const MARGIN: f32 = 2.0;

    /// A list that knows of no scene yet, so the first one counts as changed all over.
    fn unknown() -> Self {
        Self {
            generation: u64::MAX,
            revision: 0,
            floor: 0,
            boxes: Vec::new(),
        }
    }

    /// Takes in what changed in `scene` since the last call: the boxes of the changed
    /// meshes as they are now and where they were, props included, or everything when
    /// the scene does not say which meshes changed.
    fn follow(&mut self, scene: &Scene) {
        if self.generation == scene.geometry_generation {
            return;
        }
        self.revision += 1;
        let changed = super::changed_meshes(scene, self.generation);
        match changed.zip(super::places_left(scene, self.generation)) {
            Some(((changed, _), left)) => {
                let now = changed
                    .iter()
                    .filter_map(|at| scene.meshes.get(*at))
                    .flat_map(|mesh| [mesh.bounds, mesh.geometry_bounds]);
                let held = self.boxes.len();
                for bounds in now.chain(left).filter(|bounds| !bounds.is_empty()) {
                    let slack = Vec3::splat(Self::SLACK);
                    self.boxes
                        .push((self.revision, bounds.min.as_vec3() - slack, bounds.max.as_vec3() + slack));
                }
                if self.boxes.len() - held > Self::MERGED {
                    let around = self.boxes[held..]
                        .iter()
                        .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), (_, min, max)| {
                            (low.min(*min), high.max(*max))
                        });
                    self.boxes.truncate(held);
                    self.boxes.push((self.revision, around.0, around.1));
                }
                if self.boxes.len() > Self::MOST {
                    let gone = self.boxes.len() - Self::MOST / 2;
                    self.floor = self.boxes[gone - 1].0;
                    self.boxes.drain(..gone);
                }
            }
            None => {
                self.floor = self.revision;
                self.boxes.clear();
            }
        }
        self.generation = scene.geometry_generation;
    }

    /// Whether the list reaches back to a shadow map drawn at count `drawn`. One it does
    /// not reach back to may show anything, and is drawn again as if it never had been:
    /// at once, with its light waiting for it, where a map that only looks at a known
    /// change stays in use until its turn comes.
    fn reaches(&self, drawn: u64) -> bool {
        drawn >= self.floor
    }

    /// The boxes that changed after a shadow map was drawn at count `drawn`; `None` when
    /// the list does not reach back that far, and anything may have changed.
    fn since(&self, drawn: u64) -> Option<&[(u64, Vec3, Vec3)]> {
        if drawn < self.floor {
            return None;
        }
        let first = self.boxes.partition_point(|(at, ..)| *at <= drawn);
        Some(&self.boxes[first..])
    }

    /// Whether a shadow map drawn at count `drawn`, looking out through `planes`, looks
    /// at a place that changed since.
    fn seen_through(&self, drawn: u64, planes: &[Vec4; 6]) -> bool {
        self.since(drawn)
            .is_none_or(|boxes| boxes.iter().any(|(_, min, max)| box_visible(planes, *min, *max)))
    }

    /// The part of a shadow map that looks at places changed since it was drawn at count
    /// `drawn`, as a rectangle of its pixels (left, top, width, height); `None` when it
    /// looks at none. The map is `size` pixels across and looks along a fixed direction
    /// through `matrix`, as the sun's and the sky light's do, so a box in the world
    /// covers the same pixels wherever it is along that direction.
    fn region(&self, drawn: u64, matrix: Mat4, size: u32) -> Option<[u32; 4]> {
        let Some(boxes) = self.since(drawn) else {
            return Some([0, 0, size, size]);
        };
        let planes = frustum_planes(matrix);
        let side = size as f32;
        let (mut low, mut high) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        for (_, min, max) in boxes.iter().filter(|(_, min, max)| box_visible(&planes, *min, *max)) {
            for corner in 0..8u32 {
                let pick = |axis: usize| if corner >> axis & 1 == 0 { min[axis] } else { max[axis] };
                let clip = matrix * Vec4::new(pick(0), pick(1), pick(2), 1.0);
                let at = Vec2::new(clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5) * side;
                low = low.min(at);
                high = high.max(at);
            }
        }
        let low = (low - Vec2::splat(Self::MARGIN)).max(Vec2::ZERO).floor();
        let high = (high + Vec2::splat(Self::MARGIN)).min(Vec2::splat(side)).ceil();
        let extent = high - low;
        (extent.x >= 1.0 && extent.y >= 1.0).then(|| [low.x as u32, low.y as u32, extent.x as u32, extent.y as u32])
    }
}

/// The part of a shadow map `size` pixels across that is worth drawing on its own: a
/// `region` that covers less than half of it. A larger one is drawn as the whole map.
fn part_of_map(region: [u32; 4], size: u32) -> Option<[u32; 4]> {
    let [_, _, width, height] = region;
    (u64::from(width) * u64::from(height) * 2 < u64::from(size) * u64::from(size)).then_some(region)
}

/// The matrix that stretches the rectangle `region` of a shadow map `size` pixels across
/// over the whole of clip space, for finding what is drawn into that rectangle.
fn region_crop([left, top, width, height]: [u32; 4], size: u32) -> Mat4 {
    let side = size as f32;
    let (x0, x1) = (2.0 * left as f32 / side - 1.0, 2.0 * (left + width) as f32 / side - 1.0);
    let (y0, y1) = (1.0 - 2.0 * (top + height) as f32 / side, 1.0 - 2.0 * top as f32 / side);
    let scale = Vec3::new(2.0 / (x1 - x0), 2.0 / (y1 - y0), 1.0);
    let shift = Vec3::new(-(x1 + x0) / (x1 - x0), -(y1 + y0) / (y1 - y0), 0.0);
    Mat4::from_translation(shift) * Mat4::from_scale(scale)
}

/// The faces that block light, in buffers of their own for drawing shadow maps: opaque
/// faces as bare positions drawn a chunk at a time, and alpha-tested faces with their
/// textures. They are kept apart for each chunk of the cached map faces, so an edit makes
/// only the casters of its chunks anew. Faces of the 3D skybox are told apart from the
/// map's.
struct Casters {
    /// What every chunk's casters depend on besides its faces: the textures' version and
    /// where the 3D skybox is.
    key: u64,
    /// The count of [`Renderer3D::face_stamp`] the chunks were last brought up to.
    stamp: u64,
    /// Counts the times any chunk's casters were made, for the bakes and the bounced
    /// light that are worked out from them.
    revision: u64,
    cells: HashMap<[i32; 3], CasterCell>,
}

/// The casters among one chunk of the cached map faces.
struct CasterCell {
    min: Vec3,
    max: Vec3,
    positions: wgpu::Buffer,
    tested: wgpu::Buffer,
    chunks: Vec<CasterChunk>,
    /// The corners of the opaque and sky faces, three to a triangle, for the rays that
    /// find which lights reach the props.
    blockers: Arc<Vec<[f32; 3]>>,
    /// The chunk's triangles as bounced light's rays meet them, and the share of light
    /// each of its lit faces reflects. Bounced light takes them from here when it starts
    /// over after an edit, where it used to look at every triangle of the map again.
    bounce: Arc<Vec<Triangle>>,
    reflects: Arc<Vec<(u32, Vec3)>>,
}

/// The casters of one zone in one cube of the world. Its sky faces follow its opaque
/// faces, so both draw at once when sky blocks the light, and are wound the way they
/// face.
struct CasterChunk {
    min: Vec3,
    max: Vec3,
    zone: Zone,
    solid: Range<u32>,
    sky: Range<u32>,
    tested: Vec<(String, Range<u32>)>,
}

/// The triangles of one [`CasterChunk`] before upload.
struct CasterBucket {
    min: Vec3,
    max: Vec3,
    solid: Vec<[f32; 3]>,
    sky: Vec<[f32; 3]>,
    tested: HashMap<String, Vec<FaceVertex>>,
}

/// What a shadow map is drawn for: just one zone's casters or all of them, and whether
/// sky faces block its light. VRAD stops every light at the sky but the sun and the sky
/// light, which come in through it.
#[derive(Clone, Copy)]
struct Blockers {
    zone: Option<Zone>,
    sky: bool,
}

/// Lets the sun and the sky light in through sky faces whatever lies behind them, as
/// VRAD's rays do when the first face they hit is sky. Light only comes in through the
/// side of a sky face the map sees, the side facing away from the light. A shadow map
/// that does not stop at the sky finds, in each texel, the nearest such sky face (where
/// light enters), the first sky face facing the light past it (where it would leave), and
/// the farthest entering sky face before that, then draws every caster but those nearer
/// the light than that sky, such as the nodraw back of a sky brush. Texels without sky
/// keep every caster, and sky on the far side of the map cuts nothing.
struct SkyCut {
    layout: wgpu::BindGroupLayout,
    entry: wgpu::RenderPipeline,
    exit: wgpu::RenderPipeline,
    far: wgpu::RenderPipeline,
    casters: CasterPipelines,
    targets: HashMap<u32, CutTarget>,
}

/// One depth texture of a [`SkyCut`], with the bind group the next pass reads it from.
struct CutDepth {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    group: wgpu::BindGroup,
}

/// The depth textures of a [`SkyCut`] for shadow maps of one size: where light enters
/// through the sky, where it would leave, and the sky that cuts casters.
struct CutTarget {
    entry: CutDepth,
    exit: CutDepth,
    cut: CutDepth,
}

impl SkyCut {
    /// Makes the depth texture for shadow maps `size` texels across, if there is none.
    fn ensure(&mut self, device: &wgpu::Device, size: u32) {
        if self.targets.contains_key(&size) {
            return;
        }
        let depth = || {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mallet sky cut"),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SHADOW_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mallet sky cut"),
                layout: &self.layout,
                entries: &[view_entry(SKY_CUT_BINDING, &view)],
            });
            CutDepth {
                _texture: texture,
                view,
                group,
            }
        };
        self.targets.insert(
            size,
            CutTarget {
                entry: depth(),
                exit: depth(),
                cut: depth(),
            },
        );
    }
}

impl CasterCell {
    /// Sorts the opaque, sky and alpha-tested faces of one chunk of the cached map faces
    /// into caster chunks, by zone and by which cube the middle of each triangle falls in.
    /// Tool, translucent, water and entity box faces never block light, and are left out, as are
    /// the `shadowless` faces of brush entities that do not cast shadows. `None` when
    /// nothing in the chunk blocks light.
    fn build(
        renderer: &Renderer3D,
        faces: &super::CellFaces,
        skybox: Option<&Bounds>,
        shadowless: &HashSet<u32>,
    ) -> Option<Self> {
        let mut buckets: HashMap<(Zone, [i32; 3]), CasterBucket> = HashMap::new();
        let mut bounce = Vec::new();
        let mut reflects: HashMap<u32, Vec3> = HashMap::new();
        for (texture_key, vertices) in &faces.by_texture {
            let texture = renderer.texture_for(texture_key);
            let passes = texture.surface == Surface::Tool || texture.alpha.see_through() || texture.is_water();
            if texture_key == WHITE_KEY || passes {
                continue;
            }
            let sky = texture.surface == Surface::Sky;
            let tested = !sky && matches!(texture.alpha, AlphaMode::Test(_));
            let kind = match texture.surface {
                Surface::Sky => Kind::Sky,
                Surface::Normal if !texture.facts.unlit => Kind::Lit,
                _ => Kind::Blocker,
            };
            let reflected = Vec3::from(texture.facts.reflectivity).clamp(Vec3::ZERO, Vec3::splat(MOST_REFLECTIVITY));
            for triangle in vertices.as_chunks::<3>().0 {
                if shadowless.contains(&triangle[0].face) {
                    continue;
                }
                let corners = triangle.iter().map(|vertex| Vec3::from(vertex.position));
                let middle = corners.clone().sum::<Vec3>() / 3.0;
                let zone = zone_of(skybox, middle.as_dvec3());
                if let Some(met) = bounce_triangle(triangle, kind).filter(|_| zone == Zone::Map) {
                    if kind == Kind::Lit {
                        reflects.insert(met.face, reflected);
                    }
                    bounce.push(met);
                }
                let cube = (middle / CASTER_CHUNK).floor().as_ivec3().to_array();
                let bucket = buckets.entry((zone, cube)).or_insert_with(|| CasterBucket {
                    min: Vec3::splat(f32::INFINITY),
                    max: Vec3::splat(f32::NEG_INFINITY),
                    solid: Vec::new(),
                    sky: Vec::new(),
                    tested: HashMap::new(),
                });
                for corner in corners {
                    bucket.min = bucket.min.min(corner);
                    bucket.max = bucket.max.max(corner);
                }
                if tested {
                    bucket
                        .tested
                        .entry(texture_key.clone())
                        .or_default()
                        .extend_from_slice(triangle);
                } else if sky {
                    let [a, b, c] = triangle.each_ref().map(|vertex| Vec3::from(vertex.position));
                    let facing = (b - a).cross(c - a).dot(Vec3::from(triangle[0].normal));
                    let order = if facing < 0.0 { [a, c, b] } else { [a, b, c] };
                    bucket.sky.extend(order.map(|corner| corner.to_array()));
                } else {
                    bucket.solid.extend(triangle.iter().map(|vertex| vertex.position));
                }
            }
        }
        if buckets.is_empty() {
            return None;
        }
        let mut positions: Vec<[f32; 3]> = Vec::new();
        let mut tested_vertices: Vec<FaceVertex> = Vec::new();
        let mut chunks = Vec::with_capacity(buckets.len());
        let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for ((zone, _), bucket) in buckets {
            let start = positions.len() as u32;
            positions.extend_from_slice(&bucket.solid);
            let solid = start..positions.len() as u32;
            positions.extend_from_slice(&bucket.sky);
            let sky = solid.end..positions.len() as u32;
            let mut tested = Vec::with_capacity(bucket.tested.len());
            for (texture_key, vertices) in bucket.tested {
                let start = tested_vertices.len() as u32;
                tested_vertices.extend_from_slice(&vertices);
                tested.push((texture_key, start..tested_vertices.len() as u32));
            }
            min = min.min(bucket.min);
            max = max.max(bucket.max);
            chunks.push(CasterChunk {
                min: bucket.min,
                max: bucket.max,
                zone,
                solid,
                sky,
                tested,
            });
        }
        let upload = |label: &str, bytes: &[u8]| {
            renderer.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: if bytes.is_empty() { &[0u8; 16] } else { bytes },
                usage: wgpu::BufferUsages::VERTEX,
            })
        };
        Some(Self {
            min,
            max,
            positions: upload("mallet shadow casters", bytemuck::cast_slice(&positions)),
            tested: upload(
                "mallet alpha-tested shadow casters",
                bytemuck::cast_slice(&tested_vertices),
            ),
            chunks,
            blockers: Arc::new(positions),
            bounce: Arc::new(bounce),
            reflects: Arc::new(reflects.into_iter().collect()),
        })
    }
}

/// A triangle of the cached map faces as bounced light's rays meet it, which is `kind`
/// to the light: its corners and the way its face looks out. `None` for the triangle of
/// a face without a number and for one without area.
fn bounce_triangle(triangle: &[FaceVertex; 3], kind: Kind) -> Option<Triangle> {
    let face = triangle[0].face;
    let corners = triangle.each_ref().map(|vertex| Vec3::from(vertex.position));
    let geometric = (corners[1] - corners[0])
        .cross(corners[2] - corners[0])
        .normalize_or_zero();
    let normal = if geometric.dot(Vec3::from(triangle[0].normal)) < 0.0 {
        -geometric
    } else {
        geometric
    };
    (face != super::NO_FACE && normal != Vec3::ZERO).then_some(Triangle {
        corners,
        normal,
        face,
        kind,
    })
}

/// The pipelines that draw shadow casters into one depth format: opaque faces as bare
/// positions, alpha-tested faces with their textures, and props.
struct CasterPipelines {
    solid: wgpu::RenderPipeline,
    tested: wgpu::RenderPipeline,
    model: wgpu::RenderPipeline,
}

/// What the shader reads to find a face's luxels: its luxel grid directions, each with
/// the texel position of its first luxel in w, and its normal, whose w is 1 when the face
/// has luxels.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuLuxelFace {
    s: [f32; 4],
    t: [f32; 4],
    normal: [f32; 4],
}

/// One face's luxels, for baking lights into just the faces they reach: the space the
/// face covers, and its luxels' left, top, right and bottom in the atlas's clip space.
struct LuxelRect {
    min: Vec3,
    max: Vec3,
    clip: [f32; 4],
}

/// Where the luxels of every face the game lightmaps sit in one atlas texture, and the
/// point each luxel lights.
struct LuxelLayout {
    key: u64,
    width: u32,
    height: u32,
    /// What the shader needs of each face of the scene, by face number.
    faces: Vec<GpuLuxelFace>,
    rects: Vec<LuxelRect>,
    /// The rectangles touching each cube of [`LUXEL_CELL`] units.
    cells: HashMap<[i32; 3], Vec<u32>>,
    /// Each texel's point as float bits, and its face's number plus one, 0 for texels no
    /// face uses. Emptied once uploaded.
    points: Vec<[u32; 4]>,
    luxels: usize,
    /// How many times coarser than the faces ask the luxels had to be to fit.
    coarser: f64,
    /// Each face's luxels in the atlas: left, top, width and height, by face number.
    places: Vec<[u32; 4]>,
}

/// A face to lay luxels out for, copied from the scene for the worker thread that lays
/// them out: its number, corners, normal, texture axes and units per luxel.
#[derive(Clone, PartialEq)]
struct LuxelFace {
    id: u32,
    corners: Vec<DVec3>,
    normal: DVec3,
    axes: [DVec3; 2],
    scale: f64,
}

impl LuxelFace {
    /// The faces of a mesh the game lightmaps: faces with a lit material that is not sky,
    /// nodraw or a tool texture. Displacements are left out: their luxels would lie on
    /// the flat face, so they are lit per pixel where their surface is.
    fn of_mesh(mesh: &WireMesh, renderer: &Renderer3D) -> Vec<Self> {
        let Some(first) = mesh.first_face else {
            return Vec::new();
        };
        let mut faces = Vec::new();
        for (index, face) in mesh.faces.iter().enumerate() {
            let lightmapped = !face.decal && face.displacement.is_none();
            let Some(material) = face.material.as_ref().filter(|_| lightmapped) else {
                continue;
            };
            let texture = renderer.texture_for(&material_key(material));
            if texture.surface != Surface::Normal || texture.facts.unlit {
                continue;
            }
            faces.push(Self::copy(first.saturating_add(index as u32), face));
        }
        faces
    }

    fn copy(id: u32, face: &SceneFace) -> Self {
        Self {
            id,
            corners: face.vertices.clone(),
            normal: face.normal,
            axes: [face.uaxis.axis, face.vaxis.axis],
            scale: face.lightmap_scale,
        }
    }
}

/// Every face of the scene the game lightmaps, kept mesh by mesh, so that an edit looks
/// only at the meshes it changed again. Looking at every face of a city after each edit
/// took tens of milliseconds, twice over: for the luxels and for bounced light.
struct LuxelFaces {
    /// The geometry generation and the textures' version the lists were gathered at.
    generation: u64,
    settled: u64,
    /// Counts the times a mesh's lightmapped faces came out different, so that an edit
    /// that leaves them all as they were, such as moving a prop, lays out no new luxels.
    revision: u64,
    /// Each mesh's lightmapped faces, by the mesh's number among the scene's meshes.
    meshes: Vec<Arc<[LuxelFace]>>,
    /// One more than the highest face number the scene uses.
    total: usize,
}

impl LuxelFaces {
    /// Brings `kept` up to `scene` and returns it: the meshes that changed are looked at
    /// again, or all of them when the scene does not say which did or the textures
    /// changed.
    fn follow<'a>(kept: &'a mut Option<Self>, scene: &Scene, renderer: &Renderer3D, settled: u64) -> &'a Self {
        let of = |mesh: &WireMesh| Arc::<[LuxelFace]>::from(LuxelFace::of_mesh(mesh, renderer));
        let changed = kept
            .as_ref()
            .filter(|faces| faces.settled == settled)
            .and_then(|faces| match faces.generation == scene.geometry_generation {
                true => Some(Vec::new()),
                false => super::changed_meshes(scene, faces.generation).map(|(changed, _)| changed),
            });
        let revision = kept.as_ref().map_or(0, |faces| faces.revision);
        let faces = match (kept.take(), changed) {
            (Some(mut faces), Some(changed)) => {
                let none: Arc<[LuxelFace]> = Arc::from(Vec::new());
                faces.meshes.resize(scene.meshes.len(), none);
                let mut differs = false;
                for at in changed {
                    if let Some(mesh) = scene.meshes.get(at) {
                        let now = of(mesh);
                        differs |= now != faces.meshes[at];
                        faces.meshes[at] = now;
                    }
                }
                faces.revision += u64::from(differs);
                faces.generation = scene.geometry_generation;
                faces
            }
            _ => Self {
                generation: scene.geometry_generation,
                settled,
                revision: revision + 1,
                meshes: scene.meshes.iter().map(of).collect(),
                total: 0,
            },
        };
        let total = scene
            .meshes
            .iter()
            .filter_map(|mesh| Some(mesh.first_face? as usize + mesh.faces.len()))
            .max()
            .unwrap_or(0);
        kept.insert(Self { total, ..faces })
    }
}

/// Every face of `meshes` in one list, each with its luxels `coarser` times as far apart.
fn all_faces(meshes: &[Arc<[LuxelFace]>], coarser: f64) -> Vec<LuxelFace> {
    let faces = meshes.iter().flat_map(|faces| faces.iter());
    faces
        .map(|face| LuxelFace {
            scale: face.scale * coarser,
            ..face.clone()
        })
        .collect()
}

impl LuxelLayout {
    /// Lays out the luxels of `lit`, of a scene with `total` faces. Luxels get coarser
    /// everywhere when the map has too many for the atlas, down to [`LEAST_FACE_LUXELS`]
    /// a face. When even those are more than `most`, the atlas grows to hold them, up to
    /// `ceiling`. The smallest faces past that get no place in it, so a layout is found
    /// however many faces the map has.
    fn build(lit: &[LuxelFace], total: usize, key: u64, (most, ceiling): (usize, usize)) -> Self {
        let most = most.max((lit.len() * LEAST_FACE_LUXELS).min(ceiling));
        let lit = &largest_faces(lit, most / LEAST_FACE_LUXELS)[..];
        let mut coarser = 1.0;
        loop {
            let grids: Vec<Option<LuxelGrid>> = lit
                .iter()
                .map(|face| {
                    LuxelGrid::new(
                        &face.corners,
                        face.normal,
                        face.axes,
                        face.scale * coarser,
                        MAX_FACE_LUXELS,
                    )
                })
                .collect();
            let sizes: Vec<(u32, u32)> = grids
                .iter()
                .map(|grid| grid.as_ref().map_or((0, 0), |grid| (grid.width, grid.height)))
                .collect();
            let luxels: usize = sizes.iter().map(|(w, h)| *w as usize * *h as usize).sum();
            if luxels > most {
                coarser *= (luxels as f64 / most as f64).sqrt().max(1.1);
                continue;
            }
            let area: f64 = sizes.iter().map(|(w, h)| f64::from(w + 1) * f64::from(h + 1)).sum();
            let strip = ((area.sqrt() * 1.1).ceil() as u32)
                .max(MAX_FACE_LUXELS)
                .next_power_of_two()
                .min(MAX_LUXEL_SIDE);
            let (places, height) = pack_rows(&sizes, strip, 1);
            let lost = places
                .iter()
                .zip(&sizes)
                .any(|(place, (w, _))| place.is_none() && *w > 0);
            if height > MAX_LUXEL_SIDE || lost {
                coarser *= 1.25;
                continue;
            }
            let (width, height) = (strip, height.max(1));
            let mut faces = vec![GpuLuxelFace::default(); total.max(1)];
            let mut face_places = vec![[0u32; 4]; total.max(1)];
            let mut points = vec![[0u32; 4]; width as usize * height as usize];
            let mut rects = Vec::new();
            let mut cells: HashMap<[i32; 3], Vec<u32>> = HashMap::new();
            let clip_x = |x: u32| x as f32 / width as f32 * 2.0 - 1.0;
            let clip_y = |y: u32| 1.0 - y as f32 / height as f32 * 2.0;
            for ((face, grid), place) in lit.iter().zip(&grids).zip(&places) {
                let (Some(grid), Some((x, y))) = (grid, place) else {
                    continue;
                };
                let id = &face.id;
                face_places[*id as usize] = [*x, *y, grid.width, grid.height];
                for j in 0..grid.height {
                    for i in 0..grid.width {
                        let point = grid.point(i, j).as_vec3();
                        let at = (y + j) as usize * width as usize + (x + i) as usize;
                        points[at] = [point.x.to_bits(), point.y.to_bits(), point.z.to_bits(), id + 1];
                    }
                }
                faces[*id as usize] = GpuLuxelFace {
                    s: grid
                        .s
                        .as_vec3()
                        .extend((f64::from(*x) + 0.5 - grid.s_min) as f32)
                        .to_array(),
                    t: grid
                        .t
                        .as_vec3()
                        .extend((f64::from(*y) + 0.5 - grid.t_min) as f32)
                        .to_array(),
                    normal: face.normal.as_vec3().extend(1.0).to_array(),
                };
                let mut bounds = Bounds::EMPTY;
                for corner in &face.corners {
                    bounds.add_point(*corner);
                }
                let (min, max) = (bounds.min.as_vec3(), bounds.max.as_vec3());
                let (low, high) = (luxel_cell(min), luxel_cell(max));
                for cx in low[0]..=high[0] {
                    for cy in low[1]..=high[1] {
                        for cz in low[2]..=high[2] {
                            cells.entry([cx, cy, cz]).or_default().push(rects.len() as u32);
                        }
                    }
                }
                rects.push(LuxelRect {
                    min,
                    max,
                    clip: [clip_x(*x), clip_y(*y), clip_x(x + grid.width), clip_y(y + grid.height)],
                });
            }
            return Self {
                key,
                width,
                height,
                faces,
                rects,
                cells,
                points,
                luxels,
                coarser,
                places: face_places,
            };
        }
    }

    /// The rectangles of the faces a light reaching `radius` units from `center` may
    /// light, each once, using `seen` to remember which were taken with `stamp`.
    fn reached(&self, center: Vec3, radius: f32, (seen, stamp): (&mut [u32], u32), out: &mut Vec<u32>) {
        let low = luxel_cell(center - Vec3::splat(radius));
        let high = luxel_cell(center + Vec3::splat(radius));
        let span = (0..3)
            .map(|axis| i64::from(high[axis] - low[axis]) + 1)
            .product::<i64>();
        let check = |rect: &LuxelRect| {
            let nearest = center.clamp(rect.min, rect.max);
            nearest.distance_squared(center) <= radius * radius
        };
        if span > self.cells.len() as i64 {
            for (index, rect) in self.rects.iter().enumerate() {
                if seen[index] != stamp && check(rect) {
                    seen[index] = stamp;
                    out.push(index as u32);
                }
            }
            return;
        }
        for cx in low[0]..=high[0] {
            for cy in low[1]..=high[1] {
                for cz in low[2]..=high[2] {
                    for &index in self.cells.get(&[cx, cy, cz]).into_iter().flatten() {
                        if seen[index as usize] != stamp && check(&self.rects[index as usize]) {
                            seen[index as usize] = stamp;
                            out.push(index);
                        }
                    }
                }
            }
        }
    }
}

/// The `most` largest faces of `lit` in the order they come, or all of them when there
/// are no more than that.
fn largest_faces(lit: &[LuxelFace], most: usize) -> Cow<'_, [LuxelFace]> {
    if lit.len() <= most {
        return Cow::Borrowed(lit);
    }
    let mut order: Vec<(f64, usize)> = lit
        .iter()
        .enumerate()
        .map(|(index, face)| (polygon_area(&face.corners, face.normal), index))
        .collect();
    order.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut kept: Vec<usize> = order.into_iter().take(most).map(|(_, index)| index).collect();
    kept.sort_unstable();
    Cow::Owned(kept.into_iter().map(|index| lit[index].clone()).collect())
}

/// The cube of [`LUXEL_CELL`] units a point is in.
fn luxel_cell(point: Vec3) -> [i32; 3] {
    (point / LUXEL_CELL).floor().as_ivec3().to_array()
}

/// The flat lightmap and three directional maps share one sampled texture slot.
struct LuxelAtlas {
    sampled: wgpu::TextureView,
    targets: [wgpu::TextureView; 4],
}

impl LuxelAtlas {
    fn new(device: &wgpu::Device, size: wgpu::Extent3d) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mallet directional luxel light"),
            size: wgpu::Extent3d {
                depth_or_array_layers: 4,
                ..size
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: LUXEL_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Self {
            sampled: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            targets: std::array::from_fn(|layer| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer as u32,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            }),
        }
    }
}

/// The luxel lighting of the faces: their layout, the points the luxels light, and two
/// light textures, one shown while the other is baked.
struct Luxels {
    layout: LuxelLayout,
    _points: wgpu::Texture,
    points: wgpu::TextureView,
    lights: [LuxelAtlas; 2],
    faces: Storage,
    /// The textures' version the luxels were laid out at, and the scene's geometry
    /// generation up to which the faces of meshes that changed since have been struck
    /// from `faces`.
    settled: u64,
    followed: u64,
    /// Which of `lights` faces show, what it was baked from, and the part of that which
    /// is the lights and the settings: a bake stays on show through an edit that changed
    /// neither.
    front: usize,
    shown: Option<u64>,
    shown_lights: Option<u64>,
    /// The bake under way into the other texture: what it is baked from, and how many
    /// of its lights are in.
    bake: Option<(u64, usize)>,
    /// The group of lights the bake is working through.
    group: Option<BakeGroup>,
    /// Marks which rectangles a group of lights already takes.
    seen: Vec<u32>,
    stamp: u32,
}

/// A group of lights that are baked together: every light of the group lights the faces
/// that any of them reaches, so what a bake comes to depends on which lights share a
/// group. The groups are therefore always those a bake at full speed makes, one a frame;
/// a bake that must not hold up the frames spreads a group's lights over several frames
/// instead of making smaller groups, which would come out darker.
struct BakeGroup {
    /// The place in the baked lights where the group ends.
    end: usize,
    /// The luxel rectangles of the faces the group reaches, in clip space, and how many.
    clips: Option<wgpu::Buffer>,
    count: u32,
}

impl Luxels {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut layout: LuxelLayout,
        (generation, settled): (u64, u64),
    ) -> Self {
        let size = wgpu::Extent3d {
            width: layout.width,
            height: layout.height,
            depth_or_array_layers: 1,
        };
        let texture = |label: &str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            (texture, view)
        };
        let (points_texture, points) = texture(
            "mallet luxel points",
            wgpu::TextureFormat::Rgba32Uint,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &points_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&layout.points),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(layout.width * 16),
                rows_per_image: Some(layout.height),
            },
            size,
        );
        layout.points = Vec::new();
        let lights = std::array::from_fn(|_| LuxelAtlas::new(device, size));
        let mut faces = Storage::new(device, "mallet luxel faces");
        faces.write(device, queue, bytemuck::cast_slice(&layout.faces));
        let seen = vec![0; layout.rects.len()];
        Self {
            layout,
            _points: points_texture,
            points,
            lights,
            faces,
            settled,
            followed: generation,
            front: 0,
            shown: None,
            shown_lights: None,
            bake: None,
            group: None,
            seen,
            stamp: 0,
        }
    }

    /// Finds the group of baked lights that starts at `first` of `list`, as
    /// [`group_end`] ends it, and the faces its lights reach.
    fn group_from(
        &mut self,
        device: &wgpu::Device,
        prepared: &[PreviewLight],
        list: &[usize],
        first: usize,
        scratch: u32,
    ) -> BakeGroup {
        let end = group_end(prepared, list, first, scratch);
        self.stamp = self.stamp.wrapping_add(1).max(1);
        let mut rects = Vec::new();
        for &index in &list[first..end] {
            let light = &prepared[index];
            self.layout.reached(
                light.light.origin.as_vec3(),
                light.reach as f32,
                (&mut self.seen, self.stamp),
                &mut rects,
            );
        }
        let clips: Vec<[f32; 4]> = rects.iter().map(|&index| self.layout.rects[index as usize].clip).collect();
        BakeGroup {
            end,
            clips: (!clips.is_empty()).then(|| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mallet luxel rectangles"),
                    contents: bytemuck::cast_slice(&clips),
                    usage: wgpu::BufferUsages::VERTEX,
                })
            }),
            count: clips.len() as u32,
        }
    }

    /// Strikes the faces of the meshes that changed since the luxels were laid out from
    /// the faces that show them, so those are lit per pixel while the others keep their
    /// baked light. `false` when the scene does not say which meshes changed.
    fn strike_changed(&mut self, scene: &Scene, queue: &wgpu::Queue) -> bool {
        if self.followed == scene.geometry_generation {
            return true;
        }
        let Some((changed, _)) = super::changed_meshes(scene, self.followed) else {
            return false;
        };
        let held = self.layout.faces.len();
        let size = std::mem::size_of::<GpuLuxelFace>();
        for mesh in changed.iter().filter_map(|at| scene.meshes.get(*at)) {
            let first = mesh.first_face.map_or(held, |first| first as usize);
            let end = (first + mesh.faces.len()).min(held);
            if first < end {
                let none = vec![GpuLuxelFace::default(); end - first];
                queue.write_buffer(&self.faces.buffer, (first * size) as u64, bytemuck::cast_slice(&none));
            }
        }
        self.followed = scene.geometry_generation;
        true
    }
}

/// Where the group of baked lights that starts at `first` of `list` ends, as a bake at
/// full speed takes them in one frame: up to [`BAKE_LIGHTS`] lights, as many as have
/// their shadow maps fit in the `scratch` tiles kept for bakes. A light whose maps fit
/// nowhere still starts a group, and is baked without shadows.
fn group_end(prepared: &[PreviewLight], list: &[usize], first: usize, scratch: u32) -> usize {
    let (mut end, mut tiles) = (first, 0);
    while end < list.len() && end - first < BAKE_LIGHTS {
        let light = &prepared[list[end]];
        let count = if light.casts { layers_for(light) } else { 0 };
        let fits = tiles + count <= scratch;
        if count > 0 && !fits && end > first {
            break;
        }
        if count > 0 && fits {
            tiles += count;
        }
        end += 1;
    }
    end
}

/// Props that cast shadows: one instance buffer of every prop, sorted by model and then by
/// place so neighbouring props of a model draw together, with each prop's model, bounds
/// and zone. Rebuilt when a prop changes, more models have loaded or the 3D skybox moves.
struct PropCasters {
    /// The geometry generation the props were made at, and the one they are known to
    /// match still: an edit that touches no prop moves only the second.
    generation: u64,
    followed: u64,
    models: usize,
    /// Where the 3D skybox was, which decides each prop's zone.
    skybox: Option<Bounds>,
    /// The numbers, among the scene's meshes, of the props, in rising order.
    meshes: Vec<u32>,
    buffer: Option<wgpu::Buffer>,
    props: Vec<PropCaster>,
}

/// One prop of [`PropCasters`].
struct PropCaster {
    key: String,
    min: Vec3,
    max: Vec3,
    zone: Zone,
}

/// Something made on a worker thread for the preview, by default textures, with what it
/// is for.
pub(super) type Loading<T, R = Vec<Option<Vec<u8>>>> = Option<(T, mpsc::Receiver<R>)>;

/// Everything the lighting preview keeps between frames.
pub(super) struct LitState {
    layout: wgpu::BindGroupLayout,
    face: FacePipelines,
    overdraw: FacePipelines,
    translucent: FacePipelines,
    model: ModelPipelines,
    translucent_model: ModelPipelines,
    /// Draw opaque faces and props into the camera's depth buffer alone, ahead of the
    /// lit pass.
    depth_face: wgpu::RenderPipeline,
    depth_model: ModelPipelines,
    /// Draw shadow casters into full shadow maps, and into the small ones of the atlas.
    layer_casters: CasterPipelines,
    tile_casters: CasterPipelines,
    sky_cut: SkyCut,
    /// Clears one tile of the atlas.
    tile_clear: wgpu::RenderPipeline,
    /// Clears part of a full shadow map, for drawing just that part again.
    layer_clear: wgpu::RenderPipeline,
    /// Start a bake of luxel lighting with sky light and sunlight, and add a batch of
    /// lights to one.
    bake_sky: wgpu::RenderPipeline,
    bake_lights: wgpu::RenderPipeline,
    /// Draws the direct light at each patch of bounced light.
    patch_direct: wgpu::RenderPipeline,
    bounce: BounceState,
    /// Stand-in for the ambient cubes while there are none.
    blank_cubes: (wgpu::Texture, wgpu::TextureView),
    glow: wgpu::RenderPipeline,
    frame: wgpu::Buffer,
    lights: Storage,
    cells: Storage,
    indices: Storage,
    matrices: Storage,
    sky_samples: Storage,
    local: ShadowSet,
    suns: ShadowSet,
    sky: ShadowSet,
    shadow_sampler: wgpu::Sampler,
    clamp_sampler: wgpu::Sampler,
    cookies: ImageArray,
    cookie_names: Vec<String>,
    cookie_loading: Loading<Vec<String>>,
    group: Option<wgpu::BindGroup>,
    /// The latest frame's uniform as it was written, and a copy of it seen from the mirrored
    /// camera with the bind group that reads that one, for what water reflects.
    frame_now: GpuFrame,
    mirror_frame: wgpu::Buffer,
    mirror_group: Option<wgpu::BindGroup>,
    /// What the gathered lights were made from, and the lights the grid was sorted from:
    /// where they are, how bright, how far they reach and which are baked. An edit that
    /// leaves the lights alone changes the first but not the second, and so does a
    /// dragged light, which lights everywhere.
    lights_key: Option<u64>,
    grid_key: Option<u64>,
    prepared: Vec<PreviewLight>,
    everywhere: usize,
    grid: Grid,
    surface_key: Option<u64>,
    surface: Vec<Light>,
    /// Shadow map layers of the lights that have them: first layer and count, by key.
    slots: HashMap<u64, (u32, u32)>,
    atlas: ShadowAtlas,
    /// Tiles of the atlas of the lights with small shadow maps: first tile and count, by
    /// key.
    atlas_slots: HashMap<u64, (u32, u32)>,
    casters: Option<Casters>,
    /// Where shadow casters changed lately, for the shadow maps to follow.
    changes: CasterChanges,
    /// The count the casters' latest change took; it goes on counting when the casters
    /// are made anew.
    caster_revision: u64,
    props: Option<PropCasters>,
    /// The zones, with the geometry generation they were found in.
    zones: Option<(u64, Zones)>,
    luxels: Option<Luxels>,
    /// A luxel layout being made on a worker thread, and what it is for.
    luxel_loading: Loading<u64, LuxelLayout>,
    /// The luxels of a newer layout than [`Self::luxels`], baked in the background while
    /// those stay on show; they take over once their bake is done. With them, the bind
    /// group their bake reads them through.
    luxels_next: Option<Luxels>,
    bake_group: Option<wgpu::BindGroup>,
    /// The count of [`CasterChanges::revision`] at which the sun's and the sky light's
    /// shadow maps were last all up to date. A bake waits for them before it starts, as
    /// its first step reads them.
    flat_seen: u64,
    /// The layout that is to be made next and since when it has been wanted: it starts
    /// once that is [`LAYOUT_DELAY`] ago.
    luxel_due: Option<(u64, Instant)>,
    /// How many lights a frame bakes while the last bake is still on show, found by
    /// trying: see [`BAKE_PACE`].
    bake_pace: usize,
    /// The lightmapped faces of every mesh, as last gathered.
    luxel_faces: Option<LuxelFaces>,
    /// Which lights reach the props of each cell, with what it was worked out from, and
    /// a newer answer on its way from a worker thread, with what stops that early.
    sight: Option<(u64, Sight)>,
    sight_loading: Loading<u64, Option<Sight>>,
    sight_cancel: Arc<AtomicBool>,
    /// What the next search is to be made from and when that last changed: the search
    /// starts once nothing has changed for [`SIGHT_DELAY`], so a run of edits is not
    /// slowed down by searches nobody will see the end of.
    sight_due: Option<(u64, Instant, SightInput)>,
    /// What the last search that broke off was made from, so it is not started over
    /// and over.
    sight_failed: Option<u64>,
    /// The grid and the sight the cells on the graphics card were put together from.
    cells_key: Option<(u64, Option<u64>)>,
    /// Stand-ins bound while faces are lit per pixel.
    blank_light: (wgpu::Texture, wgpu::TextureView),
    blank_luxels: wgpu::TextureView,
    blank_points: (wgpu::Texture, wgpu::TextureView),
    blank_faces: Storage,
    started: Instant,
    /// Counts loads and settings that change what the preview shows, for cached images.
    pub version: u64,
    pub stats: LightingStats,
}

impl LitState {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        uniform_layout: &wgpu::BindGroupLayout,
        [texture_layout, four_way_layout]: [&wgpu::BindGroupLayout; 2],
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mallet lighting preview shader"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("lit.wgsl"),
                    include_str!("self_illum.wgsl"),
                    include_str!("tonemap.wgsl"),
                    include_str!("four_way.wgsl"),
                    include_str!("bump.wgsl"),
                    include_str!("seamless.wgsl"),
                    include_str!("face_grid.wgsl")
                )
                .into(),
            ),
        });
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let storage = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let depth_array = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let color_array = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet lighting"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: fragment,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage(1),
                storage(2),
                storage(3),
                storage(4),
                depth_array(5),
                depth_array(6),
                depth_array(7),
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: fragment,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                color_array(9),
                wgpu::BindGroupLayoutEntry {
                    binding: 11,
                    visibility: fragment,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                storage(12),
                depth_array(13),
                color_array(14),
                storage(15),
                wgpu::BindGroupLayoutEntry {
                    binding: 16,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                storage(17),
                wgpu::BindGroupLayoutEntry {
                    binding: 18,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 19,
                    visibility: fragment,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let lit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet lit faces"),
            bind_group_layouts: &[uniform_layout, texture_layout, &layout],
            push_constant_ranges: &[],
        });
        let four_way_lit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet lit faces with four textures"),
            bind_group_layouts: &[uniform_layout, four_way_layout, &layout],
            push_constant_ranges: &[],
        });
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet shadows"),
            bind_group_layouts: &[uniform_layout, texture_layout],
            push_constant_ranges: &[],
        });
        let glow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet glows"),
            bind_group_layouts: &[uniform_layout],
            push_constant_ranges: &[],
        });
        let face_buffers = [super::face_buffer_layout()];
        let model_buffers = super::model_buffer_layouts();
        let face = |depth, layout, vertex, fragment| {
            pipeline(
                device,
                layout,
                &shader,
                (vertex, fragment),
                &face_buffers,
                wgpu::PrimitiveTopology::TriangleList,
                depth,
                true,
            )
        };
        let faces = |depth| FacePipelines {
            plain: face(depth, &lit_layout, "vs_lit_face", "fs_lit"),
            four_way: face(depth, &four_way_lit_layout, "vs_lit_face", "fs_lit_four_way"),
            seamless: face(depth, &lit_layout, "vs_lit_face_seamless", "fs_lit_seamless"),
            four_way_seamless: face(
                depth,
                &four_way_lit_layout,
                "vs_lit_face_seamless",
                "fs_lit_four_way_seamless",
            ),
        };
        let models = |depth| {
            ModelPipelines::new(device, &lit_layout, &shader, ("vs_lit_model", "fs_lit"), &model_buffers, depth)
        };
        let solid_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet shadow casters"),
            bind_group_layouts: &[uniform_layout],
            push_constant_ranges: &[],
        });
        let position_buffers = [wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 3]>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &POSITION_ATTRIBUTES,
        }];
        let casters = |format| CasterPipelines {
            solid: depth_pipeline(
                device,
                &solid_layout,
                &shader,
                ("vs_shadow_solid", None, wgpu::CompareFunction::Less),
                &position_buffers,
                format,
            ),
            tested: depth_pipeline(
                device,
                &shadow_layout,
                &shader,
                ("vs_shadow_face", Some("fs_shadow"), wgpu::CompareFunction::Less),
                &face_buffers,
                format,
            ),
            model: depth_pipeline(
                device,
                &shadow_layout,
                &shader,
                ("vs_shadow_model", Some("fs_shadow"), wgpu::CompareFunction::Less),
                &model_buffers,
                format,
            ),
        };
        let cut_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet sky cut"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: SKY_CUT_BINDING,
                visibility: fragment,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let cut_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet sky cut casters"),
            bind_group_layouts: &[uniform_layout, texture_layout, &cut_layout],
            push_constant_ranges: &[],
        });
        let sky_pass = |layout, fragment, compare, cull| {
            sky_pipeline(device, layout, &shader, (fragment, compare, cull), &position_buffers)
        };
        let sky_cut = SkyCut {
            entry: sky_pass(&solid_layout, None, wgpu::CompareFunction::Less, wgpu::Face::Front),
            exit: sky_pass(
                &cut_pipeline_layout,
                Some("fs_sky_beyond"),
                wgpu::CompareFunction::Less,
                wgpu::Face::Back,
            ),
            far: sky_pass(
                &cut_pipeline_layout,
                Some("fs_sky_before"),
                wgpu::CompareFunction::Greater,
                wgpu::Face::Front,
            ),
            casters: CasterPipelines {
                solid: depth_pipeline(
                    device,
                    &cut_pipeline_layout,
                    &shader,
                    (
                        "vs_shadow_solid",
                        Some("fs_shadow_cut_solid"),
                        wgpu::CompareFunction::Less,
                    ),
                    &position_buffers,
                    SHADOW_FORMAT,
                ),
                tested: depth_pipeline(
                    device,
                    &cut_pipeline_layout,
                    &shader,
                    ("vs_shadow_face", Some("fs_shadow_cut"), wgpu::CompareFunction::Less),
                    &face_buffers,
                    SHADOW_FORMAT,
                ),
                model: depth_pipeline(
                    device,
                    &cut_pipeline_layout,
                    &shader,
                    ("vs_shadow_model", Some("fs_shadow_cut"), wgpu::CompareFunction::Less),
                    &model_buffers,
                    SHADOW_FORMAT,
                ),
            },
            layout: cut_layout,
            targets: HashMap::new(),
        };
        let glow = glow_pipeline(device, &glow_layout, &shader);
        let rect_buffers = [wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 4]>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &RECT_ATTRIBUTES,
        }];
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let bake_sky = bake_pipeline(
            device,
            &lit_layout,
            &shader,
            ("vs_bake_all", "fs_bake_sky"),
            &[],
            (wgpu::PrimitiveTopology::TriangleList, None, [LUXEL_FORMAT; 4]),
        );
        let bake_lights = bake_pipeline(
            device,
            &lit_layout,
            &shader,
            ("vs_bake_rect", "fs_bake_lights"),
            &rect_buffers,
            (
                wgpu::PrimitiveTopology::TriangleStrip,
                Some(wgpu::BlendState { color: add, alpha: add }),
                [LUXEL_FORMAT; 4],
            ),
        );
        let patch_buffers = [wgpu::VertexBufferLayout {
            array_stride: PATCH_VERTEX,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &PATCH_ATTRIBUTES,
        }];
        let patch_direct = bake_pipeline(
            device,
            &lit_layout,
            &shader,
            ("vs_patch", "fs_patch_direct"),
            &patch_buffers,
            (wgpu::PrimitiveTopology::PointList, None, [PATCH_FORMAT]),
        );
        let blank = |label: &str, format: wgpu::TextureFormat| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            (texture, view)
        };
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mallet lighting frame"),
            size: std::mem::size_of::<GpuFrame>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mallet shadow sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mallet clamp sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            face: faces(Depth::Overdraw),
            overdraw: faces(Depth::Overdraw),
            translucent: faces(Depth::Translucent),
            model: models(Depth::Overdraw),
            translucent_model: models(Depth::Translucent),
            depth_face: pipeline(
                device,
                &solid_layout,
                &shader,
                ("vs_depth_face", "fs_depth"),
                &face_buffers,
                wgpu::PrimitiveTopology::TriangleList,
                Depth::Mask,
                true,
            ),
            depth_model: ModelPipelines::new(
                device,
                &solid_layout,
                &shader,
                ("vs_depth_model", "fs_depth"),
                &model_buffers,
                Depth::Mask,
            ),
            layer_casters: casters(SHADOW_FORMAT),
            tile_casters: casters(ATLAS_FORMAT),
            sky_cut,
            tile_clear: clear_pipeline(device, &solid_layout, &shader, ATLAS_FORMAT),
            layer_clear: clear_pipeline(device, &solid_layout, &shader, SHADOW_FORMAT),
            bake_sky,
            bake_lights,
            patch_direct,
            bounce: BounceState::new(),
            blank_cubes: {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("mallet no ambient cubes"),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D3,
                    format: LUXEL_FORMAT,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                (texture, view)
            },
            glow,
            frame,
            lights: Storage::new(device, "mallet lights"),
            cells: Storage::new(device, "mallet light grid"),
            indices: Storage::new(device, "mallet light grid lights"),
            matrices: Storage::new(device, "mallet shadow matrices"),
            sky_samples: Storage::new(device, "mallet sky directions"),
            local: ShadowSet::new(device, uniform_layout, 1, 1, "mallet light shadows"),
            suns: ShadowSet::new(device, uniform_layout, 1, 1, "mallet sun shadows"),
            sky: ShadowSet::new(device, uniform_layout, 1, 1, "mallet sky shadows"),
            shadow_sampler,
            clamp_sampler,
            cookies: ImageArray::new(device, queue, 1, &[], "mallet projected textures"),
            cookie_names: Vec::new(),
            cookie_loading: None,
            group: None,
            frame_now: GpuFrame::default(),
            mirror_frame: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mallet mirrored frame"),
                size: std::mem::size_of::<GpuFrame>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            mirror_group: None,
            layout,
            lights_key: None,
            grid_key: None,
            prepared: Vec::new(),
            everywhere: 0,
            grid: Grid::default(),
            surface_key: None,
            surface: Vec::new(),
            slots: HashMap::new(),
            atlas: ShadowAtlas::new(device, uniform_layout, 0, 0),
            atlas_slots: HashMap::new(),
            casters: None,
            changes: CasterChanges::unknown(),
            caster_revision: 0,
            props: None,
            zones: None,
            luxels: None,
            luxel_loading: None,
            luxels_next: None,
            bake_group: None,
            flat_seen: 0,
            luxel_due: None,
            bake_pace: 4,
            luxel_faces: None,
            sight: None,
            sight_loading: None,
            sight_cancel: Arc::new(AtomicBool::new(false)),
            sight_due: None,
            sight_failed: None,
            cells_key: None,
            blank_light: blank("mallet blank luxel light", LUXEL_FORMAT),
            blank_luxels: LuxelAtlas::new(device, wgpu::Extent3d::default()).sampled,
            blank_points: blank("mallet blank luxel points", wgpu::TextureFormat::Rgba32Uint),
            blank_faces: Storage::new(device, "mallet blank luxel faces"),
            started: Instant::now(),
            version: 0,
            stats: LightingStats::default(),
        }
    }

    /// How many texture loads of the preview are still running, a luxel layout being made
    /// included.
    pub(super) fn loading(&self) -> usize {
        usize::from(self.cookie_loading.is_some())
            + usize::from(self.luxel_loading.is_some())
    }

    /// Whether lights are still waiting for their small shadow maps, or luxels are being
    /// laid out or baked.
    pub(super) fn pending(&self) -> bool {
        self.stats.waiting > 0
            || self.stats.baking.is_some()
            || self.luxel_loading.is_some()
            || self.luxel_due.is_some()
            || self.sight_loading.is_some()
            || self.sight_due.is_some()
            || self.bounce.pending()
    }

    /// Whether all that is left to do is bounced light being worked out on worker threads,
    /// so drawing more frames changes nothing until they are done.
    pub(super) fn on_workers(&self) -> bool {
        let drawing = self.stats.waiting > 0
            || self.stats.baking.is_some()
            || self.luxel_loading.is_some()
            || self.luxel_due.is_some();
        !drawing && (self.bounce.on_workers() || self.sight_loading.is_some() || self.sight_due.is_some())
    }

    /// A fingerprint of what the preview shows besides the scene and camera, for cached
    /// viewport images: the settings, the texture lights, loads that finished and, while
    /// lights of `scene` play their appearances, the moment.
    pub(super) fn fingerprint(&self, scene: &Scene, input: LightingInput<'_>) -> u64 {
        let animated = input.options.animate && scene.lighting.lights.iter().any(|light| light.pattern.is_some());
        signature(|hasher| {
            format!("{:?}", input.options).hash(hasher);
            (Arc::as_ptr(input.texture_lights) as usize, self.version).hash(hasher);
            if animated {
                ((self.started.elapsed().as_secs_f64() * mallet_vmf::light::PATTERN_RATE) as u64).hash(hasher);
            }
        })
    }

    /// Takes in projected textures that finished loading, and bounced light as it is worked
    /// out. Waits up to `wait` for the textures still loading.
    pub(super) fn poll(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, wait: Duration) {
        if let Some((names, receiver)) = self.cookie_loading.take() {
            match receiver.recv_timeout(wait) {
                Ok(images) => {
                    let layers: Vec<Vec<u8>> = images
                        .into_iter()
                        .map(|image| image.unwrap_or_else(|| vec![255u8; (COOKIE_SIZE * COOKIE_SIZE * 4) as usize]))
                        .collect();
                    self.cookies = ImageArray::new(device, queue, COOKIE_SIZE, &layers, "mallet projected textures");
                    self.cookie_names = names;
                    self.group = None;
                    self.version += 1;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => self.cookie_loading = Some((names, receiver)),
                Err(mpsc::RecvTimeoutError::Disconnected) => {}
            }
        }
        self.poll_sight();
        self.poll_bounce(device, queue);
    }

    /// Takes in which lights reach the props once the worker thread has found it, and
    /// starts the next search on a worker thread when one is due.
    fn poll_sight(&mut self) {
        if let Some((key, receiver)) = self.sight_loading.take() {
            match receiver.try_recv() {
                Ok(Some(sight)) => {
                    self.sight = Some((key, sight));
                    self.version += 1;
                }
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => self.give_up_sight(key),
                Err(mpsc::TryRecvError::Empty) => self.sight_loading = Some((key, receiver)),
            }
        }
        let due = self.sight_due.as_ref().is_some_and(|(_, since, _)| since.elapsed() >= SIGHT_DELAY);
        if self.sight_loading.is_some() || !due {
            return;
        }
        let Some((key, _, input)) = self.sight_due.take() else {
            return;
        };
        self.sight_cancel = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&self.sight_cancel);
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("mallet light sight".to_owned())
            .spawn(move || {
                let _time = crate::debug::timing::scope("light sight lines");
                let _ = sender.send(Sight::find(input, &cancel));
            });
        match spawned {
            Ok(_) => self.sight_loading = Some((key, receiver)),
            Err(_) => self.give_up_sight(key),
        }
    }

    /// Stops asking for the search made from `key`, which broke off without an answer,
    /// and lets go of the older answer, which nothing would replace: props add up every
    /// light until a search made from something else succeeds.
    fn give_up_sight(&mut self, key: u64) {
        self.sight_failed = Some(key);
        if self.sight.take().is_some() {
            self.version += 1;
        }
    }

    /// Asks for a search for the lights that reach the props of each cell when the
    /// lights, the props or what blocks light changed. A search under way for anything
    /// else is stopped, and none is asked for while something is dragged. The answer of
    /// the last search stays in use until a new one arrives. With the option off, the
    /// answer and any search are let go, and props add up every light.
    fn update_sight(
        &mut self,
        renderer: &Renderer3D,
        options: &LightingOptions,
        (grid_key, generation): (u64, u64),
        dragging: bool,
    ) {
        if !options.light_sight {
            self.sight_cancel.store(true, Ordering::Relaxed);
            self.sight_loading = None;
            self.sight_due = None;
            self.sight = None;
            return;
        }
        let Some(casters) = &self.casters else {
            return;
        };
        let key = signature(|hasher| (grid_key, casters.key, generation).hash(hasher));
        let current = self.sight.as_ref().is_some_and(|(found, _)| *found == key);
        let loading = self.sight_loading.as_ref().map(|(loading, _)| *loading);
        if current {
            self.sight_cancel.store(true, Ordering::Relaxed);
            self.sight_loading = None;
            self.sight_due = None;
            return;
        }
        if loading == Some(key) {
            self.sight_due = None;
            return;
        }
        let waiting = self.sight_due.as_ref().is_some_and(|(due, ..)| *due == key);
        if dragging || waiting || self.sight_failed == Some(key) {
            return;
        }
        self.sight_cancel.store(true, Ordering::Relaxed);
        self.sight_loading = None;
        let input = SightInput {
            grid: self.grid.sight_grid(),
            blockers: casters.cells.values().map(|cell| Arc::clone(&cell.blockers)).collect(),
            props: renderer.mesh_lists.props.iter().map(|row| (row.min, row.max)).collect(),
            lights: self
                .prepared
                .iter()
                .map(|light| (light.key, light.light.origin.as_vec3()))
                .collect(),
            cells: self
                .grid
                .cells
                .iter()
                .map(|[start, count]| [*start, count & CELL_COUNT])
                .collect(),
            indices: self.grid.indices.clone(),
        };
        self.sight_due = Some((key, Instant::now(), input));
    }

    /// Starts making bounced light's patches on a worker thread when the geometry or its
    /// textures changed and then stayed as they are for [`BOUNCE_DELAY`], so a run of
    /// edits makes them once; a worker busy with an earlier change is stopped. Patches
    /// count as made for a change only while some are held or on their way, so that
    /// coming back to a map whose patches were let go makes them again. The
    /// bounced light on show stays until the new patches have their light: the faces of
    /// the meshes that changed are struck from it meanwhile, and take their bounced light
    /// from the ambient cubes. Lets it all go when bounced light is off.
    fn update_bounce(&mut self, scene: &Scene, renderer: &Renderer3D, options: &LightingOptions, settled: u64) {
        if !options.bounced_light || scene.bounds.is_empty() {
            if self.bounce.key.is_some() || self.bounce.gpu.is_some() || self.bounce.due.is_some() {
                self.bounce.clear();
                self.group = None;
                self.version += 1;
            }
            return;
        }
        let shown = self.bounce.gpu.as_mut();
        if shown.is_some_and(|gpu| !gpu.strike_changed(scene, &renderer.queue)) {
            self.bounce.gpu = None;
            self.bounce.shown = None;
            self.group = None;
        }
        let key = signature(|hasher| (scene.geometry_generation, settled).hash(hasher));
        let held = self.bounce.gpu.is_some() || self.bounce.next.is_some() || self.bounce.loading.is_some();
        if settled == 0 || (self.bounce.key == Some(key) && held) {
            self.bounce.due = None;
            return;
        }
        let Some((_, zones)) = self.zones else {
            return;
        };
        let since = match self.bounce.due {
            Some((due, since)) if due == key => since,
            _ => Instant::now(),
        };
        if self.bounce.due.is_none_or(|(due, _)| due != key) {
            self.bounce.cancel.store(true, Ordering::Relaxed);
            self.bounce.cancel = Arc::new(AtomicBool::new(false));
            self.bounce.loading = None;
        }
        self.bounce.due = Some((key, since));
        self.version += 1;
        if since.elapsed() < BOUNCE_DELAY {
            return;
        }
        self.bounce.due = None;
        self.bounce.key = Some(key);
        self.bounce.made_at = scene.geometry_generation;
        let faces = LuxelFaces::follow(&mut self.luxel_faces, scene, renderer, settled);
        let (meshes, total) = (faces.meshes.clone(), faces.total);
        let cells = self.casters.iter().flat_map(|casters| casters.cells.values());
        let met: Vec<(Arc<Vec<Triangle>>, Arc<Vec<(u32, Vec3)>>)> = cells
            .map(|cell| (Arc::clone(&cell.bounce), Arc::clone(&cell.reflects)))
            .collect();
        let cancel = Arc::clone(&self.bounce.cancel);
        let (sender, receiver) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("mallet bounced light".to_owned())
            .spawn(move || {
                let _time = crate::debug::timing::scope("bounce patches");
                let faces = all_faces(&meshes, BOUNCE_PATCH);
                let triangles = met.iter().flat_map(|(triangles, _)| triangles.iter().copied()).collect();
                let reflectivity = met.iter().flat_map(|(_, reflects)| reflects.iter().copied()).collect();
                let _ = sender.send(build_bounce(faces, total, (triangles, reflectivity), zones.map, &cancel));
            });
        self.bounce.loading = spawned.ok().map(|_| (key, receiver));
    }

    /// What the direct light at the patches comes from: the patches, what casts shadows,
    /// every light, the sky light, the luxel bake shown (`baked`) and the settings that
    /// change how they light.
    fn bounce_key(
        &self,
        options: &LightingOptions,
        ambient: Option<DVec3>,
        (settled, baked): (u64, Option<u64>),
    ) -> u64 {
        signature(|hasher| {
            self.bounce.key.hash(hasher);
            self.casters
                .as_ref()
                .map(|casters| (casters.key, casters.revision))
                .hash(hasher);
            self.props
                .as_ref()
                .filter(|_| options.prop_shadows)
                .map(|props| (props.generation, props.models))
                .hash(hasher);
            for light in &self.prepared {
                (light.key, light.casts).hash(hasher);
                light.color.to_array().map(f64::to_bits).hash(hasher);
            }
            ambient.map(|color| color.to_array().map(f64::to_bits)).hash(hasher);
            baked.hash(hasher);
            (
                options.sky_light,
                options.sky_sample_count(),
                options.sun_shadows,
                options.light_shadows,
                options.prop_shadows,
                options.lights_per_spot(),
                options.small_map_size(),
                options.hdr,
                settled,
            )
                .hash(hasher);
        })
    }

    /// Draws the direct light at every patch of bounced light and copies it to be read
    /// back, when the bounced light shown is not from `wanted` lights and nothing is being
    /// worked out and no new patches are being made. Waits for `ready`: every light's
    /// shadow maps drawn and, with luxel detail, the luxel bake shown, which patches on
    /// faces with luxels take their light from, so the bounce does not depend on which
    /// lights have shadow maps around the camera.
    fn draw_bounce(&mut self, renderer: &Renderer3D, encoder: &mut wgpu::CommandEncoder, wanted: u64, ready: bool) {
        self.bounce.wanted = Some(wanted);
        let busy = !matches!(self.bounce.stage, BounceStage::Idle)
            || self.bounce.loading.is_some()
            || self.bounce.due.is_some();
        if busy || self.bounce.shown == Some(wanted) || !ready {
            return;
        }
        let (Some(gpu), Some(group)) = (self.bounce.worked_on(), self.group.as_ref()) else {
            return;
        };
        if gpu.count == 0 {
            if self.show_bounce(wanted) {
                self.group = Some(self.bind_group(&renderer.device, self.luxels.as_ref()));
            }
            return;
        }
        {
            let mut pass = luxel_pass(
                encoder,
                std::slice::from_ref(&gpu.target.1),
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            );
            pass.set_pipeline(&self.patch_direct);
            pass.set_bind_group(0, &self.local.layers[0].group, &[]);
            pass.set_bind_group(1, &renderer.texture_for(WHITE_KEY).bind_group, &[]);
            pass.set_bind_group(2, group, &[]);
            pass.set_vertex_buffer(0, gpu.points.slice(..));
            pass.draw(0..gpu.count, 0..1);
        }
        let [width, height] = gpu.target_size;
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &gpu.target.0,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &gpu.staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 16),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.bounce.stage = BounceStage::Drawn(wanted);
    }

    /// Takes in finished patches, reads back the direct light drawn at them and starts
    /// bouncing it, and shows the bounced light once it is worked out. Never waits for the
    /// worker threads or the graphics card: on a large map they take far longer than the
    /// editor can stand still.
    fn poll_bounce(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if let Some((key, receiver)) = self.bounce.loading.take() {
            match receiver.try_recv() {
                Ok(ready) => {
                    let made = ready.map(|ready| BounceGpu::new(device, queue, ready, self.bounce.made_at));
                    if self.bounce.showing() && made.is_some() {
                        self.bounce.next = made;
                    } else {
                        self.bounce.gpu = made;
                        self.bounce.next = None;
                        self.bounce.shown = None;
                        self.group = None;
                    }
                    self.bounce.stage = BounceStage::Idle;
                    self.version += 1;
                }
                Err(mpsc::TryRecvError::Empty) => self.bounce.loading = Some((key, receiver)),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        let mut solved = None;
        let Some(gpu) = self.bounce.next.as_ref().or(self.bounce.gpu.as_ref()) else {
            return;
        };
        loop {
            match std::mem::replace(&mut self.bounce.stage, BounceStage::Idle) {
                BounceStage::Idle => break,
                BounceStage::Drawn(key) => {
                    let (sender, receiver) = mpsc::channel();
                    gpu.staging.slice(..).map_async(wgpu::MapMode::Read, move |result| {
                        let _ = sender.send(result.is_ok());
                    });
                    self.bounce.stage = BounceStage::Reading(key, receiver);
                }
                BounceStage::Reading(key, receiver) => {
                    let _ = device.poll(wgpu::Maintain::Poll);
                    match receiver.try_recv() {
                        Ok(true) => {
                            let direct = gpu.read_direct();
                            let setup = Arc::clone(&gpu.setup);
                            let cancel = Arc::clone(&self.bounce.cancel);
                            let (sender, receiver) = mpsc::channel();
                            let spawned = std::thread::Builder::new()
                                .name("mallet bouncing light".to_owned())
                                .spawn(move || {
                                    let _time = crate::debug::timing::scope("bounced light");
                                    let _ = sender.send(setup.solve(&direct, &cancel));
                                });
                            if spawned.is_ok() {
                                self.bounce.stage = BounceStage::Solving(key, receiver);
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => {
                            self.bounce.stage = BounceStage::Reading(key, receiver);
                            self.version += 1;
                            break;
                        }
                        Ok(false) | Err(mpsc::TryRecvError::Disconnected) => break,
                    }
                }
                BounceStage::Solving(key, receiver) => {
                    match receiver.try_recv() {
                        Ok(Some(bounced)) => {
                            gpu.upload(queue, &bounced);
                            self.bounce.average = bounced.average;
                            solved = Some(key);
                            break;
                        }
                        Err(mpsc::TryRecvError::Empty) => {
                            self.bounce.stage = BounceStage::Solving(key, receiver);
                            self.version += 1;
                            break;
                        }
                        Ok(None) | Err(mpsc::TryRecvError::Disconnected) => break,
                    }
                }
            }
        }
        if let Some(key) = solved {
            let _ = self.show_bounce(key);
        }
    }

    /// Puts the bounced light that was just worked out for `key` on show: the newer
    /// patches take the place of those shown until now. Returns whether they did: the
    /// bind groups are let go then, and the one faces draw with has to be made again
    /// before anything is drawn.
    fn show_bounce(&mut self, key: u64) -> bool {
        let newer = self.bounce.next.take();
        let replaced = newer.is_some();
        if let Some(next) = newer {
            self.bounce.gpu = Some(next);
            self.group = None;
            self.bake_group = None;
        }
        self.bounce.shown = Some(key);
        self.version += 1;
        replaced
    }

    /// Starts loading the projected textures the map asks for, when they are not loaded or
    /// loading already.
    fn request_textures(&mut self, scene: &Scene, loader: Option<&MaterialLoader>) {
        let Some(loader) = loader else {
            return;
        };
        let mut names: Vec<String> = scene
            .lighting
            .lights
            .iter()
            .filter_map(|light| light.projection.as_ref())
            .map(|projection| projection.texture.to_ascii_lowercase())
            .collect();
        names.sort();
        names.dedup();
        let cookies_wanted = names != self.cookie_names
            && self
                .cookie_loading
                .as_ref()
                .is_none_or(|(loading, _)| *loading != names);
        if cookies_wanted && !names.is_empty() {
            let (sender, receiver) = mpsc::channel();
            let loader = loader.clone();
            let wanted = names.clone();
            let spawned = std::thread::Builder::new()
                .name("mallet projected textures".to_owned())
                .spawn(move || {
                    let _time = crate::debug::timing::scope("projected textures");
                    let images = wanted
                        .iter()
                        .map(|name| {
                            loader
                                .texture_image(name, COOKIE_SIZE * 2)
                                .map(|image| square(&image, COOKIE_SIZE, false))
                        })
                        .collect();
                    let _ = sender.send(images);
                });
            if spawned.is_ok() {
                self.cookie_loading = Some((names, receiver));
            }
        }
    }

    /// Gets the lights, the light grid and the shadow maps ready for a frame, drawing the
    /// shadow maps that changed into `encoder`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        renderer: &Renderer3D,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        overlay: &Overlay,
        camera: &Camera3D,
        planes: &[Vec4; 6],
        loader: Option<&MaterialLoader>,
        input: LightingInput<'_>,
    ) {
        let options = input.options;
        let device = &renderer.device;
        let queue = &renderer.queue;
        self.request_textures(scene, loader);
        let settled = if renderer.loading.is_empty() && !renderer.awaiting_models {
            renderer.textures_version
        } else {
            0
        };
        let surface_key = signature(|hasher| {
            (
                scene.geometry_generation,
                settled,
                Arc::as_ptr(input.texture_lights) as usize,
                options.texture_lights,
            )
                .hash(hasher);
        });
        if self.surface_key != Some(surface_key) {
            self.surface = if options.texture_lights {
                surface_lights(scene, renderer, input.texture_lights)
            } else {
                Vec::new()
            };
            self.surface_key = Some(surface_key);
        }
        let moving = moving_entities(scene, overlay);
        let seconds = self.started.elapsed().as_secs_f64();
        let gather_key = signature(|hasher| {
            (scene.geometry_generation, surface_key).hash(hasher);
            let mut moving: Vec<u32> = moving.iter().copied().collect();
            moving.sort_unstable();
            moving.hash(hasher);
            (
                options.hdr,
                options.sun,
                options.dynamic_lights,
                options.dark_lights,
                options.sun_shadows,
                options.light_shadows,
                options.light_cutoff().to_bits(),
                options.lights_per_spot(),
            )
                .hash(hasher);
        });
        let lights_key = signature(|hasher| {
            gather_key.hash(hasher);
            format!("{:?}", overlay.transform).hash(hasher);
        });
        if self.lights_key != Some(lights_key) {
            self.prepared = gather(scene, overlay, &moving, &self.surface, options);
            self.everywhere = self.prepared.iter().take_while(|light| light.everywhere).count();
            self.lights_key = Some(lights_key);
        }
        let grid_key = signature(|hasher| {
            for light in &self.prepared[self.everywhere..] {
                (light.key, bakes(light, options)).hash(hasher);
                light.color.to_array().map(f64::to_bits).hash(hasher);
                format!("{:?}", light.light.falloff).hash(hasher);
            }
            for corner in [scene.bounds.min, scene.bounds.max] {
                corner.to_array().map(f64::to_bits).hash(hasher);
            }
            (self.everywhere, options.light_cutoff().to_bits(), options.lights_per_spot()).hash(hasher);
        });
        if self.grid_key != Some(grid_key) {
            self.grid = build_grid(
                &scene.bounds,
                &self.prepared,
                self.everywhere,
                options.light_cutoff(),
                options.lights_per_spot(),
                &|light| bakes(light, options),
            );
            self.grid_key = Some(grid_key);
        }
        self.update_zones(scene);
        self.update_casters(renderer, scene, settled);
        self.update_bounce(scene, renderer, options, settled);
        let dragging = !moving.is_empty() || overlay.transform.is_some();
        self.update_sight(renderer, options, (grid_key, scene.geometry_generation), dragging);
        let cells_key = (grid_key, self.sight.as_ref().map(|(key, _)| *key));
        if self.cells_key != Some(cells_key) {
            let keys: Vec<u64> = self.prepared.iter().map(|light| light.key).collect();
            let sight = self.sight.as_ref().map(|(_, sight)| sight);
            let (cells, indices) = cells_with_sight(&self.grid, &keys, sight);
            let mut replaced = self.cells.write(device, queue, bytemuck::cast_slice(&cells));
            replaced |= self.indices.write(device, queue, bytemuck::cast_slice(&indices));
            if replaced {
                self.group = None;
            }
            self.cells_key = Some(cells_key);
        }
        self.update_props(scene, renderer, options);
        let luxel_mode = options.detail == LightingDetail::Luxels && !scene.bounds.is_empty();
        self.update_luxels(scene, renderer, settled, (luxel_mode, options.keep_baked_light));
        let appearance = |light: &PreviewLight| match (&light.light.pattern, options.animate) {
            (Some(pattern), true) => pattern_brightness(pattern, seconds),
            _ => 1.0,
        };
        let mut gpu: Vec<GpuLight> = self
            .prepared
            .iter()
            .map(|light| pack(light, appearance(light)))
            .collect();
        let mut matrices: Vec<Mat4> = Vec::new();
        let mut drawn = 0;
        let has_bounds = !scene.bounds.is_empty();
        let zones = self.zones.map_or(
            Zones {
                skybox: None,
                map: scene.bounds,
            },
            |(_, zones)| zones,
        );
        let bake_list = if luxel_mode {
            self.bake_list(options)
        } else {
            Vec::new()
        };
        let ambient = scene.lighting.ambient.map(|ambient| ambient.color(options.hdr));
        let (bake_lights, bake_key) = self.bake_keys(&bake_list, options, (settled, ambient));
        if luxel_mode {
            for &index in &bake_list {
                gpu[index].routing[2] = 1.0;
            }
            for (index, light) in self.prepared.iter().enumerate().take(self.everywhere) {
                if light.light.kind == LightKind::Directional {
                    gpu[index].routing[2] = 1.0;
                }
            }
        }
        let luxels_current = self.luxels_next.is_none()
            && self
                .luxels
                .as_ref()
                .is_some_and(|luxels| luxels.shown == Some(bake_key));
        if let Some(luxels) = self.luxels.as_mut().filter(|_| luxels_current) {
            luxels.bake = None;
            luxels.group = None;
        }
        let luxels_shown = luxel_mode
            && self.luxels.as_ref().is_some_and(|luxels| match options.keep_baked_light {
                true => luxels.shown.is_some() && luxels.shown_lights == Some(bake_lights),
                false => luxels.shown == Some(bake_key),
            });
        self.changes.follow(scene);
        let casters = self.casters.as_ref();
        let props = self.props.as_ref().filter(|_| options.prop_shadows);
        let prop_models = props.map(|props| props.models);

        let (chosen, small) = if options.light_shadows && has_bounds {
            self.choose_shadowed(
                camera,
                planes,
                (options.shadowed_light_count(), options.more_shadowed_count()),
                max_layers(device),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        let needed: u32 = chosen.iter().map(|&index| layers_for(&self.prepared[index])).sum();
        let local_size = options.light_map_size();
        let (want_size, want_count) = if needed == 0 {
            if options.light_shadows {
                (self.local.size, self.local.layers.len() as u32)
            } else {
                (1, 1)
            }
        } else {
            let count = needed.next_multiple_of(6).min(max_layers(device));
            let keep = self.local.size == local_size && self.local.layers.len() as u32 >= count;
            if keep {
                (self.local.size, self.local.layers.len() as u32)
            } else {
                (
                    local_size,
                    count.max(self.local.layers.len() as u32).min(max_layers(device)),
                )
            }
        };
        if self.local.size != want_size || self.local.layers.len() as u32 != want_count {
            self.local = ShadowSet::new(
                device,
                &renderer.uniform_layout,
                want_size,
                want_count,
                "mallet light shadows",
            );
            self.slots.clear();
            self.group = None;
        }
        let wanted = self.runs(&chosen);
        allocate_runs(&mut self.slots, self.local.layers.len(), &wanted);
        matrices.resize(self.local.layers.len(), Mat4::IDENTITY);
        let hurry = Instant::now() + REDRAW_TIME;
        let (mut redrawn, mut behind) = (0, 0);
        for &index in &chosen {
            let light = &self.prepared[index];
            let Some(&(first, count)) = self.slots.get(&light.key) else {
                continue;
            };
            let (views, offset) = local_views(light, count, self.local.size);
            for (face, matrix) in views.iter().enumerate() {
                let layer = first as usize + face;
                matrices[layer] = *matrix;
                let content = signature(|hasher| {
                    (light.key, face, options.prop_shadows, prop_models, settled).hash(hasher);
                    self.local.size.hash(hasher);
                });
                let held = &self.local.layers[layer];
                let known = held.content == Some(content) && self.changes.reaches(held.drawn);
                let stale = !known || self.changes.seen_through(held.drawn, &frustum_planes(*matrix));
                if stale && known && redrawn > 0 && Instant::now() >= hurry {
                    behind += 1;
                } else if stale {
                    redrawn += usize::from(known);
                    draw_layer(
                        renderer,
                        encoder,
                        &self.layer_casters,
                        &self.local.layers[layer],
                        *matrix,
                        (casters, props),
                        Blockers { zone: None, sky: true },
                        None,
                        None,
                    );
                    self.local.layers[layer].content = Some(content);
                    self.local.layers[layer].drawn = self.changes.revision;
                    drawn += 1;
                }
            }
            gpu[index].shadow[0] = first as f32;
            gpu[index].shadow[1] = count as f32;
            gpu[index].extra[0] = offset;
            if light.light.kind == LightKind::Projected {
                gpu[index].extra[2] = first as f32;
            }
        }

        let reserve = if luxel_mode && options.light_shadows {
            BAKE_TILES
        } else {
            0
        };
        let small_needed: u32 = small
            .iter()
            .map(|&index| layers_for(&self.prepared[index]))
            .sum::<u32>()
            + reserve;
        let small_size = options.small_map_size();
        let want_shape = if small_needed == 0 {
            if options.light_shadows && options.more_shadowed_count() > 0 && has_bounds {
                self.atlas.shape()
            } else {
                (0, 0)
            }
        } else {
            let per_layer = (ATLAS_SIDE / small_size).max(1).pow(2);
            let layers = small_needed.div_ceil(per_layer).min(max_layers(device));
            let (tile, held) = self.atlas.shape();
            if tile == small_size && held >= layers {
                (tile, held)
            } else if tile == small_size {
                (small_size, layers.max(held))
            } else {
                (small_size, layers)
            }
        };
        if self.atlas.shape() != want_shape {
            self.atlas = ShadowAtlas::new(device, &renderer.uniform_layout, want_shape.0, want_shape.1);
            self.atlas_slots.clear();
            self.group = None;
        }
        let wanted = self.runs(&small);
        let room = self.atlas.tiles.len().saturating_sub(reserve as usize);
        allocate_runs(&mut self.atlas_slots, room, &wanted);
        let atlas_base = matrices.len() as u32;
        matrices.resize(matrices.len() + self.atlas.tiles.len(), Mat4::IDENTITY);
        let mut budget = ATLAS_TILES_PER_FRAME;
        let mut pending: Vec<(u32, Mat4, u64)> = Vec::new();
        let (mut small_ready, mut waiting) = (0, 0);
        let mut again = REDRAW_TILES;
        for &index in &small {
            let light = &self.prepared[index];
            let Some(&(first, count)) = self.atlas_slots.get(&light.key) else {
                continue;
            };
            let (views, offset) = local_views(light, count, self.atlas.tile);
            let (mut ready, mut late) = (true, false);
            for (face, matrix) in views.iter().enumerate() {
                let tile = first + face as u32;
                matrices[(atlas_base + tile) as usize] = *matrix;
                let content = signature(|hasher| {
                    (light.key, face, options.prop_shadows, prop_models, settled, self.atlas.tile).hash(hasher);
                });
                let held = &self.atlas.tiles[tile as usize];
                let drawn_before = held.content == Some(content) && self.changes.reaches(held.drawn);
                if drawn_before && !self.changes.seen_through(held.drawn, &frustum_planes(*matrix)) {
                    continue;
                }
                if budget == 0 || (drawn_before && again == 0) {
                    ready &= drawn_before;
                    late |= drawn_before;
                    continue;
                }
                budget -= 1;
                again -= usize::from(drawn_before);
                pending.push((tile, *matrix, content));
            }
            if !ready {
                waiting += 1;
                continue;
            }
            behind += usize::from(late);
            small_ready += 1;
            gpu[index].shadow[0] = first as f32;
            gpu[index].shadow[1] = count as f32;
            gpu[index].extra[0] = offset;
            gpu[index].routing[1] = 1.0;
            if light.light.kind == LightKind::Projected {
                gpu[index].extra[2] = (atlas_base + first) as f32;
            }
        }
        let first_bake = gpu.len() as u32;
        let mut bake_tiles: Vec<(u32, Mat4, u64)> = Vec::new();
        let mut bake_work: Option<(bool, u32)> = None;
        let most = if luxels_shown { self.bake_pace } else { BAKE_LIGHTS };
        let laid_out = self.luxel_loading.is_none() && self.luxel_due.is_none();
        let flat_ready = self.flat_seen == self.changes.revision;
        let baked_into = match &mut self.luxels_next {
            Some(next) => Some(next),
            None => self.luxels.as_mut().filter(|_| laid_out),
        };
        let mut bake_held = false;
        if let Some(luxels) = baked_into.filter(|_| luxel_mode && !luxels_current) {
            let start = luxels.bake.is_none_or(|(key, _)| key != bake_key);
            bake_held = start && !flat_ready;
            if start && flat_ready {
                luxels.bake = Some((bake_key, 0));
                luxels.group = None;
            }
            let mut next = luxels.bake.map_or(0, |(_, next)| next);
            let scratch = self.atlas.tiles.len() as u32 - room as u32;
            if !bake_held && luxels.group.as_ref().is_none_or(|group| next >= group.end) {
                luxels.group = Some(luxels.group_from(device, &self.prepared, &bake_list, next, scratch));
            }
            let end = luxels.group.as_ref().filter(|_| !bake_held).map_or(next, |group| group.end);
            let mut tile = room as u32;
            let mut batch = 0;
            while next < end && batch < most {
                let light = &self.prepared[bake_list[next]];
                let count = if light.casts { layers_for(light) } else { 0 };
                let mut packed = pack(light, 1.0);
                if count > 0 && tile + count <= self.atlas.tiles.len() as u32 {
                    let (views, offset) = local_views(light, count, self.atlas.tile);
                    for (face, matrix) in views.iter().enumerate() {
                        let at = tile + face as u32;
                        matrices[(atlas_base + at) as usize] = *matrix;
                        bake_tiles.push((at, *matrix, 0));
                    }
                    packed.shadow[0] = tile as f32;
                    packed.shadow[1] = count as f32;
                    packed.extra[0] = offset;
                    packed.routing[1] = 1.0;
                    tile += count;
                }
                gpu.push(packed);
                batch += 1;
                next += 1;
            }
            if !bake_held {
                luxels.bake = Some((bake_key, next));
                bake_work = Some((start, batch as u32));
            }
        }
        if !pending.is_empty() || !bake_tiles.is_empty() {
            let mut tiles = pending.clone();
            tiles.extend_from_slice(&bake_tiles);
            let began = Instant::now();
            draw_tiles(
                renderer,
                encoder,
                (&self.tile_casters, &self.tile_clear),
                &self.atlas,
                &tiles,
                (casters, props),
            );
            if luxels_shown && !bake_tiles.is_empty() {
                let [slow, quick] = BAKE_PACE;
                self.bake_pace = match began.elapsed() {
                    spent if spent > slow => (self.bake_pace / 2).max(1),
                    spent if spent < quick => (self.bake_pace + self.bake_pace / 2 + 1).min(BAKE_LIGHTS),
                    _ => self.bake_pace,
                };
            }
            for (tile, _, content) in &pending {
                self.atlas.tiles[*tile as usize].content = Some(*content);
                self.atlas.tiles[*tile as usize].drawn = self.changes.revision;
            }
            for (tile, ..) in &bake_tiles {
                self.atlas.tiles[*tile as usize].content = None;
            }
            drawn += tiles.len();
        }
        let waiting = waiting + behind;
        if waiting > 0 {
            self.version += 1;
        }

        let suns: Vec<usize> = if options.sun_shadows && has_bounds {
            (0..self.everywhere)
                .filter(|&index| {
                    self.prepared[index].light.kind == LightKind::Directional && self.prepared[index].casts
                })
                .take(MAX_SUNS)
                .collect()
        } else {
            Vec::new()
        };
        let places: Vec<(Zone, Bounds)> = std::iter::once((Zone::Map, zones.map))
            .chain(zones.skybox.map(|skybox| (Zone::Skybox, skybox)))
            .collect();
        let sun_size = if suns.is_empty() { 1 } else { options.sun_map_size() };
        let sun_count = (suns.len() * places.len()).max(1) as u32;
        if self.suns.size != sun_size || self.suns.layers.len() as u32 != sun_count {
            self.suns = ShadowSet::new(
                device,
                &renderer.uniform_layout,
                sun_size,
                sun_count,
                "mallet sun shadows",
            );
            self.group = None;
        }
        if !suns.is_empty() {
            self.sky_cut.ensure(device, sun_size);
        }
        let sun_base = matrices.len() as u32;
        matrices.resize(matrices.len() + self.suns.layers.len(), Mat4::IDENTITY);
        let (mut flat, mut behind_flat) = (REDRAW_FLAT, 0);
        let skybox_at = zones
            .skybox
            .map(|skybox| [skybox.min, skybox.max].map(|corner| corner.to_array().map(f64::to_bits)));
        let mut sun_offsets = [0.0f32; 2];
        for (number, &index) in suns.iter().enumerate() {
            let light = &self.prepared[index];
            for (place, (zone, bounds)) in places.iter().enumerate() {
                let layer = number * places.len() + place;
                let (matrix, texel) = directional_view(light.light.direction.as_vec3(), bounds, sun_size);
                matrices[sun_base as usize + layer] = matrix;
                sun_offsets[place] = texel * 1.5;
                let content = signature(|hasher| {
                    (light.key, options.prop_shadows, prop_models, settled, sun_size, *zone).hash(hasher);
                    for value in [bounds.min, bounds.max] {
                        value.to_array().map(f64::to_bits).hash(hasher);
                    }
                    skybox_at.hash(hasher);
                });
                let held = &self.suns.layers[layer];
                let known = held.content == Some(content) && self.changes.reaches(held.drawn);
                let region = if known {
                    self.changes.region(held.drawn, matrix, sun_size)
                } else {
                    Some([0, 0, sun_size, sun_size])
                };
                let late = known && region.is_some() && flat == 0;
                flat = flat.saturating_sub(usize::from(known && region.is_some()));
                behind_flat += usize::from(late);
                if let Some(region) = region.filter(|_| !late) {
                    draw_layer(
                        renderer,
                        encoder,
                        &self.layer_casters,
                        &self.suns.layers[layer],
                        matrix,
                        (casters, props),
                        Blockers {
                            zone: Some(*zone),
                            sky: false,
                        },
                        self.sky_cut
                            .targets
                            .get(&sun_size)
                            .map(|target| (&self.sky_cut, target)),
                        part_of_map(region, sun_size).map(|part| (part, sun_size, &self.layer_clear)),
                    );
                    self.suns.layers[layer].content = Some(content);
                    self.suns.layers[layer].drawn = self.changes.revision;
                    drawn += 1;
                }
            }
            gpu[index].shadow[0] = number as f32;
        }

        let sky_count = if options.sky_light && ambient.is_some() && has_bounds {
            options.sky_sample_count()
        } else {
            0
        };
        let sky_size = if sky_count == 0 { 1 } else { SKY_SHADOW_SIZE };
        if self.sky.size != sky_size || self.sky.layers.len() as u32 != sky_count.max(1) {
            self.sky = ShadowSet::new(
                device,
                &renderer.uniform_layout,
                sky_size,
                sky_count,
                "mallet sky shadows",
            );
            self.group = None;
        }
        if sky_count > 0 {
            self.sky_cut.ensure(device, sky_size);
        }
        let sky_base = matrices.len() as u32;
        let directions = sky_directions(sky_count);
        matrices.resize(matrices.len() + self.sky.layers.len(), Mat4::IDENTITY);
        let mut sky_offset = 0.0;
        for (layer, toward) in directions.iter().enumerate() {
            let (matrix, texel) = directional_view(-*toward, &zones.map, sky_size);
            matrices[sky_base as usize + layer] = matrix;
            sky_offset = texel * 1.5;
            let content = signature(|hasher| {
                (layer, sky_count, options.prop_shadows, prop_models, settled).hash(hasher);
                for value in [zones.map.min, zones.map.max] {
                    value.to_array().map(f64::to_bits).hash(hasher);
                }
                skybox_at.hash(hasher);
            });
            let held = &self.sky.layers[layer];
            let known = held.content == Some(content) && self.changes.reaches(held.drawn);
            let region = if known {
                self.changes.region(held.drawn, matrix, sky_size)
            } else {
                Some([0, 0, sky_size, sky_size])
            };
            let late = known && region.is_some() && flat == 0;
            flat = flat.saturating_sub(usize::from(known && region.is_some()));
            behind_flat += usize::from(late);
            if let Some(region) = region.filter(|_| !late) {
                draw_layer(
                    renderer,
                    encoder,
                    &self.layer_casters,
                    &self.sky.layers[layer],
                    matrix,
                    (casters, props),
                    Blockers {
                        zone: Some(Zone::Map),
                        sky: false,
                    },
                    self.sky_cut
                        .targets
                        .get(&sky_size)
                        .map(|target| (&self.sky_cut, target)),
                    part_of_map(region, sky_size).map(|part| (part, sky_size, &self.layer_clear)),
                );
                self.sky.layers[layer].content = Some(content);
                self.sky.layers[layer].drawn = self.changes.revision;
                drawn += 1;
            }
        }

        if behind_flat == 0 {
            self.flat_seen = self.changes.revision;
        }
        let waiting = waiting + behind_flat + usize::from(bake_held);
        if behind_flat > 0 || bake_held {
            self.version += 1;
        }

        for (index, light) in self.prepared.iter().enumerate() {
            if light.light.kind == LightKind::Projected && gpu[index].shadow[0] < 0.0 {
                let (views, _) = local_views(light, 1, 256);
                gpu[index].extra[2] = matrices.len() as f32;
                matrices.push(views[0]);
            }
            if let Some(projection) = &light.light.projection {
                let texture = projection.texture.to_ascii_lowercase();
                gpu[index].shadow[2] = self
                    .cookie_names
                    .iter()
                    .position(|name| *name == texture)
                    .map_or(-1.0, |layer| layer as f32);
            }
        }

        let mut replaced = self.lights.write(device, queue, bytemuck::cast_slice(&gpu));
        let matrix_data: Vec<[f32; 16]> = matrices.iter().map(Mat4::to_cols_array).collect();
        replaced |= self.matrices.write(device, queue, bytemuck::cast_slice(&matrix_data));
        let samples: Vec<[f32; 4]> = directions.iter().map(|toward| toward.extend(0.0).to_array()).collect();
        replaced |= self.sky_samples.write(device, queue, bytemuck::cast_slice(&samples));
        if replaced {
            self.group = None;
        }
        let normalisation = 1.0 / directions.iter().map(|toward| toward.z).sum::<f32>().max(1e-3);
        let mut frame = self.frame_data(
            scene,
            camera,
            options,
            ambient,
            [sun_base, sky_base, sky_count],
            [sun_offsets[0], sky_offset, normalisation],
        );
        frame.atlas = [
            self.atlas.tile.max(1),
            self.atlas.per_row,
            self.atlas.per_layer(),
            atlas_base,
        ];
        if let Some(skybox) = zones.skybox {
            frame.skybox_min = (skybox.min - DVec3::ONE).as_vec3().extend(1.0).to_array();
            frame.skybox_max = (skybox.max + DVec3::ONE).as_vec3().extend(sun_offsets[1]).to_array();
        }
        let batch = bake_work.map_or(0, |(_, count)| count);
        frame.luxels = [first_bake, batch, u32::from(luxels_shown), 0];
        if let Some(gpu) = self.bounce.gpu.as_ref().filter(|_| self.bounce.showing()) {
            let grid = gpu.setup.cubes;
            frame.bounce_origin = grid.origin.extend(grid.cell).to_array();
            frame.bounce_size = [grid.size[0], grid.size[1], grid.size[2], 1];
        }
        queue.write_buffer(&self.frame, 0, bytemuck::bytes_of(&frame));
        self.frame_now = frame;
        if self.group.is_none() {
            self.group = Some(self.bind_group(device, self.luxels.as_ref()));
            self.bake_group = None;
        }
        if self.bake_group.is_none() && self.luxels_next.is_some() {
            self.bake_group = Some(self.bind_group(device, self.luxels_next.as_ref()));
        }
        if let Some((start, _)) = bake_work {
            self.bake(renderer, encoder, start, (bake_list.len(), bake_lights));
        }
        if options.bounced_light {
            let baked = luxels_current.then_some(bake_key);
            let none_coming = self.luxels.is_none() && self.luxel_loading.is_none() && self.luxel_due.is_none();
            let luxels_settled = !luxel_mode || luxels_current || none_coming;
            let wanted = self.bounce_key(options, ambient, (settled, baked));
            self.draw_bounce(renderer, encoder, wanted, waiting == 0 && luxels_settled);
        }
        self.stats = LightingStats {
            lights: self.prepared.len(),
            texture_lights: self
                .prepared
                .iter()
                .filter(|light| light.light.kind == LightKind::Surface)
                .count(),
            everywhere: self.everywhere,
            grid_cells: self.grid.cells.len(),
            busiest_cell: self.grid.busiest,
            shadowed: chosen.len() + suns.len(),
            small_shadowed: small_ready,
            waiting,
            shadow_layers: self.local.layers.len()
                + self.suns.layers.len()
                + self.sky.layers.len()
                + self.atlas.tiles.len(),
            shadow_maps_drawn: drawn,
            glows: 0,
            skybox: zones.skybox,
            luxels: self.luxels.as_ref().map_or(0, |luxels| luxels.layout.luxels),
            luxel_scale: self.luxels.as_ref().map_or(1.0, |luxels| luxels.layout.coarser),
            baking: self
                .luxels_next
                .as_ref()
                .or(self.luxels.as_ref())
                .and_then(|luxels| luxels.bake)
                .map(|(_, next)| next as f32 / bake_list.len().max(1) as f32),
            luxels_shown,
            bounce_patches: self.bounce.gpu.as_ref().map_or(0, |gpu| gpu.setup.patches.len()),
            bounce_cubes: self
                .bounce
                .gpu
                .as_ref()
                .map_or(0, |gpu| gpu.setup.cubes.size.iter().product::<u32>() as usize),
            bounce_shown: self.bounce.showing(),
            bounce_working: self.bounce.pending(),
            bounce_reflectivity: self
                .bounce
                .gpu
                .as_ref()
                .map_or(0.0, |gpu| gpu.setup.average_reflectivity()),
            bounce_average: self.bounce.average,
        };
        if self.stats.baking.is_some() {
            self.version += 1;
        }
    }

    /// Records this frame's part of a bake into the luxel texture faces do not show: sky
    /// light and sunlight first when the bake starts, then this frame's lights over the
    /// faces their group reaches. The bake goes into the luxels of the newer layout when
    /// there is one, else into those on show. Once every light of the bake is in, of
    /// `total` and with the lights and settings `lights`, faces show it from the next
    /// frame on, the newer luxels taking the place of the older; the bind group is made
    /// again at once, so this frame still draws.
    fn bake(
        &mut self,
        renderer: &Renderer3D,
        encoder: &mut wgpu::CommandEncoder,
        start: bool,
        (total, lights): (usize, u64),
    ) {
        let newer = self.luxels_next.is_some();
        let group = if newer { &self.bake_group } else { &self.group };
        let baked_into = match &mut self.luxels_next {
            Some(next) => Some(next),
            None => self.luxels.as_mut(),
        };
        let (Some(luxels), Some(group)) = (baked_into, group.as_ref()) else {
            return;
        };
        let target = &luxels.lights[1 - luxels.front].targets;
        let view_group = &self.local.layers[0].group;
        let texture_group = &renderer.texture_for(WHITE_KEY).bind_group;
        if start {
            let mut sky = luxel_pass(encoder, target, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            sky.set_pipeline(&self.bake_sky);
            sky.set_bind_group(0, view_group, &[]);
            sky.set_bind_group(1, texture_group, &[]);
            sky.set_bind_group(2, group, &[]);
            sky.draw(0..3, 0..1);
        }
        let reached = luxels.group.as_ref().and_then(|lit| Some((lit.clips.as_ref()?, lit.count)));
        if let Some((clips, count)) = reached {
            let mut pass = luxel_pass(encoder, target, wgpu::LoadOp::Load);
            pass.set_pipeline(&self.bake_lights);
            pass.set_bind_group(0, view_group, &[]);
            pass.set_bind_group(1, texture_group, &[]);
            pass.set_bind_group(2, group, &[]);
            pass.set_vertex_buffer(0, clips.slice(..));
            pass.draw(0..4, 0..count);
        }
        let Some((key, next)) = luxels.bake else {
            return;
        };
        if next < total {
            return;
        }
        luxels.front = 1 - luxels.front;
        luxels.shown = Some(key);
        luxels.shown_lights = Some(lights);
        luxels.bake = None;
        luxels.group = None;
        if newer {
            self.luxels = self.luxels_next.take();
            self.bake_group = None;
        }
        self.group = Some(self.bind_group(&renderer.device, self.luxels.as_ref()));
        self.version += 1;
    }

    /// Lays the luxels out again on a worker thread when the lightmapped faces or their
    /// textures changed, once they have stayed as they are for [`LAYOUT_DELAY`]; an edit
    /// that changes none of those faces, such as moving a prop, keeps the layout and only
    /// has the light baked again. With `keep`, the bake on show stays on show
    /// meanwhile: the faces of the meshes that changed since it was laid out are struck
    /// from it and lit per pixel, and the new layout is baked in the background as
    /// [`Self::luxels_next`]. Without it, or when the scene does not say what changed or
    /// the textures did, all faces are lit per pixel until the new bake is done. Lets the
    /// luxels go when faces are not `wanted` lit from them.
    fn update_luxels(&mut self, scene: &Scene, renderer: &Renderer3D, settled: u64, (wanted, keep): (bool, bool)) {
        if !wanted {
            self.luxel_loading = None;
            self.luxel_due = None;
            self.luxels_next = None;
            self.bake_group = None;
            if self.luxels.take().is_some() {
                self.group = None;
            }
            return;
        }
        let faces = LuxelFaces::follow(&mut self.luxel_faces, scene, renderer, settled);
        let key = signature(|hasher| (faces.revision, settled).hash(hasher));
        if let Some(luxels) = self.luxels.as_mut().filter(|luxels| luxels.layout.key == key) {
            luxels.followed = scene.geometry_generation;
            self.luxel_loading = None;
            self.luxel_due = None;
            if self.luxels_next.take().is_some() {
                self.bake_group = None;
            }
            return;
        }
        let kept = keep
            && self.luxels.as_mut().is_some_and(|luxels| {
                luxels.shown.is_some() && luxels.settled == settled && luxels.strike_changed(scene, &renderer.queue)
            });
        if !kept && self.luxels.take().is_some() {
            self.group = None;
        }
        if self.luxels_next.as_ref().is_some_and(|next| next.layout.key == key) {
            return;
        }
        if self.luxels_next.take().is_some() {
            self.bake_group = None;
        }
        if self.luxel_loading.as_ref().is_none_or(|(loading, _)| *loading != key) {
            self.luxel_loading = None;
            let since = match self.luxel_due {
                Some((due, since)) if due == key => since,
                _ => Instant::now(),
            };
            self.luxel_due = Some((key, since));
            self.version += 1;
            if since.elapsed() < LAYOUT_DELAY {
                return;
            }
            self.luxel_due = None;
            let (meshes, total) = (faces.meshes.clone(), faces.total);
            let (sender, receiver) = mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("mallet luxel layout".to_owned())
                .spawn(move || {
                    let _time = crate::debug::timing::scope("luxel layout");
                    let faces = all_faces(&meshes, 1.0);
                    let _ = sender.send(LuxelLayout::build(&faces, total, key, (MAX_LUXELS, MAX_LUXELS)));
                });
            self.luxel_loading = spawned.ok().map(|_| (key, receiver));
        }
        let Some((loading, receiver)) = self.luxel_loading.take() else {
            return;
        };
        match receiver.try_recv() {
            Ok(layout) => {
                let made = (scene.geometry_generation, settled);
                let luxels = Luxels::new(&renderer.device, &renderer.queue, layout, made);
                if self.luxels.is_some() {
                    self.luxels_next = Some(luxels);
                    self.bake_group = None;
                } else {
                    self.luxels = Some(luxels);
                    self.group = None;
                }
                self.version += 1;
            }
            Err(mpsc::TryRecvError::Empty) => {
                self.luxel_loading = Some((loading, receiver));
                self.version += 1;
            }
            Err(mpsc::TryRecvError::Disconnected) => {}
        }
    }

    /// The lights baked into luxels: all but suns, which are baked with the sky light,
    /// lights being dragged, projected textures, lights only for models and, while
    /// appearances play, lights with one. Those stay live, lit per pixel.
    fn bake_list(&self, options: &LightingOptions) -> Vec<usize> {
        self.prepared
            .iter()
            .enumerate()
            .filter(|(_, light)| bakes(light, options))
            .map(|(index, _)| index)
            .collect()
    }

    /// What a bake of luxel lighting comes from. The first is the baked lights and suns,
    /// each with all the shader lights by, the sky's light `ambient` and the settings
    /// that change how they light; the second is all of it: those, the layout that is
    /// baked into, what casts shadows and the textures' version.
    fn bake_keys(
        &self,
        list: &[usize],
        options: &LightingOptions,
        (settled, ambient): (u64, Option<DVec3>),
    ) -> (u64, u64) {
        let lights = signature(|hasher| {
            let suns = self
                .prepared
                .iter()
                .take(self.everywhere)
                .filter(|light| light.light.kind == LightKind::Directional);
            for light in list.iter().map(|&index| &self.prepared[index]).chain(suns) {
                (light.key, light.casts).hash(hasher);
                bytemuck::bytes_of(&pack(light, 1.0)).hash(hasher);
            }
            ambient.map(|color| color.to_array().map(f64::to_bits)).hash(hasher);
            (
                options.sky_light,
                options.sky_sample_count(),
                options.sun_shadows,
                options.light_shadows,
                options.prop_shadows,
                options.bounce_share().to_bits(),
                options.small_map_size(),
                options.sun_map_size(),
                options.softness().to_bits(),
                options.hdr,
            )
                .hash(hasher);
        });
        let whole = signature(|hasher| {
            let baked_into = self.luxels_next.as_ref().or(self.luxels.as_ref());
            baked_into.map(|luxels| luxels.layout.key).hash(hasher);
            self.casters
                .as_ref()
                .map(|casters| (casters.key, casters.revision))
                .hash(hasher);
            self.props
                .as_ref()
                .filter(|_| options.prop_shadows)
                .map(|props| (props.generation, props.models))
                .hash(hasher);
            (lights, settled).hash(hasher);
        });
        (lights, whole)
    }

    /// Picks the lights that get shadow maps, the brightest around the camera and those in
    /// view first: the first of `budgets` get their own maps, and the next small ones in
    /// the atlas. Lights keep the maps they have unless another is clearly brighter.
    fn choose_shadowed(
        &self,
        camera: &Camera3D,
        planes: &[Vec4; 6],
        (budget, more): (usize, usize),
        max_layers: u32,
    ) -> (Vec<usize>, Vec<usize>) {
        if budget + more == 0 {
            return (Vec::new(), Vec::new());
        }
        let scored: Vec<(f64, usize)> = self
            .prepared
            .iter()
            .enumerate()
            .filter(|(_, light)| light.casts && light.light.kind != LightKind::Directional)
            .map(|(index, light)| {
                let distance = light.light.origin.distance(camera.position);
                let mut score = light.color.max_element() * light.light.falloff.at(distance.max(64.0));
                let reach = DVec3::splat(light.reach);
                let (low, high) = (light.light.origin - reach, light.light.origin + reach);
                if !box_visible(planes, low.as_vec3(), high.as_vec3()) {
                    score *= 0.1;
                }
                (score, index)
            })
            .collect();
        let ranked = |slots: &HashMap<u64, (u32, u32)>, skip: &HashSet<usize>| {
            let mut order: Vec<(f64, usize)> = scored
                .iter()
                .filter(|(_, index)| !skip.contains(index))
                .map(|&(score, index)| {
                    let kept = slots.contains_key(&self.prepared[index].key);
                    (if kept { score * KEEP_BONUS } else { score }, index)
                })
                .collect();
            order.sort_by(|a, b| b.0.total_cmp(&a.0));
            order
        };
        let mut chosen = Vec::new();
        let mut layers = 0;
        for (_, index) in ranked(&self.slots, &HashSet::new()) {
            if chosen.len() >= budget {
                break;
            }
            let count = layers_for(&self.prepared[index]);
            if layers + count > max_layers {
                continue;
            }
            layers += count;
            chosen.push(index);
        }
        let taken: HashSet<usize> = chosen.iter().copied().collect();
        let small = ranked(&self.atlas_slots, &taken)
            .into_iter()
            .take(more)
            .map(|(_, index)| index)
            .collect();
        (chosen, small)
    }

    /// The keys of lights and how many shadow maps each needs.
    fn runs(&self, lights: &[usize]) -> Vec<(u64, u32)> {
        lights
            .iter()
            .map(|&index| (self.prepared[index].key, layers_for(&self.prepared[index])))
            .collect()
    }

    /// Finds the 3D skybox, and how far the rest of the map reaches, when the geometry
    /// changed.
    fn update_zones(&mut self, scene: &Scene) {
        if self
            .zones
            .is_some_and(|(generation, _)| generation == scene.geometry_generation)
        {
            return;
        }
        let skybox = skybox_bounds(scene);
        let mut map = Bounds::EMPTY;
        for mesh in scene.meshes.iter().filter(|mesh| !mesh.bounds.is_empty()) {
            if zone_of(skybox.as_ref(), mesh.bounds.center()) == Zone::Map {
                map.add_bounds(&mesh.bounds);
            }
        }
        if map.is_empty() {
            map = scene.bounds;
        }
        self.zones = Some((scene.geometry_generation, Zones { skybox, map }));
    }

    /// Brings the shadow casters up to the cached map faces: all of them when the
    /// textures or the 3D skybox changed or every chunk of faces was made anew, otherwise
    /// only those of the chunks an edit made again.
    fn update_casters(&mut self, renderer: &Renderer3D, scene: &Scene, settled: u64) {
        let skybox = self.zones.and_then(|(_, zones)| zones.skybox);
        let key = signature(|hasher| {
            settled.hash(hasher);
            if let Some(skybox) = skybox {
                for value in [skybox.min, skybox.max] {
                    value.to_array().map(f64::to_bits).hash(hasher);
                }
            }
        });
        let stamp = renderer.face_stamp.get();
        let built = renderer.faces.as_ref().map_or(stamp, |faces| faces.built);
        let whole = self
            .casters
            .as_ref()
            .is_none_or(|casters| casters.key != key || casters.stamp < built);
        if whole {
            self.casters = Some(Casters {
                key,
                stamp: 0,
                revision: 0,
                cells: HashMap::new(),
            });
        }
        let Some(casters) = &mut self.casters else {
            return;
        };
        let since = casters.stamp;
        casters.stamp = stamp;
        let Some(faces) = &renderer.faces else {
            return;
        };
        let dirty: Vec<[i32; 3]> = if whole {
            faces.cells.keys().copied().collect()
        } else {
            let again = faces.rebuilt.iter().filter(|(_, at)| **at > since);
            again.map(|(cell, _)| *cell).collect()
        };
        if dirty.is_empty() && !whole {
            return;
        }
        let shadowless = scene.shadowless_faces();
        for cell in dirty {
            let made = faces
                .cells
                .get(&cell)
                .and_then(|faces| CasterCell::build(renderer, faces, skybox.as_ref(), &shadowless));
            match made {
                Some(made) => casters.cells.insert(cell, made),
                None => casters.cells.remove(&cell),
            };
        }
        self.caster_revision += 1;
        casters.revision = self.caster_revision;
    }

    /// Rebuilds the instance buffer of every prop that blocks light when an edit changed
    /// a prop, more models have loaded or the 3D skybox moved, and when the scene does
    /// not say what an edit changed. Every other edit leaves the props as they are.
    fn update_props(&mut self, scene: &Scene, renderer: &Renderer3D, options: &LightingOptions) {
        let models = renderer.gpu_models.values().filter(|model| model.is_some()).count();
        if !options.prop_shadows {
            return;
        }
        let skybox = self.zones.and_then(|(_, zones)| zones.skybox);
        let kept = self
            .props
            .as_mut()
            .filter(|props| props.models == models && props.skybox == skybox);
        if let Some(props) = kept {
            let is_prop = |at: &usize| {
                props.meshes.binary_search(&(*at as u32)).is_ok()
                    || scene.meshes.get(*at).is_some_and(|mesh| mesh.model.is_some())
            };
            let changed = || super::changed_meshes(scene, props.followed);
            let untouched = props.followed == scene.geometry_generation
                || changed().is_some_and(|(changed, _)| !changed.iter().any(is_prop));
            if untouched {
                props.followed = scene.geometry_generation;
                return;
            }
        }
        let mut found: Vec<(PropCaster, ModelInstanceData, [i32; 3])> = Vec::new();
        let mut meshes = Vec::new();
        for (number, mesh) in scene.meshes.iter().enumerate() {
            let Some(instance) = mesh.model.as_ref().filter(|instance| instance.casts_shadows) else {
                continue;
            };
            if renderer.gpu_models.get(&instance.key).is_none_or(Option::is_none) {
                continue;
            }
            meshes.push(number as u32);
            let center = mesh.bounds.center();
            found.push((
                PropCaster {
                    key: instance.key.clone(),
                    min: mesh.bounds.min.as_vec3(),
                    max: mesh.bounds.max.as_vec3(),
                    zone: zone_of(skybox.as_ref(), center),
                },
                ModelInstanceData {
                    transform: instance.transform.as_mat4().to_cols_array(),
                    tint: [1.0, 1.0, 1.0, 0.0],
                },
                (center.as_vec3() / CASTER_CHUNK).floor().as_ivec3().to_array(),
            ));
        }
        found.sort_by(|a, b| a.0.key.cmp(&b.0.key).then(a.2.cmp(&b.2)));
        let data: Vec<ModelInstanceData> = found.iter().map(|(_, data, _)| *data).collect();
        let buffer = (!data.is_empty()).then(|| {
            renderer.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mallet shadow props"),
                contents: bytemuck::cast_slice(&data),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        self.props = Some(PropCasters {
            generation: scene.geometry_generation,
            followed: scene.geometry_generation,
            models,
            skybox,
            meshes,
            buffer,
            props: found.into_iter().map(|(prop, ..)| prop).collect(),
        });
    }

    /// Sets the grid the frame draws on brush faces: the units between its lines, between
    /// the highlighted ones and between the major ones, with 0 first for no grid. Called
    /// after [`Self::prepare`], which writes the rest of the frame without one.
    pub(super) fn set_face_grid(&self, queue: &wgpu::Queue, [size, highlight, major]: [f32; 3]) {
        let offset = std::mem::offset_of!(GpuFrame, face_grid) as u64;
        queue.write_buffer(&self.frame, offset, bytemuck::bytes_of(&[size, highlight, major, 0.0_f32]));
    }

    fn frame_data(
        &self,
        scene: &Scene,
        camera: &Camera3D,
        options: &LightingOptions,
        ambient: Option<DVec3>,
        [sun_base, sky_base, sky_count]: [u32; 3],
        [sun_offset, sky_offset, normalisation]: [f32; 3],
    ) -> GpuFrame {
        let lighting = &scene.lighting;
        let rgb = |color: DVec3| color.as_vec3().to_array();
        let four = |[r, g, b]: [f32; 3], w: f32| [r, g, b, w];
        let mut frame = GpuFrame {
            eye: four(rgb(camera.position), options.exposure_scale() as f32),
            fill: four([options.fill_light() as f32; 3], options.bounce_share() as f32),
            sky_light: four(rgb(ambient.filter(|_| options.sky_light).unwrap_or(DVec3::ZERO)), 0.0),
            grid_origin: four(self.grid.origin.to_array(), self.grid.cell),
            grid_size: [
                self.grid.size[0],
                self.grid.size[1],
                self.grid.size[2],
                self.everywhere as u32,
            ],
            options: [
                u32::from(options.tonemap == Tonemap::Filmic)
                    | (u32::from(options.self_illum) << 1)
                    | (u32::from(options.texture_lights) << 2)
                    | (u32::from(!options.filter_luxels) << 3),
                sky_count,
                sun_base,
                sky_base,
            ],
            shadow: [
                options.softness() as f32,
                options.softness() as f32,
                1.0 / self.local.size as f32,
                1.0 / self.suns.size as f32,
            ],
            sky_shadow: [1.0 / self.sky.size as f32, normalisation, sun_offset, sky_offset],
            ..GpuFrame::default()
        };
        if let Some(fog) = lighting.fog.filter(|_| options.fog) {
            frame.fog_color = four(rgb(fog.color), fog.max_density as f32);
            if let Some((second, direction)) = fog.blend {
                frame.fog_color2 = four(rgb(second), 1.0);
                frame.fog_dir = four(rgb(direction), 0.0);
            }
            frame.fog_range = [fog.start as f32, fog.end as f32, 0.0, 0.0];
        }
        frame
    }

    fn bind_group(&self, device: &wgpu::Device, luxels: Option<&Luxels>) -> wgpu::BindGroup {
        self.bind_group_from(device, luxels, &self.frame)
    }

    /// Makes the preview ready to draw what water mirrors, seen from `eye`, after
    /// [`Self::prepare`]. The grid on faces does not show there.
    pub(super) fn prepare_mirror(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, eye: Vec3) {
        let frame = GpuFrame {
            eye: eye.extend(self.frame_now.eye[3]).to_array(),
            face_grid: [0.0; 4],
            ..self.frame_now
        };
        queue.write_buffer(&self.mirror_frame, 0, bytemuck::bytes_of(&frame));
        self.mirror_group = Some(self.bind_group_from(device, self.luxels.as_ref(), &self.mirror_frame));
    }

    /// The bind group the preview's shaders read, with `frame` as the frame's uniform.
    fn bind_group_from(&self, device: &wgpu::Device, luxels: Option<&Luxels>, frame: &wgpu::Buffer) -> wgpu::BindGroup {
        let buffer = buffer_entry;
        let view = view_entry;
        let (luxel_light, luxel_faces, luxel_points) = match luxels {
            Some(luxels) => (
                &luxels.lights[luxels.front].sampled,
                &luxels.faces.buffer,
                &luxels.points,
            ),
            None => (&self.blank_luxels, &self.blank_faces.buffer, &self.blank_points.1),
        };
        let (patch_faces, bounce_light, bounce_cubes) = match &self.bounce.gpu {
            Some(gpu) => (&gpu.faces.buffer, &gpu.light.1, &gpu.cubes.1),
            None => (&self.blank_faces.buffer, &self.blank_light.1, &self.blank_cubes.1),
        };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mallet lighting"),
            layout: &self.layout,
            entries: &[
                buffer(0, frame),
                buffer(1, &self.lights.buffer),
                buffer(2, &self.cells.buffer),
                buffer(3, &self.indices.buffer),
                buffer(4, &self.matrices.buffer),
                view(5, &self.local.view),
                view(6, &self.suns.view),
                view(7, &self.sky.view),
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Sampler(&self.shadow_sampler),
                },
                view(9, &self.cookies.view),
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                },
                buffer(12, &self.sky_samples.buffer),
                view(13, &self.atlas.view),
                view(14, luxel_light),
                buffer(15, luxel_faces),
                view(16, luxel_points),
                buffer(17, patch_faces),
                view(18, bounce_light),
                view(19, bounce_cubes),
            ],
        })
    }

    /// The lines that show lights' reach, cones and directions, in each light's colour:
    /// for selected lights or all of them, as the settings say.
    pub(super) fn helper_lines(&self, scene: &Scene, options: &LightingOptions) -> Vec<([DVec3; 2], Color32)> {
        if options.helpers == HelperMode::Off {
            return Vec::new();
        }
        let selected: HashSet<u32> = scene
            .meshes
            .iter()
            .filter(|mesh| mesh.selected)
            .filter_map(|mesh| match mesh.owner {
                Some(Owner::Entity(id)) => Some(id),
                _ => None,
            })
            .collect();
        let mut lines = Vec::new();
        for light in &self.prepared {
            let Some(entity) = light.light.entity else {
                continue;
            };
            if options.helpers == HelperMode::Selected && !selected.contains(&entity) {
                continue;
            }
            let color = helper_color(light.color);
            for edge in helper_edges(light) {
                lines.push((edge, color));
            }
        }
        lines
    }

    /// Glows, the halos and beams of spotlights, as camera-facing quads.
    pub(super) fn glow_vertices(&mut self, scene: &Scene, camera: &Camera3D, options: &LightingOptions) -> Vec<u8> {
        if !options.glows {
            self.stats.glows = 0;
            return Vec::new();
        }
        let forward = camera.forward();
        let right = camera.right();
        let up = right.cross(forward);
        let mut vertices: Vec<GlowVertex> = Vec::new();
        let mut quad = |corners: [DVec3; 4], colors: [[f32; 4]; 2], shapes: [[f32; 3]; 4]| {
            for corner in [0, 1, 2, 0, 2, 3] {
                vertices.push(GlowVertex {
                    position: corners[corner].as_vec3().to_array(),
                    color: colors[usize::from(corner >= 2)],
                    shape: shapes[corner],
                });
            }
        };
        let mut count = 0;
        for glow in &scene.lighting.glows {
            let distance = glow.origin.distance(camera.position);
            let strength = glow.fade.map_or(1.0, |(near, far)| {
                ((distance - near) / (far - near).max(1.0)).clamp(0.0, 1.0)
            });
            if strength <= 0.0 {
                continue;
            }
            let (r, u) = (right * glow.radius, up * glow.radius);
            let color = glow.color.as_vec3().extend(strength as f32).to_array();
            quad(
                [
                    glow.origin - r - u,
                    glow.origin + r - u,
                    glow.origin + r + u,
                    glow.origin - r + u,
                ],
                [color, color],
                [[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]],
            );
            count += 1;
        }
        for beam in &scene.lighting.beams {
            if beam.starts_dark && !options.dark_lights {
                continue;
            }
            let color = if options.hdr { beam.hdr } else { beam.ldr };
            let end = beam.origin + beam.direction * beam.length;
            let toward = (camera.position - beam.origin).normalize_or(DVec3::Z);
            let side = beam
                .direction
                .cross(toward)
                .try_normalize()
                .unwrap_or_else(|| beam.direction.any_orthonormal_vector());
            let (near, far) = (side * beam.width * 0.25, side * beam.width);
            let bright = color.as_vec3().extend(0.6).to_array();
            quad(
                [beam.origin - near, beam.origin + near, end + far, end - far],
                [bright, bright],
                [[-1.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 1.0, 1.0], [-1.0, 1.0, 1.0]],
            );
            let (r, u) = (right * beam.width * 0.6, up * beam.width * 0.6);
            let halo = color.as_vec3().extend(0.8).to_array();
            quad(
                [
                    beam.origin - r - u,
                    beam.origin + r - u,
                    beam.origin + r + u,
                    beam.origin - r + u,
                ],
                [halo, halo],
                [[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]],
            );
            count += 1;
        }
        self.stats.glows = count;
        bytemuck::cast_slice(&vertices).to_vec()
    }

    /// Draws the lit map into the camera's pass: faces, props, the selection's tint,
    /// translucent faces and props, then glows. Chunks in the cells of `occluded` are
    /// left out.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw<'a>(
        &'a self,
        renderer: &'a Renderer3D,
        pass: &mut wgpu::RenderPass<'a>,
        planes: &[Vec4; 6],
        occluded: &HashSet<[i32; 3]>,
        hidden: &dyn Fn(&str) -> bool,
        tinted: &[&'a FaceMesh],
        instances: Option<&'a Batches>,
        mirrored: bool,
        stats: &mut RenderStats,
    ) {
        let Some(group) = (if mirrored { &self.mirror_group } else { &self.group }) else {
            return;
        };
        pass.set_bind_group(2, group, &[]);
        let mut chunks = Vec::new();
        if let Some(faces) = &renderer.faces {
            stats.chunks = faces.opaque.chunks.len();
            for (mesh, skipped) in renderer.opaque_faces() {
                chunks.extend(
                    mesh.chunks
                        .iter()
                        .filter(|chunk| {
                            skipped.is_none_or(|cells| !cells.contains(&chunk.cell))
                                && box_visible(planes, chunk.min, chunk.max)
                                && !occluded.contains(&chunk.cell)
                        })
                        .map(|chunk| (mesh, chunk)),
                );
            }
        }
        let solid = |key: &str| !hidden(key) && fills_depth(renderer.texture_for(key).alpha);
        pass.set_pipeline(&self.depth_face);
        for (mesh, chunk) in &chunks {
            pass.set_vertex_buffer(0, mesh.buffer_of(chunk).slice(..));
            for range in joined(chunk.batches.iter().filter(|(key, _)| solid(key)).map(|(_, range)| range)) {
                pass.draw(range, 0..1);
            }
        }
        if let Some((buffer, ranges)) = instances {
            let mut set = None;
            let mut two_sided = Vec::new();
            pass.set_vertex_buffer(1, buffer.slice(..));
            for (key, instance_range) in ranges {
                let Some(Some(model)) = renderer.gpu_models.get(key) else {
                    continue;
                };
                pass.set_vertex_buffer(0, model.vertices.slice(..));
                pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
                let (both, front): (Vec<_>, Vec<_>) = model
                    .meshes
                    .iter()
                    .filter(|(material, _)| solid(material))
                    .partition(|(material, _)| renderer.shows_both_sides(renderer.texture_for(material)));
                for range in joined(front.into_iter().map(|(_, range)| range)) {
                    self.depth_model.set_for(pass, false, &mut set);
                    pass.draw_indexed(range, 0, instance_range.clone());
                }
                if !both.is_empty() {
                    two_sided.push((model, both, instance_range));
                }
            }
            for (model, meshes, instance_range) in two_sided {
                self.depth_model.set_for(pass, true, &mut set);
                pass.set_vertex_buffer(0, model.vertices.slice(..));
                pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
                for range in joined(meshes.into_iter().map(|(_, range)| range)) {
                    pass.draw_indexed(range, 0, instance_range.clone());
                }
            }
        }
        let mut set = None;
        for (mesh, chunk) in &chunks {
            pass.set_vertex_buffer(0, mesh.buffer_of(chunk).slice(..));
            stats.chunks_drawn += 1;
            stats.triangles_drawn += chunk.triangles;
            for (key, range) in &chunk.batches {
                if hidden(key) {
                    continue;
                }
                self.face.set_for(pass, renderer.texture_for(key), &mut set);
                pass.draw(range.clone(), 0..1);
            }
        }
        if let Some(instances) = instances {
            renderer.draw_models(pass, &self.model, instances, hidden, stats);
        }
        for mesh in tinted {
            let mut set = None;
            pass.set_vertex_buffer(0, mesh.buffer.slice(..));
            for (key, range) in mesh.chunks.iter().flat_map(|chunk| &chunk.batches) {
                if hidden(key) {
                    continue;
                }
                self.overdraw.set_for(pass, renderer.texture_for(key), &mut set);
                pass.draw(range.clone(), 0..1);
            }
        }
    }

    /// Draws what is see-through in view over what [`Self::draw`] drew, then the glows.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_see_through<'a>(
        &'a self,
        renderer: &'a Renderer3D,
        pass: &mut wgpu::RenderPass<'a>,
        hidden: &dyn Fn(&str) -> bool,
        translucent: Option<&'a Translucent>,
        instances: Option<&'a Batches>,
        glows: Option<&'a (wgpu::Buffer, u32)>,
        mirrored: bool,
        stats: &mut RenderStats,
    ) {
        let Some(group) = (if mirrored { &self.mirror_group } else { &self.group }) else {
            return;
        };
        pass.set_bind_group(2, group, &[]);
        if let Some(translucent) = translucent {
            renderer.draw_translucent(
                pass,
                translucent,
                instances.map(|(buffer, _)| buffer),
                (&self.translucent, &self.translucent_model),
                hidden,
                stats,
            );
        }
        if let Some((buffer, count)) = glows {
            pass.set_pipeline(&self.glow);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..*count, 0..1);
        }
    }

    /// Draws the 3D skybox lit, seen from the sky camera whose matrix is bound to group
    /// 0: its opaque faces, its props and its translucent faces.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_skybox<'a>(
        &'a self,
        renderer: &'a Renderer3D,
        pass: &mut wgpu::RenderPass<'a>,
        planes: &[Vec4; 6],
        hidden: &dyn Fn(&str) -> bool,
        translucent: Option<&'a Translucent>,
        instances: Option<&'a Batches>,
        stats: &mut RenderStats,
    ) {
        let Some(group) = &self.group else {
            return;
        };
        pass.set_bind_group(2, group, &[]);
        if let Some(mesh) = renderer.skybox.as_ref().and_then(|faces| faces.opaque.as_ref()) {
            super::skybox3d::draw_chunks(renderer, pass, &self.face, mesh, planes, stats);
        }
        if let Some(instances) = instances {
            renderer.draw_models(pass, &self.model, instances, hidden, stats);
        }
        if let Some(translucent) = translucent {
            renderer.draw_translucent(
                pass,
                translucent,
                instances.map(|(buffer, _)| buffer),
                (&self.translucent, &self.translucent_model),
                hidden,
                stats,
            );
        }
    }
}

/// What the bounce's worker hands back: the patches and their rays, and where the patches
/// of each face with luxels sit in the patch atlas, as the shader reads it.
struct BounceReady {
    setup: BounceSetup,
    faces: Vec<GpuLuxelFace>,
}

/// The textures and buffers of the bounced light, made once the patches are.
struct BounceGpu {
    setup: Arc<BounceSetup>,
    faces: Storage,
    /// How many faces `faces` holds, and the scene's geometry generation up to which the
    /// faces of meshes that changed since the patches were made have been struck from it.
    held: usize,
    followed: u64,
    /// One vertex for each patch, drawn as a point onto its texel of `target`.
    points: wgpu::Buffer,
    count: u32,
    target: (wgpu::Texture, wgpu::TextureView),
    target_size: [u32; 2],
    /// Where the direct light at the patches is copied to be read back.
    staging: wgpu::Buffer,
    light: (wgpu::Texture, wgpu::TextureView),
    cubes: (wgpu::Texture, wgpu::TextureView),
}

/// How far bouncing the light of one set of lights has got.
enum BounceStage {
    Idle,
    /// The direct light at the patches was drawn and copied in a frame now sent to the
    /// graphics card; it is read back once that is done.
    Drawn(u64),
    Reading(u64, mpsc::Receiver<bool>),
    Solving(u64, mpsc::Receiver<Option<Bounced>>),
}

/// Light bounced between surfaces, worked out again whenever the geometry or the lights
/// change, one change at a time.
struct BounceState {
    /// What the patches are made for, and the worker making them.
    key: Option<u64>,
    loading: Loading<u64, Option<BounceReady>>,
    /// Tells the workers to stop when what they work on is no longer wanted.
    cancel: Arc<AtomicBool>,
    /// The patches that are to be made next and since when they have been wanted: the
    /// worker starts once that is [`BOUNCE_DELAY`] ago. With them, the scene's geometry
    /// generation the patches being made were started at.
    due: Option<(u64, Instant)>,
    made_at: u64,
    gpu: Option<BounceGpu>,
    /// Newer patches than those of `gpu`, whose light is still being worked out while
    /// `gpu` stays on show; they take its place once their light is in.
    next: Option<BounceGpu>,
    stage: BounceStage,
    /// The lights the bounced light should come from, and those it shows.
    wanted: Option<u64>,
    shown: Option<u64>,
    /// The average bounced light arriving at the patches, as last worked out.
    average: f32,
}

impl BounceState {
    fn new() -> Self {
        Self {
            key: None,
            loading: None,
            cancel: Arc::new(AtomicBool::new(false)),
            due: None,
            made_at: 0,
            gpu: None,
            next: None,
            stage: BounceStage::Idle,
            wanted: None,
            shown: None,
            average: 0.0,
        }
    }

    /// Stops the workers and lets everything go, as when bounced light is turned off.
    fn clear(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        *self = Self::new();
    }

    /// Whether bounced light is still being worked out for what is wanted.
    fn pending(&self) -> bool {
        self.loading.is_some()
            || self.due.is_some()
            || self.next.is_some()
            || !matches!(self.stage, BounceStage::Idle)
            || (self.gpu.is_some() && self.wanted.is_some() && self.wanted != self.shown)
    }

    /// The patches whose light is being worked out: the newer ones when there are any.
    fn worked_on(&self) -> Option<&BounceGpu> {
        self.next.as_ref().or(self.gpu.as_ref())
    }

    /// Whether a worker thread is making the patches or bouncing the light.
    fn on_workers(&self) -> bool {
        self.loading.is_some() || matches!(self.stage, BounceStage::Solving(..))
    }

    /// Whether faces show bounced light.
    fn showing(&self) -> bool {
        self.gpu.is_some() && self.shown.is_some()
    }
}

/// Makes bounced light's patches and traces the rays between them, on a worker thread.
fn build_bounce(
    faces: Vec<LuxelFace>,
    total: usize,
    (triangles, reflectivity): (Vec<Triangle>, HashMap<u32, Vec3>),
    bounds: Bounds,
    cancel: &AtomicBool,
) -> Option<BounceReady> {
    let layout = LuxelLayout::build(&faces, total, 0, (MAX_BOUNCE_PATCHES, MOST_BOUNCE_PATCHES));
    let mut atlas_faces = HashMap::new();
    let mut atlas_normals = HashMap::new();
    for face in &faces {
        let id = face.id as usize;
        let entry = layout.faces[id];
        if entry.normal[3] < 0.5 {
            continue;
        }
        atlas_faces.insert(
            face.id,
            AtlasFace {
                s: Vec4::from(entry.s),
                t: Vec4::from(entry.t),
                rect: layout.places[id],
            },
        );
        atlas_normals.insert(face.id, face.normal.as_vec3());
    }
    let atlas_points = layout
        .points
        .iter()
        .map(|[x, y, z, face]| {
            (
                Vec3::new(f32::from_bits(*x), f32::from_bits(*y), f32::from_bits(*z)),
                *face,
            )
        })
        .collect();
    let input = BounceInput {
        triangles,
        reflectivity,
        atlas_size: [layout.width, layout.height],
        atlas_points,
        atlas_faces,
        atlas_normals,
        bounds: (bounds.min.as_vec3(), bounds.max.as_vec3()),
    };
    let setup = BounceSetup::build(input, cancel)?;
    Some(BounceReady {
        setup,
        faces: layout.faces,
    })
}

impl BounceGpu {
    /// Strikes the faces of the meshes that changed since the patches were made from the
    /// faces that take their bounced light from patches, so those take it from the
    /// ambient cubes instead of from where their patches used to be. `false` when the
    /// scene does not say which meshes changed.
    fn strike_changed(&mut self, scene: &Scene, queue: &wgpu::Queue) -> bool {
        if self.followed == scene.geometry_generation {
            return true;
        }
        let Some((changed, _)) = super::changed_meshes(scene, self.followed) else {
            return false;
        };
        let size = std::mem::size_of::<GpuLuxelFace>();
        for mesh in changed.iter().filter_map(|at| scene.meshes.get(*at)) {
            let first = mesh.first_face.map_or(self.held, |first| first as usize);
            let end = (first + mesh.faces.len()).min(self.held);
            if first < end {
                let none = vec![GpuLuxelFace::default(); end - first];
                queue.write_buffer(&self.faces.buffer, (first * size) as u64, bytemuck::cast_slice(&none));
            }
        }
        self.followed = scene.geometry_generation;
        true
    }

    fn new(device: &wgpu::Device, queue: &wgpu::Queue, ready: BounceReady, made_at: u64) -> Self {
        let setup = ready.setup;
        let count = setup.patches.len() as u32;
        let width = PATCH_ROW;
        let height = count.div_ceil(PATCH_ROW).max(1);
        let vertices: Vec<u32> = setup
            .patches
            .iter()
            .enumerate()
            .flat_map(|(index, patch)| {
                let column = index as u32 % PATCH_ROW;
                let row = index as u32 / PATCH_ROW;
                let x = (column as f32 + 0.5) / width as f32 * 2.0 - 1.0;
                let y = 1.0 - (row as f32 + 0.5) / height as f32 * 2.0;
                [
                    patch.point.x.to_bits(),
                    patch.point.y.to_bits(),
                    patch.point.z.to_bits(),
                    patch.normal.x.to_bits(),
                    patch.normal.y.to_bits(),
                    patch.normal.z.to_bits(),
                    x.to_bits(),
                    y.to_bits(),
                    patch.face,
                ]
            })
            .collect();
        let points = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet bounce patches"),
            contents: if vertices.is_empty() {
                &[0u8; PATCH_VERTEX as usize]
            } else {
                bytemuck::cast_slice(&vertices)
            },
            usage: wgpu::BufferUsages::VERTEX,
        });
        let texture = |label: &str, size: wgpu::Extent3d, dimension, format, usage| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension,
                format,
                usage,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            (texture, view)
        };
        let flat = |width: u32, height: u32| wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let target = texture(
            "mallet bounce direct light",
            flat(width, height),
            wgpu::TextureDimension::D2,
            PATCH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mallet bounce read back"),
            size: u64::from(width) * u64::from(height) * 16,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let [atlas_width, atlas_height] = setup.atlas_size;
        let upload = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        let light = texture(
            "mallet bounced light",
            flat(atlas_width.max(1), atlas_height.max(1)),
            wgpu::TextureDimension::D2,
            LUXEL_FORMAT,
            upload,
        );
        let [x, y, z] = setup.cubes.size;
        let cubes = texture(
            "mallet ambient cubes",
            wgpu::Extent3d {
                width: x * 6,
                height: y,
                depth_or_array_layers: z,
            },
            wgpu::TextureDimension::D3,
            LUXEL_FORMAT,
            upload,
        );
        let mut faces = Storage::new(device, "mallet bounce patch faces");
        faces.write(device, queue, bytemuck::cast_slice(&ready.faces));
        Self {
            setup: Arc::new(setup),
            faces,
            held: ready.faces.len(),
            followed: made_at,
            points,
            count,
            target,
            target_size: [width, height],
            staging,
            light,
            cubes,
        }
    }

    /// Sends the solved bounced light to its textures.
    fn upload(&self, queue: &wgpu::Queue, bounced: &Bounced) {
        let pack = |values: &mut dyn Iterator<Item = Vec3>| -> Vec<u16> {
            values
                .flat_map(|value| [half(value.x), half(value.y), half(value.z), half(1.0)])
                .collect()
        };
        let [width, height] = self.setup.atlas_size;
        if width > 0 && height > 0 && bounced.atlas.len() == (width * height) as usize {
            let data = pack(&mut bounced.atlas.iter().copied());
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.light.0,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&data),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 8),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let [x, y, z] = self.setup.cubes.size;
        if bounced.cubes.len() == (x * y * z) as usize {
            let mut ordered = Vec::with_capacity(bounced.cubes.len() * 6);
            for layer in 0..z {
                for row in 0..y {
                    for side in 0..6 {
                        for column in 0..x {
                            let cube = (column + x * (row + y * layer)) as usize;
                            ordered.push(bounced.cubes[cube][side]);
                        }
                    }
                }
            }
            let data = pack(&mut ordered.into_iter());
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.cubes.0,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&data),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(x * 6 * 8),
                    rows_per_image: Some(y),
                },
                wgpu::Extent3d {
                    width: x * 6,
                    height: y,
                    depth_or_array_layers: z,
                },
            );
        }
    }

    /// The direct light at every patch from the read back buffer, which must be mapped.
    fn read_direct(&self) -> Vec<Vec3> {
        let data = self.staging.slice(..).get_mapped_range();
        let values: &[f32] = bytemuck::cast_slice(&data);
        let direct = (0..self.count as usize)
            .map(|index| {
                let at = index * 4;
                Vec3::new(values[at], values[at + 1], values[at + 2])
            })
            .collect();
        drop(data);
        self.staging.unmap();
        direct
    }
}

fn buffer_entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

fn view_entry(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

/// The most shadow map layers this graphics card allows for lights.
fn max_layers(device: &wgpu::Device) -> u32 {
    device.limits().max_texture_array_layers.clamp(6, 256)
}

/// Scales an image to a square of `side` pixels, nearest pixel. With `upper_half`, the
/// image fills the upper half and its bottom row is repeated below, as half-height
/// skybox sides are drawn.
pub(super) fn square(image: &mallet_content::vtf::Image, side: u32, upper_half: bool) -> Vec<u8> {
    let (width, height) = (image.pixel_width.max(1), image.pixel_height.max(1));
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        let source_y = if upper_half {
            ((y * 2 * height) / side).min(height - 1)
        } else {
            (y * height) / side
        };
        for x in 0..side {
            let source_x = (x * width) / side;
            let at = ((source_y * width + source_x) * 4) as usize;
            pixels.extend_from_slice(image.rgba.get(at..at + 4).unwrap_or(&[255, 255, 255, 255]));
        }
    }
    pixels
}

/// The entities being dragged, whose lights move with the drag.
fn moving_entities(scene: &Scene, overlay: &Overlay) -> HashSet<u32> {
    if overlay.transform.is_none() {
        return HashSet::new();
    }
    scene
        .meshes
        .iter()
        .filter(|mesh| mesh.selected)
        .filter_map(|mesh| match mesh.owner {
            Some(Owner::Entity(id)) => Some(id),
            _ => None,
        })
        .collect()
}

/// The lights of the preview, suns and dragged lights first: the map's lights the
/// settings let through, moved with a drag, then texture light patches. Appearances are
/// played when the lights are packed for the shader, so the order and the grid stay put.
fn gather(
    scene: &Scene,
    overlay: &Overlay,
    moving: &HashSet<u32>,
    surface: &[Light],
    options: &LightingOptions,
) -> Vec<PreviewLight> {
    let cutoff = options.light_cutoff();
    let mut lights = Vec::new();
    for light in &scene.lighting.lights {
        let directional = light.kind == LightKind::Directional;
        if (directional && !options.sun)
            || (light.dynamic && !options.dynamic_lights)
            || (light.starts_dark && !options.dark_lights)
        {
            continue;
        }
        let color = light.color(options.hdr);
        if color.max_element() <= 0.0 {
            continue;
        }
        let mut light = light.clone();
        let dragged = light.entity.is_some_and(|id| moving.contains(&id));
        if let (true, Some(remap)) = (dragged, overlay.transform) {
            light.origin = remap.apply(light.origin);
            light.direction = remap
                .matrix
                .transform_vector3(light.direction)
                .normalize_or(light.direction);
        }
        let reach = if directional {
            MAX_REACH
        } else {
            light.falloff.reach(color.max_element(), cutoff)
        };
        if reach <= 1.0 {
            continue;
        }
        let casts = light.shadows
            && if directional {
                options.sun_shadows
            } else {
                options.light_shadows
            };
        lights.push(PreviewLight {
            key: light_key(&light, reach),
            light,
            color,
            reach,
            everywhere: directional || dragged,
            casts,
        });
    }
    for light in surface {
        let color = light.color(options.hdr);
        let reach = light.falloff.reach(color.max_element(), cutoff);
        if reach <= 1.0 {
            continue;
        }
        lights.push(PreviewLight {
            key: light_key(light, reach),
            light: light.clone(),
            color,
            reach,
            everywhere: false,
            casts: options.light_shadows,
        });
    }
    lights.sort_by_key(|light| !light.everywhere);
    lights
}

/// Identifies a light's placement and shape for keeping its shadow maps.
fn light_key(light: &Light, reach: f64) -> u64 {
    signature(|hasher| {
        light.kind.hash(hasher);
        for value in [light.origin, light.direction] {
            value.to_array().map(f64::to_bits).hash(hasher);
        }
        reach.to_bits().hash(hasher);
        if let Some(cone) = light.cone {
            [cone.inner, cone.outer].map(f64::to_bits).hash(hasher);
        }
        if let Some(projection) = &light.projection {
            [projection.fov, projection.near].map(f64::to_bits).hash(hasher);
        }
    })
}

/// VRAD's texture lights for every face whose material `lights.rad` lists: the face's
/// light, times the times its texture repeats across it, split over patches about 128
/// units apart that shine out of the face. The faces are looked at only when one of
/// those materials is among the loaded textures, as most maps use none of them.
fn surface_lights(scene: &Scene, renderer: &Renderer3D, table: &TextureLights) -> Vec<Light> {
    let in_use = |key: &String| matches!(renderer.textures.get(key), Some(Some(_)));
    if !table.keys().any(in_use) {
        return Vec::new();
    }
    let mut lights = Vec::new();
    for face in scene.meshes.iter().flat_map(|mesh| &mesh.faces) {
        let Some(material) = face.material.as_ref().filter(|_| !face.decal) else {
            continue;
        };
        let key = material_key(material);
        let Some(emission) = table.get(&key) else {
            continue;
        };
        let Some(Some(texture)) = renderer.textures.get(&key) else {
            continue;
        };
        let tile =
            f64::from(texture.width) * face.uaxis.scale.abs() * f64::from(texture.height) * face.vaxis.scale.abs();
        let strength = texture_light_scale(polygon_area(&face.vertices, face.normal), tile);
        if strength <= 0.0 {
            continue;
        }
        let points = patch_points(&face.vertices, face.normal);
        let share = strength / points.len() as f64;
        for point in points {
            lights.push(Light {
                entity: None,
                classname: "texture light".to_owned(),
                kind: LightKind::Surface,
                origin: point + face.normal,
                direction: face.normal,
                ldr: emission.ldr * share,
                hdr: emission.hdr * share,
                falloff: QUADRATIC,
                cone: None,
                pattern: None,
                starts_dark: false,
                shadows: true,
                dynamic: false,
                projection: None,
                spread: 0.0,
                receivers: Receivers::All,
            });
        }
    }
    lights
}

/// The area of a convex polygon.
fn polygon_area(points: &[DVec3], normal: DVec3) -> f64 {
    let Some(first) = points.first() else {
        return 0.0;
    };
    let twice: f64 = points
        .windows(2)
        .skip(1)
        .map(|pair| (pair[0] - *first).cross(pair[1] - *first).dot(normal))
        .sum();
    twice.abs() * 0.5
}

/// Points spread over a convex face about [`PATCH_SPACING`] apart, or its centre for a
/// small face.
fn patch_points(points: &[DVec3], normal: DVec3) -> Vec<DVec3> {
    let center = points.iter().sum::<DVec3>() / points.len().max(1) as f64;
    if points.len() < 3 {
        return vec![center];
    }
    let u = (points[1] - points[0]).normalize_or(normal.any_orthonormal_vector());
    let v = normal.cross(u);
    let flat: Vec<(f64, f64)> = points
        .iter()
        .map(|point| ((*point - center).dot(u), (*point - center).dot(v)))
        .collect();
    let (mut low, mut high) = ((f64::INFINITY, f64::INFINITY), (f64::NEG_INFINITY, f64::NEG_INFINITY));
    for (x, y) in &flat {
        low = (low.0.min(*x), low.1.min(*y));
        high = (high.0.max(*x), high.1.max(*y));
    }
    let columns = ((high.0 - low.0) / PATCH_SPACING).ceil().clamp(1.0, MAX_PATCH_SIDE);
    let rows = ((high.1 - low.1) / PATCH_SPACING).ceil().clamp(1.0, MAX_PATCH_SIDE);
    if columns * rows <= 1.0 {
        return vec![center];
    }
    let inside = |x: f64, y: f64| {
        let mut sign = 0.0f64;
        for (index, a) in flat.iter().enumerate() {
            let b = flat[(index + 1) % flat.len()];
            let cross = (b.0 - a.0) * (y - a.1) - (b.1 - a.1) * (x - a.0);
            if cross.abs() < 1e-6 {
                continue;
            }
            if sign == 0.0 {
                sign = cross.signum();
            } else if cross.signum() != sign {
                return false;
            }
        }
        true
    };
    let mut patches = Vec::new();
    for column in 0..columns as usize {
        for row in 0..rows as usize {
            let x = low.0 + (column as f64 + 0.5) * (high.0 - low.0) / columns;
            let y = low.1 + (row as f64 + 0.5) * (high.1 - low.1) / rows;
            if inside(x, y) {
                patches.push(center + u * x + v * y);
            }
        }
    }
    if patches.is_empty() {
        vec![center]
    } else {
        patches
    }
}

/// Sorts the lights from `first` on into world cells: a cell lists every light that
/// reaches its nearest corner brighter than `threshold`, the brightest `cap` of them.
/// The lights that `baked` says are baked into luxels come last in each list.
fn build_grid(
    bounds: &Bounds,
    lights: &[PreviewLight],
    first: usize,
    threshold: f64,
    cap: usize,
    baked: &dyn Fn(&PreviewLight) -> bool,
) -> Grid {
    let (low, high) = if bounds.is_empty() {
        (DVec3::splat(-64.0), DVec3::splat(64.0))
    } else {
        (bounds.min - DVec3::splat(8.0), bounds.max + DVec3::splat(8.0))
    };
    let extent = (high - low).max(DVec3::ONE);
    let cell = (extent.max_element() / MAX_GRID_SIDE).max(MIN_GRID_CELL);
    let size = (extent / cell).ceil().clamp(DVec3::ONE, DVec3::splat(MAX_GRID_SIDE));
    let [sx, sy, sz] = size.to_array().map(|side| side as usize);
    let mut lists: Vec<Vec<(f32, u32)>> = vec![Vec::new(); sx * sy * sz];
    for (index, light) in lights.iter().enumerate().skip(first) {
        let origin = light.light.origin;
        let reach = light.reach;
        if (origin + reach).cmplt(low).any() || (origin - reach).cmpgt(high).any() {
            continue;
        }
        let brightest = light.color.max_element();
        let cell_of = |point: DVec3| ((point - low) / cell).floor().clamp(DVec3::ZERO, size - DVec3::ONE);
        let (from, to) = (cell_of(origin - reach), cell_of(origin + reach));
        for z in from.z as usize..=to.z as usize {
            for y in from.y as usize..=to.y as usize {
                for x in from.x as usize..=to.x as usize {
                    let corner = low + DVec3::new(x as f64, y as f64, z as f64) * cell;
                    let nearest = origin.clamp(corner, corner + DVec3::splat(cell));
                    let distance = origin.distance(nearest);
                    if distance > reach {
                        continue;
                    }
                    let weight = brightest * light.light.falloff.at(distance);
                    if weight < threshold {
                        continue;
                    }
                    lists[x + sx * (y + sy * z)].push((weight as f32, index as u32));
                }
            }
        }
    }
    let mut grid = Grid {
        origin: low.as_vec3(),
        cell: cell as f32,
        size: [sx as u32, sy as u32, sz as u32],
        ..Grid::default()
    };
    for mut list in lists {
        if list.len() > cap {
            list.sort_by(|a, b| b.0.total_cmp(&a.0));
            list.truncate(cap);
        }
        grid.busiest = grid.busiest.max(list.len());
        let is_baked = |(_, index): &(f32, u32)| baked(&lights[*index as usize]);
        list.sort_by_key(is_baked);
        let live = list.iter().take_while(|entry| !is_baked(entry)).count();
        grid.cells
            .push([grid.indices.len() as u32, list.len() as u32 | (live as u32) << CELL_LIVE_SHIFT]);
        grid.indices.extend(list.into_iter().map(|(_, index)| index));
    }
    grid
}

/// How many shadow map layers a light needs: one for a projected texture, a narrow
/// spotlight or a texture light, six for everything else.
fn layers_for(light: &PreviewLight) -> u32 {
    match light.light.kind {
        LightKind::Projected | LightKind::Surface => 1,
        LightKind::Spot
            if light
                .light
                .cone
                .is_some_and(|cone| cone.outer_degrees() <= SINGLE_MAP_CONE) =>
        {
            1
        }
        _ => 6,
    }
}

/// The camera matrices of a light's shadow maps, and how far to push surfaces out along
/// their normal, per unit of distance from the light, to keep them from shadowing
/// themselves.
fn local_views(light: &PreviewLight, count: u32, size: u32) -> (Vec<Mat4>, f32) {
    let origin = light.light.origin.as_vec3();
    let far = (light.reach as f32).clamp(16.0, MAX_REACH as f32);
    let near = light
        .light
        .projection
        .as_ref()
        .map_or(2.0, |projection| projection.near as f32)
        .clamp(1.0, far * 0.5);
    if count == 6 {
        let projection = Mat4::perspective_rh(FRAC_PI_2, 1.0, near, far);
        let views = CUBE_FACES
            .iter()
            .map(|(direction, up)| projection * Mat4::look_to_rh(origin, *direction, *up))
            .collect();
        return (views, 3.0 / size as f32);
    }
    let fov = match light.light.kind {
        LightKind::Projected => light
            .light
            .projection
            .as_ref()
            .map_or(90.0, |projection| projection.fov),
        LightKind::Surface => 150.0,
        _ => light.light.cone.map_or(90.0, |cone| cone.outer_degrees() * 2.0 + 10.0),
    }
    .clamp(5.0, 160.0) as f32;
    let direction = light.light.direction.as_vec3().normalize_or(Vec3::NEG_Z);
    let up = if direction.z.abs() > 0.99 { Vec3::Y } else { Vec3::Z };
    let matrix = Mat4::perspective_rh(fov.to_radians(), 1.0, near, far) * Mat4::look_to_rh(origin, direction, up);
    (vec![matrix], 3.0 * (fov.to_radians() * 0.5).tan() / size as f32)
}

/// An orthographic shadow map looking along `direction` that covers the whole map, and
/// the size of one of its pixels in units.
fn directional_view(direction: Vec3, bounds: &Bounds, size: u32) -> (Mat4, f32) {
    let center = bounds.center().as_vec3();
    let radius = (bounds.size().length() * 0.5) as f32 + 64.0;
    let direction = direction.normalize_or(Vec3::NEG_Z);
    let up = if direction.z.abs() > 0.99 { Vec3::Y } else { Vec3::Z };
    let view = Mat4::look_to_rh(center - direction * radius * 2.0, direction, up);
    let mut low = Vec3::splat(f32::INFINITY);
    let mut high = Vec3::splat(f32::NEG_INFINITY);
    for corner in 0..8 {
        let pick = |bit: usize, axis: usize| {
            if corner & bit == 0 {
                bounds.min[axis]
            } else {
                bounds.max[axis]
            }
        };
        let point = Vec3::new(pick(1, 0) as f32, pick(2, 1) as f32, pick(4, 2) as f32);
        let seen = view.transform_point3(point);
        low = low.min(seen);
        high = high.max(seen);
    }
    let projection = Mat4::orthographic_rh(low.x, high.x, low.y, high.y, -high.z - 16.0, -low.z + 16.0);
    let texel = (high.x - low.x).max(high.y - low.y) / size as f32;
    (projection * view, texel)
}

/// Directions sky light is traced from, spread evenly over the sky, from just above the
/// horizon to straight up.
fn sky_directions(count: u32) -> Vec<Vec3> {
    (0..count)
        .map(|index| {
            let z = 1.0 - (index as f32 + 0.5) / count as f32 * 0.88;
            let across = (1.0 - z * z).max(0.0).sqrt();
            let angle = index as f32 * 2.399_963;
            Vec3::new(across * angle.cos(), across * angle.sin(), z)
        })
        .collect()
}

/// A light as the shader reads it, at `brightness` times its colour, without shadows yet.
fn pack(light: &PreviewLight, brightness: f64) -> GpuLight {
    let source = &light.light;
    let kind = match source.kind {
        LightKind::Point => 0.0,
        LightKind::Spot => 1.0,
        LightKind::Directional => 2.0,
        LightKind::Projected => 3.0,
        LightKind::Surface => 4.0,
    };
    let (outer, inner, focus) = match (source.kind, source.cone) {
        (LightKind::Spot, Some(cone)) => (cone.outer as f32, cone.inner as f32, cone.exponent as f32),
        _ => (-2.0, -1.5, 1.0),
    };
    let (falloff, fade) = match source.falloff {
        Falloff::Inverse {
            constant,
            linear,
            quadratic,
            cap,
            fade_start,
            fade_end,
            max_distance,
        } => (
            [
                constant as f32,
                linear as f32,
                quadratic as f32,
                (cap.min(f64::from(NO_CAP))) as f32,
            ],
            [fade_start as f32, fade_end as f32, max_distance as f32, 0.0],
        ),
        Falloff::Projected { far } => ([far as f32, 0.0, 0.0, 0.0], [0.0, -1.0, 0.0, 1.0]),
        Falloff::Radius { radius } => ([radius as f32, 0.0, 0.0, 0.0], [0.0, -1.0, 0.0, 2.0]),
        Falloff::None => ([0.0; 4], [0.0, -1.0, 0.0, 3.0]),
    };
    let origin = source.origin.as_vec3();
    let direction = source.direction.as_vec3().normalize_or(Vec3::NEG_Z);
    let color = (light.color * brightness).as_vec3();
    let receivers = match source.receivers {
        Receivers::All => 0.0,
        Receivers::World => 1.0,
        Receivers::Models => 2.0,
    };
    let bounces = source.kind != LightKind::Directional && !source.dynamic;
    GpuLight {
        position: origin.extend(kind).to_array(),
        direction: direction.extend(outer).to_array(),
        color: color.extend(inner).to_array(),
        falloff,
        fade,
        shadow: [-1.0, 0.0, -1.0, focus],
        extra: [0.0, if bounces { 1.0 } else { 0.0 }, -1.0, 0.0],
        routing: [receivers, 0.0, 0.0, 0.0],
    }
}

/// A light's colour for its helper lines: its colour at full brightness.
fn helper_color(color: DVec3) -> Color32 {
    let brightest = color.max_element().max(1e-6);
    let [r, g, b] = (color / brightest)
        .to_array()
        .map(|channel| channel.clamp(0.0, 1.0) as f32);
    let linear = egui::Rgba::from_rgb(r.max(0.15), g.max(0.15), b.max(0.15));
    Color32::from(linear)
}

/// Lines showing a light: a sphere where it reaches, its cones, its frustum or, for a
/// sun, an arrow along its light.
fn helper_edges(light: &PreviewLight) -> Vec<[DVec3; 2]> {
    let source = &light.light;
    let origin = source.origin;
    let direction = source.direction.normalize_or(DVec3::NEG_Z);
    let mut edges = Vec::new();
    match source.kind {
        LightKind::Directional => {
            let tip = origin + direction * 128.0;
            edges.push([origin, tip]);
            let side = direction.any_orthonormal_vector();
            let other = direction.cross(side);
            for spoke in [side, -side, other, -other] {
                edges.push([tip, tip - direction * 24.0 + spoke * 12.0]);
            }
        }
        LightKind::Spot | LightKind::Projected => {
            let length = light.reach.min(512.0);
            let angles: Vec<f64> = match (source.kind, source.cone, &source.projection) {
                (LightKind::Projected, _, Some(projection)) => vec![projection.fov * 0.5],
                (_, Some(cone), _) => vec![cone.inner_degrees(), cone.outer_degrees()],
                _ => Vec::new(),
            };
            let side = direction.any_orthonormal_vector();
            let other = direction.cross(side);
            for angle in angles {
                let radius = angle.to_radians().tan().min(8.0) * length;
                let center = origin + direction * length;
                let ring: Vec<DVec3> = (0..24)
                    .map(|step| {
                        let turn = f64::from(step) / 24.0 * std::f64::consts::TAU;
                        center + (side * turn.cos() + other * turn.sin()) * radius
                    })
                    .collect();
                for (index, point) in ring.iter().enumerate() {
                    edges.push([*point, ring[(index + 1) % ring.len()]]);
                    if index % 6 == 0 {
                        edges.push([origin, *point]);
                    }
                }
            }
        }
        LightKind::Point | LightKind::Surface => {
            let radius = light.reach.min(MAX_REACH);
            for (a, b) in [(DVec3::X, DVec3::Y), (DVec3::X, DVec3::Z), (DVec3::Y, DVec3::Z)] {
                let ring: Vec<DVec3> = (0..32)
                    .map(|step| {
                        let turn = f64::from(step) / 32.0 * std::f64::consts::TAU;
                        origin + (a * turn.cos() + b * turn.sin()) * radius
                    })
                    .collect();
                for (index, point) in ring.iter().enumerate() {
                    edges.push([*point, ring[(index + 1) % ring.len()]]);
                }
            }
        }
    }
    edges
}

/// Draws everything that blocks light into a shadow map pass whose camera is bound:
/// opaque faces a chunk at a time, alpha-tested faces with their textures, then props,
/// all culled to `planes`. Tool faces, translucent faces and entity boxes let light
/// through; nodraw faces block it, and sky faces when `blockers` says so.
fn draw_casters(
    pass: &mut wgpu::RenderPass<'_>,
    renderer: &Renderer3D,
    pipelines: &CasterPipelines,
    (casters, props): (Option<&Casters>, Option<&PropCasters>),
    planes: &[Vec4; 6],
    blockers: Blockers,
) {
    let wanted = |of: Zone| blockers.zone.is_none_or(|zone| zone == of);
    if let Some(casters) = casters {
        let seen = |chunk: &&CasterChunk| wanted(chunk.zone) && box_visible(planes, chunk.min, chunk.max);
        let cells: Vec<&CasterCell> = casters
            .cells
            .values()
            .filter(|cell| box_visible(planes, cell.min, cell.max))
            .collect();
        pass.set_pipeline(&pipelines.solid);
        for cell in &cells {
            let mut bound = false;
            for chunk in cell.chunks.iter().filter(seen) {
                let end = if blockers.sky { chunk.sky.end } else { chunk.solid.end };
                if end > chunk.solid.start {
                    if !bound {
                        pass.set_vertex_buffer(0, cell.positions.slice(..));
                        bound = true;
                    }
                    pass.draw(chunk.solid.start..end, 0..1);
                }
            }
        }
        let mut tested = false;
        for cell in &cells {
            let mut bound = false;
            for (key, range) in cell.chunks.iter().filter(seen).flat_map(|chunk| &chunk.tested) {
                if !tested {
                    pass.set_pipeline(&pipelines.tested);
                    tested = true;
                }
                if !bound {
                    pass.set_vertex_buffer(0, cell.tested.slice(..));
                    bound = true;
                }
                pass.set_bind_group(1, &renderer.texture_for(key).bind_group, &[]);
                pass.draw(range.clone(), 0..1);
            }
        }
    }
    let Some(PropCasters {
        buffer: Some(buffer),
        props,
        ..
    }) = props
    else {
        return;
    };
    let seen = |prop: &PropCaster| wanted(prop.zone) && box_visible(planes, prop.min, prop.max);
    pass.set_pipeline(&pipelines.model);
    pass.set_vertex_buffer(1, buffer.slice(..));
    let mut first = 0;
    while first < props.len() {
        if !seen(&props[first]) {
            first += 1;
            continue;
        }
        let key = &props[first].key;
        let mut end = first + 1;
        while end < props.len() && props[end].key == *key && seen(&props[end]) {
            end += 1;
        }
        if let Some(Some(model)) = renderer.gpu_models.get(key) {
            pass.set_vertex_buffer(0, model.vertices.slice(..));
            pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
            for (material, range) in &model.meshes {
                let texture = renderer.texture_for(material);
                if !blocks(texture) {
                    continue;
                }
                pass.set_bind_group(1, &texture.bind_group, &[]);
                pass.draw_indexed(range.clone(), 0, first as u32..end as u32);
            }
        }
        first = end;
    }
}

/// Whether a texture's faces block light: all but sky, tool and translucent ones.
fn blocks(texture: &GpuTexture) -> bool {
    !matches!(texture.surface, Surface::Sky | Surface::Tool) && !texture.alpha.see_through()
}

/// The grid's cells and light lists as the shader reads them, for lights with `keys`.
/// Each cell has its own list. A cell whose props `sight` has looked at also has a table
/// after the lists, with two numbers for each of its parts: where the list of the lights
/// that reach the props in that part starts and how many there are, or [`NO_SIGHT`] for
/// a part nobody looked at. The pixels of props add up those lists instead of the cell's
/// own. A light the search did not look at for a cell, because it is new or the cell did
/// not list it then, stays in the lists of that cell's parts until the next search has,
/// and a search made for another grid is left out.
fn cells_with_sight(grid: &Grid, keys: &[u64], sight: Option<&Sight>) -> (Vec<[u32; 4]>, Vec<u32>) {
    let mut cells: Vec<[u32; 4]> = grid.cells.iter().map(|[start, count]| [*start, *count, 0, 0]).collect();
    let mut indices = grid.indices.clone();
    let Some(sight) = sight.filter(|sight| sight.grid == grid.sight_grid()) else {
        return (cells, indices);
    };
    let parts = sight.grid.parts;
    for (part, seen) in &sight.parts {
        let (cell, within) = sight.grid.cell_of(*part);
        let Some(entry) = cells.get_mut(cell as usize) else {
            continue;
        };
        if entry[3] == 0 {
            entry[2] = indices.len() as u32;
            entry[3] = parts;
            indices.extend((0..parts * parts * parts).flat_map(|_| [0, NO_SIGHT]));
        }
        let listed = entry[0] as usize..(entry[0] + (entry[1] & CELL_COUNT)) as usize;
        let first = indices.len();
        let looked = sight.listed.get(&cell);
        let reaches = |key: &u64| {
            seen.binary_search(key).is_ok() || looked.is_none_or(|looked| looked.binary_search(key).is_err())
        };
        for light in &grid.indices[listed] {
            if keys.get(*light as usize).is_none_or(reaches) {
                indices.push(*light);
            }
        }
        let slot = (entry[2] + within * 2) as usize;
        indices[slot] = first as u32;
        indices[slot + 1] = (indices.len() - first) as u32;
    }
    (cells, indices)
}

/// Whether a light's share of a face's light is baked into the face's luxels: every light
/// but those every pixel adds up, projected textures, lights for models alone and, while
/// appearances play, the lights that have one.
fn bakes(light: &PreviewLight, options: &LightingOptions) -> bool {
    let source = &light.light;
    !light.everywhere
        && source.kind != LightKind::Projected
        && source.receivers != Receivers::Models
        && !(options.animate && source.pattern.is_some())
}

/// Whether every pixel of a face with this alpha mode hides what is behind it, so the
/// depth pre-pass can draw it without looking at its texture: not a face that is
/// see-through or has pixels cut out.
fn fills_depth(alpha: AlphaMode) -> bool {
    match alpha {
        AlphaMode::Opaque => true,
        AlphaMode::Test(reference) => reference <= 0.0,
        AlphaMode::Blend(_) | AlphaMode::Add { .. } => false,
    }
}

/// Ranges that follow each other without a gap, joined into one, so they take one draw.
fn joined<'a>(ranges: impl Iterator<Item = &'a Range<u32>>) -> Vec<Range<u32>> {
    let mut joined: Vec<Range<u32>> = Vec::new();
    for range in ranges {
        match joined.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => joined.push(range.clone()),
        }
    }
    joined
}

/// Draws one shadow map layer from `matrix`: the whole of it, or with a `part` (a
/// rectangle of its pixels, how many pixels it is across and the pipeline that clears)
/// only that rectangle, from the casters that fall into it, leaving the rest as it is.
/// With a `cut`, a light that does not stop at the sky comes in through sky faces
/// whatever lies behind them, as the [`SkyCut`] tells.
#[allow(clippy::too_many_arguments)]
fn draw_layer(
    renderer: &Renderer3D,
    encoder: &mut wgpu::CommandEncoder,
    pipelines: &CasterPipelines,
    layer: &ShadowLayer,
    matrix: Mat4,
    casters: (Option<&Casters>, Option<&PropCasters>),
    blockers: Blockers,
    cut: Option<(&SkyCut, &CutTarget)>,
    part: Option<([u32; 4], u32, &wgpu::RenderPipeline)>,
) {
    renderer
        .queue
        .write_buffer(&layer.buffer, 0, bytemuck::cast_slice(&matrix.to_cols_array()));
    let planes = match part {
        Some((region, size, _)) => frustum_planes(region_crop(region, size) * matrix),
        None => frustum_planes(matrix),
    };
    let wanted = |of: Zone| blockers.zone.is_none_or(|zone| zone == of);
    let has_sky = |chunk: &&CasterChunk| {
        !chunk.sky.is_empty() && wanted(chunk.zone) && box_visible(&planes, chunk.min, chunk.max)
    };
    let sky_chunks: Vec<(&CasterCell, &CasterChunk)> = match (cut, casters.0) {
        (Some(_), Some(all)) if !blockers.sky => all
            .cells
            .values()
            .filter(|cell| box_visible(&planes, cell.min, cell.max))
            .flat_map(|cell| cell.chunks.iter().filter(has_sky).map(move |chunk| (cell, chunk)))
            .collect(),
        _ => Vec::new(),
    };
    let cut = cut.filter(|_| !sky_chunks.is_empty());
    if let Some((sky_cut, target)) = cut {
        let passes = [
            (&target.entry, &sky_cut.entry, None, 1.0),
            (&target.exit, &sky_cut.exit, Some(&target.entry), 1.0),
            (&target.cut, &sky_cut.far, Some(&target.exit), 0.0),
        ];
        for (depth, pipeline, reads, clear) in passes {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mallet sky cut"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &layer.group, &[]);
            if let Some(([left, top, width, height], ..)) = part {
                pass.set_scissor_rect(left, top, width, height);
            }
            if let Some(reads) = reads {
                pass.set_bind_group(1, &renderer.texture_for(WHITE_KEY).bind_group, &[]);
                pass.set_bind_group(2, &reads.group, &[]);
            }
            pass.set_pipeline(pipeline);
            for (cell, chunk) in &sky_chunks {
                pass.set_vertex_buffer(0, cell.positions.slice(..));
                pass.draw(chunk.sky.clone(), 0..1);
            }
        }
    }
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("mallet shadow map"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &layer.target,
            depth_ops: Some(wgpu::Operations {
                load: if part.is_some() {
                    wgpu::LoadOp::Load
                } else {
                    wgpu::LoadOp::Clear(1.0)
                },
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    pass.set_bind_group(0, &layer.group, &[]);
    if let Some(([left, top, width, height], _, clear)) = part {
        pass.set_scissor_rect(left, top, width, height);
        pass.set_pipeline(clear);
        pass.draw(0..3, 0..1);
    }
    let pipelines = match cut {
        Some((sky_cut, target)) => {
            pass.set_bind_group(1, &renderer.texture_for(WHITE_KEY).bind_group, &[]);
            pass.set_bind_group(2, &target.cut.group, &[]);
            &sky_cut.casters
        }
        None => pipelines,
    };
    draw_casters(&mut pass, renderer, pipelines, casters, &planes, blockers);
}

/// Draws small shadow maps into their tiles of the atlas, one pass for each layer they
/// are on: each tile is cleared to the far plane, then drawn from its camera.
fn draw_tiles(
    renderer: &Renderer3D,
    encoder: &mut wgpu::CommandEncoder,
    (pipelines, clear): (&CasterPipelines, &wgpu::RenderPipeline),
    atlas: &ShadowAtlas,
    tiles: &[(u32, Mat4, u64)],
    casters: (Option<&Casters>, Option<&PropCasters>),
) {
    let per_layer = atlas.per_layer();
    let mut sorted: Vec<&(u32, Mat4, u64)> = tiles.iter().collect();
    sorted.sort_by_key(|(tile, ..)| *tile);
    for group in sorted.chunk_by(|a, b| a.0 / per_layer == b.0 / per_layer) {
        let layer = (group[0].0 / per_layer) as usize;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mallet small shadow maps"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &atlas.targets[layer],
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        for (tile, matrix, _) in group {
            let slot = &atlas.tiles[*tile as usize];
            renderer
                .queue
                .write_buffer(&slot.buffer, 0, bytemuck::cast_slice(&matrix.to_cols_array()));
            let within = tile % per_layer;
            let x = (within % atlas.per_row) * atlas.tile;
            let y = (within / atlas.per_row) * atlas.tile;
            let side = atlas.tile as f32;
            pass.set_viewport(x as f32, y as f32, side, side, 0.0, 1.0);
            pass.set_scissor_rect(x, y, atlas.tile, atlas.tile);
            pass.set_bind_group(0, &slot.group, &[]);
            pass.set_pipeline(clear);
            pass.draw(0..3, 0..1);
            let blockers = Blockers { zone: None, sky: true };
            draw_casters(
                &mut pass,
                renderer,
                pipelines,
                casters,
                &frustum_planes(*matrix),
                blockers,
            );
        }
    }
}

/// Gives every wanted light its run of `count` layers or tiles out of `capacity`, keeping
/// the runs of lights that already have them inside it, and packing them all again when
/// the free ones are too scattered.
fn allocate_runs(slots: &mut HashMap<u64, (u32, u32)>, capacity: usize, wanted: &[(u64, u32)]) {
    slots.retain(|key, (first, count)| {
        (*first + *count) as usize <= capacity
            && wanted.iter().any(|(wanted, layers)| wanted == key && layers == count)
    });
    let mut used = vec![false; capacity];
    for (first, count) in slots.values() {
        for layer in *first..*first + *count {
            if let Some(slot) = used.get_mut(layer as usize) {
                *slot = true;
            }
        }
    }
    let place = |used: &mut Vec<bool>, count: u32| -> Option<u32> {
        let count = count as usize;
        let start =
            (0..=capacity.checked_sub(count)?).find(|&start| used[start..start + count].iter().all(|taken| !taken))?;
        used[start..start + count].iter_mut().for_each(|taken| *taken = true);
        Some(start as u32)
    };
    for (key, count) in wanted {
        if slots.contains_key(key) {
            continue;
        }
        if let Some(first) = place(&mut used, *count) {
            slots.insert(*key, (first, *count));
            continue;
        }
        slots.clear();
        used.iter_mut().for_each(|taken| *taken = false);
        for (key, count) in wanted {
            if let Some(first) = place(&mut used, *count) {
                slots.insert(*key, (first, *count));
            }
        }
        break;
    }
}

/// Which zone a point is in, given the 3D skybox's bounds.
fn zone_of(skybox: Option<&Bounds>, point: DVec3) -> Zone {
    match skybox {
        Some(skybox) if point.cmpge(skybox.min - DVec3::ONE).all() && point.cmple(skybox.max + DVec3::ONE).all() => {
            Zone::Skybox
        }
        _ => Zone::Map,
    }
}

/// The 3D skybox: the room the sky_camera stands in, found as the world brushes that touch
/// the one under the camera, and the ones touching those. `None` without a sky_camera, or
/// when that group reaches over half the map, as when the skybox touches the map itself.
pub(super) fn skybox_bounds(scene: &Scene) -> Option<Bounds> {
    let camera = scene.lighting.sky.camera?;
    let brushes: Vec<Bounds> = scene
        .meshes
        .iter()
        .filter(|mesh| matches!(mesh.owner, Some(Owner::Solid(_))) && !mesh.bounds.is_empty())
        .map(|mesh| mesh.bounds)
        .collect();
    let under = |bounds: &Bounds| {
        camera.x >= bounds.min.x
            && camera.x <= bounds.max.x
            && camera.y >= bounds.min.y
            && camera.y <= bounds.max.y
            && bounds.max.z <= camera.z + 1.0
    };
    let seed = brushes
        .iter()
        .enumerate()
        .filter(|(_, bounds)| under(bounds))
        .max_by(|a, b| a.1.max.z.total_cmp(&b.1.max.z))?
        .0;
    let limit = volume(&scene.bounds) * 0.5;
    let mut room = brushes[seed];
    let mut found = vec![false; brushes.len()];
    found[seed] = true;
    let mut queue = vec![seed];
    while let Some(at) = queue.pop() {
        for (index, other) in brushes.iter().enumerate() {
            if found[index] || !touching(&brushes[at], other) {
                continue;
            }
            found[index] = true;
            room.add_bounds(other);
            if volume(&room) > limit {
                return None;
            }
            queue.push(index);
        }
    }
    let holds = camera.cmpge(room.min - DVec3::ONE).all() && camera.cmple(room.max + DVec3::ONE).all();
    holds.then_some(room)
}

/// Whether two boxes touch or overlap, give or take a unit.
fn touching(a: &Bounds, b: &Bounds) -> bool {
    (a.min - DVec3::ONE).cmple(b.max).all() && (b.min - DVec3::ONE).cmple(a.max).all()
}

fn volume(bounds: &Bounds) -> f64 {
    let size = bounds.size().max(DVec3::ZERO);
    size.x * size.y * size.z
}

/// A depth-only pipeline for shadow maps, with a bias that keeps surfaces from shadowing
/// themselves. Both sides of faces are drawn, so thin walls still block light. Without
/// a fragment stage nothing is alpha-tested.
fn depth_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    (vertex_entry, fragment, compare): (&str, Option<&str>, wgpu::CompareFunction),
    buffers: &[wgpu::VertexBufferLayout<'_>],
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(vertex_entry),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            buffers,
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format,
            depth_write_enabled: true,
            depth_compare: compare,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: fragment.map(|entry| wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            targets: &[],
            compilation_options: Default::default(),
        }),
        multiview: None,
        cache: None,
    })
}

/// A pipeline drawing sky faces into a depth texture of a [`SkyCut`]: without bias, and
/// only the faces that `cull` leaves, which works because sky faces are wound the way
/// they face. The fragment stage, if any, reads the previous pass's depth.
fn sky_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    (fragment, compare, cull): (Option<&str>, wgpu::CompareFunction, wgpu::Face),
    buffers: &[wgpu::VertexBufferLayout<'_>],
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("mallet sky cut"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_shadow_solid"),
            buffers,
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: Some(cull),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: SHADOW_FORMAT,
            depth_write_enabled: true,
            depth_compare: compare,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: fragment.map(|entry| wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            targets: &[],
            compilation_options: Default::default(),
        }),
        multiview: None,
        cache: None,
    })
}

/// A render pass into a luxel light texture.
fn luxel_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    targets: &'a [wgpu::TextureView],
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    let attachments: Vec<_> = targets
        .iter()
        .map(|view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })
        })
        .collect();
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("mallet luxel bake"),
        color_attachments: &attachments,
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    })
}

/// A pipeline that bakes light into the luxel atlas, from vertices covering whole faces'
/// luxels or the whole atlas, replacing what is there or, with a blend, adding to it.
fn bake_pipeline<const N: usize>(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    (vertex_entry, fragment_entry): (&str, &str),
    buffers: &[wgpu::VertexBufferLayout<'_>],
    (topology, blend, formats): (
        wgpu::PrimitiveTopology,
        Option<wgpu::BlendState>,
        [wgpu::TextureFormat; N],
    ),
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment_entry),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            buffers,
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            targets: &formats.map(|format| {
                Some(wgpu::ColorTargetState {
                    format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })
            }),
            compilation_options: Default::default(),
        }),
        multiview: None,
        cache: None,
    })
}

/// The pipeline that clears the part of a shadow map in `format` that a pass's scissor
/// rectangle lets through to the far plane: one tile of the small shadow map atlas, or
/// the part of a full shadow map that is drawn again.
fn clear_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("mallet small shadow clear"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_shadow_clear"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Always,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: None,
        multiview: None,
        cache: None,
    })
}

/// The pipeline for glows and beams: added onto what is behind, hidden by what is in
/// front, never hiding anything.
fn glow_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4, 2 => Float32x3];
    let buffers = [wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<GlowVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &attributes,
    }];
    let add = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    let keep = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("mallet glows"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_glow"),
            buffers: &buffers,
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: super::DEPTH_FORMAT,
            depth_write_enabled: false,
            depth_compare: wgpu::CompareFunction::Less,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_glow"),
            targets: &[Some(wgpu::ColorTargetState {
                format: COLOR_FORMAT,
                blend: Some(wgpu::BlendState {
                    color: add,
                    alpha: keep,
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        multiview: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lamp of the preview that reaches 300 units, as bright as `brightness`.
    fn lamp(origin: DVec3, brightness: f64, key: u64) -> PreviewLight {
        PreviewLight {
            light: Light {
                entity: None,
                classname: "light".to_owned(),
                kind: LightKind::Point,
                origin,
                direction: DVec3::NEG_Z,
                ldr: DVec3::splat(brightness),
                hdr: DVec3::splat(brightness),
                falloff: Falloff::Radius { radius: 300.0 },
                cone: None,
                pattern: None,
                starts_dark: false,
                shadows: true,
                dynamic: false,
                projection: None,
                spread: 0.0,
                receivers: Receivers::All,
            },
            color: DVec3::splat(brightness),
            reach: 300.0,
            everywhere: false,
            casts: true,
            key,
        }
    }

    /// The lights a cell lists, and how many of them are not baked into luxels.
    fn listed(grid: &Grid, cell: usize) -> (&[u32], u32) {
        let [start, count] = grid.cells[cell];
        let all = count & CELL_COUNT;
        (&grid.indices[start as usize..(start + all) as usize], count >> CELL_LIVE_SHIFT)
    }

    #[test]
    fn a_cell_lists_the_lights_that_are_not_baked_first() {
        let bounds = Bounds {
            min: DVec3::ZERO,
            max: DVec3::splat(256.0),
        };
        let middle = DVec3::splat(128.0);
        let lights = [
            lamp(middle, 1.0, 1),
            lamp(middle, 0.9, 2),
            lamp(middle, 0.8, 3),
            lamp(middle, 0.7, 4),
        ];
        let baked = |light: &PreviewLight| light.key % 2 == 0;
        let grid = build_grid(&bounds, &lights, 0, 0.004, 64, &baked);
        assert_eq!(grid.busiest, 4);
        let nearest = grid.cells.len() / 2;
        assert_eq!(listed(&grid, nearest), (&[0, 2, 1, 3][..], 2));

        let capped = build_grid(&bounds, &lights, 0, 0.004, 3, &baked);
        assert_eq!(listed(&capped, nearest), (&[0, 2, 1][..], 2), "the three brightest are kept");

        let later = build_grid(&bounds, &lights, 1, 0.004, 64, &baked);
        assert_eq!(listed(&later, nearest), (&[2, 1, 3][..], 1), "the first light is added up everywhere");
    }

    #[test]
    fn props_add_up_the_lights_that_reach_their_part_of_a_cell() {
        let grid = Grid {
            origin: Vec3::ZERO,
            cell: 320.0,
            size: [2, 1, 1],
            cells: vec![[0, 3 | 1 << CELL_LIVE_SHIFT], [3, 2]],
            indices: vec![0, 1, 2, 1, 2],
            busiest: 3,
        };
        let keys = [10, 11, 12];
        let plain = cells_with_sight(&grid, &keys, None);
        assert_eq!(plain.0, [[0, 3 | 1 << CELL_LIVE_SHIFT, 0, 0], [3, 2, 0, 0]]);
        assert_eq!(plain.1, grid.indices);

        let sight_grid = grid.sight_grid();
        assert_eq!(sight_grid.parts, 2);
        assert_eq!(sight_grid.cell_of(13), (0, 7));
        assert_eq!(sight_grid.cell_of(2), (1, 0));
        let sight = Sight {
            grid: sight_grid,
            listed: [(0, vec![10, 11]), (1, vec![11])].into_iter().collect(),
            parts: [(13, vec![10]), (2, Vec::new())].into_iter().collect(),
        };
        let (cells, indices) = cells_with_sight(&grid, &keys, Some(&sight));
        let lights_at = |cell: usize, part: usize| {
            assert_eq!(cells[cell][3], 2, "the cell is cut into two parts a side");
            let slot = cells[cell][2] as usize + part * 2;
            match indices[slot + 1] {
                NO_SIGHT => None,
                count => Some(&indices[indices[slot] as usize..(indices[slot] + count) as usize]),
            }
        };
        assert_eq!(&cells[0][..2], [0, 3 | 1 << CELL_LIVE_SHIFT], "the cell's own list stays");
        assert_eq!(&indices[..5], grid.indices, "as do the lists themselves");
        assert_eq!(lights_at(0, 7), Some(&[0, 2][..]), "the light in sight and the one nobody looked at");
        assert_eq!(lights_at(0, 0), None, "a part nobody looked at adds up the cell's list");
        assert_eq!(lights_at(1, 0), Some(&[2][..]), "the light that was looked at does not reach it");

        let unlisted = Sight {
            grid: sight_grid,
            listed: [(0, vec![10])].into_iter().collect(),
            parts: [(13, vec![10])].into_iter().collect(),
        };
        let (cells, indices) = cells_with_sight(&grid, &keys, Some(&unlisted));
        let start = indices[cells[0][2] as usize + 14] as usize;
        assert_eq!(indices[cells[0][2] as usize + 15], 3);
        assert_eq!(&indices[start..start + 3], [0, 1, 2], "a light the cell did not list then stays");

        let other = Sight {
            grid: SightGrid::new(Vec3::ZERO, 640.0, [1, 1, 1]),
            listed: sight.listed.clone(),
            parts: sight.parts.clone(),
        };
        assert_eq!(cells_with_sight(&grid, &keys, Some(&other)), plain, "a search of another grid is left out");
    }

    /// Changes that hold `boxes`, each with the count it changed at, oldest first.
    fn changes(boxes: &[(u64, Vec3, Vec3)]) -> CasterChanges {
        CasterChanges {
            generation: 0,
            revision: boxes.last().map_or(0, |(at, ..)| *at),
            floor: 0,
            boxes: boxes.to_vec(),
        }
    }

    /// A shadow map of 1024 pixels that looks straight down on a map 2000 units across.
    fn map_from_above() -> Mat4 {
        let bounds = Bounds {
            min: DVec3::splat(-1000.0),
            max: DVec3::splat(1000.0),
        };
        directional_view(Vec3::NEG_Z, &bounds, 1024).0
    }

    #[test]
    fn a_shadow_map_is_drawn_again_only_where_it_looks_at_a_change() {
        let matrix = map_from_above();
        let (min, max) = (Vec3::new(100.0, 200.0, 0.0), Vec3::new(164.0, 264.0, 64.0));
        let changes = changes(&[(3, min, max)]);
        let [left, top, width, height] = changes.region(2, matrix, 1024).expect("the map looks at the box");
        assert!(width < 64 && height < 64, "{width} by {height} pixels for a box of 64 units");
        for corner in [min, max] {
            let clip = matrix * corner.extend(1.0);
            let at = Vec2::new(clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5) * 1024.0;
            assert!(at.x >= left as f32 && at.x <= (left + width) as f32, "{at} outside the columns");
            assert!(at.y >= top as f32 && at.y <= (top + height) as f32, "{at} outside the rows");
        }
        assert_eq!(changes.region(3, matrix, 1024), None, "the map was drawn after the change");
        let planes = frustum_planes(matrix);
        assert!(changes.seen_through(2, &planes) && !changes.seen_through(3, &planes));
        let beside = Mat4::orthographic_rh(2000.0, 3000.0, 2000.0, 3000.0, -4000.0, 4000.0);
        assert_eq!(changes.region(2, beside, 1024), None, "a map that looks elsewhere stays");
        assert!(!changes.seen_through(2, &frustum_planes(beside)));
    }

    #[test]
    fn a_shadow_map_drawn_before_the_list_begins_is_drawn_again_whole() {
        let mut forgetful = changes(&[(9, Vec3::ZERO, Vec3::ONE)]);
        forgetful.floor = 5;
        assert!(forgetful.since(4).is_none());
        assert!(!forgetful.reaches(4) && forgetful.reaches(5));
        assert_eq!(forgetful.region(4, map_from_above(), 1024), Some([0, 0, 1024, 1024]));
        let beside = Mat4::orthographic_rh(2000.0, 3000.0, 2000.0, 3000.0, -1.0, 1.0);
        assert!(forgetful.seen_through(4, &frustum_planes(beside)));
        assert_eq!(forgetful.since(5).map(<[_]>::len), Some(1));
    }

    #[test]
    fn an_edit_of_many_meshes_is_noted_as_one_box() {
        let place = |at: f64| Bounds {
            min: DVec3::splat(at),
            max: DVec3::splat(at + 8.0),
        };
        let step = |scene: &mut Scene, places: Vec<Bounds>| {
            let from = scene.geometry_generation;
            scene.geometry_generation = from + 1;
            scene.retextures.push(crate::scene::Retexture {
                from,
                to: from + 1,
                meshes: Vec::new(),
                previous: Vec::new(),
                places,
                joined: Vec::new(),
            });
        };
        let mut scene = Scene::default();
        let mut changes = changes(&[]);
        changes.generation = scene.geometry_generation;
        step(&mut scene, vec![place(0.0), place(100.0)]);
        changes.follow(&scene);
        assert_eq!(changes.boxes.len(), 2);
        step(&mut scene, (0..200).map(|at| place(f64::from(at) * 10.0)).collect());
        changes.follow(&scene);
        assert_eq!(changes.boxes.len(), 3, "the two of the first edit and one around the second");
        let (count, min, max) = changes.boxes[2];
        assert_eq!(count, changes.revision);
        assert!(min.abs_diff_eq(Vec3::splat(-1.0), 1e-3), "{min}");
        assert!(max.abs_diff_eq(Vec3::splat(1999.0), 1e-3), "{max}");
        assert!(changes.reaches(0), "nothing was forgotten");
    }

    #[test]
    fn runs_past_the_room_that_is_left_are_placed_again() {
        let mut slots = HashMap::from([(1, (0, 6)), (2, (90, 6))]);
        allocate_runs(&mut slots, 32, &[(1, 6), (2, 6)]);
        assert_eq!(slots[&1], (0, 6));
        assert_eq!(slots[&2], (6, 6));
    }

    #[test]
    fn only_a_small_part_of_a_shadow_map_is_drawn_on_its_own() {
        assert_eq!(part_of_map([10, 20, 300, 300], 1024), Some([10, 20, 300, 300]));
        assert_eq!(part_of_map([0, 0, 1024, 600], 1024), None);
        assert_eq!(part_of_map([0, 0, 1024, 1024], 1024), None);
    }

    #[test]
    fn a_part_of_a_shadow_map_is_stretched_over_the_whole_view() {
        let crop = region_crop([256, 128, 512, 256], 1024);
        let corner = |x: f32, y: f32| (crop * Vec4::new(x, y, 0.3, 1.0)).truncate();
        let (left_top, right_bottom) = (corner(-0.5, 0.75), corner(0.5, 0.25));
        assert!(left_top.abs_diff_eq(Vec3::new(-1.0, 1.0, 0.3), 1e-5), "{left_top}");
        assert!(right_bottom.abs_diff_eq(Vec3::new(1.0, -1.0, 0.3), 1e-5), "{right_bottom}");
    }

    #[test]
    fn a_bake_group_ends_where_the_shadow_tiles_run_out() {
        let lights: Vec<PreviewLight> = (0..40).map(|key| lamp(DVec3::ZERO, 1.0, key)).collect();
        let list: Vec<usize> = (0..lights.len()).collect();
        assert_eq!(group_end(&lights, &list, 0, 96), 16, "six tiles a lamp");
        assert_eq!(group_end(&lights, &list, 16, 96), 32);
        assert_eq!(group_end(&lights, &list, 32, 96), 40, "the last group is what is left");
        assert_eq!(group_end(&lights, &list, 0, 5), 1, "a lamp that fits nowhere is baked alone");
        assert_eq!(group_end(&lights, &list, 0, 0), 1);
    }

    #[test]
    fn a_bake_group_holds_no_more_lights_than_a_frame_bakes() {
        let mut lights: Vec<PreviewLight> = (0..BAKE_LIGHTS as u64 + 10)
            .map(|key| lamp(DVec3::ZERO, 1.0, key))
            .collect();
        for light in &mut lights {
            light.casts = false;
        }
        let list: Vec<usize> = (0..lights.len()).collect();
        assert_eq!(group_end(&lights, &list, 0, 96), BAKE_LIGHTS);
        assert_eq!(group_end(&lights, &list, BAKE_LIGHTS, 96), lights.len());
    }

    #[test]
    fn ranges_that_touch_are_drawn_as_one() {
        let ranges = [0..3, 3..6, 9..12, 12..15, 20..21];
        assert_eq!(joined(ranges.iter()), [0..6, 9..15, 20..21]);
        assert!(joined([].iter()).is_empty());
    }

    #[test]
    fn only_faces_without_holes_fill_the_depth_pass() {
        assert!(fills_depth(AlphaMode::Opaque));
        assert!(fills_depth(AlphaMode::Test(0.0)));
        assert!(!fills_depth(AlphaMode::Test(0.5)));
        assert!(!fills_depth(AlphaMode::Blend(1.0)));
        assert!(!fills_depth(AlphaMode::Add {
            opacity: 1.0,
            texture_alpha: false
        }));
    }
}
