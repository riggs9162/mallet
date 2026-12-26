//! Water surfaces in the 3D views, drawn as the game draws them. The view is drawn without
//! its water first; its colour and depth are copied, the world is drawn once more as the
//! nearest surface mirrors it, and `water.wgsl` makes the surfaces out of the three. A view
//! without water in it does none of this.
//!
//! The engine draws its refraction picture from the underside of the world alone. The copy
//! of the view serves for that, as whatever is seen through a surface lies under it.

use std::ops::Range;

use eframe::wgpu;
use glam::{DMat4, DVec3, DVec4, Mat4, Vec3, Vec4};
use mallet_content::Water;

use super::{
    box_visible, face_buffer_layout, frustum_planes, pipeline, FaceMesh, GpuTexture, Renderer3D, ViewStyle, COLOR_FORMAT,
    DEPTH_FORMAT, TRANSLUCENT_BIAS,
};
use crate::config::WaterReflections;

/// The longest side of the mirrored picture, in pixels, as the game's is.
const REFLECTION_SIDE: u32 = 1024;
/// How far under a surface the mirrored world is still drawn, so no gap shows at the shore.
const REFLECTION_SPREAD: f64 = 2.0;
/// How much a face has to point up to be the surface of its water.
const SURFACE_SLOPE: f64 = 0.7;
/// The distances cheap water takes over between on a map without a `water_lod_control`: the
/// ones of the entity VBSP adds then.
const DEFAULT_CHEAP_RANGE: [f64; 2] = [1000.0, 2000.0];
/// Numbers in the uniform of a water view, as `water.wgsl` reads it.
const WATER_UNIFORM_LEN: usize = 80;
/// Numbers a water material adds to its uniform.
pub(super) const WATER_MATERIAL_LEN: usize = 32;

/// The surface of a brush of water and the box around the brush.
#[derive(Clone, Debug)]
pub(super) struct WaterSurface {
    pub(super) key: String,
    min: Vec3,
    max: Vec3,
    height: f32,
}

impl WaterSurface {
    /// The surface a face with material `key` is of its brush, whose box is `min` to `max`;
    /// `None` for a side or the bottom.
    pub(super) fn of_face(key: &str, normal: DVec3, top: f64, (min, max): (DVec3, DVec3)) -> Option<Self> {
        (normal.z > SURFACE_SLOPE).then(|| Self {
            key: key.to_owned(),
            min: min.as_vec3(),
            max: max.as_vec3(),
            height: top as f32,
        })
    }

    fn distance_squared(&self, eye: Vec3) -> f32 {
        eye.clamp(self.min.with_z(self.height), self.max.with_z(self.height)).distance_squared(eye)
    }

    /// Whether `eye` is in the water.
    fn holds(&self, eye: Vec3) -> bool {
        eye.cmpge(self.min).all() && eye.cmple(self.max).all() && eye.z < self.height
    }
}

/// What a view shows of the map's water.
pub(super) struct WaterInView {
    /// The height of the nearest surface under the camera, which the world is mirrored at.
    pub(super) mirror_at: Option<f32>,
    /// The material of the water the camera is in.
    pub(super) inside: Option<String>,
    /// Whether a surface in view shows a reflection, and whether it shows entities.
    pub(super) reflects: bool,
    pub(super) reflects_entities: bool,
    /// Whether some of the water moves.
    pub(super) moves: bool,
}

impl WaterInView {
    /// Whether what is at `point` is seen through water, so it is drawn before the water is:
    /// what lies under the mirrored surface, and everything for a camera in the water.
    pub(super) fn covers(&self, point: Vec3, eye: Vec3) -> bool {
        match (self.mirror_at, &self.inside) {
            (_, Some(_)) => true,
            (Some(height), None) => point.z < height && eye.z >= height,
            (None, None) => false,
        }
    }
}

