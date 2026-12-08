//! Merge Brushes from the editor: the selected brushes become one, exactly when they fill
//! a convex shape together, or as their convex hull, or in the groups that do.

use std::collections::HashMap;
use std::fmt;

use mallet_vmf::edit::Edit;
use mallet_vmf::merge::{merge_parts, merge_solids, side_remap, MergeError, Merged};
use mallet_vmf::{IdAllocator, Solid};

use super::carve::side_list_edits;
use super::{find_entity, Editor, SelectMode};
use crate::scene::Owner;

/// How Merge Brushes treats brushes that do not fill a convex shape together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMode {
    /// Merge them all into one brush of exactly their shape, or refuse.
    Exact,
    /// Merge only the groups of brushes that fill a convex shape, leaving the rest.
    Parts,
    /// Merge them all into one brush, their convex hull, filling any gaps between them.
    Hull,
}

/// Why Merge Brushes did not merge.
#[derive(Clone, Debug, PartialEq)]
pub enum MergeFailure {
    /// The brushes do not fill a convex shape together, so an exact merge is impossible.
    NotConvex {
        /// Cubic units of gaps their convex hull would fill, when they have one.
        hull_added: Option<f64>,
        /// Cubic units the brushes fill together.
        filled: f64,
    },
    /// Anything else, already worded for the status bar.
    Other(String),
}

impl fmt::Display for MergeFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConvex { hull_added: Some(added), filled } => write!(
                f,
                "The brushes do not form a convex shape together; their convex hull would fill {} cubic units of gaps ({})",
                added.round(),
                share(*added, *filled)
            ),
            Self::NotConvex { hull_added: None, .. } => f.write_str("The brushes do not form a convex shape together"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl From<String> for MergeFailure {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for MergeFailure {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

/// How much more `added` is than `filled`, as a percentage for messages.
pub fn share(added: f64, filled: f64) -> String {
    if filled <= 0.0 {
        return "more than doubling them".to_owned();
    }
    let percent = added / filled * 100.0;
    if percent < 0.1 {
        "under 0.1% more".to_owned()
    } else {
        format!("{percent:.1}% more")
    }
}

impl Editor {
    /// Merges the selected brushes: world brushes, or the brushes of one selected brush
    /// entity. `mode` says what happens when they do not fill a convex shape together.
    /// Faces keep their materials and alignment; overlays on faces that lay in one plane
    /// follow the face they became. The merged brushes end up selected. One undo step.
    /// Returns how many brushes the merge made.
    pub fn merge_brushes(&mut self, mode: MergeMode) -> Result<usize, MergeFailure> {
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let (owner, solids) = self.solids_to_merge()?;
        let world = vmf.world().and_then(|world| world.id()) == Some(owner);
        let mut ids = IdAllocator::for_map(vmf);
        let results: Vec<(Vec<usize>, Merged)> = match mode {
            MergeMode::Exact | MergeMode::Hull => {
                match merge_solids(&solids, mode == MergeMode::Hull, &mut ids) {
                    Ok(merged) => vec![((0..solids.len()).collect(), merged)],
                    Err(MergeError::NotConvex) => {
                        let hull = merge_solids(&solids, true, &mut ids.clone()).ok();
                        let filled = hull
                            .as_ref()
                            .map(|merged| mallet_vmf::geometry::solid_volume(&merged.solid) - merged.added)
                            .unwrap_or_default();
                        return Err(MergeFailure::NotConvex {
                            hull_added: hull.map(|merged| merged.added),
                            filled,
                        });
                    }
                    Err(error) => return Err(merge_error(error)),
                }
            }
            MergeMode::Parts => merge_parts(&solids, &mut ids).map_err(merge_error)?,
        };
        let mut edits = Vec::new();
        let mut faces: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut made = Vec::new();
        let mut used = 0;
        let mut added = 0.0;
        for (members, merged) in &results {
            let sources: Vec<Solid> = members.iter().map(|&index| solids[index].clone()).collect();
            used += sources.len();
            added += merged.added;
            faces.extend(side_remap(&sources, &merged.solid));
            for source in &sources {
                edits.push(Edit::RemoveSolid {
                    solid: source.id().ok_or("a selected brush has no id")?,
                });
            }
            let id = merged.solid.id().ok_or("the merged brush has no id")?;
            made.push(if world { Owner::Solid(id) } else { Owner::Entity(owner) });
            edits.push(Edit::AddSolid {
                entity: owner,
                index: None,
                solid: merged.solid.clone(),
            });
        }
        edits.extend(side_list_edits(vmf, &faces));
        let count = results.len();
        let untouched: Vec<Owner> = solids
            .iter()
            .enumerate()
            .filter(|(index, _)| !results.iter().any(|(members, _)| members.contains(index)))
            .filter_map(|(_, solid)| solid.id())
            .map(|id| if world { Owner::Solid(id) } else { Owner::Entity(owner) })
            .collect();
        self.apply_edit(&Edit::Batch(edits))?;
        made.extend(untouched);
        self.select(made, SelectMode::Replace);
        self.message = match mode {
            MergeMode::Parts if used < solids.len() || count > 1 => {
                let noun = if count == 1 { "brush" } else { "brushes" };
                format!("Merged {used} of {} brushes into {count} {noun}; the rest do not fit together", solids.len())
            }
            _ if added > 0.0 => {
                let filled = results
                    .iter()
                    .map(|(_, merged)| mallet_vmf::geometry::solid_volume(&merged.solid) - merged.added)
                    .sum::<f64>();
                format!(
                    "Merged {used} brushes into their convex hull, filling {} cubic units of gaps ({})",
                    added.round(),
                    share(added, filled)
                )
            }
            _ => format!("Merged {used} brushes into one"),
        };
        Ok(count)
    }

    /// The brushes Merge Brushes works on, with the id of the entity holding them: the
    /// selected world brushes, or the brushes of the one selected brush entity.
    fn solids_to_merge(&self) -> Result<(u32, Vec<Solid>), MergeFailure> {
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let world = vmf.world().ok_or("the map has no world")?;
        let world_id = world.id().ok_or("the world has no id")?;
        let mut owner = None;
        let mut solids = Vec::new();
        for selected in &self.selection {
            let (holder, found): (u32, Vec<Solid>) = match *selected {
                Owner::Solid(id) => (world_id, vmf.world_solid(id).cloned().into_iter().collect()),
                Owner::Entity(id) => (id, find_entity(vmf, id)?.solids().cloned().collect()),
            };
            if found.is_empty() {
                continue;
            }
            match owner {
                Some(existing) if existing != holder => {
                    return Err("Merge brushes of one entity at a time, or world brushes only".into());
                }
                _ => owner = Some(holder),
            }
            solids.extend(found);
        }
        let owner = owner.ok_or("Select two or more brushes to merge")?;
        if solids.len() < 2 {
            return Err("Select two or more brushes to merge".into());
        }
        Ok((owner, solids))
    }
}

/// A merge error worded for the status bar.
fn merge_error(error: MergeError) -> MergeFailure {
    let message = error.to_string();
    let mut chars = message.chars();
    let worded = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => message,
    };
    MergeFailure::Other(worded)
}
