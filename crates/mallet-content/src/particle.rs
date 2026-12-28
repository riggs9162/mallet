//! What a material looks like on a particle: how `SpriteCard`, `UnlitGeneric` and the
//! other shaders particle systems use blend, tint and size it, with the defaults of the
//! Source SDK's `spritecard.cpp` for the keys a material leaves out.

use std::collections::HashMap;

use crate::material::{material_color, material_key};
use crate::sheet::Sheet;
use crate::vpk::normalize;
use crate::vtf::{self, Mips};
use crate::MaterialLoader;

/// Largest side, in pixels, of the textures particles are drawn with. A sprite sheet
/// divides it between dozens of frames, so it is larger than for surfaces.
const MAX_SIDE: u32 = 2048;

/// The render modes that make a `Sprite` material add light, by their numbers in
/// `$spriterendermode`.
const GLOW: i32 = 3;
const TRANS_ADD: i32 = 5;
const TRANS_ALPHA_ADD: i32 = 8;
const WORLD_GLOW: i32 = 9;

/// The shaders particles are drawn differently by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParticleShader {
    /// `SpriteCard`: animated, sized by its distance, faded near surfaces, never fogged.
    SpriteCard,
    /// `UnlitGeneric`, `Sprite` and the like: the texture times the particle's colour.
    Plain,
    /// `Refract`: bends what is behind it, as heat haze does.
    Refract,
}

/// How a particle's colour meets what is behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParticleBlend {
    /// Covers what is behind by its opacity.
    Mix,
    /// Added to what is behind, scaled by its opacity.
    Add,
    /// Added to what is behind, which is first dimmed by its opacity: `$addoverblend`,
    /// `$addself` and `$addbasetexture2`.
    AddOver,
    /// Covers what is behind.
    Opaque,
    /// Multiplies what is behind, as the `Modulate` shader does: by the picture, or with
    /// `$mod2x` by twice the picture, so mid grey changes nothing.
    Multiply { twice: bool },
}

/// A material as particles show it.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleMaterial {
    pub shader: ParticleShader,
    pub blend: ParticleBlend,
    /// `$color` and `$alpha`, as light.
    pub tint: [f32; 4],
    /// Whether the particle's colour and opacity count (`$vertexcolor`, `$vertexalpha`).
    pub vertex_color: bool,
    pub vertex_alpha: bool,
    /// `$orientation`: 0 faces the camera, 1 turns around the vertical, 2 lies flat.
    pub orientation: u8,
    /// `$ignorez`: drawn in front of everything.
    pub ignore_z: bool,
    /// `$nofog`, which `SpriteCard` never needs.
    pub no_fog: bool,
    /// The distance over which it fades where it meets a surface; `None` leaves a hard edge.
    pub depth_blend: Option<f32>,
    pub overbright: f32,
    /// `$addself` and `$addbasetexture2`: how much is added on top of the blend.
    pub add_self: f32,
    pub add_second: f32,
    /// `$blendframes`: one frame fades into the next.
    pub blend_frames: bool,
    pub dual_sequence: bool,
    /// `$sequence_blend_mode`: 0 averages the two sequences, 1 takes the first's opacity
    /// and the second's colour, 2 lays the second over the first.
    pub sequence_blend: u8,
    pub brighter_frame: [bool; 2],
    /// `$zoomanimateseq2`, how much the second sequence grows while it plays.
    pub zoom_second: f32,
    /// `$extractgreenalpha`: the picture is grey, two frames to a texture.
    pub green_alpha: bool,
    /// The least and greatest radius as a share of the distance.
    pub min_size: f32,
    pub max_size: f32,
    /// The radius, as a share of the distance, where it starts and ends fading out.
    pub start_fade_size: f32,
    pub end_fade_size: f32,
    pub max_distance: f32,
    pub far_fade: f32,
    /// `$splinetype`: ropes bend the texture along their curve in the vertex shader.
    pub spline: bool,
    /// `$refractamount`, how far a `Refract` material bends what is behind it.
    pub refract_amount: f32,
    /// `$bluramount`: a `Refract` material blurs it as well.
    pub blurs: bool,
    texture: Option<String>,
    ramp: Option<String>,
}

/// The textures of a particle material.
#[derive(Debug)]
pub struct ParticleMaps {
    pub base: Mips,
    /// `$ramptexture`, which gives the picture's brightness a colour, or the
    /// `$refracttinttexture` of a `Refract` material.
    pub ramp: Option<Mips>,
    pub sheet: Option<Sheet>,
}

/// The keys of a material as numbers and flags.
struct Keys(HashMap<String, String>);

impl Keys {
    /// The number a value starts with, as the engine reads it: `1 //2` is 1.
    fn number(&self, key: &str) -> Option<f32> {
        let text = self.0.get(key)?.trim();
        let end = text
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
            .unwrap_or(text.len());
        text[..end].parse::<f32>().ok().filter(|value| value.is_finite())
    }

    fn flag(&self, key: &str) -> bool {
        self.number(key).is_some_and(|value| value != 0.0)
    }

    fn or(&self, key: &str, default: f32) -> f32 {
        self.number(key).unwrap_or(default)
    }

    fn texture(&self, key: &str) -> Option<String> {
        let name = normalize(self.0.get(key)?);
        let name = name.trim_end_matches(".vtf");
        (!name.is_empty()).then(|| name.to_owned())
    }
}