/// The runs of a mesh's vertices to draw, with the vertex buffer each is in.
pub(super) type WaterDraws<'a> = Vec<(&'a wgpu::Buffer, &'a str, Range<u32>)>;

/// Everything of a view that its water is drawn from.
pub(super) struct WaterLook {
    pub(super) matrix: Mat4,
    pub(super) mirror: Mat4,
    pub(super) eye: Vec3,
    pub(super) seconds: f64,
    pub(super) tone: [f32; 2],
    pub(super) grid: [f32; 3],
    pub(super) height: f32,
    pub(super) cheap: Option<[f64; 2]>,
    pub(super) fog: Option<mallet_vmf::light::Fog>,
}

/// A camera mirrored at a height, as an image of its own: turned upside down, so that the
/// faces turned to the camera stay so.
pub(super) struct MirroredView {
    pub(super) matrix: Mat4,
    pub(super) eye: Vec3,
    pub(super) planes: [Vec4; 6],
}

impl MirroredView {
    /// `matrix` seen from under `height`, showing only what is above it: the near plane is
    /// laid into the surface, which leaves where things are on screen alone.
    pub(super) fn new(matrix: Mat4, eye: Vec3, height: f32) -> Self {
        let level = f64::from(height);
        let mirror = DMat4::from_translation(DVec3::new(0.0, 0.0, 2.0 * level)) * DMat4::from_scale(DVec3::new(1.0, 1.0, -1.0));
        let flip = DMat4::from_scale(DVec3::new(1.0, -1.0, 1.0));
        let matrix = flip * matrix.as_dmat4() * mirror;
        let eye = eye.with_z(2.0 * height - eye.z);
        let surface = DVec4::new(0.0, 0.0, 1.0, REFLECTION_SPREAD - level);
        let matrix = clipped_at(matrix, surface).as_mat4();
        Self {
            matrix,
            eye,
            planes: frustum_planes(matrix),
        }
    }
}

/// `matrix` with its near plane moved to `plane`, whose normal points at what stays, and its
/// far plane laid through the far corner of the view across from it (Lengyel, Oblique View
/// Frustum Depth Projection and Clipping).
fn clipped_at(matrix: DMat4, plane: DVec4) -> DMat4 {
    let inverse = matrix.inverse();
    let on_screen = inverse.transpose() * plane;
    let corner = inverse * DVec4::new(on_screen.x.signum(), on_screen.y.signum(), 1.0, 1.0);
    let scale = matrix.row(3).dot(corner) / plane.dot(corner);
    let near = plane * scale;
    let mut rows = matrix.transpose();
    rows.z_axis = near;
    rows.transpose()
}

/// How a water material is given to `water.wgsl`, in the order it lists it.
pub(super) fn water_uniform(water: &Water) -> [f32; WATER_MATERIAL_LEN] {
    let cheap = water.cheap;
    let flag = |set: bool, flag: u32| if set { flag } else { 0 };
    let flags = flag(water.reflects, 1)
        | flag(water.refracts, 2)
        | flag(cheap.is_some(), 4)
        | flag(cheap.is_some_and(|cheap| cheap.opaque), 8)
        | flag(water.scroll.is_some(), 16)
        | flag(water.blurs, 32)
        | flag(cheap.is_some_and(|cheap| cheap.flat.is_some()), 64);
    let four = |[r, g, b]: [f32; 3], w: f32| [r, g, b, w];
    let [first, second] = water.scroll.unwrap_or_default();
    let range = cheap.and_then(|cheap| cheap.range).unwrap_or_default();
    let rows = [
        four(water.fog_color, water.fog_start),
        [water.fog_end, water.reflect_amount, water.refract_amount, flags as f32],
        four(water.reflect_tint, cheap.and_then(|cheap| cheap.flat).unwrap_or(1.0)),
        four(water.refract_tint, 0.0),
        [first[0], first[1], second[0], second[1]],
        four(cheap.map_or([1.0; 3], |cheap| cheap.tint), 0.0),
        [range[0], range[1], 0.0, 0.0],
        [0.0; 4],
    ];
    let mut uniform = [0.0; WATER_MATERIAL_LEN];
    for (row, values) in uniform.chunks_exact_mut(4).zip(rows) {
        row.copy_from_slice(&values);
    }
    uniform
}

