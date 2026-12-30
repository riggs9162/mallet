//! The viewports drawn with wgpu into offscreen images: the textured, wireframe and
//! lighting preview 3D camera views and the three 2D views.
//!
//! The camera image is shown in the window and read back for MCP screenshots, so both
//! always match. Faces are shaded by direction like Hammer's textured mode, or lit by
//! the map's lights in the lighting preview (`lit`). As in Hammer++, selected brushes and
//! displacements are tinted red with yellow outlines in the 3D view and red ones in 2D,
//! selected props glow yellow inside a blue box (`glow`), selected editor icons, sprites
//! and text are tinted red with the same glow around their shape, and tool previews are
//! drawn as lines on top. Geometry is cached on the
//! GPU until it changes, so moving the camera or panning a 2D view costs almost nothing
//! on the CPU.

mod bounce;
pub mod debug_info;
mod clouds;
mod emissive;
mod glow;
mod lit;
mod occlusion;
mod particles;
mod sight;
mod sky;
mod skybox3d;
mod smoke;
mod sprites;
mod water;
mod wire_layer;

pub use lit::{LightingInput, LightingStats};
pub use particles::ParticlePlayback;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use eframe::wgpu::{self, util::DeviceExt};
use glam::{DVec3, Mat4, Vec3, Vec4};
use mallet_content::vtf::{Encoding, Level, Mips};
use mallet_content::{
    AlphaMode, Detail, EmissiveBlend, FourWayMix, GlowFresnel, GlowMask, Gloss, GlossMaps, Material, MaterialLoader,
    Materials, Motion, ReflectionMask, SpriteLook, Surface, TextureTransform, Water,
};
use mallet_vmf::displacement::Surface as DisplacementSurface;

use crate::config::{ParticleShow, WaterReflections};
use crate::lighting::TextureLights;
use crate::model_loading::ModelCache;
use crate::scene::{
    box_edges, box_faces, cordon_color, entity_marker_edges, model_origin_edges, Blockers, Overlay, Owner, Remap, Scene, SceneFace,
    WireMesh,
    AGENT_CAMERA_COLOR, MODEL_ORIGIN_COLOR, MODEL_ORIGIN_LENGTH, ORIGIN_MARK_COLOR,
};
use crate::scene::{ModelWires, WireGroups, MODEL_WIRE_COLOR};
use crate::style::{self as view_style, ViewStyle};
use crate::view2d::View2D;
use crate::view3d::Camera3D;
use crate::world_text;

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Texture size assumed for texture coordinates when a material cannot be found.
const MISSING_TEXTURE_SIZE: f32 = 128.0;
/// How strongly selected editor icons, sprites, smoke and text are tinted red.
const SELECTION_TINT: f32 = 0.4;
/// How strongly selected brush faces are tinted red in the 3D view: lighter than other
/// selected objects, as in Hammer++, so the texture stays readable under the yellow outline.
const FACE_SELECTION_TINT: f32 = 0.3;
/// The tint of what instances place, cooler and a little darker than the map's own
/// faces and props, so it reads as instanced in the camera views.
const INSTANCE_TINT: [f32; 3] = [0.84, 0.89, 1.0];
/// The tint of the model of an entity a tool is about to make, cooler than a placed
/// prop's, so it reads as not being in the map yet.
const ENTITY_GHOST_TINT: [f32; 3] = [0.7, 0.88, 1.0];
/// Key for the plain white texture used by point entity boxes.
const WHITE_KEY: &str = "";
/// Side length of the world cubes faces are grouped into for culling.
const CHUNK_SIZE: f64 = 1024.0;
/// Most texture bytes sent to the graphics card in one frame. A map's textures arrive
/// over many frames, so the copies on their way to the card never add up to much memory.
const UPLOAD_BYTES_PER_FRAME: usize = 24 << 20;
/// Longest a frame spends sending textures to the graphics card.
const UPLOAD_TIME_PER_FRAME: Duration = Duration::from_millis(6);
/// How often waiting for the lighting preview looks whether its worker threads are done.
const LIGHTING_POLL: Duration = Duration::from_millis(5);
/// How often [`SentWork::wait`] asks the graphics card whether it is done.
const SENT_WORK_POLL: Duration = Duration::from_millis(1);
/// How many loaded textures may wait to be sent to the graphics card. The loading threads
/// pause while it is full, so decoded pictures never pile up in memory.
const LOADED_QUEUE: usize = 16;
/// Most threads loading textures at once.
const MAX_LOADING_THREADS: usize = 8;
/// Shortest time between swapping arrived textures into the picture while more load.
const SWAP_INTERVAL: Duration = Duration::from_millis(200);
/// Longest time between swapping arrived textures into the picture while more load.
const MAX_SWAP_INTERVAL: Duration = Duration::from_secs(2);
/// How many times longer than rebuilding the cached faces took the next swap waits, so
/// rebuilding takes a small share of the time while a large map's textures stream in.
const SWAP_COST_FACTOR: u32 = 8;

/// How eframe sets up the graphics card: as it does by itself, and asking for DXT texture
/// sampling where the card has it, so textures can stay compressed in its memory.
///
/// Only the native backends (Vulkan, DirectX 12, Metal) are started, unless
/// `WGPU_BACKEND` names others. eframe also starts OpenGL by default, which loads the
/// card's OpenGL driver at launch even though Mallet never draws with it, and some
/// NVIDIA drivers hang there for good, so Mallet never opens a window.
pub fn wgpu_setup() -> eframe::egui_wgpu::WgpuSetup {
    let mut defaults = eframe::egui_wgpu::WgpuSetupCreateNew::default();
    defaults.instance_descriptor.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
    let describe = Arc::clone(&defaults.device_descriptor);
    eframe::egui_wgpu::WgpuSetup::CreateNew(eframe::egui_wgpu::WgpuSetupCreateNew {
        device_descriptor: Arc::new(move |adapter| {
            let mut descriptor = describe(adapter);
            descriptor.required_features |= adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
            // wgpu asks for 256 MB buffers at most unless told otherwise; a big map's faces
            // need more, and the card usually allows far more.
            descriptor.required_limits.max_buffer_size =
                descriptor.required_limits.max_buffer_size.max(adapter.limits().max_buffer_size);
            descriptor
        }),
        ..defaults
    })
}

/// The grid drawn on brush faces in the 3D views, laid out as the 2D views' grid is: the
/// units between its lines, between the highlighted ones and between the major ones.
/// They are kept in 64ths of a unit, so that a [`ViewFilter`] can be hashed and compared.
/// A size of 0 draws no grid, and a 0 for one of the other two leaves that kind of line
/// out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FaceGrid {
    size: u32,
    highlight: u32,
    major: u32,
}

impl FaceGrid {
    /// Parts of a unit the spacings are kept in.
    const PARTS: f64 = 64.0;
    /// The widest spacing worth drawing, in parts of a unit: twice the map's width.
    const WIDEST: u64 = 65_536 * 64;

    /// A grid with lines every `size` units, of which those every `highlight_every` and
    /// every `major_every` units stand out, as [`crate::style::ViewStyle`] has them. Only
    /// lines of the grid itself stand out: with a grid of 128 and highlights every 64,
    /// every line is a highlighted one. A `size` that is not above 0 gives no grid.
    pub fn new(size: f64, highlight_every: u32, major_every: u32) -> Self {
        if !(size.is_finite() && size > 0.0) {
            return Self::default();
        }
        let size = ((size * Self::PARTS).round() as u64).clamp(1, Self::WIDEST);
        let shared = |every: u32| {
            let every = u64::from(every) * Self::PARTS as u64;
            if every == 0 {
                return 0;
            }
            let (mut a, mut b) = (size, every);
            while b != 0 {
                (a, b) = (b, a % b);
            }
            let spacing = size / a * every;
            if spacing > Self::WIDEST { 0 } else { spacing as u32 }
        };
        Self {
            size: size as u32,
            highlight: shared(highlight_every),
            major: shared(major_every),
        }
    }

    /// The three spacings in units, as the shaders read them.
    fn spacings(self) -> [f32; 3] {
        [self.size, self.highlight, self.major].map(|parts| (f64::from(parts) / Self::PARTS) as f32)
    }
}

/// What the 3D views draw besides the map as the game shows it, as the toolbar's
/// toggles set it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewFilter {
    /// Faces the game never draws: nodraw, clip, trigger, hint, skip and the other tool
    /// textures.
    pub tool_textures: bool,
    /// Editor-only helpers: point entity boxes, editor sprites and the editor models some
    /// classes show.
    pub helpers: bool,
    /// Nodraw faces.
    pub nodraw: bool,
    /// Sky faces: toolsskybox and the other materials that show the 2D skybox in the game.
    pub sky_textures: bool,
    /// The 3D skybox behind the sky faces, drawn from the sky_camera and scaled up.
    pub skybox_3d: bool,
    /// Hide props past their fade distance.
    pub prop_fades: bool,
    /// Draw props with their models' lower levels of detail as they get small on screen.
    pub model_lods: bool,
    /// Brushes that instances place hide the glow sprites behind them, as the map's own
    /// brushes do.
    pub instances_hide_glows: bool,
    /// Leave out the faces of props that point away from the camera, as the game does,
    /// unless their material shows both sides (`$nocull`). Off, every face shows from
    /// behind too.
    pub one_sided_props: bool,
    /// Which particle systems play.
    pub particles: ParticleShow,
    /// What water mirrors.
    pub water: WaterReflections,
    /// Leave out chunks of brush faces and props that sit wholly behind what the view
    /// already drew. Their return lags a frame or more behind the camera, so only views
    /// that are drawn again until [`Renderer3D::occlusion_pending`] clears may set it.
    pub occlusion: bool,
    /// Also ask which 256-unit cells of brushes are hidden, for the 2D views to show only
    /// what the camera sees. Chunks alone are too coarse for that.
    pub brush_cells: bool,
    /// How strongly [`CameraStyle::Shaded`] darkens faces that point away from its light,
    /// in hundredths from 0 to 100.
    pub shade: u8,
    /// The grid drawn on brush faces, as Hammer's 3D grid.
    pub grid: FaceGrid,
}

/// One corner of a brush face on the GPU. The shaded textured view shades it by its
/// normal, as Hammer does; the lighting preview lights it.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FaceVertex {
    position: [f32; 3],
    /// The face's outward normal.
    normal: [f32; 3],
    uv: [f32; 2],
    /// The face's tint: white, or an entity box's colour.
    color: [f32; 4],
    highlight: f32,
    /// Alpha-test reference (0 for none) and blend opacity (0 for opaque).
    alpha: [f32; 2],
    /// The least the face is shaded by its direction, which only the untextured boxes of
    /// point entities set.
    box_shade: f32,
    /// The face's number among all the scene's faces, so the lighting preview can find
    /// its luxels; [`NO_FACE`] when it has none, as for a face being dragged.
    face: u32,
    /// How much of each of a four-texture blend's textures is painted here, from 0 to 255;
    /// zero anywhere but on displacements painted with them.
    weights: [u8; 4],
}

/// The face number of a face the lighting preview keeps nothing for.
const NO_FACE: u32 = u32::MAX;
/// What a material's key ends with to name its second texture (`$basetexture2`), which
/// displacements fade into by their alpha; `#blend3` and `#blend4` name a four-texture
/// blend's third and fourth.
const BLEND_SUFFIX: &str = "#blend";
/// The textures of a blended material drawn as layers over its first.
const BLEND_LAYERS: [usize; 3] = [2, 3, 4];

/// Creates a buffer holding `contents`. wgpu panics when a draw takes a slice of an empty
/// buffer, so empty `contents`, such as a model without triangles, get a small zeroed
/// buffer instead; draws over it cover no vertices.
fn init_buffer(device: &wgpu::Device, label: &str, contents: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    const EMPTY: [u8; 16] = [0; 16];
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: if contents.is_empty() { &EMPTY } else { contents },
        usage,
    })
}

/// The key of texture `layer`, from 2 to 4, of the material with key `key`.
fn layer_key(key: &str, layer: usize) -> String {
    if layer == 2 {
        format!("{key}{BLEND_SUFFIX}")
    } else {
        format!("{key}{BLEND_SUFFIX}{layer}")
    }
}

/// The material and layer a key from [`layer_key`] names.
fn split_layer_key(key: &str) -> Option<(&str, usize)> {
    let (material, layer) = key.rsplit_once(BLEND_SUFFIX)?;
    let layer = match layer {
        "" => 2,
        "3" => 3,
        "4" => 4,
        _ => return None,
    };
    Some((material, layer))
}
/// How far the pieces of overlays and decals are lifted off the faces they lie on, in
/// world units. The blended pipelines' depth bias does the rest at a distance.
const DECAL_LIFT: f64 = 0.0625;

/// Where each [`FaceVertex`] field goes in the shaders, in field order.
const FACE_ATTRIBUTES: [wgpu::VertexAttribute; 9] = wgpu::vertex_attr_array![0 => Float32x3, 5 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32, 4 => Float32x2, 7 => Float32, 6 => Uint32, 8 => Unorm8x4];
const MODEL_ATTRIBUTES: [wgpu::VertexAttribute; 3] =
    wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
const MODEL_LINE_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x3];
const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 5] =
    wgpu::vertex_attr_array![3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4];

/// The vertex buffer layout of brush faces.
fn face_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<FaceVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &FACE_ATTRIBUTES,
    }
}

/// The vertex buffer layouts of props: model vertices, then one placement per instance.
fn model_buffer_layouts() -> [wgpu::VertexBufferLayout<'static>; 2] {
    [
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ModelGpuVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &MODEL_ATTRIBUTES,
        },
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ModelInstanceData>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        },
    ]
}

/// One vertex of a prop model on the GPU, in model space.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ModelGpuVertex {
    position: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
}

/// Per-instance data for drawing a prop: its model-to-world matrix, and a colour whose
/// alpha is the selection tint.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ModelInstanceData {
    transform: [f32; 16],
    tint: [f32; 4],
}

/// A prop model uploaded once and drawn for every instance.
struct GpuModel {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    /// Index ranges sharing one material, by material key.
    meshes: Vec<(String, Range<u32>)>,
    triangles: usize,
    /// The model's lower levels of detail, from the most detailed down: when each one
    /// takes over (see [`lod_level`]) and its key among the uploaded models. Empty for the
    /// levels themselves.
    lods: Vec<(f32, String)>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct LineVertex {
    position: [f32; 3],
    color: [f32; 4],
}

/// A texture uploaded to the GPU, with the full size used for texture coordinates and
/// what its material is: how it uses alpha, what the compilers make of it, and whether it
/// glows or ignores light.
struct GpuTexture {
    /// What the shaders are given to draw the material: for an animated one, the bind
    /// group of the frame that shows now.
    bind_group: wgpu::BindGroup,
    /// The same with the rest of the textures of a four-texture mix, for the pipelines that
    /// draw one. Its base texture does not play an animation.
    four_way: Option<wgpu::BindGroup>,
    /// Every frame of an animated material in order, the first included; empty for the
    /// others.
    frames: Vec<wgpu::BindGroup>,
    width: f32,
    height: f32,
    alpha: AlphaMode,
    surface: Surface,
    facts: MaterialFacts,
    /// The material's uniform buffer, rewritten when its texture light changes.
    material: wgpu::Buffer,
    /// The light models with the material add on top of themselves.
    emissive: Option<emissive::EmissiveGpu>,
    /// What models with a `VolumeClouds` material are drawn with instead of its texture.
    clouds: Option<clouds::CloudsGpu>,
}

/// The share of light a material bounces when neither it nor its texture says.
const DEFAULT_REFLECTIVITY: [f32; 3] = [0.25; 3];

/// What a material is, besides its texture.
#[derive(Clone, Debug)]
struct MaterialFacts {
    alpha: AlphaMode,
    surface: Surface,
    self_illum: Option<[f32; 3]>,
    unlit: bool,
    /// How the material looks as a sprite.
    sprite: SpriteLook,
    /// How many animation frames its texture has.
    frames: u32,
    water: Option<Water>,
    /// Blends four textures on displacements by their painted weights alone, as
    /// `MultiBlend` materials do.
    four_way: bool,
    /// Mixes four textures on displacements by their painted weights and their brightness,
    /// all in one go in the shaders.
    four_way_mix: Option<FourWayMix>,
    /// `$seamless_scale`: the textures are laid on from the axes of the map, repeated this
    /// many times a unit.
    seamless: Option<f32>,
    /// The normal maps such a mix has: any at all, and one for its second texture.
    four_way_bumps: [bool; 2],
    diffuse_bump: bool,
    ssbump: bool,
    /// `$basetexturetransform`, applied to the texture coordinates of faces as they are
    /// worked out and to those of models by the shaders.
    base_transform: TextureTransform,
    /// How the material shines in the lighting preview.
    gloss: Option<Gloss>,
    /// The colour models multiply the texture by, and whether it shows only as much as
    /// the texture's alpha says.
    model_tint: [f32; 3],
    tint_by_alpha: bool,
    /// The proxies that move, pulse or recolour the material over time.
    motion: Option<Arc<Motion>>,
    /// How many frames of the texture show each second; zero for one that stands still.
    frame_rate: f32,
    /// The texture is multiplied by a second one.
    two_textures: bool,
    /// The pattern repeated over the texture.
    detail: Option<Detail>,
    /// What says where the material glows.
    glow_mask: GlowMask,
    /// What models with the material add on top of themselves.
    emissive: Option<EmissiveBlend>,
    /// Light wraps around the model the material is on.
    half_lambert: bool,
    /// Models show the faces with this material from behind too.
    two_sided: bool,
    /// A blend's second texture whose edge a modulate texture shapes.
    blend_modulate: bool,
    /// How the glow changes with the angle a model is seen at.
    self_illum_fresnel: Option<GlowFresnel>,
    /// The share of light the material bounces in each colour, for the lighting preview's
    /// bounced light.
    reflectivity: [f32; 3],
}

/// Numbers in a material's uniform, as the shaders read it.
const MATERIAL_UNIFORM_LEN: usize = 104;
/// Where a four-texture mix or a water material's numbers start in a material's uniform.
const FOUR_WAY_UNIFORM: usize = 72;
const _: () = assert!(MATERIAL_UNIFORM_LEN - FOUR_WAY_UNIFORM == water::WATER_MATERIAL_LEN);
/// Where what a material's proxies drive starts in its uniform, in bytes: the two
/// textures' transforms and the pulse.
const MOTION_UNIFORM_OFFSET: u64 = 32;
/// Where the self-illum tint is in a material's uniform, in bytes.
const GLOW_UNIFORM_OFFSET: u64 = 128;
/// What the proxies' part of a material's uniform holds when nothing moves: the two
/// textures in place, at full colour and opacity.
const STILL: [f32; 16] = [1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];

const FLAG_SELF_ILLUM: u32 = 1;
const FLAG_UNLIT: u32 = 4;
const FLAG_EMISSIVE: u32 = 8;
const FLAG_PHONG: u32 = 16;
const FLAG_REFLECTS: u32 = 32;
const FLAG_RIM: u32 = 64;
const FLAG_ALBEDO_TINT: u32 = 128;
const FLAG_BASE_ALPHA_MASK: u32 = 256;
const FLAG_INVERT_MASK: u32 = 512;
const FLAG_BUMPED: u32 = 1024;
const FLAG_TWO_TEXTURES: u32 = 2048;
const FLAG_GLOW_FRESNEL: u32 = 4096;
const FLAG_BLEND_MODULATE: u32 = 8192;
const FLAG_HALF_LAMBERT: u32 = 16384;
const FLAG_FOUR_WAY_BUMPED: u32 = 32768;
const FLAG_SSBUMP: u32 = 65536;
const FLAG_GLOSS_BUMP: u32 = 131072;

impl MaterialFacts {
    fn opaque() -> Self {
        Self {
            alpha: AlphaMode::Opaque,
            surface: Surface::Normal,
            self_illum: None,
            unlit: false,
            sprite: SpriteLook::default(),
            frames: 1,
            water: None,
            four_way: false,
            four_way_mix: None,
            seamless: None,
            four_way_bumps: [false; 2],
            diffuse_bump: false,
            ssbump: false,
            base_transform: TextureTransform::IDENTITY,
            gloss: None,
            model_tint: [1.0; 3],
            tint_by_alpha: false,
            motion: None,
            frame_rate: 0.0,
            two_textures: false,
            detail: None,
            glow_mask: GlowMask::BaseAlpha,
            emissive: None,
            self_illum_fresnel: None,
            reflectivity: DEFAULT_REFLECTIVITY,
            half_lambert: false,
            two_sided: false,
            blend_modulate: false,
        }
    }

    /// How the second texture of a blend is drawn: opaque where its vertices are, at the
    /// place, moved by the proxies, laid on from the same axes and under the detail pattern
    /// of the first, which `look` tells of, and up to the edge a modulate texture among its
    /// `maps` draws.
    fn blend_layer(look: &Material, maps: &GlossMaps) -> Self {
        Self {
            base_transform: look.base_transform,
            motion: look.motion.clone(),
            detail: look.detail,
            seamless: look.seamless,
            blend_modulate: maps.glow_mask.is_some(),
            diffuse_bump: maps.bump.is_some(),
            ssbump: look.ssbump,
            ..Self::opaque()
        }
    }

    /// The material uniform the shaders read, four numbers a row: the alpha mode as
    /// [`alpha_uniform`] puts it, the lighting flags and where reflections show; the
    /// colour models multiply the texture by; the two textures' transforms and the
    /// pulse, which [`Renderer3D::animate_materials`] writes each frame for materials
    /// with proxies; the detail pattern and its tint; the self-illum tint; the
    /// colour of the texture light it is, if any; how it shines and glows, as `lit.wgsl`
    /// lists it; the transform of the texture on models and `$seamless_scale`; then how it
    /// mixes four textures,
    /// as [`four_way_uniform`] puts it, or how it looks as water, as
    /// [`water::water_uniform`] does. Sky, nodraw and the other tool textures are unlit, so the
    /// lighting preview draws them full bright as Hammer++ does.
    fn uniform(&self, emissive: Option<DVec3>) -> [f32; MATERIAL_UNIFORM_LEN] {
        let [test, blend] = alpha_uniform(self.alpha);
        let unlit = self.unlit || matches!(self.surface, Surface::Sky | Surface::Tool | Surface::Nodraw);
        let gloss = self.gloss.unwrap_or_default();
        let phong = gloss.phong;
        let rim = phong.and_then(|phong| phong.rim);
        let reflection = gloss.reflection;
        let flag = |set: bool, flag: u32| if set { flag } else { 0 };
        let flags = flag(self.self_illum.is_some(), FLAG_SELF_ILLUM)
            | flag(unlit, FLAG_UNLIT)
            | flag(emissive.is_some(), FLAG_EMISSIVE)
            | flag(phong.is_some(), FLAG_PHONG)
            | flag(reflection.is_some(), FLAG_REFLECTS)
            | flag(rim.is_some(), FLAG_RIM)
            | flag(phong.is_some_and(|phong| phong.albedo_tint), FLAG_ALBEDO_TINT)
            | flag(phong.is_some_and(|phong| phong.base_alpha_mask), FLAG_BASE_ALPHA_MASK)
            | flag(phong.is_some_and(|phong| phong.invert_mask), FLAG_INVERT_MASK)
            | flag(self.diffuse_bump, FLAG_BUMPED)
            | flag(self.ssbump, FLAG_SSBUMP)
            | flag(gloss.bumped, FLAG_GLOSS_BUMP)
            | flag(self.two_textures, FLAG_TWO_TEXTURES)
            | flag(self.self_illum_fresnel.is_some(), FLAG_GLOW_FRESNEL)
            | flag(self.blend_modulate, FLAG_BLEND_MODULATE)
            | flag(self.half_lambert, FLAG_HALF_LAMBERT)
            | flag(self.four_way_bumps[0], FLAG_FOUR_WAY_BUMPED);
        let mask = match reflection.map(|reflection| reflection.mask).unwrap_or_default() {
            ReflectionMask::None => 0.0,
            ReflectionMask::Texture => 1.0,
            ReflectionMask::InverseBaseAlpha => 2.0,
            ReflectionMask::BaseAlpha => 3.0,
            ReflectionMask::BumpAlpha => 4.0,
            ReflectionMask::Phong => 5.0,
        };
        let glow = emissive.map_or([0.0; 3], |color| {
            (color / color.max_element().max(1e-6)).as_vec3().to_array()
        });
        let [low, middle, high] = phong.map_or([0.0, 0.5, 1.0], |phong| phong.fresnel);
        let mut uniform = [0.0; MATERIAL_UNIFORM_LEN];
        uniform[..4].copy_from_slice(&[test, blend, flags as f32, mask]);
        uniform[4..7].copy_from_slice(&self.model_tint);
        uniform[7] = f32::from(u8::from(self.tint_by_alpha));
        uniform[8..24].copy_from_slice(&STILL);
        uniform[27] = -1.0;
        if let Some(detail) = self.detail {
            uniform[24..26].copy_from_slice(&detail.scale);
            uniform[26] = detail.factor;
            uniform[27] = detail.blend.mode() as f32;
            uniform[28..31].copy_from_slice(&detail.tint);
        }
        uniform[32..35].copy_from_slice(&self.self_illum.unwrap_or([1.0; 3]));
        uniform[35] = match self.glow_mask {
            GlowMask::BaseAlpha => 0.0,
            GlowMask::Texture => 1.0,
            GlowMask::EnvmapMaskAlpha => 2.0,
        };
        uniform[36..39].copy_from_slice(&glow);
        uniform[40..44].copy_from_slice(&[
            phong.and_then(|phong| phong.exponent).unwrap_or(-1.0),
            phong.map_or(0.0, |phong| phong.boost),
            rim.map_or(1.0, |rim| rim.exponent),
            rim.map_or(0.0, |rim| rim.boost),
        ]);
        uniform[44..48].copy_from_slice(&[
            (middle - low) * 2.0,
            middle,
            (high - middle) * 2.0,
            rim.map_or(0.0, |rim| rim.mask),
        ]);
        uniform[48..51].copy_from_slice(&phong.map_or([1.0; 3], |phong| phong.tint));
        uniform[51] = reflection.map_or(0.0, |reflection| reflection.fresnel);
        uniform[52..55].copy_from_slice(&reflection.map_or([0.0; 3], |reflection| reflection.tint));
        uniform[56] = reflection.map_or(0.0, |reflection| reflection.contrast);
        uniform[57] = reflection.map_or(1.0, |reflection| reflection.saturation);
        uniform[58] = reflection.map_or(1.0, |reflection| reflection.straight_on);
        if let Some(fresnel) = self.self_illum_fresnel {
            uniform[60..64].copy_from_slice(&[fresnel.scale, fresnel.bias, fresnel.exponent, fresnel.brightness]);
        }
        let [across, down] = self.base_transform.matrix;
        uniform[64..68].copy_from_slice(&[across[0], across[1], down[0], down[1]]);
        uniform[68..70].copy_from_slice(&self.base_transform.offset);
        uniform[70] = self.seamless.unwrap_or(0.0);
        if let Some(water) = &self.water {
            uniform[FOUR_WAY_UNIFORM..].copy_from_slice(&water::water_uniform(water));
        }
        if let Some(mix) = &self.four_way_mix {
            uniform[FOUR_WAY_UNIFORM..].copy_from_slice(&four_way_uniform(mix, self.four_way_bumps[1]));
        }
        uniform
    }
}

/// How a four-texture mix is given to the shaders, in the order `four_way.wgsl` lists it.
/// With a normal map of its own the second texture keeps the full shape of the bumps.
fn four_way_uniform(mix: &FourWayMix, second_bump: bool) -> [f32; MATERIAL_UNIFORM_LEN - FOUR_WAY_UNIFORM] {
    let [lum1, lum2, lum3, lum4] = mix.luminance;
    let [share2, share3, share4] = mix.share;
    let [scale2, scale3, scale4] = mix.scale;
    let [lean2, lean3, lean4] = mix.lean;
    let [bump2, bump3, bump4] = mix.bump;
    let [detail2, detail3, detail4] = mix.detail;
    let [multiply3, multiply4] = mix.multiplies.map(|multiplies| f32::from(u8::from(multiplies)));
    let mut uniform = [0.0; MATERIAL_UNIFORM_LEN - FOUR_WAY_UNIFORM];
    let rows = [
        [lum1[0], lum1[1], lum2[0], lum2[1]],
        [lum3[0], lum3[1], lum4[0], lum4[1]],
        [share2[0], share2[1], share3[0], share3[1]],
        [share4[0], share4[1], scale4[0], scale4[1]],
        [scale2[0], scale2[1], scale3[0], scale3[1]],
        [lean2, lean3, lean4, f32::from(u8::from(second_bump))],
        [if second_bump { 1.0 } else { bump2 }, bump3, bump4, multiply3],
        [detail2, detail3, detail4, multiply4],
    ];
    for (row, values) in uniform.chunks_exact_mut(4).zip(rows) {
        row.copy_from_slice(&values);
    }
    uniform
}

/// A range of weights no painted weight reaches, as brightness at most doubles one.
const NEVER_SHOWN: [f32; 2] = [3.0, 4.0];

/// `mix` with the textures that did not load left out.
fn shown_layers(mut mix: FourWayMix, layers: &[Option<Mips>; 3]) -> FourWayMix {
    for (share, layer) in mix.share.iter_mut().zip(layers) {
        if layer.is_none() {
            *share = NEVER_SHOWN;
        }
    }
    mix
}

/// What every material's bind group is made with: its layout, the sampler, and the
/// textures materials without a bump map or a gloss mask read instead.
struct MaterialBinding<'a> {
    emissive_layout: &'a wgpu::BindGroupLayout,
    layout: &'a wgpu::BindGroupLayout,
    four_way_layout: &'a wgpu::BindGroupLayout,
    sampler: &'a wgpu::Sampler,
    flat_bump: &'a wgpu::TextureView,
    plain_mask: &'a wgpu::TextureView,
}

