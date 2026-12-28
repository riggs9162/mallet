//! Runs particle systems.
//!
//! A [`Program`] is a [`Definition`] made ready to run: its functions with their settings
//! read, shared by every [`System`] that plays it. Each step of a system emits particles,
//! gives the new ones their values, runs the operators over all of them, takes out the
//! dead ones and then does the same for its children.
//!
//! The Source SDK holds the particle library only as a compiled file, so what the
//! functions do was measured: small systems were run through that library and through
//! this code, and the particles of both compared.

mod constraints;
mod control;
mod emitters;
mod forces;
mod initializers;
mod operators;
mod particle;
mod path;
mod renderers;

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use glam::Vec3;

pub use control::{Axes, ControlPoint, CONTROL_POINTS};
pub use particle::{field, Initial, Particle};
pub use renderers::{Facing, Renderer, Visibility};

use crate::definition::{Definition, Function, FunctionKind, Settings};
use crate::random;

/// The most particles a system may have, whatever its file says.
const MOST_PARTICLES: usize = 5000;
/// The most steps one call of [`System::advance`] is divided into. What is left of a
/// longer time is dropped.
const MOST_STEPS: usize = 10;
/// The most systems nested in each other, against files whose systems start themselves.
const MOST_NESTING: usize = 8;
/// The step before the first one, as far as the speed of new particles goes.
const FIRST_STEP: f32 = 0.05;
/// The functions that look for walls.
const TRACERS: [&str; 5] = [
    "collision via traces",
    "prevent passing through static part of world",
    "velocity repulse from world",
    "lifetime from time to impact",
    "set control point to impact point",
];
/// How far apart the random numbers of two operators are.
const OPERATOR_NUMBERS: i32 = 17;

/// What a trace through the world hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// How far along the line, from 0 to 1.
    pub fraction: f32,
    pub position: Vec3,
    pub normal: Vec3,
}

/// What particle systems ask about the world around them.
pub trait World {
    /// The first solid thing on the line from `from` to `to`.
    fn trace(&self, from: Vec3, to: Vec3) -> Option<Hit>;

    /// Where the player looks from.
    fn viewer(&self) -> Vec3;
}

/// A world with nothing in it.
#[derive(Debug, Clone, Copy, Default)]
pub struct EmptyWorld;

impl World for EmptyWorld {
    fn trace(&self, _from: Vec3, _to: Vec3) -> Option<Hit> {
        None
    }

    fn viewer(&self) -> Vec3 {
        Vec3::ZERO
    }
}

/// When in a system's life a function runs and how strongly.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct Fade {
    start_in: f32,
    end_in: f32,
    start_out: f32,
    end_out: f32,
    oscillate: f32,
}

impl Fade {
    fn read(settings: &Settings) -> Self {
        Self {
            start_in: settings.float("operator start fadein", 0.0),
            end_in: settings.float("operator end fadein", 0.0),
            start_out: settings.float("operator start fadeout", 0.0),
            end_out: settings.float("operator end fadeout", 0.0),
            oscillate: settings.float("operator fade oscillate", 0.0),
        }
    }

    /// Whether it lets its function run again and again, however late it is.
    fn returns(&self) -> bool {
        self.end_out == 0.0 || self.oscillate > 0.0
    }

    /// The strength at `time`, from 0 to 1. With an oscillation the times are shares of
    /// its period.
    fn strength(&self, time: f32) -> f32 {
        let time = if self.oscillate > 0.0 { (time / self.oscillate).fract() } else { time };
        if self.start_in > time {
            return 0.0;
        }
        if self.end_in > time {
            return (time - self.start_in) / (self.end_in - self.start_in);
        }
        if self.end_out == 0.0 || self.start_out >= time {
            return 1.0;
        }
        if self.end_out > time {
            return 1.0 - (time - self.start_out) / (self.end_out - self.start_out);
        }
        0.0
    }
}

