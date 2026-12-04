//! The Christmas look: snow falling across the whole window and a garland of lights
//! hung along the top of the viewports. Both are drawn on layers that take no input, so
//! the editor underneath works exactly as it does without them. The snow falls in front
//! of everything; the garland hangs over the panels but behind windows and menus, so it
//! never crosses what is being read.

use std::f32::consts::TAU;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, Color32, Id, LayerId, Order, Painter, Pos2, Rect, Stroke, Vec2};
use serde::{Deserialize, Serialize};

/// When the Christmas look shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FestiveMode {
    /// Never.
    Off,
    /// From the first of December to the sixth of January.
    #[default]
    Holidays,
    /// All year round.
    Always,
}

impl FestiveMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Holidays, Self::Always];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Holidays => "During the holidays",
            Self::Always => "Always",
        }
    }

    /// Whether the look shows at `now`.
    pub fn active(self, now: SystemTime) -> bool {
        match self {
            Self::Off => false,
            Self::Holidays => in_season(now),
            Self::Always => true,
        }
    }
}

/// Time between frames while snow is falling.
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
/// Window area, in square points, that gets one snowflake.
const AREA_PER_FLAKE: f32 = 11_000.0;
const MIN_FLAKES: u32 = 30;
const MAX_FLAKES: u32 = 220;
/// How far above and below the window a flake travels, so it never pops in or out.
const FLAKE_MARGIN: f32 = 12.0;
/// Width of one hanging loop of the garland, about; loops stretch to fit the width.
const SWAG_WIDTH: f32 = 170.0;
/// How far the middle of a loop hangs below its ends.
const SWAG_SAG: f32 = 9.0;
/// How far above the viewports the ends of a loop are pinned, which keeps most of the
/// garland in the gap over the viewports and off their labels.
const SWAG_RISE: f32 = 6.0;
/// Straight pieces a loop is drawn with.
const SWAG_STEPS: usize = 28;
/// Lights on one loop.
const BULBS_PER_SWAG: usize = 6;
const GARLAND_DARK: Color32 = Color32::from_rgb(22, 78, 40);
const GARLAND_LIGHT: Color32 = Color32::from_rgb(52, 128, 62);
const BOW: Color32 = Color32::from_rgb(196, 30, 42);
const BULB_COLORS: [Color32; 4] = [
    Color32::from_rgb(235, 60, 55),
    Color32::from_rgb(250, 200, 70),
    Color32::from_rgb(80, 150, 245),
    Color32::from_rgb(90, 215, 110),
];

/// Draws the snow and the garland over this frame, and asks for the next frame while
/// the window is focused so the snow keeps falling. `viewports` is the part of the
/// window the viewports fill, whose top edge the garland hangs from.
pub fn draw(ctx: &egui::Context, viewports: Rect) {
    let behind_windows = ctx.layer_painter(LayerId::new(Order::Background, Id::new("festive_garland")));
    let in_front = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("festive_snow")));
    let (time, focused) = ctx.input(|input| (input.time as f32, input.focused));
    garland(&behind_windows, viewports, time);
    snow(&in_front, ctx.screen_rect(), time);
    if focused {
        ctx.request_repaint_after(FRAME_INTERVAL);
    }
}

/// Whether `now` falls in the Christmas season, the first of December to the sixth of
/// January, by the UTC calendar.
pub fn in_season(now: SystemTime) -> bool {
    let seconds = now.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let (month, day) = month_and_day((seconds / 86_400) as i64);
    month == 12 || (month == 1 && day <= 6)
}

/// The month, from 1, and the day of the month, from 1, of a day counted from the first
/// of January 1970.
fn month_and_day(days: i64) -> (u32, u32) {
    let shifted = days + 719_468;
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    (month as u32, day as u32)
}

/// A steady pseudo-random number from 0 up to 1 for flake or light `index`, different
/// for each `salt`.
fn noise(index: u32, salt: u32) -> f32 {
    let mut bits = index.wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    bits ^= bits >> 16;
    bits = bits.wrapping_mul(0x7FEB_352D);
    bits ^= bits >> 15;
    bits = bits.wrapping_mul(0x846C_A68B);
    bits ^= bits >> 16;
    (bits >> 8) as f32 / (1u32 << 24) as f32
}

