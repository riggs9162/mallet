// Shaders for the textured 3D view.

struct Uniforms {
    view_proj: mat4x4<f32>,
    // xyz: the camera's position; w: 1 when there is a camera, 0 for the 2D views.
    eye: vec4<f32>,
    // x: how strongly faces darken as they point away from the light, from 0 for full
    // brightness to 1. yzw: the grid drawn on brush faces, as face_grid.wgsl reads it: the
    // units between its lines (0 for no grid), between highlighted lines and between major
    // lines.
    shade: vec4<f32>,
    // Only the emissive pass reads what follows, as emissive.wgsl lists it.
    tone: vec4<f32>,
};

// How bright a surface facing `normal` is drawn: those facing up are brightest, as in
// Hammer's shaded textured mode. `least` is the weakest the shading gets whatever the view
// asks for, for surfaces whose shape only shading shows.
fn facing_shade(normal: vec3<f32>, least: f32) -> f32 {
    let facing = dot(normal, normalize(vec3<f32>(0.3, 0.5, 1.0)));
    return clamp(1.0 - max(uniforms.shade.x, least) * 0.5 * (1.0 - facing), 0.1, 1.0);
}

@group(0) @binding(0) var<uniform> uniforms: Uniforms;
@group(1) @binding(0) var face_texture: texture_2d<f32>;
@group(1) @binding(1) var face_sampler: sampler;
// What models read of a material, as their vertices are shared by many materials. alpha:
// x the alpha-test reference and y the opacity, as `premultiplied` reads them. color: the
// colour the texture is multiplied by ($color2), with w 1 when it shows only as much as
// the texture's alpha says ($blendtintbybasealpha).
struct Material {
    alpha: vec4<f32>,
    color: vec4<f32>,
    // The texture's transform, as its proxies leave $basetexturetransform: xy the row
    // that gives u, zw the row that gives v.
    base_matrix: vec4<f32>,
    // The same for the second texture of a material with two ($texture2transform).
    second_matrix: vec4<f32>,
    // What the transforms add: xy for the texture, zw for the second one.
    offsets: vec4<f32>,
    // What proxies make of the material now: rgb its $color, w its $alpha.
    pulse: vec4<f32>,
    // xy: $detailscale; z: $detailblendfactor; w: $detailblendmode, below 0 for none.
    detail: vec4<f32>,
    // rgb: $detailtint.
    detail_tint: vec4<f32>,
    // How the material glows, as self_illum.wgsl reads it.
    self_illum: vec4<f32>,
    // What only the lighting preview reads, as lit.wgsl lists it.
    lit: array<vec4<f32>, 6>,
    glow: vec4<f32>,
    // $basetexturetransform on models, whose texture coordinates come without it, laid out
    // as base_matrix and offsets.xy are. Those of faces have it worked in.
    model_matrix: vec4<f32>,
    // xy: what that transform adds; z: $seamless_scale, 0 for none.
    model_offset: vec4<f32>,
    // How the material mixes four textures, as four_way.wgsl lists it.
    four_way: array<vec4<f32>, 8>,
};

// alpha.z of a material holds its flags; this one says its texture is multiplied by a
// second one ($texture2 of UnlitTwoTexture).
const FLAG_TWO_TEXTURES: u32 = 2048u;
// The material ignores light, so it has no glow of its own either.
const FLAG_UNLIT: u32 = 4u;
// The material is a blend's second texture with a $blendmodulatetexture.
const FLAG_BLEND_MODULATE: u32 = 8192u;

@group(1) @binding(2) var<uniform> material: Material;
// $texture2 of UnlitTwoTexture, or the second texture of a four-texture mix.
@group(1) @binding(4) var second_texture: texture_2d<f32>;
@group(1) @binding(5) var detail_texture: texture_2d<f32>;
// $blendmodulatetexture, the third texture of a four-texture mix, or what says where a
// $selfillum material glows.
@group(1) @binding(6) var modulate_texture: texture_2d<f32>;

// How much of a blend's second texture shows where a displacement's blend is `share`,
// as $blendmodulatetexture shapes the edge: its green is where the second texture takes
// over, its red how soft the edge is. Never quite 0, which would read as an opaque face.
fn blend_edge(share: f32, modulate: vec4<f32>) -> f32 {
    let low = clamp(modulate.g - modulate.r, 0.0, 1.0);
    let high = max(clamp(modulate.g + modulate.r, 0.0, 1.0), low + 0.001);
    return max(smoothstep(low, high, share), 0.00001);
}

