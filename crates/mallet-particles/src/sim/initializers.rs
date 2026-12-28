//! What gives new particles their first values.

use std::f32::consts::{PI, TAU};
use std::ops::Range;

use glam::Vec3;

use super::path::Path;
use super::{field, Body, Initializer, Memory, Particle, World};
use crate::definition::Settings;
use crate::random;

/// The bits of the fields an initializer writes.
const POSITIONS: u32 = bit(field::POSITION) | bit(field::PREVIOUS);

const fn bit(number: i32) -> u32 {
    if number >= 0 && number < 32 {
        1 << number
    } else {
        0
    }
}

/// Reads the initializer `name`, given in lower case; `None` for one there is no code for.
pub(super) fn read(name: &str, settings: &Settings) -> Option<Box<dyn Initializer>> {
    Some(match name {
        "lifetime random" => Scalar::read(settings, field::LIFE, "lifetime_min", "lifetime_max", 0.0),
        "radius random" => Scalar::read(settings, field::RADIUS, "radius_min", "radius_max", 1.0),
        "alpha random" => Scalar::read(settings, field::ALPHA, "alpha_min", "alpha_max", 255.0),
        "trail length random" => Scalar::read(settings, field::TRAIL, "length_min", "length_max", 0.1),
        "rotation random" => Angle::read(settings, field::ROTATION, "rotation"),
        "rotation yaw random" => Angle::read(settings, field::YAW, "yaw"),
        "rotation yaw flip random" => Box::new(YawFlip {
            share: settings.float("flip percentage", 0.5),
        }),
        "color random" | "color lit per particle" => Box::new(RandomColor::read(settings)),
        "sequence random" => Sequence::read(settings, field::SEQUENCE),
        "sequence two random" => Sequence::read(settings, field::SECOND_SEQUENCE),
        "lifetime from sequence" => Box::new(LifeFromSequence {
            rate: settings.float("frames per second", 30.0),
        }),
        "position within sphere random" => Box::new(Sphere::read(settings)),
        "position within box random" => Box::new(Cuboid {
            min: settings.vector("min", Vec3::ZERO),
            max: settings.vector("max", Vec3::ZERO),
            point: settings.int("control point number", 0),
        }),
        "position modify offset random" => Box::new(Offset {
            min: settings.vector("offset min", Vec3::ZERO),
            max: settings.vector("offset max", Vec3::ZERO),
            point: settings.int("control_point_number", 0),
            local: settings.bool("offset in local space 0/1", false),
            by_radius: settings.bool("offset proportional to radius 0/1", false),
        }),
        "position modify warp random" => Box::new(Warp {
            min: settings.vector("warp min", Vec3::ONE),
            max: settings.vector("warp max", Vec3::ONE),
            point: settings.int("control point number", 0),
            duration: settings.float("warp transition time (treats min/max as start/end sizes)", 0.0),
            start: settings.float("warp transition start time", 0.0),
            reverse: settings.bool("reverse warp (0/1)", false),
        }),
        "velocity noise" => Box::new(VelocityNoise::read(settings)),
        "remap noise to scalar" => Box::new(ScalarNoise {
            noise: NoiseSettings::read(settings, 0.1, 0.001),
            output: settings.int("output field", field::RADIUS),
            min: settings.float("output minimum", 0.0),
            max: settings.float("output maximum", 1.0),
        }),
        "lifetime pre-age noise" => Box::new(PreAge {
            noise: NoiseSettings::read(settings, 1.0, 1.0),
            min: settings.float("start age minimum", 0.0),
            max: settings.float("start age maximum", 1.0),
        }),
        "remap initial scalar" => Box::new(RemapInitial {
            remap: Remap::read(settings),
            input: settings.int("input field", field::CREATED),
            only_inside: settings.bool("only active within specified input range", false),
        }),
        "remap control point to scalar" => Box::new(RemapPoint {
            remap: Remap::read(settings),
            point: settings.int("input control point number", 0),
            axis: settings.int("input field 0-2 x/y/z", 0).clamp(0, 2) as usize,
        }),
        "remap scalar to vector" => Box::new(RemapVector {
            remap: Remap::read(settings),
            input: settings.int("input field", field::CREATED),
            output: settings.int("output field", field::POSITION),
            min: settings.vector("output minimum", Vec3::ZERO),
            max: settings.vector("output maximum", Vec3::ONE),
            local: settings.bool("use local system", true),
            point: settings.int("control_point_number", 0),
        }),
        "position on model random" => Box::new(OnModel {
            point: settings.int("control_point_number", 0),
        }),
        "position along path random" => Box::new(PathRandom {
            path: Path::read(settings, "bulge"),
            distance: settings.float("maximum distance", 0.0),
        }),
        "position along path sequential" => Box::new(PathSequential {
            path: Path::read(settings, "bulge"),
            distance: settings.float("maximum distance", 0.0),
            count: settings.float("particles to map from start to end", 100.0),
            looping: settings.bool("restart behavior (0 = bounce, 1 = loop )", true),
        }),
        "position in cp hierarchy" => Box::new(Hierarchy {
            path: Path::read(settings, "bulge"),
            distance: settings.float("maximum distance", 0.0),
            to_highest: settings.bool("use highest supplied end point", false),
        }),
        "velocity inherit from control point" => Box::new(Inherit {
            point: settings.int("control point number", 0),
            scale: settings.float("velocity scale", 1.0),
        }),
        "velocity repulse from world" => Box::new(Repulse {
            min: settings.vector("minimum velocity", Vec3::ZERO),
            max: settings.vector("maximum velocity", Vec3::ONE),
            point: settings.int("control_point_number", 0),
            per_particle: settings.bool("per particle world collision tests", false),
            radius_length: settings.bool("use radius for per particle trace length", false),
            by_radius: settings.bool("offset proportional to radius 0/1", false),
            length: settings.float("trace length", 64.0),
            inherits: settings.bool("inherit from parent", false),
        }),
        "lifetime from time to impact" => Box::new(TimeToImpact {
            length: settings.float("maximum trace length", 1024.0),
            bias: settings.vector("bias distance", Vec3::ONE),
            kept: settings.int("maximum points to cache", 16).clamp(1, MOST_IMPACTS) as usize,
        }),
        "position from parent cache" => Box::new(ParentImpact {
            min: settings.vector("local offset min", Vec3::ZERO),
            max: settings.vector("local offset max", Vec3::ZERO),
        }),
        _ => return None,
    })
}

