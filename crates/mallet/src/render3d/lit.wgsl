// Shaders for the lighting preview: every light of the map with Source's colours,
// falloff and cones, shadow maps, sky light, projected textures, texture lights,
// self-illumination, the highlights and reflections of models, fog and tone mapping. Also the depth-only shaders that
// draw shadow maps, the passes that bake light into faces' luxels, and the additive
// glows and spotlight beams.

struct View {
    view_proj: mat4x4<f32>,
};

// Per material: x alpha-test reference and y opacity, as `premultiplied` reads them,
// z flags (the FLAG_ constants) and w where reflections show (the MASK_ constants); then
// the colour models multiply the texture by ($color2), with w 1 when it shows only as
// much as the texture's alpha says ($blendtintbybasealpha), the self-illum tint and the
// texture light's colour. The rest is how the material shines: on models as
// VertexLitGeneric reads $phong and $envmap, on brushes as LightmappedGeneric reads
// $envmap.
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
    emissive: vec4<f32>,
    // x: $phongexponent, below 0 to read it from the gloss mask's red; y: $phongboost;
    // z: $rimlightexponent; w: $rimlightboost.
    phong: vec4<f32>,
    // xyz: $phongfresnelranges as the engine packs them, twice the step from the first to
    // the second, the second, and twice the step from the second to the third; w: $rimmask.
    fresnel: vec4<f32>,
    // rgb: $phongtint; w: $envmapfresnel.
    phong_tint: vec4<f32>,
    // rgb: $envmaptint.
    reflection_tint: vec4<f32>,
    // x: $envmapcontrast; y: $envmapsaturation; z: $fresnelreflection, the share of a
    // brush's reflection that shows straight on.
    reflection_look: vec4<f32>,
    // $selfillumfresnelminmaxexp, as self_illum.wgsl reads it.
    glow: vec4<f32>,
    // $basetexturetransform on models, whose texture coordinates come without it, laid out
    // as base_matrix and offsets.xy are. Those of faces have it worked in.
    model_matrix: vec4<f32>,
    // xy: what that transform adds; z: $seamless_scale, 0 for none.
    model_offset: vec4<f32>,
    // How the material mixes four textures, as four_way.wgsl lists it.
    four_way: array<vec4<f32>, 8>,
};

// What one frame of the lighting preview needs besides the lights.
struct Frame {
    // xyz: the camera; w: exposure multiplier.
    eye: vec4<f32>,
    // rgb: fill light every surface gets; w: share of each light's fake bounce.
    fill: vec4<f32>,
    // rgb: light_environment's ambient sky light.
    sky_light: vec4<f32>,
    // rgb: fog colour; w: most fog (0 for none).
    fog_color: vec4<f32>,
    // rgb: second fog colour; w: 1 when the fog blends two colours.
    fog_color2: vec4<f32>,
    // xyz: the way the first fog colour is seen.
    fog_dir: vec4<f32>,
    // x: fog start; y: fog end.
    fog_range: vec4<f32>,
    // xyz: the light grid's lowest corner; w: its cell size.
    grid_origin: vec4<f32>,
    // xyz: cells along each axis; w: lights at the start of the list that light everywhere.
    grid_size: vec4<u32>,
    // x: flags (1 filmic, 2 self-illum, 4 texture light glow, 8 luxels shown unfiltered);
    // y: sky samples; z: first sun shadow matrix; w: first sky shadow matrix.
    options: vec4<u32>,
    // x: local shadow softness in texels; y: sun softness; z: 1 / local map size; w: 1 /
    // sun map size.
    shadow: vec4<f32>,
    // x: 1 / sky map size; y: sky sample normalisation; z: sun normal offset; w: sky
    // normal offset.
    sky_shadow: vec4<f32>,
    // Small shadow maps: x pixels across one, y along a side of an atlas layer, z in a
    // layer; w the first one's matrix.
    atlas: vec4<u32>,
    // The 3D skybox, which has its own sun shadow maps and no sky light shadows: its
    // lowest corner and 1 when the map has one, then its highest corner and its sun
    // normal offset.
    skybox_min: vec4<f32>,
    skybox_max: vec4<f32>,
    // Luxels: x the first light of the batch being baked, y how many there are, z 1 when
    // faces show their baked luxels.
    luxels: vec4<u32>,
    // Bounced light's ambient cubes: xyz the grid's lowest corner, w its cell size.
    bounce_origin: vec4<f32>,
    // xyz: cells of ambient cubes along each axis; w: 1 when bounced light shows.
    bounce_size: vec4<u32>,
    // The grid drawn on brush faces, as face_grid.wgsl reads it: x the units between its
    // lines (0 for no grid), y between highlighted lines, z between major lines.
    face_grid: vec4<f32>,
};

struct Light {
    // xyz: position; w: kind (0 point, 1 spot, 2 directional, 3 projected, 4 surface).
    position: vec4<f32>,
    // xyz: the way it shines; w: cosine of the outer cone.
    direction: vec4<f32>,
    // rgb: colour and brightness; w: cosine of the inner cone.
    color: vec4<f32>,
    // Inverse: constant, linear, quadratic, cap. Projected: far. Radius: radius.
    falloff: vec4<f32>,
    // x: fade start; y: fade end; z: maximum distance; w: falloff kind (0 inverse, 1
    // projected, 2 radius, 3 none).
    fade: vec4<f32>,
    // x: first shadow layer (-1 for none); y: layers (1 or 6); z: cookie layer (-1 for
    // none); w: cone focus.
    shadow: vec4<f32>,
    // x: normal offset per unit of distance; y: bounce share; z: projection matrix.
    extra: vec4<f32>,
    // x: surfaces it lights (0 all, 1 brushes only, 2 models only); y: 1 when its shadow
    // maps are small ones in the atlas; z: 1 when it is baked into the luxels faces show.
    routing: vec4<f32>,
};

// Where a face's luxels are: its luxel grid directions, each with the texel position of
// its first luxel in w, and its normal, with w 1 when it has luxels.
struct LuxelFace {
    s: vec4<f32>,
    t: vec4<f32>,
    normal: vec4<f32>,
};

const NO_FACE: u32 = 0xffffffffu;
// What a part of a cell of the light grid has for the number of lights that reach its
// props while nobody has looked.
const NO_SIGHT: u32 = 0xffffffffu;

