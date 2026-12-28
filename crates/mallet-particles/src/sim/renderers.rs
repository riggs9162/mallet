//! How a system's particles are drawn. The drawing itself is up to the program that
//! shows them.

use crate::definition::{Function, Settings};

/// Which way a sprite faces (`orientation_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facing {
    /// Towards the camera.
    Camera,
    /// Upright, turned around the vertical axis towards the camera.
    Upright,
    /// Flat on the ground, or square to a control point's direction.
    Flat,
}

/// The settings that fade and size a system by how much of a ball around a control point
/// the camera sees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Visibility {
    /// The control point; below 0 the settings do nothing.
    pub point: i32,
    pub radius: f32,
    pub input: [f32; 2],
    pub alpha: [f32; 2],
    pub size: [f32; 2],
    /// How much nearer to the camera the particles are drawn.
    pub camera_bias: f32,
}

impl Visibility {
    fn read(settings: &Settings) -> Self {
        let range = |low: &str, high: &str, defaults: [f32; 2]| {
            [settings.float(low, defaults[0]), settings.float(high, defaults[1])]
        };
        Self {
            point: settings.int("visibility proxy input control point number", -1),
            radius: settings.float("visibility proxy radius", 1.0),
            input: range("visibility input minimum", "visibility input maximum", [0.0, 1.0]),
            alpha: range("visibility alpha scale minimum", "visibility alpha scale maximum", [0.0, 1.0]),
            size: range("visibility radius scale minimum", "visibility radius scale maximum", [1.0, 1.0]),
            camera_bias: settings.float("visibility camera depth bias", 0.0),
        }
    }
}

/// One way a system is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Renderer {
    /// `render_animated_sprites`: a picture for each particle.
    Sprites {
        /// How fast the animation of a sheet runs.
        animation_rate: f32,
        /// The animation lasts as long as the particle lives.
        fits_life: bool,
        /// The rate counts frames a second rather than whole animations.
        rate_is_frames: bool,
        second_animation_rate: f32,
        facing: Facing,
        /// The control point whose direction flat sprites are square to; -1 for none.
        facing_point: i32,
        visibility: Visibility,
    },
    /// `render_sprite_trail`: a picture drawn out along each particle's way.
    Trails {
        animation_rate: f32,
        /// How many seconds a new particle's trail takes to reach its length.
        length_fade_in: f32,
        longest: f32,
        shortest: f32,
        visibility: Visibility,
    },
    /// `render_rope`: one band through all the particles.
    Rope {
        /// How many pieces the band between two particles is divided into.
        pieces: u32,
        /// How many units one texel of the texture covers.
        texel_size: f32,
        /// How many texels a second the texture moves along.
        scroll_rate: f32,
    },
}

/// Reads a renderer; `None` for one Mallet does not draw.
pub(super) fn read(function: &Function) -> Option<Renderer> {
    let settings = &function.settings;
    Some(match function.name.to_ascii_lowercase().as_str() {
        "render_animated_sprites" => Renderer::Sprites {
            animation_rate: settings.float("animation rate", 0.1),
            fits_life: settings.bool("animation_fit_lifetime", false),
            rate_is_frames: settings.bool("use animation rate as fps", false),
            second_animation_rate: settings.float("second sequence animation rate", 0.0),
            facing: match settings.int("orientation_type", 0) {
                1 => Facing::Upright,
                2 => Facing::Flat,
                _ => Facing::Camera,
            },
            facing_point: settings.int("orientation control point", -1),
            visibility: Visibility::read(settings),
        },
        "render_sprite_trail" => Renderer::Trails {
            animation_rate: settings.float("animation rate", 0.1),
            length_fade_in: settings.float("length fade in time", 0.0),
            longest: settings.float("max length", 2000.0),
            shortest: settings.float("min length", 0.0),
            visibility: Visibility::read(settings),
        },
        "render_rope" => Renderer::Rope {
            pieces: settings.int("subdivision_count", 3).clamp(1, 32) as u32,
            texel_size: settings.float("texel_size", 4.0),
            scroll_rate: settings.float("texture_scroll_rate", 0.0),
        },
        _ => return None,
    })
}