/// The most places a system keeps that its particles hit.
const MOST_IMPACTS: i32 = 1024;

/// Random number `number` past those drawn so far, without drawing it.
fn peek(body: &Body, number: usize) -> f32 {
    random::random(body.seed.wrapping_add(body.drawn).wrapping_add(number as i32))
}

/// A vector between `min` and `max`, drawn as one number. The game reads its three
/// parts from one seed further on than other numbers.
fn random_together(body: &mut Body, min: Vec3, max: Vec3) -> Vec3 {
    let at = body.seed as usize;
    let share = Vec3::new(
        peek(body, at),
        peek(body, at.wrapping_add(1)),
        peek(body, at.wrapping_add(2)),
    );
    body.random(0.0, 1.0);
    min + (max - min) * share
}

/// Gives a field a value, keeping alpha within 0 and 1.
fn set_clamped(particle: &mut Particle, number: i32, value: f32) {
    let value = if number == field::ALPHA {
        value.clamp(0.0, 1.0)
    } else {
        value
    };
    particle.set_scalar(number, value);
}

/// `Lifetime Random`, `Radius Random`, `Alpha Random` and `Trail Length Random`: one
/// number between two limits. Alpha is given from 0 to 255.
#[derive(Debug)]
struct Scalar {
    output: i32,
    min: f32,
    max: f32,
    exponent: f32,
}

impl Scalar {
    fn read(settings: &Settings, output: i32, min: &str, max: &str, default: f32) -> Box<dyn Initializer> {
        let exponent = match output {
            field::LIFE => "lifetime_random_exponent",
            field::RADIUS => "radius_random_exponent",
            field::ALPHA => "alpha_random_exponent",
            _ => "length_random_exponent",
        };
        let default = if output == field::LIFE { 0.0 } else { default };
        let scale = if output == field::ALPHA { 1.0 / 255.0 } else { 1.0 };
        Box::new(Self {
            output,
            min: settings.float(min, default) * scale,
            max: settings.float(max, default) * scale,
            exponent: settings.float(exponent, 1.0),
        })
    }
}

impl Initializer for Scalar {
    fn writes(&self) -> u32 {
        bit(self.output)
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let value = body.random_power(self.min, self.max, self.exponent);
            body.particles[index].set_scalar(self.output, value);
        }
    }
}

/// `Rotation Random` and `Rotation Yaw Random`: an angle past a first one.
#[derive(Debug)]
struct Angle {
    output: i32,
    initial: f32,
    min: f32,
    max: f32,
    exponent: f32,
}

