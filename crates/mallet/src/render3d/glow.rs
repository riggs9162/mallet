//! Hammer++'s selection glow: selected props are not tinted but drawn with a glowing band
//! just outside their silhouette, and selected editor icons, sprites and text get the same
//! band around their tinted shape, each kind in a colour of its own. Everything selected
//! that glows is drawn into a one-channel mask the size of the viewport, as a value that
//! names its kind, then one full-screen pass paints the band around the mask's edge in
//! the colour of the nearest shape's kind.

use eframe::egui::{self, Color32};
use eframe::wgpu::{self, util::DeviceExt};

use super::sprites::{sprite_buffer_layout, SpriteDraws};
use super::{
    face_buffer_layout, model_buffer_layouts, Batches, FaceVertex, ModelInstanceData, Renderer3D, TranslucentFace,
    COLOR_FORMAT,
};
use crate::scene::{Overlay, Scene};
use crate::style::ViewStyle;

/// The format of the mask the selection is drawn into.
const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// How many pixels the glow reaches beyond a silhouette.
const GLOW_PIXELS: f32 = 3.0;

/// The kinds of selected shape the glow tells apart by colour, in the order `glow.wgsl`
/// keeps their colours.
#[derive(Clone, Copy)]
enum GlowKind {
    Prop,
    Icon,
    Sprite,
    Text,
}

impl GlowKind {
    const ALL: [Self; 4] = [Self::Prop, Self::Icon, Self::Sprite, Self::Text];

    /// What the mask holds where a shape of this kind covers the image: the kind's
    /// number, from 1, as a share of how many kinds there are, which `glow.wgsl` turns
    /// back into the kind. The mask pipelines write it as their blend constant.
    fn mark(self) -> wgpu::Color {
        wgpu::Color {
            r: (self as u32 + 1) as f64 / Self::ALL.len() as f64,
            ..wgpu::Color::TRANSPARENT
        }
    }

    /// The colour the look gives this kind's glow.
    fn color(self, look: &ViewStyle) -> Color32 {
        match self {
            Self::Prop => look.glow_props,
            Self::Icon => look.glow_icons,
            Self::Sprite => look.glow_sprites,
            Self::Text => look.glow_text,
        }
    }
}

/// The glow's settings as `glow.wgsl` reads them: a colour for each kind, then how far
/// the glow reaches.
fn glow_settings(look: &ViewStyle) -> [f32; 20] {
    let mut settings = [0.0; 20];
    for (kind, slot) in GlowKind::ALL.into_iter().zip(settings.chunks_exact_mut(4)) {
        let color = egui::Rgba::from(kind.color(look));
        slot.copy_from_slice(&[color.r(), color.g(), color.b(), 1.0]);
    }
    settings[16] = GLOW_PIXELS;
    settings
}

/// The pipelines and settings shared by every viewport's glow.
pub(super) struct GlowPipelines {
    /// Draws selected props into the mask.
    mask: wgpu::RenderPipeline,
    /// Draws selected editor icons and text into the mask.
    quad_mask: wgpu::RenderPipeline,
    /// Draws selected sprites into the mask.
    sprite_mask: wgpu::RenderPipeline,
    /// Paints the band around the mask onto the viewport.
    glow: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// The glow's colours and reach, as [`glow_settings`] lays them out.
    settings: wgpu::Buffer,
}

/// One viewport's mask and the bind group that reads it.
pub(super) struct GlowTarget {
    size: [u32; 2],
    mask_view: wgpu::TextureView,
    group: wgpu::BindGroup,
}

