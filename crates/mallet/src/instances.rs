//! The maps the open map's `func_instance` entities place, read from disk and placed
//! where each instance puts them, so the views show and light them as the compiled map
//! will. They are only shown: the open map keeps just the instance entities, and saving
//! it writes nothing of what they place.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use mallet_content::parallel_map;
use mallet_vmf::instance::{self, Placement, MAX_DEPTH};
use mallet_vmf::{Entity, TopLevel, Vmf};

use crate::disk::{stamp, Stamp};
use crate::shared_instances::Bundle;

/// How often the files of placed instances are checked for changes.
const CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// One instance map read from disk.
struct LoadedFile {
    stamp: Option<Stamp>,
    contents: Result<Arc<Vmf>, String>,
}

/// The instance maps read so far, shared by every tab, and the files to watch.
#[derive(Default)]
pub struct InstanceLibrary {
    files: HashMap<PathBuf, LoadedFile>,
    /// Places an instance's file was looked for without being found, so it shows once
    /// it is saved there.
    missing: HashSet<PathBuf>,
    checked: Option<Instant>,
    /// Goes up whenever a map read before is forgotten, so scenes built before know to
    /// place their instances again.
    generation: u64,
    /// The game's instance folders (its `InstancePath` in each of its search folders), where
    /// VBSP looks for a map it finds neither beside the map nor below its `maps` folder.
    folders: Vec<PathBuf>,
}

/// One `func_instance` of the map with the contents it places.
pub struct PlacedInstance {
    /// The instance entity's id, which owns everything it places.
    pub entity: u32,
    /// Its map and each instance inside that map, every one already placed in the open
    /// map. They are kept apart because each map numbers its brush faces on its own.
    pub parts: Vec<Vmf>,
    /// The files it read, its own first.
    pub files: Vec<PathBuf>,
}

/// Something wrong with one of the map's instances, for Check for Problems.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceProblem {
    /// The instance entity's id.
    pub entity: u32,
    pub detail: String,
}

/// Every instance of a map, placed, and what kept any of them from showing.
#[derive(Default)]
pub struct Placed {
    pub instances: Vec<PlacedInstance>,
    pub problems: Vec<InstanceProblem>,
}

impl Placed {
    /// Every entity the instances place, for loading their models and decal sizes.
    pub fn entities(&self) -> impl Iterator<Item = &Entity> {
        self.instances
            .iter()
            .flat_map(|placed| &placed.parts)
            .flat_map(Vmf::entities)
    }
}

/// What placing one instance gathers.
struct Gathered {
    parts: Vec<Vmf>,
    files: Vec<PathBuf>,
    problems: Vec<String>,
}

impl InstanceLibrary {
    /// Places every instance of `vmf`, the map saved at `map`, reading the maps they
    /// name. An instance whose map cannot be found or read keeps only its own marker and
    /// gets a problem.
    ///
    /// The instances are placed on several threads at once, as carrying every brush of a
    /// city's instances into the map is most of the time a large map takes to open; the
    /// maps read are shared, so each file is still read once.
    pub fn place_all(&mut self, vmf: &Vmf, map: Option<&Path>) -> Placed {
        self.place_where(vmf, map, None, |_| true)
    }

    /// Rebuilds the whole tab or just the affected links, keeping shared snapshots isolated.
    pub fn place_document(&mut self, doc: &crate::document::Document, ids: Option<&HashSet<u32>>) -> Placed {
        let bundle = doc.bundle.as_deref();
        let child = doc.shared_child.as_ref().and_then(|link| bundle?.resolve(&link.name, None));
        let path = child.as_deref().or_else(|| doc.path.as_deref().filter(|_| bundle.is_none()));
        self.place_where(&doc.vmf, path, bundle, |id| ids.is_none_or(|ids| ids.contains(&id)))
    }

    /// Uses `folders` as the game's instance folders from now on, reading every map again
    /// when they change.
    pub fn set_instance_folders(&mut self, folders: Vec<PathBuf>) {
        if folders != self.folders {
            self.folders = folders;
            self.forget();
        }
    }

    /// The game's instance folders, as [`InstanceLibrary::set_instance_folders`] set them.
    pub fn instance_folders(&self) -> &[PathBuf] {
        &self.folders
    }

