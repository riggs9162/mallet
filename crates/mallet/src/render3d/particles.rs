//! The particle systems of `info_particle_system` entities in the 3D views: runs those in
//! sight and draws them, in the map and in its 3D skybox.
//!
//! What costs time is only done for systems in view: one out of sight stands still, as
//! the game puts systems to sleep that are not drawn. Everything a system needs, its
//! program, textures and sprite sheets, is loaded on a worker thread the first time an
//! entity plays it.

mod geometry;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use eframe::wgpu::{self, util::DeviceExt};
use glam::{DVec3, Mat4, Vec3, Vec4};
use mallet_content::{MaterialLoader, ParticleBlend, ParticleMaps, ParticleMaterial, ParticleShader, Sheet};
use mallet_particles::sim::{Axes, EmptyWorld, Hit, Particle, Program, System, World};
use mallet_vmf::geometry::Bounds;
use mallet_vmf::particles::{Anchor, ParticleEntity};

use super::sprites::SpriteLighting;
use super::{box_visible, texture_view, Overlay, Renderer3D, Scene, COLOR_FORMAT, DEPTH_FORMAT, SELECTION_TINT};
use crate::config::ParticleShow;
use crate::particles::Effects;
use crate::scene::{Owner, WireMesh};
use crate::view3d::Camera3D;
use geometry::{Eye, Look, Quad};

/// The longest step, in seconds, taken at once, so a view that was not redrawn for a
/// while does not jump.
const MAX_STEP: f64 = 0.1;
/// How long, in seconds, systems are kept while particles are switched off.
const IDLE_SECONDS: f64 = 5.0;
/// How far a system that never ends is run on before it is first shown, so it looks as it
/// does once a player has reached it, and the steps this takes.
const RUN_IN: f32 = 4.0;
const RUN_IN_STEP: f32 = 0.05;
/// How long a selected system that has ended waits before it plays again.
const REPLAY_DELAY: f64 = 0.7;
/// How many maps' effects are set aside while another map is shown.
const MAPS_ASIDE: usize = 2;
/// The alpha up to which `SpriteCard` leaves a pixel out.
const CARD_ALPHA_TEST: f32 = 0.01;
/// How far around a system's particles the brushes are gathered it may bounce off.
const WORLD_REACH: f64 = 512.0;
/// How opaque a particle has to be to be clicked, and how much of its radius counts.
const CLICK_ALPHA: f32 = 0.3;
const CLICK_RADIUS: f32 = 0.35;
/// How opaque a particle has to be, how much of its radius its picture fills, and how many
/// of a hundred count, for the box a preview is framed by.
const SEEN_ALPHA: f32 = 0.06;
const SEEN_RADIUS: f32 = 0.7;
const STRAY_SHARE: usize = 95;
/// Numbers in the uniform of a view and of a material, as `particles.wgsl` lists them.
const VIEW_LEN: usize = 20;
const MATERIAL_LEN: usize = 12;

const BLEND_FRAMES: u32 = 1;
const DUAL_SEQUENCE: u32 = 2;
const BRIGHTER_FRAME: u32 = 4;
const BRIGHTER_SECOND: u32 = 8;
const COLOR_RAMP: u32 = 16;
const GREEN_ALPHA: u32 = 32;
const REFRACTS: u32 = 64;

/// How the 3D views play particle systems.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParticlePlayback {
    pub paused: bool,
    /// How many times faster than in the game they run.
    pub speed: f64,
    /// The most particles shown at once. Systems past it are left out, the farthest first.
    pub most: usize,
    /// How far away a system may be, in units; 0 for as far as the game shows it.
    pub distance: f64,
    /// Changes when all systems are to start over.
    pub restarts: u64,
}

impl Default for ParticlePlayback {
    fn default() -> Self {
        Self {
            paused: false,
            speed: 1.0,
            most: 20_000,
            distance: 0.0,
            restarts: 0,
        }
    }
}

/// A material on the graphics card.
struct GpuMaterial {
    material: ParticleMaterial,
    sheet: Option<Sheet>,
    height: f32,
    bind_group: wgpu::BindGroup,
}

/// A system's program with the materials it and its children need, as a worker loaded them.
struct Prepared {
    name: String,
    program: Option<Arc<Program>>,
    materials: Vec<(String, ParticleMaterial, Option<ParticleMaps>)>,
}

/// One entity's running system.
struct Playing {
    effect: String,
    system: System,
    /// Where the entity's keys put it, to tell a change.
    entity: ParticleEntity,
    /// When a system that has ended starts again.
    replay_at: Option<f64>,
    /// The time it was last in a view and ran.
    seen: f64,
    bounds: (Vec3, Vec3),
    walls: Option<(u64, Walls)>,
}

