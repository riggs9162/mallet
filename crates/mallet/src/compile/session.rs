//! The editor's side of compiling: picking the programs, saving the map, queueing and
//! cancelling compiles, and reacting when one ends (log file, leak line, the next one).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use glam::DVec3;

use super::{plan, save_presets, CompileRequest, Context, Outcome, Preset, Step, StepKind};
use crate::config::{self, ToolKind};
use crate::document::{Document, MapFormat};
use crate::editor::Editor;
use crate::leak::read_pointfile;

/// The default folder beside a `.mallet` map that holds the VMF copy its compiles read.
pub const COMPILE_FOLDER: &str = "mallet_compile";

/// The name a leak check's compile goes by in the compile window.
const LEAK_CHECK_NAME: &str = "Leak check";
/// What is added to the map's name for the copy a leak check compiles.
const LEAK_CHECK_SUFFIX: &str = "_leakcheck";
/// The files a leak check's copy leaves behind, by extension.
const LEAK_CHECK_LEFTOVERS: [&str; 5] = ["vmf", "bsp", "prt", "log", "lin"];

/// VBSP options a leak check leaves out, as they skip the leak check or need a BSP that
/// the copy does not have.
const LEAK_CHECK_DROPPED: [&str; 3] = ["-onlyents", "-onlyprops", "-noleaktest"];

/// The VBSP step a leak check runs: the one of the preset used last, when it has one, so
/// the same program and options are used, without the options that would skip the check.
/// It never continues on error, so a missing VBSP is reported instead of skipped.
fn leak_check_step(own: Option<&Step>) -> Step {
    let mut step = own.cloned().unwrap_or_else(|| Step::new(StepKind::Vbsp));
    step.enabled = true;
    step.continue_on_error = false;
    step.options
        .retain(|option| !LEAK_CHECK_DROPPED.contains(&option.flag.as_str()));
    step.extra_args = step
        .extra_args
        .split_whitespace()
        .filter(|arg| !LEAK_CHECK_DROPPED.contains(arg))
        .collect::<Vec<_>>()
        .join(" ");
    step
}

/// The copy of a map a leak check compiles: beside the VMF the compilers read, with
/// [`LEAK_CHECK_SUFFIX`] added to its name.
fn leak_check_vmf(vmf: &Path) -> PathBuf {
    let stem = vmf.file_stem().unwrap_or_default().to_string_lossy();
    vmf.with_file_name(format!("{stem}{LEAK_CHECK_SUFFIX}.vmf"))
}

/// A compile that has just ended, as [`Editor::poll_compile`] reports it once.
pub struct FinishedCompile {
    pub id: u64,
    pub outcome: Outcome,
    /// Whether the Leak panel shows what a leak check found, so the compile window need not.
    pub leak_shown: bool,
}

impl Editor {
    /// The program used for a tool: the one chosen in Mallet Options, or the best one
    /// found next to the game, in an install the game borrows its tools from, or beside
    /// the tools chosen there.
    pub fn tool_path(&self, tool: ToolKind) -> Option<PathBuf> {
        self.config
            .tools
            .get(tool)
            .filter(|path| !path.as_os_str().is_empty())
            .cloned()
            .or_else(|| self.tool_candidates(tool).into_iter().next())
    }

    /// Every copy of a tool found on this computer, best first.
    pub fn tool_candidates(&self, tool: ToolKind) -> Vec<PathBuf> {
        tool.candidates(self.game_dir(), &self.tool_roots, &self.config.tools.folders())
    }

