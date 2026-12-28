//! The size `prop_scalable` entities have once the map has started. Nothing in the entity
//! itself says it: the game makes them full size, and `SetScaleX`, `SetScaleY` and
//! `SetScaleZ` inputs, which maps send from a `logic_auto`, change it from then on.

use std::collections::HashMap;

use glam::DVec3;

use crate::io::TargetPattern;
use crate::{Entity, Vmf};

/// The class of the props these inputs scale.
pub const SCALABLE_CLASS: &str = "prop_scalable";
/// The class that fires outputs as the map starts.
const AUTO_CLASS: &str = "logic_auto";
/// The latest an output may come after the map starts, in seconds, to count as part of
/// its start and not as something that is meant to be seen.
const LATEST_START: f64 = 1.0;

/// The scale of each `prop_scalable` that a `logic_auto` scales as the map starts, by the
/// entity's id: along the world's axes, not the model's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpawnScales(HashMap<u32, DVec3>);

impl SpawnScales {
    /// Reads the scales of a map. One without such props costs a look at the classes.
    pub fn read(vmf: &Vmf) -> Self {
        let is = |entity: &Entity, class: &str| entity.classname().eq_ignore_ascii_case(class);
        let props: Vec<(u32, &Entity)> = vmf
            .entities()
            .filter(|entity| is(entity, SCALABLE_CLASS))
            .filter_map(|entity| Some((entity.id()?, entity)))
            .collect();
        if props.is_empty() {
            return Self::default();
        }
        let mut inputs: Vec<(f64, usize, f64, TargetPattern)> = Vec::new();
        for auto in vmf.entities().filter(|entity| is(entity, AUTO_CLASS)) {
            if auto.get("globalstate").is_some_and(|state| !state.trim().is_empty()) {
                continue;
            }
            for output in auto.connections() {
                let starts = ["OnMapSpawn", "OnNewGame"].iter().any(|name| output.output.eq_ignore_ascii_case(name));
                let axis = ["SetScaleX", "SetScaleY", "SetScaleZ"]
                    .iter()
                    .position(|name| output.input.eq_ignore_ascii_case(name));
                let scale = output.parameter.split_whitespace().next().and_then(|scale| scale.parse::<f64>().ok());
                if let (true, Some(axis), Some(scale)) = (starts && output.delay <= LATEST_START, axis, scale) {
                    if scale.is_finite() && scale > 0.0 {
                        inputs.push((output.delay, axis, scale, TargetPattern::new(&output.target)));
                    }
                }
            }
        }
        inputs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut scales = HashMap::new();
        for (_, axis, scale, target) in &inputs {
            for (id, _) in props.iter().filter(|(_, prop)| target.matches_name(prop)) {
                scales.entry(*id).or_insert(DVec3::ONE)[*axis] = *scale;
            }
        }
        Self(scales)
    }

    /// Whether an edit that touched `entities` left the scales as they are. Only such props
    /// and the `logic_auto` entities can change them, so other edits of a map that scales
    /// none are not looked at any further.
    pub fn unchanged(&self, vmf: &Vmf, entities: impl IntoIterator<Item = u32>) -> bool {
        let matters = |id: u32| {
            vmf.entity_by_id(id).is_some_and(|entity| {
                [SCALABLE_CLASS, AUTO_CLASS].iter().any(|class| entity.classname().eq_ignore_ascii_case(class))
            })
        };
        (self.0.is_empty() && !entities.into_iter().any(matters)) || Self::read(vmf) == *self
    }

    /// The scale of an entity: 1 along every axis for all that nothing scales.
    pub fn of(&self, entity: &Entity) -> DVec3 {
        if self.0.is_empty() {
            return DVec3::ONE;
        }
        entity.id().and_then(|id| self.0.get(&id)).copied().unwrap_or(DVec3::ONE)
    }
}
