//! Garry's Mod add-on archives (`.gma`): which files they may hold, and writing them.
//!
//! The layout and the list of allowed files are those of the game's own `gmad`. Mallet
//! writes the archives itself because `gmad` needs a copy of every file in one folder and
//! holds the whole add-on in memory, while this copies file after file.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crc32fast::Hasher;
use mallet_content::plain_io_error;

use crate::compile::pack::wildcard_matches;

const SIGNATURE: &[u8] = b"GMAD";
const VERSION: u8 = 3;
/// What `gmad` writes as the author, a field the game does not read.
const AUTHOR: &str = "Author Name";
/// The bytes a file takes in the archive's list besides its name: its number, the zero
/// after the name, its size and its checksum.
const ENTRY_OVERHEAD: u64 = 4 + 1 + 8 + 4;
const COPY_BUFFER: usize = 1 << 20;

/// The files an add-on may hold, from `AddonWhiteList.h` of Facepunch's `gmad`. A `*`
/// stands for anything, folders included, and an entry that starts with `!` takes back
/// what the entries before it allowed. Only the entries for content are here: a map's
/// search never finds gamemodes or static data.
const ALLOWED: [&str; 32] = [
    "lua/*.lua",
    "scenes/*.vcd",
    "particles/*.pcf",
    "resource/fonts/*.ttf",
    "scripts/vehicles/*.txt",
    "resource/localization/*/*.properties",
    "maps/*.bsp",
    "maps/*.lmp",
    "maps/*.nav",
    "maps/*.ain",
    "maps/thumb/*.png",
    "sound/*.wav",
    "sound/*.mp3",
    "sound/*.ogg",
    "materials/*.vmt",
    "materials/*.vtf",
    "materials/*.png",
    "materials/*.jpg",
    "materials/*.jpeg",
    "materials/colorcorrection/*.raw",
    "models/*.mdl",
    "models/*.phy",
    "models/*.ani",
    "models/*.vvd",
    "models/*.vtx",
    "!models/*.sw.vtx",
    "!models/*.360.vtx",
    "!models/*.xbox.vtx",
    "data_static/*.txt",
    "data_static/*.dat",
    "data_static/*.json",
    "shaders/fxc/*.vcs",
];

/// Whether an add-on may hold a file. The path is lower case with forward slashes.
pub fn allows(path: &str) -> bool {
    ALLOWED
        .iter()
        .fold(false, |allowed, pattern| match pattern.strip_prefix('!') {
            Some(pattern) => allowed && !wildcard_matches(pattern.as_bytes(), path.as_bytes()),
            None => allowed || wildcard_matches(pattern.as_bytes(), path.as_bytes()),
        })
}

/// Whether a file is a version of a model's `.vtx` file that the game does not read.
pub fn is_unused(path: &str) -> bool {
    [".sw.vtx", ".360.vtx", ".xbox.vtx"]
        .iter()
        .any(|ending| path.ends_with(ending))
}

/// What an add-on says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub title: String,
    /// One of the Workshop's add-on types, such as `map`.
    pub kind: &'static str,
    /// Up to two of the Workshop's tags.
    pub tags: Vec<String>,
}

impl About {
    /// The description field, which holds the type and tags as JSON for `gmpublish`.
    fn description(&self) -> String {
        let text = |value: &str| serde_json::Value::from(value).to_string();
        let tags: Vec<String> = self.tags.iter().map(|tag| format!("\t\t{}", text(tag))).collect();
        let tags = if tags.is_empty() {
            "[]".to_owned()
        } else {
            format!("\n\t[\n{}\n\t]", tags.join(",\n"))
        };
        format!(
            "{{\n\t\"description\": \"Description\",\n\t\"type\": {},\n\t\"tags\": {tags}\n}}",
            text(self.kind)
        )
    }
}

/// A file to put into an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Its path in the game, lower case with forward slashes.
    pub path: String,
    pub source: PathBuf,
    pub size: u64,
}

/// How many bytes a file adds to an archive.
pub fn cost(path: &str, size: u64) -> u64 {
    size + path.len() as u64 + ENTRY_OVERHEAD
}

/// The archive up to the first file's bytes: the header, then the list of files with
/// their checksums.
fn head(about: &About, timestamp: u64, items: &[Item], checksums: &[u32]) -> Vec<u8> {
    let mut head = SIGNATURE.to_vec();
    head.push(VERSION);
    head.extend(0u64.to_le_bytes());
    head.extend(timestamp.to_le_bytes());
    head.push(0);
    for text in [about.title.as_str(), &about.description(), AUTHOR] {
        head.extend(text.bytes().filter(|&byte| byte != 0));
        head.push(0);
    }
    head.extend(1i32.to_le_bytes());
    for (index, item) in items.iter().enumerate() {
        head.extend((index as u32 + 1).to_le_bytes());
        head.extend(item.path.bytes());
        head.push(0);
        head.extend((item.size as i64).to_le_bytes());
        head.extend(checksums.get(index).copied().unwrap_or_default().to_le_bytes());
    }
    head.extend(0u32.to_le_bytes());
    head
}

