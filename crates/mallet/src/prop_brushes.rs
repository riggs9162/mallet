//! Mesh to Geometry: rebuilding prop entities as brushes.
//!
//! A prop's shape comes either from its collision model, whose pieces are convex already
//! and map one to one onto brushes, or from its visual mesh, which is split into nearly
//! convex parts first. Either way each convex shape becomes one brush, placed where the
//! prop's origin, angles and scale put the model.
//!
//! Carving with props reads the same shapes, and the box around a prop's model, without
//! making brushes of them.

use glam::{DMat4, DVec3};
use mallet_content::load_collision;
use mallet_content::model::{load_model_variant, Model};
use mallet_vmf::build::convex_solid;
use mallet_vmf::edit::Edit;
use mallet_vmf::hull::{convex_hull, convex_parts, Hull};
use mallet_vmf::{Entity, EntityItem, IdAllocator, Solid};

use crate::editor::{find_entity, Editor, SelectMode};
use crate::scene::{entity_transform, entity_variant, variant_key, Owner};

/// The most sides a generated brush gets; curved surfaces are flattened to fit.
const MAX_BRUSH_SIDES: usize = 32;

/// How far, in units, the hulls of a visual mesh's parts may stray from its surface
/// before a part is split further.
const MESH_TOLERANCE: f64 = 1.0;

/// How deep, in units, a single-sided panel of a visual mesh is made.
const PANEL_THICKNESS: f64 = 1.0;

/// The most brushes one prop's visual mesh is split into.
const MAX_MESH_BRUSHES: usize = 128;

/// Where Mesh to Geometry takes a prop's shape from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropShape {
    /// The collision model (`.phy`): few brushes, matching what players bump into.
    Collision,
    /// The visual mesh: follows the model's look more closely, with more brushes.
    Mesh,
}

impl PropShape {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "collision" => Ok(Self::Collision),
            "mesh" | "visual" => Ok(Self::Mesh),
            other => Err(format!("unknown shape \"{other}\"; use collision or mesh")),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Collision => "collision model",
            Self::Mesh => "visual mesh",
        }
    }
}

/// How Mesh to Geometry places its brushes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PropBrushOptions {
    /// Put the brushes in a `func_detail` per prop, rather than in the world.
    pub detail: bool,
    /// Leave the props in the map next to their new brushes.
    pub keep_props: bool,
}

impl Default for PropBrushOptions {
    fn default() -> Self {
        Self {
            detail: true,
            keep_props: false,
        }
    }
}

/// What a prop cuts out of the brushes around it when it is carved with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropCut {
    /// The box around the model: a clean, square hole, as for a door or a window.
    Box,
    /// The collision model (`.phy`): a hole that follows the prop, as for a pipe.
    Collision,
}

impl PropCut {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "" | "box" | "bounds" => Ok(Self::Box),
            "collision" => Ok(Self::Collision),
            other => Err(format!("unknown shape \"{other}\"; use box or collision")),
        }
    }
}

/// How props carve the brushes around them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PropCarveOptions {
    pub cut: PropCut,
    /// Carry the cut on through each brush, so a door a few units deep opens a doorway in
    /// a thicker wall rather than a pocket.
    pub through: bool,
    /// Move the sides of a box cut onto grid lines near them, for a prop that is not
    /// turned off the grid's axes.
    pub snap: bool,
    /// How far, in units, a box cut is grown past the model on every side.
    pub padding: f64,
}

impl Default for PropCarveOptions {
    fn default() -> Self {
        Self {
            cut: PropCut::Box,
            through: true,
            snap: true,
            padding: 0.0,
        }
    }
}

/// A box turned any way in the world, such as the one around a prop's model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrientedBox {
    pub center: DVec3,
    /// The unit directions of its three edges.
    pub axes: [DVec3; 3],
    /// Half its size along each of `axes`.
    pub half: [f64; 3],
}

impl OrientedBox {
    /// Its eight corners.
    pub fn corners(&self) -> Vec<DVec3> {
        (0..8)
            .map(|corner| {
                (0..3).fold(self.center, |point, axis| {
                    let sign = if corner >> axis & 1 == 0 { -1.0 } else { 1.0 };
                    point + self.axes[axis] * (self.half[axis] * sign)
                })
            })
            .collect()
    }

    /// The box with every side moved out by `amount` units, or in when it is negative; a
    /// side never moves in further than halfway to the middle.
    pub fn grown(&self, amount: f64) -> Self {
        Self {
            half: self.half.map(|half| (half + amount).max(half * 0.5)),
            ..*self
        }
    }

    /// The direction across the box when it is flat, as a door's or a window's is: at
    /// least three times as far along its other edges as along this one.
    pub fn flat_axis(&self) -> Option<DVec3> {
        let mut order = [0, 1, 2];
        order.sort_by(|a, b| self.half[*a].total_cmp(&self.half[*b]));
        (self.half[order[0]] * 3.0 <= self.half[order[1]]).then(|| self.axes[order[0]])
    }

