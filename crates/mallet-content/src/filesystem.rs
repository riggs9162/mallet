//! A game's virtual file system, built from the search paths in its `gameinfo.txt` and,
//! for Garry's Mod, the game content it ships in `sourceengine/content_*.vpk` and the other
//! games listed in `cfg/mount.cfg`.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime};

use mallet_kv::{Block, Item};

use crate::vpk::{normalize, VpkArchive};
use crate::ContentError;

/// The `gameinfo.txt` token for the engine's folder, where the base game's content lies.
const ENGINE_PATHS: &str = "|all_source_engine_paths|";

/// The archive the engines of the Alien Swarm branch and later mount on their own from
/// every search path folder that has one, without `gameinfo.txt` naming it. Alien Swarm,
/// Left 4 Dead 2, Portal 2 and the games built on them keep most of their content there.
const FOLDER_ARCHIVE: &str = "pak01_dir.vpk";

/// One mounted location, and which [`Source`] it belongs to.
#[derive(Debug)]
struct Mount {
    place: Place,
    source: usize,
}

#[derive(Debug)]
enum Place {
    Folder(Folder),
    Vpk(VpkArchive),
}

/// How long a directory that was not found in a mounted folder is taken to be missing
/// still. Short, so content added while Mallet runs shows up.
const MISSING_FOR: Duration = Duration::from_secs(5);

/// A mounted folder. It remembers which of its directories exist, so looking a file up in
/// the many folders that cannot hold it costs no disk access: Garry's Mod mounts a folder
/// for every addon, and most have no `materials` or `models` at all.
#[derive(Debug)]
struct Folder {
    root: PathBuf,
    /// The directories looked for so far, by path below `root`.
    directories: RwLock<HashMap<String, Known>>,
}

/// What a [`Folder`] found out about one of its directories.
#[derive(Debug, Clone, Copy)]
enum Known {
    Present,
    /// Not there when it was looked for at this time.
    Missing(Instant),
}

impl Folder {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            directories: RwLock::default(),
        }
    }

    /// Where a game file would lie in this folder, or `None` when the directory it would
    /// be in is not there. `path` is lower case with forward slashes.
    fn file(&self, path: &str) -> Option<PathBuf> {
        let directory = path.rsplit_once('/').map_or("", |(directory, _)| directory);
        let top = directory.split('/').next().unwrap_or_default();
        let found = directory.is_empty() || (self.has(top) && (top == directory || self.has(directory)));
        found.then(|| self.root.join(path))
    }

    /// Whether the folder has a directory, asking the disk only when that is not known
    /// yet or when it was last found missing more than [`MISSING_FOR`] ago.
    fn has(&self, directory: &str) -> bool {
        let known = self
            .directories
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(directory)
            .copied();
        match known {
            Some(Known::Present) => true,
            Some(Known::Missing(since)) if since.elapsed() < MISSING_FOR => false,
            _ => {
                let exists = self.root.join(directory).is_dir();
                let known = if exists {
                    Known::Present
                } else {
                    Known::Missing(Instant::now())
                };
                self.directories
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(directory.to_owned(), known);
                exists
            }
        }
    }
}

/// What kind of content a source is, for grouping in the texture browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceKind {
    /// The game's own folders and VPKs.
    Game,
    /// Another game mounted through `cfg/mount.cfg`.
    MountedGame,
    /// A folder in `addons/`.
    Addon,
    /// Content downloaded from servers.
    Download,
}

/// A named group of mounts, such as `hl2_textures`, `cstrike` or one addon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub kind: SourceKind,
    /// The folder or archive it comes from.
    pub path: PathBuf,
}

/// A `X/*` search path: the folder whose subfolders were each mounted, and the names of
/// the ones that were there, lower case.
#[derive(Debug)]
struct Wildcard {
    parent: PathBuf,
    names: Vec<String>,
}