    /// The variables the programs of a compile are given. Off Windows that is the Steam
    /// folder, as `STEAM_PATH`, which the Tools++ compilers read to find the games a
    /// `gameinfo.txt` mounts by app id and otherwise take to be `~/.steam/steam`. A
    /// `STEAM_PATH` set outside Mallet is left alone.
    fn compile_environment(&self) -> Vec<(String, PathBuf)> {
        if cfg!(windows) || std::env::var_os("STEAM_PATH").is_some() {
            return Vec::new();
        }
        let chosen = self.config.steam_dir.clone().into_iter();
        chosen
            .chain(crate::config::default_steam_dirs())
            .find(|dir| dir.join("steamapps").is_dir())
            .map(|dir| ("STEAM_PATH".to_owned(), dir))
            .into_iter()
            .collect()
    }

    /// What a compile of the open map would be about, or why it cannot run. The
    /// compilers read VMF only, so a `.mallet` map is compiled from a VMF copy in a
    /// folder beside it (`mallet_compile` unless Mallet Options names another), which
    /// [`Editor::start_compile`] writes; the BSP and logs land there too.
    pub fn compile_context(&self) -> Result<Context, String> {
        let vmf = self.compile_vmf_path()?;
        let game_dir = self
            .game_dir()
            .map(|dir| dir.components().collect::<PathBuf>())
            .ok_or("choose a game folder first (Edit > Mallet Options > Game)")?;
        let document = self.document.as_ref();
        Ok(Context {
            map_file: document
                .and_then(|document| document.path.clone())
                .unwrap_or_else(|| vmf.clone()),
            cordoned: document.is_some_and(Document::cordoned),
            vmf,
            game_dir,
        })
    }

    /// The VMF the compilers read for the open map: the map itself, or its copy in the
    /// compile folder for a `.mallet` map and for any map with a cordon in effect,
    /// since the map's own file always holds the whole map.
    pub fn compile_vmf_path(&self) -> Result<PathBuf, String> {
        let document = self.document.as_ref().ok_or("no map is open")?;
        let path = document
            .path
            .clone()
            .ok_or("save the map first, so the compilers have a map to read")?;
        let vmf = match document.format() {
            MapFormat::Vmf if !document.cordoned() => path,
            MapFormat::Vmf | MapFormat::Mallet => {
                let name = path.file_stem().unwrap_or_default();
                let folder = path
                    .parent()
                    .unwrap_or(Path::new(""))
                    .join(self.config.compile.folder_name());
                folder.join(name).with_extension("vmf")
            }
        };
        Ok(vmf)
    }

    pub fn preset(&self, name: &str) -> Option<&Preset> {
        self.compile_presets
            .iter()
            .find(|preset| preset.name.eq_ignore_ascii_case(name))
    }

    /// The command each enabled step of a preset would run, or why one cannot.
    pub fn preview_preset(&self, preset: &Preset) -> Result<Vec<String>, String> {
        let context = self.compile_context()?;
        let steps = plan(preset, &context, &|tool| self.tool_path(tool))?;
        Ok(steps.iter().map(|step| step.action.display()).collect())
    }

    pub fn compile_running(&self) -> bool {
        self.compiles.is_running()
    }

    /// Saves the map if needed and compiles it with a preset, once the compiles asked for
    /// before it have ended. Returns the compile's id in [`Editor::compiles`].
    pub fn start_compile(&mut self, preset_name: &str) -> Result<u64, String> {
        let preset = self
            .preset(preset_name)
            .cloned()
            .ok_or_else(|| format!("there is no preset named \"{preset_name}\""))?;
        self.start_compile_with(&preset, true)
    }

