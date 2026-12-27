//! Reads the parts of a compiled map the pack step needs: its entities, the names of the
//! materials on its brushes, the models of its static and detail props, and the list of
//! the files inside it. Maps that BSPZip compressed are read as well.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use super::super::bsp_info::unpacked;
use super::assets::latin1;
use super::held::HeldFiles;

const ENTITY_LUMP: usize = 0;
const GAME_LUMP: usize = 35;
const PAKFILE_LUMP: usize = 40;
const MATERIAL_NAME_LUMP: usize = 43;
/// `sprp`, the game lump holding static props.
const STATIC_PROPS: i32 = 1_936_749_168;
/// `dprp`, the game lump holding detail props.
const DETAIL_PROPS: i32 = 1_685_090_928;
/// The length of a model name in a prop lump's dictionary.
const MODEL_NAME_LENGTH: usize = 128;
/// What a block BSPZip compressed starts with, and how long its header is.
const COMPRESSED_SIGNATURE: &[u8] = b"LZMA";
const COMPRESSED_HEADER_LENGTH: i64 = 17;

/// A model placed as a prop, with the skins its static props use. Models placed as
/// detail props, and static props in a map that has none placed, have no skin list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropModel {
    pub model: String,
    pub skins: Option<Vec<i32>>,
}

/// What the pack step reads from a compiled map.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Bsp {
    /// The entity lump as text.
    pub entities: String,
    /// The names of the materials on brushes, as the map stores them.
    pub material_names: Vec<String>,
    pub props: Vec<PropModel>,
    /// The files packed into the map.
    pub held: HeldFiles,
    /// Whether the map's lumps are compressed, in which case BSPZip cannot add files.
    pub compressed: bool,
}

struct Reader {
    file: File,
    length: u64,
}

impl Reader {
    fn bytes(&mut self, offset: i64, length: i64) -> io::Result<Vec<u8>> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "the map file is cut short or damaged");
        let offset = u64::try_from(offset).map_err(|_| invalid())?;
        let length = u64::try_from(length).map_err(|_| invalid())?;
        if offset.checked_add(length).is_none_or(|end| end > self.length) {
            return Err(invalid());
        }
        let mut data = vec![0u8; length as usize];
        self.file.seek(SeekFrom::Start(offset))?;
        self.file.read_exact(&mut data)?;
        Ok(data)
    }

    /// The bytes of a lump, unpacked when BSPZip compressed it. `length` is what the map
    /// says the lump takes, which for a compressed game lump is its unpacked length.
    fn lump(&mut self, offset: i64, length: i64) -> io::Result<Vec<u8>> {
        let is_compressed =
            length > COMPRESSED_HEADER_LENGTH && self.bytes(offset, 4)?.as_slice() == COMPRESSED_SIGNATURE;
        if !is_compressed {
            return self.bytes(offset, length);
        }
        let header = self.bytes(offset, COMPRESSED_HEADER_LENGTH)?;
        let packed = i64::from(int(&header, 8).unwrap_or_default());
        let block = self.bytes(offset, COMPRESSED_HEADER_LENGTH + packed)?;
        unpacked(&block)
            .map(Cow::into_owned)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a compressed part of the map is damaged"))
    }
}

