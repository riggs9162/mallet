//! The pose the game draws a studio model in: the bones of the first frame of the
//! sequence it plays, read straight from the `.mdl` (and its `.ani`, when the model keeps
//! its animations there) the way the engine's bone setup reads them.
//!
//! The vertices of a model's `.vvd` lie in its reference pose. The game moves each one by
//! the bones it is weighted to: from the reference pose into the bone's own space
//! (`poseToBone`), then out again by where the animation puts the bone. A model whose
//! first frame differs from its reference pose, such as a gate modelled open that idles
//! closed, only looks right once its vertices are moved this way.

/// A bone's transform as three rows of a 3×4 matrix, the last column its translation.
pub type Matrix = [[f32; 4]; 3];

/// Where a model's header keeps the counts and offsets the pose needs.
const BONE_COUNT: usize = 156;
const LOCAL_ANIMATION_COUNT: usize = 180;
const LOCAL_SEQUENCE_COUNT: usize = 188;
const ANIMATION_BLOCK_NAME: usize = 348;
const ANIMATION_BLOCK_COUNT: usize = 352;

/// The sizes of a bone, a sequence and an animation description record.
const BONE_SIZE: usize = 216;
const SEQUENCE_SIZE: usize = 212;
const ANIMATION_SIZE: usize = 100;

/// The animation and sequence flag of an animation added on top of another.
const DELTA: i32 = 0x4;
/// The animation flag of one with no data, which leaves every bone in its base pose.
const ALL_ZEROS: i32 = 0x20;

/// The per-bone flags of an animation: which kind of rotation and position it stores.
const RAW_POSITION: u8 = 0x1;
const RAW_ROTATION: u8 = 0x2;
const ANIMATED_POSITION: u8 = 0x4;
const ANIMATED_ROTATION: u8 = 0x8;
const BONE_DELTA: u8 = 0x10;
const RAW_ROTATION_64: u8 = 0x20;

/// Little-endian reads from a file that give `None` past its end.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn get<const N: usize>(self, at: usize) -> Option<[u8; N]> {
        self.0.get(at..at.checked_add(N)?)?.try_into().ok()
    }

    fn u8(self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }

    fn u16(self, at: usize) -> Option<u16> {
        self.get(at).map(u16::from_le_bytes)
    }

    fn i16(self, at: usize) -> Option<i16> {
        self.get(at).map(i16::from_le_bytes)
    }

    fn i32(self, at: usize) -> Option<i32> {
        self.get(at).map(i32::from_le_bytes)
    }

    fn u64(self, at: usize) -> Option<u64> {
        self.get(at).map(u64::from_le_bytes)
    }

    fn f32(self, at: usize) -> Option<f32> {
        self.get(at).map(f32::from_le_bytes)
    }

    fn vector(self, at: usize) -> Option<[f32; 3]> {
        Some([self.f32(at)?, self.f32(at + 4)?, self.f32(at + 8)?])
    }

    /// The zero-terminated text at an offset.
    fn text(self, at: usize) -> Option<&'a str> {
        let rest = self.0.get(at..)?;
        let end = rest.iter().position(|byte| *byte == 0)?;
        std::str::from_utf8(&rest[..end]).ok()
    }

    /// An offset stored at `at`, added to the record start `base`.
    fn offset(self, base: usize, at: usize) -> Option<usize> {
        base.checked_add_signed(self.i32(base + at)? as isize)
    }
}

/// One bone of a model: its parent, its base pose and how its animation values scale.
struct Bone {
    parent: Option<usize>,
    position: [f32; 3],
    rotation: [f32; 4],
    euler: [f32; 3],
    position_scale: [f32; 3],
    rotation_scale: [f32; 3],
    pose_to_bone: Matrix,
}

