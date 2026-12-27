//! Reversible edits and an undo history.
//!
//! Every change to a map, whether it comes from the editor UI or from an automation client
//! such as an MCP server, is expressed as an [`Edit`]. Applying an edit returns its inverse,
//! which is what makes undo and redo work the same way for every caller.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::error::Error;
use std::fmt;

use glam::{DMat4, DVec3};

use crate::geometry::Bounds;
use crate::io::has_unsafe_text;
use crate::kv::{clean_text, is_unsafe_text, Block, Item, Pair};
use crate::transform::{self, TextureLock};
use crate::{Connection, Entity, EntityItem, Solid, SolidItem, TopLevel, Vmf, WORLD_CLASS};

/// One reversible change to a map.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// Sets a key on the entity with the given id, adding it if missing.
    SetKey {
        /// Target entity id; the world has id 1 in maps Hammer saves.
        entity: u32,
        /// Key name.
        key: String,
        /// New value.
        value: String,
    },
    /// Removes a key from the entity with the given id.
    ///
    /// Undoing a removal re-adds the key after the entity's last key, so its position in
    /// the file may change.
    RemoveKey {
        /// Target entity id.
        entity: u32,
        /// Key name.
        key: String,
    },
    /// Replaces all keys of the entity with the given id, names and values alike. The new
    /// keys take the places of the old ones, in order.
    ReplaceKeys {
        /// Target entity id.
        entity: u32,
        /// The new keys, in file order.
        keys: Vec<Pair>,
    },
    /// Replaces all outputs of the entity with the given id.
    SetConnections {
        /// Target entity id.
        entity: u32,
        /// The new outputs, in order.
        connections: Vec<Connection>,
    },
    /// Adds a brush to the world or to a brush entity.
    AddSolid {
        /// Owning entity id; use the world's id for world brushes.
        entity: u32,
        /// Position among the entity's items, or `None` to add it after its last brush.
        index: Option<usize>,
        /// The brush, which must already have unique ids.
        solid: Solid,
    },
    /// Removes the brush with the given id from whichever entity owns it.
    RemoveSolid {
        /// Brush id.
        solid: u32,
    },
    /// Adds an entity.
    AddEntity {
        /// Position among the map's top-level items, or `None` to add it after the last entity.
        index: Option<usize>,
        /// The entity, which must already have unique ids.
        entity: Entity,
    },
    /// Removes the entity with the given id. The world cannot be removed.
    RemoveEntity {
        /// Entity id.
        entity: u32,
    },
    /// Adds a block other than a brush, such as a world `group`, to the world or an entity.
    AddBlock {
        /// Owning entity id; use the world's id for world blocks.
        entity: u32,
        /// Position among the entity's items, or `None` to add it after the last item.
        index: Option<usize>,
        /// The block.
        block: Block,
    },
    /// Removes the block at `index` among an entity's items. The item there must be a
    /// block other than a brush.
    RemoveBlock {
        /// Owning entity id.
        entity: u32,
        /// Position among the entity's items.
        index: usize,
    },
    /// Moves brushes with texture lock. Entity origins are moved with [`Edit::SetKey`].
    Translate {
        /// Brush ids.
        solids: Vec<u32>,
        /// Distance to move.
        offset: DVec3,
    },
    /// Stretches brushes so that the box `from` maps onto the box `to`, as when dragging a
    /// selection handle. Undoing restores the original brushes exactly.
    Rescale {
        /// Brush ids.
        solids: Vec<u32>,
        /// The box before resizing, normally the selection's bounds.
        from: Bounds,
        /// The box after resizing.
        to: Bounds,
    },
    /// Applies an affine transform to brushes: rotating, scaling, skewing or mirroring
    /// them, with textures following as `lock` says. Undoing restores the original
    /// brushes exactly. Entity origins and angles are changed with [`Edit::SetKey`].
    Transform {
        /// Brush ids.
        solids: Vec<u32>,
        /// The transform, which must not flatten the brushes.
        matrix: DMat4,
        /// How textures follow the brushes.
        lock: TextureLock,
    },
    /// Replaces brushes with new versions that have the same ids. This is how resizes are
    /// undone without rounding errors.
    ReplaceSolids(Vec<Solid>),
    /// Hides brushes and entities, or shows them again. A hidden object is wrapped in a
    /// `hidden` block where it stands, as Hammer writes it: the map keeps and saves it,
    /// but it leaves the editor's views and selection until shown again. Ids already in
    /// the requested state are left alone. Undoing puts the same objects back.
    SetHidden {
        /// Brush ids.
        solids: Vec<u32>,
        /// Entity ids. The world cannot be hidden.
        entities: Vec<u32>,
        /// Whether the objects become hidden (`true`) or visible (`false`).
        hidden: bool,
    },
    /// Replaces the `editor` blocks of brushes and entities, which hold their colour, their
    /// group and their VisGroups. `None` removes the block. Hidden objects are changed
    /// where they are kept, without showing them.
    SetEditors {
        /// Brush ids, each with its new `editor` block.
        solids: Vec<(u32, Option<Block>)>,
        /// Entity ids, each with its new `editor` block.
        entities: Vec<(u32, Option<Block>)>,
    },
    /// Replaces the map's `visgroups` block, the list of its VisGroups. `None` removes it.
    SetVisGroups(Option<Block>),
    /// Replaces the map's cordon block, whichever of `cordons` and `cordon` it has, with
    /// this one. `None` removes it. See [`crate::cordon`].
    SetCordons(Option<Block>),
    /// Several edits applied in order and undone in reverse as a single step.
    Batch(Vec<Edit>),
}

/// The position of the first top-level block with one of these names.
fn top_block_position(vmf: &Vmf, names: &[&str]) -> Option<usize> {
    vmf.items.iter().position(|item| {
        matches!(item, TopLevel::Other(block) if names.iter().any(|name| block.name.eq_ignore_ascii_case(name)))
    })
}

/// Puts `block` where the first top-level block with one of `names` is, or at
/// `insert_at` when the map has none, and returns the block it replaced. `None` removes
/// the block instead.
fn replace_top_block(
    vmf: &mut Vmf,
    names: &[&str],
    block: &Option<Block>,
    insert_at: impl FnOnce(&Vmf) -> usize,
) -> Option<Block> {
    match (top_block_position(vmf, names), block) {
        (Some(index), Some(block)) => match std::mem::replace(&mut vmf.items[index], TopLevel::Other(block.clone())) {
            TopLevel::Other(old) => Some(old),
            _ => None,
        },
        (Some(index), None) => match vmf.items.remove(index) {
            TopLevel::Other(old) => Some(old),
            _ => None,
        },
        (None, Some(block)) => {
            let at = insert_at(vmf);
            vmf.items.insert(at, TopLevel::Other(block.clone()));
            None
        }
        (None, None) => None,
    }
}

