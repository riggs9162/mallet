// Particles, shaded as the Source SDK's spritecard_ps2x.fxc shades them; materials of
// other shaders are the case with every extra switched off. Each instance is one picture
// with its four corners worked out already.

struct View {
    view_proj: mat4x4<f32>,
    // x: what light is multiplied by. y, z: turn a depth buffer value into a distance along
    // the view, z / (value + y). w: how many of the view's units one of the depth's is.
    look: vec4<f32>,
};

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var scene_depth: texture_depth_2d;
// The view as it was before its particles, which heat haze bends.
@group(0) @binding(2) var scene_color: texture_2d<f32>;
@group(0) @binding(3) var scene_sampler: sampler;

struct Material {
    tint: vec4<f32>,
    // x: how it blends, 0 mixed, 1 added, 2 added over what is first dimmed, 3 opaque,
    // 4 multiplied by twice itself and 5 by itself.
    // y: $overbrightfactor. z: $addself. w: $addbasetexture2. When it refracts, z is how
    // far and w whether it blurs.
    blend: vec4<f32>,
    // x: the distance it fades over in front of a surface, 0 for none. y: flags. z:
    // $sequence_blend_mode. w: the alpha below which nothing is drawn.
    more: vec4<f32>,
};

const BLEND_FRAMES: u32 = 1u;
const DUAL_SEQUENCE: u32 = 2u;
const BRIGHTER_FRAME: u32 = 4u;
const BRIGHTER_SECOND: u32 = 8u;
const COLOR_RAMP: u32 = 16u;
const GREEN_ALPHA: u32 = 32u;
const REFRACTS: u32 = 64u;
// How far apart the blur of refracted light looks, as a share of the view.
const BLUR_STEP: f32 = 0.001953125;

@group(1) @binding(0) var picture: texture_2d<f32>;
@group(1) @binding(1) var picture_sampler: sampler;
@group(1) @binding(2) var<uniform> material: Material;
@group(1) @binding(3) var ramp: texture_2d<f32>;

// How far from the camera the engine keeps depth for this, in units.
const DEPTH_RANGE: f32 = 192.0;

struct QuadIn {
    @builtin(vertex_index) corner: u32,
    // The corners: top left, top right, bottom right and bottom left.
    @location(0) top_left: vec3<f32>,
    @location(1) top_right: vec3<f32>,
    @location(2) bottom_right: vec3<f32>,
    @location(3) bottom_left: vec3<f32>,
    @location(4) color: vec4<f32>,
    // Left, top, right and bottom of the picture's two frames, and of the second
    // sequence's two.
    @location(5) first: vec4<f32>,
    @location(6) next: vec4<f32>,
    @location(7) second_first: vec4<f32>,
    @location(8) second_next: vec4<f32>,
    // rgb: the colour fog turns it; a: how far it has.
    @location(9) fog: vec4<f32>,
    // x, y: how far each sequence's first frame has turned into its next. z: the
    // selection's tint. w: how much nearer the depth is taken to be.
    @location(10) mixes: vec4<f32>,
    // The colour at the bottom; the one above is that at the top.
    @location(11) end_color: vec4<f32>,
};

struct QuadOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) second_uv: vec4<f32>,
    @location(3) @interpolate(flat) fog: vec4<f32>,
    @location(4) @interpolate(flat) mixes: vec4<f32>,
};

@vertex
fn vs_particle(input: QuadIn) -> QuadOut {
    var order = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u);
    let corner = order[input.corner];
    var places = array<vec3<f32>, 4>(input.top_left, input.top_right, input.bottom_right, input.bottom_left);
    let across = select(0.0, 1.0, corner == 1u || corner == 2u);
    let down = select(0.0, 1.0, corner >= 2u);
    let share = vec2<f32>(across, down);
    var out: QuadOut;
    out.clip = view.view_proj * vec4<f32>(places[corner], 1.0);
    out.color = select(input.color, input.end_color, corner >= 2u);
    out.uv = vec4<f32>(mix(input.first.xy, input.first.zw, share), mix(input.next.xy, input.next.zw, share));
    out.second_uv = vec4<f32>(
        mix(input.second_first.xy, input.second_first.zw, share),
        mix(input.second_next.xy, input.second_next.zw, share),
    );
    out.fog = input.fog;
    out.mixes = input.mixes;
    return out;
}

