//! What makes particles.

use std::ops::Range;

use super::{Body, Emitter, Memory};
use crate::definition::Settings;

/// Reads the emitter `name`, given in lower case; `None` for one there is no code for.
pub(super) fn read(name: &str, settings: &Settings) -> Option<Box<dyn Emitter>> {
    Some(match name {
        "emit_continuously" => Box::new(Continuous {
            start: settings.float("emission_start_time", 0.0),
            rate: settings.float("emission_rate", 100.0),
            duration: settings.float("emission_duration", 0.0),
            point_scale: settings.float("scale emission to used control points", 0.0),
        }),
        "emit_instantaneously" => Box::new(Burst {
            start: settings.float("emission_start_time", 0.0),
            count: settings.int("num_to_emit", 100),
            least: settings.int("num_to_emit_minimum", -1),
            most_per_step: settings.int("maximum emission per frame", -1),
            scale_point: settings.int("emission count scale control point", -1),
            scale_axis: settings.int("emission count scale control point field", 0),
        }),
        _ => return None,
    })
}

/// `emit_continuously`: so many particles a second. One that goes on for ever makes the
/// particles of the whole step it starts in, one with an end only those after its start.
#[derive(Debug)]
struct Continuous {
    start: f32,
    rate: f32,
    /// How many seconds it goes on; 0 for ever.
    duration: f32,
    /// How many times faster it goes for each control point in use; 0 for no change.
    point_scale: f32,
}

/// The numbers a [`Continuous`] remembers: how many particles were due so far, with the
/// part of the next one, and how many of them were made.
const DUE: usize = 0;
const MADE: usize = 1;

impl Emitter for Continuous {
    fn emit(&self, body: &mut Body, memory: &mut Memory, strength: f32) -> Range<usize> {
        let nothing = body.particles.len()..body.particles.len();
        let before = body.time - body.step;
        let (from, now) = if self.duration > 0.0 {
            (before.max(self.start), body.time.min(self.start + self.duration))
        } else {
            (before, body.time)
        };
        if body.time < self.start || now <= from {
            return nothing;
        }
        let used = if self.point_scale > 0.0 && body.highest_point > 0 {
            body.highest_point as f32 * self.point_scale
        } else {
            1.0
        };
        memory.numbers[DUE] += self.rate * strength * used * (now - from);
        let due = memory.numbers[DUE].floor();
        let count = (due - memory.numbers[MADE]).max(0.0) as usize;
        memory.numbers[MADE] = due;
        body.emit(count, |index, count| from + (now - from) * (index + 1) as f32 / count as f32)
    }

    fn may_emit(&self, body: &Body, _memory: &Memory) -> bool {
        self.rate > 0.0 && (self.duration <= 0.0 || body.time <= self.start + self.duration)
    }

    fn is_endless(&self) -> bool {
        self.rate > 0.0 && self.duration <= 0.0
    }
}

/// `emit_instantaneously`: a number of particles at once.
#[derive(Debug)]
struct Burst {
    start: f32,
    count: i32,
    /// The fewest it makes; with -1 it always makes `count`.
    least: i32,
    /// The most it makes in one step; -1 for no limit.
    most_per_step: i32,
    /// The control point whose place along one axis the count is multiplied by; -1 for none.
    scale_point: i32,
    scale_axis: i32,
}

/// The numbers a [`Burst`] remembers: whether it has begun and how many are still to come.
const BEGUN: usize = 0;
const LEFT: usize = 1;

impl Emitter for Burst {
    fn emit(&self, body: &mut Body, memory: &mut Memory, _strength: f32) -> Range<usize> {
        if body.time < self.start {
            return body.particles.len()..body.particles.len();
        }
        if memory.numbers[BEGUN] == 0.0 {
            memory.numbers[BEGUN] = 1.0;
            let count = if self.least >= 0 {
                (body.random(self.least as f32, self.count as f32 + 1.0)).floor()
            } else {
                self.count as f32
            };
            let scale = if self.scale_point >= 0 {
                body.point(self.scale_point).position[self.scale_axis.clamp(0, 2) as usize]
            } else {
                1.0
            };
            memory.numbers[LEFT] = (count * scale).floor().max(0.0);
        }
        let left = memory.numbers[LEFT];
        let now = if self.most_per_step >= 0 { left.min(self.most_per_step as f32) } else { left };
        memory.numbers[LEFT] = left - now;
        let created = self.start;
        body.emit(now as usize, |_, _| created)
    }

    fn may_emit(&self, _body: &Body, memory: &Memory) -> bool {
        memory.numbers[BEGUN] == 0.0 || memory.numbers[LEFT] > 0.0
    }
}
