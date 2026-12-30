//! Resolves material names to the texture Hammer shows for them and how it uses alpha.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mallet_kv::{Block, Item, Pair};

use crate::filesystem::GameFile;
use crate::four_way::{FourWayKeys, FourWayMix};
use crate::motion::{Motion, Moved};
use crate::vpk::normalize;
use crate::vtf::{self, Image, Mips};
use crate::water::{Water, WaterKeys};
use crate::GameFs;

/// Largest side, in pixels, of the textures viewports show.
const MAX_TEXTURE_SIDE: u32 = 512;
/// How many `patch` materials may include each other before giving up.
const MAX_PATCH_DEPTH: usize = 8;
/// Alpha below which `$alphatest` materials are cut out when they set no reference.
const DEFAULT_ALPHA_TEST_REFERENCE: f32 = 0.5;
/// The sky colour water reflects at the horizon and straight up, for thumbnails. The
/// textured 3D view uses the same colours.
const WATER_HORIZON: [f32; 3] = [0.78, 0.86, 0.92];
const WATER_ZENITH: [f32; 3] = [0.32, 0.52, 0.82];
/// The mid-grey of the lines that divide a blended material's layers in its thumbnail.
const BLEND_LINE: [u8; 4] = [128, 128, 128, 255];

/// A texture ready for display. Shared, because many faces use the same one.
pub type Texture = Arc<Image>;

/// How a material's texture alpha is used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AlphaMode {
    /// Alpha is ignored.
    Opaque,
    /// Pixels with alpha below the reference are cut out (`$alphatest`).
    Test(f32),
    /// Blended over what is behind, with the texture's alpha times this opacity
    /// (`$translucent`, or `$alpha` below 1).
    Blend(f32),
    /// Added onto what is behind (`$additive`), so black is clear and bright parts glow,
    /// scaled by `opacity` and, when `texture_alpha` is set (`$translucent` as well), by
    /// the texture's alpha.
    Add { opacity: f32, texture_alpha: bool },
}

impl AlphaMode {
    /// Whether the material lets what is behind it show through, blended or added, so
    /// its faces are drawn after the rest, back to front, without hiding what follows.
    pub fn see_through(self) -> bool {
        matches!(self, Self::Blend(_) | Self::Add { .. })
    }
}

/// What a material's faces are to the compilers, from its `%compile` keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Surface {
    /// An ordinary surface.
    #[default]
    Normal,
    /// Sky (`%compilesky` or `%compile2Dsky`): the skybox shows through it and the sun
    /// shines in through it.
    Sky,
    /// Never drawn but solid, so it still blocks light: `%compilenodraw` and
    /// `%compileblocklight`.
    Nodraw,
    /// A tool face the compilers remove, invisible and letting light through: clip, hint,
    /// skip, trigger, origin, areaportal, occluder, ladder and the like.
    Tool,
}

/// `%compile` keys of tool materials whose faces the compilers remove.
const TOOL_KEYS: [&str; 14] = [
    "%compileclip",
    "%compilehint",
    "%compileskip",
    "%compiletrigger",
    "%compileorigin",
    "%compileareaportal",
    "%compileoccluder",
    "%compilenpcclip",
    "%playerclip",
    "%compileplayerclip",
    "%compileladder",
    "%compileinvisible",
    "%compilefog",
    "%compileblocklos",
];

/// Which way a sprite faces, from `$spriteorientation`, numbered as the game numbers them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SpriteOrientation {
    /// `parallel_upright`: stands straight up and turns about its vertical axis to face
    /// the way the camera looks. The game's default.
    #[default]
    ParallelUpright,
    /// `facing_upright`: stands straight up and turns about its vertical axis.
    FacingUpright,
    /// `vp_parallel`: always parallel to the screen.
    Parallel,
    /// `oriented`: fixed in the world by the entity's angles.
    Oriented,
    /// `vp_parallel_oriented`: parallel to the screen, turned on it by the entity's roll.
    ParallelOriented,
}

impl SpriteOrientation {
    fn from_number(number: i64) -> Self {
        match number {
            1 => Self::FacingUpright,
            2 => Self::Parallel,
            3 => Self::Oriented,
            4 => Self::ParallelOriented,
            _ => Self::ParallelUpright,
        }
    }
}

/// How the game draws a material as the sprite of an env_sprite, from its VMT.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpriteLook {
    /// Drawn by the `Sprite` shader, which blends as the entity's render mode says. Other
    /// shaders, such as `UnlitGeneric`, blend as the material itself says.
    pub sprite_shader: bool,
    pub orientation: SpriteOrientation,
    /// `$spriteorigin`: where the entity's origin lies on the sprite, as a share of its
    /// width from the left and of its height from the top.
    pub origin: [f32; 2],
    /// `$nosrgb`, on unless a `Sprite` material turns it off: the texture is read, tinted
    /// and blended in gamma space, as stored, rather than in linear light.
    pub gamma: bool,
    /// `$ignorevertexcolors`: the Additive render modes leave out the entity's colour.
    pub ignore_vertex_colors: bool,
    /// `$color` and `$alpha`, which tint the Additive render modes.
    pub color: [f32; 3],
    pub alpha: f32,
    /// `$ignorez`: drawn in front of everything.
    pub ignore_z: bool,
    /// `$vertexcolor` and `$vertexalpha`, with which other shaders take the entity's
    /// colour and opacity.
    pub vertex_color: bool,
    pub vertex_alpha: bool,
}

impl Default for SpriteLook {
    fn default() -> Self {
        Self {
            sprite_shader: false,
            orientation: SpriteOrientation::ParallelUpright,
            origin: [0.5, 0.5],
            gamma: false,
            ignore_vertex_colors: true,
            color: [1.0; 3],
            alpha: 1.0,
            ignore_z: false,
            vertex_color: false,
            vertex_alpha: false,
        }
    }
}

/// How a material shines: the highlights from lights that `VertexLitGeneric` gives models
/// with `$phong`, and the reflections of what is around it that `$envmap` gives models
/// and, through `LightmappedGeneric`, brushes.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Gloss {
    pub phong: Option<Phong>,
    pub reflection: Option<Reflection>,
    /// The material has a `$bumpmap` whose normals tilt the highlights and reflections.
    /// Not set for a self-shadowing bump map (`$ssbump`), which holds no normals.
    pub bumped: bool,
}

/// A material's `$phong` highlights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Phong {
    /// `$phongexponent`, how tight the highlights are; `None` reads it from the red of
    /// `$phongexponenttexture`, from 1 for black to 150 for white.
    pub exponent: Option<f32>,
    /// `$phongboost`, how bright the highlights are.
    pub boost: f32,
    /// `$phongfresnelranges`: how strong the highlights are seen straight on, in between
    /// and at a grazing angle.
    pub fresnel: [f32; 3],
    /// `$phongtint`, the highlights' colour.
    pub tint: [f32; 3],
    /// `$phongalbedotint` without a `$phongtint`: the green of `$phongexponenttexture`
    /// says how much the highlights take the base texture's colour.
    pub albedo_tint: bool,
    /// `$basemapalphaphongmask`: the base texture's alpha says where the highlights
    /// show, rather than the bump map's, and the bump map's normals are not used.
    pub base_alpha_mask: bool,
    /// `$invertphongmask`, which turns the mask of the reflections around.
    pub invert_mask: bool,
    /// `$rimlight`, a glow along the edges facing away.
    pub rim: Option<Rim>,
}

/// A material's `$rimlight`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rim {
    /// `$rimlightexponent`.
    pub exponent: f32,
    /// `$rimlightboost`.
    pub boost: f32,
    /// `$rimmask`: how much the alpha of `$phongexponenttexture` masks the glow.
    pub mask: f32,
}

/// A material's `$envmap` reflections.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reflection {
    /// `$envmaptint`, as the shader multiplies with it.
    pub tint: [f32; 3],
    /// `$envmapcontrast`, from 0 for the reflection as it is to 1 for its square.
    pub contrast: f32,
    /// `$envmapsaturation`, from 0 for grey to 1 for the reflection's own colours.
    pub saturation: f32,
    /// `$envmapfresnel`: how much the `$phongfresnelranges` weaken the reflection.
    pub fresnel: f32,
    /// `$fresnelreflection` on brushes: the share of the reflection that shows when the
    /// surface is seen straight on, rising to all of it at a grazing angle. 1 for models.
    pub straight_on: f32,
    pub mask: ReflectionMask,
}

/// Where a material's reflections show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReflectionMask {
    /// Everywhere.
    #[default]
    None,
    /// Where `$envmapmask` is bright.
    Texture,
    /// Where the base texture's alpha is low, as `$basealphaenvmapmask` reads it on
    /// models.
    InverseBaseAlpha,
    /// Where the base texture's alpha is high, as materials with `$phong` read it.
    BaseAlpha,
    /// Where the bump map's alpha is high (`$normalmapalphaenvmapmask`).
    BumpAlpha,
    /// Where the highlights of a material with `$phong` show.
    Phong,
}

/// A material's `$detail` texture: a small pattern repeated over the base texture to
/// give it grain up close.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detail {
    /// How many times the pattern repeats across one base texture, each way
    /// (`$detailscale`).
    pub scale: [f32; 2],
    /// `$detailblendfactor`, how much of the pattern shows.
    pub factor: f32,
    /// `$detailblendmode`, how the pattern is put onto the base texture.
    pub blend: DetailBlend,
    /// `$detailtint`, which the pattern is multiplied by.
    pub tint: [f32; 3],
}

/// How a `$detail` texture is put onto the base texture, as the engine's
/// `TextureCombine` does it for each `$detailblendmode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailBlend {
    /// Mode 0: the base is multiplied by twice the pattern, so mid grey leaves it alone.
    Modulate,
    /// Mode 1: the pattern is added.
    Add,
    /// Mode 2: the pattern covers the base where its own alpha is high.
    Over,
    /// Mode 3: the base, alpha included, fades into the pattern.
    Fade,
    /// Mode 4: the pattern shows where the base's alpha is low.
    Under,
    /// Modes 5 and 6: the pattern is added after lighting, so it glows.
    Glow,
    /// Mode 7: the base's alpha picks between the patterns in the detail's red and
    /// alpha, which then multiply the base as mode 0 does.
    TwoPatterns,
    /// Mode 8: the base is multiplied by the pattern.
    Multiply,
    /// Mode 9: the base's alpha is multiplied by the pattern's.
    MaskAlpha,
}

impl DetailBlend {
    /// The blend a `$detailblendmode` asks for; `None` for the modes that read the
    /// pattern as a self-shadowing bump map, which the editor does not draw.
    fn from_mode(mode: i64) -> Option<Self> {
        match mode {
            0 => Some(Self::Modulate),
            1 => Some(Self::Add),
            2 => Some(Self::Over),
            3 => Some(Self::Fade),
            4 => Some(Self::Under),
            5 | 6 => Some(Self::Glow),
            7 => Some(Self::TwoPatterns),
            8 => Some(Self::Multiply),
            9 => Some(Self::MaskAlpha),
            _ => None,
        }
    }

    /// The `$detailblendmode` number the shaders tell the blends apart by.
    pub fn mode(self) -> u32 {
        match self {
            Self::Modulate => 0,
            Self::Add => 1,
            Self::Over => 2,
            Self::Fade => 3,
            Self::Under => 4,
            Self::Glow => 5,
            Self::TwoPatterns => 7,
            Self::Multiply => 8,
            Self::MaskAlpha => 9,
        }
    }

    /// Whether the pattern's pixels are colours on screen. Mode 0 reads them as plain
    /// numbers, as the engine does.
    pub fn colors(self) -> bool {
        self != Self::Modulate
    }
}

/// How the glow of a `$selfillum` material changes with the angle it is seen at
/// (`$selfillumfresnel`), as the engine packs `$selfillumfresnelminmaxexp`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlowFresnel {
    pub scale: f32,
    pub bias: f32,
    pub exponent: f32,
    pub brightness: f32,
}

/// What says where a `$selfillum` material glows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlowMask {
    /// The base texture's alpha.
    #[default]
    BaseAlpha,
    /// Each colour of `$selfillummask`.
    Texture,
    /// The alpha of `$envmapmask`, with `$selfillum_envmapmask_alpha`: an eighth is
    /// the full glow, and more is brighter still.
    EnvmapMaskAlpha,
}

/// The light `VertexLitGeneric` adds on top of a finished model with
/// `$EmissiveBlendEnabled`: `$EmissiveBlendBaseTexture`, placed as the model's own
/// texture, times `$EmissiveBlendTexture`, which is read where the red and green of
/// `$EmissiveBlendFlowTexture` say. Neither the light on the model nor `$color2` changes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmissiveBlend {
    /// `$EmissiveBlendTint`, as an amount of light.
    pub tint: [f32; 3],
    /// `$EmissiveBlendStrength`, from 0, which switches it off, to 1.
    pub strength: f32,
    /// `$EmissiveBlendScrollVector`: how far `$EmissiveBlendTexture` moves in a second,
    /// in parts of its size.
    pub scroll: [f32; 2],
}

/// What `$EmissiveBlendScrollVector` is when a material leaves it out.
pub(crate) const DEFAULT_EMISSIVE_SCROLL: [f32; 2] = [0.11, 0.124];

impl EmissiveBlend {
    /// What the two textures are multiplied by.
    pub fn light(&self) -> [f32; 3] {
        self.tint.map(|channel| channel * self.strength)
    }

    /// The same with the values the material's proxies have given it.
    pub fn driven_by(mut self, moved: &Moved) -> Self {
        self.tint = moved.emissive_tint.unwrap_or(self.tint);
        self.strength = moved.emissive_strength.unwrap_or(self.strength);
        self.scroll = moved.emissive_scroll.unwrap_or(self.scroll);
        self
    }

    /// How far `$EmissiveBlendTexture` has moved after `seconds`. It repeats, so only the
    /// fraction is kept.
    pub fn offset(&self, seconds: f64) -> [f32; 2] {
        self.scroll
            .map(|rate| (f64::from(rate) * (seconds % EMISSIVE_CLOCK)).rem_euclid(1.0) as f32)
    }
}

/// The shader's clock for the scroll starts over after this many seconds.
const EMISSIVE_CLOCK: f64 = 1000.0;

/// How far the inner, middle and outer picture of a `VolumeClouds` material have turned
/// after `seconds`: the cosine and sine of each angle.
pub fn cloud_turns(seconds: f64) -> [[f32; 2]; 3] {
    [4.0, 2.0, 1.0].map(|speed| {
        let angle = (seconds * CLOUD_SPEED * speed) % std::f64::consts::TAU;
        [angle.cos() as f32, angle.sin() as f32]
    })
}

/// How fast the outer picture of a `VolumeClouds` material turns, in radians a second.
const CLOUD_SPEED: f64 = 0.065;

/// The textures of an [`EmissiveBlend`], as pictures or ready for a graphics card.
#[derive(Debug, Clone)]
pub struct EmissiveMaps<T> {
    /// `$EmissiveBlendBaseTexture`.
    pub base: T,
    /// `$EmissiveBlendFlowTexture`, which holds texture coordinates, not a colour.
    pub flow: T,
    /// `$EmissiveBlendTexture`.
    pub second: T,
}

/// What a model's glow is read from, besides its base texture, as small pictures.
#[derive(Debug, Clone, Default)]
pub struct GlowPictures {
    /// What says where a `$selfillum` material glows, unless it is the base texture's
    /// alpha.
    pub mask: Option<Texture>,
    pub emissive: Option<EmissiveMaps<Texture>>,
    /// The inner, middle and outer picture of a `VolumeClouds` material.
    pub clouds: Option<[Texture; 3]>,
}

/// The textures a material shows besides the first picture of its base texture, ready
/// for a graphics card: those its [`Gloss`] reads, and its animation's later frames.
#[derive(Debug, Clone, Default)]
pub struct GlossMaps {
    /// `$detail`.
    pub detail: Option<Mips>,
    /// What says where the material glows, unless its base texture does: the texture
    /// its [`GlowMask`] names.
    pub glow_mask: Option<Mips>,
    /// What an [`EmissiveBlend`] reads, when all three textures load.
    pub emissive: Option<EmissiveMaps<Mips>>,
    /// The inner, middle and outer picture of a `VolumeClouds` material, when all load.
    pub clouds: Option<[Mips; 3]>,
    /// The base texture's frames after the first, for a material an `AnimatedTexture`
    /// proxy plays.
    pub frames: Vec<Mips>,
    /// `$texture2` of an `UnlitTwoTexture` material, which the base texture is
    /// multiplied by.
    pub second: Option<Mips>,
    /// `$bumpmap`: normals, with the highlights' mask in its alpha.
    pub bump: Option<Mips>,
    /// `$phongexponenttexture` for materials with `$phong`, `$envmapmask` for the others.
    pub mask: Option<Mips>,
    /// Textures 2 to 4 of a material with a [`FourWayMix`], those that load.
    pub layers: [Option<Mips>; 3],
    /// `$bumpmap2` of such a material: the second texture's normals.
    pub second_bump: Option<Mips>,
}

impl GlossMaps {
    /// How many bytes the textures take together.
    pub fn bytes(&self) -> usize {
        self.bump.as_ref().map_or(0, Mips::bytes)
            + self.mask.as_ref().map_or(0, Mips::bytes)
            + self.second.as_ref().map_or(0, Mips::bytes)
            + self.detail.as_ref().map_or(0, Mips::bytes)
            + self.glow_mask.as_ref().map_or(0, Mips::bytes)
            + self.second_bump.as_ref().map_or(0, Mips::bytes)
            + self
                .emissive
                .as_ref()
                .map_or(0, |maps| maps.base.bytes() + maps.flow.bytes() + maps.second.bytes())
            + self.clouds.iter().flatten().map(Mips::bytes).sum::<usize>()
            + self.layers.iter().flatten().map(Mips::bytes).sum::<usize>()
            + self.frames.iter().map(Mips::bytes).sum::<usize>()
    }
}

