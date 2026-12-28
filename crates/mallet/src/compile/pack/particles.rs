//! The particle effects of a map that the game would not show, because it does not load
//! their files: the step says so, and writes the particle manifest that lists them when it
//! is asked to.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use mallet_content::{plain_io_error, GameFs};
use mallet_vmf::particles::PARTICLE_CLASS;

use super::bsp::Bsp;
use super::map::{MapContent, SideFile};
use super::{entities, Destination, HeldFiles, Host, Note, Search};
use crate::particles::{files_to_list, manifest_files, manifest_text, read_effects, Effects, LoadedBy};

/// How many effects a warning names before it only counts the rest.
const NAMED_EFFECTS: usize = 5;

/// Whether the map's own `folder` has particle files or a particle manifest that the map
/// does not hold, as after a compile that did not embed the folder. Only then is the
/// folder searched for content, so a map without them is packed as before.
pub(super) fn has_unembedded_files(folder: &Path, map_name: &str, held: &HeldFiles) -> bool {
    let manifest = format!("maps/{}_particles.txt", map_name.to_ascii_lowercase());
    let files = fs::read_dir(folder.join("particles")).into_iter().flatten().flatten();
    files
        .map(|file| file.file_name().to_string_lossy().to_ascii_lowercase())
        .filter(|name| name.ends_with(".pcf"))
        .map(|name| format!("particles/{name}"))
        .chain(folder.join(&manifest).is_file().then(|| manifest.clone()))
        .any(|file| !held.contains(&file))
}

/// The files nobody loads for the map, each with the effects of `names` that need it.
/// `listed` are the files the map's manifest names.
fn unlisted(effects: &Effects, names: &BTreeSet<String>, listed: &[String]) -> BTreeMap<String, BTreeSet<String>> {
    let mut files: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for name in names {
        for effect in effects.family(name) {
            let file = effect.file.to_string();
            if effect.loaded_by != LoadedBy::Game && !listed.contains(&file) {
                files.entry(file).or_default().insert(name.clone());
            }
        }
    }
    files
}

/// The files and the effects in words.
fn described(files: &BTreeMap<String, BTreeSet<String>>) -> (String, String) {
    let effects: BTreeSet<&str> = files.values().flatten().map(String::as_str).collect();
    let mut named: Vec<String> = effects.iter().take(NAMED_EFFECTS).map(|name| (*name).to_owned()).collect();
    if effects.len() > NAMED_EFFECTS {
        named.push(format!("and {} more", effects.len() - NAMED_EFFECTS));
    }
    let files: Vec<&str> = files.keys().map(String::as_str).collect();
    (files.join(", "), named.join(", "))
}

/// Looks for effects the map plays that the game would not show. When the map has no
/// particle manifest and the step writes one, it is made in the search's own folder and
/// packed with the files it lists. `folders` are the map's own content folders.
pub(super) fn check(
    search: &Search,
    bsp: &Bsp,
    content: &mut MapContent,
    folders: &[PathBuf],
    host: &mut dyn Host,
) {
    let names: BTreeSet<String> = entities::parse(&bsp.entities)
        .iter()
        .filter(|entity| entity.classname().eq_ignore_ascii_case(PARTICLE_CLASS))
        .filter_map(|entity| entity.get("effect_name"))
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        return;
    }
    let filesystem = match GameFs::with_steam(search.game_dir, &crate::config::default_steam_dirs(), &|_| true) {
        Ok(filesystem) => filesystem,
        Err(error) => {
            host.note(Note::Warning, &format!("Could not check the map's particle effects: {error}"));
            return;
        }
    };
    let effects = read_effects(&filesystem, Some(search.map_name), folders);
    let manifest = format!("maps/{}_particles.txt", search.map_name.to_ascii_lowercase());
    let held = bsp.held.contains(&manifest);
    let listed = if held {
        let text = bsp.held.bytes(&manifest).unwrap_or_default();
        manifest_files(&String::from_utf8_lossy(&text))
    } else {
        effects.map_files.clone()
    };
    let files = unlisted(&effects, &names, &listed);
    if files.is_empty() {
        return;
    }
    let (file_names, effect_names) = described(&files);
    if held || content.particle_manifest.is_some() || effects.map_manifest.is_some() {
        host.note(
            Note::Warning,
            &format!(
                "{manifest} does not list {file_names}, so the game will not show these effects: {effect_names}. Add \
                 the files to it, or choose Map > Check for Problems and Fix, then compile again."
            ),
        );
        return;
    }
    if !search.options.particle_manifest || search.destination != Destination::Map {
        host.note(
            Note::Warning,
            &format!(
                "The game will not show these effects: {effect_names}. It does not load {file_names}, and the map has \
                 no {manifest}. Turn on \"Write particle manifest\" in the Pack content step, or choose Map > Check \
                 for Problems and Fix."
            ),
        );
        return;
    }
    let made = search.unpack_folder.join(&manifest);
    let written = made
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&made, manifest_text(&files_to_list(&effects, &names))));
    match written {
        Ok(()) => {
            host.note(
                Note::Info,
                &format!("The map has no particle manifest, so {manifest} is packed with it, listing {file_names}"),
            );
            content.particle_manifest = Some(SideFile {
                internal: manifest,
                external: made.to_string_lossy().into_owned(),
            });
        }
        Err(error) => host.note(
            Note::Warning,
            &format!("Could not write {}: {}", made.display(), plain_io_error(&error)),
        ),
    }
}