/// What a function remembers from step to step.
#[derive(Debug, Clone, Default)]
pub(crate) struct Memory {
    pub numbers: [f32; 8],
    pub points: Vec<Vec3>,
}

/// A function with its fade. Initializers have one in their files too, but the game does
/// not go by it.
#[derive(Debug)]
struct Part<T: ?Sized> {
    fade: Fade,
    function: Box<T>,
}

pub(crate) trait Emitter: fmt::Debug + Send + Sync {
    /// Makes particles with [`Body::emit`], `strength` times as many as at full strength.
    fn emit(&self, body: &mut Body, memory: &mut Memory, strength: f32) -> Range<usize>;

    /// Whether it may make more particles at some time after now.
    fn may_emit(&self, body: &Body, memory: &Memory) -> bool;

    /// Whether it goes on making particles for ever.
    fn is_endless(&self) -> bool {
        false
    }
}

pub(crate) trait Initializer: fmt::Debug + Send + Sync {
    /// The fields it gives values, a bit for each field number.
    fn writes(&self) -> u32;

    /// Whether it changes what other initializers gave, so that it runs after them.
    fn modifies(&self) -> bool {
        false
    }

    /// Gives the particles in `new` their values.
    fn initialize(&self, body: &mut Body, memory: &mut Memory, new: Range<usize>, world: &dyn World);
}

pub(crate) trait Operator: fmt::Debug + Send + Sync {
    fn operate(&self, run: &mut Run<'_>, memory: &mut Memory, strength: f32);

    /// Whether it runs before the emitters, so new particles see what it did.
    fn before_emitters(&self) -> bool {
        false
    }
}

pub(crate) trait Force: fmt::Debug + Send + Sync {
    /// Adds what it does to each particle to `forces`, in units a second squared.
    fn add(&self, body: &mut Body, forces: &mut [Vec3], strength: f32);
}

pub(crate) trait Constraint: fmt::Debug + Send + Sync {
    /// Moves particles to where they may be. Returns whether it moved any.
    fn enforce(&self, body: &mut Body, memory: &mut Memory, world: &dyn World) -> bool;

    /// Whether it runs once after the others.
    fn last(&self) -> bool {
        false
    }
}

/// A particle system made ready to run.
#[derive(Debug)]
pub struct Program {
    pub name: String,
    /// The material it is drawn with, without `materials/` and the ending.
    pub material: String,
    pub renderers: Vec<Renderer>,
    /// The functions of the system itself that Mallet does not run.
    pub unsupported: Vec<(FunctionKind, String)>,
    /// Those it runs only in part, as [`partly`] tells.
    pub partial: Vec<(FunctionKind, String)>,
    /// How far away the camera may be for the system to be drawn.
    pub draw_distance: f32,
    /// Whether particles are drawn from back to front.
    pub sorts: bool,
    max_particles: usize,
    initial_particles: usize,
    longest_step: f32,
    keeps_order: bool,
    pub(crate) group: i32,
    bounds: (Vec3, Vec3),
    blank: Particle,
    /// How long each animation sequence of the material lasts.
    sequences: Vec<f32>,
    emitters: Vec<Part<dyn Emitter>>,
    initializers: Vec<Part<dyn Initializer>>,
    operators: Vec<Part<dyn Operator>>,
    forces: Vec<Part<dyn Force>>,
    constraints: Vec<Part<dyn Constraint>>,
    children: Vec<(Arc<Program>, f32)>,
    traces: bool,
}

impl Program {
    /// Makes the system `name` ready with its children. `find` gives a system by its
    /// name in lower case and `sequences` how long the animations of a material last.
    pub fn new(
        name: &str,
        find: &dyn Fn(&str) -> Option<Arc<Definition>>,
        sequences: &dyn Fn(&str) -> Vec<f32>,
    ) -> Option<Arc<Self>> {
        Self::nested(name, find, sequences, 0)
    }

