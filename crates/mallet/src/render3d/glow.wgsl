// The selection glow drawn around selected props, editor icons, sprites and text in the 3D
// view, as Hammer++ draws it, with a colour for each kind.

// How many kinds of shape the mask tells apart. A shape is drawn into the mask as its
// kind's number, from 1, divided by this.
const KINDS: f32 = 4.0;
// The most the mask holds where nothing selected covers the image.
const EMPTY: f32 = 0.1;

struct Glow {
    // The glow's colour for each kind, in the mask's order: props, editor icons, sprites
    // and text.
    colors: array<vec4<f32>, 4>,
    // x: how many pixels the glow reaches beyond a silhouette.
    reach: vec4<f32>,
};

@group(0) @binding(0) var glow_mask: texture_2d<f32>;
@group(0) @binding(1) var<uniform> glow: Glow;

// One triangle that covers the whole viewport.
@vertex
fn vs_glow(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// Hammer++'s selection glow: a band just outside where the selection's shapes cover the
// image, fading towards its outer edge, in the colour of the nearest shape's kind.
@fragment
fn fs_glow(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(glow_mask));
    let pixel = vec2<i32>(position.xy);
    if (textureLoad(glow_mask, pixel, 0).r > EMPTY) {
        discard;
    }
    let reach = i32(glow.reach.x);
    var nearest = 1000.0;
    var kind = 0.0;
    for (var y = -reach; y <= reach; y++) {
        for (var x = -reach; x <= reach; x++) {
            let at = clamp(pixel + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let marked = textureLoad(glow_mask, at, 0).r;
            let distance = length(vec2<f32>(f32(x), f32(y)));
            if (marked > EMPTY && distance < nearest) {
                nearest = distance;
                kind = marked;
            }
        }
    }
    if (nearest > glow.reach.x) {
        discard;
    }
    let color = glow.colors[u32(clamp(round(kind * KINDS), 1.0, KINDS)) - 1u].rgb;
    let strength = 1.0 - smoothstep(glow.reach.x * 0.5, glow.reach.x, nearest);
    return vec4<f32>(color * strength, strength);
}
