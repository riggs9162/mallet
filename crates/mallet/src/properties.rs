//! Reading and editing the keyvalues, flags and outputs of the selected entities. Shared
//! by the Object Properties window and the MCP tools, so both make the same undoable edits.

use std::collections::BTreeSet;

use mallet_content::EntityClass;
use mallet_vmf::edit::Edit;
use mallet_vmf::kv::clean_text;
use mallet_vmf::{Connection, Entity};

use crate::editor::Editor;
use crate::scene::Owner;

impl Editor {
    /// The entities the properties window edits: every selected entity, and the world
    /// when world brushes are selected, as in Hammer.
    pub fn property_targets(&self) -> Vec<u32> {
        let world = self
            .document
            .as_ref()
            .and_then(|document| document.vmf.world())
            .and_then(Entity::id);
        if self.properties_world {
            return world.into_iter().collect();
        }
        let mut ids = BTreeSet::new();
        for owner in &self.selection {
            match owner {
                Owner::Entity(id) => {
                    ids.insert(*id);
                }
                Owner::Solid(_) => ids.extend(world),
            }
        }
        ids.into_iter().collect()
    }

    /// The studio models the map's entities use, lower case with forward slashes, each
    /// with how many entities use it, sorted.
    pub fn used_models(&self) -> Vec<(String, usize)> {
        let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        let entities = self.document.iter().flat_map(|document| document.vmf.entities());
        for model in entities.filter_map(|entity| entity.get("model")) {
            let model = model.replace('\\', "/").to_ascii_lowercase();
            if model.ends_with(".mdl") {
                *counts.entry(model).or_default() += 1;
            }
        }
        counts.into_iter().collect()
    }

    /// The world or entity with this id.
    pub fn entity(&self, id: u32) -> Option<&Entity> {
        self.document.as_ref()?.vmf.entity_by_id(id)
    }

    /// The FGD class with this name, when game data is loaded.
    pub fn entity_class(&self, classname: &str) -> Option<&EntityClass> {
        self.game_data.as_deref()?.class(classname)
    }

    /// Sets a key on several entities as one undoable step. Entities that already have
    /// the value are left alone.
    pub fn set_key_on(&mut self, ids: &[u32], key: &str, value: &str) -> Result<(), String> {
        let (key, value) = (&*clean_text(key), &*clean_text(value));
        let edits: Vec<Edit> = ids
            .iter()
            .filter(|id| self.entity(**id).and_then(|entity| entity.get(key)) != Some(value))
            .map(|id| Edit::SetKey {
                entity: *id,
                key: key.to_owned(),
                value: value.to_owned(),
            })
            .collect();
        self.apply_edits(edits)
    }

    /// Sets and removes several keys on several entities as one undoable step: a key
    /// with a value is set, and one without is removed. Entities that have a value
    /// already, or lack a key that is to go, are left alone. Returns how many keyvalues
    /// changed.
    pub fn set_keys_on(&mut self, ids: &[u32], keys: &[(String, Option<String>)]) -> Result<usize, String> {
        let mut edits = Vec::new();
        for id in ids {
            let entity = self.entity(*id).ok_or_else(|| format!("no entity has id {id}"))?;
            for (key, value) in keys {
                match value.as_deref().map(clean_text) {
                    Some(value) if entity.get(&clean_text(key)) != Some(&*value) => edits.push(Edit::SetKey {
                        entity: *id,
                        key: clean_text(key).into_owned(),
                        value: value.into_owned(),
                    }),
                    None if entity.get(key).is_some() => edits.push(Edit::RemoveKey {
                        entity: *id,
                        key: key.clone(),
                    }),
                    _ => {}
                }
            }
        }
        let count = edits.len();
        self.apply_edits(edits)?;
        Ok(count)
    }

    /// Changes the class of several entities as one undoable step. Like Hammer, each
    /// gains the new class's default keyvalues for the keys it does not have yet, so a
    /// brush tied as `func_detail` and turned into a `func_door` gets the door's speed.
    pub fn set_class_on(&mut self, ids: &[u32], classname: &str) -> Result<(), String> {
        let classname = classname.trim();
        if classname.is_empty() {
            return Err("a class name cannot be empty".to_owned());
        }
        let edits = self.class_change_edits(ids, classname);
        self.apply_edits(edits)
    }