    fn nested(
        name: &str,
        find: &dyn Fn(&str) -> Option<Arc<Definition>>,
        sequences: &dyn Fn(&str) -> Vec<f32>,
        depth: usize,
    ) -> Option<Arc<Self>> {
        let definition = find(&name.to_ascii_lowercase())?;
        let children = if depth + 1 < MOST_NESTING { definition.children.as_slice() } else { &[] };
        let children = children
            .iter()
            .filter_map(|child| Some((Self::nested(&child.system, find, sequences, depth + 1)?, child.delay)))
            .collect();
        let mut program = Self::read(&definition, sequences(&definition.material()));
        program.children = children;
        Some(Arc::new(program))
    }

    /// Reads a system without its children. The game gives a particle whose colour no
    /// initializer sets the green of the system's colour for its blue as well.
    fn read(definition: &Definition, sequences: Vec<f32>) -> Self {
        let settings = &definition.settings;
        let mut unsupported = Vec::new();
        let emitters = parts(definition, FunctionKind::Emitter, emitters::read, &mut unsupported);
        let initializers = in_order(parts(definition, FunctionKind::Initializer, initializers::read, &mut unsupported));
        let operators = parts(definition, FunctionKind::Operator, operators::read, &mut unsupported);
        let forces = parts(definition, FunctionKind::Force, forces::read, &mut unsupported);
        let constraints = parts(definition, FunctionKind::Constraint, constraints::read, &mut unsupported);
        let mut drawn = Vec::new();
        for function in definition.of_kind(FunctionKind::Renderer) {
            match renderers::read(function) {
                Some(renderer) => drawn.push(renderer),
                None => unsupported.push((FunctionKind::Renderer, function.name.to_string())),
            }
        }
        let [red, green, _, alpha] = settings.color("color", [255; 4]).map(|channel| f32::from(channel) / 255.0);
        let mut blank = Particle {
            position: Vec3::ZERO,
            previous: Vec3::ZERO,
            life: 1.0,
            created: 0.0,
            radius: settings.float("radius", 5.0),
            rotation: settings.float("rotation", 0.0).to_radians(),
            rotation_speed: settings.float("rotation_speed", 0.0).to_radians(),
            tint: Vec3::new(red, green, green),
            alpha,
            sequence: settings.int("sequence_number", 0) as f32,
            second_sequence: settings.int("sequence_number 1", 0) as f32,
            trail: 0.1,
            yaw: 0.0,
            second_alpha: 1.0,
            id: 0,
            initial: Initial::default(),
            dead: false,
        };
        blank.keep_initial();
        Self {
            name: definition.name.clone(),
            material: definition.material(),
            keeps_order: drawn.iter().any(|renderer| matches!(renderer, Renderer::Rope { .. })),
            renderers: drawn,
            unsupported,
            partial: definition
                .functions
                .iter()
                .filter(|function| partly(function))
                .map(|function| (function.kind, function.name.to_string()))
                .collect(),
            draw_distance: settings.float("maximum draw distance", 100_000.0),
            sorts: settings.bool("sort particles", true),
            max_particles: usize::try_from(settings.int("max_particles", 1000)).unwrap_or(0).min(MOST_PARTICLES),
            initial_particles: usize::try_from(settings.int("initial_particles", 0)).unwrap_or(0),
            longest_step: Some(settings.float("maximum time step", 0.1)).filter(|step| *step > 0.0).unwrap_or(0.1),
            group: settings.int("group id", 0),
            bounds: (
                settings.vector("bounding_box_min", Vec3::splat(-10.0)),
                settings.vector("bounding_box_max", Vec3::splat(10.0)),
            ),
            blank,
            sequences,
            emitters,
            initializers,
            operators,
            forces,
            constraints,
            children: Vec::new(),
            traces: definition.functions.iter().any(|function| {
                TRACERS.iter().any(|name| function.name.eq_ignore_ascii_case(name))
            }),
        }
    }

    /// Whether its particles stay in the order they were made, for a rope through them.
    pub fn keeps_order(&self) -> bool {
        self.keeps_order
    }

