//! Starting a Windows build of a game where Windows programs cannot run by themselves.
//!
//! On Linux a Source game is often the Windows build (Garry's Mod's 64-bit branch, for
//! instance) that Steam runs through Proton. Starting its `.exe` directly fails, so the
//! game is asked for through `steam -applaunch` instead, which runs it with the
//! compatibility tool the user picked for it in Steam. Steam will not start a game twice,
//! so to hand a map to a copy that is already running (`-hijack`) the program runs
//! straight through Proton, in the same prefix and with the same build as that copy.

use std::fs;
use std::path::{Path, PathBuf};

use super::CommandLine;

/// Steam app ids of the games Mallet knows, by their folder under `steamapps/common`,
/// used when Steam's app manifests cannot be read.
const KNOWN_APPS: &[(&str, &str)] = &[
    ("GarrysMod", "4000"),
    ("Half-Life 2", "220"),
    ("Counter-Strike Source", "240"),
    ("Team Fortress 2", "440"),
    ("Source SDK Base 2013 Singleplayer", "243730"),
    ("Source SDK Base 2013 Multiplayer", "243750"),
];

/// The Flatpak build of Steam.
const STEAM_FLATPAK: &str = "com.valvesoftware.Steam";

/// Whether `program` is a Windows program that this system cannot start by itself.
pub fn needs_steam(program: &Path) -> bool {
    !cfg!(windows) && is_windows_program(program)
}

