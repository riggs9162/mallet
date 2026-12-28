//! What changes the particles of a system from step to step.

use std::f32::consts::TAU;

use super::{field, Axes, Memory, Operator, Particle, Run, CONTROL_POINTS};
use crate::definition::Settings;
use crate::random;
use glam::Vec3;

/// The part of a second `drag` is measured in.
const DRAG_STEP: f32 = 1.0 / 30.0;

/// The library's ages fall a hair short of the exact ones, so a window still takes the step
/// that ends on its edge.
const AGE_SHORT: f32 = 1.0 - 1.0 / 4_000_000.0;
/// The bias of the falloff of a `distance fade range`.
const LOCK_BIAS: f32 = 0.8;
/// Where the noise of the second and third number of `Noise Vector` is read.
const NOISE_APART: [Vec3; 3] = [Vec3::ZERO, Vec3::new(17.3, 41.7, 89.1), Vec3::new(113.9, 61.1, 29.5)];

/// Reads the operator `name`, given in lower case; `None` for one there is no code for.
pub(super) fn read(name: &str, settings: &Settings) -> Option<Box<dyn Operator>> {
    Some(match name {
        "movement basic" => Box::new(Movement {
            gravity: settings.vector("gravity", Vec3::ZERO),
            drag: settings.float("drag", 0.0),
            passes: settings.int("max constraint passes", 3),
        }),
        "lifespan decay" => Box::new(LifespanDecay),
        "radius scale" => Box::new(RadiusScale {
            window: Window::read(settings, "start_time", "end_time"),
            from: settings.float("radius_start_scale", 1.0),
            to: settings.float("radius_end_scale", 1.0),
            ease: settings.bool("ease_in_and_out", false),
            bias: settings.float("scale_bias", 0.5),
        }),
        "alpha fade out random" => Box::new(FadeOut {
            time: RandomTime::read(settings, "fade out time"),
            proportional: settings.bool("proportional 0/1", true),
            ease: settings.bool("ease in and out", true),
            bias: settings.float("fade bias", 0.5),
        }),
        "alpha fade in random" => Box::new(FadeIn {
            time: RandomTime::read(settings, "fade in time"),
            proportional: settings.bool("proportional 0/1", true),
            exponent: settings.float("fade in curve exponent", 0.0),
        }),
        "color fade" => {
            let [red, green, blue, _] = settings
                .color("color_fade", [255; 4])
                .map(|part| f32::from(part) / 255.0);
            Box::new(ColorFade {
                to: Vec3::new(red, green, blue),
                window: Window::read(settings, "fade_start_time", "fade_end_time"),
                ease: settings.bool("ease_in_and_out", true),
            })
        }
        "rotation spin roll" => Box::new(Spin::read(settings, field::ROTATION, "spin")),
        "rotation spin yaw" => Box::new(Spin::read(settings, field::YAW, "yaw")),
        "rotation basic" => Box::new(Turning),
        "alpha fade and decay" => {
            let mut starts = [
                settings.float("start_fade_in_time", 0.0),
                settings.float("start_fade_out_time", 0.5),
            ];
            let mut ends = [
                settings.float("end_fade_in_time", 0.5),
                settings.float("end_fade_out_time", 1.0),
            ];
            if starts[0] > starts[1] {
                starts.swap(0, 1);
            }
            if ends[0] > ends[1] {
                ends.swap(0, 1);
            }
            Box::new(FadeAndDecay {
                from: settings.float("start_alpha", 1.0),
                to: settings.float("end_alpha", 0.0),
                fade_in: Window {
                    start: starts[0],
                    end: ends[0],
                },
                fade_out: Window {
                    start: starts[1],
                    end: ends[1],
                },
            })
        }
        "oscillate scalar" => Box::new(OscillateScalar {
            field: settings.int("oscillation field", field::ALPHA),
            rate: [
                settings.float("oscillation rate min", 0.0),
                settings.float("oscillation rate max", 0.0),
            ],
            frequency: [
                settings.float("oscillation frequency min", 1.0),
                settings.float("oscillation frequency max", 1.0),
            ],
            swing: Swing::read(settings),
        }),
        "oscillate vector" => Box::new(OscillateVector {
            field: settings.int("oscillation field", field::POSITION),
            rate: [
                settings.vector("oscillation rate min", Vec3::ZERO),
                settings.vector("oscillation rate max", Vec3::ZERO),
            ],
            frequency: [
                settings.vector("oscillation frequency min", Vec3::ONE),
                settings.vector("oscillation frequency max", Vec3::ONE),
            ],
            swing: Swing::read(settings),
        }),
        "movement lock to control point" => Box::new(Lock {
            point: settings.int("control_point_number", 0),
            start: RandomTime::read_lock(settings, "start_fadeout"),
            end: RandomTime::read_lock(settings, "end_fadeout"),
            reach: settings.float("distance fade range", 0.0),
            turns: settings.bool("lock rotation", false),
        }),
        "movement lock to bone" => {
            let fixed = |name: &str, unset: f32| {
                let time = Some(settings.float(name, 0.0))
                    .filter(|time| *time > 0.0)
                    .unwrap_or(unset);
                RandomTime {
                    min: time,
                    max: time,
                    exponent: 1.0,
                }
            };
            Box::new(Lock {
                point: settings.int("control_point_number", 0),
                start: fixed("lifetime fade start", f32::MAX),
                end: fixed("lifetime fade end", f32::MAX),
                reach: 0.0,
                turns: false,
            })
        }
        "movement dampen relative to control point" => Box::new(Dampen {
            point: settings.int("control_point_number", 0),
            range: settings.float("falloff range", 100.0),
            scale: settings.float("dampen scale", 1.0),
        }),
        "color light from control point" => Box::new(Lit::read(settings)),
        "set child control points from particle positions" => Box::new(ChildPoints {
            group: settings.int("group id to affect", 0),
            first_point: settings.int("first control point to set", 0),
            count: settings.int("# of control points to set", 1),
            first_particle: settings.int("first particle to copy", 0),
        }),
        "set control point positions" => {
            let placed = |which: &str, number: i32, location: Vec3| PlacedPoint {
                number: settings.int(&format!("{which} control point number"), number),
                parent: settings.int(&format!("{which} control point parent"), 0),
                location: settings.vector(&format!("{which} control point location"), location),
            };
            Box::new(PointPositions {
                points: [
                    placed("first", 1, Vec3::new(128.0, 0.0, 0.0)),
                    placed("second", 2, Vec3::new(0.0, 128.0, 0.0)),
                    placed("third", 3, Vec3::new(-128.0, 0.0, 0.0)),
                    placed("fourth", 4, Vec3::new(0.0, -128.0, 0.0)),
                ],
                in_world: settings.bool("set positions in world space", false),
                from: settings.int("control point to offset positions from", 0),
            })
        }
        "set control point to player" => Box::new(PlayerPoint {
            number: settings.int("control point number", 1),
            offset: settings.vector("control point offset", Vec3::ZERO),
        }),
        "set control point to impact point" => Box::new(ImpactPoint {
            number: settings.int("control point to set", 1),
            from: settings.int("control point to trace from", 1),
            direction: settings.vector("trace direction override", Vec3::ZERO),
            length: settings.float("max trace length", 1024.0),
            offset: settings.float("offset end point amount", 0.0),
            every: settings.float("trace update rate", 0.5),
        }),
        "cull random" => Box::new(CullRandom {
            window: Window::read(settings, "cull start time", "cull end time"),
            exponent: settings.float("cull time exponent", 1.0),
            share: settings.float("cull percentage", 0.5),
        }),
        "cull when crossing plane" => Box::new(CullPlane {
            point: settings.int("control point for point on plane", 0),
            offset: settings.float("cull plane offset", 0.0),
            normal: settings.vector("plane normal", Vec3::Z).normalize_or_zero(),
        }),
        "cull when crossing sphere" => Box::new(CullSphere {
            point: settings.int("control point", 0),
            offset: settings.vector("control point offset", Vec3::ZERO),
            distance: settings.float("cull distance", 0.0),
            inside: settings.bool("cull inside instead of outside", false),
        }),
        "lifespan minimum velocity decay" => Box::new(SlowDecay {
            speed: settings.float("minimum velocity", 1.0),
        }),
        "remap distance to control point to scalar" => Box::new(RemapDistance {
            point: settings.int("control point", 0),
            map: Map::read(settings, "distance minimum", "distance maximum"),
            sight: settings.bool("ensure line of sight", false),
            longest: settings.float("maximum trace length", -1.0),
            blocked: settings.float("los failure scalar", 0.0),
            of_initial: settings.bool("output is scalar of initial random range", false),
            only_within: settings.bool("only active within specified distance", false),
        }),
        "remap scalar" => Box::new(RemapScalar {
            input: settings.int("input field", field::ALPHA),
            map: Map::read(settings, "input minimum", "input maximum"),
        }),
        "remap control point to scalar" => Box::new(RemapPoint {
            point: settings.int("input control point number", 0),
            axis: settings.int("input field 0-2 x/y/z", 0),
            map: Map::read(settings, "input minimum", "input maximum"),
            of_current: settings.bool("output is scalar of initial random range", false),
        }),
        "remap dot product to scalar" => Box::new(RemapDot {
            first: settings.int("first input control point", 0),
            second: settings.int("second input control point", 0),
            map: Map::read(settings, "input minimum (-1 to 1)", "input maximum (-1 to 1)"),
            of_current: settings.bool("output is scalar of initial random range", false),
            only_within: settings.bool("only active within specified input range", false),
        }),
        "noise scalar" => Box::new(NoiseScalar {
            scale: settings.float("noise coordinate scale", 0.1),
            field: settings.int("output field", field::RADIUS),
            min: settings.float("output minimum", 0.0),
            max: settings.float("output maximum", 1.0),
        }),
        "noise vector" => Box::new(NoiseVector {
            scale: settings.float("noise coordinate scale", 0.1),
            field: settings.int("output field", field::TINT),
            min: settings.vector("output minimum", Vec3::ZERO),
            max: settings.vector("output maximum", Vec3::ONE),
        }),
        _ => return None,
    })
}

