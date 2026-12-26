// Water surfaces, as the Source SDK's Water and WaterCheap pixel shaders draw them
// (water_ps2x_helper.h and WaterCheap_ps2x.fxc): the waves of the normal map shift a
// mirrored picture of the world and a picture of what is under the surface, the murk of
// the water hides what lies deep, and the angle decides between the two. The pictures are
// those of the view being drawn, so the colours are already lit and exposed.

struct Water {
    view_proj: mat4x4<f32>,
    // From the screen back into the world.
    inverse: mat4x4<f32>,
    // The mirrored view the reflection was drawn with.
    mirror: mat4x4<f32>,
    // xyz: the camera; w: the seconds the scrolling goes by.
    eye: vec4<f32>,
    // xy: the size of the view in pixels; z: exposure; w: 1 for the filmic curve.
    screen: vec4<f32>,
    // The grid drawn on brush faces, as face_grid.wgsl reads it. w: the height of the
    // surface the reflection was drawn for.
    grid: vec4<f32>,
    // xy: the distances between which cheap water takes over, as the map sets them.
    cheap: vec4<f32>,
    // The map's fog, as lit.wgsl reads it.
    fog_color: vec4<f32>,
    fog_color2: vec4<f32>,
    fog_dir: vec4<f32>,
    fog_range: vec4<f32>,
};

struct Material {
    // The rows other materials are drawn by; the third is where the scroll proxies have
    // moved the normal map to, and the fifth what they add.
    rows: array<vec4<f32>, 18>,
    // rgb: the murk; w: the distance through water at which it starts.
    fog: vec4<f32>,
    // x: the distance at which nothing else shows; y: $reflectamount; z: $refractamount;
    // w: the FLAG_ constants.
    amounts: vec4<f32>,
    // rgb: $reflecttint; w: the reflection's share with $nofresnel.
    reflect_tint: vec4<f32>,
    // rgb: $refracttint.
    refract_tint: vec4<f32>,
    // xy: $scroll1; zw: $scroll2.
    scroll: vec4<f32>,
    // rgb: the tint of the cheap reflection.
    cheap_tint: vec4<f32>,
    // xy: the distances between which cheap water takes over; y is 0 when the map sets
    // them.
    cheap_range: vec4<f32>,
    spare: vec4<f32>,
};

const FLAG_REFLECTS: u32 = 1u;
const FLAG_REFRACTS: u32 = 2u;
const FLAG_CHEAP: u32 = 4u;
const FLAG_OPAQUE: u32 = 8u;
const FLAG_THREE_WAVES: u32 = 16u;
const FLAG_BLURS: u32 = 32u;
const FLAG_FLAT: u32 = 64u;

// Half the width, on screen, of what a cheap reflection is averaged over: about a pixel of
// the 32 pixel cubemaps the game builds.
const CUBEMAP_BLUR: f32 = 0.012;

@group(0) @binding(0) var<uniform> water: Water;
@group(0) @binding(1) var scene: texture_2d<f32>;
@group(0) @binding(2) var scene_depth: texture_depth_2d;
@group(0) @binding(3) var reflection: texture_2d<f32>;
@group(0) @binding(4) var clamp_sampler: sampler;
@group(1) @binding(0) var normal_map: texture_2d<f32>;
@group(1) @binding(1) var wave_sampler: sampler;
@group(1) @binding(2) var<uniform> material: Material;

struct FaceIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(3) highlight: f32,
    @location(5) normal: vec3<f32>,
};

struct Surface {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world: vec3<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) highlight: f32,
};

@vertex
fn vs_water(input: FaceIn) -> Surface {
    var out: Surface;
    out.clip = water.view_proj * vec4<f32>(input.position, 1.0);
    out.uv = input.uv;
    out.world = input.position;
    out.normal = input.normal;
    out.highlight = input.highlight;
    return out;
}

fn has(flag: u32) -> bool {
    return (u32(material.amounts.w) & flag) != 0u;
}

// The normal map where the surface shows it: mixed from three scrolling copies when the
// material sets $scroll1. Only the first copy is moved by the material's proxies, and on
// cheap water not even that. The result still reaches from 0 to 1.
fn waves(uv: vec2<f32>) -> vec4<f32> {
    let moved = vec2<f32>(dot(material.rows[2].xy, uv), dot(material.rows[2].zw, uv)) + material.rows[4].xy;
    let first = textureSample(normal_map, wave_sampler, select(moved, uv, has(FLAG_OPAQUE)));
    let turned = vec2<f32>(uv.x + uv.y, uv.y - uv.x) * 0.1 + fract(material.scroll.xy * water.eye.w);
    let swapped = uv.yx * 0.45 + fract(material.scroll.zw * water.eye.w);
    let second = textureSample(normal_map, wave_sampler, turned);
    let third = textureSample(normal_map, wave_sampler, swapped);
    return select(first, 0.33 * (first + second + third), has(FLAG_THREE_WAVES));
}

