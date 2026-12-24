//! Occlusion culling for the camera views: leaving out chunks of brush faces and props
//! that sit wholly behind what the view already drew.
//!
//! After a frame is drawn, the box around every chunk and every cell of props in view is
//! drawn against that frame's depth buffer inside a GPU occlusion query, which counts the
//! pixels of the box nothing covered. The counts are read back without waiting, so they
//! arrive a frame or more later; boxes that had no pixel showing are then left out of the
//! following frames. A box that comes back into view passes its query, because hidden
//! boxes are still asked about every frame, and is drawn again from the frame after the
//! answer arrives.
//!
//! The answers are exact for the view they were measured in: the depth buffer holds
//! everything that hides anything, displacements, props and alpha-tested faces included.
//! While the camera moves they lag behind, so something coming out from behind a wall can
//! show a frame or two late.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use eframe::wgpu;
use glam::{Mat4, Vec3, Vec4};

use super::{Target, DEPTH_FORMAT};

/// Side length of the world cubes props are grouped into, each asked about as one box,
/// and of the finer cubes brushes are asked about in for the 2D views.
const CELL: f32 = 256.0;
/// How many [`CELL`] cubes span one chunk, which is 1024 units.
const CELLS_PER_CHUNK: i32 = 4;
/// How far a box is grown past what it holds before it is asked about, so a face lying
/// on the box's own side cannot hide the box.
pub(super) const MARGIN: f32 = 4.0;
/// Vertices in the triangles of one box.
const BOX_VERTICES: u32 = 36;
/// The corners of a box's twelve triangles, as indices into [`corners`].
const BOX_TRIANGLES: [usize; BOX_VERTICES as usize] = [
    0, 1, 3, 0, 3, 2, 4, 6, 7, 4, 7, 5, 0, 4, 5, 0, 5, 1, 2, 3, 7, 2, 7, 6, 0, 2, 6, 0, 6, 4, 1, 5, 7, 1, 7, 3,
];
const WAITING: u8 = 0;
const READY: u8 = 1;
const FAILED: u8 = 2;

const SHADER: &str = "
struct View {
    matrix: mat4x4<f32>,
    eye: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;

@vertex
fn vs_box(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return view.matrix * vec4<f32>(position, 1.0);
}
";

/// Something occlusion culling can leave out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Occludee {
    /// The brush faces of one chunk, by its cell.
    Chunk([i32; 3]),
    /// The props whose centres fall in one [`CELL`] cube of the world.
    Props([i32; 3]),
    /// The brushes and point entities whose centres fall in one [`CELL`] cube of the
    /// world. Nothing is left out of the 3D view by these, which are finer than chunks:
    /// they tell the 2D views what the camera sees.
    Brushes([i32; 3]),
}

/// The [`CELL`] cube the centre of a box falls in.
pub(super) fn cell(min: Vec3, max: Vec3) -> [i32; 3] {
    (((min + max) * 0.5) / CELL).floor().as_ivec3().to_array()
}

/// The eight corners of a box.
fn corners(min: Vec3, max: Vec3) -> [Vec3; 8] {
    std::array::from_fn(|index| {
        Vec3::new(
            if index & 1 == 0 { min.x } else { max.x },
            if index & 2 == 0 { min.y } else { max.y },
            if index & 4 == 0 { min.z } else { max.z },
        )
    })
}

/// What every slot's queries share: the pipeline that draws the boxes, the queries
/// themselves and the buffer their counts are first written to.
pub(super) struct Queries {
    pipeline: wgpu::RenderPipeline,
    set: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    /// The boxes' corners, written anew for every frame asked about, and how many bytes
    /// the buffer holds. Making a buffer per frame costs more than the queries do.
    boxes: Option<(wgpu::Buffer, u64)>,
}

