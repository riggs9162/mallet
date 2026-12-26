//! What the `Water` shader of the Source SDK reads from a VMT, and what of it the engine
//! draws on a PC with a modern graphics card.

use mallet_kv::Block;

use crate::material::{material_color, material_pair, texture_key, SCREEN_GAMMA};

/// The distances between which cheap water takes over when neither the material nor the
/// map says.
const DEFAULT_CHEAP_RANGE: [f32; 2] = [500.0, 1000.0];
/// `$reflectamount` when the material leaves it out.
const DEFAULT_REFLECT_AMOUNT: f32 = 0.8;
/// `$fogcolor` when the material leaves it out: the bright red the shader warns with.
const DEFAULT_FOG_COLOR: [f32; 3] = [1.0, 0.0, 0.0];

/// How the `Water` shader draws a material. Colours are amounts of light.
#[derive(Debug, Clone, PartialEq)]
pub struct Water {
    /// The surface mirrors the world (`$reflecttexture`, unless `$forcecheap`).
    pub reflects: bool,
    /// What is under the surface shows through it, bent by the waves (`$refracttexture`,
    /// unless `$forcecheap`).
    pub refracts: bool,
    /// How the cheap water shader's reflection of the nearest cubemap shows, if it does.
    pub cheap: Option<CheapWater>,
    /// Entities, props among them, show in the reflection (`$reflectentities`).
    pub reflects_entities: bool,
    /// What the refraction is blurred by (`$blurrefract`).
    pub blurs: bool,
    /// The murk of the water (`$fogcolor`), which hides what is `fog_end` units of water
    /// away and starts to show `fog_start` units away.
    pub fog_color: [f32; 3],
    pub fog_start: f32,
    pub fog_end: f32,
    /// How far the waves shift the reflection and the refraction across the screen, as a
    /// share of its size.
    pub reflect_amount: f32,
    pub refract_amount: f32,
    pub reflect_tint: [f32; 3],
    pub refract_tint: [f32; 3],
    /// How fast the second and third copy of the normal map scroll (`$scroll1` and
    /// `$scroll2`), for water that mixes three.
    pub scroll: Option<[[f32; 2]; 2]>,
    /// The material of the surface seen from below (`$bottommaterial`).
    pub bottom: Option<String>,
}

/// The cheap water shader: a cubemap's reflection over the murk or over the refraction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CheapWater {
    /// Nothing shows through it (`$forcecheap`): it is the murk where it does not reflect.
    pub opaque: bool,
    /// The reflection's colour, and how much of it shows when it does not depend on the
    /// angle the water is seen at (`$nofresnel` with `$reflectblendfactor`).
    pub tint: [f32; 3],
    pub flat: Option<f32>,
    /// The distances between which see-through cheap water covers more and more, until
    /// nothing shows through; `None` when the map's `water_lod_control` sets them.
    pub range: Option<[f32; 2]>,
}

/// The VMT keys of a [`Water`]. `None` means the key was not set.
#[derive(Debug, Default, Clone)]
pub(crate) struct WaterKeys {
    force_cheap: Option<bool>,
    reflect_texture: Option<String>,
    refract_texture: Option<String>,
    envmap: Option<String>,
    reflect_entities: Option<bool>,
    blur: Option<bool>,
    no_fresnel: Option<bool>,
    blend_factor: Option<f32>,
    fog_color: Option<[f32; 3]>,
    fog_start: Option<f32>,
    fog_end: Option<f32>,
    reflect_amount: Option<f32>,
    refract_amount: Option<f32>,
    reflect_tint: Option<[f32; 3]>,
    refract_tint: Option<[f32; 3]>,
    scroll1: Option<[f32; 2]>,
    scroll2: Option<[f32; 2]>,
    cheap_start: Option<f32>,
    cheap_end: Option<f32>,
    map_sets_range: Option<bool>,
    bottom: Option<String>,
}

impl WaterKeys {
    /// Reads a material's own keys, and those of the block named for the DirectX 9 form of
    /// the shader, which count over them.
    pub(crate) fn read(block: &Block) -> Self {
        let form = |name: &str| block.blocks().find(|child| child.name.eq_ignore_ascii_case(name));
        ["water_dx90", "water_dx9_hdr"]
            .into_iter()
            .filter_map(form)
            .map(Self::read_block)
            .fold(Self::read_block(block), Self::overridden_by)
    }