/// What a view of the particles has to draw.
#[derive(Default)]
pub(super) struct FrameParticles {
    quads: Option<wgpu::Buffer>,
    /// The material, whether surfaces in front hide it, and the pictures drawn with it.
    batches: Vec<(String, bool, Range<u32>)>,
    /// Whether any bends what is behind it, which takes a copy of the view.
    refracts: bool,
    /// Whether any of them moves, so the view is redrawn while it shows them.
    pub moves: bool,
}

impl FrameParticles {
    pub(super) fn is_empty(&self) -> bool {
        self.batches.is_empty()
    }
}

/// Where particles are drawn: in the map or in its 3D skybox.
#[derive(Clone, Copy)]
pub(super) struct ParticleView<'a> {
    pub matrix: Mat4,
    pub eye: Vec3,
    pub planes: &'a [Vec4; 6],
    pub far: f64,
    /// The skybox's room, when this is the skybox's view, and how much larger it looks.
    pub skybox: Option<(&'a Bounds, f64)>,
}

struct Pipelines {
    view_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    /// Hidden behind surfaces in front, and drawn over everything.
    draws: [wgpu::RenderPipeline; 2],
    /// The same for materials that multiply what is behind them.
    multiplies: [wgpu::RenderPipeline; 2],
    sampler: wgpu::Sampler,
    /// Stops at the edges of the view.
    edge_sampler: wgpu::Sampler,
    white: wgpu::TextureView,
}

/// All that [`Renderer3D`] keeps about particles.
#[derive(Default)]
pub(super) struct ParticleState {
    effects: Arc<Effects>,
    playback: ParticlePlayback,
    playing: HashMap<u32, Playing>,
    /// Each effect the map names, by name in lower case; `None` when it cannot be played.
    programs: HashMap<String, Option<Arc<Program>>>,
    materials: HashMap<String, Option<GpuMaterial>>,
    loading: HashSet<String>,
    incoming: Vec<mpsc::Receiver<Prepared>>,
    pipelines: Option<Pipelines>,
    time: f64,
    /// Since when particles have been switched off or absent.
    idle_since: Option<f64>,
    /// Seconds the systems have been running, which turning brushes go by.
    clock: f64,
    /// The mesh of each particle entity, for the geometry generation they were found in.
    meshes: Option<(u64, HashMap<u32, usize>)>,
}

/// The solid brushes near a system, for the particles that bounce off them.
#[derive(Default)]
struct Walls {
    brushes: Vec<(Bounds, Vec<(DVec3, f64)>)>,
    viewer: Vec3,
}

impl World for Walls {
    fn trace(&self, from: Vec3, to: Vec3) -> Option<Hit> {
        let (start, end) = (from.as_dvec3(), to.as_dvec3());
        let along = end - start;
        let mut nearest: Option<(f64, DVec3)> = None;
        for (bounds, planes) in &self.brushes {
            let (low, high) = (start.min(end), start.max(end));
            if low.cmpgt(bounds.max).any() || high.cmplt(bounds.min).any() {
                continue;
            }
            let (mut enter, mut leave, mut normal) = (f64::NEG_INFINITY, 1.0, DVec3::Z);
            for (facing, distance) in planes {
                let height = facing.dot(start) - distance;
                let change = facing.dot(along);
                if change.abs() < 1e-9 {
                    if height > 0.0 {
                        leave = f64::NEG_INFINITY;
                    }
                } else if change < 0.0 {
                    let share = -height / change;
                    if share > enter {
                        (enter, normal) = (share, *facing);
                    }
                } else {
                    leave = leave.min(-height / change);
                }
            }
            if enter >= 0.0 && enter <= leave && nearest.is_none_or(|(share, _)| enter < share) {
                nearest = Some((enter, normal));
            }
        }
        nearest.map(|(share, normal)| Hit {
            fraction: share as f32,
            position: (start + along * share).as_vec3(),
            normal: normal.as_vec3(),
        })
    }

    fn viewer(&self) -> Vec3 {
        self.viewer
    }
}