/// Copies a file into the archive and gives its checksum. A file whose length is not the
/// one the list says is an error, as it would shift every file after it.
fn copy(item: &Item, output: &mut impl Write, whole: &mut Hasher, buffer: &mut [u8]) -> Result<u32, String> {
    let could_not_read =
        |error: &io::Error| format!("Could not read {}: {}", item.source.display(), plain_io_error(error));
    let mut file = File::open(&item.source).map_err(|error| could_not_read(&error))?;
    let mut own = Hasher::new();
    let mut length = 0;
    loop {
        let count = file.read(buffer).map_err(|error| could_not_read(&error))?;
        if count == 0 {
            break;
        }
        length += count as u64;
        own.update(&buffer[..count]);
        output
            .write_all(&buffer[..count])
            .map_err(|error| format!("Could not write the add-on: {}", plain_io_error(&error)))?;
    }
    if length != item.size {
        return Err(format!(
            "{} changed while it was read. Run the step again",
            item.source.display()
        ));
    }
    whole.combine(&own);
    Ok(own.finalize())
}

/// The checksum of a file on disk, the one an archive's list gives.
pub fn checksum(path: &Path) -> io::Result<u32> {
    let mut file = File::open(path)?;
    let mut hasher = Hasher::new();
    let mut buffer = vec![0u8; COPY_BUFFER];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(hasher.finalize()),
            count => hasher.update(&buffer[..count]),
        }
    }
}

/// Writes an archive and gives the checksum of each of its files and its size. It is
/// written beside `output` first, so an archive that was there stays when this fails.
pub fn write(
    output: &Path,
    about: &About,
    timestamp: u64,
    items: &[Item],
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<u32>, u64), String> {
    let partial = output.with_extension("gma.part");
    let written = write_to(&partial, about, timestamp, items, cancelled).and_then(|written| {
        fs::rename(&partial, output)
            .map(|()| written)
            .map_err(|error| format!("Could not write {}: {}", output.display(), plain_io_error(&error)))
    });
    if written.is_err() {
        let _ = fs::remove_file(&partial);
    }
    written
}

fn write_to(
    output: &Path,
    about: &About,
    timestamp: u64,
    items: &[Item],
    cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<u32>, u64), String> {
    let could_not_write =
        |error: io::Error| format!("Could not write {}: {}", output.display(), plain_io_error(&error));
    let mut file = File::create(output).map_err(could_not_write)?;
    file.write_all(&head(about, timestamp, items, &[]))
        .map_err(could_not_write)?;
    let mut buffer = vec![0u8; COPY_BUFFER];
    let mut contents = Hasher::new();
    let mut checksums = Vec::with_capacity(items.len());
    for item in items {
        if cancelled() {
            return Err("cancelled".to_owned());
        }
        checksums.push(copy(item, &mut file, &mut contents, &mut buffer)?);
    }
    let head = head(about, timestamp, items, &checksums);
    let mut whole = Hasher::new();
    whole.update(&head);
    whole.combine(&contents);
    file.write_all(&whole.finalize().to_le_bytes())
        .map_err(could_not_write)?;
    file.seek(SeekFrom::Start(0)).map_err(could_not_write)?;
    file.write_all(&head).map_err(could_not_write)?;
    file.sync_all().map_err(could_not_write)?;
    let size = file.metadata().map_err(could_not_write)?.len();
    Ok((checksums, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_the_game_takes_are_allowed() {
        for path in [
            "models/a/b.mdl",
            "models/a.dx90.vtx",
            "materials/x/y.vtf",
            "maps/graphs/m.ain",
            "sound/a.ogg",
        ] {
            assert!(allows(path), "{path}");
        }
        for path in [
            "models/a.sw.vtx",
            "scripts/soundscapes_m.txt",
            "maps/m_level_sounds.txt",
            "maps/m.jpg",
            "detail.vbsp",
            "materials/a.txt",
        ] {
            assert!(!allows(path), "{path}");
        }
    }

    #[test]
    fn archives_hold_the_files_and_right_checksums() {
        let folder = std::env::temp_dir().join(format!("mallet-gma-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let contents: [&[u8]; 2] = [b"first", b"the second"];
        let items: Vec<Item> = ["materials/a.vmt", "materials/b.vtf"]
            .iter()
            .zip(contents)
            .map(|(path, content)| {
                let source = folder.join(path.replace('/', "_"));
                fs::write(&source, content).unwrap();
                Item {
                    path: (*path).to_owned(),
                    source,
                    size: content.len() as u64,
                }
            })
            .collect();
        let about = About {
            title: "Test".to_owned(),
            kind: "servercontent",
            tags: vec!["roleplay".to_owned()],
        };
        let output = folder.join("test.gma");
        let (checksums, size) = write(&output, &about, 7, &items, &|| false).unwrap();
        let archive = fs::read(&output).unwrap();
        assert_eq!(archive.len() as u64, size);
        assert_eq!(checksums, [crc32fast::hash(b"first"), crc32fast::hash(b"the second")]);
        let head = head(&about, 7, &items, &checksums);
        assert!(archive.starts_with(&head));
        let (body, end) = archive.split_at(archive.len() - 4);
        assert_eq!(&body[head.len()..], b"firstthe second");
        assert_eq!(end, crc32fast::hash(body).to_le_bytes());

        let mut grown = items.clone();
        grown[0].size = 99;
        assert!(write(&output, &about, 7, &grown, &|| false).is_err());
        assert_eq!(fs::read(&output).unwrap(), archive);
        fs::remove_dir_all(&folder).unwrap();
    }
}