    /// The systems it starts, each with how many seconds later.
    pub fn children(&self) -> &[(Arc<Program>, f32)] {
        &self.children
    }

    /// Whether it or a system below it looks for walls around its particles.
    pub fn traces(&self) -> bool {
        self.traces || self.children.iter().any(|(child, _)| child.traces())
    }

    /// Whether it or a system below it makes particles for ever.
    pub fn is_endless(&self) -> bool {
        self.emitters.iter().any(|part| part.function.is_endless() && part.fade.returns())
            || self.children.iter().any(|(child, _)| child.is_endless())
    }

    /// The system and all below it.
    pub fn all(&self) -> Vec<&Program> {
        let below = self.children.iter().flat_map(|(child, _)| child.all());
        std::iter::once(self).chain(below).collect()
    }
}

/// Whether Mallet runs a function in a simpler way than the game: ones that need a model
/// or the light of the map, and settings there is no code for.
fn partly(function: &Function) -> bool {
    let settings = &function.settings;
    let on = |name: &str| settings.bool(name, false);
    match function.name.to_ascii_lowercase().as_str() {
        "color lit per particle" | "movement lock to bone" | "position on model random" => true,
        "velocity repulse from world" => on("inherit from parent"),
        "collision via traces" => settings.int("collision mode", 0) != 0,
        "position in cp hierarchy" => settings.float("growth time", 0.0) > 0.0,
        "color light from control point" => (1..=4).any(|light| on(&format!("light {light} dynamic light"))),
        "color random" => settings.float("tint_perc", 0.0) > 0.0,
        "set child control points from particle positions" => ["orientation", "density", "velocity", "radius"]
            .iter()
            .any(|what| on(&format!("set cp {what} for particles"))),
        "render_animated_sprites" | "render_sprite_trail" => {
            settings.int("visibility proxy input control point number", -1) >= 0
        }
        _ => false,
    }
}

/// The initializers in the order they run, as the game has it: those that give values
/// in the order of the file, leaving out one whose fields all have theirs already, and
/// then those that change values.
fn in_order(initializers: Vec<Part<dyn Initializer>>) -> Vec<Part<dyn Initializer>> {
    let (changing, mut giving): (Vec<_>, Vec<_>) =
        initializers.into_iter().partition(|part| part.function.modifies());
    let mut given = 0;
    giving.retain(|part| {
        let fields = part.function.writes();
        let needed = fields & !given != 0;
        given |= fields;
        needed
    });
    giving.extend(changing);
    giving
}

/// Reads the functions of one kind, noting those there is no code for.
fn parts<T: ?Sized>(
    definition: &Definition,
    kind: FunctionKind,
    read: impl Fn(&str, &Settings) -> Option<Box<T>>,
    unsupported: &mut Vec<(FunctionKind, String)>,
) -> Vec<Part<T>> {
    let read = |function: &Function| match read(&function.name.to_ascii_lowercase(), &function.settings) {
        Some(made) => Some(Part {
            fade: Fade::read(&function.settings),
            function: made,
        }),
        None => {
            unsupported.push((kind, function.name.to_string()));
            None
        }
    };
    definition.of_kind(kind).filter_map(read).collect()
}

/// The particles of a system and what its functions may read and change.
#[derive(Debug)]
pub struct Body {
    pub particles: Vec<Particle>,
    /// Seconds since the system started.
    pub time: f32,
    /// How long the step that is running is.
    pub(crate) step: f32,
    /// How long the last call of [`System::advance`] was. The way from a particle's last
    /// place to its present one took this long.
    pub(crate) last_step: f32,
    pub points: Box<[ControlPoint; CONTROL_POINTS]>,
    /// The highest control point that was given a place.
    pub(crate) highest_point: usize,
    seed: i32,
    /// How many random numbers were drawn.
    drawn: i32,
    /// Where the random numbers of the operator that is running start.
    operator: i32,
    next_id: i32,
    most: usize,
    blank: Particle,
    sequences: Vec<f32>,
    /// The last places its particles were found to hit.
    impacts: Vec<Vec3>,
    /// The same of the system it belongs to.
    pub(crate) parent_impacts: Vec<Vec3>,
}

impl Body {
    /// Adds places its particles hit to the last `most` it keeps.
    pub(crate) fn keep_impacts(&mut self, places: &[Vec3], most: usize) {
        self.impacts.extend_from_slice(places);
        let old = self.impacts.len().saturating_sub(most);
        self.impacts.drain(..old);
    }