/// Loads what the effect `name` needs, on a worker thread.
fn prepare(name: String, effects: &Effects, loader: &MaterialLoader, blocks: bool) -> Prepared {
    let mut materials: Vec<(String, ParticleMaterial, Option<ParticleMaps>)> = Vec::new();
    for effect in effects.family(&name) {
        let key = effect.definition.material();
        if materials.iter().all(|(known, ..)| *known != key) {
            if let Some(material) = loader.particle_material(&key) {
                let maps = loader.particle_maps(&material, blocks);
                materials.push((key, material, maps));
            }
        }
    }
    let find = |name: &str| effects.get(name).map(|effect| Arc::clone(&effect.definition));
    let sequences = |key: &str| {
        let maps = materials.iter().find(|(known, ..)| known == key).and_then(|(.., maps)| maps.as_ref());
        let sheet = maps.and_then(|maps| maps.sheet.as_ref());
        sheet.map_or_else(Vec::new, |sheet| sheet.sequences.iter().map(|sequence| sequence.duration).collect())
    };
    Prepared {
        program: Program::new(&name, &find, &sequences),
        name,
        materials,
    }
}

impl ParticleState {
    /// Takes in what the workers have loaded, waiting for it until `deadline`.
    fn poll(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, deadline: Option<Instant>) {
        let mut left = Vec::new();
        for batch in std::mem::take(&mut self.incoming) {
            loop {
                let left_until = |deadline: Instant| deadline.saturating_duration_since(Instant::now());
                let wait = deadline.map_or(Duration::ZERO, left_until);
                match batch.recv_timeout(wait) {
                    Ok(prepared) => self.take(device, queue, prepared),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        left.push(batch);
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        }
        self.incoming = left;
        if self.incoming.is_empty() {
            for name in self.loading.drain() {
                self.programs.entry(name).or_insert(None);
            }
        }
    }

    fn take(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, prepared: Prepared) {
        let pipelines = self.pipelines.get_or_insert_with(|| Pipelines::new(device, queue));
        for (key, material, maps) in prepared.materials {
            self.materials
                .entry(key)
                .or_insert_with(|| maps.map(|maps| pipelines.upload(device, queue, material, maps)));
        }
        self.loading.remove(&prepared.name);
        self.programs.insert(prepared.name, prepared.program);
    }

    /// Starts loading the effects of `wanted` that are not there yet.
    fn load(&mut self, wanted: impl Iterator<Item = String>, loader: &MaterialLoader, blocks: bool) {
        let mut names: Vec<String> = wanted
            .filter(|name| !self.programs.contains_key(name) && !self.loading.contains(name))
            .collect();
        names.sort();
        names.dedup();
        if names.is_empty() {
            return;
        }
        self.loading.extend(names.iter().cloned());
        let (sender, receiver) = mpsc::channel();
        let (effects, loader) = (Arc::clone(&self.effects), loader.clone());
        let started = std::thread::Builder::new().name("mallet effects".to_owned()).spawn(move || {
            for name in names {
                if sender.send(prepare(name, &effects, &loader, blocks)).is_err() {
                    return;
                }
            }
        });
        if started.is_ok() {
            self.incoming.push(receiver);
        }
    }
}

impl Pipelines {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("particles.wgsl"));
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let picture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let filtered = wgpu::TextureSampleType::Float { filterable: true };
        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet particle view"),
            entries: &[uniform(0), picture(1, wgpu::TextureSampleType::Depth), picture(2, filtered), sampler(3)],
        });
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mallet particle material"),
            entries: &[picture(0, filtered), sampler(1), uniform(2), picture(3, filtered)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mallet particles"),
            bind_group_layouts: &[&view_layout, &material_layout],
            push_constant_ranges: &[],
        });
        const ATTRIBUTES: [wgpu::VertexAttribute; 12] = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32x3, 4 => Float32x4, 11 => Float32x4,
            5 => Float32x4, 6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4, 10 => Float32x4
        ];
        let twice_product = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Dst,
            dst_factor: wgpu::BlendFactor::Src,
            operation: wgpu::BlendOperation::Add,
        };
        let multiply = wgpu::BlendState {
            color: twice_product,
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let cover = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;
        let draw = |depth_test: bool, blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("mallet particles"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_particle"),
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Quad>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &ATTRIBUTES,
                    }],
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: false,
                    depth_compare: if depth_test {
                        wgpu::CompareFunction::LessEqual
                    } else {
                        wgpu::CompareFunction::Always
                    },
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_particle"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                multiview: None,
                cache: None,
            })
        };
        Self {
            draws: [draw(true, cover), draw(false, cover)],
            multiplies: [draw(true, multiply), draw(false, multiply)],
            view_layout,
            material_layout,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("mallet particles"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            edge_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("mallet view behind particles"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            white: texture_view(device, queue, &super::flat(eframe::egui::Color32::WHITE, 1), false),
        }
    }

    fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        material: ParticleMaterial,
        maps: ParticleMaps,
    ) -> GpuMaterial {
        let refracts = material.shader == ParticleShader::Refract;
        let picture = texture_view(device, queue, &maps.base, !refracts);
        let ramp = maps.ramp.as_ref().map(|ramp| texture_view(device, queue, ramp, true));
        let flags = [
            (material.blend_frames, BLEND_FRAMES),
            (material.dual_sequence, DUAL_SEQUENCE),
            (material.brighter_frame[0], BRIGHTER_FRAME),
            (material.brighter_frame[1], BRIGHTER_SECOND),
            (ramp.is_some(), COLOR_RAMP),
            (material.green_alpha, GREEN_ALPHA),
            (refracts, REFRACTS),
        ]
        .into_iter()
        .filter(|(set, _)| *set)
        .fold(0, |flags, (_, flag)| flags | flag);
        let blend = match material.blend {
            ParticleBlend::Mix => 0.0,
            ParticleBlend::Add => 1.0,
            ParticleBlend::AddOver => 2.0,
            ParticleBlend::Opaque => 3.0,
            ParticleBlend::Multiply { twice: true } => 4.0,
            ParticleBlend::Multiply { twice: false } => 5.0,
        };
        let card = material.shader == ParticleShader::SpriteCard;
        let mut numbers = [0.0; MATERIAL_LEN];
        numbers[..4].copy_from_slice(&material.tint);
        let extras = if refracts {
            [material.refract_amount, f32::from(u8::from(material.blurs))]
        } else {
            [material.add_self, material.add_second]
        };
        numbers[4..8].copy_from_slice(&[blend, material.overbright, extras[0], extras[1]]);
        numbers[8..].copy_from_slice(&[
            material.depth_blend.unwrap_or(0.0),
            flags as f32,
            f32::from(material.sequence_blend),
            if card { CARD_ALPHA_TEST } else { 0.0 },
        ]);
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet particle material"),
            contents: bytemuck::cast_slice(&numbers),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mallet particle material"),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&picture),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(ramp.as_ref().unwrap_or(&self.white)),
                },
            ],
        });
        GpuMaterial {
            material,
            sheet: maps.sheet,
            height: maps.base.height as f32,
            bind_group,
        }
    }
}