    /// Places the instances of `vmf` whose entity ids `wanted` accepts.
    fn place_where(
        &mut self,
        vmf: &Vmf,
        map: Option<&Path>,
        bundle: Option<&Bundle>,
        wanted: impl Fn(u32) -> bool,
    ) -> Placed {
        let top = map.and_then(Path::parent).map(Path::to_path_buf);
        let entities: Vec<(u32, &Entity)> = vmf
            .entities()
            .filter(|entity| instance::is_instance(entity))
            .filter_map(|entity| Some((entity.id()?, entity)))
            .filter(|(id, _)| wanted(*id))
            .collect();
        let library = Mutex::new(std::mem::take(self));
        let gathered = parallel_map(&entities, |(_, entity)| {
            let mut gathered = Gathered {
                parts: Vec::new(),
                files: Vec::new(),
                problems: Vec::new(),
            };
            Self::place_one(&library, entity, top.as_deref(), bundle, &mut Vec::new(), &mut gathered);
            gathered
        });
        *self = library.into_inner().unwrap_or_else(PoisonError::into_inner);
        let mut placed = Placed::default();
        for ((id, _), gathered) in entities.into_iter().zip(gathered) {
            placed.problems.extend(
                gathered
                    .problems
                    .into_iter()
                    .map(|detail| InstanceProblem { entity: id, detail }),
            );
            if !gathered.parts.is_empty() {
                placed.instances.push(PlacedInstance {
                    entity: id,
                    parts: gathered.parts,
                    files: gathered.files,
                });
            }
        }
        placed
    }

    /// Places one instance, already in the open map's space, and the instances inside
    /// it, with `library` locked only while its file is found and read. `holder` is the
    /// folder of the file the instance sits in, where VBSP looks for its `file` first;
    /// `chain` holds the files of the instances it sits in, so one that places itself is
    /// caught.
    fn place_one(
        library: &Mutex<Self>,
        entity: &Entity,
        holder: Option<&Path>,
        bundle: Option<&Bundle>,
        chain: &mut Vec<PathBuf>,
        gathered: &mut Gathered,
    ) {
        let Some(file) = instance::instance_file(entity) else {
            if chain.is_empty() {
                gathered.problems.push("names no map in its File key".to_owned());
            }
            return;
        };
        if chain.len() >= MAX_DEPTH {
            gathered.problems.push(format!(
                "places {file} more than {MAX_DEPTH} instances deep, so it is left out"
            ));
            return;
        }
        let lock = || library.lock().unwrap_or_else(PoisonError::into_inner);
        let found = match bundle {
            Some(bundle) => bundle.resolve(file, holder),
            None => lock().find(file, holder),
        };
        let Some(path) = found else {
            if bundle.is_some() {
                gathered.problems.push(format!(
                    "could not find {file} in the shared snapshot. Share linked VMFs again."
                ));
                return;
            }
            let place = match holder {
                Some(folder) => format!(
                    "; put it in {} or in the game's instance folder, where the compiler looks",
                    folder.display()
                ),
                None => "; save this map first, since instances are looked for in its folder".to_owned(),
            };
            gathered.problems.push(format!("could not find {file}{place}"));
            return;
        };
        if chain.contains(&path) {
            gathered.problems.push(format!(
                "{} places itself, so it is left out the second time",
                path.display()
            ));
            return;
        }
        let read = lock().read(&path);
        let contents = match read {
            Ok(contents) => contents,
            Err(error) => {
                gathered
                    .problems
                    .push(format!("could not read {}: {error}", path.display()));
                return;
            }
        };
        let mut part = instance::place(&contents, &Placement::of(entity));
        let nested: Vec<Entity> = part
            .entities()
            .filter(|entity| instance::is_instance(entity))
            .cloned()
            .collect();
        part.items
            .retain(|item| !matches!(item, TopLevel::Entity(entity) if instance::is_instance(entity)));
        gathered.files.push(path.clone());
        gathered.parts.push(part);
        if nested.is_empty() {
            return;
        }
        let inner = path.parent().map(Path::to_path_buf);
        chain.push(path);
        for entity in &nested {
            Self::place_one(library, entity, inner.as_deref(), bundle, chain, gathered);
        }
        chain.pop();
    }