// Texture coordinates moved by one of a material's transforms.
fn placed(uv: vec2<f32>, matrix: vec4<f32>, offset: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(dot(matrix.xy, uv), dot(matrix.zw, uv)) + offset;
}

// Puts a material's detail pattern onto its base texture, as the engine's TextureCombine
// does for each $detailblendmode. `amount` is how much of the pattern shows. Mode 5 leaves
// the base alone: its pattern is added after lighting.
fn detailed(base: vec4<f32>, pattern: vec4<f32>, amount: f32) -> vec4<f32> {
    let mode = i32(material.detail.w);
    let detail = vec4<f32>(pattern.rgb * material.detail_tint.rgb, pattern.a);
    var out = base;
    if (mode == 0) {
        out = vec4<f32>(base.rgb * mix(vec3<f32>(1.0), 2.0 * detail.rgb, amount), base.a);
    } else if (mode == 1) {
        out = vec4<f32>(base.rgb + amount * detail.rgb, base.a);
    } else if (mode == 2) {
        out = vec4<f32>(mix(base.rgb, detail.rgb, amount * detail.a), base.a);
    } else if (mode == 3) {
        out = mix(base, detail, amount);
    } else if (mode == 4) {
        out = vec4<f32>(mix(base.rgb, detail.rgb, amount * (1.0 - base.a)), detail.a);
    } else if (mode == 7) {
        let picked = mix(detail.r, detail.a, base.a);
        out = vec4<f32>(base.rgb * mix(1.0, 2.0 * picked, amount), base.a);
    } else if (mode == 8) {
        out = mix(base, base * detail, amount);
    } else if (mode == 9) {
        out = vec4<f32>(base.rgb, mix(base.a, base.a * detail.a, amount));
    }
    return out;
}

// What a detail pattern of mode 5 adds after lighting.
fn detail_glow(pattern: vec4<f32>, amount: f32) -> vec3<f32> {
    let glows = i32(material.detail.w) == 5;
    return select(vec3<f32>(0.0), amount * pattern.rgb * material.detail_tint.rgb, glows);
}

struct FaceIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) highlight: f32,
    @location(4) alpha: vec2<f32>,
    @location(5) normal: vec3<f32>,
    // The least the face is shaded by its direction, which the untextured boxes of point
    // entities set so they never draw as flat shapes; 0 for the map's own faces.
    @location(7) box_shade: f32,
    // How much of each of four textures is painted here.
    @location(8) weights: vec4<f32>,
};

struct FaceOut {
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) highlight: f32,
    @location(3) alpha: vec2<f32>,
    @location(4) world: vec3<f32>,
    @location(5) normal: vec3<f32>,
    // Models: the colour their material multiplies the texture by, with w -1, or -2 when
    // it shows only as much as the texture's alpha says. Faces: w is 1 on the boxes of
    // point entities and 0 on the map's own.
    @location(6) tint: vec4<f32>,
    // Where the second texture of a material with two is read.
    @location(7) second_uv: vec2<f32>,
    @location(8) weights: vec4<f32>,
};

@vertex
fn vs_face(input: FaceIn) -> FaceOut {
    return shaded_face(input);
}

// Faces with $seamless_scale. Nothing moves their textures, and a $blendmodulatetexture
// keeps to the texture axes of the face.
@vertex
fn vs_face_seamless(input: FaceIn) -> FaceOut {
    var out = shaded_face(input);
    out.uv = input.uv;
    out.second_uv = seamless_weights(input.normal).xy;
    return out;
}

// Faces are shaded by direction when the view asks for it.
fn shaded_face(input: FaceIn) -> FaceOut {
    let shade = facing_shade(input.normal, input.box_shade);
    var out: FaceOut;
    out.clip = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    out.uv = placed(input.uv, material.base_matrix, material.offsets.xy);
    out.second_uv = placed(input.uv, material.second_matrix, material.offsets.zw);
    out.color = vec4<f32>(input.color.rgb * shade, input.color.a);
    out.highlight = input.highlight;
    out.alpha = input.alpha;
    out.world = input.position;
    out.normal = input.normal;
    out.tint = vec4<f32>(vec3<f32>(1.0), select(0.0, 1.0, input.box_shade > 0.0));
    out.weights = input.weights;
    return out;
}

