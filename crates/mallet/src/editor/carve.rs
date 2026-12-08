//! Hammer's Carve (Ctrl+Shift+C) from the editor: the selected brushes cut their shape
//! out of every other brush they overlap. Selected props carve too, cutting holes that fit
//! them.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};

use glam::DVec3;
use mallet_vmf::carve::{through_points, Carver};
use mallet_vmf::clip::{remap_side_list, renumber_sides, ClipError};
use mallet_vmf::edit::Edit;
use mallet_vmf::{IdAllocator, Solid, Vmf};

use super::{find_entity, Editor, SelectMode, FREE_STEP};
use crate::prop_brushes::{OrientedBox, PropCarveOptions, PropCut};
use crate::scene::Owner;

/// How far, in units, a prop's cut is carried to reach each side of a brush it is carved
/// through; a brush thicker than that around the prop gets a pocket.
const THROUGH_REACH: f64 = 64.0;

/// How far, in units, a prop's own shape must reach into a brush before the brush is cut,
/// so that a door standing a hair deep in its floor leaves the floor whole. Padding and
/// snapping widen the hole without bringing more brushes into it.
const OVERLAP: f64 = 1.0;

/// How far, in units, a side of a prop's box is moved to put it on a coarser grid line.
const SNAP_REACH: f64 = 2.0;

/// What carving did to the map's brushes.
struct Carved {
    /// The edits that swap every carved brush for its pieces.
    edits: Vec<Edit>,
    /// How many brushes were carved.
    brushes: usize,
    /// How many brushes were left whole because they are displacements.
    displacements: usize,
}

/// One prop ready to carve with.
struct PropCutter {
    /// The corner points of each convex shape it cuts out.
    shapes: Vec<Vec<DVec3>>,
    /// The carvers that tell which brushes the prop itself reaches into.
    probes: Vec<Carver>,
    /// The direction across the prop when the box around its model is flat.
    flat: Option<DVec3>,
}

impl Editor {
    /// Hammer's Carve: every selected brush, and every brush of a selected entity, cuts
    /// its shape out of the other brushes it overlaps, in the world and in brush entities.
    /// The pieces stay where their brush was: plain slabs beyond the carving brush's
    /// bounding box and one convex piece per carving face inside it, never long slivers
    /// (see [`Carver::carve`]). Each new face takes the texture of the carving face it lies
    /// on, and overlays on cut faces keep them. The carving brushes stay selected. One undo
    /// step. Returns how many brushes were carved.
    ///
    /// With props selected and no brushes, the props carve instead, as
    /// [`Editor::carve_with_props`] with the settings in [`Editor::prop_carve`].
    pub fn carve(&mut self) -> Result<usize, String> {
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let carvers = selected_solids(vmf, &self.selection)?;
        if carvers.is_empty() {
            if self.selected_props().is_empty() {
                return Err("select the brushes or props to carve with".to_owned());
            }
            return self.carve_with_props(self.prop_carve);
        }
        let carver_ids: BTreeSet<u32> = carvers.iter().filter_map(Solid::id).collect();
        let carvers: Vec<Carver> = carvers.iter().filter_map(Carver::new).collect();
        let mut ids = IdAllocator::for_map(vmf);
        let carved = carve_brushes(vmf, &mut ids, |target, _| {
            match target.id().filter(|id| !carver_ids.contains(id)) {
                Some(_) => Cow::Borrowed(carvers.as_slice()),
                None => Cow::Borrowed(&[]),
            }
        });
        if carved.brushes == 0 {
            return Err(match carved.displacements {
                0 => "the selection does not overlap any other brush".to_owned(),
                _ => "displacements cannot be carved".to_owned(),
            });
        }
        self.apply_edit(&Edit::Batch(carved.edits))?;
        let noun = if carved.brushes == 1 { "brush" } else { "brushes" };
        self.message = format!("Carved {} {noun}", carved.brushes);
        Ok(carved.brushes)
    }

