//! Builds the list of files to pack: every file a map refers to that can be found, with
//! everything those files refer to in turn, each once.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use mallet_content::vpk::normalize;

use super::assets;
use super::held::HeldFiles;
use super::map::{MapContent, SideFile};
use super::sources::{comparable, is_inside, Sources};

/// What kind of content a packed file is, for the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Material,
    Texture,
    Model,
    Particle,
    Sound,
    Script,
    Resource,
    Misc,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Category::Material,
        Category::Texture,
        Category::Model,
        Category::Particle,
        Category::Sound,
        Category::Script,
        Category::Resource,
        Category::Misc,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::Material => "Materials",
            Category::Texture => "Textures",
            Category::Model => "Models",
            Category::Particle => "Particles",
            Category::Sound => "Sounds",
            Category::Script => "Scripts",
            Category::Resource => "Resources",
            Category::Misc => "Other files",
        }
    }
}

/// A file to pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The path the file gets in the map.
    pub internal: String,
    /// Where it is read from.
    pub external: String,
    pub category: Category,
    /// Whether the game ships another file under the same path, which this one replaces.
    pub replaces_game: bool,
}

/// What is left out of the pack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Excludes {
    /// Files on disk, lower case with backslashes.
    pub files: Vec<String>,
    /// Folders on disk, lower case with backslashes.
    pub folders: Vec<String>,
    /// Game paths, lower case with forward slashes.
    pub game_paths: HashSet<String>,
}

/// A file that something names and that is neither in the content folders nor in the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    pub path: String,
    /// The game path of the file that names it, or `None` when the map does.
    pub needed_by: Option<String>,
}

/// Whether a path is one the search only tries, so that nothing is wrong when it is not
/// there: the menu photos and the HDR faces of a sky, textures the game draws while it
/// runs, and names without a file.
fn is_guess(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let sky = path.strip_prefix("materials/skybox/").and_then(|sky| sky.strip_suffix(".vmt"));
    let is_sky_guess = sky.is_some_and(|sky| {
        let has_face = ["bk", "dn", "ft", "lf", "rt", "up"].iter().any(|face| sky.ends_with(face));
        !has_face || sky.contains("_hdr")
    });
    is_sky_guess
        || path.starts_with("materials/vgui/maps/menu_photos_")
        || name.starts_with("_rt_")
        || name.starts_with("env_cubemap.")
        || name.starts_with('.')
        || path.ends_with(".hdr.vtf")
        || !name.contains('.')
}

/// How many files of each kind were added, for the summary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub materials: usize,
    pub models: usize,
    pub particles: usize,
    pub sounds: usize,
    pub scripts: usize,
    pub vehicle_scripts: usize,
    pub effect_scripts: usize,
    pub res_files: usize,
}

/// Where the files of a list go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    /// Into the map itself.
    Map,
    /// Beside the map, into add-ons. What the map holds already is left where it is, and
    /// the files nobody could find are listed.
    Addons,
}

/// The files to pack, in the order they were found.
pub struct PakList<'a> {
    entries: Vec<Entry>,
    /// Where each game path is in `entries`.
    known: HashMap<String, usize>,
    /// The entries being followed, innermost last: what is added now is needed by the last.
    users: Vec<usize>,
    needs: Vec<(usize, usize)>,
    named: Vec<bool>,
    asked: HashSet<String>,
    missing: Vec<Missing>,
    sources: &'a mut Sources,
    excludes: &'a Excludes,
    held: &'a HeldFiles,
    destination: Destination,
    skip_software_vtx: bool,
    cancelled: &'a dyn Fn() -> bool,
    pub counts: Counts,
    /// Problems met while building the list, for the compile log.
    pub warnings: Vec<String>,
}

/// A game path as the list stores it: forward slashes, and a `folder/..` step taken out.
fn internal_form(path: &str) -> String {
    let path = path.replace('\\', "/");
    match (path.find('/'), path.rfind("/..")) {
        (Some(first), Some(last)) if last > first => format!("{}{}", &path[..first], &path[last + 3..]),
        _ => path,
    }
}

fn read_text(file: &str) -> String {
    String::from_utf8_lossy(&fs::read(file).unwrap_or_default()).into_owned()
}

