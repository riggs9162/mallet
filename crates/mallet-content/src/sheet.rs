//! The sprite sheets inside VTF textures: which part of the picture each frame of each
//! animation sequence is. Particle systems pick a sequence for every particle.

use crate::vtf;

/// The bytes a frame's four pairs of texture coordinates take.
const IMAGE_BYTES: usize = 16;
/// The pictures each frame of a version 1 sheet has; version 0 has one.
const IMAGES: usize = 4;

/// One frame of a sequence.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetFrame {
    /// How long the frame shows, in the sequence's own time.
    pub duration: f32,
    /// Left, top, right and bottom of the frame's first picture, as texture coordinates.
    pub area: [f32; 4],
    /// The same of its second picture, which `$addbasetexture2` materials add.
    pub second_area: [f32; 4],
}

/// One animation of a sheet.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sequence {
    /// The animation stops at its last frame instead of starting over.
    pub clamps: bool,
    /// How long all its frames take together.
    pub duration: f32,
    pub frames: Vec<SheetFrame>,
}

/// The animations of a texture, by sequence number. A number the file skips has no frames.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sheet {
    pub sequences: Vec<Sequence>,
}

/// A particle picture at one moment: two frames and how far the first has turned into
/// the second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetMoment {
    pub areas: [[f32; 4]; 2],
    pub second_area: [f32; 4],
    pub blend: f32,
}

impl SheetMoment {
    /// The whole texture, for materials without a sheet.
    pub const WHOLE: Self = Self {
        areas: [[0.0, 0.0, 1.0, 1.0]; 2],
        second_area: [0.0, 0.0, 1.0, 1.0],
        blend: 0.0,
    };
}

impl Sheet {
    /// Reads the sheet of a VTF; `None` when it has none or it is damaged. `read` gives
    /// part of the file, as for [`vtf::load`].
    pub fn load(read: impl Fn(u64, u64) -> Option<Vec<u8>>) -> Option<Self> {
        Self::parse(&vtf::sheet_data(read)?)
    }

    fn parse(data: &[u8]) -> Option<Self> {
        /// More sequences than any sheet has.
        const MOST: usize = 4096;
        let mut at = 0;
        let word = |at: &mut usize| {
            let bytes = data.get(*at..*at + 4)?;
            *at += 4;
            Some([bytes[0], bytes[1], bytes[2], bytes[3]])
        };
        let version = u32::from_le_bytes(word(&mut at)?);
        let count = u32::from_le_bytes(word(&mut at)?) as usize;
        if version > 1 || count > MOST {
            return None;
        }
        let images = if version == 0 { 1 } else { IMAGES };
        let mut sequences = Vec::new();
        for _ in 0..count {
            let number = u32::from_le_bytes(word(&mut at)?) as usize;
            let clamps = u32::from_le_bytes(word(&mut at)?) != 0;
            let frame_count = u32::from_le_bytes(word(&mut at)?) as usize;
            let duration = f32::from_le_bytes(word(&mut at)?);
            if number >= MOST || frame_count > data.len() / IMAGE_BYTES {
                return None;
            }
            let mut frames = Vec::with_capacity(frame_count);
            for _ in 0..frame_count {
                let duration = f32::from_le_bytes(word(&mut at)?);
                let mut areas = [[0.0; 4]; IMAGES];
                for area in areas.iter_mut().take(images) {
                    for edge in area.iter_mut() {
                        *edge = f32::from_le_bytes(word(&mut at)?);
                    }
                }
                frames.push(SheetFrame {
                    duration,
                    area: areas[0],
                    second_area: if images > 1 { areas[1] } else { areas[0] },
                });
            }
            if sequences.len() <= number {
                sequences.resize(number + 1, Sequence::default());
            }
            sequences[number] = Sequence {
                clamps,
                duration,
                frames,
            };
        }
        Some(Self { sequences })
    }

    /// Sequence `number`, or the first when the sheet does not have it.
    pub fn sequence(&self, number: usize) -> Option<&Sequence> {
        self.sequences
            .get(number)
            .filter(|sequence| !sequence.frames.is_empty())
            .or_else(|| self.sequences.iter().find(|sequence| !sequence.frames.is_empty()))
    }
}

impl Sequence {
    /// The frames showing `time` after the start of the animation, in the sequence's own
    /// time. An animation that does not clamp starts over.
    pub fn at(&self, time: f32) -> SheetMoment {
        let Some(last) = self.frames.len().checked_sub(1) else {
            return SheetMoment::WHOLE;
        };
        let total: f32 = self.frames.iter().map(|frame| frame.duration).sum();
        let mut left = if last == 0 || total <= 0.0 || !time.is_finite() {
            0.0
        } else if self.clamps {
            time.clamp(0.0, total)
        } else {
            time.rem_euclid(total)
        };
        let mut index = 0;
        while index < last && left >= self.frames[index].duration {
            left -= self.frames[index].duration;
            index += 1;
        }
        let next = match index {
            _ if index < last => index + 1,
            _ if self.clamps => last,
            _ => 0,
        };
        let duration = self.frames[index].duration;
        SheetMoment {
            areas: [self.frames[index].area, self.frames[next].area],
            second_area: self.frames[index].second_area,
            blend: if duration > 0.0 { (left / duration).clamp(0.0, 1.0) } else { 0.0 },
        }
    }
}
