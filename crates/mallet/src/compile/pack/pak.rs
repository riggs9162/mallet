//! Builds the list of files to pack: every file a map refers to that can be found, with
//! everything those files refer to in turn, each once.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::assets;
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

/// The files to pack, in the order they were found.
pub struct PakList<'a> {
    entries: Vec<Entry>,
    known: HashSet<String>,
    sources: &'a mut Sources,
    excludes: &'a Excludes,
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
        skip_software_vtx: bool,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Self {
        Self {
            entries: Vec::new(),
            known: HashSet::new(),
            sources,
            excludes,
            skip_software_vtx,
            cancelled,
            counts: Counts::default(),
            warnings: Vec::new(),
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Adds a file under a game path, unless that path is taken, the file is not there, or
    /// it is excluded. Says whether it was added.
    pub fn add(&mut self, internal: &str, external: Option<&str>, category: Category) -> bool {
        let internal = internal_form(internal);
        let key = internal.to_lowercase();
        let Some(external) = external.filter(|file| !file.is_empty()) else {
            return false;
        };
        if self.known.contains(&key) || !Path::new(external).is_file() {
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
        self.known.insert(key);
        self.entries.push(Entry {
            internal,
            external: external.to_owned(),
            category,
        });
        true
    }

    fn add_side(&mut self, file: &Option<SideFile>, category: Category) -> bool {
        file.as_ref()
            .is_some_and(|file| self.add(&file.internal, Some(&file.external), category))
    }

    /// Adds a file by its game path, looked up in the content sources.
    fn add_found(&mut self, internal: &str, category: Category) -> Option<String> {
        let external = self.sources.file(internal)?;
        self.add(internal, Some(&external), category).then_some(external)
    }

    /// Adds a model with its companion files, materials, gibs and included models.
    pub fn add_model(&mut self, internal: &str, skins: Option<&[i32]>) {
        if (self.cancelled)() {
            return;
        }
        let Some(external) = self.add_found(internal, Category::Model) else {
            return;
        };
        self.counts.models += 1;
        let mut vtx_materials = Vec::new();
        for companion in assets::model_companions(internal) {
            if companion.ends_with(".sw.vtx") && self.skip_software_vtx {
                continue;
            }
            let Some(file) = self.sources.file(&companion) else {
                continue;
            };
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
        let data = fs::read(&external).unwrap_or_default();
        let Some(references) = assets::model_references(&data, skins, &vtx_materials) else {
            self.warnings.push(format!("Could not read the model {external}"));
            return;
        };
        for material in &references.materials {
            self.add_material(material);
        }
        for model in &references.models {
            self.add_model(model, None);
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
        match assets::material_textures(&text) {
            Ok(textures) => {
                for texture in textures {
                    self.add_found(&texture, Category::Texture);
                }
            }
            Err(error) => {
                self.warnings.push(format!(
                    "Could not read the material {external} ({error}). Check that its braces and quotes are closed."
                ));
                return;
            }
        }
        for material in assets::material_materials(&text).unwrap_or_default() {
            self.add_material(&material);
        }
    }

    /// Adds a particle file with its materials and models.
    pub fn add_particle(&mut self, internal: &str) {
        let Some(external) = self.add_found(internal, Category::Particle) else {
            if !self.known.contains(&internal_form(internal).to_lowercase()) {
                self.warnings.push(format!("Could not find the particle file {internal}"));
            }
            return;
        };
        self.counts.particles += 1;
        let Some(references) = assets::particle_references(&fs::read(&external).unwrap_or_default()) else {
            self.warnings.push(format!("Could not read the particle file {external}"));
            return;
        };
        for material in &references.materials {
            self.add_material(material);
        }
        for model in &references.models {
            self.add_model(model, None);
        }
    }

    pub fn add_sound(&mut self, internal: &str) {
        if self.add_found(internal, Category::Sound).is_some() {
            self.counts.sounds += 1;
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
            if !self.known.contains(&internal_form(internal).to_lowercase()) {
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
        }
        for file in &map.entity_files {
            self.add_found(file, Category::Misc);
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

    /// The list as BSPZip reads it: for each file, its path in the map on one line and
    /// where it is read from on the next.
    pub fn list_text(&self) -> String {
        let newline = if cfg!(windows) { "\r\n" } else { "\n" };
        let mut text = String::new();
        for entry in &self.entries {
            text.push_str(&entry.internal);
            text.push_str(newline);
            text.push_str(&entry.external);
            text.push_str(newline);
        }
        text
    }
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
