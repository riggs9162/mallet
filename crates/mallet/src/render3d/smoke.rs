//! The smoke of `func_smokevolume`, simulated and drawn the way the Source SDK's
//! `C_FuncSmokeVolume` does it: a grid of particles fills the box of the entity's
//! brushes, each particle turning slowly and trading places with a neighbour, faded
//! where it comes close to a wall and left out inside solid brushes.
//!
//! The game tints each particle with the light where it sits. The preview has no light
//! to sample there, so it shows the smoke fully lit: a plain volume in its own colours,
//! and an Emissive one in its colours alone, without the light it would add.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use glam::{DVec3, Vec3, Vec4};
use mallet_content::Surface;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::smoke::SmokeVolume;

use super::sprites::{
    fog_at, sprite_shading, to_gamma, to_linear, Blend, SpriteLighting, SpriteQuad, SpriteVertex, TRANS_ALPHA,
};
use super::{box_visible, material_key, Renderer3D, SELECTION_TINT};
use crate::scene::{ray_convex_face, Overlay, Owner, Scene, WireMesh};
use crate::view3d::Camera3D;

/// The most particles one volume is filled with. A volume that would need more is not
/// shown, rather than holding up the editor.
const MAX_PARTICLES: usize = 65_536;
/// How far each particle looks along the six axes for a wall to fade near.
const FADE_TRACE: f64 = 100.0;
/// The distances in front of the camera over which particles fade in, as
/// `GetAlphaDistanceFade` is called with them.
const FADE_NEAR: f64 = 10.0;
const FADE_FAR: f64 = 30.0;
/// The longest step, in seconds, the simulation takes at once, so a view that was not
/// redrawn for a while does not jump.
const MAX_STEP: f64 = 0.1;
/// `VALVE_RAND_MAX`, the largest number the game's `rand` returns.
const RAND_MAX: u32 = 0x7fff;

/// The directions a particle looks along for walls, as `s_FadePlaneDirections` has them.
const FADE_DIRECTIONS: [DVec3; 6] = [DVec3::X, DVec3::NEG_X, DVec3::Y, DVec3::NEG_Y, DVec3::Z, DVec3::NEG_Z];

/// The steps a particle looks along each axis for a neighbour to trade with.
const NEIGHBOUR_STEPS: [isize; 3] = [-1, 0, 1];

/// One particle of smoke, as `SmokeGrenadeParticle`.
#[derive(Clone)]
struct Particle {
    position: DVec3,
    rotation_factor: f64,
    rotation: f64,
    /// Where between `Color1` and `Color2` its colour lies, from 0 to 1.
    color_mix: f64,
    fade: f64,
    light: [f64; 3],
}

/// One place in the grid, as `SmokeParticleInfo`: the particle there, if any, and the
/// neighbour it is trading places with.
#[derive(Clone)]
struct Cell {
    particle: Option<usize>,
    trade: Option<usize>,
    clock: f64,
    duration: f64,
    fade: f64,
    light: [f64; 3],
}

/// The running smoke of one volume.
pub(super) struct SmokeSim {
    volume: SmokeVolume,
    /// What the volume was filled from: its keys but the density, its box, and the
    /// solid brushes around it. A change refills it.
    signature: u64,
    min: DVec3,
    counts: [usize; 3],
    spacing_radius: f64,
    cells: Vec<Cell>,
    particles: Vec<Particle>,
    /// The density shown now, which follows the volume's own at its ramp speed.
    density: f64,
    random: u32,
}

/// The smoke of one camera frame.
pub(super) struct FrameSmoke {
    pub quads: Vec<SpriteQuad>,
    /// Whether any volume in view moves, so the view is redrawn while it shows them.
    pub animated: bool,
}

/// The game's `rand`, from the seed the volume was filled with, so the same volume
/// fills the same way each time.
fn next_random(state: &mut u32) -> u32 {
    *state = state.wrapping_mul(214_013).wrapping_add(2_531_011);
    (*state >> 16) & RAND_MAX
}

/// The game's `FRand`: a number between `min` and `max`.
fn random_between(state: &mut u32, min: f64, max: f64) -> f64 {
    min + (max - min) * f64::from(next_random(state)) / f64::from(RAND_MAX)
}