/// How the shaders read a material's alpha mode. The first number is the alpha-test
/// reference: 0 for none, and below 0 when the texture's alpha is ignored. The second
/// is the opacity: 0 for opaque, above 0 for blended and below 0 for added.
fn alpha_uniform(alpha: AlphaMode) -> [f32; 2] {
    match alpha {
        AlphaMode::Opaque => [0.0, 0.0],
        AlphaMode::Test(reference) => [reference, 0.0],
        AlphaMode::Blend(opacity) => [0.0, opacity.max(f32::EPSILON)],
        AlphaMode::Add { opacity, texture_alpha } => {
            [if texture_alpha { 0.0 } else { -1.0 }, -opacity.max(f32::EPSILON)]
        }
    }
}

/// How opaque the picture a tool shows under the cursor is, next to the placed overlay.
const GHOST_OPACITY: f32 = 0.5;

/// How the shaders read a material's alpha mode for the picture a tool shows under the
/// cursor: as [`alpha_uniform`] gives it, faded to [`GHOST_OPACITY`]. A material that is
/// not see-through is blended too, without its texture's alpha.
fn ghost_alpha(alpha: AlphaMode) -> [f32; 2] {
    match alpha {
        AlphaMode::Opaque => [-1.0, GHOST_OPACITY],
        AlphaMode::Test(reference) => [reference, GHOST_OPACITY],
        AlphaMode::Blend(opacity) => [0.0, (opacity * GHOST_OPACITY).max(f32::EPSILON)],
        AlphaMode::Add { opacity, texture_alpha } => [
            if texture_alpha { 0.0 } else { -1.0 },
            -(opacity * GHOST_OPACITY).max(f32::EPSILON),
        ],
    }
}

/// A translucent face, kept on the CPU so it can be sorted back to front every frame.
#[derive(Clone)]
struct TranslucentFace {
    center: Vec3,
    /// The corners of the box around the face's triangles, for culling: a face shows
    /// while any of it is in view, even when its centre is not.
    min: Vec3,
    max: Vec3,
    key: String,
    vertices: Vec<FaceVertex>,
    /// What the face belongs to, so a selected brush's cached copy can be left out while
    /// its tinted copy is drawn.
    owner: Option<Owner>,
    /// Where [`StaticFaces::translucent_buffer`] holds this face's vertices, for the map's
    /// own faces, which are uploaded once instead of copied into every frame's buffer.
    uploaded: Option<Range<u32>>,
}

impl TranslucentFace {
    fn new(center: Vec3, key: String, vertices: Vec<FaceVertex>, owner: Option<Owner>) -> Self {
        let (min, max) = vertices.iter().fold((center, center), |(min, max), vertex| {
            let point = Vec3::from_array(vertex.position);
            (min.min(point), max.max(point))
        });
        Self {
            center,
            min,
            max,
            key,
            vertices,
            owner,
            uploaded: None,
        }
    }
}

/// Every face of the map: opaque and alpha-tested faces in chunked GPU buffers, and
/// translucent faces for sorting.
struct StaticFaces {
    generation: u64,
    /// When every chunk was last made, by the count [`Renderer3D::face_stamp`] keeps.
    built: u64,
    /// The chunks made again since then, each with the count at its latest making; a
    /// chunk that lost its last face is among them. What is built from the chunks, such
    /// as the lighting preview's shadow casters, follows an edit through these.
    rebuilt: HashMap<[i32; 3], u64>,
    opaque: FaceMesh,
    translucent: Vec<TranslucentFace>,
    /// Which of [`Self::translucent`] each chunk holds, so a frame leaves out the faces
    /// of chunks that are out of view without looking at each face, and those of hidden
    /// chunks that lie inside the chunk's box.
    translucent_cells: Vec<TranslucentCell>,
    /// Every face of [`Self::translucent`] in one vertex buffer, each at its
    /// [`TranslucentFace::uploaded`] range. A map's blended displacements put hundreds of
    /// thousands of vertices here, far too many to copy into a new buffer every frame.
    translucent_buffer: Option<wgpu::Buffer>,
    /// Each chunk's triangles, kept so a retexture can rebuild just its chunks.
    cells: HashMap<[i32; 3], CellFaces>,
}

/// The triangles of one chunk before upload, by texture, and its blended faces.
#[derive(Clone)]
struct CellFaces {
    min: Vec3,
    max: Vec3,
    by_texture: HashMap<String, Vec<FaceVertex>>,
    translucent: Vec<TranslucentFace>,
    water: Vec<water::WaterSurface>,
}

/// How the camera viewport draws the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CameraStyle {
    /// Textures at full brightness.
    Textured,
    /// Textures darkened by which way each face points, as strongly as
    /// [`ViewFilter::shade`] says.
    Shaded,
    Wireframe,
    /// Textured and lit by the map's lights, as the game would light it.
    Lit,
}

/// How a pipeline uses the depth buffer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Depth {
    /// Normal 3D geometry: the nearest surface wins.
    Test,
    /// Drawn over geometry already at the same depth, for the selection tint.
    Overdraw,
    /// Always on top, in a pass that has a depth buffer.
    Ignore,
    /// For passes without a depth buffer.
    None,
    /// Written to the depth buffer like [`Depth::Test`], with no colour: the map's sky
    /// faces, which open onto the 3D skybox drawn before them.
    Mask,
    /// Blended translucent faces: tested against the depth buffer but not written to it.
    /// Their shaders give colour already multiplied by opacity, and an alpha of 0 for
    /// added materials, so one blend serves both and the image stays opaque.
    Translucent,
    /// Light added onto geometry already drawn at the same depth.
    Added,
}

/// Faces in one vertex buffer, split into spatial chunks for culling, each drawn in runs
/// that share a texture.
struct FaceMesh {
    buffer: wgpu::Buffer,
    chunks: Vec<Chunk>,
}

/// The selected brushes' faces with the selection tint, where a drag has taken them.
/// Building them takes as long as the selection is large, so they are kept until the
/// selection, the map, the drag or a texture changes.
struct SelectionFaces {
    /// [`selection_key`] with the textures' version: what these were built from.
    key: u64,
    opaque: FaceMesh,
    translucent: Vec<TranslucentFace>,
    /// What is selected, as the map's own blended faces of these give way to the tinted.
    owners: HashSet<Owner>,
}

/// The chunks that hold selected brushes, rebuilt without them, so a drag does not leave a
/// copy of the selection behind where it started.
struct DragFaces {
    /// The geometry and selection generations these were built from.
    key: (u64, u64),
    /// The cells of [`StaticFaces`] that `mesh` stands in for.
    cells: HashSet<[i32; 3]>,
    mesh: FaceMesh,
}

/// The faces of the brushes whose centres fall in one cube of the world.
struct Chunk {
    /// Which cube of the world this is, as [`chunk_cell`] numbers them.
    cell: [i32; 3],
    min: Vec3,
    max: Vec3,
    batches: Vec<(String, Range<u32>)>,
    triangles: usize,
    /// The surfaces of the chunk's brushes of water.
    water: Vec<water::WaterSurface>,
    /// The chunk's own vertex buffer, which `batches` then count in: set for a chunk
    /// rebuilt after its mesh's buffer was filled, so a small change uploads little.
    own: Option<wgpu::Buffer>,
}

impl FaceMesh {
    /// The vertex buffer a chunk of this mesh is drawn from.
    fn buffer_of<'a>(&'a self, chunk: &'a Chunk) -> &'a wgpu::Buffer {
        chunk.own.as_ref().unwrap_or(&self.buffer)
    }
}

/// Every edge of the map in one buffer, with room to spare after the last one.
struct EdgeCache {
    /// The geometry generation the edges were built from.
    generation: u64,
    /// The buffer and how many of its vertices are in use.
    mesh: LineMesh,
    /// How many vertices the buffer holds.
    capacity: u32,
    /// Where each mesh's vertices are in the buffer: the first and how many. A changed
    /// mesh's edges are written over its old ones, or after the last when it has more.
    slots: Vec<(u32, u32)>,
}

/// A vertex or instance buffer and the runs of it that share a texture or model.
type Batches = (wgpu::Buffer, Vec<(String, Range<u32>)>);

/// A prop in view that has see-through meshes: where it is, its model, and its place in
/// the frame's instance buffer.
struct PropInView {
    center: Vec3,
    model: String,
    instance: u32,
}

/// A see-through face or prop, while they are put in order.
enum SortedItem<'a> {
    Face(&'a TranslucentFace),
    Prop(&'a PropInView),
}

/// The numbers, among the scene's meshes, of the meshes of each kind a camera view asks
/// for on every frame. A city has tens of thousands of meshes, and looking through all of
/// them for the few hundred of one kind, several times a frame, took milliseconds.
#[derive(Default)]
struct MeshLists {
    /// The geometry generation the lists were made from.
    generation: u64,
    /// The selection generation `selected` and `selected_faces` were made from.
    selection: u64,
    /// Meshes that show a model, each with what a frame needs of it, in mesh order.
    props: Vec<PropRow>,
    /// The keys of the models the props show, each once; [`PropRow::model`] counts in it.
    models: Vec<String>,
    /// Where each model's key is in `models`.
    model_numbers: HashMap<String, u32>,
    /// Point entities shown as an editor icon.
    icons: Vec<u32>,
    /// Point entities the game draws as a sprite.
    game_sprites: Vec<u32>,
    /// Entities that show text.
    texts: Vec<u32>,
    /// The geometry generation in which a mesh that shows text last changed or the
    /// lists were last made anew, which is what the letters kept in
    /// [`Renderer3D::text_cache`] were built from.
    texts_generation: u64,
    /// Meshes that belong to nothing, such as a leak line.
    ownerless: Vec<u32>,
    /// Selected meshes.
    selected: Vec<u32>,
    /// The faces picked with the texture tool, as meshes of their own.
    selected_faces: Arc<Vec<WireMesh>>,
    /// The meshes `selected_faces` were taken from.
    face_meshes: Vec<u32>,
}

impl MeshLists {
    /// The most meshes an edit can change for the lists to follow it mesh by mesh. Each
    /// one moves the rows after it in the lists, so past this many, making the lists anew,
    /// which looks at every mesh of the map once, is no slower.
    const FEW: usize = 32;

    /// Lists that match no scene, so the first frame makes them.
    fn unmade() -> Self {
        Self {
            generation: u64::MAX,
            selection: u64::MAX,
            ..Self::default()
        }
    }

    /// Makes the lists by kind from every mesh of `scene`.
    fn remake(&mut self, scene: &Scene) {
        self.props.clear();
        self.models.clear();
        self.model_numbers.clear();
        for list in [&mut self.icons, &mut self.game_sprites, &mut self.texts, &mut self.ownerless] {
            list.clear();
        }
        for (index, mesh) in scene.meshes.iter().enumerate() {
            self.place(index as u32, mesh);
        }
        self.texts_generation = scene.geometry_generation;
    }

    /// Looks at mesh `index` of `scene` again after an edit changed it: takes it out of
    /// the lists by kind and puts it where it belongs now.
    fn refresh(&mut self, scene: &Scene, index: usize) {
        let number = index as u32;
        if let Ok(at) = self.props.binary_search_by_key(&number, |row| row.mesh) {
            self.props.remove(at);
        }
        for list in [&mut self.icons, &mut self.game_sprites, &mut self.ownerless] {
            if let Ok(at) = list.binary_search(&number) {
                list.remove(at);
            }
        }
        let mut text = false;
        if let Ok(at) = self.texts.binary_search(&number) {
            self.texts.remove(at);
            text = true;
        }
        if let Some(mesh) = scene.meshes.get(index) {
            text |= mesh.text.is_some();
            self.place(number, mesh);
        }
        if text {
            self.texts_generation = scene.geometry_generation;
        }
    }

    /// Puts mesh number `index` into every list by kind it belongs in, keeping each in
    /// mesh order.
    fn place(&mut self, index: u32, mesh: &WireMesh) {
        let insert = |list: &mut Vec<u32>| {
            if let Err(at) = list.binary_search(&index) {
                list.insert(at, index);
            }
        };
        if let Some(instance) = &mesh.model {
            let model = match self.model_numbers.get(&instance.key) {
                Some(model) => *model,
                None => {
                    let model = self.models.len() as u32;
                    self.models.push(instance.key.clone());
                    self.model_numbers.insert(instance.key.clone(), model);
                    model
                }
            };
            if let Err(at) = self.props.binary_search_by_key(&index, |row| row.mesh) {
                let row = PropRow {
                    mesh: index,
                    model,
                    helper: instance.helper,
                    instanced: mesh.instanced,
                    fade_max: instance.fade_max,
                    min: mesh.bounds.min.as_vec3(),
                    max: mesh.bounds.max.as_vec3(),
                    center: mesh.bounds.center(),
                    origin: instance.transform.w_axis.truncate().as_vec3(),
                    transform: instance.transform.as_mat4().to_cols_array(),
                };
                self.props.insert(at, row);
            }
        }
        match &mesh.sprite {
            Some(sprite) if sprite.game.is_some() => insert(&mut self.game_sprites),
            Some(_) => insert(&mut self.icons),
            None => {}
        }
        if mesh.text.is_some() {
            insert(&mut self.texts);
        }
        if mesh.owner.is_none() {
            insert(&mut self.ownerless);
        }
    }
}

/// What a frame needs of one prop to decide whether to draw it and where, side by side
/// in memory. Reading it from the scene's meshes instead took a visit to each prop's
/// mesh, far apart in memory, for thousands of props a frame.
struct PropRow {
    /// The prop's mesh, by its number among the scene's meshes.
    mesh: u32,
    /// The prop's model, by its number in [`MeshLists::models`].
    model: u32,
    /// An editor model rather than the entity's own.
    helper: bool,
    /// Part of what an instance places.
    instanced: bool,
    fade_max: f32,
    /// The box around the prop where the map has it.
    min: Vec3,
    max: Vec3,
    center: DVec3,
    /// Where the map has the prop's origin.
    origin: Vec3,
    /// The model's place in the world, as the instance buffer takes it.
    transform: [f32; 16],
}

/// The meshes of `scene` that `list` numbers. A number past the scene's last mesh, as a
/// list made for another scene would hold, names nothing.
fn listed<'a>(scene: &'a Scene, list: &'a [u32]) -> impl Iterator<Item = &'a WireMesh> + 'a {
    list.iter().filter_map(|index| scene.meshes.get(*index as usize))
}

/// One step of drawing what is see-through.
enum TranslucentDraw {
    /// A run of faces that share a texture, as a range of [`Translucent::faces`].
    Faces(String, Range<u32>),
    /// A run of the map's own faces that share a texture, as a range of
    /// [`StaticFaces::translucent_buffer`].
    Uploaded(String, Range<u32>),
    /// A run of the map's own small faces that share a texture, as a range of
    /// [`Translucent::indices`]. The faces follow each other in the drawing order but
    /// lie anywhere in the buffer, which is why they are drawn through a list.
    Listed(String, Range<u32>),
    /// The see-through meshes of one prop: its model, and its place in the frame's
    /// instance buffer.
    Prop(String, u32),
}

/// Everything see-through in view, in drawing order: farthest first.
struct Translucent {
    /// The faces' vertices, when any face is in view.
    faces: Option<wgpu::Buffer>,
    /// The vertices of the map's own small faces in view, in drawing order, as their
    /// numbers in [`StaticFaces::translucent_buffer`].
    indices: Option<wgpu::Buffer>,
    draws: Vec<TranslucentDraw>,
}

/// The most vertices a see-through face of the map can have to be drawn through the
/// frame's list, where faces of one texture that follow each other become one draw: a
/// street's cables, clip brushes and decals are thousands of such faces. A larger one,
/// such as a blended displacement, is drawn straight from the buffer, so its vertices
/// are not listed again every frame.
const LISTED_FACE_VERTICES: usize = 96;

/// The see-through faces of one chunk of the map, as a run of
/// [`StaticFaces::translucent`].
struct TranslucentCell {
    cell: [i32; 3],
    /// The box around the faces themselves. It can reach outside the chunk's own box,
    /// which is the box around the meshes: an overlay's picture spreads over the wall
    /// beyond the mesh it belongs to.
    min: Vec3,
    max: Vec3,
    faces: Range<usize>,
    /// Whether each face lies inside the box occlusion culling asks about for the
    /// chunk. Only those are hidden when the chunk is.
    enclosed: Vec<bool>,
}

/// How much of the margin occlusion culling grows a chunk's box by a see-through face may
/// use and still count as inside the box that was asked about.
const ENCLOSED_MARGIN: f32 = occlusion::MARGIN - 0.5;

/// The see-through faces of `cells` in one list, chunk after chunk, and where each
/// chunk's are in it.
fn gather_translucent(cells: &HashMap<[i32; 3], CellFaces>) -> (Vec<TranslucentFace>, Vec<TranslucentCell>) {
    let mut faces = Vec::new();
    let mut runs = Vec::new();
    for (cell, held) in cells.iter().filter(|(_, held)| !held.translucent.is_empty()) {
        let start = faces.len();
        faces.extend(held.translucent.iter().cloned());
        let (low, high) = (held.min - ENCLOSED_MARGIN, held.max + ENCLOSED_MARGIN);
        let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        let mut enclosed = Vec::with_capacity(held.translucent.len());
        for face in &held.translucent {
            min = min.min(face.min);
            max = max.max(face.max);
            enclosed.push(face.min.cmpge(low).all() && face.max.cmple(high).all());
        }
        runs.push(TranslucentCell {
            cell: *cell,
            min,
            max,
            faces: start..faces.len(),
            enclosed,
        });
    }
    (faces, runs)
}

/// Lines in vertex buffers. A map with many instances or props can have more line
/// vertices than the device allows in one buffer, so they are spread over as many
/// buffers as it takes: each holds `per_part` vertices (the last one may hold fewer),
/// and `count` of them, counted across all the buffers, are in use.
struct LineMesh {
    parts: Vec<wgpu::Buffer>,
    per_part: u32,
    count: u32,
}

impl LineMesh {
    /// Empty vertex buffers with room for `capacity` line vertices, none of them larger
    /// than the device allows.
    fn with_capacity(device: &wgpu::Device, label: &str, capacity: u32) -> Self {
        let per_part = line_vertices_per_buffer(device);
        let capacity = capacity.max(2);
        let parts = (0..capacity.div_ceil(per_part))
            .map(|part| {
                let vertices = (capacity - part * per_part).min(per_part);
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: u64::from(vertices) * LINE_VERTEX_SIZE,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        Self {
            parts,
            per_part,
            count: 0,
        }
    }

    /// Writes `vertices` from vertex `start` on, splitting them where they cross from
    /// one buffer into the next.
    fn write(&self, queue: &wgpu::Queue, start: u32, vertices: &[LineVertex]) {
        for (part, offset, range) in line_spans(start, vertices.len(), self.per_part) {
            queue.write_buffer(
                &self.parts[part],
                u64::from(offset) * LINE_VERTEX_SIZE,
                bytemuck::cast_slice(&vertices[range]),
            );
        }
    }

    /// Draws the vertices in use, one buffer after another, with whatever pipeline and
    /// bind groups the pass has set.
    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let mut left = self.count;
        for part in &self.parts {
            if left == 0 {
                break;
            }
            let vertices = left.min(self.per_part);
            pass.set_vertex_buffer(0, part.slice(..u64::from(vertices) * LINE_VERTEX_SIZE));
            pass.draw(0..vertices, 0..1);
            left -= vertices;
        }
    }
}

/// Where `len` vertices written from vertex `start` land when each buffer holds
/// `per_part`: for each buffer touched, its index, the first vertex written in it, and
/// the range of the written vertices that goes there.
fn line_spans(start: u32, len: usize, per_part: u32) -> Vec<(usize, u32, Range<usize>)> {
    let mut spans = Vec::new();
    let mut at = start;
    let mut done = 0;
    while done < len {
        let offset = at % per_part;
        let take = ((per_part - offset) as usize).min(len - done);
        spans.push(((at / per_part) as usize, offset, done..done + take));
        at += take as u32;
        done += take;
    }
    spans
}

/// How many line vertices fit in one vertex buffer on this device, kept even so that the
/// two ends of a line are never split between buffers.
fn line_vertices_per_buffer(device: &wgpu::Device) -> u32 {
    let most = device.limits().max_buffer_size / LINE_VERTEX_SIZE;
    (most.min(u64::from(u32::MAX)) as u32 & !1).max(2)
}

/// One model's own edges on the GPU, two line vertices per edge, with the address of the
/// model they were made from.
struct ModelWireEdges {
    address: usize,
    /// The box around the edges, as its lowest and highest corners.
    bounds: (Vec3, Vec3),
    vertices: wgpu::Buffer,
    count: u32,
}

/// Prop model wireframes ready to draw: one placement per prop, and for each model the
/// range of placements that draw its edges.
struct WireBatch {
    instances: wgpu::Buffer,
    draws: Vec<(String, Range<u32>)>,
}

/// Wireframes kept with the [`ModelWires`] key they were built from; `None` inside when
/// there were none to draw.
type KeyedWires = Option<(u64, Option<WireBatch>)>;

/// The vertex buffer layouts of prop model wireframes: model-space line vertices, then
/// one placement per prop.
fn model_line_buffer_layouts() -> [wgpu::VertexBufferLayout<'static>; 2] {
    [
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<[f32; 3]>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &MODEL_LINE_ATTRIBUTES,
        },
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ModelInstanceData>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRIBUTES,
        },
    ]
}

/// An image a viewport is drawn into, with its own camera matrix.
struct Target {
    size: [u32; 2],
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    /// The colour image seen without the sRGB curve, for sprites that blend in gamma
    /// space; `None` for 2D views and where the graphics card cannot view it so.
    gamma_view: Option<wgpu::TextureView>,
    depth: Option<wgpu::Texture>,
    depth_view: Option<wgpu::TextureView>,
    uniform_buffer: wgpu::Buffer,
    uniform_group: wgpu::BindGroup,
    /// The camera matrix the 3D skybox is drawn with, seen from the sky camera.
    skybox_uniform_buffer: wgpu::Buffer,
    skybox_uniform_group: wgpu::BindGroup,
}

/// What a camera slot's latest draw saw.
struct Seen3D {
    /// What occlusion culling knew to be hidden when the slot was drawn.
    hidden: Arc<HashSet<occlusion::Occludee>>,
    /// The geometry generation of the scene drawn.
    generation: u64,
    /// Stands for all of the above, so a draw that saw the same has the same.
    stamp: u64,
}

/// A 256-unit cell of the world and the box around the brushes and point entities whose
/// centres fall in it.
type BrushCell = ([i32; 3], Vec3, Vec3);

/// Draw counts from the latest camera frame, to show what culling saves.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderStats {
    pub chunks: usize,
    pub chunks_drawn: usize,
    pub triangles_drawn: usize,
    pub models: usize,
    pub models_drawn: usize,
    /// Chunks in view that occlusion culling left out.
    pub chunks_occluded: usize,
    /// Props in view that occlusion culling left out.
    pub models_occluded: usize,
    /// Boxes occlusion culling asked the graphics card about.
    pub occlusion_asked: usize,
    /// Boxes it could not ask about, the farthest, which count as showing.
    pub occlusion_unasked: usize,
}

/// A material loaded on a worker thread, by its key: its texture ready to upload and what
/// the material is, or `None` when it has no texture that can be read; then the textures
/// its shine reads.
type Loaded = (String, Option<(Mips, MaterialFacts)>, GlossMaps);

/// The materials of one request arriving from the loading threads, one at a time.
type Incoming = mpsc::Receiver<Loaded>;

/// Renders the camera viewport and the three 2D viewports with wgpu.
pub struct Renderer3D {
    device: wgpu::Device,
    queue: wgpu::Queue,
    face_pipeline: FacePipelines,
    overdraw_pipeline: FacePipelines,
    /// Draws the map's sky faces into the depth buffer only, over the 3D skybox.
    sky_mask_pipeline: wgpu::RenderPipeline,
    translucent_pipeline: FacePipelines,
    model_pipeline: ModelPipelines,
    translucent_model_pipeline: ModelPipelines,
    /// The pass that adds the light of [`EmissiveBlend`] materials to props.
    emissive: emissive::EmissivePass,
    /// Draws props with `VolumeClouds` materials.
    clouds: clouds::CloudsPass,
    /// Whether the view being drawn shows that light: all do but a lighting preview with
    /// self-illumination turned off.
    shows_emissive: bool,
    /// [`ViewFilter::one_sided_props`] of the view being drawn.
    one_sided_props: bool,
    sprite_pipelines: sprites::SpritePipelines,
    /// The 2D skybox behind the 3D camera views.
    sky: sky::SkyBackground,
    /// The 3D skybox's faces, drawn behind the map from the sky camera.
    skybox: Option<skybox3d::SkyboxFaces>,
    /// When the renderer was made, which animated sprites count their time from.
    started: Instant,
    /// Whether a loaded material scrolls or plays an animation, so the 3D views keep
    /// drawing. Water does not count: only a view with some of it in sight keeps drawing
    /// for it.
    materials_animating: bool,
    water: water::WaterPipelines,
    /// Each camera slot's pictures for its water, made when it first shows some.
    water_targets: [Option<water::WaterTarget>; 4],
    /// Which slots drew sprites that change over time in their latest draw.
    animating: [bool; 4],
    /// The queries occlusion culling asks the graphics card, shared by every slot.
    occlusion_queries: occlusion::Queries,
    /// What each slot's view is known to hide.
    occlusion: [occlusion::SlotOcclusion; 4],
    /// What each camera slot's latest draw saw, for the 2D views to show only that.
    seen: [Option<Seen3D>; 4],
    /// Whether each camera slot has been shown since [`Self::seen_mask`] last asked. A
    /// slot that is not being shown learns nothing new about what is hidden.
    seen_fresh: [Cell<bool>; 4],
    /// The box around the brushes and point entities of every 256-unit cell, with the
    /// geometry generation they were made from.
    brush_cells: Option<(u64, Vec<BrushCell>)>,
    /// The edges of the meshes the 2D views show while they show only what the camera
    /// sees, with what they were built from.
    seen_edges: Option<(u64, Option<LineMesh>)>,
    /// The running smoke of each `func_smokevolume`, by entity id.
    smoke: HashMap<u32, smoke::SmokeSim>,
    /// Where the smoke volumes are and what stands near them, as last read from the map.
    smoke_setup: Option<smoke::SmokeSetup>,
    /// The time, in seconds since [`Self::started`], the smoke was last run to.
    smoke_time: f64,
    /// What a 3D view without a sky is cleared to, in place of the colour in the options.
    backdrop: Option<Color32>,
    /// The running particle systems and what they are drawn with.
    particles: RefCell<particles::ParticleState>,
    /// The same of maps shown before.
    particles_aside: Vec<particles::ParticleState>,
    /// Changes when the views have to be drawn again for their particles.
    particles_version: u64,
    /// Which of the scene's meshes are props, icons, sprites, text and selected.
    mesh_lists: MeshLists,
    /// The letters of the map's text entities, with the generation its text entities
    /// last changed in, which of them were selected and whether the typeface was loaded.
    /// They do not depend on the camera, and a map can show thousands of letters.
    text_cache: Option<((u64, u64, bool), Arc<Vec<TranslucentFace>>)>,
    /// What can hide a glow from the camera, sorted for sight lines, with the geometry
    /// and model generations it was made from and whether instances' brushes are in it.
    /// It is made when a frame first has a glow in view, as a map without glows never
    /// needs it, and follows edits that change a few meshes without being made anew.
    sight_blockers: RefCell<Option<((u64, u64, bool), Blockers)>>,
    /// Uploaded prop models by model key; `None` when the model could not be loaded.
    gpu_models: HashMap<String, Option<GpuModel>>,
    line_pipeline: wgpu::RenderPipeline,
    /// Draws lines that brushes and props in front of them hide, such as the map border.
    hidden_line_pipeline: wgpu::RenderPipeline,
    flat_line_pipeline: wgpu::RenderPipeline,
    uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    /// [`Self::texture_layout`] with two more textures, for materials that mix four. Kept
    /// apart as every texture of a bind group takes time each time the group is set.
    four_way_layout: wgpu::BindGroupLayout,
    /// What materials without a bump map read as one: a normal straight out of the
    /// surface, with highlights everywhere.
    flat_bump: wgpu::TextureView,
    /// What materials without a gloss mask or a second texture read as one: white.
    plain_mask: wgpu::TextureView,
    sampler: wgpu::Sampler,
    /// Uploaded textures by material key; `None` when the material could not be loaded.
    textures: HashMap<String, Option<GpuTexture>>,
    missing: GpuTexture,
    /// Flat grey stand-in drawn while a material's texture is still loading.
    loading_texture: GpuTexture,
    /// Materials asked for whose textures are not drawn yet: still loading in the
    /// background, or uploaded and waiting in [`Self::arrived`].
    loading: HashSet<String>,
    /// Whether props of the scene drawn last still wait for their models, which keeps the
    /// lighting preview from working out light that is wrong as soon as they arrive.
    awaiting_models: bool,
    /// The requests whose materials are still arriving.
    incoming: Vec<Incoming>,
    /// Textures uploaded but not drawn yet. They are swapped in together a few times a
    /// second, so the cached map faces are not rebuilt every frame while textures stream in.
    arrived: Vec<(String, Option<GpuTexture>)>,
    /// When arrived textures were last swapped in, and how long to wait before the next.
    last_swap: Instant,
    swap_interval: Duration,
    /// Materials whose textures were swapped in since the cached map faces were built.
    stale: HashSet<String>,
    /// Whether the graphics card samples DXT blocks, so textures can stay compressed.
    blocks: bool,
    /// Counts texture uploads, so cached viewport images know when to redraw.
    textures_version: u64,
    /// What each slot's image was last drawn from; an unchanged signature means the image
    /// can be shown again without drawing.
    signatures: [Option<u64>; 4],
    /// Which slots reused their image in their latest draw.
    pub reused: [bool; 4],
    /// Every face, cached until the geometry changes.
    faces: Option<StaticFaces>,
    /// How many times cached face chunks have been made, all of them or some: each
    /// making takes the next count, which [`StaticFaces`] keeps with what it made.
    face_stamp: Cell<u64>,
    /// Every edge, cached until the geometry changes; shared by the 2D views.
    edges: Option<EdgeCache>,
    /// Every edge but the selection's, for while a drag shows the selection elsewhere;
    /// keyed by the geometry and selection generations it was built from.
    drag_edges: Option<((u64, u64), Option<LineMesh>)>,
    /// The chunks of [`Self::faces`] that hold selected brushes, rebuilt without them,
    /// for while a drag shows the selection elsewhere.
    drag_faces: Option<DragFaces>,
    /// The selection's tinted faces, kept while the camera moves around it.
    selection_faces: Option<SelectionFaces>,
    /// The selection's outline where a drag has taken it, kept while the views move;
    /// shared by the camera and the 2D views. Keyed by [`selection_key`].
    selection_edges: Option<(u64, Option<LineMesh>)>,
    /// The selection's outline in the 3D view, drawn in the 3D selection colours: one
    /// for views that box everything selected, and one for the textured views that show
    /// editor helpers, where selected icons and text glow instead and get no box. Both are
    /// kept so two 3D views of different kinds do not rebuild it for each other.
    selection_edges_3d: [Option<(u64, Option<LineMesh>)>; 2],
    /// Draws prop model wireframes: each model's edges once per placement.
    model_line_pipeline: wgpu::RenderPipeline,
    /// Every prop model's own edges uploaded for the 2D views, by model key.
    model_wire_edges: HashMap<String, ModelWireEdges>,
    /// The 2D views' prop model wireframes: the models where they stand, and the dragged
    /// ones where the drag puts them, each keyed by the [`ModelWires`] key it was built
    /// from.
    model_wires: (KeyedWires, KeyedWires),
    wire_layer_pipelines: wire_layer::WireLayerPipelines,
    /// Each 2D view's image of the prop model wireframes that stand still.
    wire_layers: [Option<wire_layer::WireLayer>; 4],
    /// The pipelines of the glow around selected props.
    glow: glow::GlowPipelines,
    /// Each viewport slot's mask for the glow, made when a prop is first selected there.
    glow_targets: [Option<glow::GlowTarget>; 4],
    /// The geometry generation whose materials have been loaded.
    textures_checked: u64,
    /// One image per viewport slot.
    targets: [Option<Target>; 4],
    pub stats: RenderStats,
    /// The lighting preview's lights, shadow maps and pipelines, made when first used.
    lit: Option<lit::LitState>,
    /// The texture lights materials glow with in the lighting preview.
    texture_lights: Arc<TextureLights>,
}

