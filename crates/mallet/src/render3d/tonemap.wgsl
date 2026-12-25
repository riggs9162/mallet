
// How light that has been scaled by the exposure shows on screen: cut off at full
// brightness as the game does, or eased into it by a filmic curve. This file is added to the
// end of lit.wgsl and emissive.wgsl.
fn toned(exposed: vec3<f32>, filmic: bool) -> vec3<f32> {
    if (filmic) {
        let curve = (exposed * (2.51 * exposed + 0.03)) / (exposed * (2.43 * exposed + 0.59) + 0.14);
        return clamp(curve, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return clamp(exposed, vec3<f32>(0.0), vec3<f32>(1.0));
}