/// Where an anchor puts a control point now.
fn placed(anchor: &Anchor, clock: f64) -> (Vec3, Axes) {
    let (origin, turned) = anchor.at(clock);
    let axes = Axes::from_angles(anchor.angles.as_vec3());
    let turn = |direction: Vec3| (turned * direction.as_dvec3()).as_vec3();
    let axes = Axes {
        forward: turn(axes.forward),
        right: turn(axes.right),
        up: turn(axes.up),
    };
    (origin.as_vec3(), axes)
}

impl Playing {
    fn new(entity: &ParticleEntity, program: &Arc<Program>, clock: f64, world: &dyn World) -> Self {
        let mut playing = Self {
            effect: entity.effect.to_ascii_lowercase(),
            system: System::new(program, entity.entity as i32 & 0xfff),
            entity: entity.clone(),
            replay_at: None,
            seen: f64::NEG_INFINITY,
            bounds: (Vec3::ZERO, Vec3::ZERO),
            walls: None,
        };
        playing.start(clock, world);
        playing
    }

    /// Runs a system that goes on for ever on to where it usually is, and works out the
    /// room it takes.
    fn start(&mut self, clock: f64, world: &dyn World) {
        self.place(clock, |origin| origin);
        if self.system.program().is_endless() {
            for _ in 0..(RUN_IN / RUN_IN_STEP) as usize {
                self.system.advance(RUN_IN_STEP, world);
            }
        }
        self.bounds = self.system.bounds();
    }

    /// Puts the control points where the map has them at `clock`; `moved` is what a drag
    /// makes of the entity's own place.
    fn place(&mut self, clock: f64, moved: impl Fn(DVec3) -> DVec3) {
        let own = Anchor {
            origin: moved(self.entity.anchor.origin),
            ..self.entity.anchor.clone()
        };
        let (origin, axes) = placed(&own, clock);
        self.system.set_point(0, origin, axes);
        for point in &self.entity.points {
            if let Some(anchor) = &point.anchor {
                let (position, axes) = placed(anchor, clock);
                self.system.set_point(point.index, position, axes);
            }
        }
        for (index, parent) in &self.entity.parents {
            self.system.set_point_parent(*index, *parent);
        }
    }
}