    /// Map > Check for Leaks: runs only VBSP, which takes seconds and traces a leak line
    /// when the map leaks. It reads a copy of the map as it is now, saved or not, written
    /// beside the VMF the compilers read so instances are found the same way, and leaves
    /// that VMF's BSP alone. The preset used last lends its VBSP step, and stays the one
    /// Compile Again uses. As it is so quick, it goes ahead of the compiles that wait.
    pub fn start_leak_check(&mut self) -> Result<u64, String> {
        let real = self.compile_context()?;
        let copy = leak_check_vmf(&real.vmf);
        let document = self.document.as_ref().ok_or("no map is open")?;
        let file = document.path.clone().unwrap_or_else(|| real.vmf.clone());
        let bytes = document.compile_copy(&copy);
        let vbsp = leak_check_step(
            self.compile_presets
                .iter()
                .find(|preset| preset.name == self.config.compile.last_preset)
                .and_then(|preset| preset.steps.iter().find(|step| step.kind == StepKind::Vbsp)),
        );
        let preset = Preset {
            name: LEAK_CHECK_NAME.to_owned(),
            description: "Runs only VBSP, to see whether the map leaks.".to_owned(),
            steps: vec![vbsp],
        };
        let context = Context {
            vmf: copy.clone(),
            game_dir: real.game_dir.clone(),
            map_file: real.map_file.clone(),
            cordoned: real.cordoned,
        };
        let steps = plan(&preset, &context, &|tool| self.tool_path(tool))?;
        let notes = self.leak_check_notes();
        let request = CompileRequest {
            file,
            map: real.map_name(),
            preset: preset.name,
            steps,
            pointfile: copy.with_extension("lin"),
            copy: Some((copy, bytes)),
            low_priority: self.config.compile.low_priority,
            max_lines: self.config.compile.line_limit(),
            notes,
            environment: self.compile_environment(),
        };
        Ok(self.queue_compile(request, true, format!("Checking {} for leaks", real.map_name())))
    }

    /// Puts a compile in the queue, which starts it at once when nothing else is running.
    /// `started` is the status line for that; a compile that has to wait says so instead.
    fn queue_compile(&mut self, request: CompileRequest, first: bool, started: String) -> u64 {
        let (title, preset) = (request.title(), request.preset.clone());
        let id = self.compiles.add(request, first);
        self.start_next_compile();
        self.message = match self.compiles.place(id) {
            None => started,
            Some(1) => format!("Queued {title} with {preset}: it is next"),
            Some(place) => format!("Queued {title} with {preset}: number {place} in the queue"),
        };
        id
    }

    /// Starts the next compile that waits, when none is running. Returns its map's name.
    fn start_next_compile(&mut self) -> Option<String> {
        self.compiles.start_next().map(|job| job.lock().title())
    }

    /// Whether the map in `file` is the one being edited.
    pub fn is_open_map(&self, file: &Path) -> bool {
        self.document.as_ref().and_then(|document| document.path.as_deref()) == Some(file)
    }

    /// Brings the tab of the map in `file` to the front, or says why it cannot.
    pub fn show_compiled_map(&mut self, file: &Path) -> Result<(), String> {
        if self.is_open_map(file) {
            return Ok(());
        }
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let tab = self
            .tab_of_path(file)
            .ok_or_else(|| format!("{name} is not open. Open it to see the place"))?;
        self.switch_tab(tab)
    }

    /// Tidies up after a leak check: moves its pointfile to where VBSP puts the map's own,
    /// so it is found again when the map is opened, and deletes the copy and what VBSP
    /// wrote for it. Returns where the pointfile is now.
    fn finish_leak_check(copy_pointfile: &Path) -> PathBuf {
        let stem = copy_pointfile.file_stem().unwrap_or_default().to_string_lossy();
        let own = copy_pointfile.with_file_name(format!("{}.lin", stem.trim_end_matches(LEAK_CHECK_SUFFIX)));
        let shown = if copy_pointfile.is_file() && fs::rename(copy_pointfile, &own).is_ok() {
            own
        } else {
            copy_pointfile.to_owned()
        };
        for extension in LEAK_CHECK_LEFTOVERS {
            let leftover = copy_pointfile.with_extension(extension);
            if leftover != shown {
                let _ = fs::remove_file(leftover);
            }
        }
        shown
    }

    /// Whether compiling the open map saves it first: it has unsaved changes and a file,
    /// and Mallet Options say so.
    pub fn compile_saves_first(&self) -> bool {
        let dirty = self.document.as_ref().is_some_and(|document| document.dirty);
        dirty && self.config.compile.save_before && !self.is_untitled()
    }