// A normal of the map turned into the world. The surface's tangents are worked out from how
// its place and its texture coordinates change across the screen.
fn world_normal(normal: vec3<f32>, tilt: vec3<f32>, world_x: vec3<f32>, world_y: vec3<f32>, uv_x: vec2<f32>, uv_y: vec2<f32>) -> vec3<f32> {
    let across = cross(world_y, normal);
    let along = cross(normal, world_x);
    let tangent = across * uv_x.x + along * uv_y.x;
    let bitangent = across * uv_x.y + along * uv_y.y;
    let longest = max(dot(tangent, tangent), dot(bitangent, bitangent));
    if (longest <= 0.0) {
        return normal;
    }
    let mirrored = dot(cross(world_x, world_y), normal) < 0.0;
    let scale = select(1.0, -1.0, mirrored) * inverseSqrt(longest);
    return tangent * (scale * tilt.x) + bitangent * (scale * tilt.y) + normal * tilt.z;
}

// What the view shows at a place on screen, without the water.
struct Behind {
    world: vec3<f32>,
    // How far it is into the screen.
    distance: f32,
};

fn behind(uv: vec2<f32>) -> Behind {
    let last = vec2<i32>(textureDimensions(scene_depth)) - vec2<i32>(1);
    let pixel = clamp(vec2<i32>(uv * water.screen.xy), vec2<i32>(0), last);
    let depth = textureLoad(scene_depth, pixel, 0);
    let at = water.inverse * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let world = at.xyz / at.w;
    return Behind(world, (water.view_proj * vec4<f32>(world, 1.0)).w);
}

// CalcWaterFogAlpha: how much of the murk lies between the surface at height `level` and
// what is behind it, by the share of the way from the camera that runs through water.
fn murkiness(seen: Behind, level: f32) -> f32 {
    let under = level - seen.world.z;
    let from_eye = max(water.eye.z - seen.world.z, 0.001);
    let range = max(material.amounts.x - material.fog.w, 0.001);
    return clamp(clamp(under / from_eye, 0.0, 1.0) * seen.distance / range, 0.0, 1.0);
}

fn exposed(light: vec3<f32>) -> vec3<f32> {
    return toned(max(light * water.screen.z, vec3<f32>(0.0)), water.screen.w > 0.5);
}

fn fogged(color: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let most = water.fog_color.w;
    if (most <= 0.0) {
        return color;
    }
    let offset = world - water.eye.xyz;
    let distance = length(offset);
    let amount = clamp((distance - water.fog_range.x) / max(water.fog_range.y - water.fog_range.x, 1.0), 0.0, 1.0) * most;
    var tint = water.fog_color.rgb;
    if (water.fog_color2.w > 0.5) {
        let blend = dot(offset / max(distance, 0.0001), water.fog_dir.xyz) * 0.5 + 0.5;
        tint = mix(water.fog_color2.rgb, water.fog_color.rgb, blend);
    }
    return mix(color, tint, amount);
}

fn scene_at(uv: vec2<f32>) -> vec3<f32> {
    if (!has(FLAG_BLURS)) {
        return textureSampleLevel(scene, clamp_sampler, uv, 0.0).rgb;
    }
    var sum = vec3<f32>(0.0);
    for (var x = -2; x <= 2; x = x + 1) {
        for (var y = -2; y <= 2; y = y + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * 0.005;
            sum = sum + textureSampleLevel(scene, clamp_sampler, uv + offset, 0.0).rgb;
        }
    }
    return sum / 25.0;
}

// The shader reads $refracttint only where it blurs the refraction.
fn refraction_tint() -> vec3<f32> {
    return select(vec3<f32>(1.0), material.refract_tint.rgb, has(FLAG_BLURS));
}

// The mirrored picture in a direction rather than at a place, as a cubemap is read; where
// the direction leaves the picture, its edge. A distant view has no better answer.
fn reflected_from(direction: vec3<f32>, fallback: vec2<f32>) -> vec2<f32> {
    let clip = water.mirror * vec4<f32>(direction, 0.0);
    if (clip.w <= 0.0001) {
        return fallback;
    }
    return clamp(vec2<f32>(0.5 + 0.5 * clip.x / clip.w, 0.5 - 0.5 * clip.y / clip.w), vec2<f32>(0.01), vec2<f32>(0.99));
}

// The cheap shader's reflection of a cubemap, for which the mirrored picture stands in.
fn cheap_reflection(uv: vec2<f32>) -> vec3<f32> {
    let step = vec2<f32>(CUBEMAP_BLUR, CUBEMAP_BLUR * water.screen.x / water.screen.y);
    var sum = vec3<f32>(0.0);
    for (var x = -1; x <= 1; x = x + 1) {
        for (var y = -1; y <= 1; y = y + 1) {
            sum = sum + textureSampleLevel(reflection, clamp_sampler, uv + vec2<f32>(f32(x), f32(y)) * step, 0.0).rgb;
        }
    }
    return sum / 9.0;
}

fn finished(color: vec3<f32>, input: Surface, per_pixel: vec3<f32>) -> vec4<f32> {
    let marked = mix(color, vec3<f32>(1.0, 0.0, 0.0), input.highlight);
    return vec4<f32>(gridded(marked, input.world, input.normal, per_pixel, water.grid.xyz), 1.0);
}

