//! Finds Steam's libraries and the games installed in them, so a mod that lives outside
//! its base game's install, such as one in `steamapps/sourcemods`, still finds the engine
//! folder its `gameinfo.txt` builds on.

use std::fs;
use std::path::{Path, PathBuf};

use mallet_kv::Item;

/// The `steamapps` folder of every Steam library known to the Steam installs in
/// `installs`: each install's own, then those its `libraryfolders.vdf` lists, in order
/// and without repeats.
pub fn libraries(installs: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut add = |steamapps: PathBuf| {
        if steamapps.is_dir() && !found.iter().any(|known| same_folder(known, &steamapps)) {
            found.push(steamapps);
        }
    };
    for install in installs {
        let steamapps = install.join("steamapps");
        let listing = fs::read_to_string(steamapps.join("libraryfolders.vdf")).unwrap_or_default();
        add(steamapps);
        for library in listing
            .lines()
            .filter_map(|line| quoted_value(line, "path"))
            .map(|path| PathBuf::from(path.replace("\\\\", "\\")))
        {
            add(library.join("steamapps"));
        }
    }
    found
}

/// The install folder of Steam app `app`, from its app manifest in the first of the
/// `steamapps` folders in `libraries` that has one.
pub fn installed_folder(app: &str, libraries: &[PathBuf]) -> Option<PathBuf> {
    libraries.iter().find_map(|steamapps| {
        let text = fs::read_to_string(steamapps.join(format!("appmanifest_{app}.acf"))).ok()?;
        let name = text.lines().find_map(|line| quoted_value(line, "installdir"))?;
        let folder = steamapps.join("common").join(name);
        folder.is_dir().then_some(folder)
    })
}

/// The Steam app a game runs on: the `SteamAppId` in the `FileSystem` block of the
/// `gameinfo.txt` in `game_dir`. A mod names its base game here, such as `243730` for
/// Source SDK Base 2013 Singleplayer.
pub fn base_app(game_dir: &Path) -> Option<String> {
    let text = fs::read(game_dir.join("gameinfo.txt")).ok()?;
    let items = mallet_kv::parse(&String::from_utf8_lossy(&text)).ok()?;
    let gameinfo = items.iter().find_map(|item| match item {
        Item::Block(block) if block.name.eq_ignore_ascii_case("GameInfo") => Some(block),
        _ => None,
    })?;
    let filesystem = gameinfo.blocks_named("FileSystem").next()?;
    let id = filesystem
        .pairs()
        .find(|pair| pair.key.eq_ignore_ascii_case("SteamAppId"))?
        .value
        .trim();
    (!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())).then(|| id.to_owned())
}

/// The folders `|all_source_engine_paths|` and relative search paths of the game in
/// `game_dir` start from, most wanted first: the folder the game folder sits in, then the
/// install of the Steam app its `gameinfo.txt` names when that is another folder.
///
/// The Steam libraries searched are the one the game folder is in, if any, then those of
/// the Steam installs in `steam_dirs`.
pub fn engine_roots(game_dir: &Path, steam_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let parent = game_dir.parent().unwrap_or(game_dir).to_owned();
    let base = base_app(game_dir).and_then(|app| {
        let mut installs: Vec<PathBuf> = steam_install_of(game_dir).into_iter().collect();
        installs.extend(steam_dirs.iter().cloned());
        installed_folder(&app, &libraries(&installs))
    });
    let mut roots = vec![parent];
    if let Some(base) = base {
        if !same_folder(&roots[0], &base) {
            roots.push(base);
        }
    }
    roots
}

/// The Steam library `path` lies in: the folder holding the nearest `steamapps` folder
/// above it.
fn steam_install_of(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|folder| {
            folder
                .file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("steamapps"))
        })
        .and_then(Path::parent)
        .map(Path::to_owned)
}

/// The value of a `"key" "value"` line of a Steam `.acf` or `.vdf` file, when the line is
/// for `key`.
fn quoted_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let mut parts = line.split('"').skip(1).step_by(2);
    let found = parts.next()?;
    let value = parts.next()?;
    found.eq_ignore_ascii_case(key).then_some(value)
}

/// Whether two paths name the same folder, by their resolved paths when both resolve.
fn same_folder(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
