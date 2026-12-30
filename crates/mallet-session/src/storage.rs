use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::{decode, valid_tab, SharedTab, LIMIT, MAIN, MAX_TABS};

const FILE: &str = "shared.vmf";

/// The first line is a VMF comment. A single rename commits the revision and map together.
fn header(revision: &str, map: &[u8]) -> String {
    let checksum = Sha256::new().chain_update(revision).chain_update(map).finalize();
    format!("// Mallet v1 {revision} {checksum:x}")
}

pub(super) struct Storage {
    directory: PathBuf,
    _lock: File,
}

impl Storage {
    pub fn open() -> io::Result<Self> {
        let directory = std::env::current_dir()?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(directory.join(".mallet.lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        Ok(Self { directory, _lock: lock })
    }

    fn path(&self, name: &str) -> PathBuf {
        if name == MAIN {
            self.directory.join(FILE)
        } else {
            self.directory.join(format!("tab-{name}.vmf"))
        }
    }

    pub fn load(&self) -> Result<BTreeMap<String, SharedTab>, String> {
        let mut tabs = BTreeMap::new();
        for entry in self.directory.read_dir().map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let file = entry.file_name();
            let Some(file) = file.to_str() else { continue };
            let name = if file == FILE {
                MAIN
            } else {
                let Some(name) = file.strip_prefix("tab-").and_then(|s| s.strip_suffix(".vmf")) else {
                    continue;
                };
                if !valid_tab(name) || name == MAIN {
                    continue;
                }
                name
            };
            if tabs.len() >= MAX_TABS {
                return Err(format!("More than {MAX_TABS} shared maps in the server directory"));
            }
            if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
                return Err(format!("Expected a regular file for {file}"));
            }
            let tab = self.read_tab(name).map_err(|e| format!("{file}: {e}"))?;
            tabs.insert(name.to_owned(), tab);
        }
        Ok(tabs)
    }

    fn read_tab(&self, name: &str) -> Result<SharedTab, String> {
        let file = File::open(self.path(name)).map_err(|e| format!("Cannot open save: {e}"))?;
        let mut bytes = Vec::new();
        file.take((LIMIT + 256) as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Cannot read save: {e}"))?;
        let invalid = "Invalid map. Restore a complete server save before restarting.";
        let newline = bytes.iter().position(|b| *b == b'\n').ok_or(invalid)?;
        let line = std::str::from_utf8(&bytes[..newline]).map_err(|_| invalid)?;
        let revision = line.split(' ').nth(3).ok_or(invalid)?;
        let map = &bytes[newline + 1..];
        if revision.len() != 32 || !revision.bytes().all(|b| b.is_ascii_hexdigit()) || line != header(revision, map) {
            return Err(invalid.into());
        }
        decode(map)?;
        Ok(SharedTab {
            peers: Default::default(),
            revision: revision.to_owned(),
            map: map.to_vec(),
        })
    }

    pub fn save(&self, name: &str, revision: &str, map: &[u8]) -> io::Result<()> {
        if !valid_tab(name) {
            return Err(io::Error::other("Invalid shared tab name"));
        }
        let mut temp = NamedTempFile::new_in(&self.directory)?;
        writeln!(temp, "{}", header(revision, map))?;
        temp.write_all(map)?;
        temp.as_file().sync_all()?;
        temp.persist(self.path(name))?;
        #[cfg(unix)]
        File::open(&self.directory)?.sync_all()?;
        Ok(())
    }
}