impl Renderer3D {
    /// Turns to the particle systems of a map. What runs of the maps shown just before is
    /// set aside and goes on when they come back, as the window and connected programs can
    /// show maps in turns.
    pub fn set_particle_effects(&mut self, effects: &Arc<Effects>) {
        let state = self.particles.get_mut();
        if Arc::ptr_eq(&state.effects, effects) {
            return;
        }
        let at = self.particles_aside.iter().position(|aside| Arc::ptr_eq(&aside.effects, effects));
        let mut next = at.map(|at| self.particles_aside.swap_remove(at)).unwrap_or_else(|| ParticleState {
            effects: Arc::clone(effects),
            ..Default::default()
        });
        next.playback = state.playback;
        next.pipelines = state.pipelines.take();
        self.particles_aside.push(std::mem::replace(state, next));
        if self.particles_aside.len() > MAPS_ASIDE {
            self.particles_aside.remove(0);
        }
        self.particles_version += 1;
    }

    /// Drops everything loaded for particle systems, as when another game is mounted.
    pub(super) fn forget_particles(&mut self) {
        self.particles_aside.clear();
        let state = self.particles.get_mut();
        *state = ParticleState {
            effects: Arc::clone(&state.effects),
            playback: state.playback,
            pipelines: state.pipelines.take(),
            ..Default::default()
        };
        self.particles_version += 1;
    }

    /// Loads the effects again when a material of theirs uses one of the `changed` files.
    pub(super) fn reload_changed_particles(&mut self, changed: &HashSet<String>, loader: &MaterialLoader) {
        if self.particles.get_mut().materials.keys().any(|key| loader.uses_any(key, changed)) {
            self.forget_particles();
        }
    }

    /// Says how particle systems are played.
    pub fn set_particle_playback(&mut self, playback: ParticlePlayback) {
        let state = self.particles.get_mut();
        if state.playback.restarts != playback.restarts {
            state.playing.clear();
            state.clock = 0.0;
        }
        if state.playback != playback {
            state.playback = playback;
            self.particles_version += 1;
        }
    }

    /// Starts every system over.
    pub fn restart_particles(&mut self) {
        let state = self.particles.get_mut();
        state.playback.restarts += 1;
        state.playing.clear();
        state.clock = 0.0;
        self.particles_version += 1;
    }

    /// What [`ParticlePlayback::restarts`] is now.
    pub fn particle_restarts(&self) -> u64 {
        self.particles.borrow().playback.restarts
    }

    /// Runs every system on by `seconds` at once.
    pub fn skip_particles(&mut self, seconds: f64) {
        let state = self.particles.get_mut();
        let steps = (seconds / f64::from(RUN_IN_STEP)).ceil().max(0.0) as usize;
        for _ in 0..steps {
            let step = seconds / steps as f64;
            state.clock += step;
            for playing in state.playing.values_mut() {
                playing.place(state.clock, |origin| origin);
                playing.system.advance(step as f32, &EmptyWorld);
                playing.bounds = playing.system.bounds();
            }
        }
        self.particles_version += 1;
    }

    /// How many particles there are in all systems.
    pub fn particle_count(&self) -> usize {
        self.particles.borrow().playing.values().map(|playing| playing.system.particle_count()).sum()
    }

    /// Whether every system that was started has ended and left no particle.
    pub fn particles_finished(&self) -> bool {
        let state = self.particles.borrow();
        !state.playing.is_empty() && state.playing.values().all(|playing| playing.system.is_finished())
    }

    /// The box around the particles that can be seen, when there are any, without the few
    /// that stray far from the rest.
    pub fn particle_bounds(&self) -> Option<(Vec3, Vec3)> {
        let state = self.particles.borrow();
        let systems = state.playing.values().flat_map(|playing| playing.system.all());
        let seen: Vec<(Vec3, f32)> = systems
            .flat_map(|system| system.particles())
            .filter(|particle| particle.alpha > SEEN_ALPHA)
            .map(|particle| (particle.position, particle.radius.abs() * SEEN_RADIUS))
            .collect();
        let edge = |axis: usize, sign: f32| {
            let mut edges: Vec<f32> = seen.iter().map(|(place, radius)| place[axis] * sign + radius).collect();
            edges.sort_by(f32::total_cmp);
            edges[(edges.len() - 1) * STRAY_SHARE / 100] * sign
        };
        (!seen.is_empty()).then(|| {
            let corner = |sign: f32| Vec3::new(edge(0, sign), edge(1, sign), edge(2, sign));
            let (low, high) = (corner(-1.0), corner(1.0));
            (low.min(high), high.max(low))
        })
    }

