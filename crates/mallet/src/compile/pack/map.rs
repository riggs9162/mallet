//! Everything one map needs packed: what its brushes, props and entities refer to, and the
//! files that go with a map by name, such as its nav mesh and its soundscapes.

use std::fs;

use mallet_content::vpk::normalize;

use super::assets;
use super::bsp::{Bsp, PropModel};
use super::entities::{self, Entity};
use super::held::HeldFiles;
use super::sources::Sources;

/// A file that goes with a map by name, found loose in a content folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideFile {
    /// The path the file has in the game.
    pub internal: String,
    /// Where it lies on disk.
    pub external: String,
}

/// What a map refers to, before any of it is looked up.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MapContent {
    pub nav: Option<SideFile>,
    pub detail: Option<SideFile>,
    pub kv: Option<SideFile>,
    pub loading_text: Option<SideFile>,
    pub loading_image: Option<SideFile>,
    pub radar_text: Option<SideFile>,
    pub radar_tablet: Option<SideFile>,
    pub panorama_icon: Option<SideFile>,
    pub particle_manifest: Option<SideFile>,
    pub soundscape: Option<SideFile>,
    pub sound_script: Option<SideFile>,
    pub vehicle_scripts: Vec<SideFile>,
    pub effect_scripts: Vec<SideFile>,
    pub radar_images: Vec<SideFile>,
    pub languages: Vec<SideFile>,
    pub panorama_backgrounds: Vec<SideFile>,
    pub res_files: Vec<SideFile>,
    pub entity_models: Vec<String>,
    pub props: Vec<PropModel>,
    /// The materials of brushes, the sky and the map's overviews.
    pub materials: Vec<String>,
    /// The textures of the materials that lie in the map itself.
    pub textures: Vec<String>,
    pub entity_materials: Vec<String>,
    pub entity_sounds: Vec<String>,
    pub entity_files: Vec<String>,
    /// The particle files named by manifests that lie in the map itself.
    pub particles: Vec<String>,
    pub scripts: Vec<String>,
}

fn side_file(sources: &mut Sources, internal: &str) -> Option<SideFile> {
    sources.loose(internal).map(|external| SideFile {
        internal: internal.to_owned(),
        external,
    })
}

/// The loose files an entity key names, one per entity that has the key.
fn keyed_files(sources: &mut Sources, entities: &[Entity], key: &str) -> Vec<SideFile> {
    entities
        .iter()
        .filter_map(|entity| entity.get(key))
        .filter_map(|file| side_file(sources, file))
        .collect()
}