impl GlowPipelines {
    /// Builds the pipelines. `face_layout` and `shader` are the textured view's, whose
    /// vertex shaders place the shapes in the mask exactly where they are drawn. The mask
    /// pipelines write their blend constant wherever a shape covers the image, so one
    /// set of shaders marks every kind: a pass sets the constant to a kind's
    /// [`GlowKind::mark`] before it draws that kind.
    pub(super) fn new(device: &wgpu::Device, face_layout: &wgpu::PipelineLayout, shader: &wgpu::ShaderModule) -> Self {
        let mask_pipeline = |label, vertex, buffers: &[wgpu::VertexBufferLayout<'_>], fragment| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(face_layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some(vertex),
                    buffers,
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: MASK_FORMAT,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::Constant,
                                dst_factor: wgpu::BlendFactor::Zero,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent::REPLACE,
                        }),
                        write_mask: wgpu::ColorWrites::RED,
                    })],
                    compilation_options: Default::default(),
                }),
                multiview: None,
                cache: None,
            })
        };
        let mask = mask_pipeline("mallet selection mask", "vs_model", &model_buffer_layouts(), "fs_mask");
        let quad_mask = mask_pipeline("mallet selection quad mask", "vs_face", &[face_buffer_layout()], "fs_mask");
        let sprite_mask =
            mask_pipeline("mallet selection sprite mask", "vs_sprite", &[sprite_buffer_layout()], "fs_sprite_mask");
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet selection glow"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let glow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mallet selection glow"),
            source: wgpu::ShaderSource::Wgsl(include_str!("glow.wgsl").into()),
        });
        let glow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet selection glow"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let glow = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mallet selection glow"),
            layout: Some(&glow_layout),
            vertex: wgpu::VertexState {
                module: &glow_shader,
                entry_point: Some("vs_glow"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &glow_shader,
                entry_point: Some("fs_glow"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview: None,
            cache: None,
        });
        let settings = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet selection glow"),
            contents: bytemuck::cast_slice(&glow_settings(&ViewStyle::HAMMER)),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        Self {
            mask,
            quad_mask,
            sprite_mask,
            glow,
            layout,
            settings,
        }
    }

    /// A viewport's mask, made again when the viewport changed size.
    fn target(&self, device: &wgpu::Device, slot: &mut Option<GlowTarget>, size: [u32; 2]) {
        if slot.as_ref().is_some_and(|target| target.size == size) {
            return;
        }
        let mask = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mallet selection mask"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: MASK_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let mask_view = mask.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mallet selection glow"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.settings.as_entire_binding(),
                },
            ],
        });
        *slot = Some(GlowTarget { size, mask_view, group });
    }
}

/// Everything selected in one frame that the glow goes around, ready to draw into the mask.
pub(super) struct GlowShapes {
    /// Selected props, by model.
    props: Option<Batches>,
    /// The quads of selected editor icons, by texture.
    icons: Option<Batches>,
    /// The quads of selected text's letters, by texture.
    texts: Option<Batches>,
}

/// Whether a face carries the selection tint, as the quads of selected icons and text do.
fn tinted(face: &TranslucentFace) -> bool {
    face.vertices.first().is_some_and(|vertex| vertex.highlight > 0.0)
}

impl Renderer3D {
    /// What the selection glow goes around in this frame: the selected props, and the
    /// selected among the frame's editor `icons` and the letters of its `texts`. `None`
    /// when nothing selected glows, so the frame skips the glow altogether.
    pub(super) fn glow_shapes(
        &self,
        scene: &Scene,
        overlay: &Overlay,
        helpers: bool,
        icons: &[TranslucentFace],
        texts: &[TranslucentFace],
        sprites: Option<&SpriteDraws>,
    ) -> Option<GlowShapes> {
        let shapes = GlowShapes {
            props: self.selected_model_instances(scene, overlay, helpers),
            icons: self.selected_quads(icons),
            texts: self.selected_quads(texts),
        };
        let any = shapes.props.is_some() || shapes.icons.is_some() || shapes.texts.is_some() || sprites.is_some();
        any.then_some(shapes)
    }

    /// The selected among `faces` in one vertex buffer, in runs that share a texture.
    fn selected_quads(&self, faces: &[TranslucentFace]) -> Option<Batches> {
        let mut by_texture: Vec<(&str, Vec<FaceVertex>)> = Vec::new();
        for face in faces.iter().filter(|face| tinted(face)) {
            match by_texture.iter_mut().find(|(key, _)| *key == face.key) {
                Some((_, vertices)) => vertices.extend_from_slice(&face.vertices),
                None => by_texture.push((face.key.as_str(), face.vertices.clone())),
            }
        }
        if by_texture.is_empty() {
            return None;
        }
        let mut all = Vec::new();
        let mut ranges = Vec::with_capacity(by_texture.len());
        for (key, vertices) in by_texture {
            let start = all.len() as u32;
            all.extend(vertices);
            ranges.push((key.to_owned(), start..all.len() as u32));
        }
        let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet selected icons"),
            contents: bytemuck::cast_slice(&all),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Some((buffer, ranges))
    }

