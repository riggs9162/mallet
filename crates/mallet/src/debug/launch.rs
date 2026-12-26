//! What Mallet was started with: the map to open and debug mode's options.

use std::ffi::OsString;
use std::path::PathBuf;

use super::log;

/// The text `--help` prints.
const HELP: &str = "\
Mallet, a level editor for Source engine maps

Usage: mallet [options] [map]

  map                  A .vmf or .mallet file to open

Options:
  --debug              Turn debug mode on, in a Mallet of its own
  --no-debug           Leave debug mode off
  --overlays <a,b>     Start with these debug overlays on
  --windows <a,b>      Start with these debug windows open
  --verbose            Also log details meant for developers
  -h, --help           Show this text
  -V, --version        Show the version

Debug mode turns on by itself when Mallet starts from a terminal. MALLET_DEBUG=0 or
MALLET_DEBUG=1 decides it for every start. Type help in the debug console for the names of
the overlays and windows.";

/// The options Mallet was started with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    /// The map to open.
    pub path: Option<PathBuf>,
    /// `--debug` or `--no-debug`, when given.
    pub debug: Option<bool>,
    /// The debug overlays to start with, by name.
    pub overlays: Vec<String>,
    /// The debug windows to start with, by name.
    pub windows: Vec<String>,
    /// Whether the log takes in details meant for developers.
    pub verbose: bool,
}

/// What the arguments ask for.
#[derive(Debug, PartialEq, Eq)]
enum Request {
    Start(Launch),
    Help,
    Version,
}

impl Launch {
    /// Whether debug mode was asked for by name, not just turned on by the terminal.
    pub fn asks_for_debug(&self) -> bool {
        self.debug == Some(true) || !self.overlays.is_empty() || !self.windows.is_empty()
    }
}

/// Reads the arguments after the program's name.
fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Request, String> {
    let mut launch = Launch::default();
    let mut arguments = arguments.into_iter();
    let mut options = true;
    while let Some(argument) = arguments.next() {
        let text = argument.to_string_lossy().into_owned();
        if !options || !text.starts_with('-') {
            launch.path.get_or_insert_with(|| PathBuf::from(argument));
            continue;
        }
        let (name, joined) = match text.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (text.as_str(), None),
        };
        match name {
            "--" => options = false,
            "-h" | "--help" => return Ok(Request::Help),
            "-V" | "--version" => return Ok(Request::Version),
            "--debug" => launch.debug = Some(true),
            "--no-debug" => launch.debug = Some(false),
            "--verbose" => launch.verbose = true,
            "--overlays" | "--windows" => {
                let names = joined
                    .or_else(|| arguments.next().map(|value| value.to_string_lossy().into_owned()))
                    .ok_or_else(|| format!("{name} needs names after it, such as {name} a,b"))?;
                let list = if name == "--overlays" { &mut launch.overlays } else { &mut launch.windows };
                list.extend(names.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned));
            }
            _ => return Err(format!("Mallet has no option {name}. mallet --help lists them.")),
        }
    }
    Ok(Request::Start(launch))
}

/// Whether debug mode starts on: an option decides first, then `MALLET_DEBUG`, then
/// whether Mallet was started from a terminal.
fn starts_on(launch: &Launch, variable: Option<&str>, terminal: bool) -> bool {
    if launch.debug == Some(false) {
        return false;
    }
    if launch.asks_for_debug() {
        return true;
    }
    match variable.map(str::trim) {
        Some("0" | "off" | "false") => false,
        Some(value) if !value.is_empty() => true,
        _ => terminal,
    }
}

/// Whether Mallet was started from a terminal, whose window it can then print to.
fn from_terminal() -> bool {
    #[cfg(windows)]
    if super::terminal::attach() {
        return true;
    }
    use std::io::IsTerminal;
    std::io::stderr().is_terminal()
}

/// Reads the options, finds the terminal Mallet was started from and turns debug mode on
/// or off. `--help`, `--version` and options Mallet does not know end the program here.
///
/// Unknown options only end it in a terminal: started any other way, nobody would see why
/// no window came up.
pub fn begin() -> Launch {
    let terminal = from_terminal();
    let launch = match parse(std::env::args_os().skip(1)) {
        Ok(Request::Start(launch)) => launch,
        Ok(Request::Help) => {
            println!("{HELP}");
            std::process::exit(0);
        }
        Ok(Request::Version) => {
            println!("Mallet {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        Err(error) if terminal => {
            eprintln!("{error}");
            std::process::exit(2);
        }
        Err(_) => Launch::default(),
    };
    let variable = std::env::var("MALLET_DEBUG").ok();
    super::set_on(starts_on(&launch, variable.as_deref(), terminal));
    log::install(launch.verbose);
    if super::on() {
        let version = env!("CARGO_PKG_VERSION");
        let build = if cfg!(debug_assertions) { "debug" } else { "release" };
        log::info(
            "debug",
            format!("Mallet {version} ({build} build), debug mode on. mallet --no-debug starts without it."),
        );
    }
    launch
}

/// Has the unsaved maps of `editor` copied to the autosave folder when the terminal Mallet
/// was started from closes, which ends Mallet too.
#[cfg(windows)]
pub fn protect_maps(editor: &std::sync::Arc<std::sync::Mutex<crate::editor::Editor>>) {
    super::terminal::protect(editor);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(arguments: &[&str]) -> Result<Request, String> {
        parse(arguments.iter().map(OsString::from))
    }

    fn started(arguments: &[&str]) -> Launch {
        match read(arguments) {
            Ok(Request::Start(launch)) => launch,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_map_opens_with_and_without_options() {
        assert_eq!(started(&["a b.vmf"]).path, Some(PathBuf::from("a b.vmf")));
        let launch = started(&["--debug", "--overlays", "chunks, bounds", "--windows=timings", "a.vmf"]);
        assert_eq!(launch.path, Some(PathBuf::from("a.vmf")));
        assert_eq!(launch.debug, Some(true));
        assert_eq!(launch.overlays, ["chunks", "bounds"]);
        assert_eq!(launch.windows, ["timings"]);
        assert_eq!(started(&["--", "-odd.vmf"]).path, Some(PathBuf::from("-odd.vmf")));
    }

    #[test]
    fn unknown_options_are_refused() {
        assert!(read(&["--nonsense"]).is_err());
        assert!(read(&["--overlays"]).is_err());
        assert_eq!(read(&["--help"]), Ok(Request::Help));
        assert_eq!(read(&["-V"]), Ok(Request::Version));
    }

    #[test]
    fn options_come_before_the_variable_and_the_terminal() {
        let plain = Launch::default();
        assert!(starts_on(&plain, None, true));
        assert!(!starts_on(&plain, None, false));
        assert!(!starts_on(&plain, Some("0"), true));
        assert!(starts_on(&plain, Some("1"), false));
        assert!(starts_on(&started(&["--debug"]), Some("0"), false));
        assert!(!starts_on(&started(&["--no-debug", "--overlays", "a"]), Some("1"), true));
    }
}
