//! Turns the particles of a running system into the pictures the graphics card draws, by
//! the rules of the Source SDK's `spritecard_vsxx.fxc` and `splinecard_vsxx.fxc`, and by
//! what the SDK's particle library was measured to write for materials of other shaders.

use std::f32::consts::TAU;

use glam::{Vec3, Vec4};
use mallet_content::{ParticleMaterial, ParticleShader, Sheet, SheetMoment};
use mallet_particles::sim::Facing;
use mallet_particles::{Particle, Renderer, System};
use mallet_vmf::light::Fog;

use crate::render3d::sprites::{fog_at, to_linear};

/// One picture on the graphics card, as `particles.wgsl` reads it.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct Quad {
    /// Top left, top right, bottom right and bottom left.
    pub corners: [[f32; 3]; 4],
    /// The colour at the top and at the bottom.
    pub color: [f32; 4],
    pub end_color: [f32; 4],
    pub first: [f32; 4],
    pub next: [f32; 4],
    pub second_first: [f32; 4],
    pub second_next: [f32; 4],
    pub fog: [f32; 4],
    pub mixes: [f32; 4],
}

/// Where particles are seen from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Eye {
    pub position: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub fog: Option<Fog>,
    /// How strongly the system is tinted as selected.
    pub highlight: f32,
}

/// A system's look: its material and that material's sprite sheet.
#[derive(Clone, Copy)]
pub(super) struct Look<'a> {
    pub material: &'a ParticleMaterial,
    pub sheet: Option<&'a Sheet>,
    /// The texture's height in texels, which ropes are measured by.
    pub height: f32,
}

/// Adds the pictures of one system, without its children, to `quads`, the farthest first.
pub(super) fn draw(system: &System, look: Look<'_>, eye: &Eye, quads: &mut Vec<Quad>) {
    let program = system.program();
    let mut order: Vec<&Particle> = system.particles().iter().rev().collect();
    if program.sorts && !program.keeps_order() {
        let distance = |particle: &Particle| particle.position.distance_squared(eye.position);
        order.sort_by(|a, b| distance(b).total_cmp(&distance(a)));
    }
    for renderer in &program.renderers {
        match renderer {
            Renderer::Rope { .. } => rope(system, renderer, look, eye, quads),
            Renderer::Trails { .. } => quads.extend(order.iter().filter_map(|particle| {
                trail(system, particle, renderer, look, eye)
            })),
            Renderer::Sprites { .. } => quads.extend(order.iter().filter_map(|particle| {
                sprite(system, particle, renderer, look, eye)
            })),
        }
    }
}

/// The colour a picture is multiplied by, in linear light.
fn color(particle: &Particle, look: Look<'_>, shown: f32) -> [f32; 4] {
    let alpha = particle.alpha * particle.second_alpha;
    let tint = if look.material.vertex_color { particle.tint.to_array().map(to_linear) } else { [1.0; 3] };
    let alpha = if look.material.vertex_alpha { alpha.clamp(0.0, 1.0) } else { 1.0 };
    [tint[0] * shown, tint[1] * shown, tint[2] * shown, alpha * shown]
}

/// How far fog has turned a particle and to which colour: black where it adds light.
fn fog(look: Look<'_>, eye: &Eye, at: Vec3) -> [f32; 4] {
    let Some(settings) = eye.fog.as_ref().filter(|_| !look.material.no_fog) else {
        return [0.0; 4];
    };
    let (amount, color) = fog_at(settings, eye.position.as_dvec3(), at.as_dvec3());
    let color = color.as_vec3();
    [color.x, color.y, color.z, amount]
}