/// Game files from every search path, looked up in priority order.
#[derive(Debug)]
pub struct GameFs {
    game_dir: PathBuf,
    mounts: Vec<Mount>,
    sources: Vec<Source>,
    wildcards: Vec<Wildcard>,
    /// Every mounted folder's root as given and as the file system resolves it, so a
    /// folder reached by two paths is mounted once without asking the disk again for
    /// every folder mounted before it.
    roots: Vec<Root>,
    /// Every loose file read so far, so [`GameFs::changed_files`] can tell when one is
    /// saved again while Mallet runs.
    watched: Mutex<HashMap<PathBuf, Watched>>,
    /// Whether none of the search paths in the engine's folders was found.
    engine_missing: bool,
}

/// A mounted folder's root, as given and as the file system resolves it; `None` when it
/// could not be resolved.
#[derive(Debug)]
struct Root {
    given: PathBuf,
    resolved: Option<PathBuf>,
}

impl Root {
    fn new(given: &Path) -> Self {
        Self {
            given: given.to_owned(),
            resolved: fs::canonicalize(given).ok(),
        }
    }

    /// Whether both roots are the same folder: the same resolved path when both could
    /// be resolved, or else the same path as given.
    fn same_folder(&self, other: &Self) -> bool {
        match (&self.resolved, &other.resolved) {
            (Some(a), Some(b)) => a == b,
            _ => self.given == other.given,
        }
    }
}

/// When a loose file was last seen written, and how large it was then; `None` when it
/// was not there.
type Stamp = Option<(SystemTime, u64)>;

/// What [`GameFs`] knows about a loose file it has read.
#[derive(Debug)]
struct Watched {
    /// The game path it was read as, such as `materials/brick/brickwall001a.vtf`.
    path: String,
    stamp: Stamp,
    /// Set when the file changed at the last look. It is reported once a look finds it
    /// unchanged again, so a file still being written is not read half done.
    settling: bool,
}

