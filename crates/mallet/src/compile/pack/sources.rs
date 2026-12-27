//! Where the pack step looks for content: the game's loose folders in search order, then
//! the archives of the games mounted into it.
//!
//! A file found loose is packed from where it lies, unless it is a copy of a file the game
//! ships in an archive of its own: every player has those already. A file found only in a
//! mounted game's archive is unpacked into a work folder first, again unless the game
//! ships it.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf, MAIN_SEPARATOR};

use mallet_content::filesystem::mounted_games;
use mallet_content::plain_io_error;
use mallet_content::vpk::{normalize, VpkArchive};
use mallet_kv::{Block, Item};

/// What kind of place content comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OriginKind {
    /// The game's own folder.
    Game,
    /// A folder the game's search paths name, such as one in `addons`.
    Addon,
    /// A folder of the user's own that `mount.cfg` mounts.
    Mount,
    /// Another game that `mount.cfg` mounts.
    OtherGame,
    /// A folder the step was told to look in.
    Folder,
}

/// A place content comes from: a content folder with the archives in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// The add-on's folder name or the name `mount.cfg` gives the folder.
    pub name: String,
    pub kind: OriginKind,
    pub folder: String,
}

/// A loose content folder. It remembers which of its directories exist, so asking the many
/// folders that cannot hold a file costs no disk access.
#[derive(Debug)]
struct Root {
    path: String,
    name: String,
    kind: OriginKind,
    directories: HashMap<String, bool>,
}

impl Root {
    fn has(&mut self, directory: &str) -> bool {
        if let Some(&known) = self.directories.get(directory) {
            return known;
        }
        let exists = Path::new(&self.path).join(directory).is_dir();
        self.directories.insert(directory.to_owned(), exists);
        exists
    }

    /// Whether the directory a file would lie in is there.
    fn has_directory_of(&mut self, relative: &str) -> bool {
        let directory = relative.rsplit_once('/').map_or("", |(directory, _)| directory);
        if directory.is_empty() {
            return true;
        }
        let top = directory.split('/').next().unwrap_or_default();
        self.has(top) && (top == directory || self.has(directory))
    }

    fn join(&self, relative: &str) -> String {
        format!("{}{MAIN_SEPARATOR}{relative}", self.path)
    }

    fn file(&mut self, relative: &str) -> Option<String> {
        if !self.has_directory_of(relative) {
            return None;
        }
        let file = self.join(relative);
        Path::new(&file).is_file().then_some(file)
    }
}

/// The archives the game itself ships, opened when the first file is looked for in them.
#[derive(Debug)]
struct Shipped {
    paths: Vec<PathBuf>,
    archives: Option<Vec<VpkArchive>>,
    /// Whether a loose file is a copy of the game's own, by the loose file's path.
    copies: HashMap<String, bool>,
}

/// The archives of mounted games, opened when the first file is looked for in them.
#[derive(Debug)]
struct Mounted {
    mounted_paths: Vec<PathBuf>,
    mounted: Option<Vec<VpkArchive>>,
    folder: PathBuf,
    lookups: HashMap<String, Option<String>>,
    /// The archive each unpacked file came from, by where the file was unpacked to.
    unpacked: HashMap<String, PathBuf>,
}

/// Everything the pack step may take content from.
#[derive(Debug)]
pub struct Sources {
    game_dir: PathBuf,
    roots: Vec<Root>,
    shipped: Shipped,
    mounted: Option<Mounted>,
    identical: usize,
    /// Problems met while looking for content, for the compile log.
    pub warnings: Vec<String>,
}

/// A path without `.` parts or separators at its end, with the platform's separators.
pub fn clean(path: &Path) -> String {
    let cleaned: PathBuf = path
        .components()
        .filter(|component| !matches!(component, Component::CurDir))
        .collect();
    cleaned.to_string_lossy().into_owned()
}