impl Queries {
    pub(super) fn new(device: &wgpu::Device, uniform_layout: &wgpu::BindGroupLayout) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mallet occlusion shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet occlusion"),
            bind_group_layouts: &[uniform_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mallet occlusion boxes"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_box"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<[f32; 3]>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                }],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: None,
            multiview: None,
            cache: None,
        });
        let set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("mallet occlusion queries"),
            ty: wgpu::QueryType::Occlusion,
            count: wgpu::QUERY_SET_MAX_QUERIES,
        });
        let resolved = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mallet occlusion counts"),
            size: u64::from(wgpu::QUERY_SET_MAX_QUERIES) * u64::from(wgpu::QUERY_SIZE),
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            set,
            resolved,
            boxes: None,
        }
    }

    /// Draws every box of `asked` against the depth buffer of `target`, as that frame
    /// left it, and copies the counts into `counts`, a buffer from
    /// [`SlotOcclusion::counts_buffer`], to be read back. Returns `None` when there is
    /// nothing to ask about.
    pub(super) fn ask(
        &mut self,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        encoder: &mut wgpu::CommandEncoder,
        target: &Target,
        asked: Vec<(Occludee, Vec3, Vec3)>,
        counts: wgpu::Buffer,
    ) -> Option<Asked> {
        let depth_view = target.depth_view.as_ref()?;
        if asked.is_empty() {
            return None;
        }
        let vertices: Vec<[f32; 3]> = asked
            .iter()
            .flat_map(|(_, min, max)| {
                let corners = corners(*min, *max);
                BOX_TRIANGLES.map(|corner| corners[corner].to_array())
            })
            .collect();
        let bytes: &[u8] = bytemuck::cast_slice(&vertices);
        let needed = bytes.len() as u64;
        if self.boxes.as_ref().is_none_or(|(_, held)| *held < needed) {
            let held = needed.next_power_of_two();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mallet occlusion boxes"),
                size: held,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.boxes = Some((buffer, held));
        }
        let (boxes, _) = self.boxes.as_ref()?;
        queue.write_buffer(boxes, 0, bytes);
        let count = asked.len() as u32;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mallet occlusion"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: Some(&self.set),
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &target.uniform_group, &[]);
            pass.set_vertex_buffer(0, boxes.slice(..needed));
            for index in 0..count {
                pass.begin_occlusion_query(index);
                pass.draw(index * BOX_VERTICES..(index + 1) * BOX_VERTICES, 0..1);
                pass.end_occlusion_query();
            }
        }
        let size = u64::from(count) * u64::from(wgpu::QUERY_SIZE);
        encoder.resolve_query_set(&self.set, 0..count, &self.resolved, 0);
        encoder.copy_buffer_to_buffer(&self.resolved, 0, &counts, 0, size);
        Some(Asked {
            occludees: asked.into_iter().map(|(occludee, ..)| occludee).collect(),
            counts,
            size,
        })
    }
}

/// One frame's queries, encoded but not yet submitted.
pub(super) struct Asked {
    occludees: Vec<Occludee>,
    counts: wgpu::Buffer,
    /// How many bytes of `counts` this frame's counts fill.
    size: u64,
}

/// One frame's counts on their way back from the graphics card.
struct Readback {
    /// Counts up with every frame asked about, so an older answer never replaces a newer.
    serial: u64,
    /// What the frame showed, as [`SlotOcclusion::submitted`] was told.
    view: u64,
    occludees: Vec<Occludee>,
    counts: wgpu::Buffer,
    /// How many bytes of `counts` are mapped.
    size: u64,
    state: Arc<AtomicU8>,
}

/// What one viewport slot knows about what is hidden in its view.
#[derive(Default)]
pub(super) struct SlotOcclusion {
    /// What the latest answer found no pixel of.
    hidden: Arc<HashSet<Occludee>>,
    /// Counts up whenever [`Self::hidden`] changes, so the slot draws again.
    version: u64,
    serial: u64,
    waiting: Vec<Readback>,
    /// The view whose answer came back the same as what its frame already left out, so
    /// that frame was right and further answers for the same view need no waiting for.
    confirmed: Option<u64>,
    /// Buffers whose counts have been read, to be used again.
    spare: Vec<wgpu::Buffer>,
}

impl SlotOcclusion {
    /// Changes with what is hidden, for the signature a slot's image is reused by.
    pub(super) fn version(&self) -> u64 {
        self.version
    }

    /// What the latest answer found no pixel of.
    pub(super) fn hidden(&self) -> Arc<HashSet<Occludee>> {
        Arc::clone(&self.hidden)
    }