fn read_bones(mdl: Bytes) -> Option<Vec<Bone>> {
    let count = mdl.i32(BONE_COUNT)?;
    let start = mdl.i32(BONE_COUNT + 4)?;
    if !(1..=256).contains(&count) || start <= 0 {
        return None;
    }
    (0..count as usize)
        .map(|index| {
            let at = start as usize + index * BONE_SIZE;
            let parent = mdl.i32(at + 4)?;
            let mut pose_to_bone = [[0.0; 4]; 3];
            for (row, values) in pose_to_bone.iter_mut().enumerate() {
                for (column, value) in values.iter_mut().enumerate() {
                    *value = mdl.f32(at + 96 + (row * 4 + column) * 4)?;
                }
            }
            Some(Bone {
                parent: usize::try_from(parent).ok().filter(|parent| *parent < index),
                position: mdl.vector(at + 32)?,
                rotation: [
                    mdl.f32(at + 44)?,
                    mdl.f32(at + 48)?,
                    mdl.f32(at + 52)?,
                    mdl.f32(at + 56)?,
                ],
                euler: mdl.vector(at + 60)?,
                position_scale: mdl.vector(at + 72)?,
                rotation_scale: mdl.vector(at + 84)?,
                pose_to_bone,
            })
        })
        .collect()
}

/// The sequence the game starts a model on: the one `name` names, by its label or else by
/// its activity, as the game's `LookupSequence` finds it, or else by its number, as an
/// entity's `sequence` key gives it; the first when there is no name or no sequence
/// answers to it. Returns the sequence record's offset.
fn find_sequence(mdl: Bytes, name: Option<&str>) -> Option<usize> {
    let count = mdl.i32(LOCAL_SEQUENCE_COUNT)?;
    let start = mdl.i32(LOCAL_SEQUENCE_COUNT + 4)?;
    if count <= 0 || start <= 0 {
        return None;
    }
    let records = || (0..count as usize).map(|index| start as usize + index * SEQUENCE_SIZE);
    let named = |at: usize, field: usize, name: &str| {
        mdl.offset(at, field)
            .and_then(|text| mdl.text(text))
            .is_some_and(|text| text.eq_ignore_ascii_case(name))
    };
    let name = name.map(str::trim).filter(|name| !name.is_empty());
    let chosen = name.and_then(|name| {
        records()
            .find(|at| named(*at, 4, name))
            .or_else(|| records().find(|at| named(*at, 8, name)))
    });
    let numbered = || {
        let index = name?.parse::<usize>().ok()?;
        records().nth(index)
    };
    chosen.or_else(numbered).or_else(|| records().next())
}

/// The data of one frame of an animation: the offset of its first bone record in the
/// bytes it returns, which are the model's own or its `.ani` file's, and the frame's
/// number within that data. A long animation is stored in sections, as the engine's
/// `mstudioanimdesc_t::pAnim` reads them, with its last frame in a section of its own.
fn frame_data<'a>(
    mdl: Bytes<'a>,
    description: usize,
    frame: usize,
    animation_file: &dyn Fn(&str) -> Option<Vec<u8>>,
    storage: &'a mut Option<Vec<u8>>,
) -> Option<(Bytes<'a>, usize, usize)> {
    let section_frames = mdl.i32(description + 84)?;
    let frames = mdl.i32(description + 16)?.max(1) as usize;
    let (block, index, frame) = if section_frames > 0 {
        let section_frames = section_frames as usize;
        let (section, frame) = if frames > section_frames && frame == frames - 1 {
            (frames / section_frames + 1, 0)
        } else {
            (frame / section_frames, frame % section_frames)
        };
        let sections = mdl.offset(description, 80)? + section * 8;
        (mdl.i32(sections)?, mdl.i32(sections + 4)?, frame)
    } else {
        (mdl.i32(description + 52)?, mdl.i32(description + 56)?, frame)
    };
    match block {
        0 => Some((mdl, description.checked_add_signed(index as isize)?, frame)),
        block if block > 0 && block < mdl.i32(ANIMATION_BLOCK_COUNT)? => {
            let name = mdl.text(mdl.i32(ANIMATION_BLOCK_NAME)? as usize)?;
            let record = mdl.i32(ANIMATION_BLOCK_COUNT + 4)? as usize + block as usize * 8;
            let start = mdl.i32(record)?;
            *storage = Some(animation_file(name)?);
            let data = Bytes(storage.as_deref()?);
            Some((data, (start as usize).checked_add_signed(index as isize)?, frame))
        }
        _ => None,
    }
}

/// Reads one channel of a compressed animation value stream at a frame, as the engine's
/// `ExtractAnimValue` does: runs of `total` frames, each storing `valid` values and
/// repeating the last for the rest.
fn animation_value(data: Bytes, start: usize, frame: usize, scale: f32) -> Option<f32> {
    let mut at = start;
    let mut frame = frame;
    loop {
        let valid = data.u8(at)? as usize;
        let total = data.u8(at + 1)? as usize;
        if total == 0 {
            return Some(0.0);
        }
        if frame < total {
            let slot = if frame < valid { frame + 1 } else { valid };
            return Some(f32::from(data.i16(at + slot * 2)?) * scale);
        }
        frame -= total;
        at += (valid + 1) * 2;
    }
}