/// A path in the form paths are compared in: lower case with backslashes.
pub fn comparable(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

/// Whether `path` is `folder` or lies inside it, both in [`comparable`] form.
pub fn is_inside(path: &str, folder: &str) -> bool {
    let folder = folder.trim_end_matches('\\');
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// A game path without the characters no file name may have, and without slashes in front
/// or dots at its end.
fn sanitize(path: &str) -> String {
    let kept: String = path
        .chars()
        .filter(|character| !matches!(character, '"' | '<' | '>' | '|') && !character.is_control())
        .collect();
    kept.replace('\\', "/")
        .trim_start_matches('/')
        .trim_end_matches('.')
        .to_owned()
}

/// The values of the search paths in a game's `gameinfo.txt`, in file order.
fn search_paths(game_dir: &Path) -> Vec<String> {
    let Ok(text) = fs::read(game_dir.join("gameinfo.txt")) else {
        return Vec::new();
    };
    let Ok(items) = mallet_kv::parse(&String::from_utf8_lossy(&text)) else {
        return Vec::new();
    };
    let gameinfo = items.iter().find_map(|item| match item {
        Item::Block(block) if block.name.eq_ignore_ascii_case("GameInfo") => Some(block),
        _ => None,
    });
    gameinfo
        .and_then(|gameinfo| gameinfo.blocks_named("FileSystem").next())
        .and_then(|filesystem| filesystem.blocks_named("SearchPaths").next())
        .into_iter()
        .flat_map(Block::pairs)
        .map(|pair| pair.value.clone())
        .collect()
}

/// The folders directly in `folder`, sorted by name.
fn subfolders(folder: &Path) -> Vec<PathBuf> {
    let Ok(children) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = children
        .filter_map(Result::ok)
        .filter(|child| child.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|child| child.path())
        .collect();
    folders.sort();
    folders
}

/// Whether a mounted folder belongs to another game rather than being a folder of loose
/// content: it lies in a Steam library's games or mods, or it has a `gameinfo.txt` or
/// archives of its own. Folders inside the game's own install never do.
fn is_other_game(folder: &Path, game_dir: &Path) -> bool {
    let path = comparable(&clean(folder));
    let install = game_dir.parent().unwrap_or(game_dir);
    !is_inside(&path, &comparable(&clean(install)))
        && (path.contains("\\steamapps\\common\\")
            || path.contains("\\steamapps\\sourcemods\\")
            || folder.join("gameinfo.txt").is_file()
            || !archives_in(folder).is_empty())
}

/// The archives directly in `folder`, by their `_dir.vpk` files, sorted by name.
fn archives_in(folder: &Path) -> Vec<PathBuf> {
    let Ok(children) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut archives: Vec<PathBuf> = children
        .filter_map(Result::ok)
        .map(|child| child.path())
        .filter(|path| path.to_string_lossy().to_ascii_lowercase().ends_with("_dir.vpk"))
        .collect();
    archives.sort_by_key(|path| path.to_string_lossy().to_lowercase());
    archives
}

/// The loose folders a game's `gameinfo.txt` searches, in order. Search paths that name an
/// archive are left out, and so are those that start from the engine's other folders, as
/// what lies there ships with the game.
fn game_folders(game_dir: &Path) -> Vec<PathBuf> {
    let roots = engine_roots(game_dir);
    let root = roots[0].as_path();
    let mut folders = Vec::new();
    for value in search_paths(game_dir) {
        let own = value.contains("|gameinfo_path|");
        if (value.contains('|') && !own) || value.to_ascii_lowercase().contains(".vpk") {
            continue;
        }
        let relative = value.replace("|gameinfo_path|", "");
        let base = if own { game_dir } else { root };
        if let Some(parent) = relative.strip_suffix('*') {
            let parent = Path::new(parent.trim_end_matches(['/', '\\']));
            let parent = if parent.is_absolute() {
                parent.to_owned()
            } else {
                base.join(parent)
            };
            folders.extend(subfolders(&parent));
        } else if own {
            folders.push(game_dir.to_owned());
        } else if Path::new(&relative).is_absolute() {
            folders.push(PathBuf::from(relative));
        } else {
            let relative = relative.trim_end_matches(['/', '\\']);
            let found = roots
                .iter()
                .map(|root| root.join(relative))
                .find(|folder| folder.is_dir());
            folders.push(found.unwrap_or_else(|| root.join(relative)));
        }
    }
    folders
}

/// The folders the engine's own search paths of the game in `game_dir` start from: the
/// folder it sits in, then the install of the game a mod builds on.
fn engine_roots(game_dir: &Path) -> Vec<PathBuf> {
    mallet_content::steam::engine_roots(game_dir, &crate::config::default_steam_dirs())
}

/// The archives that ship with the game itself, whose files are never packed: those its
/// `gameinfo.txt` lists, those in the game folder, the `pak01_dir.vpk` of every folder
/// it searches, which the engines of the Alien Swarm branch mount on their own, and those
/// in the engine's `sourceengine` folder, where Garry's Mod keeps the Half-Life 2 and
/// Counter-Strike: Source content it comes with.
fn game_archives(game_dir: &Path) -> Vec<PathBuf> {
    let roots = engine_roots(game_dir);
    let mut archives = Vec::new();
    for value in search_paths(game_dir) {
        let Some(stem) = value.to_ascii_lowercase().strip_suffix(".vpk").map(str::len) else {
            continue;
        };
        archives.extend(
            roots
                .iter()
                .find_map(|root| archive_index(&value[..stem], game_dir, root)),
        );
    }
    archives.extend(archives_in(game_dir));
    for folder in game_folders(game_dir) {
        let archive = folder.join("pak01_dir.vpk");
        if archive.is_file() && !archives.contains(&archive) {
            archives.push(archive);
        }
    }
    archives.extend(archives_in(&roots[0].join("sourceengine")));
    archives
}

/// The `_dir.vpk` file of the archive a search path names, less its `.vpk`, taking `root`
/// as the engine's folder; `None` when it is not there.
fn archive_index(stem: &str, game_dir: &Path, root: &Path) -> Option<PathBuf> {
    let path = stem
        .replace("|all_source_engine_paths|", &format!("{}/", root.display()))
        .replace("|gameinfo_path|", &format!("{}/", game_dir.display()));
    if path.contains('|') {
        return None;
    }
    let path = if Path::new(&path).is_absolute() {
        PathBuf::from(path)
    } else {
        root.join(path)
    };
    let index = PathBuf::from(format!("{}_dir.vpk", path.display()));
    index.is_file().then_some(index)
}

/// The folders matching a pattern in which `*` and `?` stand for parts of a folder name
/// and `**` for any number of folders.
fn matching_folders(pattern: &str) -> Vec<PathBuf> {
    let pattern = pattern.replace('\\', "/");
    let mut parts = pattern.split('/').filter(|part| !part.is_empty()).peekable();
    let mut found = vec![if pattern.starts_with('/') {
        PathBuf::from("/")
    } else {
        PathBuf::new()
    }];
    while let Some(part) = parts.next() {
        let last = parts.peek().is_none();
        found = found
            .into_iter()
            .flat_map(|folder| match part {
                "**" => {
                    let mut all = vec![folder.clone()];
                    let mut pending = vec![folder];
                    while let Some(next) = pending.pop() {
                        let children = subfolders(&next);
                        all.extend(children.iter().cloned());
                        pending.extend(children);
                    }
                    all
                }
                part if part.contains(['*', '?']) => subfolders(&folder)
                    .into_iter()
                    .filter(|child| {
                        let name = child.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
                        wildcard_matches(part.to_lowercase().as_bytes(), name.as_bytes())
                    })
                    .collect(),
                part if folder.as_os_str().is_empty() => vec![PathBuf::from(format!("{part}/"))],
                part => vec![folder.join(part)],
            })
            .filter(|folder| !last || folder.is_dir())
            .collect();
    }
    found
}

/// Whether a name fits a pattern in which `*` stands for any characters and `?` for one.
pub fn wildcard_matches(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some(b'*'), _) => {
            wildcard_matches(&pattern[1..], name) || (!name.is_empty() && wildcard_matches(pattern, &name[1..]))
        }
        (Some(b'?'), Some(_)) => wildcard_matches(&pattern[1..], &name[1..]),
        (Some(a), Some(b)) if a == b => wildcard_matches(&pattern[1..], &name[1..]),
        _ => false,
    }
}

