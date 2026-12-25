//! How the game's `Lightmapped_4WayBlend` shader mixes the four textures of a
//! displacement, as the keys of its material set it.
//!
//! The formula was read from the pixel shader `lightmapped_4wayblend_ps20b` of Garry's
//! Mod, and what a key that is left out counts as from the shader's `InitParams` in
//! `stdshader_dx9.dll`. The brightness of each texture's pixel runs through its
//! [`FourWayMix::luminance`] range. Textures 2, 3 and 4 are then laid over what is there in
//! that order. `below`, the brightness of what is there, starts as the first texture's:
//!
//! ```text
//! favour = mix(1 - below, brightness, lean)
//! share  = smoothstep(share range, weight * (1 + favour))
//! colour = mix(colour, texture, share)
//! below  = mix(below, brightness, share)
//! ```
//!
//! So with a low lean a texture first shows in the dark places of what lies below it, such
//! as joints and cracks, and with a high one its own bright parts come first. The first
//! texture's painted weight is never read. The colours are in linear light throughout.

use mallet_kv::Block;

use crate::material::{material_pair, texture_key};

/// The brightness of a colour in linear light, as the game's shaders weigh it.
const LUMINANCE: [f32; 3] = [0.2125, 0.7154, 0.0721];

/// How a `Lightmapped_4WayBlend` material lays its textures 2 to 4 over its first. The
/// arrays of three hold a value for each of textures 2, 3 and 4.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FourWayMix {
    /// `$textureN_lumstart` and `$textureN_lumend` of textures 1 to 4: the brightness that
    /// counts as dark and the one that counts as bright. The first may be the larger one,
    /// which turns the texture's brightness round.
    pub luminance: [[f32; 2]; 4],
    /// `$textureN_blendstart` and `$textureN_blendend`: the weight, up to doubled by the
    /// brightness, at which a texture starts to show and the one at which it covers all.
    pub share: [[f32; 2]; 3],
    /// `$textureN_uvscale`, by which the first texture's coordinates are multiplied.
    pub scale: [[f32; 2]; 3],
    /// `$lumblendfactorN`: 0 when the dark places of what lies below favour a texture, 1
    /// when its own bright ones do.
    pub lean: [f32; 3],
    /// `$textureN_bumpblendfactor`: how much of the normal map's shape is left where the
    /// texture covers it. The second texture's counts only without a `$bumpmap2`.
    pub bump: [f32; 3],
    /// `$textureN_blendmode` of textures 3 and 4: the texture is multiplied by twice its
    /// colour onto what lies below instead of covering it.
    pub multiplies: [bool; 2],
    /// `$detailblendfactor2` to `$detailblendfactor4`: how much of the `$detail` pattern
    /// shows on each texture. The first texture's is the pattern's own factor.
    pub detail: [f32; 3],
}

impl Default for FourWayMix {
    /// What the shader takes for the keys a material leaves out.
    fn default() -> Self {
        Self {
            luminance: [[0.0, 1.0]; 4],
            share: [[0.0, 1.0]; 3],
            scale: [[1.0; 2]; 3],
            lean: [1.0; 3],
            bump: [1.0; 3],
            multiplies: [false; 2],
            detail: [1.0; 3],
        }
    }
}

impl FourWayMix {
    /// One pixel of the mix, worked out as the 3D view's shaders do. `first` and `others`
    /// are the pixels of textures 1 to 4 there, in linear light from 0 to 1 with their
    /// alpha; a texture that did not load is `None` and covers nothing. `weights` are the
    /// four painted there, from 0 to 1.
    pub fn mixed(&self, first: [f32; 4], others: [Option<[f32; 4]>; 3], weights: [f32; 4]) -> [f32; 4] {
        let multiplies = [false, self.multiplies[0], self.multiplies[1]];
        let mut color = first;
        let mut below = brightness(self.luminance[0], first);
        for (at, texel) in others.into_iter().enumerate() {
            let Some(texel) = texel else { continue };
            let bright = brightness(self.luminance[at + 1], texel);
            let favour = lerp(1.0 - below, bright, self.lean[at]);
            let share = ramp(self.share[at], weights[at + 1] * (1.0 + favour));
            color = std::array::from_fn(|channel| {
                if multiplies[at] {
                    color[channel] * lerp(1.0, 2.0 * texel[channel], share)
                } else {
                    lerp(color[channel], texel[channel], share)
                }
            });
            below = lerp(below, bright, share);
        }
        color
    }
}