    /// Carves with the selected props, which stay in the map: each cuts its shape out of
    /// the brushes it reaches into, so a door or a window gets a hole that fits it. With
    /// brushes selected too, only those are cut.
    ///
    /// The shape is the box around the prop's model or its collision model. A box is
    /// grown by the padding and, for a prop not turned off the grid's axes while Snap to
    /// Grid is on, has its sides moved onto grid lines near them (see [`snapped_box`]).
    /// With `through`, the cut is carried on through each brush (see [`through_points`]).
    /// The cut faces take the material of the brush they are cut into. One undo step; the props are left selected. Returns how many brushes were
    /// carved.
    pub fn carve_with_props(&mut self, options: PropCarveOptions) -> Result<usize, String> {
        let props = self.selected_props();
        if props.is_empty() {
            return Err("select a prop with a model first".to_owned());
        }
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let only: BTreeSet<u32> = selected_solids(vmf, &self.selection)?
            .iter()
            .filter_map(Solid::id)
            .collect();
        let mut ids = IdAllocator::for_map(vmf);
        let mut cutters = Vec::new();
        let mut notes = Vec::new();
        for id in &props {
            match self.prop_cutter(find_entity(vmf, *id)?, options, &mut ids) {
                Ok((cutter, note)) => {
                    cutters.push(cutter);
                    notes.extend(note);
                }
                Err(error) => notes.push(error),
            }
        }
        let carved = carve_brushes(vmf, &mut ids, |target, ids| {
            let wanted = only.is_empty() || target.id().is_some_and(|id| only.contains(&id));
            if !wanted {
                return Cow::Borrowed(&[]);
            }
            let mut carvers = Vec::new();
            for cutter in &cutters {
                let reached = cutter
                    .probes
                    .iter()
                    .map(|probe| probe.carve(target, ids))
                    .find(|result| !matches!(result, Ok(None)));
                match reached {
                    None => {}
                    Some(Err(_)) => carvers.extend(cutter.probes.iter().cloned()),
                    Some(Ok(_)) if options.through => {
                        let shapes = through_points(&cutter.shapes, target, THROUGH_REACH, cutter.flat);
                        carvers.extend(shapes.iter().filter_map(|shape| Carver::from_points(shape, ids)));
                    }
                    Some(Ok(_)) => {
                        carvers.extend(cutter.shapes.iter().filter_map(|shape| Carver::from_points(shape, ids)));
                    }
                }
            }
            Cow::Owned(carvers)
        });
        if carved.brushes == 0 {
            notes.insert(
                0,
                match (carved.displacements, only.is_empty()) {
                    (0, true) => "the props do not reach into any brush".to_owned(),
                    (0, false) => "the props do not reach into the selected brushes".to_owned(),
                    _ => "displacements cannot be carved".to_owned(),
                },
            );
            return Err(notes.join("; "));
        }
        self.apply_edit(&Edit::Batch(carved.edits))?;
        self.select(props.iter().map(|id| Owner::Entity(*id)), SelectMode::Replace);
        let noun = if carved.brushes == 1 { "brush" } else { "brushes" };
        let with = if props.len() == 1 { "a prop" } else { "props" };
        self.message = format!("Carved {} {noun} with {with}", carved.brushes);
        if !notes.is_empty() {
            self.message = format!("{}; {}", self.message, notes.join("; "));
        }
        Ok(carved.brushes)
    }

    /// The shapes one prop cuts out, and a note when its box could not be put on the grid.
    fn prop_cutter(
        &self,
        entity: &mallet_vmf::Entity,
        options: PropCarveOptions,
        ids: &mut IdAllocator,
    ) -> Result<(PropCutter, Option<String>), String> {
        let (shapes, probes, flat, note) = match options.cut {
            PropCut::Collision => {
                let shapes = self.prop_collision_points(entity)?;
                let probes = shapes.iter().map(|shape| drawn_in(shape, OVERLAP)).collect();
                let flat = self.prop_box(entity).ok().and_then(|model| model.flat_axis());
                (shapes, probes, flat, None)
            }
            PropCut::Box => {
                let padding = if options.padding.is_finite() { options.padding } else { 0.0 };
                let model = self.prop_box(entity)?;
                let mut cut = model.grown(padding);
                let step = self.snap_step();
                let mut note = None;
                if options.snap && step > FREE_STEP {
                    match cut.axis_aligned() {
                        Some((min, max)) => cut = snapped_box(min, max, step),
                        None => note = Some("a prop turned off the grid was cut where it stands".to_owned()),
                    }
                }
                (
                    vec![cut.corners()],
                    vec![model.grown(-OVERLAP).corners()],
                    model.flat_axis(),
                    note,
                )
            }
        };
        let probes: Vec<Carver> = probes
            .iter()
            .filter_map(|shape| Carver::from_points(shape, ids))
            .collect();
        if probes.is_empty() {
            return Err("a prop has no shape to cut with".to_owned());
        }
        Ok((PropCutter { shapes, probes, flat }, note))
    }
}

/// The corner points of a convex shape moved `amount` units towards its middle, or halfway
/// there when they are nearer than twice that.
fn drawn_in(points: &[DVec3], amount: f64) -> Vec<DVec3> {
    let middle = points.iter().copied().sum::<DVec3>() / points.len().max(1) as f64;
    points
        .iter()
        .map(|point| {
            let away = *point - middle;
            let length = away.length();
            if length <= f64::EPSILON {
                return *point;
            }
            middle + away * ((length - amount).max(length * 0.5) / length)
        })
        .collect()
}

