//! Hammer's displacement tools, as the Face Edit sheet's Displacement tab and the MCP
//! tools use them: Create and Destroy, Paint Geometry and Paint Alpha, Invert Alpha, Sew,
//! Subdivide, Noise and the elevation and scale attributes. They work on the faces the
//! texture tool has selected, or every face of the selected brushes. Every change
//! replaces the brushes involved through [`Edit::ReplaceSolids`], so it undoes exactly,
//! and a paint stroke is one undo step.

use std::collections::{BTreeSet, HashMap};

use glam::DVec3;
use mallet_vmf::displacement::{
    self, BlendMeasure, BlendRule, BlendTarget, Channel, Dab, Displacement, Effect, Falloff, PaintAxis, Patch,
    MAX_POWER, MIN_POWER,
};
use mallet_vmf::edit::Edit;
use mallet_vmf::geometry::solid_faces;
use mallet_vmf::{Side, Solid};

use super::Editor;
use crate::faces::raised_lightmap_message;

/// The most passes Smooth makes in one go.
pub const MAX_SMOOTH_PASSES: usize = 64;
/// The power Create uses until another is chosen, as in Hammer.
pub const DEFAULT_POWER: u32 = 3;
/// How far the paint brush reaches until another radius is chosen.
pub const DEFAULT_RADIUS: f64 = 64.0;
/// How far Paint Geometry moves vertices each time it is applied, until another
/// distance is chosen.
pub const DEFAULT_DISTANCE: f64 = 8.0;
/// How much Paint Alpha adds each time it is applied, until another value is chosen.
pub const DEFAULT_ALPHA: f64 = 64.0;

/// Which of the Displacement tab's tools clicks in the 3D view use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplacementMode {
    /// Clicks select faces, as the texture tool's do.
    #[default]
    Select,
    /// Hammer's Paint Geometry: dragging over the selected displacements raises them,
    /// and dragging with the right button lowers them.
    PaintGeometry,
    /// Hammer's Paint Alpha: dragging paints the selected displacements' alpha, and
    /// dragging with the right button takes it away.
    PaintAlpha,
    /// Hammer's Sculpt: a brush that is a circle on the screen pushes, carves, smooths or
    /// blends the selected displacements as it is dragged over them.
    Sculpt,
}

/// The direction Paint Geometry moves vertices in, as Hammer's dialog offers it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AxisChoice {
    #[default]
    FaceNormal,
    X,
    Y,
    Z,
}

impl AxisChoice {
    pub const ALL: [AxisChoice; 4] = [AxisChoice::FaceNormal, AxisChoice::X, AxisChoice::Y, AxisChoice::Z];

    pub fn label(self) -> &'static str {
        match self {
            AxisChoice::FaceNormal => "Face Normal",
            AxisChoice::X => "X Axis",
            AxisChoice::Y => "Y Axis",
            AxisChoice::Z => "Z Axis",
        }
    }

    /// The axis as the paint brush takes it.
    pub fn paint_axis(self) -> PaintAxis {
        match self {
            AxisChoice::FaceNormal => PaintAxis::FaceNormal,
            AxisChoice::X => PaintAxis::Direction(DVec3::X),
            AxisChoice::Y => PaintAxis::Direction(DVec3::Y),
            AxisChoice::Z => PaintAxis::Direction(DVec3::Z),
        }
    }
}

/// The label Hammer's dialogs give a brush effect.
pub fn effect_label(effect: Effect) -> &'static str {
    match effect {
        Effect::Raise => "Raise/Lower",
        Effect::RaiseTo => "Raise To",
        Effect::Smooth => "Smooth",
    }
}

/// The Displacement tab's settings: its tool, the paint brush, Create's power and the
/// values of Noise.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplacementTool {
    pub mode: DisplacementMode,
    pub effect: Effect,
    pub axis: AxisChoice,
    pub falloff: Falloff,
    /// How far Paint Geometry moves vertices each time, or the height Raise To moves them to.
    pub distance: f64,
    /// How much alpha Paint Alpha adds each time, or the alpha Raise To sets.
    pub alpha: f64,
    pub radius: f64,
    /// Sew the edges of painted displacements to their selected neighbours after every
    /// step, as Hammer's Autosew does.
    pub autosew: bool,
    /// The power Create makes displacements with.
    pub power: u32,
    pub noise_min: f64,
    pub noise_max: f64,
    pub rockiness: f64,
    /// How far Smooth moves each vertex towards its neighbours each pass, from 0 to 1.
    pub smooth_strength: f64,
    /// How many passes Smooth makes.
    pub smooth_passes: usize,
    /// The rule Blend by Rule paints with.
    pub blend_rule: BlendRule,
    /// The Sculpt panel's settings.
    pub sculpt: super::SculptSettings,
}