const FLAG_UNLIT: u32 = 4u;
const FLAG_EMISSIVE: u32 = 8u;
const FLAG_PHONG: u32 = 16u;
const FLAG_REFLECTS: u32 = 32u;
const FLAG_RIM: u32 = 64u;
const FLAG_ALBEDO_TINT: u32 = 128u;
const FLAG_BASE_ALPHA_MASK: u32 = 256u;
const FLAG_INVERT_MASK: u32 = 512u;
const FLAG_BUMPED: u32 = 1024u;
const FLAG_TWO_TEXTURES: u32 = 2048u;
const FLAG_BLEND_MODULATE: u32 = 8192u;
const FLAG_HALF_LAMBERT: u32 = 16384u;
const FLAG_FOUR_WAY_BUMPED: u32 = 32768u;

const MASK_TEXTURE: u32 = 1u;
const MASK_INVERSE_BASE_ALPHA: u32 = 2u;
const MASK_BASE_ALPHA: u32 = 3u;
const MASK_BUMP_ALPHA: u32 = 4u;
const MASK_PHONG: u32 = 5u;

// The editor has no cubemaps, so a reflection shows the light arriving from the way it
// looks, as bright as surroundings that reflect this share of it.
const SURROUNDINGS: f32 = 0.4;

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var face_texture: texture_2d<f32>;
@group(1) @binding(1) var face_sampler: sampler;
@group(1) @binding(2) var<uniform> material: Material;
// $bumpmap: normals, with the highlights' mask in alpha.
@group(1) @binding(3) var bump_texture: texture_2d<f32>;
// $phongexponenttexture for materials with $phong, $envmapmask for the others that
// shine, $texture2 for UnlitTwoTexture, which multiplies the base texture by it, and the
// second texture of a four-texture mix.
@group(1) @binding(4) var gloss_texture: texture_2d<f32>;
@group(1) @binding(5) var detail_texture: texture_2d<f32>;

// Texture coordinates moved by one of a material's transforms.
fn placed(uv: vec2<f32>, matrix: vec4<f32>, offset: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(dot(matrix.xy, uv), dot(matrix.zw, uv)) + offset;
}
// What says where a $selfillum material glows, $blendmodulatetexture, or the third texture
// of a four-texture mix.
@group(1) @binding(6) var glow_mask_texture: texture_2d<f32>;
@group(2) @binding(0) var<uniform> frame: Frame;
@group(2) @binding(1) var<storage, read> lights: array<Light>;
// The light grid's cells. x: where the cell's lights start in `indices`; y: how many
// there are, and above the low 16 bits how many of them, the first ones, are not baked
// into luxels; z: where the cell's table of parts starts in `indices`; w: the parts the
// cell is cut into along each axis, 0 while nobody has looked which lights reach its
// props. The table has two numbers for each part: where the lights that reach the props
// there start, and how many there are or NO_SIGHT.
@group(2) @binding(2) var<storage, read> cells: array<vec4<u32>>;
@group(2) @binding(3) var<storage, read> indices: array<u32>;
@group(2) @binding(4) var<storage, read> shadow_matrices: array<mat4x4<f32>>;
@group(2) @binding(5) var local_shadows: texture_depth_2d_array;
@group(2) @binding(6) var sun_shadows: texture_depth_2d_array;
@group(2) @binding(7) var sky_shadows: texture_depth_2d_array;
@group(2) @binding(8) var shadow_sampler: sampler_comparison;
@group(2) @binding(9) var cookies: texture_2d_array<f32>;
@group(2) @binding(11) var clamp_sampler: sampler;
@group(2) @binding(12) var<storage, read> sky_samples: array<vec4<f32>>;
@group(2) @binding(13) var atlas_shadows: texture_depth_2d_array;
@group(2) @binding(14) var luxel_light: texture_2d<f32>;
@group(2) @binding(15) var<storage, read> luxel_faces: array<LuxelFace>;
@group(2) @binding(16) var luxel_points: texture_2d<u32>;
// Where the patches of bounced light of each face sit in `bounce_light`, as
// `luxel_faces` tells for luxels.
@group(2) @binding(17) var<storage, read> patch_faces: array<LuxelFace>;
// The bounced light arriving at each patch of the faces with luxels.
@group(2) @binding(18) var bounce_light: texture_2d<f32>;
// The ambient cubes of bounced light, for models and displacements: six blocks along x,
// one for each side, +X, -X, +Y, -Y, +Z, -Z.
@group(2) @binding(19) var bounce_cubes: texture_3d<f32>;

struct FaceIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) highlight: f32,
    @location(4) alpha: vec2<f32>,
    @location(5) normal: vec3<f32>,
    @location(6) face: u32,
    // Above 0 on the untextured box of a point entity.
    @location(7) box_shade: f32,
    // How much of each of four textures is painted here.
    @location(8) weights: vec4<f32>,
};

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

struct LitOut {
    // Worked out the same way by the depth pre-pass, to the last bit.
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) highlight: f32,
    @location(3) alpha: vec2<f32>,
    @location(4) world: vec3<f32>,
    @location(5) normal: vec3<f32>,
    // 1 for models, 0 for brushes, and ENTITY_BOX for the boxes of point entities, which
    // are lit as brushes are but get no grid.
    @location(6) model: f32,
    @location(7) @interpolate(flat) face: u32,
    // Where the second texture of a material with two is read.
    @location(8) second_uv: vec2<f32>,
    @location(9) weights: vec4<f32>,
};

// What LitOut's model is for the box of a point entity: below the half that tells models
// from brushes, so it counts as a brush everywhere else.
const ENTITY_BOX: f32 = 0.25;

@vertex
fn vs_lit_face(input: FaceIn) -> LitOut {
    return placed_face(input);
}

// Faces with $seamless_scale. Nothing moves their textures, and masks keep to the texture
// axes of the face.
@vertex
fn vs_lit_face_seamless(input: FaceIn) -> LitOut {
    var out = placed_face(input);
    out.uv = input.uv;
    out.second_uv = seamless_weights(input.normal).xy;
    return out;
}

fn placed_face(input: FaceIn) -> LitOut {
    var out: LitOut;
    out.clip = view.view_proj * vec4<f32>(input.position, 1.0);
    out.uv = placed(input.uv, material.base_matrix, material.offsets.xy);
    out.second_uv = placed(input.uv, material.second_matrix, material.offsets.zw);
    out.tint = input.color;
    out.highlight = input.highlight;
    out.alpha = input.alpha;
    out.world = input.position;
    out.normal = input.normal;
    out.model = select(0.0, ENTITY_BOX, input.box_shade > 0.0);
    out.face = input.face;
    out.weights = input.weights;
    return out;
}