    /// Whether an answer that could change the picture is still on its way, so the slot
    /// should be looked at again soon. Answers for a view already confirmed do not
    /// count: a view that draws again for its own reasons would otherwise never rest.
    pub(super) fn pending(&self) -> bool {
        self.waiting.iter().any(|readback| Some(readback.view) != self.confirmed)
    }

    /// A buffer a frame's counts can be copied into and read back from.
    pub(super) fn counts_buffer(&mut self, device: &wgpu::Device) -> wgpu::Buffer {
        self.spare.pop().unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mallet occlusion readback"),
                size: u64::from(wgpu::QUERY_SET_MAX_QUERIES) * u64::from(wgpu::QUERY_SIZE),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
    }

    /// Forgets everything, for a view drawn without occlusion culling.
    pub(super) fn reset(&mut self) {
        self.hidden = Arc::default();
        self.waiting.clear();
        self.confirmed = None;
    }

    /// Takes in the newest answer that has arrived, if any. The graphics card is only
    /// asked when none has, as answers also arrive whenever anything is submitted to it.
    pub(super) fn poll(&mut self, device: &wgpu::Device) {
        if self.waiting.is_empty() {
            return;
        }
        let arrived = |readback: &Readback| readback.state.load(Ordering::Acquire) != WAITING;
        if !self.waiting.iter().any(arrived) {
            device.poll(wgpu::Maintain::Poll);
        }
        self.waiting.retain(|readback| readback.state.load(Ordering::Acquire) != FAILED);
        let Some(newest) = self
            .waiting
            .iter()
            .filter(|readback| readback.state.load(Ordering::Acquire) == READY)
            .map(|readback| readback.serial)
            .max()
        else {
            return;
        };
        let mut hidden = HashSet::new();
        let mut view = None;
        for readback in self.waiting.iter().filter(|readback| readback.serial == newest) {
            view = Some(readback.view);
            let bytes = readback.counts.slice(..readback.size).get_mapped_range();
            let (counts, _) = bytes.as_chunks::<{ wgpu::QUERY_SIZE as usize }>();
            for (occludee, count) in readback.occludees.iter().zip(counts) {
                if u64::from_le_bytes(*count) == 0 {
                    hidden.insert(*occludee);
                }
            }
        }
        let (read, waiting) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|readback| readback.serial == newest);
        self.waiting = waiting;
        self.waiting.retain(|readback| readback.serial > newest);
        for readback in read {
            readback.counts.unmap();
            self.spare.push(readback.counts);
        }
        self.confirmed = if self.replace(hidden) { None } else { view };
    }

    /// Starts reading back the counts of a frame that has just been submitted; `None`
    /// is a frame with nothing to ask about, which hides nothing. `view` stands for
    /// everything the frame's depth buffer came from: the camera, the map and what of
    /// it is drawn.
    pub(super) fn submitted(&mut self, asked: Option<Asked>, view: u64) {
        self.serial += 1;
        let Some(Asked { occludees, counts, size }) = asked else {
            self.waiting.clear();
            self.confirmed = if self.replace(HashSet::new()) { None } else { Some(view) };
            return;
        };
        let state = Arc::new(AtomicU8::new(WAITING));
        let arrived = Arc::clone(&state);
        counts.slice(..size).map_async(wgpu::MapMode::Read, move |result| {
            arrived.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
        });
        self.waiting.push(Readback {
            serial: self.serial,
            view,
            occludees,
            counts,
            size,
            state,
        });
    }

    /// Takes `hidden` as what is hidden, and says whether that changed anything.
    fn replace(&mut self, hidden: HashSet<Occludee>) -> bool {
        let changed = hidden != *self.hidden;
        if changed {
            self.hidden = Arc::new(hidden);
            self.version += 1;
        }
        changed
    }

    /// Starts a frame's culling with what is known to be hidden, for a view seen through
    /// `matrix` from `eye`, with its near plane `near` units away.
    pub(super) fn frame(&self, matrix: Mat4, near: f32, eye: Vec3) -> Frame {
        Frame {
            hidden: Arc::clone(&self.hidden),
            matrix,
            near,
            eye,
            chunks: Vec::new(),
            prop_cells: HashMap::new(),
            brushes: Vec::new(),
        }
    }
}