/// The stamp of a file on disk now.
fn stamp_of(file: &Path) -> Stamp {
    let metadata = fs::metadata(file).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// A file's size and write time as text, or `None` when it is not there.
fn stamp_text(file: &Path) -> Option<String> {
    let (modified, length) = stamp_of(file)?;
    let since = modified.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    Some(format!("{length}:{}", since.as_nanos()))
}

impl GameFs {
    /// Mounts the `game` search paths of the `gameinfo.txt` in `game_dir`, such as
    /// `.../GarrysMod/garrysmod` or `.../Half-Life 2/hl2`, then the game content Garry's
    /// Mod ships built in, then every game in its `cfg/mount.cfg`, as Garry's Mod does.
    ///
    /// Search paths that do not exist are skipped, as the engine does. Paths ending in
    /// `.vpk` mount the matching `_dir.vpk`; paths ending in `/*` mount every subfolder.
    pub fn from_gameinfo(game_dir: &Path) -> Result<Self, ContentError> {
        Self::with_mounts(game_dir, &|_| true)
    }

    /// Like [`GameFs::from_gameinfo`], mounting only the `mount.cfg` games `mount` lets in.
    pub fn with_mounts(game_dir: &Path, mount: &dyn Fn(&str) -> bool) -> Result<Self, ContentError> {
        Self::with_steam(game_dir, &[], mount)
    }

    /// Like [`GameFs::with_mounts`], also looking in the Steam installs in `steam_dirs`
    /// for the game a mod builds on. A mod in `steamapps/sourcemods` names that game by
    /// the `SteamAppId` of its `gameinfo.txt`, and its `|all_source_engine_paths|` and
    /// relative search paths start from that game's install, as the folder the mod sits
    /// in holds none of them. The Steam library the game folder itself is in is always
    /// looked in.
    pub fn with_steam(
        game_dir: &Path,
        steam_dirs: &[PathBuf],
        mount: &dyn Fn(&str) -> bool,
    ) -> Result<Self, ContentError> {
        let gameinfo_path = game_dir.join("gameinfo.txt");
        if !gameinfo_path.is_file() {
            return Err(ContentError::NoGameInfo(game_dir.to_owned()));
        }
        let text = fs::read(&gameinfo_path).map_err(|error| ContentError::io(&gameinfo_path, error))?;
        let text = String::from_utf8_lossy(&text);
        let items = mallet_kv::parse(&text).map_err(|error| ContentError::Syntax {
            path: gameinfo_path.clone(),
            error,
        })?;
        let base_dir = game_dir.parent().unwrap_or(game_dir).to_owned();
        let mut filesystem = Self {
            game_dir: game_dir.to_owned(),
            mounts: Vec::new(),
            sources: Vec::new(),
            wildcards: Vec::new(),
            roots: Vec::new(),
            watched: Mutex::default(),
            engine_missing: false,
        };
        let roots = crate::steam::engine_roots(game_dir, steam_dirs);
        let mut engine_paths = 0;
        let mut engine_mounted = 0;
        for value in search_paths(&items) {
            let mounted = roots
                .iter()
                .any(|root| filesystem.mount_search_path(&value, game_dir, root));
            if value.contains(ENGINE_PATHS) {
                engine_paths += 1;
                engine_mounted += usize::from(mounted);
            }
        }
        filesystem.engine_missing = engine_paths > 0 && engine_mounted == 0;
        filesystem.mount_built_in_content(&base_dir);
        for (name, folder) in mounted_games(game_dir) {
            if mount(&name) {
                filesystem.mount_game(&name, &folder);
            }
        }
        Ok(filesystem)
    }

    /// Whether `gameinfo.txt` has search paths in the engine's folders and none of them
    /// was found, as for a mod whose base game is not installed or lies in a Steam
    /// library that was not looked in.
    pub fn engine_missing(&self) -> bool {
        self.engine_missing
    }

    /// The folder holding `gameinfo.txt`.
    pub fn game_dir(&self) -> &Path {
        &self.game_dir
    }

    /// Short descriptions of every mount, in priority order.
    pub fn mounts(&self) -> Vec<String> {
        self.mounts
            .iter()
            .map(|mount| match &mount.place {
                Place::Folder(folder) => format!("folder {}", folder.root.display()),
                Place::Vpk(archive) => format!("vpk ({} files)", archive.len()),
            })
            .collect()
    }

    /// The sources mounts come from, indexed by the numbers [`GameFs::list_sourced`] gives.
    pub fn sources(&self) -> &[Source] {
        &self.sources
    }

    /// The root of every mounted loose folder, in priority order.
    pub fn loose_roots(&self) -> Vec<PathBuf> {
        self.mounts
            .iter()
            .filter_map(|mount| match &mount.place {
                Place::Folder(folder) => Some(folder.root.clone()),
                Place::Vpk(_) => None,
            })
            .collect()
    }

    /// The root of every loose folder among the game's own search paths, in priority order:
    /// the folders the map compilers search, without the games and add-ons only the game
    /// itself mounts.
    pub fn game_loose_roots(&self) -> Vec<PathBuf> {
        self.mounts
            .iter()
            .filter(|mount| self.sources.get(mount.source).is_some_and(|source| source.kind == SourceKind::Game))
            .filter_map(|mount| match &mount.place {
                Place::Folder(folder) => Some(folder.root.clone()),
                Place::Vpk(_) => None,
            })
            .collect()
    }

    /// The folders VBSP looks in for an instance's map by the game's `InstancePath`: that
    /// path below each of [`GameFs::game_loose_roots`], empty when `gameinfo.txt` names none.
    pub fn instance_folders(&self) -> Vec<PathBuf> {
        let Some(path) = crate::steam::instance_path(&self.game_dir) else {
            return Vec::new();
        };
        let relative: PathBuf = path.split('/').filter(|part| !part.is_empty() && *part != ".").collect();
        self.game_loose_roots().into_iter().map(|root| root.join(&relative)).collect()
    }

    /// Forgets which directories were found missing in the loose folders, so a directory
    /// made since is found at once instead of after [`MISSING_FOR`].
    pub fn forget_missing_directories(&self) {
        for mount in &self.mounts {
            if let Place::Folder(folder) = &mount.place {
                folder
                    .directories
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .retain(|_, known| matches!(known, Known::Present));
            }
        }
    }

    /// Whether any mount has a game file, without reading it.
    pub fn exists(&self, path: &str) -> bool {
        let path = normalize(path);
        self.mounts.iter().any(|mount| match &mount.place {
            Place::Folder(folder) => folder.file(&path).is_some_and(|file| file.is_file()),
            Place::Vpk(archive) => archive.contains(&path),
        })
    }

    /// A short text that changes whenever the game file at `path` may have changed: the
    /// size and write time of the loose file, or of the VPK that holds it. `None` when no
    /// mount has the file.
    pub fn version(&self, path: &str) -> Option<String> {
        let path = normalize(path);
        self.mounts.iter().find_map(|mount| match &mount.place {
            Place::Folder(folder) => folder.file(&path).and_then(|file| stamp_text(&file)),
            Place::Vpk(archive) => archive
                .contains(&path)
                .then(|| stamp_text(archive.dir_path()))
                .flatten(),
        })
    }

    /// Every game file under `folder` (such as `materials/`) with the given extension, from
    /// every mount, lower case with forward slashes, sorted and without repeats.
    pub fn list(&self, folder: &str, extension: &str) -> Vec<String> {
        self.list_sourced(folder, extension)
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    /// Like [`GameFs::list`], with every source that has each file. The first is the one
    /// it is read from, as for [`GameFs::read`]; the rest hold copies, such as Half-Life
    /// 2's own materials when Garry's Mod ships them too.
    pub fn list_sourced(&self, folder: &str, extension: &str) -> Vec<(String, Vec<usize>)> {
        let folder = normalize(folder);
        let folder = folder.trim_end_matches('/');
        let extension = extension.to_ascii_lowercase();
        let mut found: std::collections::BTreeMap<String, Vec<usize>> = std::collections::BTreeMap::new();
        let mut note = |path: String, source: usize| {
            let sources = found.entry(path).or_default();
            if !sources.contains(&source) {
                sources.push(source);
            }
        };
        for mount in &self.mounts {
            match &mount.place {
                Place::Vpk(archive) => {
                    for path in archive.paths_matching(folder, &extension) {
                        note(path, mount.source);
                    }
                }
                Place::Folder(mounted) => {
                    let root = &mounted.root;
                    let mut pending = vec![root.join(folder)];
                    while let Some(directory) = pending.pop() {
                        let Ok(children) = fs::read_dir(&directory) else {
                            continue;
                        };
                        for child in children.filter_map(Result::ok) {
                            let path = child.path();
                            // The entry's own type needs no extra query, unlike is_dir().
                            if child.file_type().is_ok_and(|kind| kind.is_dir()) {
                                pending.push(path);
                            } else if let Ok(relative) = path.strip_prefix(root) {
                                let relative = normalize(&relative.to_string_lossy());
                                if relative.ends_with(&extension) {
                                    note(relative, mount.source);
                                }
                            }
                        }
                    }
                }
            }
        }
        found.into_iter().collect()
    }

    /// Reads a game file such as `materials/tools/toolsnodraw.vmt` from the first mount
    /// that has it. Paths ignore case and may use either slash.
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        let path = normalize(path);
        self.mounts.iter().find_map(|mount| match &mount.place {
            Place::Folder(folder) => folder.file(&path).and_then(|file| {
                let data = fs::read(&file).ok()?;
                self.watch(file, &path);
                Some(data)
            }),
            Place::Vpk(archive) => archive.read(&path).ok().flatten(),
        })
    }

    /// Opens a game file from the first mount that has it, to read only the parts of it
    /// that are needed. Paths ignore case and may use either slash.
    pub fn open(&self, path: &str) -> Option<GameFile<'_>> {
        let path = normalize(path);
        self.mounts.iter().find_map(|mount| match &mount.place {
            Place::Folder(folder) => folder.file(&path).and_then(|file| {
                let opened = fs::File::open(&file).ok()?;
                self.watch(file, &path);
                Some(GameFile::Loose(opened))
            }),
            Place::Vpk(archive) => archive.contains(&path).then(|| GameFile::Packed(archive, path.clone())),
        })
    }

    /// The source a game file is read from: the one of the first mount that has it.
    pub fn source_of(&self, path: &str) -> Option<&Source> {
        let path = normalize(path);
        self.mounts
            .iter()
            .find(|mount| match &mount.place {
                Place::Folder(folder) => folder.file(&path).is_some_and(|file| file.is_file()),
                Place::Vpk(archive) => archive.contains(&path),
            })
            .and_then(|mount| self.sources.get(mount.source))
    }

    /// Where a game file lies on disk, when it is a loose file rather than in a VPK.
    pub fn locate(&self, path: &str) -> Option<PathBuf> {
        let path = normalize(path);
        for mount in &self.mounts {
            match &mount.place {
                Place::Folder(folder) => {
                    if let Some(file) = folder.file(&path).filter(|file| file.is_file()) {
                        return Some(file);
                    }
                }
                Place::Vpk(archive) => {
                    if archive.contains(&path) {
                        return None;
                    }
                }
            }
        }
        None
    }

    /// Starts watching a loose file that was just read as game path `path`.
    fn watch(&self, file: PathBuf, path: &str) {
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        if watched.contains_key(&file) {
            return;
        }
        let stamp = stamp_of(&file);
        watched.insert(
            file,
            Watched {
                path: path.to_owned(),
                stamp,
                settling: false,
            },
        );
    }

    /// The game paths of loose files that were saved, replaced or deleted since this was
    /// last asked, among those read so far. A file is reported once it has stopped
    /// changing between two calls, so call this every second or so. It asks the disk
    /// about every file read, so call it away from the window's thread.
    pub fn changed_files(&self) -> Vec<String> {
        let files: Vec<PathBuf> = self
            .watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        let stamps: Vec<(PathBuf, Stamp)> = files
            .into_iter()
            .map(|file| {
                let stamp = stamp_of(&file);
                (file, stamp)
            })
            .collect();
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = Vec::new();
        for (file, stamp) in stamps {
            let Some(entry) = watched.get_mut(&file) else {
                continue;
            };
            if entry.stamp != stamp {
                entry.stamp = stamp;
                entry.settling = true;
            } else if entry.settling {
                entry.settling = false;
                changed.push(entry.path.clone());
            }
        }
        changed.sort();
        changed.dedup();
        changed
    }

    /// Folders that appeared in a `X/*` search path since the game was mounted, such as an
    /// addon installed into `garrysmod/addons` while Mallet runs. Mounting the game again
    /// takes them in.
    pub fn added_folders(&self) -> Vec<PathBuf> {
        let mut added = Vec::new();
        for wildcard in &self.wildcards {
            let Ok(children) = fs::read_dir(&wildcard.parent) else {
                continue;
            };
            added.extend(
                children
                    .filter_map(Result::ok)
                    .map(|child| child.path())
                    .filter(|child| child.is_dir() && !wildcard.names.contains(&folder_name(child))),
            );
        }
        added.sort();
        added
    }

    /// Mounts one search path, taking `base_dir` as the engine's folder. Returns whether
    /// it named something that is there.
    fn mount_search_path(&mut self, value: &str, game_dir: &Path, base_dir: &Path) -> bool {
        let expanded = value
            .replace("|gameinfo_path|", &format!("{}/", game_dir.display()))
            .replace(ENGINE_PATHS, &format!("{}/", base_dir.display()));
        let path = Path::new(&expanded);
        let path = if path.is_absolute() {
            path.to_owned()
        } else {
            base_dir.join(path)
        };
        let text = path.to_string_lossy().replace('\\', "/");

        if let Some(parent) = text.strip_suffix("/*") {
            let Ok(children) = fs::read_dir(parent) else {
                return false;
            };
            let mut folders: Vec<PathBuf> = children
                .filter_map(Result::ok)
                .map(|child| child.path())
                .filter(|child| child.is_dir())
                .collect();
            folders.sort();
            self.wildcards.push(Wildcard {
                parent: PathBuf::from(parent),
                names: folders.iter().map(|folder| folder_name(folder)).collect(),
            });
            let addons = Path::new(parent)
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("addons"));
            for folder in folders {
                let name = folder
                    .file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                let kind = if addons { SourceKind::Addon } else { SourceKind::Game };
                let source = self.source(&name, kind, &folder);
                self.add(Place::Folder(Folder::new(folder)), source);
            }
            true
        } else if let Some(stem) = text.strip_suffix(".vpk") {
            let dir_file = PathBuf::from(format!("{stem}_dir.vpk"));
            let Ok(archive) = VpkArchive::open(&dir_file) else {
                return false;
            };
            let name = Path::new(stem)
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            let source = self.source(&name, SourceKind::Game, &dir_file);
            self.add(Place::Vpk(archive), source);
            true
        } else if path.is_dir() {
            let folder: PathBuf = path.components().collect();
            let name = folder
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            let kind = if name.eq_ignore_ascii_case("download") {
                SourceKind::Download
            } else {
                SourceKind::Game
            };
            let source = self.source(&name, kind, &folder);
            let archive = VpkArchive::open(&folder.join(FOLDER_ARCHIVE));
            self.add(Place::Folder(Folder::new(folder)), source);
            if let Ok(archive) = archive {
                self.add(Place::Vpk(archive), source);
            }
            true
        } else {
            false
        }
    }

    /// Mounts the game content Garry's Mod ships in its own install, such as Counter-Strike:
    /// Source in `sourceengine/content_cstrike_dir.vpk`. The engine mounts these archives
    /// itself, so `gameinfo.txt` does not list them and they work without the game installed
    /// or a `mount.cfg` entry. Other games have no such archives, so nothing is mounted.
    fn mount_built_in_content(&mut self, base_dir: &Path) {
        let Ok(children) = fs::read_dir(base_dir.join("sourceengine")) else {
            return;
        };
        let mut archives: Vec<(String, PathBuf)> = children
            .filter_map(Result::ok)
            .filter_map(|child| {
                let file_name = child.file_name().to_string_lossy().to_ascii_lowercase();
                let stem = file_name.strip_suffix("_dir.vpk")?;
                stem.starts_with("content_").then(|| (stem.to_owned(), child.path()))
            })
            .collect();
        archives.sort();
        for (name, path) in archives {
            if let Ok(archive) = VpkArchive::open(&path) {
                let source = self.source(&name, SourceKind::Game, &path);
                self.add(Place::Vpk(archive), source);
            }
        }
    }

    /// Mounts another game's folder and every VPK in it, as Garry's Mod does for the games
    /// in `mount.cfg`.
    fn mount_game(&mut self, name: &str, folder: &Path) {
        if !folder.is_dir() {
            return;
        }
        let source = self.source(name, SourceKind::MountedGame, folder);
        self.add(Place::Folder(Folder::new(folder.components().collect())), source);
        let Ok(children) = fs::read_dir(folder) else { return };
        let mut archives: Vec<PathBuf> = children
            .filter_map(Result::ok)
            .map(|child| child.path())
            .filter(|path| path.to_string_lossy().to_ascii_lowercase().ends_with("_dir.vpk"))
            .collect();
        archives.sort();
        for archive in archives {
            if let Ok(archive) = VpkArchive::open(&archive) {
                self.add(Place::Vpk(archive), source);
            }
        }
    }

    /// The index of a source, added when new.
    fn source(&mut self, name: &str, kind: SourceKind, path: &Path) -> usize {
        if let Some(index) = self
            .sources
            .iter()
            .position(|source| source.name == name && source.kind == kind)
        {
            return index;
        }
        self.sources.push(Source {
            name: name.to_owned(),
            kind,
            path: path.to_owned(),
        });
        self.sources.len() - 1
    }

    fn add(&mut self, place: Place, source: usize) {
        if let Place::Folder(new) = &place {
            let root = Root::new(&new.root);
            if self.roots.iter().any(|existing| existing.same_folder(&root)) {
                return;
            }
            self.roots.push(root);
        }
        self.mounts.push(Mount { place, source });
    }
}