    /// The next random number between `min` and `max`.
    pub(crate) fn random(&mut self, min: f32, max: f32) -> f32 {
        self.random_power(min, max, 1.0)
    }

    /// The next random number between `min` and `max`, closer to `min` the higher the
    /// `exponent` above 1.
    pub(crate) fn random_power(&mut self, min: f32, max: f32, exponent: f32) -> f32 {
        let number = random::random(self.seed.wrapping_add(self.drawn));
        self.drawn = self.drawn.wrapping_add(1);
        min + (max - min) * if exponent == 1.0 { number } else { number.powf(exponent) }
    }

    /// Random number `number` of a particle for the operator that is running, from 0 to
    /// 1. It is the same in every step.
    pub(crate) fn particle_random(&self, particle: i32, number: i32) -> f32 {
        random::random(
            self.seed
                .wrapping_add(self.operator)
                .wrapping_add(number)
                .wrapping_add(particle),
        )
    }

    /// Where control point `index` is; the first one stands in for a wrong number.
    pub(crate) fn point(&self, index: i32) -> &ControlPoint {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.points.get(index))
            .unwrap_or(&self.points[0])
    }

    /// Where control point `index` was at `time`, which lies in the step that is running.
    pub(crate) fn point_at(&self, index: i32, time: f32) -> Vec3 {
        let point = self.point(index);
        if self.step <= 0.0 {
            return point.position;
        }
        let back = ((self.time - time) / self.step).clamp(0.0, 1.0);
        point.position.lerp(point.previous, back)
    }

    /// How long animation sequence `number` of the material lasts.
    pub(crate) fn sequence_length(&self, number: usize) -> f32 {
        self.sequences.get(number).copied().unwrap_or(1.0)
    }

    /// Makes up to `count` particles, `created` giving the time each was made at by its
    /// place among them.
    pub(crate) fn emit(&mut self, count: usize, created: impl Fn(usize, usize) -> f32) -> Range<usize> {
        let start = self.particles.len();
        let count = count.min(self.most.saturating_sub(start));
        for index in 0..count {
            let mut particle = self.blank;
            particle.created = created(index, count);
            self.next_id = self.next_id.wrapping_add(1);
            particle.id = self.next_id;
            self.particles.push(particle);
        }
        start..start + count
    }
}

/// What an operator runs with.
pub(crate) struct Run<'a> {
    pub body: &'a mut Body,
    pub program: &'a Program,
    /// What the constraints of the program remember, in their order.
    pub constraints: &'a mut [Memory],
    pub children: &'a mut [System],
    pub world: &'a dyn World,
}

/// A running particle system.
#[derive(Debug)]
pub struct System {
    program: Arc<Program>,
    body: Body,
    emitters: Vec<Memory>,
    initializers: Vec<Memory>,
    operators: Vec<Memory>,
    constraints: Vec<Memory>,
    children: Vec<System>,
    started: bool,
    /// Whether it makes no more particles.
    stopped: bool,
}

impl System {
    /// Starts a system. Two with the same `seed` run alike.
    pub fn new(program: &Arc<Program>, seed: i32) -> Self {
        Self::delayed(program, seed, 0.0)
    }

