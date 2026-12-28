//! The particle systems the game has: which files they are in, and which of those files
//! the game would load for the open map.
//!
//! The game loads the files `particles/particles_manifest.txt` lists, and for a map the
//! ones its `maps/<map>_particles.txt` lists. A later file replaces a system of the same
//! name in an earlier one. Mallet reads every file there is, so that a system the game
//! would not find can still be shown, and says so.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::SystemTime;

use mallet_content::GameFs;
use mallet_particles::{read_pcf, Definition};

/// The list of the particle files the game always loads.
pub const GAME_MANIFEST: &str = "particles/particles_manifest.txt";
/// The most files the game takes from a map's own list.
const MOST_MAP_FILES: usize = 64;

/// Who loads a particle file in the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LoadedBy {
    /// Nothing does: the game would not find its systems.
    Nothing,
    /// The game's own manifest.
    Game,
    /// The map's manifest.
    Map,
}

/// A particle system and the file it comes from.
#[derive(Clone, Debug)]
pub struct Effect {
    pub definition: Arc<Definition>,
    /// The file, such as `particles/fire_01.pcf`.
    pub file: Arc<str>,
    pub loaded_by: LoadedBy,
}

/// Every particle system found, by name in lower case.
#[derive(Debug, Default)]
pub struct Effects {
    systems: BTreeMap<String, Effect>,
    /// The files that could not be read, and why.
    pub unreadable: Vec<(String, String)>,
    /// The files the map's manifest lists that do not exist.
    pub missing: Vec<String>,
    /// Where the map's manifest was found, or would have to be.
    pub map_manifest: Option<PathBuf>,
    /// The files that the map's manifest lists.
    pub map_files: Vec<String>,
}

impl Effects {
    pub fn get(&self, name: &str) -> Option<&Effect> {
        self.systems.get(&name.trim().to_ascii_lowercase())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Effect> {
        self.systems.values()
    }

    pub fn is_empty(&self) -> bool {
        self.systems.is_empty()
    }

    /// The system `name` and all it starts, each once, in the order they are named.
    pub fn family(&self, name: &str) -> Vec<&Effect> {
        let mut seen = HashSet::new();
        let mut waiting = vec![name.trim().to_ascii_lowercase()];
        let mut family = Vec::new();
        while let Some(name) = waiting.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(effect) = self.systems.get(&name) {
                family.push(effect);
                waiting.extend(effect.definition.children.iter().rev().map(|child| child.system.clone()));
            }
        }
        family
    }
}

/// The folder a map's own content lies in beside the game's, when there is one:
/// `<map>_pak` next to the map, which compiles embed.
pub fn map_folder(map: &Path) -> Option<PathBuf> {
    let stem = map.file_stem()?.to_string_lossy().into_owned();
    Some(map.with_file_name(format!("{stem}_pak"))).filter(|folder| folder.is_dir())
}

/// The files a manifest lists, in order, with forward slashes and in lower case. A `!` in
/// front of a file only tells the game to load it early.
pub fn manifest_files(text: &str) -> Vec<String> {
    let Ok(items) = mallet_kv::parse(text) else {
        return Vec::new();
    };
    let blocks = items.iter().filter_map(|item| match item {
        mallet_kv::Item::Block(block) => Some(block),
        mallet_kv::Item::Pair(_) => None,
    });
    blocks
        .take(1)
        .flat_map(|block| block.pairs())
        .filter(|pair| pair.key.eq_ignore_ascii_case("file"))
        .map(|pair| pair.value.trim().trim_start_matches('!').replace('\\', "/").to_ascii_lowercase())
        .collect()
}