/// `Movement Basic`: particles keep their speed, pulled by gravity and the system's
/// forces, slowed by drag and held by its constraints. A constraint that moved a particle
/// makes the others run once more, but not itself.
#[derive(Debug)]
struct Movement {
    gravity: Vec3,
    /// The share of its speed a particle loses in a thirtieth of a second.
    drag: f32,
    passes: i32,
}

impl Operator for Movement {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let step = run.body.step;
        let mut forces = vec![self.gravity; run.body.particles.len()];
        for part in &run.program.forces {
            let strength = part.fade.strength(run.body.time);
            if strength > 0.0 {
                part.function.add(run.body, &mut forces, strength);
            }
        }
        let kept = (1.0 - self.drag).max(0.0).powf(step / DRAG_STEP) * step / run.body.last_step;
        for (particle, force) in run.body.particles.iter_mut().zip(&forces) {
            let moved = (particle.position - particle.previous) * kept + *force * (step * step);
            particle.previous = particle.position;
            particle.position += moved;
        }
        let time = run.body.time;
        let constraints = || {
            let active = |fade: &super::Fade| fade.strength(time) > 0.0;
            run.program
                .constraints
                .iter()
                .enumerate()
                .filter(move |(_, part)| active(&part.fade))
        };
        let mut settled = vec![false; run.program.constraints.len()];
        for _ in 0..self.passes.max(0) {
            for (index, part) in constraints().filter(|(_, part)| !part.function.last()) {
                if settled[index] {
                    continue;
                }
                if part.function.enforce(run.body, &mut run.constraints[index], run.world) {
                    settled.fill(false);
                }
                settled[index] = true;
            }
            if constraints().all(|(index, part)| part.function.last() || settled[index]) {
                break;
            }
        }
        for (index, part) in constraints().filter(|(_, part)| part.function.last()) {
            part.function.enforce(run.body, &mut run.constraints[index], run.world);
        }
    }
}