    /// The corners of the box when its edges run along the world's axes, smallest first.
    pub fn axis_aligned(&self) -> Option<(DVec3, DVec3)> {
        let aligned = self.axes.iter().all(|axis| axis.abs().max_element() > 1.0 - 1e-6);
        aligned.then(|| {
            let reach = (0..3).fold(DVec3::ZERO, |reach, axis| {
                reach + self.axes[axis].abs().round() * self.half[axis]
            });
            (self.center - reach, self.center + reach)
        })
    }
}

impl Editor {
    /// The selected entities that show their own studio model, which Mesh to Geometry
    /// can turn into brushes.
    pub fn selected_props(&self) -> Vec<u32> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        self.selection
            .iter()
            .filter_map(|owner| match owner {
                Owner::Entity(id) => Some(*id),
                Owner::Solid(_) => None,
            })
            .filter(|id| find_entity(&document.vmf, *id).is_ok_and(|entity| prop_model(entity).is_some()))
            .collect()
    }

    /// Rebuilds the selected props as brushes with the current material, as one undo step,
    /// and selects the new brushes. Returns how many brushes were made.
    pub fn props_to_brushes(&mut self, shape: PropShape, options: PropBrushOptions) -> Result<usize, String> {
        self.finish_selected_models();
        let props = self.selected_props();
        if props.is_empty() {
            return Err("select a prop with a model first".to_owned());
        }
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let world_id = vmf.world().and_then(Entity::id).ok_or("the map has no world")?;
        let mut ids = IdAllocator::for_map(vmf);
        let mut edits = Vec::new();
        let mut created = Vec::new();
        let mut brushes = 0;
        let mut skipped = Vec::new();
        for id in props {
            let entity = find_entity(vmf, id)?;
            let hulls = match self.prop_hulls(entity, shape) {
                Ok(hulls) => hulls,
                Err(error) => {
                    skipped.push(error);
                    continue;
                }
            };
            let solids: Vec<Solid> = hulls
                .iter()
                .filter_map(|hull| {
                    let planes = hull.brush_planes(MAX_BRUSH_SIDES);
                    convex_solid(&planes, hull.center(), &self.material, &mut ids)
                })
                .collect();
            if solids.is_empty() {
                skipped.push(format!(
                    "{} gave no usable brushes",
                    prop_model(entity).unwrap_or_default()
                ));
                continue;
            }
            brushes += solids.len();
            if options.detail {
                let detail_id = ids.object();
                let mut detail = Entity::default();
                detail.set("id", detail_id.to_string());
                detail.set("classname", "func_detail");
                detail.items.extend(solids.into_iter().map(EntityItem::Solid));
                edits.push(Edit::AddEntity {
                    index: None,
                    entity: detail,
                });
                created.push(Owner::Entity(detail_id));
            } else {
                for solid in solids {
                    created.extend(solid.id().map(Owner::Solid));
                    edits.push(Edit::AddSolid {
                        entity: world_id,
                        index: None,
                        solid,
                    });
                }
            }
            if !options.keep_props {
                edits.push(Edit::RemoveEntity { entity: id });
            }
        }
        if edits.is_empty() {
            return Err(skipped.join("; "));
        }
        self.apply_edit(&Edit::Batch(edits))?;
        self.select(created, SelectMode::Replace);
        let noun = if brushes == 1 { "brush" } else { "brushes" };
        self.message = format!("Built {brushes} {noun} from the {}", shape.label());
        if !skipped.is_empty() {
            self.message = format!("{}; skipped: {}", self.message, skipped.join("; "));
        }
        Ok(brushes)
    }

    /// The convex shapes, in world space, that cover a prop.
    fn prop_hulls(&self, entity: &Entity, shape: PropShape) -> Result<Vec<Hull>, String> {
        match shape {
            PropShape::Collision => {
                let path = prop_model(entity).unwrap_or_default();
                let hulls: Vec<Hull> = self
                    .prop_collision_points(entity)?
                    .iter()
                    .filter_map(|piece| convex_hull(piece))
                    .collect();
                if hulls.is_empty() {
                    return Err(format!("{path} has an empty collision model"));
                }
                Ok(hulls)
            }
            PropShape::Mesh => {
                let (path, transform) = prop_placement(entity)?;
                let model = self
                    .models
                    .get(&variant_key(path, &entity_variant(entity)))
                    .cloned()
                    .flatten()
                    .ok_or_else(|| format!("{path} is not loaded"))?;
                let positions: Vec<DVec3> = model
                    .vertices
                    .iter()
                    .map(|vertex| place(&transform, vertex.position))
                    .collect();
                let triangles: Vec<[u32; 3]> = model
                    .meshes
                    .iter()
                    .flat_map(|mesh| mesh.indices.as_chunks::<3>().0)
                    .copied()
                    .collect();
                Ok(convex_parts(
                    &positions,
                    &triangles,
                    MESH_TOLERANCE,
                    PANEL_THICKNESS,
                    MAX_MESH_BRUSHES,
                ))
            }
        }
    }

    /// The corner points, in world space, of each convex piece of a prop's collision model
    /// (`.phy`).
    pub(crate) fn prop_collision_points(&self, entity: &Entity) -> Result<Vec<Vec<DVec3>>, String> {
        let (path, transform) = prop_placement(entity)?;
        let materials = self.materials.as_ref().ok_or("choose a game folder first")?;
        let collision = load_collision(materials.filesystem(), path)?;
        if collision.solids.len() > 1 {
            return Err(format!(
                "{path} is a ragdoll, whose collision shapes move with its limbs; use the visual mesh instead"
            ));
        }
        let pieces: Vec<Vec<DVec3>> = collision
            .solids
            .iter()
            .flat_map(|solid| &solid.pieces)
            .map(|piece| piece.iter().map(|point| place(&transform, *point)).collect())
            .collect();
        if pieces.is_empty() {
            return Err(format!("{path} has an empty collision model"));
        }
        Ok(pieces)
    }

    /// The box around a prop's model as it is drawn, turned and scaled with the prop. A
    /// model the views have not loaded yet is read from the game's files. A door counts
    /// without its handle, which stands out from it and would make the box deeper than the
    /// door.
    pub(crate) fn prop_box(&self, entity: &Entity) -> Result<OrientedBox, String> {
        let (path, transform) = prop_placement(entity)?;
        let mut variant = entity_variant(entity);
        variant.hardware = variant.hardware.filter(|_| variant.body != Some(0)).map(|_| 0);
        let cached = self
            .models
            .get(&variant_key(path, &variant))
            .cloned()
            .flatten();
        let (min, max) = match cached {
            Some(model) => drawn_bounds(&model),
            None => {
                let materials = self.materials.as_ref().ok_or("choose a game folder first")?;
                drawn_bounds(&load_model_variant(materials.filesystem(), path, variant)?.0)
            }
        };
        if (max - min).min_element() <= 0.0 {
            return Err(format!("{path} has no size to cut with"));
        }
        let axes = [transform.x_axis, transform.y_axis, transform.z_axis].map(|axis| axis.truncate());
        let half = (max - min) * 0.5;
        Ok(OrientedBox {
            center: transform.transform_point3((min + max) * 0.5),
            axes: axes.map(DVec3::normalize),
            half: [0, 1, 2].map(|axis| half[axis] * axes[axis].length()),
        })
    }
}

