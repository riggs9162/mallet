//! What a map's entities refer to: the materials, models, sounds, scripts and other files
//! their keys and outputs name.

use std::fs;
use std::path::Path;

use super::assets::{key_list, lists_key, table_value, SOUND_CHARACTERS};

const MATERIAL_KEYS: &str = include_str!("keys/vmfmaterialkeys.txt");
const MODEL_KEYS: &str = include_str!("keys/vmfmodelkeys.txt");
const SOUND_KEYS: &str = include_str!("keys/vmfsoundkeys.txt");

/// What separates the parts of an output in a compiled map.
const OUTPUT_SEPARATOR: char = '\u{1b}';
/// The endings of the seven materials a sky is made of.
const SKY_FACES: [&str; 7] = ["", "bk", "dn", "ft", "lf", "rt", "up"];
/// The inputs that set an entity's model.
const MODEL_INPUTS: [&str; 3] = ["SetModel", "SetCustomModel", "SetCustomModelWithClassAnimations"];

/// One entity: its keys and values in map order, outputs included.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entity {
    pub pairs: Vec<(String, String)>,
}

impl Entity {
    /// The value of the first key with this name, ignoring case.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.pairs
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value.as_str())
    }

    pub fn classname(&self) -> &str {
        self.get("classname").unwrap_or_default()
    }

    /// Every key once, with the value it has first, as an entity's own keys are read.
    fn keys(&self) -> impl Iterator<Item = (&str, &str)> {
        self.pairs.iter().enumerate().filter_map(|(index, (key, value))| {
            let repeated = self.pairs[..index].iter().any(|(earlier, _)| earlier.eq_ignore_ascii_case(key));
            (!repeated).then_some((key.as_str(), value.as_str()))
        })
    }

    /// Every output the entity fires.
    fn outputs(&self) -> impl Iterator<Item = Output> + '_ {
        self.pairs.iter().filter_map(|(_, value)| Output::parse(value))
    }
}

/// Reads the entity lump's text into entities.
pub fn parse(text: &str) -> Vec<Entity> {
    let mut entities = Vec::new();
    let mut current: Option<Entity> = None;
    for line in lines_outside_quotes(text) {
        let line = line.trim_matches(['\r', ' ', '\t', '\0']);
        match line {
            "{" => current = Some(Entity::default()),
            "}" => entities.extend(current.take()),
            _ => {
                let parts = split_on_quotes(line);
                if let (Some(entity), [_, key, _, value, ..]) = (current.as_mut(), parts.as_slice()) {
                    entity.pairs.push(((*key).to_owned(), (*value).to_owned()));
                }
            }
        }
    }
    entities
}

/// Whether the quote at `at` ends or starts a string, which one after a backslash does not.
fn is_quote(bytes: &[u8], at: usize) -> bool {
    bytes[at] == b'"' && (at == 0 || bytes[at - 1] != b'\\')
}

/// The lines of a text, where a line break inside a quoted value does not end the line.
fn lines_outside_quotes(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    for at in 0..bytes.len() {
        if is_quote(bytes, at) {
            quoted = !quoted;
        } else if bytes[at] == b'\n' && !quoted {
            lines.push(&text[start..at]);
            start = at + 1;
        }
    }
    lines.push(&text[start..]);
    lines
}

fn split_on_quotes(line: &str) -> Vec<&str> {
    let bytes = line.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    for at in 0..bytes.len() {
        if is_quote(bytes, at) {
            parts.push(&line[start..at]);
            start = at + 1;
        }
    }
    parts.push(&line[start..]);
    parts
}

/// An output of an entity: which input it fires on which entity, with what parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub target: String,
    pub input: String,
    pub parameter: String,
    /// For `RunScriptCode`: each call's function name followed by its arguments.
    pub script: Vec<String>,
}