/// Work sent to the graphics card, as [`Renderer3D::sent_work`] gives it.
pub struct SentWork {
    device: wgpu::Device,
    done: Arc<AtomicBool>,
}

impl SentWork {
    /// Waits until the graphics card has done the work, until `deadline` at the latest.
    /// Returns whether it is done. A game drawing at the same time can keep the card busy
    /// for seconds.
    pub fn wait(&self, deadline: Instant) -> bool {
        loop {
            let _ = self.device.poll(wgpu::Maintain::Poll);
            if self.done.load(Ordering::Acquire) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(SENT_WORK_POLL);
        }
    }
}

impl Renderer3D {
    /// `gamma_view` says whether the graphics card can view an image without its sRGB
    /// curve, which sprites that blend in gamma space need.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, gamma_view: bool) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mallet viewport shader"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("render3d.wgsl"),
                    include_str!("render3d/self_illum.wgsl"),
                    include_str!("render3d/four_way.wgsl"),
                    include_str!("render3d/bump.wgsl"),
                    include_str!("render3d/seamless.wgsl"),
                    include_str!("render3d/face_grid.wgsl")
                )
                .into(),
            ),
        });
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_entries = [
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            gloss_texture_entry(3),
            gloss_texture_entry(4),
            gloss_texture_entry(5),
            gloss_texture_entry(6),
            gloss_texture_entry(7),
            gloss_texture_entry(8),
        ];
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet texture"),
            entries: &texture_entries[..MATERIAL_BINDINGS],
        });
        let four_way_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet four textures"),
            entries: &texture_entries,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mallet sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let face_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet faces"),
            bind_group_layouts: &[&uniform_layout, &texture_layout],
            push_constant_ranges: &[],
        });
        let four_way_face_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet faces with four textures"),
            bind_group_layouts: &[&uniform_layout, &four_way_layout],
            push_constant_ranges: &[],
        });
        let line_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet lines"),
            bind_group_layouts: &[&uniform_layout],
            push_constant_ranges: &[],
        });
        let line_attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4];
        let face_buffer = face_buffer_layout();
        let line_buffer = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<LineVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &line_attributes,
        };
        let model_buffers = model_buffer_layouts();
        let faces = |depth, layout: &wgpu::PipelineLayout, vertex: &str, fragment: &str| {
            let topology = wgpu::PrimitiveTopology::TriangleList;
            let buffers = [face_buffer.clone()];
            pipeline(
                device,
                layout,
                &shader,
                (vertex, fragment),
                &buffers,
                topology,
                depth,
                true,
            )
        };
        let lines = |depth| {
            let topology = wgpu::PrimitiveTopology::LineList;
            let buffers = [line_buffer.clone()];
            pipeline(
                device,
                &line_layout,
                &shader,
                ("vs_line", "fs_line"),
                &buffers,
                topology,
                depth,
                false,
            )
        };
        let models = |depth| {
            ModelPipelines::new(device, &face_layout, &shader, ("vs_model", "fs_face"), &model_buffers, depth)
        };
        let model_pipeline = models(Depth::Test);
        let translucent_model_pipeline = models(Depth::Translucent);
        let both = |depth| {
            FacePipelines {
                plain: faces(depth, &face_layout, "vs_face", "fs_face"),
                four_way: faces(depth, &four_way_face_layout, "vs_face", "fs_face_four_way"),
                seamless: faces(depth, &face_layout, "vs_face_seamless", "fs_face_seamless"),
                four_way_seamless: faces(
                    depth,
                    &four_way_face_layout,
                    "vs_face_seamless",
                    "fs_face_four_way_seamless",
                ),
            }
        };
        let face_pipeline = both(Depth::Test);
        let overdraw_pipeline = both(Depth::Overdraw);
        let sky_mask_pipeline = faces(Depth::Mask, &face_layout, "vs_face", "fs_face");
        let translucent_pipeline = both(Depth::Translucent);
        let line_pipeline = lines(Depth::Ignore);
        let hidden_line_pipeline = lines(Depth::Translucent);
        let flat_line_pipeline = lines(Depth::None);
        let model_line_pipeline = pipeline(
            device,
            &line_layout,
            &shader,
            ("vs_model_line", "fs_line"),
            &model_line_buffer_layouts(),
            wgpu::PrimitiveTopology::LineList,
            Depth::None,
            false,
        );
        let sprite_pipelines = sprites::SpritePipelines::new(device, &face_layout, &shader, gamma_view);
        let sky = sky::SkyBackground::new(device, queue, &uniform_layout);
        let glow = glow::GlowPipelines::new(device, &face_layout, &shader);

        let flat_bump = texture_view(device, queue, &flat(FLAT_BUMP, 1), false);
        let plain_mask = texture_view(device, queue, &flat(Color32::WHITE, 1), false);
        let emissive = emissive::EmissivePass::new(device, &uniform_layout);
        let clouds = clouds::CloudsPass::new(device, &uniform_layout, &emissive.layout);
        let binding = MaterialBinding {
            emissive_layout: &emissive.layout,
            layout: &texture_layout,
            four_way_layout: &four_way_layout,
            sampler: &sampler,
            flat_bump: &flat_bump,
            plain_mask: &plain_mask,
        };
        let upload = |mips: Mips, facts| upload(device, queue, &binding, (&mips, &GlossMaps::default()), facts, None);
        let missing = upload(checkerboard(), MaterialFacts::opaque());
        let white = upload(
            flat(Color32::WHITE, 1),
            MaterialFacts {
                unlit: true,
                ..MaterialFacts::opaque()
            },
        );
        let loading_texture = upload(
            flat(Color32::from_gray(90), MISSING_TEXTURE_SIZE as u32),
            MaterialFacts::opaque(),
        );
        Self {
            device: device.clone(),
            queue: queue.clone(),
            face_pipeline,
            overdraw_pipeline,
            sky_mask_pipeline,
            translucent_pipeline,
            model_pipeline,
            translucent_model_pipeline,
            emissive,
            clouds,
            shows_emissive: true,
            one_sided_props: true,
            sprite_pipelines,
            sky,
            skybox: None,
            started: Instant::now(),
            materials_animating: false,
            water: water::WaterPipelines::new(device, &texture_layout),
            water_targets: Default::default(),
            animating: [false; 4],
            occlusion_queries: occlusion::Queries::new(device, &uniform_layout),
            occlusion: Default::default(),
            seen: Default::default(),
            seen_fresh: Default::default(),
            brush_cells: None,
            seen_edges: None,
            smoke: HashMap::new(),
            smoke_setup: None,
            smoke_time: 0.0,
            backdrop: None,
            particles: RefCell::default(),
            particles_aside: Vec::new(),
            particles_version: 0,
            mesh_lists: MeshLists::unmade(),
            text_cache: None,
            sight_blockers: RefCell::new(None),
            gpu_models: HashMap::new(),
            line_pipeline,
            hidden_line_pipeline,
            flat_line_pipeline,
            model_line_pipeline,
            model_wire_edges: HashMap::new(),
            uniform_layout,
            texture_layout,
            four_way_layout,
            sampler,
            flat_bump,
            plain_mask,
            textures: HashMap::from([(WHITE_KEY.to_owned(), Some(white))]),
            missing,
            loading_texture,
            loading: HashSet::new(),
            awaiting_models: false,
            incoming: Vec::new(),
            arrived: Vec::new(),
            last_swap: Instant::now(),
            swap_interval: SWAP_INTERVAL,
            stale: HashSet::new(),
            blocks: device.features().contains(wgpu::Features::TEXTURE_COMPRESSION_BC),
            textures_version: 0,
            signatures: [None; 4],
            reused: [false; 4],
            faces: None,
            face_stamp: Cell::new(0),
            edges: None,
            drag_edges: None,
            drag_faces: None,
            selection_faces: None,
            selection_edges: None,
            model_wires: (None, None),
            wire_layer_pipelines: wire_layer::WireLayerPipelines::new(device),
            wire_layers: [None, None, None, None],
            selection_edges_3d: [None, None],
            glow,
            glow_targets: [None, None, None, None],
            textures_checked: 0,
            targets: [None, None, None, None],
            stats: RenderStats::default(),
            lit: None,
            texture_lights: Arc::new(TextureLights::new()),
        }
    }

    /// Clears 3D views to `color`, for pictures of single things.
    pub fn set_backdrop(&mut self, color: Color32) {
        self.backdrop = Some(color);
    }

    /// Forgets every uploaded texture, for example after the game folder changed, and the
    /// lighting preview's skybox, projected textures and shadow maps with them.
    pub fn clear_textures(&mut self) {
        self.textures
            .retain(|key, _| key == WHITE_KEY || key == world_text::TEXTURE_KEY);
        self.lit = None;
        self.gpu_models.clear();
        self.loading.clear();
        self.incoming.clear();
        self.arrived.clear();
        self.stale.clear();
        self.faces = None;
        self.textures_checked = 0;
        self.textures_version += 1;
        self.forget_particles();
    }

    /// How many materials, and skyboxes and projected textures of the lighting preview,
    /// are still loading in the background.
    pub fn textures_loading(&self) -> usize {
        self.loading.len()
            + self.lit.as_ref().map_or(0, lit::LitState::loading)
            + usize::from(self.sky.loading())
            + self.particles_loading()
    }

    /// Waits for every background texture load and uploads the results, so a screenshot
    /// shows real textures instead of loading placeholders. Textures that take past
    /// `deadline` stay loading. Does not wait for bounced light, which
    /// [`Self::wait_for_lighting`] does.
    pub fn finish_loading(&mut self, deadline: Instant) {
        let mut waiting = 0;
        for batch in std::mem::take(&mut self.incoming) {
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let received = if left.is_zero() {
                    Err(mpsc::RecvTimeoutError::Timeout)
                } else {
                    batch.recv_timeout(left)
                };
                let loaded = match received {
                    Ok(loaded) => loaded,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        self.incoming.push(batch);
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                waiting += self.upload_loaded(loaded);
                if waiting >= UPLOAD_BYTES_PER_FRAME {
                    waiting = 0;
                    self.queue.submit([]);
                    let _ = self.device.poll(wgpu::Maintain::Poll);
                }
            }
        }
        self.swap_in();
        self.poll_particles(Some(deadline));
        let left = || deadline.saturating_duration_since(Instant::now());
        self.sky.poll(&self.device, &self.queue, left());
        if let Some(lit) = &mut self.lit {
            lit.poll(&self.device, &self.queue, left());
        }
    }

    /// Whether the lighting preview still has work to do a little each frame: small
    /// shadow maps to draw or luxels to bake.
    pub fn lighting_pending(&self) -> bool {
        self.lit.as_ref().is_some_and(lit::LitState::pending)
    }

    /// Whether a 3D view drawn as `style` still changes by itself: its textures are
    /// loading, or its light is being worked out.
    pub fn unfinished(&self, style: CameraStyle) -> bool {
        let light = || self.lit.as_ref().is_some_and(|lit| lit.loading() > 0 || lit.pending());
        match style {
            CameraStyle::Wireframe => false,
            CameraStyle::Lit => self.textures_on_their_way() || light(),
            _ => self.textures_on_their_way(),
        }
    }

    /// Whether a texture, the sky or a particle effect is still being loaded.
    fn textures_on_their_way(&self) -> bool {
        !self.loading.is_empty() || self.sky.loading() || self.particles_loading() > 0
    }

    /// Takes in what the lighting preview's worker threads have finished, and returns
    /// whether they are still busy with all that is left to do.
    pub fn lighting_on_workers(&mut self) -> bool {
        let Some(lit) = &mut self.lit else {
            return false;
        };
        if lit.on_workers() {
            lit.poll(&self.device, &self.queue, Duration::ZERO);
        }
        lit.on_workers()
    }

    /// Waits while only worker threads have something left to do for the lighting preview,
    /// until `deadline` at the latest.
    pub fn wait_for_lighting(&mut self, deadline: Instant) {
        while self.lighting_on_workers() && Instant::now() < deadline {
            std::thread::sleep(LIGHTING_POLL);
        }
    }

    /// Changes whenever a draw of camera slot `slot` saw something else than the draw
    /// before it, so what [`Self::seen_mask`] gives may have changed.
    pub fn seen_stamp(&self, slot: usize) -> u64 {
        self.seen.get(slot).and_then(Option::as_ref).map_or(0, |seen| seen.stamp)
    }

    /// Which meshes of `scene` the camera in slot `slot` sees, one answer per mesh: those
    /// in its view that occlusion culling has not found hidden. Brushes and point
    /// entities count by their chunk and their 256-unit cell, props by their cell, so a
    /// mesh near something seen can count as seen too. Selected meshes and meshes that
    /// belong to nothing always count.
    ///
    /// The view is `camera`'s at `size` pixels. What is hidden is taken from the slot's
    /// latest draw, while that was of this scene and the slot has been shown since this
    /// was last asked; it lags the camera by a frame or two, as it does in the 3D view.
    /// Otherwise only the camera's view decides.
    pub fn seen_mask(&self, slot: usize, scene: &Scene, camera: &Camera3D, size: [u32; 2]) -> Vec<bool> {
        let size = [size[0].max(1), size[1].max(1)];
        let planes = frustum_planes(view_projection(camera, size[0] as f32 / size[1] as f32));
        let fresh = self.seen_fresh.get(slot).is_some_and(|fresh| fresh.replace(false));
        let drawn = self
            .seen
            .get(slot)
            .and_then(Option::as_ref)
            .filter(|seen| fresh && seen.generation == scene.geometry_generation);
        let hidden = drawn.map(|seen| &*seen.hidden).filter(|hidden| !hidden.is_empty());
        scene
            .meshes
            .iter()
            .map(|mesh| {
                if mesh.selected || mesh.owner.is_none() {
                    return true;
                }
                let (min, max) = (mesh.bounds.min.as_vec3(), mesh.bounds.max.as_vec3());
                if !box_visible(&planes, min, max) {
                    return false;
                }
                let Some(hidden) = hidden else {
                    return true;
                };
                let cell = occlusion::cell(min, max);
                if mesh.model.is_some() {
                    return !hidden.contains(&occlusion::Occludee::Props(cell));
                }
                !hidden.contains(&occlusion::Occludee::Brushes(cell))
                    && !hidden.contains(&occlusion::Occludee::Chunk(chunk_cell(&mesh.bounds)))
            })
            .collect()
    }

    /// Whether slot `slot` is still waiting to hear what its latest draw hid, so it
    /// should be looked at again soon.
    pub fn occlusion_pending(&self, slot: usize) -> bool {
        self.occlusion.get(slot).is_some_and(occlusion::SlotOcclusion::pending)
    }

    /// Everything sent to the graphics card so far, to wait for, also without the renderer
    /// at hand. Once it is done, the occlusion queries asked are answered, so a
    /// screenshot's next draw knows what is hidden.
    pub fn sent_work(&self) -> SentWork {
        let done = Arc::new(AtomicBool::new(false));
        let finished = Arc::clone(&done);
        self.queue
            .on_submitted_work_done(move || finished.store(true, Ordering::Release));
        SentWork {
            device: self.device.clone(),
            done,
        }
    }

    /// Runs every loaded material's proxies for this moment, so textures scroll, turn
    /// and pulse as in the game, and shows every animated material's current frame.
    fn animate_materials(&mut self) {
        let now = self.started.elapsed().as_secs_f64();
        let mut animating = false;
        for texture in self.textures.values_mut().flatten() {
            let counts = !texture.is_water();
            let moved = texture.facts.motion.as_ref().map(|motion| motion.at(now));
            if let Some(emissive) = &mut texture.emissive {
                animating |= emissive.run(&self.queue, moved.as_ref(), now);
            }
            if let Some(clouds) = &texture.clouds {
                clouds.run(&self.queue, moved.as_ref(), now);
                animating = true;
            }
            if let Some(moved) = moved {
                let mut driven = STILL;
                if let Some(base) = moved.base {
                    driven[..4].copy_from_slice(&[base.matrix[0][0], base.matrix[0][1], base.matrix[1][0], base.matrix[1][1]]);
                    driven[8..10].copy_from_slice(&base.offset);
                }
                if let Some(second) = moved.second {
                    let [across, down] = second.matrix;
                    driven[4..8].copy_from_slice(&[across[0], across[1], down[0], down[1]]);
                    driven[10..12].copy_from_slice(&second.offset);
                }
                driven[12..15].copy_from_slice(&moved.color.unwrap_or([1.0; 3]));
                driven[15] = moved.alpha.unwrap_or(1.0);
                self.queue
                    .write_buffer(&texture.material, MOTION_UNIFORM_OFFSET, bytemuck::cast_slice(&driven));
                if let Some(glow) = moved.glow {
                    self.queue
                        .write_buffer(&texture.material, GLOW_UNIFORM_OFFSET, bytemuck::cast_slice(&glow));
                }
                animating |= counts;
            }
            if texture.frames.len() > 1 {
                let frame = (now * f64::from(texture.facts.frame_rate)) as usize % texture.frames.len();
                texture.bind_group = texture.frames[frame].clone();
                animating |= counts;
            }
        }
        self.materials_animating = animating;
    }

    /// Whether slot `slot` showed sprites or materials that change over time in its
    /// latest draw, so it should be drawn again soon.
    pub fn sprites_animating(&self, slot: usize) -> bool {
        self.animating.get(slot).copied().unwrap_or(false)
    }

    /// What the latest lighting preview frame used, once one has been drawn.
    pub fn lighting_stats(&self) -> Option<LightingStats> {
        self.lit.as_ref().map(|lit| lit.stats)
    }

    /// Makes the materials `lights.rad` lists glow in the lighting preview, when the list
    /// changed.
    fn sync_texture_lights(&mut self, table: &Arc<TextureLights>) {
        if Arc::ptr_eq(&self.texture_lights, table) {
            return;
        }
        self.texture_lights = Arc::clone(table);
        for (key, texture) in &self.textures {
            if let Some(texture) = texture {
                let emissive = table.get(key).map(|light| light.hdr.max(light.ldr));
                self.queue.write_buffer(
                    &texture.material,
                    0,
                    bytemuck::cast_slice(&texture.facts.uniform(emissive)),
                );
            }
        }
        self.textures_version += 1;
    }

    /// Uploads textures the background threads have finished, as many as one frame may
    /// take, without waiting for the rest, and swaps what has arrived into the picture
    /// when that is due.
    fn poll_loading(&mut self) {
        let started = Instant::now();
        let mut sent = 0;
        let mut pending = Vec::new();
        for batch in std::mem::take(&mut self.incoming) {
            let mut open = true;
            while sent < UPLOAD_BYTES_PER_FRAME && started.elapsed() < UPLOAD_TIME_PER_FRAME {
                match batch.try_recv() {
                    Ok(loaded) => sent += self.upload_loaded(loaded),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        open = false;
                        break;
                    }
                }
            }
            if open {
                pending.push(batch);
            }
        }
        self.incoming = pending;
        if self.incoming.is_empty() || self.last_swap.elapsed() >= self.swap_interval {
            self.swap_in();
        }
    }

    /// Sends one loaded material's texture to the graphics card, where it waits in
    /// [`Self::arrived`]. Returns how many bytes that took.
    fn upload_loaded(&mut self, (key, loaded, gloss): Loaded) -> usize {
        let emissive = self.texture_lights.get(&key).map(|light| light.hdr.max(light.ldr));
        let bytes = loaded.as_ref().map_or(0, |(mips, _)| mips.bytes() + gloss.bytes());
        let texture = loaded.and_then(|(mips, facts)| self.upload_guarded((&mips, &gloss), facts, emissive));
        self.arrived.push((key, texture));
        bytes
    }

    /// Uploads a texture, or gives `None` when the graphics card refuses it, as it does
    /// when its memory is full. The material then shows as missing; without the error
    /// scopes wgpu would stop the editor instead.
    fn upload_guarded(
        &self,
        maps: (&Mips, &GlossMaps),
        facts: MaterialFacts,
        emissive: Option<DVec3>,
    ) -> Option<GpuTexture> {
        self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let binding = MaterialBinding {
            emissive_layout: &self.emissive.layout,
            layout: &self.texture_layout,
            four_way_layout: &self.four_way_layout,
            sampler: &self.sampler,
            flat_bump: &self.flat_bump,
            plain_mask: &self.plain_mask,
        };
        let texture = upload(&self.device, &self.queue, &binding, maps, facts, emissive);
        let refused = [self.device.pop_error_scope(), self.device.pop_error_scope()]
            .into_iter()
            .find_map(|scope| ready(scope).flatten());
        match refused {
            Some(error) => {
                crate::debug::log::error("textures", format!("A texture could not be uploaded: {error}"));
                None
            }
            None => Some(texture),
        }
    }

    /// Starts drawing the textures that have arrived. Once nothing is on its way any
    /// more, a material whose load was lost stops counting as loading.
    fn swap_in(&mut self) {
        if !self.arrived.is_empty() {
            for (key, texture) in self.arrived.drain(..) {
                self.loading.remove(&key);
                self.stale.insert(key.clone());
                self.textures.insert(key, texture);
            }
            self.textures_version += 1;
            self.last_swap = Instant::now();
        }
        if self.incoming.is_empty() {
            self.loading.clear();
        }
    }

    /// Draws the scene from the camera into viewport slot `slot`'s image of `size`
    /// pixels. Returns the image's view and whether the image was recreated, so callers
    /// holding a reference to the old one can refresh it.
    ///
    /// Textured: static geometry comes from a cache split into chunks, and chunks outside
    /// the camera's view are skipped. Faces are one-sided, so brushes look solid from
    /// outside and open from inside, as in Hammer. Translucent faces are drawn after the
    /// rest, sorted back to front. The selection is drawn again on top, tinted, at its
    /// live position. Lit: the same, lit by the map's lights with shadows, the skybox,
    /// glows and fog, as `lighting` sets it up. Wireframe: every brush edge in its editor
    /// colour.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        slot: usize,
        style: CameraStyle,
        scene: &Scene,
        overlay: &Overlay,
        camera: &Camera3D,
        size: [u32; 2],
        materials: Option<&mut Materials>,
        models: &ModelCache,
        lighting: LightingInput<'_>,
        filter: ViewFilter,
    ) -> (&wgpu::TextureView, bool) {
        let size = [size[0].max(1), size[1].max(1)];
        self.seen_fresh[slot].set(true);
        self.one_sided_props = filter.one_sided_props;
        let gamma_view = self.sprite_pipelines.gamma_view();
        let recreated = ensure_target(
            &self.device,
            &self.uniform_layout,
            &mut self.targets[slot],
            size,
            true,
            gamma_view,
        );
        self.poll_loading();
        self.poll_particles(None);
        self.awaiting_models = models.loading() > 0 && scene.awaits_models();
        if style != CameraStyle::Wireframe {
            let loader = materials.as_deref().map(Materials::loader);
            self.sky.update(&self.device, &self.queue, scene, loader.as_ref());
        }
        let lit = style == CameraStyle::Lit;
        self.shows_emissive = !lit || lighting.options.self_illum;
        let tone = if lit {
            let filmic = lighting.options.tonemap == crate::lighting::Tonemap::Filmic;
            [lighting.options.exposure_scale() as f32, f32::from(u8::from(filmic))]
        } else {
            PLAIN_TONE
        };
        let textured = style != CameraStyle::Wireframe;
        let shade = if style == CameraStyle::Shaded {
            f32::from(filter.shade.min(100)) / 100.0
        } else {
            0.0
        };
        if lit {
            self.sync_texture_lights(lighting.texture_lights);
            let state = self.lit.get_or_insert_with(|| {
                lit::LitState::new(
                    &self.device,
                    &self.queue,
                    &self.uniform_layout,
                    [&self.texture_layout, &self.four_way_layout],
                )
            });
            state.poll(&self.device, &self.queue, Duration::ZERO);
        }
        let lit_fingerprint = self
            .lit
            .as_ref()
            .filter(|_| lit)
            .map(|state| state.fingerprint(scene, lighting));
        let culling = textured && filter.occlusion;
        if culling {
            self.occlusion[slot].poll(&self.device);
        } else {
            self.occlusion[slot].reset();
        }
        let mut look = view_style::current();
        look.background = self.backdrop.unwrap_or(look.background);
        let signature = signature(|hasher| {
            (slot, style, size, filter).hash(hasher);
            self.occlusion[slot].version().hash(hasher);
            look.hash(hasher);
            (
                scene.geometry_generation,
                scene.selection_generation,
                (self.textures_version, self.particles_version),
                self.sky.version(),
                lit_fingerprint,
            )
                .hash(hasher);
            for value in [
                camera.position.x,
                camera.position.y,
                camera.position.z,
                camera.yaw,
                camera.pitch,
                camera.fov,
                camera.far,
            ] {
                value.to_bits().hash(hasher);
            }
            format!("{overlay:?}").hash(hasher);
            if self.animating[slot] {
                ((self.started.elapsed().as_secs_f64() * sprites::ANIMATION_RATE) as u64).hash(hasher);
            }
        });
        self.reused[slot] = !recreated && self.signatures[slot] == Some(signature);
        if self.reused[slot] {
            return (&self.targets[slot].as_ref().expect("target exists").color_view, false);
        }
        self.signatures[slot] = Some(signature);
        let loader = materials.as_deref().map(Materials::loader);
        self.update_mesh_lists(scene);
        if textured {
            self.load_ghost_texture(overlay, loader.as_ref());
            self.load_ghost_model(overlay, models, loader.as_ref());
            if self.textures_checked != scene.geometry_generation {
                let changed = changed_meshes(scene, self.textures_checked).map(|(meshes, _)| meshes);
                self.upload_models(scene, models);
                self.load_textures(scene, materials, models, changed.as_deref());
                self.load_typeface(scene);
                self.textures_checked = scene.geometry_generation;
            }
            self.load_sprite_frames(scene, loader.as_ref());
            self.animate_materials();
            self.update_smoke(scene, overlay, self.started.elapsed().as_secs_f64());
            self.update_particles(scene, filter.particles, loader.as_ref());
            self.refresh_stale_faces(scene);
            if self
                .faces
                .as_ref()
                .is_none_or(|faces| faces.generation != scene.geometry_generation)
            {
                self.update_static_faces(scene);
            }
            self.update_drag_faces(scene, overlay);
            if filter.skybox_3d {
                self.update_skybox_faces(scene);
            }
        } else {
            self.update_edges(scene, overlay);
        }
        let texts = if textured && filter.helpers {
            self.text_faces(scene, overlay)
        } else {
            Arc::default()
        };
        let own_shapes = textured && filter.helpers;
        self.update_selection_edges_3d(scene, overlay, &look, own_shapes);
        if culling && filter.brush_cells {
            self.update_brush_cells(scene);
        }
        if textured {
            self.ensure_glow_target(slot, size);
            self.update_selection_faces(scene, overlay, look.selection);
        } else {
            self.selection_faces = None;
        }
        let selection = self.selection_faces.as_ref();
        let tinted = selection.map(|selection| &selection.opaque);
        let selection_edges = self.selection_edges_3d[usize::from(own_shapes)]
            .as_ref()
            .and_then(|(_, mesh)| mesh.as_ref());
        let selected_faces = Arc::clone(&self.mesh_lists.selected_faces);
        // Faces picked with the texture tool get a lighter tint, so the texture being
        // lined up stays easy to see.
        let face_tinted = (textured && !selected_faces.is_empty() && !overlay.hide_face_mask)
            .then(|| self.face_mesh(selected_faces.iter(), None, FACE_TINT, false).0);
        let mut outline = Vec::new();
        // Lines that belong to nothing, such as a leak line, show in the textured view too.
        for mesh in listed(scene, &self.mesh_lists.ownerless) {
            push_edges(&mut outline, &mesh.edges, None, mesh.color);
        }
        for mesh in selected_faces.iter() {
            push_edges(&mut outline, &mesh.edges, None, look.selected_faces);
        }
        if let Some(block) = &overlay.block {
            push_edges(&mut outline, &box_edges(block), None, look.tool);
        }
        for cordon in &overlay.cordons {
            push_edges(&mut outline, &box_edges(&cordon.bounds), None, cordon_color(cordon));
        }
        if let Some(point) = overlay.entity {
            push_edges(&mut outline, &entity_marker_edges(point), None, look.tool);
        }
        if let Some(point) = overlay.origin_mark {
            push_edges(&mut outline, &entity_marker_edges(point), None, ORIGIN_MARK_COLOR);
        }
        if let Some(ghost) = &overlay.entity_ghost {
            push_edges(&mut outline, &ghost.edges(), None, look.tool);
        }
        push_edges(&mut outline, &overlay.listed_faces, None, look.selected_faces);
        if let Some(ghost) = overlay.picture.as_ref().filter(|ghost| ghost.outlined || !textured) {
            push_edges(&mut outline, &ghost.edges(), None, look.tool);
        }
        push_edges(&mut outline, &overlay.agent_camera, None, AGENT_CAMERA_COLOR);
        let mut border = Vec::new();
        if look.border_3d {
            let bounds = mallet_vmf::geometry::Bounds {
                min: DVec3::splat(-mallet_vmf::geometry::MAP_LIMIT),
                max: DVec3::splat(mallet_vmf::geometry::MAP_LIMIT),
            };
            let lines = if look.border_through { &mut outline } else { &mut border };
            push_edges(lines, &box_edges(&bounds), None, look.map_border);
        }
        if let Some(clip) = &overlay.clip {
            for (edge, color) in clip.edges_3d() {
                push_edges(&mut outline, &[edge], None, color);
            }
        }

        let aspect = size[0] as f32 / size[1] as f32;
        let matrix = view_projection(camera, aspect);
        let planes = frustum_planes(matrix);
        let mut occlusion_frame =
            culling.then(|| self.occlusion[slot].frame(matrix, crate::view3d::NEAR as f32, camera.position.as_vec3()));
        if let (Some(frame), Some((_, cells)), true) = (&mut occlusion_frame, &self.brush_cells, filter.brush_cells) {
            for (cell, min, max) in cells.iter().filter(|(_, min, max)| box_visible(&planes, *min, *max)) {
                frame.ask_brushes(*cell, *min, *max);
            }
        }
        self.seen[slot] = Some(Seen3D {
            hidden: if culling { self.occlusion[slot].hidden() } else { Arc::default() },
            generation: scene.geometry_generation,
            stamp: self::signature(|hasher| {
                matrix.to_cols_array().map(f32::to_bits).hash(hasher);
                (culling, self.occlusion[slot].version(), scene.geometry_generation).hash(hasher);
            }),
        });
        let occlusion_view = self::signature(|hasher| {
            let hiding = ViewFilter {
                grid: FaceGrid::default(),
                ..filter
            };
            (style, size, hiding, scene.geometry_generation, scene.selection_generation, self.textures_version)
                .hash(hasher);
            matrix.to_cols_array().map(f32::to_bits).hash(hasher);
            let hiding = Overlay {
                picture: None,
                entity_ghost: None,
                ..overlay.clone()
            };
            format!("{hiding:?}").hash(hasher);
        });
        let helpers = filter.helpers;
        let icons = if textured && helpers {
            self.sprite_faces(scene, overlay, camera, &planes)
        } else {
            Vec::new()
        };
        let ghost = if textured {
            self.ghost_faces(overlay, camera.position.as_vec3())
        } else {
            Vec::new()
        };
        let selected = listed(scene, &self.mesh_lists.selected);
        for transform in selected.filter_map(|mesh| mesh.model_transform(overlay, helpers)) {
            let origin = transform.w_axis.truncate().as_vec3();
            if box_visible(&planes, origin, origin) {
                push_edges(&mut outline, &model_origin_edges(transform, MODEL_ORIGIN_LENGTH), None, MODEL_ORIGIN_COLOR);
            }
        }
        let mut stats = RenderStats::default();
        let detail = PropDetail::new(filter, camera, size[0]);
        let skybox = if textured && filter.skybox_3d {
            self.skybox_view(scene, camera, aspect)
        } else {
            None
        };
        let skybox_drawn = skybox.as_ref().map(|view| {
            let (instances, see_through) =
                self.model_instances(
                    scene,
                    overlay,
                    &view.planes,
                    false,
                    Some(&view.bounds),
                    &detail.from(view.eye),
                    None,
                    &mut stats,
                );
            let faces = self.skybox.as_ref().map_or(&[][..], |faces| &faces.translucent[..]);
            let translucent = self.sorted_translucent(faces.iter(), &see_through, view.eye, &view.planes, &|_| true);
            (instances, translucent)
        });
        let (instances, see_through_props) = if textured {
            self.model_instances(scene, overlay, &planes, helpers, None, &detail, occlusion_frame.as_mut(), &mut stats)
        } else {
            (None, Vec::new())
        };
        let sprite_lighting = lit.then(|| sprites::SpriteLighting {
            fog: scene.lighting.fog.filter(|_| lighting.options.fog),
            exposure: lighting.options.exposure_scale(),
            hdr: lighting.options.hdr,
            hidden_too: lighting.options.dark_lights,
        });
        let game_sprites = if textured && (!lit || lighting.options.glows) {
            let now = self.started.elapsed().as_secs_f64();
            let walls = filter.instances_hide_glows;
            self.frame_sprites(scene, overlay, camera, models, &planes, sprite_lighting, now, walls)
        } else {
            sprites::FrameSprites::default()
        };
        let skybox_particles = skybox.as_ref().map(|sky| {
            let view = particles::ParticleView {
                matrix: sky.matrix,
                eye: sky.eye,
                planes: &sky.planes,
                far: sky.far,
                skybox: Some((&sky.bounds, sky.scale)),
            };
            let room = Some(&sky.bounds);
            let frame =
                self.frame_particles(scene, overlay, camera, &view, room, filter.particles, sprite_lighting);
            (view, frame)
        });
        let map_particles = particles::ParticleView {
            matrix,
            eye: camera.position.as_vec3(),
            planes: &planes,
            far: camera.far,
            skybox: None,
        };
        let map_particles = textured.then(|| {
            let room = skybox.as_ref().map(|view| &view.bounds);
            let frame =
                self.frame_particles(scene, overlay, camera, &map_particles, room, filter.particles, sprite_lighting);
            (map_particles, frame)
        });
        let particles_move = [&skybox_particles, &map_particles].into_iter().flatten().any(|(_, frame)| frame.moves);
        self.animating[slot] = game_sprites.animated || self.materials_animating || particles_move;
        let occluded_chunks = self.occluded_chunks(&planes, occlusion_frame.as_mut(), &mut stats);
        let eye = camera.position.as_vec3();
        let shows_water = |key: &str| !self.hides(key, filter);
        let water = if textured {
            let chunks = self.opaque_faces().into_iter().flat_map(|(mesh, skipped)| {
                let shown = move |chunk: &&Chunk| skipped.is_none_or(|cells| !cells.contains(&chunk.cell));
                mesh.chunks.iter().filter(shown)
            });
            let tinted = selection.into_iter().flat_map(|selection| &selection.opaque.chunks);
            let surfaces = chunks
                .filter(|chunk| !occluded_chunks.contains(&chunk.cell))
                .chain(tinted)
                .flat_map(|chunk| &chunk.water);
            self.water_in_view(surfaces, &planes, eye, &shows_water, filter.water)
        } else {
            None
        };
        let skybox_water = skybox.as_ref().and_then(|view| {
            let chunks = self.skybox.as_ref()?.opaque.as_ref()?.chunks.iter();
            let surfaces = chunks.flat_map(|chunk| &chunk.water);
            self.water_in_view(surfaces, &view.planes, view.eye, &shows_water, WaterReflections::Sky)
        });
        let shows_some_water = water.is_some();
        let water_moves = [&water, &skybox_water].into_iter().flatten().any(|water| water.moves);
        let under_water = |point: Vec3| water.as_ref().is_some_and(|water| water.covers(point, eye));
        let see_through = |takes: &dyn Fn(Vec3) -> bool| match (&self.faces, textured) {
            (Some(faces), true) => {
                // A selected brush's cached faces give way to its tinted copy, except in a
                // clone drag, which leaves the original where it is.
                let keep_originals = overlay.transform.is_some() && overlay.cloning;
                let dragged = self.drag_faces.as_ref().map(|drag| &drag.cells);
                let in_view = faces
                    .translucent_cells
                    .iter()
                    .filter(|cell| box_visible(&planes, cell.min, cell.max))
                    .flat_map(|cell| {
                        let hidden = occluded_chunks.contains(&cell.cell)
                            && !dragged.is_some_and(|cells| cells.contains(&cell.cell));
                        faces.translucent[cell.faces.clone()]
                            .iter()
                            .zip(&cell.enclosed)
                            .filter(move |(_, enclosed)| !(hidden && **enclosed))
                            .map(|(face, _)| face)
                    });
                let unselected = in_view.filter(|face| {
                    keep_originals
                        || !selection.is_some_and(|selection| {
                            face.owner.is_some_and(|owner| selection.owners.contains(&owner))
                        })
                });
                let tinted_translucent = selection.map_or(&[][..], |selection| &selection.translucent);
                self.sorted_translucent(
                    unselected
                        .chain(tinted_translucent)
                        .chain(&icons)
                        .chain(texts.iter())
                        .chain(&ghost),
                    &see_through_props,
                    eye,
                    &planes,
                    takes,
                )
            }
            _ => None,
        };
        let translucent = see_through(&|point| !under_water(point));
        let translucent_below = water.as_ref().and_then(|_| see_through(&under_water));
        let mirrored = water.as_ref().filter(|water| water.reflects).and_then(|water| {
            let view = water::MirroredView::new(matrix, eye, water.mirror_at?);
            let (instances, props) = if water.reflects_entities {
                let detail = detail.from(view.eye);
                self.model_instances(scene, overlay, &view.planes, false, None, &detail, None, &mut RenderStats::default())
            } else {
                (None, Vec::new())
            };
            let translucent = match &self.faces {
                Some(faces) if filter.water != WaterReflections::Sky => {
                    let cells = faces.translucent_cells.iter();
                    let in_view = cells
                        .filter(|cell| box_visible(&view.planes, cell.min, cell.max))
                        .flat_map(|cell| &faces.translucent[cell.faces.clone()]);
                    self.sorted_translucent(in_view, &props, view.eye, &view.planes, &|_| true)
                }
                _ => None,
            };
            Some((view, instances, translucent))
        });
        if water.is_some() || skybox_water.is_some() {
            self.water
                .ensure_target(&self.device, &self.uniform_layout, &mut self.water_targets[slot], size);
        }
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("mallet camera"),
        });
        let mut lit_state = if lit { self.lit.take() } else { None };
        let mut glows = None;
        if let Some(state) = &mut lit_state {
            state.prepare(
                self,
                &mut encoder,
                scene,
                overlay,
                camera,
                &planes,
                loader.as_ref(),
                lighting,
            );
            state.set_face_grid(&self.queue, filter.grid.spacings());
            if let Some((view, ..)) = &mirrored {
                state.prepare_mirror(&self.device, &self.queue, view.eye);
            }
            for (edge, color) in state.helper_lines(scene, lighting.options) {
                push_edges(&mut outline, &[edge], None, color);
            }
            let bytes = state.glow_vertices(scene, camera, lighting.options);
            glows = (!bytes.is_empty()).then(|| {
                let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mallet glows"),
                    contents: &bytes,
                    usage: wgpu::BufferUsages::VERTEX,
                });
                (buffer, (bytes.len() / lit::GLOW_VERTEX_SIZE) as u32)
            });
        }
        let shows_particles = map_particles.as_ref().is_some_and(|(_, frame)| !frame.is_empty());
        let glow_sprites = game_sprites.selected.as_ref();
        let glow_shapes = if textured {
            self.glow_shapes(scene, overlay, helpers, &icons, &texts, glow_sprites)
        } else {
            None
        };
        let outline = self.line_mesh(&outline);
        let border = self.line_mesh(&border);
        let target = self.targets[slot].as_ref().expect("target was just created");
        self.queue.write_buffer(
            &target.uniform_buffer,
            0,
            bytemuck::cast_slice(&view_uniform(matrix, Some(camera.position.as_vec3()), shade, filter.grid, tone)),
        );
        if textured {
            self.sky.prepare(&self.queue, scene, lit && lighting.options.glows);
        }
        let water_target = self.water_targets[slot].as_ref();
        let shows_water = |key: &str| !self.hides(key, filter);
        let water_look = |matrix: Mat4, eye: Vec3, water: &water::WaterInView, mirror: Option<Mat4>, grid: FaceGrid| {
            water::WaterLook {
                matrix,
                mirror: mirror.unwrap_or(matrix),
                eye,
                seconds: self.started.elapsed().as_secs_f64(),
                tone,
                grid: grid.spacings(),
                height: water.mirror_at.unwrap_or(f32::NEG_INFINITY),
                cheap: scene.lighting.cheap_water,
                fog: scene.lighting.fog.filter(|_| lit && lighting.options.fog),
            }
        };
        if let (Some(view), Some((sky_instances, sky_translucent))) = (&skybox, &skybox_drawn) {
            self.queue.write_buffer(
                &target.skybox_uniform_buffer,
                0,
                bytemuck::cast_slice(&view_uniform(view.matrix, Some(view.eye), shade, FaceGrid::default(), tone)),
            );
            let mut pass = begin_pass(&mut encoder, target, &look);
            pass.set_bind_group(0, &target.skybox_uniform_group, &[]);
            self.sky.draw(&mut pass);
            let hidden = |key: &str| self.hidden_in_skybox(key);
            match &lit_state {
                Some(state) => state.draw_skybox(
                    self,
                    &mut pass,
                    &view.planes,
                    &hidden,
                    sky_translucent.as_ref(),
                    sky_instances.as_ref(),
                    &mut stats,
                ),
                None => {
                    self.draw_skybox_faces(&mut pass, &view.planes, &mut stats);
                    if let Some(instances) = sky_instances {
                        self.draw_models(&mut pass, &self.model_pipeline, instances, &hidden, &mut stats);
                    }
                    if let Some(translucent) = sky_translucent {
                        self.draw_translucent(
                            &mut pass,
                            translucent,
                            sky_instances.as_ref().map(|(buffer, _)| buffer),
                            (&self.translucent_pipeline, &self.translucent_model_pipeline),
                            &hidden,
                            &mut stats,
                        );
                    }
                }
            }
            drop(pass);
            let mesh = self.skybox.as_ref().and_then(|faces| faces.opaque.as_ref());
            if let (Some(water), Some(into), Some(depth), Some(mesh)) = (&skybox_water, water_target, &target.depth, mesh) {
                let place = water::Place::Skybox;
                let mirror = water.mirror_at.map(|height| water::MirroredView::new(view.matrix, view.eye, height));
                if let Some(mirror) = &mirror {
                    let uniform = view_uniform(mirror.matrix, Some(mirror.eye), shade, FaceGrid::default(), tone);
                    into.write_mirror(&self.queue, place, &uniform);
                    let mut pass = into.begin_reflection(&mut encoder, &look);
                    pass.set_bind_group(0, into.mirror_group(place), &[]);
                    self.sky.draw(&mut pass);
                }
                into.copy_scene(&mut encoder, &target.color, depth);
                let mirror = mirror.map(|mirror| mirror.matrix);
                let seen = water_look(view.matrix, view.eye, water, mirror, FaceGrid::default());
                into.write_view(&self.queue, place, &seen);
                let draws = self.water_draws(mesh, |chunk| box_visible(&view.planes, chunk.min, chunk.max), &shows_water);
                let mut pass = continue_pass(&mut encoder, &target.color_view, target);
                self.draw_water(&mut pass, into, place, None, &draws);
            }
        }
        let exposure = sprite_lighting.map_or(1.0, |lighting| lighting.exposure as f32);
        if let Some((view, frame)) = &skybox_particles {
            self.render_particles(&mut encoder, slot, view, frame, exposure);
        }
        if let (Some((view, instances, translucent)), Some(into)) = (&mirrored, water_target) {
            let place = water::Place::Map;
            let uniform = view_uniform(view.matrix, Some(view.eye), shade, FaceGrid::default(), tone);
            into.write_mirror(&self.queue, place, &uniform);
            let mut pass = into.begin_reflection(&mut encoder, &look);
            pass.set_bind_group(0, into.mirror_group(place), &[]);
            self.sky.draw(&mut pass);
            let hidden = |key: &str| self.hidden_in_skybox(key);
            let nothing = HashSet::new();
            let stats = &mut RenderStats::default();
            if filter.water != WaterReflections::Sky {
                let (seen, props) = (translucent.as_ref(), instances.as_ref());
                match &lit_state {
                    Some(state) => state.draw(self, &mut pass, &view.planes, &nothing, &hidden, &[], props, true, stats),
                    None => self.draw_opaque(&mut pass, &view.planes, &nothing, &hidden, props, stats),
                }
                self.draw_see_through(&mut pass, lit_state.as_ref(), &hidden, seen, props, None, true, stats);
            }
        }
        {
            let mut pass = if skybox_drawn.is_some() {
                over_skybox_pass(&mut encoder, target)
            } else {
                begin_pass(&mut encoder, target, &look)
            };
            pass.set_bind_group(0, &target.uniform_group, &[]);
            if textured && skybox_drawn.is_none() {
                self.sky.draw(&mut pass);
            }
            let opens_on_skybox = skybox_drawn.is_some() && filter.sky_textures;
            if opens_on_skybox {
                self.draw_sky_masks(&mut pass, &planes);
            }
            let hidden = |key: &str| {
                self.hides(key, filter)
                    || self.is_water(key)
                    || (opens_on_skybox && key != WHITE_KEY && self.texture_for(key).surface == Surface::Sky)
            };
            match (style, &self.faces) {
                (CameraStyle::Textured | CameraStyle::Shaded, Some(faces)) => {
                    stats.chunks = faces.opaque.chunks.len();
                    self.draw_opaque(&mut pass, &planes, &occluded_chunks, &hidden, instances.as_ref(), &mut stats);
                    for tinted in [tinted, face_tinted.as_ref()].into_iter().flatten() {
                        let mut set = None;
                        pass.set_vertex_buffer(0, tinted.buffer.slice(..));
                        let batches = tinted.chunks.iter().flat_map(|chunk| &chunk.batches);
                        for (key, range) in batches.filter(|(key, _)| !hidden(key)) {
                            self.overdraw_pipeline.set_for(&mut pass, self.texture_for(key), &mut set);
                            pass.draw(range.clone(), 0..1);
                        }
                    }
                }
                (CameraStyle::Lit, Some(_)) => {
                    if let Some(state) = &lit_state {
                        let tinted_meshes: Vec<&FaceMesh> =
                            [tinted, face_tinted.as_ref()].into_iter().flatten().collect();
                        state.draw(
                            self,
                            &mut pass,
                            &planes,
                            &occluded_chunks,
                            &hidden,
                            &tinted_meshes,
                            instances.as_ref(),
                            false,
                            &mut stats,
                        );
                    }
                }
                (CameraStyle::Wireframe, _) => {
                    if let Some(edges) = self.static_edges() {
                        pass.set_pipeline(&self.line_pipeline);
                        edges.draw(&mut pass);
                    }
                }
                (_, None) => {}
            }
            let props = instances.as_ref();
            let lit_view = lit_state.as_ref();
            if let (Some(water), Some(into), Some(depth)) = (&water, water_target, &target.depth) {
                self.draw_see_through(&mut pass, lit_view, &hidden, translucent_below.as_ref(), props, None, false, &mut stats);
                drop(pass);
                let place = water::Place::Map;
                into.copy_scene(&mut encoder, &target.color, depth);
                let mirror = mirrored.as_ref().map(|(view, ..)| view.matrix);
                into.write_view(&self.queue, place, &water_look(matrix, eye, water, mirror, filter.grid));
                let mut draws = Vec::new();
                for (mesh, skipped) in self.opaque_faces() {
                    let drawn = |chunk: &Chunk| {
                        skipped.is_none_or(|cells| !cells.contains(&chunk.cell))
                            && box_visible(&planes, chunk.min, chunk.max)
                            && !occluded_chunks.contains(&chunk.cell)
                    };
                    draws.extend(self.water_draws(mesh, drawn, &shows_water));
                }
                for mesh in [tinted, face_tinted.as_ref()].into_iter().flatten() {
                    draws.extend(self.water_draws(mesh, |_| true, &shows_water));
                }
                pass = continue_pass(&mut encoder, &target.color_view, target);
                self.draw_water(&mut pass, into, place, water.inside.as_deref(), &draws);
                pass.set_bind_group(0, &target.uniform_group, &[]);
            }
            if textured {
                self.draw_see_through(&mut pass, lit_view, &hidden, translucent.as_ref(), props, glows.as_ref(), false, &mut stats);
            }
            if let Some(border) = &border {
                pass.set_pipeline(&self.hidden_line_pipeline);
                border.draw(&mut pass);
            }
            if game_sprites.is_empty() && !shows_particles {
                self.draw_lines(&mut pass, selection_edges);
                self.draw_lines(&mut pass, outline.as_ref());
            }
        }
        if let Some((view, frame)) = &map_particles {
            self.render_particles(&mut encoder, slot, view, frame, exposure);
        }
        if !game_sprites.is_empty() || shows_particles {
            let target = self.targets[slot].as_ref().expect("target was just created");
            if let (Some(draws), Some(view)) = (&game_sprites.gamma, &target.gamma_view) {
                let mut pass = continue_pass(&mut encoder, view, target);
                pass.set_bind_group(0, &target.uniform_group, &[]);
                self.draw_sprites(&mut pass, draws, true);
            }
            let mut pass = continue_pass(&mut encoder, &target.color_view, target);
            pass.set_bind_group(0, &target.uniform_group, &[]);
            if let Some(draws) = &game_sprites.linear {
                self.draw_sprites(&mut pass, draws, false);
            }
            if let (Some(draws), None) = (&game_sprites.gamma, &target.gamma_view) {
                self.draw_sprites(&mut pass, draws, false);
            }
            self.draw_lines(&mut pass, selection_edges);
            self.draw_lines(&mut pass, outline.as_ref());
        }
        if let Some(shapes) = &glow_shapes {
            self.draw_selection_glow(&mut encoder, slot, shapes, glow_sprites, &look);
        }
        let asked = occlusion_frame.map(|frame| {
            let target = self.targets[slot].as_ref().expect("target was just created");
            let copied = self.water_targets[slot].as_ref().filter(|_| shows_some_water);
            let depth = copied.map(water::WaterTarget::depth_without_water).or(target.depth_view.as_ref());
            let counts = self.occlusion[slot].counts_buffer(&self.device);
            let (boxes, left_out) = frame.boxes();
            stats.occlusion_asked = boxes.len();
            stats.occlusion_unasked = left_out;
            let gpu = (&self.device, &self.queue);
            depth.and_then(|depth| self.occlusion_queries.ask(gpu, &mut encoder, (target, depth), boxes, counts))
        });
        self.queue.submit([encoder.finish()]);
        if let Some(asked) = asked {
            self.occlusion[slot].submitted(asked, occlusion_view);
        }
        self.animating[slot] |= water_moves;
        if textured {
            self.stats = stats;
        }
        if let Some(state) = lit_state {
            self.lit = Some(state);
        }
        (
            &self.targets[slot].as_ref().expect("target exists").color_view,
            recreated,
        )
    }

    /// Brings [`Self::mesh_lists`] up to the scene: the lists by kind when its geometry
    /// changed, and what is selected when that or the selection did. An edit that changed
    /// a few meshes has only those looked at again; making the lists anew takes
    /// milliseconds on a city map, which the frame after every edit would pay.
    fn update_mesh_lists(&mut self, scene: &Scene) {
        let lists = &mut self.mesh_lists;
        let edited = lists.generation != scene.geometry_generation;
        let few = changed_meshes(scene, lists.generation)
            .map(|(changed, _)| changed)
            .filter(|changed| changed.len() <= MeshLists::FEW);
        match &few {
            Some(changed) => changed.iter().for_each(|index| lists.refresh(scene, *index)),
            None if edited => lists.remake(scene),
            None => {}
        }
        lists.generation = scene.geometry_generation;
        let reselected = lists.selection != scene.selection_generation;
        lists.selection = scene.selection_generation;
        let Some(changed) = few.filter(|_| !reselected) else {
            if edited || reselected {
                lists.selected = (0..scene.meshes.len() as u32)
                    .filter(|index| scene.meshes[*index as usize].selected)
                    .collect();
                let (meshes, faces) = selected_face_meshes(scene);
                lists.face_meshes = meshes;
                lists.selected_faces = Arc::new(faces);
            }
            return;
        };
        let mut faces_changed = false;
        for index in changed {
            let number = index as u32;
            let mesh = scene.meshes.get(index);
            match (lists.selected.binary_search(&number), mesh.is_some_and(|mesh| mesh.selected)) {
                (Ok(at), false) => {
                    lists.selected.remove(at);
                }
                (Err(at), true) => lists.selected.insert(at, number),
                _ => {}
            }
            faces_changed |= lists.face_meshes.binary_search(&number).is_ok()
                || mesh.is_some_and(|mesh| mesh.faces.iter().any(|face| face.selected));
        }
        if faces_changed {
            let (meshes, faces) = selected_face_meshes(scene);
            lists.face_meshes = meshes;
            lists.selected_faces = Arc::new(faces);
        }
    }

    /// Keeps [`Self::selection_edges_3d`] matching the selection and the drag it is in, as
    /// Hammer++ outlines it: brushes and displacements in the 3D selection colour, and the
    /// boxes of props, whose models glow instead, in the prop box colour. With `shapes`
    /// set, the view draws editor icons and text, and the selected among them get no box:
    /// the selection glow goes around their own shape instead. Each kind of view has its
    /// own outline, so the two do not take turns rebuilding one.
    fn update_selection_edges_3d(&mut self, scene: &Scene, overlay: &Overlay, look: &ViewStyle, shapes: bool) {
        let key = signature(|hasher| {
            (selection_key(scene, overlay, look.selection_3d), look.prop_box_3d).hash(hasher);
            (shapes, self.textures_version).hash(hasher);
        });
        let kept = usize::from(shapes);
        if self.selection_edges_3d[kept].as_ref().is_some_and(|(built, _)| *built == key) {
            return;
        }
        let mut vertices = Vec::new();
        let boxed = |mesh: &&WireMesh| mesh.selected && !(shapes && self.shows_own_shape(mesh));
        for mesh in scene.meshes.iter().filter(boxed) {
            let color = if mesh.model.is_some() {
                look.prop_box_3d
            } else {
                look.selection_3d
            };
            push_edges(&mut vertices, &mesh.edges, overlay.transform.as_ref(), color);
        }
        self.selection_edges_3d[kept] = Some((key, self.line_mesh(&vertices)));
    }

    /// Keeps [`Self::model_wires`] matching `wires`, uploading the edges of any model
    /// not uploaded yet or loaded again since.
    fn update_model_wires(&mut self, wires: &ModelWires) {
        let tint = egui::Rgba::from(MODEL_WIRE_COLOR).to_array();
        if self.model_wires.0.as_ref().is_none_or(|(built, _)| *built != wires.still_key) {
            let batch = self.wire_batch(wires, &wires.still, tint);
            self.model_wires.0 = Some((wires.still_key, batch));
        }
        if self.model_wires.1.as_ref().is_none_or(|(built, _)| *built != wires.moving_key) {
            let batch = self.wire_batch(wires, &wires.moving, tint);
            self.model_wires.1 = Some((wires.moving_key, batch));
        }
    }

    /// Uploads one placement for every prop in `groups`, drawn in `tint`, and the edges
    /// of each model among them that is not uploaded yet; `None` when there is nothing
    /// to draw.
    fn wire_batch(&mut self, wires: &ModelWires, groups: &WireGroups, tint: [f32; 4]) -> Option<WireBatch> {
        let mut instances = Vec::new();
        let mut draws = Vec::new();
        for (key, transforms) in groups {
            let Some((address, edges)) = wires.edges(key) else {
                continue;
            };
            if self.model_wire_edges.get(key).is_none_or(|uploaded| uploaded.address != address) {
                let points: Vec<[f32; 3]> = edges
                    .iter()
                    .flat_map(|edge| edge.map(|point| point.as_vec3().to_array()))
                    .collect();
                let vertices = init_buffer(
                    &self.device,
                    "mallet model wires",
                    bytemuck::cast_slice(&points),
                    wgpu::BufferUsages::VERTEX,
                );
                let count = points.len() as u32;
                let bounds = wire_layer::edge_bounds(edges);
                let uploaded = ModelWireEdges {
                    address,
                    bounds,
                    vertices,
                    count,
                };
                self.model_wire_edges.insert(key.clone(), uploaded);
            }
            let start = instances.len() as u32;
            instances.extend(transforms.iter().map(|transform| ModelInstanceData {
                transform: transform.as_mat4().to_cols_array(),
                tint,
            }));
            draws.push((key.clone(), start..instances.len() as u32));
        }
        if instances.is_empty() {
            return None;
        }
        let instances = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet model wire placements"),
            contents: bytemuck::cast_slice(&instances),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Some(WireBatch { instances, draws })
    }

    /// Draws each model of `batch` once for every placement of it.
    fn draw_wires(&self, pass: &mut wgpu::RenderPass<'_>, batch: &WireBatch) {
        pass.set_vertex_buffer(1, batch.instances.slice(..));
        for (key, placements) in &batch.draws {
            let Some(edges) = self.model_wire_edges.get(key) else {
                continue;
            };
            pass.set_vertex_buffer(0, edges.vertices.slice(..));
            pass.draw(0..edges.count, placements.clone());
        }
    }

    /// Keeps [`Self::selection_edges`] matching the selection and the drag it is in.
    fn update_selection_edges(&mut self, scene: &Scene, overlay: &Overlay, color: Color32) {
        let key = selection_key(scene, overlay, color);
        if self.selection_edges.as_ref().is_some_and(|(built, _)| *built == key) {
            return;
        }
        let mut vertices = Vec::new();
        for mesh in scene.meshes.iter().filter(|mesh| mesh.selected) {
            push_edges(&mut vertices, &mesh.edges, overlay.transform.as_ref(), color);
        }
        self.selection_edges = Some((key, self.line_mesh(&vertices)));
    }

    /// Keeps [`Self::selection_faces`] matching the selection, the drag it is in and the
    /// textures loaded so far.
    fn update_selection_faces(&mut self, scene: &Scene, overlay: &Overlay, color: Color32) {
        let key = signature(|hasher| (selection_key(scene, overlay, color), self.textures_version).hash(hasher));
        if self.selection_faces.as_ref().is_some_and(|faces| faces.key == key) {
            return;
        }
        let selected = || scene.meshes.iter().filter(|mesh| mesh.selected);
        let (opaque, translucent) = self.face_mesh(selected(), overlay.transform.as_ref(), FACE_SELECTION_TINT, false);
        self.selection_faces = Some(SelectionFaces {
            key,
            opaque,
            translucent,
            owners: selected().filter_map(|mesh| mesh.owner).collect(),
        });
    }

    /// Draws the outlines and tool lines on top of everything.
    fn draw_lines(&self, pass: &mut wgpu::RenderPass<'_>, lines: Option<&LineMesh>) {
        if let Some(lines) = lines {
            pass.set_pipeline(&self.line_pipeline);
            lines.draw(pass);
        }
    }

    /// Puts everything see-through in view in one order, farthest first, so props and
    /// brush faces cover each other the right way round: faces from `faces` that are in
    /// view, and the props in view that have see-through meshes. The faces go into one
    /// buffer, with runs of the same texture merged into one draw.
    fn sorted_translucent<'a>(
        &self,
        faces: impl Iterator<Item = &'a TranslucentFace>,
        props: &'a [PropInView],
        eye: Vec3,
        planes: &[Vec4; 6],
        takes: &dyn Fn(Vec3) -> bool,
    ) -> Option<Translucent> {
        let mut visible: Vec<(f32, SortedItem<'a>)> = faces
            .filter(|face| box_visible(planes, face.min, face.max) && takes(face.center.with_z(face.min.z)))
            .map(|face| (face.center.distance_squared(eye), SortedItem::Face(face)))
            .chain(
                props
                    .iter()
                    .filter(|prop| takes(prop.center))
                    .map(|prop| (prop.center.distance_squared(eye), SortedItem::Prop(prop))),
            )
            .collect();
        if visible.is_empty() {
            return None;
        }
        visible.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut vertices = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut draws: Vec<TranslucentDraw> = Vec::new();
        for (_, item) in visible {
            match item {
                SortedItem::Face(face) => match &face.uploaded {
                    Some(at) if at.len() <= LISTED_FACE_VERTICES => {
                        let start = indices.len() as u32;
                        indices.extend(at.clone());
                        let end = indices.len() as u32;
                        match draws.last_mut() {
                            Some(TranslucentDraw::Listed(key, range)) if *key == face.key => range.end = end,
                            _ => draws.push(TranslucentDraw::Listed(face.key.clone(), start..end)),
                        }
                    }
                    Some(at) => match draws.last_mut() {
                        Some(TranslucentDraw::Uploaded(key, range)) if *key == face.key && range.end == at.start => {
                            range.end = at.end;
                        }
                        _ => draws.push(TranslucentDraw::Uploaded(face.key.clone(), at.clone())),
                    },
                    None => {
                        let start = vertices.len() as u32;
                        vertices.extend_from_slice(&face.vertices);
                        let end = vertices.len() as u32;
                        match draws.last_mut() {
                            Some(TranslucentDraw::Faces(key, range)) if *key == face.key => range.end = end,
                            _ => draws.push(TranslucentDraw::Faces(face.key.clone(), start..end)),
                        }
                    }
                },
                SortedItem::Prop(prop) => draws.push(TranslucentDraw::Prop(prop.model.clone(), prop.instance)),
            }
        }
        let faces = (!vertices.is_empty()).then(|| {
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mallet translucent faces"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        let indices = (!indices.is_empty()).then(|| {
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mallet translucent face list"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            })
        });
        Some(Translucent { faces, indices, draws })
    }

    /// Draws the map's opaque faces inside `planes`, but for the chunks in `occluded` and the
    /// materials `hidden` names, with the textured view's pipelines, and the opaque parts of
    /// the props in `instances`.
    fn draw_opaque<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        planes: &[Vec4; 6],
        occluded: &HashSet<[i32; 3]>,
        hidden: &dyn Fn(&str) -> bool,
        instances: Option<&'a Batches>,
        stats: &mut RenderStats,
    ) {
        let mut set = None;
        for (mesh, skipped) in self.opaque_faces() {
            for chunk in mesh.chunks.iter().filter(|chunk| {
                skipped.is_none_or(|cells| !cells.contains(&chunk.cell))
                    && box_visible(planes, chunk.min, chunk.max)
                    && !occluded.contains(&chunk.cell)
            }) {
                pass.set_vertex_buffer(0, mesh.buffer_of(chunk).slice(..));
                stats.chunks_drawn += 1;
                stats.triangles_drawn += chunk.triangles;
                for (key, range) in chunk.batches.iter().filter(|(key, _)| !hidden(key)) {
                    self.face_pipeline.set_for(pass, self.texture_for(key), &mut set);
                    pass.draw(range.clone(), 0..1);
                }
            }
        }
        if let Some(instances) = instances {
            self.draw_models(pass, &self.model_pipeline, instances, hidden, stats);
        }
    }

    /// Draws what is see-through in view, `lit` in the lighting preview, whose `glows` come
    /// on top. `mirrored` is for the picture water reflects.
    #[allow(clippy::too_many_arguments)]
    fn draw_see_through<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        lit: Option<&'a lit::LitState>,
        hidden: &dyn Fn(&str) -> bool,
        translucent: Option<&'a Translucent>,
        instances: Option<&'a Batches>,
        glows: Option<&'a (wgpu::Buffer, u32)>,
        mirrored: bool,
        stats: &mut RenderStats,
    ) {
        if let Some(state) = lit {
            state.draw_see_through(self, pass, hidden, translucent, instances, glows, mirrored, stats);
        } else if let Some(translucent) = translucent {
            self.draw_translucent(
                pass,
                translucent,
                instances.map(|(buffer, _)| buffer),
                (&self.translucent_pipeline, &self.translucent_model_pipeline),
                hidden,
                stats,
            );
        }
    }

    /// Draws everything see-through in view in the order [`Self::sorted_translucent`]
    /// put it, faces with `face_pipelines` and props with `prop_pipelines`, leaving out the
    /// materials `hidden` names.
    #[allow(clippy::too_many_arguments)]
    fn draw_translucent<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        translucent: &'a Translucent,
        instances: Option<&'a wgpu::Buffer>,
        (face_pipelines, prop_pipelines): (&'a FacePipelines, &'a ModelPipelines),
        hidden: &dyn Fn(&str) -> bool,
        stats: &mut RenderStats,
    ) {
        // What the pass draws from now: faces of this frame's buffer, the map's uploaded
        // faces, or props.
        #[derive(Clone, Copy, PartialEq)]
        enum Source {
            Frame,
            Uploaded,
            Props,
        }
        let uploaded = self.faces.as_ref().and_then(|faces| faces.translucent_buffer.as_ref());
        let mut drawing = None;
        let mut set = None;
        let mut prop_set = None;
        let mut listing = false;
        for draw in &translucent.draws {
            match draw {
                TranslucentDraw::Faces(key, range)
                | TranslucentDraw::Uploaded(key, range)
                | TranslucentDraw::Listed(key, range) => {
                    let (source, buffer) = match draw {
                        TranslucentDraw::Faces(..) => (Source::Frame, translucent.faces.as_ref()),
                        _ => (Source::Uploaded, uploaded),
                    };
                    let list = match draw {
                        TranslucentDraw::Listed(..) => translucent.indices.as_ref(),
                        _ => None,
                    };
                    let Some(buffer) = buffer else {
                        continue;
                    };
                    if hidden(key) || (list.is_none() && matches!(draw, TranslucentDraw::Listed(..))) {
                        continue;
                    }
                    face_pipelines.set_for(pass, self.texture_for(key), &mut set);
                    prop_set = None;
                    if drawing != Some(source) {
                        pass.set_vertex_buffer(0, buffer.slice(..));
                        drawing = Some(source);
                    }
                    stats.triangles_drawn += range.len() / 3;
                    match list {
                        Some(list) => {
                            if !listing {
                                pass.set_index_buffer(list.slice(..), wgpu::IndexFormat::Uint32);
                                listing = true;
                            }
                            pass.draw_indexed(range.clone(), 0, 0..1);
                        }
                        None => pass.draw(range.clone(), 0..1),
                    }
                }
                TranslucentDraw::Prop(key, instance) => {
                    let (Some(instances), Some(Some(model))) = (instances, self.gpu_models.get(key)) else {
                        continue;
                    };
                    if drawing != Some(Source::Props) {
                        pass.set_vertex_buffer(1, instances.slice(..));
                        drawing = Some(Source::Props);
                    }
                    pass.set_vertex_buffer(0, model.vertices.slice(..));
                    pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
                    listing = false;
                    for (material, range) in &model.meshes {
                        let texture = self.texture_for(material);
                        if !texture.alpha.see_through() || hidden(material) {
                            continue;
                        }
                        set = None;
                        if let Some(clouds) = &texture.clouds {
                            self.clouds.pipelines.set_for(pass, self.shows_both_sides(texture), &mut None);
                            prop_set = None;
                            pass.set_bind_group(1, &clouds.group, &[]);
                            pass.draw_indexed(range.clone(), 0, *instance..instance + 1);
                            continue;
                        }
                        prop_pipelines.set_for(pass, self.shows_both_sides(texture), &mut prop_set);
                        pass.set_bind_group(1, &texture.bind_group, &[]);
                        pass.draw_indexed(range.clone(), 0, *instance..instance + 1);
                        if let Some(emissive) = self.emissive_of(texture) {
                            let both_sides = self.shows_both_sides(texture);
                            self.emissive.pipelines.set_for(pass, both_sides, &mut None);
                            prop_set = None;
                            pass.set_bind_group(1, &emissive.group, &[]);
                            pass.draw_indexed(range.clone(), 0, *instance..instance + 1);
                        }
                    }
                }
            }
        }
    }

    /// Uploads every model the scene places that is not on the GPU yet, with each of its
    /// lower levels of detail as a model of its own under [`lod_key`], sharing the
    /// vertices.
    fn upload_models(&mut self, scene: &Scene, models: &ModelCache) {
        for instance in scene.meshes.iter().filter_map(|mesh| mesh.model.as_ref()) {
            if self.gpu_models.contains_key(&instance.key) {
                continue;
            }
            let Some(model) = models.get(&instance.key).and_then(Option::as_ref) else {
                self.gpu_models.insert(instance.key.clone(), None);
                continue;
            };
            self.upload_model(&instance.key, model);
        }
    }

    /// Uploads one loaded model under `key`, with each of its lower levels of detail as a
    /// model of its own under [`lod_key`], sharing the vertices.
    fn upload_model(&mut self, key: &str, model: &mallet_content::model::Model) {
        let vertices: Vec<ModelGpuVertex> = model
            .vertices
            .iter()
            .map(|vertex| ModelGpuVertex {
                position: vertex.position,
                normal: vertex.normal,
                uv: vertex.uv,
            })
            .collect();
        let vertices = init_buffer(
            &self.device,
            "mallet model vertices",
            bytemuck::cast_slice(&vertices),
            wgpu::BufferUsages::VERTEX,
        );
        let mut lods = Vec::with_capacity(model.lods.len());
        for (level, lod) in model.lods.iter().enumerate() {
            let level_key = lod_key(key, level + 1);
            let uploaded = self.gpu_model(vertices.clone(), &lod.meshes, Vec::new());
            self.gpu_models.insert(level_key.clone(), Some(uploaded));
            lods.push((lod.switch_point, level_key));
        }
        let uploaded = self.gpu_model(vertices, &model.meshes, lods);
        self.gpu_models.insert(key.to_owned(), Some(uploaded));
    }

    /// Uploads the model of the entity a tool shows under the cursor and starts loading
    /// its textures, as the map may not use the model anywhere yet. A model that is still
    /// loading is left for a later frame, and nothing is noted for it meanwhile, so it
    /// uploads once it is there.
    fn load_ghost_model(&mut self, overlay: &Overlay, models: &ModelCache, loader: Option<&MaterialLoader>) {
        let Some(instance) = overlay.entity_ghost.as_ref().and_then(|ghost| ghost.model.as_ref()) else {
            return;
        };
        if self.gpu_models.get(&instance.key).is_some_and(Option::is_some) {
            return;
        }
        let Some(model) = models.get(&instance.key).and_then(Option::as_ref).cloned() else {
            return;
        };
        self.upload_model(&instance.key, &model);
        let meshes = model.meshes.iter().chain(model.lods.iter().flat_map(|lod| &lod.meshes));
        let mut wanted: Vec<String> = meshes
            .map(|mesh| material_key(&mesh.material))
            .filter(|key| !self.textures.contains_key(key) && !self.loading.contains(key))
            .collect();
        wanted.sort();
        wanted.dedup();
        match loader {
            Some(loader) if !wanted.is_empty() => self.spawn_loads(wanted, loader.clone()),
            Some(_) => {}
            None => {
                for key in wanted {
                    self.textures.insert(key, None);
                }
            }
        }
    }

    /// One level of detail of a model on the GPU: its meshes' triangles over `vertices`.
    fn gpu_model(
        &self,
        vertices: wgpu::Buffer,
        model_meshes: &[mallet_content::model::ModelMesh],
        lods: Vec<(f32, String)>,
    ) -> GpuModel {
        let mut indices = Vec::new();
        let mut meshes = Vec::new();
        for mesh in model_meshes {
            let start = indices.len() as u32;
            indices.extend_from_slice(&mesh.indices);
            meshes.push((material_key(&mesh.material), start..indices.len() as u32));
        }
        GpuModel {
            vertices,
            indices: init_buffer(
                &self.device,
                "mallet model indices",
                bytemuck::cast_slice(&indices),
                wgpu::BufferUsages::INDEX,
            ),
            meshes,
            triangles: indices.len() / 3,
            lods,
        }
    }

    /// Builds this frame's instance buffer: every prop in view, grouped by model, with
    /// selected props tinted and shown where a move or resize drag puts them. Editor
    /// models of point entities are left out unless `helpers` is set. Returns the buffer
    /// with each model's range of instances in it, and the props in it that have
    /// see-through meshes, to be sorted with the see-through faces.
    ///
    /// `detail` leaves out props past their fade distance and picks each prop's level of
    /// detail by how far it is from the eye. `culling` leaves out props that occlusion
    /// culling found hidden.
    #[allow(clippy::too_many_arguments)]
    fn model_instances(
        &self,
        scene: &Scene,
        overlay: &Overlay,
        planes: &[Vec4; 6],
        helpers: bool,
        within: Option<&mallet_vmf::geometry::Bounds>,
        detail: &PropDetail,
        mut culling: Option<&mut occlusion::Frame>,
        stats: &mut RenderStats,
    ) -> (Option<Batches>, Vec<PropInView>) {
        let lists = &self.mesh_lists;
        let uploaded: Vec<Option<&GpuModel>> = lists
            .models
            .iter()
            .map(|key| self.gpu_models.get(key).and_then(Option::as_ref))
            .collect();
        let dragging = overlay.transform.is_some();
        let mut by_model: HashMap<&str, Vec<(ModelInstanceData, Vec3)>> = HashMap::new();
        for prop in lists.props.iter().filter(|prop| helpers || !prop.helper) {
            if within.is_some_and(|bounds| !skybox3d::contains(bounds, prop.center)) {
                continue;
            }
            let (Some(model), Some(key)) = (
                uploaded.get(prop.model as usize).copied().flatten(),
                lists.models.get(prop.model as usize),
            ) else {
                continue;
            };
            stats.models += 1;
            let mesh = || scene.meshes.get(prop.mesh as usize);
            let moved = if dragging { mesh().filter(|mesh| mesh.selected) } else { None };
            let Some(moved) = moved else {
                if !box_visible(planes, prop.min, prop.max) {
                    continue;
                }
                let Some(key) = detail.key(key, model, prop.fade_max, prop.origin) else {
                    continue;
                };
                let hidden = culling
                    .as_deref_mut()
                    .is_some_and(|frame| frame.prop_hidden(prop.min, prop.max, false));
                if hidden && !mesh().is_some_and(|mesh| mesh.selected) {
                    stats.models_occluded += 1;
                    continue;
                }
                stats.models_drawn += 1;
                let [red, green, blue] = if prop.instanced { INSTANCE_TINT } else { [1.0; 3] };
                by_model.entry(key).or_default().push((
                    ModelInstanceData {
                        transform: prop.transform,
                        tint: [red, green, blue, 0.0],
                    },
                    prop.center.as_vec3(),
                ));
                continue;
            };
            let Some(instance) = &moved.model else {
                continue;
            };
            // A clone drag leaves the original where it is, so draw it there as well.
            let original_key = (overlay.cloning && box_visible(planes, prop.min, prop.max))
                .then(|| detail.key(key, model, prop.fade_max, prop.origin))
                .flatten();
            if let Some(key) = original_key {
                by_model.entry(key).or_default().push((
                    ModelInstanceData {
                        transform: prop.transform,
                        tint: [1.0, 1.0, 1.0, 0.0],
                    },
                    prop.center.as_vec3(),
                ));
            }
            let (_, remap) = moved.appearance(overlay);
            let bounds = moved.mapped_bounds(remap.as_ref());
            if !box_visible(planes, bounds.min.as_vec3(), bounds.max.as_vec3()) {
                continue;
            }
            let transform = remap.map_or(instance.transform, |remap| remap.matrix() * instance.transform);
            let origin = transform.w_axis.truncate().as_vec3();
            let Some(key) = detail.key(key, model, prop.fade_max, origin) else {
                continue;
            };
            if let Some(frame) = culling.as_deref_mut() {
                frame.prop_hidden(bounds.min.as_vec3(), bounds.max.as_vec3(), true);
            }
            stats.models_drawn += 1;
            let [red, green, blue] = if prop.instanced { INSTANCE_TINT } else { [1.0; 3] };
            by_model.entry(key).or_default().push((
                ModelInstanceData {
                    transform: transform.as_mat4().to_cols_array(),
                    tint: [red, green, blue, 0.0],
                },
                bounds.center().as_vec3(),
            ));
        }
        let ghost = overlay
            .entity_ghost
            .as_ref()
            .filter(|_| within.is_none())
            .and_then(|ghost| Some((ghost, ghost.model.as_ref()?)))
            .filter(|(_, instance)| helpers || !instance.helper)
            .filter(|(_, instance)| self.gpu_models.get(&instance.key).is_some_and(Option::is_some));
        if let Some((ghost, instance)) = ghost {
            let [red, green, blue] = ENTITY_GHOST_TINT;
            by_model.entry(instance.key.as_str()).or_default().push((
                ModelInstanceData {
                    transform: instance.transform.as_mat4().to_cols_array(),
                    tint: [red, green, blue, 0.0],
                },
                ghost.bounds.center().as_vec3(),
            ));
        }
        if by_model.is_empty() {
            return (None, Vec::new());
        }
        let mut all = Vec::new();
        let mut ranges = Vec::with_capacity(by_model.len());
        let mut see_through = Vec::new();
        for (key, instances) in by_model {
            let start = all.len() as u32;
            let has_see_through = self.gpu_models.get(key).and_then(Option::as_ref).is_some_and(|model| {
                model
                    .meshes
                    .iter()
                    .any(|(material, _)| self.texture_for(material).alpha.see_through())
            });
            for (index, (instance, center)) in instances.into_iter().enumerate() {
                if has_see_through {
                    see_through.push(PropInView {
                        center,
                        model: key.to_owned(),
                        instance: start + index as u32,
                    });
                }
                all.push(instance);
            }
            ranges.push((key.to_owned(), start..all.len() as u32));
        }
        let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet model instances"),
            contents: bytemuck::cast_slice(&all),
            usage: wgpu::BufferUsages::VERTEX,
        });
        (Some((buffer, ranges)), see_through)
    }

    /// Whether the 3D views draw faces of `material` under `filter`; `None` asks about
    /// point entity boxes.
    pub fn draws_material(&self, material: Option<&str>, filter: ViewFilter) -> bool {
        !self.hides(&material.map_or_else(|| WHITE_KEY.to_owned(), material_key), filter)
    }

    /// Whether the faces of props with `material` show from behind under `filter`.
    pub fn draws_behind(&self, material: &str, filter: ViewFilter) -> bool {
        !filter.one_sided_props || self.texture_for(&material_key(material)).facts.two_sided
    }

    /// Whether the view being drawn shows the faces of props with `texture` from behind.
    fn shows_both_sides(&self, texture: &GpuTexture) -> bool {
        !self.one_sided_props || texture.facts.two_sided
    }

    /// The light props with `texture` add on top of themselves in the view being drawn,
    /// when they give off any now.
    fn emissive_of<'a>(&self, texture: &'a GpuTexture) -> Option<&'a emissive::EmissiveGpu> {
        texture.emissive.as_ref().filter(|emissive| self.shows_emissive && emissive.shines)
    }

    /// Whether faces of material `key` are left out of the 3D views: entity boxes while
    /// helpers are hidden, and tool, nodraw and sky faces while each of those is hidden.
    fn hides(&self, key: &str, filter: ViewFilter) -> bool {
        if key == WHITE_KEY {
            return !filter.helpers;
        }
        match self.texture_for(key).surface {
            Surface::Tool => !filter.tool_textures,
            Surface::Nodraw => !filter.nodraw,
            Surface::Sky => !filter.sky_textures,
            _ => false,
        }
    }

    /// Draws every visible prop's opaque meshes with `pipelines`: those of every model that
    /// show one side, then those that show both, and then the light the few with an
    /// emissive blend add on top. Their see-through ones are drawn later, sorted with the
    /// see-through faces.
    fn draw_models<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        pipelines: &'a ModelPipelines,
        (instances, ranges): &'a Batches,
        hidden: &dyn Fn(&str) -> bool,
        stats: &mut RenderStats,
    ) {
        let mut set = None;
        let mut two_sided = Vec::new();
        let mut glowing = Vec::new();
        pass.set_vertex_buffer(1, instances.slice(..));
        for (key, instance_range) in ranges {
            let Some(Some(model)) = self.gpu_models.get(key) else {
                continue;
            };
            pass.set_vertex_buffer(0, model.vertices.slice(..));
            pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
            for (material, range) in &model.meshes {
                let texture = self.texture_for(material);
                if texture.alpha.see_through() || hidden(material) {
                    continue;
                }
                if let Some(emissive) = self.emissive_of(texture) {
                    glowing.push((model, emissive, self.shows_both_sides(texture), range, instance_range));
                }
                if self.shows_both_sides(texture) {
                    two_sided.push((model, texture, range, instance_range));
                    continue;
                }
                pipelines.set_for(pass, false, &mut set);
                pass.set_bind_group(1, &texture.bind_group, &[]);
                pass.draw_indexed(range.clone(), 0, instance_range.clone());
            }
            stats.triangles_drawn += model.triangles * instance_range.len();
        }
        for (model, texture, range, instance_range) in two_sided {
            pipelines.set_for(pass, true, &mut set);
            pass.set_vertex_buffer(0, model.vertices.slice(..));
            pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_bind_group(1, &texture.bind_group, &[]);
            pass.draw_indexed(range.clone(), 0, instance_range.clone());
        }
        let mut set = None;
        for (model, emissive, both_sides, range, instance_range) in glowing {
            self.emissive.pipelines.set_for(pass, both_sides, &mut set);
            pass.set_vertex_buffer(0, model.vertices.slice(..));
            pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_bind_group(1, &emissive.group, &[]);
            pass.draw_indexed(range.clone(), 0, instance_range.clone());
        }
    }

    /// Brings the cached buffer of every brush edge up to the scene's geometry: just the
    /// edges of the meshes that changed when they still fit where the old ones were,
    /// otherwise everything.
    fn ensure_edges(&mut self, scene: &Scene) {
        let generation = scene.geometry_generation;
        if self.edges.as_ref().is_some_and(|edges| edges.generation == generation) {
            return;
        }
        if let Some(edges) = &mut self.edges {
            if rewrite_edges(&self.queue, edges, scene) {
                edges.generation = generation;
                return;
            }
        }
        let mut vertices = Vec::new();
        let mut slots = Vec::with_capacity(scene.meshes.len());
        for mesh in &scene.meshes {
            let start = vertices.len();
            push_edges(&mut vertices, &mesh.edges, None, mesh.color);
            slots.push((start as u32, (vertices.len() - start) as u32));
        }
        let count = vertices.len() as u32;
        let capacity = count + count / SPARE_EDGE_SHARE + SPARE_EDGES;
        let mut mesh = LineMesh::with_capacity(&self.device, "mallet edges", capacity);
        mesh.write(&self.queue, 0, &vertices);
        mesh.count = count;
        self.edges = Some(EdgeCache {
            generation,
            mesh,
            capacity,
            slots,
        });
    }

    /// Draws one 2D view into viewport slot `slot`'s image of `pixels` size; `points` is the viewport's size
    /// in layout points, which the view's zoom is measured in. Returns the image's view
    /// and whether it was recreated.
    ///
    /// Brush edges come from a cache shared by all three views, so panning and zooming
    /// only change a matrix, as do the prop model wireframes in `wires`, drawn when given.
    /// Handles' squares, the marquee and the label are left for the caller to draw on top.
    #[allow(clippy::too_many_arguments)]
    pub fn render_2d(
        &mut self,
        slot: usize,
        view: &View2D,
        points: Vec2,
        pixels: [u32; 2],
        scene: &Scene,
        overlay: &Overlay,
        grid: f64,
        wires: Option<&ModelWires>,
    ) -> (&wgpu::TextureView, bool) {
        let pixels = [pixels[0].max(1), pixels[1].max(1)];
        let recreated = ensure_target(
            &self.device,
            &self.uniform_layout,
            &mut self.targets[slot],
            pixels,
            false,
            false,
        );
        let look = view_style::current();
        let signature = signature(|hasher| {
            (slot, view.axis.axes(), pixels).hash(hasher);
            look.hash(hasher);
            (scene.geometry_generation, scene.selection_generation).hash(hasher);
            for value in [
                view.center.x,
                view.center.y,
                view.scale,
                grid,
                f64::from(points.x),
                f64::from(points.y),
            ] {
                value.to_bits().hash(hasher);
            }
            // The 3D camera's view pyramid is painted over this image afterwards, so the
            // image does not depend on it: flying the camera must not redraw every 2D view.
            let drawn = Overlay {
                view_camera: None,
                picture: None,
                listed_faces: Vec::new(),
                ..overlay.clone()
            };
            format!("{drawn:?}").hash(hasher);
            wires.map(|wires| (wires.still_key, wires.moving_key)).hash(hasher);
            scene.key_2d().hash(hasher);
        });
        self.reused[slot] = !recreated && self.signatures[slot] == Some(signature);
        if self.reused[slot] {
            return (&self.targets[slot].as_ref().expect("target exists").color_view, false);
        }
        self.signatures[slot] = Some(signature);
        let seen_only = scene.key_2d().is_some();
        if seen_only {
            self.update_seen_edges(scene, overlay);
        } else {
            self.seen_edges = None;
            self.update_edges(scene, overlay);
        }
        self.update_selection_edges(scene, overlay, look.selection);
        if let Some(wires) = wires {
            self.update_model_wires(wires);
        }

        let local = Rect::from_min_size(Pos2::ZERO, points);
        let mut under = Vec::new();
        for ([a, b], color) in view.grid_lines(local, grid).into_iter().chain(view.border_lines()) {
            push_edges(&mut under, &[[view.axis.lift(a), view.axis.lift(b)]], None, color);
        }
        let mut over = Vec::new();
        if let Some(handles) = &overlay.handles {
            for [a, b] in view.handle_outline(handles) {
                push_edges(&mut over, &[[view.axis.lift(a), view.axis.lift(b)]], None, look.handles);
            }
        }
        for ([a, b], color) in view.centre_crosses(local, scene, overlay) {
            push_edges(&mut over, &[[view.axis.lift(a), view.axis.lift(b)]], None, color);
        }
        for [a, b] in view.model_origins(local, scene, overlay) {
            push_edges(&mut over, &[[view.axis.lift(a), view.axis.lift(b)]], None, MODEL_ORIGIN_COLOR);
        }
        let mut tools = Vec::new();
        if let Some(block) = &overlay.block {
            push_edges(&mut tools, &box_edges(block), None, look.tool);
        }
        for cordon in &overlay.cordons {
            push_edges(&mut tools, &box_edges(&cordon.bounds), None, cordon_color(cordon));
        }
        if let Some(point) = overlay.entity {
            push_edges(&mut tools, &entity_marker_edges(point), None, look.tool);
        }
        if let Some(point) = overlay.origin_mark {
            push_edges(&mut tools, &entity_marker_edges(point), None, ORIGIN_MARK_COLOR);
        }
        push_edges(&mut tools, &overlay.agent_camera, None, AGENT_CAMERA_COLOR);
        if let Some(clip) = &overlay.clip {
            for (edge, color) in clip.edges_2d() {
                push_edges(&mut tools, &[edge], None, color);
            }
        }
        let under = self.line_mesh(&under);
        let over = self.line_mesh(&over);
        let tools = self.line_mesh(&tools);
        let target = self.targets[slot].as_ref().expect("target was just created");
        let matrix = orthographic(view, points);
        self.queue.write_buffer(
            &target.uniform_buffer,
            0,
            bytemuck::cast_slice(&view_uniform(matrix, None, 0.0, FaceGrid::default(), PLAIN_TONE)),
        );
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("mallet 2d"),
        });
        let layered = wires.is_some_and(|wires| self.update_wire_layer(slot, wires, matrix, pixels, &mut encoder));
        let selection = self.selection_edges.as_ref().and_then(|(_, mesh)| mesh.as_ref());
        let still_wires = self.wire_layers[slot].as_ref().filter(|_| layered);
        let moving_wires = wires
            .and(self.model_wires.1.as_ref())
            .and_then(|(_, batch)| batch.as_ref());
        let target = self.targets[slot].as_ref().expect("target was just created");
        {
            let mut pass = begin_pass(&mut encoder, target, &look);
            pass.set_pipeline(&self.flat_line_pipeline);
            pass.set_bind_group(0, &target.uniform_group, &[]);
            let map_edges = if seen_only {
                self.seen_edges.as_ref().and_then(|(_, mesh)| mesh.as_ref())
            } else {
                self.static_edges()
            };
            for lines in [under.as_ref(), map_edges].into_iter().flatten() {
                lines.draw(&mut pass);
            }
            if let Some(layer) = still_wires {
                self.wire_layer_pipelines.draw(&mut pass, layer);
                pass.set_bind_group(0, &target.uniform_group, &[]);
            }
            if let Some(batch) = moving_wires {
                pass.set_pipeline(&self.model_line_pipeline);
                self.draw_wires(&mut pass, batch);
            }
            pass.set_pipeline(&self.flat_line_pipeline);
            for lines in [over.as_ref(), selection, tools.as_ref()].into_iter().flatten() {
                lines.draw(&mut pass);
            }
        }
        self.queue.submit([encoder.finish()]);
        (
            &self.targets[slot].as_ref().expect("target exists").color_view,
            recreated,
        )
    }

    /// Copies the last rendered image of a viewport slot back from the GPU as RGBA bytes,
    /// row by row.
    pub fn read_pixels(&self, slot: usize) -> Option<(u32, u32, Vec<u8>)> {
        let target = self.targets.get(slot)?.as_ref()?;
        let [width, height] = target.size;
        let row = width * 4;
        let padded_row = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mallet readback"),
            size: u64::from(padded_row * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("mallet readback"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let _ = self.device.poll(wgpu::Maintain::Wait);
        receiver.recv().ok()?.ok()?;
        let mapped = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity((row * height) as usize);
        for line in mapped.chunks(padded_row as usize) {
            pixels.extend_from_slice(&line[..row as usize]);
        }
        drop(mapped);
        buffer.unmap();
        Some((width, height, pixels))
    }

    /// Starts loading, on background threads, every material in the scene that has not
    /// been seen yet. Faces show a grey stand-in until their texture arrives. The threads
    /// hand over one texture at a time and wait while [`LOADED_QUEUE`] of them are still
    /// to be uploaded, so loading a large map never holds more than a few in memory.
    fn load_textures(
        &mut self,
        scene: &Scene,
        materials: Option<&mut Materials>,
        models: &ModelCache,
        only: Option<&[usize]>,
    ) {
        let meshes: Vec<&WireMesh> = match only {
            Some(changed) => changed.iter().filter_map(|at| scene.meshes.get(*at)).collect(),
            None => scene.meshes.iter().collect(),
        };
        let model_materials = meshes.iter().copied()
            .filter_map(|mesh| models.get(&mesh.model.as_ref()?.key)?.as_ref())
            .flat_map(|model| {
                let lods = model.lods.iter().flat_map(|lod| &lod.meshes);
                model.meshes.iter().chain(lods).map(|mesh| mesh.material.as_str())
            });
        let blends: Vec<String> = meshes.iter().copied()
            .flat_map(|mesh| &mesh.faces)
            .filter(|face| face.displacement.is_some())
            .filter_map(|face| face.material.as_deref())
            .flat_map(|material| BLEND_LAYERS.map(move |layer| layer_key(&material_key(material), layer)))
            .collect();
        let wanted: HashSet<String> = meshes.iter().copied()
            .flat_map(|mesh| &mesh.faces)
            .filter_map(|face| face.material.as_deref())
            .chain(blends.iter().map(String::as_str))
            .chain(model_materials)
            .chain(
                meshes.iter().copied()
                    .filter_map(|mesh| Some(mesh.sprite.as_ref()?.material.as_str())),
            )
            .chain(scene.smoke.iter().map(|volume| volume.material.as_str()).filter(|material| !material.is_empty()))
            .map(material_key)
            .filter(|key| !self.textures.contains_key(key))
            .collect();
        if wanted.is_empty() {
            return;
        }
        let mut keys: Vec<String> = wanted.into_iter().filter(|key| !self.loading.contains(key)).collect();
        if keys.is_empty() {
            return;
        }
        keys.sort();
        let Some(materials) = materials else {
            for key in keys {
                self.textures.insert(key, None);
            }
            return;
        };
        self.spawn_loads(keys, materials.loader());
    }

    /// Loads the textures of `keys` on background threads. A key such as
    /// `sprites/fire#3` names an animation frame of a sprite, and one such as
    /// `nature/blendgrass#blend` the second texture of a blended material.
    fn spawn_loads(&mut self, keys: Vec<String>, loader: MaterialLoader) {
        self.loading.extend(keys.iter().cloned());
        self.spawn_loaders(keys, loader);
    }

    /// Drops the uploaded copies of `models`, such as `models/props/crate.mdl`, in every
    /// variant and level of detail, so they upload again once loaded again. `models` is
    /// sorted.
    pub fn forget_models(&mut self, models: &[String]) {
        let changed = |key: &str| {
            let path = key.split('#').next().unwrap_or(key);
            models.binary_search_by(|model| model.as_str().cmp(path)).is_ok()
        };
        self.gpu_models.retain(|key, _| !changed(key));
        self.model_wire_edges.retain(|key, _| !changed(key));
    }

    /// Loads the textures of the materials that use any of the `changed` game files
    /// again, as [`mallet_content::GameFs::changed_files`] reports them. The textures
    /// drawn now stay until the new ones arrive.
    pub fn reload_changed(&mut self, changed: &HashSet<String>, materials: &Materials) {
        let loader = materials.loader();
        self.reload_changed_particles(changed, &loader);
        let keys: Vec<String> = self
            .textures
            .keys()
            .filter(|key| key.as_str() != WHITE_KEY && key.as_str() != world_text::TEXTURE_KEY)
            .filter(|key| !self.loading.contains(*key))
            .cloned()
            .collect();
        let uses = mallet_content::parallel_map(&keys, |key| {
            let material = split_layer_key(key)
                .map(|(material, _)| material)
                .or_else(|| sprites::split_frame_key(key).map(|(material, _)| material))
                .unwrap_or(key);
            loader.uses_any(material, changed)
        });
        let mut keys: Vec<String> = keys
            .into_iter()
            .zip(uses)
            .filter_map(|(key, uses)| uses.then_some(key))
            .collect();
        if keys.is_empty() {
            return;
        }
        keys.sort();
        self.spawn_loaders(keys, loader);
    }

    /// Starts the background threads that load the textures of `keys`.
    fn spawn_loaders(&mut self, keys: Vec<String>, loader: MaterialLoader) {
        let (sender, receiver) = mpsc::sync_channel(LOADED_QUEUE);
        self.incoming.push(receiver);
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        let threads = cores.saturating_sub(1).clamp(1, MAX_LOADING_THREADS).min(keys.len());
        let keys = Arc::new(keys);
        let next = Arc::new(AtomicUsize::new(0));
        for _ in 0..threads {
            let (keys, next, sender) = (Arc::clone(&keys), Arc::clone(&next), sender.clone());
            let (loader, blocks) = (loader.clone(), self.blocks);
            let _ = std::thread::Builder::new()
                .name("mallet textures".to_owned())
                .spawn(move || {
                    while let Some(key) = keys.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let _time = crate::debug::timing::scope("load material");
                        if let Some((material, layer)) = split_layer_key(key) {
                            let (facts, maps) = (layer == 2)
                                .then(|| loader.load_blend_maps(material, blocks))
                                .flatten()
                                .map_or_else(
                                    || (MaterialFacts::opaque(), GlossMaps::default()),
                                    |(look, maps)| (MaterialFacts::blend_layer(&look, &maps), maps),
                                );
                            let loaded = loader.load_layer_mips(material, layer, blocks).map(|mips| (mips, facts));
                            if sender.send((key.clone(), loaded, maps)).is_err() {
                                return;
                            }
                            continue;
                        }
                        let (loaded, gloss) = match sprites::split_frame_key(key) {
                            Some((material, frame)) => (
                                sprites::load_frame(&loader, material, frame, blocks)
                                    .map(|mips| (mips, MaterialFacts::opaque())),
                                GlossMaps::default(),
                            ),
                            None => load_material(&loader, key, blocks),
                        };
                        let bottom = loaded.as_ref().and_then(|(_, facts)| facts.water.as_ref()?.bottom.as_deref());
                        if let Some(bottom) = bottom.map(material_key).filter(|bottom| bottom != key) {
                            let (loaded, gloss) = load_material(&loader, &bottom, blocks);
                            if loaded.is_some() && sender.send((bottom, loaded, gloss)).is_err() {
                                return;
                            }
                        }
                        if sender.send((key.clone(), loaded, gloss)).is_err() {
                            return;
                        }
                    }
                });
        }
    }

    /// The loaded texture of a mesh's editor sprite; `None` while it loads, when it could
    /// not be found, or when the mesh has no sprite, so the entity keeps its box.
    fn sprite_texture(&self, mesh: &WireMesh) -> Option<&GpuTexture> {
        let key = material_key(&mesh.sprite.as_ref()?.material);
        if self.loading.contains(&key) {
            return None;
        }
        self.textures.get(&key)?.as_ref()
    }

    /// Whether the textured view draws a mesh as its own shape instead of a box: an editor
    /// icon whose texture has loaded, or text with letters to show. The selection glow
    /// goes around such a shape, so it needs no box to show that it is selected.
    fn shows_own_shape(&self, mesh: &WireMesh) -> bool {
        let icon = mesh.sprite.as_ref().is_some_and(|sprite| sprite.game.is_none());
        let lettered = matches!(self.textures.get(world_text::TEXTURE_KEY), Some(Some(_)))
            && mesh.text.as_ref().is_some_and(|text| !text.glyphs().is_empty());
        (icon && self.sprite_texture(mesh).is_some()) || lettered
    }

    /// Builds the editor icons of point entities as quads facing the camera, parallel
    /// to the view plane as Hammer draws them. Each icon is as tall as the entity's box
    /// and keeps its texture's shape; selected ones are tinted and follow a move drag.
    /// They are blended by the texture's alpha and face the textured view's light, so
    /// they are drawn at full brightness. Sprites of the game's own are drawn by
    /// [`Self::frame_sprites`].
    ///
    /// Only the icons in view through `planes` are built: a map has a thousand of them,
    /// and a frame draws those in view alone.
    fn sprite_faces(
        &self,
        scene: &Scene,
        overlay: &Overlay,
        camera: &Camera3D,
        planes: &[Vec4; 6],
    ) -> Vec<TranslucentFace> {
        let forward = camera.forward();
        let right = camera.right();
        let up = right.cross(forward).normalize_or(DVec3::Z);
        let normal = Vec3::new(0.3, 0.5, 1.0).normalize().to_array();
        listed(scene, &self.mesh_lists.icons)
            .filter_map(|mesh| {
                let texture = self.sprite_texture(mesh)?;
                let (_, remap) = mesh.appearance(overlay);
                let bounds = mesh.mapped_bounds(remap.as_ref());
                let center = bounds.center();
                let half_height = bounds.size().max_element() * 0.5;
                let half_width = half_height * f64::from(texture.width / texture.height.max(1.0));
                let highlight = if mesh.selected { SELECTION_TINT } else { 0.0 };
                let tint = mesh.sprite.as_ref().map_or([255; 3], |sprite| sprite.tint);
                let [red, green, blue] = tint.map(|channel| (f32::from(channel) / 255.0).powf(2.2));
                let corner = |x: f64, y: f64| FaceVertex {
                    position: (center + right * (x * half_width) + up * (y * half_height))
                        .as_vec3()
                        .to_array(),
                    normal,
                    uv: [((x + 1.0) * 0.5) as f32, ((1.0 - y) * 0.5) as f32],
                    color: [red, green, blue, 1.0],
                    highlight,
                    alpha: [0.0, 1.0],
                    box_shade: 0.0,
                    face: NO_FACE,
                    weights: [0; 4],
                };
                let quad = [
                    corner(-1.0, -1.0),
                    corner(1.0, -1.0),
                    corner(1.0, 1.0),
                    corner(-1.0, 1.0),
                ];
                let middle = center.as_vec3();
                let (min, max) = quad.iter().fold((middle, middle), |(min, max), vertex| {
                    let point = Vec3::from_array(vertex.position);
                    (min.min(point), max.max(point))
                });
                if !box_visible(planes, min, max) {
                    return None;
                }
                Some(TranslucentFace::new(
                    center.as_vec3(),
                    material_key(&mesh.sprite.as_ref()?.material),
                    vec![quad[0], quad[1], quad[2], quad[0], quad[2], quad[3]],
                    mesh.owner,
                ))
            })
            .collect()
    }

    /// Draws the typeface's picture and sends it to the graphics card, the first time a
    /// map shows text. A picture the graphics card refuses is not asked for again, and
    /// the text keeps the rectangle around it alone.
    fn load_typeface(&mut self, scene: &Scene) {
        if self.textures.contains_key(world_text::TEXTURE_KEY) || scene.meshes.iter().all(|mesh| mesh.text.is_none()) {
            return;
        }
        let facts = MaterialFacts {
            alpha: AlphaMode::Blend(1.0),
            unlit: true,
            ..MaterialFacts::opaque()
        };
        let texture = world_text::typeface_picture()
            .and_then(|mips| self.upload_guarded((&mips, &GlossMaps::default()), facts, None));
        self.textures.insert(world_text::TEXTURE_KEY.to_owned(), texture);
    }

    /// Builds the letters of entities that show text, such as editor_text: one quad for
    /// each character, standing where the entity's angles put it, in the text's colour at
    /// full brightness. The quads are drawn from both sides, so text seen from behind
    /// shows mirrored instead of vanishing. Selected text is tinted and follows a drag.
    ///
    /// The letters are kept from frame to frame while the text entities, the selection
    /// and the typeface stay as they are; while a drag moves the selection they are built
    /// anew.
    fn text_faces(&mut self, scene: &Scene, overlay: &Overlay) -> Arc<Vec<TranslucentFace>> {
        let loaded = matches!(self.textures.get(world_text::TEXTURE_KEY), Some(Some(_)));
        let lists = &self.mesh_lists;
        let selected = signature(|hasher| {
            for text in lists.texts.iter().filter(|text| lists.selected.binary_search(text).is_ok()) {
                text.hash(hasher);
            }
        });
        let made_from = (lists.texts_generation, selected, loaded);
        if overlay.transform.is_some() {
            return Arc::new(self.build_text_faces(scene, overlay));
        }
        if let Some((_, faces)) = self.text_cache.as_ref().filter(|(known, _)| *known == made_from) {
            return Arc::clone(faces);
        }
        let faces = Arc::new(self.build_text_faces(scene, overlay));
        self.text_cache = Some((made_from, Arc::clone(&faces)));
        faces
    }

    /// The letters [`Self::text_faces`] keeps.
    fn build_text_faces(&self, scene: &Scene, overlay: &Overlay) -> Vec<TranslucentFace> {
        if !matches!(self.textures.get(world_text::TEXTURE_KEY), Some(Some(_))) {
            return Vec::new();
        }
        let normal = Vec3::new(0.3, 0.5, 1.0).normalize().to_array();
        listed(scene, &self.mesh_lists.texts)
            .filter_map(|mesh| {
                let text = mesh.text.as_ref()?;
                let (_, remap) = mesh.appearance(overlay);
                let highlight = if mesh.selected { SELECTION_TINT } else { 0.0 };
                let [red, green, blue] = text.color.map(|channel| (f32::from(channel) / 255.0).powf(2.2));
                let mut vertices = Vec::new();
                for glyph in text.glyphs() {
                    let corner = |at: usize| FaceVertex {
                        position: remap
                            .map_or(glyph.corners[at], |remap| remap.apply(glyph.corners[at]))
                            .as_vec3()
                            .to_array(),
                        normal,
                        uv: glyph.uv[at],
                        color: [red, green, blue, 1.0],
                        highlight,
                        alpha: [0.0, 1.0],
                        box_shade: 0.0,
                        face: NO_FACE,
                        weights: [0; 4],
                    };
                    vertices.extend([0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2].map(corner));
                }
                let center = mesh.mapped_bounds(remap.as_ref()).center().as_vec3();
                (!vertices.is_empty())
                    .then(|| TranslucentFace::new(center, world_text::TEXTURE_KEY.to_owned(), vertices, mesh.owner))
            })
            .collect()
    }

    /// Starts loading the texture of the picture a tool shows under the cursor, which
    /// the map may not use anywhere yet. Without a game to load it from, the picture
    /// shows the stand-in for a missing texture.
    fn load_ghost_texture(&mut self, overlay: &Overlay, loader: Option<&MaterialLoader>) {
        let Some(ghost) = &overlay.picture else {
            return;
        };
        let key = material_key(&ghost.material);
        if self.textures.contains_key(&key) || self.loading.contains(&key) {
            return;
        }
        match loader {
            Some(loader) => self.spawn_loads(vec![key], loader.clone()),
            None => {
                self.textures.insert(key, None);
            }
        }
    }

    /// The picture a tool shows under the cursor, as faces drawn like an overlay's but
    /// faded, and after everything else see-through, so it lies on top of the overlays
    /// already there. `eye` is where the camera is.
    fn ghost_faces(&self, overlay: &Overlay, eye: Vec3) -> Vec<TranslucentFace> {
        let Some(ghost) = &overlay.picture else {
            return Vec::new();
        };
        let key = material_key(&ghost.material);
        let texture = self.texture_for(&key);
        let alpha = ghost_alpha(texture.alpha);
        ghost
            .pieces
            .iter()
            .map(|piece| {
                let face = SceneFace {
                    material: Some(ghost.material.clone()),
                    vertices: piece.vertices.clone(),
                    normal: piece.normal,
                    uaxis: piece.uaxis,
                    vaxis: piece.vaxis,
                    side: None,
                    solid: None,
                    selected: false,
                    lightmap_scale: 16.0,
                    decal: true,
                    displacement: None,
                };
                let mut vertices = Vec::new();
                triangulate(&face, (NO_FACE, texture), [1.0; 3], 0.0, None, &mut vertices);
                for vertex in &mut vertices {
                    vertex.alpha = alpha;
                }
                let middle = piece.vertices.iter().sum::<DVec3>() / piece.vertices.len().max(1) as f64;
                let mut face = TranslucentFace::new(middle.as_vec3(), key.clone(), vertices, None);
                face.center = eye;
                face
            })
            .collect()
    }

    fn texture_for(&self, key: &str) -> &GpuTexture {
        if self.loading.contains(key) {
            return &self.loading_texture;
        }
        self.textures.get(key).and_then(Option::as_ref).unwrap_or(&self.missing)
    }

    /// Whether a mesh has a displacement with a `$seamless_scale` material, whose look goes
    /// by the normals it shares with its neighbours.
    fn shows_seamless(&self, mesh: &WireMesh) -> bool {
        mesh.faces
            .iter()
            .filter(|face| face.displacement.is_some())
            .filter_map(|face| face.material.as_deref())
            .any(|material| self.texture_for(&material_key(material)).facts.seamless.is_some())
    }

    /// Builds a vertex buffer for the faces of `meshes`. With `chunked`, brushes are
    /// grouped by which world cube their centre is in, so whole chunks can be culled.
    /// Translucent faces are always returned separately, for sorting.
    /// Brings the cached map faces up to the scene's geometry: just the chunks of
    /// retextured brushes when that is all that changed, otherwise everything.
    fn update_static_faces(&mut self, scene: &Scene) {
        if let Some(mut faces) = self.faces.take() {
            if let Some((changed, previous)) = changed_meshes(scene, faces.generation) {
                let joined = steps_since(scene, faces.generation).unwrap_or_default();
                let joined = joined.iter().flat_map(|step| &step.joined);
                let dirty: HashSet<[i32; 3]> = changed
                    .iter()
                    .filter_map(|at| scene.meshes.get(*at))
                    .chain(
                        joined
                            .filter_map(|at| scene.meshes.get(*at))
                            .filter(|mesh| self.shows_seamless(mesh)),
                    )
                    .filter(|mesh| !mesh.faces.is_empty())
                    .map(|mesh| &mesh.bounds)
                    .chain(&previous)
                    .filter(|bounds| !bounds.is_empty())
                    .map(chunk_cell)
                    .collect();
                if !dirty.is_empty() {
                    self.rebuild_cells(&mut faces, scene, &dirty);
                }
                faces.generation = scene.geometry_generation;
                self.faces = Some(faces);
                return;
            }
        }
        let cells = self.cell_faces(scene.meshes.iter(), None, 0.0, true);
        let opaque = self.upload_cells(&cells);
        let (mut translucent, translucent_cells) = gather_translucent(&cells);
        let translucent_buffer = self.upload_translucent(&mut translucent);
        self.faces = Some(StaticFaces {
            generation: scene.geometry_generation,
            built: self.next_face_stamp(),
            rebuilt: HashMap::new(),
            opaque,
            translucent,
            translucent_cells,
            translucent_buffer,
            cells,
        });
    }

    /// Counts one more making of cached face chunks and returns the count.
    fn next_face_stamp(&self) -> u64 {
        self.face_stamp.set(self.face_stamp.get() + 1);
        self.face_stamp.get()
    }

    /// Triangulates the chunks in `dirty` again and uploads the cached map faces anew.
    fn rebuild_cells(&self, faces: &mut StaticFaces, scene: &Scene, dirty: &HashSet<[i32; 3]>) {
        let stamp = self.next_face_stamp();
        faces.rebuilt.extend(dirty.iter().map(|cell| (*cell, stamp)));
        let rebuilt = self.cell_faces(
            scene
                .meshes
                .iter()
                .filter(|mesh| dirty.contains(&chunk_cell(&mesh.bounds))),
            None,
            0.0,
            true,
        );
        let see_through = |cells: &HashMap<[i32; 3], CellFaces>| {
            dirty
                .iter()
                .filter_map(|cell| cells.get(cell))
                .any(|cell| !cell.translucent.is_empty())
        };
        let translucent_changed = see_through(&faces.cells) || see_through(&rebuilt);
        faces.cells.retain(|cell, _| !dirty.contains(cell));
        faces.opaque.chunks.retain(|chunk| !dirty.contains(&chunk.cell));
        let apart = faces.opaque.chunks.iter().filter(|chunk| chunk.own.is_some()).count();
        if (apart + rebuilt.len()) * OWN_BUFFER_SHARE > faces.cells.len() + rebuilt.len() {
            faces.cells.extend(rebuilt);
            faces.opaque = self.upload_cells(&faces.cells);
        } else {
            for (at, cell) in &rebuilt {
                let single = HashMap::from([(*at, cell.clone())]);
                let FaceMesh { buffer, mut chunks } = self.upload_cells(&single);
                if let Some(mut chunk) = chunks.pop() {
                    chunk.own = Some(buffer);
                    faces.opaque.chunks.push(chunk);
                }
            }
            faces.cells.extend(rebuilt);
        }
        if !translucent_changed {
            return;
        }
        (faces.translucent, faces.translucent_cells) = gather_translucent(&faces.cells);
        faces.translucent_buffer = self.upload_translucent(&mut faces.translucent);
    }

    /// Puts the vertices of `faces` into one vertex buffer and records where each face's
    /// went, so a frame draws them from there without copying them.
    fn upload_translucent(&self, faces: &mut [TranslucentFace]) -> Option<wgpu::Buffer> {
        const VERTEX_SIZE: usize = std::mem::size_of::<FaceVertex>();
        let most = (self.device.limits().max_buffer_size / VERTEX_SIZE as u64) as usize;
        // Faces past the largest buffer the device allows stay out of it; a frame copies
        // those into its own buffer as it does a selection's.
        let mut count = 0usize;
        for face in faces.iter_mut() {
            face.uploaded = None;
            if count + face.vertices.len() <= most {
                count += face.vertices.len();
            }
        }
        if count == 0 {
            return None;
        }
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mallet translucent map faces"),
            size: (count * VERTEX_SIZE) as u64,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: true,
        });
        {
            let mut mapped = buffer.slice(..).get_mapped_range_mut();
            let mut written = 0usize;
            for face in faces.iter_mut() {
                if written + face.vertices.len() > count {
                    continue;
                }
                let bytes: &[u8] = bytemuck::cast_slice(&face.vertices);
                let start = written * VERTEX_SIZE;
                mapped[start..start + bytes.len()].copy_from_slice(bytes);
                let end = written + face.vertices.len();
                face.uploaded = Some(written as u32..end as u32);
                written = end;
            }
        }
        buffer.unmap();
        Some(buffer)
    }

    /// Brings the cached map faces up to the textures swapped in since they were built:
    /// a texture's size and the way its material uses alpha are baked into the faces
    /// drawn with it. Only the chunks using those materials are rebuilt while the cache
    /// still matches the map; otherwise it is dropped to be built anew. The next swap
    /// waits longer the longer this took.
    fn refresh_stale_faces(&mut self, scene: &Scene) {
        if self.stale.is_empty() {
            return;
        }
        let started = Instant::now();
        let stale = std::mem::take(&mut self.stale);
        self.drag_faces = None;
        let current = self
            .faces
            .take()
            .filter(|faces| faces.generation == scene.geometry_generation);
        let Some(mut faces) = current else {
            return;
        };
        let uses_stale = |cell: &CellFaces| {
            cell.by_texture.keys().any(|key| {
                stale.contains(key) || BLEND_LAYERS.iter().any(|layer| stale.contains(&layer_key(key, *layer)))
            }) || cell.translucent.iter().any(|face| {
                stale.contains(&face.key)
                    || BLEND_LAYERS
                        .iter()
                        .any(|layer| stale.contains(&layer_key(&face.key, *layer)))
            })
        };
        let mut dirty: HashSet<[i32; 3]> = faces
            .cells
            .iter()
            .filter(|(_, cell)| uses_stale(cell))
            .map(|(at, _)| *at)
            .collect();
        let sprites = scene.meshes.iter().filter(|mesh| {
            mesh.sprite
                .as_ref()
                .is_some_and(|sprite| stale.contains(&material_key(&sprite.material)))
        });
        dirty.extend(sprites.map(|mesh| chunk_cell(&mesh.bounds)));
        if !dirty.is_empty() {
            self.rebuild_cells(&mut faces, scene, &dirty);
        }
        self.faces = Some(faces);
        self.swap_interval = (started.elapsed() * SWAP_COST_FACTOR).clamp(SWAP_INTERVAL, MAX_SWAP_INTERVAL);
    }

    /// Keeps [`Self::drag_faces`] matching the scene while a drag hides the selection's
    /// own copy, and drops it otherwise. Only the chunks holding selected brushes are
    /// triangulated again, once per drag.
    fn update_drag_faces(&mut self, scene: &Scene, overlay: &Overlay) {
        if !overlay.hides_selection() {
            self.drag_faces = None;
            return;
        }
        let key = (scene.geometry_generation, scene.selection_generation);
        if self.drag_faces.as_ref().is_some_and(|faces| faces.key == key) {
            return;
        }
        let cells: HashSet<[i32; 3]> = scene
            .meshes
            .iter()
            .filter(|mesh| mesh.selected)
            .map(|mesh| chunk_cell(&mesh.bounds))
            .collect();
        let kept = scene
            .meshes
            .iter()
            .filter(|mesh| !mesh.selected && cells.contains(&chunk_cell(&mesh.bounds)));
        let rebuilt = self.cell_faces(kept, None, 0.0, true);
        let mesh = self.upload_cells(&rebuilt);
        self.drag_faces = Some(DragFaces { key, cells, mesh });
    }

    /// Keeps [`Self::brush_cells`] matching the scene.
    fn update_brush_cells(&mut self, scene: &Scene) {
        let generation = scene.geometry_generation;
        if self.brush_cells.as_ref().is_some_and(|(built, _)| *built == generation) {
            return;
        }
        let mut cells: HashMap<[i32; 3], (Vec3, Vec3)> = HashMap::new();
        let brushes = scene
            .meshes
            .iter()
            .filter(|mesh| mesh.owner.is_some() && mesh.model.is_none() && !mesh.bounds.is_empty());
        for mesh in brushes {
            let (min, max) = (mesh.bounds.min.as_vec3(), mesh.bounds.max.as_vec3());
            cells
                .entry(occlusion::cell(min, max))
                .and_modify(|(low, high)| {
                    *low = low.min(min);
                    *high = high.max(max);
                })
                .or_insert((min, max));
        }
        let cells = cells.into_iter().map(|(cell, (min, max))| (cell, min, max)).collect();
        self.brush_cells = Some((generation, cells));
    }

    /// Keeps [`Self::seen_edges`] matching the meshes the 2D views show, leaving the
    /// selection out while a drag draws it where it is going.
    fn update_seen_edges(&mut self, scene: &Scene, overlay: &Overlay) {
        let hiding = overlay.hides_selection();
        let key = signature(|hasher| {
            (scene.key_2d(), scene.geometry_generation, scene.selection_generation, hiding).hash(hasher);
        });
        if self.seen_edges.as_ref().is_some_and(|(built, _)| *built == key) {
            return;
        }
        let mut vertices = Vec::new();
        for mesh in scene.meshes_2d().filter(|mesh| !(hiding && mesh.selected)) {
            push_edges(&mut vertices, &mesh.edges, None, mesh.color);
        }
        self.seen_edges = Some((key, self.line_mesh(&vertices)));
    }

    /// The cells of the chunks in view that occlusion culling leaves out of this frame;
    /// none without `frame`. Every chunk in view is asked about again once it is drawn.
    fn occluded_chunks(
        &self,
        planes: &[Vec4; 6],
        frame: Option<&mut occlusion::Frame>,
        stats: &mut RenderStats,
    ) -> HashSet<[i32; 3]> {
        let mut occluded = HashSet::new();
        let Some(frame) = frame else {
            return occluded;
        };
        for (mesh, skipped) in self.opaque_faces() {
            let in_view = mesh.chunks.iter().filter(|chunk| {
                skipped.is_none_or(|cells| !cells.contains(&chunk.cell)) && box_visible(planes, chunk.min, chunk.max)
            });
            for chunk in in_view {
                if frame.chunk_hidden(chunk.cell, chunk.min, chunk.max) {
                    occluded.insert(chunk.cell);
                    stats.chunks_occluded += 1;
                }
            }
        }
        occluded
    }

    /// The opaque map faces to draw, each with the chunks of it to leave out: all of
    /// [`Self::faces`], or while a drag hides the selection, the chunks holding it swapped
    /// for copies without it.
    fn opaque_faces(&self) -> Vec<(&FaceMesh, Option<&HashSet<[i32; 3]>>)> {
        let Some(faces) = &self.faces else {
            return Vec::new();
        };
        match &self.drag_faces {
            Some(drag) => vec![(&faces.opaque, Some(&drag.cells)), (&drag.mesh, None)],
            None => vec![(&faces.opaque, None)],
        }
    }

    /// Keeps the edge caches matching the scene: [`Self::edges`] always, and while a drag
    /// hides the selection's own copy, [`Self::drag_edges`] too.
    fn update_edges(&mut self, scene: &Scene, overlay: &Overlay) {
        self.ensure_edges(scene);
        if !overlay.hides_selection() {
            self.drag_edges = None;
            return;
        }
        let key = (scene.geometry_generation, scene.selection_generation);
        if self.drag_edges.as_ref().is_none_or(|(built, _)| *built != key) {
            let mut vertices = Vec::new();
            for mesh in scene.meshes.iter().filter(|mesh| !mesh.selected) {
                push_edges(&mut vertices, &mesh.edges, None, mesh.color);
            }
            self.drag_edges = Some((key, self.line_mesh(&vertices)));
        }
    }

    /// The map's edges to draw: every edge, or while a drag hides the selection, every
    /// edge but the selection's, which the drag draws where it is going instead.
    fn static_edges(&self) -> Option<&LineMesh> {
        match &self.drag_edges {
            Some((_, mesh)) => mesh.as_ref(),
            None => self.edges.as_ref().map(|edges| &edges.mesh),
        }
    }

    fn face_mesh<'a>(
        &self,
        meshes: impl Iterator<Item = &'a WireMesh>,
        remap: Option<&Remap>,
        highlight: f32,
        chunked: bool,
    ) -> (FaceMesh, Vec<TranslucentFace>) {
        let cells = self.cell_faces(meshes, remap, highlight, chunked);
        let translucent = cells
            .values()
            .flat_map(|cell| cell.translucent.iter().cloned())
            .collect();
        (self.upload_cells(&cells), translucent)
    }

    /// Triangulates meshes into chunks by where their centres fall, or into one chunk.
    fn cell_faces<'a>(
        &self,
        meshes: impl Iterator<Item = &'a WireMesh>,
        remap: Option<&Remap>,
        highlight: f32,
        chunked: bool,
    ) -> HashMap<[i32; 3], CellFaces> {
        let mut chunks: HashMap<[i32; 3], CellFaces> = HashMap::new();
        for mesh in meshes {
            let bounds = mesh.mapped_bounds(remap);
            let cell = if chunked { chunk_cell(&bounds) } else { [0; 3] };
            let chunk = chunks.entry(cell).or_insert_with(|| CellFaces {
                min: Vec3::splat(f32::INFINITY),
                max: Vec3::splat(f32::NEG_INFINITY),
                by_texture: HashMap::new(),
                translucent: Vec::new(),
                water: Vec::new(),
            });
            chunk.min = chunk.min.min(bounds.min.as_vec3());
            chunk.max = chunk.max.max(bounds.max.as_vec3());
            if self.sprite_texture(mesh).is_some() {
                for face in sprite_marker(mesh) {
                    let texture = self.texture_for(WHITE_KEY);
                    let key = WHITE_KEY.to_owned();
                    triangulate(
                        &face,
                        (NO_FACE, texture),
                        [1.0, 1.0, 1.0],
                        highlight,
                        remap,
                        chunk.by_texture.entry(key).or_default(),
                    );
                }
                continue;
            }
            let tint = if mesh.faces.iter().any(|face| face.material.is_none()) {
                let [r, g, b, _] = egui::Rgba::from(mesh.color).to_array();
                [r, g, b]
            } else if mesh.instanced {
                INSTANCE_TINT
            } else {
                [1.0, 1.0, 1.0]
            };
            for (index, face) in mesh.faces.iter().enumerate() {
                let id = match (remap, mesh.first_face) {
                    (None, Some(first)) => first.saturating_add(index as u32),
                    _ => NO_FACE,
                };
                let key = face
                    .material
                    .as_deref()
                    .map_or_else(|| WHITE_KEY.to_owned(), material_key);
                let texture = self.texture_for(&key);
                if texture.is_water() {
                    let normal = remap.map_or(face.normal, |remap| remap.matrix.transform_vector3(face.normal));
                    let heights = face.vertices.iter().map(|point| remap.map_or(*point, |remap| remap.apply(*point)).z);
                    let top = heights.fold(f64::NEG_INFINITY, f64::max);
                    chunk.water.extend(water::WaterSurface::of_face(&key, normal, top, (bounds.min, bounds.max)));
                }
                chunk
                    .translucent
                    .extend(self.blend_layers(face, &key, texture, tint, highlight, remap, mesh.owner));
                if face.decal || texture.alpha.see_through() {
                    let mut vertices = Vec::new();
                    triangulate(face, (id, texture), tint, highlight, remap, &mut vertices);
                    let center = face.vertices.iter().sum::<DVec3>() / face.vertices.len().max(1) as f64;
                    let center = remap.map_or(center, |remap| remap.apply(center));
                    chunk
                        .translucent
                        .push(TranslucentFace::new(center.as_vec3(), key, vertices, mesh.owner));
                } else {
                    triangulate(
                        face,
                        (id, texture),
                        tint,
                        highlight,
                        remap,
                        chunk.by_texture.entry(key).or_default(),
                    );
                }
            }
        }
        chunks
    }

    /// The layers of a displacement whose material blends textures, drawn over its
    /// first texture like decals: its triangles again with each further texture, each
    /// vertex as opaque as that texture is there. A two-texture blend fades into its
    /// second texture by the vertex alpha; a `MultiBlend` shows its textures by
    /// their painted weights, so that layer `n` covers its weight's share of the first
    /// `n` weights and together they give the weighted mix. Layers are left out where
    /// nothing shows them, and while their texture loads or when the material has none.
    /// A material with a [`FourWayMix`] has no layers: its faces show the whole mix.
    #[allow(clippy::too_many_arguments)]
    fn blend_layers(
        &self,
        face: &SceneFace,
        key: &str,
        base: &GpuTexture,
        tint: [f32; 3],
        highlight: f32,
        remap: Option<&Remap>,
        owner: Option<Owner>,
    ) -> Vec<TranslucentFace> {
        let Some(surface) = face.displacement.as_ref().filter(|_| base.facts.four_way_mix.is_none()) else {
            return Vec::new();
        };
        let opacities: Vec<(usize, Vec<f32>)> = if base.facts.four_way {
            let Some(weights) = surface.weights.as_ref() else {
                return Vec::new();
            };
            BLEND_LAYERS
                .into_iter()
                .map(|layer| {
                    let shares = weights
                        .iter()
                        .map(|weights| {
                            let total: f64 = weights[..layer].iter().sum();
                            if total <= 1e-9 {
                                0.0
                            } else {
                                (weights[layer - 1] / total) as f32
                            }
                        })
                        .collect();
                    (layer, shares)
                })
                .collect()
        } else {
            vec![(2, surface.alphas.iter().map(|alpha| (alpha / 255.0) as f32).collect())]
        };
        let center = surface.bounds.center();
        let center = remap.map_or(center, |remap| remap.apply(center));
        let mut layers = Vec::new();
        for (layer, opacity) in opacities {
            if opacity.iter().all(|share| *share <= 0.0) {
                continue;
            }
            let layer_key = layer_key(key, layer);
            if self.loading.contains(&layer_key) {
                continue;
            }
            let Some(texture) = self.textures.get(&layer_key).and_then(Option::as_ref) else {
                continue;
            };
            let mut vertices = Vec::new();
            let look = Layer {
                texture,
                size: [base.width, base.height],
                opacity: Some(opacity.as_slice()),
            };
            displacement_triangles(face, surface, (NO_FACE, look), tint, highlight, remap, &mut vertices);
            if !vertices.is_empty() {
                layers.push(TranslucentFace::new(center.as_vec3(), layer_key, vertices, owner));
            }
        }
        layers
    }

    /// Puts every chunk's triangles into one vertex buffer, batched by texture. They are
    /// written straight into the buffer, so a large map's faces are not copied once more
    /// in memory on the way. Chunks that would take the buffer past the largest the device
    /// allows get a buffer of their own instead.
    fn upload_cells(&self, cells: &HashMap<[i32; 3], CellFaces>) -> FaceMesh {
        const VERTEX_SIZE: usize = std::mem::size_of::<FaceVertex>();
        let most = (self.device.limits().max_buffer_size / VERTEX_SIZE as u64) as usize;
        let size = |cell: &CellFaces| cell.by_texture.values().map(Vec::len).sum::<usize>();
        let mut shared = Vec::with_capacity(cells.len());
        let mut apart = Vec::new();
        let mut count = 0;
        for (at, cell) in cells {
            let n = size(cell);
            if count + n <= most {
                count += n;
                shared.push((at, cell));
            } else if n <= most {
                apart.push((at, cell));
            }
            // a chunk larger than any buffer the device allows cannot be drawn at all
        }
        // Writes a cell's batches into `mapped` from vertex `written` on and makes its chunk.
        let write = |mapped: &mut [u8], at: &[i32; 3], cell: &CellFaces, mut written: usize| {
            let mut keys: Vec<&String> = cell.by_texture.keys().collect();
            keys.sort();
            let mut batches = Vec::with_capacity(keys.len());
            let first = written;
            for key in keys {
                let bytes: &[u8] = bytemuck::cast_slice(&cell.by_texture[key]);
                let start = written * VERTEX_SIZE;
                mapped[start..start + bytes.len()].copy_from_slice(bytes);
                let end = written + bytes.len() / VERTEX_SIZE;
                batches.push((key.clone(), written as u32..end as u32));
                written = end;
            }
            let chunk = Chunk {
                cell: *at,
                min: cell.min,
                max: cell.max,
                batches,
                triangles: (written - first) / 3,
                water: cell.water.clone(),
                own: None,
            };
            (chunk, written)
        };
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mallet faces"),
            size: (count.max(1) * VERTEX_SIZE) as u64,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: true,
        });
        let mut built = Vec::with_capacity(cells.len());
        {
            let mut mapped = buffer.slice(..).get_mapped_range_mut();
            let mut written = 0;
            for (at, cell) in shared {
                let (chunk, end) = write(&mut mapped, at, cell, written);
                built.push(chunk);
                written = end;
            }
        }
        buffer.unmap();
        for (at, cell) in apart {
            let own = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mallet faces (chunk)"),
                size: (size(cell).max(1) * VERTEX_SIZE) as u64,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: true,
            });
            let (mut chunk, _) = write(&mut own.slice(..).get_mapped_range_mut(), at, cell, 0);
            own.unmap();
            chunk.own = Some(own);
            built.push(chunk);
        }
        FaceMesh { buffer, chunks: built }
    }

    fn line_mesh(&self, vertices: &[LineVertex]) -> Option<LineMesh> {
        if vertices.is_empty() {
            return None;
        }
        let count = vertices.len() as u32;
        let mut mesh = LineMesh::with_capacity(&self.device, "mallet lines", count);
        mesh.write(&self.queue, 0, vertices);
        mesh.count = count;
        Some(mesh)
    }
}

