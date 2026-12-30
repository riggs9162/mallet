//! Moving objects between the open map and linked VMFs.

use super::*;
use mallet_vmf::instance;
use std::io::Write;

impl Editor {
    /// Writes a new child first. Undo restores the parent without deleting a reusable file.
    pub fn create_instance_from_selection(
        &mut self,
        path: &Path,
        file: &str,
        rebase: impl Fn(&str) -> Option<String>,
    ) -> Result<(), String> {
        let mut objects = self.selected_objects()?;
        let document = self.document.as_ref().ok_or("No map is open")?;
        let map = &document.vmf;
        let faces: HashSet<_> = objects
            .solids
            .iter()
            .chain(objects.entities.iter().flat_map(Entity::solids))
            .flat_map(Solid::sides)
            .map(|side| side.id)
            .collect();
        let selected: HashSet<_> = objects.entities.iter().filter_map(Entity::id).collect();
        for entity in map.entities() {
            let inside = entity.id().is_some_and(|id| selected.contains(&id));
            for key in mallet_vmf::sides::SIDE_LIST_KEYS {
                if entity
                    .get(key)
                    .into_iter()
                    .flat_map(str::split_whitespace)
                    .filter_map(|value| value.parse::<u32>().ok())
                    .any(|id| inside != faces.contains(&id))
                {
                    return Err(format!(
                        "Select {} and all its linked faces together",
                        entity.classname()
                    ));
                }
            }
        }
        for entity in &mut objects.entities {
            if instance::is_placement_entity(entity) {
                return Err(format!("Leave {} in the parent map", entity.classname()));
            }
            if is_instance(entity) {
                let old = instance::instance_file(entity).ok_or("Selected instance has no file")?;
                let new = rebase(old).ok_or_else(|| format!("Cannot link {old} from this folder"))?;
                entity.set("file", new);
            }
        }
        let bounds = objects.bounds();
        if bounds.is_empty() {
            return Err("Selection has no usable origin".into());
        }
        let origin = objects.pivot.unwrap_or_else(|| bounds.center().round());
        let mut child = Document::untitled().vmf;
        let mut ids = IdAllocator::for_map(&child);
        let (mut add, _) =
            objects.plan_paste(&child, &mut ids, &PasteOptions::default(), -origin, TextureLock::Full)?;
        let groups = visgroup::groups(map);
        if !groups.is_empty() {
            add.push(visgroup::set_groups(&groups));
        }
        Edit::Batch(add).apply(&mut child).map_err(|error| error.to_string())?;
        let id = IdAllocator::for_map(map).object();
        let entity = self.point_entity(
            Some(id),
            instance::INSTANCE_CLASS,
            origin,
            &[("file".into(), file.into()), ("fixup_style".into(), "2".into())],
        );
        let mut edits = self.removal_edits()?;
        edits.push(Edit::AddEntity { index: None, entity });
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| format!("Choose a new VMF name. {}: {error}", path.display()))?;
        if let Err(error) = output
            .write_all(child.to_text().as_bytes())
            .and_then(|_| output.sync_all())
        {
            drop(output);
            let _ = std::fs::remove_file(path);
            return Err(format!("Cannot write {}: {error}", path.display()));
        }
        drop(output);
        self.instances.forget();
        self.apply_edit(&Edit::Batch(edits))?;
        self.select([Owner::Entity(id)], SelectMode::Replace);
        self.message = format!("Created {file}. Undo keeps the file on disk.");
        Ok(())
    }

    /// Expands every selected link in one edit after checking the entire nested tree.
    pub fn collapse_instances(&mut self) -> Result<(), String> {
        let targets: HashSet<_> = self.instance_targets().into_iter().collect();
        if targets.is_empty() {
            return Err("Select an instance to collapse".into());
        }
        for id in &targets {
            if self.entity(*id).is_some_and(|entity| !entity.connections().is_empty()) {
                return Err("Cannot collapse an instance with outputs on the wrapper".into());
            }
        }
        let dirty: HashSet<_> = self
            .tabs()
            .into_iter()
            .filter(|tab| tab.dirty)
            .filter_map(|tab| std::fs::canonicalize(tab.path).ok())
            .collect();
        let document = self.document.as_ref().ok_or("No map is open")?;
        let map = &document.vmf;
        let mut library = crate::instances::InstanceLibrary::default();
        library.set_instance_folders(self.instances.instance_folders().to_vec());
        let placed = library.place_some(map, document.path.as_deref(), &targets);
        if let Some(problem) = placed.problems.first() {
            return Err(format!("Instance {} {}", problem.entity, problem.detail));
        }
        if placed.instances.len() != targets.len() {
            return Err("Could not load every selected instance".into());
        }
        let mut ids = IdAllocator::for_map(map);
        let mut groups = visgroup::groups(map);
        let before = groups.clone();
        let mut edits = Vec::new();
        let mut pasted = Vec::new();
        for link in placed.instances {
            for path in &link.files {
                library.check_collapse(path)?;
                if path.canonicalize().is_ok_and(|path| dirty.contains(&path)) {
                    return Err(format!("Save {} before collapsing", path.display()));
                }
            }
            let start = pasted.len();
            for part in link.parts {
                let mut objects = Clipboard {
                    solids: part.world().ok_or("Instance has no world")?.solids().cloned().collect(),
                    entities: part.entities().cloned().collect(),
                    pivot: None,
                };
                if objects.is_empty() {
                    continue;
                }
                let mapping = merge_groups(&mut groups, &visgroup::groups(&part));
                for solid in &mut objects.solids {
                    regroup(solid_editor(solid), &mapping);
                }
                for entity in &mut objects.entities {
                    regroup(entity_editor(entity), &mapping);
                }
                let (add, owners) =
                    objects.plan_paste(map, &mut ids, &PasteOptions::default(), DVec3::ZERO, TextureLock::Full)?;
                edits.extend(add);
                pasted.extend(owners);
            }
            if pasted.len() == start {
                return Err(format!("Instance {} is empty", link.entity));
            }
            edits.push(Edit::RemoveEntity { entity: link.entity });
        }
        if groups != before {
            edits.push(visgroup::set_groups(&groups));
        }
        let count = pasted.len();
        self.apply_edit(&Edit::Batch(edits))?;
        self.select(pasted, SelectMode::Replace);
        self.message = format!("Collapsed {} instance(s) into {}", targets.len(), objects(count));
        Ok(())
    }
}