/// The radius a `SpriteCard` material draws a particle with at `distance`, and how much
/// of it shows: it keeps between a least and a most share of the distance, and fades as it
/// fills the view or gets too far away. `None` when nothing is left.
fn card_size(material: &ParticleMaterial, radius: f32, distance: f32) -> Option<(f32, f32)> {
    if material.shader != ParticleShader::SpriteCard {
        return (radius > 0.0).then_some((radius, 1.0));
    }
    let radius = radius.max(material.min_size * distance);
    let (start, end) = (material.start_fade_size * distance, material.end_fade_size * distance);
    let mut shown = 1.0;
    if radius > start {
        if radius > end {
            return None;
        }
        shown = 1.0 - (radius - start) / (end - start).max(f32::EPSILON);
    }
    let fade_from = (material.max_distance - material.far_fade).max(1.0);
    let far = (distance - fade_from) / (material.max_distance - fade_from).max(f32::EPSILON);
    shown *= 1.0 - far.clamp(0.0, 1.0);
    let radius = radius.min(material.max_size * distance);
    (shown > 0.0 && radius > 0.0).then_some((radius, shown))
}

/// The frames a particle shows of a sequence, `elapsed` seconds into its life.
fn moment(
    sheet: Option<&Sheet>,
    number: f32,
    elapsed: f32,
    life: f32,
    renderer: &Renderer,
    second: bool,
) -> SheetMoment {
    let Some(sequence) = sheet.and_then(|sheet| sheet.sequence(number.max(0.0) as usize)) else {
        return SheetMoment::WHOLE;
    };
    let (rate, fits_life, rate_is_frames) = match renderer {
        Renderer::Sprites {
            animation_rate,
            fits_life,
            rate_is_frames,
            second_animation_rate,
            ..
        } => (
            if second { *second_animation_rate } else { *animation_rate },
            *fits_life,
            *rate_is_frames,
        ),
        Renderer::Trails { animation_rate, .. } => (*animation_rate, false, false),
        Renderer::Rope { .. } => (0.0, false, false),
    };
    let share = if fits_life {
        elapsed / life.max(f32::EPSILON)
    } else if rate_is_frames {
        elapsed * rate / sequence.duration.max(f32::EPSILON)
    } else {
        elapsed * rate
    };
    sequence.at(share * sequence.frames.iter().map(|frame| frame.duration).sum::<f32>())
}

/// The picture of a particle with its corners at `corners`.
fn quad(
    system: &System,
    particle: &Particle,
    renderer: &Renderer,
    look: Look<'_>,
    eye: &Eye,
    corners: [Vec3; 4],
    shown: f32,
) -> Quad {
    let elapsed = system.time() - particle.created;
    let first = moment(look.sheet, particle.sequence, elapsed, particle.life, renderer, false);
    let second = if look.material.dual_sequence {
        moment(look.sheet, particle.second_sequence, elapsed, particle.life, renderer, true)
    } else {
        SheetMoment {
            areas: [first.second_area; 2],
            second_area: first.second_area,
            blend: 0.0,
        }
    };
    let zoom = look.material.zoom_second;
    let grown = |area: [f32; 4], from: f32, to: f32| {
        if zoom <= 1.0 {
            return area;
        }
        let scale = from + (to - from) * second.blend;
        let (center_x, center_y) = ((area[0] + area[2]) * 0.5, (area[1] + area[3]) * 0.5);
        [
            center_x + (area[0] - center_x) * scale,
            center_y + (area[1] - center_y) * scale,
            center_x + (area[2] - center_x) * scale,
            center_y + (area[3] - center_y) * scale,
        ]
    };
    let least = 1.0 / zoom.max(1.0);
    let middle = 0.5 * (1.0 + least);
    Quad {
        corners: corners.map(|corner| corner.to_array()),
        color: color(particle, look, shown),
        end_color: color(particle, look, shown),
        first: first.areas[0],
        next: first.areas[1],
        second_first: grown(second.areas[0], middle, least),
        second_next: grown(second.areas[1], 1.0, middle),
        fog: fog(look, eye, particle.position),
        mixes: [first.blend, second.blend, eye.highlight, 0.0],
    }
}

