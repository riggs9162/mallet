//! Packs the content a compiled map uses into the map itself, the way CompilePal's pack
//! step does, so the map can be given to players without the addons its content is from.
//!
//! The step reads the map for everything it refers to: the materials on its brushes, its
//! props, what its entities name, and the files that go with it by name. It follows each
//! file to what that file refers to in turn, looks every file up in the game's loose
//! content folders, and hands the list to BSPZip. A file that lies only in the archive of
//! a mounted game is unpacked from there first; a file the game ships in an archive of its
//! own is left out, as every player has it.

mod assets;
mod bsp;
mod entities;
mod map;
mod pak;
mod sources;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use mallet_content::plain_io_error;
use mallet_content::vpk::VpkArchive;

use self::bsp::{Bsp, BspError};
use self::map::MapContent;
use self::pak::{files_below, Category, Excludes, PakList};
use self::sources::{clean, comparable, SourceOptions, Sources};
use super::CommandLine;

/// The options of a pack step that are a switch.
const SWITCHES: [&str; 5] = ["-verbose", "-dryrun", "-detailedreport", "-noswvtx", "-nomountedvpk"];
/// The options of a pack step that take one or more paths.
const LISTS: [&str; 7] = [
    "-include",
    "-includedir",
    "-includefilelist",
    "-exclude",
    "-excludedir",
    "-excludevpk",
    "-sourcedirectory",
];

/// How a pack step is set up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackOptions {
    /// Lists more of what happens: the content folders, the archives and BSPZip's output.
    pub verbose: bool,
    /// Writes the file list without changing the map.
    pub dry_run: bool,
    /// Lists every packed file by kind.
    pub detailed_report: bool,
    /// Leaves out `.sw.vtx` files, which no current game reads.
    pub skip_software_vtx: bool,
    /// Takes nothing from the archives of mounted games.
    pub skip_mounted_archives: bool,
    /// Files to pack whether or not the map refers to them.
    pub include_files: Vec<String>,
    /// Folders whose files are all packed.
    pub include_folders: Vec<String>,
    /// File lists in BSPZip's form whose files are all packed.
    pub include_lists: Vec<String>,
    /// Files that are never packed.
    pub exclude_files: Vec<String>,
    /// Folders nothing is packed from.
    pub exclude_folders: Vec<String>,
    /// Archives whose files are never packed.
    pub exclude_archives: Vec<String>,
    /// More folders to look for content in.
    pub source_folders: Vec<String>,
}

impl PackOptions {
    /// Reads options from arguments such as `-noswvtx -include a.txt "b c.txt"`. A path
    /// belongs to the option before it.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut list: Option<&str> = None;
        for arg in args {
            let lower = arg.to_ascii_lowercase();
            if let Some(switch) = SWITCHES.iter().find(|switch| **switch == lower) {
                list = None;
                match *switch {
                    "-verbose" => options.verbose = true,
                    "-dryrun" => options.dry_run = true,
                    "-detailedreport" => options.detailed_report = true,
                    "-noswvtx" => options.skip_software_vtx = true,
                    _ => options.skip_mounted_archives = true,
                }
            } else if let Some(option) = LISTS.iter().find(|option| **option == lower) {
                list = Some(option);
            } else {
                let values = match list {
                    Some("-include") => &mut options.include_files,
                    Some("-includedir") => &mut options.include_folders,
                    Some("-includefilelist") => &mut options.include_lists,
                    Some("-exclude") => &mut options.exclude_files,
                    Some("-excludedir") => &mut options.exclude_folders,
                    Some("-excludevpk") => &mut options.exclude_archives,
                    Some(_) => &mut options.source_folders,
                    None => return Err(format!("The pack step does not understand \"{arg}\".")),
                };
                values.push(arg.clone());
            }
        }
        Ok(options)
    }
}

