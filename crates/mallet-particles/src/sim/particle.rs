//! A particle and the numbered fields functions name in their settings.

use glam::Vec3;

/// The fields of a particle, numbered as the game numbers them in `input field`,
/// `output field` and the like.
pub mod field {
    pub const POSITION: i32 = 0;
    pub const LIFE: i32 = 1;
    pub const PREVIOUS: i32 = 2;
    pub const RADIUS: i32 = 3;
    pub const ROTATION: i32 = 4;
    pub const ROTATION_SPEED: i32 = 5;
    pub const TINT: i32 = 6;
    pub const ALPHA: i32 = 7;
    pub const CREATED: i32 = 8;
    pub const SEQUENCE: i32 = 9;
    pub const TRAIL: i32 = 10;
    pub const ID: i32 = 11;
    pub const YAW: i32 = 12;
    pub const SECOND_SEQUENCE: i32 = 13;
    pub const SECOND_ALPHA: i32 = 16;

    /// Whether a field holds an angle, which settings give in degrees.
    pub fn is_angle(field: i32) -> bool {
        matches!(field, ROTATION | YAW)
    }

    /// Whether a field holds three numbers.
    pub fn is_vector(field: i32) -> bool {
        matches!(field, POSITION | PREVIOUS | TINT)
    }
}

/// The values of a particle when its initializers were done, which some operators start from.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Initial {
    pub radius: f32,
    pub rotation: f32,
    pub rotation_speed: f32,
    pub tint: Vec3,
    pub alpha: f32,
    pub trail: f32,
    pub yaw: f32,
    pub life: f32,
}

/// One particle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particle {
    pub position: Vec3,
    /// Where it was a step ago; the difference is its speed.
    pub previous: Vec3,
    /// How many seconds it lives.
    pub life: f32,
    /// When it was made, in the system's time.
    pub created: f32,
    pub radius: f32,
    /// In radians, as [`Self::yaw`] is.
    pub rotation: f32,
    pub rotation_speed: f32,
    /// The colour, from 0 to 1, as shown on screen.
    pub tint: Vec3,
    pub alpha: f32,
    pub sequence: f32,
    pub second_sequence: f32,
    /// How many seconds of its movement a trail is long.
    pub trail: f32,
    pub yaw: f32,
    pub second_alpha: f32,
    pub id: i32,
    pub initial: Initial,
    pub(crate) dead: bool,
}

impl Particle {
    /// Empties the fields with a bit in `fields`, numbered as in [`field`], except its
    /// places, its creation and its id. The game gives its default only to a field that no
    /// initializer writes.
    pub(crate) fn clear(&mut self, fields: u32) {
        for number in 0..32 {
            if fields & (1 << number) == 0 || matches!(number, field::CREATED | field::ID) {
                continue;
            }
            if number == field::TINT {
                self.tint = Vec3::ZERO;
            } else {
                self.set_scalar(number, 0.0);
            }
        }
    }

    /// Keeps the values the initializers gave it.
    pub(crate) fn keep_initial(&mut self) {
        self.initial = Initial {
            radius: self.radius,
            rotation: self.rotation,
            rotation_speed: self.rotation_speed,
            tint: self.tint,
            alpha: self.alpha,
            trail: self.trail,
            yaw: self.yaw,
            life: self.life,
        };
    }

    /// The share of its life that has passed at `time`, from 0 on.
    pub fn age(&self, time: f32) -> f32 {
        if self.life > 0.0 {
            (time - self.created) / self.life
        } else {
            1.0
        }
    }

    /// A field with one number; 0 for a field that has none.
    pub fn scalar(&self, number: i32) -> f32 {
        match number {
            field::LIFE => self.life,
            field::RADIUS => self.radius,
            field::ROTATION => self.rotation,
            field::ROTATION_SPEED => self.rotation_speed,
            field::ALPHA => self.alpha,
            field::CREATED => self.created,
            field::SEQUENCE => self.sequence,
            field::TRAIL => self.trail,
            field::ID => self.id as f32,
            field::YAW => self.yaw,
            field::SECOND_SEQUENCE => self.second_sequence,
            field::SECOND_ALPHA => self.second_alpha,
            _ => 0.0,
        }
    }

    pub fn set_scalar(&mut self, number: i32, value: f32) {
        match number {
            field::LIFE => self.life = value,
            field::RADIUS => self.radius = value,
            field::ROTATION => self.rotation = value,
            field::ROTATION_SPEED => self.rotation_speed = value,
            field::ALPHA => self.alpha = value,
            field::CREATED => self.created = value,
            field::SEQUENCE => self.sequence = value,
            field::TRAIL => self.trail = value,
            field::YAW => self.yaw = value,
            field::SECOND_SEQUENCE => self.second_sequence = value,
            field::SECOND_ALPHA => self.second_alpha = value,
            _ => {}
        }
    }

    /// What a field with one number was after the initializers ran.
    pub fn initial_scalar(&self, number: i32) -> f32 {
        match number {
            field::LIFE => self.initial.life,
            field::RADIUS => self.initial.radius,
            field::ROTATION => self.initial.rotation,
            field::ROTATION_SPEED => self.initial.rotation_speed,
            field::ALPHA => self.initial.alpha,
            field::TRAIL => self.initial.trail,
            field::YAW => self.initial.yaw,
            _ => self.scalar(number),
        }
    }

    /// A field with three numbers; zero for the others.
    pub fn vector(&self, number: i32) -> Vec3 {
        match number {
            field::POSITION => self.position,
            field::PREVIOUS => self.previous,
            field::TINT => self.tint,
            _ => Vec3::ZERO,
        }
    }

    pub fn set_vector(&mut self, number: i32, value: Vec3) {
        match number {
            field::POSITION => self.position = value,
            field::PREVIOUS => self.previous = value,
            field::TINT => self.tint = value,
            _ => {}
        }
    }
}