    /// The first place `file` is found where VBSP looks for it from a file in `holder`.
    /// Places looked in are remembered, so the file shows once it is saved.
    fn find(&mut self, file: &str, holder: Option<&Path>) -> Option<PathBuf> {
        let candidates = instance::candidate_paths(file, holder, &self.folders);
        if let Some(found) = candidates
            .iter()
            .find(|path| self.files.contains_key(*path) || path.is_file())
        {
            return Some(found.clone());
        }
        self.missing.extend(candidates);
        None
    }

    /// The map at `path`, read again only when it is not read yet or has changed.
    fn read(&mut self, path: &Path) -> Result<Arc<Vmf>, String> {
        if let Some(loaded) = self.files.get(path) {
            return loaded.contents.clone();
        }
        let stamp = stamp(path);
        let contents = std::fs::read(path)
            .map_err(|error| mallet_content::plain_io_error(&error))
            .and_then(|bytes| Vmf::parse(&String::from_utf8_lossy(&bytes)).map_err(|error| error.to_string()))
            .map(Arc::new);
        self.files.insert(
            path.to_path_buf(),
            LoadedFile {
                stamp,
                contents: contents.clone(),
            },
        );
        contents
    }

    /// Rejects sources whose editor-only data would be silently lost by flattening.
    pub fn check_collapse(&self, path: &Path) -> Result<(), String> {
        let map = self.files.get(path).and_then(|file| file.contents.as_ref().ok()).ok_or("Instance unavailable")?;
        let (brushes, entities) = mallet_vmf::edit::hidden_ids(map);
        if !brushes.is_empty() || !entities.is_empty() {
            return Err(format!("Unhide the hidden objects in {} before collapsing", path.display()));
        }
        for entity in map.entities() {
            if entity.classname().eq_ignore_ascii_case("func_instance_io_proxy")
                || (instance::is_instance(entity) && !entity.connections().is_empty())
            {
                return Err(format!("Cannot flatten instance I/O in {}", path.display()));
            }
            if instance::is_instance(entity) && instance::instance_file(entity).is_none() {
                return Err(format!("An instance in {} has no file", path.display()));
            }
        }
        Ok(())
    }

    /// Whether an instance map read so far has changed on disk or a missing one has
    /// appeared since the last look, checking at most once a [`CHECK_INTERVAL`]. Changed
    /// maps are forgotten, so placing the instances again reads them anew.
    pub fn changed_on_disk(&mut self) -> bool {
        let now = Instant::now();
        if self
            .checked
            .is_some_and(|checked| now.duration_since(checked) < CHECK_INTERVAL)
        {
            return false;
        }
        self.checked = Some(now);
        let before = self.files.len();
        self.files.retain(|path, loaded| stamp(path) == loaded.stamp);
        let appeared = self.missing.iter().any(|path| path.is_file());
        if appeared {
            self.missing.clear();
        }
        let changed = appeared || self.files.len() != before;
        if changed {
            self.generation += 1;
        }
        changed
    }

    /// Forgets every map read, so they are all read again.
    pub fn forget(&mut self) {
        self.files.clear();
        self.missing.clear();
        self.generation += 1;
    }