impl Output {
    /// Reads an output from a key's value, or `None` when the value is not an output.
    ///
    /// An `AddOutput` that adds an output is read as the output it adds.
    pub fn parse(value: &str) -> Option<Self> {
        let parts: Vec<&str> = value.split(OUTPUT_SEPARATOR).collect();
        let [target, input, parameter, _, _] = parts.as_slice() else {
            return None;
        };
        let mut output = Self {
            target: (*target).to_owned(),
            input: (*input).to_owned(),
            parameter: (*parameter).to_owned(),
            script: Vec::new(),
        };
        if input.eq_ignore_ascii_case("addoutput") {
            if parameter.contains(':') {
                let added: Vec<&str> = parameter.split(':').collect();
                let [_, input, parameter, ..] = added.as_slice() else {
                    return None;
                };
                output.input = (*input).to_owned();
                output.parameter = (*parameter).to_owned();
            }
        } else if input.eq_ignore_ascii_case("runscriptcode") {
            if parameter.matches('`').count() % 2 != 0 {
                return None;
            }
            for call in parameter.split(';') {
                let call = call.replace(')', "");
                let mut parts = call.split('(').map(str::trim);
                output.script.push(parts.next().unwrap_or_default().to_owned());
                let arguments: Vec<&str> = parts.collect();
                if arguments.first().is_some_and(|first| first.starts_with('{')) {
                    output.script.push(arguments[0].to_owned());
                } else {
                    for argument in arguments {
                        output.script.extend(argument.split(',').map(|part| part.trim().to_owned()));
                    }
                }
            }
            for part in &mut output.script {
                *part = part.trim_matches('`').to_owned();
            }
        }
        Some(output)
    }

    /// Each part of the script with the part after it, which is a function's first argument.
    fn calls(&self) -> impl Iterator<Item = (&str, &str)> {
        self.script.windows(2).map(|pair| (pair[0].as_str(), pair[1].as_str()))
    }

    /// The command and its argument of a `Command` input such as `play ui/beep.wav`.
    fn console_command(&self) -> Option<(&str, &str)> {
        if !self.input.eq_ignore_ascii_case("command") {
            return None;
        }
        let mut words = self.parameter.split(' ');
        Some((words.next()?, words.next()?))
    }
}

/// The method a script part such as `self.SetModel` calls, when it starts with `prefix`.
fn method<'a>(part: &'a str, prefix: &str) -> Option<&'a str> {
    let dotted = format!(".{prefix}");
    let at = part.find(&dotted)?;
    let rest = &part[at + 1..];
    Some(rest.split(&dotted).next().unwrap_or(rest))
}

fn sky_materials(sky: &str) -> impl Iterator<Item = String> + '_ {
    SKY_FACES
        .iter()
        .flat_map(move |face| [format!("skybox/{sky}{face}.vmt"), format!("skybox/{sky}_hdr{face}.vmt")])
}

/// The material files the brushes of a map use, from the names the map stores, with its
/// sky, its detail sprites and its menu photos.
pub fn world_materials(material_names: &[String], entities: &[Entity], map: &str) -> Vec<String> {
    let mut materials: Vec<String> = material_names
        .iter()
        .map(|name| {
            let path = match name.strip_prefix('/') {
                Some(root) => format!("materials/{root}.vmt"),
                None => format!("materials/{name}.vmt"),
            };
            blend_patch_base(&path).unwrap_or(path)
        })
        .collect();
    let worldspawn = entities.iter().find(|entity| entity.classname() == "worldspawn");
    if let Some(sky) = worldspawn.and_then(|world| world.get("skyname")) {
        materials.extend(sky_materials(sky).map(|material| format!("materials/{material}")));
    }
    if let Some(detail) = worldspawn.and_then(|world| world.get("detailmaterial")) {
        materials.push(format!("materials/{detail}.vmt"));
    }
    let short_name = map.split('.').next().unwrap_or(map);
    materials.push(format!("materials/vgui/maps/menu_photos_{short_name}.vmt"));
    materials
}

/// The material a `maps/<map>/..._wvt_patch` material was made from. VBSP writes such a
/// patch for a blend material on a brush that is not a displacement, and packs it itself.
fn blend_patch_base(path: &str) -> Option<String> {
    let lower = path.to_ascii_lowercase();
    let rest_at = "materials/maps/".len();
    let rest = lower.strip_prefix("materials/maps/")?;
    let name_at = rest_at + rest.find('/')? + 1;
    let name_end = lower.len().checked_sub("_wvt_patch.vmt".len())?;
    (lower.ends_with("_wvt_patch.vmt") && name_end > name_at)
        .then(|| format!("materials/{}.vmt", &path[name_at..name_end]))
}