/// The three channels of an animated rotation or position at a frame; a channel the
/// model leaves out reads as zero.
fn animation_values(data: Bytes, pointers: usize, frame: usize, scale: [f32; 3]) -> Option<[f32; 3]> {
    let mut values = [0.0; 3];
    for (channel, value) in values.iter_mut().enumerate() {
        let offset = data.i16(pointers + channel * 2)?;
        if offset > 0 {
            *value = animation_value(data, pointers + offset as usize, frame, scale[channel])?;
        }
    }
    Some(values)
}

/// A rotation packed into 48 bits: 16 for X and Y, 15 for Z and the sign of W.
fn quaternion48(data: Bytes, at: usize) -> Option<[f32; 4]> {
    let x = (f32::from(data.u16(at)?) - 32768.0) / 32768.0;
    let y = (f32::from(data.u16(at + 2)?) - 32768.0) / 32768.0;
    let packed = data.u16(at + 4)?;
    let z = (f32::from(packed & 0x7fff) - 16384.0) / 16384.0;
    Some(with_w(x, y, z, packed >> 15 != 0))
}

/// A rotation packed into 64 bits: 21 for each of X, Y and Z and the sign of W.
fn quaternion64(data: Bytes, at: usize) -> Option<[f32; 4]> {
    let packed = data.u64(at)?;
    let part = |shift: u32| (((packed >> shift) & 0x1f_ffff) as f64 - 1_048_576.0) / 1_048_576.5;
    Some(with_w(
        part(0) as f32,
        part(21) as f32,
        part(42) as f32,
        packed >> 63 != 0,
    ))
}

fn with_w(x: f32, y: f32, z: f32, negative: bool) -> [f32; 4] {
    let w = (1.0 - x * x - y * y - z * z).max(0.0).sqrt();
    [x, y, z, if negative { -w } else { w }]
}

/// A half-precision float.
fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        31 => 65504.0,
        _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// A position packed into three half-precision floats.
fn vector48(data: Bytes, at: usize) -> Option<[f32; 3]> {
    Some([half(data.u16(at)?), half(data.u16(at + 2)?), half(data.u16(at + 4)?)])
}

/// The rotation Euler angles (roll about X, pitch about Y, yaw about Z) make, as the
/// engine's `AngleQuaternion` builds it.
fn euler_quaternion(angles: [f32; 3]) -> [f32; 4] {
    let (sr, cr) = (angles[0] * 0.5).sin_cos();
    let (sp, cp) = (angles[1] * 0.5).sin_cos();
    let (sy, cy) = (angles[2] * 0.5).sin_cos();
    [
        sr * cp * cy - cr * sp * sy,
        cr * sp * cy + sr * cp * sy,
        cr * cp * sy - sr * sp * cy,
        cr * cp * cy + sr * sp * sy,
    ]
}

/// A bone's rotation and position in one frame of an animation, from its record at
/// `at`, as the engine's `CalcBoneQuaternion` and `CalcBonePosition` work them out.
fn animated_bone(data: Bytes, at: usize, bone: &Bone, frame: usize) -> Option<([f32; 4], [f32; 3])> {
    let flags = data.u8(at + 1)?;
    let delta = flags & BONE_DELTA != 0;
    let values = at + 4;
    let (rotation, rotation_size) = if flags & RAW_ROTATION != 0 {
        (quaternion48(data, values)?, 6)
    } else if flags & RAW_ROTATION_64 != 0 {
        (quaternion64(data, values)?, 8)
    } else if flags & ANIMATED_ROTATION != 0 {
        let mut angles = animation_values(data, values, frame, bone.rotation_scale)?;
        if !delta {
            for (angle, base) in angles.iter_mut().zip(bone.euler) {
                *angle += base;
            }
        }
        (euler_quaternion(angles), 6)
    } else if delta {
        ([0.0, 0.0, 0.0, 1.0], 0)
    } else {
        (bone.rotation, 0)
    };
    let positions = values + rotation_size;
    let position = if flags & RAW_POSITION != 0 {
        vector48(data, positions)?
    } else if flags & ANIMATED_POSITION != 0 {
        let mut position = animation_values(data, positions, frame, bone.position_scale)?;
        if !delta {
            for (value, base) in position.iter_mut().zip(bone.position) {
                *value += base;
            }
        }
        position
    } else if delta {
        [0.0; 3]
    } else {
        bone.position
    };
    Some((rotation, position))
}

