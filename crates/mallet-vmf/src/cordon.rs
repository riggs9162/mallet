//! Hammer's cordons: boxes that limit a compile to the part of the map inside them, so one
//! area can be compiled and tested without waiting for the rest.
//!
//! Hammer saves cordons in one of two layouts and both are read and written here. Older
//! Hammers write one top-level `cordon` block with `mins`, `maxs` and `active`. Hammers
//! from Left 4 Dead onwards write a `cordons` block with an `active` switch for all of
//! them and one named `cordon` per entry, each with its own `active` and a `box` holding
//! `mins` and `maxs`. A map keeps the layout it has for as long as that layout can hold
//! what the map needs: the older one holds a single cordon that is always switched on, so
//! a second cordon, another name or switching that one off moves the map to the newer
//! layout. A map with neither gets the newer one.
//!
//! A cordon is known by its place in the list, since Hammer gives every cordon the same
//! name until the mapper changes it. A cordon may hold several boxes; all of them count
//! in a compile, and the first is the one that is edited.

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
/// The name Hammer gives a cordon until the mapper changes it.
pub const DEFAULT_NAME: &str = "cordon";

const BOX_BLOCK: &str = "box";

/// One of a map's cordons.
#[derive(Debug, Clone, PartialEq)]
pub struct Cordon {
    /// The name the cordon is listed under.
    pub name: String,
    /// The cordon's box: the first one when it has several, and Hammer's first cordon
    /// when it has none with a volume.
    pub bounds: Bounds,
    /// Whether this cordon is switched on. It only takes part in a compile while the
    /// map's cordons are switched on as well.
    pub active: bool,
    /// The cordon's further boxes, which count in a compile like the first.
    pub extra: Vec<Bounds>,
}

impl Default for Cordon {
    fn default() -> Self {
        Self {
            name: DEFAULT_NAME.to_owned(),
            bounds: Bounds {
                min: DVec3::splat(-DEFAULT_HALF_SIZE),
                max: DVec3::splat(DEFAULT_HALF_SIZE),
            },
            active: true,
            extra: Vec::new(),
        }
    }
}

/// A map's cordons, and the switch that turns all of them on and off.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cordons {
    /// Whether cordons are switched on: Hammer's Toggle Cordon State.
    pub enabled: bool,
    /// The cordons, in the order the map keeps them.
    pub list: Vec<Cordon>,
}

/// One change to a map's cordons. See [`change`].
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Switches all cordons on or off.
    Enable(bool),
    /// Adds a cordon after the others.
    Add(Cordon),
    /// Removes the cordon at this place in the list.
    Remove(usize),
    /// Gives the cordon at this place in the list this name, box and switch. Its further
    /// boxes are kept as they are.
    Set(usize, Cordon),
}

/// The map's cordons, in either layout. The older layout's cordon with a box that has no
/// volume, as Hammer writes for a cordon that was never set, is no cordon.
pub fn cordons(vmf: &Vmf) -> Cordons {
    let Some(block) = draft(vmf) else {
        return Cordons::default();
    };
    Cordons {
        enabled: flag(&block, false),
        list: block.blocks_named(CORDON_BLOCK).map(read_cordon).collect(),
    }
}

/// The boxes a compile is limited to and the views show: every box of every cordon that
/// is switched on, while cordons are switched on. Empty when the whole map compiles.
pub fn active_boxes(vmf: &Vmf) -> Vec<Bounds> {
    let Some(block) = draft(vmf) else {
        return Vec::new();
    };
    if !flag(&block, false) {
        return Vec::new();
    }
    block
        .blocks_named(CORDON_BLOCK)
        .filter(|cordon| flag(cordon, true))
        .flat_map(|cordon| cordon.blocks_named(BOX_BLOCK).filter_map(box_bounds))
        .collect()
}

/// The edit that makes `changes` to the map's cordons, in order, as one step. `None`
/// when a change names a cordon the map does not have. Everything the changes do not
/// name is kept as the map has it, and removing the last cordon switches cordons off.
pub fn change(vmf: &Vmf, changes: &[Change]) -> Option<Edit> {
    let mut block = draft(vmf).unwrap_or_else(|| Block::new(CORDONS_BLOCK));
    if block.get("active").is_none() {
        set_pair(&mut block, "active", "0");
    }
    for change in changes {
        match change {
            Change::Enable(enabled) => set_pair(&mut block, "active", switch(*enabled)),
            Change::Add(cordon) => {
                let mut added = Block::new(CORDON_BLOCK);
                write_cordon(&mut added, cordon);
                block.push_block(added);
            }
            Change::Remove(index) => {
                let at = cordon_position(&block, *index)?;
                block.items.remove(at);
            }
            Change::Set(index, cordon) => {
                let at = cordon_position(&block, *index)?;
                if let Item::Block(existing) = &mut block.items[at] {
                    write_cordon(existing, cordon);
                }
            }
        }
    }
    if block.blocks_named(CORDON_BLOCK).next().is_none() {
        set_pair(&mut block, "active", "0");
    }
    Some(Edit::SetCordons(Some(legacy_form(vmf, &block).unwrap_or(block))))
}

