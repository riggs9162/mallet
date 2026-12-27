//! What the compile window offers for a Workshop add-ons step besides its options: opening
//! the map's add-on settings and the finished add-ons, and marking add-ons as uploaded.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;

use super::compile_window::{count, open_folder};
use crate::compile::addons::{AddonJob, State};
use crate::compile::Step;

/// The option that holds the folder the step writes into.
const OUTPUT_OPTION: &str = "-output";

/// The add-ons that wait for their upload, as the state file named them when it was read.
#[derive(Clone)]
struct Waiting {
    file: PathBuf,
    written: Option<SystemTime>,
    addons: Result<Vec<String>, String>,
}

impl Waiting {
    /// Reads the state file again only when it changed, as the menu is drawn every frame.
    fn current(ui: &egui::Ui, file: &Path) -> Self {
        let id = egui::Id::new("addons_waiting_for_upload");
        let written = std::fs::metadata(file).and_then(|metadata| metadata.modified()).ok();
        let known = ui.data(|data| data.get_temp::<Self>(id));
        if let Some(known) = known.filter(|known| known.file == file && known.written == written) {
            return known;
        }
        let waiting = Self {
            file: file.to_owned(),
            written,
            addons: State::load(file).map(|state| state.to_upload()),
        };
        ui.data_mut(|data| data.insert_temp(id, waiting.clone()));
        waiting
    }
}

/// Opens a file with the program the system uses for its kind.
fn open_file(file: &Path) {
    let program = if cfg!(windows) { "explorer" } else { "xdg-open" };
    let _ = std::process::Command::new(program).arg(file).spawn();
}

fn mark_uploaded(file: &Path, names: &[String]) -> String {
    let marked = State::load(file).and_then(|mut state| {
        for name in names {
            state.mark_uploaded(name);
        }
        state.save(file)
    });
    match marked {
        Ok(()) => format!("Marked {} as uploaded", count(names.len(), "add-on")),
        Err(error) => error,
    }
}

/// Lets the user pick the folder the step writes into. Says whether they picked one.
fn pick_output(step: &mut Step, current: &Path) -> bool {
    let start = current.ancestors().find(|folder| folder.is_dir());
    let mut dialog = rfd::FileDialog::new().set_title("Folder for the add-ons");
    if let Some(start) = start {
        dialog = dialog.set_directory(start);
    }
    let Some(folder) = dialog.pick_folder() else {
        return false;
    };
    step.set_option(OUTPUT_OPTION, true);
    if let Some(option) = step.options.iter_mut().find(|option| option.flag == OUTPUT_OPTION) {
        option.value = folder.display().to_string();
    }
    true
}

/// Draws the buttons of an add-ons step. Gives a line for the status bar when one of them
/// did something, and sets `changed` when one changed the step.
pub(super) fn addon_buttons(
    ui: &mut egui::Ui,
    step: &mut Step,
    job: &AddonJob,
    running: bool,
    changed: &mut bool,
) -> Option<String> {
    let mut message = None;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                job.settings.is_file(),
                egui::Button::new(format!("{} Add-on settings", icon::GEAR)),
            )
            .on_hover_text(format!(
                "The groups, the size limit and the Workshop ids of this map:\n{}",
                job.settings.display()
            ))
            .on_disabled_hover_text("The first run of this step writes the settings file beside the map")
            .clicked()
        {
            open_file(&job.settings);
        }
        if ui
            .add_enabled(
                job.output.is_dir(),
                egui::Button::new(format!("{} Open add-ons", icon::FOLDER_OPEN)),
            )
            .on_hover_text(job.output.display().to_string())
            .on_disabled_hover_text("The first run of this step makes the folder")
            .clicked()
        {
            open_folder(&job.output);
        }
        if ui
            .button("Choose folder...")
            .on_hover_text("Picks the folder the add-ons are written into")
            .clicked()
        {
            *changed |= pick_output(step, &job.output);
        }
        ui.add_enabled_ui(!running, |ui| {
            ui.menu_button(format!("{} Mark as uploaded", icon::CLOUD_CHECK), |ui| {
                let file = State::path(&job.settings);
                message = upload_menu(ui, &file);
            })
            .response
            .on_hover_text(
                "Tells Mallet which add-ons are on the Workshop as they are now, so that later runs only name those that \
                 changed since. Mallet itself uploads nothing.",
            );
        });
    });
    message
}

/// The add-ons that differ from their last upload, each as a button, and one for them all.
fn upload_menu(ui: &mut egui::Ui, file: &Path) -> Option<String> {
    let names = match Waiting::current(ui, file).addons {
        Ok(names) if names.is_empty() => {
            ui.label("No add-on waits for an upload");
            return None;
        }
        Ok(names) => names,
        Err(error) => {
            ui.label(error);
            return None;
        }
    };
    let mut marked: Option<Vec<String>> = None;
    if names.len() > 1 {
        if ui
            .button(RichText::new(format!("All {}", names.len())).strong())
            .clicked()
        {
            marked = Some(names.clone());
        }
        ui.separator();
    }
    for name in &names {
        if ui.button(name).clicked() {
            marked = Some(vec![name.clone()]);
        }
    }
    let marked = marked?;
    ui.close_menu();
    Some(mark_uploaded(file, &marked))
}