    /// The entities whose effects a ray meets in the map, nearest first, with how far away:
    /// those last drawn with a particle that is easy to see close to the ray.
    pub fn particles_hit(&self, scene: &Scene, origin: DVec3, direction: DVec3) -> Vec<(u32, f64)> {
        let state = self.particles.borrow();
        let room = self.skybox.as_ref().and_then(|skybox| skybox.room());
        let (start, ahead) = (origin.as_vec3(), direction.normalize_or_zero().as_vec3());
        let meets = |particle: &Particle| {
            let along = (particle.position - start).dot(ahead);
            let aside = particle.position.distance_squared(start + ahead * along);
            let reach = particle.radius * CLICK_RADIUS;
            (along > 0.0 && particle.alpha > CLICK_ALPHA && aside < reach * reach).then_some(along)
        };
        let mut hits: Vec<(u32, f64)> = scene
            .particles
            .iter()
            .filter(|entity| !room.is_some_and(|room| super::skybox3d::contains(room, entity.anchor.origin)))
            .filter_map(|entity| {
                let playing = state.playing.get(&entity.entity).filter(|playing| playing.seen >= state.time - MAX_STEP)?;
                let systems = playing.system.all().into_iter();
                let nearest = systems.flat_map(|system| system.particles()).filter_map(meets).min_by(f32::total_cmp)?;
                Some((entity.owner(), f64::from(nearest)))
            })
            .collect();
        hits.sort_by(|a, b| a.1.total_cmp(&b.1));
        hits
    }

    /// Another renderer on the same graphics card.
    pub fn sibling(&self) -> Self {
        Self::new(&self.device, &self.queue, self.sprite_pipelines.gamma_view())
    }

    /// How many effects are being loaded.
    pub(super) fn particles_loading(&self) -> usize {
        self.particles.borrow().loading.len()
    }

    /// Takes in loaded effects, waiting for them until `deadline`.
    pub(super) fn poll_particles(&mut self, deadline: Option<Instant>) {
        let state = self.particles.get_mut();
        let before = state.programs.len();
        state.poll(&self.device, &self.queue, deadline);
        if state.programs.len() != before {
            self.particles_version += 1;
        }
    }

    /// Loads the effects the map plays and brings the running ones up to the map.
    pub(super) fn update_particles(&mut self, scene: &Scene, show: ParticleShow, loader: Option<&MaterialLoader>) {
        let now = self.started.elapsed().as_secs_f64();
        let state = self.particles.get_mut();
        let step = (now - state.time).clamp(0.0, MAX_STEP);
        state.time = now;
        if show == ParticleShow::Off || scene.particles.is_empty() {
            if state.idle_since.is_none() {
                state.idle_since = Some(now);
            } else if state.idle_since.is_some_and(|since| now - since > IDLE_SECONDS) {
                state.playing.clear();
            }
            return;
        }
        state.idle_since = None;
        if !state.playback.paused {
            state.clock += step * state.playback.speed;
        }
        if let Some(loader) = loader.filter(|_| !state.effects.is_empty()) {
            let wanted = scene.particles.iter().map(|entity| entity.effect.to_ascii_lowercase());
            let known = Arc::clone(&state.effects);
            state.load(wanted.filter(|name| known.get(name).is_some()), loader, self.blocks);
        }
        if state.meshes.as_ref().is_none_or(|(generation, _)| *generation != scene.geometry_generation) {
            let owners: HashSet<u32> = scene.particles.iter().map(ParticleEntity::owner).collect();
            let mut meshes = HashMap::new();
            for (index, mesh) in scene.meshes.iter().enumerate() {
                if let Some(Owner::Entity(id)) = mesh.owner {
                    if owners.contains(&id) {
                        meshes.entry(id).or_insert(index);
                    }
                }
            }
            state.meshes = Some((scene.geometry_generation, meshes));
            let entities: HashMap<u32, &ParticleEntity> =
                scene.particles.iter().map(|entity| (entity.entity, entity)).collect();
            state.playing.retain(|id, playing| match entities.get(id) {
                Some(entity) if entity.effect.eq_ignore_ascii_case(&playing.effect) => {
                    if playing.entity != **entity {
                        playing.entity = (*entity).clone();
                    }
                    true
                }
                _ => false,
            });
        }
    }