    /// Queues a compile with a preset; `remember` makes it the one Compile Again uses. All
    /// it needs from the map is taken now, so its tab may be closed before its turn. Only a
    /// map the compilers read directly is read from its file when the turn comes.
    fn start_compile_with(&mut self, preset: &Preset, remember: bool) -> Result<u64, String> {
        if self.compile_saves_first() {
            self.save(None)?;
        }
        let context = self.compile_context()?;
        let steps = plan(&preset, &context, &|tool| self.tool_path(tool))?;
        let pointfile = context.vmf.with_extension("lin");
        let notes = if preset
            .steps
            .iter()
            .any(|step| step.enabled && step.kind == StepKind::Vbsp)
        {
            self.leak_check_notes()
        } else {
            Vec::new()
        };
        if !self.compile_running() {
            self.clear_pointfile();
        }
        let file = self
            .document
            .as_ref()
            .and_then(|document| document.path.clone())
            .unwrap_or_else(|| context.vmf.clone());
        let request = CompileRequest {
            file,
            map: context.map_name(),
            preset: preset.name.clone(),
            steps,
            copy: self.compile_copy(&context),
            pointfile,
            low_priority: self.config.compile.low_priority,
            max_lines: self.config.compile.line_limit(),
            notes,
            environment: self.compile_environment(),
        };
        if remember && self.config.compile.last_preset != preset.name {
            self.config.compile.last_preset = preset.name.clone();
            let _ = self.config.save();
        }
        let cordoned = self.document.as_ref().is_some_and(Document::cordoned);
        let started = format!(
            "Compiling {} with {}{}",
            context.map_name(),
            preset.name,
            if cordoned { ", inside the cordons only" } else { "" }
        );
        Ok(self.queue_compile(request, false, started))
    }

    /// The VMF the compilers read and its file, when that is not the map's own: for a
    /// `.mallet` map, and for a map with a cordon in effect, which is cut down to its
    /// cordons. The copy is of the map as it is now, saved or not.
    fn compile_copy(&self, context: &Context) -> Option<(PathBuf, Vec<u8>)> {
        self.document
            .as_ref()
            .filter(|document| document.format() == MapFormat::Mallet || document.cordoned())
            .map(|document| (context.vmf.clone(), document.compile_copy(&context.vmf)))
    }