impl Angle {
    fn read(settings: &Settings, output: i32, name: &str) -> Box<dyn Initializer> {
        Box::new(Self {
            output,
            initial: settings.float(&format!("{name}_initial"), 0.0),
            min: settings.float(&format!("{name}_offset_min"), 0.0),
            max: settings.float(&format!("{name}_offset_max"), 360.0),
            exponent: settings.float(&format!("{name}_random_exponent"), 1.0),
        })
    }
}

impl Initializer for Angle {
    fn writes(&self) -> u32 {
        bit(self.output)
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let value = self.initial + body.random_power(self.min, self.max, self.exponent);
            body.particles[index].set_scalar(self.output, value.to_radians());
        }
    }
}

/// `Rotation Yaw Flip Random`: turns a share of the particles half round.
#[derive(Debug)]
struct YawFlip {
    share: f32,
}

impl Initializer for YawFlip {
    fn writes(&self) -> u32 {
        bit(field::YAW)
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            if body.random(0.0, 1.0) < self.share {
                body.particles[index].yaw += PI;
            }
        }
    }
}

/// `Color Random`, also standing in for `Color Lit Per Particle`. The world has no
/// light, so the tint goes towards white within the clamp colours.
#[derive(Debug)]
struct RandomColor {
    first: Vec3,
    second: Vec3,
    tint: f32,
    light: Vec3,
}

impl RandomColor {
    fn read(settings: &Settings) -> Self {
        let color = |name: &str, default: u8| {
            let [red, green, blue, _] = settings.color(name, [default; 4]);
            Vec3::new(f32::from(red), f32::from(green), f32::from(blue)) / 255.0
        };
        Self {
            first: color("color1", 255),
            second: color("color2", 255),
            tint: settings.float("tint_perc", 0.0),
            light: Vec3::ONE
                .min(color("tint clamp max", 255))
                .max(color("tint clamp min", 0)),
        }
    }
}

impl Initializer for RandomColor {
    fn writes(&self) -> u32 {
        bit(field::TINT)
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let color = self.first.lerp(self.second, body.random(0.0, 1.0));
            body.particles[index].tint = if self.tint > 0.0 {
                color.lerp(self.light, self.tint)
            } else {
                color
            };
        }
    }
}

/// `Sequence Random` and `Sequence Two Random`: a whole number, both limits included.
/// The share of the range is cut towards zero, which limits the wrong way round show.
#[derive(Debug)]
struct Sequence {
    output: i32,
    min: i32,
    max: i32,
}

impl Sequence {
    fn read(settings: &Settings, output: i32) -> Box<dyn Initializer> {
        Box::new(Self {
            output,
            min: settings.int("sequence_min", 0),
            max: settings.int("sequence_max", 0),
        })
    }
}

impl Initializer for Sequence {
    fn writes(&self) -> u32 {
        bit(self.output)
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let range = self.max.saturating_sub(self.min).saturating_add(1) as f32;
            let value = self.min.saturating_add(body.random(0.0, range) as i32);
            body.particles[index].set_scalar(self.output, value as f32);
        }
    }
}

/// `Lifetime From Sequence`: as long as the animation takes to play once.
#[derive(Debug)]
struct LifeFromSequence {
    rate: f32,
}

impl Initializer for LifeFromSequence {
    fn writes(&self) -> u32 {
        bit(field::LIFE)
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        if self.rate <= 0.0 {
            return;
        }
        for index in new {
            let sequence = body.particles[index].sequence.max(0.0) as usize;
            body.particles[index].life = body.sequence_length(sequence) / self.rate;
        }
    }
}

/// `Position Within Sphere Random`: a point between two distances from a control point,
/// with a speed away from it and one of its own. Each particle draws four numbers, and
/// one more when `speed_max` is above 0; without that there is no speed away. Both
/// speeds are made from numbers the point uses too.
#[derive(Debug)]
struct Sphere {
    distance_min: f32,
    distance_max: f32,
    bias: Vec3,
    absolute: Vec3,
    local_bias: bool,
    point: i32,
    speed_min: f32,
    speed_max: f32,
    speed_exponent: f32,
    local_min: Vec3,
    local_max: Vec3,
    spread: bool,
    growth: f32,
}