/// `Lifespan Decay`: particles die at the end of their life.
#[derive(Debug)]
struct LifespanDecay;

impl Operator for LifespanDecay {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let time = run.body.time;
        for particle in &mut run.body.particles {
            particle.dead |= time - particle.created >= particle.life;
        }
    }
}

/// A particle's age as a share of its life, as the library rounds it.
fn age(particle: &Particle, time: f32) -> f32 {
    particle.age(time) * AGE_SHORT
}

fn lerp(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share
}

fn smooth(share: f32) -> f32 {
    share * share * (3.0 - 2.0 * share)
}

/// Schlick's bias: 0.5 leaves `share` as it is, more raises it and less lowers it.
fn biased(share: f32, bias: f32) -> f32 {
    if bias == 0.5 || bias <= 0.0 || bias >= 1.0 {
        return share;
    }
    share / ((1.0 / bias - 2.0) * (1.0 - share) + 1.0)
}

/// Writes a field with one number, `strength` of the way from what it holds.
fn blend(particle: &mut Particle, number: i32, value: f32, strength: f32) {
    let value = if number == field::ALPHA {
        value.clamp(0.0, 1.0)
    } else {
        value
    };
    let mixed = lerp(particle.scalar(number), value, strength);
    if mixed.is_finite() {
        particle.set_scalar(number, mixed);
    }
}

/// Puts a control point somewhere for this system and those below it.
fn place(run: &mut Run<'_>, number: i32, position: Vec3) {
    let Ok(index) = usize::try_from(number) else {
        return;
    };
    if index >= CONTROL_POINTS || !position.is_finite() {
        return;
    }
    run.body.points[index].position = position;
    run.body.highest_point = run.body.highest_point.max(index);
    for child in run.children.iter_mut() {
        child.place_point(index, position);
    }
}

/// A stretch of a particle's life.
#[derive(Debug, Clone, Copy)]
struct Window {
    start: f32,
    end: f32,
}

impl Window {
    fn read(settings: &Settings, start: &str, end: &str) -> Self {
        Self {
            start: settings.float(start, 0.0),
            end: settings.float(end, 1.0),
        }
    }

    fn holds(&self, time: f32) -> bool {
        time >= self.start && time < self.end
    }

    /// How far through the window `time` is; only for one [`Self::holds`] is true of.
    fn share(&self, time: f32) -> f32 {
        (time - self.start) / (self.end - self.start)
    }
}

/// A time each particle draws for itself.
#[derive(Debug, Clone, Copy)]
struct RandomTime {
    min: f32,
    max: f32,
    exponent: f32,
}

impl RandomTime {
    fn read(settings: &Settings, name: &str) -> Self {
        Self {
            min: settings.float(&format!("{name} min"), 0.25),
            max: settings.float(&format!("{name} max"), 0.25),
            exponent: settings.float(&format!("{name} exponent"), 1.0),
        }
    }

    fn read_lock(settings: &Settings, name: &str) -> Self {
        Self {
            min: settings.float(&format!("{name}_min"), 1.0),
            max: settings.float(&format!("{name}_max"), 1.0),
            exponent: settings.float(&format!("{name}_exponent"), 1.0),
        }
    }

    fn pick(&self, random: f32) -> f32 {
        lerp(self.min, self.max, random.powf(self.exponent))
    }
}

/// `Radius Scale`: the first radius times a scale that moves from one value to the other
/// within its window. Outside the window the radius is left as it is.
#[derive(Debug)]
struct RadiusScale {
    window: Window,
    from: f32,
    to: f32,
    ease: bool,
    bias: f32,
}

impl Operator for RadiusScale {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let time = run.body.time;
        for particle in &mut run.body.particles {
            let age = age(particle, time);
            if self.window.holds(age) {
                let share = self.window.share(age);
                let share = if self.ease {
                    smooth(share)
                } else {
                    biased(share, self.bias)
                };
                particle.radius = particle.initial.radius * lerp(self.from, self.to, share);
            }
        }
    }
}

/// `Alpha Fade Out Random`: the first alpha falls to nothing at the end of life.
#[derive(Debug)]
struct FadeOut {
    time: RandomTime,
    /// Whether the fade time is a share of the life and not seconds.
    proportional: bool,
    ease: bool,
    bias: f32,
}