/// A prop's model path and where its origin, angles and scale put the model.
fn prop_placement(entity: &Entity) -> Result<(&str, DMat4), String> {
    let path = prop_model(entity).ok_or("the entity has no model")?;
    let origin = entity.origin().ok_or_else(|| format!("{path} has no origin"))?;
    Ok((path, entity_transform(origin, entity)))
}

/// A point of a model in the world.
fn place(transform: &DMat4, point: [f32; 3]) -> DVec3 {
    transform.transform_point3(DVec3::from_array(point.map(f64::from)))
}

/// The smallest and largest corners, in model space, of the geometry a model draws, or of
/// the box it was compiled with when it draws nothing.
fn drawn_bounds(model: &Model) -> (DVec3, DVec3) {
    let drawn = model
        .meshes
        .iter()
        .flat_map(|mesh| &mesh.indices)
        .filter_map(|index| model.vertices.get(*index as usize))
        .map(|vertex| DVec3::from_array(vertex.position.map(f64::from)));
    let bounds = drawn.fold(None, |bounds: Option<(DVec3, DVec3)>, point| match bounds {
        Some((min, max)) => Some((min.min(point), max.max(point))),
        None => Some((point, point)),
    });
    bounds.unwrap_or((
        DVec3::from_array(model.min.map(f64::from)),
        DVec3::from_array(model.max.map(f64::from)),
    ))
}

/// The studio model an entity shows itself, such as a `prop_static`'s `model` key; not the
/// editor helpers FGD classes draw.
fn prop_model(entity: &Entity) -> Option<&str> {
    entity
        .get("model")
        .map(str::trim)
        .filter(|path| path.to_ascii_lowercase().ends_with(".mdl"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_doors_handle_does_not_deepen_the_box_it_is_carved_with() {
        let Some(dir) = std::env::var_os("MALLET_GAME_DIR") else {
            return;
        };
        let mut editor = Editor::default();
        editor.set_game_dir(std::path::Path::new(&dir)).unwrap();
        let half = |hardware: &str| {
            let mut door = Entity::default();
            door.set("classname", "prop_door_rotating");
            door.set("model", "models/props_c17/door01_left.mdl");
            door.set("origin", "0 0 0");
            door.set("hardware", hardware);
            editor.prop_box(&door).unwrap().half
        };
        assert_eq!(half("2"), half("0"));
    }
}