impl Sphere {
    fn read(settings: &Settings) -> Self {
        Self {
            distance_min: settings.float("distance_min", 0.0),
            distance_max: settings.float("distance_max", 0.0),
            bias: settings.vector("distance_bias", Vec3::ONE),
            absolute: settings.vector("distance_bias_absolute_value", Vec3::ZERO),
            local_bias: settings.bool("bias in local system", false),
            point: settings.int("control_point_number", 0),
            speed_min: settings.float("speed_min", 0.0),
            speed_max: settings.float("speed_max", 0.0),
            speed_exponent: settings.float("speed_random_exponent", 1.0),
            local_min: settings.vector("speed_in_local_coordinate_system_min", Vec3::ZERO),
            local_max: settings.vector("speed_in_local_coordinate_system_max", Vec3::ZERO),
            spread: settings.bool("randomly distribute to highest supplied control point", false),
            growth: settings.float("randomly distribution growth time", 0.0),
        }
    }

    /// The control point of a particle, when they are spread over all from the given one
    /// to the highest. With a growth time the highest rises with the system's time.
    fn pick(&self, body: &mut Body) -> i32 {
        if !self.spread {
            return self.point;
        }
        let share = body.random(0.0, 1.0);
        let mut highest = body.highest_point as i32;
        if self.growth > 0.0 {
            highest = (highest as f32 * (body.time / self.growth).clamp(0.0, 1.0)) as i32;
        }
        let reach = highest.saturating_sub(self.point);
        if reach <= 0 {
            return self.point;
        }
        self.point + ((share * (reach as f32 + 1.0)) as i32).min(reach)
    }
}

impl Initializer for Sphere {
    fn writes(&self) -> u32 {
        POSITIONS
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let created = body.particles[index].created;
            let number = self.pick(body);
            let has_speed = self.speed_max > 0.0;
            let skipped = usize::from(has_speed);
            let share = Vec3::new(
                peek(body, skipped + 1),
                peek(body, skipped + 2),
                peek(body, skipped + 3),
            );
            let [first, second, third, _] = [0; 4].map(|_| body.random(0.0, 1.0));
            if has_speed {
                body.random(0.0, 1.0);
            }
            let [across, around, out] = [first, second, third].map(|share| 0.0001 + 0.9999 * share);
            let height = 1.0 - 2.0 * across;
            let flat = (1.0 - height * height).max(0.0).sqrt();
            let turn = TAU * around;
            let mut way = Vec3::new(flat * turn.cos(), flat * turn.sin(), height);
            way = Vec3::select(self.absolute.cmpne(Vec3::ZERO), way.abs(), way);
            let way = (way * self.bias).normalize_or_zero();
            let distance = self.distance_min + (self.distance_max - self.distance_min) * out.cbrt();
            let axes = body.point(number).axes;
            let mut offset = way * distance;
            if self.local_bias && self.bias != Vec3::ONE {
                offset = axes.rotate(offset);
            }
            let power = second.powf(self.speed_exponent);
            let speed = self.speed_min + (self.speed_max - self.speed_min) * power;
            let local = self.local_min + (self.local_max - self.local_min) * share;
            let mut velocity = axes.rotate(Vec3::new(local.x, -local.y, local.z));
            if has_speed && speed.is_finite() {
                velocity += way * speed;
            }
            let position = body.point_at(number, created) + offset;
            let previous = position - velocity * body.last_step;
            let particle = &mut body.particles[index];
            particle.position = position;
            particle.previous = previous;
        }
    }
}

/// `Position Within Box Random`: a point in a box around a control point, along the
/// axes of the world.
#[derive(Debug)]
struct Cuboid {
    min: Vec3,
    max: Vec3,
    point: i32,
}

impl Initializer for Cuboid {
    fn writes(&self) -> u32 {
        POSITIONS
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let corner = random_together(body, self.min, self.max);
            let position = body.point_at(self.point, body.particles[index].created) + corner;
            body.particles[index].position = position;
            body.particles[index].previous = position;
        }
    }
}

/// `Position Modify Offset Random`: moves the particle by a random vector.
#[derive(Debug)]
struct Offset {
    min: Vec3,
    max: Vec3,
    point: i32,
    local: bool,
    by_radius: bool,
}

impl Initializer for Offset {
    fn writes(&self) -> u32 {
        POSITIONS
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        let axes = body.point(self.point).axes;
        for index in new {
            let mut offset = random_together(body, self.min, self.max);
            if self.by_radius {
                offset *= body.particles[index].radius;
            }
            if self.local {
                offset = axes.rotate(offset);
            }
            body.particles[index].position += offset;
            body.particles[index].previous += offset;
        }
    }
}

