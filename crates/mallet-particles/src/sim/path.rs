//! The curve between two control points that some functions put particles on.

use glam::Vec3;

use super::Body;
use crate::definition::Settings;
use crate::random;

/// The settings of the curve: a quadratic one from the start past a middle point to the end.
#[derive(Debug, Clone, Copy)]
pub(super) struct Path {
    pub start: i32,
    pub end: i32,
    /// What pushes the middle point aside: 0 a random vector, 1 the way the start faces,
    /// 2 the way the end faces.
    bulge_control: i32,
    bulge: f32,
    /// Where along the straight line the middle point is.
    middle: f32,
}

/// The three points of a [`Path`] at one moment.
#[derive(Debug, Clone, Copy)]
pub(super) struct Curve {
    start: Vec3,
    middle: Vec3,
    end: Vec3,
}

impl Path {
    /// Reads the settings, whose bulge is called `bulge`.
    pub fn read(settings: &Settings, bulge: &str) -> Self {
        Self {
            start: settings.int("start control point number", 0),
            end: settings.int("end control point number", 0),
            bulge_control: settings.int(
                "bulge control 0=random 1=orientation of start pnt 2=orientation of end point",
                0,
            ),
            bulge: settings.float(bulge, 0.0),
            middle: settings.float("mid point position", 0.5),
        }
    }

    /// The curve between two points of `body`, by default the path's own, placed at
    /// `start` and `end`. A bulge by direction is a share of the distance and shrinks as
    /// the direction lines up with the path; a random one is in units, and the same for
    /// every particle of the system.
    pub fn curve(&self, body: &Body, start: Vec3, end: Vec3) -> Curve {
        let mut middle = start.lerp(end, self.middle);
        let facing = match self.bulge_control {
            0 => {
                let swing = |axis: i32| random::random(body.seed.wrapping_add(axis)) * 2.0 - 1.0;
                middle += Vec3::new(swing(0), swing(1), swing(2)) * self.bulge;
                None
            }
            1 => Some(self.start),
            _ => Some(self.end),
        };
        if let Some(facing) = facing {
            let along = end - start;
            let forward = body.point(facing).axes.forward;
            let aside = 1.0 - along.normalize_or_zero().dot(forward).abs();
            middle += forward * (self.bulge * along.length() * aside);
        }
        Curve { start, middle, end }
    }
}

impl Curve {
    /// The point `share` of the way along, from 0 to 1.
    pub fn at(&self, share: f32) -> Vec3 {
        let first = self.start.lerp(self.middle, share);
        first.lerp(self.middle.lerp(self.end, share), share)
    }
}
