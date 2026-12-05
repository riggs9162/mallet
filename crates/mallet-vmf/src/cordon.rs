//! Hammer's cordon: a box that limits a compile to the part of the map inside it, so one
//! area can be compiled and tested without waiting for the rest.
//!
//! Hammer saves the cordon in one of two layouts and both are read and written here.
//! Older Hammers write one top-level `cordon` block with `mins`, `maxs` and `active`.
//! Hammers from Left 4 Dead onwards write a `cordons` block with an `active` switch and
//! one named `cordon` per box, each with its own `active` and a `box` holding `mins` and
//! `maxs`. A map keeps the layout it has; a map with neither gets the newer one.
//!
//! Mallet edits one cordon: the first of a `cordons` block. Further cordons and boxes are
//! kept as they are and left out of the compile.

use std::borrow::Cow;

use glam::DVec3;
use mallet_kv::{Block, Item, Pair};

use crate::build::box_solid;
use crate::edit::Edit;
use crate::geometry::{faces_bounds, solid_faces, Bounds};
use crate::{parse_vec3, Entity, EntityItem, IdAllocator, Solid, TopLevel, Vmf};

/// The name of the block newer Hammers keep cordons in.
pub const CORDONS_BLOCK: &str = "cordons";
/// The name of the block older Hammers keep the one cordon in, and of each cordon inside
/// a `cordons` block.
pub const CORDON_BLOCK: &str = "cordon";
/// Half the side of the cube around the origin a map's first cordon starts as, like
/// Hammer's.
pub const DEFAULT_HALF_SIZE: f64 = 1024.0;
/// How thick the brushes that seal a cordoned compile are.
pub const WALL_THICKNESS: f64 = 16.0;
/// The material Hammer gives the brushes that seal a cordoned compile.
pub const DEFAULT_MATERIAL: &str = "TOOLS/TOOLSSKYBOX";

const BOX_BLOCK: &str = "box";
const DEFAULT_NAME: &str = "cordon";

/// A map's cordon: the box, and whether compiles are limited to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cordon {
    /// The box that is compiled.
    pub bounds: Bounds,
    /// Whether the cordon is switched on.
    pub active: bool,
}

impl Default for Cordon {
    fn default() -> Self {
        Self {
            bounds: Bounds {
                min: DVec3::splat(-DEFAULT_HALF_SIZE),
                max: DVec3::splat(DEFAULT_HALF_SIZE),
            },
            active: false,
        }
    }
}

/// The map's cordon, in either layout. `None` when the map has none, or its box has no
/// volume, as the inside-out box Hammer writes for a cordon that was never set has.
pub fn cordon(vmf: &Vmf) -> Option<Cordon> {
    if let Some(cordons) = vmf.block(CORDONS_BLOCK) {
        let first = cordons.blocks_named(CORDON_BLOCK).next()?;
        let bounds = box_bounds(first.blocks_named(BOX_BLOCK).next()?)?;
        let active = flag(cordons, false) && flag(first, true);
        return Some(Cordon { bounds, active });
    }
    let legacy = vmf.block(CORDON_BLOCK)?;
    Some(Cordon {
        bounds: box_bounds(legacy)?,
        active: flag(legacy, false),
    })
}

/// The box of the map's cordon while it is switched on: what a compile takes and the
/// views show.
pub fn active_bounds(vmf: &Vmf) -> Option<Bounds> {
    cordon(vmf).filter(|cordon| cordon.active).map(|cordon| cordon.bounds)
}