/// A pack step ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackJob {
    pub bspzip: PathBuf,
    pub bsp: PathBuf,
    pub game_dir: PathBuf,
    pub options: PackOptions,
}

impl PackJob {
    fn map_name(&self) -> String {
        self.bsp
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// The folder the step works in: its file list and what it unpacks from mounted games.
    pub fn work_folder(&self) -> PathBuf {
        std::env::temp_dir().join("mallet_pack").join(self.map_name())
    }

    /// The file list handed to BSPZip.
    pub fn list_file(&self) -> PathBuf {
        self.work_folder().join("files.txt")
    }

    /// A BSPZip command, run from the tool's own folder: BSPZIP++ loads its file system
    /// library from the folder it is started in.
    fn bspzip(&self, args: Vec<String>) -> CommandLine {
        CommandLine {
            program: self.bspzip.clone(),
            args,
            working_dir: self.bspzip.parent().map(Path::to_owned).unwrap_or_default(),
        }
    }

    /// The BSPZip command that adds the listed files to the map.
    pub fn command(&self) -> CommandLine {
        let bsp = self.bsp.display().to_string();
        self.bspzip(vec![
            "-addlist".to_owned(),
            bsp.clone(),
            self.list_file().display().to_string(),
            bsp,
        ])
    }

    /// What the step will do, as one line.
    pub fn display(&self) -> String {
        if self.options.dry_run {
            format!("write \"{}\" (dry run, the map is not changed)", self.list_file().display())
        } else {
            self.command().display()
        }
    }
}

/// How a message from the pack step reads in the compile log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    Info,
    Warning,
}

/// What the pack step needs from whoever runs it.
pub trait Host {
    fn note(&mut self, kind: Note, text: &str);

    /// Runs a program and waits for it, with these environment variables set. Its output
    /// is listed when `show_output` is set.
    fn run(&mut self, command: &CommandLine, environment: &[(&str, &Path)], show_output: bool) -> Result<(), String>;
}

/// The game paths of every file in an archive, lower case with forward slashes.
fn archive_paths(archive: &str) -> Result<Vec<String>, String> {
    let path = Path::new(archive);
    let lower = archive.to_ascii_lowercase();
    let index = if lower.ends_with("_dir.vpk") || !lower.ends_with(".vpk") {
        path.to_owned()
    } else {
        let directory = PathBuf::from(format!("{}_dir.vpk", &archive[..archive.len() - 4]));
        if directory.is_file() {
            directory
        } else {
            path.to_owned()
        }
    };
    let archive = VpkArchive::open(&index).map_err(|error| error.to_string())?;
    Ok(archive.paths_matching("", "").collect())
}

/// The materials the files already packed into the map refer to, read from a copy of
/// those files that BSPZip unpacks into `folder`.
fn packed_material_references(job: &PackJob, folder: &Path, host: &mut dyn Host) -> Result<Vec<String>, String> {
    let command = job.bspzip(vec![
        "-extractfiles".to_owned(),
        job.bsp.display().to_string(),
        folder.display().to_string(),
    ]);
    let _ = fs::remove_dir_all(folder);
    fs::create_dir_all(folder)
        .map_err(|error| format!("Could not create {}: {}", folder.display(), plain_io_error(&error)))?;
    let ran = host.run(&command, &[("VPROJECT", &job.game_dir)], job.options.verbose);
    let mut materials = Vec::new();
    for file in files_below(folder) {
        if file.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("vmt")) {
            let text = String::from_utf8_lossy(&fs::read(&file).unwrap_or_default()).into_owned();
            materials.extend(assets::material_materials(&text).unwrap_or_default());
        }
    }
    let _ = fs::remove_dir_all(folder);
    ran.map(|()| materials)
}

fn existing(paths: &[String], what: &str, is_there: fn(&Path) -> bool, host: &mut dyn Host) -> Vec<String> {
    let mut found = Vec::new();
    for path in paths {
        if is_there(Path::new(path)) {
            found.push(path.clone());
        } else {
            host.note(Note::Warning, &format!("Could not find the {what} {path}"));
        }
    }
    found
}