/// Whether `program` names a Windows `.exe`.
fn is_windows_program(program: &Path) -> bool {
    program
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

/// The command that starts the game `program` belongs to, passing it `args`.
///
/// When `args` hold `-hijack` and the game is already running, Steam would only bring it
/// to the front, so the program runs straight through the Proton build, runtime and prefix
/// the running copy uses, letting it hand that copy the map. Otherwise, or when that setup
/// cannot be found, Steam is asked to start the game.
pub fn command(program: &Path, args: Vec<String>) -> Result<CommandLine, String> {
    let app = app_id(program).ok_or_else(|| {
        format!(
            "{} is a Windows program and Mallet could not tell which Steam game it belongs to. \
             Set Game in Edit > Mallet Options > Compile tools to a program in a Steam library.",
            program.display()
        )
    })?;
    if args.iter().any(|arg| arg.eq_ignore_ascii_case("-hijack")) && is_running(program) {
        if let Some(command) = proton_command(program, &app, &args) {
            return Ok(command);
        }
    }
    let (steam, mut steam_args) = steam_program().ok_or_else(|| {
        format!(
            "{} is a Windows program, which Mallet starts through Steam, but Steam was not found. \
             Install Steam, or make sure that typing steam in a terminal starts it.",
            program.display()
        )
    })?;
    steam_args.extend(["-applaunch".to_owned(), app]);
    steam_args.extend(args);
    Ok(CommandLine {
        program: steam,
        args: steam_args,
        working_dir: PathBuf::new(),
    })
}

/// The command that runs `program` with the Proton build and prefix Steam last used for
/// app `app`, set up as Steam would: `env` sets the variables Proton reads, then Proton's
/// `run` verb starts the program in the game's install folder, inside the Steam Linux
/// Runtime when that Proton build asks for one. `None` for the Flatpak build of Steam,
/// whose sandbox the running game cannot be reached from, or when the game has no prefix
/// yet, or its Proton build, its runtime or Steam itself cannot be found.
fn proton_command(program: &Path, app: &str, args: &[String]) -> Option<CommandLine> {
    if program.to_string_lossy().contains(STEAM_FLATPAK) {
        return None;
    }
    let (install, steamapps) = install_folder(program)?;
    let prefix = steamapps.join("compatdata").join(app);
    let proton = proton_script(&fs::read_to_string(prefix.join("config_info")).ok()?)?;
    if !proton.is_file() {
        return None;
    }
    let client = steam_root()?;
    let env = on_path("env").unwrap_or_else(|| PathBuf::from("/usr/bin/env"));
    let mut env_args = vec![
        format!("STEAM_COMPAT_DATA_PATH={}", prefix.display()),
        format!("STEAM_COMPAT_CLIENT_INSTALL_PATH={}", client.display()),
        format!("STEAM_COMPAT_INSTALL_PATH={}", install.display()),
        format!("SteamAppId={app}"),
        format!("SteamGameId={app}"),
    ];
    let manifest = fs::read_to_string(proton.parent()?.join("toolmanifest.vdf")).unwrap_or_default();
    if let Some(runtime) = acf_value(&manifest, "require_tool_appid") {
        let libraries = [steamapps.to_path_buf(), client.join("steamapps")];
        let entry = installed_folder(&runtime, &libraries)?.join("_v2-entry-point");
        if !entry.is_file() {
            return None;
        }
        env_args.extend([entry.display().to_string(), "--verb=run".to_owned(), "--".to_owned()]);
    }
    env_args.extend([
        proton.display().to_string(),
        "run".to_owned(),
        program.display().to_string(),
    ]);
    env_args.extend(args.iter().cloned());
    Some(CommandLine {
        program: env,
        args: env_args,
        working_dir: install.to_path_buf(),
    })
}

/// Whether a process whose command line names `program`'s file is running, as the game
/// started by Steam is. Only Linux lists its processes in `/proc`; elsewhere this is false.
fn is_running(program: &Path) -> bool {
    let Some(name) = program.file_name().map(|name| name.to_string_lossy().to_lowercase()) else {
        return false;
    };
    let Ok(processes) = fs::read_dir("/proc") else {
        return false;
    };
    processes.flatten().any(|process| {
        fs::read(process.path().join("cmdline"))
            .is_ok_and(|line| String::from_utf8_lossy(&line).to_lowercase().contains(&name))
    })
}

/// The install folder of Steam app `app`, from its app manifest in the first of the
/// `steamapps` folders in `libraries` that has one.
fn installed_folder(app: &str, libraries: &[PathBuf]) -> Option<PathBuf> {
    libraries.iter().find_map(|steamapps| {
        let text = fs::read_to_string(steamapps.join(format!("appmanifest_{app}.acf"))).ok()?;
        let folder = steamapps.join("common").join(acf_value(&text, "installdir")?);
        folder.is_dir().then_some(folder)
    })
}

/// The `proton` script named by a prefix's `config_info`, which Proton writes as its
/// version followed by paths inside its own `files` (or, in older builds, `dist`) folder.
fn proton_script(config_info: &str) -> Option<PathBuf> {
    config_info.lines().skip(1).find_map(|line| {
        let end = line.find("/files/").or_else(|| line.find("/dist/"))?;
        Some(PathBuf::from(&line[..end]).join("proton"))
    })
}

/// The Steam install: the first of the usual Steam folders that has a `steamapps` folder.
fn steam_root() -> Option<PathBuf> {
    crate::config::default_steam_dirs()
        .into_iter()
        .find(|dir| dir.join("steamapps").is_dir())
}

/// The value of `-game` for the game folder `game_dir`: its bare name when it sits in the
/// game's own install folder, as Steam starts the game there, or otherwise its path as
/// Proton shows it, on the `Z:` drive that maps the whole file system.
pub fn game_arg(program: &Path, game_dir: &Path) -> String {
    let local = install_folder(program).and_then(|(install, _)| {
        let name = game_dir.file_name()?;
        let inside = fs::canonicalize(install.join(name)).ok()? == fs::canonicalize(game_dir).ok()?;
        inside.then(|| name.to_string_lossy().into_owned())
    });
    local.unwrap_or_else(|| proton_path(game_dir))
}

/// `path` as a Windows program under Proton sees it.
fn proton_path(path: &Path) -> String {
    format!("Z:{}", path.to_string_lossy().replace('/', "\\"))
}

/// The game's folder under `steamapps/common` that holds `program`, and that `steamapps`
/// folder.
fn install_folder(program: &Path) -> Option<(&Path, &Path)> {
    program.ancestors().skip(1).find_map(|folder| {
        let common = folder.parent()?;
        let steamapps = common.parent()?;
        let named = |path: &Path, name: &str| {
            path.file_name()
                .is_some_and(|found| found.to_string_lossy().eq_ignore_ascii_case(name))
        };
        (named(common, "common") && named(steamapps, "steamapps")).then_some((folder, steamapps))
    })
}

/// The Steam app id of the game `program` belongs to: from the app manifest Steam keeps
/// for its install folder, else the game's `steam_appid.txt`, else the games Mallet knows.
fn app_id(program: &Path) -> Option<String> {
    let (install, steamapps) = install_folder(program)?;
    let folder = install.file_name()?.to_string_lossy().into_owned();
    manifest_app_id(steamapps, &folder)
        .or_else(|| {
            let text = fs::read_to_string(install.join("steam_appid.txt")).ok()?;
            let id = text.trim();
            is_app_id(id).then(|| id.to_owned())
        })
        .or_else(|| {
            KNOWN_APPS
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(&folder))
                .map(|(_, id)| (*id).to_owned())
        })
}