/// Where one smoke volume's brushes are: in the map, which the smoke is filled for, and
/// as drawn now, which a drag moves the smoke to.
struct VolumeBox {
    placed: Bounds,
    shown: Bounds,
    selected: bool,
}

/// Where the smoke volumes are and what stands near them, as read from the map, kept
/// while the volumes, the brushes within their reach, the textures and which volumes are
/// selected stay as they are and no drag moves the selection. Reading it looks at every
/// mesh of the map for each volume, which took over a millisecond of every frame on a
/// city map.
pub(super) struct SmokeSetup {
    /// The geometry generation and the textures' version it was read at.
    made_from: (u64, u64),
    /// The volumes' own meshes, by number, each with whether it was selected.
    own: Vec<(u32, bool)>,
    volumes: Vec<SmokeVolume>,
    boxes: HashMap<u32, VolumeBox>,
    /// Each volume's [`smoke_signature`], by its entity.
    signatures: HashMap<u32, u64>,
    /// The box around each volume as far as a brush can matter to its particles.
    reach: Vec<Bounds>,
}

impl SmokeSetup {
    /// Whether the setup still holds for `scene` at `made_from`: the volumes, the
    /// textures and which of the volumes' meshes are selected are as they were, and an
    /// edit since changed only meshes that belong to no volume and are and were out of
    /// every volume's reach. A brush tied to a volume from far away joins its box.
    fn holds(&self, scene: &Scene, made_from: (u64, u64)) -> bool {
        let selected = |(index, selected): &(u32, bool)| {
            scene.meshes.get(*index as usize).is_some_and(|mesh| mesh.selected == *selected)
        };
        if self.made_from.1 != made_from.1 || self.volumes != scene.smoke || !self.own.iter().all(selected) {
            return false;
        }
        if self.made_from.0 == made_from.0 {
            return true;
        }
        let Some((changed, previous)) = super::changed_meshes(scene, self.made_from.0) else {
            return false;
        };
        let near = |bounds: &Bounds| !bounds.is_empty() && self.reach.iter().any(|around| overlaps(bounds, around));
        let joins = |mesh: &WireMesh| {
            matches!(mesh.owner, Some(Owner::Entity(id)) if self.volumes.iter().any(|volume| volume.entity == id))
        };
        !previous.iter().any(near)
            && !changed
                .iter()
                .filter_map(|index| scene.meshes.get(*index))
                .any(|mesh| joins(mesh) || near(&mesh.bounds) || near(&mesh.geometry_bounds))
    }
}

/// The box around a smoke volume in the box `bounds` as far as a brush can matter to
/// its particles: as far as a particle's fade trace reaches.
fn smoke_reach(volume: &SmokeVolume, bounds: &Bounds) -> Bounds {
    let reach = volume.draw_width.abs() * 0.5 + FADE_TRACE;
    Bounds {
        min: bounds.min - DVec3::splat(reach),
        max: bounds.max + DVec3::splat(reach),
    }
}

/// The boxes of the brushes of each smoke volume in the scene.
fn volume_boxes(scene: &Scene, overlay: &Overlay) -> HashMap<u32, VolumeBox> {
    let mut boxes: HashMap<u32, VolumeBox> = scene
        .smoke
        .iter()
        .map(|volume| {
            let empty = VolumeBox {
                placed: Bounds::EMPTY,
                shown: Bounds::EMPTY,
                selected: false,
            };
            (volume.entity, empty)
        })
        .collect();
    for mesh in scene.meshes.iter().filter(|mesh| !mesh.instanced) {
        let Some(Owner::Entity(id)) = mesh.owner else {
            continue;
        };
        if let Some(found) = boxes.get_mut(&id) {
            let (_, remap) = mesh.appearance(overlay);
            found.placed.add_bounds(&mesh.geometry_bounds);
            found.shown.add_bounds(&mesh.mapped_geometry_bounds(remap.as_ref()));
            found.selected |= mesh.selected;
        }
    }
    boxes.retain(|_, found| !found.placed.is_empty());
    boxes
}

