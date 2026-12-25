
// Where and how much $selfillum materials glow. This file is added to the end of
// render3d.wgsl and lit.wgsl, which declare `material`: its `self_illum` holds
// $selfillumtint and in w what says where the material glows, 0 for the texture's alpha, 1
// for $selfillummask and 2 for the alpha of $envmapmask; its `glow` holds
// $selfillumfresnelminmaxexp as the engine packs it: x scale, y bias, z exponent, w
// brightness.

const FLAG_SELF_ILLUM: u32 = 1u;
const FLAG_GLOW_FRESNEL: u32 = 4096u;

// How much of a $selfillum material's own colour shows instead of the light on it, for
// each colour: by the texture's alpha, by $selfillummask, by the alpha of $envmapmask,
// or on models with $selfillumfresnel by the alpha and the angle `facing` the surface is
// seen at. With the Fresnel term w is the brightness the glow is multiplied by.
fn glow_amount(base_alpha: f32, mask: vec4<f32>, facing: f32) -> vec4<f32> {
    if ((u32(material.alpha.z) & FLAG_GLOW_FRESNEL) != 0u) {
        let term = pow(clamp(facing, 0.0, 1.0), material.glow.z) * material.glow.x + material.glow.y;
        return vec4<f32>(vec3<f32>(base_alpha * clamp(term, 0.0, 1.0)), material.glow.w);
    }
    if (material.self_illum.w > 1.5) {
        return vec4<f32>(vec3<f32>(8.0 * mask.a), 1.0);
    }
    return vec4<f32>(select(vec3<f32>(base_alpha), mask.rgb, material.self_illum.w > 0.5), 1.0);
}

// A surface lit as `color` that glows in its colour `own` by `amount`. An amount above 1,
// which only the alpha of $envmapmask gives, is brighter than the colour itself.
fn glowing(color: vec3<f32>, own: vec3<f32>, amount: vec3<f32>) -> vec3<f32> {
    return max(vec3<f32>(1.0) - amount, vec3<f32>(0.0)) * color + amount * own;
}