/// The edit that makes `cordon` the map's cordon, in the layout the map already uses.
/// Switching the cordon on also switches on the first cordon of a `cordons` block, so
/// the box that is shown is the one that compiles.
pub fn set_cordon(vmf: &Vmf, cordon: &Cordon) -> Edit {
    let active = if cordon.active { "1" } else { "0" };
    let bounds = normalised(&cordon.bounds);
    if vmf.block(CORDONS_BLOCK).is_none() {
        if let Some(legacy) = vmf.block(CORDON_BLOCK) {
            let mut block = legacy.clone();
            set_box(&mut block, &bounds);
            set_pair(&mut block, "active", active);
            return Edit::SetCordons(Some(block));
        }
    }
    let mut block = vmf
        .block(CORDONS_BLOCK)
        .cloned()
        .unwrap_or_else(|| Block::new(CORDONS_BLOCK));
    set_pair(&mut block, "active", active);
    if child_mut(&mut block, CORDON_BLOCK).is_none() {
        let mut first = Block::new(CORDON_BLOCK);
        first.push_pair("name", DEFAULT_NAME);
        first.push_pair("active", "1");
        block.push_block(first);
    }
    let first = child_mut(&mut block, CORDON_BLOCK).expect("the cordon was found or added");
    if cordon.active {
        set_pair(first, "active", "1");
    }
    if child_mut(first, BOX_BLOCK).is_none() {
        first.push_block(Block::new(BOX_BLOCK));
    }
    set_box(child_mut(first, BOX_BLOCK).expect("the box was found or added"), &bounds);
    Edit::SetCordons(Some(block))
}

/// The map as a cordoned compile reads it: brushes and entities outside the cordon are
/// left out, six brushes of `material` seal the box so the cut does not leak, and the
/// cordon itself is switched off so a compiler that knows cordons does not apply it
/// again. The sealing brushes take ids the whole map does not use, so nothing that is
/// kept can name one of them by mistake. Borrows the map when its cordon is off or
/// missing.
///
/// As in Hammer, a brush that reaches into the box stays whole, a brush entity stays
/// whole when any of its brushes does, and a point entity stays when its origin is inside
/// the box. An entity without an origin stays.
pub fn cordoned<'a>(vmf: &'a Vmf, material: &str) -> Cow<'a, Vmf> {
    let Some(bounds) = active_bounds(vmf) else {
        return Cow::Borrowed(vmf);
    };
    let mut ids = IdAllocator::for_map(vmf);
    let mut cut = vmf.clone();
    cut.items.retain_mut(|item| match item {
        TopLevel::World(world) => {
            world.items.retain(|item| match item {
                EntityItem::Solid(solid) => solid_reaches(solid, &bounds),
                _ => true,
            });
            true
        }
        TopLevel::Entity(entity) => entity_reaches(entity, &bounds),
        _ => true,
    });
    let walls: Vec<Solid> = wall_boxes(&bounds)
        .iter()
        .filter_map(|wall| box_solid(wall.min, wall.max, material, &mut ids))
        .collect();
    if let Some(TopLevel::World(world)) = cut.items.iter_mut().find(|item| matches!(item, TopLevel::World(_))) {
        world.items.extend(walls.into_iter().map(EntityItem::Solid));
    }
    for item in &mut cut.items {
        if let TopLevel::Other(block) = item {
            if block.name.eq_ignore_ascii_case(CORDONS_BLOCK) || block.name.eq_ignore_ascii_case(CORDON_BLOCK) {
                set_pair(block, "active", "0");
            }
        }
    }
    cut.forget_positions();
    Cow::Owned(cut)
}

/// The six slabs around `bounds` that seal a cordoned compile: floor, ceiling and four
/// walls, [`WALL_THICKNESS`] thick, meeting without overlapping.
pub fn wall_boxes(bounds: &Bounds) -> [Bounds; 6] {
    let (min, max) = (bounds.min, bounds.max);
    let outer_min = min - DVec3::splat(WALL_THICKNESS);
    let outer_max = max + DVec3::splat(WALL_THICKNESS);
    let slab = |min: DVec3, max: DVec3| Bounds { min, max };
    [
        slab(outer_min, DVec3::new(outer_max.x, outer_max.y, min.z)),
        slab(DVec3::new(outer_min.x, outer_min.y, max.z), outer_max),
        slab(
            DVec3::new(outer_min.x, outer_min.y, min.z),
            DVec3::new(min.x, outer_max.y, max.z),
        ),
        slab(
            DVec3::new(max.x, outer_min.y, min.z),
            DVec3::new(outer_max.x, outer_max.y, max.z),
        ),
        slab(DVec3::new(min.x, outer_min.y, min.z), DVec3::new(max.x, min.y, max.z)),
        slab(DVec3::new(min.x, max.y, min.z), DVec3::new(max.x, outer_max.y, max.z)),
    ]
}

/// Whether two boxes share some volume. Boxes that only touch do not.
pub fn boxes_overlap(a: &Bounds, b: &Bounds) -> bool {
    a.min.cmplt(b.max).all() && b.min.cmplt(a.max).all()
}