/// `Position Modify Warp Random`: stretches the particle's place and speed away from a
/// control point, along its axes. With a transition time the stretch goes from the one
/// limit to the other by when the particle was made.
#[derive(Debug)]
struct Warp {
    min: Vec3,
    max: Vec3,
    point: i32,
    duration: f32,
    start: f32,
    reverse: bool,
}

impl Initializer for Warp {
    fn writes(&self) -> u32 {
        POSITIONS
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        let point = *body.point(self.point);
        for index in new {
            let warp = if self.duration > 0.0 {
                let share = ((body.particles[index].created - self.start) / self.duration).clamp(0.0, 1.0);
                self.min.lerp(self.max, if self.reverse { 1.0 - share } else { share })
            } else {
                random_together(body, self.min, self.max)
            };
            let center = body.point_at(self.point, body.particles[index].created);
            let stretch = |place: Vec3| center + point.axes.rotate(point.axes.unrotate(place - center) * warp);
            let particle = &mut body.particles[index];
            particle.position = stretch(particle.position);
            particle.previous = stretch(particle.previous);
        }
    }
}

/// The settings that say where the noise is read for a particle.
#[derive(Debug)]
struct NoiseSettings {
    time_scale: f32,
    space_scale: f32,
    time_offset: f32,
    space_offset: Vec3,
    absolute: bool,
    invert: bool,
}

impl NoiseSettings {
    fn read(settings: &Settings, time_scale: f32, space_scale: f32) -> Self {
        Self {
            time_scale: settings.float("time noise coordinate scale", time_scale),
            space_scale: settings.float("spatial noise coordinate scale", space_scale),
            time_offset: settings.float("time coordinate offset", 0.0),
            space_offset: settings.vector("spatial coordinate offset", Vec3::ZERO),
            absolute: settings.bool("absolute value", false),
            invert: settings.bool("invert absolute value", false),
        }
    }

    /// Where the noise is read for a particle, taking `created` as when it was made.
    fn place(&self, particle: &Particle, created: f32) -> Vec3 {
        let time = (created + self.time_offset) * self.time_scale;
        (particle.position + self.space_offset) * self.space_scale + Vec3::splat(time)
    }

    /// A value between `min` and `max` from the noise at `place`.
    fn value(place: Vec3, absolute: bool, invert: bool, min: f32, max: f32) -> f32 {
        let mut value = random::noise(place);
        if absolute {
            value = value.abs();
        }
        if invert {
            value = 1.0 - value;
        }
        let share = if absolute { value } else { (value + 1.0) * 0.5 };
        min + (max - min) * share
    }
}

/// `Remap Noise to Scalar`. All particles of a batch are read at the time of the first.
/// The world time scale does nothing.
#[derive(Debug)]
struct ScalarNoise {
    noise: NoiseSettings,
    output: i32,
    min: f32,
    max: f32,
}

impl Initializer for ScalarNoise {
    fn writes(&self) -> u32 {
        bit(self.output)
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        let turn = |value: f32| {
            if field::is_angle(self.output) {
                value.to_radians()
            } else {
                value
            }
        };
        let (min, max) = (turn(self.min), turn(self.max));
        let Some(first) = body.particles.get(new.start).map(|particle| particle.created) else {
            return;
        };
        for particle in &mut body.particles[new] {
            let place = self.noise.place(particle, first);
            let value = NoiseSettings::value(place, self.noise.absolute, self.noise.invert, min, max);
            set_clamped(particle, self.output, value);
        }
    }
}

/// `Lifetime Pre-Age Noise`: makes a particle as if it had lived a share of its life
/// already.
#[derive(Debug)]
struct PreAge {
    noise: NoiseSettings,
    min: f32,
    max: f32,
}

impl Initializer for PreAge {
    fn writes(&self) -> u32 {
        bit(field::CREATED)
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for particle in &mut body.particles[new] {
            let place = self.noise.place(particle, particle.created);
            let age = NoiseSettings::value(place, self.noise.absolute, self.noise.invert, self.min, self.max);
            particle.created -= age.clamp(0.0, 1.0) * particle.life;
        }
    }
}

/// `Velocity Noise`: adds a speed from noise, each axis read at its own place.
#[derive(Debug)]
struct VelocityNoise {
    noise: NoiseSettings,
    point: i32,
    absolute: Vec3,
    invert: Vec3,
    min: Vec3,
    max: Vec3,
    local: bool,
}

impl VelocityNoise {
    fn read(settings: &Settings) -> Self {
        Self {
            noise: NoiseSettings::read(settings, 1.0, 0.01),
            point: settings.int("control point number", 0),
            absolute: settings.vector("absolute value", Vec3::ZERO),
            invert: settings.vector("invert abs value", Vec3::ZERO),
            min: settings.vector("output minimum", Vec3::ZERO),
            max: settings.vector("output maximum", Vec3::ONE),
            local: settings.bool("apply velocity in local space (0/1)", false),
        }
    }
}