impl ParticleMaterial {
    fn read(shader: &str, keys: &Keys) -> Self {
        let multiplies = shader.starts_with("modulate");
        let render_mode = keys.number("$spriterendermode").filter(|_| shader == "sprite").map(|mode| mode as i32);
        let shader = match shader {
            _ if shader.starts_with("spritecard") => ParticleShader::SpriteCard,
            _ if shader.starts_with("refract") => ParticleShader::Refract,
            _ => ParticleShader::Plain,
        };
        let card = shader == ParticleShader::SpriteCard;
        let additive = keys.flag("$additive");
        let (add_self, add_second) = (keys.or("$addself", 0.0), keys.or("$addbasetexture2", 0.0));
        let adds_over = card && (keys.flag("$addoverblend") || add_self != 0.0 || add_second != 0.0);
        let vertex_alpha = card || keys.flag("$vertexalpha");
        let opacity = keys.or("$alpha", 1.0);
        let refracts = shader == ParticleShader::Refract;
        let blend = if refracts {
            ParticleBlend::Mix
        } else if multiplies {
            ParticleBlend::Multiply {
                twice: keys.flag("$mod2x"),
            }
        } else if render_mode == Some(TRANS_ALPHA_ADD) {
            ParticleBlend::AddOver
        } else if matches!(render_mode, Some(TRANS_ADD | GLOW | WORLD_GLOW)) {
            ParticleBlend::Add
        } else if adds_over {
            ParticleBlend::AddOver
        } else if additive {
            ParticleBlend::Add
        } else if card || vertex_alpha || opacity < 1.0 || keys.flag("$translucent") {
            ParticleBlend::Mix
        } else {
            ParticleBlend::Opaque
        };
        let light = |channel: f32| channel.max(0.0).powf(crate::material::SCREEN_GAMMA);
        let color = |key: &str| keys.0.get(key).and_then(|text| material_color(text)).unwrap_or([1.0; 3]);
        let (first, second) = if refracts {
            (color("$refracttint"), [1.0; 3])
        } else {
            (color("$color"), color("$color2"))
        };
        let [red, green, blue] = std::array::from_fn(|channel| light(first[channel] * second[channel]));
        Self {
            shader,
            blend,
            tint: if card { [1.0; 4] } else { [red, green, blue, opacity.clamp(0.0, 1.0)] },
            vertex_color: card || keys.flag("$vertexcolor"),
            vertex_alpha,
            orientation: if card { keys.or("$orientation", 0.0).clamp(0.0, 2.0) as u8 } else { 0 },
            ignore_z: keys.flag("$ignorez"),
            no_fog: card || keys.flag("$nofog"),
            depth_blend: (card && keys.or("$depthblend", 1.0) != 0.0)
                .then(|| keys.or("$depthblendscale", 50.0).max(0.01)),
            overbright: if card { keys.or("$overbrightfactor", 1.0) } else { 1.0 },
            add_self: if card { add_self } else { 0.0 },
            add_second: if card { add_second } else { 0.0 },
            blend_frames: card && keys.or("$blendframes", 1.0) != 0.0 && !keys.flag("$splinetype"),
            dual_sequence: card && keys.flag("$dualsequence"),
            sequence_blend: keys.or("$sequence_blend_mode", 0.0).clamp(0.0, 2.0) as u8,
            brighter_frame: [
                card && keys.flag("$maxlumframeblend1"),
                card && keys.flag("$maxlumframeblend1"),
            ],
            zoom_second: if card { keys.or("$zoomanimateseq2", 0.0) } else { 0.0 },
            green_alpha: card && keys.flag("$extractgreenalpha"),
            min_size: if card { keys.or("$minsize", 0.0) } else { 0.0 },
            max_size: if card { keys.or("$maxsize", 20.0) } else { f32::MAX },
            start_fade_size: if card { keys.or("$startfadesize", 10.0) } else { f32::MAX },
            end_fade_size: if card { keys.or("$endfadesize", 20.0) } else { f32::MAX },
            max_distance: if card { keys.or("$maxdistance", 100_000.0) } else { f32::MAX },
            far_fade: if card { keys.or("$farfadeinterval", 400.0) } else { 1.0 },
            spline: card && keys.flag("$splinetype"),
            refract_amount: keys.or("$refractamount", 0.0),
            blurs: refracts && keys.or("$bluramount", 1.0) != 0.0,
            texture: if refracts { keys.texture("$normalmap") } else { keys.texture("$basetexture") },
            ramp: if refracts {
                keys.texture("$refracttinttexture")
            } else {
                keys.texture("$ramptexture").filter(|_| card)
            },
        }
    }
}

impl MaterialLoader {
    /// A material as particles show it; `None` when there is no such material.
    pub fn particle_material(&self, material: &str) -> Option<ParticleMaterial> {
        let (shader, keys) = self.written_keys(&material_key(material), 0)?;
        Some(ParticleMaterial::read(&shader, &Keys(keys)))
    }

    /// The textures of a particle material; `None` when its picture cannot be read. With
    /// `blocks`, DXT textures stay compressed.
    pub fn particle_maps(&self, material: &ParticleMaterial, blocks: bool) -> Option<ParticleMaps> {
        let load = |name: &str| {
            let file = self.texture_file(name)?;
            vtf::load_mips(|start, length| file.read(start, length), MAX_SIDE, blocks).ok()
        };
        let name = material.texture.as_deref()?;
        let file = self.texture_file(name)?;
        Some(ParticleMaps {
            base: load(name)?,
            ramp: material.ramp.as_deref().and_then(load),
            sheet: Sheet::load(|start, length| file.read(start, length)),
        })
    }
}