// Colour multiplied by opacity, with alpha the share of what is behind that is hidden:
// none for added materials. alpha.x is the alpha-test reference (0 for none, below 0 when
// the texture's alpha is ignored); alpha.y the opacity (0 for opaque, below 0 for added).
fn premultiplied(rgb: vec3<f32>, coverage: f32, alpha: vec2<f32>) -> vec4<f32> {
    let texture_alpha = select(coverage, 1.0, alpha.x < 0.0);
    let opacity = select(1.0, texture_alpha * abs(alpha.y), alpha.y != 0.0);
    return vec4<f32>(rgb * opacity, select(opacity, 0.0, alpha.y < 0.0));
}

// A see-through material's colour faded by what its proxies make of $alpha.
fn pulsed(color: vec4<f32>, alpha: vec2<f32>) -> vec4<f32> {
    return select(color, color * material.pulse.w, alpha.y != 0.0);
}

@fragment
fn fs_face(input: FaceOut) -> @location(0) vec4<f32> {
    let first_texel = textureSample(face_texture, face_sampler, input.uv);
    let second_texel = textureSample(second_texture, face_sampler, input.second_uv);
    let two_textures = (u32(material.alpha.z) & FLAG_TWO_TEXTURES) != 0u;
    let picture = plain_picture(select(first_texel, first_texel * second_texel, two_textures));
    return face_color(input, picture, textureSample(bump_texture, face_sampler, input.uv).xyz);
}

// Faces whose material mixes four textures by the weights painted on a displacement.
@fragment
fn fs_face_four_way(input: FaceOut) -> @location(0) vec4<f32> {
    let first = textureSample(face_texture, face_sampler, input.uv);
    let second = textureSample(second_texture, face_sampler, input.uv * material.four_way[4].xy);
    let third = textureSample(modulate_texture, face_sampler, input.uv * material.four_way[4].zw);
    let fourth = textureSample(fourth_layer, face_sampler, input.uv * material.four_way[3].zw);
    let picture = four_way(first, second, third, fourth, input.weights);
    let first_bump = textureSample(bump_texture, face_sampler, input.uv);
    let second_bump = textureSample(second_bump_texture, face_sampler, input.uv * material.four_way[4].xy).xyz;
    return face_color(input, four_way_bumped(picture, first_bump.xyz, second_bump), first_bump.xyz);
}

// Faces with $seamless_scale.
@fragment
fn fs_face_seamless(input: FaceOut) -> @location(0) vec4<f32> {
    let place = seamless_place(input.world);
    let weights = unpacked_weights(input.second_uv);
    let picture = plain_picture(seamless(face_texture, place, weights, vec2<f32>(1.0)));
    return face_color(input, picture, seamless(bump_texture, place, weights, vec2<f32>(1.0)).xyz);
}

// Faces with both.
@fragment
fn fs_face_four_way_seamless(input: FaceOut) -> @location(0) vec4<f32> {
    let place = seamless_place(input.world);
    let weights = unpacked_weights(input.second_uv);
    let first = seamless(face_texture, place, weights, vec2<f32>(1.0));
    let second = seamless(second_texture, place, weights, material.four_way[4].xy);
    let third = seamless(modulate_texture, place, weights, material.four_way[4].zw);
    let fourth = seamless(fourth_layer, place, weights, material.four_way[3].zw);
    let picture = four_way(first, second, third, fourth, input.weights);
    let first_bump = seamless(bump_texture, place, weights, vec2<f32>(1.0));
    let second_bump = textureSampleLevel(second_bump_texture, face_sampler, vec2<f32>(0.0), 0.0).xyz;
    return face_color(input, four_way_bumped(picture, first_bump.xyz, second_bump), first_bump.xyz);
}

