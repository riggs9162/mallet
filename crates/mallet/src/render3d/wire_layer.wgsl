// Lays a 2D view's image of prop model wireframes over the view.

@group(0) @binding(0) var wire_layer: texture_2d<f32>;

// One triangle that covers the whole viewport.
@vertex
fn vs_layer(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// The image's pixel where a wireframe was drawn, and nothing where none was.
@fragment
fn fs_layer(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let color = textureLoad(wire_layer, vec2<i32>(position.xy), 0);
    if (color.a < 0.5) {
        discard;
    }
    return color;
}