impl Operator for FadeOut {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let time = run.body.time;
        for index in 0..run.body.particles.len() {
            let drawn = self
                .time
                .pick(run.body.particle_random(run.body.particles[index].id, 0));
            let particle = &mut run.body.particles[index];
            let (now, end) = if self.proportional {
                (age(particle, time), 1.0)
            } else {
                (time - particle.created, particle.life)
            };
            let start = end - drawn;
            if now < start {
                continue;
            }
            let share = if drawn > 0.0 {
                ((now - start) / drawn).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let share = if self.ease {
                smooth(share)
            } else {
                biased(share, self.bias)
            };
            particle.alpha = particle.initial.alpha * (1.0 - share);
        }
    }
}

/// `Alpha Fade In Random`: the alpha rises from nothing to its first value.
#[derive(Debug)]
struct FadeIn {
    time: RandomTime,
    proportional: bool,
    /// The power of the curve; 0 for a smooth start and end.
    exponent: f32,
}

impl Operator for FadeIn {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let time = run.body.time;
        for index in 0..run.body.particles.len() {
            let drawn = self
                .time
                .pick(run.body.particle_random(run.body.particles[index].id, 0));
            let particle = &mut run.body.particles[index];
            let now = if self.proportional {
                age(particle, time)
            } else {
                time - particle.created
            };
            if now < drawn {
                let share = (now / drawn).clamp(0.0, 1.0);
                let share = if self.exponent == 0.0 {
                    smooth(share)
                } else {
                    share.powf(self.exponent)
                };
                particle.alpha = particle.initial.alpha * share;
            }
        }
    }
}

/// `Color Fade`: from the first colour to another. It holds the first colour before the
/// window and the other after it; a window of no length does nothing.
#[derive(Debug)]
struct ColorFade {
    to: Vec3,
    window: Window,
    ease: bool,
}

impl Operator for ColorFade {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        if self.window.start == self.window.end {
            return;
        }
        let time = run.body.time;
        for particle in &mut run.body.particles {
            let share = self.window.share(age(particle, time)).clamp(0.0, 1.0);
            let share = if self.ease { smooth(share) } else { share };
            particle.tint = particle.initial.tint.lerp(self.to, share);
        }
    }
}

/// `Rotation Spin Roll` and `Rotation Spin Yaw`. As measured, the angle grows by a full
/// turn's worth of the rate in radians each second, the rate slows to nothing over
/// `stop_time` of the life, and it never falls below the least rate, so a negative rate
/// with no least one stands still.
#[derive(Debug)]
struct Spin {
    field: i32,
    degrees: i32,
    stop: f32,
    least: i32,
}

impl Spin {
    fn read(settings: &Settings, field: i32, name: &str) -> Self {
        Self {
            field,
            degrees: settings.int(&format!("{name}_rate_degrees"), 0),
            stop: settings.float(&format!("{name}_stop_time"), 0.0),
            least: settings.int(&format!("{name}_rate_min"), 0),
        }
    }
}

impl Operator for Spin {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        if self.degrees == 0 {
            return;
        }
        let (time, step) = (run.body.time, run.body.step);
        for particle in &mut run.body.particles {
            let left = if self.stop > 0.0 {
                (1.0 - age(particle, time) / self.stop).max(0.0)
            } else {
                1.0
            };
            let degrees = (self.degrees as f32 * left).max(self.least as f32);
            let mut angle = particle.scalar(self.field) + degrees.to_radians() * TAU * step * strength;
            if angle > TAU {
                angle -= TAU;
            } else if angle < -TAU {
                angle += TAU;
            }
            particle.set_scalar(self.field, angle);
        }
    }
}

/// `Rotation Basic`: particles turn at their rotation speed for as long as they were there.
#[derive(Debug)]
struct Turning;

impl Operator for Turning {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        let (time, step) = (run.body.time, run.body.step);
        for particle in &mut run.body.particles {
            let lived = (time - particle.created).min(step).max(0.0);
            particle.rotation += particle.rotation_speed * lived * strength;
        }
    }
}

/// `Alpha Fade and Decay`: fades in, fades out and takes particles at the end of life. Of
/// the two starts the earlier one belongs to the fade in, and so does the earlier end.
#[derive(Debug)]
struct FadeAndDecay {
    from: f32,
    to: f32,
    fade_in: Window,
    fade_out: Window,
}

impl Operator for FadeAndDecay {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let time = run.body.time;
        for particle in &mut run.body.particles {
            let age = age(particle, time);
            let first = particle.initial.alpha;
            if self.fade_in.holds(age) {
                particle.alpha = first * lerp(self.from, 1.0, smooth(self.fade_in.share(age)));
            }
            if self.fade_out.holds(age) {
                particle.alpha = first * lerp(1.0, self.to, smooth(self.fade_out.share(age)));
            }
            particle.dead |= time - particle.created >= particle.life;
        }
    }
}

/// When the oscillators swing and how.
#[derive(Debug)]
struct Swing {
    /// Whether the swing counts in shares of the life and not in the system's seconds.
    proportional: bool,
    start: [f32; 2],
    end: [f32; 2],
    /// Whether the start and end are shares of the life.
    window_proportional: bool,
    multiplier: f32,
    phase: f32,
}

impl Swing {
    fn read(settings: &Settings) -> Self {
        Self {
            proportional: settings.bool("proportional 0/1", true),
            start: [
                settings.float("start time min", 0.0),
                settings.float("start time max", 0.0),
            ],
            end: [settings.float("end time min", 1.0), settings.float("end time max", 1.0)],
            window_proportional: settings.bool("start/end proportional", true),
            multiplier: settings.float("oscillation multiplier", 2.0),
            phase: settings.float("oscillation start phase", 0.5),
        }
    }

