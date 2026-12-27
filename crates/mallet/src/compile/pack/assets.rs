//! Reads what one content file refers to: the materials and models of a model, the
//! textures of a material, the sounds of a soundscape and so on. Every reader takes the
//! file's bytes or text and gives game paths back, so none of them touches the disk.

use mallet_kv::{Block, Item, Pair};

const TEXTURE_KEYS: &str = include_str!("keys/texturekeys.txt");
const MATERIAL_KEYS: &str = include_str!("keys/materialkeys.txt");

/// The characters sound names carry in front of the file name, such as `*` for streamed
/// sounds and `#` for music.
pub const SOUND_CHARACTERS: [char; 13] = ['*', '#', '@', '>', '<', '^', '(', ')', '}', '$', '!', '?', ' '];

/// The file endings that go with a model, in the order they are packed.
const MODEL_COMPANIONS: [&str; 8] = [
    ".dx80.vtx",
    ".dx90.vtx",
    ".phy",
    ".sw.vtx",
    ".vtx",
    ".xbox.vtx",
    ".vvd",
    ".ani",
];

/// The entries of a key list file, one per line.
pub fn key_list(text: &'static str) -> Vec<&'static str> {
    text.lines().map(str::trim).filter(|line| !line.is_empty()).collect()
}

/// Whether a key list names `key`, ignoring case.
pub fn lists_key(list: &[&str], key: &str) -> bool {
    list.iter().any(|entry| entry.eq_ignore_ascii_case(key))
}

/// Little-endian values read from a file's bytes; anything outside the file is `None`.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn slice(&self, at: i64, length: usize) -> Option<&[u8]> {
        let start = usize::try_from(at).ok()?;
        self.0.get(start..start.checked_add(length)?)
    }

    fn i32(&self, at: i64) -> Option<i32> {
        self.slice(at, 4)
            .map(|bytes| i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn i16(&self, at: i64) -> Option<i16> {
        self.slice(at, 2).map(|bytes| i16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u16(&self, at: i64) -> Option<u16> {
        self.slice(at, 2).map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    /// The text from `at` up to the next zero byte or the end of the file.
    fn string(&self, at: i64) -> Option<String> {
        let start = usize::try_from(at).ok()?;
        let rest = self.0.get(start..)?;
        let length = rest.iter().position(|&byte| byte == 0).unwrap_or(rest.len());
        Some(latin1(&rest[..length]))
    }
}

/// Text made of one character per byte, as the engine's own files are.
pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

/// What a model refers to besides its companion files.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ModelReferences {
    pub materials: Vec<String>,
    /// How many of `materials` in a row are places to look for the same material: one for
    /// each material folder a model names, and 1 for files that name their materials whole.
    pub places: usize,
    pub models: Vec<String>,
}

/// The companion files of a model, such as its `.vvd` and `.phy`.
pub fn model_companions(path: &str) -> Vec<String> {
    let name_start = path.rfind(['/', '\\']).map_or(0, |slash| slash + 1);
    let stem = match path[name_start..].rfind('.') {
        Some(dot) => &path[..name_start + dot],
        None => path,
    };
    MODEL_COMPANIONS.iter().map(|ending| format!("{stem}{ending}")).collect()
}

/// The materials and models a `.mdl` file refers to.
///
/// With `skins`, only the materials of those skins are given, as a static prop uses one
/// skin; without, every material in every material folder of the model. `vtx_materials`
/// are the replacement materials its `.vtx` files name. Models are the ones it includes
/// and the damaged versions a door model lists.
pub fn model_references(data: &[u8], skins: Option<&[i32]>, vtx_materials: &[String]) -> Option<ModelReferences> {
    let file = Bytes(data);
    let version = file.i32(4)?;
    let texture_count = file.i32(204)?;
    let texture_offset = i64::from(file.i32(208)?);
    let folder_count = file.i32(212)?;
    let folder_offset = i64::from(file.i32(216)?);
    let skin_reference_count = file.i32(220)?;
    let skin_family_count = file.i32(224)?;
    let skin_offset = i64::from(file.i32(228)?);
    let body_part_count = file.i32(232)?;
    let body_part_offset = i64::from(file.i32(236)?);
    let keyvalue_offset = i64::from(file.i32(312)?);
    let keyvalue_length = file.i32(316)?;
    let include_count = file.i32(336)?;
    let include_offset = i64::from(file.i32(340)?);

    let mut textures = Vec::new();
    for index in 0..i64::from(texture_count.max(0)) {
        let record = texture_offset + index * 64;
        let name_offset = i64::from(file.i32(record)?);
        textures.push(file.string(record + name_offset)?);
    }
    let mut folders = Vec::new();
    for index in 0..i64::from(folder_count.max(0)) {
        let offset = i64::from(file.i32(folder_offset + index * 4)?);
        folders.push(file.string(offset)?.trim_start_matches(['/', '\\']).to_owned());
    }

    let mut references = ModelReferences {
        places: folders.len().max(1),
        ..ModelReferences::default()
    };
    let mut add = |folder: &str, texture: &str| {
        references
            .materials
            .push(collapse_slashes(&format!("materials/{folder}{texture}.vmt")));
    };
    match skins {
        Some(skins) => {
            let mut used: Vec<i32> = Vec::new();
            for part in 0..i64::from(body_part_count.max(0)) {
                let part_at = body_part_offset + part * 16;
                let model_count = file.i32(part_at + 4)?;
                let model_offset = i64::from(file.i32(part_at + 12)?);
                for model in 0..i64::from(model_count.max(0)) {
                    let model_at = part_at + model_offset + model * 148;
                    let mesh_count = file.i32(model_at + 72)?;
                    let mesh_offset = i64::from(file.i32(model_at + 76)?);
                    for mesh in 0..i64::from(mesh_count.max(0)) {
                        let material = file.i32(model_at + mesh_offset + mesh * 116)?;
                        if !used.contains(&material) {
                            used.push(material);
                        }
                    }
                }
            }
            let families = skin_family_count.max(0);
            let mut wanted: Vec<i32> = skins.to_vec();
            if !wanted.contains(&0) && wanted.iter().any(|&skin| skin >= families) {
                wanted.push(0);
            }
            for skin in wanted.into_iter().filter(|skin| (0..families).contains(skin)) {
                for &material in &used {
                    if !(0..skin_reference_count).contains(&material) {
                        continue;
                    }
                    let cell = i64::from(skin) * i64::from(skin_reference_count) + i64::from(material);
                    let texture = file.i16(skin_offset + cell * 2)?;
                    let Some(texture) = usize::try_from(texture).ok().and_then(|index| textures.get(index)) else {
                        continue;
                    };
                    for folder in &folders {
                        add(folder, texture);
                    }
                }
            }
        }
        None => {
            for texture in &textures {
                for folder in &folders {
                    add(folder, texture);
                }
            }
        }
    }
    for texture in vtx_materials {
        for folder in &folders {
            add(folder, texture);
        }
    }

    if version > 44 {
        for index in 0..i64::from(include_count.max(0)) {
            let record = include_offset + index * 8;
            let name_offset = i64::from(file.i32(record + 4)?);
            if name_offset != 0 {
                references.models.push(file.string(record + name_offset)?);
            }
        }
    }
    if keyvalue_length > 1 {
        let text = file.slice(keyvalue_offset, keyvalue_length as usize - 1).map(latin1);
        references
            .models
            .extend(text.as_deref().map(door_damage_models).unwrap_or_default());
    }
    Some(references)
}

/// The damaged versions a door model lists in its `door_options`.
fn door_damage_models(keyvalues: &str) -> Vec<String> {
    let Ok(items) = mallet_kv::parse(keyvalues) else {
        return Vec::new();
    };
    blocks(&items)
        .flat_map(|root| root.blocks_named("door_options"))
        .flat_map(|door| door.blocks_named("defaults"))
        .flat_map(|defaults| ["damage1", "damage2", "damage3"].into_iter().filter_map(|key| defaults.get(key)))
        .map(|model| format!("models/{model}.mdl"))
        .collect()
}

/// The replacement materials a `.vtx` file names for its levels of detail.
pub fn vtx_materials(data: &[u8]) -> Option<Vec<String>> {
    let file = Bytes(data);
    let mut materials = Vec::new();
    let lod_count = file.i32(20)?;
    if lod_count <= 0 {
        return Some(materials);
    }
    let list_offset = i64::from(file.i32(24)?);
    for lod in 0..i64::from(lod_count) {
        let list = list_offset + lod * 8;
        let count = file.i32(list)?;
        let first = list + i64::from(file.i32(list + 4)?);
        for index in 0..i64::from(count.max(0)) {
            let record = first + index * 6;
            let name_offset = i64::from(file.i32(record + 2)?);
            if name_offset != 0 {
                materials.push(file.string(record + name_offset)?);
            }
        }
    }
    Some(materials)
}

/// The gib and ragdoll models a `.phy` file's `break` blocks name.
pub fn phy_gibs(data: &[u8]) -> Vec<String> {
    let file = Bytes(data);
    let text = (|| {
        let header_size = i64::from(file.i32(0)?);
        let solid_count = file.i32(8)?;
        let mut at = header_size;
        for _ in 0..solid_count.max(0) {
            at += 4 + i64::from(file.i32(at)?);
        }
        file.string(at)
    })();
    let Some(text) = text else {
        return Vec::new();
    };
    let sections: Vec<&str> = text.split(['{', '}']).collect();
    let mut models = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        if section.trim() != "break" {
            continue;
        }
        let Some(body) = sections.get(index + 1) else {
            continue;
        };
        let words: Vec<&str> = body.split_whitespace().collect();
        for pair in words.windows(2) {
            if pair[0] == "\"model\"" || pair[0] == "\"ragdoll\"" {
                let name = pair[1].trim_matches('"');
                let ending = if name.ends_with(".mdl") { "" } else { ".mdl" };
                models.push(format!("models/{name}{ending}"));
            }
        }
    }
    models
}

/// The materials and models a particle file refers to.
pub fn particle_references(data: &[u8]) -> Option<ModelReferences> {
    let file = Bytes(data);
    let header = file.string(0)?;
    let mut at = header.len() as i64 + 1;
    let header = header.replace("<!-- dmx encoding binary ", "").replace(" -->", "");
    let binary_version: i32 = header.split(' ').next()?.parse().ok()?;
    let wide = binary_version == 4 || binary_version == 5;

    let string_count = if wide {
        let count = file.i32(at)?;
        at += 4;
        count
    } else {
        let count = i32::from(file.i16(at)?);
        at += 2;
        count
    };
    let mut strings = Vec::new();
    for _ in 0..string_count.max(0) {
        let text = file.string(at)?;
        at += text.len() as i64 + 1;
        strings.push(text);
    }

    let mut references = ModelReferences {
        places: 1,
        ..ModelReferences::default()
    };
    if wide {
        for text in &strings {
            if text.ends_with(".vmt") || text.ends_with(".vtf") {
                references.materials.push(format!("materials/{text}"));
            } else if text.ends_with(".mdl") {
                references.models.push(format!("models/{text}"));
            }
        }
        return Some(references);
    }

    let element_count = file.i32(at)?;
    at += 4;
    for _ in 0..element_count.max(0) {
        at += 2;
        at += file.string(at)?.len() as i64 + 1;
        at += 16;
    }
    const LENGTHS: [i64; 15] = [0, 4, 4, 4, 1, 1, 4, 4, 4, 8, 12, 16, 12, 16, 64];
    for _ in 0..element_count.max(0) {
        let attribute_count = file.i32(at)?;
        at += 4;
        for _ in 0..attribute_count.max(0) {
            let name = strings.get(usize::from(file.u16(at)?))?;
            let mut kind = i64::from(*file.slice(at + 2, 1)?.first()?);
            at += 3;
            let mut count = 1;
            if kind > 14 {
                count = i64::from(file.i32(at)?);
                at += 4;
                kind -= 14;
            }
            match kind {
                5 => {
                    for _ in 0..count.max(0) {
                        let text = file.string(at)?;
                        at += text.len() as i64 + 1;
                        if name == "material" {
                            references.materials.push(format!("materials/{text}"));
                        }
                    }
                }
                6 => {
                    for _ in 0..count.max(0) {
                        at += 4 + i64::from(file.i32(at)?);
                    }
                }
                other => at += LENGTHS.get(usize::try_from(other).ok()?)? * count,
            }
        }
    }
    Some(references)
}

/// A path as a material names it, without `materials/` in front or a file ending.
pub fn material_path(value: &str) -> String {
    let path = collapse_slashes(&value.trim_matches([' ', '/', '\\']).replace('\\', "/"));
    let path = path.strip_prefix("materials/").unwrap_or(&path);
    let path = path
        .strip_suffix(".vmt")
        .or_else(|| path.strip_suffix(".vtf"))
        .unwrap_or(path);
    path.to_owned()
}

fn collapse_slashes(path: &str) -> String {
    let mut collapsed = String::with_capacity(path.len());
    for character in path.chars() {
        if character != '/' || !collapsed.ends_with('/') {
            collapsed.push(character);
        }
    }
    collapsed
}

fn blocks(items: &[Item]) -> impl Iterator<Item = &Block> {
    items.iter().filter_map(|item| match item {
        Item::Block(block) => Some(block),
        Item::Pair(_) => None,
    })
}

/// Every pair in a document, however deep its block lies.
fn deep_pairs(items: &[Item]) -> Vec<&Pair> {
    let mut pairs = Vec::new();
    let mut pending: Vec<&[Item]> = vec![items];
    while let Some(items) = pending.pop() {
        for item in items {
            match item {
                Item::Pair(pair) => pairs.push(pair),
                Item::Block(block) => pending.push(&block.items),
            }
        }
    }
    pairs
}

/// The textures a material's text refers to, as game paths ending in `.vtf`.
pub fn material_textures(text: &str) -> Result<Vec<String>, String> {
    let items = mallet_kv::parse(text).map_err(|error| error.to_string())?;
    let keys = key_list(TEXTURE_KEYS);
    let mut textures = Vec::new();
    for pair in deep_pairs(&items) {
        if lists_key(&keys, &pair.key) {
            let path = material_path(&pair.value);
            textures.push(format!("materials/{path}.vtf"));
            if pair.key.eq_ignore_ascii_case("$envmap") {
                textures.push(format!("materials/{path}.hdr.vtf"));
            }
        }
    }
    Ok(textures)
}

/// The other materials a material's text refers to, as game paths ending in `.vmt`.
pub fn material_materials(text: &str) -> Result<Vec<String>, String> {
    let items = mallet_kv::parse(text).map_err(|error| error.to_string())?;
    let keys = key_list(MATERIAL_KEYS);
    Ok(deep_pairs(&items)
        .into_iter()
        .filter(|pair| lists_key(&keys, &pair.key))
        .map(|pair| format!("materials/{}.vmt", material_path(&pair.value)))
        .collect())
}

/// The materials the images of a `.res` file refer to.
pub fn res_materials(text: &str) -> Result<Vec<String>, String> {
    let items = mallet_kv::parse(text).map_err(|error| error.to_string())?;
    Ok(deep_pairs(&items)
        .into_iter()
        .filter(|pair| pair.key.eq_ignore_ascii_case("image"))
        .map(|pair| format!("materials/vgui/{}.vmt", material_path(&pair.value)))
        .collect())
}

/// The radar images an overview file refers to, one for the map and one per floor.
pub fn radar_images(text: &str) -> Result<Vec<String>, String> {
    let items = mallet_kv::parse(text).map_err(|error| error.to_string())?;
    let Some(root) = blocks(&items).next() else {
        return Ok(Vec::new());
    };
    let Some(material) = root.get("material") else {
        return Ok(Vec::new());
    };
    let mut path = format!("resource/{}", material_path(material));
    if path.ends_with("_radar") {
        path = path.replace("_radar", "");
    }
    let mut images = vec![format!("{path}_radar.dds")];
    for sections in root.blocks_named("verticalsections") {
        for item in &sections.items {
            let name = match item {
                Item::Pair(pair) => &pair.key,
                Item::Block(block) => &block.name,
            };
            images.push(format!("{path}_{name}_radar.dds"));
        }
    }
    Ok(images)
}

/// The sound files the `wave` lines of a soundscape or sound script name.
pub fn script_sounds(text: &str) -> Vec<String> {
    let mut sounds = Vec::new();
    for line in text.lines() {
        let line = line.replace(['\t', '|', '"'], " ");
        let line = line.trim();
        if !line.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("wave")) {
            continue;
        }
        if let Some((_, clip)) = line.split_once(' ') {
            sounds.push(format!("sound/{}", clip.trim_matches(SOUND_CHARACTERS)));
        }
    }
    sounds
}

/// The particle files a particle manifest lists.
pub fn manifest_particles(text: &str) -> Vec<String> {
    let mut particles = Vec::new();
    for line in text.lines() {
        if !line.to_ascii_lowercase().contains("file") {
            continue;
        }
        let parts: Vec<&str> = line.split('"').collect();
        if parts.len() >= 2 {
            particles.push(parts[parts.len() - 2].trim_start_matches('!').to_owned());
        }
    }
    particles
}

/// What a VScript file refers to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScriptReferences {
    pub scripts: Vec<String>,
    pub models: Vec<String>,
    pub sounds: Vec<String>,
    /// Files named by `//!CompilePal::IncludeFile("path")` hints.
    pub files: Vec<String>,
    /// Folders named by `//!CompilePal::IncludeDirectory("path")` hints.
    pub folders: Vec<String>,
}