/// The map as a cordoned compile reads it: brushes and entities outside every cordon
/// that is switched on are left out, brushes of `material` seal the boxes so the cut does
/// not leak, and the cordons themselves are switched off so a compiler that knows cordons
/// does not apply them again. The sealing brushes take ids the whole map does not use, so
/// nothing that is kept can name one of them by mistake. Borrows the map when no cordon
/// is in effect.
///
/// As in Hammer, a brush that reaches into a box stays whole, a brush entity stays whole
/// when any of its brushes does, and a point entity stays when its origin is inside a
/// box. An entity without an origin stays.
pub fn cordoned<'a>(vmf: &'a Vmf, material: &str) -> Cow<'a, Vmf> {
    let boxes = active_boxes(vmf);
    if boxes.is_empty() {
        return Cow::Borrowed(vmf);
    }
    let mut ids = IdAllocator::for_map(vmf);
    let mut cut = vmf.clone();
    cut.items.retain_mut(|item| match item {
        TopLevel::World(world) => {
            world.items.retain(|item| match item {
                EntityItem::Solid(solid) => solid_reaches(solid, &boxes),
                _ => true,
            });
            true
        }
        TopLevel::Entity(entity) => entity_reaches(entity, &boxes),
        _ => true,
    });
    let walls: Vec<Solid> = sealing_boxes(&boxes)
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

/// The slabs that seal a cordoned compile of `boxes`: the six around each box, less the
/// parts inside another box, so boxes that overlap or touch stay open to each other.
pub fn sealing_boxes(boxes: &[Bounds]) -> Vec<Bounds> {
    let mut walls = Vec::new();
    for (at, bounds) in boxes.iter().enumerate() {
        let mut pieces = wall_boxes(bounds).to_vec();
        for (other_at, other) in boxes.iter().enumerate() {
            if other_at != at {
                pieces = pieces.iter().flat_map(|piece| without(piece, other)).collect();
            }
        }
        walls.extend(pieces);
    }
    walls
}