/// `render_animated_sprites`: a picture turned by the particle's rotation, and for a
/// `SpriteCard` material by its yaw.
fn sprite(system: &System, particle: &Particle, renderer: &Renderer, look: Look<'_>, eye: &Eye) -> Option<Quad> {
    let Renderer::Sprites {
        facing,
        facing_point,
        visibility,
        ..
    } = renderer
    else {
        return None;
    };
    let toward = particle.position - eye.position;
    let distance = toward.length();
    let center = particle.position - toward.normalize_or_zero() * visibility.camera_bias;
    let (radius, mut shown) = card_size(look.material, particle.radius, distance)?;
    let card = look.material.shader == ParticleShader::SpriteCard;
    let (sin, cos) = (particle.rotation % TAU).sin_cos();
    let (yaw_sin, yaw_cos) = if card { (particle.yaw % TAU).sin_cos() } else { (0.0, 1.0) };
    let (right, up) = match facing {
        Facing::Camera => {
            let forward = eye.up.cross(eye.right);
            (eye.right * yaw_cos + forward * yaw_sin, eye.up)
        }
        Facing::Upright if card => {
            if distance <= radius / 2.0 {
                return None;
            }
            if distance < radius * 2.0 {
                let share = ((distance - radius / 2.0) / (radius / 2.0)).clamp(0.0, 1.0);
                shown *= share * share * (3.0 - 2.0 * share);
            }
            let right = Vec3::new(toward.y, -toward.x, 0.0).normalize_or(Vec3::X);
            let turned = Vec3::new(right.x * yaw_cos + right.y * yaw_sin, right.y * yaw_cos - right.x * yaw_sin, 0.0);
            (turned, Vec3::Z)
        }
        Facing::Upright => (Vec3::new(-eye.position.y, eye.position.x, 0.0).normalize_or(Vec3::X), Vec3::Z),
        Facing::Flat if card => (Vec3::NEG_Y, Vec3::X),
        Facing::Flat => match usize::try_from(*facing_point).ok().and_then(|point| system.points().get(point)) {
            Some(point) => (point.axes.forward, point.axes.right),
            None => (Vec3::X, Vec3::NEG_Y),
        },
    };
    let corner = |across: f32, along: f32| {
        center + right * ((across * cos - along * sin) * radius) + up * ((along * cos + across * sin) * radius)
    };
    let corners = [corner(-1.0, 1.0), corner(1.0, 1.0), corner(1.0, -1.0), corner(-1.0, -1.0)];
    Some(quad(system, particle, renderer, look, eye, corners, shown))
}

/// `render_sprite_trail`: a picture drawn out behind a moving particle, as wide as its
/// radius but never wider than long. The game draws none with a `SpriteCard` material.
fn trail(system: &System, particle: &Particle, renderer: &Renderer, look: Look<'_>, eye: &Eye) -> Option<Quad> {
    let Renderer::Trails {
        length_fade_in,
        longest,
        shortest,
        ..
    } = renderer
    else {
        return None;
    };
    if look.material.shader == ParticleShader::SpriteCard {
        return None;
    }
    let moved = particle.previous - particle.position;
    let elapsed = system.time() - particle.created;
    let grown = if *length_fade_in > elapsed { elapsed / length_fade_in } else { 1.0 };
    let speed = moved.length() / system.last_step().max(f32::EPSILON);
    let length = (speed * particle.trail * grown).min(*longest).max(*shortest);
    let along = moved.normalize_or_zero();
    let side = along.cross(particle.position - eye.position).normalize_or_zero() * (particle.radius.min(length) * 0.5);
    if side == Vec3::ZERO {
        return None;
    }
    let end = particle.position + along * length;
    let corners = [end - side, end + side, particle.position + side, particle.position - side];
    Some(quad(system, particle, renderer, look, eye, corners, 1.0))
}

/// One cut across a rope: its middle, half its width as a direction, where the texture is
/// along it, and its colour.
#[derive(Clone, Copy)]
struct Cut {
    middle: Vec3,
    side: Vec3,
    half_width: f32,
    along: f32,
    color: Vec4,
}

