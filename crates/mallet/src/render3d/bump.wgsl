// Tangent-space normal maps shared by the camera views.
@group(1) @binding(3) var bump_texture: texture_2d<f32>;
const FLAG_GLOSS_BUMP: u32 = 131072u;
const FLAG_BUMPED: u32 = 1024u;
const FLAG_FOUR_WAY_BUMPED: u32 = 32768u;
const FLAG_SSBUMP: u32 = 65536u;

const BUMP_BASIS: mat3x3<f32> = mat3x3<f32>(
    vec3<f32>(0.81649658, 0.0, 0.57735026),
    vec3<f32>(-0.40824829, 0.70710677, 0.57735026),
    vec3<f32>(-0.40824829, -0.70710677, 0.57735026),
);

struct Bump {
    normal: vec3<f32>,
    diffuse: bool,
    occlusion: f32,
    self_shadowed: bool,
};

fn unit_or_flat(value: vec3<f32>) -> vec3<f32> {
    let squared = dot(value, value);
    return select(vec3<f32>(0.0, 0.0, 1.0), value * inverseSqrt(max(squared, 1e-8)), squared > 1e-8);
}

// An orthonormal frame follows increasing U and V even on mirrored or stretched faces.
fn surface_bump(surface: vec3<f32>, world: vec3<f32>, uv: vec2<f32>, picture: Picture, texel: vec3<f32>) -> Bump {
    let normal = unit_or_flat(surface);
    let dx = dpdx(world);
    let dy = dpdy(world);
    let du = dpdx(uv);
    let dv = dpdy(uv);
    let flags = u32(material.alpha.z);
    let diffuse = picture.bumped || (flags & FLAG_BUMPED) != 0u;
    let flat = Bump(normal, false, 1.0, false);
    if (!diffuse && (flags & FLAG_GLOSS_BUMP) == 0u) {
        return flat;
    }
    let determinant = du.x * dv.y - du.y * dv.x;
    let across = (dx * dv.y - dy * du.y) * sign(determinant);
    let along = (dy * du.x - dx * dv.x) * sign(determinant);
    let projected = across - normal * dot(across, normal);
    let perpendicular = cross(normal, projected);
    let handedness = sign(dot(perpendicular, along));
    if (handedness == 0.0 || dot(projected, projected) < 1e-20) {
        return flat;
    }
    var tilt = select(texel * 2.0 - 1.0, picture.tilt, picture.bumped);
    var occlusion = 1.0;
    let self_shadowed = (flags & FLAG_SSBUMP) != 0u;
    if (self_shadowed) {
        tilt = BUMP_BASIS * texel;
        occlusion = clamp(tilt.z, 0.0, 1.0);
    }
    let tangent = normalize(projected);
    let bitangent = cross(normal, tangent) * handedness;
    return Bump(mat3x3<f32>(tangent, bitangent, normal) * unit_or_flat(tilt), diffuse, occlusion, self_shadowed);
}