/// A rotation and translation as a matrix, as the engine's `QuaternionMatrix` builds it.
fn bone_matrix([x, y, z, w]: [f32; 4], position: [f32; 3]) -> Matrix {
    let length = (x * x + y * y + z * z + w * w).sqrt();
    let [x, y, z, w] = if length > 0.0 {
        [x / length, y / length, z / length, w / length]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
            position[0],
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
            position[1],
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
            position[2],
        ],
    ]
}

/// `a` after `b`: the matrix that applies `b` and then `a`.
pub fn concatenate(a: &Matrix, b: &Matrix) -> Matrix {
    let mut out = [[0.0; 4]; 3];
    for row in 0..3 {
        for column in 0..4 {
            out[row][column] = (0..3).map(|k| a[row][k] * b[k][column]).sum::<f32>();
        }
        out[row][3] += a[row][3];
    }
    out
}

/// Moves a point by a matrix.
pub fn transform_point(matrix: &Matrix, point: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|row| (0..3).map(|k| matrix[row][k] * point[k]).sum::<f32>() + matrix[row][3])
}

/// Turns a direction by a matrix, leaving its translation out.
pub fn transform_direction(matrix: &Matrix, direction: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|row| (0..3).map(|k| matrix[row][k] * direction[k]).sum::<f32>())
}

/// A frame of the sequence a model is posed in.
#[derive(Debug, Clone, PartialEq)]
pub struct Pose {
    /// The sequence's name.
    pub sequence: String,
    /// The matrix of each bone that moves a vertex from the model's reference pose to
    /// where the frame puts it: the bone's place in that frame after its `poseToBone`.
    pub matrices: Vec<Matrix>,
}