fn lerp(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share
}

/// How far `value` is from the start of a range to its end, eased at both. The start may
/// be the larger one, which turns the range round.
fn ramp([start, end]: [f32; 2], value: f32) -> f32 {
    let width = end - start;
    let width = if width.abs() < 0.000_001 { 0.000_001 } else { width };
    let along = ((value - start) / width).clamp(0.0, 1.0);
    along * along * (3.0 - 2.0 * along)
}

/// How bright a texture's pixel counts as, by the texture's range of brightness.
fn brightness(range: [f32; 2], [red, green, blue, _]: [f32; 4]) -> f32 {
    ramp(range, red * LUMINANCE[0] + green * LUMINANCE[1] + blue * LUMINANCE[2])
}

/// The keys only `Lightmapped_4WayBlend` reads. `None` means the key was not set.
#[derive(Debug, Default, Clone)]
pub(crate) struct FourWayKeys {
    luminance: [[Option<f32>; 2]; 4],
    share: [[Option<f32>; 2]; 3],
    scale: [Option<[f32; 2]>; 3],
    lean: [Option<f32>; 3],
    bump: [Option<f32>; 3],
    blend_mode: [Option<f32>; 2],
    detail: [Option<f32>; 3],
    /// `$bumpmap2`, the second texture's normal map.
    pub(crate) second_bump_map: Option<String>,
    /// `$nodiffusebumplighting`, which leaves the normal maps out of the light.
    flat_light: Option<f32>,
}

impl FourWayKeys {
    pub(crate) fn read(block: &Block) -> Self {
        let number = |key: String| block.get(&key).and_then(|value| value.trim().parse::<f32>().ok());
        Self {
            luminance: std::array::from_fn(|at| {
                ["start", "end"].map(|end| number(format!("$texture{}_lum{end}", at + 1)))
            }),
            share: std::array::from_fn(|at| {
                ["start", "end"].map(|end| number(format!("$texture{}_blend{end}", at + 2)))
            }),
            scale: std::array::from_fn(|at| {
                block
                    .get(&format!("$texture{}_uvscale", at + 2))
                    .and_then(material_pair)
            }),
            lean: std::array::from_fn(|at| number(format!("$lumblendfactor{}", at + 2))),
            bump: std::array::from_fn(|at| number(format!("$texture{}_bumpblendfactor", at + 2))),
            blend_mode: std::array::from_fn(|at| number(format!("$texture{}_blendmode", at + 3))),
            detail: std::array::from_fn(|at| number(format!("$detailblendfactor{}", at + 2))),
            second_bump_map: texture_key(block, "$bumpmap2"),
            flat_light: number("$nodiffusebumplighting".to_owned()),
        }
    }

    /// Takes every key `other` sets, keeping the rest.
    pub(crate) fn overridden_by(self, other: Self) -> Self {
        fn over<T: Copy, const N: usize>(new: [Option<T>; N], old: [Option<T>; N]) -> [Option<T>; N] {
            std::array::from_fn(|at| new[at].or(old[at]))
        }
        Self {
            luminance: std::array::from_fn(|at| over(other.luminance[at], self.luminance[at])),
            share: std::array::from_fn(|at| over(other.share[at], self.share[at])),
            scale: over(other.scale, self.scale),
            lean: over(other.lean, self.lean),
            bump: over(other.bump, self.bump),
            blend_mode: over(other.blend_mode, self.blend_mode),
            detail: over(other.detail, self.detail),
            second_bump_map: other.second_bump_map.or(self.second_bump_map),
            flat_light: other.flat_light.or(self.flat_light),
        }
    }

    /// Whether the normal maps shape the light on the surface.
    pub(crate) fn bumps_light(&self) -> bool {
        self.flat_light.unwrap_or(0.0) == 0.0
    }

