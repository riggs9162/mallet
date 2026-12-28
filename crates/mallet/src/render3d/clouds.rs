//! Models with the `VolumeClouds` shader, such as the glow in the middle of Episode 2's
//! portal storm. They are drawn among the see-through props with pipelines of their own;
//! `clouds.wgsl` explains the picture.

use eframe::wgpu::{self, util::DeviceExt};
use mallet_content::vtf::Mips;
use mallet_content::{cloud_turns, Moved};

use super::{model_buffer_layouts, texture_view, Depth, ModelPipelines};

/// The pipelines, which every textured view shares. What a material binds is laid out as
/// for the light of an emissive blend: three textures, a sampler and a few numbers.
pub(super) struct CloudsPass {
    pub(super) pipelines: ModelPipelines,
}

impl CloudsPass {
    /// Builds the pipelines. `uniform_layout` is that of the camera every pass binds first,
    /// `layout` that of [`super::emissive::EmissivePass`].
    pub(super) fn new(
        device: &wgpu::Device,
        uniform_layout: &wgpu::BindGroupLayout,
        layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mallet clouds shader"),
            source: wgpu::ShaderSource::Wgsl(concat!(include_str!("clouds.wgsl"), include_str!("tonemap.wgsl")).into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet clouds"),
            bind_group_layouts: &[uniform_layout, layout],
            push_constant_ranges: &[],
        });
        let entries = ("vs_clouds", "fs_clouds");
        let buffers = model_buffer_layouts();
        Self {
            pipelines: ModelPipelines::new(device, &pipeline_layout, &shader, entries, &buffers, Depth::Translucent),
        }
    }
}

/// One such material on the graphics card.
pub(super) struct CloudsGpu {
    pub(super) group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
}

impl CloudsGpu {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        maps: &[Mips; 3],
    ) -> Self {
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet clouds"),
            contents: bytemuck::cast_slice(&clouds_uniform(0.0)),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let views = maps.each_ref().map(|mips| texture_view(device, queue, mips, true));
        let [inner, middle, outer] = views.each_ref().map(wgpu::BindingResource::TextureView);
        let resources = [inner, middle, outer, wgpu::BindingResource::Sampler(sampler), uniform.as_entire_binding()];
        let entries: Vec<wgpu::BindGroupEntry<'_>> = resources
            .into_iter()
            .zip(0..)
            .map(|(resource, binding)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mallet clouds"),
            layout,
            entries: &entries,
        });
        Self { group, uniform }
    }

    /// Turns the pictures to where they are `seconds` after the renderer started, or at the
    /// `$time` the material's proxies give.
    pub(super) fn run(&self, queue: &wgpu::Queue, moved: Option<&Moved>, seconds: f64) {
        let clock = moved.and_then(|moved| moved.time).filter(|time| *time > 0.0).unwrap_or(seconds);
        queue.write_buffer(&self.uniform, 0, bytemuck::cast_slice(&clouds_uniform(clock)));
    }
}

/// What `clouds.wgsl` reads of the three pictures after `seconds`.
fn clouds_uniform(seconds: f64) -> [[f32; 4]; 3] {
    cloud_turns(seconds).map(|[cosine, sine]| [cosine, sine, 0.0, 0.0])
}