/// A folder's own name in lower case, for comparing folders listed at different times.
fn folder_name(folder: &Path) -> String {
    folder
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().to_ascii_lowercase())
}

/// A game file opened with [`GameFs::open`], read a part at a time. A texture file holds
/// its picture at many sizes and a viewport shows only the small ones, so reading parts
/// keeps most of a large file off the disk and out of memory.
#[derive(Debug)]
pub enum GameFile<'a> {
    /// A loose file in a folder.
    Loose(fs::File),
    /// A file in a VPK archive, by its path there.
    Packed(&'a VpkArchive, String),
}

impl GameFile<'_> {
    /// Reads `length` bytes from `start`, or fewer when the file ends first.
    pub fn read(&self, start: u64, length: u64) -> Option<Vec<u8>> {
        match self {
            Self::Loose(file) => {
                let mut file: &fs::File = file;
                let size = file.metadata().ok()?.len();
                let mut data = Vec::with_capacity(size.saturating_sub(start).min(length) as usize);
                file.seek(SeekFrom::Start(start)).ok()?;
                file.take(length).read_to_end(&mut data).ok()?;
                Some(data)
            }
            Self::Packed(archive, path) => archive.read_range(path, start, length).ok().flatten(),
        }
    }
}

/// The games a Garry's Mod install mounts from `cfg/mount.cfg`, as (name, folder) pairs
/// in file order. Empty for other games.
pub fn mounted_games(game_dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(bytes) = fs::read(game_dir.join("cfg").join("mount.cfg")) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let Ok(items) = mallet_kv::parse(&text) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match item {
            Item::Block(block) if block.name.eq_ignore_ascii_case("mountcfg") => Some(block),
            _ => None,
        })
        .flat_map(Block::pairs)
        .map(|pair| (pair.key.clone(), PathBuf::from(pair.value.trim())))
        .collect()
}