    /// The mix these keys set, with the shader's defaults for those left out.
    pub(crate) fn mix(&self) -> FourWayMix {
        fn filled<T: Copy, const N: usize>(keys: [Option<T>; N], defaults: [T; N]) -> [T; N] {
            std::array::from_fn(|at| keys[at].unwrap_or(defaults[at]))
        }
        let defaults = FourWayMix::default();
        FourWayMix {
            luminance: std::array::from_fn(|at| filled(self.luminance[at], defaults.luminance[at])),
            share: std::array::from_fn(|at| filled(self.share[at], defaults.share[at])),
            scale: filled(self.scale, defaults.scale),
            lean: filled(self.lean, defaults.lean),
            bump: filled(self.bump, defaults.bump),
            multiplies: self.blend_mode.map(|mode| mode.is_some_and(|mode| mode as i64 == 1)),
            detail: filled(self.detail, defaults.detail),
        }
    }
}

#[cfg(test)]
mod tests {
    use mallet_kv::Item;

    use super::*;

    fn keys_of(text: &str) -> FourWayKeys {
        match &mallet_kv::parse(text).unwrap()[0] {
            Item::Block(block) => FourWayKeys::read(block),
            Item::Pair(_) => panic!("expected a material block"),
        }
    }

    #[test]
    fn keys_left_out_take_the_shaders_defaults() {
        let mix = keys_of("Lightmapped_4WayBlend { \"$basetexture\" \"a\" }").mix();
        assert_eq!(mix, FourWayMix::default());
        assert_eq!(mix.luminance, [[0.0, 1.0]; 4]);
        assert_eq!(mix.lean, [1.0; 3]);
    }