/// Snowflakes drifting down `area`. Each flake's place depends only on its number and
/// the time, so nothing is kept between frames and resizing the window is harmless.
fn snow(painter: &Painter, area: Rect, time: f32) {
    let count = ((area.width() * area.height() / AREA_PER_FLAKE) as u32).clamp(MIN_FLAKES, MAX_FLAKES);
    let fall = area.height() + 2.0 * FLAKE_MARGIN;
    for index in 0..count {
        let depth = noise(index, 1);
        let speed = 16.0 + 44.0 * depth;
        let radius = 0.9 + 1.7 * depth;
        let sway = 5.0 + 18.0 * noise(index, 2);
        let sway_rate = 0.3 + 0.7 * noise(index, 3);
        let phase = TAU * noise(index, 4);
        let travelled = (noise(index, 5) * fall + speed * time).rem_euclid(fall);
        let x = area.left() + noise(index, 6) * area.width() + sway * (time * sway_rate + phase).sin();
        let y = area.top() - FLAKE_MARGIN + travelled;
        let alpha = (70.0 + 110.0 * depth) as u8;
        painter.circle_filled(Pos2::new(x, y), radius, Color32::from_white_alpha(alpha));
    }
}

/// A garland of fir and twinkling lights in loops along the top edge of `area`, pinned
/// just above it, with a red bow where two loops meet.
fn garland(painter: &Painter, area: Rect, time: f32) {
    if area.width() < SWAG_WIDTH || area.height() < 4.0 * SWAG_SAG {
        return;
    }
    let painter = painter.with_clip_rect(area.expand2(Vec2::new(0.0, 2.0 * SWAG_RISE)));
    let swags = (area.width() / SWAG_WIDTH).round().max(1.0) as usize;
    let width = area.width() / swags as f32;
    let point = |swag: usize, along: f32| {
        Pos2::new(
            area.left() + (swag as f32 + along) * width,
            area.top() - SWAG_RISE + SWAG_SAG * 4.0 * along * (1.0 - along),
        )
    };
    for swag in 0..swags {
        let line: Vec<Pos2> = (0..=SWAG_STEPS)
            .map(|step| point(swag, step as f32 / SWAG_STEPS as f32))
            .collect();
        for (step, at) in line.iter().enumerate() {
            let side = if step % 2 == 0 { 1.0 } else { -1.0 };
            let lean = 2.5 * (noise((swag * SWAG_STEPS + step) as u32, 7) - 0.5);
            let tip = *at + Vec2::new(lean, side * 4.5);
            painter.line_segment([*at, tip], Stroke::new(1.5_f32, GARLAND_LIGHT));
        }
        painter.add(egui::Shape::line(line, Stroke::new(4.0_f32, GARLAND_DARK)));
        for bulb in 0..BULBS_PER_SWAG {
            let number = (swag * BULBS_PER_SWAG + bulb) as u32;
            let at = point(swag, (bulb as f32 + 0.5) / BULBS_PER_SWAG as f32) + Vec2::new(0.0, 3.5);
            let glow = 0.5 + 0.5 * (time * (1.2 + noise(number, 8)) + TAU * noise(number, 9)).sin();
            let color = BULB_COLORS[number as usize % BULB_COLORS.len()];
            painter.circle_filled(at, 6.5, color.gamma_multiply(0.10 + 0.22 * glow));
            painter.circle_filled(at, 2.8, color.gamma_multiply(0.55 + 0.45 * glow));
        }
    }
    for joint in 1..swags {
        bow(&painter, point(joint, 0.0));
    }
}

/// A small red bow centred on `at`.
fn bow(painter: &Painter, at: Pos2) {
    for side in [-1.0, 1.0] {
        let wing = vec![
            at,
            at + Vec2::new(side * 8.0, -4.5),
            at + Vec2::new(side * 8.0, 4.5),
        ];
        painter.add(egui::Shape::convex_polygon(wing, BOW, Stroke::NONE));
        painter.line_segment([at, at + Vec2::new(side * 4.0, 9.0)], Stroke::new(2.0_f32, BOW));
    }
    painter.circle_filled(at, 2.4, BOW.gamma_multiply(0.8));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(days: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(days * 86_400 + 3_600)
    }

    #[test]
    fn dates_come_out_of_day_counts() {
        assert_eq!(month_and_day(0), (1, 1));
        assert_eq!(month_and_day(59), (3, 1));
        assert_eq!(month_and_day(19_782), (2, 29));
        assert_eq!(month_and_day(20_791), (12, 4));
    }

    #[test]
    fn the_season_runs_from_december_to_early_january() {
        assert!(!in_season(at(20_787)));
        assert!(in_season(at(20_788)));
        assert!(in_season(at(20_824)));
        assert!(!in_season(at(20_825)));
        assert!(FestiveMode::Always.active(at(20_600)));
        assert!(!FestiveMode::Off.active(at(20_791)));
    }

    #[test]
    fn noise_stays_below_one() {
        for index in 0..2_000 {
            let value = noise(index, index % 9);
            assert!((0.0..1.0).contains(&value));
        }
    }
}