/// Whether a box reaches into another.
fn overlaps(a: &Bounds, b: &Bounds) -> bool {
    a.min.cmple(b.max).all() && a.max.cmpge(b.min).all()
}

impl SmokeSim {
    /// Fills a volume with particles over `bounds`, as `FillVolume` does when the
    /// entity reaches the client, leaving out the places inside `blockers` and fading
    /// those near them.
    fn fill(volume: &SmokeVolume, signature: u64, bounds: &Bounds, blockers: &[&WireMesh]) -> Option<Self> {
        let spacing_radius = volume.spacing * 0.5;
        let particle_radius = volume.draw_width * 0.5;
        if spacing_radius <= 0.0 {
            return None;
        }
        let size = bounds.size();
        let count = |length: f64| (0.5 + length / (spacing_radius * 2.0)).max(0.0) as usize;
        let counts = [count(size.x), count(size.y), count(size.z)];
        let total = counts[0].saturating_mul(counts[1]).saturating_mul(counts[2]);
        if total == 0 || total > MAX_PARTICLES {
            return None;
        }
        let mut sim = Self {
            volume: volume.clone(),
            signature,
            min: bounds.min,
            counts,
            spacing_radius,
            cells: Vec::with_capacity(total),
            particles: Vec::new(),
            density: volume.density,
            random: volume.entity,
        };
        sim.cells.resize(
            total,
            Cell {
                particle: None,
                trade: None,
                clock: 0.0,
                duration: 0.0,
                fade: 1.0,
                light: [1.0; 3],
            },
        );
        let light = if volume.emissive() { [0.0; 3] } else { [1.0; 3] };
        for x in 0..counts[0] {
            for y in 0..counts[1] {
                for z in 0..counts[2] {
                    let index = sim.index(x, y, z);
                    let position = sim.position(index);
                    let inside = blockers
                        .iter()
                        .any(|mesh| mesh.planes.iter().all(|plane| plane.distance(position) <= 0.0));
                    if inside {
                        continue;
                    }
                    let color_mix = f64::from((next_random(&mut sim.random) * 255 / RAND_MAX) as u8) / 255.1;
                    let rotation_factor = random_between(&mut sim.random, -1.0, 1.0);
                    let rotation = random_between(&mut sim.random, -volume.rotation_speed, volume.rotation_speed);
                    let fade = wall_fade(position, particle_radius, blockers);
                    sim.particles.push(Particle {
                        position,
                        rotation_factor,
                        rotation,
                        color_mix,
                        fade,
                        light,
                    });
                    let cell = &mut sim.cells[index];
                    cell.particle = Some(sim.particles.len() - 1);
                    cell.fade = fade;
                    cell.light = light;
                }
            }
        }
        Some(sim)
    }

    fn index(&self, x: usize, y: usize, z: usize) -> usize {
        z * self.counts[0] * self.counts[1] + y * self.counts[0] + x
    }

    fn coordinates(&self, index: usize) -> [usize; 3] {
        let layer = self.counts[0] * self.counts[1];
        let z = index / layer;
        let y = (index - z * layer) / self.counts[0];
        [index - z * layer - y * self.counts[0], y, z]
    }

    /// The centre of a place in the grid, as `GetSmokeParticlePos`.
    fn position(&self, index: usize) -> DVec3 {
        let [x, y, z] = self.coordinates(index);
        let step = |n: usize| n as f64 * self.spacing_radius * 2.0 + self.spacing_radius;
        self.min + DVec3::new(step(x), step(y), step(z))
    }

