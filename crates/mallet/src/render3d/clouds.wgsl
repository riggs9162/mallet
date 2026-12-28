// The VolumeClouds shader, which the glow in the middle of Episode 2's portal storm is made
// with: three pictures that turn at different speeds, seen ten times over behind one
// another, so a flat model looks as deep as a cloud. Light and fog do not touch it. This
// file is followed by tonemap.wgsl.

struct View {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    shade: vec4<f32>,
    // x: the exposure; y: 1 for the filmic curve.
    tone: vec4<f32>,
};

struct Clouds {
    // The cosine and sine of how far each picture has turned, the inner one first.
    turns: array<vec4<f32>, 3>,
};

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var inner_texture: texture_2d<f32>;
@group(1) @binding(1) var middle_texture: texture_2d<f32>;
@group(1) @binding(2) var outer_texture: texture_2d<f32>;
@group(1) @binding(3) var texture_sampler: sampler;
@group(1) @binding(4) var<uniform> clouds: Clouds;

// model_render.rs draws the same for the model browser with the same numbers.
const LAYERS: i32 = 10;
// How far apart two layers are, in parts of the picture.
const LAYER_STEP: f32 = 0.005;
// What the opacity of the front layer is raised to, and that of the back one.
const FRONT_POWER: f32 = 5.0;
const BACK_POWER: f32 = 0.8625;

struct CloudsIn {
    @location(0) position: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) column0: vec4<f32>,
    @location(4) column1: vec4<f32>,
    @location(5) column2: vec4<f32>,
    @location(6) column3: vec4<f32>,
};

struct CloudsOut {
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // From the camera to the surface.
    @location(1) away: vec3<f32>,
    // Its direction at the corners, blended between them as the game does it.
    @location(2) sight: vec3<f32>,
};

@vertex
fn vs_clouds(input: CloudsIn) -> CloudsOut {
    let model = mat4x4<f32>(input.column0, input.column1, input.column2, input.column3);
    let world = model * vec4<f32>(input.position, 1.0);
    var out: CloudsOut;
    out.clip = view.view_proj * world;
    out.uv = input.uv;
    out.away = world.xyz - view.eye.xyz;
    out.sight = normalize(out.away);
    return out;
}

fn turned(point: vec2<f32>, turn: vec4<f32>) -> vec2<f32> {
    return vec2<f32>(point.x * turn.x - point.y * turn.y, point.x * turn.y + point.y * turn.x);
}

@fragment
fn fs_clouds(input: CloudsOut) -> @location(0) vec4<f32> {
    let across = dpdx(input.uv);
    let down = dpdy(input.uv);
    let place_across = dpdx(input.away);
    let place_down = dpdy(input.away);
    let side = select(-1.0, 1.0, across.x * down.y - down.x * across.y >= 0.0);
    // The directions in which the texture coordinates grow, along the surface.
    let along_u = normalize(place_across * down.y - place_down * across.y) * side;
    let along_v = normalize(place_down * across.x - place_across * down.x) * side;
    let slant = vec2<f32>(dot(input.sight, along_u), dot(input.sight, along_v));

    var starts: array<vec2<f32>, 3>;
    var steps: array<vec2<f32>, 3>;
    for (var picture = 0; picture < 3; picture++) {
        starts[picture] = turned(input.uv - 0.5, clouds.turns[picture]) + 0.5;
        steps[picture] = turned(slant, clouds.turns[picture]) * LAYER_STEP;
    }

    var light = vec3<f32>(0.0);
    var clear = 1.0;
    for (var layer = LAYERS - 1; layer >= 0; layer--) {
        let depth = f32(layer);
        let inner_place = clamp(starts[0] + steps[0] * depth, vec2<f32>(0.0), vec2<f32>(1.0));
        let middle_place = clamp(starts[1] + steps[1] * depth, vec2<f32>(0.0), vec2<f32>(1.0));
        let outer_place = clamp(starts[2] + steps[2] * depth, vec2<f32>(0.0), vec2<f32>(1.0));
        let inner = textureSampleGrad(inner_texture, texture_sampler, inner_place, across, down);
        let middle = textureSampleGrad(middle_texture, texture_sampler, middle_place, across, down);
        let outer = textureSampleGrad(outer_texture, texture_sampler, outer_place, across, down);
        let shown = inner.rgb * inner.a + middle.rgb * middle.a + outer.rgb * outer.a;
        let opacity = 1.0 - (1.0 - outer.a) * (1.0 - middle.a) * (1.0 - inner.a);
        let power = mix(FRONT_POWER, BACK_POWER, depth / f32(LAYERS - 1));
        let covered = clamp(pow(max(opacity, 0.0), power), 0.0, 1.0);
        light = shown + light * (1.0 - covered);
        clear *= 1.0 - covered;
    }
    let cover = 1.0 - clear;
    return vec4<f32>(toned(light * view.tone.x, view.tone.y > 0.5) * cover, cover);
}