/// What [`Sources::find`] is asked to set up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceOptions {
    /// More folders to look in, after the game's own. May use `*`, `?` and `**`.
    pub extra_folders: Vec<String>,
    /// Folders no archive is taken from, in [`comparable`] form.
    pub excluded_folders: Vec<String>,
    /// Whether files are taken from the archives of mounted games.
    pub mounted_archives: bool,
}

impl Sources {
    /// Finds the content folders and archives of the game in `game_dir`. Files unpacked
    /// from mounted games go into `work_folder`, which is emptied first.
    pub fn find(game_dir: &Path, options: &SourceOptions, work_folder: &Path) -> Self {
        let mut warnings = Vec::new();
        let last_name = |folder: &Path| {
            let name = folder.file_name().unwrap_or(folder.as_os_str());
            name.to_string_lossy().into_owned()
        };
        let own_path = comparable(&clean(game_dir));
        let mut folders: Vec<(PathBuf, String, OriginKind)> = game_folders(game_dir)
            .into_iter()
            .map(|folder| {
                let is_own = comparable(&clean(&folder)) == own_path;
                let kind = if is_own { OriginKind::Game } else { OriginKind::Addon };
                let name = last_name(&folder);
                (folder, name, kind)
            })
            .collect();
        if folders.is_empty() {
            warnings.push(format!(
                "No search paths were found in {}",
                game_dir.join("gameinfo.txt").display()
            ));
        }
        let mut mounts = Vec::new();
        for (name, folder) in mounted_games(game_dir) {
            if folder.is_dir() {
                let other = is_other_game(&folder, game_dir);
                let kind = if other { OriginKind::OtherGame } else { OriginKind::Mount };
                folders.push((folder.clone(), name, kind));
                mounts.push(folder);
            } else {
                warnings.push(format!(
                    "The mounted folder {} ({name}) does not exist and is skipped",
                    folder.display()
                ));
            }
        }
        for pattern in &options.extra_folders {
            let matches = matching_folders(pattern);
            if matches.is_empty() {
                warnings.push(format!("No folder matches {pattern}"));
            }
            folders.extend(matches.into_iter().map(|folder| {
                let name = last_name(&folder);
                (folder, name, OriginKind::Folder)
            }));
        }
        let mut roots: Vec<Root> = Vec::new();
        for (folder, name, kind) in folders {
            let path = clean(&folder);
            if !roots.iter().any(|root| comparable(&root.path) == comparable(&path)) {
                roots.push(Root {
                    path,
                    name,
                    kind,
                    directories: HashMap::new(),
                });
            }
        }

        let _ = fs::remove_dir_all(work_folder);
        let game_paths = game_archives(game_dir);
        let mounted = options.mounted_archives.then(|| {
            let is_game = |path: &PathBuf| {
                game_paths
                    .iter()
                    .any(|game| comparable(&clean(game)) == comparable(&clean(path)))
            };
            let mut mounted_paths: Vec<PathBuf> = Vec::new();
            for archive in mounts.iter().flat_map(|folder| archives_in(folder)) {
                let path = comparable(&clean(&archive));
                let excluded = options.excluded_folders.iter().any(|folder| is_inside(&path, folder));
                if !excluded && !is_game(&archive) && !mounted_paths.contains(&archive) {
                    mounted_paths.push(archive);
                }
            }
            Mounted {
                mounted_paths,
                mounted: None,
                folder: work_folder.to_owned(),
                lookups: HashMap::new(),
                unpacked: HashMap::new(),
            }
        });
        Self {
            game_dir: game_dir.to_owned(),
            roots,
            shipped: Shipped {
                paths: game_paths,
                archives: None,
                copies: HashMap::new(),
            },
            mounted,
            identical: 0,
            warnings,
        }
    }