impl Default for DisplacementTool {
    fn default() -> Self {
        Self {
            mode: DisplacementMode::Select,
            effect: Effect::Raise,
            axis: AxisChoice::FaceNormal,
            falloff: Falloff::Soft,
            distance: DEFAULT_DISTANCE,
            alpha: DEFAULT_ALPHA,
            radius: DEFAULT_RADIUS,
            autosew: true,
            power: DEFAULT_POWER,
            noise_min: 0.0,
            noise_max: 16.0,
            rockiness: 0.5,
            smooth_strength: 0.5,
            smooth_passes: 4,
            blend_rule: BlendRule {
                measure: BlendMeasure::Slope,
                from: 30.0,
                to: 45.0,
                target: BlendTarget::Alpha { second: true },
                strength: 1.0,
            },
            sculpt: super::SculptSettings::default(),
        }
    }
}

impl DisplacementTool {
    /// Whether clicks in the 3D view paint instead of selecting.
    pub fn painting(&self) -> bool {
        self.mode != DisplacementMode::Select
    }

    /// One application of the brush at `center`, as the current settings make it. With
    /// `reverse` (the right mouse button) raising lowers, and Raise To and Smooth do as
    /// they always do.
    pub fn dab(&self, center: DVec3, reverse: bool) -> Dab {
        let (channel, amount) = match self.mode {
            DisplacementMode::PaintAlpha => (Channel::Alpha, self.alpha),
            _ => (Channel::Geometry, self.distance),
        };
        let amount = if reverse && self.effect == Effect::Raise {
            -amount
        } else {
            amount
        };
        Dab {
            center,
            radius: self.radius.max(1.0),
            falloff: self.falloff,
            effect: self.effect,
            channel,
            amount,
            axis: self.axis.paint_axis(),
        }
    }
}

/// "1 displacement" or "3 displacements", for messages.
pub fn displacement_count(count: usize) -> String {
    if count == 1 {
        "1 displacement".to_owned()
    } else {
        format!("{count} displacements")
    }
}

/// A displacement face of the map, with the id of the brush it belongs to.
type Placed = (u32, Patch);

impl Editor {
    /// The faces the displacement tools work on: the faces the texture tool has selected,
    /// or every face of the selected brushes.
    pub fn displacement_sides(&self) -> BTreeSet<u32> {
        self.texture_targets()
    }

    /// The displacement faces among `sides`, ready to edit.
    pub fn displacement_patches(&self, sides: &BTreeSet<u32>) -> Vec<(u32, Patch)> {
        let mut patches = Vec::new();
        for solid in self.solids_where(|solid| {
            solid
                .sides()
                .any(|side| sides.contains(&side.id) && side.dispinfo().is_some())
        }) {
            let Some(id) = solid.id() else {
                continue;
            };
            let list: Vec<&Side> = solid.sides().collect();
            for face in solid_faces(&solid) {
                let Some(side) = list.get(face.side).filter(|side| sides.contains(&side.id)) else {
                    continue;
                };
                if let Some(patch) = Patch::new(side, &face.vertices, face.plane.normal) {
                    patches.push((id, patch));
                }
            }
        }
        patches
    }

    /// Hammer's Select Adjacent: selects `sides` with every shown displacement that meets
    /// one of the displacements among them, along any of its four edges or at a corner.
    /// Each use grows the selection by one ring of neighbours. Returns how many faces
    /// were added.
    pub fn select_adjacent_displacements(&mut self, sides: &BTreeSet<u32>) -> Result<usize, String> {
        let shown: BTreeSet<u32> = self
            .scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .filter_map(|face| face.side)
            .collect();
        let patches = self.displacement_patches(&shown);
        let (chosen, others): (Vec<&Patch>, Vec<&Patch>) =
            patches.iter().map(|(_, patch)| patch).partition(|patch| sides.contains(&patch.side));
        if chosen.is_empty() {
            return Err("Select some displacements first".to_owned());
        }
        let adjacent: Vec<u32> = others
            .into_iter()
            .filter(|other| chosen.iter().any(|patch| displacement::touches(&patch.surface, &other.surface)))
            .map(|other| other.side)
            .collect();
        let added = adjacent.len();
        self.select_faces(sides.iter().copied().chain(adjacent), crate::editor::SelectMode::Replace);
        Ok(added)
    }