/// Why an edit could not be applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// No world or entity has this id.
    NoSuchEntity(u32),
    /// No brush has this id.
    NoSuchSolid(u32),
    /// The entity has no such key to remove.
    NoSuchKey {
        /// Target entity id.
        entity: u32,
        /// Missing key.
        key: String,
    },
    /// The world entity is part of every map and cannot be removed.
    CannotRemoveWorld,
    /// The world is always `worldspawn`: another class would turn every world brush
    /// into one brush entity.
    CannotReclassWorld,
    /// A brush or entity being added has no numeric id, so it could not be undone.
    MissingId,
    /// A resize would flatten or turn a box inside out.
    InvalidResize,
    /// A transform would flatten the brushes or is not a finite number.
    InvalidTransform,
    /// The entity has no block other than a brush at this position.
    NoSuchBlock {
        /// Owning entity id.
        entity: u32,
        /// Position among the entity's items.
        index: usize,
    },
    /// The world is part of every map and cannot be hidden.
    CannotHideWorld,
    /// A hidden brush or entity cannot be shown because its block does not parse.
    CannotShow(u32),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchEntity(id) => write!(f, "entity {id} is not in the map (no entity has id {id})"),
            Self::NoSuchSolid(id) => write!(f, "brush {id} is not in the map (no brush has id {id})"),
            Self::NoSuchKey { entity, key } => write!(f, "entity {entity} has no key \"{key}\""),
            Self::CannotRemoveWorld => write!(f, "the world cannot be removed"),
            Self::CannotReclassWorld => write!(
                f,
                "the world's class cannot be changed; tie the brushes to an entity instead"
            ),
            Self::MissingId => write!(f, "the added brush or entity has no number of its own (id)"),
            Self::InvalidResize => write!(
                f,
                "the new size must be larger than zero along every axis the selection spans"
            ),
            Self::InvalidTransform => write!(f, "this would squash the selection flat"),
            Self::NoSuchBlock { entity, index } => write!(f, "entity {entity} has no block at position {index}"),
            Self::CannotHideWorld => write!(f, "the world cannot be hidden"),
            Self::CannotShow(id) => write!(f, "object {id} was hidden by another program in a way Mallet cannot undo"),
        }
    }
}

impl Error for EditError {}

/// Whether setting `key` of `entity` to `value`, or removing it for `None`, would give
/// the world a class other than `worldspawn`.
fn reclasses_world(vmf: &Vmf, entity: u32, key: &str, value: Option<&str>) -> bool {
    key.eq_ignore_ascii_case("classname")
        && !value.is_some_and(|value| value.eq_ignore_ascii_case(WORLD_CLASS))
        && vmf.world().is_some_and(|world| world.id() == Some(entity))
}

/// Puts `keys` where the entity's keys stand, in order, and returns the old keys. Places
/// left over go, and keys left over follow the last one placed.
fn replace_keys(entity: &mut Entity, keys: &[Pair]) -> Vec<Pair> {
    let mut old = Vec::new();
    let mut new = keys.iter().cloned();
    let mut items = Vec::with_capacity(entity.items.len());
    let mut last = 0;
    for item in std::mem::take(&mut entity.items) {
        let EntityItem::Key(pair) = item else {
            items.push(item);
            continue;
        };
        old.push(pair);
        if let Some(pair) = new.next() {
            items.push(EntityItem::Key(pair));
            last = items.len();
        }
    }
    items.splice(last..last, new.map(EntityItem::Key));
    entity.items = items;
    old
}

/// The brushes and entities an edit changes where they stand, by id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Touched {
    /// Brush ids.
    pub solids: BTreeSet<u32>,
    /// Entity ids.
    pub entities: BTreeSet<u32>,
    /// Whether the edit may change the VisGroups or what belongs to them: it adds,
    /// removes, hides or shows something, replaces brushes, whose materials sort them
    /// into automatic groups, sets a `classname`, or sets `editor` or other blocks.
    pub grouping: bool,
    /// Whether the edit may change which entity's outputs reach which: it adds, removes,
    /// hides or shows an entity, sets a `targetname`, a `classname` or an `id`, or sets
    /// outputs.
    pub wiring: bool,
}

impl Edit {
    /// The brushes and entities the edit changes, adds, removes, hides or shows, so an
    /// editor can redraw only those. A brush counts by itself when the edit names it,
    /// and with its entity when the edit names the entity. `None` when the edit adds
    /// something without an id, which cannot be told apart afterwards, or changes the
    /// cordon, which decides for every object whether the views show it.
    ///
    /// The edit that undoes an edit touches the same brushes and entities.
    pub fn touched(&self) -> Option<Touched> {
        let mut touched = Touched::default();
        self.collect_touched(&mut touched).then_some(touched)
    }

    fn collect_touched(&self, touched: &mut Touched) -> bool {
        match self {
            Self::SetKey { entity, key, .. } | Self::RemoveKey { entity, key } => {
                touched.entities.insert(*entity);
                touched.grouping |= key.eq_ignore_ascii_case("classname");
                touched.wiring |= ["classname", "targetname", "id"]
                    .iter()
                    .any(|read| key.eq_ignore_ascii_case(read));
                true
            }
            Self::ReplaceKeys { entity, .. } => {
                touched.entities.insert(*entity);
                touched.grouping = true;
                touched.wiring = true;
                true
            }
            Self::SetConnections { entity, .. } => {
                touched.entities.insert(*entity);
                touched.wiring = true;
                true
            }
            Self::Translate { solids, .. } | Self::Rescale { solids, .. } | Self::Transform { solids, .. } => {
                touched.solids.extend(solids);
                true
            }
            Self::ReplaceSolids(solids) => {
                touched.grouping = true;
                solids.iter().all(|solid| match solid.id() {
                    Some(id) => {
                        touched.solids.insert(id);
                        true
                    }
                    None => false,
                })
            }
            Self::SetEditors { solids, entities } => {
                touched.grouping = true;
                touched.solids.extend(solids.iter().map(|(id, _)| *id));
                touched.entities.extend(entities.iter().map(|(id, _)| *id));
                true
            }
            Self::Batch(edits) => edits.iter().all(|edit| edit.collect_touched(touched)),
            Self::AddSolid { solid, .. } => {
                touched.grouping = true;
                touched.solids.extend(solid.id());
                solid.id().is_some()
            }
            Self::RemoveSolid { solid } => {
                touched.grouping = true;
                touched.solids.insert(*solid);
                true
            }
            Self::AddEntity { entity, .. } => {
                touched.grouping = true;
                touched.wiring = true;
                touched.entities.extend(entity.id());
                entity.id().is_some()
            }
            Self::RemoveEntity { entity } | Self::AddBlock { entity, .. } | Self::RemoveBlock { entity, .. } => {
                touched.grouping = true;
                touched.wiring = true;
                touched.entities.insert(*entity);
                true
            }
            Self::SetHidden { solids, entities, .. } => {
                touched.grouping = true;
                touched.wiring = true;
                touched.solids.extend(solids);
                touched.entities.extend(entities);
                true
            }
            Self::SetVisGroups(_) => {
                touched.grouping = true;
                true
            }
            Self::SetCordons(_) => false,
        }
    }

