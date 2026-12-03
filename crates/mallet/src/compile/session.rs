//! The editor's side of compiling: picking the programs, saving the map, starting and
//! cancelling the job, and reacting when it ends (log file, leak line).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use glam::DVec3;

use super::{plan, save_presets, CompileJob, Context, Outcome, Preset, Step, StepKind};
use crate::config::{self, ToolKind};
use crate::document::MapFormat;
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

/// The copy of a map a leak check compiles: beside the VMF the compilers read, with
/// [`LEAK_CHECK_SUFFIX`] added to its name.
fn leak_check_vmf(vmf: &Path) -> PathBuf {
    let stem = vmf.file_stem().unwrap_or_default().to_string_lossy();
    vmf.with_file_name(format!("{stem}{LEAK_CHECK_SUFFIX}.vmf"))
}

impl Editor {
    /// The program used for a tool: the one chosen in Mallet Options, or the best one
    /// found next to the game.
    pub fn tool_path(&self, tool: ToolKind) -> Option<PathBuf> {
        self.config
            .tools
            .get(tool)
            .filter(|path| !path.as_os_str().is_empty())
            .cloned()
            .or_else(|| tool.candidates(self.game_dir()).into_iter().next())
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
        Ok(Context { vmf, game_dir })
    }

    /// The VMF the compilers read for the open map: the map itself, or for a `.mallet`
    /// map its copy in the compile folder.
    pub fn compile_vmf_path(&self) -> Result<PathBuf, String> {
        let document = self.document.as_ref().ok_or("no map is open")?;
        let path = document
            .path
            .clone()
            .ok_or("save the map first, so the compilers have a map to read")?;
        let vmf = match document.format() {
            MapFormat::Vmf => path,
            MapFormat::Mallet => {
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
        self.compile_job.as_ref().is_some_and(CompileJob::is_running)
    }

    /// Saves the map if needed and starts compiling it with a preset.
    pub fn start_compile(&mut self, preset_name: &str) -> Result<(), String> {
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
    /// Compile Again uses.
    pub fn start_leak_check(&mut self) -> Result<(), String> {
        if self.compile_running() {
            return Err("a compile is already running".to_owned());
        }
        let real = self.compile_context()?;
        let copy = leak_check_vmf(&real.vmf);
        if let Some(folder) = copy.parent() {
            fs::create_dir_all(folder).map_err(|error| format!("could not create {}: {error}", folder.display()))?;
        }
        let document = self.document.as_ref().ok_or("no map is open")?;
        document
            .export(&copy)
            .map_err(|error| format!("could not write {} for VBSP: {error}", copy.display()))?;
        let mut vbsp = Step::new(StepKind::Vbsp);
        if let Some(own) = self
            .compile_presets
            .iter()
            .find(|preset| preset.name == self.config.compile.last_preset)
            .and_then(|preset| preset.steps.iter().find(|step| step.kind == StepKind::Vbsp))
        {
            vbsp = own.clone();
            vbsp.enabled = true;
        }
        let preset = Preset {
            name: LEAK_CHECK_NAME.to_owned(),
            description: "Runs only VBSP, to see whether the map leaks.".to_owned(),
            steps: vec![vbsp],
        };
        let context = Context {
            vmf: copy.clone(),
            game_dir: real.game_dir.clone(),
        };
        let steps = plan(&preset, &context, &|tool| self.tool_path(tool))?;
        let notes = self.leak_check_notes();
        self.compile_job = Some(CompileJob::start(
            real.map_name(),
            preset.name,
            steps,
            copy.with_extension("lin"),
            self.config.compile.low_priority,
            self.config.compile.line_limit(),
            notes,
        ));
        self.message = format!("Checking {} for leaks", real.map_name());
        Ok(())
    }

    /// Tidies up after a leak check: moves its pointfile to where VBSP puts the map's own,
    /// so it is found again when the map is opened, and deletes the copy and what VBSP
    /// wrote for it. Returns where the pointfile is now.
    fn finish_leak_check(&self, copy_pointfile: &Path) -> PathBuf {
        let shown = match self.pointfile_path() {
            Some(own) if copy_pointfile.is_file() && fs::rename(copy_pointfile, &own).is_ok() => own,
            _ => copy_pointfile.to_owned(),
        };
        for extension in LEAK_CHECK_LEFTOVERS {
            let leftover = copy_pointfile.with_extension(extension);
            if leftover != shown {
                let _ = fs::remove_file(leftover);
            }
        }
        shown
    }

    /// Starts compiling with a preset; `remember` makes it the one Compile Again uses.
    fn start_compile_with(&mut self, preset: &Preset, remember: bool) -> Result<(), String> {
        if self.compile_running() {
            return Err("a compile is already running".to_owned());
        }
        let dirty = self.document.as_ref().is_some_and(|document| document.dirty);
        if dirty && self.config.compile.save_before && !self.is_untitled() {
            self.save(None)?;
        }
        let context = self.compile_context()?;
        let steps = plan(&preset, &context, &|tool| self.tool_path(tool))?;
        self.write_compile_copy(&context)?;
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
        self.clear_pointfile();
        self.compile_job = Some(CompileJob::start(
            context.map_name(),
            preset.name.clone(),
            steps,
            pointfile,
            self.config.compile.low_priority,
            self.config.compile.line_limit(),
            notes,
        ));
        if remember && self.config.compile.last_preset != preset.name {
            self.config.compile.last_preset = preset.name.clone();
            let _ = self.config.save();
        }
        self.message = format!("Compiling {} with {}", context.map_name(), preset.name);
        Ok(())
    }

    /// Writes the VMF the compilers read, when the map itself is a `.mallet` file. The copy
    /// is of the map as it is now, saved or not.
    fn write_compile_copy(&self, context: &Context) -> Result<(), String> {
        let Some(document) = &self.document else {
            return Ok(());
        };
        if document.format() != MapFormat::Mallet {
            return Ok(());
        }
        if let Some(folder) = context.vmf.parent() {
            fs::create_dir_all(folder).map_err(|error| format!("could not create {}: {error}", folder.display()))?;
        }
        document
            .export(&context.vmf)
            .map_err(|error| format!("could not write {} for the compilers: {error}", context.vmf.display()))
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

    pub fn cancel_compile(&mut self) -> bool {
        match &self.compile_job {
            Some(job) if job.is_running() => {
                job.cancel();
                self.message = "Cancelling the compile".to_owned();
                true
            }
            _ => false,
        }
    }

    /// Reacts once to a compile that has just ended: writes its log, shows the leak line
    /// and reports the outcome. Returns the outcome the first time it is seen.
    pub fn poll_compile(&mut self) -> Option<Outcome> {
        let job = self.compile_job.as_ref()?;
        let (outcome, leaked, pointfile, log, map, errors, warnings, seconds, leak_check) = {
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
            self.finish_leak_check(&pointfile)
        } else {
            pointfile
        };
        if leak_check && !leaked && matches!(outcome, Outcome::Succeeded) {
            self.clear_pointfile();
        }
        self.message = match &outcome {
            Outcome::Succeeded if leak_check && !leaked => format!("{map} is sealed: VBSP found no leak"),
            Outcome::Succeeded => format!(
                "Compiled {map} in {seconds:.1} s ({}, {})",
                crate::app::count(errors, "error"),
                crate::app::count(warnings, "warning")
            ),
            Outcome::Failed(error) => format!("Compile of {map} failed: {error}"),
            Outcome::Cancelled => format!("Compile of {map} cancelled"),
        };
        if let Some(points) = leak_points {
            let outcome_message = std::mem::take(&mut self.message);
            self.show_leak(points, Some(pointfile), true);
            self.message = format!("{}. {}", outcome_message.trim_end_matches('.'), self.message);
        }
        Some(outcome)
    }

    pub fn save_compile_presets(&mut self) {
        if let Err(error) = save_presets(&self.compile_presets) {
            self.message = format!("Could not save compile presets: {error}");
        }
    }
}
