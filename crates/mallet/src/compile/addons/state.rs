//! What Mallet remembers about a map's add-ons between compiles: which file is in which,
//! what each held, and what was last marked as uploaded.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use mallet_content::plain_io_error;
use serde::{Deserialize, Serialize};

/// A file as it was when its add-on was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecord {
    pub size: u64,
    pub checksum: u32,
    /// When the file was last changed, in milliseconds since 1970.
    pub modified: u64,
    pub source: PathBuf,
}

/// An add-on as it was last written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddonRecord {
    pub group: String,
    /// Which of the group's add-ons this is, from 1.
    pub part: usize,
    /// The size of the `.gma` file.
    pub size: u64,
    /// Stands for everything in the add-on: it differs when anything in it does.
    pub fingerprint: String,
    /// The fingerprint of what was last marked as uploaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploaded: Option<String>,
    pub files: BTreeMap<String, FileRecord>,
}

impl AddonRecord {
    pub fn needs_upload(&self) -> bool {
        self.uploaded.as_ref() != Some(&self.fingerprint)
    }
}

/// Everything remembered about a map's add-ons.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Stands for the groups and exclusions the files were divided by.
    pub rules: String,
    pub addons: BTreeMap<String, AddonRecord>,
}

impl State {
    /// Where the state of the map whose settings lie at `settings` is kept: beside them.
    pub fn path(settings: &Path) -> PathBuf {
        settings.with_extension("state.json")
    }

    /// Reads the state, or gives an empty one when none was written yet.
    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                format!(
                    "{} is damaged ({error}). Delete it to divide the content afresh",
                    path.display()
                )
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("Could not read {}: {}", path.display(), plain_io_error(&error))),
        }
    }

    /// Writes the state beside its place first, so a full disk does not cost the old one.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let could_not_write =
            |error: std::io::Error| format!("Could not write {}: {}", path.display(), plain_io_error(&error));
        let text = serde_json::to_vec(self).map_err(|error| error.to_string())?;
        let partial = path.with_extension("json.part");
        fs::write(&partial, text).map_err(could_not_write)?;
        fs::rename(&partial, path).map_err(could_not_write)
    }

    /// The names of the add-ons that differ from what was last marked as uploaded.
    pub fn to_upload(&self) -> Vec<String> {
        self.addons
            .iter()
            .filter(|(_, addon)| addon.needs_upload())
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// Remembers that the add-on `name` is on the Workshop as it is now.
    pub fn mark_uploaded(&mut self, name: &str) {
        if let Some(addon) = self.addons.get_mut(name) {
            addon.uploaded = Some(addon.fingerprint.clone());
        }
    }
}
