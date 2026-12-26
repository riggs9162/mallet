//! The console's commands. None of them saves a map, closes one or writes over a file.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use glam::DVec3;

use super::super::Command;
use super::{entries, log, state};
use crate::editor::{Editor, PickMode, Tool, MAX_GRID, MIN_GRID};

/// The most steps one `undo` or `redo` takes.
const MOST_STEPS: usize = 1000;
/// How far from the middle of the map the camera can be put.
const FARTHEST: f64 = 1_000_000.0;

pub const COMMANDS: &[Command] = &[
    Command {
        name: "camera",
        arguments: "[x y z [pitch yaw]]",
        about: "Show or set where the 3D camera is and looks; a pitch above 0 looks up",
    },
    Command {
        name: "clear",
        arguments: "",
        about: "Empty the console; savelog still writes everything",
    },
    Command {
        name: "deselect",
        arguments: "",
        about: "Clear the selection",
    },
    Command {
        name: "grid",
        arguments: "[size]",
        about: "Show or set the grid size: 1, 2, 4 and so on up to 512",
    },
    Command {
        name: "note",
        arguments: "<text>",
        about: "Write a line of your own to the log, to find a moment again",
    },
    Command {
        name: "open",
        arguments: "<map>",
        about: "Open a map in a tab, or go to its tab when it is open",
    },
    Command {
        name: "pick",
        arguments: "[groups|objects|solids]",
        about: "Show or set what a click selects",
    },
    Command {
        name: "redo",
        arguments: "[steps]",
        about: "Redo what was undone",
    },
    Command {
        name: "savelog",
        arguments: "<file>",
        about: "Write the log to a new file",
    },
    Command {
        name: "snap",
        arguments: "[on|off]",
        about: "Turn snapping to the grid on or off",
    },
    Command {
        name: "state",
        arguments: "",
        about: "List what the State window shows",
    },
    Command {
        name: "tab",
        arguments: "<number>",
        about: "Go to a map's tab, by its number in tabs",
    },
    Command {
        name: "tabs",
        arguments: "",
        about: "List the open maps; * has unsaved changes",
    },
    Command {
        name: "tool",
        arguments: "[name]",
        about: "Show the tool in use, or switch to another",
    },
    Command {
        name: "undo",
        arguments: "[steps]",
        about: "Undo the latest changes",
    },
];

/// The names of the tools.
pub const TOOLS: [(&str, Tool); 11] = [
    ("select", Tool::Select),
    ("camera", Tool::Camera),
    ("magnify", Tool::Magnify),
    ("block", Tool::Block),
    ("entity", Tool::Entity),
    ("texture", Tool::Texture),
    ("clip", Tool::Clip),
    ("vertex", Tool::Vertex),
    ("overlay", Tool::Overlay),
    ("decal", Tool::Decal),
    ("cordon", Tool::Cordon),
];

/// The names of what a click selects.
pub const PICKS: [(&str, PickMode); 3] = [
    ("groups", PickMode::Groups),
    ("objects", PickMode::Objects),
    ("solids", PickMode::Solids),
];