    /// Hammer's Create: makes every four-sided face among `sides` a flat displacement of
    /// `power`, from 2 to 4. A face that already is one starts over. Returns how many
    /// were made.
    pub fn create_displacements(&mut self, sides: &BTreeSet<u32>, power: u32) -> Result<usize, String> {
        if sides.is_empty() {
            return Err("select the faces to make displacements of first".to_owned());
        }
        if !(MIN_POWER..=MAX_POWER).contains(&power) {
            return Err(format!("the power must be from {MIN_POWER} to {MAX_POWER}"));
        }
        let mut solids = self.solids_where(|solid| solid.sides().any(|side| sides.contains(&side.id)));
        let (mut made, mut skipped) = (0, 0);
        let mut raised = Vec::new();
        for solid in &mut solids {
            let polygons: HashMap<usize, (Vec<DVec3>, DVec3)> = solid_faces(solid)
                .into_iter()
                .map(|face| (face.side, (face.vertices, face.plane.normal)))
                .collect();
            for (index, side) in solid.sides_mut().enumerate() {
                if !sides.contains(&side.id) {
                    continue;
                }
                let created = polygons
                    .get(&index)
                    .and_then(|(polygon, normal)| Displacement::create(polygon, *normal, power));
                match created {
                    Some(displacement) => {
                        side.set_displacement(Some(&displacement));
                        if let Some((polygon, _)) = polygons.get(&index) {
                            raised.extend(side.fit_displacement_lightmap(polygon));
                        }
                        made += 1;
                    }
                    None => skipped += 1,
                }
            }
        }
        if made == 0 {
            return Err("displacements can only be made on four-sided faces".to_owned());
        }
        solids.retain(|solid| {
            solid
                .sides()
                .any(|side| sides.contains(&side.id) && side.dispinfo().is_some())
        });
        self.replace_displaced(solids, None)?;
        let made_text = displacement_count(made);
        self.message = match skipped {
            0 => format!("Made {made_text} of power {power}"),
            1 => format!("Made {made_text} of power {power}; 1 face without four sides was left alone"),
            _ => format!("Made {made_text} of power {power}; {skipped} faces without four sides were left alone"),
        };
        if let Some(raised) = raised_lightmap_message(&raised) {
            self.message = format!("{}. {raised}", self.message);
        }
        Ok(made)
    }

    /// Hammer's Destroy: turns the displacements among `sides` back into plain faces.
    /// Returns how many there were.
    pub fn destroy_displacements(&mut self, sides: &BTreeSet<u32>) -> Result<usize, String> {
        let mut solids = self.solids_where(|solid| {
            solid
                .sides()
                .any(|side| sides.contains(&side.id) && side.dispinfo().is_some())
        });
        let mut count = 0;
        for solid in &mut solids {
            for side in solid.sides_mut().filter(|side| sides.contains(&side.id)) {
                if side.dispinfo().is_some() {
                    side.set_displacement(None);
                    count += 1;
                }
            }
        }
        if count == 0 {
            return Err("none of the selected faces is a displacement".to_owned());
        }
        self.replace_displaced(solids, None)?;
        self.message = format!("Destroyed {}", displacement_count(count));
        Ok(count)
    }

    /// Where a ray meets the displacements among `sides` first, and the surface's
    /// normal there, for placing the paint brush.
    pub fn displacement_hit(&self, sides: &BTreeSet<u32>, origin: DVec3, direction: DVec3) -> Option<(DVec3, DVec3)> {
        self.scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .filter(|face| face.side.is_some_and(|side| sides.contains(&side)))
            .filter_map(|face| {
                let surface = face.displacement.as_ref()?;
                let distance = surface.ray_hit(origin, direction)?;
                let point = origin + direction * distance;
                let normal = surface
                    .nearest_vertex(point)
                    .map_or(surface.normal, |vertex| surface.normals[vertex]);
                Some((distance, point, normal))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, point, normal)| (point, normal))
    }

    /// Applies one dab of the paint brush to the displacements among `sides`, sewing
    /// them to each other afterwards with `autosew`. Dabs with the same `stroke` undo
    /// together. Returns how many displacements changed.
    pub fn paint_displacements(
        &mut self,
        sides: &BTreeSet<u32>,
        dab: &Dab,
        autosew: bool,
        stroke: u64,
    ) -> Result<usize, String> {
        let (owners, mut patches) = split(self.displacement_patches(sides));
        if patches.is_empty() {
            return Err("select the displacements to paint first".to_owned());
        }
        let mut changed = displacement::paint(&mut patches, dab);
        if autosew && !changed.is_empty() {
            changed.extend(displacement::sew(&mut patches));
        }
        self.store_patches(&owners, &patches, &changed, Some(stroke))
    }

    /// Hammer's Sew: joins the shared edges and corners of the displacements among
    /// `sides`. Returns how many displacements changed.
    pub fn sew_displacements(&mut self, sides: &BTreeSet<u32>) -> Result<usize, String> {
        self.edit_patches(sides, |patches| Ok(displacement::sew(patches)))
            .inspect(|count| self.message = format!("Sewed {}", displacement_count(*count)))
    }