    /// The edit with the keys, values and outputs it sets as a map file can carry them. See
    /// [`mallet_kv::clean_text`]. Meant for edits made from entered text: undoing an edit
    /// must bring back exactly what the map held.
    pub fn cleaned(&self) -> Cow<'_, Self> {
        match self {
            Self::SetKey { entity, key, value } if is_unsafe_text(key) || is_unsafe_text(value) => {
                Cow::Owned(Self::SetKey {
                    entity: *entity,
                    key: clean_text(key).into_owned(),
                    value: clean_text(value).into_owned(),
                })
            }
            Self::SetConnections { entity, connections } if connections.iter().any(has_unsafe_text) => {
                Cow::Owned(Self::SetConnections {
                    entity: *entity,
                    connections: connections.iter().map(Connection::cleaned).collect(),
                })
            }
            Self::Batch(edits) => {
                let cleaned: Vec<Cow<'_, Self>> = edits.iter().map(Self::cleaned).collect();
                if cleaned.iter().all(|edit| matches!(edit, Cow::Borrowed(_))) {
                    return Cow::Borrowed(self);
                }
                Cow::Owned(Self::Batch(cleaned.into_iter().map(Cow::into_owned).collect()))
            }
            _ => Cow::Borrowed(self),
        }
    }

    /// Applies the edit and returns the edit that undoes it.
    ///
    /// An edit that fails changes nothing: a batch that fails part-way is rolled back
    /// before the error is returned.
    pub fn apply(&self, vmf: &mut Vmf) -> Result<Edit, EditError> {
        match self {
            Self::SetKey { entity, key, value } => {
                if reclasses_world(vmf, *entity, key, Some(value)) {
                    return Err(EditError::CannotReclassWorld);
                }
                let target = entity_mut(vmf, *entity)?;
                let inverse = match target.get(key) {
                    Some(old) => Self::SetKey {
                        entity: *entity,
                        key: key.clone(),
                        value: old.to_owned(),
                    },
                    None => Self::RemoveKey {
                        entity: *entity,
                        key: key.clone(),
                    },
                };
                target.set(key, value.clone());
                Ok(inverse)
            }
            Self::RemoveKey { entity, key } => {
                if reclasses_world(vmf, *entity, key, None) {
                    return Err(EditError::CannotReclassWorld);
                }
                let target = entity_mut(vmf, *entity)?;
                let old = target.remove(key).ok_or_else(|| EditError::NoSuchKey {
                    entity: *entity,
                    key: key.clone(),
                })?;
                Ok(Self::SetKey {
                    entity: *entity,
                    key: key.clone(),
                    value: old,
                })
            }
            Self::ReplaceKeys { entity, keys } => {
                let class = keys.iter().find(|pair| pair.key.eq_ignore_ascii_case("classname"));
                if reclasses_world(vmf, *entity, "classname", class.map(|pair| pair.value.as_str())) {
                    return Err(EditError::CannotReclassWorld);
                }
                Ok(Self::ReplaceKeys {
                    entity: *entity,
                    keys: replace_keys(entity_mut(vmf, *entity)?, keys),
                })
            }
            Self::SetConnections { entity, connections } => {
                let escaped = vmf.all_entities().any(Entity::connections_escaped);
                let target = entity_mut(vmf, *entity)?;
                let previous = target.connections();
                target.set_connections_as(connections, escaped);
                Ok(Self::SetConnections {
                    entity: *entity,
                    connections: previous,
                })
            }
            Self::AddSolid { entity, index, solid } => {
                let id = solid.id().ok_or(EditError::MissingId)?;
                let owner = vmf.entity_position(*entity).ok_or(EditError::NoSuchEntity(*entity))?;
                let target = top_level_entity_mut(vmf, owner);
                let at = index
                    .unwrap_or_else(|| default_solid_index(target))
                    .min(target.items.len());
                target.items.insert(at, EntityItem::Solid(solid.clone()));
                vmf.index.note_solid(id, owner, at);
                Ok(Self::RemoveSolid { solid: id })
            }
            Self::RemoveSolid { solid } => {
                let (entity_index, item_index) = find_solid(vmf, *solid).ok_or(EditError::NoSuchSolid(*solid))?;
                let owner = top_level_entity_mut(vmf, entity_index);
                let entity = owner.id().ok_or(EditError::MissingId)?;
                let EntityItem::Solid(removed) = owner.items.remove(item_index) else {
                    unreachable!("find_solid only returns solid positions");
                };
                Ok(Self::AddSolid {
                    entity,
                    index: Some(item_index),
                    solid: removed,
                })
            }
            Self::AddEntity { index, entity } => {
                let id = entity.id().ok_or(EditError::MissingId)?;
                let at = index.unwrap_or_else(|| default_entity_index(vmf)).min(vmf.items.len());
                vmf.items.insert(at, TopLevel::Entity(entity.clone()));
                vmf.index.note_entity(at, entity);
                Ok(Self::RemoveEntity { entity: id })
            }
            Self::RemoveEntity { entity } => {
                let index = vmf
                    .entity_position(*entity)
                    .filter(|at| matches!(vmf.items[*at], TopLevel::Entity(_)));
                let Some(index) = index else {
                    let is_world = vmf.world().is_some_and(|world| world.id() == Some(*entity));
                    return Err(if is_world {
                        EditError::CannotRemoveWorld
                    } else {
                        EditError::NoSuchEntity(*entity)
                    });
                };
                let TopLevel::Entity(removed) = vmf.items.remove(index) else {
                    unreachable!("position matched an entity");
                };
                vmf.index.note_removed();
                Ok(Self::AddEntity {
                    index: Some(index),
                    entity: removed,
                })
            }
            Self::AddBlock { entity, index, block } => {
                let target = entity_mut(vmf, *entity)?;
                let at = index.unwrap_or(target.items.len()).min(target.items.len());
                target.items.insert(at, EntityItem::Other(block.clone()));
                Ok(Self::RemoveBlock {
                    entity: *entity,
                    index: at,
                })
            }
            Self::RemoveBlock { entity, index } => {
                let target = entity_mut(vmf, *entity)?;
                let missing = EditError::NoSuchBlock {
                    entity: *entity,
                    index: *index,
                };
                if !matches!(target.items.get(*index), Some(EntityItem::Other(_))) {
                    return Err(missing);
                }
                let EntityItem::Other(block) = target.items.remove(*index) else {
                    return Err(missing);
                };
                Ok(Self::AddBlock {
                    entity: *entity,
                    index: Some(*index),
                    block,
                })
            }
            Self::Translate { solids, offset } => {
                if let Some(missing) = solids.iter().find(|id| find_solid(vmf, **id).is_none()) {
                    return Err(EditError::NoSuchSolid(*missing));
                }
                for id in solids {
                    if let Some(solid) = solid_mut(vmf, *id) {
                        solid.translate(*offset);
                    }
                }
                Ok(Self::Translate {
                    solids: solids.clone(),
                    offset: -*offset,
                })
            }
            Self::Rescale { solids, from, to } => {
                let flattened = (0..3).any(|axis| from.size()[axis] > 0.0 && to.size()[axis] <= 0.0);
                if flattened || from.is_empty() || to.is_empty() {
                    return Err(EditError::InvalidResize);
                }
                let originals = solids
                    .iter()
                    .map(|id| {
                        solid_mut(vmf, *id)
                            .map(|solid| solid.clone())
                            .ok_or(EditError::NoSuchSolid(*id))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let (from, to) = (*from, *to);
                for id in solids {
                    if let Some(solid) = solid_mut(vmf, *id) {
                        solid.transform(&|point| from.remap(&to, point));
                    }
                }
                Ok(Self::ReplaceSolids(originals))
            }
            Self::Transform { solids, matrix, lock } => {
                if !transform::is_invertible(matrix) {
                    return Err(EditError::InvalidTransform);
                }
                let originals = solids
                    .iter()
                    .map(|id| {
                        solid_mut(vmf, *id)
                            .map(|solid| solid.clone())
                            .ok_or(EditError::NoSuchSolid(*id))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                for id in solids {
                    if let Some(solid) = solid_mut(vmf, *id) {
                        solid.apply_matrix(matrix, *lock);
                    }
                }
                Ok(Self::ReplaceSolids(originals))
            }
            Self::ReplaceSolids(replacements) => {
                let ids = replacements
                    .iter()
                    .map(|solid| solid.id().ok_or(EditError::MissingId))
                    .collect::<Result<Vec<_>, _>>()?;
                if let Some(missing) = ids.iter().find(|id| find_solid(vmf, **id).is_none()) {
                    return Err(EditError::NoSuchSolid(*missing));
                }
                let mut previous = Vec::with_capacity(replacements.len());
                for (id, replacement) in ids.iter().zip(replacements) {
                    if let Some(solid) = solid_mut(vmf, *id) {
                        previous.push(std::mem::replace(solid, replacement.clone()));
                    }
                }
                Ok(Self::ReplaceSolids(previous))
            }
            Self::SetHidden {
                solids,
                entities,
                hidden,
            } => {
                let inverse = set_hidden(vmf, solids, entities, *hidden);
                vmf.forget_positions();
                inverse
            }
            Self::SetEditors { solids, entities } => set_editors(vmf, solids, entities),
            Self::SetVisGroups(block) => {
                let previous = replace_top_block(vmf, &["visgroups"], block, |vmf| {
                    top_block_position(vmf, &["versioninfo"]).map_or(0, |index| index + 1)
                });
                Ok(Self::SetVisGroups(previous))
            }
            Self::SetCordons(block) => {
                let names = [crate::cordon::CORDONS_BLOCK, crate::cordon::CORDON_BLOCK];
                let previous = replace_top_block(vmf, &names, block, |vmf| vmf.items.len());
                Ok(Self::SetCordons(previous))
            }
            Self::Batch(edits) => {
                let mut inverses = Vec::with_capacity(edits.len());
                for edit in edits {
                    match edit.apply(vmf) {
                        Ok(inverse) => inverses.push(inverse),
                        Err(error) => {
                            for inverse in inverses.iter().rev() {
                                let _ = inverse.apply(vmf);
                            }
                            return Err(error);
                        }
                    }
                }
                inverses.reverse();
                Ok(Self::Batch(inverses))
            }
        }
    }
}

fn entity_mut(vmf: &mut Vmf, id: u32) -> Result<&mut Entity, EditError> {
    vmf.entity_by_id_mut(id).ok_or(EditError::NoSuchEntity(id))
}

fn top_level_entity_mut(vmf: &mut Vmf, index: usize) -> &mut Entity {
    match &mut vmf.items[index] {
        TopLevel::World(entity) | TopLevel::Entity(entity) => entity,
        _ => unreachable!("find_solid only returns entity positions"),
    }
}

/// Finds a brush by id: the index of its owner in the map's items and its index inside
/// the owner.
fn find_solid(vmf: &Vmf, id: u32) -> Option<(usize, usize)> {
    vmf.solid_position(id)
}

fn solid_mut(vmf: &mut Vmf, id: u32) -> Option<&mut Solid> {
    let (entity_index, item_index) = find_solid(vmf, id)?;
    match &mut top_level_entity_mut(vmf, entity_index).items[item_index] {
        EntityItem::Solid(solid) => Some(solid),
        _ => None,
    }
}

/// The ids of every hidden brush and entity, brushes first. Hidden objects are invisible
/// to [`Vmf::all_entities`] and to the editor, so this is how they are found again.
pub fn hidden_ids(vmf: &Vmf) -> (Vec<u32>, Vec<u32>) {
    let mut solids = Vec::new();
    let mut entities = Vec::new();
    for item in &vmf.items {
        match item {
            TopLevel::World(entity) | TopLevel::Entity(entity) => {
                for item in &entity.items {
                    if let EntityItem::Other(block) = item {
                        if is_hidden_block(block) {
                            solids.extend(block.blocks().filter_map(|child| child_id(child, "solid")));
                        }
                    }
                }
            }
            TopLevel::Other(block) if is_hidden_block(block) => {
                entities.extend(block.blocks().filter_map(|child| child_id(child, "entity")));
            }
            _ => {}
        }
    }
    (solids, entities)
}

/// Where a brush or an entity sits in the map.
#[derive(Clone, Copy)]
struct Place {
    /// Position among the map's top-level items: the entity itself, or a brush's owner.
    top: usize,
    /// A brush's position among its owner's items.
    item: usize,
    /// Whether the object is wrapped in a `hidden` block.
    hidden: bool,
}

/// Every brush and entity of a map by id, hidden ones included, so edits that touch many
/// objects look each one up once. A visible object wins over a hidden one with its id.
struct ObjectIndex {
    solids: HashMap<u32, Place>,
    entities: HashMap<u32, Place>,
}

impl ObjectIndex {
    fn new(vmf: &Vmf) -> Self {
        let mut index = Self {
            solids: HashMap::new(),
            entities: HashMap::new(),
        };
        for (top, item) in vmf.items.iter().enumerate() {
            match item {
                TopLevel::World(entity) | TopLevel::Entity(entity) => {
                    if let (TopLevel::Entity(_), Some(id)) = (item, entity.id()) {
                        Self::add(&mut index.entities, id, Place { top, item: 0, hidden: false });
                    }
                    for (position, item) in entity.items.iter().enumerate() {
                        match item {
                            EntityItem::Solid(solid) => {
                                if let Some(id) = solid.id() {
                                    let place = Place { top, item: position, hidden: false };
                                    Self::add(&mut index.solids, id, place);
                                }
                            }
                            EntityItem::Other(block) if is_hidden_block(block) => {
                                for id in block.blocks().filter_map(|child| child_id(child, "solid")) {
                                    let place = Place { top, item: position, hidden: true };
                                    Self::add(&mut index.solids, id, place);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                TopLevel::Other(block) if is_hidden_block(block) => {
                    for id in block.blocks().filter_map(|child| child_id(child, "entity")) {
                        Self::add(&mut index.entities, id, Place { top, item: 0, hidden: true });
                    }
                }
                _ => {}
            }
        }
        index
    }

    fn add(places: &mut HashMap<u32, Place>, id: u32, place: Place) {
        let known = places.entry(id).or_insert(place);
        if known.hidden && !place.hidden {
            *known = place;
        }
    }
}

/// Hides or shows the given objects, checking all of them before changing any so that a
/// failing edit leaves the map alone. Returns the edit that undoes it, naming only the
/// objects that actually changed.
fn set_hidden(vmf: &mut Vmf, solids: &[u32], entities: &[u32], hidden: bool) -> Result<Edit, EditError> {
    let world_id = vmf.world().and_then(Entity::id);
    let index = ObjectIndex::new(vmf);
    let mut seen = HashSet::new();
    let mut changed_solids = Vec::new();
    for &id in solids {
        let place = *index.solids.get(&id).ok_or(EditError::NoSuchSolid(id))?;
        if place.hidden == hidden || !seen.insert(id) {
            continue;
        }
        let shown = if hidden {
            None
        } else {
            let solid = hidden_solid(vmf, place, id)
                .and_then(|block| Solid::from_block(block.clone()).ok())
                .ok_or(EditError::CannotShow(id))?;
            Some(solid)
        };
        changed_solids.push((id, place, shown));
    }
    seen.clear();
    let mut changed_entities = Vec::new();
    for &id in entities {
        if world_id == Some(id) {
            if hidden {
                return Err(EditError::CannotHideWorld);
            }
            continue;
        }
        let place = *index.entities.get(&id).ok_or(EditError::NoSuchEntity(id))?;
        if place.hidden == hidden || !seen.insert(id) {
            continue;
        }
        let shown = if hidden {
            None
        } else {
            let entity = hidden_entity(vmf, place, id)
                .and_then(|block| Entity::from_block(block.clone()).ok())
                .ok_or(EditError::CannotShow(id))?;
            Some(entity)
        };
        changed_entities.push((id, place, shown));
    }
    let solid_ids = changed_solids.iter().map(|(id, _, _)| *id).collect();
    let entity_ids = changed_entities.iter().map(|(id, _, _)| *id).collect();
    for (_, place, shown) in changed_solids {
        let slot = &mut top_level_entity_mut(vmf, place.top).items[place.item];
        *slot = match (shown, std::mem::replace(slot, EntityItem::Other(Block::default()))) {
            (Some(solid), _) => EntityItem::Solid(solid),
            (None, EntityItem::Solid(solid)) => EntityItem::Other(hidden_wrapper(solid.to_block())),
            (None, other) => other,
        };
    }
    for (_, place, shown) in changed_entities {
        let slot = &mut vmf.items[place.top];
        *slot = match (shown, std::mem::replace(slot, TopLevel::Other(Block::default()))) {
            (Some(entity), _) => TopLevel::Entity(entity),
            (None, TopLevel::Entity(entity)) => TopLevel::Other(hidden_wrapper(entity.to_block("entity"))),
            (None, other) => other,
        };
    }
    Ok(Edit::SetHidden {
        solids: solid_ids,
        entities: entity_ids,
        hidden: !hidden,
    })
}

/// Replaces the `editor` blocks of the given objects, checking that all of them exist
/// before changing any. Returns the edit that puts the old blocks back.
fn set_editors(
    vmf: &mut Vmf,
    solids: &[(u32, Option<Block>)],
    entities: &[(u32, Option<Block>)],
) -> Result<Edit, EditError> {
    let index = ObjectIndex::new(vmf);
    if let Some((id, _)) = solids.iter().find(|(id, _)| !index.solids.contains_key(id)) {
        return Err(EditError::NoSuchSolid(*id));
    }
    if let Some((id, _)) = entities.iter().find(|(id, _)| !index.entities.contains_key(id)) {
        return Err(EditError::NoSuchEntity(*id));
    }
    let mut old_solids = Vec::with_capacity(solids.len());
    for (id, editor) in solids {
        let place = index.solids[id];
        let previous = match &mut top_level_entity_mut(vmf, place.top).items[place.item] {
            EntityItem::Solid(solid) => swap_solid_editor(solid, editor.clone()),
            EntityItem::Other(wrapper) => {
                wrapped_child_mut(wrapper, "solid", *id).and_then(|child| swap_block_editor(child, editor.clone()))
            }
            EntityItem::Key(_) => None,
        };
        old_solids.push((*id, previous));
    }
    let mut old_entities = Vec::with_capacity(entities.len());
    for (id, editor) in entities {
        let previous = match &mut vmf.items[index.entities[id].top] {
            TopLevel::Entity(entity) => swap_entity_editor(entity, editor.clone()),
            TopLevel::Other(wrapper) => {
                wrapped_child_mut(wrapper, "entity", *id).and_then(|child| swap_block_editor(child, editor.clone()))
            }
            _ => None,
        };
        old_entities.push((*id, previous));
    }
    old_solids.reverse();
    old_entities.reverse();
    Ok(Edit::SetEditors {
        solids: old_solids,
        entities: old_entities,
    })
}

fn is_editor_block(block: &Block) -> bool {
    block.name.eq_ignore_ascii_case("editor")
}

/// Puts `editor` in place of a brush's `editor` block, or at its end when it has none,
/// and returns the old block.
fn swap_solid_editor(solid: &mut Solid, editor: Option<Block>) -> Option<Block> {
    let position = solid
        .items
        .iter()
        .position(|item| matches!(item, SolidItem::Other(block) if is_editor_block(block)));
    match (position, editor) {
        (Some(index), Some(editor)) => match std::mem::replace(&mut solid.items[index], SolidItem::Other(editor)) {
            SolidItem::Other(old) => Some(old),
            _ => None,
        },
        (Some(index), None) => match solid.items.remove(index) {
            SolidItem::Other(old) => Some(old),
            _ => None,
        },
        (None, Some(editor)) => {
            solid.items.push(SolidItem::Other(editor));
            None
        }
        (None, None) => None,
    }
}

/// Puts `editor` in place of an entity's `editor` block, or at its end when it has none,
/// and returns the old block.
fn swap_entity_editor(entity: &mut Entity, editor: Option<Block>) -> Option<Block> {
    let position = entity
        .items
        .iter()
        .position(|item| matches!(item, EntityItem::Other(block) if is_editor_block(block)));
    match (position, editor) {
        (Some(index), Some(editor)) => match std::mem::replace(&mut entity.items[index], EntityItem::Other(editor)) {
            EntityItem::Other(old) => Some(old),
            _ => None,
        },
        (Some(index), None) => match entity.items.remove(index) {
            EntityItem::Other(old) => Some(old),
            _ => None,
        },
        (None, Some(editor)) => {
            entity.items.push(EntityItem::Other(editor));
            None
        }
        (None, None) => None,
    }
}

/// Puts `editor` in place of the `editor` block of a brush or entity that is kept as a
/// plain block while hidden, or at its end when it has none, and returns the old block.
fn swap_block_editor(object: &mut Block, editor: Option<Block>) -> Option<Block> {
    let position = object
        .items
        .iter()
        .position(|item| matches!(item, Item::Block(block) if is_editor_block(block)));
    match (position, editor) {
        (Some(index), Some(editor)) => match std::mem::replace(&mut object.items[index], Item::Block(editor)) {
            Item::Block(old) => Some(old),
            Item::Pair(_) => None,
        },
        (Some(index), None) => match object.items.remove(index) {
            Item::Block(old) => Some(old),
            Item::Pair(_) => None,
        },
        (None, Some(editor)) => {
            object.items.push(Item::Block(editor));
            None
        }
        (None, None) => None,
    }
}

/// A `hidden` block around one brush or entity block.
fn hidden_wrapper(child: Block) -> Block {
    let mut wrapper = Block::new("hidden");
    wrapper.items.push(Item::Block(child));
    wrapper
}

pub(crate) fn is_hidden_block(block: &Block) -> bool {
    block.name.eq_ignore_ascii_case("hidden")
}

/// The numeric `id` of a child block, when it has one of the given name.
pub(crate) fn child_id(block: &Block, name: &str) -> Option<u32> {
    if !block.name.eq_ignore_ascii_case(name) {
        return None;
    }
    block.get("id")?.trim().parse().ok()
}

/// The child of kind `name` with the given id inside a `hidden` block.
fn wrapped_child<'a>(wrapper: &'a Block, name: &str, id: u32) -> Option<&'a Block> {
    wrapper.blocks().find(|child| child_id(child, name) == Some(id))
}

fn wrapped_child_mut<'a>(wrapper: &'a mut Block, name: &str, id: u32) -> Option<&'a mut Block> {
    wrapper.items.iter_mut().find_map(|item| match item {
        Item::Block(child) if child_id(child, name) == Some(id) => Some(child),
        _ => None,
    })
}

/// The block of a hidden brush, found through its place in the map.
fn hidden_solid(vmf: &Vmf, place: Place, id: u32) -> Option<&Block> {
    let (TopLevel::World(entity) | TopLevel::Entity(entity)) = &vmf.items[place.top] else {
        return None;
    };
    match &entity.items[place.item] {
        EntityItem::Other(wrapper) => wrapped_child(wrapper, "solid", id),
        _ => None,
    }
}

/// The block of a hidden entity, found through its place in the map.
fn hidden_entity(vmf: &Vmf, place: Place, id: u32) -> Option<&Block> {
    match &vmf.items[place.top] {
        TopLevel::Other(wrapper) => wrapped_child(wrapper, "entity", id),
        _ => None,
    }
}

/// Just after the entity's last brush, or after its keys when it has none.
fn default_solid_index(entity: &Entity) -> usize {
    entity
        .items
        .iter()
        .rposition(|item| matches!(item, EntityItem::Solid(_)))
        .or_else(|| entity.items.iter().rposition(|item| matches!(item, EntityItem::Key(_))))
        .map_or(0, |index| index + 1)
}

/// Just after the map's last entity or world block.
fn default_entity_index(vmf: &Vmf) -> usize {
    vmf.items
        .iter()
        .rposition(|item| matches!(item, TopLevel::World(_) | TopLevel::Entity(_)))
        .map_or(vmf.items.len(), |index| index + 1)
}

/// Undo and redo stacks of applied edits.
#[derive(Debug, Clone, Default)]
pub struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// The group of the latest edit made with [`History::apply_grouped`], while nothing
    /// else has happened since.
    last_group: Option<u64>,
    /// How many edits, undos and redos have been applied; see [`History::changes`].
    changes: u64,
}

impl History {
    /// An empty history whose count of changes goes on after `changes`, for a map that takes
    /// the place of an open one. Whatever was worked out for the map before then sees that
    /// the map has changed since.
    pub fn after(changes: u64) -> Self {
        Self {
            changes: changes + 1,
            ..Self::default()
        }
    }

    /// Applies an edit, records it for undo and clears the redo stack.
    pub fn apply(&mut self, vmf: &mut Vmf, edit: &Edit) -> Result<(), EditError> {
        let inverse = edit.apply(vmf)?;
        self.undo.push(inverse);
        self.redo.clear();
        self.last_group = None;
        self.changes += 1;
        Ok(())
    }

    /// Applies an edit that continues the previous one when both have the same `group`,
    /// such as each step of dragging a value: they undo together, back to before the
    /// first. The edits of one group must change the same things, so the first inverse
    /// restores all of them, except that steps replacing brushes may reach new ones, as
    /// a paint stroke does: a brush a later step changes first joins the first inverse.
    pub fn apply_grouped(&mut self, vmf: &mut Vmf, edit: &Edit, group: u64) -> Result<(), EditError> {
        let inverse = edit.apply(vmf)?;
        if self.last_group != Some(group) || self.undo.is_empty() {
            self.undo.push(inverse);
        } else if let (Some(Edit::ReplaceSolids(first)), Edit::ReplaceSolids(later)) = (self.undo.last_mut(), inverse) {
            for solid in later {
                if !first.iter().any(|kept| kept.id() == solid.id()) {
                    first.push(solid);
                }
            }
        }
        self.redo.clear();
        self.last_group = Some(group);
        self.changes += 1;
        Ok(())
    }

    /// Joins the latest `count` undo steps into one, so a single undo reverts them all,
    /// latest first. Does nothing when fewer steps are recorded.
    pub fn join_latest(&mut self, count: usize) {
        if count < 2 || self.undo.len() < count {
            return;
        }
        let joined: Vec<Edit> = self.undo.drain(self.undo.len() - count..).rev().collect();
        self.undo.push(Edit::Batch(joined));
        self.last_group = None;
    }

    /// Undoes the latest edit. Returns `false` when there is nothing to undo.
    pub fn undo(&mut self, vmf: &mut Vmf) -> Result<bool, EditError> {
        self.last_group = None;
        let Some(edit) = self.undo.pop() else {
            return Ok(false);
        };
        let inverse = edit.apply(vmf)?;
        self.redo.push(inverse);
        self.changes += 1;
        Ok(true)
    }

    /// Redoes the latest undone edit. Returns `false` when there is nothing to redo.
    pub fn redo(&mut self, vmf: &mut Vmf) -> Result<bool, EditError> {
        self.last_group = None;
        let Some(edit) = self.redo.pop() else {
            return Ok(false);
        };
        let inverse = edit.apply(vmf)?;
        self.undo.push(inverse);
        self.changes += 1;
        Ok(true)
    }

    /// How many edits, undos and redos this history has applied. The count only ever
    /// grows, so a map whose count has not moved has not changed.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// How many steps can be undone. Together with [`History::changes`] it tells what
    /// an operation added: plain new edits raise both by the same number.
    pub fn undo_steps(&self) -> usize {
        self.undo.len()
    }

    /// The edit the next undo applies, if there is one.
    pub fn next_undo(&self) -> Option<&Edit> {
        self.undo.last()
    }

    /// The edit the next redo applies, if there is one.
    pub fn next_redo(&self) -> Option<&Edit> {
        self.redo.last()
    }

    /// Whether an undo step is available.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether a redo step is available.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = r#"
world { "id" "1" "classname" "worldspawn" }
entity
{
	"id" "2"
	"classname" "logic_relay"
	"targetname" "relay"
	connections
	{
		"OnTrigger" "door,Open,,0,-1"
		"OnTrigger" "lamp,SetColor,255 0 0,1.5,1"
	}
}
entity { "id" "3" "classname" "info_target" }
"#;

    fn entity(vmf: &Vmf, id: u32) -> &Entity {
        vmf.entities().find(|entity| entity.id() == Some(id)).unwrap()
    }

    fn line(entity: u32, key: &str, value: &str) -> Edit {
        Edit::SetKey {
            entity,
            key: key.to_owned(),
            value: value.to_owned(),
        }
    }

    #[test]
    fn cleaned_edits_set_text_a_map_file_can_hold() {
        let say = |parameter: &str| Connection {
            output: "OnTrigger".to_owned(),
            target: "text".to_owned(),
            input: "SetText".to_owned(),
            parameter: parameter.to_owned(),
            delay: 0.0,
            refires: -1,
        };
        let outputs = |parameter: &str| Edit::SetConnections {
            entity: 2,
            connections: vec![say(parameter)],
        };
        let entered = Edit::Batch(vec![line(3, "fogcolor\n", "79 67 57\r\n"), outputs("\"Go\"\n")]);
        let expected = Edit::Batch(vec![line(3, "fogcolor", "79 67 57"), outputs("'Go'")]);
        assert_eq!(*entered.cleaned(), expected);
        let kept = line(3, "message", "one\\ntwo ");
        assert!(matches!(kept.cleaned(), Cow::Borrowed(_)));
    }

    #[test]
    fn replaced_keys_keep_their_places_and_undo_exactly() {
        let map = "world { \"id\" \"1\" \"classname\" \"worldspawn\" }\n\
                   entity { \"id\" \"2\" editor { } \"message\" \"a\nb\" \"message\" \"c\n\" }";
        let mut vmf = Vmf::parse(map).unwrap();
        let original = vmf.clone();
        let mut history = History::default();
        let keys = |values: &[&str]| -> Vec<Pair> { values.iter().map(|value| Pair::new("message", *value)).collect() };
        let mut new = vec![Pair::new("id", "2")];
        new.extend(keys(&["a b", "c"]));
        let edit = Edit::ReplaceKeys { entity: 2, keys: new.clone() };
        history.apply(&mut vmf, &edit).unwrap();
        assert_eq!(entity(&vmf, 2).keys().cloned().collect::<Vec<_>>(), new);
        assert!(matches!(entity(&vmf, 2).items[1], EntityItem::Other(_)));
        history.undo(&mut vmf).unwrap();
        assert_eq!(vmf.items, original.items);

        let world = Edit::ReplaceKeys { entity: 1, keys: vec![Pair::new("id", "1"), Pair::new("classname", "light")] };
        assert_eq!(history.apply(&mut vmf, &world), Err(EditError::CannotReclassWorld));
    }

    #[test]
    fn grouped_edits_undo_together() {
        let mut vmf = Vmf::parse(MAP).unwrap();
        let original = vmf.to_text();
        let mut history = History::default();
        let set = |value: &str| Edit::SetKey {
            entity: 2,
            key: "targetname".to_owned(),
            value: value.to_owned(),
        };
        for value in ["a", "ab", "abc"] {
            history.apply_grouped(&mut vmf, &set(value), 7).unwrap();
        }
        history.apply_grouped(&mut vmf, &set("other"), 8).unwrap();
        assert!(history.undo(&mut vmf).unwrap());
        assert_eq!(entity(&vmf, 2).get("targetname"), Some("abc"));
        assert!(history.undo(&mut vmf).unwrap());
        assert_eq!(vmf.to_text(), original, "the three steps of group 7 undo as one");
        assert!(!history.undo(&mut vmf).unwrap());
    }

    #[test]
    fn every_change_to_the_map_is_counted() {
        let mut vmf = Vmf::parse(MAP).unwrap();
        let mut history = History::default();
        let rename = Edit::SetKey {
            entity: 2,
            key: "targetname".to_owned(),
            value: "renamed".to_owned(),
        };
        assert_eq!(history.changes(), 0);
        history.apply(&mut vmf, &rename).unwrap();
        history.apply_grouped(&mut vmf, &rename, 7).unwrap();
        assert_eq!(history.changes(), 2);
        assert!(history.undo(&mut vmf).unwrap());
        assert!(history.redo(&mut vmf).unwrap());
        assert_eq!(history.changes(), 4, "an undo and a redo change the map too");
        assert!(!history.redo(&mut vmf).unwrap());
        assert_eq!(history.changes(), 4, "a redo with nothing to redo changes nothing");
    }

    #[test]
    fn a_grouped_stroke_undoes_every_brush_it_reached() {
        let mut vmf = Vmf::new_map();
        let mut ids = crate::IdAllocator::for_map(&vmf);
        let mut history = History::default();
        let mut solids = Vec::new();
        for x in [0.0, 128.0] {
            let solid = crate::build::box_solid(
                DVec3::new(x, 0.0, 0.0),
                DVec3::new(x + 64.0, 64.0, 64.0),
                "BRICK/BRICKWALL001A",
                &mut ids,
            )
            .unwrap();
            history
                .apply(
                    &mut vmf,
                    &Edit::AddSolid {
                        entity: 1,
                        index: None,
                        solid: solid.clone(),
                    },
                )
                .unwrap();
            solids.push(solid);
        }
        let original = vmf.to_text();
        let retextured = |solid: &Solid, material: &str| {
            let mut solid = solid.clone();
            for side in solid.sides_mut() {
                side.material = material.to_owned();
            }
            solid
        };
        let steps = [
            vec![retextured(&solids[0], "A")],
            vec![retextured(&solids[0], "B"), retextured(&solids[1], "B")],
        ];
        for step in steps {
            history.apply_grouped(&mut vmf, &Edit::ReplaceSolids(step), 3).unwrap();
        }
        assert!(history.undo(&mut vmf).unwrap());
        assert_eq!(
            vmf.to_text(),
            original,
            "the second brush, first reached by the second step, is restored too"
        );
    }

    #[test]
    fn reads_connections() {
        let vmf = Vmf::parse(MAP).unwrap();
        let connections = entity(&vmf, 2).connections();
        assert_eq!(connections.len(), 2);
        assert_eq!(connections[1].parameter, "255 0 0");
        assert_eq!(connections[1].delay, 1.5);
        assert_eq!(connections[1].refires, 1);
        assert!(entity(&vmf, 3).connections().is_empty());
    }

    #[test]
    fn outputs_with_commas_or_missing_fields_are_kept() {
        let read = |value: &str| Connection::from_pair(&mallet_kv::Pair::new("OnTrigger", value)).unwrap();
        let commas = read("text,AddOutput,message Hello, world,1.5,1");
        assert_eq!(commas.parameter, "message Hello, world");
        assert_eq!((commas.delay, commas.refires), (1.5, 1));
        let short = read("door,Open");
        assert_eq!((short.target.as_str(), short.input.as_str()), ("door", "Open"));
        assert_eq!((short.parameter.as_str(), short.delay, short.refires), ("", 0.0, -1));

        let mut vmf = Vmf::parse(MAP).unwrap();
        let mut history = History::default();
        history
            .apply(&mut vmf, &Edit::SetConnections { entity: 3, connections: vec![commas.clone()] })
            .unwrap();
        let saved = Vmf::parse(&vmf.to_text()).unwrap();
        assert_eq!(entity(&saved, 3).connections(), [commas]);
    }

    #[test]
    fn setting_connections_undoes_to_the_exact_text() {
        let mut vmf = Vmf::parse(MAP).unwrap();
        let original = vmf.to_text();
        let mut history = History::default();
        let mut connections = entity(&vmf, 2).connections();
        connections.remove(0);
        history
            .apply(&mut vmf, &Edit::SetConnections { entity: 2, connections })
            .unwrap();
        assert_eq!(entity(&vmf, 2).connections().len(), 1);

        let added = Connection {
            output: "OnUser1".to_owned(),
            target: "relay".to_owned(),
            input: "Trigger".to_owned(),
            parameter: String::new(),
            delay: 0.0,
            refires: -1,
        };
        history
            .apply(
                &mut vmf,
                &Edit::SetConnections {
                    entity: 3,
                    connections: vec![added.clone()],
                },
            )
            .unwrap();
        assert_eq!(entity(&vmf, 3).connections(), [added]);
        assert!(vmf.to_text().contains("\"OnUser1\" \"relay,Trigger,,0,-1\""));

        assert!(history.undo(&mut vmf).unwrap());
        assert!(history.undo(&mut vmf).unwrap());
        assert_eq!(vmf.to_text(), original);
    }

    #[test]
    fn hiding_wraps_objects_in_hidden_blocks_and_showing_restores_them() {
        let mut vmf = Vmf::parse(MAP).unwrap();
        let mut ids = crate::IdAllocator::for_map(&vmf);
        let brush = crate::build::box_solid(DVec3::ZERO, DVec3::splat(64.0), "DEV/DEV_MEASUREGENERIC01B", &mut ids)
            .unwrap();
        let brush_id = brush.id().unwrap();
        let mut history = History::default();
        history
            .apply(&mut vmf, &Edit::AddSolid { entity: 1, index: None, solid: brush })
            .unwrap();
        let visible = vmf.to_text();

        let hide = Edit::SetHidden {
            solids: vec![brush_id],
            entities: vec![3],
            hidden: true,
        };
        history.apply(&mut vmf, &hide).unwrap();
        assert!(find_solid(&vmf, brush_id).is_none(), "a hidden brush leaves the map's solids");
        assert!(vmf.entities().all(|entity| entity.id() != Some(3)));
        assert_eq!(hidden_ids(&vmf), (vec![brush_id], vec![3]));
        assert!(vmf.to_text().contains("hidden"), "hidden objects are written in hidden blocks");
        let again = hide.apply(&mut vmf).unwrap();
        assert_eq!(
            again,
            Edit::SetHidden {
                solids: vec![],
                entities: vec![],
                hidden: false,
            }
        );

        assert!(history.undo(&mut vmf).unwrap());
        assert_eq!(vmf.to_text(), visible, "showing again restores the brush and entity");
        assert_eq!(hidden_ids(&vmf), (vec![], vec![]));
        assert!(history.undo(&mut vmf).unwrap());
        assert_eq!(hidden_ids(&vmf), (vec![], vec![]));
    }

    #[test]
    fn hiding_the_world_fails_and_changes_nothing() {
        let mut vmf = Vmf::parse(MAP).unwrap();
        let original = vmf.to_text();
        let error = Edit::SetHidden {
            solids: vec![],
            entities: vec![2, 1],
            hidden: true,
        }
        .apply(&mut vmf)
        .unwrap_err();
        assert_eq!(error, EditError::CannotHideWorld);
        assert_eq!(vmf.to_text(), original);
    }

    /// A box with the corners Hammer++ saves in every side's `vertices_plus` block.
    fn box_with_saved_corners(ids: &mut crate::IdAllocator) -> Solid {
        let mut solid =
            crate::build::box_solid(DVec3::ZERO, DVec3::new(64.0, 128.0, 32.0), "BRICK/BRICKWALL001A", ids).unwrap();
        let faces = crate::geometry::solid_faces(&solid);
        for (index, side) in solid.sides_mut().enumerate() {
            let face = faces.iter().find(|face| face.side == index).unwrap();
            let mut block = Block::new("vertices_plus");
            for corner in &face.vertices {
                block.push_pair("v", crate::format_vec3(*corner));
            }
            side.extra.push(Item::Block(block));
        }
        solid
    }

    /// The corners in a side's `vertices_plus` block, or `None` without one.
    fn saved_corners(side: &crate::Side) -> Option<Vec<DVec3>> {
        side.extra.iter().find_map(|item| match item {
            Item::Block(block) if block.name == "vertices_plus" => {
                Some(block.pairs().map(|pair| crate::parse_vec3(&pair.value).unwrap()).collect())
            }
            _ => None,
        })
    }

    /// Checks that every side has saved corners, that they are its real ones, and that they
    /// still run the same way round as the side's plane points.
    fn assert_saved_corners_fit(solid: &Solid) {
        let faces = crate::geometry::solid_faces(solid);
        assert_eq!(faces.len(), 6);
        for (index, side) in solid.sides().enumerate() {
            let face = faces.iter().find(|face| face.side == index).unwrap();
            let saved = saved_corners(side).expect("the side keeps its saved corners");
            assert_eq!(saved.len(), face.vertices.len());
            for corner in &face.vertices {
                assert!(
                    saved.iter().any(|point| point.distance(*corner) < 1e-3),
                    "{corner} is not among the saved corners {saved:?}"
                );
            }
            let around = |points: &[DVec3]| (points[0] - points[1]).cross(points[2] - points[1]);
            assert!(around(&saved).dot(around(&face.vertices)) > 0.0, "the saved corners run backwards");
        }
    }

    #[test]
    fn moving_and_resizing_a_brush_carry_its_saved_corners_along() {
        let mut vmf = Vmf::new_map();
        let mut ids = crate::IdAllocator::for_map(&vmf);
        let solid = box_with_saved_corners(&mut ids);
        assert_saved_corners_fit(&solid);
        let id = solid.id().unwrap();
        let mut history = History::default();
        let add = Edit::AddSolid { entity: 1, index: None, solid };
        history.apply(&mut vmf, &add).unwrap();
        let from = crate::geometry::Bounds { min: DVec3::ZERO, max: DVec3::new(64.0, 128.0, 32.0) };
        let turn = glam::DMat3::from_rotation_z(30.0_f64.to_radians());
        let mirror = glam::DMat3::from_diagonal(DVec3::new(-1.0, 1.0, 1.0));
        let transform = |linear| Edit::Transform {
            solids: vec![id],
            matrix: transform::around(DVec3::splat(16.0), linear),
            lock: TextureLock::Full,
        };
        let edits = [
            Edit::Translate { solids: vec![id], offset: DVec3::new(8.0, -16.0, 512.0) },
            Edit::Rescale {
                solids: vec![id],
                from,
                to: crate::geometry::Bounds { min: DVec3::ZERO, max: DVec3::new(64.0, 136.0, 32.0) },
            },
            transform(turn),
            transform(mirror),
        ];
        for edit in edits {
            let before = vmf.to_text();
            history.apply(&mut vmf, &edit).unwrap();
            let read = Vmf::parse(&vmf.to_text()).unwrap();
            let solid = read.world().unwrap().solids().find(|solid| solid.id() == Some(id)).unwrap();
            assert_saved_corners_fit(solid);
            history.undo(&mut vmf).unwrap();
            assert_eq!(vmf.to_text(), before);
        }
    }

    #[test]
    fn cutting_hollowing_and_merging_drop_saved_corners() {
        let mut ids = crate::IdAllocator::for_map(&Vmf::new_map());
        let solid = box_with_saved_corners(&mut ids);
        let cut = [DVec3::new(32.0, 0.0, 0.0), DVec3::new(32.0, 64.0, 0.0), DVec3::new(32.0, 0.0, 64.0)];
        let halves = crate::clip::split_solid(&solid, cut, "DEV/A", &mut ids).unwrap();
        let hole =
            crate::build::box_solid(DVec3::new(16.0, 16.0, -8.0), DVec3::new(48.0, 48.0, 40.0), "DEV/A", &mut ids)
                .unwrap();
        let carved = crate::carve::Carver::new(&hole).unwrap().carve(&solid, &mut ids).unwrap().unwrap();
        let mut neighbour = solid.clone();
        neighbour.renumber(&mut ids);
        neighbour.translate(DVec3::new(64.0, 0.0, 0.0));
        let merged = crate::merge::merge_solids(&[solid.clone(), neighbour], false, &mut ids).unwrap();
        let mut results = vec![halves.front, halves.back, merged.solid];
        results.extend(carved);
        results.extend(crate::hollow::hollow_solid(&solid, 4.0, &mut ids).unwrap());
        results.extend(crate::hollow::hollow_solid(&solid, -4.0, &mut ids).unwrap());
        for (index, result) in results.iter().enumerate() {
            assert!(result.sides().all(|side| saved_corners(side).is_none()), "brush {index} has old corners");
        }
    }
}