    pub fn game_dir(&self) -> &Path {
        &self.game_dir
    }

    /// The loose folders, in search order.
    pub fn folders(&self) -> impl Iterator<Item = &str> {
        self.roots.iter().map(|root| root.path.as_str())
    }

    /// The archives of mounted games that are searched, in order.
    pub fn archives(&self) -> &[PathBuf] {
        self.mounted.as_ref().map_or(&[], |mounted| &mounted.mounted_paths)
    }

    /// How many files were unpacked from mounted games so far.
    pub fn extracted(&self) -> usize {
        self.mounted.as_ref().map_or(0, |mounted| mounted.unpacked.len())
    }

    /// How many loose files were left out so far as copies of the game's own.
    pub fn identical(&self) -> usize {
        self.identical
    }

    /// Where a game file lies loose: in the first folder that has it.
    pub fn loose(&mut self, path: &str) -> Option<String> {
        let relative = sanitize(path);
        if relative.is_empty() {
            return None;
        }
        self.roots.iter_mut().find_map(|root| root.file(&relative))
    }

    /// Where a game file can be packed from: the first loose folder that has it, or else a
    /// copy unpacked from the first mounted game's archive that has it. A loose file that
    /// is the same, byte for byte, as the one the game ships is not packed.
    pub fn file(&mut self, path: &str) -> Option<String> {
        let relative = normalize(&sanitize(path));
        if relative.is_empty() {
            return None;
        }
        if let Some(file) = self.loose(path) {
            let copy = match self.shipped.copies.get(&file) {
                Some(&known) => known,
                None => {
                    let copy = self.shipped.is_copy(&relative, Path::new(&file), &mut self.warnings);
                    self.shipped.copies.insert(file.clone(), copy);
                    self.identical += usize::from(copy);
                    copy
                }
            };
            return (!copy).then_some(file);
        }
        let mounted = self.mounted.as_mut()?;
        if let Some(known) = mounted.lookups.get(&relative) {
            return known.clone();
        }
        let found = mounted.unpack(&relative, &mut self.shipped, &mut self.warnings);
        mounted.lookups.insert(relative, found.clone());
        found
    }

