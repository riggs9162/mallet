//! Drop to Floor: sets each selected object down on what lies below it.
//!
//! Every selected object is dropped by itself, and the selected members of a group as
//! one, straight down until its box rests on the first thing under it that is not
//! selected: a brush face, a prop, what an instance places or another entity's box. An
//! object that is sunk into what it stands in rises onto it instead. Rays go down from
//! the middle of the object's box and from halfway to each of its corners, and the
//! highest thing they land on is the floor. An instance is dropped by its origin, the
//! point its map is built around, and decals and overlays stay where they are.

use std::collections::BTreeMap;

use glam::{DMat4, DVec3};
use mallet_vmf::edit::Edit;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::instance::is_instance;
use mallet_vmf::transform::TextureLock;
use mallet_vmf::Solid;

use super::{find_entity, origin_edits, Editor, EntityOrigins};
use crate::scene::{EntityGhost, Owner};

/// Where across an object's box the rays go down from, as shares of the box's width and
/// depth from its middle.
const FOOTPRINT: [(f64, f64); 5] = [(0.0, 0.0), (-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)];
/// What a floor's height is rounded to, a part of a unit, which takes out the error of
/// the ray that found it.
const FLOOR_STEPS: f64 = 1024.0;
/// How far below the top of an object's box its rays start, so that something lying on
/// top of it is not taken for its floor.
const BELOW_TOP: f64 = 0.01;

/// What Drop to Floor moves as one: an object, or the selected members of a group.
#[derive(Default)]
struct Unit {
    /// How many selected objects the unit holds.
    members: usize,
    solids: Vec<u32>,
    origins: EntityOrigins,
    /// The box that comes to rest on the floor, or `None` before any member has one.
    seat: Option<Bounds>,
}

impl Editor {
    /// Sets every selected object down on what lies below it, as one undo step. Returns
    /// how many objects moved.
    pub fn drop_to_floor(&mut self) -> Result<usize, String> {
        if self.selection.is_empty() {
            return Err("nothing is selected".to_owned());
        }
        let mut grouped: BTreeMap<String, Unit> = BTreeMap::new();
        let mut single = Vec::new();
        for owner in self.selection.clone() {
            let unit = match self.pick_group(owner).map(str::to_owned) {
                Some(group) => grouped.entry(group).or_default(),
                None => {
                    single.push(Unit::default());
                    single.last_mut().expect("a unit was just added")
                }
            };
            self.add_to_unit(unit, owner);
        }
        let slot = self.sight_slot();
        let lock = self.config.transform.texture_lock;
        let (mut edits, mut riding, mut moved, mut floors) = (Vec::new(), Vec::new(), 0, 0);
        for unit in grouped.into_values().chain(single) {
            let Some(drop) = unit.seat.and_then(|seat| self.drop_of(slot, &seat)) else {
                continue;
            };
            floors += 1;
            if drop == 0.0 {
                continue;
            }
            moved += unit.members;
            let offset = DVec3::new(0.0, 0.0, drop);
            let matrix = DMat4::from_translation(offset);
            if lock {
                riding.push((unit.solids.clone(), matrix, TextureLock::Full));
                edits.push(Edit::Translate {
                    solids: unit.solids,
                    offset,
                });
            } else {
                edits.push(Edit::Transform {
                    solids: unit.solids,
                    matrix,
                    lock: TextureLock::Off,
                });
            }
            edits.extend(origin_edits(unit.origins, |origin| {
                let height = ((origin.z + drop) * FLOOR_STEPS).round() / FLOOR_STEPS;
                DVec3::new(origin.x, origin.y, height)
            }));
        }
        if edits.is_empty() {
            self.message = if floors == 0 {
                "Nothing lies below the selection to drop it onto".to_owned()
            } else {
                "The selection already rests on what lies below it".to_owned()
            };
            return Ok(0);
        }
        edits.extend(self.riding_overlay_edits(&riding));
        self.apply_edit(&Edit::Batch(edits))?;
        let objects = if moved == 1 {
            "1 object".to_owned()
        } else {
            format!("{moved} objects")
        };
        self.message = format!("Dropped {objects} to the floor");
        Ok(moved)
    }