    fn read_block(block: &Block) -> Self {
        let number = |key: &str| block.get(key).and_then(|value| value.trim().parse::<f32>().ok());
        let flag = |key: &str| number(key).map(|value| value != 0.0);
        let pair = |key: &str| {
            let value = block.get(key)?;
            material_color(value).map(|[x, y, _]| [x, y]).or_else(|| material_pair(value))
        };
        Self {
            force_cheap: flag("$forcecheap"),
            reflect_texture: texture_key(block, "$reflecttexture"),
            refract_texture: texture_key(block, "$refracttexture"),
            envmap: texture_key(block, "$envmap"),
            reflect_entities: flag("$reflectentities"),
            blur: flag("$blurrefract"),
            no_fresnel: flag("$nofresnel"),
            blend_factor: number("$reflectblendfactor"),
            fog_color: block.get("$fogcolor").and_then(material_color),
            fog_start: number("$fogstart"),
            fog_end: number("$fogend"),
            reflect_amount: number("$reflectamount"),
            refract_amount: number("$refractamount"),
            reflect_tint: block.get("$reflecttint").and_then(material_color),
            refract_tint: block.get("$refracttint").and_then(material_color),
            scroll1: pair("$scroll1"),
            scroll2: pair("$scroll2"),
            cheap_start: number("$cheapwaterstartdistance"),
            cheap_end: number("$cheapwaterenddistance"),
            map_sets_range: block
                .blocks_named("proxies")
                .flat_map(Block::blocks)
                .any(|proxy| proxy.name.eq_ignore_ascii_case("waterlod"))
                .then_some(true),
            bottom: texture_key(block, "$bottommaterial"),
        }
    }

    /// Takes every key `other` sets, keeping the rest.
    pub(crate) fn overridden_by(self, other: Self) -> Self {
        Self {
            force_cheap: other.force_cheap.or(self.force_cheap),
            reflect_texture: other.reflect_texture.or(self.reflect_texture),
            refract_texture: other.refract_texture.or(self.refract_texture),
            envmap: other.envmap.or(self.envmap),
            reflect_entities: other.reflect_entities.or(self.reflect_entities),
            blur: other.blur.or(self.blur),
            no_fresnel: other.no_fresnel.or(self.no_fresnel),
            blend_factor: other.blend_factor.or(self.blend_factor),
            fog_color: other.fog_color.or(self.fog_color),
            fog_start: other.fog_start.or(self.fog_start),
            fog_end: other.fog_end.or(self.fog_end),
            reflect_amount: other.reflect_amount.or(self.reflect_amount),
            refract_amount: other.refract_amount.or(self.refract_amount),
            reflect_tint: other.reflect_tint.or(self.reflect_tint),
            refract_tint: other.refract_tint.or(self.refract_tint),
            scroll1: other.scroll1.or(self.scroll1),
            scroll2: other.scroll2.or(self.scroll2),
            cheap_start: other.cheap_start.or(self.cheap_start),
            cheap_end: other.cheap_end.or(self.cheap_end),
            map_sets_range: other.map_sets_range.or(self.map_sets_range),
            bottom: other.bottom.or(self.bottom),
        }
    }

    /// What the shader draws, as its `SHADER_DRAW` decides it. The game counts water as
    /// expensive unless `$forcecheap` says otherwise. The cheap shader draws where there is
    /// a cubemap and no reflection of the world: alone and opaque on forced cheap water,
    /// and over the refraction on the rest. It takes its tint as it is written, while the
    /// other tints are screen colours.
    pub(crate) fn water(&self) -> Water {
        let forced = self.force_cheap == Some(true);
        let reflects = !forced && self.reflect_texture.is_some();
        let light = |color: Option<[f32; 3]>, default: [f32; 3]| {
            color.unwrap_or(default).map(|channel| channel.max(0.0).powf(SCREEN_GAMMA))
        };
        let tint = self.reflect_tint.unwrap_or([1.0; 3]);
        let [start, end] = DEFAULT_CHEAP_RANGE;
        let range = [self.cheap_start.unwrap_or(start), self.cheap_end.unwrap_or(end)];
        Water {
            reflects,
            refracts: !forced && self.refract_texture.is_some(),
            cheap: (!reflects && self.envmap.is_some()).then(|| CheapWater {
                opaque: forced,
                tint,
                flat: (self.no_fresnel == Some(true)).then(|| self.blend_factor.unwrap_or(1.0)),
                range: (self.map_sets_range != Some(true)).then_some(range),
            }),
            reflects_entities: self.reflect_entities == Some(true),
            blurs: self.blur == Some(true),
            fog_color: light(self.fog_color, DEFAULT_FOG_COLOR),
            fog_start: self.fog_start.unwrap_or(0.0),
            fog_end: self.fog_end.unwrap_or(0.0),
            reflect_amount: self.reflect_amount.unwrap_or(DEFAULT_REFLECT_AMOUNT),
            refract_amount: self.refract_amount.unwrap_or(0.0),
            reflect_tint: light(self.reflect_tint, [1.0; 3]),
            refract_tint: light(self.refract_tint, [1.0; 3]),
            scroll: self
                .scroll1
                .filter(|scroll| scroll[0] != 0.0)
                .map(|first| [first, self.scroll2.unwrap_or_default()]),
            bottom: self.bottom.clone(),
        }
    }
}