/// One frame's culling: what to leave out of it, and the boxes to ask about once it is
/// drawn.
pub(super) struct Frame {
    hidden: Arc<HashSet<Occludee>>,
    matrix: Mat4,
    near: f32,
    eye: Vec3,
    chunks: Vec<(Occludee, Vec3, Vec3)>,
    /// The box around every prop in view in each cell, hidden ones included, so a hidden
    /// cell keeps being asked about and can come back.
    prop_cells: HashMap<[i32; 3], (Vec3, Vec3)>,
    /// The boxes around the brushes of the cells in view, when the 2D views ask.
    brushes: Vec<(Occludee, Vec3, Vec3)>,
}

impl Frame {
    /// Whether the chunk in `cell`, with its faces inside `min` to `max` and in view, is
    /// hidden; either way it is asked about after this frame.
    pub(super) fn chunk_hidden(&mut self, cell: [i32; 3], min: Vec3, max: Vec3) -> bool {
        let occludee = Occludee::Chunk(cell);
        self.chunks.push((occludee, min, max));
        self.hidden.contains(&occludee) && !self.crosses_near(min, max)
    }

    /// Whether a prop in view inside `min` to `max` is hidden. A selected prop never is.
    pub(super) fn prop_hidden(&mut self, min: Vec3, max: Vec3, selected: bool) -> bool {
        let cell = cell(min, max);
        self.prop_cells
            .entry(cell)
            .and_modify(|(low, high)| {
                *low = low.min(min);
                *high = high.max(max);
            })
            .or_insert((min, max));
        !selected && self.hidden.contains(&Occludee::Props(cell)) && !self.crosses_near(min, max)
    }

    /// Asks after this frame about the brushes of `cell`, which are inside `min` to
    /// `max` and in view. A cell of a chunk already known to be hidden is not asked
    /// about, as the chunk speaks for it; that leaves the queries for cells in doubt.
    pub(super) fn ask_brushes(&mut self, cell: [i32; 3], min: Vec3, max: Vec3) {
        let chunk = cell.map(|axis| axis.div_euclid(CELLS_PER_CHUNK));
        if !self.hidden.contains(&Occludee::Chunk(chunk)) {
            self.brushes.push((Occludee::Brushes(cell), min, max));
        }
    }

    /// Whether any of a box, grown by [`MARGIN`], is nearer than the near plane. Such a
    /// box is cut open where it is drawn, so its query cannot be trusted and it always
    /// counts as showing.
    fn crosses_near(&self, min: Vec3, max: Vec3) -> bool {
        corners(min - MARGIN, max + MARGIN)
            .iter()
            .any(|corner| (self.matrix * Vec4::from((*corner, 1.0))).w < self.near)
    }

    /// The boxes to ask about, grown by [`MARGIN`], and how many were left out because
    /// one set of queries holds no more. The nearest are asked about, in an order that
    /// does not change from frame to frame: asking about a different few each frame
    /// would change what is hidden every frame, and the view would never rest. Anything
    /// left out counts as showing.
    pub(super) fn boxes(self) -> (Vec<(Occludee, Vec3, Vec3)>, usize) {
        let props = self
            .prop_cells
            .iter()
            .map(|(cell, (min, max))| (Occludee::Props(*cell), *min, *max));
        let mut boxes: Vec<(f32, Occludee, Vec3, Vec3)> = self
            .chunks
            .iter()
            .copied()
            .chain(props)
            .chain(self.brushes.iter().copied())
            .filter(|(_, min, max)| !self.crosses_near(*min, *max))
            .map(|(occludee, min, max)| (((min + max) * 0.5).distance_squared(self.eye), occludee, min, max))
            .collect();
        boxes.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let left_out = boxes.len().saturating_sub(wgpu::QUERY_SET_MAX_QUERIES as usize);
        boxes.truncate(wgpu::QUERY_SET_MAX_QUERIES as usize);
        let boxes = boxes
            .into_iter()
            .map(|(_, occludee, min, max)| (occludee, min - MARGIN, max + MARGIN))
            .collect();
        (boxes, left_out)
    }
}
