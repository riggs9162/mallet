//! The exact sRGB curve between the colours pictures store and linear light, as graphics
//! cards apply it when they read a texture and write to the screen.

use std::sync::OnceLock;

/// An sRGB channel in linear light, from 0 to 1.
pub fn to_linear(channel: u8) -> f32 {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(|index| value_to_linear(index as f32 / 255.0)))[usize::from(channel)]
}

/// An sRGB channel between two shades in linear light, both from 0 to 1.
pub fn value_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// A channel in linear light as sRGB, both from 0 to 1.
pub fn from_linear(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shade_survives_the_way_to_linear_light_and_back() {
        for shade in 0..=255u8 {
            let back = from_linear(to_linear(shade)) * 255.0;
            assert!((back - f32::from(shade)).abs() < 0.01, "{shade} came back as {back}");
        }
    }

    #[test]
    fn the_curve_is_not_a_plain_power() {
        assert!((to_linear(128) - 0.215_861).abs() < 0.000_01);
        assert!((to_linear(10) - 0.003_035).abs() < 0.000_01);
    }
}
