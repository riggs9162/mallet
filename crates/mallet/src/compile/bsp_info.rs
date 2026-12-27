//! Mallet's own VBSPInfo: what a compiled map holds and how close each part is to the
//! engine's limits, read straight from the BSP. A VBSPInfo step uses it when the
//! VBSPInfo program is not there to run, as with the Linux Tools++, which have none.
//!
//! The table is the one the compilers print: how many objects a lump holds out of how
//! many the engine takes, and how full that is. Garry's Mod raises many of the Source
//! SDK's limits, so the game decides which the map is measured against.

use std::borrow::Cow;
use std::fs;
use std::io::Cursor;
use std::path::Path;

use lzma_rs::decompress::{Options, UnpackedSize};

/// The size of the header: the ident, the version and 64 lump entries.
const HEADER_LENGTH: usize = 8 + 64 * 16;
const ENTITY_LUMP: usize = 0;
const MODEL_LUMP: usize = 14;
const GAME_LUMP: usize = 35;
/// `sprp`, the game lump holding static props.
const STATIC_PROPS: i32 = 1_936_749_168;
/// The length of a model name in the static prop lump's dictionary.
const MODEL_NAME_LENGTH: usize = 128;
/// How full a lump is, in percent, before the report warns about it.
const NEARLY_FULL: f64 = 80.0;

/// How the size of one object of a lump is known.
#[derive(Clone, Copy)]
enum Size {
    /// The lump is one block of bytes, not a list of objects.
    Bytes,
    /// Every object has this many bytes.
    Each(usize),
    /// Objects have the first size in version 0 of the lump and the second in later ones.
    ByVersion(usize, usize),
}

/// Whose limits the report measures a map against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limits {
    /// The Source SDK 2013's, the lowest in use: mods built on it keep them, and newer
    /// builds of Valve's games raise some.
    Sdk,
    /// Garry's Mod's, which raises many of them.
    GarrysMod,
}

impl Limits {
    /// The limits of the game in `game_dir`.
    pub fn of(game_dir: &Path) -> Self {
        let is_gmod = game_dir
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("garrysmod"));
        if is_gmod {
            Limits::GarrysMod
        } else {
            Limits::Sdk
        }
    }

    fn label(self) -> &'static str {
        match self {
            Limits::Sdk => "the Source SDK 2013",
            Limits::GarrysMod => "Garry's Mod",
        }
    }
}

/// A row of the report: a lump, the size of its objects and how many of them (bytes for
/// a block of bytes) the Source SDK and Garry's Mod take, with 0 for no limit.
struct Row {
    name: &'static str,
    lump: usize,
    size: Size,
    sdk: usize,
    gmod: usize,
}

impl Row {
    fn limit(&self, limits: Limits) -> usize {
        match limits {
            Limits::Sdk => self.sdk,
            Limits::GarrysMod => self.gmod,
        }
    }
}

const fn row(name: &'static str, lump: usize, size: Size, limit: usize) -> Row {
    raised(name, lump, size, limit, limit)
}

const fn raised(name: &'static str, lump: usize, size: Size, sdk: usize, gmod: usize) -> Row {
    Row {
        name,
        lump,
        size,
        sdk,
        gmod,
    }
}

/// The row of the entity lump's size, which the games read past its limit without harm,
/// so the report does not warn about it.
const ENTITY_TEXT: &str = "entdata";

/// The entity count's row, which comes first and is counted from the entity lump's text.
const ENTITIES: Row = raised("entities", ENTITY_LUMP, Size::Bytes, 8192, 65536);

