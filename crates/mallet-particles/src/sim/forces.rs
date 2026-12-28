//! What pushes and pulls the particles of a system.

use std::collections::HashMap;

use glam::Vec3;

use super::constraints::in_point_space;
use super::{Body, Force};
use crate::definition::Settings;
use crate::random;

/// The distance `interaction radius` is this many times the one at which the two
/// Lennard-Jones terms are at full size, the usual cut-off of that potential.
const CUTOFF: f32 = 2.5;

/// Reads the force `name`, given in lower case; `None` for one there is no code for.
pub(super) fn read(name: &str, settings: &Settings) -> Option<Box<dyn Force>> {
    Some(match name {
        "pull towards control point" => {
            let power = settings.float("falloff power", 2.0);
            Box::new(Pull {
                point: settings.int("control point number", 0),
                amount: settings.float("amount of force", 0.0),
                falloff: (power * 4.0).trunc() / 4.0,
            })
        }
        "random force" => Box::new(RandomForce {
            min: settings.vector("min force", Vec3::ZERO),
            max: settings.vector("max force", Vec3::ZERO),
        }),
        "twist around axis" => Box::new(Twist {
            amount: settings.float("amount of force", 0.0),
            axis: settings.vector("twist axis", Vec3::Z),
            local: settings.bool("object local space axis 0/1", false),
        }),
        "lennard jones force" => Box::new(LennardJones {
            radius: settings.float("interaction radius", 1.0),
            attraction: settings.float("lennard jones attractive force", 1.0),
            repulsion: settings.float("lennard jones repulsive force", 1.0),
            most_attraction: settings.float("max attraction", 100.0).max(0.0),
            most_repulsion: settings.float("max repulsion", 100.0).max(0.0),
            tension: settings.float("surface tension", 0.0),
        }),
        _ => return None,
    })
}

/// `Pull towards control point`: the same force towards a control point at any distance,
/// divided by the distance to the power of the falloff. The power counts in whole
/// quarters only, cut towards zero.
#[derive(Debug)]
struct Pull {
    point: i32,
    amount: f32,
    falloff: f32,
}

impl Force for Pull {
    fn add(&self, body: &mut Body, forces: &mut [Vec3], strength: f32) {
        let target = body.point(self.point).position;
        for (particle, force) in body.particles.iter().zip(forces) {
            let offset = target - particle.position;
            let distance = offset.length();
            let pull = offset.normalize_or_zero() * (self.amount * strength * distance.powf(-self.falloff));
            if pull.is_finite() {
                *force += pull;
            }
        }
    }
}

/// `random force`: a new force for every particle in every step, each axis between the
/// two limits. The game draws these from a stream of its own that no seed changes. Here
/// they are picked by the time, the particle and the force it already has, so the other
/// random numbers of the system stay in place and a second such force picks others.
#[derive(Debug)]
struct RandomForce {
    min: Vec3,
    max: Vec3,
}

impl Force for RandomForce {
    fn add(&self, body: &mut Body, forces: &mut [Vec3], strength: f32) {
        let moment = body.time.to_bits().wrapping_mul(0x9E37_79B1);
        for (particle, force) in body.particles.iter().zip(forces) {
            let own = (moment ^ force.x.to_bits() ^ force.z.to_bits().rotate_left(16)).wrapping_mul(0x85EB_CA6B);
            let first = body
                .seed
                .wrapping_add((own >> 20) as i32)
                .wrapping_add(particle.id.wrapping_mul(3));
            let share = Vec3::new(
                random::random(first),
                random::random(first.wrapping_add(1)),
                random::random(first.wrapping_add(2)),
            );
            *force += (self.min + (self.max - self.min) * share) * strength;
        }
    }
}

/// `twist around axis`: pushes particles round an axis through control point 0. The
/// push is the direction from that point to the particle crossed with the axis, so it
/// weakens as a particle nears the axis line.
#[derive(Debug)]
struct Twist {
    amount: f32,
    axis: Vec3,
    /// Whether the axis is written in the space of control point 0.
    local: bool,
}

impl Force for Twist {
    fn add(&self, body: &mut Body, forces: &mut [Vec3], strength: f32) {
        let point = body.points[0];
        let axis = if self.local {
            in_point_space(&point.axes, self.axis)
        } else {
            self.axis
        }
        .normalize_or_zero();
        for (particle, force) in body.particles.iter().zip(forces) {
            let out = (particle.position - point.position).normalize_or_zero();
            *force += out.cross(axis) * (self.amount * strength);
        }
    }
}

/// `lennard jones force`: particles closer than the interaction radius push each other
/// apart by the twelfth power and pull together by the sixth power of how close they
/// are. Surface tension is a further pull that fades out towards the radius. All the
/// pushes on a particle together are held to the most repulsion, and all the pulls to
/// the most attraction, so a crowd in one place does not fly apart without limit. Written
/// from the names of the settings, not measured.
#[derive(Debug)]
struct LennardJones {
    radius: f32,
    attraction: f32,
    repulsion: f32,
    most_attraction: f32,
    most_repulsion: f32,
    tension: f32,
}

impl LennardJones {
    /// How hard two particles this far apart push each other away and pull each other
    /// together.
    fn terms(&self, distance: f32) -> (f32, f32) {
        let sixth = (self.radius / CUTOFF / distance).powi(6);
        let apart = (self.repulsion * sixth * sixth).min(self.most_repulsion);
        let together = (self.attraction * sixth).min(self.most_attraction);
        (apart, together + self.tension * (1.0 - distance / self.radius))
    }
}

impl Force for LennardJones {
    fn add(&self, body: &mut Body, forces: &mut [Vec3], strength: f32) {
        if !(self.radius > 0.0 && self.radius.is_finite()) {
            return;
        }
        let cell = |position: Vec3| (position / self.radius).floor().as_ivec3().to_array();
        let mut cells: HashMap<[i32; 3], Vec<usize>> = HashMap::new();
        for (index, particle) in body.particles.iter().enumerate() {
            cells.entry(cell(particle.position)).or_default().push(index);
        }
        for (index, (particle, force)) in body.particles.iter().zip(forces).enumerate() {
            let [x, y, z] = cell(particle.position);
            let mut apart = Vec3::ZERO;
            let mut together = Vec3::ZERO;
            for near in 0..27 {
                let key = [
                    x.wrapping_add(near % 3 - 1),
                    y.wrapping_add(near / 3 % 3 - 1),
                    z.wrapping_add(near / 9 - 1),
                ];
                for &other in cells.get(&key).into_iter().flatten() {
                    let offset = particle.position - body.particles[other].position;
                    let distance = offset.length();
                    if other != index && distance > f32::EPSILON && distance < self.radius {
                        let away = offset / distance;
                        let (push, pull) = self.terms(distance);
                        apart += away * push;
                        together -= away * pull;
                    }
                }
            }
            let sum = apart.clamp_length_max(self.most_repulsion) + together.clamp_length_max(self.most_attraction);
            if sum.is_finite() {
                *force += sum * strength;
            }
        }
    }
}