/// The material files entities name in their keys and outputs.
pub fn entity_materials(entities: &[Entity], game_dir: &Path) -> Vec<String> {
    let keys = key_list(MATERIAL_KEYS);
    let mut materials: Vec<String> = Vec::new();
    let mut sky_swappers: Vec<String> = Vec::new();
    for entity in entities {
        for (key, value) in entity.keys() {
            if lists_key(&keys, key) {
                materials.push(value.to_owned());
                if key.to_ascii_lowercase().starts_with("team_icon") {
                    materials.push(format!("{value}_locked"));
                }
            }
        }
        let class = entity.classname();
        if class.contains("skybox_swapper") {
            if let Some(sky) = entity.get("SkyboxName") {
                sky_swappers.extend(entity.get("targetname").map(str::to_ascii_lowercase));
                materials.extend(sky_materials(sky));
            }
        }
        if class.contains("sprite") || class.contains("glow") {
            if let Some(model) = entity.get("model") {
                let has_folder = model.get(..10).is_some_and(|start| start.eq_ignore_ascii_case("materials/"));
                materials.push(if has_folder { &model[10..] } else { model }.to_owned());
            }
        }
        if class.contains("item_teamflag") {
            if let Some(trail) = entity.get("flag_trail") {
                materials.extend(["", "_red", "_blu"].map(|team| format!("effects/{trail}{team}")));
            }
            if let Some(icon) = entity.get("flag_icon") {
                materials.extend(["", "_red", "_blue"].map(|team| format!("vgui/{icon}{team}")));
            }
        }
        if class.contains("env_funnel") {
            materials.push("sprites/flare6.vmt".to_owned());
        }
        if class.contains("env_embers") {
            materials.push("particle/fire.vmt".to_owned());
        }
        if class.starts_with("func_dust") {
            materials.push("particle/sparkles.vmt".to_owned());
        }
        if class.contains("vgui_slideshow_display") {
            if let Some(folder) = entity.get("directory") {
                materials.extend(slideshow_materials(game_dir, folder));
            }
        }
    }

    for output in entities.iter().flat_map(Entity::outputs) {
        match output.input.to_ascii_lowercase().as_str() {
            "setcountdownimage" => materials.push(format!("vgui/{}", output.parameter)),
            "command" => {
                if let Some(("r_screenoverlay", material)) = output.console_command() {
                    materials.push(material.to_owned());
                }
            }
            "setoverlaymaterial" => materials.push(output.parameter.clone()),
            "addoutput" => {
                let mut words = output.parameter.split(' ');
                if let (Some(key), Some(sky)) = (words.next(), words.next()) {
                    let swapper = sky_swappers.contains(&output.target.to_ascii_lowercase());
                    if swapper && key.eq_ignore_ascii_case("skyboxname") {
                        materials.extend(sky_materials(sky));
                    }
                }
            }
            "runscriptcode" => {
                for (function, argument) in output.calls() {
                    if function == "SetSkyboxTexture" {
                        materials.extend(sky_materials(argument));
                    } else if function.contains("SetScriptOverlayMaterial") {
                        materials.push(argument.to_owned());
                    }
                }
            }
            _ => {}
        }
    }

    materials
        .into_iter()
        .map(|material| {
            if material.ends_with(".vmt") || material.ends_with(".spr") {
                format!("materials/{material}")
            } else {
                format!("materials/{material}.vmt")
            }
        })
        .collect()
}

/// The materials directly in the folder a slideshow display shows.
fn slideshow_materials(game_dir: &Path, folder: &str) -> Vec<String> {
    let Ok(files) = fs::read_dir(game_dir.join("materials").join("vgui").join(folder)) else {
        return Vec::new();
    };
    let mut materials: Vec<String> = files
        .filter_map(Result::ok)
        .map(|file| file.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".vmt"))
        .map(|name| format!("vgui/{folder}/{name}"))
        .collect();
    materials.sort();
    materials
}

/// The models entities name in their keys and outputs.
pub fn entity_models(entities: &[Entity]) -> Vec<String> {
    let keys = key_list(MODEL_KEYS);
    let mut models = Vec::new();
    for entity in entities {
        let class = entity.classname();
        for (key, value) in entity.keys() {
            if class.starts_with("func") {
                if key.eq_ignore_ascii_case("gibmodel") {
                    models.push(value.to_owned());
                }
            } else if !class.starts_with("trigger") && !class.contains("sprite") {
                if lists_key(&keys, key) {
                    models.push(value.to_owned());
                } else if value == "item_sodacan" || value == "env_beverage" {
                    models.push("models/can.mdl".to_owned());
                } else if value == "tf_projectile_throwable" {
                    models.push("models/props_gameplay/small_loaf.mdl".to_owned());
                }
            }
        }
    }
    for output in entities.iter().flat_map(Entity::outputs) {
        if MODEL_INPUTS.contains(&output.input.as_str()) {
            models.push(output.parameter.clone());
        }
        for (function, argument) in output.calls() {
            let sets_model = method(function, "Set")
                .is_some_and(|name| MODEL_INPUTS.contains(&name) || name == "SetModelSimple");
            if sets_model {
                models.push(argument.to_owned());
            }
        }
    }
    models
}