/// The value of a future that is ready at once, as wgpu's are outside a browser.
fn ready<T>(future: impl Future<Output = T>) -> Option<T> {
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

/// Hashes whatever `feed` writes, to fingerprint what a viewport image was drawn from.
/// Once this share of a face mesh's chunks, one in so many, have a vertex buffer of
/// their own, the whole mesh is uploaded into one buffer again, so that the memory of
/// the chunks they replaced is given back.
const OWN_BUFFER_SHARE: usize = 3;

/// The meshes that changed between geometry generation `from` and the scene's current
/// one, with the bounds each had before, when the scene remembers every step between
/// them ([`Scene::retextures`]); `None` when it does not and everything may have changed.
fn changed_meshes(scene: &Scene, from: u64) -> Option<(Vec<usize>, Vec<mallet_vmf::geometry::Bounds>)> {
    let steps = steps_since(scene, from)?;
    let changed = steps.iter().flat_map(|step| step.meshes.iter().copied()).collect();
    let previous = steps.iter().flat_map(|step| step.previous.iter().copied()).collect();
    Some((changed, previous))
}

/// Where the meshes that changed between geometry generation `from` and the scene's
/// current one were before, those without faces of their own included, as props are;
/// `None` when the scene does not remember every step between them.
fn places_left(scene: &Scene, from: u64) -> Option<Vec<mallet_vmf::geometry::Bounds>> {
    let steps = steps_since(scene, from)?;
    Some(steps.iter().flat_map(|step| step.places.iter().copied()).collect())
}

/// The steps of [`Scene::retextures`] that lead from geometry generation `from` to the
/// scene's current one; `None` when the scene does not remember them all, or is still
/// at `from`.
fn steps_since(scene: &Scene, from: u64) -> Option<Vec<&crate::scene::Retexture>> {
    let mut generation = from;
    let mut steps = Vec::new();
    for step in &scene.retextures {
        if step.from == generation {
            steps.push(step);
            generation = step.to;
        }
    }
    (generation == scene.geometry_generation && generation != from).then_some(steps)
}

/// The size of one [`LineVertex`] in a buffer.
const LINE_VERTEX_SIZE: u64 = std::mem::size_of::<LineVertex>() as u64;

/// The buffer of every edge is made this many vertices larger than the map needs, and
/// by one more for every so many it holds, for the edges of what is added later.
const SPARE_EDGES: u32 = 4096;
const SPARE_EDGE_SHARE: u32 = 8;

/// Writes the edges of the meshes that changed since `edges` was built into its buffer:
/// over a mesh's old edges, the rest of their place blanked, or after the last edge
/// when the mesh is new or has more of them. Returns `false` when the scene does not
/// remember what changed or the buffer is full, and everything has to be written anew.
fn rewrite_edges(queue: &wgpu::Queue, edges: &mut EdgeCache, scene: &Scene) -> bool {
    let Some((changed, _)) = changed_meshes(scene, edges.generation) else {
        return false;
    };
    if scene.meshes.len() < edges.slots.len() {
        return false;
    }
    edges.slots.resize(scene.meshes.len(), (0, 0));
    for at in changed {
        let Some(mesh) = scene.meshes.get(at) else {
            return false;
        };
        let (start, room) = edges.slots[at];
        let mut vertices = Vec::new();
        push_edges(&mut vertices, &mesh.edges, None, mesh.color);
        let count = vertices.len() as u32;
        if count <= room {
            vertices.resize(room as usize, bytemuck::Zeroable::zeroed());
            edges.mesh.write(queue, start, &vertices);
            continue;
        }
        if edges.mesh.count + count > edges.capacity {
            return false;
        }
        let blank = vec![bytemuck::Zeroable::zeroed(); room as usize];
        edges.mesh.write(queue, start, &blank);
        edges.mesh.write(queue, edges.mesh.count, &vertices);
        edges.slots[at] = (edges.mesh.count, count);
        edges.mesh.count += count;
    }
    true
}

/// What the selection's outline and tinted faces are built from: the map, the
/// selection, where a drag has taken it and its colour.
fn selection_key(scene: &Scene, overlay: &Overlay, color: Color32) -> u64 {
    signature(|hasher| {
        (scene.geometry_generation, scene.selection_generation, color).hash(hasher);
        if let Some(remap) = &overlay.transform {
            for value in remap.matrix.to_cols_array() {
                value.to_bits().hash(hasher);
            }
        }
    })
}

fn signature(feed: impl FnOnce(&mut DefaultHasher)) -> u64 {
    let mut hasher = DefaultHasher::new();
    feed(&mut hasher);
    hasher.finish()
}

/// Adds line-list vertices for edges, optionally remapped, in one colour.
fn push_edges(out: &mut Vec<LineVertex>, edges: &[[DVec3; 2]], remap: Option<&Remap>, color: Color32) {
    let color = egui::Rgba::from(color).to_array();
    for [a, b] in edges {
        for point in [a, b] {
            let point = remap.map_or(*point, |remap| remap.apply(*point));
            out.push(LineVertex {
                position: point.as_vec3().to_array(),
                color,
            });
        }
    }
}

/// Creates a viewport's image, or recreates it when its size changed or the slot switched
/// between 3D (with a depth buffer) and 2D. Returns whether it was recreated.
fn ensure_target(
    device: &wgpu::Device,
    uniform_layout: &wgpu::BindGroupLayout,
    slot: &mut Option<Target>,
    size: [u32; 2],
    with_depth: bool,
    gamma_view: bool,
) -> bool {
    if slot
        .as_ref()
        .is_some_and(|target| target.size == size && target.depth_view.is_some() == with_depth)
    {
        return false;
    }
    let extent = wgpu::Extent3d {
        width: size[0],
        height: size[1],
        depth_or_array_layers: 1,
    };
    let color = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mallet viewport color"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: if gamma_view && with_depth {
            &[sprites::GAMMA_FORMAT]
        } else {
            &[]
        },
    });
    let depth = with_depth.then(|| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mallet viewport depth"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    });
    let depth_view = depth
        .as_ref()
        .map(|depth| depth.create_view(&wgpu::TextureViewDescriptor::default()));
    let uniform = |label| {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: std::mem::size_of::<[f32; VIEW_UNIFORM_LEN]>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        (buffer, group)
    };
    let (uniform_buffer, uniform_group) = uniform("mallet viewport matrix");
    let (skybox_uniform_buffer, skybox_uniform_group) = uniform("mallet viewport skybox matrix");
    *slot = Some(Target {
        size,
        color_view: color.create_view(&wgpu::TextureViewDescriptor::default()),
        gamma_view: (gamma_view && with_depth).then(|| {
            color.create_view(&wgpu::TextureViewDescriptor {
                format: Some(sprites::GAMMA_FORMAT),
                ..Default::default()
            })
        }),
        color,
        depth,
        depth_view,
        uniform_buffer,
        uniform_group,
        skybox_uniform_buffer,
        skybox_uniform_group,
    });
    true
}

