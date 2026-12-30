//! A portable snapshot of the relative VMFs used by a multiplayer map.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use mallet_kv::Block;
use mallet_session::LIMIT;
use mallet_vmf::{instance, TopLevel, Vmf};

use crate::document::Document;

const TAG: &str = "mallet_shared_instances_v1";
const MAX_FILES: usize = 1024;
const MAX_BYTES: usize = 128 * 1024 * 1024;

/// The wire block stays outside the editable map and its undo history.
pub struct Bundle {
    block: Block,
    folder: tempfile::TempDir,
}

/// A live instance tab belongs to one open parent, even for nested links.
pub struct ChildLink {
    pub parent: u64,
    pub name: String,
    pub synced: u64,
}

/// A server revision, including the snapshot kept across edits to the parent.
pub struct SharedMap {
    pub vmf: Vmf,
    pub bundle: Option<Arc<Bundle>>,
    source: Option<PathBuf>,
    pub edits: Vec<(String, Vmf)>,
}

impl SharedMap {
    /// Only explicit publication of a saved local map may collect files from disk.
    pub fn from_document(doc: &Document, publish: bool) -> Self {
        Self {
            vmf: doc.vmf.clone(),
            bundle: doc.bundle.clone(),
            edits: Vec::new(),
            source: if publish && doc.bundle.is_none() {
                doc.path.clone()
            } else {
                None
            },
        }
    }

    /// Rebuilds the snapshot from a trusted local parent while keeping the room's edits.
    pub fn attach(&mut self, local: &Path) -> Result<usize, String> {
        let source = Document::load(local).map_err(|error| error.to_string())?;
        let links = |map: &Vmf| {
            map.entities()
                .filter(|entity| instance::is_instance(entity))
                .filter_map(instance::instance_file)
                .map(|file| file.replace('\\', "/"))
                .collect::<std::collections::BTreeSet<_>>()
        };
        let wanted = links(&self.vmf);
        let allowed = links(&source.vmf);
        if let Some(missing) = wanted.difference(&allowed).next() {
            return Err(format!(
                "The selected local parent does not link {missing}. Choose the matching map."
            ));
        }
        let folder = local.parent().ok_or("Missing map directory")?;
        let bundle = Bundle::collect(&self.vmf, folder)?.ok_or("No linked VMFs to share")?;
        let count = bundle.len();
        self.bundle = Some(bundle);
        self.source = None;
        Ok(count)
    }

    /// The existing server stores extra VMF blocks verbatim together with the parent.
    pub fn encode(&mut self) -> Result<String, String> {
        if self.vmf.block(TAG).is_some() {
            return Err("Reserved multiplayer instance block in the source map".into());
        }
        let mut text = self.vmf.to_text();
        if text.len() > LIMIT {
            return Err("The parent map exceeds the 16 MiB server limit".into());
        }
        if let Some(path) = self.source.take() {
            let folder = path.parent().ok_or("Missing map directory")?;
            self.bundle = Bundle::collect(&self.vmf, folder)?;
        }
        if !self.edits.is_empty() {
            let mut block = self.bundle.as_ref().ok_or("Missing shared instances")?.block.clone();
            for (name, vmf) in self.edits.drain(..) {
                let pair = block
                    .items
                    .iter_mut()
                    .find_map(|item| match item {
                        mallet_kv::Item::Pair(pair) if pair.key == name => Some(pair),
                        _ => None,
                    })
                    .ok_or_else(|| format!("Missing shared instance: {name}"))?;
                let data = vmf.to_text();
                if data.len() > LIMIT {
                    return Err(format!("{name} exceeds the 16 MiB instance limit"));
                }
                pair.value = compress(data.as_bytes())?;
            }
            self.bundle = Some(Bundle::unpack(block)?);
        }
        if let Some(bundle) = &self.bundle {
            text.push('\n');
            text.push_str(&mallet_kv::write_block(&bundle.block));
        }
        if text.len() > LIMIT {
            return Err("Map and compressed instances exceed the 16 MiB server limit".into());
        }
        Ok(text)
    }