/// A uniform and the bind group that reads it.
struct Bound {
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
}

/// What the water of one view is drawn with: the numbers of the view and of its mirror.
struct ViewBindings {
    water: Bound,
    mirror: Bound,
}

/// The pictures the water of one viewport is made from.
pub(super) struct WaterTarget {
    size: [u32; 2],
    scene: wgpu::Texture,
    depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    reflection: wgpu::TextureView,
    reflection_depth: wgpu::TextureView,
    map: ViewBindings,
    skybox: ViewBindings,
}

/// Which of a viewport's two pictures water is drawn into.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Map,
    Skybox,
}

impl WaterTarget {
    fn view(&self, place: Place) -> &ViewBindings {
        match place {
            Place::Map => &self.map,
            Place::Skybox => &self.skybox,
        }
    }

    /// The depth of the view without its water, against which occlusion culling asks what is
    /// hidden: what lies under a surface is not.
    pub(super) fn depth_without_water(&self) -> &wgpu::TextureView {
        &self.depth_view
    }

    /// Copies what the view shows without its water.
    pub(super) fn copy_scene(&self, encoder: &mut wgpu::CommandEncoder, color: &wgpu::Texture, depth: &wgpu::Texture) {
        for (from, to) in [(color, &self.scene), (depth, &self.depth)] {
            encoder.copy_texture_to_texture(from.as_image_copy(), to.as_image_copy(), to.size());
        }
    }

    /// Writes the numbers of the mirrored view, as the other views' shaders read them.
    pub(super) fn write_mirror(&self, queue: &wgpu::Queue, place: Place, uniform: &[f32]) {
        queue.write_buffer(&self.view(place).mirror.buffer, 0, bytemuck::cast_slice(uniform));
    }

    /// The bind group the mirrored view is drawn with.
    pub(super) fn mirror_group(&self, place: Place) -> &wgpu::BindGroup {
        &self.view(place).mirror.group
    }

    /// Starts the mirrored picture, cleared to the view's background.
    pub(super) fn begin_reflection<'a>(&'a self, encoder: &'a mut wgpu::CommandEncoder, look: &ViewStyle) -> wgpu::RenderPass<'a> {
        super::cleared_pass(encoder, "mallet water reflection", &self.reflection, Some(&self.reflection_depth), look)
    }