impl<'a> PakList<'a> {
    pub fn new(
        sources: &'a mut Sources,
        excludes: &'a Excludes,
        held: &'a HeldFiles,
        destination: Destination,
        skip_software_vtx: bool,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            entries: Vec::new(),
            known: HashMap::new(),
            users: Vec::new(),
            needs: Vec::new(),
            named: Vec::new(),
            asked: HashSet::new(),
            missing: Vec::new(),
            sources,
            excludes,
            held,
            destination,
            skip_software_vtx,
            cancelled,
            counts: Counts::default(),
            warnings: Vec::new(),
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Which entry needs which other, as pairs of places in [`PakList::entries`].
    pub fn needs(&self) -> &[(usize, usize)] {
        &self.needs
    }

    /// For each entry, whether the map names it itself.
    pub fn named(&self) -> &[bool] {
        &self.named
    }

    /// The files that were not found. Empty unless the list is for add-ons.
    pub fn missing(&self) -> &[Missing] {
        &self.missing
    }

    /// Notes that the entry at `index` is needed by the file being followed, or by the map
    /// when no file is.
    fn link(&mut self, index: usize) {
        match self.users.last() {
            Some(&user) if user != index => self.needs.push((user, index)),
            Some(_) => {}
            None => self.named[index] = true,
        }
    }

    /// Runs `follow` with the entry added last as the file that needs what it adds.
    fn follow(&mut self, follow: impl FnOnce(&mut Self)) {
        self.users.push(self.entries.len() - 1);
        follow(self);
        self.users.pop();
    }

    /// Whether the map holds a file that is to stay there.
    fn stays_in_map(&self, internal: &str) -> bool {
        self.destination == Destination::Addons && self.held.contains(&normalize(&internal_form(internal)))
    }

    /// Lists a file as missing when none of the `places` it may lie in has it.
    fn note_missing(&mut self, places: &[String]) {
        let Some(first) = places.first().filter(|_| self.destination == Destination::Addons) else {
            return;
        };
        let path = normalize(&internal_form(first));
        if is_guess(&path) || !self.asked.insert(path.clone()) {
            return;
        }
        let missing = places.iter().all(|place| {
            !self.known.contains_key(&internal_form(place).to_lowercase())
                && !self.stays_in_map(place)
                && self.sources.is_missing(place)
        });
        if missing {
            let needed_by = self.users.last().map(|&user| self.entries[user].internal.clone());
            self.missing.push(Missing { path, needed_by });
        }
    }

    /// Adds a file under a game path, unless that path is taken, the file is not there, or
    /// it is excluded. Says whether it was added.
    pub fn add(&mut self, internal: &str, external: Option<&str>, category: Category) -> bool {
        let internal = internal_form(internal);
        let key = internal.to_lowercase();
        let Some(external) = external.filter(|file| !file.is_empty()) else {
            return false;
        };
        if let Some(&index) = self.known.get(&key) {
            self.link(index);
            return false;
        }
        if self.stays_in_map(&internal) || !Path::new(external).is_file() {
            return false;
        }
        let place = comparable(external);
        let excluded = self.excludes.files.contains(&place)
            || self.excludes.folders.iter().any(|folder| is_inside(&place, folder))
            || self.excludes.game_paths.contains(&key);
        if excluded {
            return false;
        }
        if external.len() > 256 {
            self.warnings
                .push(format!("The path is longer than 256 characters and may not pack: {external}"));
        }
        let index = self.entries.len();
        let replaces_game = self.sources.is_shipped(&key);
        self.known.insert(key, index);
        self.entries.push(Entry {
            internal,
            external: external.to_owned(),
            category,
            replaces_game,
        });
        self.named.push(false);
        self.link(index);
        true
    }

    fn add_side(&mut self, file: &Option<SideFile>, category: Category) -> bool {
        file.as_ref()
            .is_some_and(|file| self.add(&file.internal, Some(&file.external), category))
    }

    /// Adds a file by its game path, looked up in the content sources.
    pub fn add_found(&mut self, internal: &str, category: Category) -> Option<String> {
        let external = self.sources.file(internal)?;
        self.add(internal, Some(&external), category).then_some(external)
    }

    /// Adds a model with its companion files, materials, gibs and included models.
    pub fn add_model(&mut self, internal: &str, skins: Option<&[i32]>) {
        if (self.cancelled)() {
            return;
        }
        if self.stays_in_map(internal) {
            self.follow_held_model(internal, skins);
            return;
        }
        let Some(external) = self.add_found(internal, Category::Model) else {
            self.note_missing(&[internal.to_owned()]);
            return;
        };
        self.counts.models += 1;
        self.follow(|list| {
            let vtx_materials = list.add_companions(internal, &external);
            let data = fs::read(&external).unwrap_or_default();
            list.add_model_references(&data, &external, skins, &vtx_materials);
        });
    }

    /// Whether a companion file is one for old graphics cards that lies in another content
    /// source than its model. It was made for another version of the model, and add-ons
    /// should not take files from other games for nothing.
    fn is_stray(&self, companion: &str, file: &str, model: &str) -> bool {
        self.destination == Destination::Addons
            && companion.ends_with(".vtx")
            && !companion.ends_with(".dx90.vtx")
            && self.sources.origin(file) != self.sources.origin(model)
    }

    /// Adds the files that go with a model that lies at `model`, and gives the replacement
    /// materials its `.vtx` files name.
    fn add_companions(&mut self, internal: &str, model: &str) -> Vec<String> {
        let mut vtx_materials = Vec::new();
        for companion in assets::model_companions(internal) {
            if companion.ends_with(".sw.vtx") && self.skip_software_vtx {
                continue;
            }
            let Some(file) = self.sources.file(&companion) else {
                if companion.ends_with(".vvd") {
                    self.note_missing(&[companion]);
                }
                continue;
            };
            if self.is_stray(&companion, &file, model) {
                continue;
            }
            self.add(&companion, Some(&file), Category::Model);
            if companion.ends_with(".phy") {
                for gib in assets::phy_gibs(&fs::read(&file).unwrap_or_default()) {
                    self.add_model(&gib, None);
                }
            } else if companion.ends_with(".vtx") {
                match assets::vtx_materials(&fs::read(&file).unwrap_or_default()) {
                    Some(materials) => vtx_materials.extend(materials),
                    None => self.warnings.push(format!("Could not read the materials of {file}")),
                }
            }
        }
        vtx_materials
    }

    /// Adds what the `.mdl` file in `data`, which lies at `place`, refers to.
    fn add_model_references(&mut self, data: &[u8], place: &str, skins: Option<&[i32]>, vtx_materials: &[String]) {
        let Some(references) = assets::model_references(data, skins, vtx_materials) else {
            self.warnings.push(format!("Could not read the model {place}"));
            return;
        };
        self.add_references(&references);
    }

    fn add_references(&mut self, references: &assets::ModelReferences) {
        for places in references.materials.chunks(references.places.max(1)) {
            for material in places {
                self.add_material(material);
            }
            self.note_missing(places);
        }
        for model in &references.models {
            self.add_model(model, None);
        }
    }

    /// Adds what a model inside the map refers to, once. The model itself stays there.
    fn follow_held_model(&mut self, internal: &str, skins: Option<&[i32]>) {
        let path = normalize(&internal_form(internal));
        if !self.asked.insert(path.clone()) {
            return;
        }
        let mut vtx_materials = Vec::new();
        for companion in assets::model_companions(&path) {
            if companion.ends_with(".vtx") {
                let data = self.held.bytes(&companion).unwrap_or_default();
                vtx_materials.extend(assets::vtx_materials(&data).unwrap_or_default());
            }
        }
        let data = self.held.bytes(&path).unwrap_or_default();
        self.add_model_references(&data, &path, skins, &vtx_materials);
    }

    /// Adds a texture by its game path. `env_cubemap` is not a file but stands for the
    /// nearest cubemap, whatever a content folder may have under that name.
    pub fn add_texture(&mut self, internal: &str) {
        let is_cubemap = internal
            .strip_prefix("materials/env_cubemap.")
            .is_some_and(|ending| ending == "vtf" || ending == "hdr.vtf");
        if is_cubemap {
            return;
        }
        if self.add_found(internal, Category::Texture).is_none() {
            self.note_missing(&[internal.to_owned()]);
        }
    }

    /// Adds a material with its textures and the materials it refers to.
    pub fn add_material(&mut self, internal: &str) {
        if (self.cancelled)() {
            return;
        }
        let Some(external) = self.add_found(internal, Category::Material) else {
            return;
        };
        self.counts.materials += 1;
        let text = read_text(&external);
        self.follow(|list| match assets::material_textures(&text) {
            Ok(textures) => {
                for texture in &textures {
                    list.add_texture(texture);
                }
                for material in assets::material_materials(&text).unwrap_or_default() {
                    list.add_material(&material);
                    list.note_missing(&[material]);
                }
            }
            Err(error) => list.warnings.push(format!(
                "Could not read the material {external} ({error}). Check that its braces and quotes are closed."
            )),
        });
    }

    /// Adds a particle file with its materials and models. One the map holds already stays
    /// as it is, and what it refers to is found by reading the map.
    pub fn add_particle(&mut self, internal: &str) {
        if self.held.contains(&normalize(&internal_form(internal))) {
            return;
        }
        let Some(external) = self.add_found(internal, Category::Particle) else {
            let key = internal_form(internal).to_lowercase();
            if !self.known.contains_key(&key) && !self.sources.is_shipped(&key) {
                self.warnings.push(format!("Could not find the particle file {internal}"));
            }
            return;
        };
        self.counts.particles += 1;
        let Some(references) = assets::particle_references(&fs::read(&external).unwrap_or_default()) else {
            self.warnings.push(format!("Could not read the particle file {external}"));
            return;
        };
        self.follow(|list| list.add_references(&references));
    }

    pub fn add_sound(&mut self, internal: &str) {
        if self.add_found(internal, Category::Sound).is_some() {
            self.counts.sounds += 1;
        } else if [".wav", ".mp3", ".ogg"].iter().any(|ending| internal.to_ascii_lowercase().ends_with(ending)) {
            self.note_missing(&[internal.to_owned()]);
        }
    }

    /// Adds a VScript file with the scripts it includes, the models and sounds it
    /// precaches, and what its packing hints name.
    pub fn add_script(&mut self, internal: &str) {
        if (self.cancelled)() {
            return;
        }
        let with_ending = format!("{internal}.nut");
        let internal = if self.sources.file(internal).is_none() && self.sources.file(&with_ending).is_some() {
            with_ending.as_str()
        } else {
            internal
        };
        let Some(external) = self.add_found(internal, Category::Script) else {
            if !self.known.contains_key(&internal_form(internal).to_lowercase()) {
                self.warnings.push(format!("Could not find the script {internal}"));
            }
            return;
        };
        self.counts.scripts += 1;
        let references = assets::script_references(&read_text(&external));
        for script in &references.scripts {
            self.add_script(script);
        }
        for model in &references.models {
            self.add_model(model, None);
        }
        for sound in &references.sounds {
            self.add_sound(sound);
        }
        for folder in &references.folders {
            let folders = self.sources.directories(folder);
            if folders.is_empty() {
                self.warnings
                    .push(format!("Could not find the folder {folder} a script hint names"));
            }
            for file in folders.iter().flat_map(|folder| files_below(folder)) {
                self.add_file(&file);
            }
        }
        for file in &references.files {
            match self.sources.file(file) {
                Some(external) => self.add_by_ending(file, &external),
                None => self
                    .warnings
                    .push(format!("Could not find the file {file} a script hint names")),
            }
        }
    }

    /// Adds a file as what its ending says it is, so a material brings its textures and a
    /// model its companion files.
    fn add_by_ending(&mut self, internal: &str, external: &str) {
        let ending = internal.rsplit_once('.').map_or("", |(_, ending)| ending).to_ascii_lowercase();
        match ending.as_str() {
            "vmt" => self.add_material(internal),
            "pcf" => self.add_particle(internal),
            "mdl" => self.add_model(internal, None),
            "wav" | "mp3" | "ogg" => self.add_sound(internal),
            "nut" => self.add_script(internal),
            "res" => {
                if self.add(internal, Some(external), Category::Resource) {
                    self.add_res_materials(external);
                }
            }
            _ => {
                self.add(internal, Some(external), Category::Misc);
            }
        }
    }

    fn add_res_materials(&mut self, external: &str) {
        match assets::res_materials(&read_text(external)) {
            Ok(materials) => {
                for material in materials {
                    self.add_material(&material);
                }
            }
            Err(error) => self.warnings.push(format!("Could not read {external}: {error}")),
        }
    }

    /// Adds a file on disk under the game path it has in its content folder. Says whether
    /// the file lies in a content folder at all.
    pub fn add_file(&mut self, file: &Path) -> bool {
        if !file.is_file() {
            return false;
        }
        let Some(internal) = self.sources.game_path(file) else {
            return false;
        };
        self.add_by_ending(&internal, &file.to_string_lossy());
        true
    }

    /// Adds everything a map refers to.
    pub fn add_map(&mut self, map: &MapContent) {
        self.add_side(&map.nav, Category::Resource);
        self.add_side(&map.detail, Category::Material);
        self.add_side(&map.kv, Category::Resource);
        self.add_side(&map.loading_text, Category::Resource);
        self.add_side(&map.loading_image, Category::Texture);
        self.add_side(&map.radar_text, Category::Texture);
        self.add_side(&map.radar_tablet, Category::Resource);
        self.add_side(&map.panorama_icon, Category::Texture);
        if self.add_side(&map.particle_manifest, Category::Resource) {
            let manifest = map.particle_manifest.as_ref().map(|file| read_text(&file.external));
            for particle in assets::manifest_particles(&manifest.unwrap_or_default()) {
                self.add_particle(&particle);
            }
        }
        for particle in &map.particles {
            self.add_particle(particle);
        }
        for script in [&map.soundscape, &map.sound_script] {
            if self.add_side(script, Category::Resource) {
                let text = script.as_ref().map(|file| read_text(&file.external));
                for sound in assets::script_sounds(&text.unwrap_or_default()) {
                    self.add_sound(&sound);
                }
            }
        }
        for script in &map.vehicle_scripts {
            if self.add(&script.internal, Some(&script.external), Category::Script) {
                self.counts.vehicle_scripts += 1;
            }
        }
        for script in &map.effect_scripts {
            if self.add(&script.internal, Some(&script.external), Category::Script) {
                self.counts.effect_scripts += 1;
            }
        }
        for file in map.radar_images.iter().chain(&map.languages) {
            self.add(&file.internal, Some(&file.external), Category::Resource);
        }
        for model in &map.entity_models {
            self.add_model(model, None);
        }
        for prop in &map.props {
            self.add_model(&prop.model, prop.skins.as_deref());
        }
        for material in map.materials.iter().chain(&map.entity_materials) {
            self.add_material(material);
            let places = match material.strip_suffix(".spr") {
                Some(sprite) => vec![format!("{sprite}.vmt")],
                None => vec![material.clone()],
            };
            self.note_missing(&places);
        }
        for texture in &map.textures {
            self.add_texture(texture);
        }
        for file in &map.entity_files {
            self.add_found(file, Category::Misc);
            self.note_missing(&[file.clone()]);
        }
        for sound in &map.entity_sounds {
            self.add_sound(sound);
        }
        for script in &map.scripts {
            self.add_script(script);
        }
        for background in &map.panorama_backgrounds {
            self.add(&background.internal, Some(&background.external), Category::Material);
        }
        for res in &map.res_files {
            if self.add(&res.internal, Some(&res.external), Category::Resource) {
                self.counts.res_files += 1;
                self.add_res_materials(&res.external);
            }
        }
    }
}

/// A list of files as BSPZip reads it: for each file, its path in the map on one line and
/// where it is read from on the next.
pub fn list_text(entries: &[Entry]) -> String {
    let newline = if cfg!(windows) { "\r\n" } else { "\n" };
    let mut text = String::new();
    for entry in entries {
        text.push_str(&entry.internal);
        text.push_str(newline);
        text.push_str(&entry.external);
        text.push_str(newline);
    }
    text
}

/// Every file in a folder and the folders below it, sorted.
pub fn files_below(folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_owned()];
    while let Some(next) = pending.pop() {
        let Ok(children) = fs::read_dir(&next) else {
            continue;
        };
        for child in children.filter_map(Result::ok) {
            if child.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(child.path());
            } else {
                files.push(child.path());
            }
        }
    }
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_paths_lose_a_step_back() {
        assert_eq!(
            internal_form("materials\\vgui\\..\\hud\\logo.vmt"),
            "materials/hud/logo.vmt"
        );
        assert_eq!(internal_form("sound/a.wav"), "sound/a.wav");
    }
}
