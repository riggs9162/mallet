//! The `info_particle_system` entities of a map, read the way the Source SDK's
//! `CParticleSystem` reads its keys, with the entities that serve as control points and
//! the turning brushes they hang on, for a preview of the effects.

use std::collections::HashMap;

use glam::{DQuat, DVec3};

use crate::sound::instanced_id;
use crate::{Entity, Vmf};

/// The class of the entities that play a particle system.
pub const PARTICLE_CLASS: &str = "info_particle_system";
/// How many control points beside itself an `info_particle_system` can name.
pub const NAMED_POINTS: usize = 63;
/// How many of them can have a parent (`cpoint1_parent` to `cpoint7_parent`).
const POINT_PARENTS: usize = 7;
/// The most entities a chain of parents is followed through, against ones in a circle.
const MOST_PARENTS: usize = 32;

/// Spawn flags of `func_rotating`.
const START_ON: i64 = 1;
const BACKWARDS: i64 = 2;
const Z_AXIS: i64 = 4;
const X_AXIS: i64 = 8;
/// The degrees a second a `func_rotating` without a `maxspeed` turns.
const DEFAULT_SPEED: f64 = 100.0;

/// A `func_rotating` that turns from the start of the map and carries something along.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spin {
    pub center: DVec3,
    pub axis: DVec3,
    /// In radians a second.
    pub speed: f64,
}

impl Spin {
    /// Reads a `func_rotating` that is turning when the map starts.
    fn read(entity: &Entity) -> Option<Self> {
        if !entity.classname().eq_ignore_ascii_case("func_rotating") {
            return None;
        }
        let flags = number(entity, "spawnflags").unwrap_or(0.0) as i64;
        if flags & START_ON == 0 {
            return None;
        }
        let axis = if flags & Z_AXIS != 0 {
            DVec3::X
        } else if flags & X_AXIS != 0 {
            DVec3::Y
        } else {
            DVec3::Z
        };
        let speed = number(entity, "maxspeed").filter(|speed| *speed != 0.0).map_or(DEFAULT_SPEED, f64::abs);
        let direction = if flags & BACKWARDS != 0 { -1.0 } else { 1.0 };
        Some(Self {
            center: vector(entity, "origin")?,
            axis,
            speed: (speed * direction).to_radians(),
        })
    }
}

/// Where an entity is, at rest and as its parents turn.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Anchor {
    pub origin: DVec3,
    /// Pitch, yaw and roll in degrees.
    pub angles: DVec3,
    /// The turning brushes it hangs on, its own parent first.
    pub spins: Vec<Spin>,
}

impl Anchor {
    /// Reads where an entity is. `named` finds its parents.
    fn read(entity: &Entity, named: &Names<'_>) -> Self {
        let mut spins = Vec::new();
        let mut at = entity;
        for _ in 0..MOST_PARENTS {
            let Some(parent) = at.get("parentname").and_then(|name| named.find(name)) else {
                break;
            };
            spins.extend(Spin::read(parent));
            at = parent;
        }
        Self {
            origin: vector(entity, "origin").unwrap_or_default(),
            angles: vector(entity, "angles").unwrap_or_default(),
            spins,
        }
    }

    /// Whether anything turns it.
    pub fn moves(&self) -> bool {
        !self.spins.is_empty()
    }

    /// Where it is `seconds` after the map started, and how far it has turned.
    pub fn at(&self, seconds: f64) -> (DVec3, DQuat) {
        self.spins
            .iter()
            .fold((self.origin, DQuat::IDENTITY), |(origin, turned), spin| {
                let turn = DQuat::from_axis_angle(spin.axis, spin.speed * seconds);
                (spin.center + turn * (origin - spin.center), turn * turned)
            })
    }
}

/// A control point an `info_particle_system` names.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedPoint {
    /// Its number, from 1.
    pub index: usize,
    pub name: String,
    /// Where the entity of that name is; `None` when the map has none.
    pub anchor: Option<Anchor>,
}