impl Initializer for VelocityNoise {
    fn writes(&self) -> u32 {
        bit(field::PREVIOUS)
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        const PLACES: [Vec3; 3] = [
            Vec3::ZERO,
            Vec3::new(100_000.5, 300_000.25, 9_000_000.75),
            Vec3::new(110_000.25, 310_000.75, 9_100_000.5),
        ];
        let axes = body.point(self.point).axes;
        let step = body.last_step;
        for particle in &mut body.particles[new] {
            let place = self.noise.place(particle, particle.created);
            let mut velocity = Vec3::ZERO;
            for (axis, offset) in PLACES.iter().enumerate() {
                velocity[axis] = NoiseSettings::value(
                    place + *offset,
                    self.absolute[axis] != 0.0,
                    self.invert[axis] != 0.0,
                    self.min[axis],
                    self.max[axis],
                );
            }
            if self.local {
                velocity = axes.rotate(velocity);
            }
            particle.previous -= velocity * step;
        }
    }
}

/// The settings the remapping initializers share: from which range to which, and for
/// particles made when.
#[derive(Debug)]
struct Remap {
    from: f32,
    to: f32,
    input_min: f32,
    input_max: f32,
    output: i32,
    min: f32,
    max: f32,
    scales: bool,
}

impl Remap {
    fn read(settings: &Settings) -> Self {
        Self {
            from: settings.float("emitter lifetime start time (seconds)", -1.0),
            to: settings.float("emitter lifetime end time (seconds)", -1.0),
            input_min: settings.float("input minimum", 0.0),
            input_max: settings.float("input maximum", 1.0),
            output: settings.int("output field", field::RADIUS),
            min: settings.float("output minimum", 0.0),
            max: settings.float("output maximum", 1.0),
            scales: settings.bool("output is scalar of initial random range", false),
        }
    }

    fn applies(&self, created: f32) -> bool {
        self.from == -1.0 || self.to == -1.0 || (created >= self.from && created < self.to)
    }

    /// Where `input` is in the input range, from 0 to 1.
    fn share(&self, input: f32) -> f32 {
        if self.input_max != self.input_min {
            ((input - self.input_min) / (self.input_max - self.input_min)).clamp(0.0, 1.0)
        } else if input >= self.input_max {
            1.0
        } else {
            0.0
        }
    }

    fn apply(&self, particle: &mut Particle, input: f32) {
        let mut value = self.min + (self.max - self.min) * self.share(input);
        if self.scales {
            value *= particle.scalar(self.output);
        }
        set_clamped(particle, self.output, value);
    }
}

/// `Remap Initial Scalar`: sets one field by another. Angles are taken in radians.
#[derive(Debug)]
struct RemapInitial {
    remap: Remap,
    input: i32,
    only_inside: bool,
}

impl Initializer for RemapInitial {
    fn writes(&self) -> u32 {
        bit(self.remap.output)
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        let (a, b) = (self.remap.input_min, self.remap.input_max);
        for particle in &mut body.particles[new] {
            let input = particle.scalar(self.input);
            let outside = self.only_inside && (input < a.min(b) || input > a.max(b));
            if self.remap.applies(particle.created) && !outside {
                self.remap.apply(particle, input);
            }
        }
    }
}

/// `Remap Control Point to Scalar`: sets a field by where a control point is.
#[derive(Debug)]
struct RemapPoint {
    remap: Remap,
    point: i32,
    axis: usize,
}

impl Initializer for RemapPoint {
    fn writes(&self) -> u32 {
        bit(self.remap.output)
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let input = body.point_at(self.point, body.particles[index].created)[self.axis];
            let particle = &mut body.particles[index];
            if self.remap.applies(particle.created) {
                self.remap.apply(particle, input);
            }
        }
    }
}

/// `Remap Scalar to Vector`: sets a vector field by a number. A position is measured
/// from a control point, and setting it takes the speed away.
#[derive(Debug)]
struct RemapVector {
    remap: Remap,
    input: i32,
    output: i32,
    min: Vec3,
    max: Vec3,
    local: bool,
    point: i32,
}