impl MapContent {
    /// Gathers what the map `map_name` (its file name without `.bsp`) refers to.
    pub fn gather(bsp: &Bsp, map_name: &str, sources: &mut Sources) -> Self {
        let entities = entities::parse(&bsp.entities);
        let game_dir = sources.game_dir().to_owned();
        let mvm = map_name.contains("mvm");
        let mut content = Self {
            entity_models: entities::entity_models(&entities),
            props: bsp.props.clone(),
            materials: entities::world_materials(&bsp.material_names, &entities, map_name),
            entity_materials: entities::entity_materials(&entities, &game_dir),
            entity_sounds: entities::entity_sounds(&entities),
            entity_files: entities::entity_files(&entities),
            scripts: entities::entity_scripts(&entities),
            ..Self::default()
        };

        content.soundscape = side_file(sources, &format!("scripts/soundscapes_{map_name}.txt"))
            .or_else(|| side_file(sources, &format!("scripts/soundscapes_{map_name}.vsc")));
        content.sound_script = side_file(sources, &format!("maps/{map_name}_level_sounds.txt"));
        content.nav = side_file(sources, &format!("maps/{map_name}.nav"));
        let worldspawn = entities.iter().find(|entity| entity.classname() == "worldspawn");
        content.detail = worldspawn
            .and_then(|world| world.get("detailvbsp"))
            .and_then(|detail| side_file(sources, detail));
        content.vehicle_scripts = keyed_files(sources, &entities, "vehiclescript");
        content.effect_scripts = keyed_files(sources, &entities, "scriptfile");
        content.res_files = keyed_files(sources, &entities, "res_file");
        content
            .res_files
            .extend(side_file(sources, &format!("resource/roundinfo/{map_name}.res")));

        let overview = format!("materials/overviews/{map_name}.vmt");
        if sources.loose(&overview).is_some() {
            content.materials.push(overview);
        }
        content.radar_text = side_file(sources, &format!("resource/overviews/{map_name}.txt"));
        if let Some(radar) = &content.radar_text {
            let text = fs::read(&radar.external).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            content
                .materials
                .extend(assets::material_materials(&text).unwrap_or_default());
            for image in assets::radar_images(&text).unwrap_or_default() {
                content.radar_images.extend(side_file(sources, &image));
            }
        }
        let radar_material = format!("materials/overviews/{map_name}_radar.vmt");
        if sources.loose(&radar_material).is_some() {
            content.materials.push(radar_material);
        }

        content.add_held(&bsp.held);

        content.kv = side_file(sources, &format!("maps/{map_name}.kv"));
        content.loading_text = side_file(sources, &format!("maps/{map_name}.txt"));
        content.loading_image = [".jpg", ".jpeg"]
            .iter()
            .find_map(|ending| sources.loose(&format!("maps/{map_name}{ending}")))
            .map(|external| SideFile {
                internal: format!("maps/{map_name}.jpg"),
                external,
            });
        for resolution in ["360p", "1080p"] {
            let background = format!("materials/panorama/images/map_icons/screenshots/{resolution}/{map_name}.png");
            content.panorama_backgrounds.extend(side_file(sources, &background));
        }
        content.panorama_icon = side_file(
            sources,
            &format!("materials/panorama/images/map_icons/map_icon_{map_name}.svg"),
        );
        content.radar_tablet = side_file(
            sources,
            &format!("materials/models/weapons/v_models/tablet/tablet_radar_{map_name}.vtf"),
        );

        let particles = format!("{map_name}_particles").to_lowercase();
        let level_sounds = format!("{map_name}_level_sounds").to_lowercase();
        for (file, external) in sources.map_texts(map_name) {
            let lower = file.to_lowercase();
            let side = SideFile {
                internal: format!("maps/{file}"),
                external,
            };
            if lower.starts_with(&particles) {
                content.particle_manifest = Some(side);
            } else if lower.starts_with(&level_sounds) {
                content.sound_script = Some(side);
            } else {
                content.languages.push(side);
            }
        }
        if mvm {
            if let Some(script) = &mut content.sound_script {
                script.internal = "scripts/mvm_level_sound_tweaks.txt".to_owned();
            }
        }
        content
    }

    /// Adds what the files inside the map refer to: those stay where they are, but what
    /// they need may lie anywhere.
    fn add_held(&mut self, held: &HeldFiles) {
        for path in held.paths() {
            let kind = [".vmt", ".pcf", ".res", "_particles.txt", "_level_sounds.txt"]
                .into_iter()
                .find(|ending| path.ends_with(ending));
            let is_soundscape = path.starts_with("scripts/soundscapes_");
            if kind.is_none() && !is_soundscape {
                continue;
            }
            let bytes = held.bytes(&path).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            match kind {
                Some(".vmt") => {
                    self.materials
                        .extend(assets::material_materials(&text).unwrap_or_default());
                    self.textures.extend(
                        assets::material_textures(&text)
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|texture| !held.contains(&normalize(texture))),
                    );
                }
                Some(".pcf") => {
                    let references = assets::particle_references(&bytes).unwrap_or_default();
                    self.materials.extend(references.materials);
                    self.entity_models.extend(references.models);
                }
                Some(".res") => self.materials.extend(assets::res_materials(&text).unwrap_or_default()),
                Some("_particles.txt") => self.particles.extend(assets::manifest_particles(&text)),
                _ => self.entity_sounds.extend(assets::script_sounds(&text)),
            }
        }
    }
}