/// A transform the shader applies to a texture's coordinates after they are worked out
/// from a face's axes, as `$basetexturetransform` sets it: an affine map of the
/// normalised coordinates, `uv' = matrix * uv + offset`.
///
/// The VMT writes it as `center cx cy scale sx sy rotate degrees translate tx ty`, which
/// is `uv' = Rotate(degrees) * (Scale(sx, sy) * (uv - center)) + center + translate`, the
/// matrix the Source SDK's texture transform builds. A keyword left out takes its default:
/// center `0.5 0.5`, scale `1 1`, rotate `0` and translate `0 0`. The VMT may instead
/// write the whole matrix as sixteen numbers in brackets, row by row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextureTransform {
    /// Rows of the 2 by 2 matrix.
    pub matrix: [[f32; 2]; 2],
    pub offset: [f32; 2],
}

impl Default for TextureTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl TextureTransform {
    /// Leaves coordinates as they are.
    pub const IDENTITY: Self = Self {
        matrix: [[1.0, 0.0], [0.0, 1.0]],
        offset: [0.0, 0.0],
    };

    /// The transform built from its parts: scale about `center`, rotate about it by
    /// `degrees` around Z, then move by `translate`.
    pub fn from_parts(center: [f32; 2], scale: [f32; 2], degrees: f32, translate: [f32; 2]) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let matrix = [[cos * scale[0], -sin * scale[1]], [sin * scale[0], cos * scale[1]]];
        let offset = std::array::from_fn(|row| {
            center[row] + translate[row] - matrix[row][0] * center[0] - matrix[row][1] * center[1]
        });
        Self { matrix, offset }
    }

    /// Reads a transform as a VMT writes it. Tabs, extra spaces, letter case and missing
    /// keywords are tolerated; `None` when the text says nothing usable.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.starts_with('[') {
            return Self::parse_matrix(text);
        }
        let tokens: Vec<&str> = text.split_whitespace().collect();
        let numbers_after = |index: usize, most: usize| -> Vec<f32> {
            tokens[index + 1..]
                .iter()
                .take(most)
                .map_while(|token| token.parse::<f32>().ok().filter(|value| value.is_finite()))
                .collect()
        };
        let pair = |numbers: Vec<f32>, default: [f32; 2]| match numbers.as_slice() {
            [x, y, ..] => [*x, *y],
            [both] => [*both, *both],
            [] => default,
        };
        let mut center = [0.5, 0.5];
        let mut scale = [1.0, 1.0];
        let mut degrees = 0.0;
        let mut translate = [0.0, 0.0];
        let mut found = false;
        for (index, token) in tokens.iter().enumerate() {
            match token.to_ascii_lowercase().as_str() {
                "center" => center = pair(numbers_after(index, 2), center),
                "scale" => scale = pair(numbers_after(index, 2), scale),
                "rotate" => degrees = numbers_after(index, 1).first().copied().unwrap_or(degrees),
                "translate" => translate = pair(numbers_after(index, 2), translate),
                _ => continue,
            }
            found = true;
        }
        found.then(|| Self::from_parts(center, scale, degrees, translate))
    }

    /// Reads the bracketed form: sixteen numbers, a 4 by 4 matrix row by row, of which the
    /// rows and columns for u and v and the translation column count.
    fn parse_matrix(text: &str) -> Option<Self> {
        let values: Vec<f32> = text
            .trim_matches(|c: char| c == '[' || c == ']' || c.is_whitespace())
            .split_whitespace()
            .map(|part| part.parse::<f32>().ok().filter(|value| value.is_finite()))
            .collect::<Option<_>>()?;
        if values.len() != 16 {
            return None;
        }
        Some(Self {
            matrix: [[values[0], values[1]], [values[4], values[5]]],
            offset: [values[3], values[7]],
        })
    }

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    /// The transform that undoes this one; `None` when it flattens the texture.
    pub fn inverse(&self) -> Option<Self> {
        let [[a, b], [c, d]] = self.matrix;
        let determinant = a * d - b * c;
        if determinant.abs() < 1e-9 {
            return None;
        }
        let matrix = [[d / determinant, -b / determinant], [-c / determinant, a / determinant]];
        let offset = matrix.map(|row| -(row[0] * self.offset[0] + row[1] * self.offset[1]));
        Some(Self { matrix, offset })
    }

    /// This transform of what `first` makes of the coordinates, as one transform.
    pub fn after(&self, first: &Self) -> Self {
        let matrix = self.matrix.map(|row| {
            [0, 1].map(|column| row[0] * first.matrix[0][column] + row[1] * first.matrix[1][column])
        });
        Self {
            matrix,
            offset: self.apply(first.offset),
        }
    }

    /// The transform as a VMT writes a whole matrix: sixteen numbers in brackets, row by
    /// row, which [`TextureTransform::parse`] reads back.
    pub fn text(&self) -> String {
        let [[a, b], [c, d]] = self.matrix;
        let [u, v] = self.offset;
        format!("[{a} {b} 0 {u} {c} {d} 0 {v} 0 0 1 0 0 0 0 1]")
    }

    /// Transforms normalised texture coordinates.
    pub fn apply(&self, uv: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|row| self.matrix[row][0] * uv[0] + self.matrix[row][1] * uv[1] + self.offset[row])
    }
}

/// What the editor needs to draw a material.
#[derive(Debug, Clone)]
pub struct Material {
    /// The texture's pixels, when they were loaded: [`MaterialLoader::load`] loads them,
    /// [`MaterialLoader::measure`] and the cache of [`Materials`] do not. `None` too when
    /// the material or its texture cannot be found or decoded.
    pub texture: Option<Texture>,
    /// Width and height of the full-size texture, used for texture coordinates; `None`
    /// when the material or its texture cannot be found.
    pub size: Option<[u32; 2]>,
    pub alpha: AlphaMode,
    pub surface: Surface,
    /// For `$selfillum` materials, the glow's tint (`$selfillumtint`); `glow_mask` says
    /// where it glows. `None` for one that names no mask and whose base texture has no
    /// alpha, as the game drops the glow then.
    pub self_illum: Option<[f32; 3]>,
    /// Materials with a `$bumpmap` and no `$phong` keep to the texture's alpha, as the
    /// engine's shader for them never reads a mask.
    pub glow_mask: GlowMask,
    /// The light a model adds on top of itself (`$EmissiveBlendEnabled`).
    pub emissive: Option<EmissiveBlend>,
    /// Models show three turning pictures in depth, as the `VolumeClouds` shader draws them.
    pub clouds: bool,
    /// `$selfillumfresnel` on models: the glow changes with the angle it is seen at.
    pub self_illum_fresnel: Option<GlowFresnel>,
    /// The material's `$detail` texture, when the editor draws its blend mode.
    pub detail: Option<Detail>,
    /// Drawn without lighting, as `UnlitGeneric` and sky materials are.
    pub unlit: bool,
    /// World units per texel of an `infodecal` that uses the material (`$decalscale`).
    pub decal_scale: f32,
    /// How the material looks as a sprite.
    pub sprite: SpriteLook,
    /// Set for water materials, which are shaded as water rather than as plain surfaces.
    pub water: Option<Water>,
    /// Blends four textures on displacements by the weights Hammer's Sculpt Blend
    /// paints, as the `Lightmapped_4WayBlend` and `MultiBlend` shaders do; other blended
    /// materials fade into their second texture by the displacement's alpha.
    pub four_way: bool,
    /// How a `Lightmapped_4WayBlend` material mixes its four textures; `None` for the
    /// others, `MultiBlend` among them, which reads other keys.
    pub four_way_mix: Option<FourWayMix>,
    /// Such a material has a normal map that shapes the light on it.
    pub four_way_bump: bool,
    /// Whether a non-layered surface reads its bump map for diffuse lighting.
    pub diffuse_bump: bool,
    /// The map stores weights for Source's three lighting directions.
    pub ssbump: bool,
    /// `$seamless_scale`: brush faces and displacements show the material's textures laid
    /// on from the three axes of the map, repeated this many times a unit, instead of along
    /// their texture axes. `None` for materials without the key and for shaders that do not
    /// read it that way.
    pub seamless: Option<f32>,
    /// `$basetexturetransform`, which the game applies to the texture coordinates of
    /// `$basetexture` after working them out from a face's axes in its own pixels. Not
    /// applied when the editor shows a `%tooltexture` instead.
    pub base_transform: TextureTransform,
    /// How the material shines on models; `None` for materials that neither have
    /// highlights nor reflect.
    pub gloss: Option<Gloss>,
    /// The colour models multiply the texture by, as an amount of light: `$color2`
    /// times `$color` for `VertexLitGeneric`, `$color` for the others.
    pub model_tint: [f32; 3],
    /// `$blendtintbybasealpha`: the tint shows as much as the texture's alpha says.
    pub tint_by_alpha: bool,
    /// `$halflambert` on a model: light wraps around it, so its unlit side is not black.
    pub half_lambert: bool,
    /// On models, faces show from behind too: `$nocull` is set, or the shader never leaves
    /// a side out. The game does not draw other materials' faces from behind.
    pub two_sided: bool,
    /// The proxies that move, pulse or recolour the material over time, when it has
    /// any the editor runs.
    pub motion: Option<Arc<Motion>>,
    /// How many frames of the base texture an `AnimatedTexture` proxy shows each second;
    /// zero for materials that show the first frame only.
    pub frame_rate: f32,
    /// An `UnlitTwoTexture` material with a `$texture2`: its base texture is multiplied
    /// by that second texture.
    pub two_textures: bool,
    /// The share of light the material bounces in each colour: `$reflectivity`, or else
    /// the average of its texture as the texture's header gives it. `None` when neither
    /// was read.
    pub reflectivity: Option<[f32; 3]>,
}

impl Material {
    /// A material that cannot be found: no texture, no size, drawn as plain and opaque.
    pub fn missing() -> Self {
        Self {
            texture: None,
            size: None,
            alpha: AlphaMode::Opaque,
            surface: Surface::Normal,
            self_illum: None,
            glow_mask: GlowMask::BaseAlpha,
            emissive: None,
            clouds: false,
            self_illum_fresnel: None,
            detail: None,
            unlit: false,
            decal_scale: 1.0,
            sprite: SpriteLook::default(),
            water: None,
            four_way: false,
            four_way_mix: None,
            four_way_bump: false,
            diffuse_bump: false,
            ssbump: false,
            seamless: None,
            base_transform: TextureTransform::IDENTITY,
            gloss: None,
            model_tint: [1.0; 3],
            tint_by_alpha: false,
            half_lambert: false,
            two_sided: false,
            motion: None,
            frame_rate: 0.0,
            two_textures: false,
            reflectivity: None,
        }
    }
}

/// Loads materials from a game's files, and caches what each one is and how large its
/// texture is. Pixels are not kept: a map can use a thousand materials, and the viewports
/// keep their own copies on the graphics card.
#[derive(Debug)]
pub struct Materials {
    loader: MaterialLoader,
    cache: HashMap<String, Material>,
    rectangles: HashMap<String, Option<Arc<str>>>,
}

/// Loads materials without caching. Cheap to clone and safe to send to worker threads,
/// so textures can stream in the background.
#[derive(Debug, Clone)]
pub struct MaterialLoader {
    filesystem: Arc<GameFs>,
}

/// Material keys that matter to the editor, collected from a VMT and the materials it
/// patches. `None` means the key was not set.
#[derive(Debug, Default, Clone)]
struct Properties {
    texture: Option<String>,
    /// Set with `texture`: whether it is the `%tooltexture` rather than `$basetexture`.
    /// A `%tooltexture` that names the base texture itself does not count.
    tool_texture: Option<bool>,
    /// `$basetexture`, whether or not a `%tooltexture` stands in for it.
    base_texture: Option<String>,
    /// `$basetexturetransform`.
    base_transform: Option<TextureTransform>,
    /// The second texture of a blended material (`$basetexture2`), which displacements
    /// fade into by their vertex alpha.
    second_texture: Option<String>,
    /// The third and fourth textures of a four-texture blend (`$basetexture3` and
    /// `$basetexture4`).
    third_texture: Option<String>,
    fourth_texture: Option<String>,
    four_way: FourWayKeys,
    seamless_scale: Option<f32>,
    translucent: Option<bool>,
    additive: Option<bool>,
    alpha_test: Option<bool>,
    alpha_test_reference: Option<f32>,
    alpha: Option<f32>,
    decal_scale: Option<f32>,
    self_illum: Option<bool>,
    self_illum_tint: Option<[f32; 3]>,
    self_illum_mask: Option<String>,
    /// `$selfillum_envmapmask_alpha`.
    self_illum_envmap_mask: Option<bool>,
    self_illum_fresnel: Option<bool>,
    /// `$selfillumfresnelminmaxexp`: the least and most glow and the exponent between.
    self_illum_fresnel_range: Option<[f32; 3]>,
    emissive: EmissiveKeys,
    detail: Option<String>,
    detail_scale: Option<[f32; 2]>,
    detail_factor: Option<f32>,
    detail_mode: Option<f32>,
    detail_tint: Option<[f32; 3]>,
    envmap: Option<bool>,
    /// Water to the texture browser: the `Water` shader, or one of the keys only water
    /// sets, such as those of the stand-ins for older graphics cards.
    water: bool,
    /// What the `Water` shader reads.
    water_keys: WaterKeys,
    /// A water material's normal map (`$normalmap`, or `$bumpmap`), which the water's
    /// ripples come from.
    normal_map: Option<String>,
    keywords: Option<String>,
    surface: Option<Surface>,
    /// The shader the material uses, lower case, such as `lightmappedgeneric`.
    shader: Option<String>,
    /// The hotspot `.rect` file (`%rectanglemap`), relative to `materials/` and without
    /// its extension.
    rectangle_map: Option<String>,
    /// What the surface is made of to the game (`$surfaceprop`), such as `concrete`.
    surface_prop: Option<String>,
    sprite: SpriteKeys,
    gloss: GlossKeys,
    /// `$color`.
    color: Option<[f32; 3]>,
    /// `$color2`, which only models read.
    color2: Option<[f32; 3]>,
    blend_tint_by_base_alpha: Option<bool>,
    half_lambert: Option<bool>,
    /// `$nocull`, which draws faces from behind too.
    no_cull: Option<bool>,
    mod2x: Option<bool>,
    /// `$blendmodulatetexture`, which shapes the edge between a blend's two textures.
    blend_modulate: Option<String>,
    /// `$refracttint`, the colour a `Refract` material gives what is seen through it.
    refract_tint: Option<[f32; 3]>,
    /// `$reflectivity`, the share of light the material bounces in each colour.
    reflectivity: Option<[f32; 3]>,
    /// The proxies the editor runs.
    motion: Option<Arc<Motion>>,
    /// The frame rate of an `AnimatedTexture` proxy on `$basetexture`.
    frame_rate: Option<f32>,
    /// `$texture2`, which `UnlitTwoTexture` multiplies the base texture by.
    texture2: Option<String>,
}

/// `animatedtextureframerate` when a proxy leaves it out.
const DEFAULT_FRAME_RATE: f32 = 15.0;
/// The most frames of an animated material the editor loads.
const MAX_ANIMATION_FRAMES: u32 = 64;

/// The frame rate of an `AnimatedTexture` proxy on the base texture, if the material
/// has one. The other proxies are [`Motion`]'s.
fn animation_frame_rate(block: &Block, texture: &str) -> Option<f32> {
    block
        .blocks_named("proxies")
        .flat_map(Block::blocks)
        .filter(|proxy| proxy.name.eq_ignore_ascii_case("animatedtexture"))
        .find(|proxy| {
            proxy
                .get("animatedtexturevar")
                .is_some_and(|name| name.trim().eq_ignore_ascii_case(texture))
        })
        .map(|proxy| {
            proxy
                .get("animatedtextureframerate")
                .and_then(|value| value.trim().parse::<f32>().ok())
                .unwrap_or(DEFAULT_FRAME_RATE)
        })
}

/// The VMT keys of an [`EmissiveBlend`]. `None` means the key was not set.
#[derive(Debug, Default, Clone)]
struct EmissiveKeys {
    enabled: Option<bool>,
    strength: Option<f32>,
    tint: Option<[f32; 3]>,
    scroll: Option<[f32; 2]>,
    base: Option<String>,
    flow: Option<String>,
    second: Option<String>,
}

impl EmissiveKeys {
    fn read(block: &Block) -> Self {
        let number = |key: &str| block.get(key).and_then(|value| value.trim().parse::<f32>().ok());
        Self {
            enabled: number("$emissiveblendenabled").map(|value| value != 0.0),
            strength: number("$emissiveblendstrength"),
            tint: block.get("$emissiveblendtint").and_then(material_color),
            scroll: block.get("$emissiveblendscrollvector").and_then(material_pair),
            base: texture_key(block, "$emissiveblendbasetexture"),
            flow: texture_key(block, "$emissiveblendflowtexture"),
            second: texture_key(block, "$emissiveblendtexture"),
        }
    }

    /// Takes every key `other` sets, keeping the rest.
    fn overridden_by(self, other: Self) -> Self {
        Self {
            enabled: other.enabled.or(self.enabled),
            strength: other.strength.or(self.strength),
            tint: other.tint.or(self.tint),
            scroll: other.scroll.or(self.scroll),
            base: other.base.or(self.base),
            flow: other.flow.or(self.flow),
            second: other.second.or(self.second),
        }
    }