/// One `info_particle_system`.
#[derive(Clone, Debug, PartialEq)]
pub struct ParticleEntity {
    /// The entity's id, or for one an instance places, a number of its own.
    pub entity: u32,
    /// The `func_instance` that places it, by entity id; `None` for the map's own.
    pub instance: Option<u32>,
    /// `effect_name`.
    pub effect: String,
    /// `start_active`.
    pub starts_active: bool,
    pub anchor: Anchor,
    pub points: Vec<NamedPoint>,
    /// Which control point others belong to: the point and its parent.
    pub parents: Vec<(usize, usize)>,
}

/// The entities of a map by `targetname`.
struct Names<'a>(HashMap<String, &'a Entity>);

impl<'a> Names<'a> {
    fn of(vmf: &'a Vmf) -> Self {
        let mut names = HashMap::new();
        for entity in vmf.entities() {
            if let Some(name) = entity.get("targetname").filter(|name| !name.is_empty()) {
                names.entry(name.to_ascii_lowercase()).or_insert(entity);
            }
        }
        Self(names)
    }

    /// The first entity of this name. What follows a comma names an attachment, and a
    /// closing `*` matches any ending.
    fn find(&self, name: &str) -> Option<&'a Entity> {
        let name = name.split(',').next().unwrap_or_default().trim().to_ascii_lowercase();
        match name.strip_suffix('*') {
            Some(start) => {
                let matching = self.0.iter().filter(|(name, _)| name.starts_with(start));
                matching.min_by_key(|(name, _)| *name).map(|(_, entity)| *entity)
            }
            None => self.0.get(&name).copied(),
        }
    }
}

impl ParticleEntity {
    /// Reads every `info_particle_system` in the map.
    pub fn read_all(vmf: &Vmf) -> Vec<Self> {
        let is_system = |entity: &&Entity| entity.classname().eq_ignore_ascii_case(PARTICLE_CLASS);
        if !vmf.entities().any(|entity| is_system(&entity)) {
            return Vec::new();
        }
        let names = Names::of(vmf);
        vmf.entities().filter(is_system).filter_map(|entity| Self::read(entity, &names)).collect()
    }

    fn read(entity: &Entity, names: &Names<'_>) -> Option<Self> {
        let points = (1..=NAMED_POINTS)
            .filter_map(|index| {
                let name = entity.get(&format!("cpoint{index}")).filter(|name| !name.trim().is_empty())?;
                Some(NamedPoint {
                    index,
                    name: name.to_owned(),
                    anchor: names.find(name).map(|entity| Anchor::read(entity, names)),
                })
            })
            .collect();
        let parents = (1..=POINT_PARENTS)
            .filter_map(|index| {
                let parent = number(entity, &format!("cpoint{index}_parent"))? as usize;
                (parent > 0 && parent <= NAMED_POINTS).then_some((index, parent))
            })
            .collect();
        Some(Self {
            entity: entity.id()?,
            instance: None,
            effect: entity.get("effect_name").unwrap_or_default().trim().to_owned(),
            starts_active: number(entity, "start_active").is_some_and(|active| active != 0.0),
            anchor: Anchor::read(entity, names),
            points,
            parents,
        })
    }

    /// The same effect as part `part_index` of the `func_instance` with id `owner`
    /// places it.
    pub fn placed_by(self, owner: u32, part_index: usize) -> Self {
        Self {
            entity: instanced_id(owner, part_index, self.entity),
            instance: Some(owner),
            ..self
        }
    }

    /// The entity of the map to select for it: the instance that places it, or itself.
    pub fn owner(&self) -> u32 {
        self.instance.unwrap_or(self.entity)
    }

    /// Whether a turning brush carries it or one of its control points.
    pub fn moves(&self) -> bool {
        let points = self.points.iter().filter_map(|point| point.anchor.as_ref());
        std::iter::once(&self.anchor).chain(points).any(Anchor::moves)
    }
}

fn number(entity: &Entity, key: &str) -> Option<f64> {
    entity
        .get(key)
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite())
}

fn vector(entity: &Entity, key: &str) -> Option<DVec3> {
    let mut parts = entity.get(key)?.split_whitespace().map(|part| part.parse::<f64>().ok());
    let mut next = || parts.next().flatten().filter(|value| value.is_finite());
    Some(DVec3::new(next()?, next()?, next()?))
}
