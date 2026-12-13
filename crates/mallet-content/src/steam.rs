//! Finds Steam's libraries and the games installed in them, so a mod that lives outside
//! its base game's install, such as one in `steamapps/sourcemods`, still finds the engine
//! folder its `gameinfo.txt` builds on.

use std::fs;
use std::path::{Path, PathBuf};

use mallet_kv::{Block, Item};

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
    app_id(&gameinfo(game_dir)?, "SteamAppId")
}

/// The folder the `gameinfo.txt` in `game_dir` names with `InstancePath`, as written there
/// (such as `maps/instances/`), relative to each of the game's search folders. VBSP looks
/// there for an instance's map it finds neither beside the map nor below its `maps` folder.
pub fn instance_path(game_dir: &Path) -> Option<String> {
    let gameinfo = gameinfo(game_dir)?;
    let value = gameinfo
        .pairs()
        .find(|pair| pair.key.eq_ignore_ascii_case("InstancePath"))?
        .value
        .trim()
        .replace('\\', "/");
    (!value.is_empty()).then_some(value)
}

/// The `GameInfo` block of the `gameinfo.txt` in `game_dir`.
fn gameinfo(game_dir: &Path) -> Option<Block> {
    let text = fs::read(game_dir.join("gameinfo.txt")).ok()?;
    let items = mallet_kv::parse(&String::from_utf8_lossy(&text)).ok()?;
    items.into_iter().find_map(|item| match item {
        Item::Block(block) if block.name.eq_ignore_ascii_case("GameInfo") => Some(block),
        _ => None,
    })
}

/// The Steam app id under `key` in the `FileSystem` block of a `GameInfo` block.
fn app_id(gameinfo: &Block, key: &str) -> Option<String> {
    let filesystem = gameinfo.blocks_named("FileSystem").next()?;
    let id = filesystem
        .pairs()
        .find(|pair| pair.key.eq_ignore_ascii_case(key))?
        .value
        .trim();
    (!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())).then(|| id.to_owned())
}

/// The FGD files the `gameinfo.txt` in `game_dir` names with its `GameData` keys, as
/// written there, in order. Games of the Alien Swarm branch and later name their FGD
/// this way, such as `GameData "lambdawars.fgd"`.
pub fn game_data_files(game_dir: &Path) -> Vec<String> {
    let Some(gameinfo) = gameinfo(game_dir) else {
        return Vec::new();
    };
    gameinfo
        .pairs()
        .filter(|pair| {
            let key = pair.key.to_ascii_lowercase();
            key.strip_prefix("gamedata")
                .is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .map(|pair| pair.value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .collect()
}

/// Steam apps that ship the map tools of an engine branch for games that come without
/// them, by a folder such a game mounts: a game built on Alien Swarm mounts `swarm_base`
/// and is mapped for with the tools and `base.fgd` of Alien Swarm itself.
const BRANCH_TOOLS: [(&str, &str); 1] = [("swarm_base", "630")];

/// The installs a game's map tools and FGD files can come from, most wanted first: the
/// folders of [`engine_roots`], then the install of the `ToolsAppId` its `gameinfo.txt`
/// names, then the install whose tools its engine branch uses ([`BRANCH_TOOLS`]). Each
/// has the programs and FGD files in its `bin` folder.
pub fn tool_roots(game_dir: &Path, steam_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots = engine_roots(game_dir, steam_dirs);
    let Some(gameinfo) = gameinfo(game_dir) else {
        return roots;
    };
    let mut apps: Vec<String> = app_id(&gameinfo, "ToolsAppId").into_iter().collect();
    let mounted = search_path_folders(&gameinfo);
    for (folder, app) in BRANCH_TOOLS {
        if mounted.iter().any(|name| name.eq_ignore_ascii_case(folder)) {
            apps.push(app.to_owned());
        }
    }
    if apps.is_empty() {
        return roots;
    }
    let mut installs: Vec<PathBuf> = steam_install_of(game_dir).into_iter().collect();
    installs.extend(steam_dirs.iter().cloned());
    let libraries = libraries(&installs);
    for app in apps {
        if let Some(folder) = installed_folder(&app, &libraries) {
            if !roots.iter().any(|known| same_folder(known, &folder)) {
                roots.push(folder);
            }
        }
    }
    roots
}

/// The last folder name of every search path of a `GameInfo` block, such as `swarm_base`
/// for `Game "swarm_base"`.
fn search_path_folders(gameinfo: &Block) -> Vec<String> {
    gameinfo
        .blocks_named("FileSystem")
        .flat_map(|filesystem| filesystem.blocks_named("SearchPaths"))
        .flat_map(|paths| paths.pairs())
        .filter_map(|pair| {
            let value = pair.value.trim().replace('\\', "/");
            let name = value.trim_end_matches('/').rsplit('/').next()?;
            Some(name.to_owned())
        })
        .collect()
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