    /// The selected props, placed where the view draws them, for the selection glow.
    /// Editor models of point entities are left out unless `helpers` is set, as they are
    /// when drawing.
    fn selected_model_instances(&self, scene: &Scene, overlay: &Overlay, helpers: bool) -> Option<Batches> {
        let mut by_model: Vec<(&str, Vec<ModelInstanceData>)> = Vec::new();
        for mesh in super::listed(scene, &self.mesh_lists.selected) {
            let Some(instance) = mesh.model.as_ref().filter(|instance| helpers || !instance.helper) else {
                continue;
            };
            if self.gpu_models.get(&instance.key).is_none_or(Option::is_none) {
                continue;
            }
            let (_, remap) = mesh.appearance(overlay);
            let transform = remap.map_or(instance.transform, |remap| remap.matrix() * instance.transform);
            let data = ModelInstanceData {
                transform: transform.as_mat4().to_cols_array(),
                tint: [1.0, 1.0, 1.0, 0.0],
            };
            match by_model.iter_mut().find(|(key, _)| *key == instance.key) {
                Some((_, instances)) => instances.push(data),
                None => by_model.push((instance.key.as_str(), vec![data])),
            }
        }
        if by_model.is_empty() {
            return None;
        }
        let mut all = Vec::new();
        let mut ranges = Vec::with_capacity(by_model.len());
        for (key, instances) in by_model {
            let start = all.len() as u32;
            all.extend(instances);
            ranges.push((key.to_owned(), start..all.len() as u32));
        }
        let buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet selected props"),
            contents: bytemuck::cast_slice(&all),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Some((buffer, ranges))
    }

    /// Makes sure a 3D viewport has a mask of its size for the selection glow.
    pub(super) fn ensure_glow_target(&mut self, slot: usize, size: [u32; 2]) {
        self.glow.target(&self.device, &mut self.glow_targets[slot], size);
    }

    /// Draws the glow around `shapes` and the selected `sprites` over a 3D viewport's
    /// image, each kind in the colour `look` gives it. The viewport's uniforms must
    /// already hold this frame's camera.
    pub(super) fn draw_selection_glow(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        slot: usize,
        shapes: &GlowShapes,
        sprites: Option<&SpriteDraws>,
        look: &ViewStyle,
    ) {
        let (Some(target), Some(glow)) = (self.targets[slot].as_ref(), self.glow_targets[slot].as_ref()) else {
            return;
        };
        self.queue
            .write_buffer(&self.glow.settings, 0, bytemuck::cast_slice(&glow_settings(look)));
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mallet selection mask"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &glow.mask_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &target.uniform_group, &[]);
            if let Some((instances, ranges)) = &shapes.props {
                pass.set_pipeline(&self.glow.mask);
                pass.set_blend_constant(GlowKind::Prop.mark());
                pass.set_vertex_buffer(1, instances.slice(..));
                for (key, range) in ranges {
                    let Some(Some(model)) = self.gpu_models.get(key) else {
                        continue;
                    };
                    pass.set_vertex_buffer(0, model.vertices.slice(..));
                    pass.set_index_buffer(model.indices.slice(..), wgpu::IndexFormat::Uint32);
                    for (material, indices) in &model.meshes {
                        pass.set_bind_group(1, &self.texture_for(material).bind_group, &[]);
                        pass.draw_indexed(indices.clone(), 0, range.clone());
                    }
                }
            }
            for (kind, quads) in [(GlowKind::Icon, &shapes.icons), (GlowKind::Text, &shapes.texts)] {
                let Some((vertices, ranges)) = quads else {
                    continue;
                };
                pass.set_pipeline(&self.glow.quad_mask);
                pass.set_blend_constant(kind.mark());
                pass.set_vertex_buffer(0, vertices.slice(..));
                for (key, range) in ranges {
                    pass.set_bind_group(1, &self.texture_for(key).bind_group, &[]);
                    pass.draw(range.clone(), 0..1);
                }
            }
            if let Some(sprites) = sprites {
                pass.set_pipeline(&self.glow.sprite_mask);
                pass.set_blend_constant(GlowKind::Sprite.mark());
                self.draw_sprite_batches(&mut pass, sprites);
            }
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mallet selection glow"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.glow.glow);
        pass.set_bind_group(0, &glow.group, &[]);
        pass.draw(0..3, 0..1);
    }
}