    /// Problems VBSP's leak check will have, found before compiling: it needs a point
    /// entity inside the map, and skips any at exactly 0 0 0.
    pub fn leak_check_notes(&self) -> Vec<(String, Option<DVec3>)> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        let origins: Vec<(String, DVec3)> = document
            .vmf
            .entities()
            .filter(|entity| entity.solids().next().is_none())
            .filter_map(|entity| Some((entity.classname().to_owned(), entity.origin()?)))
            .collect();
        if origins.iter().any(|(_, origin)| *origin != DVec3::ZERO) {
            return Vec::new();
        }
        match origins.first() {
            None => vec![(
                concat!(
                    "The map has no point entities. VBSP needs one inside the map, such as an ",
                    "info_player_start, or it reports a leak."
                )
                .to_owned(),
                None,
            )],
            Some((classname, _)) => vec![(
                format!(
                    "The {classname} is at exactly 0 0 0, which VBSP's leak check skips, and no other entity is \
                     placed, so VBSP will report a leak. Move it off the origin, even to 0 0 1."
                ),
                Some(DVec3::ZERO),
            )],
        }
    }

    /// Stops the running compile. The compiles that wait still get their turn.
    pub fn cancel_compile(&mut self) -> bool {
        let Some(job) = self.compiles.current().filter(|job| job.is_running()) else {
            return false;
        };
        job.cancel();
        let title = job.lock().title();
        self.message = format!("Cancelling the compile of {title}");
        true
    }

    /// Reacts once to a compile that has just ended: writes its log, shows the leak line,
    /// reports the outcome and starts the next compile that waits. A compile that failed or
    /// was cancelled does not hold up the ones after it. Returns the outcome the first time
    /// it is seen.
    pub fn poll_compile(&mut self) -> Option<FinishedCompile> {
        let job = self.compiles.current()?;
        let id = job.id();
        let (outcome, leaked, pointfile, log, file, map, errors, warnings, seconds, leak_check) = {
            let mut state = job.lock();
            if state.handled {
                return None;
            }
            let outcome = state.outcome.clone()?;
            state.handled = true;
            (
                outcome,
                state.leaked,
                state.pointfile.clone(),
                self.config
                    .compile
                    .keep_logs
                    .then(|| (state.log_text(), state.started_at)),
                state.file.clone(),
                state.map.clone(),
                state.errors(),
                state.warnings(),
                state.elapsed().as_secs_f32(),
                state.preset == LEAK_CHECK_NAME,
            )
        };
        if let Some((text, started_at)) = log {
            if let Some(folder) = config::data_dir().map(|dir| dir.join("logs")) {
                let stamp = started_at.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
                if fs::create_dir_all(&folder).is_ok() {
                    let _ = fs::write(folder.join(format!("{map}-{stamp}.log")), text);
                }
            }
        }
        let leak_points = (leaked && (self.config.compile.load_pointfile || leak_check))
            .then(|| read_pointfile(&pointfile))
            .flatten();
        let pointfile = if leak_check {
            Self::finish_leak_check(&pointfile)
        } else {
            pointfile
        };
        job.lock().pointfile = pointfile.clone();
        let here = self.is_open_map(&file);
        if here && !leaked && matches!(outcome, Outcome::Succeeded) {
            self.clear_pointfile();
        }
        self.message = match &outcome {
            Outcome::Succeeded if leak_check && !leaked => format!("{map} is sealed: VBSP found no leak"),
            Outcome::Succeeded | Outcome::Failed(_) if leak_check && leaked => format!("{map} leaks"),
            Outcome::Succeeded => format!(
                "Compiled {map} in {seconds:.1} s ({}, {})",
                crate::app::count(errors, "error"),
                crate::app::count(warnings, "warning")
            ),
            Outcome::Failed(error) => format!("Compile of {map} failed: {error}"),
            Outcome::Cancelled => format!("Compile of {map} cancelled"),
        };
        if leak_points.is_some() && !here {
            self.message = format!("{map} leaks. Switch to its tab and use Map > Load Pointfile to see where");
        } else if let Some(points) = leak_points {
            let outcome_message = std::mem::take(&mut self.message);
            self.show_leak(points, Some(pointfile), true);
            self.message = format!("{}. {}", outcome_message.trim_end_matches('.'), self.message);
        }
        if let Some(next) = self.start_next_compile() {
            self.message = format!("{}. Now compiling {next}", self.message.trim_end_matches('.'));
        }
        Some(FinishedCompile {
            id,
            outcome,
            leak_shown: leak_check && leaked && here && self.pointfile.is_some(),
        })
    }

    pub fn save_compile_presets(&mut self) {
        if let Err(error) = save_presets(&self.compile_presets) {
            self.message = format!("Could not save compile presets: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leak_check_drops_the_options_that_skip_it() {
        let mut own = Step::new(StepKind::Vbsp).with(&["-onlyents", "-nowater"]).disabled();
        own.extra_args = "-onlyprops -low".to_owned();
        let step = leak_check_step(Some(&own));
        assert!(step.enabled);
        assert!(step.option("-onlyents").is_none());
        assert!(step.option("-nowater").is_some());
        assert_eq!(step.extra_args, "-low");
        assert_eq!(leak_check_step(None).kind, StepKind::Vbsp);
        own.continue_on_error = true;
        assert!(!leak_check_step(Some(&own)).continue_on_error);
    }
}