    /// For a particle, how far along its swing is, if it swings at `time`. `drawn` are
    /// its random numbers for the start and the end.
    fn along(&self, particle: &Particle, time: f32, drawn: [f32; 2]) -> Option<f32> {
        let (age, seconds) = (age(particle, time), time - particle.created);
        let now = if self.window_proportional { age } else { seconds };
        let window = Window {
            start: lerp(self.start[0], self.start[1], drawn[0]),
            end: lerp(self.end[0], self.end[1], drawn[1]),
        };
        window.holds(now).then_some(if self.proportional { age } else { time })
    }

    /// The library's quick sine of `along` at `frequency`: a parabola for each half turn.
    fn wave(&self, along: f32, frequency: f32) -> f32 {
        let half_turns = self.multiplier * frequency * along + self.phase;
        let part = half_turns - half_turns.floor();
        let value = 4.0 * part * (1.0 - part);
        if half_turns.floor().rem_euclid(2.0) == 0.0 {
            value
        } else {
            -value
        }
    }
}

/// `Oscillate Scalar`: adds a swinging rate to a field with one number.
#[derive(Debug)]
struct OscillateScalar {
    field: i32,
    rate: [f32; 2],
    frequency: [f32; 2],
    swing: Swing,
}

impl Operator for OscillateScalar {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        let (time, step) = (run.body.time, run.body.step);
        for index in 0..run.body.particles.len() {
            let id = run.body.particles[index].id;
            let random = |number| run.body.particle_random(id, number);
            let [frequency, rate, start, end] = [0, 1, 11, 12].map(random);
            let particle = &mut run.body.particles[index];
            let Some(along) = self.swing.along(particle, time, [start, end]) else {
                continue;
            };
            let wave = self
                .swing
                .wave(along, lerp(self.frequency[0], self.frequency[1], frequency));
            let added = lerp(self.rate[0], self.rate[1], rate) * wave * step * strength;
            blend(particle, self.field, particle.scalar(self.field) + added, 1.0);
        }
    }
}

/// `Oscillate Vector`: adds a swinging rate to a field with three numbers.
#[derive(Debug)]
struct OscillateVector {
    field: i32,
    rate: [Vec3; 2],
    frequency: [Vec3; 2],
    swing: Swing,
}

impl Operator for OscillateVector {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        let (time, step) = (run.body.time, run.body.step);
        for index in 0..run.body.particles.len() {
            let id = run.body.particles[index].id;
            let random = |number| run.body.particle_random(id, number);
            let frequency = Vec3::from_array([8, 12, 15].map(random));
            let rate = Vec3::from_array([3, 7, 9].map(random));
            let ends = [11, 12].map(random);
            let particle = &mut run.body.particles[index];
            let Some(along) = self.swing.along(particle, time, ends) else {
                continue;
            };
            let frequency = self.frequency[0] + (self.frequency[1] - self.frequency[0]) * frequency;
            let rate = self.rate[0] + (self.rate[1] - self.rate[0]) * rate;
            let wave = Vec3::from_array(frequency.to_array().map(|frequency| self.swing.wave(along, frequency)));
            let mut value = particle.vector(self.field) + rate * wave * (step * strength);
            if self.field == field::TINT {
                value = value.clamp(Vec3::ZERO, Vec3::ONE);
            }
            if value.is_finite() {
                particle.set_vector(self.field, value);
            }
        }
    }
}

/// `Movement Lock to Control Point` and `Movement Lock to Bone`: particles move along with
/// a control point until their fade takes them off it. A particle born during a step gets
/// the part of the movement it was there for. As the library does, a point last seen at
/// the world's origin counts as not seen yet. Without models the bone lock follows the
/// point itself.
#[derive(Debug)]
struct Lock {
    point: i32,
    start: RandomTime,
    end: RandomTime,
    /// How far from the point the lock reaches; 0 for any distance.
    reach: f32,
    turns: bool,
}

/// The number a [`Lock`] remembers: how often it has run.
const RUNS: usize = 0;

impl Operator for Lock {
    fn operate(&self, run: &mut Run<'_>, memory: &mut Memory, strength: f32) {
        let (time, step) = (run.body.time, run.body.step);
        let point = *run.body.point(self.point);
        let now = [point.position, point.axes.forward, point.axes.right, point.axes.up];
        if memory.points.first().is_none_or(|last| *last == Vec3::ZERO) || memory.points.len() != now.len() {
            memory.points = now.to_vec();
        }
        let before = Axes {
            forward: memory.points[1],
            right: memory.points[2],
            up: memory.points[3],
        };
        let moved = point.position - memory.points[0];
        let turned = self.turns && before != point.axes;
        let about = memory.points[0];
        memory.points.copy_from_slice(&now);
        let runs = memory.numbers[RUNS] as i32 % 512;
        memory.numbers[RUNS] += 1.0;
        if moved == Vec3::ZERO && !turned {
            return;
        }
        for index in 0..run.body.particles.len() {
            let id = run.body.particles[index].id;
            let start = self.start.pick(run.body.particle_random(id, 8 + 2 * runs));
            let end = self.end.pick(run.body.particle_random(id, 9 + 2 * runs));
            let particle = &mut run.body.particles[index];
            let age = age(particle, time);
            let mut weight = if age < start {
                1.0
            } else if age < end {
                1.0 - (age - start) / (end - start)
            } else {
                continue;
            };
            if step > 0.0 {
                weight *= ((time - particle.created) / step).clamp(0.0, 1.0);
            }
            if self.reach > 0.0 {
                let near = 1.0 - particle.position.distance(about) / self.reach;
                weight *= biased(near.max(0.0), LOCK_BIAS);
            }
            weight *= strength;
            for place in [&mut particle.position, &mut particle.previous] {
                let mut target = *place + moved;
                if turned {
                    target = point.position + point.axes.rotate(before.unrotate(*place - about));
                }
                *place = place.lerp(target, weight);
            }
        }
    }
}