    /// What the keys ask for, with the shader's values for those left out: no strength
    /// means none. `None` when it is not switched on or a texture is missing.
    fn blend(&self) -> Option<EmissiveBlend> {
        let textures = self.base.is_some() && self.flow.is_some() && self.second.is_some();
        (self.enabled == Some(true) && textures).then(|| EmissiveBlend {
            tint: self.tint.unwrap_or([1.0; 3]),
            strength: self.strength.unwrap_or(0.0).clamp(0.0, 1.0),
            scroll: self.scroll.unwrap_or(DEFAULT_EMISSIVE_SCROLL),
        })
    }

    /// The textures it reads.
    fn textures(&self) -> [&Option<String>; 3] {
        [&self.base, &self.flow, &self.second]
    }
}

/// The VMT keys that say how a material shines. `None` means the key was not set.
#[derive(Debug, Default, Clone)]
struct GlossKeys {
    phong: Option<bool>,
    exponent: Option<f32>,
    exponent_texture: Option<String>,
    boost: Option<f32>,
    fresnel_ranges: Option<[f32; 3]>,
    tint: Option<[f32; 3]>,
    albedo_tint: Option<bool>,
    base_alpha_mask: Option<bool>,
    invert_mask: Option<bool>,
    rim: Option<bool>,
    rim_exponent: Option<f32>,
    rim_boost: Option<f32>,
    rim_mask: Option<f32>,
    bump_map: Option<String>,
    envmap_tint: Option<[f32; 3]>,
    envmap_contrast: Option<f32>,
    envmap_saturation: Option<f32>,
    envmap_fresnel: Option<f32>,
    fresnel_reflection: Option<f32>,
    self_shadowed_bump: Option<bool>,
    envmap_mask: Option<String>,
    base_alpha_envmap_mask: Option<bool>,
    bump_alpha_envmap_mask: Option<bool>,
}

impl GlossKeys {
    fn read(block: &Block) -> Self {
        let number = |key: &str| block.get(key).and_then(|value| value.trim().parse::<f32>().ok());
        let flag = |key: &str| number(key).map(|value| value != 0.0);
        let color = |key: &str| block.get(key).and_then(material_color);
        Self {
            phong: flag("$phong"),
            exponent: number("$phongexponent"),
            exponent_texture: texture_key(block, "$phongexponenttexture"),
            boost: number("$phongboost"),
            fresnel_ranges: color("$phongfresnelranges"),
            tint: color("$phongtint"),
            albedo_tint: flag("$phongalbedotint"),
            base_alpha_mask: flag("$basemapalphaphongmask"),
            invert_mask: flag("$invertphongmask"),
            rim: flag("$rimlight"),
            rim_exponent: number("$rimlightexponent"),
            rim_boost: number("$rimlightboost"),
            rim_mask: number("$rimmask"),
            bump_map: texture_key(block, "$bumpmap"),
            envmap_tint: color("$envmaptint"),
            envmap_contrast: number("$envmapcontrast"),
            envmap_saturation: number("$envmapsaturation"),
            envmap_fresnel: number("$envmapfresnel"),
            fresnel_reflection: number("$fresnelreflection"),
            self_shadowed_bump: flag("$ssbump"),
            envmap_mask: texture_key(block, "$envmapmask"),
            base_alpha_envmap_mask: flag("$basealphaenvmapmask"),
            bump_alpha_envmap_mask: flag("$normalmapalphaenvmapmask"),
        }
    }

    /// Takes every key `other` sets, keeping the rest.
    fn overridden_by(self, other: Self) -> Self {
        Self {
            phong: other.phong.or(self.phong),
            exponent: other.exponent.or(self.exponent),
            exponent_texture: other.exponent_texture.or(self.exponent_texture),
            boost: other.boost.or(self.boost),
            fresnel_ranges: other.fresnel_ranges.or(self.fresnel_ranges),
            tint: other.tint.or(self.tint),
            albedo_tint: other.albedo_tint.or(self.albedo_tint),
            base_alpha_mask: other.base_alpha_mask.or(self.base_alpha_mask),
            invert_mask: other.invert_mask.or(self.invert_mask),
            rim: other.rim.or(self.rim),
            rim_exponent: other.rim_exponent.or(self.rim_exponent),
            rim_boost: other.rim_boost.or(self.rim_boost),
            rim_mask: other.rim_mask.or(self.rim_mask),
            bump_map: other.bump_map.or(self.bump_map),
            envmap_tint: other.envmap_tint.or(self.envmap_tint),
            envmap_contrast: other.envmap_contrast.or(self.envmap_contrast),
            envmap_saturation: other.envmap_saturation.or(self.envmap_saturation),
            envmap_fresnel: other.envmap_fresnel.or(self.envmap_fresnel),
            fresnel_reflection: other.fresnel_reflection.or(self.fresnel_reflection),
            self_shadowed_bump: other.self_shadowed_bump.or(self.self_shadowed_bump),
            envmap_mask: other.envmap_mask.or(self.envmap_mask),
            base_alpha_envmap_mask: other.base_alpha_envmap_mask.or(self.base_alpha_envmap_mask),
            bump_alpha_envmap_mask: other.bump_alpha_envmap_mask.or(self.bump_alpha_envmap_mask),
        }
    }

    /// The highlights `$phong` gives, with the shader's defaults for the keys left out.
    /// The shader only draws them for materials with a `$bumpmap` or with
    /// `$basemapalphaphongmask`.
    fn phong(&self) -> Option<Phong> {
        let base_alpha_mask = self.base_alpha_mask.unwrap_or(false);
        let drawn = self.phong.unwrap_or(false) && (self.bump_map.is_some() || base_alpha_mask);
        let tinted = self.tint.is_some_and(|tint| tint != [0.0; 3]);
        drawn.then(|| Phong {
            exponent: self.exponent.filter(|exponent| *exponent > 0.0),
            boost: self.boost.unwrap_or(1.0),
            fresnel: self.fresnel_ranges.unwrap_or(DEFAULT_FRESNEL_RANGES),
            tint: self.tint.filter(|tint| *tint != [0.0; 3]).unwrap_or([1.0; 3]),
            albedo_tint: self.albedo_tint.unwrap_or(false) && self.exponent_texture.is_some() && !tinted,
            base_alpha_mask,
            invert_mask: self.invert_mask.unwrap_or(false),
            rim: self.rim.unwrap_or(false).then(|| Rim {
                exponent: self.rim_exponent.unwrap_or(DEFAULT_RIM_EXPONENT).max(1.0),
                boost: self.rim_boost.unwrap_or(1.0),
                mask: if self.exponent_texture.is_some() {
                    self.rim_mask.unwrap_or(0.0)
                } else {
                    0.0
                },
            }),
        })
    }

    /// The reflections `$envmap` gives a material with these highlights. Materials with
    /// `$phong` mask them by the base texture's or the bump map's alpha and leave their
    /// colours alone; the others take `$envmaptint` as a colour on screen.
    fn reflection(&self, phong: Option<&Phong>) -> Reflection {
        let bump_alpha = self.bump_alpha_envmap_mask.unwrap_or(false) && self.bump_map.is_some();
        let tint = self.envmap_tint.unwrap_or([1.0; 3]);
        match phong {
            Some(_) => Reflection {
                tint,
                contrast: 0.0,
                saturation: 1.0,
                fresnel: self.envmap_fresnel.unwrap_or(0.0),
                straight_on: 1.0,
                mask: if bump_alpha {
                    ReflectionMask::Phong
                } else {
                    ReflectionMask::BaseAlpha
                },
            },
            None => Reflection {
                tint: tint.map(|channel| channel.max(0.0).powf(SCREEN_GAMMA)),
                contrast: self.envmap_contrast.unwrap_or(0.0),
                saturation: self.envmap_saturation.unwrap_or(1.0),
                fresnel: 0.0,
                straight_on: 1.0,
                mask: if bump_alpha {
                    ReflectionMask::BumpAlpha
                } else if self.envmap_mask.is_some() {
                    ReflectionMask::Texture
                } else if self.base_alpha_envmap_mask.unwrap_or(false) {
                    ReflectionMask::InverseBaseAlpha
                } else {
                    ReflectionMask::None
                },
            },
        }
    }

    /// The reflections `$envmap` gives a brush, as `LightmappedGeneric` draws them: the
    /// tint as it is written, and `$fresnelreflection`.
    fn brush_reflection(&self) -> Reflection {
        Reflection {
            tint: self.envmap_tint.unwrap_or([1.0; 3]),
            straight_on: self.fresnel_reflection.unwrap_or(1.0).clamp(0.0, 1.0),
            ..self.reflection(None)
        }
    }

    /// Whether the bump map holds normals the shaders can tilt a surface by.
    fn bumped(&self) -> bool {
        self.bump_map.is_some() && self.self_shadowed_bump != Some(true)
    }

    /// The texture [`GlossMaps::mask`] is read from.
    fn mask_texture(&self) -> Option<&String> {
        if self.phong().is_some() {
            self.exponent_texture.as_ref()
        } else {
            self.envmap_mask.as_ref()
        }
    }
}

/// `$phongfresnelranges` when a material leaves it out.
const DEFAULT_FRESNEL_RANGES: [f32; 3] = [0.0, 0.5, 1.0];
/// `$rimlightexponent` when a material leaves it out.
const DEFAULT_RIM_EXPONENT: f32 = 4.0;
/// The exponent that turns a colour on screen into an amount of light.
pub(crate) const SCREEN_GAMMA: f32 = 2.2;
/// How much a `Refract` material without a picture hides of what is behind it. The game
/// bends the view through it instead, which the editor does not draw.
const REFRACT_OPACITY: f32 = 0.2;
/// The side, in pixels, of the picture made for such a material.
const REFRACT_SIDE: u32 = 64;
/// `$detailscale` when a material leaves it out.
const DEFAULT_DETAIL_SCALE: f32 = 4.0;

/// The VMT keys that say how a material looks as a sprite. `None` means the key was not
/// set.
#[derive(Debug, Default, Clone)]
struct SpriteKeys {
    orientation: Option<String>,
    /// `$spriteorigin` as written, which counts only when it is a `[x y]` vector.
    origin: Option<String>,
    no_srgb: Option<bool>,
    ignore_vertex_colors: Option<bool>,
    color: Option<[f32; 3]>,
    ignore_z: Option<bool>,
    vertex_color: Option<bool>,
    vertex_alpha: Option<bool>,
}

impl SpriteKeys {
    fn read(block: &Block) -> Self {
        let flag = |key: &str| {
            block
                .get(key)
                .and_then(|value| value.trim().parse::<f32>().ok())
                .map(|value| value != 0.0)
        };
        Self {
            orientation: block
                .get("$spriteorientation")
                .map(|value| value.trim().to_ascii_lowercase()),
            origin: block.get("$spriteorigin").map(str::to_owned),
            no_srgb: flag("$nosrgb"),
            ignore_vertex_colors: flag("$ignorevertexcolors"),
            color: block.get("$color").and_then(material_color),
            ignore_z: flag("$ignorez"),
            vertex_color: flag("$vertexcolor"),
            vertex_alpha: flag("$vertexalpha"),
        }
    }

    fn overridden_by(self, other: Self) -> Self {
        Self {
            orientation: other.orientation.or(self.orientation),
            origin: other.origin.or(self.origin),
            no_srgb: other.no_srgb.or(self.no_srgb),
            ignore_vertex_colors: other.ignore_vertex_colors.or(self.ignore_vertex_colors),
            color: other.color.or(self.color),
            ignore_z: other.ignore_z.or(self.ignore_z),
            vertex_color: other.vertex_color.or(self.vertex_color),
            vertex_alpha: other.vertex_alpha.or(self.vertex_alpha),
        }
    }

    /// The look the game gives these keys. The `Sprite` shader turns the orientation's
    /// name into its number and defaults `$spriteorigin` to the top left corner, as its
    /// parameter's default is `[0 0 0]`; under other shaders the orientation is read as a
    /// number, so a name counts as 0, and the origin defaults to the centre. The particle
    /// shaders, `ParticleSphere` and `SpriteCard`, always take the vertex colour and alpha
    /// a particle is drawn with, whatever `$vertexcolor` and `$vertexalpha` say.
    fn look(&self, shader: Option<&str>, alpha: Option<f32>) -> SpriteLook {
        let sprite_shader = shader == Some("sprite");
        let particle_shader = matches!(shader, Some("particlesphere" | "spritecard"));
        let orientation = match self.orientation.as_deref() {
            None => SpriteOrientation::ParallelUpright,
            Some(name) if sprite_shader => match name {
                "facing_upright" => SpriteOrientation::FacingUpright,
                "vp_parallel" => SpriteOrientation::Parallel,
                "oriented" => SpriteOrientation::Oriented,
                "vp_parallel_oriented" => SpriteOrientation::ParallelOriented,
                _ => SpriteOrientation::ParallelUpright,
            },
            Some(number) => SpriteOrientation::from_number(leading_integer(number)),
        };
        let vector = self.origin.as_deref().and_then(|text| {
            let text = text.trim();
            if !text.starts_with('[') && !text.starts_with('{') {
                return None;
            }
            let values: Vec<f32> = text
                .split(|c: char| c.is_whitespace() || matches!(c, '[' | ']' | '{' | '}'))
                .filter(|part| !part.is_empty())
                .map(|part| part.parse::<f32>().unwrap_or(0.0))
                .collect();
            Some([
                values.first().copied().unwrap_or(0.0),
                values.get(1).copied().unwrap_or(0.0),
            ])
        });
        let origin = match (vector, self.origin.is_some()) {
            (Some(origin), _) => origin,
            (None, false) if sprite_shader => [0.0, 0.0],
            (None, _) => [0.5, 0.5],
        };
        SpriteLook {
            sprite_shader,
            orientation,
            origin,
            gamma: sprite_shader && self.no_srgb.unwrap_or(true),
            ignore_vertex_colors: self.ignore_vertex_colors.unwrap_or(true),
            color: self.color.unwrap_or([1.0; 3]),
            alpha: alpha.unwrap_or(1.0).clamp(0.0, 1.0),
            ignore_z: self.ignore_z.unwrap_or(false),
            vertex_color: particle_shader || self.vertex_color.unwrap_or(false),
            vertex_alpha: particle_shader || self.vertex_alpha.unwrap_or(false),
        }
    }
}

/// The whole number a material value starts with, as the game reads a number from text:
/// 0 when it starts with none.
fn leading_integer(text: &str) -> i64 {
    let text = text.trim_start();
    let sign = usize::from(text.starts_with(['-', '+']));
    let digits = text[sign..]
        .find(|c: char| !c.is_ascii_digit())
        .map_or(text.len(), |end| end + sign);
    text[..digits].parse().unwrap_or(0)
}

/// What a material's VMT says about it, in the VMT's own terms, for describing the
/// material to people and tools.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MaterialDetails {
    /// The shader, lower case, such as `lightmappedgeneric`. A `patch` material has the
    /// shader of the material it includes.
    pub shader: Option<String>,
    /// The texture the 3D views draw the material with, without `materials/` or `.vtf`:
    /// `$basetexture` for blends of two and of four textures, otherwise `%tooltexture`
    /// when set and `$basetexture` when not.
    pub texture: Option<String>,
    /// The `%tooltexture` the texture browser shows instead of `texture`, if it does.
    pub browser_texture: Option<String>,
    /// Whether that texture's file is among the game's files.
    pub texture_found: bool,
    /// Textures 2 to 4 of a blended material, as far as it names them.
    pub blend_textures: Vec<String>,
    /// The normal map (`$bumpmap`, or `$normalmap` on water).
    pub bump_map: Option<String>,
    /// What the surface is made of to the game (`$surfaceprop`), such as `concrete`.
    pub surface_prop: Option<String>,
    /// The VMT's `%keywords`.
    pub keywords: String,
    /// Has an `$envmap`, so it reflects.
    pub envmap: bool,
    /// The hotspot `.rect` file the material names, relative to `materials/`.
    pub rectangle_map: Option<String>,
    /// The VMT as it is written.
    pub text: String,
}

/// What the texture browser's filters need to know about a material.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MaterialInfo {
    /// Blended or alpha-tested.
    pub translucent: bool,
    pub self_illum: bool,
    /// Has an `$envmap`, so it reflects.
    pub envmap: bool,
    /// A water material, shaded as water in the editor.
    pub water: bool,
    /// The VMT's `%keywords`, for searching.
    pub keywords: String,
    /// The VMT cannot be read or its texture is missing.
    pub error: bool,
}

/// Whether the engine's `Water` shader, or one of its DirectX forms, is `shader`.
fn is_water_shader(shader: &str) -> bool {
    shader.starts_with("water")
}

/// The key that places the texture a material is drawn with: water's is its normal map.
fn texture_transform_key(water: bool) -> &'static str {
    if water {
        "$bumptransform"
    } else {
        "$basetexturetransform"
    }
}