    fn delayed(program: &Arc<Program>, seed: i32, delay: f32) -> Self {
        let memories = |count: usize| vec![Memory::default(); count];
        Self {
            body: Body {
                particles: Vec::new(),
                time: -delay,
                step: 0.0,
                last_step: FIRST_STEP,
                points: Box::new([ControlPoint::default(); CONTROL_POINTS]),
                highest_point: 0,
                seed,
                drawn: 0,
                operator: 0,
                next_id: seed.wrapping_sub(1),
                most: program.max_particles,
                blank: program.blank,
                sequences: program.sequences.clone(),
                impacts: Vec::new(),
                parent_impacts: Vec::new(),
            },
            emitters: memories(program.emitters.len()),
            initializers: memories(program.initializers.len()),
            operators: memories(program.operators.len()),
            constraints: memories(program.constraints.len()),
            children: program
                .children
                .iter()
                .enumerate()
                .map(|(index, (child, child_delay))| {
                    Self::delayed(child, seed.wrapping_add(129 * (index as i32 + 1)), delay + child_delay)
                })
                .collect(),
            program: Arc::clone(program),
            started: false,
            stopped: false,
        }
    }

    pub fn program(&self) -> &Arc<Program> {
        &self.program
    }

    pub fn particles(&self) -> &[Particle] {
        &self.body.particles
    }

    /// Seconds since it started; below 0 while a child waits for its delay.
    pub fn time(&self) -> f32 {
        self.body.time
    }

    /// How long the way from a particle's last place to its present one took.
    pub fn last_step(&self) -> f32 {
        self.body.step
    }

    pub fn points(&self) -> &[ControlPoint; CONTROL_POINTS] {
        &self.body.points
    }

    pub fn children(&self) -> &[System] {
        &self.children
    }

    /// The system and all below it.
    pub fn all(&self) -> Vec<&System> {
        let below = self.children.iter().flat_map(|child| child.all());
        std::iter::once(self).chain(below).collect()
    }

    /// Puts control point `index` somewhere, in this system and those below it.
    pub fn set_point(&mut self, index: usize, position: Vec3, axes: Axes) {
        self.place_point(index, position);
        self.turn_point(index, axes);
    }

    pub(crate) fn place_point(&mut self, index: usize, position: Vec3) {
        if let Some(point) = self.body.points.get_mut(index) {
            point.position = position;
            self.body.highest_point = self.body.highest_point.max(index);
        }
        for child in &mut self.children {
            child.place_point(index, position);
        }
    }

    pub(crate) fn turn_point(&mut self, index: usize, axes: Axes) {
        if let Some(point) = self.body.points.get_mut(index) {
            point.axes = axes;
        }
        for child in &mut self.children {
            child.turn_point(index, axes);
        }
    }

    /// Says which control point another belongs to.
    pub fn set_point_parent(&mut self, index: usize, parent: usize) {
        if let Some(point) = self.body.points.get_mut(index) {
            point.parent = parent.min(CONTROL_POINTS - 1);
        }
        for child in &mut self.children {
            child.set_point_parent(index, parent);
        }
    }

    /// Runs the system on by `seconds`, in steps no longer than its file allows.
    pub fn advance(&mut self, seconds: f32, world: &dyn World) {
        if seconds <= 0.0 || !seconds.is_finite() {
            return;
        }
        if self.body.time < 0.0 {
            self.body.time += seconds;
            self.keep_points();
        } else {
            if !self.started {
                self.start(world);
            }
            let mut left = seconds;
            for _ in 0..MOST_STEPS {
                let step = left.min(self.program.longest_step);
                self.step(step, world);
                left -= step;
                if left <= f32::EPSILON {
                    break;
                }
            }
            self.keep_points();
            self.body.last_step = seconds;
        }
        for child in &mut self.children {
            child.body.parent_impacts.clone_from(&self.body.impacts);
            child.advance(seconds, world);
        }
    }

    /// Makes the particles a system starts out with.
    fn start(&mut self, world: &dyn World) {
        self.started = true;
        self.keep_points();
        self.run_operators(true, world);
        let time = self.body.time;
        let new = self.body.emit(self.program.initial_particles, |_, _| time);
        self.initialize(new, world);
    }