/// Runs a pack step, stopping early once `cancelled` says so. Gives the line that sums up
/// what was packed.
pub fn run(job: &PackJob, host: &mut dyn Host, cancelled: &dyn Fn() -> bool) -> Result<Option<String>, String> {
    let options = &job.options;
    if !job.bsp.is_file() {
        return Err(format!("{} does not exist; did VBSP run?", job.bsp.display()));
    }
    let map_name = job.map_name();
    let work_folder = job.work_folder();

    let mut excludes = Excludes {
        files: existing(&options.exclude_files, "file", Path::is_file, host)
            .iter()
            .map(|file| comparable(&clean(Path::new(file))))
            .collect(),
        folders: existing(&options.exclude_folders, "folder", Path::is_dir, host)
            .iter()
            .map(|folder| comparable(&clean(Path::new(folder))))
            .collect(),
        game_paths: HashSet::new(),
    };
    for archive in &options.exclude_archives {
        match archive_paths(archive) {
            Ok(paths) => excludes.game_paths.extend(paths),
            Err(error) => host.note(Note::Warning, &format!("Could not read the archive {archive}: {error}")),
        }
    }
    let mut include_files: Vec<PathBuf> = existing(&options.include_files, "file", Path::is_file, host)
        .iter()
        .map(PathBuf::from)
        .collect();
    for folder in existing(&options.include_folders, "folder", Path::is_dir, host) {
        include_files.extend(files_below(Path::new(&folder)));
    }

    host.note(Note::Info, "Finding the game's content...");
    let source_options = SourceOptions {
        extra_folders: options.source_folders.clone(),
        excluded_folders: excludes.folders.clone(),
        mounted_archives: !options.skip_mounted_archives,
    };
    let mut sources = Sources::find(&job.game_dir, &source_options, &work_folder.join("mounted"));
    for warning in sources.warnings.drain(..) {
        host.note(Note::Warning, &warning);
    }
    if options.verbose {
        host.note(Note::Info, "Content folders:");
        for folder in sources.folders() {
            host.note(Note::Info, folder);
        }
    }
    if !sources.archives().is_empty() {
        host.note(
            Note::Info,
            &format!("Found {} archives in mounted games", sources.archives().len()),
        );
        if options.verbose {
            for archive in sources.archives() {
                host.note(Note::Info, &archive.display().to_string());
            }
        }
    }

    host.note(Note::Info, "Reading the map...");
    let bsp = match Bsp::read(&job.bsp) {
        Ok(bsp) => bsp,
        Err(BspError::Compressed) => {
            return Err(
                "Files cannot be added to this map, because it is already compressed. In the compile preset, move Pack \
                 content above Repack, then compile again."
                    .to_owned(),
            )
        }
        Err(BspError::Io(error)) => {
            return Err(format!("Could not read {}: {}", job.bsp.display(), plain_io_error(&error)))
        }
    };
    let mut content = MapContent::gather(&bsp, &map_name, &mut sources);
    if cancelled() {
        return Err("cancelled".to_owned());
    }
    content
        .materials
        .extend(packed_material_references(job, &work_folder.join("packed"), host)?);

    host.note(Note::Info, "Finding the map's files...");
    let mut list = PakList::new(&mut sources, &excludes, options.skip_software_vtx, cancelled);
    list.add_map(&content);
    for file in &include_files {
        if !list.add_file(file) {
            list.warnings.push(format!(
                "{} is not in a content folder of the game, so it has no path to pack it under",
                file.display()
            ));
        }
    }
    for file_list in &options.include_lists {
        let Ok(text) = fs::read(file_list) else {
            list.warnings.push(format!("Could not find the file list {file_list}"));
            continue;
        };
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<&str> = text.lines().collect();
        for pair in lines.chunks(2) {
            let [internal, external] = pair else {
                list.warnings
                    .push(format!("The last line of {file_list} has no file to go with it"));
                continue;
            };
            if !list.add(internal, Some(external), Category::Misc) {
                list.warnings.push(format!("Could not pack {external}"));
            }
        }
    }
    let entries = list.entries().to_vec();
    let list_text = list.list_text();
    let counts = list.counts;
    let warnings = std::mem::take(&mut list.warnings);
    drop(list);
    for warning in warnings.iter().chain(&sources.warnings) {
        host.note(Note::Warning, warning);
    }
    if cancelled() {
        return Err("cancelled".to_owned());
    }

    let list_file = job.list_file();
    fs::create_dir_all(&work_folder)
        .map_err(|error| format!("Could not create {}: {}", work_folder.display(), plain_io_error(&error)))?;
    fs::write(&list_file, list_text)
        .map_err(|error| format!("Could not write {}: {}", list_file.display(), plain_io_error(&error)))?;
    if options.dry_run {
        host.note(Note::Info, &format!("File list saved as {}", list_file.display()));
    } else if !entries.is_empty() {
        host.run(&job.command(), &[("VPROJECT", &job.game_dir)], options.verbose)?;
    }

    let mut found = vec![
        format!("{} materials", counts.materials),
        format!("{} models", counts.models),
        format!("{} particle files", counts.particles),
        format!("{} sounds", counts.sounds),
    ];
    for (count, what) in [
        (counts.scripts, "scripts"),
        (counts.vehicle_scripts, "vehicle scripts"),
        (counts.effect_scripts, "effect scripts"),
        (counts.res_files, "res files"),
    ] {
        if count > 0 {
            found.push(format!("{count} {what}"));
        }
    }
    host.note(Note::Info, &format!("Found {}", found.join(", ")));
    if sources.extracted() > 0 {
        host.note(
            Note::Info,
            &format!("{} files were unpacked from the archives of mounted games", sources.extracted()),
        );
    }
    if sources.identical() > 0 {
        host.note(
            Note::Info,
            &format!(
                "{} loose files are the same as the game's own and were left out",
                sources.identical()
            ),
        );
    }
    let extras: Vec<&str> = [
        (content.nav.is_some(), "nav mesh"),
        (content.soundscape.is_some(), "soundscapes"),
        (content.sound_script.is_some(), "level sounds"),
        (content.detail.is_some(), "detail file"),
        (content.particle_manifest.is_some(), "particle manifest"),
        (content.radar_text.is_some(), "radar files"),
        (content.loading_text.is_some(), "loading screen text"),
        (content.loading_image.is_some(), "loading screen image"),
        (content.kv.is_some(), "KV file"),
    ]
    .into_iter()
    .filter_map(|(found, what)| found.then_some(what))
    .collect();
    if !extras.is_empty() {
        host.note(Note::Info, &format!("Files that go with the map: {}", extras.join(", ")));
    }
    if options.detailed_report {
        for category in Category::ALL {
            let mut files: Vec<String> = entries
                .iter()
                .filter(|entry| entry.category == category)
                .map(|entry| entry.external.replace('\\', "/"))
                .collect();
            if files.is_empty() {
                continue;
            }
            files.sort();
            host.note(Note::Info, &format!("{}:", category.label()));
            for file in files {
                host.note(Note::Info, &file);
            }
        }
    }
    let megabytes = entries
        .iter()
        .filter_map(|entry| fs::metadata(&entry.external).ok())
        .map(|metadata| metadata.len())
        .sum::<u64>() as f64
        / 1e6;
    let verb = if options.dry_run { "Listed" } else { "Packed" };
    Ok(Some(format!("{verb} {} files, {megabytes:.1} MB", entries.len())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records what a pack step says and runs, without running anything.
    #[derive(Default)]
    struct Recorder {
        notes: Vec<(Note, String)>,
        commands: Vec<CommandLine>,
    }

    impl Host for Recorder {
        fn note(&mut self, kind: Note, text: &str) {
            self.notes.push((kind, text.to_owned()));
        }

        fn run(&mut self, command: &CommandLine, environment: &[(&str, &Path)], _: bool) -> Result<(), String> {
            assert_eq!(environment[0].0, "VPROJECT");
            self.commands.push(command.clone());
            Ok(())
        }
    }

    fn write(path: &Path, data: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    /// Writes a VPK archive holding `files`, given as (folder, name, ending, data).
    fn write_archive(path: &Path, files: &[(&str, &str, &str, &[u8])]) {
        let mut tree = Vec::new();
        for (folder, name, ending, data) in files {
            for part in [ending, folder, name] {
                tree.extend(part.bytes());
                tree.push(0);
            }
            tree.extend(0u32.to_le_bytes());
            tree.extend((data.len() as u16).to_le_bytes());
            tree.extend(0x7fffu16.to_le_bytes());
            tree.extend(0u32.to_le_bytes());
            tree.extend(0u32.to_le_bytes());
            tree.extend(0xffffu16.to_le_bytes());
            tree.extend(*data);
            tree.extend([0, 0]);
        }
        tree.push(0);
        let mut archive = 0x55aa_1234u32.to_le_bytes().to_vec();
        archive.extend(1u32.to_le_bytes());
        archive.extend((tree.len() as u32).to_le_bytes());
        archive.extend(tree);
        write(path, archive);
    }

    fn listed(job: &PackJob) -> Vec<(String, String)> {
        let text = fs::read_to_string(job.list_file()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        lines
            .chunks(2)
            .map(|pair| (pair[0].to_owned(), pair[1].replace('\\', "/")))
            .collect()
    }

    #[test]
    fn packs_loose_and_mounted_content_but_not_what_the_game_ships() {
        let name = format!("mallet_pack_test_{}", std::process::id());
        let root = std::env::temp_dir().join(&name);
        let _ = fs::remove_dir_all(&root);
        let game = root.join("garrysmod");
        let mount = root.join("mounts").join("hl2");
        write(
            &game.join("gameinfo.txt"),
            "\"GameInfo\"\n{\n\tFileSystem\n\t{\n\t\tSearchPaths\n\t\t{\n\t\t\tgame+mod garrysmod/addons/*\n\t\t\tgame |all_source_engine_paths|sourceengine/hl2_misc.vpk\n\t\t\tmod |gameinfo_path|.\n\t\t\tgame |all_source_engine_paths|sourceengine\n\t\t}\n\t}\n}\n",
        );
        write(
            &game.join("cfg").join("mount.cfg"),
            format!("\"mountcfg\"\n{{\n\t\"hl2\" \"{}\"\n}}\n", mount.display().to_string().replace('\\', "/")),
        );
        let addon = game.join("addons").join("content");
        write(
            &addon.join("materials/custom/wall.vmt"),
            "LightmappedGeneric\n{\n\t$basetexture custom/wall\n\t$bumpmap shared/normal\n\t$detail stock/tex\n\t$envmapmask stock/changed\n}\n",
        );
        write(&addon.join("materials/custom/wall.vtf"), b"vtf");
        write(
            &game.join("addons/skipped/materials/custom/other.vmt"),
            "UnlitGeneric { }",
        );
        write(&game.join("maps").join(format!("{name}.nav")), b"nav");
        write(&mount.join("sound/amb/a.wav"), b"wav");
        write(&mount.join("materials/stock/tex.vtf"), b"stock");
        write(&mount.join("materials/stock/changed.vtf"), b"mine!");
        write_archive(
            &mount.join("hl2_pak_dir.vpk"),
            &[
                ("materials/shared", "normal", "vtf", b"normal"),
                ("materials/stock", "tex", "vtf", b"stock"),
            ],
        );
        write_archive(
            &root.join("sourceengine").join("hl2_misc_dir.vpk"),
            &[
                ("materials/stock", "changed", "vtf", b"stock"),
                ("materials/stock", "tex", "vtf", b"stock"),
            ],
        );
        let entities = concat!(
            "{\n\"classname\" \"worldspawn\"\n}\n",
            "{\n\"classname\" \"ambient_generic\"\n\"message\" \"amb/a.wav\"\n}\n",
            "{\n\"classname\" \"info_overlay\"\n\"material\" \"custom/other\"\n}\n\0",
        );
        let bsp = root.join(format!("{name}.bsp"));
        write(
            &bsp,
            bsp::tests::map_bytes(entities, &["CUSTOM/WALL"], &[("models/missing.mdl", 0)], &[]),
        );

        let mut job = PackJob {
            bspzip: PathBuf::from("bspzip"),
            bsp,
            game_dir: game.clone(),
            options: PackOptions {
                exclude_folders: vec![game.join("addons/skipped").display().to_string()],
                ..PackOptions::default()
            },
        };
        let mut host = Recorder::default();
        let summary = run(&job, &mut host, &|| false).unwrap().unwrap();
        assert!(summary.starts_with("Packed 6 files"), "{summary}");
        let mut internal: Vec<String> = listed(&job).into_iter().map(|(internal, _)| internal).collect();
        internal.sort();
        assert_eq!(
            internal,
            [
                format!("maps/{name}.nav"),
                "materials/CUSTOM/WALL.vmt".to_owned(),
                "materials/custom/wall.vtf".to_owned(),
                "materials/shared/normal.vtf".to_owned(),
                "materials/stock/changed.vtf".to_owned(),
                "sound/amb/a.wav".to_owned(),
            ]
        );
        let files = listed(&job);
        let unpacked = &files.iter().find(|(internal, _)| internal.ends_with("normal.vtf")).unwrap().1;
        assert!(unpacked.contains("mallet_pack"), "{unpacked}");
        assert_eq!(fs::read(unpacked).unwrap(), b"normal");
        assert_eq!(host.commands.len(), 2);
        assert_eq!(host.commands[0].args[0], "-extractfiles");
        assert_eq!(host.commands[1], job.command());
        assert!(host.notes.iter().all(|(kind, _)| *kind == Note::Info), "{:?}", host.notes);
        assert!(
            host.notes.iter().any(|(_, text)| text.starts_with("1 loose files are the same")),
            "{:?}",
            host.notes
        );

        job.options.skip_mounted_archives = true;
        job.options.dry_run = true;
        job.options.exclude_folders.clear();
        let mut host = Recorder::default();
        let summary = run(&job, &mut host, &|| false).unwrap().unwrap();
        assert!(summary.starts_with("Listed 6 files"), "{summary}");
        let internal: Vec<String> = listed(&job).into_iter().map(|(internal, _)| internal).collect();
        assert!(internal.contains(&"materials/custom/other.vmt".to_owned()));
        assert!(!internal.contains(&"materials/shared/normal.vtf".to_owned()));
        assert_eq!(host.commands.len(), 1);

        assert!(run(&job, &mut Recorder::default(), &|| true).is_err());
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(job.work_folder()).unwrap();
    }

    #[test]
    fn options_are_read_from_arguments() {
        let args: Vec<String> = ["-NoSwVtx", "-exclude", "a.vmt", "b c.vmt", "-dryrun", "-excludevpk", "x.vpk"]
            .map(str::to_owned)
            .to_vec();
        let options = PackOptions::parse(&args).unwrap();
        assert!(options.skip_software_vtx && options.dry_run && !options.verbose);
        assert_eq!(options.exclude_files, ["a.vmt", "b c.vmt"]);
        assert_eq!(options.exclude_archives, ["x.vpk"]);
        assert!(PackOptions::parse(&["-dryrun".to_owned(), "stray".to_owned()]).is_err());
    }
}