impl Properties {
    fn read(block: &Block) -> Self {
        let number = |key: &str| block.get(key).and_then(|value| value.trim().parse::<f32>().ok());
        let flag = |key: &str| number(key).map(|value| value != 0.0);
        let shader = (!block.name.eq_ignore_ascii_case("patch")).then(|| block.name.to_ascii_lowercase());
        let draws_water = shader.as_deref().is_some_and(is_water_shader);
        let water = draws_water
            || shader.as_deref() != Some("refract")
                && ["$abovewater", "$underwater", "$refractamount", "$reflectamount"]
                    .iter()
                    .any(|key| block.get(key).is_some());
        Self {
            texture: block
                .get("%tooltexture")
                .or_else(|| block.get("$basetexture"))
                .map(|name| normalize(name).trim_end_matches(".vtf").to_owned()),
            tool_texture: (block.get("%tooltexture").is_some() || block.get("$basetexture").is_some())
                .then(|| texture_key(block, "%tooltexture") != texture_key(block, "$basetexture"))
                .map(|differs| differs && block.get("%tooltexture").is_some()),
            base_texture: texture_key(block, "$basetexture"),
            base_transform: block.get(texture_transform_key(draws_water)).and_then(TextureTransform::parse),
            second_texture: texture_key(block, "$basetexture2"),
            third_texture: texture_key(block, "$basetexture3"),
            fourth_texture: texture_key(block, "$basetexture4"),
            four_way: FourWayKeys::read(block),
            seamless_scale: number("$seamless_scale"),
            translucent: flag("$translucent"),
            additive: flag("$additive"),
            alpha_test: flag("$alphatest"),
            alpha_test_reference: number("$alphatestreference"),
            alpha: number("$alpha"),
            decal_scale: number("$decalscale").filter(|scale| *scale > 0.0),
            self_illum: flag("$selfillum"),
            self_illum_tint: block.get("$selfillumtint").and_then(material_color),
            self_illum_mask: texture_key(block, "$selfillummask"),
            self_illum_envmap_mask: flag("$selfillum_envmapmask_alpha"),
            emissive: EmissiveKeys::read(block),
            self_illum_fresnel: flag("$selfillumfresnel"),
            self_illum_fresnel_range: block.get("$selfillumfresnelminmaxexp").and_then(material_color),
            detail: texture_key(block, "$detail"),
            detail_scale: block.get("$detailscale").and_then(material_pair),
            detail_factor: number("$detailblendfactor"),
            detail_mode: number("$detailblendmode"),
            detail_tint: block.get("$detailtint").and_then(material_color),
            envmap: block.get("$envmap").map(|value| !value.trim().is_empty()),
            water,
            water_keys: WaterKeys::read(block),
            normal_map: block
                .get("$normalmap")
                .or_else(|| block.get("$bumpmap"))
                .map(|name| normalize(name).trim_end_matches(".vtf").to_owned())
                .filter(|name| !name.is_empty()),
            keywords: block.get("%keywords").map(str::to_owned),
            surface: Self::surface(block),
            shader,
            rectangle_map: block
                .get("%rectanglemap")
                .map(|name| normalize(name).trim_end_matches(".rect").to_owned())
                .filter(|name| !name.is_empty()),
            surface_prop: block
                .get("$surfaceprop")
                .map(|name| name.trim().to_ascii_lowercase())
                .filter(|name| !name.is_empty()),
            sprite: SpriteKeys::read(block),
            gloss: GlossKeys::read(block),
            color: block.get("$color").and_then(material_color),
            color2: block.get("$color2").and_then(material_color),
            blend_tint_by_base_alpha: flag("$blendtintbybasealpha"),
            half_lambert: flag("$halflambert"),
            no_cull: flag("$nocull"),
            mod2x: flag("$mod2x"),
            blend_modulate: texture_key(block, "$blendmodulatetexture"),
            refract_tint: block.get("$refracttint").and_then(material_color),
            reflectivity: block.get("$reflectivity").and_then(material_color),
            motion: Motion::read(block, texture_transform_key(draws_water)).map(Arc::new),
            frame_rate: animation_frame_rate(block, if draws_water { "$normalmap" } else { "$basetexture" }),
            texture2: texture_key(block, "$texture2"),
        }
    }

    /// What the `%compile` keys make of the material's faces, if any is set.
    fn surface(block: &Block) -> Option<Surface> {
        let set = |key: &str| {
            block
                .get(key)
                .and_then(|value| value.trim().parse::<f32>().ok())
                .is_some_and(|value| value != 0.0)
        };
        if set("%compilesky") || set("%compile2dsky") {
            Some(Surface::Sky)
        } else if set("%compilenodraw") || set("%compileblocklight") {
            Some(Surface::Nodraw)
        } else if TOOL_KEYS.iter().any(|key| set(key)) {
            Some(Surface::Tool)
        } else {
            None
        }
    }

    /// Takes every key `other` sets, keeping the rest.
    fn overridden_by(self, other: Self) -> Self {
        Self {
            tool_texture: if other.texture.is_some() {
                other.tool_texture
            } else {
                self.tool_texture
            },
            texture: other.texture.or(self.texture),
            base_texture: other.base_texture.or(self.base_texture),
            base_transform: other.base_transform.or(self.base_transform),
            second_texture: other.second_texture.or(self.second_texture),
            third_texture: other.third_texture.or(self.third_texture),
            fourth_texture: other.fourth_texture.or(self.fourth_texture),
            four_way: self.four_way.overridden_by(other.four_way),
            seamless_scale: other.seamless_scale.or(self.seamless_scale),
            translucent: other.translucent.or(self.translucent),
            additive: other.additive.or(self.additive),
            alpha_test: other.alpha_test.or(self.alpha_test),
            alpha_test_reference: other.alpha_test_reference.or(self.alpha_test_reference),
            alpha: other.alpha.or(self.alpha),
            decal_scale: other.decal_scale.or(self.decal_scale),
            self_illum: other.self_illum.or(self.self_illum),
            self_illum_tint: other.self_illum_tint.or(self.self_illum_tint),
            self_illum_mask: other.self_illum_mask.or(self.self_illum_mask),
            self_illum_envmap_mask: other.self_illum_envmap_mask.or(self.self_illum_envmap_mask),
            emissive: self.emissive.overridden_by(other.emissive),
            self_illum_fresnel: other.self_illum_fresnel.or(self.self_illum_fresnel),
            self_illum_fresnel_range: other.self_illum_fresnel_range.or(self.self_illum_fresnel_range),
            detail: other.detail.or(self.detail),
            detail_scale: other.detail_scale.or(self.detail_scale),
            detail_factor: other.detail_factor.or(self.detail_factor),
            detail_mode: other.detail_mode.or(self.detail_mode),
            detail_tint: other.detail_tint.or(self.detail_tint),
            envmap: other.envmap.or(self.envmap),
            water: other.water || self.water,
            water_keys: self.water_keys.overridden_by(other.water_keys),
            normal_map: other.normal_map.or(self.normal_map),
            keywords: other.keywords.or(self.keywords),
            surface: other.surface.or(self.surface),
            shader: other.shader.or(self.shader),
            rectangle_map: other.rectangle_map.or(self.rectangle_map),
            surface_prop: other.surface_prop.or(self.surface_prop),
            sprite: self.sprite.overridden_by(other.sprite),
            gloss: self.gloss.overridden_by(other.gloss),
            color: other.color.or(self.color),
            color2: other.color2.or(self.color2),
            blend_tint_by_base_alpha: other.blend_tint_by_base_alpha.or(self.blend_tint_by_base_alpha),
            half_lambert: other.half_lambert.or(self.half_lambert),
            no_cull: other.no_cull.or(self.no_cull),
            mod2x: other.mod2x.or(self.mod2x),
            blend_modulate: other.blend_modulate.or(self.blend_modulate),
            refract_tint: other.refract_tint.or(self.refract_tint),
            reflectivity: other.reflectivity.or(self.reflectivity),
            motion: other.motion.or(self.motion),
            frame_rate: other.frame_rate.or(self.frame_rate),
            texture2: other.texture2.or(self.texture2),
        }
    }

    /// How the material mixes four textures, when `Lightmapped_4WayBlend` draws it.
    fn four_way_mix(&self) -> Option<FourWayMix> {
        (self.shader.as_deref() == Some("lightmapped_4wayblend")).then(|| self.four_way.mix())
    }

    /// `$seamless_scale` for the shaders of brush faces that lay textures on from the axes
    /// of the map by it. `WorldTwoTextureBlend` takes the key too but only stretches its
    /// texture down the walls, and `VertexLitGeneric` goes by keys of its own on models.
    /// Not used where a `%tooltexture` stands in for the base texture.
    fn seamless(&self) -> Option<f32> {
        let shader = self.shader.as_deref()?;
        let projects = matches!(
            shader,
            "lightmappedgeneric" | "worldvertextransition" | "lightmapped_4wayblend"
        );
        self.seamless_scale
            .filter(|scale| projects && *scale != 0.0 && scale.is_finite() && !self.shows_tool_texture())
    }

    /// Whether the views draw the material with its own base texture whatever its
    /// `%tooltexture` is, as blends of two and of four textures are. The tool texture of
    /// a blend is a picture of its textures already mixed, for the texture browser.
    /// Hammer's shader for `WorldVertexTransition` fades `$basetexture` into
    /// `$basetexture2` too, and VBSP leaves plain brush faces `$basetexture` alone.
    fn draws_base_texture(&self) -> bool {
        let blends = self.four_way_mix().is_some() || self.shader.as_deref() == Some("worldvertextransition");
        blends && self.base_texture.is_some()
    }

    /// Whether the engine's `Water` shader draws the material.
    fn draws_water(&self) -> bool {
        self.shader.as_deref().is_some_and(is_water_shader)
    }

    /// The texture the views draw the material with. A `%tooltexture` stands in for the
    /// base texture, but not on the blends [`Self::draws_base_texture`] names. Water is
    /// drawn from its normal map.
    fn drawn_texture(&self) -> Option<&String> {
        if self.draws_water() {
            self.normal_map.as_ref().or(self.texture.as_ref())
        } else if self.draws_base_texture() {
            self.base_texture.as_ref()
        } else {
            self.texture.as_ref()
        }
    }

    /// Whether the views draw a `%tooltexture` in place of the base texture.
    fn shows_tool_texture(&self) -> bool {
        self.tool_texture == Some(true) && !self.draws_base_texture() && !self.draws_water()
    }

    /// The colour models multiply the texture by, as [`Material::model_tint`] says. A
    /// `$color` that a proxy drives is left to the proxy.
    fn model_tint(&self) -> [f32; 3] {
        let driven = self.motion.as_ref().is_some_and(|motion| motion.colors());
        let color = self.color.filter(|_| !driven).unwrap_or([1.0; 3]);
        let color2 = match self.shader.as_deref() {
            Some("vertexlitgeneric") => self.color2.unwrap_or([1.0; 3]),
            _ => [1.0; 3],
        };
        std::array::from_fn(|channel| (color[channel] * color2[channel]).max(0.0).powf(SCREEN_GAMMA))
    }

    /// How the material shines: `VertexLitGeneric` materials on models, and
    /// `LightmappedGeneric` ones with an `$envmap` on brushes.
    fn gloss(&self) -> Option<Gloss> {
        let reflects = self.envmap.unwrap_or(false);
        match self.shader.as_deref() {
            Some("vertexlitgeneric") => {}
            Some("lightmappedgeneric") if reflects => {
                return Some(Gloss {
                    phong: None,
                    reflection: Some(self.gloss.brush_reflection()),
                    bumped: self.gloss.bumped(),
                });
            }
            _ => return None,
        }
        let phong = self.gloss.phong();
        let reflection = self
            .envmap
            .unwrap_or(false)
            .then(|| self.gloss.reflection(phong.as_ref()));
        (phong.is_some() || reflection.is_some()).then_some(Gloss {
            phong,
            reflection,
            bumped: self.gloss.bumped(),
        })
    }

    /// The material's `$detail` texture with the shaders' defaults for the keys left
    /// out, for the shaders that draw one. `WorldTwoTextureBlend` always lays it over the
    /// base texture by its own alpha. `VertexLitGeneric` takes `$detailtint` as a
    /// colour on screen, the brush shaders as it is written. Not shown where a
    /// `%tooltexture` stands in for the base texture, nor on [`Self::seamless`] materials,
    /// for which the game's shaders have no detail pattern.
    fn detail(&self) -> Option<Detail> {
        let shader = self.shader.as_deref()?;
        let draws = matches!(
            shader,
            "vertexlitgeneric"
                | "lightmappedgeneric"
                | "lightmapped_4wayblend"
                | "worldvertextransition"
                | "unlitgeneric"
                | "worldtwotextureblend"
        );
        if !draws || self.shows_tool_texture() || self.seamless().is_some() {
            return None;
        }
        self.detail.as_ref()?;
        let tint = self.detail_tint.unwrap_or([1.0; 3]);
        if shader == "worldtwotextureblend" {
            return Some(Detail {
                scale: self.detail_scale.unwrap_or([DEFAULT_DETAIL_SCALE; 2]),
                factor: 1.0,
                blend: DetailBlend::Over,
                tint: [1.0; 3],
            });
        }
        Some(Detail {
            scale: self.detail_scale.unwrap_or([DEFAULT_DETAIL_SCALE; 2]),
            factor: self.detail_factor.unwrap_or(1.0),
            blend: DetailBlend::from_mode(self.detail_mode.unwrap_or(0.0) as i64)?,
            tint: if shader == "vertexlitgeneric" {
                tint.map(|channel| if channel <= 1.0 { channel.max(0.0).powf(SCREEN_GAMMA) } else { channel })
            } else {
                tint
            },
        })
    }

    /// How a model's glow changes with the angle it is seen at. `VertexLitGeneric` only
    /// draws it for materials without a `$detail` texture.
    fn glow_fresnel(&self) -> Option<GlowFresnel> {
        let drawn = self.shader.as_deref() == Some("vertexlitgeneric")
            && self.self_illum == Some(true)
            && self.self_illum_fresnel == Some(true)
            && self.detail.is_none();
        let [least, most, exponent] = self.self_illum_fresnel_range.unwrap_or([0.0, 1.0, 1.0]);
        let bias = if most == 0.0 { 0.0 } else { least / most };
        drawn.then_some(GlowFresnel {
            scale: 1.0 - bias,
            bias,
            exponent,
            brightness: most,
        })
    }

    /// Whether a model glows where the alpha of its `$envmapmask` says. Only the shader
    /// for models without a `$bumpmap` reads it, and it leaves `$selfillum` out then.
    fn glows_by_envmap_mask(&self) -> bool {
        self.shader.as_deref() == Some("vertexlitgeneric")
            && self.self_illum_envmap_mask == Some(true)
            && self.gloss.envmap_mask.is_some()
            && self.gloss.bump_map.is_none()
    }

    /// Where the material glows, when it does.
    fn glow_mask(&self) -> GlowMask {
        let reads_mask = self.gloss.bump_map.is_none() || self.gloss.phong().is_some();
        if self.glows_by_envmap_mask() {
            GlowMask::EnvmapMaskAlpha
        } else if self.self_illum_mask.is_some() && reads_mask && self.glow_fresnel().is_none() {
            GlowMask::Texture
        } else {
            GlowMask::BaseAlpha
        }
    }

    /// The texture that says where the material glows, unless its base texture does.
    fn glow_mask_texture(&self) -> Option<&String> {
        match self.glow_mask() {
            GlowMask::BaseAlpha => None,
            GlowMask::Texture => self.self_illum_mask.as_ref().filter(|_| self.self_illum == Some(true)),
            GlowMask::EnvmapMaskAlpha => self.gloss.envmap_mask.as_ref(),
        }
    }

    /// Whether the game drops the material's `$selfillum` when its base texture has no
    /// alpha: it names neither of the other things that say where it glows.
    fn glow_needs_alpha(&self) -> bool {
        self.self_illum == Some(true)
            && !self.glows_by_envmap_mask()
            && self.self_illum_mask.is_none()
            && self.self_illum_fresnel != Some(true)
    }

    /// The light the material adds on top of a model, unless nothing can ever raise its
    /// strength above 0.
    fn emissive_blend(&self) -> Option<EmissiveBlend> {
        let shader = self.shader.as_deref();
        let driven = self.motion.as_ref().is_some_and(|motion| motion.drives_emissive_strength());
        self.emissive
            .blend()
            .filter(|blend| driven || blend.strength > 0.0)
            .filter(|_| matches!(shader, Some("vertexlitgeneric" | "eyerefract")))
    }

    /// The textures of the material's [`EmissiveBlend`], each read by `load`. `None` when
    /// it has none or one of them cannot be read.
    fn emissive_maps<T>(&self, load: impl Fn(&String) -> Option<T>) -> Option<EmissiveMaps<T>> {
        self.emissive_blend()?;
        let [base, flow, second] = self.emissive.textures().map(|name| name.as_ref().and_then(&load));
        Some(EmissiveMaps {
            base: base?,
            flow: flow?,
            second: second?,
        })
    }

    /// Whether the `VolumeClouds` shader draws the material.
    fn clouds(&self) -> bool {
        self.shader.as_deref() == Some("volumeclouds")
    }

    /// The three pictures of a `VolumeClouds` material, each read by `load`. `None` for
    /// other materials and when one of them cannot be read.
    fn cloud_maps<T>(&self, load: impl Fn(&String) -> Option<T>) -> Option<[T; 3]> {
        if !self.clouds() {
            return None;
        }
        let names = [&self.base_texture, &self.second_texture, &self.third_texture];
        let [inner, middle, outer] = names.map(|name| name.as_ref().and_then(&load));
        Some([inner?, middle?, outer?])
    }

    /// Whether the material darkens and lightens what is under it instead of covering
    /// it, as the `DecalModulate` shader of stains, cracks and scorch marks and the
    /// `Modulate` shader do.
    fn modulates(&self) -> bool {
        matches!(self.shader.as_deref(), Some("decalmodulate" | "modulate"))
    }

    /// Whether the material multiplies what is under it by its colour as it is, so white
    /// leaves it alone: the `Modulate` shader without `$mod2x`.
    fn multiplies(&self) -> bool {
        self.shader.as_deref() == Some("modulate") && self.mod2x != Some(true)
    }

    /// Whether the material is glass or a heat haze that bends what is seen through it
    /// and has no picture of its own, as `Refract` materials without a base texture are.
    fn refracts(&self) -> bool {
        self.shader.as_deref() == Some("refract") && self.texture.is_none()
    }

    /// Whether the game draws the material's faces from behind too: `$nocull` says so, or
    /// the shader is one of the few that switch culling off whatever the material says.
    fn two_sided(&self) -> bool {
        let shader = self.shader.as_deref();
        self.no_cull == Some(true)
            || shader.is_some_and(|shader| matches!(shader, "sprite" | "spritecard" | "eyeglint"))
    }