/// What is left of `piece` outside `cut`, as boxes that do not overlap.
fn without(piece: &Bounds, cut: &Bounds) -> Vec<Bounds> {
    if !boxes_overlap(piece, cut) {
        return vec![*piece];
    }
    let mut rest = *piece;
    let mut left = Vec::new();
    for axis in 0..3 {
        if rest.min[axis] < cut.min[axis] {
            let mut below = rest;
            below.max[axis] = cut.min[axis];
            left.push(below);
            rest.min[axis] = cut.min[axis];
        }
        if rest.max[axis] > cut.max[axis] {
            let mut above = rest;
            above.min[axis] = cut.max[axis];
            left.push(above);
            rest.max[axis] = cut.max[axis];
        }
    }
    left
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

/// Whether a brush reaches into one of the boxes. A brush without a shape is kept, so
/// the compiler still reports it.
pub fn solid_reaches(solid: &Solid, boxes: &[Bounds]) -> bool {
    let own = faces_bounds(&solid_faces(solid));
    own.is_empty() || boxes.iter().any(|bounds| boxes_overlap(&own, bounds))
}

/// Whether an entity belongs to what the boxes hold: a brush entity when any of its
/// brushes reaches into one, a point entity when its origin is inside one, and an entity
/// without an origin always.
pub fn entity_reaches(entity: &Entity, boxes: &[Bounds]) -> bool {
    let mut solids = entity.solids().peekable();
    if solids.peek().is_some() {
        return solids.any(|solid| solid_reaches(solid, boxes));
    }
    entity
        .origin()
        .is_none_or(|origin| boxes.iter().any(|bounds| box_contains(bounds, origin)))
}

/// The map's cordons as a `cordons` block, whichever layout the map keeps them in.
/// `None` when the map has neither block.
fn draft(vmf: &Vmf) -> Option<Block> {
    if let Some(block) = vmf.block(CORDONS_BLOCK) {
        return Some(block.clone());
    }
    let legacy = vmf.block(CORDON_BLOCK)?;
    let mut block = Block::new(CORDONS_BLOCK);
    block.push_pair("active", switch(flag(legacy, false)));
    if let Some(bounds) = box_bounds(legacy) {
        let mut cordon = Block::new(CORDON_BLOCK);
        write_cordon(
            &mut cordon,
            &Cordon {
                bounds,
                ..Cordon::default()
            },
        );
        block.push_block(cordon);
    }
    Some(block)
}

/// `block` in the older layout, when the map uses that layout and it can hold what
/// `block` does: one cordon with Hammer's name that is switched on.
fn legacy_form(vmf: &Vmf, block: &Block) -> Option<Block> {
    if vmf.block(CORDONS_BLOCK).is_some() {
        return None;
    }
    let mut legacy = vmf.block(CORDON_BLOCK)?.clone();
    let mut list = block.blocks_named(CORDON_BLOCK).map(read_cordon);
    let only = list.next().filter(|_| list.next().is_none())?;
    if !only.active || only.name != DEFAULT_NAME {
        return None;
    }
    set_box(&mut legacy, &only.bounds);
    set_pair(&mut legacy, "active", switch(flag(block, false)));
    Some(legacy)
}

fn read_cordon(block: &Block) -> Cordon {
    let mut boxes = block.blocks_named(BOX_BLOCK).filter_map(box_bounds);
    Cordon {
        name: block.get("name").unwrap_or(DEFAULT_NAME).to_owned(),
        bounds: boxes.next().unwrap_or(Cordon::default().bounds),
        active: flag(block, true),
        extra: boxes.collect(),
    }
}

/// Writes a cordon's name, switch and first box into its block, keeping whatever else
/// the block holds.
fn write_cordon(block: &mut Block, cordon: &Cordon) {
    set_pair(block, "name", &cordon.name);
    set_pair(block, "active", switch(cordon.active));
    let valid = block
        .items
        .iter_mut()
        .filter_map(|item| match item {
            Item::Block(child) if child.name.eq_ignore_ascii_case(BOX_BLOCK) => Some(child),
            _ => None,
        })
        .find(|child| box_bounds(child).is_some());
    let bounds = normalised(&cordon.bounds);
    match valid {
        Some(first) => set_box(first, &bounds),
        None => {
            if child_mut(block, BOX_BLOCK).is_none() {
                block.push_block(Block::new(BOX_BLOCK));
            }
            set_box(child_mut(block, BOX_BLOCK).expect("the box was found or added"), &bounds);
        }
    }
}

/// Where in `block` the cordon at `index` of the list is.
fn cordon_position(block: &Block, index: usize) -> Option<usize> {
    block
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| matches!(item, Item::Block(child) if child.name.eq_ignore_ascii_case(CORDON_BLOCK)))
        .map(|(at, _)| at)
        .nth(index)
}