fn int(data: &[u8], at: usize) -> Option<i32> {
    data.get(at..at + 4)
        .map(|bytes| i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

impl Bsp {
    /// Reads a compiled map.
    pub fn read(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut reader = Reader { file, length };
        let header = reader.bytes(0, 8 + 64 * 16)?;
        let version = int(&header, 4).unwrap_or_default();
        let left_4_dead_2 = version == 21 && int(&header, 8) == Some(0);
        let lump = |index: usize| -> (i64, i64) {
            let at = 8 + index * 16 + if left_4_dead_2 { 4 } else { 0 };
            (
                i64::from(int(&header, at).unwrap_or_default()),
                i64::from(int(&header, at + 4).unwrap_or_default()),
            )
        };

        let (entity_offset, entity_length) = lump(ENTITY_LUMP);
        let compressed = entity_length >= 4 && reader.bytes(entity_offset, 4)?.as_slice() == COMPRESSED_SIGNATURE;
        let entities = reader.lump(entity_offset, entity_length)?;
        let (names_offset, names_length) = lump(MATERIAL_NAME_LUMP);
        let names = reader.lump(names_offset, names_length)?;
        let material_names = names
            .split(|&byte| byte == 0)
            .filter(|name| !name.is_empty())
            .map(latin1)
            .collect();

        let (game_offset, game_length) = lump(GAME_LUMP);
        let mut props = Vec::new();
        if game_length >= 4 {
            let count = i64::from(int(&reader.bytes(game_offset, 4)?, 0).unwrap_or_default()).max(0);
            let directory = reader.bytes(game_offset + 4, count * 16)?;
            let find = |id: i32| {
                directory.chunks_exact(16).find(|entry| int(entry, 0) == Some(id)).map(|entry| {
                    (
                        i64::from(int(entry, 8).unwrap_or_default()),
                        i64::from(int(entry, 12).unwrap_or_default()),
                    )
                })
            };
            if let Some((offset, length)) = find(STATIC_PROPS) {
                props.extend(static_props(&reader.lump(offset, length)?, version));
            }
            if let Some((offset, length)) = find(DETAIL_PROPS) {
                let (names, _) = model_names(&reader.lump(offset, length)?);
                props.extend(
                    names
                        .into_iter()
                        .filter(|model| !model.is_empty())
                        .map(|model| PropModel { model, skins: None }),
                );
            }
        }
        let (pak_offset, pak_length) = lump(PAKFILE_LUMP);
        let held = match (u64::try_from(pak_offset), u64::try_from(pak_length)) {
            (Ok(offset), Ok(length)) if length > 0 && offset + length <= reader.length => {
                HeldFiles::read(path, &mut reader.file, offset, length)?
            }
            _ => HeldFiles::default(),
        };
        Ok(Self {
            entities: latin1(&entities),
            material_names,
            props,
            held,
            compressed,
        })
    }
}

/// The model names at the start of a prop lump, and where the data after them starts.
fn model_names(data: &[u8]) -> (Vec<String>, usize) {
    let count = int(data, 0).map_or(0, |count| count.max(0) as usize);
    let names: Vec<String> = data
        .get(4..)
        .unwrap_or_default()
        .chunks_exact(MODEL_NAME_LENGTH)
        .take(count)
        .map(|name| latin1(name).trim_matches('\0').to_owned())
        .collect();
    let end = 4 + names.len() * MODEL_NAME_LENGTH;
    (names, end)
}

/// The models of a static prop lump with the skins their props use.
fn static_props(data: &[u8], version: i32) -> Vec<PropModel> {
    let (names, mut at) = model_names(data);
    let mut skins: Vec<Vec<i32>> = vec![Vec::new(); names.len()];
    let leaf_size = if version == 25 { 4 } else { 2 };
    let leaf_count = int(data, at).map_or(0, |count| count.max(0) as usize);
    at += 4 + leaf_count * leaf_size;
    let prop_count = int(data, at).map_or(0, |count| count.max(0) as usize);
    at += 4;
    if prop_count > 0 && data.len() > at {
        let stride = (data.len() - at) / prop_count;
        for prop in 0..prop_count {
            let record = at + prop * stride;
            let model = data
                .get(record + 24..record + 26)
                .map(|bytes| usize::from(u16::from_le_bytes([bytes[0], bytes[1]])));
            let (Some(model), Some(skin)) = (model, int(data, record + 32)) else {
                break;
            };
            if let Some(used) = skins.get_mut(model) {
                if !used.contains(&skin) {
                    used.push(skin);
                }
            }
        }
    }
    names
        .into_iter()
        .zip(skins)
        .filter(|(model, _)| !model.is_empty())
        .map(|(model, skins)| PropModel {
            model,
            skins: (prop_count > 0).then_some(skins),
        })
        .collect()
}

#[cfg(test)]
pub(in crate::compile) mod tests {
    use super::*;

    fn name(model: &str) -> Vec<u8> {
        let mut bytes = model.as_bytes().to_vec();
        bytes.resize(MODEL_NAME_LENGTH, 0);
        bytes
    }

    /// The bytes of a small map with the given entities, material names, static props as
    /// (model, skin) pairs and detail prop models.
    pub fn map_bytes(entities: &str, materials: &[&str], statics: &[(&str, i32)], details: &[&str]) -> Vec<u8> {
        let mut models: Vec<&str> = Vec::new();
        for (model, _) in statics {
            if !models.contains(model) {
                models.push(model);
            }
        }
        let mut static_lump = (models.len() as i32).to_le_bytes().to_vec();
        for model in &models {
            static_lump.extend(name(model));
        }
        static_lump.extend(1i32.to_le_bytes());
        static_lump.extend(0u16.to_le_bytes());
        static_lump.extend((statics.len() as i32).to_le_bytes());
        for (model, skin) in statics {
            let mut record = vec![0u8; 60];
            let index = models.iter().position(|known| known == model).unwrap() as u16;
            record[24..26].copy_from_slice(&index.to_le_bytes());
            record[32..36].copy_from_slice(&skin.to_le_bytes());
            static_lump.extend(record);
        }
        let mut detail_lump = (details.len() as i32).to_le_bytes().to_vec();
        for model in details {
            detail_lump.extend(name(model));
        }

        let names: Vec<u8> = materials
            .iter()
            .flat_map(|material| material.bytes().chain(std::iter::once(0)))
            .collect();
        let header_length = 8 + 64 * 16;
        let entity_offset = header_length;
        let names_offset = entity_offset + entities.len();
        let game_offset = names_offset + names.len();
        let static_offset = game_offset + 4 + 2 * 16;
        let detail_offset = static_offset + static_lump.len();

        let mut data = vec![0u8; header_length];
        data[..4].copy_from_slice(b"VBSP");
        data[4..8].copy_from_slice(&20i32.to_le_bytes());
        let mut set_lump = |index: usize, offset: usize, length: usize| {
            let at = 8 + index * 16;
            data[at..at + 4].copy_from_slice(&(offset as i32).to_le_bytes());
            data[at + 4..at + 8].copy_from_slice(&(length as i32).to_le_bytes());
        };
        set_lump(ENTITY_LUMP, entity_offset, entities.len());
        set_lump(MATERIAL_NAME_LUMP, names_offset, names.len());
        set_lump(GAME_LUMP, game_offset, 4 + 2 * 16 + static_lump.len() + detail_lump.len());
        data.extend(entities.bytes());
        data.extend(names);
        data.extend(2i32.to_le_bytes());
        for (id, offset, length) in [
            (STATIC_PROPS, static_offset, static_lump.len()),
            (DETAIL_PROPS, detail_offset, detail_lump.len()),
        ] {
            data.extend(id.to_le_bytes());
            data.extend(0i32.to_le_bytes());
            data.extend((offset as i32).to_le_bytes());
            data.extend((length as i32).to_le_bytes());
        }
        data.extend(static_lump);
        data.extend(detail_lump);
        data
    }

    fn written(name: &str, data: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("mallet-pack-bsp-{}-{name}.bsp", std::process::id()));
        std::fs::write(&path, data).unwrap();
        path
    }

    #[test]
    fn reads_entities_materials_and_props() {
        let data = map_bytes(
            "{\n\"classname\" \"worldspawn\"\n}\n\0",
            &["BRICK/WALL01", "maps/test/nature/blend_wvt_patch"],
            &[("models/a.mdl", 2), ("models/b.mdl", 0), ("models/a.mdl", 0)],
            &["models/grass.mdl"],
        );
        let path = written("read", &data);
        let bsp = Bsp::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(bsp.entities.contains("worldspawn"));
        assert_eq!(bsp.material_names, ["BRICK/WALL01", "maps/test/nature/blend_wvt_patch"]);
        assert_eq!(
            bsp.props,
            [
                PropModel {
                    model: "models/a.mdl".to_owned(),
                    skins: Some(vec![2, 0]),
                },
                PropModel {
                    model: "models/b.mdl".to_owned(),
                    skins: Some(vec![0]),
                },
                PropModel {
                    model: "models/grass.mdl".to_owned(),
                    skins: None,
                },
            ]
        );
    }
}
