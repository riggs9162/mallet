//! The `func_smokevolume` brush entities of a map, read the way the Source SDK's
//! `CFuncSmokeVolume` reads its keys when it spawns, for a preview of the smoke that
//! `C_FuncSmokeVolume` fills them with on the client.

use crate::{Entity, Vmf};

/// The `Emissive` spawn flag: the smoke adds the light around it to its colour instead
/// of being darkened by it.
pub const SF_EMISSIVE: i64 = 1;

/// One `func_smokevolume`, with its keys as the client receives them.
#[derive(Clone, Debug, PartialEq)]
pub struct SmokeVolume {
    /// The entity's id, by which the brushes it is made of are found.
    pub entity: u32,
    /// `Color1` and `Color2`: each particle takes a colour at random between the two.
    pub color1: [u8; 3],
    pub color2: [u8; 3],
    /// `Material`, as a path such as `particle/particle_smokegrenade`.
    pub material: String,
    /// `ParticleDrawWidth`: how wide each particle is drawn.
    pub draw_width: f64,
    /// `ParticleSpacingDistance`: how far apart the particles sit in their grid.
    pub spacing: f64,
    /// `DensityRampSpeed`: how quickly, in density a second, the smoke follows a change
    /// of its density.
    pub density_ramp_speed: f64,
    /// `RotationSpeed`: how quickly, in degrees a second, particles turn at most.
    pub rotation_speed: f64,
    /// `MovementSpeed`: how quickly, in units a second, particles drift between their
    /// places in the grid.
    pub movement_speed: f64,
    /// `Density`: the opacity of the whole volume, from 0 to 1.
    pub density: f64,
    /// `spawnflags`.
    pub flags: i64,
}

impl SmokeVolume {
    /// Reads every `func_smokevolume` in the map that has brushes.
    pub fn read_all(vmf: &Vmf) -> Vec<Self> {
        vmf.entities()
            .filter(|entity| entity.classname().eq_ignore_ascii_case("func_smokevolume"))
            .filter(|entity| entity.solids().next().is_some())
            .filter_map(Self::read)
            .collect()
    }

    /// Reads one smoke volume's keys; `None` for an entity without an id.
    pub fn read(entity: &Entity) -> Option<Self> {
        let number = |key: &str| {
            entity
                .get(key)
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite())
        };
        let material = entity
            .get("Material")
            .map(|path| {
                let path = path.trim().replace('\\', "/").to_ascii_lowercase();
                let path = path.strip_prefix("materials/").unwrap_or(&path);
                path.strip_suffix(".vmt").unwrap_or(path).to_owned()
            })
            .unwrap_or_default();
        Some(Self {
            entity: entity.id()?,
            color1: color(entity.get("Color1")),
            color2: color(entity.get("Color2")),
            material,
            draw_width: number("ParticleDrawWidth").unwrap_or(0.0),
            spacing: number("ParticleSpacingDistance").unwrap_or(0.0),
            density_ramp_speed: number("DensityRampSpeed").unwrap_or(0.0),
            rotation_speed: number("RotationSpeed").unwrap_or(0.0),
            movement_speed: number("MovementSpeed").unwrap_or(0.0),
            density: number("Density").unwrap_or(1.0),
            flags: number("spawnflags").unwrap_or(0.0) as i64,
        })
    }

    /// Whether the Emissive flag is set.
    pub fn emissive(&self) -> bool {
        self.flags & SF_EMISSIVE != 0
    }

    /// Whether everything but the density matches `other`, so a change between the two
    /// only ramps the density, as it does in the game, rather than filling the volume
    /// anew.
    pub fn same_but_density(&self, other: &Self) -> bool {
        Self {
            density: other.density,
            density_ramp_speed: other.density_ramp_speed,
            ..self.clone()
        } == *other
    }
}

/// A colour key as `UTIL_StringToColor32` reads it: up to three numbers, missing ones 0.
fn color(value: Option<&str>) -> [u8; 3] {
    let mut parts = value
        .unwrap_or_default()
        .split_whitespace()
        .map(|part| part.parse::<f64>().unwrap_or(0.0));
    std::array::from_fn(|_| parts.next().unwrap_or(0.0).clamp(0.0, 255.0) as u8)
}