    /// Hammer's Subdivide: rounds the displacements among `sides` off as one smooth
    /// surface. Returns how many changed.
    pub fn subdivide_displacements(&mut self, sides: &BTreeSet<u32>) -> Result<usize, String> {
        self.edit_patches(sides, displacement::subdivide)
            .inspect(|count| self.message = format!("Subdivided {}", displacement_count(*count)))
    }

    /// Hammer's Noise: raises every vertex of the displacements among `sides` by a
    /// smooth random amount from `min` to `max`. Returns how many changed.
    pub fn displacement_noise(
        &mut self,
        sides: &BTreeSet<u32>,
        min: f64,
        max: f64,
        rockiness: f64,
    ) -> Result<usize, String> {
        let seed = (crate::scene::next_generation() & u64::from(u32::MAX)) as u32;
        self.edit_patches(sides, |patches| {
            Ok(displacement::noise(patches, min, max, rockiness, seed))
        })
        .inspect(|count| self.message = format!("Added noise to {}", displacement_count(*count)))
    }

    /// Hammer's Invert Alpha on the displacements among `sides`. Returns how many changed.
    pub fn invert_displacement_alpha(&mut self, sides: &BTreeSet<u32>) -> Result<usize, String> {
        self.edit_patches(sides, |patches| {
            for patch in patches.iter_mut() {
                patch.displacement.invert_alpha();
                patch.refresh();
            }
            Ok((0..patches.len()).collect())
        })
        .inspect(|count| self.message = format!("Inverted the alpha of {}", displacement_count(*count)))
    }

    /// Sets how far the displacements among `sides` sit off their faces, as Hammer's
    /// Elevation attribute does. Returns how many changed.
    pub fn set_displacement_elevation(&mut self, sides: &BTreeSet<u32>, elevation: f64) -> Result<usize, String> {
        self.edit_patches(sides, |patches| {
            for patch in patches.iter_mut() {
                patch.displacement.elevation = elevation;
                patch.refresh();
            }
            Ok((0..patches.len()).collect())
        })
    }

    /// Scales how far every vertex of the displacements among `sides` is moved, as
    /// Hammer's Scale attribute does. Returns how many changed.
    pub fn scale_displacements(&mut self, sides: &BTreeSet<u32>, factor: f64) -> Result<usize, String> {
        if !factor.is_finite() {
            return Err("the scale must be a number".to_owned());
        }
        self.edit_patches(sides, |patches| {
            for patch in patches.iter_mut() {
                for vertex in 0..patch.displacement.distances.len() {
                    let vector = patch.displacement.vector(vertex) * factor;
                    patch.displacement.set_vector(vertex, vector, patch.surface.normal);
                }
                patch.refresh();
            }
            Ok((0..patches.len()).collect())
        })
    }

    /// Gives the displacements among `sides` a new power, from 2 to 4, as Hammer's Power
    /// attribute does. Each keeps its shape, alpha and blend, read off the old surface at
    /// the new vertices, so going up loses nothing and going down keeps what the coarser
    /// grid can hold. Returns how many changed.
    pub fn set_displacement_power(&mut self, sides: &BTreeSet<u32>, power: u32) -> Result<usize, String> {
        if !(MIN_POWER..=MAX_POWER).contains(&power) {
            return Err(format!("the power must be from {MIN_POWER} to {MAX_POWER}"));
        }
        self.edit_patches(sides, |patches| {
            let mut changed = Vec::new();
            for (index, patch) in patches.iter_mut().enumerate() {
                if patch.displacement.power == power {
                    continue;
                }
                let corners = patch.surface.corners;
                let normal = patch.surface.normal;
                let resampled = displacement::resample(&patch.displacement, &patch.surface, &corners, normal, power)
                    .ok_or("a displacement could not be fitted to its face")?;
                let surface = displacement::Surface::new(&resampled, &corners, normal)
                    .ok_or("a displacement could not be fitted to its face")?;
                patch.displacement = resampled;
                patch.surface = surface;
                patch.refresh();
                changed.push(index);
            }
            Ok(changed)
        })
        .inspect(|count| {
            self.message = match count {
                0 => format!("The selected displacements already have power {power}"),
                count => format!("Gave {} power {power}", displacement_count(*count)),
            }
        })
    }