/// `Movement Dampen Relative to Control Point`: within the range particles lose speed the
/// nearer they are to the point.
#[derive(Debug)]
struct Dampen {
    point: i32,
    range: f32,
    scale: f32,
}

impl Operator for Dampen {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        let center = run.body.point(self.point).position;
        for particle in &mut run.body.particles {
            let distance = particle.position.distance(center);
            if distance >= self.range {
                continue;
            }
            let kept = (distance / self.range).powf(self.scale);
            if kept.is_finite() {
                let kept = lerp(1.0, kept, strength);
                particle.position = particle.previous + (particle.position - particle.previous) * kept;
            }
        }
    }
}

/// One of the lights of `Color Light From Control Point`.
#[derive(Debug)]
struct Light {
    point: i32,
    offset: Vec3,
    color: Vec3,
    /// The falloff is one over `squared d^2 + linear d + constant`.
    squared: f32,
    linear: f32,
    constant: f32,
    /// The direction and the cosines of the inner and outer cone of a spot light.
    spot: Option<(Vec3, f32, f32)>,
}

impl Light {
    fn read(settings: &Settings, number: usize) -> Option<Self> {
        let name = |what: &str| format!("light {number} {what}");
        let [red, green, blue, _] = settings.color(&name("color"), [0, 0, 0, 255]).map(f32::from);
        let color = Vec3::new(red, green, blue) / 255.0;
        if color == Vec3::ZERO {
            return None;
        }
        let half = settings.float(&name("50% distance"), 100.0).max(1.0);
        let zero = settings.float(&name("0% distance"), 200.0);
        let [squared, linear, constant] = falloff(half, if zero >= half { zero } else { 2.0 * half });
        let spot = settings.bool(&name("type 0=point 1=spot"), false).then(|| {
            let cone = |what: &str, default: f32| settings.float(&name(what), default).to_radians().cos();
            (
                settings.vector(&name("direction"), Vec3::ZERO).normalize_or_zero(),
                cone("spot inner cone", 30.0),
                cone("spot outer cone", 45.0),
            )
        });
        Some(Self {
            point: settings.int(&name("control point"), 0),
            offset: settings.vector(&name("control point offset"), Vec3::ZERO),
            color,
            squared,
            linear,
            constant,
            spot,
        })
    }
}

/// The `squared`, `linear` and `constant` terms of a light that has half its brightness at
/// `half` and next to none at `zero`, as `LightDesc_t::SetupNewStyleAttenuation` of the
/// Source SDK finds them.
fn falloff(half: f32, zero: f32) -> [f32; 3] {
    if zero <= half {
        return [0.0, 2.0 / half, 0.0];
    }
    let (half, zero) = (f64::from(half), f64::from(zero));
    let straight = 1.0 + 255.0 * half / zero;
    for blend in 0..=20 {
        let middle = lerp(2.0, straight as f32, blend as f32 * 0.05);
        let near = (f64::from(middle) - 1.0) / half;
        let squared = (255.0 / zero - near) / (zero - half);
        let linear = near - squared * half;
        if 2.0 * squared + linear >= 0.0 || blend == 20 {
            let scale = 2.0 / f64::from(middle);
            return [(squared * scale) as f32, (linear * scale) as f32, scale as f32];
        }
    }
    [0.0, 0.0, 2.0]
}

/// `Color Light From Control Point`, with its static lights: the colour times the bias plus
/// what the lights give. As measured, "initial colour" is the colour of the step before, so
/// the bias and the clamps build up. Normals point away from the first control point.
#[derive(Debug)]
struct Lit {
    lights: Vec<Light>,
    bias: f32,
    at_least_first: bool,
    at_most_first: bool,
    normals: bool,
    half_lambert: bool,
}

impl Lit {
    fn read(settings: &Settings) -> Self {
        Self {
            lights: (1..=4).filter_map(|number| Light::read(settings, number)).collect(),
            bias: settings.float("initial color bias", 0.0),
            at_least_first: settings.bool("clamp minimum light value to initial color", false),
            at_most_first: settings.bool("clamp maximum light value to initial color", false),
            normals: settings.bool("compute normals from control points", false),
            half_lambert: settings.bool("half-lambert normals", true),
        }
    }
}

impl Operator for Lit {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        let center = run.body.point(0).position;
        for index in 0..run.body.particles.len() {
            let position = run.body.particles[index].position;
            let mut sum = run.body.particles[index].tint * self.bias;
            for light in &self.lights {
                let source = run.body.point(light.point).position + light.offset;
                let distance = position.distance(source).max(1.0);
                let divisor = light.squared * distance * distance + light.linear * distance + light.constant;
                let mut shine = 1.0 / divisor.max(f32::EPSILON);
                let towards = (source - position).normalize_or_zero();
                if self.normals {
                    let facing = (position - center).normalize_or_zero().dot(towards);
                    shine *= if self.half_lambert {
                        facing * 0.5 + 0.5
                    } else {
                        facing.max(0.0)
                    };
                }
                if let Some((direction, inner, outer)) = light.spot {
                    let cone = (-towards.dot(direction) - outer) / (inner - outer).max(f32::EPSILON);
                    shine *= cone.clamp(0.0, 1.0);
                }
                sum += light.color * shine;
            }
            let particle = &mut run.body.particles[index];
            if self.at_least_first {
                sum = sum.max(particle.tint);
            }
            if self.at_most_first {
                sum = sum.min(particle.tint);
            }
            let lit = particle.tint.lerp(sum.clamp(Vec3::ZERO, Vec3::ONE), strength);
            if lit.is_finite() {
                particle.tint = lit;
            }
        }
    }
}