/// The values of `game` search paths (`game`, `game+mod` and so on), in file order.
fn search_paths(items: &[Item]) -> Vec<String> {
    let Some(gameinfo) = items.iter().find_map(|item| match item {
        Item::Block(block) if block.name.eq_ignore_ascii_case("GameInfo") => Some(block),
        _ => None,
    }) else {
        return Vec::new();
    };
    let search_paths: Option<&Block> = gameinfo
        .blocks_named("FileSystem")
        .next()
        .and_then(|filesystem| filesystem.blocks_named("SearchPaths").next());
    search_paths
        .into_iter()
        .flat_map(Block::pairs)
        .filter(|pair| pair.key.split('+').any(|kind| kind.eq_ignore_ascii_case("game")))
        .map(|pair| pair.value.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_instance_folder_gameinfo_names() {
        let root = std::env::temp_dir().join(format!("mallet-instance-path-{}", std::process::id()));
        let game = root.join("mygame");
        std::fs::create_dir_all(game.join("maps/instances")).unwrap();
        std::fs::write(
            game.join("gameinfo.txt"),
            r#""GameInfo"
{
    "game" "Test"
    "InstancePath" "maps/instances/"
    "FileSystem"
    {
        "SearchPaths"
        {
            "game+mod" "|gameinfo_path|."
        }
    }
}
"#,
        )
        .unwrap();
        let filesystem = GameFs::with_mounts(&game, &|_| false).unwrap();
        let folders = filesystem.instance_folders();
        std::fs::remove_dir_all(&root).ok();
        assert_eq!(folders.len(), 1);
        assert!(folders[0].ends_with("maps/instances"));
    }

    #[test]
    fn mounts_the_games_in_mount_cfg() {
        let Some(dir) = std::env::var_os("MALLET_GAME_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let started = std::time::Instant::now();
        let alone = GameFs::with_mounts(&dir, &|_| false).unwrap();
        let alone_time = started.elapsed();
        let started = std::time::Instant::now();
        let all = GameFs::from_gameinfo(&dir).unwrap();
        let all_time = started.elapsed();
        let started = std::time::Instant::now();
        let materials = all.list_sourced("materials/", ".vmt");
        eprintln!(
            "game alone: {} mounts in {alone_time:?}; with mount.cfg: {} mounts, {} sources in {all_time:?}; {} materials listed in {:?}",
            alone.mounts().len(),
            all.mounts().len(),
            all.sources().len(),
            materials.len(),
            started.elapsed()
        );
        let games: Vec<&Source> = all
            .sources()
            .iter()
            .filter(|source| source.kind == SourceKind::MountedGame)
            .collect();
        eprintln!(
            "mounted games: {:?}",
            games.iter().map(|source| &source.name).collect::<Vec<_>>()
        );
        assert!(all.mounts().len() >= alone.mounts().len());
        for name in ["hl2", "hl2_misc", "cstrike"] {
            let Some(index) = all.sources().iter().position(|source| source.name == name) else {
                continue;
            };
            let total = materials.iter().filter(|(_, sources)| sources.contains(&index)).count();
            let loaded_from = materials
                .iter()
                .filter(|(_, sources)| sources.first() == Some(&index))
                .count();
            eprintln!("{name}: has {total} materials, {loaded_from} load from it");
        }
    }
}