/// `render_rope`: a band through the particles in the order they were made, bent smoothly
/// between them and as wide as their radius. Materials whose shader bends the band
/// (`$splinetype`) measure the texture in another way and are not shaded between particles.
fn rope(system: &System, renderer: &Renderer, look: Look<'_>, eye: &Eye, quads: &mut Vec<Quad>) {
    let Renderer::Rope {
        pieces,
        texel_size,
        scroll_rate,
    } = renderer
    else {
        return;
    };
    let particles = system.particles();
    if particles.len() < 2 {
        return;
    }
    let card = look.material.shader == ParticleShader::SpriteCard;
    let last = particles.len() - 1;
    let at = |index: usize| particles[index].position.extend(particles[index].radius);
    let before_first = if card { at(0) * 2.0 - at(1) } else { at(0) };
    let after_last = if card { at(last) * 2.0 - at(last - 1) } else { at(last) };
    let tint = |index: usize| Vec4::from_array(color(&particles[index], look, 1.0));
    let scrolled = scroll_rate * system.time();
    let texture = |along: f32| {
        if card {
            along * texel_size + scrolled
        } else {
            let length = texel_size * look.height;
            if length.abs() > f32::EPSILON { (along + scrolled) / length } else { 0.0 }
        }
    };
    let mut cuts: Vec<Cut> = Vec::with_capacity(last * *pieces as usize + 1);
    let mut passed = 0.0;
    for index in 0..last {
        let (b, c) = (at(index), at(index + 1));
        let a = if index == 0 { before_first } else { at(index - 1) };
        let d = if index + 1 == last { after_last } else { at(index + 2) };
        let chord = b.truncate().distance(c.truncate());
        let steps = if index + 1 == last { *pieces + 1 } else { *pieces };
        for step in 0..steps {
            let share = step as f32 / *pieces as f32;
            let bent = curve(a, b, c, d, share);
            let middle = bent.truncate();
            let width = if card { bent.w } else { b.w + (c.w - b.w) * share };
            let ahead = tangent(a, b, c, d, share).truncate();
            let side = (middle - eye.position).cross(ahead).normalize_or_zero();
            cuts.push(Cut {
                middle,
                side: side * (width * 0.5),
                half_width: width * 0.5,
                along: texture(passed + chord * share),
                color: if card {
                    tint(0).truncate().extend(tint(index).w)
                } else {
                    tint(index).lerp(tint(index + 1), share)
                },
            });
        }
        passed += chord;
    }
    if !card {
        turn_cuts(&mut cuts, eye.position);
    }
    quads.extend(cuts.windows(2).map(|pair| {
        let (from, to) = (pair[0], pair[1]);
        let area = [0.0, from.along, 1.0, to.along];
        let corners = [from.middle + from.side, from.middle - from.side, to.middle - to.side, to.middle + to.side];
        Quad {
            corners: corners.map(|corner| corner.to_array()),
            color: from.color.to_array(),
            end_color: if card { from.color.to_array() } else { to.color.to_array() },
            first: area,
            next: area,
            second_first: area,
            second_next: area,
            fog: fog(look, eye, from.middle),
            mixes: [0.0, 0.0, eye.highlight, 0.0],
        }
    }));
}

/// Turns the cuts of a rope towards the eye: each square to the mean of the pieces it
/// lies between.
fn turn_cuts(cuts: &mut [Cut], eye: Vec3) {
    let turns: Vec<Vec3> = cuts
        .windows(2)
        .map(|pair| (pair[0].middle - eye).cross(pair[1].middle - pair[0].middle).normalize_or_zero())
        .collect();
    for (index, cut) in cuts.iter_mut().enumerate() {
        let before = index.checked_sub(1).and_then(|index| turns.get(index)).copied().unwrap_or(Vec3::ZERO);
        let after = turns.get(index).copied().unwrap_or(Vec3::ZERO);
        cut.side = (before + after).normalize_or_zero() * cut.half_width;
    }
}

/// A point `share` of the way from `b` to `c` on the Catmull-Rom curve through all four.
fn curve(a: Vec4, b: Vec4, c: Vec4, d: Vec4, share: f32) -> Vec4 {
    let cubic = 3.0 * (b - c) + d - a;
    let square = 2.0 * a - 5.0 * b + 4.0 * c - d;
    b + 0.5 * share * (c - a + share * (square + share * cubic))
}

/// The direction of [`curve`] there.
fn tangent(a: Vec4, b: Vec4, c: Vec4, d: Vec4, share: f32) -> Vec4 {
    let cubic = 3.0 * (b - c) + d - a;
    let square = 2.0 * a - 5.0 * b + 4.0 * c - d;
    0.5 * (c - a + share * (2.0 * square + 3.0 * share * cubic))
}
