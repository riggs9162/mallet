//! How a map's content is divided into add-ons: the settings file beside the map, and the
//! settings a map gets when it has none.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use mallet_content::plain_io_error;
use serde::{Deserialize, Serialize};

use crate::compile::pack::{wildcard_matches, Origin, OriginKind};

/// The size limit of an add-on in a new settings file, in megabytes.
const DEFAULT_LIMIT_MB: u64 = 500;
/// The largest limit accepted. The Workshop rules on Garry's Mod's wiki give "around 4GB"
/// as the current limit.
pub const LARGEST_LIMIT_MB: u64 = 4000;
/// The size above which add-ons are warned about: the wiki says clients download up to
/// about 2 GB at once.
pub const ADVISED_LIMIT_MB: u64 = 2000;

/// The add-on for what several others need, and for what no pattern matches.
pub const SHARED: &str = "shared";
/// The add-on for the files of other mounted games.
pub const OTHER_GAMES: &str = "other_games";

/// The tags the Workshop knows. An add-on has two at most.
const TAGS: [&str; 9] = [
    "fun", "roleplay", "scenic", "movie", "realism", "cartoon", "water", "comic", "build",
];

/// A named part of the content that gets add-ons of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    /// Which of the files the map names itself belong here. What they need follows them.
    #[serde(default, rename = "match")]
    pub matches: Vec<String>,
    /// Files that belong here whatever needs them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub always: Vec<String>,
}

/// What happens to the files of a content source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Treatment {
    /// They go into the groups like any other file.
    Include,
    /// They go into the add-on for other games.
    Separate,
    /// They are only listed.
    LeaveOut,
}

/// The settings of one map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// What every add-on's title starts with.
    pub title: String,
    pub size_limit_mb: u64,
    #[serde(default)]
    pub tags: Vec<String>,
    pub groups: Vec<Group>,
    /// What happens to the files of other mounted games.
    pub other_games: Treatment,
    /// What happens to the files of single sources, by the name the report gives them.
    #[serde(default)]
    pub sources: BTreeMap<String, Treatment>,
    /// The Workshop id of each add-on, by its name.
    #[serde(default)]
    pub workshop_ids: BTreeMap<String, String>,
}

/// A folder's part in the size of the models, for picking the first groups.
fn folder_of(path: &str, depth: usize) -> Option<&str> {
    let end = path.match_indices('/').nth(depth).map(|(at, _)| at)?;
    Some(&path[..end])
}

/// The model folders worth add-ons of their own: from `models` down to the first folder
/// that branches, then every branch of at least `smallest` bytes. `models` gives each model
/// the map names with the bytes of everything it needs.
fn model_folders(models: &[(String, u64)], smallest: u64) -> Vec<String> {
    let total: u64 = models.iter().map(|(_, size)| size).sum();
    for depth in 1.. {
        let mut folders: BTreeMap<&str, u64> = BTreeMap::new();
        for (path, size) in models {
            if let Some(folder) = folder_of(path, depth) {
                *folders.entry(folder).or_default() += size;
            }
        }
        let largest = folders.values().copied().max().unwrap_or_default();
        if largest == 0 {
            break;
        }
        if largest < total - total / 10 {
            return folders
                .into_iter()
                .filter(|&(_, size)| size >= smallest)
                .map(|(folder, _)| folder.to_owned())
                .collect();
        }
    }
    Vec::new()
}

/// A folder's last name as part of an add-on's name.
fn plain_name(folder: &str) -> String {
    let last = folder.rsplit('/').next().unwrap_or(folder);
    last.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '_'
            }
        })
        .collect()
}

impl Settings {
    /// The settings a map without a settings file gets: the map, its sounds and its brush
    /// materials apart, an add-on for each large folder of models, and one for the rest.
    pub fn suggested(map: &str, models: &[(String, u64)]) -> Self {
        let smallest = DEFAULT_LIMIT_MB * 1_000_000 / 10;
        let group = |name: &str, pattern: &str| Group {
            name: name.to_owned(),
            matches: vec![pattern.to_owned()],
            always: Vec::new(),
        };
        let mut groups = vec![group("map", "maps/*"), group("sounds", "sound/*")];
        let folders = model_folders(models, smallest);
        for folder in &folders {
            let name = format!("models_{}", plain_name(folder));
            if !groups.iter().any(|group| group.name == name) {
                groups.push(group(&name, &format!("{folder}/*")));
            }
        }
        let others: u64 = models
            .iter()
            .filter(|(path, _)| !folders.iter().any(|folder| path.starts_with(&format!("{folder}/"))))
            .map(|(_, size)| size)
            .sum();
        if folders.is_empty() || others >= smallest {
            groups.push(group("models", "models/*"));
        }
        groups.push(group("materials", "materials/*"));
        groups.push(group(SHARED, "*"));
        Self {
            title: map.to_owned(),
            size_limit_mb: DEFAULT_LIMIT_MB,
            tags: Vec::new(),
            groups,
            other_games: Treatment::Separate,
            sources: BTreeMap::new(),
            workshop_ids: BTreeMap::new(),
        }
    }