impl Initializer for RemapVector {
    fn writes(&self) -> u32 {
        bit(self.output)
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        let point = *body.point(self.point);
        let placed = matches!(self.output, field::POSITION | field::PREVIOUS);
        for index in new {
            let center = body.point_at(self.point, body.particles[index].created);
            let particle = &mut body.particles[index];
            if !self.remap.applies(particle.created) {
                continue;
            }
            let share = self.remap.share(particle.scalar(self.input));
            let mut value = self.min + (self.max - self.min) * share;
            if placed && self.local {
                value = point.axes.rotate(value);
            }
            if self.output == field::POSITION {
                value += center;
            }
            if self.remap.scales {
                value *= particle.vector(self.output);
            }
            particle.set_vector(self.output, value);
            if self.output == field::POSITION {
                particle.previous = value;
            } else if self.output == field::PREVIOUS {
                particle.position += center;
            }
        }
    }
}

/// `Position on Model Random`. There are no models, so it is the control point.
#[derive(Debug)]
struct OnModel {
    point: i32,
}

impl Initializer for OnModel {
    fn writes(&self) -> u32 {
        POSITIONS | 0xc000
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        let position = body.point(self.point).position;
        for particle in &mut body.particles[new] {
            particle.position = position;
            particle.previous = position;
        }
    }
}

/// Puts a particle at `position` with no speed.
fn rest_at(particle: &mut Particle, position: Vec3) {
    particle.position = position;
    particle.previous = position;
}

/// The point `share` of the way along the path between two control points as they were
/// at `created`.
fn along(path: &Path, body: &Body, ends: (i32, i32), created: f32, share: f32) -> Vec3 {
    let start = body.point_at(ends.0, created);
    let end = body.point_at(ends.1, created);
    path.curve(body, start, end).at(share)
}

/// A vector within `distance` on each axis from the three numbers from `first` on,
/// without drawing them.
fn scatter(body: &Body, first: usize, distance: f32) -> Vec3 {
    let share = Vec3::new(peek(body, first), peek(body, first + 1), peek(body, first + 2));
    Vec3::splat(-distance) + share * (2.0 * distance)
}

/// `Position Along Path Random`.
#[derive(Debug)]
struct PathRandom {
    path: Path,
    distance: f32,
}

impl Initializer for PathRandom {
    fn writes(&self) -> u32 {
        POSITIONS
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let offset = scatter(body, 1, self.distance);
            let share = body.random(0.0, 1.0);
            body.random(0.0, 1.0);
            let created = body.particles[index].created;
            let position = along(&self.path, body, (self.path.start, self.path.end), created, share) + offset;
            rest_at(&mut body.particles[index], position);
        }
    }
}

/// `Position Along Path Sequential`: each particle a step further along, then back again
/// or from the start. It remembers where it is and which way it goes. Sequential pairs
/// of control points and saved offsets are not done.
#[derive(Debug)]
struct PathSequential {
    path: Path,
    distance: f32,
    count: f32,
    looping: bool,
}

impl Initializer for PathSequential {
    fn writes(&self) -> u32 {
        POSITIONS | 0x8000
    }

    fn initialize(&self, body: &mut Body, memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        let step = if self.count > 1.0 {
            1.0 / (self.count - 1.0)
        } else {
            0.0
        };
        for index in new {
            let offset = scatter(body, 0, self.distance);
            body.random(0.0, 1.0);
            let [share, direction] = [memory.numbers[0], memory.numbers[1]];
            let created = body.particles[index].created;
            let position = along(&self.path, body, (self.path.start, self.path.end), created, share) + offset;
            rest_at(&mut body.particles[index], position);
            let mut way = if direction < 0.0 { -1.0 } else { 1.0 };
            let mut next = share + step * way;
            if self.looping {
                if next > 1.0 {
                    next -= 1.0;
                }
            } else if !(0.0..=1.0).contains(&next) {
                way = -way;
                next = share + step * way;
            }
            memory.numbers[0] = next.clamp(0.0, 1.0);
            memory.numbers[1] = way;
        }
    }
}

/// `Position In CP Hierarchy`: on the way to one of the control points past the start
/// one from the point it belongs to. The growth time is not done.
#[derive(Debug)]
struct Hierarchy {
    path: Path,
    distance: f32,
    to_highest: bool,
}

impl Initializer for Hierarchy {
    fn writes(&self) -> u32 {
        POSITIONS
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        let last = if self.to_highest {
            body.highest_point as i32
        } else {
            self.path.end
        };
        let reach = last.saturating_sub(self.path.start).max(0);
        for index in new {
            let offset = scatter(body, 2, self.distance);
            let pick = body.random(0.0, 1.0);
            let share = body.random(0.0, 1.0);
            body.random(0.0, 1.0);
            let end = self.path.start + ((pick * reach as f32) as i32 + 1).min(reach);
            let parent = body.point(end).parent as i32;
            let created = body.particles[index].created;
            let position = along(&self.path, body, (parent, end), created, share) + offset;
            rest_at(&mut body.particles[index], position);
        }
    }
}