    /// Turns the collision flags in `on` on and those in `off` off for the displacements
    /// among `sides`, as one undo step. The flags are [`displacement::FLAG_NO_PHYSICS`],
    /// [`displacement::FLAG_NO_HULL`] and [`displacement::FLAG_NO_RAY`]. Returns how many
    /// changed.
    pub fn set_displacement_flags(&mut self, sides: &BTreeSet<u32>, on: u32, off: u32) -> Result<usize, String> {
        self.edit_patches(sides, |patches| {
            let mut changed = Vec::new();
            for (index, patch) in patches.iter_mut().enumerate() {
                let flags = (patch.displacement.flags | on) & !off;
                if flags != patch.displacement.flags {
                    patch.displacement.flags = flags;
                    changed.push(index);
                }
            }
            Ok(changed)
        })
    }

    /// Flattens the displacements among `sides` onto their faces, keeping their alpha
    /// and blend. Returns how many changed.
    pub fn reset_displacement_shape(&mut self, sides: &BTreeSet<u32>) -> Result<usize, String> {
        self.edit_patches(sides, |patches| {
            for patch in patches.iter_mut() {
                patch.displacement.reset_shape(patch.surface.normal);
                patch.refresh();
            }
            Ok((0..patches.len()).collect())
        })
        .inspect(|count| self.message = format!("Flattened {}", displacement_count(*count)))
    }

    /// Shows the first texture on all of the displacements among `sides` again,
    /// keeping their shape. Returns how many changed.
    pub fn reset_displacement_alpha(&mut self, sides: &BTreeSet<u32>) -> Result<usize, String> {
        self.edit_patches(sides, |patches| {
            for patch in patches.iter_mut() {
                patch.displacement.reset_alpha();
                patch.refresh();
            }
            Ok((0..patches.len()).collect())
        })
        .inspect(|count| self.message = format!("Reset the alpha of {}", displacement_count(*count)))
    }

    /// Smooths the displacements among `sides` as one surface, keeping the outer edge
    /// of the selection in place; see [`displacement::relax`]. Returns how many changed.
    pub fn smooth_displacements(&mut self, sides: &BTreeSet<u32>, strength: f64, passes: usize) -> Result<usize, String> {
        if !strength.is_finite() {
            return Err("the strength must be a number".to_owned());
        }
        self.edit_patches(sides, |patches| Ok(displacement::relax(patches, strength, passes.min(MAX_SMOOTH_PASSES))))
            .inspect(|count| self.message = format!("Smoothed {}", displacement_count(*count)))
    }

    /// Paints a texture on the displacements among `sides` where `rule` holds; see
    /// [`displacement::blend_by_rule`]. Returns how many changed.
    pub fn blend_displacements(&mut self, sides: &BTreeSet<u32>, rule: &BlendRule) -> Result<usize, String> {
        if ![rule.from, rule.to, rule.strength].iter().all(|value| value.is_finite()) {
            return Err("the rule's range and strength must be numbers".to_owned());
        }
        self.edit_patches(sides, |patches| Ok(displacement::blend_by_rule(patches, rule)))
            .inspect(|count| self.message = format!("Blended {}", displacement_count(*count)))
    }

    /// Runs `change` on the displacements among `sides` and stores the patches it says
    /// changed as one undo step.
    fn edit_patches(
        &mut self,
        sides: &BTreeSet<u32>,
        change: impl FnOnce(&mut [Patch]) -> Result<Vec<usize>, String>,
    ) -> Result<usize, String> {
        let (owners, mut patches) = split(self.displacement_patches(sides));
        if patches.is_empty() {
            return Err("select some displacements first".to_owned());
        }
        let changed = change(&mut patches)?;
        self.store_patches(&owners, &patches, &changed, None)
    }

    /// Writes the changed patches into their brushes as one edit, or as a step of the
    /// undo group `group`. Returns how many patches changed.
    pub(super) fn store_patches(
        &mut self,
        owners: &[u32],
        patches: &[Patch],
        changed: &[usize],
        group: Option<u64>,
    ) -> Result<usize, String> {
        let mut by_side: HashMap<u32, &Displacement> = HashMap::new();
        let mut solids_changed: BTreeSet<u32> = BTreeSet::new();
        for &index in changed {
            by_side.insert(patches[index].side, &patches[index].displacement);
            solids_changed.insert(owners[index]);
        }
        if by_side.is_empty() {
            return Ok(0);
        }
        let mut solids = self.solids_where(|solid| solid.id().is_some_and(|id| solids_changed.contains(&id)));
        for solid in &mut solids {
            for side in solid.sides_mut() {
                if let Some(displacement) = by_side.get(&side.id) {
                    side.set_displacement(Some(displacement));
                }
            }
        }
        self.replace_displaced(solids, group)?;
        Ok(by_side.len())
    }