    /// Writes the numbers of the view the water is drawn into.
    pub(super) fn write_view(&self, queue: &wgpu::Queue, place: Place, look: &WaterLook) {
        let four = |[x, y, z]: [f32; 3], w: f32| [x, y, z, w];
        let rgb = |color: DVec3| color.as_vec3().to_array();
        let cheap = look.cheap.unwrap_or(DEFAULT_CHEAP_RANGE);
        let mut data = [0.0; WATER_UNIFORM_LEN];
        data[..16].copy_from_slice(&look.matrix.to_cols_array());
        data[16..32].copy_from_slice(&look.matrix.as_dmat4().inverse().as_mat4().to_cols_array());
        data[32..48].copy_from_slice(&look.mirror.to_cols_array());
        let mut rows = [
            four(look.eye.to_array(), look.seconds as f32),
            [self.size[0] as f32, self.size[1] as f32, look.tone[0], look.tone[1]],
            four(look.grid, look.height),
            [cheap[0] as f32, cheap[1] as f32, 0.0, 0.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
        ];
        if let Some(fog) = &look.fog {
            rows[4] = four(rgb(fog.color), fog.max_density as f32);
            if let Some((second, direction)) = fog.blend {
                rows[5] = four(rgb(second), 1.0);
                rows[6] = four(rgb(direction), 0.0);
            }
            rows[7] = [fog.start as f32, fog.end as f32, 0.0, 0.0];
        }
        data[48..].copy_from_slice(rows.as_flattened());
        queue.write_buffer(&self.view(place).water.buffer, 0, bytemuck::cast_slice(&data));
    }
}

/// The pipelines that draw water, shared by every viewport.
pub(super) struct WaterPipelines {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    above: wgpu::RenderPipeline,
    below: wgpu::RenderPipeline,
    murk: wgpu::RenderPipeline,
}

impl WaterPipelines {
    pub(super) fn new(device: &wgpu::Device, texture_layout: &wgpu::BindGroupLayout) -> Self {
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let color = wgpu::TextureSampleType::Float { filterable: true };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet water"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1, color),
                texture(2, wgpu::TextureSampleType::Depth),
                texture(3, color),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mallet water shader"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(include_str!("water.wgsl"), include_str!("tonemap.wgsl"), include_str!("face_grid.wgsl")).into(),
            ),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet water"),
            bind_group_layouts: &[&layout, texture_layout],
            push_constant_ranges: &[],
        });
        let make = |entries: (&str, &str), buffers: &[wgpu::VertexBufferLayout<'_>], cull| {
            surface_pipeline(device, &pipeline_layout, &shader, entries, buffers, cull)
        };
        let faces = [face_buffer_layout()];
        let murk = pipeline(
            device,
            &pipeline_layout,
            &shader,
            ("vs_murk", "fs_murk"),
            &[],
            wgpu::PrimitiveTopology::TriangleList,
            super::Depth::Translucent,
            false,
        );
        Self {
            above: make(("vs_water", "fs_water"), &faces, wgpu::Face::Back),
            below: make(("vs_water", "fs_water_below"), &faces, wgpu::Face::Front),
            murk,
            layout,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("mallet water"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    /// Makes `slot` hold pictures for a view of `size` pixels.
    pub(super) fn ensure_target(
        &self,
        device: &wgpu::Device,
        view_layout: &wgpu::BindGroupLayout,
        slot: &mut Option<WaterTarget>,
        size: [u32; 2],
    ) {
        if slot.as_ref().is_some_and(|target| target.size == size) {
            return;
        }
        let texture = |label, [width, height]: [u32; 2], format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let copied = wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING;
        let drawn = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let mirrored = reflection_size(size);
        let scene = texture("mallet water scene", size, COLOR_FORMAT, copied);
        let depth = texture("mallet water depth", size, DEPTH_FORMAT, copied | wgpu::TextureUsages::RENDER_ATTACHMENT);
        let whole = wgpu::TextureViewDescriptor::default();
        let reflection = texture("mallet water reflection", mirrored, COLOR_FORMAT, drawn).create_view(&whole);
        let reflection_depth = texture(
            "mallet water reflection depth",
            mirrored,
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
        .create_view(&whole);
        let (scene_view, depth_view) = (scene.create_view(&whole), depth.create_view(&whole));
        let uniform = |label, numbers: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: (numbers * std::mem::size_of::<f32>()) as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let view = || {
            let buffer = uniform("mallet water", WATER_UNIFORM_LEN);
            let pictures = [&scene_view, &depth_view, &reflection];
            let mut entries = vec![wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }];
            entries.extend((1..).zip(pictures).map(|(binding, view)| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            }));
            entries.push(wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mallet water"),
                layout: &self.layout,
                entries: &entries,
            });
            let mirror = uniform("mallet water mirror", super::VIEW_UNIFORM_LEN);
            let mirror_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mallet water mirror"),
                layout: view_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: mirror.as_entire_binding(),
                }],
            });
            ViewBindings {
                water: Bound { buffer, group },
                mirror: Bound {
                    buffer: mirror,
                    group: mirror_group,
                },
            }
        };
        let (map, skybox) = (view(), view());
        *slot = Some(WaterTarget {
            size,
            scene,
            depth,
            depth_view,
            reflection,
            reflection_depth,
            map,
            skybox,
        });
    }
}