    fn alpha_mode(&self) -> AlphaMode {
        if self.refracts() {
            return AlphaMode::Blend(REFRACT_OPACITY);
        }
        if self.clouds() {
            return AlphaMode::Blend(1.0);
        }
        if self.draws_water() {
            return AlphaMode::Opaque;
        }
        let opacity = self.alpha.unwrap_or(1.0).clamp(0.0, 1.0);
        if self.additive == Some(true) && !self.modulates() {
            AlphaMode::Add {
                opacity,
                texture_alpha: self.translucent == Some(true),
            }
        } else if self.translucent == Some(true) || opacity < 1.0 || self.modulates() {
            AlphaMode::Blend(opacity)
        } else if self.alpha_test == Some(true) {
            AlphaMode::Test(self.alpha_test_reference.unwrap_or(DEFAULT_ALPHA_TEST_REFERENCE))
        } else {
            AlphaMode::Opaque
        }
    }

    /// What the editor needs to draw the material, without its texture.
    fn material(&self) -> Material {
        let unlit = self.shader.as_deref().is_some_and(|shader| {
            matches!(shader, "unlitgeneric" | "unlittwotexture" | "sky" | "sprite" | "refract" | "volumeclouds")
        });
        let shows_tool_texture = self.shows_tool_texture();
        let two_textures =
            !shows_tool_texture && self.shader.as_deref() == Some("unlittwotexture") && self.texture2.is_some();
        let motion = self.motion.clone().filter(|_| !shows_tool_texture);
        let seamless = self.seamless();
        let moves_base = motion.as_ref().is_some_and(|motion| motion.moves_base());
        Material {
            texture: None,
            size: None,
            alpha: self.alpha_mode(),
            surface: self.surface.unwrap_or_default(),
            self_illum: (self.self_illum == Some(true) || self.glows_by_envmap_mask())
                .then(|| self.self_illum_tint.unwrap_or([1.0; 3])),
            glow_mask: self.glow_mask(),
            emissive: self.emissive_blend(),
            clouds: self.clouds(),
            self_illum_fresnel: self.glow_fresnel(),
            detail: self.detail(),
            unlit,
            decal_scale: self.decal_scale.unwrap_or(1.0),
            sprite: self.sprite.look(self.shader.as_deref(), self.alpha),
            water: self.draws_water().then(|| self.water_keys.water()),
            four_way: self
                .shader
                .as_deref()
                .is_some_and(|shader| matches!(shader, "lightmapped_4wayblend" | "multiblend")),
            four_way_mix: self.four_way_mix(),
            four_way_bump: self.four_way_mix().is_some() && self.gloss.bumped() && self.four_way.bumps_light(),
            diffuse_bump: !unlit
                && !shows_tool_texture
                && !self.draws_water()
                && self.four_way_mix().is_none()
                && self.gloss.bump_map.is_some()
                && self.four_way.bumps_light(),
            ssbump: self.gloss.self_shadowed_bump == Some(true),
            seamless,
            base_transform: if shows_tool_texture || seamless.is_some() || moves_base {
                TextureTransform::IDENTITY
            } else {
                self.base_transform.unwrap_or_default()
            },
            gloss: self.gloss(),
            model_tint: self.model_tint(),
            tint_by_alpha: self.blend_tint_by_base_alpha == Some(true),
            half_lambert: self.half_lambert == Some(true) && self.shader.as_deref() == Some("vertexlitgeneric"),
            two_sided: self.two_sided(),
            motion,
            frame_rate: self.frame_rate.filter(|_| !shows_tool_texture).unwrap_or(0.0).max(0.0),
            two_textures,
            reflectivity: self.reflectivity,
        }
    }

    /// Whether the material is drawn as a sprite of the game's own: by the `Sprite`
    /// shader, or kept with the sprites under `materials/sprites/`. Such materials have
    /// their animation frames loaded.
    fn animated_sprite(&self, key: &str) -> bool {
        self.shader.as_deref() == Some("sprite") || key.starts_with("sprites/")
    }
}

/// The direction water thumbnails are seen from, towards the viewer: low over the surface,
/// where water mirrors enough of the sky to show its waves.
const WATER_THUMBNAIL_VIEW: [f32; 3] = [0.0, -0.9, 0.4];

/// Tiles a blended material's layers into one thumbnail with mid-grey lines between the
/// parts. Two layers split along the diagonal from bottom-left to top-right, the first on
/// the top-left. Three or four layers fill the quadrants in reading order, the last layer
/// covering any quadrant left over. The result keeps the first layer's full size and takes
/// its pixel size; the other layers are sampled nearest-neighbour to that size.
fn composite_blend(layers: &[Image]) -> Image {
    let first = &layers[0];
    let (width, height) = (first.pixel_width, first.pixel_height);
    let thickness = (width.max(height) / 128).max(1);
    let half_thickness = f64::from(thickness) / 2.0;
    let diagonal_length = f64::from(width).hypot(f64::from(height));
    let column_start = (width / 2).saturating_sub(thickness / 2);
    let row_start = (height / 2).saturating_sub(thickness / 2);
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            let layer = if layers.len() == 2 {
                let across = f64::from(height) * (f64::from(x) + 0.5) + f64::from(width) * (f64::from(y) + 0.5)
                    - f64::from(width) * f64::from(height);
                if across.abs() / diagonal_length <= half_thickness {
                    None
                } else if across < 0.0 {
                    Some(0)
                } else {
                    Some(1)
                }
            } else {
                let on_column_line = (column_start..column_start + thickness).contains(&x);
                let on_row_line = (row_start..row_start + thickness).contains(&y);
                if on_column_line || on_row_line {
                    None
                } else {
                    let row = usize::from(y >= row_start + thickness);
                    let column = usize::from(x >= column_start + thickness);
                    Some((row * 2 + column).min(layers.len() - 1))
                }
            };
            match layer {
                Some(index) => {
                    let source = &layers[index];
                    let source_x = u64::from(x) * u64::from(source.pixel_width) / u64::from(width);
                    let source_y = u64::from(y) * u64::from(source.pixel_height) / u64::from(height);
                    let offset = ((source_y * u64::from(source.pixel_width) + source_x) * 4) as usize;
                    rgba.extend_from_slice(&source.rgba[offset..offset + 4]);
                }
                None => rgba.extend_from_slice(&BLEND_LINE),
            }
        }
    }
    Image {
        width: first.width,
        height: first.height,
        pixel_width: width,
        pixel_height: height,
        rgba,
    }
}

/// Renders a water thumbnail from its normal map as the engine's cheap water shader would
/// draw it under a plain sky: the murk where the surface is seen straight on, the sky's
/// reflection where it is seen at an angle, both by the waves of the normal map. The map's
/// pixels are read as normals and replaced; the image is opaque.
fn render_water_thumbnail(rgba: &mut [u8], water: &Water) {
    let length = |v: [f32; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let view = WATER_THUMBNAIL_VIEW.map(|c| c / length(WATER_THUMBNAIL_VIEW));
    let horizon = WATER_HORIZON.map(|channel| channel.powf(SCREEN_GAMMA));
    let zenith = WATER_ZENITH.map(|channel| channel.powf(SCREEN_GAMMA));
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let normal = [pixel[0], pixel[1], pixel[2]].map(|value| f32::from(value) / 255.0 * 2.0 - 1.0);
        let facing = dot(normal, view).clamp(0.0, 1.0);
        let fresnel = (1.0 - facing).powi(5);
        let up = (2.0 * facing * normal[2] - view[2]).clamp(0.0, 1.0);
        for channel in 0..3 {
            let sky = horizon[channel] + (zenith[channel] - horizon[channel]) * up;
            let reflected = sky * water.reflect_tint[channel];
            let light = water.fog_color[channel] + (reflected - water.fog_color[channel]) * fresnel;
            pixel[channel] = (light.clamp(0.0, 1.0).powf(1.0 / SCREEN_GAMMA) * 255.0).round() as u8;
        }
        pixel[3] = 255;
    }
}

/// Rewrites the pixels of a material that multiplies the surface by its colour so that
/// blending them by alpha looks alike: white becomes clear, and darker pixels a tint as
/// opaque as they are dark. A blend cannot multiply, so the tint is the one that is right
/// over a white surface.
fn multiply_to_blend(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let color = [pixel[0], pixel[1], pixel[2]].map(|channel| f32::from(channel) / 255.0);
        let darkest = color.into_iter().fold(1.0, f32::min);
        let alpha = 1.0 - darkest;
        let tint = color.map(|channel| if alpha > 0.0 { ((channel - darkest) / alpha).clamp(0.0, 1.0) } else { 1.0 });
        for (channel, value) in pixel.iter_mut().zip(tint) {
            *channel = (value * 255.0).round() as u8;
        }
        pixel[3] = (alpha * 255.0).round() as u8;
    }
}

/// Rewrites the pixels of a modulating decal so that blending them by alpha looks like
/// the game multiplying the surface by twice their colour: mid grey becomes clear, darker
/// pixels become a dark tint as opaque as they are dark, and lighter pixels a white
/// haze. A blend cannot multiply, so the tint is the one that is right over a mid grey
/// surface.
fn modulate_to_blend(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let color = [pixel[0], pixel[1], pixel[2]].map(|channel| f32::from(channel) / 255.0);
        let darkest = color.into_iter().fold(1.0, f32::min);
        let lightest = color.into_iter().fold(0.0, f32::max);
        let (tint, alpha) = if darkest < 0.5 {
            let alpha = 1.0 - 2.0 * darkest;
            (
                color.map(|channel| ((channel - darkest) / alpha).clamp(0.0, 1.0)),
                alpha,
            )
        } else {
            ([1.0; 3], (2.0 * lightest - 1.0).clamp(0.0, 1.0))
        };
        for (channel, value) in pixel.iter_mut().zip(tint) {
            *channel = (value * 255.0).round() as u8;
        }
        pixel[3] = (alpha * 255.0).round() as u8;
    }
}

impl Materials {
    pub fn new(filesystem: GameFs) -> Self {
        Self {
            loader: MaterialLoader {
                filesystem: Arc::new(filesystem),
            },
            cache: HashMap::new(),
            rectangles: HashMap::new(),
        }
    }

    pub fn filesystem(&self) -> &GameFs {
        &self.loader.filesystem
    }

    /// The game's mounted files, to keep and read from on another thread.
    pub fn shared_filesystem(&self) -> Arc<GameFs> {
        Arc::clone(&self.loader.filesystem)
    }

    /// A loader for worker threads, sharing this game's mounted files.
    pub fn loader(&self) -> MaterialLoader {
        self.loader.clone()
    }

    /// The texture Hammer shows for a material such as `TOOLS/TOOLSNODRAW`, or `None`
    /// when the material or its texture cannot be found or decoded. It is read from the
    /// game's files every time.
    pub fn texture(&self, material: &str) -> Option<Texture> {
        self.loader.load(material).texture
    }

    /// Width and height of a material's full-size texture, or `None` when the material
    /// or its texture cannot be found. Results are cached.
    pub fn size(&mut self, material: &str) -> Option<[u32; 2]> {
        self.materials(&[material]).pop().and_then(|material| material.size)
    }

    /// The text of a hotspot material's `.rect` file, named by its `%rectanglemap`, or
    /// `None` when the material has none or the file is missing. Results are cached.
    pub fn rectangle_file(&mut self, material: &str) -> Option<Arc<str>> {
        let key = material_key(material);
        if let Some(cached) = self.rectangles.get(&key) {
            return cached.clone();
        }
        let text = self.loader.rectangle_file(&key).map(Arc::from);
        self.rectangles.insert(key, text.clone());
        text
    }

    /// Forgets what is cached about the materials that use any of the `changed` game
    /// files, as [`GameFs::changed_files`] reports them, so they are read again when next
    /// asked for. Returns the keys of the materials forgotten.
    pub fn forget_changed(&mut self, changed: &HashSet<String>) -> Vec<String> {
        let mut keys: Vec<String> = self.cache.keys().chain(self.rectangles.keys()).cloned().collect();
        keys.sort();
        keys.dedup();
        let uses = parallel_map(&keys, |key| self.loader.uses_any(key, changed));
        let forgotten: Vec<String> = keys
            .into_iter()
            .zip(uses)
            .filter_map(|(key, uses)| uses.then_some(key))
            .collect();
        for key in &forgotten {
            self.cache.remove(key);
            self.rectangles.remove(key);
        }
        forgotten
    }

    /// Looks several materials up at once, spread over every CPU core, and returns them
    /// in the same order: what each is and its texture's size, without its pixels. Results
    /// are cached.
    pub fn materials(&mut self, materials: &[&str]) -> Vec<Material> {
        let keys: Vec<String> = materials.iter().map(|material| material_key(material)).collect();
        let mut missing: Vec<&String> = keys.iter().filter(|key| !self.cache.contains_key(*key)).collect();
        missing.sort();
        missing.dedup();
        let loaded = parallel_map(&missing, |key| self.loader.measure(key));
        for (key, material) in missing.into_iter().zip(loaded) {
            self.cache.insert(key.clone(), material);
        }
        keys.iter()
            .map(|key| self.cache.get(key).cloned().unwrap_or_else(Material::missing))
            .collect()
    }
}

impl MaterialLoader {
    /// Loads a studio model such as `models/props_c17/oildrum001.mdl`.
    pub fn model(&self, path: &str) -> Result<crate::model::Model, String> {
        crate::model::load_model(&self.filesystem, path)
    }

    /// Loads a model with the chosen skin and body groups, and says what the model is.
    pub fn model_variant(
        &self,
        path: &str,
        variant: crate::model::ModelVariant,
    ) -> Result<(crate::model::Model, crate::model::ModelDetails), String> {
        crate::model::load_model_variant(&self.filesystem, path, variant)
    }

    /// Every model in the game, such as `models/props_c17/oildrum001.mdl`, sorted, with
    /// every source that has it, as [`GameFs::sources`] lists them; the first is the one it
    /// loads from.
    pub fn list_models(&self) -> Vec<(String, Vec<usize>)> {
        self.filesystem.list_sourced("models/", ".mdl")
    }

    /// The models as [`MaterialLoader::list_models`] lists them, and those among them
    /// that have a collision model, as physics props need: a `.phy` file beside the
    /// `.mdl`. Both come from one pass over the game's files.
    pub fn list_models_and_collision(&self) -> (Vec<(String, Vec<usize>)>, std::collections::HashSet<String>) {
        let mut models = Vec::new();
        let mut collision = std::collections::HashSet::new();
        for (path, sources) in self.filesystem.list_sourced("models/", "") {
            if path.ends_with(".mdl") {
                models.push((path, sources));
            } else if let Some(stem) = path.strip_suffix(".phy") {
                collision.insert(format!("{stem}.mdl"));
            }
        }
        (models, collision)
    }

    /// What decides which prop classes take a model, read from the start of its file
    /// alone. `None` when the file cannot be read.
    pub fn model_prop_traits(&self, path: &str) -> Option<crate::model::PropTraits> {
        crate::model::prop_traits(&self.filesystem, path)
    }

    /// Where a model's `.mdl` lies on disk, when it is a loose file.
    pub fn locate_model(&self, path: &str) -> Option<std::path::PathBuf> {
        self.filesystem.locate(path)
    }

    /// Loads a material like [`MaterialLoader::load`], with its texture at most
    /// `max_side` pixels across, for small pictures such as model thumbnails.
    pub fn load_small(&self, material: &str, max_side: u32) -> Material {
        let key = material_key(material);
        let Some(properties) = self.properties(&key, 0) else {
            return Material::missing();
        };
        let image = properties
            .drawn_texture()
            .and_then(|name| self.texture_file(name))
            .and_then(|file| vtf::load(|start, length| file.read(start, length), max_side).ok())
            .map(|mut image| {
                if properties.modulates() {
                    modulate_to_blend(&mut image.rgba);
                }
                image
            });
        Material {
            size: image.as_ref().map(|image| [image.width, image.height]),
            texture: image.map(Arc::new),
            ..self.look(&properties)
        }
    }

    /// Loads a material such as `TOOLS/TOOLSNODRAW`: its texture and alpha mode.
    pub fn load(&self, material: &str) -> Material {
        let key = material_key(material);
        let Some(properties) = self.properties(&key, 0) else {
            return Material::missing();
        };
        let image = self.image(&properties);
        Material {
            size: image.as_ref().map(|image| [image.width, image.height]),
            texture: image.map(Arc::new),
            ..self.look(&properties)
        }
    }

    /// Looks a material up without loading its texture: what it is, and the texture's
    /// size from the header of its file.
    pub fn measure(&self, material: &str) -> Material {
        let key = material_key(material);
        let Some(properties) = self.properties(&key, 0) else {
            return Material::missing();
        };
        let size = properties
            .drawn_texture()
            .and_then(|name| self.texture_file(name))
            .and_then(|file| vtf::size(|start, length| file.read(start, length)).ok());
        Material {
            size,
            ..self.look(&properties)
        }
    }

    /// Loads a material for a graphics card: what it is, with no texture of its own, and
    /// its texture at every size a viewport shows. With `blocks`, DXT textures stay
    /// compressed as their files store them, for cards that sample them that way.
    pub fn load_mips(&self, material: &str, blocks: bool) -> (Material, Option<Mips>) {
        let key = material_key(material);
        let Some(properties) = self.properties(&key, 0) else {
            return (Material::missing(), None);
        };
        let mips = if properties.modulates() {
            self.image(&properties).map(Mips::from_image)
        } else if properties.refracts() {
            Some(refract_picture(properties.refract_tint.unwrap_or([1.0; 3])))
        } else {
            properties
                .drawn_texture()
                .and_then(|name| self.texture_file(name))
                .and_then(|file| {
                    vtf::load_mips(|start, length| file.read(start, length), MAX_TEXTURE_SIDE, blocks).ok()
                })
        };
        let reflectivity = properties.reflectivity.or_else(|| {
            let file = self.texture_file(properties.drawn_texture()?)?;
            vtf::reflectivity(|start, length| file.read(start, length)).ok()
        });
        let material = Material {
            size: mips.as_ref().map(|mips| [mips.width, mips.height]),
            reflectivity,
            ..self.look(&properties)
        };
        (material, mips)
    }