/// A frame of a model's sequence, as a [`Pose`]. `sequence` names the sequence by its
/// label, its activity or its number, as a dynamic prop's `DefaultAnim` or any animated
/// entity's `sequence` key does; without it the game plays the first. `cycle` is how far
/// through the sequence the frame is, from 0 at its first frame to 1 at its last, as the
/// entity's `cycle` key gives it.
///
/// `animation_file` reads a file of the game, for models that keep their animations in an
/// `.ani` file. `None` when the model has no sequence, its sequence is added on top of
/// another, or its data cannot be read; the model is then drawn in its reference pose.
pub fn sequence_pose(
    mdl: &[u8],
    sequence: Option<&str>,
    cycle: f32,
    animation_file: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Option<Pose> {
    let mdl = Bytes(mdl);
    let bones = read_bones(mdl)?;
    let sequence = find_sequence(mdl, sequence)?;
    let name = mdl.text(mdl.offset(sequence, 4)?)?.to_owned();
    if mdl.i32(sequence + 12)? & DELTA != 0 {
        return None;
    }
    let animation = mdl.i16(mdl.offset(sequence, 60)?)?;
    let animation_count = mdl.i32(LOCAL_ANIMATION_COUNT)?;
    if animation < 0 || i32::from(animation) >= animation_count {
        return None;
    }
    let description = mdl.i32(LOCAL_ANIMATION_COUNT + 4)? as usize + animation as usize * ANIMATION_SIZE;
    let flags = mdl.i32(description + 12)?;
    if flags & DELTA != 0 {
        return None;
    }
    let weights = mdl.offset(sequence, 156)?;
    let weight = |bone: usize| mdl.f32(weights + bone * 4).unwrap_or(1.0);

    let mut pose: Vec<([f32; 4], [f32; 3])> = bones.iter().map(|bone| (bone.rotation, bone.position)).collect();
    if flags & ALL_ZEROS == 0 {
        let mut storage = None;
        let frames = mdl.i32(description + 16)?.max(1) as usize;
        let frame = (cycle.clamp(0.0, 1.0) * (frames - 1) as f32).round() as usize;
        let (data, mut at, frame) = frame_data(mdl, description, frame, animation_file, &mut storage)?;
        for _ in 0..=bones.len() {
            let bone = data.u8(at)? as usize;
            if let Some(info) = bones.get(bone).filter(|_| weight(bone) > 0.0) {
                pose[bone] = animated_bone(data, at, info, frame)?;
            }
            let next = data.u16(at + 2)?;
            if next == 0 {
                break;
            }
            at += next as usize;
        }
    }

    let mut to_model: Vec<Matrix> = Vec::with_capacity(bones.len());
    for (bone, (rotation, position)) in bones.iter().zip(&pose) {
        let local = bone_matrix(*rotation, *position);
        let placed = match bone.parent {
            Some(parent) => concatenate(&to_model[parent], &local),
            None => local,
        };
        to_model.push(placed);
    }
    let matrices: Vec<Matrix> = to_model
        .iter()
        .zip(&bones)
        .map(|(placed, bone)| concatenate(placed, &bone.pose_to_bone))
        .collect();
    matrices
        .iter()
        .flatten()
        .flatten()
        .all(|value| value.is_finite())
        .then_some(Pose {
            sequence: name,
            matrices,
        })
}

/// Whether a pose moves no vertex: every bone's matrix is the identity, give or take
/// rounding.
pub fn is_reference_pose(matrices: &[Matrix]) -> bool {
    matrices.iter().all(|matrix| {
        matrix.iter().enumerate().all(|(row, values)| {
            values.iter().enumerate().all(|(column, value)| {
                let expected = if row == column { 1.0 } else { 0.0 };
                (value - expected).abs() < if column == 3 { 0.01 } else { 0.0001 }
            })
        })
    })
}

/// The header of a model with its local animations left out, for a parser that cannot
/// read animations kept in an `.ani` file. The pose is read from the full file all the
/// same.
pub fn without_local_animations(mdl: &[u8]) -> Vec<u8> {
    let mut data = mdl.to_vec();
    if let Some(count) = data.get_mut(LOCAL_ANIMATION_COUNT..LOCAL_ANIMATION_COUNT + 4) {
        count.copy_from_slice(&0_i32.to_le_bytes());
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_values_repeat_the_last_valid_one_and_skip_whole_runs() {
        let mut data = Vec::new();
        data.extend_from_slice(&[2, 3]);
        data.extend_from_slice(&10_i16.to_le_bytes());
        data.extend_from_slice(&(-20_i16).to_le_bytes());
        data.extend_from_slice(&[1, 2]);
        data.extend_from_slice(&7_i16.to_le_bytes());
        let data = Bytes(&data);
        assert_eq!(animation_value(data, 0, 0, 0.5), Some(5.0));
        assert_eq!(animation_value(data, 0, 1, 0.5), Some(-10.0));
        assert_eq!(animation_value(data, 0, 2, 0.5), Some(-10.0));
        assert_eq!(animation_value(data, 0, 3, 1.0), Some(7.0));
        assert_eq!(animation_value(data, 0, 4, 1.0), Some(7.0));
    }

    #[test]
    fn packed_rotations_and_halves_decode() {
        let identity48 = [0x00, 0x80, 0x00, 0x80, 0x00, 0x40];
        assert_eq!(quaternion48(Bytes(&identity48), 0), Some([0.0, 0.0, 0.0, 1.0]));
        assert_eq!(half(0x3c00), 1.0);
        assert_eq!(half(0xc000), -2.0);
        assert_eq!(half(0x3800), 0.5);
    }

    #[test]
    fn euler_angles_turn_like_the_engine() {
        let quarter = euler_quaternion([0.0, 0.0, std::f32::consts::FRAC_PI_2]);
        let turned = transform_point(&bone_matrix(quarter, [0.0; 3]), [1.0, 0.0, 0.0]);
        assert!((turned[0]).abs() < 1e-6 && (turned[1] - 1.0).abs() < 1e-6);
    }

    /// Reads the first frame of a real model, named by `MALLET_POSE_MODEL` as a path to
    /// its `.mdl`; skipped when the variable is not set.
    #[test]
    fn a_real_model_has_a_first_frame() {
        let Ok(path) = std::env::var("MALLET_POSE_MODEL") else {
            return;
        };
        let data = std::fs::read(&path).expect("model file");
        let pose = sequence_pose(&data, None, 0.0, &|_| None).expect("pose");
        assert!(!pose.matrices.is_empty());
        println!(
            "{path}: sequence {}, {} bones, reference pose: {}",
            pose.sequence,
            pose.matrices.len(),
            is_reference_pose(&pose.matrices)
        );
    }
}