    /// Runs the systems `view` can see on and turns their particles into pictures, those
    /// of the farthest system first. `lighting` is set for the lighting preview.
    pub(super) fn frame_particles(
        &self,
        scene: &Scene,
        overlay: &Overlay,
        camera: &Camera3D,
        view: &ParticleView<'_>,
        skybox: Option<&Bounds>,
        show: ParticleShow,
        lighting: Option<SpriteLighting>,
    ) -> FrameParticles {
        let mut state = self.particles.borrow_mut();
        if show == ParticleShow::Off || scene.particles.is_empty() || state.programs.is_empty() {
            return FrameParticles::default();
        }
        self.draw_particles(&mut state, scene, overlay, camera, view, skybox, show, lighting)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_particles(
        &self,
        state: &mut ParticleState,
        scene: &Scene,
        overlay: &Overlay,
        camera: &Camera3D,
        view: &ParticleView<'_>,
        skybox: Option<&Bounds>,
        show: ParticleShow,
        lighting: Option<SpriteLighting>,
    ) -> FrameParticles {
        let clock = state.clock;
        let mut shown: Vec<(f32, u32, bool)> = Vec::new();
        let mut moves = false;
        for entity in &scene.particles {
            let Some(Some(program)) = state.programs.get(&entity.effect.to_ascii_lowercase()) else {
                continue;
            };
            let mesh = state
                .meshes
                .as_ref()
                .and_then(|(_, meshes)| meshes.get(&entity.owner()))
                .and_then(|index| scene.meshes.get(*index));
            let selected = mesh.is_some_and(|mesh| mesh.selected);
            if mesh.is_none() || (!selected && (show == ParticleShow::Selected || !entity.starts_active)) {
                continue;
            }
            let in_skybox = skybox.is_some_and(|room| super::skybox3d::contains(room, entity.anchor.origin));
            if in_skybox != view.skybox.is_some() {
                continue;
            }
            let world = Walls {
                viewer: view.eye,
                ..Walls::default()
            };
            let playing = state
                .playing
                .entry(entity.entity)
                .or_insert_with(|| Playing::new(entity, program, clock, &world));
            let (mut min, mut max) = playing.bounds;
            let dragged = mesh
                .and_then(|mesh| mesh.appearance(overlay).1)
                .filter(|_| selected && entity.instance.is_none());
            let origin = entity.anchor.at(clock).0.as_vec3();
            if entity.moves() || dragged.is_some() {
                let grown = Vec3::splat((max - min).max_element());
                (min, max) = (min.min(origin) - grown, max.max(origin) + grown);
            }
            let distance = view.eye.clamp(min, max).distance(view.eye);
            let farthest = match state.playback.distance {
                limit if limit > 0.0 && view.skybox.is_none() => (limit as f32).min(program.draw_distance),
                _ => program.draw_distance,
            };
            if distance > farthest || !box_visible(view.planes, min, max) {
                continue;
            }
            let since = state.time - playing.seen;
            let step = if state.playback.paused { 0.0 } else { since.clamp(0.0, MAX_STEP) * state.playback.speed };
            playing.place(clock, |origin| dragged.as_ref().map_or(origin, |remap| remap.apply(origin)));
            if program.traces() {
                let current = scene.geometry_generation;
                if playing.walls.as_ref().is_none_or(|(generation, _)| *generation != current) {
                    playing.walls = Some((current, self.walls_near(scene, playing.bounds)));
                }
            }
            let world = match &mut playing.walls {
                Some((_, walls)) => {
                    walls.viewer = view.eye;
                    &*walls
                }
                None => &world,
            };
            playing.system.advance(step as f32, world);
            playing.seen = state.time;
            if playing.system.is_finished() && selected {
                let at = *playing.replay_at.get_or_insert(state.time + REPLAY_DELAY);
                if state.time >= at {
                    playing.system = System::new(program, entity.entity as i32 & 0xfff);
                    playing.replay_at = None;
                }
                moves |= !state.playback.paused;
            }
            playing.bounds = playing.system.bounds();
            moves |= !state.playback.paused && !playing.system.is_finished();
            shown.push((view.eye.distance_squared(playing.system.points()[0].position), entity.entity, selected));
        }
        shown.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut left = state.playback.most;
        shown.retain(|(_, id, selected)| {
            let count = state.playing.get(id).map_or(0, |playing| playing.system.particle_count());
            let fits = *selected || count <= left;
            left = left.saturating_sub(if fits { count } else { 0 });
            fits
        });
        let right = camera.right();
        let up = right.cross(camera.forward()).normalize_or(DVec3::Z);
        let mut quads: Vec<Quad> = Vec::new();
        let mut refracts = false;
        let mut batches: Vec<(String, bool, Range<u32>)> = Vec::new();
        for (_, id, selected) in shown.iter().rev() {
            let Some(playing) = state.playing.get(id) else {
                continue;
            };
            let eye = Eye {
                position: view.eye,
                right: right.as_vec3(),
                up: up.as_vec3(),
                fog: lighting.and_then(|lighting| lighting.fog).filter(|_| view.skybox.is_none()),
                highlight: if *selected { SELECTION_TINT } else { 0.0 },
            };
            for system in playing.system.all() {
                let key = &system.program().material;
                let Some(Some(material)) = state.materials.get(key) else {
                    continue;
                };
                let start = quads.len() as u32;
                let look = Look {
                    material: &material.material,
                    sheet: material.sheet.as_ref(),
                    height: material.height,
                };
                geometry::draw(system, look, &eye, &mut quads);
                let end = quads.len() as u32;
                let depth_test = !material.material.ignore_z;
                match batches.last_mut() {
                    _ if start == end => {}
                    Some((last, test, range)) if last == key && *test == depth_test => range.end = end,
                    _ => batches.push((key.clone(), depth_test, start..end)),
                }
                refracts |= start != end && material.material.shader == ParticleShader::Refract;
            }
        }
        FrameParticles {
            quads: (!quads.is_empty()).then(|| {
                self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("mallet particles"),
                    contents: bytemuck::cast_slice(&quads),
                    usage: wgpu::BufferUsages::VERTEX,
                })
            }),
            batches,
            refracts,
            moves,
        }
    }

    /// The solid brushes around a box, for particles to bounce off.
    fn walls_near(&self, scene: &Scene, (min, max): (Vec3, Vec3)) -> Walls {
        let (min, max) = (min.as_dvec3() - WORLD_REACH, max.as_dvec3() + WORLD_REACH);
        let near = |mesh: &&WireMesh| mesh.bounds.min.cmple(max).all() && mesh.bounds.max.cmpge(min).all();
        let solid = |mesh: &&WireMesh| self.smoke_blocker(scene, mesh);
        Walls {
            brushes: scene
                .meshes
                .iter()
                .filter(near)
                .filter(solid)
                .map(|mesh| {
                    let planes = mesh.planes.iter().map(|plane| (plane.normal, plane.dist));
                    (mesh.bounds, planes.collect())
                })
                .collect(),
            viewer: Vec3::ZERO,
        }
    }

    /// Draws a view's particles over what the view shows already.
    pub(super) fn render_particles(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        slot: usize,
        view: &ParticleView<'_>,
        frame: &FrameParticles,
        exposure: f32,
    ) {
        let state = self.particles.borrow();
        let (Some(pipelines), Some(target), Some(quads)) = (&state.pipelines, &self.targets[slot], &frame.quads)
        else {
            return;
        };
        let Some(depth) = &target.depth_view else {
            return;
        };
        let (near, far) = (crate::view3d::NEAR, view.far);
        let mut numbers = [0.0f32; VIEW_LEN];
        numbers[..16].copy_from_slice(&view.matrix.to_cols_array());
        numbers[16..].copy_from_slice(&[
            exposure,
            (far / (near - far)) as f32,
            (near * far / (near - far)) as f32,
            view.skybox.map_or(1.0, |(_, scale)| 1.0 / scale as f32),
        ]);
        let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mallet particle view"),
            contents: bytemuck::cast_slice(&numbers),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let behind = frame.refracts.then(|| {
            let copy = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mallet view behind particles"),
                size: target.color.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: COLOR_FORMAT,
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            encoder.copy_texture_to_texture(target.color.as_image_copy(), copy.as_image_copy(), copy.size());
            copy.create_view(&wgpu::TextureViewDescriptor::default())
        });
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mallet particle view"),
            layout: &pipelines.view_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(behind.as_ref().unwrap_or(&pipelines.white)),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&pipelines.edge_sampler),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("mallet particles"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: None,
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_bind_group(0, &group, &[]);
        pass.set_vertex_buffer(0, quads.slice(..));
        for (key, depth_test, range) in &frame.batches {
            if let Some(Some(material)) = state.materials.get(key) {
                let (pipelines, times) = match material.material.blend {
                    ParticleBlend::Multiply { .. } => (&pipelines.multiplies, 2),
                    _ => (&pipelines.draws, 1),
                };
                pass.set_pipeline(&pipelines[usize::from(!*depth_test)]);
                pass.set_bind_group(1, &material.bind_group, &[]);
                for _ in 0..times {
                    pass.draw(0..6, range.clone());
                }
            }
        }
    }
}