    /// Whether the game itself ships a file under this path, in an archive of its own.
    pub fn is_shipped(&mut self, path: &str) -> bool {
        self.shipped.contains(&normalize(path), &mut self.warnings)
    }

    /// Whether a game file is nowhere to be found: neither in a content folder or an
    /// archive, nor among what the game ships.
    pub fn is_missing(&mut self, path: &str) -> bool {
        let relative = normalize(&sanitize(path));
        !relative.is_empty()
            && self.loose(path).is_none()
            && self.file(path).is_none()
            && !self.shipped.contains(&relative, &mut self.warnings)
    }

    /// Where a file that [`Sources::file`] or [`Sources::loose`] gave comes from: the
    /// innermost content folder it lies in, or the folder of the archive it was unpacked
    /// from. A file from anywhere else counts as from the folder it lies in.
    pub fn origin(&self, file: &str) -> Origin {
        let archive = self.mounted.as_ref().and_then(|mounted| mounted.unpacked.get(file));
        let place = archive.map_or(Path::new(file), PathBuf::as_path);
        let path = comparable(&clean(place));
        let root = self
            .roots
            .iter()
            .filter(|root| is_inside(&path, &comparable(&root.path)))
            .max_by_key(|root| root.path.len());
        match root {
            Some(root) => Origin {
                name: root.name.clone(),
                kind: root.kind,
                folder: root.path.clone(),
            },
            None => {
                let folder = clean(place.parent().unwrap_or(place));
                Origin {
                    name: folder.clone(),
                    kind: OriginKind::Folder,
                    folder,
                }
            }
        }
    }

    /// The text files in every loose folder's `maps` folder that belong to the map `name`:
    /// `name.txt` and those named `name_*.txt`, as (file name, path on disk) pairs.
    pub fn map_texts(&mut self, name: &str) -> Vec<(String, String)> {
        let name = name.to_lowercase();
        let mut texts = Vec::new();
        for root in &mut self.roots {
            if !root.has("maps") {
                continue;
            }
            let Ok(files) = fs::read_dir(Path::new(&root.path).join("maps")) else {
                continue;
            };
            let mut names: Vec<String> = files
                .filter_map(Result::ok)
                .map(|file| file.file_name().to_string_lossy().into_owned())
                .filter(|file| {
                    let lower = file.to_lowercase();
                    let rest = lower.strip_prefix(&name).and_then(|rest| rest.strip_suffix(".txt"));
                    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('_'))
                })
                .collect();
            names.sort();
            texts.extend(names.into_iter().map(|file| {
                let path = root.join(&format!("maps/{file}"));
                (file, path)
            }));
        }
        texts
    }

    /// Every loose folder's copy of a game folder.
    pub fn directories(&mut self, path: &str) -> Vec<PathBuf> {
        let relative = sanitize(path);
        self.roots
            .iter()
            .map(|root| PathBuf::from(root.join(&relative)))
            .filter(|folder| folder.is_dir())
            .collect()
    }

    /// The game path of a file on disk: its path below the content folder it lies in, or
    /// below the game folder.
    pub fn game_path(&self, file: &Path) -> Option<String> {
        let full = comparable(&clean(file));
        let game = comparable(&clean(&self.game_dir));
        let inside = |folder: &str| {
            let folder = folder.trim_end_matches('\\');
            (is_inside(&full, folder) && full.len() > folder.len()).then_some(folder.len() + 1)
        };
        let start = self
            .roots
            .iter()
            .map(|root| comparable(&root.path))
            .filter(|root| *root != game)
            .find_map(|root| inside(&root))
            .or_else(|| inside(&game))?;
        let cleaned = clean(file);
        cleaned.get(start..).map(|relative| relative.replace('\\', "/"))
    }
}