/// The app id whose `appmanifest_<id>.acf` in `steamapps` installs to `folder`.
fn manifest_app_id(steamapps: &Path, folder: &str) -> Option<String> {
    fs::read_dir(steamapps).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let id = name.strip_prefix("appmanifest_")?.strip_suffix(".acf")?;
        let text = fs::read_to_string(entry.path()).ok()?;
        let installs_here = acf_value(&text, "installdir")?.eq_ignore_ascii_case(folder);
        (installs_here && is_app_id(id)).then(|| id.to_owned())
    })
}

/// The value of the first `"key" "value"` line for `key` in a Steam `.acf` or `.vdf` file.
fn acf_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.split('"').skip(1).step_by(2);
        let found = parts.next()?;
        let value = parts.next()?;
        found.eq_ignore_ascii_case(key).then(|| value.to_owned())
    })
}

/// Whether `text` is a Steam app id: digits only.
fn is_app_id(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// How to run Steam: the `steam` program on `PATH`, or else the Flatpak build through
/// `flatpak run`, with the arguments that go before Steam's own.
fn steam_program() -> Option<(PathBuf, Vec<String>)> {
    if let Some(steam) = on_path("steam") {
        return Some((steam, Vec::new()));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    if !home.join(".var/app").join(STEAM_FLATPAK).is_dir() {
        return None;
    }
    let flatpak = on_path("flatpak")?;
    Some((flatpak, vec!["run".to_owned(), STEAM_FLATPAK.to_owned()]))
}

/// The first file called `name` in a folder on `PATH`.
fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|folder| folder.join(name))
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_acf_values() {
        let text = "\"AppState\"\n{\n\t\"appid\"\t\t\"4000\"\n\t\"installdir\"\t\t\"GarrysMod\"\n}\n";
        assert_eq!(acf_value(text, "installdir").as_deref(), Some("GarrysMod"));
        assert_eq!(acf_value(text, "appid").as_deref(), Some("4000"));
        assert_eq!(acf_value(text, "name"), None);
    }

    #[test]
    fn reads_the_proton_build_from_config_info() {
        let info = "9.0-203\n/home/me/.steam/steam/steamapps/common/Proton 9.0 (Beta)/files/share/fonts/\n";
        assert_eq!(
            proton_script(info),
            Some(PathBuf::from(
                "/home/me/.steam/steam/steamapps/common/Proton 9.0 (Beta)/proton"
            ))
        );
        let old = "5.0-10\n/home/me/.steam/steam/steamapps/common/Proton 5.0/dist/share/fonts/\n";
        assert_eq!(
            proton_script(old),
            Some(PathBuf::from(
                "/home/me/.steam/steam/steamapps/common/Proton 5.0/proton"
            ))
        );
        assert_eq!(proton_script("9.0-203\n"), None);
    }

    #[test]
    fn finds_the_install_folder() {
        let program = Path::new("/home/me/.steam/steam/steamapps/common/GarrysMod/bin/win64/gmod.exe");
        let (install, steamapps) = install_folder(program).unwrap();
        assert_eq!(install, Path::new("/home/me/.steam/steam/steamapps/common/GarrysMod"));
        assert_eq!(steamapps, Path::new("/home/me/.steam/steam/steamapps"));
        assert!(install_folder(Path::new("/opt/games/gmod.exe")).is_none());
    }

    #[test]
    fn falls_back_to_known_games_and_proton_paths() {
        let program = Path::new("/nowhere/steamapps/common/GarrysMod/gmod.exe");
        assert_eq!(app_id(program).as_deref(), Some("4000"));
        assert_eq!(
            game_arg(program, Path::new("/nowhere/steamapps/common/GarrysMod/garrysmod")),
            "Z:\\nowhere\\steamapps\\common\\GarrysMod\\garrysmod"
        );
        assert!(is_windows_program(program));
        assert!(!is_windows_program(Path::new("/games/GarrysMod/hl2.sh")));
    }
}