/// The sounds entities name in their keys and outputs.
pub fn entity_sounds(entities: &[Entity]) -> Vec<String> {
    let keys = key_list(SOUND_KEYS);
    let mut sounds = Vec::new();
    for entity in entities {
        for (key, value) in entity.keys() {
            if lists_key(&keys, key) {
                sounds.push(format!("sound/{}", value.trim_matches(SOUND_CHARACTERS)));
            }
        }
    }
    for output in entities.iter().flat_map(Entity::outputs) {
        if output.input.to_ascii_lowercase().starts_with("playvo") {
            if !output.parameter.trim().is_empty() {
                sounds.push(format!("sound/{}", output.parameter));
            }
        } else if let Some(("play" | "playgamesound", sound)) = output.console_command() {
            sounds.push(format!("sound/{sound}"));
        }
        for (function, argument) in output.calls() {
            if method(function, "E") == Some("EmitSound") || function == "EmitAmbientSoundOn" {
                sounds.push(format!("sound/{argument}"));
            } else if function == "EmitSoundEx" {
                sounds.extend(table_value(argument, "sound_name").map(|sound| format!("sound/{sound}")));
            }
        }
    }
    sounds
}

/// Other files entities name: colour correction tables and upgrade files.
pub fn entity_files(entities: &[Entity]) -> Vec<String> {
    let mut files: Vec<String> = entities
        .iter()
        .filter(|entity| entity.classname().starts_with("color_correction"))
        .filter_map(|entity| entity.get("filename"))
        .map(str::to_owned)
        .collect();
    files.extend(
        entities
            .iter()
            .flat_map(Entity::outputs)
            .filter(|output| output.input.eq_ignore_ascii_case("setcustomupgradesfile"))
            .map(|output| output.parameter),
    );
    files
}