@vertex
fn vs_lit_model(input: ModelIn) -> LitOut {
    let uv = placed(input.uv, material.model_matrix, material.model_offset.xy);
    let model = mat4x4<f32>(input.column0, input.column1, input.column2, input.column3);
    let world = model * vec4<f32>(input.position, 1.0);
    var out: LitOut;
    out.clip = view.view_proj * world;
    out.uv = placed(uv, material.base_matrix, material.offsets.xy);
    out.second_uv = placed(input.uv, material.second_matrix, material.offsets.zw);
    out.tint = vec4<f32>(input.tint.rgb, 1.0);
    out.highlight = input.tint.a;
    out.alpha = material.alpha.xy;
    out.world = world.xyz;
    out.normal = (model * vec4<f32>(input.normal, 0.0)).xyz;
    out.model = 1.0;
    out.face = NO_FACE;
    out.weights = vec4<f32>(0.0);
    return out;
}

// The camera's depth pre-pass: where an opaque face or prop is, worked out exactly as
// the lit pass works it out, so that pass shades only the nearest surface of each pixel.
@vertex
fn vs_depth_face(@location(0) position: vec3<f32>) -> @invariant @builtin(position) vec4<f32> {
    return view.view_proj * vec4<f32>(position, 1.0);
}

struct DepthModelIn {
    @location(0) position: vec3<f32>,
    @location(3) column0: vec4<f32>,
    @location(4) column1: vec4<f32>,
    @location(5) column2: vec4<f32>,
    @location(6) column3: vec4<f32>,
};

@vertex
fn vs_depth_model(input: DepthModelIn) -> @invariant @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(input.column0, input.column1, input.column2, input.column3);
    let world = model * vec4<f32>(input.position, 1.0);
    return view.view_proj * world;
}

// The pre-pass writes depth alone.
@fragment
fn fs_depth() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0);
}

fn falloff(light: Light, distance: f32) -> f32 {
    let dist = max(distance, 1.0);
    let kind = u32(light.fade.w);
    if (kind == 0u) {
        if (light.fade.z > 0.0 && dist > light.fade.z) {
            return 0.0;
        }
        let capped = min(dist, light.falloff.w);
        let denominator = light.falloff.x + light.falloff.y * capped + light.falloff.z * capped * capped;
        var share = select(0.0, 1.0 / denominator, denominator > 0.0);
        if (light.fade.y > light.fade.x) {
            share = share * clamp((light.fade.y - dist) / (light.fade.y - light.fade.x), 0.0, 1.0);
        }
        return share;
    }
    if (kind == 1u) {
        let far = light.falloff.x;
        let fade = clamp((far - dist) / max(far * 0.4, 1.0), 0.0, 1.0);
        return min(100.0 / dist, 1.0) * fade;
    }
    if (kind == 2u) {
        let left = clamp(1.0 - dist / max(light.falloff.x, 1.0), 0.0, 1.0);
        return left * left;
    }
    return 1.0;
}

fn cone(light: Light, along: f32) -> f32 {
    let outer = light.direction.w;
    let inner = light.color.w;
    if (along <= outer) {
        return 0.0;
    }
    if (along >= inner || inner <= outer) {
        return 1.0;
    }
    let share = (along - outer) / (inner - outer);
    let focus = light.shadow.w;
    if (focus == 0.0 || focus == 1.0) {
        return share;
    }
    return pow(share, focus);
}

fn pcf(tex: texture_depth_2d_array, uv: vec2<f32>, layer: i32, depth: f32, step: f32) -> f32 {
    if (step <= 0.0) {
        return textureSampleCompareLevel(tex, shadow_sampler, uv, layer, depth);
    }
    var lit = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * step;
            lit = lit + textureSampleCompareLevel(tex, shadow_sampler, uv + offset, layer, depth);
        }
    }
    return lit / 9.0;
}

fn project(matrix_index: u32, world: vec3<f32>) -> vec4<f32> {
    let clip = shadow_matrices[matrix_index] * vec4<f32>(world, 1.0);
    if (clip.w <= 0.0) {
        return vec4<f32>(0.0, 0.0, 0.0, -1.0);
    }
    let ndc = clip.xyz / clip.w;
    if (abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0 || ndc.z < 0.0 || ndc.z > 1.0) {
        return vec4<f32>(0.0, 0.0, 0.0, -1.0);
    }
    return vec4<f32>(ndc.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5, 0.5), ndc.z, 1.0);
}

fn local_shadow(light: Light, world: vec3<f32>, normal: vec3<f32>, distance: f32) -> f32 {
    let first = i32(light.shadow.x);
    if (first < 0) {
        return 1.0;
    }
    let moved = world + normal * (light.extra.x * max(distance, 1.0));
    var face = 0;
    if (i32(light.shadow.y) == 6) {
        let away = moved - light.position.xyz;
        let size = abs(away);
        if (size.x >= size.y && size.x >= size.z) {
            face = select(1, 0, away.x > 0.0);
        } else if (size.y >= size.z) {
            face = select(3, 2, away.y > 0.0);
        } else {
            face = select(5, 4, away.z > 0.0);
        }
    }
    if (light.routing.y > 0.5) {
        return small_shadow(u32(first + face), moved);
    }
    let layer = first + face;
    let at = project(u32(layer), moved);
    if (at.w < 0.0) {
        return 1.0;
    }
    return pcf(local_shadows, at.xy, layer, at.z, frame.shadow.x * frame.shadow.z);
}

// One small shadow map of the atlas, read with the hardware's four-sample filter and kept
// half a pixel inside its tile.
fn small_shadow(tile: u32, world: vec3<f32>) -> f32 {
    let at = project(frame.atlas.w + tile, world);
    if (at.w < 0.0) {
        return 1.0;
    }
    let per_row = frame.atlas.y;
    let within = tile % frame.atlas.z;
    let corner = vec2<f32>(f32(within % per_row), f32(within / per_row));
    let edge = 0.5 / f32(frame.atlas.x);
    let inside = clamp(at.xy, vec2<f32>(edge), vec2<f32>(1.0 - edge));
    let uv = (corner + inside) / f32(per_row);
    return textureSampleCompareLevel(atlas_shadows, shadow_sampler, uv, i32(tile / frame.atlas.z), at.z);
}

fn in_skybox(world: vec3<f32>) -> bool {
    return frame.skybox_min.w > 0.5
        && all(world >= frame.skybox_min.xyz)
        && all(world <= frame.skybox_max.xyz);
}