/// The rows with a limit, in the order the compilers print them.
const ROWS: &[Row] = &[
    raised("models", MODEL_LUMP, Size::Each(48), 1024, 4096),
    raised("brushes", 18, Size::Each(12), 8192, 65536),
    raised("brushsides", 19, Size::Each(8), 65536, 655_350),
    row("planes", 1, Size::Each(20), 65536),
    row("vertexes", 3, Size::Each(12), 65536),
    row("nodes", 5, Size::Each(32), 65536),
    raised("texinfos", 6, Size::Each(72), 12288, 32768),
    raised("texdata", 2, Size::Each(32), 2048, 8192),
    raised("dispinfos", 26, Size::Each(176), 2048, 16384),
    row("faces", 7, Size::Each(56), 65536),
    row("hdr faces", 58, Size::Each(56), 65536),
    row("origfaces", 27, Size::Each(56), 65536),
    row("leaves", 10, Size::ByVersion(56, 32), 65536),
    row("leaffaces", 16, Size::Each(2), 65536),
    row("leafbrushes", 17, Size::Each(2), 65536),
    raised("areas", 20, Size::Each(8), 256, 1024),
    row("areaportals", 21, Size::Each(12), 1024),
    row("surfedges", 13, Size::Each(4), 512_000),
    row("edges", 12, Size::Each(4), 256_000),
    row("leafwaterdata", 36, Size::Each(12), 32768),
    row("primitives", 37, Size::Each(10), 32768),
    row("primverts", 38, Size::Each(12), 65536),
    row("primindices", 39, Size::Each(2), 65536),
    row("cubemapsamples", 42, Size::Each(16), 1024),
    raised("overlays", 45, Size::Each(352), 512, 8192),
    row("vertnormalindices", 31, Size::Each(2), 256_000),
    row("visdata", 4, Size::Bytes, 0x0100_0000),
    row(ENTITY_TEXT, ENTITY_LUMP, Size::Bytes, 393_216),
    row("LDR ambient table", 52, Size::Each(4), 65536),
    row("HDR ambient table", 51, Size::Each(4), 65536),
    row("LDR worldlights", 15, Size::ByVersion(88, 100), 0),
    row("HDR worldlights", 54, Size::ByVersion(88, 100), 0),
    row("LDR lightdata", 8, Size::Bytes, 0),
    row("HDR lightdata", 53, Size::Bytes, 0),
    row("LDR leaf ambient", 56, Size::Each(28), 0),
    row("HDR leaf ambient", 55, Size::Each(28), 0),
    row("pakfile", 40, Size::Bytes, 0),
    row("physics", 29, Size::Bytes, 0),
];

/// The options of the VBSPInfo step that the report has no answer for.
const UNSUPPORTED: [&str; 3] = ["-treeinfo", "-worldtexturestats", "-modelstats"];

/// What the report says: its lines, and the limits a lump is near or over.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub lines: Vec<String>,
    pub warnings: Vec<String>,
}

/// One lump of a map, as the header lists it.
#[derive(Clone, Copy, Default)]
struct Lump {
    offset: usize,
    /// The bytes the lump takes in the file.
    stored: usize,
    /// The bytes the lump holds once unpacked; the same as `stored` unless compressed.
    length: usize,
    version: i32,
}

impl Lump {
    fn compressed(self) -> bool {
        self.length != self.stored
    }

    /// The lump's bytes, unpacked when BSPZip compressed them, or nothing when they
    /// cannot be read.
    fn data(self, file: &[u8]) -> Cow<'_, [u8]> {
        file.get(self.offset..self.offset.saturating_add(self.stored))
            .and_then(unpacked)
            .unwrap_or_default()
    }
}

/// The most bytes set aside ahead of unpacking; a lump that says it holds more still
/// unpacks, growing as it goes.
const UNPACK_RESERVE: usize = 64 << 20;