/// Reads every particle file of the game and of the map's own `folders`. The game's own
/// folder has the say about its manifest: Garry's Mod keeps the full list there, while the
/// archives it takes from Half-Life 2, which its search paths name first, hold a shorter one.
pub fn read_effects(filesystem: &GameFs, map_name: Option<&str>, folders: &[PathBuf]) -> Effects {
    let mut effects = Effects::default();
    let own = |path: &str| folders.iter().find_map(|folder| std::fs::read(folder.join(path)).ok());
    let open = |path: &str| own(path).or_else(|| filesystem.read(path));
    let text = |data: Vec<u8>| String::from_utf8_lossy(&data).into_owned();
    let game_manifest = std::fs::read(filesystem.game_dir().join(GAME_MANIFEST)).ok();
    let game_manifest = game_manifest.or_else(|| filesystem.read(GAME_MANIFEST));
    let game_files = game_manifest.map(text).map(|text| manifest_files(&text)).unwrap_or_default();
    if let Some(name) = map_name {
        let manifest = format!("maps/{}_particles.txt", name.to_ascii_lowercase());
        effects.map_manifest = folders
            .iter()
            .map(|folder| folder.join(&manifest))
            .find(|path| path.is_file())
            .or_else(|| filesystem.locate(&manifest));
        effects.map_files = open(&manifest).map(text).map(|text| manifest_files(&text)).unwrap_or_default();
        effects.map_files.retain(|file| file.starts_with("particles/") && file.matches('/').count() == 1);
        effects.map_files.truncate(MOST_MAP_FILES);
    }
    let listed: HashSet<&String> = game_files.iter().chain(&effects.map_files).collect();
    let mut others = filesystem.list("particles", "pcf");
    for folder in folders {
        let files = std::fs::read_dir(folder.join("particles")).into_iter().flatten().flatten();
        others.extend(files.filter_map(|file| {
            let name = file.file_name().to_string_lossy().to_ascii_lowercase();
            name.ends_with(".pcf").then(|| format!("particles/{name}"))
        }));
    }
    others.sort();
    others.dedup();
    others.retain(|file| !listed.contains(file) && !file.ends_with("_dx80.pcf") && !file.ends_with("_dx90_slow.pcf"));
    others.retain(|file| file.ends_with(".pcf"));
    let order: Vec<(String, LoadedBy)> = others
        .into_iter()
        .map(|file| (file, LoadedBy::Nothing))
        .chain(game_files.iter().map(|file| (file.clone(), LoadedBy::Game)))
        .chain(effects.map_files.iter().map(|file| (file.clone(), LoadedBy::Map)))
        .collect();
    let read = mallet_content::parallel_map(&order, |(file, _)| {
        open(file).map(|data| read_pcf(&data).map_err(|error| error.to_string()))
    });
    for ((file, loaded_by), read) in order.into_iter().zip(read) {
        match read {
            None if loaded_by == LoadedBy::Map => effects.missing.push(file),
            None => {}
            Some(Err(error)) => effects.unreadable.push((file, error)),
            Some(Ok(definitions)) => {
                let file: Arc<str> = file.into();
                for definition in definitions {
                    let effect = Effect {
                        definition: Arc::new(definition),
                        file: Arc::clone(&file),
                        loaded_by,
                    };
                    effects.systems.insert(effect.definition.name.to_ascii_lowercase(), effect);
                }
            }
        }
    }
    effects
}

/// What the systems were read for.
#[derive(Clone, Debug, PartialEq)]
struct Source {
    game: PathBuf,
    map: Option<String>,
    folders: Vec<PathBuf>,
}

/// When the manifest and the particle files of the map's own folders were last saved.
/// Mallet watches the game's files, and not these.
fn saved(source: &Source) -> Vec<(PathBuf, SystemTime)> {
    let mut files: Vec<PathBuf> = Vec::new();
    for folder in &source.folders {
        if let Some(name) = &source.map {
            files.push(folder.join(format!("maps/{}_particles.txt", name.to_ascii_lowercase())));
        }
        let particles = std::fs::read_dir(folder.join("particles")).into_iter().flatten().flatten();
        files.extend(particles.map(|file| file.path()));
    }
    files.sort();
    files
        .into_iter()
        .filter_map(|file| {
            let saved = std::fs::metadata(&file).and_then(|metadata| metadata.modified()).ok()?;
            Some((file, saved))
        })
        .collect()
}

/// Reads the particle systems in the background and keeps them.
#[derive(Default)]
pub struct ParticleLibrary {
    source: Option<Source>,
    /// What [`saved`] said when the files were read.
    saved: Vec<(PathBuf, SystemTime)>,
    effects: Arc<Effects>,
    incoming: Option<mpsc::Receiver<Effects>>,
    /// Changes whenever other systems are there.
    generation: u64,
}