// The sun's shadow, from the 3D skybox's own map inside the skybox.
fn sun_shadow(sun: u32, world: vec3<f32>, normal: vec3<f32>) -> f32 {
    var layer = sun;
    var offset = frame.sky_shadow.z;
    if (frame.skybox_min.w > 0.5) {
        layer = sun * 2u;
        if (in_skybox(world)) {
            layer = layer + 1u;
            offset = frame.skybox_max.w;
        }
    }
    let at = project(frame.options.z + layer, world + normal * offset);
    if (at.w < 0.0) {
        return 1.0;
    }
    return pcf(sun_shadows, at.xy, i32(layer), at.z, frame.shadow.y * frame.shadow.w);
}

// How much of the sky a surface sees; the 3D skybox, which is open to its sky, only goes
// by which way it faces.
fn sky_visibility(world: vec3<f32>, normal: vec3<f32>) -> f32 {
    let count = frame.options.y;
    if (count == 0u || in_skybox(world)) {
        return 0.5 + 0.5 * normal.z;
    }
    var seen = 0.0;
    for (var index = 0u; index < count; index = index + 1u) {
        let toward = sky_samples[index].xyz;
        let weight = dot(normal, toward);
        if (weight <= 0.0) {
            continue;
        }
        let at = project(frame.options.w + index, world + normal * frame.sky_shadow.w);
        var open = 1.0;
        if (at.w >= 0.0) {
            open = textureSampleCompareLevel(sky_shadows, shadow_sampler, at.xy, i32(index), at.z);
        }
        seen = seen + weight * open;
    }
    return seen * frame.sky_shadow.y;
}

// How a surface shines: whether it does, the way its reflection looks, how tight its
// highlights and its rim glow are, and whether it is lit with the engine's half Lambert
// term, as materials with $phong are.
struct Gloss {
    on: bool,
    wrap: bool,
    reflected: vec3<f32>,
    exponent: f32,
    rim_exponent: f32,
};

// The light a surface gets: what it scatters, its highlights and rim glow before their
// masks, the light arriving from the way its reflection looks, and the light that comes
// from everywhere.
struct Lit {
    diffuse: vec3<f32>,
    specular: vec3<f32>,
    rim: vec3<f32>,
    around: vec3<f32>,
    ambient: vec3<f32>,
};

fn no_gloss() -> Gloss {
    return Gloss(false, false, vec3<f32>(0.0), 1.0, 1.0);
}

fn no_light() -> Lit {
    return Lit(vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0), vec3<f32>(0.0));
}

// The share of a light a surface scatters by the cosine of the angle it arrives at: the
// engine's half Lambert term, squared, for materials with $phong.
fn scattered(facing: f32, gloss: Gloss) -> f32 {
    if (gloss.wrap) {
        let wrapped = clamp(facing * 0.5 + 0.5, 0.0, 1.0);
        return wrapped * wrapped;
    }
    return max(facing, 0.0);
}

// What light arriving from `toward` gives a surface, as SpecularAndRimTerms of the
// engine's shaders works out the highlights. `scatter` is the share it scatters.
fn received(arriving: vec3<f32>, toward: vec3<f32>, facing: f32, scatter: f32, gloss: Gloss) -> Lit {
    var out = no_light();
    out.diffuse = arriving * scatter;
    if (gloss.on) {
        let mirrored = max(dot(gloss.reflected, toward), 0.0);
        let lit = arriving * max(facing, 0.0);
        out.specular = lit * pow(mirrored, gloss.exponent);
        out.rim = lit * pow(mirrored, gloss.rim_exponent);
        out.around = arriving * mirrored;
    }
    return out;
}

// A dynamic light lights brushes the way the engine's dlights do, as strongly as its
// distance gives on every surface facing it, and models with the usual angle.
fn shine(light: Light, world: vec3<f32>, normal: vec3<f32>, model: bool) -> vec3<f32> {
    return shine_all(light, world, normal, model, no_gloss()).diffuse;
}

// Everything one light gives a surface.
fn shine_all(light: Light, world: vec3<f32>, normal: vec3<f32>, model: bool, gloss: Gloss) -> Lit {
    let receivers = u32(light.routing.x);
    if ((receivers == 1u && model) || (receivers == 2u && !model)) {
        return no_light();
    }
    let kind = u32(light.position.w);
    if (kind == 2u) {
        let toward = -light.direction.xyz;
        let facing = dot(normal, toward);
        let scatter = scattered(facing, gloss);
        if (scatter <= 0.0 && (!gloss.on || dot(gloss.reflected, toward) <= 0.0)) {
            return no_light();
        }
        var shadow = 1.0;
        if (light.shadow.x >= 0.0) {
            shadow = sun_shadow(u32(light.shadow.x), world, normal);
        }
        return received(light.color.rgb * shadow, toward, facing, scatter, gloss);
    }
    let offset = light.position.xyz - world;
    let distance = length(offset);
    let toward = offset / max(distance, 0.0001);
    let along = dot(-toward, light.direction.xyz);
    var shape = vec3<f32>(1.0);
    if (kind == 1u) {
        shape = vec3<f32>(cone(light, along));
    } else if (kind == 4u) {
        shape = vec3<f32>(max(along, 0.0));
    } else if (kind == 3u) {
        let at = project(u32(light.extra.z), world);
        if (at.w < 0.0) {
            return no_light();
        }
        let cookie = i32(light.shadow.z);
        if (cookie >= 0) {
            shape = textureSampleLevel(cookies, clamp_sampler, at.xy, cookie, 0.0).rgb;
        }
    }
    let strength = shape * falloff(light, distance);
    if (all(strength <= vec3<f32>(0.0))) {
        return no_light();
    }
    let facing = dot(normal, toward);
    var scatter = scattered(facing, gloss);
    if (u32(light.fade.w) == 2u && !model) {
        scatter = select(0.0, 1.0, facing > 0.0);
    }
    let bounce = frame.fill.w * light.extra.y;
    if (scatter <= 0.0 && bounce <= 0.0 && (!gloss.on || dot(gloss.reflected, toward) <= 0.0)) {
        return no_light();
    }
    let shadow = local_shadow(light, world, normal, distance);
    return received(light.color.rgb * strength * shadow, toward, facing, scatter + bounce, gloss);
}

fn cell_index(world: vec3<f32>) -> u32 {
    let size = vec3<i32>(frame.grid_size.xyz);
    let at = vec3<i32>(floor((world - frame.grid_origin.xyz) / frame.grid_origin.w));
    let cell = clamp(at, vec3<i32>(0), size - vec3<i32>(1));
    return u32(cell.x + size.x * (cell.y + size.y * cell.z));
}