// The colour of a face or a prop that shows `picture`.
fn face_color(input: FaceOut, picture: Picture, texel_normal: vec3<f32>) -> vec4<f32> {
    let bump = surface_bump(input.normal, input.world, input.uv, picture, texel_normal);
    let per_pixel = fwidth(input.world);
    let pattern = textureSample(detail_texture, face_sampler, input.uv * material.detail.xy);
    let modulate = textureSample(modulate_texture, face_sampler, input.uv);
    var alpha = input.alpha;
    if ((u32(material.alpha.z) & FLAG_BLEND_MODULATE) != 0u) {
        alpha.y = blend_edge(alpha.y, modulate);
    }
    let combined = detailed(picture.color, pattern, picture.detail);
    let texel = vec4<f32>((combined.rgb + detail_glow(pattern, picture.detail)) * material.pulse.rgb, combined.a);
    var tint = vec3<f32>(1.0);
    if (input.tint.w < 0.0) {
        tint = mix(tint, input.tint.rgb, select(1.0, texel.a, input.tint.w < -1.5));
    }
    let base = texel * vec4<f32>(input.color.rgb * tint, input.color.a);
    if (input.alpha.x > 0.0 && base.a < input.alpha.x) {
        discard;
    }
    var rgb = base.rgb;
    if (bump.diffuse && uniforms.eye.w > 0.5 && (u32(material.alpha.z) & FLAG_UNLIT) == 0u) {
        let surface = unit_or_flat(input.normal);
        let relief = facing_shade(bump.normal, 0.5) - facing_shade(surface, 0.5);
        let shade = facing_shade(surface, 0.0);
        rgb *= max(shade + relief, 0.1) / shade * bump.occlusion;
    }
    // Where a model glows, the shading leaves its colour alone.
    let flags = u32(material.alpha.z);
    if (input.tint.w < 0.0 && (flags & (FLAG_SELF_ILLUM | FLAG_UNLIT)) == FLAG_SELF_ILLUM) {
        let facing = dot(normalize(input.normal), normalize(uniforms.eye.xyz - input.world));
        let glow = glow_amount(texel.a, modulate, facing);
        let own = base.rgb / facing_shade(input.normal, 0.0) * material.self_illum.rgb * glow.w;
        rgb = glowing(rgb, own, glow.rgb);
    }
    rgb = mix(rgb, vec3<f32>(1.0, 0.0, 0.0), input.highlight);
    // Brush faces get the grid.
    if (input.tint.w == 0.0) {
        rgb = gridded(rgb, input.world, input.normal, per_pixel, uniforms.shade.yzw);
    }
    return pulsed(premultiplied(rgb, base.a, alpha), alpha);
}

struct ModelIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) column0: vec4<f32>,
    @location(4) column1: vec4<f32>,
    @location(5) column2: vec4<f32>,
    @location(6) column3: vec4<f32>,
    @location(7) tint: vec4<f32>,
};

// Prop models: one shared mesh per model, placed by a per-instance matrix and shaded by
// direction like brushes.
@vertex
fn vs_model(input: ModelIn) -> FaceOut {
    let uv = placed(input.uv, material.model_matrix, material.model_offset.xy);
    let model = mat4x4<f32>(input.column0, input.column1, input.column2, input.column3);
    let world = model * vec4<f32>(input.position, 1.0);
    let normal = normalize((model * vec4<f32>(input.normal, 0.0)).xyz);
    let shade = facing_shade(normal, 0.0);
    var out: FaceOut;
    out.clip = uniforms.view_proj * world;
    out.uv = placed(uv, material.base_matrix, material.offsets.xy);
    out.second_uv = placed(input.uv, material.second_matrix, material.offsets.zw);
    out.color = vec4<f32>(input.tint.rgb * shade, 1.0);
    out.highlight = input.tint.a;
    out.alpha = material.alpha.xy;
    out.world = world.xyz;
    out.normal = normal;
    out.tint = vec4<f32>(material.color.rgb, -1.0 - material.color.w);
    out.weights = vec4<f32>(0.0);
    return out;
}

struct SpriteIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) fog: vec4<f32>,
    @location(4) mode: vec4<f32>,
};

struct SpriteOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) fog: vec4<f32>,
    @location(3) mode: vec4<f32>,
};

// The sprites of env_sprite and the like, as the game's Sprite shader draws them.
@vertex
fn vs_sprite(input: SpriteIn) -> SpriteOut {
    var out: SpriteOut;
    out.clip = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    out.uv = input.uv;
    out.color = input.color;
    out.fog = input.fog;
    out.mode = input.mode;
    return out;
}