/// Starts drawing into a viewport target, cleared to the style's background.
fn begin_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, target: &'a Target, look: &ViewStyle) -> wgpu::RenderPass<'a> {
    cleared_pass(encoder, "mallet viewport", &target.color_view, target.depth_view.as_ref(), look)
}

/// Starts drawing into a picture and its depth buffer, cleared to the style's background.
fn cleared_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    label: &str,
    color: &'a wgpu::TextureView,
    depth: Option<&'a wgpu::TextureView>,
    look: &ViewStyle,
) -> wgpu::RenderPass<'a> {
    let background = egui::Rgba::from(look.background);
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: f64::from(background.r()),
                    g: f64::from(background.g()),
                    b: f64::from(background.b()),
                    a: 1.0,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: depth
            .map(|view| wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
        timestamp_writes: None,
        occlusion_query_set: None,
    })
}

/// Draws over the 3D skybox already in a viewport target's colour image, with a cleared
/// depth buffer, so the map always covers the skybox.
fn over_skybox_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, target: &'a Target) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("mallet viewport over skybox"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &target.color_view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: target
            .depth_view
            .as_ref()
            .map(|view| wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
        timestamp_writes: None,
        occlusion_query_set: None,
    })
}

/// Goes on drawing into a viewport target's colour image, seen through `view`, and its
/// depth buffer, keeping what is drawn already.
fn continue_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &'a wgpu::TextureView,
    target: &'a Target,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("mallet viewport sprites"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: target
            .depth_view
            .as_ref()
            .map(|view| wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
        timestamp_writes: None,
        occlusion_query_set: None,
    })
}

