//! The files inside a compiled map: the ZIP archive in its pakfile lump, which holds the
//! cubemaps, the materials VBSP patched for them, and whatever was packed or embedded.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use lzma_rs::decompress::{Options, UnpackedSize};
use mallet_content::vpk::normalize;

/// The length of a ZIP archive's end record without its comment.
const END_LENGTH: usize = 22;
/// The longest comment an end record can have.
const LONGEST_COMMENT: usize = 0xffff;
const END_SIGNATURE: &[u8] = b"PK\x05\x06";
const ENTRY_SIGNATURE: &[u8] = b"PK\x01\x02";
const ENTRY_LENGTH: usize = 46;
const LOCAL_HEADER_LENGTH: usize = 30;
const STORED: u16 = 0;
const LZMA: u16 = 14;

/// A file inside a compiled map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeldFile {
    /// Where its local header starts in the map file.
    header: u64,
    stored: u32,
    size: u32,
    checksum: u32,
    method: u16,
}

/// The files inside a compiled map, by their game path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeldFiles {
    bsp: PathBuf,
    files: HashMap<String, HeldFile>,
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at + 2)
        .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4)
        .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

impl HeldFiles {
    /// Reads the list of files in the pakfile lump, which lies at `offset` in the map. A
    /// lump that holds no ZIP archive gives an empty list.
    pub fn read(bsp: &Path, file: &mut File, offset: u64, length: u64) -> io::Result<Self> {
        let mut held = Self {
            bsp: bsp.to_owned(),
            files: HashMap::new(),
        };
        let tail_length = length.min((END_LENGTH + LONGEST_COMMENT) as u64);
        let mut tail = vec![0u8; tail_length as usize];
        file.seek(SeekFrom::Start(offset + length - tail_length))?;
        file.read_exact(&mut tail)?;
        let Some(end) = tail
            .windows(END_SIGNATURE.len())
            .rposition(|window| window == END_SIGNATURE)
        else {
            return Ok(held);
        };
        let (Some(size), Some(start)) = (u32_at(&tail, end + 12), u32_at(&tail, end + 16)) else {
            return Ok(held);
        };
        if u64::from(start) + u64::from(size) > length {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the list of the files packed into the map is damaged",
            ));
        }
        let mut directory = vec![0u8; size as usize];
        file.seek(SeekFrom::Start(offset + u64::from(start)))?;
        file.read_exact(&mut directory)?;
        let mut at = 0;
        while let Some((name, entry, next)) = directory_entry(&directory, at, offset) {
            held.files.insert(normalize(&name), entry);
            at = next;
        }
        Ok(held)
    }

    /// Whether the map holds a file. The path is lower case with forward slashes.
    pub fn contains(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    /// The game path of every file, sorted.
    pub fn paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self.files.keys().cloned().collect();
        paths.sort();
        paths
    }

    /// A file's size once unpacked and its checksum.
    pub fn facts(&self, path: &str) -> Option<(u64, u32)> {
        self.files.get(path).map(|file| (u64::from(file.size), file.checksum))
    }

    /// A file's bytes, unpacked when BSPZip compressed them, or `None` when the map does
    /// not hold the file or it cannot be read.
    pub fn bytes(&self, path: &str) -> Option<Vec<u8>> {
        let held = self.files.get(path)?;
        let mut file = File::open(&self.bsp).ok()?;
        let mut header = [0u8; LOCAL_HEADER_LENGTH];
        file.seek(SeekFrom::Start(held.header)).ok()?;
        file.read_exact(&mut header).ok()?;
        let skipped = u64::from(u16_at(&header, 26)?) + u64::from(u16_at(&header, 28)?);
        file.seek(SeekFrom::Current(skipped as i64)).ok()?;
        let mut stored = vec![0u8; held.stored as usize];
        file.read_exact(&mut stored).ok()?;
        match held.method {
            STORED => Some(stored),
            LZMA => unpacked_entry(&stored, held.size),
            _ => None,
        }
    }
}

/// The entry at `at` of a ZIP archive's directory: the file's name, where it lies, and
/// where the next entry starts. `offset` is where the archive starts in the map.
fn directory_entry(directory: &[u8], at: usize, offset: u64) -> Option<(String, HeldFile, usize)> {
    if directory.get(at..at + 4)? != ENTRY_SIGNATURE {
        return None;
    }
    let name_length = usize::from(u16_at(directory, at + 28)?);
    let after_name = usize::from(u16_at(directory, at + 30)?) + usize::from(u16_at(directory, at + 32)?);
    let name_at = at + ENTRY_LENGTH;
    let name = String::from_utf8_lossy(directory.get(name_at..name_at + name_length)?).into_owned();
    let entry = HeldFile {
        header: offset + u64::from(u32_at(directory, at + 42)?),
        stored: u32_at(directory, at + 20)?,
        size: u32_at(directory, at + 24)?,
        checksum: u32_at(directory, at + 16)?,
        method: u16_at(directory, at + 10)?,
    };
    Some((name, entry, name_at + name_length + after_name))
}

/// The bytes of an LZMA entry: a version, the length of the properties, the properties,
/// then the stream.
fn unpacked_entry(stored: &[u8], size: u32) -> Option<Vec<u8>> {
    let options = Options {
        unpacked_size: UnpackedSize::UseProvided(Some(u64::from(size))),
        ..Options::default()
    };
    let mut bytes = Vec::with_capacity(size as usize);
    lzma_rs::lzma_decompress_with_options(&mut Cursor::new(stored.get(4..)?), &mut bytes, &options).ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_reads_the_files_of_a_pakfile() {
        let (name, content) = ("Materials/Maps/a.vmt", b"patch");
        let mut lump = b"PK\x03\x04".to_vec();
        lump.extend([0; 22]);
        lump.extend((name.len() as u16).to_le_bytes());
        lump.extend(0u16.to_le_bytes());
        lump.extend(name.bytes());
        lump.extend(content);
        let directory = lump.len() as u32;
        lump.extend(ENTRY_SIGNATURE);
        lump.extend([0; 12]);
        lump.extend(9u32.to_le_bytes());
        lump.extend((content.len() as u32).to_le_bytes());
        lump.extend((content.len() as u32).to_le_bytes());
        lump.extend((name.len() as u16).to_le_bytes());
        lump.extend([0; 16]);
        lump.extend(name.bytes());
        let size = lump.len() as u32 - directory;
        lump.extend(END_SIGNATURE);
        lump.extend([0; 8]);
        lump.extend(size.to_le_bytes());
        lump.extend(directory.to_le_bytes());
        lump.extend(4u16.to_le_bytes());
        lump.extend(b"XZP1");

        let path = std::env::temp_dir().join(format!("mallet-held-{}.bsp", std::process::id()));
        let mut data = vec![7u8; 100];
        data.extend(&lump);
        std::fs::write(&path, data).unwrap();
        let held = HeldFiles::read(&path, &mut File::open(&path).unwrap(), 100, lump.len() as u64).unwrap();
        assert_eq!(held.paths(), ["materials/maps/a.vmt"]);
        assert_eq!(held.bytes("materials/maps/a.vmt").as_deref(), Some(&content[..]));
        assert_eq!(held.bytes("materials/maps/b.vmt"), None);
        assert_eq!(held.facts("materials/maps/a.vmt"), Some((content.len() as u64, 9)));
        std::fs::remove_file(&path).unwrap();
    }
}