fn switch(on: bool) -> &'static str {
    if on {
        "1"
    } else {
        "0"
    }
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
    const SEVERAL: &str = "world\n{\n\t\"id\" \"1\"\n\t\"classname\" \"worldspawn\"\n}\ncordons\n{\n\t\"active\" \"1\"\n\tcordon\n\t{\n\t\t\"name\" \"yard\"\n\t\t\"active\" \"1\"\n\t\t\"custom\" \"kept\"\n\t\tbox\n\t\t{\n\t\t\t\"mins\" \"(-64 -64 -64)\"\n\t\t\t\"maxs\" \"(64 64 64)\"\n\t\t}\n\t\tbox\n\t\t{\n\t\t\t\"mins\" \"(64 -64 -64)\"\n\t\t\t\"maxs\" \"(128 64 64)\"\n\t\t}\n\t}\n\tcordon\n\t{\n\t\t\"name\" \"hall\"\n\t\t\"active\" \"0\"\n\t\tbox\n\t\t{\n\t\t\t\"mins\" \"(512 512 512)\"\n\t\t\t\"maxs\" \"(768 768 768)\"\n\t\t}\n\t}\n}\n";

    fn boxed(min: f64, max: f64) -> Bounds {
        Bounds {
            min: DVec3::splat(min),
            max: DVec3::splat(max),
        }
    }

    fn named(name: &str, min: f64, max: f64) -> Cordon {
        Cordon {
            name: name.to_owned(),
            bounds: boxed(min, max),
            ..Cordon::default()
        }
    }

    fn make(vmf: &mut Vmf, changes: &[Change]) -> Edit {
        change(vmf, changes).unwrap().apply(vmf).unwrap()
    }

    #[test]
    fn a_new_map_has_no_cordon_until_one_is_added() {
        let mut vmf = Vmf::new_map();
        assert_eq!(cordons(&vmf), Cordons::default());
        let wanted = named("cordon", -128.0, 256.0);
        make(&mut vmf, &[Change::Add(wanted.clone()), Change::Enable(true)]);
        let expected = Cordons {
            enabled: true,
            list: vec![wanted],
        };
        assert_eq!(cordons(&vmf), expected);
        assert_eq!(active_boxes(&vmf), [boxed(-128.0, 256.0)]);
        let text = vmf.to_text();
        assert!(text.contains("\"mins\" \"(-128 -128 -128)\""));
        assert!(text.contains("\"name\" \"cordon\""));
        assert_eq!(cordons(&Vmf::parse(&text).unwrap()), expected);
    }

    #[test]
    fn the_legacy_layout_is_kept_while_it_can_hold_the_cordon() {
        let mut vmf = Vmf::parse(LEGACY).unwrap();
        assert_eq!(
            cordons(&vmf),
            Cordons {
                enabled: true,
                list: vec![named("cordon", -64.0, 64.0)]
            }
        );
        make(&mut vmf, &[Change::Set(0, named("cordon", -32.0, 32.0)), Change::Enable(false)]);
        assert!(vmf.block(CORDONS_BLOCK).is_none());
        assert_eq!(vmf.block(CORDON_BLOCK).unwrap().get("maxs"), Some("(32 32 32)"));
        assert!(!cordons(&vmf).enabled);
        assert!(active_boxes(&vmf).is_empty());
    }

    #[test]
    fn a_second_cordon_moves_a_legacy_map_to_the_newer_layout_and_undoes() {
        let mut vmf = Vmf::parse(LEGACY).unwrap();
        let before = vmf.clone();
        let undo = make(&mut vmf, &[Change::Add(named("hall", 128.0, 256.0))]);
        assert!(vmf.block(CORDON_BLOCK).is_none());
        let read = cordons(&vmf);
        assert!(read.enabled);
        assert_eq!(read.list, [named("cordon", -64.0, 64.0), named("hall", 128.0, 256.0)]);
        undo.apply(&mut vmf).unwrap();
        assert_eq!(vmf, before);
        assert_eq!(vmf.to_text().replace("\r\n", "\n"), LEGACY);
    }

    #[test]
    fn an_inside_out_legacy_box_is_no_cordon() {
        let text = LEGACY
            .replace("(-64 -64 -64)", "(99999 99999 99999)")
            .replace("(64 64 64)", "(-99999 -99999 -99999)");
        let mut vmf = Vmf::parse(&text).unwrap();
        assert!(cordons(&vmf).list.is_empty());
        assert!(active_boxes(&vmf).is_empty());
        make(&mut vmf, &[Change::Add(named("cordon", -8.0, 8.0))]);
        assert_eq!(cordons(&vmf).list, [named("cordon", -8.0, 8.0)]);
        assert!(vmf.block(CORDONS_BLOCK).is_none());
    }

    #[test]
    fn every_box_of_every_cordon_that_is_on_counts() {
        let mut vmf = Vmf::parse(SEVERAL).unwrap();
        let read = cordons(&vmf);
        assert_eq!(read.list.len(), 2);
        assert_eq!(read.list[0].extra.len(), 1);
        assert!(!read.list[1].active);
        assert_eq!(active_boxes(&vmf).len(), 2);
        make(&mut vmf, &[Change::Set(1, Cordon { active: true, ..read.list[1].clone() })]);
        assert_eq!(active_boxes(&vmf).len(), 3);
        make(&mut vmf, &[Change::Enable(false)]);
        assert!(active_boxes(&vmf).is_empty());
    }

    #[test]
    fn changing_one_cordon_leaves_the_others_as_they_were() {
        let mut vmf = Vmf::parse(SEVERAL).unwrap();
        let mut hall = cordons(&vmf).list[1].clone();
        hall.name = "great hall".to_owned();
        hall.bounds = boxed(0.0, 16.0);
        make(&mut vmf, &[Change::Set(1, hall)]);
        let expected = SEVERAL
            .replace("\"hall\"", "\"great hall\"")
            .replace("(512 512 512)", "(0 0 0)")
            .replace("(768 768 768)", "(16 16 16)");
        assert_eq!(vmf.to_text().replace("\r\n", "\n"), expected);
        assert!(change(&vmf, &[Change::Remove(2)]).is_none());
        make(&mut vmf, &[Change::Remove(0)]);
        assert_eq!(cordons(&vmf).list.len(), 1);
        assert!(!vmf.to_text().contains("yard"));
        assert!(cordons(&vmf).enabled);
        make(&mut vmf, &[Change::Remove(0)]);
        assert_eq!(cordons(&vmf), Cordons::default());
    }

    #[test]
    fn a_cordoned_compile_keeps_what_reaches_inside_and_seals_the_box() {
        let mut vmf = Vmf::new_map();
        let mut ids = IdAllocator::for_map(&vmf);
        let inside = box_solid(DVec3::splat(-16.0), DVec3::splat(16.0), "DEV/A", &mut ids).unwrap();
        let straddling = box_solid(DVec3::new(48.0, 0.0, 0.0), DVec3::new(96.0, 16.0, 16.0), "DEV/B", &mut ids).unwrap();
        let outside = box_solid(DVec3::splat(200.0), DVec3::splat(264.0), "DEV/C", &mut ids).unwrap();
        let second = box_solid(DVec3::splat(600.0), DVec3::splat(616.0), "DEV/D", &mut ids).unwrap();
        let world = vmf.world().and_then(Entity::id).unwrap();
        for solid in [inside, straddling, outside, second] {
            Edit::AddSolid {
                entity: world,
                index: None,
                solid,
            }
            .apply(&mut vmf)
            .unwrap();
        }
        for (class, origin) in [("info_player_start", "0 0 0"), ("light", "500 0 0"), ("light_spot", "608 608 608")] {
            let mut entity = Entity::default();
            entity.set("id", ids.object().to_string());
            entity.set("classname", class);
            entity.set("origin", origin);
            Edit::AddEntity { index: None, entity }.apply(&mut vmf).unwrap();
        }
        assert!(matches!(cordoned(&vmf, DEFAULT_MATERIAL), Cow::Borrowed(_)));
        make(&mut vmf, &[Change::Add(named("cordon", -64.0, 64.0))]);
        assert!(matches!(cordoned(&vmf, DEFAULT_MATERIAL), Cow::Borrowed(_)));
        make(&mut vmf, &[Change::Enable(true)]);
        let materials = |cut: &Vmf| -> Vec<String> {
            cut.world()
                .unwrap()
                .solids()
                .map(|solid| solid.sides().next().unwrap().material.clone())
                .collect()
        };
        let cut = cordoned(&vmf, DEFAULT_MATERIAL);
        let kept = materials(&cut);
        assert_eq!(kept.iter().filter(|name| name.starts_with("DEV/")).count(), 2);
        assert!(!kept.iter().any(|name| name == "DEV/C" || name == "DEV/D"));
        assert_eq!(kept.iter().filter(|name| *name == DEFAULT_MATERIAL).count(), 6);
        let classes: Vec<&str> = cut.entities().map(Entity::classname).collect();
        assert_eq!(classes, ["info_player_start"]);
        assert!(!cordons(&cut).enabled);
        assert!(cordons(&vmf).enabled);

        make(&mut vmf, &[Change::Add(named("far", 560.0, 640.0))]);
        let cut = cordoned(&vmf, DEFAULT_MATERIAL);
        let kept = materials(&cut);
        assert!(kept.iter().any(|name| name == "DEV/D") && !kept.iter().any(|name| name == "DEV/C"));
        assert_eq!(kept.iter().filter(|name| *name == DEFAULT_MATERIAL).count(), 12);
        let classes: Vec<&str> = cut.entities().map(Entity::classname).collect();
        assert_eq!(classes, ["info_player_start", "light_spot"]);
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

    #[test]
    fn boxes_that_overlap_or_touch_are_sealed_as_one_space() {
        let first = boxed(-64.0, 64.0);
        let overlapping = Bounds {
            min: DVec3::new(0.0, -32.0, -32.0),
            max: DVec3::new(256.0, 32.0, 32.0),
        };
        let touching = Bounds {
            min: DVec3::new(-64.0, 64.0, -64.0),
            max: DVec3::new(64.0, 192.0, 64.0),
        };
        let boxes = [first, overlapping, touching];
        let walls = sealing_boxes(&boxes);
        assert!(walls.len() > 12);
        for wall in &walls {
            assert!(wall.size().min_element() > 0.0);
            assert!(boxes.iter().all(|bounds| !boxes_overlap(wall, bounds)));
        }
        let covers = |point: DVec3| walls.iter().any(|wall| box_contains(wall, point));
        assert!(covers(DVec3::new(-72.0, 0.0, 0.0)));
        assert!(covers(DVec3::new(264.0, 0.0, 0.0)));
        assert!(covers(DVec3::new(128.0, 40.0, 0.0)));
        assert!(covers(DVec3::new(0.0, 200.0, 0.0)));
        assert!(!covers(DVec3::new(32.0, 0.0, 0.0)));
        assert!(!covers(DVec3::new(0.0, 72.0, 0.0)));
    }
}