/// `Set child control points from particle positions`: each child of the group gets one
/// control point for each particle there is, up to the count.
#[derive(Debug)]
struct ChildPoints {
    group: i32,
    first_point: i32,
    count: i32,
    first_particle: i32,
}

impl Operator for ChildPoints {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let (Ok(first_point), Ok(first_particle)) =
            (usize::try_from(self.first_point), usize::try_from(self.first_particle))
        else {
            return;
        };
        let count = usize::try_from(self.count).unwrap_or(0).min(CONTROL_POINTS);
        let particles = run.body.particles.iter().skip(first_particle).take(count);
        for (offset, particle) in particles.enumerate() {
            for child in run
                .children
                .iter_mut()
                .filter(|child| child.program().group == self.group)
            {
                child.place_point(first_point.saturating_add(offset), particle.position);
            }
        }
    }
}

/// One control point of `Set Control Point Positions`.
#[derive(Debug)]
struct PlacedPoint {
    number: i32,
    parent: i32,
    location: Vec3,
}

/// `Set Control Point Positions`: four points at places given from another one, turned
/// with it, or in the world.
#[derive(Debug)]
struct PointPositions {
    points: [PlacedPoint; 4],
    in_world: bool,
    from: i32,
}

impl Operator for PointPositions {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let from = *run.body.point(self.from);
        for point in &self.points {
            let position = if self.in_world {
                point.location
            } else {
                from.position + from.axes.rotate(point.location)
            };
            place(run, point.number, position);
            let (Ok(number), Ok(parent)) = (usize::try_from(point.number), usize::try_from(point.parent)) else {
                continue;
            };
            if number < CONTROL_POINTS {
                run.body.points[number].parent = parent.min(CONTROL_POINTS - 1);
                for child in run.children.iter_mut() {
                    child.set_point_parent(number, parent);
                }
            }
        }
    }

    fn before_emitters(&self) -> bool {
        true
    }
}

/// `Set Control Point To Player`: a point where the player looks from.
#[derive(Debug)]
struct PlayerPoint {
    number: i32,
    offset: Vec3,
}

impl Operator for PlayerPoint {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let position = run.world.viewer() + self.offset;
        place(run, self.number, position);
    }

    fn before_emitters(&self) -> bool {
        true
    }
}

/// `Set Control Point to Impact Point`: a point where a line from another one first hits
/// the world, or at the line's end. The library has no such function, so this follows its
/// settings.
#[derive(Debug)]
struct ImpactPoint {
    number: i32,
    from: i32,
    /// The way the line goes; with none, the way the point it starts at faces.
    direction: Vec3,
    length: f32,
    /// How far off the surface the point is put.
    offset: f32,
    /// How many seconds pass between two traces.
    every: f32,
}

impl Operator for ImpactPoint {
    fn operate(&self, run: &mut Run<'_>, memory: &mut Memory, _strength: f32) {
        let time = run.body.time;
        if time >= memory.numbers[0] || memory.points.is_empty() {
            let from = *run.body.point(self.from);
            let way = self.direction.try_normalize().unwrap_or(from.axes.forward);
            let end = from.position + way * self.length;
            let hit = run.world.trace(from.position, end);
            memory.points = vec![hit.map_or(end, |hit| hit.position + hit.normal * self.offset)];
            memory.numbers[0] = time + self.every.max(0.0);
        }
        let position = memory.points[0];
        place(run, self.number, position);
    }
}

/// `Cull Random`: a share of the particles, each at its own time within the window.
#[derive(Debug)]
struct CullRandom {
    window: Window,
    exponent: f32,
    share: f32,
}

impl Operator for CullRandom {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        let time = run.body.time;
        for index in 0..run.body.particles.len() {
            let id = run.body.particles[index].id;
            let when = run.body.particle_random(id, 12).powf(self.exponent);
            let chosen = run.body.particle_random(id, 15) < self.share * strength;
            let particle = &mut run.body.particles[index];
            let age = age(particle, time);
            let due = age >= lerp(self.window.start, self.window.end, when);
            particle.dead |= chosen && due && age >= self.window.start && age <= self.window.end;
        }
    }
}

/// `Cull when crossing plane`: particles die once they are behind the plane, which the
/// offset moves back.
#[derive(Debug)]
struct CullPlane {
    point: i32,
    offset: f32,
    normal: Vec3,
}

impl Operator for CullPlane {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let center = run.body.point(self.point).position;
        for particle in &mut run.body.particles {
            particle.dead |= (particle.position - center).dot(self.normal) < -self.offset;
        }
    }
}

/// `Cull when crossing sphere`: particles die on leaving the sphere, or on entering it.
/// The library has no such function, so this follows its settings.
#[derive(Debug)]
struct CullSphere {
    point: i32,
    offset: Vec3,
    distance: f32,
    inside: bool,
}

impl Operator for CullSphere {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let center = run.body.point(self.point).position + self.offset;
        for particle in &mut run.body.particles {
            let distance = particle.position.distance(center);
            particle.dead |= if self.inside {
                distance < self.distance
            } else {
                distance > self.distance
            };
        }
    }
}

/// `Lifespan Minimum Velocity Decay`: particles die when they are slower than this. As
/// measured, only the speed along the world's x axis counts, with its sign.
#[derive(Debug)]
struct SlowDecay {
    speed: f32,
}