    /// Reuse the same directory while the parent changes so the scene cache stays warm.
    pub fn decode(bytes: &[u8], previous: Option<&Arc<Bundle>>) -> Result<Self, String> {
        let mut vmf = mallet_session::decode(bytes)?;
        let bundle = if let Some(at) = vmf
            .items
            .iter()
            .position(|item| matches!(item, TopLevel::Other(block) if block.name.eq_ignore_ascii_case(TAG)))
        {
            let TopLevel::Other(block) = vmf.items.remove(at) else {
                unreachable!()
            };
            if vmf.block(TAG).is_some() {
                return Err("Duplicate multiplayer instance block".into());
            }
            vmf = Vmf::with_items(vmf.items);
            match previous.filter(|bundle| bundle.block == block) {
                Some(bundle) => Some(bundle.clone()),
                None => Some(Bundle::unpack(block)?),
            }
        } else {
            None
        };
        Ok(Self {
            vmf,
            bundle,
            edits: Vec::new(),
            source: None,
        })
    }
}

/// A portable relative name, never a path supplied directly to the host filesystem.
fn portable(name: &str) -> bool {
    name.len() <= 240
        && name.to_ascii_lowercase().ends_with(".vmf")
        && name.split('/').all(|part| {
            let stem = part.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
            !stem.is_empty()
                && !part.ends_with([' ', '.'])
                && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
                && !(stem.chars().count() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.ends_with(char::is_numeric))
                && !part.chars().any(|c| c.is_control() || r#"\:*?"<>|"#.contains(c))
        })
}

/// Resolves subdirectories without permitting a relative link to escape a snapshot.
fn relative_link(folder: &Path, file: &str) -> Option<PathBuf> {
    let path = instance::candidate_paths(file, Some(folder), &[]).into_iter().next()?;
    let mut relative = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(part) => relative.push(part),
            std::path::Component::ParentDir if relative.pop() => {}
            _ => return None,
        }
    }
    portable(&relative.to_string_lossy().replace('\\', "/")).then_some(relative)
}

impl Bundle {
    /// Resolve even substituted instance names only inside this snapshot.
    pub fn resolve(&self, file: &str, holder: Option<&Path>) -> Option<PathBuf> {
        let root = self.folder.path();
        let folder = holder.unwrap_or(root).strip_prefix(root).ok()?;
        let path = root.join(relative_link(folder, file)?);
        path.is_file().then_some(path)
    }

    /// Find a published link relative to the containing VMF, including nested ../ links.
    pub fn child_name(&self, parent: Option<&str>, file: &str) -> Option<String> {
        let folder = parent
            .and_then(|name| Path::new(name).parent())
            .unwrap_or(Path::new(""));
        let path = relative_link(folder, file)?.to_string_lossy().replace('\\', "/");
        self.block
            .pairs()
            .find(|p| p.key == path)
            .or_else(|| self.block.pairs().find(|p| p.key.eq_ignore_ascii_case(&path)))
            .map(|p| p.key.clone())
    }

    pub fn entry(&self, name: &str) -> Option<&str> {
        self.block
            .pairs()
            .find(|pair| pair.key == name)
            .map(|p| p.value.as_str())
    }

    /// Only read files previously validated and unpacked into this revision.
    pub fn child(&self, name: &str) -> Result<Vmf, String> {
        self.entry(name).ok_or("Instance missing from shared map")?;
        let data = fs::read(self.folder.path().join(name)).map_err(|e| e.to_string())?;
        mallet_session::decode(&data).map_err(|e| e.to_string())
    }

    pub fn len(&self) -> usize {
        self.block.items.len()
    }

    fn collect(map: &Vmf, folder: &Path) -> Result<Option<Arc<Self>>, String> {
        let root = folder.canonicalize().map_err(|e| e.to_string())?;
        let mut pack = Pack {
            root,
            files: BTreeMap::new(),
            left: MAX_BYTES,
            encoded: 0,
        };
        pack.visit(map, Path::new(""), 0)?;
        if pack.files.is_empty() {
            return Ok(None);
        }
        let mut block = Block::new(TAG);
        for (name, data) in pack.files {
            block.push_pair(name, data);
        }
        Self::unpack(block).map(Some)
    }

