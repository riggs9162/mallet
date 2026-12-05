//! The prop model wireframes of a 2D view, kept as an image of their own.
//!
//! A city map's props come to millions of edges, and drawing them all takes the graphics
//! card a good part of a second. A 2D view is drawn again whenever the map or the
//! selection changes, so drawing every wireframe each time would make every edit wait
//! for that. The wireframes that stand still are therefore drawn into a see-through
//! image per view, which the view lays over its brushes. The image is drawn in full
//! only when the view pans, zooms or changes size, or when many props change at once.
//! When a few props change, their old wireframes are wiped out of the image, the
//! wireframes crossing the wiped places are drawn again, and the new ones are added.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui;
use eframe::wgpu;
use glam::{DMat4, DVec3, Mat4, Vec3};

use super::{Renderer3D, COLOR_FORMAT};
use crate::scene::{ModelWires, WireGroups, MODEL_WIRE_COLOR};

/// Up to this many props may leave or join the wireframes for the image to be brought up
/// to date in place; when more change, it is drawn again in full.
const FEW_CHANGES: usize = 256;
/// How far, in pixels, around a wiped wireframe the others are drawn again.
const REDRAW_MARGIN: f32 = 2.0;

/// The pipeline that lays a view's wireframe image over the view.
pub(super) struct WireLayerPipelines {
    overlay: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

/// One 2D view's wireframe image, with what is drawn in it.
pub(super) struct WireLayer {
    size: [u32; 2],
    view: wgpu::TextureView,
    group: wgpu::BindGroup,
    drawn: Option<Drawn>,
}

/// What a wireframe image shows.
struct Drawn {
    /// The view's matrix the wireframes were drawn with.
    matrix: Mat4,
    /// The [`ModelWires::still_key`] of the wireframes drawn.
    key: u64,
    /// The [`ModelWires::edges_version`] of the models' edges they were drawn from.
    edges: u64,
    groups: Arc<WireGroups>,
}

/// A box on a view in its clip coordinates, as its lowest and highest corners.
type ViewBox = ([f32; 2], [f32; 2]);

impl WireLayerPipelines {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet wire layer"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mallet wire layer"),
            source: wgpu::ShaderSource::Wgsl(include_str!("wire_layer.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet wire layer"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let overlay = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mallet wire layer"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_layer"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_layer"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview: None,
            cache: None,
        });
        Self { overlay, layout }
    }

    /// A view's wireframe image, made again, and empty, when the view changed size.
    fn layer<'a>(&self, device: &wgpu::Device, slot: &'a mut Option<WireLayer>, size: [u32; 2]) -> &'a mut WireLayer {
        if slot.as_ref().is_none_or(|layer| layer.size != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mallet wire layer"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mallet wire layer"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            *slot = Some(WireLayer {
                size,
                view,
                group,
                drawn: None,
            });
        }
        slot.as_mut().expect("the layer was just made")
    }

    /// Lays a wireframe image over what `pass` has drawn so far.
    pub(super) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, layer: &WireLayer) {
        pass.set_pipeline(&self.overlay);
        pass.set_bind_group(0, &layer.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// The placements `old` has and `new` lacks, then those `new` has and `old` lacks, by
/// model. `None` when they come to more than `limit` together.
fn changes(old: &WireGroups, new: &WireGroups, limit: usize) -> Option<(WireGroups, WireGroups)> {
    let (mut removed, mut added) = (WireGroups::new(), WireGroups::new());
    let mut count = 0;
    let none: &[DMat4] = &[];
    for key in old.keys().chain(new.keys().filter(|key| !old.contains_key(*key))) {
        let before = old.get(key).map_or(none, Vec::as_slice);
        let after = new.get(key).map_or(none, Vec::as_slice);
        if before == after {
            continue;
        }
        let mut balance: HashMap<[u64; 16], (i64, DMat4)> = HashMap::new();
        for (placements, step) in [(before, -1), (after, 1)] {
            for placement in placements {
                let bits = placement.to_cols_array().map(f64::to_bits);
                balance.entry(bits).or_insert((0, *placement)).0 += step;
            }
        }
        for (copies, placement) in balance.into_values() {
            let list = if copies < 0 { &mut removed } else { &mut added };
            let copies = copies.unsigned_abs() as usize;
            if copies == 0 {
                continue;
            }
            count += copies;
            if count > limit {
                return None;
            }
            list.entry(key.clone())
                .or_default()
                .extend(std::iter::repeat_n(placement, copies));
        }
    }
    Some((removed, added))
}

/// Where a model whose own edges lie within `bounds` shows on a view when placed by
/// `placement`.
fn view_box(matrix: &Mat4, placement: &DMat4, bounds: (Vec3, Vec3)) -> ViewBox {
    let to_view = *matrix * placement.as_mat4();
    let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for corner in 0..8 {
        let pick = |axis: usize| {
            if corner >> axis & 1 == 0 {
                bounds.0[axis]
            } else {
                bounds.1[axis]
            }
        };
        let at = to_view.project_point3(Vec3::new(pick(0), pick(1), pick(2)));
        for (axis, value) in [at.x, at.y].into_iter().enumerate() {
            low[axis] = low[axis].min(value);
            high[axis] = high[axis].max(value);
        }
    }
    (low, high)
}

/// The placements of `groups` that show within `margin` of any of `boxes` on a view.
fn crossing(
    groups: &WireGroups,
    bounds: impl Fn(&str) -> Option<(Vec3, Vec3)>,
    matrix: &Mat4,
    boxes: &[ViewBox],
    margin: [f32; 2],
) -> WireGroups {
    let mut found = WireGroups::new();
    for (key, placements) in groups {
        let Some(own) = bounds(key) else {
            continue;
        };
        let near: Vec<DMat4> = placements
            .iter()
            .filter(|placement| {
                let (low, high) = view_box(matrix, placement, own);
                boxes.iter().any(|(other_low, other_high)| {
                    (0..2).all(|axis| {
                        low[axis] - margin[axis] <= other_high[axis] && other_low[axis] - margin[axis] <= high[axis]
                    })
                })
            })
            .copied()
            .collect();
        if !near.is_empty() {
            found.insert(key.clone(), near);
        }
    }
    found
}

impl Renderer3D {
    /// Brings the wireframe image of the 2D view in `slot` up to `wires`, as drawn with
    /// the view's `matrix`, which the slot's target already holds. Returns whether there
    /// is an image to lay over the view.
    pub(super) fn update_wire_layer(
        &mut self,
        slot: usize,
        wires: &ModelWires,
        matrix: Mat4,
        pixels: [u32; 2],
        encoder: &mut wgpu::CommandEncoder,
    ) -> bool {
        if !matches!(&self.model_wires.0, Some((_, Some(_)))) {
            self.wire_layers[slot] = None;
            return false;
        }
        let mut slot_layer = self.wire_layers[slot].take();
        let layer = self.wire_layer_pipelines.layer(&self.device, &mut slot_layer, pixels);
        let followed = layer
            .drawn
            .as_ref()
            .filter(|drawn| drawn.matrix == matrix && drawn.edges == wires.edges_version);
        if followed.is_some_and(|drawn| drawn.key == wires.still_key) {
            self.wire_layers[slot] = slot_layer;
            return true;
        }
        let few = followed
            .and_then(|drawn| changes(&drawn.groups, &wires.still, FEW_CHANGES))
            .filter(|(removed, _)| removed.keys().all(|key| self.model_wire_edges.contains_key(key)));
        let tint = egui::Rgba::from(MODEL_WIRE_COLOR).to_array();
        let (wipe, redraw) = match &few {
            Some((removed, added)) => {
                let bounds = |key: &str| self.model_wire_edges.get(key).map(|edges| edges.bounds);
                let boxes: Vec<ViewBox> = removed
                    .iter()
                    .filter_map(|(key, placements)| Some((bounds(key)?, placements)))
                    .flat_map(|(own, placements)| {
                        placements
                            .iter()
                            .map(move |placement| view_box(&matrix, placement, own))
                    })
                    .collect();
                let margin = [0, 1].map(|axis| REDRAW_MARGIN * 2.0 / pixels[axis] as f32);
                let mut again = crossing(&wires.still, bounds, &matrix, &boxes, margin);
                for (key, placements) in added {
                    again.entry(key.clone()).or_default().extend(placements);
                }
                (
                    self.wire_batch(wires, removed, [0.0; 4]),
                    self.wire_batch(wires, &again, tint),
                )
            }
            None => (None, None),
        };
        let target = self.targets[slot].as_ref().expect("the view's target exists");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mallet wire layer"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &layer.view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if few.is_some() {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.model_line_pipeline);
            pass.set_bind_group(0, &target.uniform_group, &[]);
            if few.is_some() {
                for batch in [&wipe, &redraw].into_iter().flatten() {
                    self.draw_wires(&mut pass, batch);
                }
            } else if let Some((_, Some(batch))) = &self.model_wires.0 {
                self.draw_wires(&mut pass, batch);
            }
        }
        layer.drawn = Some(Drawn {
            matrix,
            key: wires.still_key,
            edges: wires.edges_version,
            groups: Arc::clone(&wires.still),
        });
        self.wire_layers[slot] = slot_layer;
        true
    }
}

/// The box around a model's own edges, as its lowest and highest corners.
pub(super) fn edge_bounds(edges: &[[DVec3; 2]]) -> (Vec3, Vec3) {
    let (mut low, mut high) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
    for point in edges.iter().flatten() {
        low = low.min(*point);
        high = high.max(*point);
    }
    (low.as_vec3() - Vec3::ONE, high.as_vec3() + Vec3::ONE)
}