/// The size of the mirrored picture of a view: the view's own, but no longer than
/// [`REFLECTION_SIDE`].
fn reflection_size([width, height]: [u32; 2]) -> [u32; 2] {
    let scale = (f64::from(REFLECTION_SIDE) / f64::from(width.max(height).max(1))).min(1.0);
    [width, height].map(|side| ((f64::from(side) * scale).round() as u32).max(1))
}

/// A pipeline that draws water surfaces turned one way.
fn surface_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    (vertex_entry, fragment_entry): (&str, &str),
    buffers: &[wgpu::VertexBufferLayout<'_>],
    cull: wgpu::Face,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(fragment_entry),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex_entry),
            buffers,
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: Some(cull),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::LessEqual,
            stencil: wgpu::StencilState::default(),
            bias: TRANSLUCENT_BIAS,
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment_entry),
            targets: &[Some(COLOR_FORMAT.into())],
            compilation_options: Default::default(),
        }),
        multiview: None,
        cache: None,
    })
}

impl GpuTexture {
    /// Whether the texture is of a material the game's water shader draws.
    pub(super) fn is_water(&self) -> bool {
        self.facts.water.is_some()
    }

    fn moves(&self) -> bool {
        self.facts.motion.is_some()
            || self.frames.len() > 1
            || self.facts.water.as_ref().is_some_and(|water| water.scroll.is_some())
    }
}

impl Renderer3D {
    /// Whether the water pass draws material `key`, so every other pass leaves it out.
    pub(super) fn is_water(&self, key: &str) -> bool {
        self.texture_for(key).is_water()
    }