    /// Changes whenever a map read before is forgotten.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether any map has instances to watch the files of.
    pub fn watching(&self) -> bool {
        !self.files.is_empty() || !self.missing.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;

    const INNER: &str = r#"world
{
	"id" "1"
	"classname" "worldspawn"
	solid
	{
		"id" "2"
		side
		{
			"id" "1"
			"plane" "(0 0 0) (16 0 0) (16 -16 0)"
			"material" "DEV/DEV_MEASUREGENERIC01B"
			"uaxis" "[1 0 0 0] 0.25"
			"vaxis" "[0 -1 0 0] 0.25"
			"rotation" "0"
			"lightmapscale" "16"
			"smoothing_groups" "0"
		}
	}
}
entity
{
	"id" "3"
	"classname" "light"
	"origin" "0 0 64"
}
"#;

    fn outer(file: &str) -> String {
        format!(
            "world\n{{\n\t\"id\" \"1\"\n\t\"classname\" \"worldspawn\"\n}}\nentity\n{{\n\t\"id\" \"9\"\n\t\"classname\" \"func_instance\"\n\t\"file\" \"{file}\"\n\t\"origin\" \"512 0 0\"\n}}\n"
        )
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("mallet-instances-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("instances/kit")).unwrap();
        folder
    }

    #[test]
    fn places_nested_instances_relative_to_their_own_file() {
        let root = folder("nested");
        std::fs::write(root.join("instances/kit/inner.vmf"), INNER).unwrap();
        std::fs::write(root.join("instances/kit/outer.vmf"), outer("inner.vmf")).unwrap();
        let map = Vmf::parse(&outer("instances/kit/outer.vmf")).unwrap();
        let mut library = InstanceLibrary::default();
        let placed = library.place_all(&map, Some(&root.join("map.vmf")));
        assert!(placed.problems.is_empty(), "{:?}", placed.problems);
        assert_eq!(placed.instances.len(), 1);
        let instance = &placed.instances[0];
        assert_eq!(instance.entity, 9);
        assert_eq!(instance.parts.len(), 2);
        let light = instance.parts[1].entities().next().unwrap();
        assert_eq!(light.origin(), Some(DVec3::new(1024.0, 0.0, 64.0)));
        assert!(instance.parts[0]
            .entities()
            .all(|entity| !instance::is_instance(entity)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_editor_shows_lights_and_picks_instances_without_saving_them() {
        use crate::editor::Editor;
        use crate::problems::ProblemKind;
        use crate::scene::Owner;

        let root = folder("editor");
        let mut kit = Editor::default();
        kit.new_map();
        kit.create_block(DVec3::new(-64.0, -64.0, -16.0), DVec3::new(64.0, 64.0, 0.0))
            .unwrap();
        kit.create_entity("light", DVec3::new(0.0, 0.0, 64.0), &[]).unwrap();
        kit.save(Some(root.join("instances/kit/tile.vmf"))).unwrap();

        let mut editor = Editor::default();
        editor.new_map();
        let file = ("file".to_owned(), "instances/kit/tile.vmf".to_owned());
        let id = editor
            .create_entity("func_instance", DVec3::new(512.0, 0.0, 0.0), &[file])
            .unwrap();
        assert!(editor.scene.meshes.iter().all(|mesh| !mesh.instanced));
        let map = root.join("map.vmf");
        editor.save(Some(map.clone())).unwrap();

        let instanced: Vec<_> = editor.scene.meshes.iter().filter(|mesh| mesh.instanced).collect();
        assert!(!instanced.is_empty());
        assert!(instanced
            .iter()
            .all(|mesh| mesh.owner == Some(Owner::Entity(id)) && mesh.solid.is_none()));
        let light = |editor: &Editor| {
            editor
                .scene
                .lighting
                .lights
                .iter()
                .find(|light| light.entity == Some(id))
                .map(|light| light.origin)
        };
        assert_eq!(light(&editor), Some(DVec3::new(512.0, 0.0, 64.0)));
        let down = editor
            .scene
            .surface_where(DVec3::new(500.0, 10.0, 256.0), DVec3::NEG_Z, |_| true);
        let hit = down.expect("a line traced down meets the instance's floor");
        assert!(hit.mesh.instanced && hit.face.side.is_none());
        assert!((hit.point.z - 0.0).abs() < 1e-6);
        assert!(editor
            .scene
            .surface_face(DVec3::new(500.0, 10.0, 256.0), DVec3::NEG_Z)
            .is_none());
        let picked = editor
            .scene
            .pick_ray(DVec3::new(500.0, 10.0, 256.0), DVec3::NEG_Z, &editor.models, false);
        assert_eq!(picked, Some(Owner::Entity(id)));

        let saved = std::fs::read_to_string(&map).unwrap();
        assert!(saved.contains("func_instance"));
        assert!(
            !saved.contains("\"light\""),
            "the instance's contents are not saved into the map"
        );

        editor.set_key_on(&[id], "origin", "1024 0 0").unwrap();
        assert_eq!(light(&editor), Some(DVec3::new(1024.0, 0.0, 64.0)));

        kit.create_entity("light", DVec3::new(32.0, 0.0, 64.0), &[]).unwrap();
        kit.save(None).unwrap();
        editor.instances.checked = None;
        assert!(editor.take_instance_changes(), "a saved instance map is read again");
        assert_eq!(editor.scene.lighting.lights.iter().filter(|light| light.entity == Some(id)).count(), 2);

        editor.set_key_on(&[id], "file", "instances/kit/gone.vmf").unwrap();
        assert!(editor.scene.meshes.iter().all(|mesh| !mesh.instanced));
        assert!(light(&editor).is_none());
        let problems = editor.check_for_problems();
        assert!(problems
            .iter()
            .any(|problem| problem.kind == ProblemKind::MissingInstance && problem.object == Some(Owner::Entity(id))));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_paste_lands_on_what_an_instance_places_and_sets_an_instance_down_by_its_origin() {
        use crate::editor::{Editor, PasteAt, PasteCursor};

        let root = folder("paste");
        let mut kit = Editor::default();
        kit.new_map();
        kit.create_block(DVec3::new(-32.0, -32.0, 0.0), DVec3::new(32.0, 32.0, 64.0))
            .unwrap();
        kit.save(Some(root.join("instances/kit/pillar.vmf"))).unwrap();

        let mut editor = Editor::default();
        editor.new_map();
        editor.grid = 16.0;
        editor
            .create_block(DVec3::new(-256.0, -256.0, -16.0), DVec3::new(256.0, 256.0, 0.0))
            .unwrap();
        let file = ("file".to_owned(), "instances/kit/pillar.vmf".to_owned());
        editor
            .create_entity("func_instance", DVec3::new(128.0, 0.0, 0.0), &[file])
            .unwrap();
        editor.save(Some(root.join("map.vmf"))).unwrap();
        editor.copy_selection().unwrap();
        let point_down_at = |editor: &mut Editor, x: f64, y: f64| {
            editor.paste_cursor = Some(PasteCursor::Ray {
                slot: 0,
                origin: DVec3::new(x, y, 512.0),
                direction: DVec3::NEG_Z,
            });
        };

        point_down_at(&mut editor, 120.0, 8.0);
        let top = editor.paste_point();
        let wanted = PasteAt::Surface {
            point: DVec3::new(120.0, 8.0, 64.0),
            normal: DVec3::Z,
        };
        assert_eq!(top, wanted);

        point_down_at(&mut editor, -124.0, 4.0);
        editor.paste_at_cursor().unwrap();
        assert!(editor.scene.meshes.iter().any(|mesh| mesh.instanced && mesh.selected));
        assert!(editor.follow_paste_cursor());
        assert_eq!(editor.overlay.transform, None);
        editor.drop_paste();
        let origins: Vec<DVec3> = editor
            .document
            .as_ref()
            .unwrap()
            .vmf
            .entities()
            .filter_map(mallet_vmf::Entity::origin)
            .collect();
        assert!(origins.contains(&DVec3::new(-128.0, 0.0, 0.0)), "{origins:?}");
    }

    #[test]
    fn finds_maps_only_where_the_compiler_looks() {
        let root = folder("where");
        std::fs::write(root.join("instances/kit/tile.vmf"), INNER).unwrap();
        let mut library = InstanceLibrary::default();
        let short = Vmf::parse(&outer("kit/tile.vmf")).unwrap();
        let placed = library.place_all(&short, Some(&root.join("map.vmf")));
        assert!(placed.instances.is_empty(), "no instances folder is searched beside the map");
        assert!(placed.problems[0].detail.contains("could not find kit/tile.vmf"));
        library.set_instance_folders(vec![root.join("instances")]);
        let placed = library.place_all(&short, Some(&root.join("map.vmf")));
        assert_eq!(placed.instances.len(), 1, "the game's instance folder is: {:?}", placed.problems);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reports_missing_files_and_cycles() {
        let root = folder("missing");
        std::fs::write(root.join("instances/kit/loop.vmf"), outer("loop.vmf")).unwrap();
        let mut library = InstanceLibrary::default();
        let missing = Vmf::parse(&outer("instances/kit/nowhere.vmf")).unwrap();
        let placed = library.place_all(&missing, Some(&root.join("map.vmf")));
        assert!(placed.instances.is_empty());
        assert_eq!(placed.problems.len(), 1);
        assert!(placed.problems[0].detail.contains("could not find"));
        let looping = Vmf::parse(&outer("instances/kit/loop.vmf")).unwrap();
        let placed = library.place_all(&looping, Some(&root.join("map.vmf")));
        assert_eq!(placed.instances.len(), 1);
        assert!(placed
            .problems
            .iter()
            .any(|problem| problem.detail.contains("places itself")));
        std::fs::write(root.join("instances/kit/nowhere.vmf"), INNER).unwrap();
        library.checked = None;
        assert!(library.changed_on_disk(), "a missing file that appears is noticed");
        let _ = std::fs::remove_dir_all(&root);
    }
}