    /// Remembers where the control points are for the next step.
    fn keep_points(&mut self) {
        for point in self.body.points.iter_mut() {
            point.previous = point.position;
        }
    }

    fn step(&mut self, step: f32, world: &dyn World) {
        self.body.step = step;
        self.body.time += step;
        self.run_operators(true, world);
        if !self.stopped {
            self.emit(world);
        }
        self.run_operators(false, world);
    }

    fn emit(&mut self, world: &dyn World) {
        let program = Arc::clone(&self.program);
        for (index, part) in program.emitters.iter().enumerate() {
            let strength = part.fade.strength(self.body.time);
            if strength > 0.0 {
                let new = part.function.emit(&mut self.body, &mut self.emitters[index], strength);
                self.initialize(new, world);
            }
        }
    }

    fn initialize(&mut self, new: Range<usize>, world: &dyn World) {
        if new.is_empty() {
            return;
        }
        let program = Arc::clone(&self.program);
        let given = program.initializers.iter().fold(0, |fields, part| fields | part.function.writes());
        for particle in &mut self.body.particles[new.clone()] {
            particle.clear(given);
        }
        for (part, memory) in program.initializers.iter().zip(&mut self.initializers) {
            part.function.initialize(&mut self.body, memory, new.clone(), world);
        }
        for particle in &mut self.body.particles[new] {
            particle.keep_initial();
        }
    }

    fn run_operators(&mut self, before_emitters: bool, world: &dyn World) {
        let program = Arc::clone(&self.program);
        for (index, part) in program.operators.iter().enumerate() {
            if part.function.before_emitters() != before_emitters {
                continue;
            }
            let strength = part.fade.strength(self.body.time);
            if strength <= 0.0 {
                continue;
            }
            self.body.operator = index as i32 * OPERATOR_NUMBERS;
            let mut run = Run {
                body: &mut self.body,
                program: &program,
                constraints: &mut self.constraints,
                children: &mut self.children,
                world,
            };
            part.function.operate(&mut run, &mut self.operators[index], strength);
            self.remove_dead();
        }
    }

    /// Takes out the dead particles. A system whose particles hang together in a rope
    /// keeps them in order; others fill a gap with their last particle.
    fn remove_dead(&mut self) {
        let particles = &mut self.body.particles;
        if self.program.keeps_order {
            particles.retain(|particle| !particle.dead);
            return;
        }
        let mut index = 0;
        while index < particles.len() {
            if particles[index].dead {
                particles.swap_remove(index);
            } else {
                index += 1;
            }
        }
    }

    /// Lets the particles there are live on without new ones.
    pub fn stop(&mut self) {
        self.stopped = true;
        for child in &mut self.children {
            child.stop();
        }
    }

    /// Whether it has no particles and will never make any.
    pub fn is_finished(&self) -> bool {
        let emits = !self.stopped
            && (self.body.time < 0.0
                || !self.started
                || self
                    .program
                    .emitters
                    .iter()
                    .zip(&self.emitters)
                    .any(|(part, memory)| part.function.may_emit(&self.body, memory)));
        !emits && self.body.particles.is_empty() && self.children.iter().all(System::is_finished)
    }

    /// How many particles it and the systems below it have.
    pub fn particle_count(&self) -> usize {
        self.body.particles.len() + self.children.iter().map(System::particle_count).sum::<usize>()
    }

    /// The box around its particles and those of the systems below it. A system with
    /// none has the box its file gives it, around its first control point.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let origin = self.body.points[0].position;
        let (min, max) = self.program.bounds;
        let empty = (origin + min.min(max), origin + max.max(min));
        self.all()
            .into_iter()
            .flat_map(|system| &system.body.particles)
            .map(|particle| {
                let reach = Vec3::splat(particle.radius.abs());
                let (from, to) = (particle.position, particle.previous);
                (from.min(to) - reach, from.max(to) + reach)
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
            .unwrap_or(empty)
    }
}