/// The scripts a VScript file includes, the models and sounds it precaches, and what its
/// packing hints name.
pub fn script_references(text: &str) -> ScriptReferences {
    const FUNCTIONS: [&str; 4] = ["IncludeScript", "DoIncludeScript", "PrecacheSound", "PrecacheModel"];
    const FILE_HINT: &str = "!CompilePal::IncludeFile";
    const FOLDER_HINT: &str = "!CompilePal::IncludeDirectory";
    let mut references = ScriptReferences::default();
    for line in text.lines() {
        for statement in line.split(';') {
            let statement = statement.trim();
            let (statement, comment) = match statement.strip_prefix("//") {
                Some(rest) => (rest, true),
                None => (statement, false),
            };
            let hinted = statement.contains(FILE_HINT) || statement.contains(FOLDER_HINT);
            let wanted = if comment {
                hinted
            } else {
                hinted || FUNCTIONS.iter().any(|function| statement.contains(function))
            };
            if !wanted {
                continue;
            }
            let Some(argument) = first_argument(statement) else {
                continue;
            };
            if statement.contains("IncludeScript") {
                references.scripts.push(format!("scripts/vscripts/{argument}"));
            } else if statement.contains("PrecacheModel") {
                references.models.push(argument);
            } else if statement.contains("PrecacheSound") {
                references.sounds.push(format!("sound/{argument}"));
            } else if statement.contains(FILE_HINT) {
                references.files.push(argument);
            } else if statement.contains(FOLDER_HINT) {
                references.folders.push(argument);
            }
        }
    }
    references
}