    /// Each snapshot has a fresh root. No received file can replace a local map.
    fn unpack(block: Block) -> Result<Arc<Self>, String> {
        if block.items.is_empty() || block.items.len() > MAX_FILES || block.pairs().count() != block.items.len() {
            return Err("Invalid shared instance list".into());
        }
        let folder = tempfile::Builder::new()
            .prefix("mallet-instances-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let mut left = MAX_BYTES;
        for pair in block.pairs() {
            if !portable(&pair.key) {
                return Err("Invalid shared instance name".into());
            }
            let packed = STANDARD
                .decode(&pair.value)
                .map_err(|_| "Invalid shared instance data")?;
            let mut data = Vec::new();
            ZlibDecoder::new(packed.as_slice())
                .take(left.min(LIMIT) as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|_| "Invalid compressed instance")?;
            if data.len() > left || data.len() > LIMIT {
                return Err("Shared instances exceed the unpacked size limit".into());
            }
            left -= data.len();
            mallet_session::decode(&data).map_err(|error| format!("{}: {error}", pair.key))?;
            let path = folder.path().join(&pair.key);
            fs::create_dir_all(path.parent().ok_or("Missing instance directory")?).map_err(|e| e.to_string())?;
            fs::File::create_new(path)
                .and_then(|mut file| file.write_all(&data))
                .map_err(|e| e.to_string())?;
        }
        Ok(Arc::new(Self { block, folder }))
    }
}

fn compress(data: &[u8]) -> Result<String, String> {
    let mut compressor = ZlibEncoder::new(Vec::new(), Compression::fast());
    compressor.write_all(data).map_err(|e| e.to_string())?;
    Ok(STANDARD.encode(compressor.finish().map_err(|e| e.to_string())?))
}

struct Pack {
    root: PathBuf,
    files: BTreeMap<String, String>,
    left: usize,
    encoded: usize,
}

impl Pack {
    /// Follow only instance links, resolving nested ../ references inside the source tree.
    fn visit(&mut self, map: &Vmf, folder: &Path, depth: usize) -> Result<(), String> {
        for entity in map.entities().filter(|entity| instance::is_instance(entity)) {
            let Some(file) = instance::instance_file(entity) else {
                continue;
            };
            let relative = relative_link(folder, file)
                .ok_or_else(|| format!("Move {file} inside the map folder before sharing"))?;
            let name = relative.to_string_lossy().replace('\\', "/");
            if self.files.contains_key(&name) {
                continue;
            }
            if self.files.len() >= MAX_FILES || depth >= instance::MAX_DEPTH {
                return Err(format!("Cannot bundle {name}. Check its name, nesting and file count."));
            }
            let path = self.root.join(&relative);
            let real = path.canonicalize().map_err(|e| format!("Cannot share {name}: {e}"))?;
            if !real.starts_with(&self.root)
                || !real.is_file()
                || !real.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("vmf"))
            {
                return Err(format!("Instance outside map folder: {name}"));
            }
            let mut data = Vec::new();
            fs::File::open(real)
                .and_then(|file| file.take(self.left.min(LIMIT) as u64 + 1).read_to_end(&mut data))
                .map_err(|e| format!("Cannot read {name}: {e}"))?;
            if data.len() > self.left || data.len() > LIMIT {
                return Err(format!("Instance size limit reached at {name}"));
            }
            self.left -= data.len();
            let child = mallet_session::decode(&data).map_err(|e| format!("{name}: {e}"))?;
            let encoded = compress(&data)?;
            self.encoded += encoded.len();
            if self.encoded > LIMIT {
                return Err("Compressed instances exceed the 16 MiB server limit".into());
            }
            self.files.insert(name, encoded);
            self.visit(&child, relative.parent().unwrap_or(Path::new("")), depth + 1)?;
        }
        Ok(())
    }
}
