//! Ships the content a compiled map uses as several Garry's Mod add-ons (`.gma` files)
//! instead of packing it into the map.
//!
//! The step finds the content with the search of the Pack content step, divides it into
//! add-ons ([`division`]) as the settings file beside the map says ([`settings`]), writes
//! the add-ons that changed ([`gma`]) and a report ([`report`]), and remembers what it did
//! ([`state`]), so that a file stays in its add-on and only add-ons that changed have to be
//! uploaded again. It only reads the map and never uploads anything.

mod division;
mod gma;
mod report;
mod settings;
mod state;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use mallet_content::plain_io_error;
use mallet_content::vpk::normalize;
use sha2::{Digest, Sha256};

use self::division::{divide, model_sizes, Addon, AddonFile};
use self::gma::{About, Item};
use self::report::{AddonReport, LeftFile, Report, Status};
use self::settings::{Treatment, ADVISED_LIMIT_MB};
use self::state::{AddonRecord, FileRecord};
use super::pack::{self, Destination, Host, Note, Origin, OriginKind, PackOptions, Search};

pub use self::settings::Settings;
pub use self::state::State;

/// Where a file of a map belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Into an add-on, with `separate` into the one for other games.
    Addon { separate: bool },
    /// Into the map itself: an add-on cannot hold it, or it replaces one of the game's own
    /// files, which from an add-on it would do on every map.
    Map,
    /// Nowhere, as its source is one the user has to decide about or left out.
    LeftOut,
    /// Nowhere, as the game never reads it.
    Unused,
}

/// Where a file from `origin` belongs. Files of other games never go into the map unless
/// the settings include them, as nobody could take them out of it again. One that replaces
/// a file of the game is not needed there: the game's own shows instead.
pub fn place_of(path: &str, replaces_game: bool, origin: &Origin, settings: &Settings) -> Place {
    let path = normalize(path);
    if gma::is_unused(&path) {
        return Place::Unused;
    }
    let is_allowed = gma::allows(&path);
    let treatment = settings.treatment(origin);
    let separate = treatment == Treatment::Separate;
    let is_pinned = is_allowed && settings.always(&path).is_some();
    match treatment {
        Treatment::LeaveOut => Place::LeftOut,
        _ if is_pinned || (is_allowed && !replaces_game) => Place::Addon { separate },
        Treatment::Separate => Place::LeftOut,
        Treatment::Include => Place::Map,
    }
}

/// A number of files in words.
fn file_count(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}

/// How a Workshop add-ons step is set up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddonOptions {
    /// Which content the search takes in, with the options of the Pack content step.
    pub content: PackOptions,
    /// Where the add-ons are written, when not beside the map.
    pub output: Option<PathBuf>,
    /// The settings file, when it is not the one beside the map.
    pub settings: Option<PathBuf>,
    /// Forgets which add-on each file was in.
    pub regroup: bool,
}

impl AddonOptions {
    /// Reads options from arguments, as [`PackOptions::parse`] does, with a few of its own.
    /// A folder or file left empty counts as not given.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut rest = Vec::new();
        let mut args = args.iter().peekable();
        while let Some(arg) = args.next() {
            let mut path = || {
                args.next_if(|value| !value.starts_with('-'))
                    .map(|value| PathBuf::from(value.trim_matches('"')))
            };
            match arg.to_ascii_lowercase().as_str() {
                "-output" => options.output = path(),
                "-settings" => options.settings = path(),
                "-regroup" => options.regroup = true,
                _ => rest.push(arg.clone()),
            }
        }
        options.content = PackOptions::parse(&rest)?;
        options.content.skip_software_vtx = true;
        Ok(options)
    }
}

/// The settings file of a map: beside its own file.
pub fn settings_file(map_file: &Path) -> PathBuf {
    let name = map_file.file_stem().unwrap_or_default().to_string_lossy();
    map_file.with_file_name(format!("{name}.addons.json"))
}

/// The folder a map's add-ons go into when the step names none: beside the map.
pub fn output_folder(map_file: &Path) -> PathBuf {
    let name = map_file.file_stem().unwrap_or_default().to_string_lossy();
    map_file.with_file_name(format!("{name}_addons"))
}