    #[test]
    fn every_key_is_read_for_its_own_texture() {
        let keys = keys_of(
            "Lightmapped_4WayBlend {
                \"$texture1_lumstart\" \"0.16\" \"$texture1_lumend\" \"0.105\"
                \"$texture2_lumstart\" \"0.04\" \"$texture2_lumend\" \"0.12\"
                \"$texture4_lumend\" \".5\"
                \"$texture2_blendstart\" \"0.3\" \"$texture2_blendend\" \"0.42\"
                \"$texture3_blendstart\" \"0.4\" \"$texture4_blendend\" \"0.66\"
                \"$texture2_uvscale\" \"[1.33333 1.5]\" \"$texture3_uvscale\" \"2\"
                \"$lumblendfactor2\" \"0.15\" \"$lumblendfactor4\" \"0.45\"
                \"$texture3_bumpblendfactor\" \"0.35\" \"$texture4_blendmode\" \"1\"
                \"$detailblendfactor3\" \"0.2\" \"$BumpMap2\" \"Road\\Dirt_Normal.vtf\"
            }",
        );
        let mix = keys.mix();
        assert_eq!(mix.luminance, [[0.16, 0.105], [0.04, 0.12], [0.0, 1.0], [0.0, 0.5]]);
        assert_eq!(mix.share, [[0.3, 0.42], [0.4, 1.0], [0.0, 0.66]]);
        assert_eq!(mix.scale, [[1.33333, 1.5], [2.0, 2.0], [1.0, 1.0]]);
        assert_eq!(mix.lean, [0.15, 1.0, 0.45]);
        assert_eq!(mix.bump, [1.0, 0.35, 1.0]);
        assert_eq!(mix.multiplies, [false, true]);
        assert_eq!(mix.detail, [1.0, 0.2, 1.0]);
        assert_eq!(keys.second_bump_map.as_deref(), Some("road/dirt_normal"));
        assert!(keys.bumps_light());
    }

    #[test]
    fn patches_replace_only_the_keys_they_set() {
        let base = keys_of(
            "Lightmapped_4WayBlend { \"$texture2_lumstart\" \"0.1\" \"$texture2_lumend\" \"0.2\" \"$lumblendfactor3\" \"0.5\" \"$bumpmap2\" \"a\" }",
        );
        let patch = keys_of("insert { \"$texture2_lumend\" \"0.4\" \"$nodiffusebumplighting\" \"1\" }");
        let both = base.overridden_by(patch);
        assert_eq!(both.mix().luminance[1], [0.1, 0.4]);
        assert_eq!(both.mix().lean, [1.0, 0.5, 1.0]);
        assert_eq!(both.second_bump_map.as_deref(), Some("a"));
        assert!(!both.bumps_light());
    }

    const fn grey(shade: f32) -> [f32; 4] {
        [shade, shade, shade, 1.0]
    }

    /// The shade a mix of grey textures gives, all of them loaded.
    fn mixed_grey(mix: &FourWayMix, shades: [f32; 4], weights: [f32; 4]) -> f32 {
        let [first, second, third, fourth] = shades.map(grey);
        let [red, green, blue, _] = mix.mixed(first, [Some(second), Some(third), Some(fourth)], weights);
        assert!(red == green && green == blue);
        red
    }

    fn assert_close(value: f32, expected: f32) {
        assert!((value - expected).abs() < 0.000_01, "{value} should be {expected}");
    }

    #[test]
    fn unpainted_ground_shows_the_first_texture() {
        let shade = mixed_grey(&FourWayMix::default(), [0.4, 0.9, 0.8, 0.7], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(shade, 0.4);
    }

    #[test]
    fn lean_picks_between_bright_parts_and_dark_places_below() {
        let shades = [0.5, 1.0, 0.0, 0.0];
        let painted = [0.75, 0.25, 0.0, 0.0];
        let mut mix = FourWayMix::default();
        assert_close(mixed_grey(&mix, shades, painted), 0.75);
        mix.lean[0] = 0.0;
        assert_close(mixed_grey(&mix, shades, painted), 0.658_203_1);
    }

    #[test]
    fn a_range_may_start_above_its_end() {
        let shades = [0.5, 1.0, 0.0, 0.0];
        let mut mix = FourWayMix::default();
        mix.luminance[1] = [1.0, 0.0];
        assert_close(mixed_grey(&mix, shades, [0.75, 0.25, 0.0, 0.0]), 0.578_125);
        mix.share[0] = [1.0, 0.0];
        assert_close(mixed_grey(&mix, shades, [1.0, 0.0, 0.0, 0.0]), 1.0);
        assert_close(mixed_grey(&mix, shades, [0.0, 1.0, 0.0, 0.0]), 0.5);
    }

    #[test]
    fn a_range_without_width_is_a_hard_edge() {
        let mut mix = FourWayMix::default();
        mix.lean[0] = 0.0;
        mix.share[0] = [0.5, 0.5];
        let shades = [1.0, 0.0, 0.0, 0.0];
        assert_eq!(mixed_grey(&mix, shades, [0.51, 0.49, 0.0, 0.0]), 1.0);
        assert_eq!(mixed_grey(&mix, shades, [0.49, 0.51, 0.0, 0.0]), 0.0);
    }

    #[test]
    fn each_texture_reads_the_brightness_of_the_mix_below_it() {
        let mut mix = FourWayMix::default();
        mix.lean[1] = 0.0;
        let shade = mixed_grey(&mix, [0.0, 1.0, 0.0, 0.0], [0.0, 1.0, 0.5, 0.0]);
        assert_close(shade, 0.5);
    }

    #[test]
    fn a_multiplying_texture_stains_what_lies_below() {
        let mut mix = FourWayMix::default();
        mix.multiplies = [true, false];
        let painted = [0.0, 0.0, 1.0, 0.0];
        assert_close(mixed_grey(&mix, [0.25, 0.0, 0.5, 0.0], painted), 0.25);
        assert_close(mixed_grey(&mix, [0.25, 0.0, 1.0, 0.0], painted), 0.5);
    }

    #[test]
    fn a_texture_that_did_not_load_covers_nothing() {
        let mix = FourWayMix::default();
        let color = mix.mixed(grey(0.5), [None, Some([1.0, 0.0, 0.0, 1.0]), None], [0.0, 1.0, 1.0, 1.0]);
        assert_eq!(color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(mix.mixed(grey(0.5), [None; 3], [1.0; 4]), grey(0.5));
    }
}
