//! The random numbers and the noise particle systems are run with.
//!
//! As in the game's particle library, random numbers come from a fixed table that is read
//! at an offset, so the same system with the same seed always runs the same way. The
//! noise fades between random values on a grid, as `NoiseSIMD` of the Source SDK does.
//! The numbers themselves are Mallet's own: two runs in the game do not look alike either.

use std::sync::OnceLock;

use glam::Vec3;

/// How many numbers the table has; a power of two.
const TABLE: usize = 4096;
/// The side of the grid the noise repeats after; a power of two.
const LATTICE: usize = 256;
/// The steps the noise divides a grid cell into, as the game's does.
const NOISE_STEPS: f32 = 256.0;
/// What the game's noise adds to a coordinate to read the cell and the step in it from
/// the low bits of the sum.
const NOISE_BIAS: f32 = 32768.0;
/// The bits of a number below its exponent.
const MANTISSA: u32 = 0x007f_ffff;

struct Tables {
    random: Vec<f32>,
    orders: [[u8; LATTICE]; 3],
    values: [f32; LATTICE],
}

static TABLES: OnceLock<Tables> = OnceLock::new();

fn tables() -> &'static Tables {
    TABLES.get_or_init(Tables::new)
}

/// The next number of a SplitMix64 sequence.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

impl Tables {
    fn new() -> Self {
        let mut state = 0x4D61_6C6C_6574;
        let random = (0..TABLE).map(|_| (next(&mut state) >> 40) as f32 / (1u64 << 24) as f32).collect();
        let mut shuffled = || {
            let mut order: [u8; LATTICE] = std::array::from_fn(|index| index as u8);
            for index in (1..LATTICE).rev() {
                order.swap(index, (next(&mut state) % (index as u64 + 1)) as usize);
            }
            order
        };
        let orders = [shuffled(), shuffled(), shuffled()];
        let values = shuffled().map(|value| f32::from(value) / 255.0);
        Self { random, orders, values }
    }

    fn lattice(&self, x: u32, y: u32, z: u32) -> f32 {
        let wrap = |value: u32| (value & 0xff) as usize;
        let [first, second, third] = &self.orders;
        let at = u32::from(first[wrap(x)]);
        let at = u32::from(second[wrap(y.wrapping_add(at))]);
        self.values[usize::from(third[wrap(z.wrapping_add(at))])]
    }
}

/// Number `index` of the table, from 0 up to but not including 1.
pub(crate) fn random(index: i32) -> f32 {
    tables().random[index as u32 as usize & (TABLE - 1)]
}

/// Smooth noise at a point, from -1 to 1. As in the game, the grid is finer below 0 and
/// coarser from 32768 on.
pub(crate) fn noise(point: Vec3) -> f32 {
    let tables = tables();
    let split = |value: f32| {
        let steps = (NOISE_BIAS + value).to_bits() & MANTISSA;
        ((steps >> 8) & 0xff, (steps & 0xff) as f32 / NOISE_STEPS)
    };
    let ((x, across), (y, along), (z, up)) = (split(point.x), split(point.y), split(point.z));
    let mix = |a: f32, b: f32, share: f32| a + (b - a) * share;
    let edge = |y: u32, z: u32| mix(tables.lattice(x, y, z), tables.lattice(x + 1, y, z), across);
    let side = |z: u32| mix(edge(y, z), edge(y + 1, z), along);
    (mix(side(z), side(z + 1), up) - 0.5) * 2.0
}

/// Replaces the tables, so that a run can be compared number by number with another
/// implementation. Only takes effect before the first number is drawn.
#[cfg(feature = "reference")]
pub fn use_tables(random: Vec<f32>, orders: [[u8; LATTICE]; 3], values: [f32; LATTICE]) {
    assert_eq!(random.len(), TABLE);
    assert!(TABLES.set(Tables { random, orders, values }).is_ok(), "numbers were drawn already");
}