/// Whether a point is inside a box or on its surface.
pub fn box_contains(bounds: &Bounds, point: DVec3) -> bool {
    point.cmpge(bounds.min).all() && point.cmple(bounds.max).all()
}

/// Whether a brush reaches into the box. A brush without a shape is kept, so the
/// compiler still reports it.
pub fn solid_reaches(solid: &Solid, bounds: &Bounds) -> bool {
    let own = faces_bounds(&solid_faces(solid));
    own.is_empty() || boxes_overlap(&own, bounds)
}

/// Whether an entity belongs to what the box holds: a brush entity when any of its
/// brushes reaches into the box, a point entity when its origin is inside it, and an
/// entity without an origin always.
pub fn entity_reaches(entity: &Entity, bounds: &Bounds) -> bool {
    let mut solids = entity.solids().peekable();
    if solids.peek().is_some() {
        return solids.any(|solid| solid_reaches(solid, bounds));
    }
    entity.origin().is_none_or(|origin| box_contains(bounds, origin))
}

fn box_bounds(block: &Block) -> Option<Bounds> {
    let bounds = Bounds {
        min: parse_vec3(block.get("mins")?)?,
        max: parse_vec3(block.get("maxs")?)?,
    };
    bounds.min.cmplt(bounds.max).all().then_some(bounds)
}

fn set_box(block: &mut Block, bounds: &Bounds) {
    set_pair(block, "mins", &format_corner(bounds.min));
    set_pair(block, "maxs", &format_corner(bounds.max));
}

fn normalised(bounds: &Bounds) -> Bounds {
    Bounds {
        min: bounds.min.min(bounds.max),
        max: bounds.min.max(bounds.max),
    }
}

fn format_corner(point: DVec3) -> String {
    format!("({} {} {})", point.x, point.y, point.z)
}

/// A block's `active` switch, or `missing` when it has none.
fn flag(block: &Block, missing: bool) -> bool {
    block.get("active").map_or(missing, |value| value.trim() != "0")
}

fn set_pair(block: &mut Block, key: &str, value: &str) {
    let existing = block.items.iter_mut().find_map(|item| match item {
        Item::Pair(pair) if pair.key.eq_ignore_ascii_case(key) => Some(pair),
        _ => None,
    });
    match existing {
        Some(pair) => pair.value = value.to_owned(),
        None => block.items.push(Item::Pair(Pair::new(key, value))),
    }
}