impl Operator for SlowDecay {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let least = self.speed * run.body.step;
        for particle in &mut run.body.particles {
            particle.dead |= particle.position.x - particle.previous.x < least;
        }
    }
}

/// How the remap operators turn a number into the value of a field.
#[derive(Debug)]
struct Map {
    input: [f32; 2],
    output: [f32; 2],
    field: i32,
}

impl Map {
    fn read(settings: &Settings, min: &str, max: &str) -> Self {
        let most = if min == "distance minimum" { 128.0 } else { 1.0 };
        Self {
            input: [settings.float(min, 0.0), settings.float(max, most)],
            output: [
                settings.float("output minimum", 0.0),
                settings.float("output maximum", 1.0),
            ],
            field: settings.int("output field", field::RADIUS),
        }
    }

    fn share(&self, value: f32) -> f32 {
        let [min, max] = self.input;
        if max == min {
            return if value >= max { 1.0 } else { 0.0 };
        }
        ((value - min) / (max - min)).clamp(0.0, 1.0)
    }

    fn of_share(&self, share: f32) -> f32 {
        lerp(self.output[0], self.output[1], share)
    }

    fn value(&self, input: f32) -> f32 {
        self.of_share(self.share(input))
    }

    fn holds(&self, value: f32) -> bool {
        value >= self.input[0] && value <= self.input[1]
    }
}

/// `Remap Distance to Control Point to Scalar`.
#[derive(Debug)]
struct RemapDistance {
    point: i32,
    map: Map,
    /// Whether the world between the point and a particle lowers the value.
    sight: bool,
    longest: f32,
    blocked: f32,
    of_initial: bool,
    only_within: bool,
}

impl Operator for RemapDistance {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        let center = run.body.point(self.point).position;
        for particle in &mut run.body.particles {
            let distance = particle.position.distance(center);
            if self.only_within && !self.map.holds(distance) {
                continue;
            }
            let mut seen = distance;
            if self.sight {
                let mut end = particle.position;
                if self.longest >= 0.0 && distance > self.longest {
                    end = center.lerp(end, self.longest / distance);
                }
                if let Some(hit) = run.world.trace(center, end) {
                    seen *= hit.fraction * self.blocked;
                }
            }
            let mut value = self.map.value(seen);
            if self.of_initial {
                value *= particle.initial_scalar(self.map.field);
            }
            blend(particle, self.map.field, value, strength);
        }
    }
}

/// `Remap Scalar`: one field from another.
#[derive(Debug)]
struct RemapScalar {
    input: i32,
    map: Map,
}

impl Operator for RemapScalar {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        for particle in &mut run.body.particles {
            let value = self.map.value(particle.scalar(self.input));
            blend(particle, self.map.field, value, strength);
        }
    }
}

/// `Remap Control Point to Scalar`: a field from one axis of a point's place. As measured,
/// "scalar of initial range" multiplies what the field holds at each step.
#[derive(Debug)]
struct RemapPoint {
    point: i32,
    axis: i32,
    map: Map,
    of_current: bool,
}

impl Operator for RemapPoint {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        let value = self
            .map
            .value(run.body.point(self.point).position[self.axis.clamp(0, 2) as usize]);
        for particle in &mut run.body.particles {
            let scale = if self.of_current {
                particle.scalar(self.map.field)
            } else {
                1.0
            };
            blend(particle, self.map.field, value * scale, strength);
        }
    }
}

/// `Remap Dot Product to Scalar`: a field from how alike the ways two points face are. The
/// library does not go by "use particle velocity", and neither does this.
#[derive(Debug)]
struct RemapDot {
    first: i32,
    second: i32,
    map: Map,
    of_current: bool,
    only_within: bool,
}

impl Operator for RemapDot {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, strength: f32) {
        let dot = run
            .body
            .point(self.first)
            .axes
            .forward
            .dot(run.body.point(self.second).axes.forward);
        if self.only_within && !self.map.holds(dot) {
            return;
        }
        let value = self.map.value(dot);
        for particle in &mut run.body.particles {
            let scale = if self.of_current {
                particle.scalar(self.map.field)
            } else {
                1.0
            };
            blend(particle, self.map.field, value * scale, strength);
        }
    }
}

/// `Noise Scalar`: a field from the noise where the particle is, at full strength whatever
/// the fade. Its output for an angle is in degrees.
#[derive(Debug)]
struct NoiseScalar {
    scale: f32,
    field: i32,
    min: f32,
    max: f32,
}

impl Operator for NoiseScalar {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        let unit = if field::is_angle(self.field) { TAU / 360.0 } else { 1.0 };
        for particle in &mut run.body.particles {
            let share = random::noise(particle.position * self.scale) * 0.5 + 0.5;
            blend(particle, self.field, lerp(self.min, self.max, share) * unit, 1.0);
        }
    }
}

/// `Noise Vector`: as [`NoiseScalar`] with three numbers. Where the library reads the
/// noise of the second and third is not known, so only their spread is the same.
#[derive(Debug)]
struct NoiseVector {
    scale: f32,
    field: i32,
    min: Vec3,
    max: Vec3,
}

impl Operator for NoiseVector {
    fn operate(&self, run: &mut Run<'_>, _memory: &mut Memory, _strength: f32) {
        for particle in &mut run.body.particles {
            let at = particle.position * self.scale;
            let share = Vec3::from_array(NOISE_APART.map(|apart| random::noise(at + apart) * 0.5 + 0.5));
            let value = self.min + (self.max - self.min) * share;
            if value.is_finite() {
                particle.set_vector(self.field, value);
            }
        }
    }
}