/// A Workshop add-ons step ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonJob {
    pub bsp: PathBuf,
    pub game_dir: PathBuf,
    pub settings: PathBuf,
    pub output: PathBuf,
    /// Whether the compile covers only part of the map, inside its cordons. Such a compile
    /// is always a dry run, as most files would seem to be gone.
    pub partial_map: bool,
    pub options: AddonOptions,
}

impl AddonJob {
    fn map_name(&self) -> String {
        self.bsp
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn is_dry_run(&self) -> bool {
        self.partial_map || self.options.content.dry_run
    }

    /// The folder files from the archives of mounted games are unpacked into.
    fn unpack_folder(&self) -> PathBuf {
        std::env::temp_dir().join("mallet_addons").join(self.map_name())
    }

    /// What the step will do, as one line.
    pub fn display(&self) -> String {
        let what = if self.is_dry_run() { "report on" } else { "write" };
        format!("{what} the Workshop add-ons in \"{}\"", self.output.display())
    }
}

/// When a file was last changed, in milliseconds since 1970.
fn modified_at(metadata: &fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |time| time.as_millis() as u64)
}

/// Stands for the groups and exclusions the files are divided by.
fn rules_of(settings: &Settings, options: &PackOptions) -> String {
    let rules = serde_json::json!([
        settings.groups,
        settings.other_games,
        settings.sources,
        options.exclude_files,
        options.exclude_folders,
        options.exclude_archives,
        options.skip_mounted_archives,
    ]);
    digest(rules.to_string().as_bytes())
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Stands for everything in an add-on, from what it says about itself and the path, size
/// and checksum of each file.
fn fingerprint(about: &About, files: &BTreeMap<String, FileRecord>) -> String {
    let mut text = format!("{about:?}\n");
    for (path, file) in files {
        text.push_str(&format!("{path} {} {:08x}\n", file.size, file.checksum));
    }
    digest(text.as_bytes())
}

/// What an add-on says about itself. The one with the map is of the type `map`, the others
/// are content for servers.
fn about(addon: &Addon, files: &[AddonFile], settings: &Settings) -> About {
    let holds_map = addon.files.iter().any(|&file| files[file].path.ends_with(".bsp"));
    let part = if addon.part > 1 {
        format!(" {}", addon.part)
    } else {
        String::new()
    };
    About {
        title: format!("{} - {}{part}", settings.title, addon.group.replace('_', " ")),
        kind: if holds_map { "map" } else { "servercontent" },
        tags: settings.tags.clone(),
    }
}

/// The files of a map sorted by what happens to them.
#[derive(Default)]
struct Sorted {
    files: Vec<AddonFile>,
    needs: Vec<(usize, usize)>,
    /// Files that no add-on can hold.
    refused: Vec<LeftFile>,
    /// Files that replace one of the game's own.
    replacing: Vec<LeftFile>,
    /// Files of sources the settings leave out.
    left_out: Vec<LeftFile>,
    /// Files without a byte in them, which an add-on cannot hold.
    empty: Vec<LeftFile>,
    /// Every content source with its files and bytes, by name.
    sources: BTreeMap<String, (Origin, usize, u64)>,
}

/// Sorts what the search found, with the map itself as the first file. A file whose user
/// is not in an add-on counts as named by the map.
fn sort(job: &AddonJob, found: &pack::Found, settings: &Settings) -> Result<Sorted, String> {
    let map_metadata = fs::metadata(&job.bsp)
        .map_err(|error| format!("Could not read {}: {}", job.bsp.display(), plain_io_error(&error)))?;
    let mut sorted = Sorted::default();
    sorted.files.push(AddonFile {
        path: format!("maps/{}.bsp", job.map_name()).to_ascii_lowercase(),
        source: job.bsp.clone(),
        origin: "the compiled map".to_owned(),
        size: map_metadata.len(),
        modified: modified_at(&map_metadata),
        named: true,
        separate: false,
    });
    let mut unreadable = Vec::new();
    let mut taken: HashMap<String, usize> = HashMap::new();
    let mut places: Vec<Option<usize>> = Vec::with_capacity(found.entries.len());
    for (entry, &named) in found.entries.iter().zip(&found.named) {
        let path = normalize(&entry.internal);
        if let Some(&place) = taken.get(&path) {
            sorted.files[place].named |= named;
            places.push(Some(place));
            continue;
        }
        let metadata = match fs::metadata(&entry.external) {
            Ok(metadata) => metadata,
            Err(error) => {
                unreadable.push(format!("{}: {}", entry.external, plain_io_error(&error)));
                places.push(None);
                continue;
            }
        };
        let origin = found.sources.origin(&entry.external);
        let place = place_of(&path, entry.replaces_game, &origin, settings);
        let left = LeftFile {
            path: path.clone(),
            origin: origin.name.clone(),
            size: metadata.len(),
        };
        let refused = match place {
            Place::Unused => {
                places.push(None);
                continue;
            }
            Place::LeftOut => Some(&mut sorted.left_out),
            Place::Map if gma::allows(&path) => Some(&mut sorted.replacing),
            Place::Map => Some(&mut sorted.refused),
            Place::Addon { .. } if metadata.len() == 0 => Some(&mut sorted.empty),
            Place::Addon { .. } => None,
        };
        if refused.is_none() || place == Place::LeftOut {
            let source = sorted
                .sources
                .entry(origin.name.clone())
                .or_insert((origin.clone(), 0, 0));
            source.1 += 1;
            source.2 += metadata.len();
        }
        if let Some(list) = refused {
            list.push(left);
            places.push(None);
            continue;
        }
        taken.insert(path.clone(), sorted.files.len());
        places.push(Some(sorted.files.len()));
        sorted.files.push(AddonFile {
            path,
            source: PathBuf::from(&entry.external),
            origin: origin.name,
            size: metadata.len(),
            modified: modified_at(&metadata),
            named,
            separate: place == Place::Addon { separate: true },
        });
    }
    if !unreadable.is_empty() {
        return Err(format!(
            "{} files the map needs could not be read, so no add-on was written:\n{}",
            unreadable.len(),
            unreadable.join("\n")
        ));
    }
    for &(user, file) in &found.needs {
        match (places[user], places[file]) {
            (Some(user), Some(file)) if user != file => sorted.needs.push((user, file)),
            (None, Some(file)) => sorted.files[file].named = true,
            _ => {}
        }
    }
    Ok(sorted)
}

/// The files that were packed or embedded into the map, with what kind of source each comes
/// from. A file that no content folder has like this is the map's own. What VBSP and the
/// cubemaps made for the map is left out.
fn files_in_map(map: &str, found: &mut pack::Found) -> Vec<(LeftFile, Option<OriginKind>)> {
    let own_folder = format!("materials/maps/{}/", map.to_ascii_lowercase());
    let mut files = Vec::new();
    for path in found.held.paths() {
        if path.starts_with(&own_folder) {
            continue;
        }
        let Some((size, checksum)) = found.held.facts(&path) else {
            continue;
        };
        let origin = found
            .sources
            .file(&path)
            .filter(|file| fs::metadata(file).is_ok_and(|metadata| metadata.len() == size))
            .filter(|file| gma::checksum(Path::new(file)).is_ok_and(|same| same == checksum))
            .map(|file| found.sources.origin(&file));
        let kind = origin.as_ref().map(|origin| origin.kind);
        let origin = origin.map_or_else(|| "this map alone".to_owned(), |origin| origin.name);
        files.push((LeftFile { path, origin, size }, kind));
    }
    files
}

/// Whether a file is the one an add-on already holds: its size, time and place are as they
/// were, or its bytes are.
fn is_same(record: &FileRecord, file: &AddonFile) -> Result<bool, String> {
    if record.size != file.size {
        return Ok(false);
    }
    if record.modified == file.modified && record.source == file.source {
        return Ok(true);
    }
    gma::checksum(&file.source)
        .map(|checksum| checksum == record.checksum)
        .map_err(|error| format!("Could not read {}: {}", file.source.display(), plain_io_error(&error)))
}

/// The files of an uploaded add-on that the map no longer needs, when they are all that
/// changed in it: they stay, so that players do not download the add-on again only to lose
/// a few files. They go once the add-on has to be uploaded for another reason.
fn unused_to_keep(
    record: &AddonRecord,
    addon: &Addon,
    files: &[AddonFile],
    is_gone: impl Fn(&str) -> bool,
) -> Result<Vec<AddonFile>, String> {
    let now: HashSet<&str> = addon.files.iter().map(|&file| files[file].path.as_str()).collect();
    if record.needs_upload() || now.len() >= record.files.len() {
        return Ok(Vec::new());
    }
    for &file in &addon.files {
        let known = record.files.get(&files[file].path);
        if !known.map_or(Ok(false), |known| is_same(known, &files[file]))? {
            return Ok(Vec::new());
        }
    }
    let mut kept = Vec::new();
    for (path, known) in record.files.iter().filter(|(path, _)| !now.contains(path.as_str())) {
        let unchanged = fs::metadata(&known.source)
            .is_ok_and(|metadata| metadata.len() == known.size && modified_at(&metadata) == known.modified);
        if !unchanged || !is_gone(path) {
            return Ok(Vec::new());
        }
        kept.push(AddonFile {
            path: path.clone(),
            source: known.source.clone(),
            origin: "files the map no longer uses".to_owned(),
            size: known.size,
            modified: known.modified,
            named: false,
            separate: false,
        });
    }
    Ok(kept)
}

/// Writes one add-on unless its file is there and still right, and gives what to remember
/// about it with how it changed.
fn bring_up_to_date(
    job: &AddonJob,
    addon: &Addon,
    files: &[AddonFile],
    settings: &Settings,
    before: Option<&AddonRecord>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(AddonRecord, Status), String> {
    let about = about(addon, files, settings);
    let mut records: BTreeMap<String, FileRecord> = BTreeMap::new();
    let mut is_known = before.is_some_and(|before| before.files.len() == addon.files.len());
    for &file in &addon.files {
        let file = &files[file];
        let known = before.and_then(|before| before.files.get(&file.path));
        let checksum = match known {
            Some(known) if is_known && is_same(known, file)? => known.checksum,
            _ => {
                is_known = false;
                0
            }
        };
        let record = FileRecord {
            size: file.size,
            checksum,
            modified: file.modified,
            source: file.source.clone(),
        };
        records.insert(file.path.clone(), record);
    }
    let output = job.output.join(&addon.name).with_extension("gma");
    let mut record = AddonRecord {
        group: addon.group.clone(),
        part: addon.part,
        size: addon
            .files
            .iter()
            .map(|&file| gma::cost(&files[file].path, files[file].size))
            .sum(),
        fingerprint: String::new(),
        uploaded: before.and_then(|before| before.uploaded.clone()),
        files: records,
    };
    if is_known {
        record.fingerprint = fingerprint(&about, &record.files);
        let before = before.filter(|before| before.fingerprint == record.fingerprint);
        if let Some(before) = before {
            record.size = before.size;
            let is_there = fs::metadata(&output).is_ok_and(|metadata| metadata.len() == before.size);
            if is_there || job.is_dry_run() {
                return Ok((record, Status::Unchanged));
            }
        }
    }
    let status = match before {
        None => Status::New,
        Some(before) if before.fingerprint == record.fingerprint => Status::Unchanged,
        Some(_) => Status::Changed,
    };
    if job.is_dry_run() {
        return Ok((record, status));
    }
    let items: Vec<Item> = addon
        .files
        .iter()
        .map(|&file| Item {
            path: files[file].path.clone(),
            source: files[file].source.clone(),
            size: files[file].size,
        })
        .collect();
    let newest = addon
        .files
        .iter()
        .map(|&file| files[file].modified)
        .max()
        .unwrap_or_default();
    let (checksums, size) = gma::write(&output, &about, newest / 1000, &items, cancelled)?;
    for (item, checksum) in items.iter().zip(checksums) {
        if let Some(file) = record.files.get_mut(&item.path) {
            file.checksum = checksum;
        }
    }
    record.size = size;
    record.fingerprint = fingerprint(&about, &record.files);
    let status = match before {
        Some(before) if before.fingerprint == record.fingerprint => Status::Unchanged,
        _ => status,
    };
    Ok((record, status))
}

/// Runs a Workshop add-ons step, stopping early once `cancelled` says so. Gives the line
/// that sums up what was written.
pub fn run(job: &AddonJob, host: &mut dyn Host, cancelled: &dyn Fn() -> bool) -> Result<Option<String>, String> {
    let map_name = job.map_name();
    let dry_run = job.is_dry_run();
    if job.partial_map {
        host.note(
            Note::Warning,
            "Only the part of the map inside its cordons was compiled, so no add-on is written. The report covers \
             that part only.",
        );
    }
    let own_settings = Settings::load(&job.settings)?;
    let state_path = State::path(&job.settings);
    let state = State::load(&state_path)?;

    let unpack_folder = job.unpack_folder();
    let mut found = pack::search(
        &Search {
            bsp: &job.bsp,
            map_name: &map_name,
            game_dir: &job.game_dir,
            options: &job.options.content,
            unpack_folder: &unpack_folder,
            destination: Destination::Addons,
        },
        host,
        cancelled,
    )?;
    found.note_counts(host);

    let (settings, mut sorted) = match own_settings {
        Some(settings) => {
            let sorted = sort(job, &found, &settings)?;
            (settings, sorted)
        }
        None => {
            let plain = Settings::suggested(&map_name, &[]);
            let sorted = sort(job, &found, &plain)?;
            let settings = Settings::suggested(&map_name, &model_sizes(&sorted.files, &sorted.needs));
            if dry_run {
                host.note(
                    Note::Info,
                    &format!(
                        "The map has no add-on settings yet. A run that is not dry writes them to {}",
                        job.settings.display()
                    ),
                );
            } else {
                settings.save(&job.settings)?;
                host.note(
                    Note::Info,
                    &format!("Add-on settings for this map saved as {}", job.settings.display()),
                );
            }
            (settings, sorted)
        }
    };
    if settings.size_limit_mb > ADVISED_LIMIT_MB {
        host.note(
            Note::Warning,
            &format!(
                "The size limit of {} MB is above {ADVISED_LIMIT_MB} MB, about as much as players can download at once",
                settings.size_limit_mb
            ),
        );
    }

    let rules = rules_of(&settings, &job.options.content);
    let same_rules = state.rules == rules;
    let forgotten = State::default();
    let remembered = if job.options.regroup { &forgotten } else { &state };
    let mut addons = divide(
        &map_name,
        &sorted.files,
        &sorted.needs,
        &settings,
        remembered,
        same_rules,
    );
    if same_rules && !job.options.regroup {
        let known: HashSet<String> = found.entries.iter().map(|entry| normalize(&entry.internal)).collect();
        for addon in &mut addons {
            let Some(record) = state.addons.get(&addon.name) else {
                continue;
            };
            let is_gone = |path: &str| !known.contains(path) && !found.held.contains(path);
            for file in unused_to_keep(record, addon, &sorted.files, is_gone)? {
                addon.files.push(sorted.files.len());
                sorted.files.push(file);
            }
        }
    }

    fs::create_dir_all(&job.output)
        .map_err(|error| format!("Could not create {}: {}", job.output.display(), plain_io_error(&error)))?;
    let files = &sorted.files;
    let mut next = State {
        rules,
        addons: BTreeMap::new(),
    };
    let mut reports = Vec::new();
    for addon in &addons {
        if cancelled() {
            return Err("cancelled".to_owned());
        }
        let before = state.addons.get(&addon.name);
        let (record, status) = bring_up_to_date(job, addon, files, &settings, before, cancelled)?;
        let needs_upload = match status {
            Status::Unchanged => record.needs_upload(),
            _ => true,
        };
        if record.size > settings.limit() {
            host.note(
                Note::Warning,
                &format!(
                    "{}.gma is larger than the limit of {} MB, because a single file in it is",
                    addon.name, settings.size_limit_mb
                ),
            );
        }
        let verb = if dry_run { "would be" } else { "is" };
        host.note(
            Note::Info,
            &format!(
                "{}.gma {verb} {}: {}, {:.1} MB",
                addon.name,
                status.label(),
                file_count(addon.files.len()),
                record.size as f64 / 1e6
            ),
        );
        reports.push(AddonReport {
            name: addon.name.clone(),
            group: addon.group.clone(),
            files: addon.files.iter().map(|&file| files[file].clone()).collect(),
            size: record.size,
            status,
            needs_upload,
            workshop_id: settings
                .workshop_ids
                .get(&addon.name)
                .cloned()
                .filter(|id| !id.trim().is_empty()),
        });
        next.addons.insert(addon.name.clone(), record);
    }
    let gone: Vec<String> = state
        .addons
        .keys()
        .filter(|name| !next.addons.contains_key(*name))
        .cloned()
        .collect();
    for name in &gone {
        host.note(
            Note::Warning,
            &format!("{name}.gma holds nothing the map still needs. Mallet leaves the file where it is"),
        );
    }

    let in_map = files_in_map(&map_name, &mut found);
    let of_games = in_map
        .iter()
        .filter(|(_, kind)| *kind == Some(OriginKind::OtherGame))
        .count();
    if of_games > 0 {
        host.note(
            Note::Warning,
            &format!(
                "{} of other games lie in the map itself. The report lists them, as it is up to you whether they may be \
                 shipped",
                file_count(of_games)
            ),
        );
    }
    let homeless = sorted.refused.len() + sorted.replacing.len();
    if homeless > 0 {
        host.note(
            Note::Warning,
            &format!(
                "{} belong into the map and are not there. Put a Pack content step with \"Only what add-ons cannot hold\" \
                 before this one. The report lists them",
                file_count(homeless)
            ),
        );
    }
    let report = Report {
        map: &map_name,
        dry_run,
        settings: &settings,
        settings_file: &job.settings,
        output: &job.output,
        addons: &reports,
        gone: &gone,
        sources: sorted.sources.into_values().collect(),
        refused: &sorted.refused,
        replacing: &sorted.replacing,
        left_out: &sorted.left_out,
        empty: &sorted.empty,
        missing: &found.missing,
        in_map: &in_map,
    };
    let report_file = report.write()?;
    if job.options.content.detailed_report {
        pack::note_every_file(&found.entries, host);
    }
    if !found.missing.is_empty() {
        host.note(
            Note::Warning,
            &format!(
                "{} could not be found. The report lists what is missing",
                file_count(found.missing.len())
            ),
        );
    }
    if !dry_run {
        next.save(&state_path)?;
    }
    let _ = fs::remove_dir_all(&unpack_folder);
    host.note(Note::Info, &format!("Report saved as {}", report_file.display()));

    let written = reports.iter().filter(|addon| addon.status != Status::Unchanged).count();
    let to_upload = reports.iter().filter(|addon| addon.needs_upload).count();
    let total = reports.iter().map(|addon| addon.size).sum::<u64>() as f64 / 1e6;
    Ok(Some(format!(
        "{} add-ons, {total:.1} MB: {written} new or changed, {to_upload} to upload",
        reports.len()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::pack::bsp::tests::map_bytes;
    use crate::compile::CommandLine;

    #[derive(Default)]
    struct Recorder(Vec<(Note, String)>);

    impl Host for Recorder {
        fn note(&mut self, kind: Note, text: &str) {
            self.0.push((kind, text.to_owned()));
        }

        fn run(&mut self, _: &CommandLine, _: &[(&str, &Path)], _: bool) -> Result<(), String> {
            panic!("the add-ons step runs no program");
        }
    }

    fn write(path: &Path, data: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn changed(job: &AddonJob) -> Vec<String> {
        let before = State::load(&State::path(&job.settings)).unwrap();
        run(job, &mut Recorder::default(), &|| false).unwrap();
        let after = State::load(&State::path(&job.settings)).unwrap();
        after
            .addons
            .into_iter()
            .filter(|(name, addon)| before.addons.get(name).map(|old| &old.fingerprint) != Some(&addon.fingerprint))
            .map(|(name, _)| name)
            .collect()
    }

    #[test]
    fn files_go_where_they_can_be_shipped_from() {
        let from = |kind: OriginKind| Origin {
            name: "source".to_owned(),
            kind,
            folder: String::new(),
        };
        let (own, game) = (from(OriginKind::Addon), from(OriginKind::OtherGame));
        let mut settings = Settings::suggested("town", &[]);
        let place = |path: &str, replaces: bool, origin: &Origin, settings: &Settings| {
            place_of(path, replaces, origin, settings)
        };
        let (soundscape, model) = ("scripts/soundscapes_town.txt", "Models/props/crate.mdl");
        assert_eq!(place(soundscape, false, &own, &settings), Place::Map);
        assert_eq!(place(model, true, &own, &settings), Place::Map);
        assert_eq!(place(model, false, &own, &settings), Place::Addon { separate: false });
        assert_eq!(place(model, false, &game, &settings), Place::Addon { separate: true });
        assert_eq!(place(model, true, &game, &settings), Place::LeftOut);
        assert_eq!(place("models/props/crate.sw.vtx", true, &own, &settings), Place::Unused);
        settings.groups[0].always.push("models/props/*".to_owned());
        assert_eq!(place(model, true, &own, &settings), Place::Addon { separate: false });
        settings.sources.insert("Source".to_owned(), Treatment::LeaveOut);
        assert_eq!(place(model, false, &own, &settings), Place::LeftOut);
        settings.sources.insert("Source".to_owned(), Treatment::Include);
        assert_eq!(place(soundscape, false, &game, &settings), Place::Map);
    }

    #[test]
    fn only_add_ons_that_changed_are_new_and_soundscapes_are_reported() {
        let root = std::env::temp_dir().join(format!("mallet_addons_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let game = root.join("garrysmod");
        let content = game.join("addons/content");
        write(
            &game.join("gameinfo.txt"),
            "\"GameInfo\" { FileSystem { SearchPaths { game garrysmod/addons/* mod |gameinfo_path|. } } }",
        );
        for name in ["wall", "floor"] {
            write(
                &content.join(format!("materials/custom/{name}.vmt")),
                format!("LightmappedGeneric {{ $basetexture custom/{name} $bumpmap custom/lost }}"),
            );
            write(&content.join(format!("materials/custom/{name}.vtf")), name);
        }
        write(&content.join("sound/custom/hum.wav"), "wav");
        write(
            &content.join("scripts/soundscapes_town.txt"),
            "\"wave\" \"custom/hum.wav\"",
        );
        let bsp = root.join("town.bsp");
        let entities = "{\n\"classname\" \"worldspawn\"\n}\n\0";
        write(&bsp, map_bytes(entities, &["CUSTOM/WALL", "custom/floor"], &[], &[]));

        let job = AddonJob {
            bsp: bsp.clone(),
            game_dir: game,
            settings: root.join("town.addons.json"),
            output: root.join("town_addons"),
            partial_map: false,
            options: AddonOptions::parse(&["-output".to_owned(), "-verbose".to_owned()]).unwrap(),
        };
        let dry = AddonJob {
            partial_map: true,
            ..job.clone()
        };
        run(&dry, &mut Recorder::default(), &|| false).unwrap();
        assert!(!job.settings.exists() && !job.output.join("town_map.gma").exists());

        assert_eq!(changed(&job), ["town_map", "town_materials", "town_sounds"]);
        let report = fs::read_to_string(job.output.join("town_report.md")).unwrap();
        assert!(
            report.contains("| `scripts/soundscapes_town.txt` | content |"),
            "{report}"
        );
        assert!(
            report.contains("| `materials/custom/lost.vtf` | `materials/"),
            "{report}"
        );
        let lua = fs::read_to_string(job.output.join("town_workshop.lua")).unwrap();
        assert_eq!(lua.matches("resource.AddWorkshop(\"WORKSHOP_ID\")").count(), 3, "{lua}");
        assert!(changed(&job).is_empty());

        write(&content.join("sound/custom/hum.wav"), "new");
        assert_eq!(changed(&job), ["town_sounds"]);

        let state_path = State::path(&job.settings);
        let mut state = State::load(&state_path).unwrap();
        assert_eq!(state.to_upload().len(), 3);
        for name in state.to_upload() {
            state.mark_uploaded(&name);
        }
        state.save(&state_path).unwrap();
        write(&bsp, map_bytes(entities, &["custom/wall"], &[], &[]));
        assert_eq!(changed(&job), ["town_map"]);
        let state = State::load(&state_path).unwrap();
        assert_eq!(state.to_upload(), ["town_map"]);
        assert!(state.addons["town_materials"]
            .files
            .contains_key("materials/custom/floor.vtf"));

        write(&content.join("materials/custom/wall.vtf"), "brick");
        assert_eq!(changed(&job), ["town_materials"]);
        let state = State::load(&state_path).unwrap();
        assert!(!state.addons["town_materials"]
            .files
            .contains_key("materials/custom/floor.vtf"));
        fs::remove_dir_all(&root).unwrap();
    }
}