fn add_light(total: Lit, more: Lit) -> Lit {
    return Lit(
        total.diffuse + more.diffuse,
        total.specular + more.specular,
        total.rim + more.rim,
        total.around + more.around,
        total.ambient,
    );
}

// Adds up the light reaching a point. A face that takes its light from its luxels only
// adds the fill light and the lights that are not baked into them. A prop adds up the
// lights that reach the props in its part of the cell, once a search has found them.
fn gather(world: vec3<f32>, normal: vec3<f32>, model: bool, lightmapped: bool, gloss: Gloss) -> Lit {
    var ambient = frame.fill.rgb;
    if (!lightmapped && any(frame.sky_light.rgb > vec3<f32>(0.0))) {
        ambient = ambient + frame.sky_light.rgb * sky_visibility(world, normal);
    }
    var total = Lit(ambient, vec3<f32>(0.0), vec3<f32>(0.0), ambient, ambient);
    let everywhere = frame.grid_size.w;
    for (var index = 0u; index < everywhere; index = index + 1u) {
        let light = lights[index];
        if (lightmapped && light.routing.z > 0.5) {
            continue;
        }
        total = add_light(total, shine_all(light, world, normal, model, gloss));
    }
    let cell = cells[cell_index(world)];
    var first = cell.x;
    var count = select(cell.y & 0xffffu, cell.y >> 16u, lightmapped);
    if (model && cell.w != 0u) {
        let parts = f32(cell.w);
        let place = (world - frame.grid_origin.xyz) / frame.grid_origin.w;
        let corner = clamp(floor(place), vec3<f32>(0.0), vec3<f32>(frame.grid_size.xyz) - vec3<f32>(1.0));
        let part = vec3<u32>(clamp((place - corner) * parts, vec3<f32>(0.0), vec3<f32>(parts - 1.0)));
        let slot = cell.z + 2u * (part.x + cell.w * (part.y + cell.w * part.z));
        let reaching = indices[slot + 1u];
        if (reaching != NO_SIGHT) {
            first = indices[slot];
            count = reaching;
        }
    }
    for (var index = 0u; index < count; index = index + 1u) {
        total = add_light(total, shine_all(lights[indices[first + index]], world, normal, model, gloss));
    }
    return total;
}

