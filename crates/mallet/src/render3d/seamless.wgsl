// Materials with `$seamless_scale`: their textures are laid on from the three axes of the
// map instead of along the texture axes of a face, so that they run on around every edge.
// This follows GetBaseTextureAndNormal of the Source SDK's common_lightmappedgeneric_fxc.h
// and the vertex shader lightmappedgeneric_vs20, as they are compiled for PCs. This file is
// added to the end of render3d.wgsl and lit.wgsl, which declare `material` and
// `face_sampler`. Only the entry points of these materials reach it.

// How much of each axis's picture shows on a surface facing `normal`; they add up to 1. The
// game works this out at the corners of each triangle and fades between them.
fn seamless_weights(normal: vec3<f32>) -> vec3<f32> {
    let facing = normalize(normal);
    return facing * facing;
}

// Where the pictures are read at a point of the map.
fn seamless_place(world: vec3<f32>) -> vec3<f32> {
    return world * material.model_offset.z;
}

// A texture as it shows at `place`, repeated `scale` times as often.
fn seamless(picture: texture_2d<f32>, place: vec3<f32>, weights: vec3<f32>, scale: vec2<f32>) -> vec4<f32> {
    return weights.x * textureSample(picture, face_sampler, place.zy * scale)
        + weights.y * textureSample(picture, face_sampler, place.xz * scale)
        + weights.z * textureSample(picture, face_sampler, place.xy * scale);
}

// The weights from the two that a vertex shader passes on in `second_uv`, which these
// materials have no other use for.
fn unpacked_weights(first_two: vec2<f32>) -> vec3<f32> {
    return vec3<f32>(first_two, 1.0 - first_two.x - first_two.y);
}