    /// Changes the class of what the properties window shows, as one undoable step.
    /// The world keeps its class: when `ids` holds it because world brushes are
    /// selected, those brushes are tied to a new entity of `classname` instead, as
    /// Hammer does, and the other entities change class. Returns the entities the window
    /// shows afterwards.
    pub fn set_class_of_targets(&mut self, ids: &[u32], classname: &str) -> Result<Vec<u32>, String> {
        let classname = classname.trim();
        if classname.is_empty() {
            return Err("a class name cannot be empty".to_owned());
        }
        let world = self.world_id();
        if !ids.iter().any(|id| Some(*id) == world) {
            self.set_class_on(ids, classname)?;
            return Ok(ids.to_vec());
        }
        if classname.eq_ignore_ascii_case(mallet_vmf::WORLD_CLASS) {
            return Ok(ids.to_vec());
        }
        if self.properties_world {
            return Err(mallet_vmf::edit::EditError::CannotReclassWorld.to_string());
        }
        let mut others: Vec<u32> = ids.iter().copied().filter(|id| Some(*id) != world).collect();
        let extra = self.class_change_edits(&others, classname);
        others.push(self.tie_world_brushes(classname, extra)?);
        Ok(others)
    }

    /// The id of the map's world.
    fn world_id(&self) -> Option<u32> {
        self.document.as_ref()?.vmf.world()?.id()
    }

    /// The edits that change the class of several entities the way
    /// [`Editor::set_class_on`] does, for a step that does more than that. The world is
    /// left out, as it is always `worldspawn`.
    pub(crate) fn class_change_edits(&self, ids: &[u32], classname: &str) -> Vec<Edit> {
        let defaults = self.class_defaults(classname);
        let has_fgd = self.entity_class(classname).is_some();
        let world = self.world_id();
        let mut edits = Vec::new();
        for id in ids {
            let Some(entity) = self.entity(*id) else { continue };
            if Some(*id) == world {
                continue;
            }
            if entity.classname() != classname {
                edits.push(Edit::SetKey {
                    entity: *id,
                    key: "classname".to_owned(),
                    value: classname.to_owned(),
                });
            }
            if !has_fgd {
                continue;
            }
            for (key, value) in &defaults {
                if entity.get(key).is_none() && !key.eq_ignore_ascii_case("origin") {
                    edits.push(Edit::SetKey {
                        entity: *id,
                        key: key.clone(),
                        value: value.clone(),
                    });
                }
            }
        }
        edits
    }

    /// Removes a key from every entity in `ids` that has it, as one undoable step.
    pub fn remove_key_on(&mut self, ids: &[u32], key: &str) -> Result<(), String> {
        let edits: Vec<Edit> = ids
            .iter()
            .filter(|id| self.entity(**id).is_some_and(|entity| entity.get(key).is_some()))
            .map(|id| Edit::RemoveKey {
                entity: *id,
                key: key.to_owned(),
            })
            .collect();
        self.apply_edits(edits)
    }

    /// Sets or clears one `spawnflags` bit on several entities as one undoable step.
    pub fn set_flag_on(&mut self, ids: &[u32], bit: u32, on: bool) -> Result<(), String> {
        let edits: Vec<Edit> = ids
            .iter()
            .filter_map(|id| {
                let flags = spawnflags(self.entity(*id)?);
                let changed = if on { flags | bit } else { flags & !bit };
                (changed != flags).then(|| Edit::SetKey {
                    entity: *id,
                    key: "spawnflags".to_owned(),
                    value: changed.to_string(),
                })
            })
            .collect();
        self.apply_edits(edits)
    }

    /// Replaces an entity's outputs as one undoable step.
    pub fn set_outputs(&mut self, id: u32, connections: Vec<Connection>) -> Result<(), String> {
        let connections: Vec<Connection> = connections.iter().map(Connection::cleaned).collect();
        if self
            .entity(id)
            .ok_or_else(|| format!("no entity has id {id}"))?
            .connections()
            == connections
        {
            return Ok(());
        }
        self.apply_edit(&Edit::SetConnections {
            entity: id,
            connections,
        })
    }