// A direction given from a surface, z along its normal and x and y along its texture's
// coordinates, turned into the world. The surface's tangents are worked out from how its
// place and its texture coordinates change across the screen: models carry no tangents
// of their own here. The screen counts its rows downwards, so on a surface that faces the
// camera these changes turn the other way round than its normal, and the tangents with them.
fn tilted(normal: vec3<f32>, tilt: vec3<f32>, world_x: vec3<f32>, world_y: vec3<f32>, uv_x: vec2<f32>, uv_y: vec2<f32>) -> vec3<f32> {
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

// The engine's Fresnel term with three ranges: how much of a highlight shows by the
// angle the surface is seen at.
fn fresnel_ranges(facing: f32) -> f32 {
    let grazing = clamp(1.0 - facing, 0.0, 1.0);
    let past = grazing * grazing - 0.5;
    return material.fresnel.y + select(material.fresnel.x, material.fresnel.z, past >= 0.0) * past;
}

// Where a material's reflections show, from 0 to 1 for each colour.
fn reflection_mask(base_alpha: f32, bump_alpha: f32, highlight_mask: f32, gloss_texel: vec4<f32>) -> vec3<f32> {
    let source = u32(material.alpha.w);
    var mask = vec3<f32>(1.0);
    if (source == MASK_TEXTURE) {
        mask = gloss_texel.rgb;
    } else if (source == MASK_INVERSE_BASE_ALPHA) {
        mask = vec3<f32>(1.0 - base_alpha);
    } else if (source == MASK_BASE_ALPHA) {
        mask = vec3<f32>(base_alpha);
    } else if (source == MASK_BUMP_ALPHA) {
        mask = vec3<f32>(bump_alpha);
    } else if (source == MASK_PHONG) {
        mask = vec3<f32>(highlight_mask);
    }
    if ((u32(material.alpha.z) & FLAG_INVERT_MASK) != 0u) {
        mask = vec3<f32>(1.0) - mask;
    }
    return mask;
}

// The highlights and reflections a material adds to a surface's colour, as the engine's
// skin, VertexLitGeneric and LightmappedGeneric pixel shaders add them. `facing` is the cosine of the angle
// the surface is seen at.
fn glossed(lit: Lit, base: vec4<f32>, bump_alpha: f32, gloss_texel: vec4<f32>, normal: vec3<f32>, facing: f32) -> vec3<f32> {
    let flags = u32(material.alpha.z);
    let ranges = fresnel_ranges(facing);
    let highlight_mask = select(bump_alpha, base.a, (flags & FLAG_BASE_ALPHA_MASK) != 0u);
    var added = vec3<f32>(0.0);
    if ((flags & FLAG_PHONG) != 0u) {
        var specular = lit.specular * (highlight_mask * ranges * material.phong.y);
        if ((flags & FLAG_RIM) != 0u) {
            let grazing = clamp(1.0 - facing, 0.0, 1.0);
            let edge = mix(1.0, gloss_texel.a, material.fresnel.w) * grazing * grazing * grazing * grazing;
            specular = max(specular, lit.rim * edge);
            specular = specular + lit.ambient * material.phong.w * clamp(edge * normal.z, 0.0, 1.0);
        }
        var tint = material.phong_tint.rgb;
        if ((flags & FLAG_ALBEDO_TINT) != 0u) {
            tint = mix(vec3<f32>(1.0), base.rgb, gloss_texel.g);
        }
        added = specular * tint;
    }
    if ((flags & FLAG_REFLECTS) != 0u) {
        let mask = reflection_mask(base.a, bump_alpha, highlight_mask, gloss_texel);
        var reflection = lit.around * SURROUNDINGS * mix(1.0, ranges, material.phong_tint.w) * mask * material.reflection_tint.rgb;
        reflection = mix(reflection, reflection * reflection, material.reflection_look.x);
        let grey = vec3<f32>(dot(reflection, vec3<f32>(0.299, 0.587, 0.114)));
        let grazing = clamp(1.0 - facing, 0.0, 1.0);
        let straight_on = material.reflection_look.z;
        let shown = pow(grazing, 5.0) * (1.0 - straight_on) + straight_on;
        added = added + mix(grey, reflection, material.reflection_look.y) * shown;
    }
    return added;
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

// How much of a blend's second texture shows where a displacement's blend is `share`,
// as $blendmodulatetexture shapes the edge: its green is where the second texture takes
// over, its red how soft the edge is. Never quite 0, which would read as an opaque face.
fn blend_edge(share: f32, modulate: vec4<f32>) -> f32 {
    let low = clamp(modulate.g - modulate.r, 0.0, 1.0);
    let high = max(clamp(modulate.g + modulate.r, 0.0, 1.0), low + 0.001);
    return max(smoothstep(low, high, share), 0.00001);
}

// The light baked into a face's luxels at a point on it, filtered between the four
// nearest luxels as the engine filters lightmaps; w is 0 when the face shows none.
fn baked(face: u32, world: vec3<f32>) -> vec4<f32> {
    if (frame.luxels.z == 0u || face >= arrayLength(&luxel_faces)) {
        return vec4<f32>(0.0);
    }
    let entry = luxel_faces[face];
    if (entry.normal.w < 0.5) {
        return vec4<f32>(0.0);
    }
    var texel = vec2<f32>(dot(world, entry.s.xyz) + entry.s.w, dot(world, entry.t.xyz) + entry.t.w);
    if ((frame.options.x & 8u) != 0u) {
        texel = floor(texel) + 0.5;
    }
    let uv = texel / vec2<f32>(textureDimensions(luxel_light));
    return vec4<f32>(textureSampleLevel(luxel_light, clamp_sampler, uv, 0.0).rgb, 1.0);
}

// One side of the ambient cubes at a point, filtered between the eight nearest.
fn cube_side(side: u32, world: vec3<f32>) -> vec3<f32> {
    let size = vec3<f32>(frame.bounce_size.xyz);
    let cell = clamp((world - frame.bounce_origin.xyz) / frame.bounce_origin.w, vec3<f32>(0.5), size - vec3<f32>(0.5));
    let at = vec3<f32>((cell.x + f32(side) * size.x) / (size.x * 6.0), cell.y / size.y, cell.z / size.z);
    return textureSampleLevel(bounce_cubes, clamp_sampler, at, 0.0).rgb;
}

// Light bounced off other surfaces reaching a point: from the face's patches when it has
// them, else from the ambient cubes by the way the surface faces, as the game lights
// models from VRAD's ambient cubes.
fn bounced_light(face: u32, world: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    if (frame.bounce_size.w == 0u) {
        return vec3<f32>(0.0);
    }
    if (face < arrayLength(&patch_faces)) {
        let entry = patch_faces[face];
        if (entry.normal.w > 0.5) {
            let texel = vec2<f32>(dot(world, entry.s.xyz) + entry.s.w, dot(world, entry.t.xyz) + entry.t.w);
            let uv = texel / vec2<f32>(textureDimensions(bounce_light));
            return textureSampleLevel(bounce_light, clamp_sampler, uv, 0.0).rgb;
        }
    }
    let squared = normal * normal;
    let x = cube_side(select(1u, 0u, normal.x >= 0.0), world);
    let y = cube_side(select(3u, 2u, normal.y >= 0.0), world);
    let z = cube_side(select(5u, 4u, normal.z >= 0.0), world);
    return x * squared.x + y * squared.y + z * squared.z;
}

fn fogged(color: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let most = frame.fog_color.w;
    if (most <= 0.0) {
        return color;
    }
    let offset = world - frame.eye.xyz;
    let distance = length(offset);
    let amount = clamp((distance - frame.fog_range.x) / max(frame.fog_range.y - frame.fog_range.x, 1.0), 0.0, 1.0) * most;
    var tint = frame.fog_color.rgb;
    if (frame.fog_color2.w > 0.5) {
        let blend = dot(offset / max(distance, 0.0001), frame.fog_dir.xyz) * 0.5 + 0.5;
        tint = mix(frame.fog_color2.rgb, frame.fog_color.rgb, blend);
    }
    return mix(color, tint, amount);
}

fn tonemap(color: vec3<f32>) -> vec3<f32> {
    return toned(max(color * frame.eye.w, vec3<f32>(0.0)), (frame.options.x & 1u) != 0u);
}

@fragment
fn fs_lit(input: LitOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let first_texel = textureSample(face_texture, face_sampler, input.uv);
    let second_texel = textureSample(gloss_texture, face_sampler, input.second_uv);
    let bump_texel = textureSample(bump_texture, face_sampler, input.uv);
    let two_textures = (u32(material.alpha.z) & FLAG_TWO_TEXTURES) != 0u;
    let picture = plain_picture(select(first_texel, first_texel * second_texel, two_textures));
    return lit_color(input, front, picture, bump_texel);
}

// Faces with $seamless_scale. The normal map is laid on like the texture and then tilts the
// surface along the texture axes of the face, as in the game.
@fragment
fn fs_lit_seamless(input: LitOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let place = seamless_place(input.world);
    let weights = unpacked_weights(input.second_uv);
    let texel = seamless(face_texture, place, weights, vec2<f32>(1.0));
    let bump_texel = seamless(bump_texture, place, weights, vec2<f32>(1.0));
    return lit_color(input, front, plain_picture(texel), bump_texel);
}

// Faces whose material mixes four textures by the weights painted on a displacement.
@fragment
fn fs_lit_four_way(input: LitOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let first = textureSample(face_texture, face_sampler, input.uv);
    let second = textureSample(gloss_texture, face_sampler, input.uv * material.four_way[4].xy);
    let third = textureSample(glow_mask_texture, face_sampler, input.uv * material.four_way[4].zw);
    let fourth = textureSample(fourth_layer, face_sampler, input.uv * material.four_way[3].zw);
    let picture = four_way(first, second, third, fourth, input.weights);
    let first_bump = textureSample(bump_texture, face_sampler, input.uv);
    let second_bump = textureSample(second_bump_texture, face_sampler, input.uv * material.four_way[4].xy).xyz;
    return lit_color(input, front, four_way_bumped(picture, first_bump.xyz, second_bump), first_bump);
}

// Faces with both. The game reads the second normal map at one place alone then.
@fragment
fn fs_lit_four_way_seamless(input: LitOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let place = seamless_place(input.world);
    let weights = unpacked_weights(input.second_uv);
    let first = seamless(face_texture, place, weights, vec2<f32>(1.0));
    let second = seamless(gloss_texture, place, weights, material.four_way[4].xy);
    let third = seamless(glow_mask_texture, place, weights, material.four_way[4].zw);
    let fourth = seamless(fourth_layer, place, weights, material.four_way[3].zw);
    let picture = four_way(first, second, third, fourth, input.weights);
    let first_bump = seamless(bump_texture, place, weights, vec2<f32>(1.0));
    let second_bump = textureSampleLevel(second_bump_texture, face_sampler, vec2<f32>(0.0), 0.0).xyz;
    return lit_color(input, front, four_way_bumped(picture, first_bump.xyz, second_bump), first_bump);
}

// A four-texture mix with the shape its normal maps give it, when it has any.
fn four_way_bumped(mixed: Picture, first: vec3<f32>, second: vec3<f32>) -> Picture {
    var picture = mixed;
    if ((u32(material.alpha.z) & FLAG_FOUR_WAY_BUMPED) != 0u) {
        picture.bumped = true;
        picture.tilt = four_way_tilt(first, second, picture.shares);
    }
    return picture;
}

// The colour of a face or a prop that shows `picture`, with the light on it. `bump_texel`
// is what its normal map holds there.
fn lit_color(input: LitOut, front: bool, picture: Picture, bump_texel: vec4<f32>) -> vec4<f32> {
    let pattern = textureSample(detail_texture, face_sampler, input.uv * material.detail.xy);
    let glow_mask = textureSample(glow_mask_texture, face_sampler, input.uv);
    let texel = detailed(picture.color, pattern, picture.detail);
    let gloss_texel = textureSample(gloss_texture, face_sampler, input.uv);
    let world_x = dpdx(input.world);
    let world_y = dpdy(input.world);
    let uv_x = dpdx(input.uv);
    let uv_y = dpdy(input.uv);
    if (input.alpha.x > 0.0 && texel.a < input.alpha.x) {
        discard;
    }
    var albedo = texel.rgb * material.pulse.rgb;
    if (input.model > 0.5) {
        albedo = mix(albedo, albedo * material.color.rgb, select(1.0, texel.a, material.color.w > 0.5));
    }
    let base = albedo * input.tint.rgb;
    let flags = u32(material.alpha.z);
    var color = base;
    if ((flags & FLAG_UNLIT) == 0u) {
        var normal = normalize(input.normal);
        if (!front) {
            normal = -normal;
        }
        let glow_facing = dot(normal, normalize(frame.eye.xyz - input.world));
        let shiny = (flags & (FLAG_PHONG | FLAG_REFLECTS)) != 0u;
        var gloss = no_gloss();
        gloss.wrap = (flags & (FLAG_PHONG | FLAG_HALF_LAMBERT)) != 0u;
        var facing = 1.0;
        if (shiny) {
            if ((flags & FLAG_BUMPED) != 0u && (flags & FLAG_BASE_ALPHA_MASK) == 0u) {
                normal = normalize(tilted(normal, bump_texel.xyz * 2.0 - 1.0, world_x, world_y, uv_x, uv_y));
            }
            let toward_eye = normalize(frame.eye.xyz - input.world);
            facing = dot(normal, toward_eye);
            gloss.on = true;
            gloss.reflected = 2.0 * normal * facing - toward_eye;
            gloss.exponent = select(1.0 + 149.0 * gloss_texel.r, material.phong.x, material.phong.x >= 0.0);
            gloss.rim_exponent = material.phong.z;
        }
        if (picture.bumped) {
            normal = tilted(normal, picture.tilt, world_x, world_y, uv_x, uv_y);
        }
        let lightmap = baked(input.face, input.world);
        var lit = gather(input.world, normal, input.model > 0.5, lightmap.w > 0.5, gloss);
        let bounced = bounced_light(select(NO_FACE, input.face, input.model < 0.5), input.world, normalize(normal));
        lit.around = lit.around + lightmap.rgb + bounced;
        color = base * (lit.diffuse + lightmap.rgb + bounced);
        if ((flags & FLAG_SELF_ILLUM) != 0u && (frame.options.x & 2u) != 0u) {
            let glow = glow_amount(texel.a, glow_mask, glow_facing);
            color = glowing(color, base * material.self_illum.rgb * glow.w, glow.rgb);
        }
        color = color + detail_glow(pattern, picture.detail);
        if ((flags & FLAG_EMISSIVE) != 0u && (frame.options.x & 4u) != 0u) {
            color = max(color, base * material.emissive.rgb);
        }
        if (shiny) {
            color = color + glossed(lit, vec4<f32>(base, texel.a), bump_texel.a, gloss_texel, normal, facing);
        }
        color = tonemap(color);
    }
    if (input.alpha.y < 0.0) {
        color = fogged(color, input.world) - fogged(vec3<f32>(0.0), input.world);
    } else {
        color = fogged(color, input.world);
    }
    color = mix(color, vec3<f32>(1.0, 0.0, 0.0), input.highlight);
    if (input.model < ENTITY_BOX * 0.5 && !in_skybox(input.world)) {
        color = gridded(color, input.world, input.normal, abs(world_x) + abs(world_y), frame.face_grid.xyz);
    }
    var alpha = input.alpha;
    if ((flags & FLAG_BLEND_MODULATE) != 0u) {
        alpha.y = blend_edge(alpha.y, glow_mask);
    }
    let shown = premultiplied(color, texel.a, alpha);
    return select(shown, shown * material.pulse.w, alpha.y != 0.0);
}

// Colour multiplied by opacity, with alpha the share of what is behind that is hidden:
// none for added materials. alpha.x is the alpha-test reference (0 for none, below 0 when
// the texture's alpha is ignored); alpha.y the opacity (0 for opaque, below 0 for added).
fn premultiplied(rgb: vec3<f32>, coverage: f32, alpha: vec2<f32>) -> vec4<f32> {
    let texture_alpha = select(coverage, 1.0, alpha.x < 0.0);
    let opacity = select(1.0, texture_alpha * abs(alpha.y), alpha.y != 0.0);
    return vec4<f32>(rgb * opacity, select(opacity, 0.0, alpha.y < 0.0));
}

@vertex
fn vs_shadow_solid(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return view.view_proj * vec4<f32>(position, 1.0);
}

// A triangle covering a whole small shadow map at the far plane, to clear it.
@vertex
fn vs_shadow_clear(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 1.0, 1.0);
}

// A triangle covering the whole luxel atlas.
@vertex
fn vs_bake_all(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

// One face's luxels, a corner of the strip at a time; `rect` holds the left, top, right
// and bottom of them in clip space.
@vertex
fn vs_bake_rect(@builtin(vertex_index) index: u32, @location(0) rect: vec4<f32>) -> @builtin(position) vec4<f32> {
    let x = select(rect.x, rect.z, (index & 1u) != 0u);
    let y = select(rect.y, rect.w, (index & 2u) != 0u);
    return vec4<f32>(x, y, 0.0, 1.0);
}

// The point a luxel of the atlas lights, and its face's normal in w of the second; the
// normal is zero for texels no face uses.
fn luxel_point(position: vec4<f32>) -> array<vec3<f32>, 2> {
    let data = textureLoad(luxel_points, vec2<i32>(position.xy), 0);
    if (data.w == 0u) {
        return array<vec3<f32>, 2>(vec3<f32>(0.0), vec3<f32>(0.0));
    }
    return array<vec3<f32>, 2>(bitcast<vec3<f32>>(data.xyz), luxel_faces[data.w - 1u].normal.xyz);
}

// Bakes sky light and sunlight into every luxel, starting a bake afresh.
@fragment
fn fs_bake_sky(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let point = luxel_point(position);
    let world = point[0];
    let normal = point[1];
    if (all(normal == vec3<f32>(0.0))) {
        return vec4<f32>(0.0);
    }
    var total = vec3<f32>(0.0);
    if (any(frame.sky_light.rgb > vec3<f32>(0.0))) {
        total = total + frame.sky_light.rgb * sky_visibility(world, normal);
    }
    let everywhere = frame.grid_size.w;
    for (var index = 0u; index < everywhere; index = index + 1u) {
        let light = lights[index];
        if (u32(light.position.w) == 2u && light.routing.z > 0.5) {
            total = total + shine(light, world, normal, false);
        }
    }
    return vec4<f32>(total, 1.0);
}

// Adds this frame's batch of lights to the luxels of the faces they reach.
@fragment
fn fs_bake_lights(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let point = luxel_point(position);
    let world = point[0];
    let normal = point[1];
    if (all(normal == vec3<f32>(0.0))) {
        return vec4<f32>(0.0);
    }
    var total = vec3<f32>(0.0);
    for (var index = 0u; index < frame.luxels.y; index = index + 1u) {
        total = total + shine(lights[frame.luxels.x + index], world, normal, false);
    }
    return vec4<f32>(total, 0.0);
}

struct PatchOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) @interpolate(flat) face: u32,
};