/// The VScript files entities run, each once.
pub fn entity_scripts(entities: &[Entity]) -> Vec<String> {
    let mut scripts: Vec<String> = Vec::new();
    for entity in entities {
        for (key, value) in &entity.pairs {
            if key.eq_ignore_ascii_case("vscripts") {
                scripts.extend(value.split(' ').map(|script| format!("scripts/vscripts/{}", script.trim())));
            }
            let Some(output) = Output::parse(value) else {
                continue;
            };
            if output.input.eq_ignore_ascii_case("runscriptfile") {
                scripts.push(format!("scripts/vscripts/{}", output.parameter));
            } else {
                for (function, argument) in output.calls() {
                    if function.ends_with("IncludeScript") {
                        scripts.push(format!("scripts/vscripts/{argument}"));
                    }
                }
            }
        }
    }
    let mut unique: Vec<String> = Vec::new();
    for script in scripts {
        if !unique.contains(&script) {
            unique.push(script);
        }
    }
    unique
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(target: &str, input: &str, parameter: &str) -> String {
        format!("{target}\u{1b}{input}\u{1b}{parameter}\u{1b}0\u{1b}-1")
    }

    fn entity(pairs: &[(&str, &str)]) -> Entity {
        Entity {
            pairs: pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn parses_the_entity_lump() {
        let text = "{\n\"classname\" \"worldspawn\"\n\"skyname\" \"sky_day01_01\"\n}\n{\n\"classname\" \"env_message\"\n\"message\" \"two\nlines {\"\n\"OnUser1\" \"a\u{1b}Kill\u{1b}\u{1b}0\u{1b}-1\"\n}\n\0";
        let entities = parse(text);
        assert_eq!(entities.len(), 2);
        assert_eq!(entities[0].get("SkyName"), Some("sky_day01_01"));
        assert_eq!(entities[1].get("message"), Some("two\nlines {"));
        assert_eq!(entities[1].outputs().count(), 1);
    }

    #[test]
    fn world_materials_cover_brushes_sky_and_detail() {
        let world = entity(&[
            ("classname", "worldspawn"),
            ("skyname", "sky_a"),
            ("detailmaterial", "detail/detailsprites"),
        ]);
        let names = ["BRICK/WALL".to_owned(), "maps/test/nature/blend_wvt_patch".to_owned()];
        let materials = world_materials(&names, &[world], "test.v2");
        assert_eq!(materials[0], "materials/BRICK/WALL.vmt");
        assert_eq!(materials[1], "materials/nature/blend.vmt");
        assert!(materials.contains(&"materials/skybox/sky_aup.vmt".to_owned()));
        assert!(materials.contains(&"materials/skybox/sky_a_hdrbk.vmt".to_owned()));
        assert!(materials.contains(&"materials/detail/detailsprites.vmt".to_owned()));
        assert_eq!(materials.last().unwrap(), "materials/vgui/maps/menu_photos_test.vmt");
        assert_eq!(materials.len(), 2 + 14 + 1 + 1);
    }

    #[test]
    fn entity_keys_and_outputs_name_materials() {
        let entities = [
            entity(&[("classname", "info_overlay"), ("material", "decals/stain")]),
            entity(&[("classname", "env_sprite"), ("model", "materials/sprites/glow.vmt")]),
            entity(&[("classname", "move_rope"), ("RopeMaterial", "cable/cable.vmt")]),
            entity(&[
                ("classname", "logic_relay"),
                ("OnTrigger", &output("cmd", "Command", "r_screenoverlay effects/tint")),
            ]),
            entity(&[("classname", "func_dustmotes")]),
        ];
        assert_eq!(
            entity_materials(&entities, Path::new("no such folder")),
            [
                "materials/decals/stain.vmt",
                "materials/sprites/glow.vmt",
                "materials/cable/cable.vmt",
                "materials/particle/sparkles.vmt",
                "materials/effects/tint.vmt",
            ]
        );
    }

    #[test]
    fn entity_keys_and_outputs_name_models_and_sounds() {
        let entities = [
            entity(&[("classname", "prop_dynamic"), ("model", "models/a.mdl")]),
            entity(&[
                ("classname", "func_breakable"),
                ("gibmodel", "models/gib.mdl"),
                ("model", "*4"),
            ]),
            entity(&[("classname", "env_sprite"), ("model", "sprites/glow.vmt")]),
            entity(&[
                ("classname", "ambient_generic"),
                ("message", "*ambient/hum.wav"),
                ("OnUser1", &output("p", "SetModel", "models/b.mdl")),
                ("OnUser2", &output("s", "RunScriptCode", "self.EmitSound(`fx/a.wav`);self.SetModelSimple(`models/c.mdl`)")),
                ("OnUser3", &output("c", "Command", "play ui/beep.wav")),
                ("OnUser4", &output("s", "RunScriptCode", "EmitSoundEx({sound_name = `fx/b.wav`, volume = 1})")),
            ]),
        ];
        assert_eq!(
            entity_models(&entities),
            ["models/a.mdl", "models/gib.mdl", "models/b.mdl", "models/c.mdl"]
        );
        assert_eq!(
            entity_sounds(&entities),
            ["sound/ambient/hum.wav", "sound/fx/a.wav", "sound/ui/beep.wav", "sound/fx/b.wav"]
        );
    }

    #[test]
    fn added_outputs_are_read_as_the_output_they_add() {
        let value = output("door", "AddOutput", "OnOpen relay:SetModel:models/d.mdl:0:-1");
        let parsed = Output::parse(&value).unwrap();
        assert_eq!(parsed.input, "SetModel");
        assert_eq!(parsed.parameter, "models/d.mdl");
        assert_eq!(Output::parse("plain value"), None);
    }

    #[test]
    fn scripts_and_other_files_are_found() {
        let entities = [
            entity(&[("classname", "logic_script"), ("vscripts", "a.nut lib/b")]),
            entity(&[
                ("classname", "color_correction"),
                ("filename", "materials/correction/cc.raw"),
                ("OnUser1", &output("s", "RunScriptFile", "a.nut")),
                ("OnUser2", &output("s", "RunScriptCode", "DoIncludeScript(`c`, null)")),
            ]),
        ];
        assert_eq!(
            entity_scripts(&entities),
            ["scripts/vscripts/a.nut", "scripts/vscripts/lib/b", "scripts/vscripts/c"]
        );
        assert_eq!(entity_files(&entities), ["materials/correction/cc.raw"]);
    }
}