    /// Runs the smoke on by `step` seconds, as `Update` and `SimulateParticles` do: the
    /// density follows the volume's own, idle particles look for a neighbour to trade
    /// places with, trading ones glide towards each other's place, and all of them turn.
    fn advance(&mut self, step: f64) {
        let target = self.volume.density;
        let ramp = self.volume.density_ramp_speed * step;
        if self.density < target {
            self.density = (self.density + ramp).min(target);
        } else if self.density > target {
            self.density = (self.density - ramp).max(target);
        }
        if self.density == 0.0 {
            return;
        }
        let longest = self.volume.spacing / (self.volume.movement_speed + 0.1);
        let shortest = longest * 0.5;
        if longest.is_nan() {
            return;
        }
        for index in 0..self.cells.len() {
            let Some(particle) = self.cells[index].particle else {
                continue;
            };
            match self.cells[index].trade {
                None => {
                    let cell = &self.cells[index];
                    let (fade, light) = (cell.fade, cell.light);
                    let moving = &mut self.particles[particle];
                    moving.fade = fade;
                    moving.light = light;
                    self.find_trade(index, shortest, longest);
                }
                Some(other) if index < other => self.trade(index, other, step),
                Some(_) => {}
            }
        }
        let turn = self.volume.rotation_speed.to_radians() * step;
        for particle in &mut self.particles {
            particle.rotation += particle.rotation_factor * turn;
        }
    }

    /// Pairs an idle place with an idle neighbour, trying the neighbours in the
    /// scrambled order the game does.
    fn find_trade(&mut self, index: usize, shortest: f64, longest: f64) {
        let [x, y, z] = self.coordinates(index);
        let offsets: [u32; 3] = std::array::from_fn(|_| next_random(&mut self.random));
        let step = |count: usize, offset: u32| NEIGHBOUR_STEPS[(count + offset as usize) % 3];
        let mut found = false;
        for x_count in 0..3 {
            if found {
                break;
            }
            for y_count in 0..3 {
                if found {
                    break;
                }
                for z_count in 0..3 {
                    let test = [
                        x as isize + step(x_count, offsets[0]),
                        y as isize + step(y_count, offsets[1]),
                        z as isize + step(z_count, offsets[2]),
                    ];
                    if test == [x as isize, y as isize, z as isize] {
                        continue;
                    }
                    let valid = test
                        .iter()
                        .zip(self.counts)
                        .all(|(&coordinate, count)| coordinate >= 0 && (coordinate as usize) < count);
                    if !valid {
                        continue;
                    }
                    let other = self.index(test[0] as usize, test[1] as usize, test[2] as usize);
                    let partner = &self.cells[other];
                    if partner.particle.is_some() && partner.trade.is_none() {
                        let duration = random_between(&mut self.random, shortest, longest);
                        for (at, with) in [(index, other), (other, index)] {
                            let cell = &mut self.cells[at];
                            cell.trade = Some(with);
                            cell.clock = 0.0;
                            cell.duration = duration;
                        }
                        found = true;
                        break;
                    }
                }
            }
        }
    }

    /// Moves a trading pair on by `step` seconds, swapping them once the trade is done.
    fn trade(&mut self, index: usize, other: usize, step: f64) {
        let clock = self.cells[other].clock + step;
        self.cells[index].clock = clock;
        self.cells[other].clock = clock;
        let (Some(mine), Some(theirs)) = (self.cells[index].particle, self.cells[other].particle) else {
            return;
        };
        let (here, there) = (self.position(index), self.position(other));
        let (cell, partner) = (self.cells[index].clone(), self.cells[other].clone());
        if clock >= cell.duration {
            self.particles[mine].position = there;
            self.particles[theirs].position = here;
            self.cells[index].trade = None;
            self.cells[other].trade = None;
            self.cells[index].particle = Some(theirs);
            self.cells[other].particle = Some(mine);
            return;
        }
        let percent = (clock * std::f64::consts::PI / cell.duration).cos() * 0.5 + 0.5;
        let blend = |from: [f64; 3], to: [f64; 3], amount: f64| {
            std::array::from_fn(|channel| from[channel] + (to[channel] - from[channel]) * amount)
        };
        let moving = &mut self.particles[mine];
        moving.fade = cell.fade + (partner.fade - cell.fade) * (1.0 - percent);
        moving.light = blend(cell.light, partner.light, 1.0 - percent);
        moving.position = here + (there - here) * (1.0 - percent);
        let moving = &mut self.particles[theirs];
        moving.fade = cell.fade + (partner.fade - cell.fade) * percent;
        moving.light = blend(cell.light, partner.light, percent);
        moving.position = here + (there - here) * percent;
    }