/// The name of a value in [`TOOLS`] or [`PICKS`].
pub fn name_of<T: PartialEq>(names: &[(&'static str, T)], value: T) -> &'static str {
    names
        .iter()
        .find(|(_, named)| *named == value)
        .map_or("?", |(name, _)| *name)
}

/// The value called `name` in any case, or an error with the names there are.
fn named<T: Copy>(names: &[(&'static str, T)], name: &str) -> Result<T, String> {
    let found = names.iter().find(|(known, _)| known.eq_ignore_ascii_case(name));
    found.map(|(_, value)| *value).ok_or_else(|| {
        let known: Vec<&str> = names.iter().map(|(name, _)| *name).collect();
        format!("There is no \"{name}\". There are: {}", known.join(", "))
    })
}

/// Runs a command of [`COMMANDS`].
pub fn run(command: &str, arguments: &[&str], editor: &mut Editor) -> Result<String, String> {
    match (command, arguments) {
        ("camera", _) => camera(arguments, editor),
        ("deselect", []) => {
            editor.clear_selection();
            Ok("Nothing is selected".to_owned())
        }
        ("grid", []) => Ok(format!("The grid is {}", editor.grid)),
        ("grid", [size]) => {
            editor.grid = grid_size(size)?;
            Ok(format!("The grid is {}", editor.grid))
        }
        ("note", [_, ..]) => {
            log::info("note", arguments.join(" "));
            Ok(String::new())
        }
        ("open", [_, ..]) => open(&path(arguments), editor),
        ("pick", []) => Ok(format!("A click selects {}", name_of(&PICKS, editor.pick_mode))),
        ("pick", [name]) => {
            editor.set_pick_mode(named(&PICKS, name)?);
            Ok(format!("A click selects {}", name_of(&PICKS, editor.pick_mode)))
        }
        ("undo" | "redo", [] | [_]) => step(command == "redo", arguments.first().copied(), editor),
        ("savelog", [_, ..]) => save_log(&path(arguments)),
        ("snap", [] | ["on" | "off"]) => {
            if let [wanted] = arguments {
                editor.snap_to_grid = *wanted == "on";
            }
            let on = if editor.snap_to_grid { "on" } else { "off" };
            Ok(format!("Snapping to the grid is {on}"))
        }
        ("state", []) => Ok(state::text(editor)),
        ("tab", [number]) => {
            let count = editor.tabs().len();
            let index = number.parse().ok().and_then(|number: usize| number.checked_sub(1));
            let index = index
                .filter(|index| *index < count)
                .ok_or_else(|| format!("There is no tab {number}. There are {count}."))?;
            editor.switch_tab(index)?;
            Ok(tabs(editor))
        }
        ("tabs", []) => Ok(tabs(editor)),
        ("tool", []) => Ok(format!("The tool is {}", name_of(&TOOLS, editor.tool))),
        ("tool", [name]) => {
            editor.set_tool(named(&TOOLS, name)?);
            Ok(String::new())
        }
        _ => {
            let known = COMMANDS.iter().find(|known| known.name == command);
            let arguments = known.map_or("", |known| known.arguments);
            Err(format!("Use: {command} {arguments}").trim_end().to_owned())
        }
    }
}

/// The path the arguments make, which can have spaces and quotes around it. It is made
/// whole, as a map's tab and the recent maps keep it.
fn path(arguments: &[&str]) -> PathBuf {
    let path = PathBuf::from(arguments.join(" ").trim_matches('"'));
    std::path::absolute(&path).unwrap_or(path)
}

/// The numbers in the arguments, with spaces, commas or both between them.
fn numbers(arguments: &[&str]) -> Result<Vec<f64>, String> {
    let words = arguments.iter().flat_map(|word| word.split(','));
    let number = |word: &str| {
        let number = word.parse().ok().filter(|number: &f64| number.is_finite());
        number.ok_or_else(|| format!("\"{word}\" is not a number"))
    };
    words.filter(|word| !word.is_empty()).map(number).collect()
}

fn grid_size(text: &str) -> Result<f64, String> {
    let size = text.parse::<u32>().ok().filter(|size| size.is_power_of_two());
    size.map(f64::from)
        .filter(|size| (MIN_GRID..=MAX_GRID).contains(size))
        .ok_or_else(|| format!("The grid can be 1, 2, 4 and so on up to {MAX_GRID}, not {text}"))
}

/// Shows the camera's place the way `camera` takes it, after moving it when asked to.
fn camera(arguments: &[&str], editor: &mut Editor) -> Result<String, String> {
    let camera = &mut editor.camera;
    let numbers = numbers(arguments)?;
    match *numbers.as_slice() {
        [] => {}
        [x, y, z] | [x, y, z, _, _] => {
            let position = DVec3::new(x, y, z);
            if position.abs().max_element() > FARTHEST {
                return Err(format!("The camera can go no farther than {FARTHEST} from the middle"));
            }
            camera.set_view(position, position);
            if let [.., pitch, yaw] = *numbers.as_slice() {
                if numbers.len() == 5 {
                    camera.set_pitch(pitch);
                    camera.set_yaw(yaw.rem_euclid(360.0));
                }
            }
        }
        _ => return Err("Use: camera [x y z [pitch yaw]]".to_owned()),
    }
    let DVec3 { x, y, z } = camera.position;
    let yaw = camera.yaw.rem_euclid(360.0);
    Ok(format!("camera {x:.2} {y:.2} {z:.2} {:.2} {yaw:.2}", camera.pitch))
}

/// Opens a map in a tab of its own. When that fails, the tab in front before is there again.
fn open(path: &Path, editor: &mut Editor) -> Result<String, String> {
    if !path.is_file() {
        return Err(format!("There is no file {}", path.display()));
    }
    let before = editor.active_tab_id();
    editor.open_in_tab(path).inspect_err(|_| {
        let index = editor.tabs().iter().position(|tab| tab.id == before);
        if let Some(index) = index {
            let _ = editor.switch_tab(index);
        }
    })?;
    Ok(String::new())
}

fn tabs(editor: &Editor) -> String {
    let front = editor.active_tab();
    let line = |(index, tab): (usize, crate::editor::TabInfo)| {
        let mark = if index == front { '>' } else { ' ' };
        let unsaved = if tab.dirty { "*" } else { "" };
        format!("{mark} {:>2}  {}{unsaved}  {}", index + 1, tab.title, tab.path)
    };
    let lines: Vec<String> = editor.tabs().into_iter().enumerate().map(line).collect();
    format!("Open maps:\n{}", lines.join("\n"))
}

/// Undoes or redoes `count` steps, or one.
fn step(redo: bool, count: Option<&str>, editor: &mut Editor) -> Result<String, String> {
    let count = match count {
        Some(count) => count
            .parse()
            .ok()
            .filter(|count| (1..=MOST_STEPS).contains(count))
            .ok_or_else(|| format!("The steps can be 1 to {MOST_STEPS}, not {count}"))?,
        None => 1,
    };
    let mut done = 0;
    while done < count && if redo { editor.redo()? } else { editor.undo()? } {
        done += 1;
    }
    let verb = if redo { "Redid" } else { "Undid" };
    Ok(match done {
        0 => format!("There is nothing to {}", if redo { "redo" } else { "undo" }),
        1 => format!("{verb} 1 step"),
        _ => format!("{verb} {done} steps"),
    })
}

/// Writes every entry the log keeps to a file that must not be there yet.
fn save_log(path: &Path) -> Result<String, String> {
    let failed = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => format!("{} is there already. Choose another name.", path.display()),
        _ => format!("Could not write {}: {error}", path.display()),
    };
    let entries = log::since(0);
    let mut text = String::new();
    for entry in &entries {
        text.push_str(&entries::written(entry));
        text.push('\n');
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(failed)?;
    file.write_all(text.as_bytes()).map_err(failed)?;
    Ok(format!("Wrote {} entries to {}", entries.len(), path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_map() -> Editor {
        let mut editor = Editor::default();
        editor.new_map();
        editor
    }

    fn run_line(line: &str, editor: &mut Editor) -> Result<String, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        run(words[0], &words[1..], editor)
    }

    #[test]
    fn camera_takes_its_own_answer() {
        let mut editor = with_map();
        let answer = run_line("camera 1, 2,3.5 -100 -90", &mut editor).unwrap();
        assert_eq!(answer, "camera 1.00 2.00 3.50 -90.00 270.00");
        editor.camera.set_yaw(0.0);
        assert_eq!(run_line(&answer, &mut editor).unwrap(), answer);
        run_line("camera 5 6 7", &mut editor).unwrap();
        assert_eq!(editor.camera.position, DVec3::new(5.0, 6.0, 7.0));
        assert_eq!(editor.camera.yaw, 270.0);
        for wrong in ["camera 1", "camera 1 2 3 4", "camera 1 2 nan", "camera 1 2 1e9", "camera a b c"] {
            assert!(run_line(wrong, &mut editor).is_err(), "{wrong}");
        }
        assert_eq!(editor.camera.position, DVec3::new(5.0, 6.0, 7.0));
    }

    #[test]
    fn names_and_sizes_are_checked() {
        let mut editor = with_map();
        run_line("tool Clip", &mut editor).unwrap();
        assert_eq!(editor.tool, Tool::Clip);
        assert!(run_line("tool hammer", &mut editor).is_err());
        run_line("grid 16", &mut editor).unwrap();
        for wrong in ["grid 0", "grid 3", "grid 1024", "grid -4", "grid x"] {
            assert!(run_line(wrong, &mut editor).is_err(), "{wrong}");
        }
        assert_eq!(editor.grid, 16.0);
        run_line("pick solids", &mut editor).unwrap();
        assert_eq!(editor.pick_mode, PickMode::Solids);
        run_line("snap off", &mut editor).unwrap();
        assert!(!editor.snap_to_grid);
        assert_eq!(run_line("snap maybe", &mut editor), Err("Use: snap [on|off]".to_owned()));
    }

    #[test]
    fn paths_can_have_spaces_and_become_whole() {
        let folder = std::env::current_dir().unwrap();
        assert_eq!(path(&["\"my", "map.vmf\""]), folder.join("my map.vmf"));
        let whole = folder.join("a.vmf");
        assert_eq!(path(&[whole.to_str().unwrap()]), whole);
    }

    #[test]
    fn undo_and_redo_say_how_far_they_got() {
        let mut editor = with_map();
        for x in [0.0, 128.0] {
            let corner = DVec3::new(x, 0.0, 0.0);
            editor.create_block(corner, corner + DVec3::splat(64.0)).unwrap();
        }
        let steps = |editor: &Editor| editor.document.as_ref().unwrap().history.undo_steps();
        assert_eq!(steps(&editor), 2);
        run_line("undo 1000", &mut editor).unwrap();
        assert_eq!(steps(&editor), 0);
        assert_eq!(run_line("undo", &mut editor).unwrap(), "There is nothing to undo");
        run_line("redo 1000", &mut editor).unwrap();
        assert_eq!(steps(&editor), 2);
        assert!(run_line("undo 0", &mut editor).is_err());
    }

    #[test]
    fn opening_never_replaces_a_map_and_a_failure_changes_nothing() {
        let folder = std::env::temp_dir().join(format!("mallet console {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let broken = folder.join("broken.vmf");
        std::fs::write(&broken, "world {").unwrap();
        let good = folder.join("good map.vmf");
        std::fs::write(&good, "world { \"id\" \"1\" \"classname\" \"worldspawn\" }").unwrap();
        let mut editor = with_map();
        editor.create_block(DVec3::ZERO, DVec3::splat(64.0)).unwrap();
        let front = editor.active_tab_id();
        assert!(run_line("open nothing.vmf", &mut editor).is_err());
        assert!(run_line(&format!("open {}", broken.display()), &mut editor).is_err());
        assert_eq!((editor.tabs().len(), editor.active_tab_id()), (1, front));
        run_line(&format!("open \"{}\"", good.display()), &mut editor).unwrap();
        assert_eq!(editor.tabs().len(), 2);
        assert!(editor.tabs()[0].dirty);
        run_line("tab 1", &mut editor).unwrap();
        assert_eq!(editor.active_tab_id(), front);
        assert!(run_line("tab 3", &mut editor).is_err());
        assert!(run_line("tab 0", &mut editor).is_err());
        let log = folder.join("the log.txt");
        run_line(&format!("savelog {}", log.display()), &mut editor).unwrap();
        let again = run_line(&format!("savelog {}", good.display()), &mut editor);
        assert!(again.is_err_and(|error| error.contains("already")));
        assert!(std::fs::read_to_string(&good).unwrap().contains("worldspawn"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
