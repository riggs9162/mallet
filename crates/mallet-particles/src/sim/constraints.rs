//! What holds the particles of a system in place.

use glam::Vec3;

use super::path::Path;
use super::{Axes, Body, Constraint, Hit, Memory, World};
use crate::definition::Settings;

/// Reads the constraint `name`, given in lower case; `None` for one there is no code for.
pub(super) fn read(name: &str, settings: &Settings) -> Option<Box<dyn Constraint>> {
    Some(match name {
        "constrain distance to path between two control points" => {
            let most = settings.float("maximum distance", 100.0);
            let or_most = |distance: f32| if distance >= 0.0 { distance } else { most };
            Box::new(AlongPath {
                path: Path::read(settings, "random bulge"),
                least: settings.float("minimum distance", 0.0),
                most: [
                    most,
                    or_most(settings.float("maximum distance middle", -1.0)),
                    or_most(settings.float("maximum distance end", -1.0)),
                ],
                travel_time: settings.float("travel time", 10.0),
            })
        }
        "constrain distance to control point" => Box::new(AroundPoint {
            point: settings.int("control point number", 0),
            least: settings.float("minimum distance", 0.0),
            most: settings.float("maximum distance", 100.0),
            offset: settings.vector("offset of center", Vec3::ZERO),
            global: settings.bool("global center point", false),
        }),
        "prevent passing through a plane" => Box::new(Plane {
            point: settings.int("control point number", 0),
            origin: settings.vector("plane point", Vec3::ZERO),
            normal: settings.vector("plane normal", Vec3::Z),
            global_origin: settings.bool("global origin", false),
            global_normal: settings.bool("global normal", false),
        }),
        "collision via traces" => Box::new(Collision {
            bounce: settings.float("amount of bounce", 0.0),
            slide: settings.float("amount of slide", 0.0),
            radius_scale: settings.float("radius scale", 1.0),
            kill: settings.bool("kill particle on collision", false),
        }),
        "prevent passing through static part of world" => Box::new(StaticWorld),
        _ => return None,
    })
}

/// How many particles the game's library works on at once.
const GROUP: usize = 4;

/// `Constrain distance to path between two control points`: particles travel along the
/// path. How far off it they may be bends from the start's distance past the middle's to
/// the end's. The game takes particles four at a time: where one of the four is farther
/// than the largest of the three, those four are only held to that largest distance. Fewer than four left over
/// are held the same way, as the places no particle fills count as far off.
#[derive(Debug)]
struct AlongPath {
    path: Path,
    least: f32,
    /// At the start, in the middle and at the end.
    most: [f32; 3],
    travel_time: f32,
}

impl Constraint for AlongPath {
    fn enforce(&self, body: &mut Body, _memory: &mut Memory, _world: &dyn World) -> bool {
        let curve = self.path.curve(
            body,
            body.point(self.path.start).position,
            body.point(self.path.end).position,
        );
        let time = body.time;
        let [first, middle, last] = self.most;
        let outer = first.max(middle).max(last);
        let mut moved = false;
        for group in body.particles.chunks_mut(GROUP) {
            let mut held = [(Vec3::ZERO, Vec3::ZERO, 0.0); GROUP];
            let mut astray = group.len() < GROUP;
            for (particle, held) in group.iter().zip(&mut held) {
                let share = ((time - particle.created) / self.travel_time.max(f32::EPSILON)).clamp(0.0, 1.0);
                let target = curve.at(share);
                let bend = |a: f32, b: f32| a + (b - a) * share;
                let offset = particle.position - target;
                astray |= offset.length() > outer;
                *held = (target, offset, bend(bend(first, middle), bend(middle, last)));
            }
            for (particle, (target, offset, bent)) in group.iter_mut().zip(held) {
                let distance = offset.length();
                let kept = distance.max(self.least).min(if astray { outer } else { bent });
                if kept != distance {
                    particle.position = target + offset.normalize_or_zero() * kept;
                    moved = true;
                }
            }
        }
        moved
    }
}

/// A setting written in a control point's space as these constraints and forces read it:
/// x to the point's right, y ahead and z up.
pub(super) fn in_point_space(axes: &Axes, local: Vec3) -> Vec3 {
    axes.right * local.x + axes.forward * local.y + axes.up * local.z
}

/// `Constrain distance to control point`: keeps particles between two distances from a
/// centre. The centre is the offset in the space of the control point, or with a global
/// centre the offset itself, as a place in the world.
#[derive(Debug)]
struct AroundPoint {
    point: i32,
    least: f32,
    most: f32,
    offset: Vec3,
    global: bool,
}