    /// Whether the smoke changes from frame to frame.
    fn moves(&self) -> bool {
        self.density != 0.0 || self.density != self.volume.density
    }
}

/// How much a particle at `position` shows for the walls near it, as `FillVolume` works
/// it out: for each wall along the six axes closer than the particle's radius, less by
/// the cube of how close it is.
fn wall_fade(position: DVec3, radius: f64, blockers: &[&WireMesh]) -> f64 {
    let mut fade = 1.0;
    for direction in FADE_DIRECTIONS {
        let reach = Bounds {
            min: position.min(position + direction * FADE_TRACE),
            max: position.max(position + direction * FADE_TRACE),
        };
        let nearest = blockers
            .iter()
            .filter(|mesh| overlaps(&mesh.bounds, &reach))
            .filter_map(|mesh| {
                let (distance, plane) = ray_convex_face(position, direction, &mesh.planes)?;
                (distance < FADE_TRACE).then(|| (distance, plane.and_then(|plane| mesh.planes.get(plane))))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, Some(plane))) = nearest else {
            continue;
        };
        let distance = plane.distance(position);
        if distance < 0.0 {
            fade = 0.0;
        } else if distance < radius {
            fade *= (distance / radius).powi(3);
        }
    }
    fade
}

impl Renderer3D {
    /// Whether a brush is solid to the game's traces and point tests, as far as the
    /// preview can tell: a world brush or `func_detail` without a displacement, at least
    /// one of whose faces is neither a tool face nor water.
    pub(super) fn smoke_blocker(&self, scene: &Scene, mesh: &WireMesh) -> bool {
        let world = match mesh.owner {
            Some(Owner::Solid(_)) => true,
            Some(Owner::Entity(id)) => mesh.instanced || scene.sounds.detail.contains(&id),
            None => false,
        };
        world
            && !mesh.decal
            && mesh.model.is_none()
            && mesh.sprite.is_none()
            && !mesh.planes.is_empty()
            && mesh
                .faces
                .iter()
                .all(|face| face.side.is_some() && face.displacement.is_none())
            && mesh.faces.iter().any(|face| {
                face.material
                    .as_deref()
                    .is_none_or(|material| match self.textures.get(&material_key(material)) {
                        Some(Some(texture)) => texture.facts.surface != Surface::Tool && texture.facts.water.is_none(),
                        _ => true,
                    })
            })
    }

    /// Brings the smoke of each `func_smokevolume` up to the map and runs it on to `now`,
    /// in seconds since the renderer started. A volume whose keys, box or nearby brushes
    /// changed is filled anew; one whose density alone changed ramps to it, or takes it
    /// at once when its ramp speed is 0, since an edited key is a new spawn rather than
    /// the game's `SetDensity` input, which would never get there.
    pub(super) fn update_smoke(&mut self, scene: &Scene, overlay: &Overlay, now: f64) {
        let step = (now - self.smoke_time).clamp(0.0, MAX_STEP);
        self.smoke_time = now;
        if scene.smoke.is_empty() {
            self.smoke.clear();
            self.smoke_setup = None;
            return;
        }
        let made_from = (scene.geometry_generation, self.textures_version);
        let still = overlay.transform.is_none();
        let mut setup = self
            .smoke_setup
            .take()
            .filter(|setup| still && setup.holds(scene, made_from))
            .unwrap_or_else(|| {
                let boxes = volume_boxes(scene, overlay);
                let signatures = scene
                    .smoke
                    .iter()
                    .filter_map(|volume| {
                        let bounds = &boxes.get(&volume.entity)?.placed;
                        let blockers = self.smoke_blockers(scene, volume, bounds);
                        Some((volume.entity, smoke_signature(volume, bounds, &blockers)))
                    })
                    .collect();
                let reach = scene
                    .smoke
                    .iter()
                    .filter_map(|volume| Some(smoke_reach(volume, &boxes.get(&volume.entity)?.placed)))
                    .collect();
                let own = scene
                    .meshes
                    .iter()
                    .enumerate()
                    .filter(|(_, mesh)| matches!(mesh.owner, Some(Owner::Entity(id)) if boxes.contains_key(&id)))
                    .map(|(index, mesh)| (index as u32, mesh.selected))
                    .collect();
                SmokeSetup {
                    made_from,
                    own,
                    volumes: scene.smoke.clone(),
                    boxes,
                    signatures,
                    reach,
                }
            });
        setup.made_from = made_from;
        let mut kept = HashMap::new();
        for volume in &scene.smoke {
            let (Some(VolumeBox { placed: bounds, .. }), Some(signature)) = (
                setup.boxes.get(&volume.entity),
                setup.signatures.get(&volume.entity).copied(),
            ) else {
                continue;
            };
            let mut sim = self
                .smoke
                .remove(&volume.entity)
                .filter(|sim| sim.signature == signature);
            match &mut sim {
                Some(sim) if sim.volume.same_but_density(volume) => {
                    sim.volume = volume.clone();
                    if volume.density_ramp_speed <= 0.0 {
                        sim.density = volume.density;
                    }
                }
                _ => sim = SmokeSim::fill(volume, signature, bounds, &self.smoke_blockers(scene, volume, bounds)),
            }
            if let Some(mut sim) = sim {
                sim.advance(step);
                kept.insert(volume.entity, sim);
            }
        }
        self.smoke = kept;
        self.smoke_setup = still.then_some(setup);
    }