    /// What a material is, without its texture. Whether `$selfillum` counts can depend on
    /// the base texture, whose header is read then.
    fn look(&self, properties: &Properties) -> Material {
        let mut material = properties.material();
        if properties.glow_needs_alpha() {
            let texture = properties.base_texture.as_ref().and_then(|name| self.texture_file(name));
            let alpha = texture.and_then(|file| vtf::has_alpha(|start, length| file.read(start, length)).ok());
            if alpha != Some(true) {
                material.self_illum = None;
            }
        }
        material
    }

    /// What a model's glow is read from besides its base texture, each at most `max_side`
    /// pixels across, for small pictures such as model thumbnails.
    pub fn load_glow(&self, material: &str, max_side: u32) -> GlowPictures {
        let Some(properties) = self.properties(&material_key(material), 0) else {
            return GlowPictures::default();
        };
        let load = |name: &String| {
            let file = self.texture_file(name)?;
            vtf::load(|start, length| file.read(start, length), max_side).ok().map(Arc::new)
        };
        GlowPictures {
            mask: properties.glow_mask_texture().and_then(load),
            emissive: properties.emissive_maps(load),
            clouds: properties.cloud_maps(load),
        }
    }

    /// The textures a material's [`Gloss`] reads besides its base texture, as
    /// [`MaterialLoader::load_mips`] loads that one, its animation's later frames, and the
    /// textures and normal maps a [`FourWayMix`] reads. Empty for materials that have none
    /// of these.
    pub fn load_gloss_maps(&self, material: &str, blocks: bool) -> GlossMaps {
        let Some(properties) = self.properties(&material_key(material), 0) else {
            return GlossMaps::default();
        };
        let load = |name: Option<&String>| {
            let file = self.texture_file(name?)?;
            vtf::load_mips(|start, length| file.read(start, length), MAX_TEXTURE_SIDE, blocks).ok()
        };
        let shines = properties.gloss().is_some();
        let material = properties.material();
        let mixes = material.four_way_mix.is_some();
        let bumps = material.four_way_bump;
        GlossMaps {
            detail: self.detail_mips(&properties, blocks),
            glow_mask: load(properties.glow_mask_texture()),
            emissive: properties.emissive_maps(|name| load(Some(name))),
            clouds: properties.cloud_maps(|name| load(Some(name))),
            frames: self.animation_frames(&properties, blocks),
            second: load(properties.texture2.as_ref().filter(|_| material.two_textures)),
            bump: load(properties.gloss.bump_map.as_ref().filter(|_| shines || bumps || material.diffuse_bump)),
            mask: load(properties.gloss.mask_texture().filter(|_| shines)),
            layers: [
                &properties.second_texture,
                &properties.third_texture,
                &properties.fourth_texture,
            ]
            .map(|name| load(name.as_ref().filter(|_| mixes))),
            second_bump: load(properties.four_way.second_bump_map.as_ref().filter(|_| bumps)),
        }
    }

    /// The `$detail` texture of a material that draws one, as [`MaterialLoader::load_mips`]
    /// loads the material's own.
    fn detail_mips(&self, properties: &Properties, blocks: bool) -> Option<Mips> {
        let detail = properties.detail()?;
        let file = self.texture_file(properties.detail.as_ref()?)?;
        let read = |start, length| file.read(start, length);
        vtf::load_mips(read, MAX_TEXTURE_SIDE, blocks && detail.blend != DetailBlend::TwoPatterns).ok()
    }

    /// The frames after the first of a material an `AnimatedTexture` proxy plays, up to
    /// [`MAX_ANIMATION_FRAMES`] in all. Empty for the others.
    fn animation_frames(&self, properties: &Properties, blocks: bool) -> Vec<Mips> {
        if properties.material().frame_rate <= 0.0 {
            return Vec::new();
        }
        let Some(file) = properties.drawn_texture().and_then(|name| self.texture_file(name)) else {
            return Vec::new();
        };
        (1..MAX_ANIMATION_FRAMES)
            .map_while(|frame| {
                vtf::load_frame_mips(|start, length| file.read(start, length), MAX_TEXTURE_SIDE, blocks, frame).ok()
            })
            .collect()
    }

    /// Texture `layer`, from 2 to 4, of a blended material (`$basetexture2` to
    /// `$basetexture4`), as [`MaterialLoader::load_mips`] loads the first; `None` when
    /// the material has none, and for one with a [`FourWayMix`], whose textures
    /// [`MaterialLoader::load_gloss_maps`] loads. Displacements show the second where their
    /// vertex alpha is high, and a `MultiBlend`'s by the weights painted for them.
    pub fn load_layer_mips(&self, material: &str, layer: usize, blocks: bool) -> Option<Mips> {
        let properties = self
            .properties(&material_key(material), 0)
            .filter(|properties| properties.four_way_mix().is_none())?;
        let name = match layer {
            2 => properties.second_texture,
            3 => properties.third_texture,
            4 => properties.fourth_texture,
            _ => None,
        }?;
        let file = self.texture_file(&name)?;
        vtf::load_mips(|start, length| file.read(start, length), MAX_TEXTURE_SIDE, blocks).ok()
    }

    /// What the second texture of a material that blends two is drawn with. The game reads
    /// it where it reads the first and lays the `$detail` pattern over the finished mix,
    /// so the material's base transform and detail go for both textures. The maps are that
    /// pattern and, as the glow mask, `$blendmodulatetexture`: its green is where along
    /// the blend the second texture takes over, its red how soft that edge is. `None` for
    /// a material that has no second texture or mixes four.
    pub fn load_blend_maps(&self, material: &str, blocks: bool) -> Option<(Material, GlossMaps)> {
        let properties = self.properties(&material_key(material), 0)?;
        properties.second_texture.as_ref()?;
        let material = properties.material();
        if material.four_way {
            return None;
        }
        let modulate = properties.blend_modulate.as_ref().and_then(|name| {
            let file = self.texture_file(name)?;
            vtf::load_mips(|start, length| file.read(start, length), MAX_TEXTURE_SIDE, blocks).ok()
        });
        let bump = properties
            .four_way
            .second_bump_map
            .as_ref()
            .or(properties.gloss.bump_map.as_ref());
        let bump = bump
            .filter(|_| properties.four_way.bumps_light() && !material.unlit)
            .and_then(|name| {
                let file = self.texture_file(name)?;
                vtf::load_mips(|start, length| file.read(start, length), MAX_TEXTURE_SIDE, blocks).ok()
            });
        let maps = GlossMaps {
            bump,
            detail: self.detail_mips(&properties, blocks),
            glow_mask: modulate,
            ..GlossMaps::default()
        };
        Some((material, maps))
    }

    /// Animation frame `frame` of a sprite material's texture, as [`MaterialLoader::load_mips`]
    /// loads the first. `None` for a frame the texture does not have, and for materials
    /// that are not sprites, whose frames the editor never shows.
    pub fn load_frame_mips(&self, material: &str, frame: u32, blocks: bool) -> Option<Mips> {
        let key = material_key(material);
        let properties = self.properties(&key, 0)?;
        if !properties.animated_sprite(&key) {
            return None;
        }
        let file = self.texture_file(properties.texture.as_ref()?)?;
        vtf::load_frame_mips(
            |start, length| file.read(start, length),
            MAX_TEXTURE_SIDE,
            blocks,
            frame,
        )
        .ok()
    }

    /// Every game file a material is read from: its VMT and the ones it patches, its
    /// textures, its water normal map and its hotspot `.rect` file. Files that are not
    /// there are listed too, as the paths they would have.
    pub fn files(&self, material: &str) -> Vec<String> {
        let key = material_key(material);
        let mut files = Vec::new();
        self.vmt_chain(&key, 0, &mut files);
        if let Some(properties) = self.properties(&key, 0) {
            let textures = [
                &properties.texture,
                &properties.base_texture,
                &properties.second_texture,
                &properties.third_texture,
                &properties.fourth_texture,
                &properties.normal_map,
                &properties.four_way.second_bump_map,
                &properties.self_illum_mask,
            ];
            let textures = textures.into_iter().chain(properties.emissive.textures());
            files.extend(textures.flatten().map(|name| format!("materials/{name}.vtf")));
            if let Some(name) = &properties.rectangle_map {
                files.push(format!("materials/{name}.rect"));
            }
        }
        files
    }

    /// Whether a material is read from any of the `changed` game files.
    pub fn uses_any(&self, material: &str, changed: &HashSet<String>) -> bool {
        self.files(material).iter().any(|file| changed.contains(file))
    }

    /// Adds the VMT of material `key` to `files`, and those of the materials it patches.
    fn vmt_chain(&self, key: &str, depth: usize, files: &mut Vec<String>) {
        let path = format!("materials/{key}.vmt");
        let data = self.filesystem.read(&path);
        files.push(path);
        let Some(data) = data else { return };
        if depth >= MAX_PATCH_DEPTH {
            return;
        }
        let text = String::from_utf8_lossy(&data);
        let Ok(items) = mallet_kv::parse(&text) else { return };
        let root = items.iter().find_map(|item| match item {
            Item::Block(block) => Some(block),
            Item::Pair(_) => None,
        });
        let include = root
            .filter(|root| root.name.eq_ignore_ascii_case("patch"))
            .and_then(|root| root.get("include"));
        if let Some(include) = include {
            self.vmt_chain(&material_key(include), depth + 1, files);
        }
    }

    /// A material's texture as the viewports show it, decoded.
    fn image(&self, properties: &Properties) -> Option<Image> {
        let file = self.texture_file(properties.drawn_texture()?)?;
        let mut image = vtf::load(|start, length| file.read(start, length), MAX_TEXTURE_SIDE).ok()?;
        if properties.multiplies() {
            multiply_to_blend(&mut image.rgba);
        } else if properties.modulates() {
            modulate_to_blend(&mut image.rgba);
        }
        Some(image)
    }

    /// Opens a texture's VTF file, named without `materials/` or its extension.
    pub(crate) fn texture_file(&self, name: &str) -> Option<GameFile<'_>> {
        self.filesystem.open(&format!("materials/{name}.vtf"))
    }

    /// Loads a texture by its own name, such as `effects/flashlight001`, as projected
    /// textures and skyboxes name them, at most `max_side` pixels across.
    pub fn texture_image(&self, texture: &str, max_side: u32) -> Option<Image> {
        let name = normalize(texture);
        let name = name.strip_prefix("materials/").unwrap_or(&name);
        let name = name.strip_suffix(".vtf").unwrap_or(name);
        let file = self.texture_file(name)?;
        vtf::load(|start, length| file.read(start, length), max_side).ok()
    }

    /// Loads a material's texture at most `max_side` pixels across, for thumbnails. Water
    /// is rendered from its normal map as the surface looks in the game, so the browser
    /// shows what it is rather than the map's blue-grey normals. A blended material without
    /// a tool texture shows its layers together, so its blends look different from one
    /// another.
    pub fn thumbnail(&self, material: &str, max_side: u32) -> Option<Image> {
        let key = material_key(material);
        let properties = self.properties(&key, 0)?;
        let water = properties.material().water;
        if water.is_none() && properties.tool_texture != Some(true) && properties.second_texture.is_some() {
            let layers = self.blend_layers(&properties, max_side);
            if layers.len() >= 2 {
                return Some(composite_blend(&layers));
            }
        }
        let name = match &water {
            Some(_) => properties.normal_map.clone().or_else(|| properties.texture.clone()),
            None => properties.texture.clone(),
        }?;
        let file = self.texture_file(&name)?;
        let mut image = vtf::load(|start, length| file.read(start, length), max_side).ok()?;
        if let Some(water) = &water {
            render_water_thumbnail(&mut image.rgba, water);
        }
        Some(image)
    }

    /// The layers of a blended material that load, base first, each at most `max_side`
    /// pixels across. A layer that fails to load is left out.
    fn blend_layers(&self, properties: &Properties, max_side: u32) -> Vec<Image> {
        [
            properties.texture.as_deref(),
            properties.second_texture.as_deref(),
            properties.third_texture.as_deref(),
            properties.fourth_texture.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter_map(|name| {
            let file = self.texture_file(name)?;
            vtf::load(|start, length| file.read(start, length), max_side).ok()
        })
        .collect()
    }

    /// The game files [`MaterialLoader::thumbnail`] makes a material's thumbnail from: its
    /// VMT, the VMTs it includes, and the textures it shows. Empty when the VMT cannot be
    /// read.
    pub fn thumbnail_files(&self, material: &str) -> Vec<String> {
        let key = material_key(material);
        let Some(properties) = self.properties(&key, 0) else {
            return Vec::new();
        };
        let mut files = Vec::new();
        let mut vmt = Some(key);
        while let Some(name) = vmt.take().filter(|_| files.len() <= MAX_PATCH_DEPTH) {
            let path = format!("materials/{name}.vmt");
            vmt = self
                .filesystem
                .read(&path)
                .and_then(|data| mallet_kv::parse(&String::from_utf8_lossy(&data)).ok())
                .and_then(|items| {
                    items.iter().find_map(|item| match item {
                        Item::Block(block) if block.name.eq_ignore_ascii_case("patch") => {
                            block.get("include").map(material_key)
                        }
                        _ => None,
                    })
                });
            files.push(path);
        }
        let water = properties.material().water.is_some();
        let textures = if water {
            vec![properties.normal_map.clone().or_else(|| properties.texture.clone())]
        } else {
            vec![
                properties.texture.clone(),
                properties.second_texture.clone(),
                properties.third_texture.clone(),
                properties.fourth_texture.clone(),
            ]
        };
        files.extend(textures.into_iter().flatten().map(|name| format!("materials/{name}.vtf")));
        files
    }

    /// A short text that changes whenever the game file at `path`, such as
    /// `materials/brick/brickwall001a.vtf`, may have changed. `None` when the game has no
    /// such file.
    pub fn file_version(&self, path: &str) -> Option<String> {
        self.filesystem.version(path)
    }

    /// Every material in the game, such as `brick/brickwall001a`: the `.vmt` files under
    /// `materials/`, sorted.
    pub fn list(&self) -> Vec<String> {
        self.list_sourced().into_iter().map(|(name, _)| name).collect()
    }

    /// Like [`MaterialLoader::list`], with every source that has each material, as
    /// [`GameFs::sources`] lists them; the first is the one it loads from.
    pub fn list_sourced(&self) -> Vec<(String, Vec<usize>)> {
        self.filesystem
            .list_sourced("materials/", ".vmt")
            .into_iter()
            .filter_map(|(path, sources)| {
                let name = path.strip_prefix("materials/")?.strip_suffix(".vmt")?;
                Some((name.to_owned(), sources))
            })
            .collect()
    }

    /// The mounted sources of the game's files.
    pub fn sources(&self) -> Vec<crate::Source> {
        self.filesystem.sources().to_vec()
    }

    /// Where a material's VMT lies on disk, when it is a loose file.
    pub fn locate(&self, material: &str) -> Option<std::path::PathBuf> {
        self.filesystem
            .locate(&format!("materials/{}.vmt", material_key(material)))
    }

    /// A material's VMT text, from a loose file or a VPK.
    pub fn source_text(&self, material: &str) -> Option<String> {
        let data = self
            .filesystem
            .read(&format!("materials/{}.vmt", material_key(material)))?;
        Some(String::from_utf8_lossy(&data).into_owned())
    }

    /// The text of a hotspot material's `.rect` file, as [`Materials::rectangle_file`]
    /// reads it, without caching.
    pub fn rectangle_file(&self, material: &str) -> Option<String> {
        let name = self.properties(&material_key(material), 0)?.rectangle_map?;
        let data = self.filesystem.read(&format!("materials/{name}.rect"))?;
        Some(String::from_utf8_lossy(&data).into_owned())
    }

    /// What the texture browser's filters need to know about a material.
    pub fn describe(&self, material: &str) -> MaterialInfo {
        let key = material_key(material);
        let Some(properties) = self.properties(&key, 0) else {
            return MaterialInfo {
                error: true,
                ..MaterialInfo::default()
            };
        };
        let texture_exists = properties
            .texture
            .as_ref()
            .is_some_and(|name| self.filesystem.exists(&format!("materials/{name}.vtf")));
        MaterialInfo {
            translucent: !matches!(properties.alpha_mode(), AlphaMode::Opaque),
            self_illum: properties.self_illum == Some(true) || properties.emissive_blend().is_some(),
            envmap: properties.envmap.unwrap_or(false),
            water: properties.water,
            keywords: properties.keywords.unwrap_or_default(),
            error: !texture_exists,
        }
    }

    /// Everything about a material short of its pixels: what the editor makes of it, as
    /// [`MaterialLoader::measure`] gives it, and what its VMT says. `None` when the game
    /// has no such material.
    pub fn details(&self, material: &str) -> Option<(Material, MaterialDetails)> {
        let key = material_key(material);
        let properties = self.properties(&key, 0)?;
        let file = properties.drawn_texture().and_then(|name| self.texture_file(name));
        let texture_found = file.is_some();
        let size = file.and_then(|file| vtf::size(|start, length| file.read(start, length)).ok());
        let details = MaterialDetails {
            shader: properties.shader.clone(),
            texture: properties.drawn_texture().cloned(),
            browser_texture: properties
                .texture
                .clone()
                .filter(|_| properties.tool_texture == Some(true) && properties.draws_base_texture()),
            texture_found,
            blend_textures: [
                &properties.second_texture,
                &properties.third_texture,
                &properties.fourth_texture,
            ]
            .into_iter()
            .flatten()
            .cloned()
            .collect(),
            bump_map: properties.normal_map.clone(),
            surface_prop: properties.surface_prop.clone(),
            keywords: properties.keywords.clone().unwrap_or_default(),
            envmap: properties.envmap.unwrap_or(false),
            rectangle_map: properties.rectangle_map.clone(),
            text: self.source_text(&key).unwrap_or_default(),
        };
        let material = Material {
            size,
            ..properties.material()
        };
        Some((material, details))
    }

    /// The source a material's VMT is read from, such as `hl2_textures` or an addon.
    pub fn material_source(&self, material: &str) -> Option<crate::Source> {
        self.filesystem
            .source_of(&format!("materials/{}.vmt", material_key(material)))
            .cloned()
    }

    /// The source a model's `.mdl` is read from.
    pub fn model_source(&self, path: &str) -> Option<crate::Source> {
        self.filesystem.source_of(path).cloned()
    }

    /// Whether a model has a collision model, as physics props need: a `.phy` file
    /// beside its `.mdl`.
    pub fn model_has_collision(&self, path: &str) -> bool {
        let path = normalize(path);
        let stem = path.strip_suffix(".mdl").unwrap_or(&path);
        self.filesystem.exists(&format!("{stem}.phy"))
    }

    /// A material's shader in lower case and its keys as they are written, by name in
    /// lower case, with those of the materials it patches, for what [`Properties`] does
    /// not hold.
    pub(crate) fn written_keys(&self, key: &str, depth: usize) -> Option<(String, HashMap<String, String>)> {
        let data = self.filesystem.read(&format!("materials/{key}.vmt"))?;
        let items = mallet_kv::parse(&String::from_utf8_lossy(&data)).ok()?;
        let root = items.iter().find_map(|item| match item {
            Item::Block(block) => Some(block),
            Item::Pair(_) => None,
        })?;
        let written = |block: &Block| -> Vec<(String, String)> {
            settle_conditions(block)
                .pairs()
                .map(|pair| (pair.key.to_ascii_lowercase(), pair.value.clone()))
                .collect()
        };
        if !root.name.eq_ignore_ascii_case("patch") {
            let mut keys = HashMap::new();
            for (name, value) in written(root) {
                keys.entry(name).or_insert(value);
            }
            return Some((root.name.to_ascii_lowercase(), keys));
        }
        if depth >= MAX_PATCH_DEPTH {
            return None;
        }
        let (shader, mut keys) = self.written_keys(&material_key(root.get("include")?), depth + 1)?;
        for block in ["insert", "replace"].iter().filter_map(|name| root.blocks_named(name).next()) {
            keys.extend(written(block));
        }
        Some((shader, keys))
    }

    /// Reads a material's properties. The texture is `%tooltexture` if set, as Hammer's
    /// texture browser shows, otherwise `$basetexture`. A `patch` material takes the
    /// properties of the material it includes and applies its `insert` and `replace`
    /// blocks on top, keeping the included material's shader.
    fn properties(&self, key: &str, depth: usize) -> Option<Properties> {
        let data = self.filesystem.read(&format!("materials/{key}.vmt"))?;
        let text = String::from_utf8_lossy(&data);
        let items = mallet_kv::parse(&text).ok()?;
        let root = items.iter().find_map(|item| match item {
            Item::Block(block) => Some(block),
            Item::Pair(_) => None,
        })?;
        if !root.name.eq_ignore_ascii_case("patch") {
            return Some(Properties::read(&settle_conditions(root)));
        }
        let base = match root.get("include") {
            Some(include) if depth < MAX_PATCH_DEPTH => {
                self.properties(&material_key(include), depth + 1).unwrap_or_default()
            }
            _ => Properties::default(),
        };
        Some(
            ["insert", "replace"]
                .iter()
                .filter_map(|name| root.blocks_named(name).next())
                .map(|block| Properties {
                    shader: None,
                    ..Properties::read(&settle_conditions(block))
                })
                .fold(base, Properties::overridden_by),
        )
    }
}