// One patch of bounced light as a point on its own texel of the direct light target,
// at `place` in clip space.
@vertex
fn vs_patch(
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) place: vec2<f32>,
    @location(3) face: u32,
) -> PatchOut {
    var out: PatchOut;
    out.world = world;
    out.normal = normal;
    out.face = face;
    out.clip = vec4<f32>(place, 0.0, 1.0);
    return out;
}

// The light arriving straight from the sky and the lights at a patch of bounced light:
// its face's baked luxels and the lights not baked into them when the face shows
// luxels, as the face itself is lit, or else every light.
@fragment
fn fs_patch_direct(input: PatchOut) -> @location(0) vec4<f32> {
    let lightmap = baked(input.face, input.world);
    let lit = gather(input.world, normalize(input.normal), false, lightmap.w > 0.5, no_gloss());
    return vec4<f32>(max(lit.diffuse - frame.fill.rgb, vec3<f32>(0.0)) + lightmap.rgb, 1.0);
}

struct ShadowOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
};

@vertex
fn vs_shadow_face(input: FaceIn) -> ShadowOut {
    var out: ShadowOut;
    out.clip = view.view_proj * vec4<f32>(input.position, 1.0);
    out.uv = placed(input.uv, material.base_matrix, material.offsets.xy);
    out.alpha = input.alpha.x;
    return out;
}