    /// The brushes near a smoke volume in the box `bounds` that are solid to its
    /// particles: those within reach of a particle's fade trace.
    fn smoke_blockers<'a>(&self, scene: &'a Scene, volume: &SmokeVolume, bounds: &Bounds) -> Vec<&'a WireMesh> {
        let around = smoke_reach(volume, bounds);
        scene
            .meshes
            .iter()
            .filter(|mesh| overlaps(&mesh.bounds, &around) && self.smoke_blocker(scene, mesh))
            .collect()
    }

    /// The particles of every smoke volume in view, as `RenderParticles` draws them:
    /// camera-facing squares turned by their rotation, coloured between the volume's two
    /// colours, as opaque as its density and their wall fade allow, and faded in over
    /// the first units in front of the camera.
    pub(super) fn frame_smoke(
        &self,
        scene: &Scene,
        overlay: &Overlay,
        camera: &Camera3D,
        planes: &[Vec4; 6],
        lighting: Option<SpriteLighting>,
    ) -> FrameSmoke {
        let mut frame = FrameSmoke {
            quads: Vec::new(),
            animated: false,
        };
        if self.smoke.is_empty() {
            return frame;
        }
        let read;
        let boxes = match &self.smoke_setup {
            Some(setup) => &setup.boxes,
            None => {
                read = volume_boxes(scene, overlay);
                &read
            }
        };
        let forward = camera.forward();
        let view_right = camera.right();
        let view_up = view_right.cross(forward).normalize_or(DVec3::Z);
        for sim in self.smoke.values() {
            let Some(VolumeBox {
                shown: bounds,
                selected,
                ..
            }) = boxes.get(&sim.volume.entity)
            else {
                continue;
            };
            let radius = sim.volume.draw_width * 0.5;
            let reach = DVec3::splat(radius.abs());
            if !box_visible(planes, (bounds.min - reach).as_vec3(), (bounds.max + reach).as_vec3()) {
                continue;
            }
            frame.animated |= sim.moves();
            if sim.density == 0.0 {
                continue;
            }
            let key = material_key(&sim.volume.material);
            if self.loading.contains(&key) {
                continue;
            }
            let Some(Some(texture)) = self.textures.get(&key) else {
                continue;
            };
            let look = texture.facts.sprite;
            let gamma = look.gamma && self.sprite_pipelines.gamma_view();
            let low = sim.volume.color1.map(|channel| f64::from(channel) / 255.0);
            let high = sim.volume.color2.map(|channel| f64::from(channel) / 255.0);
            let offset = bounds.min - sim.min;
            for particle in &sim.particles {
                let position = particle.position + offset;
                let depth = (position - camera.position).dot(forward);
                let near = ((depth - FADE_NEAR) / (FADE_FAR - FADE_NEAR)).clamp(0.0, 1.0);
                let alpha = sim.density * particle.fade * near;
                if alpha <= 0.0 {
                    continue;
                }
                let color: [f64; 3] = std::array::from_fn(|channel| {
                    let base = low[channel] + (high[channel] - low[channel]) * particle.color_mix;
                    if sim.volume.emissive() {
                        (base + particle.light[channel]).clamp(0.0, 1.0)
                    } else {
                        base * particle.light[channel]
                    }
                });
                let vertex = [color[0] as f32, color[1] as f32, color[2] as f32, alpha.min(1.0) as f32];
                let (mut tint, blend, depth_test) = sprite_shading(look, texture.facts.alpha, TRANS_ALPHA, vertex);
                if look.gamma && !gamma {
                    for channel in &mut tint[..3] {
                        *channel = to_linear(*channel);
                    }
                }
                let mut fog = [0.0; 4];
                if let Some(lighting) = lighting {
                    let brightness = if gamma {
                        to_gamma(lighting.exposure as f32)
                    } else {
                        lighting.exposure as f32
                    };
                    for channel in &mut tint[..3] {
                        *channel *= brightness;
                    }
                    if let Some(settings) = &lighting.fog {
                        let (amount, fog_color) = fog_at(settings, camera.position, position);
                        let fog_color = if blend.fogs_to_black() {
                            [0.0; 3]
                        } else if gamma {
                            fog_color.as_vec3().to_array().map(to_gamma)
                        } else {
                            fog_color.as_vec3().to_array()
                        };
                        fog = [fog_color[0], fog_color[1], fog_color[2], amount];
                    }
                }
                let (sin, cos) = particle.rotation.sin_cos();
                let right = (view_right * cos + view_up * sin) * radius;
                let up = (view_up * cos - view_right * sin) * radius;
                let mode = [
                    blend.number(),
                    if gamma { 1.0 } else { 0.0 },
                    if *selected { SELECTION_TINT } else { 0.0 },
                    match blend {
                        Blend::Test(reference) => reference,
                        _ => 0.0,
                    },
                ];
                let corner = |across: f64, along: f64, uv: [f32; 2]| SpriteVertex {
                    position: (position + right * across + up * along).as_vec3().to_array(),
                    uv,
                    color: tint,
                    fog,
                    mode,
                };
                let a = corner(-1.0, -1.0, [0.0, 1.0]);
                let b = corner(-1.0, 1.0, [0.0, 0.0]);
                let c = corner(1.0, 1.0, [1.0, 0.0]);
                let d = corner(1.0, -1.0, [1.0, 1.0]);
                let extent = Vec3::splat((radius.abs() * std::f64::consts::SQRT_2) as f32);
                let center = position.as_vec3();
                frame.quads.push(SpriteQuad {
                    sight: None,
                    center,
                    min: center - extent,
                    max: center + extent,
                    key: key.clone(),
                    vertices: vec![a, b, c, a, c, d],
                    depth_test,
                    gamma,
                    glows: false,
                });
            }
        }
        frame
    }
}

