// The light a model's $EmissiveBlend... keys add on top of it, as the game's
// emissive_scroll_blended_pass draws it: one texture times a second one, which is read where
// the red and green of a third say. The light on the model does not touch it, and nor does
// fog. This file is followed by tonemap.wgsl.

struct View {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    shade: vec4<f32>,
    // x: the exposure; y: 1 for the filmic curve.
    tone: vec4<f32>,
};

struct Emissive {
    // rgb: what the textures are multiplied by, the tint times the strength.
    light: vec4<f32>,
    // xy: how far the second texture has moved.
    offset: vec4<f32>,
};

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var base_texture: texture_2d<f32>;
@group(1) @binding(1) var flow_texture: texture_2d<f32>;
@group(1) @binding(2) var second_texture: texture_2d<f32>;
@group(1) @binding(3) var texture_sampler: sampler;
@group(1) @binding(4) var<uniform> emissive: Emissive;

struct EmissiveIn {
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) column0: vec4<f32>,
    @location(4) column1: vec4<f32>,
    @location(5) column2: vec4<f32>,
    @location(6) column3: vec4<f32>,
};

struct EmissiveOut {
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// Places a model's vertices exactly where the pass before it did, which the depth test
// relies on. The texture coordinates are the model's own: $basetexturetransform does not
// move them.
@vertex
fn vs_emissive(input: EmissiveIn) -> EmissiveOut {
    let model = mat4x4<f32>(input.column0, input.column1, input.column2, input.column3);
    let world = model * vec4<f32>(input.position, 1.0);
    var out: EmissiveOut;
    out.clip = view.view_proj * world;
    out.uv = input.uv;
    return out;
}

@fragment
fn fs_emissive(input: EmissiveOut) -> @location(0) vec4<f32> {
    let base = textureSample(base_texture, texture_sampler, input.uv).rgb;
    let flow = textureSample(flow_texture, texture_sampler, input.uv).xy;
    let second = textureSample(second_texture, texture_sampler, flow + emissive.offset.xy).rgb;
    let color = base * second * emissive.light.rgb;
    return vec4<f32>(toned(color * view.tone.x, view.tone.y > 0.5), 0.0);
}