@vertex
fn vs_shadow_model(input: ModelIn) -> ShadowOut {
    let uv = placed(input.uv, material.model_matrix, material.model_offset.xy);
    let model = mat4x4<f32>(input.column0, input.column1, input.column2, input.column3);
    var out: ShadowOut;
    out.clip = view.view_proj * (model * vec4<f32>(input.position, 1.0));
    out.uv = placed(uv, material.base_matrix, material.offsets.xy);
    out.alpha = material.alpha.x;
    return out;
}

// A depth of a sky cut: for casters, the sky light comes in through, which they do not
// block when nearer the light; for the sky passes, the previous pass's sky faces.
@group(2) @binding(20) var sky_cut: texture_depth_2d;

// Whether a caster lies nearer the light than the farthest sky face in its texel, so
// light that came in through that sky passes it.
fn behind_sky(position: vec4<f32>) -> bool {
    return position.z < textureLoad(sky_cut, vec2<i32>(position.xy), 0);
}

// Sky faces past where light enters through the sky.
@fragment
fn fs_sky_beyond(@builtin(position) position: vec4<f32>) {
    if (position.z <= textureLoad(sky_cut, vec2<i32>(position.xy), 0)) {
        discard;
    }
}

// Sky faces before where light would leave through the sky again.
@fragment
fn fs_sky_before(@builtin(position) position: vec4<f32>) {
    if (position.z >= textureLoad(sky_cut, vec2<i32>(position.xy), 0)) {
        discard;
    }
}

@fragment
fn fs_shadow_cut_solid(@builtin(position) position: vec4<f32>) {
    if (behind_sky(position)) {
        discard;
    }
}

@fragment
fn fs_shadow_cut(input: ShadowOut) {
    if (behind_sky(input.clip)) {
        discard;
    }
    let coverage = textureSample(face_texture, face_sampler, input.uv).a;
    if (input.alpha > 0.0 && coverage < input.alpha) {
        discard;
    }
}

@fragment
fn fs_shadow(input: ShadowOut) {
    let coverage = textureSample(face_texture, face_sampler, input.uv).a;
    if (input.alpha > 0.0 && coverage < input.alpha) {
        discard;
    }
}

struct GlowIn {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) shape: vec3<f32>,
};

struct GlowOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) shape: vec3<f32>,
};

@vertex
fn vs_glow(input: GlowIn) -> GlowOut {
    var out: GlowOut;
    out.clip = view.view_proj * vec4<f32>(input.position, 1.0);
    out.color = input.color;
    out.shape = input.shape;
    return out;
}

// shape.z is 0 for a round glow, where xy runs from -1 to 1 across it, and 1 for a beam,
// where x runs across it from -1 to 1 and y along it from 0 to 1.
@fragment
fn fs_glow(input: GlowOut) -> @location(0) vec4<f32> {
    var strength = 0.0;
    if (input.shape.z < 0.5) {
        let left = max(1.0 - dot(input.shape.xy, input.shape.xy), 0.0);
        strength = left * left;
    } else {
        let across = max(1.0 - abs(input.shape.x), 0.0);
        strength = across * across * (1.0 - clamp(input.shape.y, 0.0, 1.0));
    }
    return vec4<f32>(input.color.rgb * input.color.a * strength, 0.0);
}
