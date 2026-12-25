//! The light `$EmissiveBlendEnabled` adds on top of a model, drawn the way the game draws
//! it: in a pass of its own over the finished meshes of the materials that have it, so that
//! no other prop carries any of it. `emissive.wgsl` explains the sum.

use eframe::wgpu::{self, util::DeviceExt};
use mallet_content::vtf::Mips;
use mallet_content::{EmissiveBlend, EmissiveMaps, Moved};

use super::{model_buffer_layouts, texture_view, Depth, ModelPipelines};

/// The pipelines of the pass, which every textured view shares.
pub(super) struct EmissivePass {
    pub(super) pipelines: ModelPipelines,
    pub(super) layout: wgpu::BindGroupLayout,
}

impl EmissivePass {
    /// Builds the pipelines. `uniform_layout` is that of the camera every pass binds first.
    pub(super) fn new(device: &wgpu::Device, uniform_layout: &wgpu::BindGroupLayout) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mallet emissive shader"),
            source: wgpu::ShaderSource::Wgsl(concat!(include_str!("emissive.wgsl"), include_str!("tonemap.wgsl")).into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let texture = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet emissive"),
            entries: &[
                entry(0, texture),
                entry(1, texture),
                entry(2, texture),
                entry(3, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
                entry(
                    4,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet emissive"),
            bind_group_layouts: &[uniform_layout, &layout],
            push_constant_ranges: &[],
        });
        let entries = ("vs_emissive", "fs_emissive");
        let pipelines =
            ModelPipelines::new(device, &pipeline_layout, &shader, entries, &model_buffer_layouts(), Depth::Added);
        Self { pipelines, layout }
    }
}

/// One material's emissive blend on the graphics card.
pub(super) struct EmissiveGpu {
    pub(super) group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    /// The blend as the VMT gives it.
    blend: EmissiveBlend,
    /// `$EmissiveBlendTexture` is one colour all over, so moving it changes nothing.
    plain: bool,
    /// Whether it gives off any light now. The game skips the pass while its strength is 0.
    pub(super) shines: bool,
}

impl EmissiveGpu {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        blend: EmissiveBlend,
        maps: &EmissiveMaps<Mips>,
    ) -> Self {
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet emissive"),
            contents: bytemuck::cast_slice(&emissive_uniform(&blend, 0.0)),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let views = [
            texture_view(device, queue, &maps.base, true),
            texture_view(device, queue, &maps.flow, false),
            texture_view(device, queue, &maps.second, true),
        ];
        let [base, flow, second] = views.each_ref().map(wgpu::BindingResource::TextureView);
        let resources = [base, flow, second, wgpu::BindingResource::Sampler(sampler), uniform.as_entire_binding()];
        let entries: Vec<wgpu::BindGroupEntry<'_>> = resources
            .into_iter()
            .zip(0..)
            .map(|(resource, binding)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mallet emissive"),
            layout,
            entries: &entries,
        });
        Self {
            group,
            uniform,
            blend,
            plain: maps.second.is_plain(),
            shines: shines(&blend),
        }
    }

    /// Brings the blend to where it is `seconds` after the renderer started, with what the
    /// material's proxies have `moved`. Returns whether it goes on changing, so the views
    /// have to be drawn again.
    pub(super) fn run(&mut self, queue: &wgpu::Queue, moved: Option<&Moved>, seconds: f64) -> bool {
        let driven = moved.is_some_and(Moved::drives_emissive);
        let now = moved.map_or(self.blend, |moved| self.blend.driven_by(moved));
        self.shines = shines(&now);
        let scrolls = self.shines && !self.plain && now.scroll != [0.0; 2];
        if driven || scrolls {
            let clock = moved.and_then(|moved| moved.time).filter(|time| *time > 0.0).unwrap_or(seconds);
            queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&emissive_uniform(&now, clock)));
        }
        driven || scrolls
    }
}

/// Whether a blend gives off any light.
fn shines(blend: &EmissiveBlend) -> bool {
    blend.light().iter().any(|channel| *channel > 0.0)
}

/// What `emissive.wgsl` reads of a blend after `seconds`.
fn emissive_uniform(blend: &EmissiveBlend, seconds: f64) -> [f32; 8] {
    let [red, green, blue] = blend.light();
    let [across, down] = blend.offset(seconds);
    [red, green, blue, 0.0, across, down, 0.0, 0.0]
}