/// What a volume is filled from, as a number that changes with it: its keys but the
/// density and ramp speed, the box of its brushes, and the shape of the solid brushes
/// near it.
fn smoke_signature(volume: &SmokeVolume, bounds: &Bounds, blockers: &[&WireMesh]) -> u64 {
    let mut hasher = DefaultHasher::new();
    let keys = SmokeVolume {
        density: 0.0,
        density_ramp_speed: 0.0,
        ..volume.clone()
    };
    format!("{keys:?}").hash(&mut hasher);
    for value in [bounds.min, bounds.max].iter().flat_map(|corner| corner.to_array()) {
        value.to_bits().hash(&mut hasher);
    }
    for mesh in blockers {
        for plane in &mesh.planes {
            for value in plane.normal.to_array().into_iter().chain([plane.dist]) {
                value.to_bits().hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Retexture;

    /// A map with a smoke volume at the origin and a wall far from it, with the numbers
    /// of the volume's mesh and the wall's.
    fn volume_and_far_wall() -> (Scene, usize, usize) {
        let mut vmf = mallet_vmf::Vmf::new_map();
        let world = vmf
            .world()
            .and_then(mallet_vmf::Entity::id)
            .expect("a new map has a world");
        let mut volume = mallet_vmf::Entity::default();
        volume.set("id", "5");
        volume.set("classname", "func_smokevolume");
        vmf.items.push(mallet_vmf::TopLevel::Entity(volume));
        let mut ids = mallet_vmf::IdAllocator::for_map(&vmf);
        for (entity, min) in [(5, DVec3::ZERO), (world, DVec3::new(4000.0, 0.0, 0.0))] {
            let solid = mallet_vmf::build::box_solid(min, min + DVec3::splat(64.0), "brick/brickwall001a", &mut ids)
                .expect("the box has volume");
            let add = mallet_vmf::edit::Edit::AddSolid {
                entity,
                index: None,
                solid,
            };
            add.apply(&mut vmf).expect("the box joins its entity");
        }
        let scene = Scene::build(&vmf, &crate::model_loading::ModelCache::default(), None, &Default::default());
        let own = scene.meshes.iter().position(|mesh| mesh.owner == Some(Owner::Entity(5)));
        let wall = scene.meshes.iter().position(|mesh| mesh.bounds.min.x >= 4000.0);
        (scene, own.expect("the volume has a mesh"), wall.expect("the wall has a mesh"))
    }

    #[test]
    fn a_smoke_setup_holds_until_an_edit_reaches_a_volume() {
        let (mut scene, own, wall) = volume_and_far_wall();
        let volume = scene.smoke.first().expect("the map has a smoke volume").clone();
        let read = |scene: &Scene| SmokeSetup {
            made_from: (scene.geometry_generation, 0),
            own: vec![(own as u32, scene.meshes[own].selected)],
            volumes: scene.smoke.clone(),
            boxes: HashMap::new(),
            signatures: HashMap::new(),
            reach: vec![smoke_reach(&volume, &scene.meshes[own].bounds)],
        };
        let put = |scene: &mut Scene, min: DVec3| {
            let previous = scene.meshes[wall].bounds;
            let bounds = Bounds {
                min,
                max: min + DVec3::splat(64.0),
            };
            scene.meshes[wall].bounds = bounds;
            scene.meshes[wall].geometry_bounds = bounds;
            let from = scene.geometry_generation;
            scene.geometry_generation += 1;
            scene.retextures.push(Retexture {
                from,
                to: from + 1,
                meshes: vec![wall],
                previous: vec![previous],
                places: vec![previous],
                joined: Vec::new(),
            });
        };
        let now = |scene: &Scene| (scene.geometry_generation, 0);

        let setup = read(&scene);
        assert!(setup.holds(&scene, now(&scene)));
        assert!(!setup.holds(&scene, (scene.geometry_generation, 1)));
        put(&mut scene, DVec3::new(4000.0, 512.0, 0.0));
        assert!(setup.holds(&scene, now(&scene)), "a wall that stays far away changes nothing");

        let setup = read(&scene);
        let owner = scene.meshes[wall].owner;
        scene.meshes[wall].owner = Some(Owner::Entity(5));
        put(&mut scene, DVec3::new(4000.0, 0.0, 0.0));
        assert!(!setup.holds(&scene, now(&scene)), "a far wall tied to the volume joins its box");
        scene.meshes[wall].owner = owner;

        let setup = read(&scene);
        put(&mut scene, DVec3::new(64.0, 0.0, 0.0));
        assert!(!setup.holds(&scene, now(&scene)), "a wall that arrives next to the volume matters");

        let setup = read(&scene);
        put(&mut scene, DVec3::new(4000.0, 0.0, 0.0));
        assert!(!setup.holds(&scene, now(&scene)), "a wall that leaves the volume matters");

        let setup = read(&scene);
        scene.geometry_generation += 1;
        assert!(!setup.holds(&scene, now(&scene)), "an edit the scene has no record of may have changed anything");

        let setup = read(&scene);
        scene.meshes[own].selected = true;
        assert!(!setup.holds(&scene, now(&scene)), "a selected volume is tinted");

        let setup = read(&scene);
        scene.smoke.clear();
        assert!(!setup.holds(&scene, now(&scene)), "a volume that is gone has no smoke");
    }
}