fn child_mut<'a>(block: &'a mut Block, name: &str) -> Option<&'a mut Block> {
    block.items.iter_mut().find_map(|item| match item {
        Item::Block(child) if child.name.eq_ignore_ascii_case(name) => Some(child),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY: &str = "world\n{\n\t\"id\" \"1\"\n\t\"classname\" \"worldspawn\"\n}\ncordon\n{\n\t\"mins\" \"(-64 -64 -64)\"\n\t\"maxs\" \"(64 64 64)\"\n\t\"active\" \"1\"\n}\n";

    fn boxed(min: f64, max: f64) -> Bounds {
        Bounds {
            min: DVec3::splat(min),
            max: DVec3::splat(max),
        }
    }

    fn with_cordon(vmf: &mut Vmf, cordon: &Cordon) {
        set_cordon(vmf, cordon).apply(vmf).unwrap();
    }

    #[test]
    fn a_new_map_has_no_cordon_until_one_is_set() {
        let mut vmf = Vmf::new_map();
        assert_eq!(cordon(&vmf), None);
        let wanted = Cordon {
            bounds: boxed(-128.0, 256.0),
            active: true,
        };
        with_cordon(&mut vmf, &wanted);
        assert_eq!(cordon(&vmf), Some(wanted));
        let text = vmf.to_text();
        assert!(text.contains("\"mins\" \"(-128 -128 -128)\""));
        assert!(text.contains("\"name\" \"cordon\""));
        assert_eq!(cordon(&Vmf::parse(&text).unwrap()), Some(wanted));
    }

    #[test]
    fn the_legacy_layout_is_read_and_kept() {
        let mut vmf = Vmf::parse(LEGACY).unwrap();
        assert_eq!(
            cordon(&vmf),
            Some(Cordon {
                bounds: boxed(-64.0, 64.0),
                active: true
            })
        );
        with_cordon(
            &mut vmf,
            &Cordon {
                bounds: boxed(-32.0, 32.0),
                active: false,
            },
        );
        assert!(vmf.block(CORDONS_BLOCK).is_none());
        assert_eq!(vmf.block(CORDON_BLOCK).unwrap().get("maxs"), Some("(32 32 32)"));
        assert!(!cordon(&vmf).unwrap().active);
    }

    #[test]
    fn setting_a_cordon_undoes_to_the_block_it_replaced() {
        let mut vmf = Vmf::new_map();
        let before = vmf.clone();
        let undo = set_cordon(&vmf, &Cordon::default()).apply(&mut vmf).unwrap();
        assert_ne!(vmf, before);
        undo.apply(&mut vmf).unwrap();
        assert_eq!(vmf, before);
    }

    #[test]
    fn an_inside_out_box_is_no_cordon() {
        let text = LEGACY
            .replace("(-64 -64 -64)", "(99999 99999 99999)")
            .replace("(64 64 64)", "(-99999 -99999 -99999)");
        assert_eq!(cordon(&Vmf::parse(&text).unwrap()), None);
    }

    #[test]
    fn a_cordoned_compile_keeps_what_reaches_inside_and_seals_the_box() {
        let mut vmf = Vmf::new_map();
        let mut ids = IdAllocator::for_map(&vmf);
        let inside = box_solid(DVec3::splat(-16.0), DVec3::splat(16.0), "DEV/A", &mut ids).unwrap();
        let straddling = box_solid(DVec3::new(48.0, 0.0, 0.0), DVec3::new(96.0, 16.0, 16.0), "DEV/B", &mut ids).unwrap();
        let outside = box_solid(DVec3::splat(200.0), DVec3::splat(264.0), "DEV/C", &mut ids).unwrap();
        let world = vmf.world().and_then(Entity::id).unwrap();
        for solid in [inside, straddling, outside] {
            Edit::AddSolid {
                entity: world,
                index: None,
                solid,
            }
            .apply(&mut vmf)
            .unwrap();
        }
        for (class, origin) in [("info_player_start", "0 0 0"), ("light", "500 0 0")] {
            let mut entity = Entity::default();
            entity.set("id", ids.object().to_string());
            entity.set("classname", class);
            entity.set("origin", origin);
            Edit::AddEntity { index: None, entity }.apply(&mut vmf).unwrap();
        }
        assert!(matches!(cordoned(&vmf, DEFAULT_MATERIAL), Cow::Borrowed(_)));
        with_cordon(
            &mut vmf,
            &Cordon {
                bounds: boxed(-64.0, 64.0),
                active: true,
            },
        );
        let cut = cordoned(&vmf, DEFAULT_MATERIAL);
        let materials: Vec<String> = cut
            .world()
            .unwrap()
            .solids()
            .map(|solid| solid.sides().next().unwrap().material.clone())
            .collect();
        assert_eq!(materials.iter().filter(|name| name.starts_with("DEV/")).count(), 2);
        assert!(!materials.iter().any(|name| name == "DEV/C"));
        assert_eq!(materials.iter().filter(|name| *name == DEFAULT_MATERIAL).count(), 6);
        let classes: Vec<&str> = cut.entities().map(Entity::classname).collect();
        assert_eq!(classes, ["info_player_start"]);
        assert!(!cordon(&cut).unwrap().active);
        assert!(cordon(&vmf).unwrap().active);
        let mut seen = std::collections::BTreeSet::new();
        assert!(cut.world().unwrap().solids().all(|solid| seen.insert(solid.id().unwrap())));
    }

    #[test]
    fn the_walls_enclose_the_box_without_overlapping() {
        let bounds = boxed(-64.0, 64.0);
        let walls = wall_boxes(&bounds);
        for (at, wall) in walls.iter().enumerate() {
            assert!(!boxes_overlap(wall, &bounds));
            assert!(walls[at + 1..].iter().all(|other| !boxes_overlap(wall, other)));
        }
        let volume: f64 = walls.iter().map(|wall| wall.size().element_product()).sum();
        assert_eq!(volume, 160.0_f64.powi(3) - 128.0_f64.powi(3));
    }
}