// The surface seen from above.
@fragment
fn fs_water(input: Surface) -> @location(0) vec4<f32> {
    let texel = waves(input.uv);
    let world_x = dpdx(input.world);
    let world_y = dpdy(input.world);
    let uv_x = dpdx(input.uv);
    let uv_y = dpdy(input.uv);
    let tilt = texel.xyz * 2.0 - 1.0;
    let normal = world_normal(normalize(input.normal), tilt, world_x, world_y, uv_x, uv_y);
    let offset = water.eye.xyz - input.world;
    let away = length(offset);
    let toward_eye = offset / max(away, 0.0001);
    let facing = clamp(dot(toward_eye, normal), 0.0, 1.0);
    let grazing = 1.0 - facing;
    let fresnel = grazing * grazing * grazing * grazing * grazing;
    let level = input.world.z;
    let murk = fogged(exposed(material.fog.rgb), input.world);

    let here = input.clip.xy / water.screen.xy;
    let straight = murkiness(behind(here), level);
    let shift = tilt.xy * texel.a * straight;
    var bent = clamp(here + shift * material.amounts.z, vec2<f32>(0.0), vec2<f32>(1.0));
    var seen = behind(bent);
    if (seen.world.z > level) {
        bent = here;
        seen = behind(here);
    }
    let depth = murkiness(seen, level);
    let shore = clamp((depth - 0.05) * 20.0, 0.0, 1.0);

    var color = murk;
    if (has(FLAG_REFRACTS)) {
        let under = mix(scene_at(bent), murk, depth) * refraction_tint();
        color = mix(under, murk, clamp(depth - 0.05, 0.0, 1.0));
    }
    let mirrored = vec2<f32>(here.x, 1.0 - here.y);
    let bounced = 2.0 * dot(normal, toward_eye) * normal - dot(normal, normal) * toward_eye;
    let distant = reflected_from(bounced, mirrored);
    if (has(FLAG_REFLECTS)) {
        let own_height = abs(level - water.grid.w) < 1.0;
        let at = select(distant, mirrored + shift * material.amounts.y, own_height);
        let shown = textureSampleLevel(reflection, clamp_sampler, at, 0.0).rgb * material.reflect_tint.rgb;
        color = mix(color, shown, select(1.0, fresnel * shore, has(FLAG_REFRACTS)));
    }
    if (has(FLAG_CHEAP)) {
        let shown = cheap_reflection(distant) * material.cheap_tint.rgb;
        let share = select(fresnel, material.reflect_tint.w, has(FLAG_FLAT));
        if (has(FLAG_OPAQUE)) {
            color = mix(murk, shown, share);
        } else {
            let range = select(water.cheap.xy, material.cheap_range.xy, material.cheap_range.y > 0.0);
            let taken_over = clamp((away - range.x) / max(range.y - range.x, 0.001), 0.0, 1.0);
            let cover = clamp(share + taken_over, 0.0, 1.0);
            color = mix(color, shown, cover * select(1.0, shore, has(FLAG_REFRACTS)));
        }
    }
    return finished(color, input, abs(world_x) + abs(world_y));
}

// How much a face has to point up to have a $bottommaterial, as VBSP gives one only to the
// surface of the water.
const SURFACE_SLOPE: f32 = 0.7;

// The surface seen from below, with its $bottommaterial: what is above the water, bent by
// the waves and fading into the murk with its distance.
@fragment
fn fs_water_below(input: Surface) -> @location(0) vec4<f32> {
    let texel = waves(input.uv);
    let per_pixel = abs(dpdx(input.world)) + abs(dpdy(input.world));
    let tilt = texel.xyz * 2.0 - 1.0;
    let here = input.clip.xy / water.screen.xy;
    var bent = clamp(here + tilt.xy * texel.a * material.amounts.z, vec2<f32>(0.0), vec2<f32>(1.0));
    if (behind(bent).world.z < input.world.z) {
        bent = here;
    }
    if (input.normal.z < SURFACE_SLOPE) {
        discard;
    }
    let distance = (water.view_proj * vec4<f32>(input.world, 1.0)).w;
    let murk = exposed(material.fog.rgb);
    let range = max(material.amounts.x - material.fog.w, 0.001);
    let hidden = clamp((distance - material.fog.w) / range, 0.0, 1.0);
    let above = select(murk, scene_at(bent) * refraction_tint(), has(FLAG_REFRACTS));
    return finished(mix(above, murk, hidden), input, per_pixel);
}

// A triangle over the whole view.
@vertex
fn vs_murk(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

// The murk between a camera under water and what it sees there, which the engine's range
// fog squares.
@fragment
fn fs_murk(@builtin(position) clip: vec4<f32>) -> @location(0) vec4<f32> {
    let seen = behind(clip.xy / water.screen.xy);
    let range = max(material.amounts.x - material.fog.w, 0.001);
    let hidden = clamp((seen.distance - material.fog.w) / range, 0.0, 1.0);
    return vec4<f32>(exposed(material.fog.rgb), 1.0) * hidden * hidden;
}