fn open_archives(paths: &[PathBuf], warnings: &mut Vec<String>) -> Vec<VpkArchive> {
    let mut archives = Vec::new();
    for path in paths {
        match VpkArchive::open(path) {
            Ok(archive) => archives.push(archive),
            Err(error) => warnings.push(format!("Could not read the archive {}: {error}", path.display())),
        }
    }
    archives
}

impl Shipped {
    fn archives(&mut self, warnings: &mut Vec<String>) -> &[VpkArchive] {
        let paths = &self.paths;
        self.archives.get_or_insert_with(|| open_archives(paths, warnings))
    }

    fn contains(&mut self, path: &str, warnings: &mut Vec<String>) -> bool {
        self.archives(warnings).iter().any(|archive| archive.contains(path))
    }

    /// Whether the loose `file` has the same bytes as the game's own file at `path`. A file
    /// that cannot be read counts as different, so it is packed.
    fn is_copy(&mut self, path: &str, file: &Path, warnings: &mut Vec<String>) -> bool {
        let Some(archive) = self.archives(warnings).iter().find(|archive| archive.contains(path)) else {
            return false;
        };
        let same_size = fs::metadata(file).is_ok_and(|loose| Some(loose.len()) == archive.size(path));
        same_size
            && match (fs::read(file), archive.read(path)) {
                (Ok(loose), Ok(Some(shipped))) => loose == shipped,
                _ => false,
            }
    }
}

impl Mounted {
    /// Unpacks a file from the first mounted archive that has it, unless the game ships it.
    fn unpack(&mut self, path: &str, shipped: &mut Shipped, warnings: &mut Vec<String>) -> Option<String> {
        if self.mounted_paths.is_empty() || shipped.contains(path, warnings) {
            return None;
        }
        let mounted_paths = &self.mounted_paths;
        let mounted = self.mounted.get_or_insert_with(|| open_archives(mounted_paths, warnings));
        let archive = mounted.iter().find(|archive| archive.contains(path))?;
        let destination = self.folder.join(path);
        let written = archive
            .read(path)
            .map_err(|error| error.to_string())
            .and_then(|data| data.ok_or_else(|| "the file is not in the archive".to_owned()))
            .and_then(|data| {
                if let Some(folder) = destination.parent() {
                    fs::create_dir_all(folder).map_err(|error| plain_io_error(&error))?;
                }
                fs::write(&destination, data).map_err(|error| plain_io_error(&error))
            });
        match written {
            Ok(()) => {
                let unpacked = destination.to_string_lossy().into_owned();
                self.unpacked.insert(unpacked.clone(), archive.dir_path().to_owned());
                Some(unpacked)
            }
            Err(error) => {
                warnings.push(format!(
                    "Could not unpack {path} from {}: {error}",
                    archive.dir_path().display()
                ));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_paths_are_cleaned_for_lookup() {
        assert_eq!(sanitize("\\materials\\a\"b<c>.vmt"), "materials/abc.vmt");
        assert_eq!(sanitize("sound/a.wav.."), "sound/a.wav");
        assert_eq!(sanitize("/"), "");
    }

    #[test]
    fn folders_contain_only_what_is_below_them() {
        assert!(is_inside("c:\\a\\foo\\x.vmt", "c:\\a\\foo"));
        assert!(is_inside("c:\\a\\foo", "c:\\a\\foo\\"));
        assert!(!is_inside("c:\\a\\foo2\\x.vmt", "c:\\a\\foo"));
    }

    #[test]
    fn wildcards_match_folder_names() {
        assert!(wildcard_matches(b"content_*", b"content_hl2"));
        assert!(wildcard_matches(b"*", b""));
        assert!(wildcard_matches(b"a?c", b"abc"));
        assert!(!wildcard_matches(b"a?c", b"ac"));
        assert!(!wildcard_matches(b"addon", b"addons"));
    }
}