    /// Adds a selected object to the unit it drops with: its brushes, its origin when it
    /// is an entity, and the box it rests by.
    fn add_to_unit(&self, unit: &mut Unit, owner: Owner) {
        let Some(vmf) = self.document.as_ref().map(|document| &document.vmf) else {
            return;
        };
        let entity = match owner {
            Owner::Solid(id) => {
                unit.solids.push(id);
                None
            }
            Owner::Entity(id) => find_entity(vmf, id).ok(),
        };
        let mut seat = Bounds::EMPTY;
        if let Some(entity) = entity {
            let pointlike = entity.solids().next().is_none();
            if pointlike && EntityGhost::rests_on_origin(entity) {
                return;
            }
            unit.solids.extend(entity.solids().filter_map(Solid::id));
            let origin = entity.origin();
            unit.origins.extend(entity.id().zip(origin));
            if let (true, Some(origin)) = (pointlike && is_instance(entity), origin) {
                seat.add_point(origin);
            }
        }
        if seat.is_empty() {
            let own = |mesh: &&crate::scene::WireMesh| match owner {
                Owner::Solid(id) => mesh.solid == Some(id),
                Owner::Entity(_) => mesh.owner == Some(owner) && !mesh.instanced,
            };
            for mesh in self.scene.meshes.iter().filter(own) {
                seat.add_bounds(&mesh.bounds);
            }
        }
        if !seat.is_empty() {
            unit.members += 1;
            let rested = unit.seat.get_or_insert(seat);
            rested.add_bounds(&seat);
        }
    }

    /// How far up or down a box has to go to rest on what lies below it, among what the
    /// 3D view in `slot` draws and is not selected. `None` when nothing lies below it.
    fn drop_of(&self, slot: usize, seat: &Bounds) -> Option<f64> {
        let (center, size) = (seat.center(), seat.size());
        let start = if size.z > 0.0 {
            seat.max.z - BELOW_TOP
        } else {
            seat.max.z + BELOW_TOP
        };
        let floor = FOOTPRINT
            .iter()
            .filter_map(|(across, along)| {
                let from = DVec3::new(center.x + across * size.x, center.y + along * size.y, start);
                self.landing_in(slot, from, DVec3::NEG_Z, |mesh| !mesh.selected)
            })
            .map(|landing| landing.point.z)
            .max_by(f64::total_cmp)?;
        let floor = (floor * FLOOR_STEPS).round() / FLOOR_STEPS;
        let drop = floor - seat.min.z;
        Some(if drop.abs() < 1.0 / FLOOR_STEPS { 0.0 } else { drop })
    }

    /// A viewport slot whose 3D view decides what counts as a floor: the one used last
    /// when it shows the camera, and otherwise the first that does.
    fn sight_slot(&self) -> usize {
        let camera = |slot: &usize| self.layout.mode(*slot).camera_style().is_some();
        Some(self.active_slot)
            .filter(camera)
            .or_else(|| (0..4).find(camera))
            .unwrap_or(self.active_slot)
    }
}

#[cfg(test)]
mod tests {
    use mallet_vmf::geometry::{faces_bounds, solid_faces};

    use super::*;
    use crate::editor::SelectMode;

    fn bounds(editor: &Editor, solid: u32) -> Bounds {
        let vmf = &editor.document.as_ref().unwrap().vmf;
        faces_bounds(&solid_faces(vmf.solid_by_id(solid).unwrap()))
    }

    /// An editor with a floor whose top is at 16 and a ledge over half of it whose top is
    /// at 80.
    fn editor_with_floor() -> Editor {
        let mut editor = Editor::default();
        editor.new_map();
        editor
            .create_block(DVec3::new(-256.0, -256.0, 0.0), DVec3::new(256.0, 256.0, 16.0))
            .unwrap();
        editor
            .create_block(DVec3::new(0.0, -256.0, 16.0), DVec3::new(256.0, 256.0, 80.0))
            .unwrap();
        editor
    }