/// The first argument of the first call in a statement, without its quotes.
fn first_argument(statement: &str) -> Option<String> {
    let open = statement.find('(')?;
    let close = open + statement[open..].find(')')?;
    let first = statement[open + 1..close].split(',').next()?;
    Some(first.replace('"', "").trim().to_owned())
}

/// The value a VScript table such as `{ sound_name = \`a.wav\`, volume = 1 }` gives a key.
pub fn table_value(table: &str, key: &str) -> Option<String> {
    let mut search = 0;
    while let Some(found) = table[search..].find(key) {
        let start = search + found;
        search = start + key.len();
        let before = table[..start].trim_end_matches('`').chars().next_back();
        if before.is_some_and(|character| !matches!(character, '{' | ',') && !character.is_whitespace()) {
            continue;
        }
        let rest = table[search..].trim_start_matches('`').trim_start();
        let Some(rest) = rest.strip_prefix(['=', ':']) else {
            continue;
        };
        let rest = rest.trim_start();
        let value = match rest.strip_prefix('`') {
            Some(quoted) => quoted.split('`').next().unwrap_or_default(),
            None => rest
                .split(|character: char| matches!(character, ',' | '}') || character.is_whitespace())
                .next()
                .unwrap_or_default(),
        };
        return Some(value.trim().to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_lists_are_read_whole() {
        let textures = key_list(TEXTURE_KEYS);
        assert_eq!(textures.len(), 61);
        assert!(lists_key(&textures, "$BaseTexture"));
        assert_eq!(key_list(MATERIAL_KEYS).len(), 6);
    }

    #[test]
    fn materials_name_their_textures_and_materials() {
        let text = r#"
            "LightmappedGeneric"
            {
                "$basetexture" "Brick\wall01.vtf"
                $bumpmap "/materials/brick/wall01_normal"
                $envmap env_cubemap
                $surfaceprop brick
                "$bottommaterial" "nature/water_bottom"
                Proxies { AnimatedTexture { $texture2 "dev/anim" } }
            }
        "#;
        assert_eq!(
            material_textures(text).unwrap(),
            [
                "materials/Brick/wall01.vtf",
                "materials/brick/wall01_normal.vtf",
                "materials/env_cubemap.vtf",
                "materials/env_cubemap.hdr.vtf",
                "materials/dev/anim.vtf",
            ]
        );
        assert_eq!(material_materials(text).unwrap(), ["materials/nature/water_bottom.vmt"]);
        assert!(material_textures("\"a\" { \"b\"").is_err());
    }

    #[test]
    fn patch_materials_name_the_material_they_include() {
        let text = "patch { include \"materials/metal/base.vmt\" insert { $detail \"detail/noise\" } }";
        assert_eq!(material_materials(text).unwrap(), ["materials/metal/base.vmt"]);
        assert_eq!(material_textures(text).unwrap(), ["materials/detail/noise.vtf"]);
    }

    #[test]
    fn models_list_their_companion_files() {
        let files = model_companions("models/props/crate.mdl");
        assert_eq!(files[0], "models/props/crate.dx80.vtx");
        assert_eq!(files[6], "models/props/crate.vvd");
        assert_eq!(files.len(), 8);
    }

    #[test]
    fn soundscapes_and_manifests_name_their_files() {
        let soundscape = "\"a\"\n{\n\t\"playlooping\"\n\t{\n\t\t\"wave\"\t\"*ambient/wind.wav\"\n\t\t\"WAVE\" \")fx/a b.wav\"\n\t}\n}";
        assert_eq!(
            script_sounds(soundscape),
            ["sound/ambient/wind.wav", "sound/fx/a b.wav"]
        );
        let manifest = "particles_manifest\n{\n\t\"file\"\t\"!particles/map_fx.pcf\"\n\t\"file\" \"particles/b.pcf\"\n}";
        assert_eq!(manifest_particles(manifest), ["particles/map_fx.pcf", "particles/b.pcf"]);
    }

    #[test]
    fn scripts_name_what_they_include_and_precache() {
        let text = concat!(
            "IncludeScript(\"lib/util\"); PrecacheModel( \"models/a.mdl\" )\n",
            "// IncludeScript(\"ignored\")\n",
            "//!CompilePal::IncludeFile(\"resource/a.txt\")\n",
            "self.PrecacheSound(\"ui/beep.wav\")\n",
            "//!CompilePal::IncludeDirectory(\"materials/custom\")\n",
        );
        let references = script_references(text);
        assert_eq!(references.scripts, ["scripts/vscripts/lib/util"]);
        assert_eq!(references.models, ["models/a.mdl"]);
        assert_eq!(references.sounds, ["sound/ui/beep.wav"]);
        assert_eq!(references.files, ["resource/a.txt"]);
        assert_eq!(references.folders, ["materials/custom"]);
    }

    #[test]
    fn script_tables_give_their_values() {
        assert_eq!(
            table_value("{ sound_name = `a/b.wav`, volume = 1 }", "sound_name").as_deref(),
            Some("a/b.wav")
        );
        assert_eq!(
            table_value("{`volume`: 1, `sound_name` : c.wav}", "sound_name").as_deref(),
            Some("c.wav")
        );
        assert_eq!(table_value("{ volume = 1 }", "sound_name"), None);
    }

    #[test]
    fn broken_binary_files_give_nothing() {
        assert_eq!(model_references(&[0; 64], None, &[]), None);
        assert_eq!(vtx_materials(&[0; 8]), None);
        assert!(phy_gibs(&[1, 2, 3]).is_empty());
        assert_eq!(particle_references(b"junk"), None);
    }

    #[test]
    fn physics_files_name_their_gibs() {
        let mut data = Vec::new();
        data.extend(16i32.to_le_bytes());
        data.extend(0i32.to_le_bytes());
        data.extend(1i32.to_le_bytes());
        data.extend(0i32.to_le_bytes());
        data.extend(3i32.to_le_bytes());
        data.extend([9, 9, 9]);
        data.extend(b"solid {\"index\" \"0\"}\nbreak {\n\"model\" \"props/gib1\" \"health\" \"0\"\n\"ragdoll\" \"props/doll.mdl\"\n}\n\0");
        assert_eq!(phy_gibs(&data), ["models/props/gib1.mdl", "models/props/doll.mdl"]);
    }
}