    /// Reads a settings file, or gives `None` when there is none.
    pub fn load(path: &Path) -> Result<Option<Self>, String> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Could not read {}: {}", path.display(), plain_io_error(&error))),
        };
        let mut settings: Self = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|error| format!("The add-on settings in {} cannot be used: {error}", path.display()))?;
        settings
            .tidy()
            .map_err(|error| format!("The add-on settings in {} cannot be used: {error}", path.display()))?;
        Ok(Some(settings))
    }

    /// The settings of the map `map` in the file at `path`, or what it gets without one.
    pub fn of_map(path: &Path, map: &str) -> Result<Self, String> {
        Ok(Self::load(path)?.unwrap_or_else(|| Self::suggested(map, &[])))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        fs::write(path, text + "\n")
            .map_err(|error| format!("Could not write {}: {}", path.display(), plain_io_error(&error)))
    }

    /// Brings patterns, names and tags into the form they are compared in, and says what
    /// is wrong with settings that make no sense.
    fn tidy(&mut self) -> Result<(), String> {
        if !(1..=LARGEST_LIMIT_MB).contains(&self.size_limit_mb) {
            return Err(format!("size_limit_mb has to be between 1 and {LARGEST_LIMIT_MB}"));
        }
        for tag in &mut self.tags {
            tag.make_ascii_lowercase();
            if !TAGS.contains(&tag.as_str()) {
                return Err(format!(
                    "the Workshop has no tag \"{tag}\". It knows {}",
                    TAGS.join(", ")
                ));
            }
        }
        if self.tags.len() > 2 {
            return Err("an add-on can have two tags at most".to_owned());
        }
        let mut names = HashSet::new();
        for group in &mut self.groups {
            group.name.make_ascii_lowercase();
            let is_plain = |character: char| character.is_ascii_alphanumeric() || matches!(character, '_' | '-');
            if group.name.is_empty() || !group.name.chars().all(is_plain) {
                return Err(format!(
                    "the group name \"{}\" may hold only letters, digits, _ and -",
                    group.name
                ));
            }
            if group.name == OTHER_GAMES {
                return Err(format!(
                    "the group name {OTHER_GAMES} is taken by the files of other games"
                ));
            }
            if !names.insert(group.name.clone()) {
                return Err(format!("two groups are named \"{}\"", group.name));
            }
            for pattern in group.matches.iter_mut().chain(&mut group.always) {
                *pattern = pattern.replace('\\', "/").trim_start_matches('/').to_ascii_lowercase();
            }
        }
        Ok(())
    }

    /// The size limit in bytes.
    pub fn limit(&self) -> u64 {
        self.size_limit_mb * 1_000_000
    }

    /// What happens to the files of a content source.
    pub fn treatment(&self, origin: &Origin) -> Treatment {
        let own = self
            .sources
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&origin.name));
        match own {
            Some((_, treatment)) => *treatment,
            None if origin.kind == OriginKind::OtherGame => self.other_games,
            None => Treatment::Include,
        }
    }

    /// The group a file that the map names itself belongs to.
    pub fn group_of(&self, path: &str) -> &str {
        self.matching(path, |group| &group.matches).unwrap_or(SHARED)
    }

    /// The group a file belongs to whatever needs it, if one claims it that way.
    pub fn always(&self, path: &str) -> Option<&str> {
        self.matching(path, |group| &group.always)
    }

    fn matching(&self, path: &str, patterns: fn(&Group) -> &Vec<String>) -> Option<&str> {
        self.groups
            .iter()
            .find(|group| {
                patterns(group)
                    .iter()
                    .any(|pattern| wildcard_matches(pattern.as_bytes(), path.as_bytes()))
            })
            .map(|group| group.name.as_str())
    }

    /// Whether add-ons of this group can still come up.
    pub fn has_group(&self, name: &str) -> bool {
        name == SHARED || name == OTHER_GAMES || self.groups.iter().any(|group| group.name == name)
    }
}
