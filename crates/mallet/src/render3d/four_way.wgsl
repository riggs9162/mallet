
// How the game's Lightmapped_4WayBlend shader mixes the four textures of a displacement.
// This file is added to the end of render3d.wgsl and lit.wgsl, which declare `material`.
// Only the entry points of materials that mix four textures reach it, so that every other
// face is drawn without any of it. `mallet_content::FourWayMix` explains the formula. The
// rows of `material.four_way` are:
//
// 0: $textureN_lumstart and _lumend of textures 1 and 2; 1: those of textures 3 and 4
// 2: $textureN_blendstart and _blendend of textures 2 and 3
// 3: those of texture 4, then its $texture4_uvscale
// 4: $texture2_uvscale, $texture3_uvscale
// 5: $lumblendfactor2 to 4; w: 1 when the second texture has a normal map
// 6: $textureN_bumpblendfactor of textures 2 to 4; w: 1 when texture 3 multiplies
// 7: $detailblendfactor2 to 4; w: 1 when texture 4 multiplies

@group(1) @binding(7) var fourth_layer: texture_2d<f32>;
@group(1) @binding(8) var second_bump_texture: texture_2d<f32>;

// The brightness of a colour, as the game's shaders weigh it.
const LUMINANCE: vec3<f32> = vec3<f32>(0.2125, 0.7154, 0.0721);

// What a material's textures show at one point, before its detail pattern and the light.
struct Picture {
    color: vec4<f32>,
    // How much of the detail pattern shows.
    detail: f32,
    // How much of what lies below them textures 2, 3 and 4 of a four-texture mix cover.
    shares: vec3<f32>,
    // Whether normal maps shape the light, and the tilt they give the surface, seen with
    // its own normal along z.
    bumped: bool,
    tilt: vec3<f32>,
};

// The picture of a material that does not mix four textures.
fn plain_picture(color: vec4<f32>) -> Picture {
    return Picture(color, material.detail.z, vec3<f32>(0.0), false, vec3<f32>(0.0, 0.0, 1.0));
}

// How far `value` is from the start of a range to its end, eased at both. The start may be
// the larger one, which smoothstep does not allow.
fn ramp(range: vec2<f32>, value: f32) -> f32 {
    let width = range.y - range.x;
    let along = clamp((value - range.x) / select(width, 0.000001, abs(width) < 0.000001), 0.0, 1.0);
    return along * along * (3.0 - 2.0 * along);
}

// How much a texture covers: by its painted weight, and by the dark places `below` it or
// its own bright ones, whichever `lean` favours.
fn covering(range: vec2<f32>, weight: f32, below: f32, brightness: f32, lean: f32) -> f32 {
    return ramp(range, weight * (1.0 + mix(1.0 - below, brightness, lean)));
}

// Lays a texture over what is there, or multiplies what is there by twice its colour.
fn laid(under: vec4<f32>, texel: vec4<f32>, share: f32, multiplies: f32) -> vec4<f32> {
    let multiplied = under * mix(vec4<f32>(1.0), 2.0 * texel, share);
    return select(mix(under, texel, share), multiplied, multiplies > 0.5);
}

// Mixes one pixel of each texture by the weights painted there.
fn four_way(first: vec4<f32>, second: vec4<f32>, third: vec4<f32>, fourth: vec4<f32>, weights: vec4<f32>) -> Picture {
    let bright1 = ramp(material.four_way[0].xy, dot(first.rgb, LUMINANCE));
    let bright2 = ramp(material.four_way[0].zw, dot(second.rgb, LUMINANCE));
    let bright3 = ramp(material.four_way[1].xy, dot(third.rgb, LUMINANCE));
    let bright4 = ramp(material.four_way[1].zw, dot(fourth.rgb, LUMINANCE));
    let lean = material.four_way[5].xyz;
    var out = plain_picture(first);
    out.shares.x = covering(material.four_way[2].xy, weights.y, bright1, bright2, lean.x);
    let below3 = mix(bright1, bright2, out.shares.x);
    out.shares.y = covering(material.four_way[2].zw, weights.z, below3, bright3, lean.y);
    let below4 = mix(below3, bright3, out.shares.y);
    out.shares.z = covering(material.four_way[3].xy, weights.w, below4, bright4, lean.z);
    out.color = mix(first, second, out.shares.x);
    out.color = laid(out.color, third, out.shares.y, material.four_way[6].w);
    out.color = laid(out.color, fourth, out.shares.z, material.four_way[7].w);
    out.detail = layered(out.detail, material.four_way[7].xyz, out.shares);
    return out;
}

// A number each texture has its own of, mixed as the textures cover each other.
fn layered(first: f32, others: vec3<f32>, shares: vec3<f32>) -> f32 {
    return mix(mix(mix(first, others.x, shares.x), others.y, shares.y), others.z, shares.z);
}

// The three ways the engine bakes light from for surfaces with a normal map.
const BUMP_BASIS: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>(0.81649658, 0.0, 0.57735026),
    vec3<f32>(-0.40824829, 0.70710677, 0.57735026),
    vec3<f32>(-0.40824829, -0.70710677, 0.57735026),
);

// The tilt that gives a surface the light the game gives one with this normal, both seen
// with the surface's own normal along z. The game does not light the normal itself: it
// mixes three lightmaps, one for each way of BUMP_BASIS, by how far the normal leans
// towards it, scaled so that a flat surface gets its plain light. For light from any side
// that is the light on the mixed ways, longer than 1 where they lean.
fn lightmap_tilt(normal: vec3<f32>) -> vec3<f32> {
    let leans = clamp(normal * BUMP_BASIS, vec3<f32>(0.0), vec3<f32>(1.0));
    let shares = leans * leans;
    let total = max(shares.x + shares.y + shares.z, 0.000001);
    return BUMP_BASIS * (shares * (1.7320508 / total));
}

// The tilt of a four-texture mix's normal maps, `first` and `second` as their textures
// hold them. Textures without one of their own flatten what shows through them.
fn four_way_tilt(first: vec3<f32>, second: vec3<f32>, shares: vec3<f32>) -> vec3<f32> {
    var shape = first * 2.0 - 1.0;
    if (material.four_way[5].w > 0.5) {
        shape = normalize(mix(shape, second * 2.0 - 1.0, shares.x));
    }
    let strength = layered(1.0, material.four_way[6].xyz, shares);
    return lightmap_tilt(normalize(mix(vec3<f32>(0.0, 0.0, 1.0), shape, strength)));
}