/// A VMT block with its conditional keys settled as the material system settles them
/// on a PC with a modern graphics card: a key such as `srgb?$alpha` or `!hdr?$envmaptint`
/// stands in for `$alpha` or `$envmaptint` when its condition holds, ahead of the plain
/// key, and is left out when it does not. Child blocks are settled too, and the keys of
/// a child block named for the DirectX levels it is for, such as `>=dx90_20b`, replace
/// the block's own when the card's level is among them.
///
/// Such a card blends in sRGB and runs HDR, with the highest GPU level; games for
/// consoles and conditions Mallet does not know count as not holding.
fn settle_conditions(block: &Block) -> Block {
    let overridden: Vec<String> = block
        .pairs()
        .filter_map(|pair| match condition(&pair.key)? {
            (true, name) => Some(name.to_ascii_lowercase()),
            (false, _) => None,
        })
        .collect();
    let children: Vec<Block> = block.blocks().map(settle_conditions).collect();
    let fallback: Vec<Pair> = children
        .iter()
        .filter(|child| directx_level_holds(&child.name) == Some(true))
        .flat_map(|child| child.pairs().cloned())
        .collect();
    let replaced = |key: &str| {
        overridden.contains(&key.to_ascii_lowercase()) || fallback.iter().any(|pair| pair.key.eq_ignore_ascii_case(key))
    };
    let own = block.items.iter().filter_map(|item| match item {
        Item::Block(_) => None,
        Item::Pair(pair) => match condition(&pair.key) {
            Some((true, name)) => Some(Item::Pair(Pair::new(name, pair.value.clone()))),
            Some((false, _)) => None,
            None if replaced(&pair.key) => None,
            None => Some(item.clone()),
        },
    });
    let items = fallback
        .iter()
        .cloned()
        .map(Item::Pair)
        .chain(own)
        .chain(children.iter().cloned().map(Item::Block))
        .collect();
    Block {
        name: block.name.clone(),
        items,
    }
}

/// The DirectX level [`settle_conditions`] settles materials for: the highest the engine
/// knows.
const DIRECTX_LEVEL: i32 = 98;

/// Whether the card's DirectX level is among those a fallback block is named for, such
/// as `>=dx90_20b` or `<dx90`; `None` for a block with another kind of name.
fn directx_level_holds(name: &str) -> Option<bool> {
    let name = name.trim().to_ascii_lowercase();
    let (compare, rest): (fn(&i32, &i32) -> bool, &str) = if let Some(rest) = name.strip_prefix(">=") {
        (i32::ge, rest)
    } else if let Some(rest) = name.strip_prefix("<=") {
        (i32::le, rest)
    } else if let Some(rest) = name.strip_prefix('>') {
        (i32::gt, rest)
    } else if let Some(rest) = name.strip_prefix('<') {
        (i32::lt, rest)
    } else {
        return None;
    };
    let level = match rest.trim().strip_prefix("dx")? {
        "90_20b" => 92,
        digits => digits.parse().ok()?,
    };
    Some(compare(&DIRECTX_LEVEL, &level))
}

/// A conditional key's verdict and the key it stands in for, or `None` for a plain key.
fn condition(key: &str) -> Option<(bool, &str)> {
    key.split_once('?').map(|(test, name)| (condition_holds(test), name))
}

/// Whether a material key's condition, the part before its `?`, holds for the PC that
/// [`settle_conditions`] settles materials for.
fn condition_holds(test: &str) -> bool {
    let test = test.trim().to_ascii_lowercase();
    let (negated, test) = match test.strip_prefix('!') {
        Some(rest) => (true, rest.to_owned()),
        None => (false, test),
    };
    let level = |rest: &str| rest.trim().parse::<i32>().ok();
    let holds = match test.as_str() {
        "srgb" | "srgb_pc" | "hdr" => Some(true),
        "ldr" | "srgb_gameconsole" | "gameconsole" | "360" | "x360" | "ps3" => Some(false),
        _ => test
            .strip_prefix("gpu>=")
            .and_then(level)
            .map(|needed| GPU_LEVEL >= needed)
            .or_else(|| test.strip_prefix("gpu<").and_then(level).map(|limit| GPU_LEVEL < limit)),
    };
    match holds {
        Some(holds) => holds != negated,
        None => false,
    }
}

/// The GPU level of a modern graphics card, as `gpu>=` and `gpu<` conditions test it.
const GPU_LEVEL: i32 = 3;

/// A texture named by a material key, without `materials/` or `.vtf`, or `None` when the
/// key is missing or empty.
pub(crate) fn texture_key(block: &Block, key: &str) -> Option<String> {
    block
        .get(key)
        .map(|name| normalize(name).trim_end_matches(".vtf").to_owned())
        .filter(|name| !name.is_empty())
}

/// Applies `work` to every item using one thread per CPU core, keeping the input order.
pub fn parallel_map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(4, usize::from);
    let chunk = items.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(chunk)
            .map(|part| scope.spawn(|| part.iter().map(&work).collect::<Vec<R>>()))
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().expect("texture worker panicked"))
            .collect()
    })
}

/// A material colour such as `[1 0.5 0.5]` or `{255 128 128}`: square brackets hold 0 to 1
/// values, braces 0 to 255 ones.
pub(crate) fn material_color(text: &str) -> Option<[f32; 3]> {
    let bytes = text.trim().starts_with('{');
    let values: Vec<f32> = text
        .split(|c: char| c.is_whitespace() || matches!(c, '[' | ']' | '{' | '}'))
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<f32>().ok())
        .collect::<Option<_>>()?;
    let scale = if bytes { 1.0 / 255.0 } else { 1.0 };
    match values.as_slice() {
        [grey] => Some([grey * scale; 3]),
        [r, g, b, ..] => Some([r * scale, g * scale, b * scale]),
        _ => None,
    }
}

/// The picture the editor shows for a `Refract` material that has none: its tint, plain.
fn refract_picture(tint: [f32; 3]) -> Mips {
    let pixel = tint.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
    let data = [pixel[0], pixel[1], pixel[2], 255].repeat((REFRACT_SIDE * REFRACT_SIDE) as usize);
    Mips::from_rgba(
        (REFRACT_SIDE, REFRACT_SIDE),
        vtf::Level {
            width: REFRACT_SIDE,
            height: REFRACT_SIDE,
            data,
        },
    )
}

/// Reads two numbers a VMT writes as `[x y]`, or one number that counts for both.
pub(crate) fn material_pair(text: &str) -> Option<[f32; 2]> {
    let values: Vec<f32> = text
        .split(|c: char| c.is_whitespace() || matches!(c, '[' | ']'))
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<f32>().ok().filter(|value| value.is_finite()))
        .collect::<Option<_>>()?;
    match values.as_slice() {
        [both] => Some([*both; 2]),
        [x, y, ..] => Some([*x, *y]),
        [] => None,
    }
}