    /// Every targetname in the map, sorted and without repeats.
    pub fn targetnames(&self) -> Vec<String> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        let names: BTreeSet<String> = document
            .vmf
            .all_entities()
            .filter_map(|entity| entity.get("targetname"))
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        names.into_iter().collect()
    }

    /// Every class the map's entities use, sorted, with how many entities use it.
    pub fn map_classnames(&self) -> Vec<(String, usize)> {
        self.count_map_values(|entity| Some(entity.classname().to_owned()))
    }

    /// Every key the map's entities set, sorted, with how many entities set it.
    pub fn map_keys(&self) -> Vec<(String, usize)> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        let mut counts = std::collections::BTreeMap::<String, usize>::new();
        for entity in document.vmf.all_entities() {
            for item in &entity.items {
                if let mallet_vmf::EntityItem::Key(pair) = item {
                    if !pair.key.eq_ignore_ascii_case("id") {
                        *counts.entry(pair.key.to_ascii_lowercase()).or_default() += 1;
                    }
                }
            }
        }
        counts.into_iter().collect()
    }

    /// Every value the map's entities give `key`, sorted, with how many entities give it.
    pub fn map_values(&self, key: &str) -> Vec<(String, usize)> {
        self.count_map_values(|entity| entity.get(key).filter(|value| !value.is_empty()).map(str::to_owned))
    }

    fn count_map_values(&self, value: impl Fn(&Entity) -> Option<String>) -> Vec<(String, usize)> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        let mut counts = std::collections::BTreeMap::<String, usize>::new();
        for found in document.vmf.all_entities().filter_map(&value) {
            *counts.entry(found).or_default() += 1;
        }
        counts.into_iter().collect()
    }

    /// The keyvalues a new entity of a class starts with: every FGD default that is not
    /// empty, with `spawnflags` made of the flags that are on by default. Without an FGD
    /// for the class, lighting classes get the defaults of Source's own FGDs from the
    /// lighting catalogue, so a new light lights; other classes get zero angles.
    pub fn class_defaults(&self, classname: &str) -> Vec<(String, String)> {
        let Some(class) = self.entity_class(classname) else {
            return match mallet_vmf::light::lighting_class(classname) {
                Some(lighting) if !lighting.defaults.is_empty() => lighting
                    .defaults
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                    .collect(),
                _ => vec![("angles".to_owned(), "0 0 0".to_owned())],
            };
        };
        class
            .properties
            .iter()
            .filter_map(|property| {
                if property.kind == "flags" {
                    let bits: u32 = property
                        .choices
                        .iter()
                        .filter(|choice| choice.default_on)
                        .filter_map(|choice| choice.value.trim().parse::<u32>().ok())
                        .sum();
                    Some((property.name.clone(), bits.to_string()))
                } else {
                    (!property.default.is_empty()).then(|| (property.name.clone(), property.default.clone()))
                }
            })
            .collect()
    }

    fn apply_edits(&mut self, mut edits: Vec<Edit>) -> Result<(), String> {
        match edits.len() {
            0 => Ok(()),
            1 => self.apply_edit(&edits.remove(0)),
            _ => self.apply_edit(&Edit::Batch(edits)),
        }
    }
}