/// The six clipping planes of a view-projection matrix, each as `normal.xyz, distance`,
/// with normals pointing into the visible volume. wgpu's depth runs from 0 to 1.
fn frustum_planes(matrix: Mat4) -> [Vec4; 6] {
    let row = |index| matrix.row(index);
    [
        row(3) + row(0),
        row(3) - row(0),
        row(3) + row(1),
        row(3) - row(1),
        row(2),
        row(3) - row(2),
    ]
}

/// Whether any part of a box can be inside the frustum.
fn box_visible(planes: &[Vec4; 6], min: Vec3, max: Vec3) -> bool {
    planes.iter().all(|plane| {
        let farthest = Vec3::select(plane.truncate().cmpge(Vec3::ZERO), max, min);
        plane.truncate().dot(farthest) + plane.w >= 0.0
    })
}

/// Maps a 2D view's visible area onto clip space: its two axes become x and y, and the
/// depth axis is ignored.
fn orthographic(view: &View2D, points: Vec2) -> Mat4 {
    let [horizontal, vertical, _] = view.axis.axes();
    let scale_x = (2.0 * view.scale / f64::from(points.x.max(1.0))) as f32;
    let scale_y = (2.0 * view.scale / f64::from(points.y.max(1.0))) as f32;
    let mut columns = [[0.0f32; 4]; 4];
    columns[horizontal][0] = scale_x;
    columns[vertical][1] = scale_y;
    columns[3] = [
        -(view.center.x as f32) * scale_x,
        -(view.center.y as f32) * scale_y,
        0.5,
        1.0,
    ];
    Mat4::from_cols_array_2d(&columns)
}