impl Constraint for AroundPoint {
    fn enforce(&self, body: &mut Body, _memory: &mut Memory, _world: &dyn World) -> bool {
        let point = body.point(self.point);
        let centre = if self.global {
            self.offset
        } else {
            point.position + in_point_space(&point.axes, self.offset)
        };
        let mut moved = false;
        for particle in &mut body.particles {
            let offset = particle.position - centre;
            let distance = offset.length();
            let held = if distance > self.most {
                self.most
            } else {
                distance.max(self.least)
            };
            if held != distance && offset != Vec3::ZERO {
                particle.position = centre + offset.normalize_or_zero() * held;
                moved = true;
            }
        }
        moved
    }
}

/// `Prevent passing through a plane`: keeps each particle at least its radius in front of
/// a plane. Unless they are global, its point and normal are in the control point's space.
#[derive(Debug)]
struct Plane {
    point: i32,
    origin: Vec3,
    normal: Vec3,
    global_origin: bool,
    global_normal: bool,
}

impl Constraint for Plane {
    fn enforce(&self, body: &mut Body, _memory: &mut Memory, _world: &dyn World) -> bool {
        let point = body.point(self.point);
        let origin = if self.global_origin {
            self.origin
        } else {
            point.position + in_point_space(&point.axes, self.origin)
        };
        let normal = if self.global_normal {
            self.normal
        } else {
            in_point_space(&point.axes, self.normal)
        };
        let normal = normal.normalize_or_zero();
        if normal == Vec3::ZERO {
            return false;
        }
        let mut moved = false;
        for particle in &mut body.particles {
            let depth = particle.radius - (particle.position - origin).dot(normal);
            if depth > 0.0 {
                particle.position += normal * depth;
                moved = true;
            }
        }
        moved
    }
}

/// `Collision via traces`: traces each particle's way through the step, lengthened by its
/// radius, and stops it that share of the way. For the rest of the step it bounces off
/// and slides along what it hit; with neither it keeps its previous place. The game keeps a
/// particle that starts inside something where it was, which a [`Hit`] cannot tell apart
/// from one that starts on a surface.
///
/// The game traces every particle in every step in collision mode 0 and reuses planes it
/// traced earlier in the other modes; here all modes trace. The world has no collision
/// groups and no filter for brushes, so those settings do nothing.
#[derive(Debug)]
struct Collision {
    bounce: f32,
    slide: f32,
    radius_scale: f32,
    kill: bool,
}

impl Constraint for Collision {
    fn enforce(&self, body: &mut Body, _memory: &mut Memory, world: &dyn World) -> bool {
        for particle in &mut body.particles {
            let start = particle.previous;
            let way = particle.position - start;
            let along = way.normalize_or_zero();
            if along == Vec3::ZERO {
                continue;
            }
            let reach = (particle.radius * self.radius_scale).max(0.0);
            let Some(Hit { fraction, normal, .. }) = world.trace(start, particle.position + along * reach) else {
                continue;
            };
            if self.kill {
                particle.life = 0.0;
                continue;
            }
            let reflected = along - normal * (2.0 * along.dot(normal));
            let velocity = reflected * self.bounce + (way - normal * way.dot(normal)) * self.slide;
            particle.position = start + way * fraction + velocity * (1.0 - fraction);
            if self.bounce != 0.0 || self.slide != 0.0 {
                particle.previous = particle.position - velocity;
            }
        }
        false
    }

    fn last(&self) -> bool {
        true
    }
}

/// `position`, moved along the normal of `hit` until it is `reach` in front of the surface.
fn kept_off(position: Vec3, hit: Hit, reach: f32) -> Vec3 {
    let depth = reach - (position - hit.position).dot(hit.normal);
    position + hit.normal * depth.max(0.0)
}

/// `Prevent passing through static part of world`: moves a particle that ran into a
/// surface, or is within its radius of one, to its radius in front of it. Its previous
/// place stays, so it keeps its speed along the surface. The way it came is traced
/// first and, if that is clear, the six directions of the axes around it.
#[derive(Debug)]
struct StaticWorld;

impl Constraint for StaticWorld {
    fn enforce(&self, body: &mut Body, _memory: &mut Memory, world: &dyn World) -> bool {
        const AROUND: [Vec3; 6] = [Vec3::NEG_Z, Vec3::Z, Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y];
        for particle in &mut body.particles {
            let reach = particle.radius.max(0.0);
            let along = (particle.position - particle.previous).normalize_or_zero();
            let swept = world.trace(particle.previous, particle.position + along * reach);
            match swept {
                Some(hit) => particle.position = kept_off(particle.position, hit, reach),
                None if reach > 0.0 => {
                    for side in AROUND {
                        if let Some(hit) = world.trace(particle.position, particle.position + side * reach) {
                            particle.position = kept_off(particle.position, hit, reach);
                        }
                    }
                }
                None => {}
            }
        }
        false
    }
}