/// The box between two corners with each side moved onto a grid line near it: a line of
/// the grid of `step` units when one lies within [`SNAP_REACH`], or else of that grid
/// halved, and halved again, down to whole units. A door 48.5 units wide so gets a
/// doorway of 48 on a grid of 64. Sides that would meet stay where they are.
fn snapped_box(min: DVec3, max: DVec3, step: f64) -> OrientedBox {
    let (low, high) = (min.map(|value| snapped(value, step)), max.map(|value| snapped(value, step)));
    let keep = high.cmpgt(low);
    let (low, high) = (DVec3::select(keep, low, min), DVec3::select(keep, high, max));
    OrientedBox {
        center: (low + high) * 0.5,
        axes: [DVec3::X, DVec3::Y, DVec3::Z],
        half: ((high - low) * 0.5).to_array(),
    }
}

/// `value` on the coarsest grid line within [`SNAP_REACH`] of it, trying the grid of
/// `step` units and then ever finer halves of it down to whole units, where the nearest
/// line is always taken.
fn snapped(value: f64, step: f64) -> f64 {
    let mut step = step;
    loop {
        let line = (value / step).round() * step;
        if (line - value).abs() <= SNAP_REACH || step <= 1.0 {
            return line;
        }
        step = (step * 0.5).max(1.0);
    }
}

/// Carves every brush of the map with the carvers `carvers_for` gives for it, none
/// leaving it alone, and points overlays on cut faces at the faces those became.
fn carve_brushes<'a>(
    vmf: &Vmf,
    ids: &mut IdAllocator,
    mut carvers_for: impl FnMut(&Solid, &mut IdAllocator) -> Cow<'a, [Carver]>,
) -> Carved {
    let mut edits = Vec::new();
    let mut faces: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut brushes = 0;
    let mut displacements = 0;
    for entity in vmf.all_entities() {
        let Some(owner) = entity.id() else { continue };
        for target in entity.solids() {
            let Some(target_id) = target.id() else { continue };
            let carvers = carvers_for(target, ids);
            let mut pieces = vec![target.clone()];
            let mut changed = false;
            for carver in carvers.iter() {
                let mut next = Vec::with_capacity(pieces.len());
                for piece in pieces {
                    match carver.carve(&piece, ids) {
                        Ok(Some(outside)) => {
                            changed = true;
                            next.extend(outside);
                        }
                        Ok(None) => next.push(piece),
                        Err(ClipError::Displacement) => {
                            displacements += 1;
                            next.push(piece);
                        }
                        Err(_) => next.push(piece),
                    }
                }
                pieces = next;
            }
            if !changed {
                continue;
            }
            brushes += 1;
            let originals: BTreeSet<u32> = target.sides().map(|side| side.id).collect();
            for side in &originals {
                faces.entry(*side).or_default();
            }
            edits.push(Edit::RemoveSolid { solid: target_id });
            for mut piece in pieces {
                for (old, new) in renumber_sides(&mut piece, ids) {
                    if originals.contains(&old) {
                        faces.entry(old).or_default().push(new);
                    }
                }
                edits.push(Edit::AddSolid {
                    entity: owner,
                    index: None,
                    solid: piece,
                });
            }
        }
    }
    edits.extend(side_list_edits(vmf, &faces));
    Carved {
        edits,
        brushes,
        displacements,
    }
}

/// The selected world brushes and the brushes of selected entities.
fn selected_solids(vmf: &Vmf, selection: &BTreeSet<Owner>) -> Result<Vec<Solid>, String> {
    vmf.world().ok_or("the map has no world")?;
    let mut solids = Vec::new();
    for owner in selection {
        match *owner {
            Owner::Solid(id) => solids.extend(vmf.world_solid(id).cloned()),
            Owner::Entity(id) => solids.extend(find_entity(vmf, id)?.solids().cloned()),
        }
    }
    Ok(solids)
}

/// Key edits that point every entity listing carved faces in `sides`, such as overlays,
/// at the faces those became.
pub(super) fn side_list_edits(vmf: &Vmf, faces: &HashMap<u32, Vec<u32>>) -> Vec<Edit> {
    vmf.entities()
        .filter_map(|entity| {
            let id = entity.id()?;
            let value = remap_side_list(entity.get("sides")?, faces)?;
            Some(Edit::SetKey {
                entity: id,
                key: "sides".to_owned(),
                value,
            })
        })
        .collect()
}