    /// Replaces brushes whose displacements changed, updating only their meshes when
    /// their faces stay the same.
    fn replace_displaced(&mut self, solids: Vec<Solid>, group: Option<u64>) -> Result<(), String> {
        let edit = Edit::ReplaceSolids(solids.clone());
        let document = self.document.as_mut().ok_or("no map is open")?;
        match group {
            Some(group) => document.history.apply_grouped(&mut document.vmf, &edit, group),
            None => document.history.apply(&mut document.vmf, &edit),
        }
        .map_err(|error| error.to_string())?;
        document.dirty = true;
        if self.scene.retexture(&solids) {
            self.recut_pictures();
        } else {
            self.rebuild_scene();
        }
        self.refresh_face_marks();
        Ok(())
    }
}

/// Splits placed patches into their brushes' ids and the patches, in the same order.
pub(super) fn split(placed: Vec<Placed>) -> (Vec<u32>, Vec<Patch>) {
    placed.into_iter().unzip()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::SelectMode;
    use crate::scene::Owner;

    /// The top face of the brush `solid`, by side id.
    fn top_of(editor: &Editor, solid: u32) -> u32 {
        editor
            .scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .find(|face| face.solid == Some(solid) && face.normal.z > 0.5)
            .and_then(|face| face.side)
            .unwrap()
    }

    /// The segments the displacement `side` is drawn with along the line x = 128, in
    /// thousandths of a unit.
    fn seam(editor: &Editor, side: u32) -> BTreeSet<[[i64; 3]; 2]> {
        let face = editor
            .scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .find(|face| face.side == Some(side))
            .unwrap();
        let surface = face.displacement.as_ref().unwrap();
        let mut segments = BTreeSet::new();
        for &[a, b, c] in surface.drawn_triangles().iter() {
            for (from, to) in [(a, b), (b, c), (c, a)] {
                if surface.flat[from].x == 128.0 && surface.flat[to].x == 128.0 {
                    let key = |vertex: usize| (surface.positions[vertex] * 1000.0).round().as_i64vec3().to_array();
                    segments.insert([key(from).min(key(to)), key(from).max(key(to))]);
                }
            }
        }
        segments
    }

    #[test]
    fn displacements_of_different_power_are_drawn_joined_while_the_map_stays_as_it_is() {
        let mut editor = Editor::default();
        editor.new_map();
        let left = editor
            .create_block(DVec3::ZERO, DVec3::new(128.0, 128.0, 64.0))
            .unwrap();
        let right = editor
            .create_block(DVec3::new(128.0, 0.0, 0.0), DVec3::new(256.0, 128.0, 64.0))
            .unwrap();
        let (fine, coarse) = (top_of(&editor, left), top_of(&editor, right));
        editor.create_displacements(&BTreeSet::from([fine]), 3).unwrap();
        editor.create_displacements(&BTreeSet::from([coarse]), 3).unwrap();
        editor
            .edit_patches(&BTreeSet::from([fine, coarse]), |patches| {
                for patch in patches.iter_mut() {
                    for vertex in 0..patch.surface.flat.len() {
                        let flat = patch.surface.flat[vertex];
                        patch.move_vertex(vertex, flat + DVec3::Z * (flat.y * 0.1).sin() * 20.0);
                    }
                    patch.refresh();
                }
                Ok(vec![0, 1])
            })
            .unwrap();
        assert_eq!(seam(&editor, fine).len(), 8, "neighbours of one power keep every vertex");
        let saved = |editor: &Editor| {
            let vmf = &editor.document.as_ref().unwrap().vmf;
            vmf.solid_with_owner(left).unwrap().1.clone()
        };
        let before = saved(&editor);
        let generation = editor.scene.geometry_generation;

        editor.set_displacement_power(&BTreeSet::from([coarse]), 2).unwrap();
        assert_eq!(seam(&editor, coarse).len(), 4);
        assert_eq!(seam(&editor, fine), seam(&editor, coarse), "no gap opens");
        assert_eq!(saved(&editor), before, "the finer displacement's data is left alone");
        let finer_mesh = editor
            .scene
            .meshes
            .iter()
            .position(|mesh| mesh.solid == Some(left))
            .unwrap();
        assert!(
            editor.scene.geometry_generation != generation
                && editor.scene.retextures.last().unwrap().meshes.contains(&finer_mesh),
            "the neighbour that was not edited is drawn again"
        );

        editor
            .edit_patches(&BTreeSet::from([fine]), |patches| {
                let middle = patches[0].surface.flat.len() / 2;
                let raised = patches[0].surface.positions[middle] + DVec3::Z * 8.0;
                patches[0].move_vertex(middle, raised);
                patches[0].refresh();
                Ok(vec![0])
            })
            .unwrap();
        assert_eq!(seam(&editor, fine), seam(&editor, coarse), "still joined after painting");

        editor.set_displacement_power(&BTreeSet::from([fine]), 4).unwrap();
        let (_, finer) = editor.displacement_patches(&BTreeSet::from([fine])).remove(0);
        for (flat, position) in finer.surface.flat.iter().zip(&finer.surface.positions) {
            if flat.x == 128.0 && flat.y % 16.0 == 0.0 {
                let height = flat.z + (flat.y * 0.1).sin() * 20.0;
                assert!((position.z - height).abs() < 0.01, "an edit keeps the vertices left out where they were");
            }
        }
        assert!(editor.undo().unwrap());

        editor.select([Owner::Solid(right)], SelectMode::Replace);
        editor.delete_selection().unwrap();
        assert_eq!(seam(&editor, fine).len(), 8, "every vertex is back without the neighbour");
        editor.undo().unwrap();
        assert_eq!(seam(&editor, fine), seam(&editor, coarse), "joined again by undo");
    }

    #[test]
    fn a_displacement_shares_the_normals_of_its_edge_with_the_one_beside_it() {
        let mut editor = Editor::default();
        editor.new_map();
        let left = displaced_top(&mut editor, DVec3::ZERO, DVec3::new(128.0, 128.0, 64.0));
        let right = displaced_top(&mut editor, DVec3::new(128.0, 0.0, 0.0), DVec3::new(256.0, 128.0, 64.0));
        let edge_normals = |editor: &Editor, side: u32| {
            let mut faces = editor.scene.meshes.iter().flat_map(|mesh| &mesh.faces);
            let surface = faces.find(|face| face.side == Some(side)).unwrap();
            let surface = surface.displacement.clone().unwrap();
            let on_edge = (0..surface.flat.len()).filter(|&vertex| surface.flat[vertex].x == 128.0);
            on_edge.map(|vertex| surface.joined_normal(vertex)).collect::<Vec<_>>()
        };
        assert!(edge_normals(&editor, left).iter().all(|normal| *normal == DVec3::Z));

        editor
            .edit_patches(&BTreeSet::from([left]), |patches| {
                for vertex in 0..patches[0].surface.flat.len() {
                    let flat = patches[0].surface.flat[vertex];
                    if flat.x < 128.0 {
                        patches[0].move_vertex(vertex, flat + DVec3::Z * 32.0);
                    }
                }
                patches[0].refresh();
                Ok(vec![0])
            })
            .unwrap();
        let shared = edge_normals(&editor, left);
        assert!(shared.iter().all(|normal| normal.x > 0.1 && normal.z > 0.1), "{shared:?}");
        assert_eq!(shared, edge_normals(&editor, right));
        let beside = |mesh: &crate::scene::WireMesh| mesh.faces.iter().any(|face| face.side == Some(right));
        let beside = editor.scene.meshes.iter().position(beside).unwrap();
        let step = editor.scene.retextures.last().unwrap();
        assert_eq!(step.joined, [beside]);
        assert!(!step.meshes.contains(&beside), "its shape did not change");
    }

    /// A block with a displacement on its top face raised 48 units above it.
    fn raised_displacement() -> (Editor, u32) {
        let mut editor = Editor::default();
        editor.new_map();
        let solid = editor
            .create_block(DVec3::ZERO, DVec3::new(128.0, 128.0, 64.0))
            .unwrap();
        let top = editor
            .scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .find(|face| face.solid == Some(solid) && face.normal.z > 0.5)
            .and_then(|face| face.side)
            .unwrap();
        let sides = BTreeSet::from([top]);
        editor.create_displacements(&sides, 2).unwrap();
        editor.set_displacement_elevation(&sides, 48.0).unwrap();
        (editor, solid)
    }

    /// The top face of a new block from `min` to `max`, made a displacement.
    fn displaced_top(editor: &mut Editor, min: DVec3, max: DVec3) -> u32 {
        let solid = editor.create_block(min, max).unwrap();
        let top = editor
            .scene
            .meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .find(|face| face.solid == Some(solid) && face.normal.z > 0.5)
            .and_then(|face| face.side)
            .unwrap();
        editor.create_displacements(&BTreeSet::from([top]), 2).unwrap();
        top
    }

    /// The height of everything the picture of the entity `id` is drawn with.
    fn picture_heights(editor: &Editor, id: u32) -> (f64, f64) {
        let mesh = editor
            .scene
            .meshes
            .iter()
            .find(|mesh| mesh.decal && mesh.owner == Some(Owner::Entity(id)))
            .unwrap();
        assert!(!mesh.faces.is_empty(), "the picture lies on a face");
        (mesh.bounds.min.z, mesh.bounds.max.z)
    }

    #[test]
    fn overlays_and_decals_stay_on_a_displacement_while_it_is_reshaped() {
        let mut editor = Editor::default();
        editor.new_map();
        let top = displaced_top(&mut editor, DVec3::ZERO, DVec3::new(128.0, 128.0, 64.0));
        let sides = BTreeSet::from([top]);
        let centre = DVec3::new(64.0, 64.0, 64.0);
        let overlay = editor
            .create_overlay(top, centre, "dev/dev_measuregeneric01b", Some(glam::DVec2::splat(32.0)))
            .unwrap();
        assert_eq!(picture_heights(&editor, overlay), (64.0, 64.0));

        editor.set_displacement_elevation(&sides, -48.0).unwrap();
        assert_eq!(picture_heights(&editor, overlay), (16.0, 16.0));
        let decal = editor
            .create_decal(DVec3::new(32.0, 32.0, 16.0), "decals/decal_signroute001b")
            .unwrap();
        assert_eq!(picture_heights(&editor, decal), (16.0, 16.0));
        let hit = editor
            .scene
            .pick_ray_pictures(DVec3::new(72.0, 72.0, 200.0), -DVec3::Z, &editor.models);
        assert_eq!(hit, Some(Owner::Entity(overlay)));

        editor
            .edit_patches(&sides, |patches| {
                for patch in patches.iter_mut() {
                    for vertex in 0..patch.surface.flat.len() {
                        let flat = patch.surface.flat[vertex];
                        patch.move_vertex(vertex, flat - DVec3::Z * flat.x * 0.5);
                    }
                    patch.refresh();
                }
                Ok(vec![0])
            })
            .unwrap();
        assert_eq!(picture_heights(&editor, overlay), (24.0, 40.0));
        let hit = editor
            .scene
            .pick_ray_pictures(DVec3::new(72.0, 72.0, 200.0), -DVec3::Z, &editor.models);
        assert_eq!(hit, Some(Owner::Entity(overlay)), "picked where it is drawn");

        let spot = editor.overlay_spot(DVec3::new(40.0, 40.0, 200.0), -DVec3::Z).unwrap();
        assert_eq!(spot.base, DVec3::new(40.0, 40.0, 64.0), "placed from the flat face");
        assert_eq!(spot.point, DVec3::new(40.0, 40.0, 44.0));
        editor.undo().unwrap();
        assert_eq!(picture_heights(&editor, overlay), (16.0, 16.0));
        editor.rebuild_scene();
        assert_eq!(picture_heights(&editor, overlay), (16.0, 16.0));
    }

    #[test]
    fn select_adjacent_adds_the_displacements_that_meet_the_selection() {
        let mut editor = Editor::default();
        editor.new_map();
        let middle = displaced_top(&mut editor, DVec3::ZERO, DVec3::new(128.0, 128.0, 64.0));
        let beside = displaced_top(&mut editor, DVec3::new(128.0, 0.0, 0.0), DVec3::new(192.0, 64.0, 64.0));
        let behind = displaced_top(&mut editor, DVec3::new(0.0, -128.0, 0.0), DVec3::new(128.0, 0.0, 64.0));
        let corner = displaced_top(&mut editor, DVec3::new(-64.0, 128.0, 0.0), DVec3::new(0.0, 192.0, 64.0));
        let far = displaced_top(&mut editor, DVec3::new(512.0, 0.0, 0.0), DVec3::new(640.0, 128.0, 64.0));
        editor.select_faces([middle], SelectMode::Replace);

        let added = editor.select_adjacent_displacements(&BTreeSet::from([middle])).unwrap();
        assert_eq!(added, 3);
        assert_eq!(editor.face_selection, BTreeSet::from([middle, beside, behind, corner]));
        assert!(!editor.face_selection.contains(&far));
    }

    #[test]
    fn a_displacement_is_selected_and_moved_by_its_brush_as_in_hammer() {
        let (mut editor, solid) = raised_displacement();
        editor.select([Owner::Solid(solid)], SelectMode::Replace);
        let mesh = editor.scene.meshes.iter().find(|mesh| mesh.solid == Some(solid)).unwrap();
        assert!(mesh.bounds.max.z > 111.9, "the raised surface is drawn above the brush");
        let selected = editor.scene.selection_bounds();
        assert_eq!((selected.min, selected.max), (DVec3::ZERO, DVec3::new(128.0, 128.0, 64.0)));
        assert_eq!(editor.scene.selection_anchor(), DVec3::ZERO);

        editor.move_selection(DVec3::new(64.0, 0.0, 0.0)).unwrap();
        let moved = editor.scene.selection_bounds();
        assert_eq!((moved.min, moved.max), (DVec3::new(64.0, 0.0, 0.0), DVec3::new(192.0, 128.0, 64.0)));
    }
}