fn luminance(color: vec3<f32>) -> f32 {
    return dot(vec3<f32>(0.3, 0.59, 0.11), color);
}

fn srgb_encode(linear: vec3<f32>) -> vec3<f32> {
    let low = linear * 12.92;
    let high = 1.055 * pow(max(linear, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, linear <= vec3<f32>(0.0031308));
}

// Two frames made into one: faded, or the brighter of the two, or the grey pictures of a
// $extractgreenalpha texture, which holds one in its green and the next in its alpha.
fn frames(first: vec4<f32>, next: vec4<f32>, share: f32, flags: u32, brighter: u32) -> vec4<f32> {
    if ((flags & GREEN_ALPHA) != 0u) {
        let a = vec2<f32>(srgb_encode(first.rgb).g, first.a);
        let b = vec2<f32>(srgb_encode(next.rgb).g, next.a);
        var weights = vec4<f32>(0.0);
        if (share < 0.25) {
            weights.y = share * 2.0 + 0.5;
            weights.x = 1.0 - weights.y;
        } else if (share < 0.75) {
            weights.z = share * 2.0 - 0.5;
            weights.y = 1.0 - weights.z;
        } else {
            weights.w = share * 2.0 - 1.5;
            weights.z = 1.0 - weights.w;
        }
        return vec4<f32>(dot(vec4<f32>(a, b), weights));
    }
    if ((flags & brighter) != 0u) {
        let first_wins = luminance(first.rgb * (1.0 - share)) > luminance(next.rgb * share);
        return select(next, first, first_wins);
    }
    if ((flags & BLEND_FRAMES) != 0u) {
        return mix(first, next, share);
    }
    return first;
}

fn distance_at(value: f32) -> f32 {
    return view.look.z / (value + view.look.y) * view.look.w;
}

fn seen_through(place: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(scene_color, scene_sampler, place, 0.0).rgb;
}

// Heat haze, as refract_ps2x.fxc draws it: what is behind, moved by the normal map.
fn refracted(input: QuadOut) -> vec4<f32> {
    let bump = textureSampleLevel(picture, picture_sampler, input.uv.xy, 0.0);
    let hue = textureSampleLevel(ramp, picture_sampler, input.uv.xy, 0.0).rgb;
    let has_hue = (u32(material.more.y) & COLOR_RAMP) != 0u;
    let tint = select(vec3<f32>(1.0), 2.0 * hue, has_hue) * material.tint.rgb * input.color.rgb;
    let strength = bump.a * input.color.a;
    let place = input.clip.xy / vec2<f32>(textureDimensions(scene_color));
    let moved = place + (bump.xy * 2.0 - 1.0) * strength * material.blend.z;
    var light = seen_through(moved);
    if (material.blend.w > 0.5) {
        let half_step = BLUR_STEP * 0.5;
        light = seen_through(moved - half_step) * 0.4444444
            + seen_through(moved + vec2<f32>(BLUR_STEP, -half_step)) * 0.2222222
            + seen_through(moved + vec2<f32>(-half_step, BLUR_STEP)) * 0.2222222
            + seen_through(moved + BLUR_STEP) * 0.1111111;
    }
    let color = mix(light * tint, vec3<f32>(1.0, 0.0, 0.0), input.mixes.z);
    let cover = clamp(strength, 0.0, 1.0);
    return vec4<f32>(color * cover, cover);
}

// What modulate_ps2x.fxc multiplies the view by. The game does so with the colours as they
// are stored, here it happens in linear light, so the factor is raised to the power that
// makes both the same. Drawing it twice, which `render_particles` does, reaches the
// factors above the 2 that blending can do at once, so each time takes half that power.
fn multiplied(texel: vec3<f32>, tint: vec3<f32>, cover: f32, twice: bool) -> vec3<f32> {
    let shown = clamp(srgb_encode(texel) * tint, vec3<f32>(0.0), vec3<f32>(1.0));
    let factor = mix(vec3<f32>(0.5), shown, cover) * select(1.0, 2.0, twice);
    return 0.5 * pow(factor, vec3<f32>(1.1));
}

@fragment
fn fs_particle(input: QuadOut) -> @location(0) vec4<f32> {
    let flags = u32(material.more.y);
    if ((flags & REFRACTS) != 0u) {
        return refracted(input);
    }
    let first = textureSample(picture, picture_sampler, input.uv.xy);
    let next = textureSample(picture, picture_sampler, input.uv.zw);
    let second_first = textureSample(picture, picture_sampler, input.second_uv.xy);
    let second_next = textureSample(picture, picture_sampler, input.second_uv.zw);
    var texel = frames(first, next, input.mixes.x, flags, BRIGHTER_FRAME);
    if ((flags & DUAL_SEQUENCE) != 0u) {
        let ways = (flags & ~GREEN_ALPHA) | BLEND_FRAMES;
        let second = frames(second_first, second_next, input.mixes.y, ways, BRIGHTER_SECOND);
        if (material.more.z < 0.5) {
            texel = 0.5 * (texel + second);
        } else if (material.more.z < 1.5) {
            texel = vec4<f32>(second.rgb, texel.a);
        } else {
            texel = vec4<f32>(mix(texel.rgb, second.rgb, second.a), texel.a);
        }
    }
    let ramped = textureSampleLevel(ramp, picture_sampler, texel.rg, 0.0).rgb;
    let has_ramp = (flags & COLOR_RAMP) != 0u;
    texel = vec4<f32>(select(texel.rgb, ramped, has_ramp) * material.blend.y, texel.a);
    var tint = input.color * material.tint;
    if (material.more.x > 0.0) {
        let behind = distance_at(textureLoad(scene_depth, vec2<i32>(input.clip.xy), 0));
        let here = distance_at(input.clip.z);
        let near = abs(min(behind, DEPTH_RANGE) - here) / material.more.x;
        tint.a *= clamp(max(smoothstep(0.75, 1.0, behind / DEPTH_RANGE), near), 0.0, 1.0);
    }
    let alpha = texel.a * tint.a;
    var color: vec3<f32>;
    var cover = clamp(alpha, 0.0, 1.0);
    if (material.blend.x > 3.5) {
        return vec4<f32>(multiplied(texel.rgb, tint.rgb, cover, material.blend.x < 4.5), 1.0);
    }
    if (material.blend.x > 2.5) {
        color = texel.rgb * tint.rgb;
        cover = 1.0;
    } else if (material.blend.x > 1.5) {
        var light = select(texel.rgb * alpha, texel.rgb, has_ramp && material.blend.w != 0.0);
        light += material.blend.y * material.blend.z * tint.a * light;
        if (material.blend.w != 0.0) {
            if ((flags & GREEN_ALPHA) != 0u) {
                light += material.blend.w * tint.a * light;
            } else {
                light += material.blend.y * material.blend.w * tint.a * second_first.rgb;
            }
        }
        color = light * tint.rgb;
    } else {
        if (alpha <= material.more.w) {
            discard;
        }
        color = texel.rgb * tint.rgb * cover;
        if (material.blend.x > 0.5) {
            cover = 0.0;
        }
    }
    let shown = max(cover, max(color.r, max(color.g, color.b)));
    color = mix(color * view.look.x, input.fog.rgb * cover, input.fog.a);
    color = mix(color, vec3<f32>(shown, 0.0, 0.0), input.mixes.z);
    return vec4<f32>(color, cover);
}