/// `Velocity Inherit from Control Point`: moves the particle on as far as the control
/// point has moved by the time the particle was made.
#[derive(Debug)]
struct Inherit {
    point: i32,
    scale: f32,
}

impl Initializer for Inherit {
    fn writes(&self) -> u32 {
        bit(field::POSITION)
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let moved = body.point_at(self.point, body.particles[index].created) - body.point(self.point).previous;
            body.particles[index].position += moved * self.scale;
        }
    }
}

/// `Velocity Repulse from World`: looks along the six axes from a control point, or from
/// each particle, and pushes away from what is near. One that takes over from the parent
/// does nothing, as the game's does without a parent.
#[derive(Debug)]
struct Repulse {
    min: Vec3,
    max: Vec3,
    point: i32,
    per_particle: bool,
    radius_length: bool,
    by_radius: bool,
    length: f32,
    inherits: bool,
}

impl Repulse {
    fn push(&self, world: &dyn World, from: Vec3, length: f32) -> Vec3 {
        [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z]
            .into_iter()
            .filter_map(|way| world.trace(from, from + way * length))
            .map(|hit| {
                let near = 1.0 - hit.fraction;
                hit.normal * (self.min + (self.max - self.min) * near) * near
            })
            .sum()
    }
}

impl Initializer for Repulse {
    fn writes(&self) -> u32 {
        POSITIONS
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, world: &dyn World) {
        if self.inherits {
            return;
        }
        for index in new {
            let center = body.point_at(self.point, body.particles[index].created);
            let particle = &mut body.particles[index];
            let push = if self.per_particle {
                let length = if self.radius_length {
                    particle.radius
                } else {
                    self.length
                };
                self.push(world, particle.position, length)
            } else {
                self.push(world, center, self.length)
            };
            particle.position += if self.by_radius { push * particle.radius } else { push };
        }
    }
}

/// `Lifetime from Time to Impact`: as long as the particle would take to reach what is
/// ahead of it, or the end of the trace, at the speed it starts with, straight on. The
/// game shares traces between particles that are close; each has its own here.
#[derive(Debug)]
struct TimeToImpact {
    length: f32,
    bias: Vec3,
    /// How many of the places hit are kept for the systems below.
    kept: usize,
}

impl Initializer for TimeToImpact {
    fn writes(&self) -> u32 {
        bit(field::LIFE)
    }

    fn modifies(&self) -> bool {
        true
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, world: &dyn World) {
        let step = body.last_step;
        let mut impacts = Vec::new();
        for particle in &mut body.particles[new] {
            let velocity = (particle.position - particle.previous) / step;
            let speed = velocity.length();
            particle.life = if speed > 0.0 && speed.is_finite() {
                let from = particle.position;
                let to = from + velocity / speed * self.length;
                let hit = world.trace(from, to);
                impacts.extend(hit.map(|hit| hit.position));
                let end = hit.map_or(to, |hit| hit.position);
                ((end - from) * self.bias).length() / speed
            } else {
                0.0
            };
        }
        body.keep_impacts(&impacts, self.kept);
    }
}

/// `Position from Parent Cache`: where a particle of the parent hit something, with a random
/// offset. A particle made before the parent hit anything does not show.
#[derive(Debug)]
struct ParentImpact {
    min: Vec3,
    max: Vec3,
}

impl Initializer for ParentImpact {
    fn writes(&self) -> u32 {
        bit(field::POSITION) | bit(field::PREVIOUS)
    }

    fn initialize(&self, body: &mut Body, _memory: &mut Memory, new: Range<usize>, _world: &dyn World) {
        for index in new {
            let count = body.parent_impacts.len();
            let picked = (body.random(0.0, count as f32) as usize).min(count.saturating_sub(1));
            let Some(impact) = body.parent_impacts.get(picked).copied() else {
                body.particles[index].dead = true;
                continue;
            };
            let offset = Vec3::new(
                body.random(self.min.x, self.max.x),
                body.random(self.min.y, self.max.y),
                body.random(self.min.z, self.max.z),
            );
            body.particles[index].position = impact + offset;
            body.particles[index].previous = impact + offset;
        }
    }
}