/// `data` as it is, or unpacked when it is one of BSPZip's compressed blocks: `LZMA`,
/// the unpacked and packed sizes, five bytes of LZMA properties, then the stream.
pub(super) fn unpacked(data: &[u8]) -> Option<Cow<'_, [u8]>> {
    if !data.starts_with(b"LZMA") {
        return Some(Cow::Borrowed(data));
    }
    let (size, packed) = (count(data, 4), count(data, 8));
    let mut stream = data.get(12..17)?.to_vec();
    stream.extend_from_slice(data.get(17..17usize.checked_add(packed)?)?);
    let options = Options {
        unpacked_size: UnpackedSize::UseProvided(Some(size as u64)),
        ..Options::default()
    };
    let mut bytes = Vec::with_capacity(size.min(UNPACK_RESERVE));
    lzma_rs::lzma_decompress_with_options(&mut Cursor::new(stream), &mut bytes, &options).ok()?;
    Some(Cow::Owned(bytes))
}

fn int(data: &[u8], at: usize) -> Option<i32> {
    data.get(at..at.checked_add(4)?)
        .map(|bytes| i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn float(data: &[u8], at: usize) -> Option<f32> {
    int(data, at).map(|bits| f32::from_bits(bits as u32))
}

fn count(data: &[u8], at: usize) -> usize {
    int(data, at).map_or(0, |value| value.max(0) as usize)
}

/// The lumps the header of `file` lists. Left 4 Dead 2 stores a lump's version first.
fn lumps(file: &[u8], version: i32) -> Vec<Lump> {
    let version_first = version == 21 && int(file, 8) == Some(0);
    (0..64)
        .map(|index| {
            let at = 8 + index * 16;
            let (fields, lump_version) = if version_first { (at + 4, at) } else { (at, at + 8) };
            let stored = count(file, fields + 4);
            let unpacked = if version_first { 0 } else { count(file, at + 12) };
            Lump {
                offset: count(file, fields),
                stored,
                length: if unpacked == 0 { stored } else { unpacked },
                version: int(file, lump_version).unwrap_or_default(),
            }
        })
        .collect()
}

/// VBSPInfo's remark on how full a lump is.
fn remark(percent: f64) -> &'static str {
    if percent > 99.9 {
        "SIZE OVERFLOW!!!"
    } else if percent > 95.0 {
        "SIZE DANGER!"
    } else if percent > NEARLY_FULL {
        "VERY FULL!"
    } else {
        ""
    }
}

/// A table row: how many of something the map holds out of `limit`, and a warning when
/// that is near or over the limit. Without a limit the row gives the count alone.
fn table_row(name: &str, used: usize, limit: usize, bytes: bool) -> (String, Option<String>) {
    if limit == 0 {
        let unit = if bytes { " bytes" } else { "" };
        return (format!("{name:<17} {used:>8}{unit}"), None);
    }
    let percent = used as f64 * 100.0 / limit as f64;
    let line = format!("{name:<17} {used:>8}/{limit:<8} ({percent:>4.1}%) {}", remark(percent));
    let unit = if bytes { " bytes" } else { "" };
    let warning = (percent > NEARLY_FULL).then(|| {
        if percent > 99.9 {
            format!("{name} is over the limit: {used} of {limit}{unit}. The game may not load the map.")
        } else {
            format!("{name} is {percent:.1}% full: {used} of {limit}{unit}.")
        }
    });
    (line.trim_end().to_owned(), warning)
}

/// How many objects a lump holds, or its bytes when it is a block of bytes.
fn used(row: &Row, lump: Lump) -> usize {
    match row.size {
        Size::Bytes => lump.length,
        Size::Each(size) => lump.length / size,
        Size::ByVersion(first, later) => lump.length / if lump.version == 0 { first } else { later },
    }
}

/// How many entities the entity lump holds.
fn entity_count(entities: &[u8]) -> usize {
    let key = b"\"classname\"";
    entities.windows(key.len()).filter(|window| window == key).count()
}

/// The static props of a map: the model names, and the model each prop uses.
fn static_props(file: &[u8], game_lump: Lump, version: i32) -> Option<(Vec<String>, Vec<usize>)> {
    let directory = game_lump.data(file);
    let directory: &[u8] = &directory;
    let entry = directory
        .get(4..)?
        .chunks_exact(16)
        .take(count(directory, 0))
        .find(|entry| int(entry, 0) == Some(STATIC_PROPS))?;
    let (offset, length) = (count(entry, 8), count(entry, 12));
    let stored = file.get(offset..)?;
    let data = if stored.starts_with(b"LZMA") {
        unpacked(stored)?
    } else {
        Cow::Borrowed(stored.get(..length)?)
    };
    let data: &[u8] = &data;
    let names: Vec<String> = data
        .get(4..)?
        .chunks_exact(MODEL_NAME_LENGTH)
        .take(count(data, 0))
        .map(|name| String::from_utf8_lossy(name).trim_end_matches('\0').to_owned())
        .collect();
    let mut at = 4 + names.len() * MODEL_NAME_LENGTH;
    let leaf_size = if version == 25 { 4 } else { 2 };
    at += 4 + count(data, at) * leaf_size;
    let prop_count = count(data, at);
    at += 4;
    let mut models = Vec::with_capacity(prop_count);
    if prop_count > 0 && data.len() > at {
        let stride = (data.len() - at) / prop_count;
        for prop in 0..prop_count {
            let record = at + prop * stride;
            let Some(bytes) = data.get(record + 24..record + 26) else {
                break;
            };
            models.push(usize::from(u16::from_le_bytes([bytes[0], bytes[1]])));
        }
    }
    Some((names, models))
}

/// The bounds of the world: the corners of the first model.
fn world_bounds(models: &[u8]) -> Option<String> {
    let corner =
        |at: usize| -> Option<[f32; 3]> { Some([float(models, at)?, float(models, at + 4)?, float(models, at + 8)?]) };
    let (low, high) = (corner(0)?, corner(12)?);
    Some(format!(
        "World bounds: ({} {} {}) to ({} {} {}), {} x {} x {} units",
        low[0],
        low[1],
        low[2],
        high[0],
        high[1],
        high[2],
        high[0] - low[0],
        high[1] - low[1],
        high[2] - low[2]
    ))
}

/// Reports on the compiled map held in `file`, with the VBSPInfo options in `args`,
/// measured against `limits`.
pub fn report_bytes(file: &[u8], args: &[String], limits: Limits) -> Result<Report, String> {
    if file.len() < HEADER_LENGTH || !file.starts_with(b"VBSP") {
        return Err("the file is not a compiled Source map".to_owned());
    }
    let version = int(file, 4).unwrap_or_default();
    let lumps = lumps(file, version);
    let mut report = Report::default();
    report.lines.push(format!(
        "Mallet's own BSP report: version {version}, {:.1} MB, measured against the limits of {}",
        file.len() as f64 / 1e6,
        limits.label()
    ));
    if lumps.iter().any(|lump| lump.compressed()) {
        report
            .lines
            .push("The map is compressed; the numbers are of the unpacked lumps.".to_owned());
    }
    if args.iter().any(|arg| arg == "-size") {
        match world_bounds(&lumps[MODEL_LUMP].data(file)) {
            Some(bounds) => report.lines.push(bounds),
            None => report.lines.push("World bounds: not readable".to_owned()),
        }
    }

    let add = |report: &mut Report, name: &str, used: usize, limit: usize, bytes: bool| {
        let (line, warning) = table_row(name, used, limit, bytes);
        report.lines.push(line);
        report.warnings.extend(warning.filter(|_| name != ENTITY_TEXT));
    };
    report.lines.push(String::new());
    report.lines.push(format!(
        "{:<17} {:^17} {}",
        "Object names", "Objects/Maxobjs", "Fullness"
    ));
    report.lines.push(format!(
        "{:<17} {:^17} {}",
        "------------", "---------------", "--------"
    ));
    let entities = lumps[ENTITY_LUMP].data(file);
    if !entities.is_empty() {
        add(
            &mut report,
            ENTITIES.name,
            entity_count(&entities),
            ENTITIES.limit(limits),
            false,
        );
    }
    for row in ROWS {
        add(
            &mut report,
            row.name,
            used(row, lumps[row.lump]),
            row.limit(limits),
            matches!(row.size, Size::Bytes),
        );
    }
    let props = static_props(file, lumps[GAME_LUMP], version);
    if let Some((_, models)) = &props {
        add(&mut report, "static props", models.len(), 0, false);
    }

    if args.iter().any(|arg| arg == "-liststaticprops") {
        report.lines.push(String::new());
        match &props {
            Some((names, models)) => {
                report.lines.push("Static props by model:".to_owned());
                let mut uses: Vec<(usize, &String)> = names
                    .iter()
                    .enumerate()
                    .map(|(index, name)| (models.iter().filter(|model| **model == index).count(), name))
                    .collect();
                uses.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
                for (uses, name) in uses {
                    report.lines.push(format!("{uses:>6}  {name}"));
                }
            }
            None => report.lines.push("Static props: not readable".to_owned()),
        }
    }
    for flag in UNSUPPORTED {
        if args.iter().any(|arg| arg == flag) {
            report.lines.push(format!(
                "{flag} needs the VBSPInfo program; Mallet's own report leaves it out."
            ));
        }
    }
    Ok(report)
}

/// Reports on the compiled map at `path`, with the VBSPInfo options in `args`, measured
/// against `limits`.
pub fn report(path: &Path, args: &[String], limits: Limits) -> Result<Report, String> {
    let file = fs::read(path).map_err(|error| {
        format!(
            "Could not read {}: {}",
            path.display(),
            mallet_content::plain_io_error(&error)
        )
    })?;
    report_bytes(&file, args, limits).map_err(|error| format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map with the given lumps, each as its index, version and bytes.
    fn map(lumps: &[(usize, i32, Vec<u8>)]) -> Vec<u8> {
        let mut file = vec![0u8; HEADER_LENGTH];
        file[..4].copy_from_slice(b"VBSP");
        file[4..8].copy_from_slice(&20i32.to_le_bytes());
        for (index, version, data) in lumps {
            let at = 8 + index * 16;
            let offset = file.len() as i32;
            file[at..at + 4].copy_from_slice(&offset.to_le_bytes());
            file[at + 4..at + 8].copy_from_slice(&(data.len() as i32).to_le_bytes());
            file[at + 8..at + 12].copy_from_slice(&version.to_le_bytes());
            file.extend_from_slice(data);
        }
        file
    }

    fn line<'a>(report: &'a Report, name: &str) -> &'a str {
        report
            .lines
            .iter()
            .find(|line| line.starts_with(name))
            .unwrap_or_else(|| panic!("the report has a {name} line"))
    }

    #[test]
    fn counts_objects_and_warns_near_the_limits() {
        let mut model = Vec::new();
        for value in [-64.0f32, -32.0, 0.0, 64.0, 32.0, 128.0] {
            model.extend_from_slice(&value.to_le_bytes());
        }
        model.resize(48, 0);
        let entities = b"{\n\"classname\" \"worldspawn\"\n}\n{\n\"classname\" \"light\"\n}\n\0".to_vec();
        let file = map(&[
            (ENTITY_LUMP, 0, entities),
            (MODEL_LUMP, 0, model),
            (18, 0, vec![0; 12 * 7000]),
            (10, 1, vec![0; 32 * 5]),
            (20, 0, vec![0; 8 * 300]),
        ]);
        let report = report_bytes(&file, &["-size".to_owned(), "-treeinfo".to_owned()], Limits::Sdk).unwrap();

        assert!(line(&report, "entities").contains("2/8192"));
        assert!(line(&report, "World bounds").contains("128 x 64 x 128 units"));
        assert!(line(&report, "models").contains("1/1024"));
        assert!(line(&report, "leaves").contains("5/65536"));
        let brushes = line(&report, "brushes ");
        assert!(brushes.contains("7000/8192") && brushes.ends_with("VERY FULL!"));
        assert!(line(&report, "areas").ends_with("SIZE OVERFLOW!!!"));
        assert!(line(&report, "-treeinfo").contains("needs the VBSPInfo program"));
        assert_eq!(report.warnings.len(), 2);
        assert!(report.warnings[0].starts_with("brushes is 85.4% full: 7000 of 8192."));
        assert!(report.warnings[1].starts_with("areas is over the limit: 300 of 256."));

        let gmod = report_bytes(&file, &[], Limits::GarrysMod).unwrap();
        assert!(line(&gmod, "brushes ").contains("7000/65536"));
        assert!(gmod.warnings.is_empty());
        assert_eq!(Limits::of(Path::new("/games/GarrysMod/garrysmod")), Limits::GarrysMod);
        assert_eq!(Limits::of(Path::new("/games/Half-Life 2/hl2")), Limits::Sdk);
    }

    #[test]
    fn lists_static_props_by_model() {
        let mut props = Vec::new();
        props.extend_from_slice(&2i32.to_le_bytes());
        for name in ["models/a.mdl", "models/b.mdl"] {
            let mut bytes = name.as_bytes().to_vec();
            bytes.resize(MODEL_NAME_LENGTH, 0);
            props.extend_from_slice(&bytes);
        }
        props.extend_from_slice(&0i32.to_le_bytes());
        props.extend_from_slice(&3i32.to_le_bytes());
        for model in [1u16, 0, 1] {
            let mut record = vec![0u8; 60];
            record[24..26].copy_from_slice(&model.to_le_bytes());
            props.extend_from_slice(&record);
        }
        let mut game = Vec::new();
        game.extend_from_slice(&1i32.to_le_bytes());
        game.extend_from_slice(&STATIC_PROPS.to_le_bytes());
        game.extend_from_slice(&[0; 4]);
        game.extend_from_slice(&((HEADER_LENGTH + 20) as i32).to_le_bytes());
        game.extend_from_slice(&(props.len() as i32).to_le_bytes());
        game.extend_from_slice(&props);
        let file = map(&[(GAME_LUMP, 0, game)]);
        let report = report_bytes(&file, &["-liststaticprops".to_owned()], Limits::Sdk).unwrap();

        assert!(line(&report, "static props").ends_with(" 3"));
        let listed = report
            .lines
            .iter()
            .position(|line| line == "Static props by model:")
            .unwrap();
        assert_eq!(report.lines[listed + 1], "     2  models/b.mdl");
        assert_eq!(report.lines[listed + 2], "     1  models/a.mdl");
    }

    #[test]
    fn reads_lumps_that_bspzip_compressed() {
        let entities = b"{
\"classname\" \"worldspawn\"
}
 "
        .repeat(40);
        let mut stream = Vec::new();
        lzma_rs::lzma_compress(&mut Cursor::new(&entities), &mut stream).unwrap();
        let mut packed = b"LZMA".to_vec();
        packed.extend_from_slice(&(entities.len() as i32).to_le_bytes());
        packed.extend_from_slice(&((stream.len() - 13) as i32).to_le_bytes());
        packed.extend_from_slice(&stream[..5]);
        packed.extend_from_slice(&stream[13..]);
        let mut file = map(&[(ENTITY_LUMP, 0, packed)]);
        let unpacked_length = 8 + ENTITY_LUMP * 16 + 12;
        file[unpacked_length..unpacked_length + 4].copy_from_slice(&(entities.len() as i32).to_le_bytes());
        let report = report_bytes(&file, &[], Limits::Sdk).unwrap();

        assert!(report.lines[1].starts_with("The map is compressed"));
        assert!(line(&report, "entities").contains("40/8192"));
        assert!(line(&report, "entdata").contains(&format!("{}/393216", entities.len())));
    }

    #[test]
    fn refuses_files_that_are_not_maps() {
        assert!(report_bytes(b"not a map", &[], Limits::Sdk).is_err());
        assert!(report_bytes(&vec![0u8; HEADER_LENGTH], &[], Limits::Sdk).is_err());
    }
}
