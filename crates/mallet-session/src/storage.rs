use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::path::PathBuf;

use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::{decode, LIMIT};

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

    pub fn load(&self) -> Result<Option<(String, Vec<u8>)>, String> {
        let file = match File::open(self.directory.join(FILE)) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("Cannot open {FILE}: {e}")),
        };
        let mut bytes = Vec::new();
        file.take((LIMIT + 256) as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Cannot read {FILE}: {e}"))?;
        let invalid = "Invalid shared.vmf. Restore a complete server save before restarting.";
        let newline = bytes.iter().position(|b| *b == b'\n').ok_or(invalid)?;
        let line = std::str::from_utf8(&bytes[..newline]).map_err(|_| invalid)?;
        let revision = line.split(' ').nth(3).ok_or(invalid)?;
        let map = &bytes[newline + 1..];
        if revision.len() != 32 || !revision.bytes().all(|b| b.is_ascii_hexdigit()) || line != header(revision, map) {
            return Err(invalid.into());
        }
        decode(map)?;
        Ok(Some((revision.to_owned(), map.to_vec())))
    }

    pub fn save(&self, revision: &str, map: &[u8]) -> io::Result<()> {
        let mut temp = NamedTempFile::new_in(&self.directory)?;
        writeln!(temp, "{}", header(revision, map))?;
        temp.write_all(map)?;
        temp.as_file().sync_all()?;
        temp.persist(self.directory.join(FILE))?;
        #[cfg(unix)]
        File::open(&self.directory)?.sync_all()?;
        Ok(())
    }
}