/// The entity's `spawnflags` as a number, 0 when missing or malformed.
pub fn spawnflags(entity: &Entity) -> u32 {
    entity
        .get("spawnflags")
        .and_then(|flags| flags.trim().parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use glam::DVec3;
    use serde_json::json;

    use super::*;
    use crate::tools::run;
    use crate::tools::test_game::json_of;

    /// Checks that every line of the saved map ends as the compilers expect: a quoted
    /// string never runs on to the next line.
    fn saved(editor: &Editor) -> String {
        let text = editor.document.as_ref().unwrap().vmf.to_text();
        for line in text.split("\r\n") {
            assert!(!line.contains(['\r', '\n']), "{line:?}");
            assert_eq!(line.matches('"').count() % 2, 0, "{line:?}");
        }
        text
    }

    #[test]
    fn entered_line_breaks_and_quotes_stay_out_of_the_map() {
        let mut editor = Editor::default();
        editor.new_map();
        let keys = [("fogcolor2\n".to_owned(), "1 2 3\r\n".to_owned())];
        let sky = editor.create_entity("sky_camera\n", DVec3::ZERO, &keys).unwrap();
        editor.set_key_on(&[sky], "fogcolor", "79 67 57\n").unwrap();
        let steps = |editor: &Editor| editor.document.as_ref().unwrap().history.undo_steps();
        let before = steps(&editor);
        editor.set_key_on(&[sky], "fogcolor", "79 67 57\n").unwrap();
        assert_eq!(steps(&editor), before, "the entity has the value already");

        let relay = editor.create_entity("logic_relay", DVec3::ZERO, &[]).unwrap();
        let calls = [
            ("set_entity_key", json!({ "id": sky, "key": "fogdir", "value": "1 0 0\n" })),
            ("set_entity_keys", json!({ "ids": [sky], "keys": { "targetname": "the \"sky\"\r\n" } })),
            ("set_entity_key", json!({ "id": relay, "key": "message", "value": "one\\ntwo" })),
            (
                "set_entity_outputs",
                json!({ "id": relay, "outputs": [
                    { "output": "OnTrigger\n", "target": "sky\n", "input": "AddOutput", "parameter": "message \"a\nb\"\n" }
                ] }),
            ),
            (
                "add_entity_outputs",
                json!({ "id": relay, "outputs": [{ "output": "OnSpawn", "target": "sky", "input": "Kill\r\n" }] }),
            ),
        ];
        for (tool, args) in calls {
            assert!(!run(&mut editor, tool, &args).is_error, "{tool}");
        }
        let text = saved(&editor);
        for line in [
            "\t\"classname\" \"sky_camera\"\r\n",
            "\t\"fogcolor\" \"79 67 57\"\r\n",
            "\t\"fogcolor2\" \"1 2 3\"\r\n",
            "\t\"fogdir\" \"1 0 0\"\r\n",
            "\t\"targetname\" \"the 'sky'\"\r\n",
            "\t\"message\" \"one\\ntwo\"\r\n",
            "\t\t\"OnTrigger\" \"sky,AddOutput,message 'a b',0,-1\"\r\n",
            "\t\t\"OnSpawn\" \"sky,Kill,,0,-1\"\r\n",
        ] {
            assert!(text.contains(line), "{line:?} is not in {text}");
        }
    }

    #[test]
    fn names_given_while_pasting_and_tying_are_cleaned() {
        let mut editor = Editor::default();
        editor.new_map();
        let keys = [("targetname".to_owned(), "lamp".to_owned())];
        let light = editor.create_entity("light", DVec3::ZERO, &keys).unwrap();
        assert!(!run(&mut editor, "select", &json!({ "entities": [light] })).is_error);
        assert!(!run(&mut editor, "copy_selection", &json!({})).is_error);
        let paste = run(&mut editor, "paste", &json!({ "prefix": "a\n", "suffix": "\"b\"\r\n" }));
        json_of(&paste);
        assert!(editor.targetnames().contains(&"alamp'b'".to_owned()), "{:?}", editor.targetnames());

        let block = json!({ "min": [0, 0, 0], "max": [64, 64, 64] });
        assert!(!run(&mut editor, "create_block", &block).is_error);
        assert!(!run(&mut editor, "tie_to_entity", &json!({ "classname": "func_\"detail\"" })).is_error);
        let document = editor.document.as_ref().unwrap();
        assert!(document.vmf.entities().any(|entity| entity.classname() == "func_'detail'"));
    }

    #[test]
    fn a_map_opened_with_a_line_break_in_a_value_is_saved_without_it() {
        let mut editor = Editor::default();
        editor.new_map();
        let map = "world { \"id\" \"1\" \"classname\" \"worldspawn\" }\n\
                   hidden { entity { \"id\" \"2\" \"classname\" \"sky_camera\" \"fogcolor\" \"79 67 57\n\" } }";
        editor.document.as_mut().unwrap().vmf = mallet_vmf::Vmf::parse(map).unwrap();
        assert!(saved(&editor).contains("\"fogcolor\" \"79 67 57\"\r\n"));
    }
}