    fn block(editor: &mut Editor, min: DVec3, max: DVec3) -> u32 {
        editor.create_block(min, max).unwrap()
    }

    #[test]
    fn a_floating_brush_comes_down_onto_the_floor() {
        let mut editor = editor_with_floor();
        let brush = block(
            &mut editor,
            DVec3::new(-128.0, -32.0, 200.0),
            DVec3::new(-64.0, 32.0, 232.0),
        );
        assert_eq!(editor.drop_to_floor(), Ok(1));
        let dropped = bounds(&editor, brush);
        assert_eq!((dropped.min.z, dropped.max.z), (16.0, 48.0));
        assert!(editor.step_history(false).unwrap());
        assert_eq!(bounds(&editor, brush).min.z, 200.0);
    }

    #[test]
    fn a_sunk_brush_rises_onto_the_floor() {
        let mut editor = editor_with_floor();
        let brush = block(
            &mut editor,
            DVec3::new(-128.0, -32.0, 4.0),
            DVec3::new(-64.0, 32.0, 36.0),
        );
        assert_eq!(editor.drop_to_floor(), Ok(1));
        assert_eq!(bounds(&editor, brush).min.z, 16.0);
    }

    #[test]
    fn each_object_drops_to_its_own_floor() {
        let mut editor = editor_with_floor();
        let low = block(
            &mut editor,
            DVec3::new(-128.0, -32.0, 200.0),
            DVec3::new(-64.0, 32.0, 232.0),
        );
        let high = block(
            &mut editor,
            DVec3::new(64.0, -32.0, 300.0),
            DVec3::new(128.0, 32.0, 332.0),
        );
        editor.select([Owner::Solid(low), Owner::Solid(high)], SelectMode::Replace);
        assert_eq!(editor.drop_to_floor(), Ok(2));
        assert_eq!(bounds(&editor, low).min.z, 16.0);
        assert_eq!(bounds(&editor, high).min.z, 80.0);
    }

    #[test]
    fn a_brush_picked_out_of_a_brush_entity_drops_by_itself() {
        let mut editor = editor_with_floor();
        let first = block(
            &mut editor,
            DVec3::new(-128.0, -32.0, 200.0),
            DVec3::new(-64.0, 32.0, 232.0),
        );
        let second = block(
            &mut editor,
            DVec3::new(-128.0, 64.0, 300.0),
            DVec3::new(-64.0, 128.0, 332.0),
        );
        editor.select([Owner::Solid(first), Owner::Solid(second)], SelectMode::Replace);
        editor.tie_to_new_entity("func_detail").unwrap();
        editor.select([Owner::Solid(second)], SelectMode::Replace);
        assert_eq!(editor.drop_to_floor(), Ok(1));
        assert_eq!(bounds(&editor, second).min.z, 16.0);
        assert_eq!(bounds(&editor, first).min.z, 200.0);
    }

    #[test]
    fn nothing_below_moves_nothing() {
        let mut editor = editor_with_floor();
        let brush = block(
            &mut editor,
            DVec3::new(1024.0, 0.0, 200.0),
            DVec3::new(1088.0, 64.0, 232.0),
        );
        assert_eq!(editor.drop_to_floor(), Ok(0));
        assert_eq!(bounds(&editor, brush).min.z, 200.0);
        assert_eq!(editor.message, "Nothing lies below the selection to drop it onto");
    }

    #[test]
    fn what_rests_already_stays() {
        let mut editor = editor_with_floor();
        block(
            &mut editor,
            DVec3::new(-128.0, -32.0, 16.0),
            DVec3::new(-64.0, 32.0, 48.0),
        );
        assert_eq!(editor.drop_to_floor(), Ok(0));
        assert_eq!(editor.message, "The selection already rests on what lies below it");
    }
}