/// A one-pixel picture of a single colour, for a texture `size` units wide and high.
fn flat(color: Color32, size: u32) -> Mips {
    Mips::from_rgba(
        (size, size),
        Level {
            width: 1,
            height: 1,
            data: color.to_array().to_vec(),
        },
    )
}

/// How many bindings a material's bind group has, and that of one that mixes four textures.
const MATERIAL_BINDINGS: usize = 7;
const FOUR_WAY_BINDINGS: usize = 9;

/// The colour of a bump map's pixel whose normal points straight out of the surface, with
/// the alpha that shows highlights in full.
const FLAT_BUMP: Color32 = Color32::from_rgb(128, 128, 255);

/// A bind group layout entry for one of the textures a material's shine reads.
fn gloss_texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// Uploads a texture's mip levels, as RGBA pixels or as the DXT blocks its file stores.
/// With `colors` its pixels are colours on screen, which the graphics card turns into
/// amounts of light; without, they are numbers read as they are, as bump maps and masks
/// hold.
fn texture_view(device: &wgpu::Device, queue: &wgpu::Queue, mips: &Mips, colors: bool) -> wgpu::TextureView {
    let (format, block_side, block_bytes) = match (mips.encoding, colors) {
        (Encoding::Rgba, true) => (COLOR_FORMAT, 1, 4),
        (Encoding::Bc1, true) => (wgpu::TextureFormat::Bc1RgbaUnormSrgb, 4, 8),
        (Encoding::Bc2, true) => (wgpu::TextureFormat::Bc2RgbaUnormSrgb, 4, 16),
        (Encoding::Bc3, true) => (wgpu::TextureFormat::Bc3RgbaUnormSrgb, 4, 16),
        (Encoding::Rgba, false) => (wgpu::TextureFormat::Rgba8Unorm, 1, 4),
        (Encoding::Bc1, false) => (wgpu::TextureFormat::Bc1RgbaUnorm, 4, 8),
        (Encoding::Bc2, false) => (wgpu::TextureFormat::Bc2RgbaUnorm, 4, 16),
        (Encoding::Bc3, false) => (wgpu::TextureFormat::Bc3RgbaUnorm, 4, 16),
    };
    let image = &mips.levels[0];
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mallet material"),
        size: wgpu::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips.levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, mip) in mips.levels.iter().enumerate() {
        let (columns, rows) = (mip.width.div_ceil(block_side), mip.height.div_ceil(block_side));
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &mip.data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(columns * block_bytes),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width: columns * block_side,
                height: rows * block_side,
                depth_or_array_layers: 1,
            },
        );
    }
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// Loads what material `key` is and its textures, for [`upload`]; without a texture when it
/// has none that can be read.
fn load_material(loader: &MaterialLoader, key: &str, blocks: bool) -> (Option<(Mips, MaterialFacts)>, GlossMaps) {
    let mut gloss = GlossMaps::default();
    let (material, mips) = loader.load_mips(key, blocks);
    let animated = material.frame_rate > 0.0;
    let extra = material.gloss.is_some()
        || material.diffuse_bump
        || animated
        || material.two_textures
        || material.detail.is_some()
        || material.four_way_mix.is_some()
        || material.emissive.is_some()
        || material.clouds
        || material.glow_mask != GlowMask::BaseAlpha;
    if extra && mips.is_some() {
        gloss = loader.load_gloss_maps(key, blocks);
    }
    let facts = MaterialFacts {
        alpha: material.alpha,
        surface: material.surface,
        self_illum: material.self_illum.filter(|_| {
            material.glow_mask != GlowMask::EnvmapMaskAlpha || gloss.glow_mask.is_some()
        }),
        unlit: material.unlit,
        sprite: material.sprite,
        frames: mips.as_ref().map_or(1, |mips| mips.frames.max(1)),
        water: material.water.clone(),
        four_way: material.four_way,
        four_way_mix: material.four_way_mix.map(|mix| shown_layers(mix, &gloss.layers)),
        seamless: material.seamless,
        four_way_bumps: [
            gloss.bump.is_some() && material.four_way_bump,
            gloss.second_bump.is_some(),
        ],
        base_transform: material.base_transform,
        diffuse_bump: material.diffuse_bump && gloss.bump.is_some(),
        ssbump: material.ssbump,
        gloss: material.gloss.map(|mut shine| {
            shine.bumped &= gloss.bump.is_some();
            shine
        }),
        model_tint: material.model_tint,
        tint_by_alpha: material.tint_by_alpha,
        motion: material.motion.clone(),
        frame_rate: material.frame_rate,
        two_textures: material.two_textures,
        detail: material.detail,
        glow_mask: material.glow_mask,
        emissive: material.emissive,
        half_lambert: material.half_lambert,
        two_sided: material.two_sided,
        blend_modulate: false,
        self_illum_fresnel: material.self_illum_fresnel,
        reflectivity: material.reflectivity.unwrap_or(DEFAULT_REFLECTIVITY),
    };
    (mips.map(|mips| (mips, facts)), gloss)
}

/// Uploads a material: its texture and the textures its shine reads, in `maps`, and its
/// uniform. `emissive` is the light it gives off when `lights.rad` lists its material.
fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    binding: &MaterialBinding<'_>,
    (mips, gloss): (&Mips, &GlossMaps),
    facts: MaterialFacts,
    emissive: Option<DVec3>,
) -> GpuTexture {
    let (width, height) = (mips.width as f32, mips.height as f32);
    let colors = facts.water.is_none();
    let view = texture_view(device, queue, mips, colors);
    let bump = gloss.bump.as_ref().map(|mips| texture_view(device, queue, mips, false));
    let mask = match &gloss.second {
        Some(second) => Some(texture_view(device, queue, second, true)),
        None => gloss.mask.as_ref().map(|mips| texture_view(device, queue, mips, false)),
    };
    let detail_colors = facts.detail.is_some_and(|detail| detail.blend.colors());
    let detail = gloss.detail.as_ref().map(|mips| texture_view(device, queue, mips, detail_colors));
    let glow_mask = gloss.glow_mask.as_ref().map(|mips| texture_view(device, queue, mips, false));
    let [layer2, layer3, layer4] = gloss
        .layers
        .each_ref()
        .map(|layer| layer.as_ref().map(|mips| texture_view(device, queue, mips, true)));
    let second_bump = gloss.second_bump.as_ref().map(|mips| texture_view(device, queue, mips, false));
    let material = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mallet material"),
        contents: bytemuck::cast_slice(&facts.uniform(emissive)),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let group = |view: &wgpu::TextureView, layout: &wgpu::BindGroupLayout, bindings: usize| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mallet material"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(binding.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: material.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(bump.as_ref().unwrap_or(binding.flat_bump)),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(
                        layer2.as_ref().or(mask.as_ref()).unwrap_or(binding.plain_mask),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(detail.as_ref().unwrap_or(binding.plain_mask)),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(
                        layer3.as_ref().or(glow_mask.as_ref()).unwrap_or(binding.plain_mask),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(layer4.as_ref().unwrap_or(binding.plain_mask)),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(second_bump.as_ref().unwrap_or(binding.flat_bump)),
                },
            ][..bindings],
        })
    };
    let bind_group = group(&view, binding.layout, MATERIAL_BINDINGS);
    let four_way =
        facts.four_way_mix.is_some().then(|| group(&view, binding.four_way_layout, FOUR_WAY_BINDINGS));
    let frames = if gloss.frames.is_empty() {
        Vec::new()
    } else {
        std::iter::once(bind_group.clone())
            .chain(gloss.frames.iter().map(|mips| {
                group(&texture_view(device, queue, mips, colors), binding.layout, MATERIAL_BINDINGS)
            }))
            .collect()
    };
    let emissive = facts.emissive.zip(gloss.emissive.as_ref()).map(|(blend, maps)| {
        emissive::EmissiveGpu::new(device, queue, binding.emissive_layout, binding.sampler, blend, maps)
    });
    let clouds = gloss.clouds.as_ref().map(|maps| {
        clouds::CloudsGpu::new(device, queue, binding.emissive_layout, binding.sampler, maps)
    });
    GpuTexture {
        emissive,
        clouds,
        bind_group,
        four_way,
        frames,
        width,
        height,
        alpha: facts.alpha,
        surface: facts.surface,
        facts,
        material,
    }
}