impl ParticleLibrary {
    /// Starts reading when the game, the map or its folders are others than before, and
    /// takes in what has been read. Returns whether other systems arrived.
    pub fn update(&mut self, filesystem: Option<Arc<GameFs>>, map: Option<&Path>) -> bool {
        let Some(filesystem) = filesystem else {
            return false;
        };
        let source = Source {
            game: filesystem.game_dir().to_owned(),
            map: map.and_then(|map| Some(map.file_stem()?.to_string_lossy().into_owned())),
            folders: map.and_then(map_folder).into_iter().collect(),
        };
        if self.source.as_ref() != Some(&source) {
            let (sender, receiver) = mpsc::channel();
            let (name, folders) = (source.map.clone(), source.folders.clone());
            let started = std::thread::Builder::new().name("mallet particles".to_owned()).spawn(move || {
                let _ = sender.send(read_effects(&filesystem, name.as_deref(), &folders));
            });
            self.incoming = started.is_ok().then_some(receiver);
            self.saved = saved(&source);
            self.source = Some(source);
        }
        match self.incoming.as_ref().map(mpsc::Receiver::try_recv) {
            Some(Ok(effects)) => {
                self.effects = Arc::new(effects);
                self.generation += 1;
                self.incoming = None;
                true
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.incoming = None;
                false
            }
            _ => false,
        }
    }

    /// Reads the files again the next time [`Self::update`] is called.
    pub fn forget(&mut self) {
        self.source = None;
    }

    /// Reads the files again when those of the map's own folders were saved, added or
    /// deleted since they were read.
    pub fn forget_if_saved(&mut self) {
        if self.source.as_ref().is_some_and(|source| saved(source) != self.saved) {
            self.forget();
        }
    }

    /// Whether the files are being read.
    pub fn is_loading(&self) -> bool {
        self.incoming.is_some()
    }

    /// Waits until the files are read, for tools that need them at once.
    pub fn wait(&mut self) {
        if let Some(effects) = self.incoming.take().and_then(|incoming| incoming.recv().ok()) {
            self.effects = Arc::new(effects);
            self.generation += 1;
        }
    }

    pub fn effects(&self) -> &Arc<Effects> {
        &self.effects
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

/// The text of a map manifest that lists `files`.
pub fn manifest_text(files: &[String]) -> String {
    let lines: String = files.iter().map(|file| format!("\t\"file\"\t\t\"{file}\"\n")).collect();
    format!("particles_manifest\n{{\n{lines}}}\n")
}

/// A manifest's `text` with `files` listed after what it lists already, everything else
/// kept as it is. `None` when the text is not a manifest.
pub fn add_to_manifest(text: &[u8], files: &[String]) -> Option<Vec<u8>> {
    if text.iter().all(u8::is_ascii_whitespace) {
        return Some(manifest_text(files).into_bytes());
    }
    let (mut depth, mut at, mut quoted) = (0_usize, 0, false);
    let close = loop {
        match *text.get(at)? {
            b'"' => quoted = !quoted,
            b'/' if !quoted && text.get(at + 1) == Some(&b'/') => {
                at += text[at..].iter().position(|byte| *byte == b'\n')?;
            }
            b'{' if !quoted => depth += 1,
            b'}' if !quoted => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    break at;
                }
            }
            _ => {}
        }
        at += 1;
    };
    let newline = if text.windows(2).any(|pair| pair == b"\r\n") { "\r\n" } else { "\n" };
    let start = if text[..close].ends_with(b"\n") { "" } else { newline };
    let lines: String = files.iter().map(|file| format!("\t\"file\"\t\t\"{file}\"{newline}")).collect();
    let mut added = text[..close].to_vec();
    added.extend_from_slice(start.as_bytes());
    added.extend_from_slice(lines.as_bytes());
    added.extend_from_slice(&text[close..]);
    Some(added)
}

/// The particle files a map has to list for the game to find all of `names` and what
/// they start: those nothing loads yet, beside the ones it lists already.
pub fn files_to_list(effects: &Effects, names: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    let mut files: Vec<String> = effects.map_files.clone();
    let mut known: HashSet<String> = files.iter().cloned().collect();
    for name in names {
        for effect in effects.family(name.as_ref()) {
            let file = effect.file.to_string();
            if effect.loaded_by == LoadedBy::Nothing && known.insert(file.clone()) {
                files.push(file);
            }
        }
    }
    files
}