    /// What of `surfaces`, those in view, `eye` sees; `None` without any. Being in water
    /// counts even with its surface out of view.
    pub(super) fn water_in_view<'a>(
        &self,
        surfaces: impl Iterator<Item = &'a WaterSurface>,
        planes: &[Vec4; 6],
        eye: Vec3,
        shows: &dyn Fn(&str) -> bool,
        reflections: WaterReflections,
    ) -> Option<WaterInView> {
        let mut found = WaterInView {
            mirror_at: None,
            inside: None,
            reflects: false,
            reflects_entities: false,
            moves: false,
        };
        let mut nearest = f32::INFINITY;
        let mut any = false;
        for surface in surfaces {
            let inside = surface.holds(eye);
            let top = (surface.min.with_z(surface.height), surface.max.with_z(surface.height));
            if !(inside || box_visible(planes, top.0, top.1)) || !shows(&surface.key) {
                continue;
            }
            let texture = self.texture_for(&surface.key);
            let Some(water) = &texture.facts.water else {
                continue;
            };
            any = true;
            found.moves |= texture.moves();
            if inside {
                found.inside = Some(surface.key.clone());
            }
            if eye.z < surface.height {
                continue;
            }
            found.reflects |= water.reflects || water.cheap.is_some();
            found.reflects_entities |= match reflections {
                WaterReflections::Sky => false,
                WaterReflections::World => water.reflects && water.reflects_entities,
                WaterReflections::Everything => water.reflects,
            };
            let distance = surface.distance_squared(eye);
            if distance < nearest {
                nearest = distance;
                found.mirror_at = Some(surface.height);
            }
        }
        any.then_some(found)
    }

    /// The runs of water in `mesh` that `drawn` lets through by their chunk's cell and box.
    pub(super) fn water_draws<'a>(
        &self,
        mesh: &'a FaceMesh,
        drawn: impl Fn(&super::Chunk) -> bool,
        shows: &dyn Fn(&str) -> bool,
    ) -> WaterDraws<'a> {
        let chunks = mesh.chunks.iter().filter(|chunk| drawn(chunk));
        chunks
            .flat_map(|chunk| chunk.batches.iter().map(|(key, range)| (mesh.buffer_of(chunk), key.as_str(), range.clone())))
            .filter(|(_, key, _)| self.is_water(key) && shows(key))
            .collect()
    }

    /// The material water `key` shows from below: its `$bottommaterial`, or its own while
    /// that one is missing or still loading.
    fn water_below(&self, key: &str) -> &GpuTexture {
        let own = self.texture_for(key);
        let bottom = own.facts.water.as_ref().and_then(|water| water.bottom.as_deref());
        bottom
            .and_then(|bottom| self.textures.get(&super::material_key(bottom))?.as_ref())
            .filter(|texture| texture.is_water())
            .unwrap_or(own)
    }

    /// Draws water into `pass`: the murk around a camera in the water named `inside`, then
    /// the surfaces, from above and from below.
    pub(super) fn draw_water<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        target: &'a WaterTarget,
        place: Place,
        inside: Option<&str>,
        draws: &WaterDraws<'a>,
    ) {
        pass.set_bind_group(0, &target.view(place).water.group, &[]);
        if let Some(key) = inside {
            pass.set_pipeline(&self.water.murk);
            pass.set_bind_group(1, &self.water_below(key).bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        for (pipeline, below) in [(&self.water.above, false), (&self.water.below, true)] {
            pass.set_pipeline(pipeline);
            for (buffer, key, range) in draws {
                let texture = if below { self.water_below(key) } else { self.texture_for(key) };
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.set_bind_group(1, &texture.bind_group, &[]);
                pass.draw(range.clone(), 0..1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> (Mat4, Vec3) {
        let eye = Vec3::new(100.0, -50.0, 80.0);
        let view = Mat4::look_at_rh(eye, Vec3::new(600.0, 200.0, -40.0), Vec3::Z);
        (Mat4::perspective_rh(1.2, 1.5, 1.0, 8000.0) * view, eye)
    }

    #[test]
    fn a_point_on_the_surface_mirrors_onto_itself_upside_down() {
        let (matrix, eye) = camera();
        let mirrored = MirroredView::new(matrix, eye, 16.0);
        let point = Vec3::new(500.0, 100.0, 16.0);
        let (own, other) = (matrix.project_point3(point), mirrored.matrix.project_point3(point));
        assert!((own.x - other.x).abs() < 1e-3 && (own.y + other.y).abs() < 1e-3, "{own} {other}");
        assert_eq!(mirrored.eye, Vec3::new(100.0, -50.0, -48.0));
    }

    #[test]
    fn the_mirrored_view_shows_only_what_is_above_the_water() {
        let (matrix, eye) = camera();
        let mirrored = MirroredView::new(matrix, eye, 16.0);
        let depth = |point: Vec3| mirrored.matrix.project_point3(point).z;
        assert!(depth(Vec3::new(500.0, 100.0, 10.0)) < 0.0);
        let near = depth(Vec3::new(500.0, 100.0, 40.0));
        let far = depth(Vec3::new(900.0, 260.0, 70.0));
        assert!(0.0 < near && near < far && far < 1.0, "{near} {far}");
    }

    #[test]
    fn only_a_camera_in_the_water_is_under_it() {
        let bounds = (DVec3::new(0.0, 0.0, -64.0), DVec3::new(128.0, 128.0, 0.0));
        let surface = WaterSurface::of_face("a", DVec3::Z, 0.0, bounds).unwrap();
        assert!(surface.holds(Vec3::new(64.0, 64.0, -10.0)));
        assert!(!surface.holds(Vec3::new(64.0, 64.0, 10.0)));
        assert!(!surface.holds(Vec3::new(200.0, 64.0, -10.0)));
        assert!(WaterSurface::of_face("a", DVec3::X, 0.0, bounds).is_none());
    }

    #[test]
    fn the_mirrored_picture_keeps_the_shape_of_the_view() {
        assert_eq!(reflection_size([2048, 1024]), [1024, 512]);
        assert_eq!(reflection_size([640, 480]), [640, 480]);
    }
}