/// Hammer's pink and black checkerboard for missing textures.
fn checkerboard() -> Mips {
    const SIDE: u32 = 64;
    const CELL: u32 = 16;
    let data = (0..SIDE * SIDE)
        .flat_map(|index| {
            let (x, y) = (index % SIDE, index / SIDE);
            if (x / CELL + y / CELL).is_multiple_of(2) {
                [255, 0, 255, 255]
            } else {
                [0, 0, 0, 255]
            }
        })
        .collect();
    let size = MISSING_TEXTURE_SIZE as u32;
    Mips::from_rgba(
        (size, size),
        Level {
            width: SIDE,
            height: SIDE,
            data,
        },
    )
}

/// Half the size of the cube Hammer draws at the centre of an entity the game shows as
/// a sprite, such as env_sprite.
const SPRITE_MARKER_HALF: f64 = 2.0;

/// The plain white 4x4x4 cube Hammer draws at the centre of an entity the game shows as
/// a sprite, so the sprite can still be found and clicked when its picture is faint or
/// far away. Editor sprites such as the light bulb get no cube, as in Hammer.
fn sprite_marker(mesh: &WireMesh) -> Vec<SceneFace> {
    let game = mesh.sprite.as_ref().is_some_and(|sprite| sprite.game.is_some());
    let Some(origin) = mesh.origin.filter(|_| game) else {
        return Vec::new();
    };
    box_faces(&mallet_vmf::geometry::Bounds {
        min: origin - DVec3::splat(SPRITE_MARKER_HALF),
        max: origin + DVec3::splat(SPRITE_MARKER_HALF),
    })
}

/// Fans a convex face into triangles wound counter-clockwise as seen from outside, so
/// back-face culling hides faces seen from behind, as in Hammer. Texture coordinates follow
/// Source:
/// `u = (point · axis / scale + offset) / texture width`, and likewise for `v`, then the
/// material's `$basetexturetransform` moves them as the game's shader does. The normal
/// turns with a remap, so a rotated preview is lit the way it faces. Every vertex carries
/// the face's number `id`. The pieces of overlays and decals have axes that already run
/// from 0 to 1 across the picture, and are lifted a little off the face they lie on.
fn triangulate(
    face: &SceneFace,
    (id, texture): (u32, &GpuTexture),
    tint: [f32; 3],
    highlight: f32,
    remap: Option<&Remap>,
    out: &mut Vec<FaceVertex>,
) {
    let color = [tint[0], tint[1], tint[2], 1.0];
    let box_shade = if face.material.is_none() { BOX_SHADE } else { 0.0 };
    let normal = remap
        .map_or(face.normal, |remap| {
            remap.matrix.transform_vector3(face.normal).normalize_or(face.normal)
        })
        .as_vec3()
        .to_array();
    let coordinate = |point: DVec3, axis: &mallet_vmf::TexAxis, size: f32| {
        let scale = if axis.scale == 0.0 { 1.0 } else { axis.scale };
        let size = if face.decal { 1.0 } else { size };
        ((point.dot(axis.axis) / scale + axis.offset) / f64::from(size)) as f32
    };
    let lift = if face.decal {
        face.normal * DECAL_LIFT
    } else {
        DVec3::ZERO
    };
    let vertex = |point: DVec3| FaceVertex {
        position: remap
            .map_or(point + lift, |remap| remap.apply(point + lift))
            .as_vec3()
            .to_array(),
        normal,
        uv: texture.facts.base_transform.apply([
            coordinate(point, &face.uaxis, texture.width),
            coordinate(point, &face.vaxis, texture.height),
        ]),
        color,
        highlight,
        alpha: alpha_uniform(texture.alpha),
        box_shade,
        face: if face.decal { NO_FACE } else { id },
        weights: [0; 4],
    };
    if let Some(surface) = &face.displacement {
        let look = Layer {
            texture,
            size: [texture.width, texture.height],
            opacity: None,
        };
        return displacement_triangles(face, surface, (id, look), tint, highlight, remap, out);
    }
    let points = &face.vertices;
    if points.len() < 3 {
        return;
    }
    let counter_clockwise = (points[1] - points[0]).cross(points[2] - points[0]).dot(face.normal) >= 0.0;
    for index in 1..points.len() - 1 {
        let (second, third) = if counter_clockwise {
            (index, index + 1)
        } else {
            (index + 1, index)
        };
        out.push(vertex(points[0]));
        out.push(vertex(points[second]));
        out.push(vertex(points[third]));
    }
}

/// How a layer of a displacement is drawn: its texture, the size its texture coordinates
/// are divided by, which is the first texture's for every layer as in the game, and for
/// the layers over the first, how opaque each vertex is.
struct Layer<'a> {
    texture: &'a GpuTexture,
    size: [f32; 2],
    opacity: Option<&'a [f32]>,
}

/// A vertex's four painted weights, a byte for each.
fn painted_weights(weights: &[f64; 4]) -> [u8; 4] {
    weights.map(|weight| (weight * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// The triangles of a displacement, as [`triangulate`] makes those of a flat face: each
/// vertex is shaded by its own normal and takes its texture coordinates from where it
/// sits on the flat face, moved by the layer texture's own transform. A layer over the
/// first texture gives every vertex its opacity,
/// ignores the texture's own alpha, and leaves out triangles that do not show at all.
fn displacement_triangles(
    face: &SceneFace,
    surface: &DisplacementSurface,
    (id, layer): (u32, Layer<'_>),
    tint: [f32; 3],
    highlight: f32,
    remap: Option<&Remap>,
    out: &mut Vec<FaceVertex>,
) {
    let color = [tint[0], tint[1], tint[2], 1.0];
    let coordinate = |point: DVec3, axis: &mallet_vmf::TexAxis, size: f32| {
        let scale = if axis.scale == 0.0 { 1.0 } else { axis.scale };
        ((point.dot(axis.axis) / scale + axis.offset) / f64::from(size)) as f32
    };
    let opaque = alpha_uniform(layer.texture.alpha);
    let seamless = layer.texture.facts.seamless.is_some();
    let vertex = |index: usize| {
        let normal = if seamless { surface.joined_normal(index) } else { surface.normals[index] };
        let normal = remap.map_or(normal, |remap| {
            remap.matrix.transform_vector3(normal).normalize_or(normal)
        });
        let point = surface.positions[index];
        let alpha = match layer.opacity {
            Some(opacity) => [-1.0, opacity[index].clamp(f32::EPSILON, 1.0)],
            None => opaque,
        };
        FaceVertex {
            position: remap.map_or(point, |remap| remap.apply(point)).as_vec3().to_array(),
            normal: normal.as_vec3().to_array(),
            uv: layer.texture.facts.base_transform.apply([
                coordinate(surface.flat[index], &face.uaxis, layer.size[0]),
                coordinate(surface.flat[index], &face.vaxis, layer.size[1]),
            ]),
            color,
            highlight,
            alpha,
            box_shade: 0.0,
            face: id,
            weights: surface.weights.as_ref().map_or([0; 4], |weights| painted_weights(&weights[index])),
        }
    };
    for &[a, b, c] in surface.drawn_triangles().iter() {
        if layer
            .opacity
            .is_some_and(|opacity| [a, b, c].iter().all(|index| opacity[*index] <= 0.0))
        {
            continue;
        }
        out.push(vertex(a));
        out.push(vertex(b));
        out.push(vertex(c));
    }
}

/// The least an untextured face, such as a side of a point entity's box, is shaded by its
/// direction, so the box keeps its shape in the view that shades nothing else.
const BOX_SHADE: f32 = 0.8;

/// Floats in the view uniform the textured shaders read: the matrix, the eye, then the
/// shading and the grid on faces.
const VIEW_UNIFORM_LEN: usize = 28;
/// The exposure and curve of a view that shows textures as they are: neither.
const PLAIN_TONE: [f32; 2] = [1.0, 0.0];

/// The view uniform: the matrix, then the camera's position with 1 in w when there is a
/// camera, so water can work out how it is seen. Without one (the 2D views), w is 0.
/// `shade` is how strongly faces darken as they point away from the light, from 0 for
/// full brightness to 1, and `grid` is the grid drawn on brush faces.
/// `tone` is the exposure and 1 for the filmic curve, which the light props add on top of
/// themselves goes through as the lighting preview's own does.
fn view_uniform(
    matrix: Mat4,
    eye: Option<Vec3>,
    shade: f32,
    grid: FaceGrid,
    tone: [f32; 2],
) -> [f32; VIEW_UNIFORM_LEN] {
    let mut data = [0.0; VIEW_UNIFORM_LEN];
    data[..16].copy_from_slice(&matrix.to_cols_array());
    if let Some(eye) = eye {
        data[16..19].copy_from_slice(&eye.to_array());
        data[19] = 1.0;
    }
    data[20] = shade;
    data[21..24].copy_from_slice(&grid.spacings());
    data[24..26].copy_from_slice(&tone);
    data
}

/// The combined view and projection matrix for the camera, with the camera's horizontal
/// field of view. Nothing beyond the camera's draw distance is drawn, and the frustum's
/// far plane makes culling skip it too.
/// The key a model's level of detail `level` is uploaded under; level 0 is the model's
/// own key.
fn lod_key(key: &str, level: usize) -> String {
    format!("{key}#lod{level}")
}

/// Which of a model's levels of detail the game draws at LOD `metric`: the last whose
/// switch point the metric has reached, with 0 the full detail. `switches` holds the
/// switch points of the lower levels, from the most detailed down.
fn lod_level<'a>(switches: impl IntoIterator<Item = &'a f32>, metric: f32) -> usize {
    switches.into_iter().take_while(|switch| **switch <= metric).count()
}

/// Whether a prop with fade distance `fade_max` is past it at `distance`, so the game
/// does not draw it. A fade distance of zero or less never hides a prop.
fn faded(fade_max: f32, distance: f32) -> bool {
    fade_max > 0.0 && distance > fade_max
}

/// How the 3D view thins out props by distance, as the game does: hiding them past their
/// fade distance and drawing their lower levels of detail as they get small on screen.
#[derive(Clone, Copy, Debug)]
struct PropDetail {
    /// Where distances are measured from.
    eye: Vec3,
    /// Whether props past their fade distance are left out.
    fades: bool,
    /// The game's LOD metric per unit of distance, zero to always draw full detail. The
    /// metric is 100 divided by the height in pixels of a sphere half a unit across at
    /// the prop's origin, which is `200 * distance * tan(vertical fov / 2) / height`, or
    /// with the horizontal field of view, `200 * distance * tan(fov / 2) / width`.
    lod_per_unit: f32,
}

impl PropDetail {
    /// How the camera's view thins out props, for a view `width` pixels wide.
    fn new(filter: ViewFilter, camera: &Camera3D, width: u32) -> Self {
        let half = (camera.fov.clamp(1.0, 179.0).to_radians() * 0.5).tan() as f32;
        Self {
            eye: camera.position.as_vec3(),
            fades: filter.prop_fades,
            lod_per_unit: if filter.model_lods {
                200.0 * half / width.max(1) as f32
            } else {
                0.0
            },
        }
    }

    /// The same, measured from `eye`, such as where the camera stands in the 3D skybox.
    fn from(self, eye: Vec3) -> Self {
        Self { eye, ..self }
    }

    /// The key of the model to draw for a prop of `model`, uploaded under `key`, with its
    /// origin at `origin` and fade distance `fade_max`; `None` when it has faded out.
    fn key<'a>(&self, key: &'a str, model: &'a GpuModel, fade_max: f32, origin: Vec3) -> Option<&'a str> {
        let distance = origin.distance(self.eye);
        if self.fades && faded(fade_max, distance) {
            return None;
        }
        if self.lod_per_unit <= 0.0 || model.lods.is_empty() {
            return Some(key);
        }
        match lod_level(model.lods.iter().map(|(switch, _)| switch), distance * self.lod_per_unit) {
            0 => Some(key),
            level => Some(model.lods[level - 1].1.as_str()),
        }
    }
}

fn view_projection(camera: &Camera3D, aspect: f32) -> Mat4 {
    camera.view_projection(f64::from(aspect)).as_mat4()
}

/// The chunk a mesh's faces go into, by where its centre falls.
fn chunk_cell(bounds: &mallet_vmf::geometry::Bounds) -> [i32; 3] {
    (bounds.center() / CHUNK_SIZE).floor().as_ivec3().to_array()
}

/// How strongly faces the texture tool has selected are tinted red.
const FACE_TINT: f32 = 0.18;

/// The faces the texture tool has selected, as meshes holding just those faces and their
/// edges, so the selection tint and outline can draw them, and the numbers of the meshes
/// they were taken from, in mesh order. What instances place has no faces to pick, so
/// those meshes, most of a map built from instances, are not looked through.
fn selected_face_meshes(scene: &Scene) -> (Vec<u32>, Vec<WireMesh>) {
    scene
        .meshes
        .iter()
        .enumerate()
        .filter(|(_, mesh)| !mesh.selected && !mesh.instanced && mesh.faces.iter().any(|face| face.selected))
        .map(|(index, mesh)| {
            let faces: Vec<SceneFace> = mesh.faces.iter().filter(|face| face.selected).cloned().collect();
            let edges = faces.iter().flat_map(SceneFace::edges).collect();
            let picked = WireMesh {
                faces,
                edges,
                selected: true,
                first_face: None,
                shadowless: false,
                ..mesh.clone()
            };
            (index as u32, picked)
        })
        .unzip()
}

fn material_key(material: &str) -> String {
    material.replace('\\', "/").to_ascii_lowercase()
}

/// Pulls blended faces a few depth steps towards the camera, so overlays and decals
/// never flicker against the brush face they lie on, however far away it is.
const TRANSLUCENT_BIAS: wgpu::DepthBiasState = wgpu::DepthBiasState {
    constant: -8,
    slope_scale: -1.0,
    clamp: 0.0,
};

/// Adds a colour to what is there, as `SHADER_BLEND_ONE` twice does.
const ADDED_LIGHT: wgpu::BlendState = {
    let sum = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState { color: sum, alpha: sum }
};

/// The pipelines that draw map faces at one depth setting. Mixing four textures and
/// `$seamless_scale` have their own, so that the shader of every other face carries none of
/// it.
struct FacePipelines {
    plain: wgpu::RenderPipeline,
    four_way: wgpu::RenderPipeline,
    seamless: wgpu::RenderPipeline,
    four_way_seamless: wgpu::RenderPipeline,
}

/// Which of the [`FacePipelines`] draws a material: whether it mixes four textures, and
/// whether it is seamless.
type FaceKind = (bool, bool);

impl FacePipelines {
    /// Sets the pipeline that draws faces with `texture`, and the texture. `set` says which
    /// of the pipelines the pass draws with now, if with any.
    fn set_for(&self, pass: &mut wgpu::RenderPass<'_>, texture: &GpuTexture, set: &mut Option<FaceKind>) {
        let kind = (texture.four_way.is_some(), texture.facts.seamless.is_some());
        if *set != Some(kind) {
            pass.set_pipeline(match kind {
                (false, false) => &self.plain,
                (true, false) => &self.four_way,
                (false, true) => &self.seamless,
                (true, true) => &self.four_way_seamless,
            });
            *set = Some(kind);
        }
        pass.set_bind_group(1, texture.four_way.as_ref().unwrap_or(&texture.bind_group), &[]);
    }
}

/// The pipelines that draw props at one depth setting: one that leaves out the faces that
/// point away from the camera, as the game does, and one for materials that show both
/// sides.
struct ModelPipelines {
    one_sided: wgpu::RenderPipeline,
    two_sided: wgpu::RenderPipeline,
}

impl ModelPipelines {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        shader: &wgpu::ShaderModule,
        entries: (&str, &str),
        buffers: &[wgpu::VertexBufferLayout<'_>],
        depth: Depth,
    ) -> Self {
        let topology = wgpu::PrimitiveTopology::TriangleList;
        let make = |cull_back_faces| {
            pipeline(device, layout, shader, entries, buffers, topology, depth, cull_back_faces)
        };
        Self {
            one_sided: make(true),
            two_sided: make(false),
        }
    }

    /// Sets the pipeline for faces that show `both_sides` or only their front. `set` says
    /// which of the two the pass draws with now, if with either.
    fn set_for(&self, pass: &mut wgpu::RenderPass<'_>, both_sides: bool, set: &mut Option<bool>) {
        if *set != Some(both_sides) {
            pass.set_pipeline(if both_sides { &self.two_sided } else { &self.one_sided });
            *set = Some(both_sides);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    (vertex_entry, fragment_entry): (&str, &str),
    buffers: &[wgpu::VertexBufferLayout<'_>],
    topology: wgpu::PrimitiveTopology,
    depth: Depth,
    cull_back_faces: bool,
) -> wgpu::RenderPipeline {
    let depth_stencil = match depth {
        Depth::None => None,
        Depth::Test | Depth::Overdraw | Depth::Ignore | Depth::Translucent | Depth::Mask | Depth::Added => Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: matches!(depth, Depth::Test | Depth::Overdraw | Depth::Mask),
            depth_compare: match depth {
                Depth::Test | Depth::Translucent | Depth::Mask => wgpu::CompareFunction::Less,
                Depth::Overdraw | Depth::Added => wgpu::CompareFunction::LessEqual,
                _ => wgpu::CompareFunction::Always,
            },
            stencil: wgpu::StencilState::default(),
            bias: if depth == Depth::Translucent {
                TRANSLUCENT_BIAS
            } else {
                wgpu::DepthBiasState::default()
            },
        }),
    };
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
            topology,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: cull_back_faces.then_some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format: COLOR_FORMAT,
                blend: match depth {
                    Depth::Translucent => Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    Depth::Added => Some(ADDED_LIGHT),
                    _ => None,
                },
                write_mask: match depth {
                    Depth::Mask => wgpu::ColorWrites::empty(),
                    Depth::Added => wgpu::ColorWrites::COLOR,
                    _ => wgpu::ColorWrites::ALL,
                },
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

    #[test]
    fn steps_are_followed_only_while_the_scene_remembers_them_all() {
        use mallet_vmf::geometry::Bounds;
        let place = |at: f64| Bounds {
            min: glam::DVec3::splat(at),
            max: glam::DVec3::splat(at + 8.0),
        };
        let mut scene = Scene::default();
        let start = scene.geometry_generation;
        for (mesh, at) in [(3, 0.0), (5, 100.0)] {
            let from = scene.geometry_generation;
            scene.geometry_generation = from + 1;
            scene.retextures.push(crate::scene::Retexture {
                from,
                to: from + 1,
                meshes: vec![mesh],
                previous: vec![Bounds::EMPTY],
                places: vec![place(at)],
                joined: Vec::new(),
            });
        }
        assert_eq!(changed_meshes(&scene, start).map(|(meshes, _)| meshes), Some(vec![3, 5]));
        assert_eq!(places_left(&scene, start), Some(vec![place(0.0), place(100.0)]));
        assert_eq!(places_left(&scene, start + 1), Some(vec![place(100.0)]));
        assert_eq!(places_left(&scene, scene.geometry_generation), None, "nothing changed since");
        assert_eq!(places_left(&scene, start + 7), None, "a generation the scene never had");
    }

    #[test]
    fn a_face_grid_keeps_its_spacings_in_units() {
        assert_eq!(FaceGrid::new(16.0, 64, 1024).spacings(), [16.0, 64.0, 1024.0]);
        assert_eq!(FaceGrid::new(0.5, 64, 1024).spacings(), [0.5, 64.0, 1024.0]);
    }

    #[test]
    fn only_lines_of_the_face_grid_stand_out() {
        assert_eq!(FaceGrid::new(128.0, 64, 1024).spacings(), [128.0, 128.0, 1024.0]);
        assert_eq!(FaceGrid::new(48.0, 64, 0).spacings(), [48.0, 192.0, 0.0]);
    }

    #[test]
    fn no_size_gives_no_face_grid() {
        assert_eq!(FaceGrid::new(0.0, 64, 1024), FaceGrid::default());
        assert_eq!(FaceGrid::new(f64::NAN, 64, 1024), FaceGrid::default());
        assert_eq!(FaceGrid::default().spacings(), [0.0; 3]);
    }

    #[test]
    fn the_view_uniform_carries_the_face_grid_after_the_shading() {
        let data = view_uniform(Mat4::IDENTITY, None, 0.5, FaceGrid::new(8.0, 64, 1024), [2.0, 1.0]);
        assert_eq!(data[20..26], [0.5, 8.0, 64.0, 1024.0, 2.0, 1.0]);
    }

    #[test]
    fn lod_level_keeps_full_detail_up_close() {
        assert_eq!(lod_level(&[10.0, 20.0, 40.0], 5.0), 0);
        assert_eq!(lod_level(&[], 500.0), 0);
    }

    #[test]
    fn lod_level_takes_the_last_switch_point_reached() {
        assert_eq!(lod_level(&[10.0, 20.0, 40.0], 10.0), 1);
        assert_eq!(lod_level(&[10.0, 20.0, 40.0], 39.0), 2);
        assert_eq!(lod_level(&[10.0, 20.0, 40.0], 400.0), 3);
    }

    #[test]
    fn lod_keys_name_the_level() {
        assert_eq!(lod_key("models/props/bench.mdl", 2), "models/props/bench.mdl#lod2");
    }

    #[test]
    fn props_fade_only_past_a_positive_distance() {
        assert!(!faded(0.0, 100_000.0));
        assert!(!faded(-1.0, 100_000.0));
        assert!(!faded(2048.0, 2048.0));
        assert!(faded(2048.0, 2049.0));
    }

    #[test]
    fn line_spans_stay_in_one_buffer_when_they_fit() {
        assert_eq!(line_spans(4, 6, 100), vec![(0, 4, 0..6)]);
    }

    #[test]
    fn line_spans_split_where_a_buffer_ends() {
        assert_eq!(line_spans(96, 10, 100), vec![(0, 96, 0..4), (1, 0, 4..10)]);
    }

    #[test]
    fn line_spans_cross_several_buffers() {
        assert_eq!(
            line_spans(150, 260, 100),
            vec![(1, 50, 0..50), (2, 0, 50..150), (3, 0, 150..250), (4, 0, 250..260)]
        );
    }

    #[test]
    fn line_spans_of_nothing_write_nothing() {
        assert!(line_spans(7, 0, 100).is_empty());
    }

    #[test]
    fn a_four_texture_mix_takes_the_rows_its_shader_reads() {
        let mix = FourWayMix {
            luminance: [[0.1, 0.2], [0.3, 0.4], [0.5, 0.6], [0.7, 0.8]],
            share: [[1.1, 1.2], [1.3, 1.4], [1.5, 1.6]],
            scale: [[2.1, 2.2], [2.3, 2.4], [2.5, 2.6]],
            lean: [3.1, 3.2, 3.3],
            bump: [4.1, 4.2, 4.3],
            multiplies: [false, true],
            detail: [5.1, 5.2, 5.3],
        };
        let facts = MaterialFacts {
            four_way_mix: Some(mix),
            ..MaterialFacts::opaque()
        };
        let uniform = facts.uniform(None);
        let rows: Vec<&[f32]> = uniform[FOUR_WAY_UNIFORM..].chunks(4).collect();
        assert_eq!(rows[..3], [[0.1, 0.2, 0.3, 0.4], [0.5, 0.6, 0.7, 0.8], [1.1, 1.2, 1.3, 1.4]]);
        assert_eq!(rows[3..6], [[1.5, 1.6, 2.5, 2.6], [2.1, 2.2, 2.3, 2.4], [3.1, 3.2, 3.3, 0.0]]);
        assert_eq!(rows[6..], [[4.1, 4.2, 4.3, 0.0], [5.1, 5.2, 5.3, 1.0]]);
        assert_eq!(four_way_uniform(&mix, true)[23..25], [1.0, 1.0], "a second normal map keeps its full shape");
    }

    #[test]
    fn a_blends_second_texture_is_placed_and_patterned_as_its_first() {
        let look = Material {
            base_transform: TextureTransform::from_parts([0.5; 2], [2.0; 2], 0.0, [0.0; 2]),
            detail: Some(Detail {
                scale: [4.0; 2],
                factor: 0.5,
                blend: mallet_content::DetailBlend::Over,
                tint: [1.0; 3],
            }),
            ..Material::missing()
        };
        let plain = MaterialFacts::blend_layer(&look, &GlossMaps::default());
        assert_eq!(plain.base_transform, look.base_transform);
        assert_eq!(plain.detail, look.detail);
        assert!(!plain.blend_modulate);
        let maps = GlossMaps {
            glow_mask: Some(flat(Color32::WHITE, 1)),
            ..GlossMaps::default()
        };
        assert!(MaterialFacts::blend_layer(&look, &maps).blend_modulate);
    }

    #[test]
    fn a_seamless_scale_reaches_the_shaders_for_both_textures_of_a_blend() {
        assert_eq!(MaterialFacts::opaque().uniform(None)[70], 0.0);
        let look = Material {
            seamless: Some(0.005),
            ..Material::missing()
        };
        let second = MaterialFacts::blend_layer(&look, &GlossMaps::default());
        assert_eq!(second.seamless, Some(0.005));
        assert_eq!(second.uniform(None)[68..72], [0.0, 0.0, 0.005, 0.0]);
    }

    #[test]
    fn a_four_texture_mix_leaves_out_textures_that_did_not_load() {
        let loaded = || Some(flat(Color32::WHITE, 1));
        let mix = shown_layers(FourWayMix::default(), &[loaded(), None, loaded()]);
        assert_eq!(mix.share, [[0.0, 1.0], NEVER_SHOWN, [0.0, 1.0]]);
    }

    #[test]
    fn painted_weights_are_kept_as_bytes() {
        assert_eq!(painted_weights(&[0.0, 0.5, 1.0, 1.7]), [0, 128, 255, 255]);
    }

    /// A scene of point entities in a row, with a glow sprite and a text among them.
    fn row_of_points() -> Scene {
        let mut map = String::new();
        for number in 0..24 {
            let keys = match number {
                3 => "\"classname\" \"env_sprite\"\n\"model\" \"sprites/glow01.vmt\"",
                5 => "\"classname\" \"editor_text\"\n\"message\" \"Hello\"",
                _ => "\"classname\" \"info_target\"",
            };
            map += &format!(
                "entity\n{{\n\"id\" \"{}\"\n{keys}\n\"origin\" \"{} 0 0\"\n}}\n",
                number + 10,
                number * 64
            );
        }
        let vmf = mallet_vmf::Vmf::parse(&map).expect("the map parses");
        Scene::build(&vmf, &ModelCache::default(), None, &Default::default())
    }

    #[test]
    fn mesh_lists_follow_meshes_that_change_kind() {
        let mut scene = row_of_points();
        let glow = scene
            .meshes
            .iter()
            .find_map(|mesh| mesh.sprite.clone())
            .expect("the map has a sprite");
        assert!(glow.game.is_some());
        let text = scene
            .meshes
            .iter()
            .find_map(|mesh| mesh.text.clone())
            .expect("the map has a text");
        let dress = |mesh: &mut WireMesh, index: usize, kind: usize, shift: f64| {
            let prop = |key: &str, helper: bool, fade_max: f32| crate::scene::ModelInstance {
                key: key.to_owned(),
                transform: glam::DMat4::from_translation(DVec3::new(shift, index as f64, 0.0)),
                casts_shadows: true,
                helper,
                fade_max,
            };
            mesh.owner = Some(Owner::Entity(index as u32 + 10));
            mesh.model = None;
            mesh.sprite = None;
            mesh.text = None;
            mesh.bounds.min = DVec3::new(shift, index as f64, 0.0);
            mesh.bounds.max = mesh.bounds.min + DVec3::splat(16.0);
            match kind % 7 {
                1 => mesh.model = Some(prop("models/a.mdl", false, 0.0)),
                2 => mesh.model = Some(prop("models/b.mdl", true, 512.0)),
                3 => {
                    mesh.sprite = Some(crate::scene::Sprite {
                        game: None,
                        ..glow.clone()
                    })
                }
                4 => mesh.sprite = Some(glow.clone()),
                5 => mesh.text = Some(text.clone()),
                6 => mesh.owner = None,
                _ => {}
            }
        };
        let contents = |lists: &MeshLists| {
            let props: Vec<String> = lists
                .props
                .iter()
                .map(|row| {
                    format!(
                        "{} {} {} {} {} {:?} {:?} {:?} {:?} {:?}",
                        row.mesh,
                        lists.models[row.model as usize],
                        row.helper,
                        row.instanced,
                        row.fade_max,
                        row.min,
                        row.max,
                        row.center,
                        row.origin,
                        row.transform
                    )
                })
                .collect();
            (
                props,
                lists.icons.clone(),
                lists.game_sprites.clone(),
                lists.texts.clone(),
                lists.ownerless.clone(),
            )
        };
        for (index, mesh) in scene.meshes.iter_mut().enumerate() {
            dress(mesh, index, index, 0.0);
        }
        let mut lists = MeshLists::unmade();
        lists.remake(&scene);
        let made = contents(&lists);
        assert!(made.0.len() > 2 && !made.1.is_empty() && !made.2.is_empty() && !made.3.is_empty() && !made.4.is_empty());

        let (mut with_text, mut without_text) = (0, 0);
        for round in 1..=21usize {
            scene.geometry_generation += 1;
            if round % 5 == 0 {
                let mut added = scene.meshes[0].clone();
                dress(&mut added, scene.meshes.len(), 0, 0.0);
                scene.meshes.push(added);
            }
            let changed: Vec<usize> = (0..scene.meshes.len())
                .filter(|index| (index * 7 + round) % 11 == 0 || (round % 5 == 0 && index + 1 == scene.meshes.len()))
                .collect();
            let mut text_changed = false;
            for &index in &changed {
                let mesh = &mut scene.meshes[index];
                text_changed |= mesh.text.is_some();
                dress(mesh, index, index + round * (index % 5), round as f64 * 8.0);
                text_changed |= mesh.text.is_some();
            }
            for &index in &changed {
                lists.refresh(&scene, index);
            }
            let mut fresh = MeshLists::unmade();
            fresh.remake(&scene);
            assert_eq!(contents(&lists), contents(&fresh), "round {round}");
            assert_eq!(lists.texts_generation == scene.geometry_generation, text_changed, "round {round}");
            with_text += usize::from(text_changed);
            without_text += usize::from(!text_changed);
        }
        assert!(with_text > 2 && without_text > 2, "{with_text} rounds with a text, {without_text} without");
    }
}