/// The cache key for a material: lower case, forward slashes, without the `materials/`
/// prefix or `.vmt` extension.
pub(crate) fn material_key(material: &str) -> String {
    let key = normalize(material);
    let key = key.strip_prefix("materials/").unwrap_or(&key);
    key.strip_suffix(".vmt").unwrap_or(key).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undoes_joins_and_writes_texture_transforms() {
        let turned = TextureTransform::from_parts([0.5, 0.5], [2.0, 4.0], 30.0, [0.25, 0.0]);
        let moved = TextureTransform::from_parts([0.0, 0.0], [1.0, 3.0], 0.0, [0.0, 0.5]);
        let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5;
        let spot = [0.3, 0.7];
        assert!(close(turned.inverse().unwrap().apply(turned.apply(spot)), spot));
        assert!(close(moved.after(&turned).apply(spot), moved.apply(turned.apply(spot))));
        let read = TextureTransform::parse(&turned.text()).unwrap();
        assert!(close(read.apply(spot), turned.apply(spot)));
        assert_eq!(TextureTransform::from_parts([0.0; 2], [0.0, 1.0], 0.0, [0.0; 2]).inverse(), None);
    }

    #[test]
    fn lists_the_game_materials_and_makes_thumbnails() {
        let Some(dir) = std::env::var_os("MALLET_GAME_DIR") else {
            return;
        };
        let materials = Materials::new(GameFs::from_gameinfo(std::path::Path::new(&dir)).unwrap());
        let loader = materials.loader();
        let started = std::time::Instant::now();
        let list = loader.list();
        eprintln!("{} materials listed in {:?}", list.len(), started.elapsed());
        assert!(list.iter().any(|name| name == "tools/toolsnodraw"));
        let started = std::time::Instant::now();
        let thumbnail = loader.thumbnail("brick/brickwall001a", 128).unwrap();
        eprintln!(
            "thumbnail {}x{} in {:?}",
            thumbnail.pixel_width,
            thumbnail.pixel_height,
            started.elapsed()
        );
        assert!(thumbnail.pixel_width <= 128 && thumbnail.pixel_height <= 128);
    }

    fn properties_of(text: &str) -> Properties {
        let items = mallet_kv::parse(text).unwrap();
        match &items[0] {
            Item::Block(block) => Properties::read(block),
            Item::Pair(_) => panic!("expected a material block"),
        }
    }

    #[test]
    fn water_takes_what_the_engines_shader_reads() {
        let water = |vmt: &str| properties_of(vmt).material().water;
        let river = water(
            "Water { \"$fogcolor\" \"{ 51 102 128 }\" \"$reflecttexture\" \"_rt_WaterReflection\" \
             \"$refracttexture\" \"_rt_WaterRefraction\" \"$envmap\" \"env_cubemap\" \"$reflectamount\" \"2\" \
             \"$scroll1\" \"[.01 .02 .05]\" \"$scroll2\" \"[-.025 .025 .075]\" }",
        )
        .expect("the Water shader is water");
        assert!(river.reflects && river.refracts && river.cheap.is_none());
        assert!((river.fog_color[0] - 0.029).abs() < 1e-3, "a screen colour becomes light: {river:?}");
        assert_eq!(river.reflect_amount, 2.0);
        assert_eq!(river.scroll, Some([[0.01, 0.02], [-0.025, 0.025]]));

        let cheap = water(
            "Water { \"$forcecheap\" \"1\" \"$envmap\" \"env_cubemap\" \"$reflecttexture\" \"a\" \
             \"$refracttexture\" \"b\" }",
        )
        .unwrap();
        assert!(!cheap.reflects && !cheap.refracts && cheap.cheap.is_some_and(|cheap| cheap.opaque));

        let nested = water("Water { \"Water_DX90\" { \"$reflecttexture\" \"a\" } \"Water_DX60\" { \"$refracttexture\" \"b\" } }").unwrap();
        assert!(nested.reflects && !nested.refracts);

        assert!(water("LightmappedGeneric { \"$abovewater\" \"1\" \"$basetexture\" \"a\" }").is_none());
    }

    #[test]
    fn water_is_drawn_from_its_moving_normal_map() {
        let look = properties_of(
            "Water { \"%tooltexture\" \"dev/preview\" \"$normalmap\" \"dev/water_normal\" \"$translucent\" \"1\" \"Proxies\" { \
             \"AnimatedTexture\" { \"animatedtexturevar\" \"$normalmap\" \"animatedtextureframerate\" \"30\" } \
             \"TextureScroll\" { \"texturescrollvar\" \"$bumptransform\" \"texturescrollrate\" \"1\" } } }",
        );
        assert_eq!(look.drawn_texture().map(String::as_str), Some("dev/water_normal"));
        let material = look.material();
        assert_eq!(material.frame_rate, 30.0);
        assert_eq!(material.alpha, AlphaMode::Opaque);
        let moved = material.motion.expect("the scroll is read").at(0.25).base.expect("it moves the normal map");
        assert!((moved.offset[0] - 0.25).abs() < 1e-4, "{moved:?}");
    }

    #[test]
    fn an_emissive_blend_takes_the_shaders_own_values() {
        let blend = |text: &str| properties_of(text).material().emissive;
        let textures = "$EmissiveBlendBaseTexture a $EmissiveBlendFlowTexture b $EmissiveBlendTexture c";
        let full = blend(&format!(
            "VertexLitGeneric {{ $EmissiveBlendEnabled 1 $EmissiveBlendStrength 0.5 $EmissiveBlendTint \"[8 8 4]\" \
             $EmissiveBlendScrollVector \"[0 0.5]\" {textures} }}"
        ))
        .expect("an emissive blend");
        assert_eq!(full.light(), [4.0, 4.0, 2.0]);
        assert_eq!(full.offset(2.5), [0.0, 0.25]);
        assert_eq!(full.offset(1002.5), [0.0, 0.25], "the clock starts over after 1000 seconds");
        let bare = blend(&format!(
            "VertexLitGeneric {{ $EmissiveBlendEnabled 1 $EmissiveBlendStrength 3 {textures} }}"
        ))
        .expect("an emissive blend");
        assert_eq!((bare.light(), bare.scroll), ([1.0; 3], [0.11, 0.124]));
        for (text, why) in [
            ("VertexLitGeneric { $EmissiveBlendStrength 1", "not switched on"),
            ("VertexLitGeneric { $EmissiveBlendEnabled 0 $EmissiveBlendStrength 1", "switched off"),
            ("VertexLitGeneric { $EmissiveBlendEnabled 1", "no strength means none"),
            ("UnlitGeneric { $EmissiveBlendEnabled 1 $EmissiveBlendStrength 1", "a shader without the pass"),
        ] {
            assert_eq!(blend(&format!("{text} {textures} }}")), None, "{why}");
        }
        let half = "VertexLitGeneric { $EmissiveBlendEnabled 1 $EmissiveBlendStrength 1 $EmissiveBlendBaseTexture a }";
        assert_eq!(blend(half), None, "textures left out");
    }

    #[test]
    fn proxies_drive_an_emissive_blend() {
        let material = properties_of(
            "VertexLitGeneric { $EmissiveBlendEnabled 1 $EmissiveBlendStrength 0 $EmissiveBlendBaseTexture a \
             $EmissiveBlendFlowTexture b $EmissiveBlendTexture c Proxies { \
             Sine { resultVar $EmissiveBlendStrength sinePeriod 4 sineMin 0 sineMax 1 } \
             LinearRamp { rate 0.5 resultVar $EmissiveBlendScrollVector[1] } } }",
        )
        .material();
        let (still, motion) = (material.emissive.expect("a strength proxies raise"), material.motion.expect("proxies"));
        assert_eq!(still.strength, 0.0);
        let at = |seconds: f64| still.driven_by(&motion.at(seconds));
        assert!((at(1.0).strength - 1.0).abs() < 1e-6 && at(3.0).strength.abs() < 1e-6);
        assert_eq!(at(2.0).scroll, [0.11, 1.0]);
        let unknown = properties_of(
            "VertexLitGeneric { $EmissiveBlendEnabled 1 $EmissiveBlendStrength 0 $EmissiveBlendBaseTexture a \
             $EmissiveBlendFlowTexture b $EmissiveBlendTexture c Proxies { \
             Health { resultVar $EmissiveBlendStrength } } }",
        );
        assert_eq!(unknown.material().emissive, None, "a proxy only the game can run");
    }

    #[test]
    fn a_glow_is_read_where_the_shader_reads_it() {
        let glow = |text: &str| {
            let material = properties_of(text).material();
            material.self_illum.map(|_| material.glow_mask)
        };
        assert_eq!(glow("VertexLitGeneric { $basetexture a }"), None);
        assert_eq!(glow("VertexLitGeneric { $selfillum 1 }"), Some(GlowMask::BaseAlpha));
        assert_eq!(glow("VertexLitGeneric { $selfillum 1 $selfillummask m }"), Some(GlowMask::Texture));
        let bumped = "$selfillum 1 $selfillummask m $bumpmap n";
        assert_eq!(glow(&format!("VertexLitGeneric {{ {bumped} }}")), Some(GlowMask::BaseAlpha));
        assert_eq!(glow(&format!("VertexLitGeneric {{ {bumped} $phong 1 }}")), Some(GlowMask::Texture));
        let citadel = "$selfillum_envmapmask_alpha 1 $envmapmask m";
        assert_eq!(glow(&format!("VertexLitGeneric {{ {citadel} }}")), Some(GlowMask::EnvmapMaskAlpha));
        assert_eq!(glow(&format!("VertexLitGeneric {{ {citadel} $bumpmap n }}")), None);
    }

    #[test]
    fn a_glow_by_alpha_needs_a_texture_with_alpha() {
        let root = std::env::temp_dir().join(format!("mallet-glow-alpha-{}", std::process::id()));
        std::fs::create_dir_all(root.join("materials")).unwrap();
        let gameinfo = "GameInfo { FileSystem { SearchPaths { game \"|gameinfo_path|.\" } } }";
        std::fs::write(root.join("gameinfo.txt"), gameinfo).unwrap();
        let picture = [200, 180, 160, 128].repeat(16);
        for (name, format) in [("clear", vtf::WriteFormat::Rgba8888), ("solid", vtf::WriteFormat::Rgb888)] {
            std::fs::write(root.join(format!("materials/{name}.vtf")), vtf::encode(4, 4, &picture, format)).unwrap();
            let glow = format!("VertexLitGeneric {{ $basetexture {name} $selfillum 1 }}");
            std::fs::write(root.join(format!("materials/{name}.vmt")), glow).unwrap();
            let masked = format!("VertexLitGeneric {{ $basetexture {name} $selfillum 1 $selfillummask clear }}");
            std::fs::write(root.join(format!("materials/{name}_masked.vmt")), masked).unwrap();
        }
        let emissive = "patch { include materials/solid.vmt insert { $EmissiveBlendEnabled 1 $EmissiveBlendStrength 1 \
                        $EmissiveBlendBaseTexture solid $EmissiveBlendFlowTexture clear $EmissiveBlendTexture clear } }";
        std::fs::write(root.join("materials/patched.vmt"), emissive).unwrap();
        let loader = Materials::new(GameFs::from_gameinfo(&root).unwrap()).loader();
        let glows = ["clear", "solid", "clear_masked", "solid_masked"].map(|name| {
            let (material, mips) = loader.load_mips(name, false);
            assert!(mips.is_some(), "{name}");
            assert_eq!(material.self_illum, loader.load(name).self_illum);
            material.self_illum.is_some()
        });
        let patched = loader.load("patched").emissive;
        let maps = loader.load_gloss_maps("patched", false).emissive;
        let pictures = loader.load_glow("patched", 4).emissive;
        let files = loader.files("patched");
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(glows, [true, false, true, true]);
        assert_eq!(patched.map(|blend| blend.light()), Some([1.0; 3]), "a patch adds the pass");
        assert!(maps.is_some_and(|maps| maps.second.is_plain()) && pictures.is_some());
        assert!(files.contains(&"materials/clear.vtf".to_owned()), "its textures are watched");
    }

    #[test]
    fn stock_materials_glow_as_their_shaders_read_them() {
        let Some(dir) = std::env::var_os("MALLET_GAME_DIR") else {
            return;
        };
        let filesystem = GameFs::with_mounts(std::path::Path::new(&dir), &|_| false).unwrap();
        let loader = Materials::new(filesystem).loader();
        let glow = |name: &str| {
            let material = loader.measure(name);
            material.self_illum.map(|_| material.glow_mask)
        };
        assert_eq!(glow("models/props_combine/combine_intwallunit_sheet"), Some(GlowMask::BaseAlpha));
        assert_eq!(glow("models/combine_soldier/combinesoldiersheet"), Some(GlowMask::Texture));
        let wreck = "models/props_combine/combine_citadelwall_destroyed01a";
        assert_eq!(glow(wreck), Some(GlowMask::EnvmapMaskAlpha));
        assert!(loader.load_gloss_maps(wreck, true).glow_mask.is_some());
        assert_eq!(glow("models/props_c17/oil_drum001a"), None);
        let vortigaunt = loader.measure("models/vortigaunt/vortigaunt_blue");
        assert_eq!(vortigaunt.emissive, None, "only the creature's own proxy lights it");
        let white = loader.texture_file("vgui/white").expect("vgui/white");
        let white = vtf::load_mips(|start, length| white.read(start, length), MAX_TEXTURE_SIDE, true).unwrap();
        assert!(white.is_plain(), "a glow that scrolls over it stands still");
    }

    #[test]
    fn no_cull_materials_show_from_behind() {
        let two_sided = |text: &str| properties_of(text).material().two_sided;
        for shader in ["VertexLitGeneric", "UnlitGeneric", "UnlitTwoTexture", "Refract", "LightmappedGeneric"] {
            assert!(!two_sided(&format!("{shader} {{ \"$basetexture\" \"a\" }}")), "{shader}");
            assert!(two_sided(&format!("{shader} {{ \"$nocull\" \"1\" }}")), "{shader}");
            assert!(!two_sided(&format!("{shader} {{ \"$nocull\" \"0\" }}")), "{shader}");
        }
        assert!(two_sided("VertexLitGeneric { $NoCull 1 $translucent 1 }"));
        assert!(two_sided("SpriteCard { \"$basetexture\" \"a\" }"));
        assert!(!Material::missing().two_sided);
    }

    #[test]
    fn patches_and_skins_bring_their_own_no_cull() {
        let root = std::env::temp_dir().join(format!("mallet-no-cull-{}", std::process::id()));
        let folder = root.join("materials/models/leaf");
        std::fs::create_dir_all(&folder).unwrap();
        let gameinfo = "GameInfo { FileSystem { SearchPaths { game \"|gameinfo_path|.\" } } }";
        std::fs::write(root.join("gameinfo.txt"), gameinfo).unwrap();
        for (name, text) in [
            ("plain", "VertexLitGeneric { $basetexture a }"),
            ("leaf", "VertexLitGeneric { $basetexture a $nocull 1 }"),
            ("kept", "patch { include materials/models/leaf/leaf.vmt insert { $color2 \"[1 0 0]\" } }"),
            ("added", "patch { include materials/models/leaf/plain.vmt insert { $nocull 1 } }"),
            ("taken", "patch { include materials/models/leaf/leaf.vmt replace { $nocull 0 } }"),
        ] {
            std::fs::write(folder.join(format!("{name}.vmt")), text).unwrap();
        }
        let loader = Materials::new(GameFs::from_gameinfo(&root).unwrap()).loader();
        let two_sided = ["plain", "leaf", "kept", "added", "taken"]
            .map(|name| loader.load(&format!("models/leaf/{name}")).two_sided);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(two_sided, [false, true, true, true, false]);
    }

    #[test]
    fn blended_materials_name_their_second_texture() {
        let blend = properties_of(
            "WorldVertexTransition { \"$basetexture\" \"nature/grass\" \"$basetexture2\" \"Nature/Dirt.vtf\" }",
        );
        assert_eq!(blend.texture.as_deref(), Some("nature/grass"));
        assert_eq!(blend.second_texture.as_deref(), Some("nature/dirt"));
        let patched = Properties::default().overridden_by(blend);
        assert_eq!(patched.second_texture.as_deref(), Some("nature/dirt"));
        assert!(properties_of("LightmappedGeneric { \"$basetexture\" \"brick/brick\" }")
            .second_texture
            .is_none());
        let four = properties_of(
            "Lightmapped_4WayBlend { \"$basetexture\" \"a\" \"$basetexture2\" \"b\" \"$basetexture3\" \"c\" \"$basetexture4\" \"d\" }",
        );
        assert_eq!(four.third_texture.as_deref(), Some("c"));
        assert_eq!(four.fourth_texture.as_deref(), Some("d"));
        assert!(four.material().four_way);
        assert!(!patched.material().four_way);
        assert!(four.material().four_way_mix.is_some());
        let multi = properties_of("MultiBlend { \"$basetexture\" \"a\" \"$basetexture2\" \"b\" }").material();
        assert!(multi.four_way && multi.four_way_mix.is_none());
    }

    #[test]
    fn four_texture_mixes_draw_their_base_texture_and_not_the_tool_texture() {
        let text = |shader: &str| {
            format!(
                "{shader} {{ \"$basetexture\" \"road\" \"%tooltexture\" \"road_tool\" \"$detail\" \"noise\" \"$bumpmap\" \"road_normal\" }}"
            )
        };
        let four = properties_of(&text("Lightmapped_4WayBlend"));
        assert_eq!(four.drawn_texture().map(String::as_str), Some("road"));
        assert_eq!(four.texture.as_deref(), Some("road_tool"), "thumbnails keep the tool texture");
        assert!(four.material().detail.is_some());
        assert!(four.material().four_way_bump);
        let plain = properties_of(&text("LightmappedGeneric"));
        assert_eq!(plain.drawn_texture().map(String::as_str), Some("road_tool"));
        assert!(plain.material().detail.is_none() && !plain.material().four_way_bump);
        let patched = four.overridden_by(properties_of("replace { \"$basetexture\" \"path\" \"$ssbump\" \"1\" }"));
        assert_eq!(patched.drawn_texture().map(String::as_str), Some("path"));
        assert!(!patched.material().four_way_bump);
    }

    #[test]
    fn seamless_materials_leave_out_what_the_game_does_not_lay_on_with_them() {
        let keys = "\"$basetexture\" \"a\" \"$SEAMLESS_SCALE\" \".005\" \"$detail\" \"d\"
            \"$basetexturetransform\" \"center .5 .5 scale 2 2 rotate 0 translate 0 0\"";
        for shader in ["WorldVertexTransition", "LightmappedGeneric", "Lightmapped_4WayBlend"] {
            let material = properties_of(&format!("{shader} {{ {keys} }}")).material();
            assert_eq!(material.seamless, Some(0.005), "{shader}");
            assert!(material.detail.is_none(), "{shader}");
            assert!(material.base_transform.is_identity(), "{shader}");
        }
        for shader in ["VertexLitGeneric", "UnlitGeneric", "WorldTwoTextureBlend"] {
            let material = properties_of(&format!("{shader} {{ {keys} }}")).material();
            assert_eq!(material.seamless, None, "{shader}");
            assert!(material.detail.is_some() && !material.base_transform.is_identity(), "{shader}");
        }
    }

    #[test]
    fn a_seamless_scale_of_zero_counts_as_none_and_a_patch_can_set_it() {
        let plain = properties_of("LightmappedGeneric { \"$basetexture\" \"a\" \"$seamless_scale\" \"0\" }");
        assert_eq!(plain.material().seamless, None);
        let patched = plain.overridden_by(properties_of("patch { \"$seamless_scale\" \".007\" }"));
        assert_eq!(patched.material().seamless, Some(0.007));
        let tool = properties_of(
            "LightmappedGeneric { \"$basetexture\" \"a\" \"%tooltexture\" \"b\" \"$seamless_scale\" \"1\" }",
        );
        assert_eq!(tool.material().seamless, None, "the tool texture shows on the face's own axes");
    }

    #[test]
    fn two_texture_blends_draw_their_base_texture_and_not_the_tool_texture() {
        let scaled = "center .5 .5 scale 2 2 rotate 0 translate 0 0";
        let blend = properties_of(&format!(
            "WorldVertexTransition {{ \"$basetexture\" \"dirt\" \"$basetexture2\" \"grass\" \"%tooltexture\" \"mixed_tool\" \"$detail\" \"noise\" \"$basetexturetransform\" \"{scaled}\" }}"
        ));
        assert_eq!(blend.drawn_texture().map(String::as_str), Some("dirt"));
        assert_eq!(blend.second_texture.as_deref(), Some("grass"));
        assert_eq!(blend.texture.as_deref(), Some("mixed_tool"), "thumbnails keep the tool texture");
        assert_eq!(blend.tool_texture, Some(true), "thumbnails keep the tool texture");
        assert!(blend.material().detail.is_some());
        assert_eq!(blend.material().base_transform, TextureTransform::parse(scaled).unwrap());
        let patched = blend.overridden_by(properties_of("replace { \"$basetexture\" \"mud\" }"));
        assert_eq!(patched.drawn_texture().map(String::as_str), Some("mud"));

        let without = properties_of("WorldVertexTransition { \"$basetexture\" \"dirt\" \"$basetexture2\" \"grass\" }");
        assert_eq!(without.drawn_texture().map(String::as_str), Some("dirt"));
        let only_tool = properties_of("WorldVertexTransition { \"%tooltexture\" \"mixed_tool\" }");
        assert_eq!(only_tool.drawn_texture().map(String::as_str), Some("mixed_tool"));
        let monitor = properties_of("UnlitTwoTexture { \"$basetexture\" \"_rt_camera\" \"%tooltexture\" \"dev/dev_monitor\" }");
        assert_eq!(monitor.drawn_texture().map(String::as_str), Some("dev/dev_monitor"));
    }

    #[test]
    fn water_thumbnails_are_opaque_and_follow_the_tint() {
        let water = properties_of("Water { \"$fogcolor\" \"[0 0 1]\" }").material().water.unwrap();
        // A flat normal (128, 128) and a tilted one must both come out opaque; the flat one
        // takes the tint, so blue dominates.
        let mut rgba = vec![128, 128, 255, 37, 40, 200, 255, 9];
        render_water_thumbnail(&mut rgba, &water);
        assert_eq!((rgba[3], rgba[7]), (255, 255));
        assert!(rgba[2] > rgba[0], "the blue tint shows through: {rgba:?}");
        assert_ne!(rgba[4..7], rgba[0..3], "the ripples change the surface");
    }

    /// A solid layer of `width` by `height` pixels, each `color`.
    fn solid_layer(color: [u8; 4], width: u32, height: u32) -> Image {
        Image {
            width,
            height,
            pixel_width: width,
            pixel_height: height,
            rgba: color.repeat((width * height) as usize),
        }
    }

    fn pixel_at(image: &Image, x: u32, y: u32) -> [u8; 4] {
        let offset = ((y * image.pixel_width + x) * 4) as usize;
        image.rgba[offset..offset + 4].try_into().unwrap()
    }

    #[test]
    fn blended_thumbnails_split_along_the_diagonal() {
        let red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        let base = Image {
            width: 8,
            height: 8,
            ..solid_layer(red, 4, 4)
        };
        let image = composite_blend(&[base, solid_layer(blue, 4, 4)]);
        assert_eq!(
            (image.width, image.height),
            (8, 8),
            "the base texture's full size is kept"
        );
        assert_eq!((image.pixel_width, image.pixel_height), (4, 4));
        assert_eq!(pixel_at(&image, 0, 0), red);
        assert_eq!(pixel_at(&image, 3, 3), blue);
        assert_eq!(pixel_at(&image, 3, 0), BLEND_LINE, "the diagonal is drawn in grey");
        assert_eq!(pixel_at(&image, 0, 3), BLEND_LINE, "the diagonal is drawn in grey");
    }

    #[test]
    fn blended_thumbnails_fill_quadrants() {
        let layers = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 0, 255]]
            .map(|color| solid_layer(color, 4, 4));
        let four = composite_blend(&layers);
        assert_eq!(pixel_at(&four, 0, 0), [255, 0, 0, 255]);
        assert_eq!(pixel_at(&four, 3, 0), [0, 255, 0, 255]);
        assert_eq!(pixel_at(&four, 0, 3), [0, 0, 255, 255]);
        assert_eq!(pixel_at(&four, 3, 3), [255, 255, 0, 255]);
        assert_eq!(pixel_at(&four, 2, 0), BLEND_LINE, "the quadrants are divided in grey");
        assert_eq!(pixel_at(&four, 0, 2), BLEND_LINE, "the quadrants are divided in grey");

        let three = composite_blend(&layers[..3]);
        assert_eq!(
            pixel_at(&three, 3, 3),
            [0, 0, 255, 255],
            "the third layer fills the bottom"
        );
    }
}