// The exact inverse of the sRGB curve the graphics card decodes textures with, so a
// sprite read in gamma space gets the bytes its texture stores.
fn srgb_encode(linear: vec3<f32>) -> vec3<f32> {
    let low = linear * 12.92;
    let high = 1.055 * pow(max(linear, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, linear <= vec3<f32>(0.0031308));
}

// mode.x is how the sprite blends: 0 opaque, 1 mixed by opacity, 2 added, 3 added over
// what is first dimmed by its opacity, 4 alpha-tested. mode.y is 1 when the texture is
// read in gamma space, mode.z the selection tint, and mode.w the alpha-test reference, or
// below 0 when the texture's alpha is ignored. The result is premultiplied, with alpha
// the share of what is behind that is hidden. A sprite that adds light is tinted by as
// much red as it gives light, so the dark of its texture stays unseen when selected.
@fragment
fn fs_sprite(input: SpriteOut) -> @location(0) vec4<f32> {
    var texel = textureSample(face_texture, face_sampler, input.uv);
    if (input.mode.y > 0.5) {
        texel = vec4<f32>(srgb_encode(texel.rgb), texel.a);
    }
    if (input.mode.w < 0.0) {
        texel.a = 1.0;
    }
    let shaded = texel * input.color;
    if (input.mode.x > 3.5 && shaded.a < input.mode.w) {
        discard;
    }
    var rgb = mix(shaded.rgb, input.fog.rgb, input.fog.a);
    let adds_light = input.mode.x > 1.5 && input.mode.x < 3.5;
    let red = select(1.0, max(rgb.r, max(rgb.g, rgb.b)), adds_light);
    rgb = mix(rgb, vec3<f32>(red, 0.0, 0.0), input.mode.z);
    let opacity = clamp(shaded.a, 0.0, 1.0);
    if (input.mode.x < 0.5 || input.mode.x > 3.5) {
        return vec4<f32>(rgb, 1.0);
    }
    if (input.mode.x < 1.5) {
        return vec4<f32>(rgb * opacity, opacity);
    }
    if (input.mode.x < 2.5) {
        return vec4<f32>(rgb * opacity, 0.0);
    }
    return vec4<f32>(rgb, opacity);
}

struct LineIn {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
};

struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_line(input: LineIn) -> LineOut {
    var out: LineOut;
    out.clip = uniforms.view_proj * vec4<f32>(input.position, 1.0);
    out.color = input.color;
    return out;
}

struct ModelLineIn {
    @location(0) position: vec3<f32>,
    @location(3) column0: vec4<f32>,
    @location(4) column1: vec4<f32>,
    @location(5) column2: vec4<f32>,
    @location(6) column3: vec4<f32>,
    @location(7) tint: vec4<f32>,
};

// Prop model wireframes in the 2D views: one shared set of edges per model, placed by a
// per-instance matrix.
@vertex
fn vs_model_line(input: ModelLineIn) -> LineOut {
    let model = mat4x4<f32>(input.column0, input.column1, input.column2, input.column3);
    var out: LineOut;
    out.clip = uniforms.view_proj * (model * vec4<f32>(input.position, 1.0));
    out.color = input.tint;
    return out;
}

@fragment
fn fs_line(input: LineOut) -> @location(0) vec4<f32> {
    return input.color;
}

// The least a texel must show of itself to count as part of a selected shape.
const MASK_COVERAGE: f32 = 0.3;
// The least light a texel of a sprite that adds light must give to count as part of it.
const MASK_BRIGHTNESS: f32 = 0.08;

// Marks where a selected prop, editor icon or piece of text covers the image, for the
// selection glow. Cut-out and see-through texels are left out so foliage, icons and
// letters keep their shape.
@fragment
fn fs_mask(input: FaceOut) -> @location(0) vec4<f32> {
    let coverage = textureSample(face_texture, face_sampler, input.uv).a;
    if (input.alpha.x > 0.0 && coverage < input.alpha.x) {
        discard;
    }
    if (input.alpha.x >= 0.0 && input.alpha.y != 0.0 && coverage < MASK_COVERAGE) {
        discard;
    }
    return vec4<f32>(1.0, 0.0, 0.0, 0.0);
}

// Marks where a selected sprite shows, for the selection glow, by the modes fs_sprite
// blends in: a sprite that adds light counts where it is bright, a mixed one where its
// texture is not see-through, and an alpha-tested one where it passes the test.
@fragment
fn fs_sprite_mask(input: SpriteOut) -> @location(0) vec4<f32> {
    let texel = textureSample(face_texture, face_sampler, input.uv);
    let coverage = select(texel.a, 1.0, input.mode.w < 0.0);
    let adds_light = input.mode.x > 1.5 && input.mode.x < 3.5;
    let brightness = max(texel.r, max(texel.g, texel.b)) * coverage;
    if (adds_light && brightness < MASK_BRIGHTNESS) {
        discard;
    }
    if (input.mode.x > 3.5 && coverage * input.color.a < input.mode.w) {
        discard;
    }
    if (input.mode.x > 0.5 && input.mode.x < 1.5 && coverage < MASK_COVERAGE) {
        discard;
    }
    return vec4<f32>(1.0, 0.0, 0.0, 0.0);
}
