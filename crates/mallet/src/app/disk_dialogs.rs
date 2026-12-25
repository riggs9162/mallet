//! The questions about a map whose file another program wrote while the map has unsaved
//! changes: what becomes of the two versions, and whether a save may replace the one on
//! disk. A map without unsaved changes is read again without a question; see
//! [`crate::disk`].

use eframe::egui::{self, Color32, RichText};

use super::{map_save_dialog, save_as_dialog, MalletApp};
use crate::disk::FileState;
use crate::dock_layout::DockPane;
use crate::editor::{AfterSave, Editor, SaveOver};

const MUTED: Color32 = Color32::from_gray(140);
/// How wide the questions' text runs before it wraps.
const WIDTH: f32 = 440.0;
/// Added to the name of a map's file for the copy its unsaved changes are offered to be
/// saved to.
const COPY_SUFFIX: &str = "_my_changes";

/// The answers to a map that changed on disk.
#[derive(Clone, Copy)]
enum Changed {
    Keep,
    SaveApart,
    Load,
}

/// The answers to a save over a newer file.
#[derive(Clone, Copy)]
enum Over {
    Replace,
    SaveAs,
    Cancel,
}

impl MalletApp {
    /// Shows the question about saving over a newer file, or else the one about the first
    /// map that changed on disk. They make way for the questions about closing a tab or
    /// Mallet, which warn of a newer file themselves.
    pub(super) fn disk_dialogs(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if self.quit.is_active() || self.closing.is_some() {
            return;
        }
        if editor.save_over.is_some() {
            self.save_over_dialog(ctx, editor);
        } else {
            changed_dialog(ctx, editor);
        }
    }

    /// Asks before the map in front replaces a version of its file it does not have. The
    /// question goes away by itself when its map is no longer in front or its file is no
    /// longer newer, as after the tab was read again.
    fn save_over_dialog(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let Some(SaveOver { tab, then }) = editor.save_over.take() else {
            return;
        };
        let file = editor.document.as_ref().and_then(|document| document.file_state());
        if editor.active_tab_id() != tab || !matches!(file, Some(FileState::Newer | FileState::Unreadable)) {
            return;
        }
        let title = editor.document.as_ref().map(|document| document.file_name()).unwrap_or_default();
        let compiles = then != AfterSave::Nothing;
        let mut answer = None;
        super::dialogs::show(
            ctx,
            DockPane::ChangedOnDisk,
            "Newer version on disk",
            None,
            |window| window.collapsible(false).resizable(false),
            |ui| {
                ui.set_max_width(WIDTH);
                ui.label(format!(
                    "Another program changed {title} since you opened or saved it. Saving now replaces that version with yours."
                ));
                if compiles {
                    ui.label(RichText::new("The map is saved before it compiles.").color(MUTED));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    for (label, choice) in [
                        ("Replace it", Over::Replace),
                        ("Save As...", Over::SaveAs),
                        ("Cancel", Over::Cancel),
                    ] {
                        if ui.button(label).clicked() {
                            answer = Some(choice);
                        }
                    }
                });
            },
        );
        let saved = match answer {
            None => {
                editor.save_over = Some(SaveOver { tab, then });
                return;
            }
            Some(Over::Replace) => editor.save_over(None).is_ok(),
            Some(Over::SaveAs) => {
                save_as_dialog(editor);
                editor.document.as_ref().is_some_and(|document| !document.dirty)
            }
            Some(Over::Cancel) => false,
        };
        if saved {
            self.go_on_after_save(then, editor);
        }
        ctx.request_repaint();
    }

    /// Does what the save that was asked about was for.
    fn go_on_after_save(&mut self, then: AfterSave, editor: &mut Editor) {
        let started = match then {
            AfterSave::Nothing => return,
            AfterSave::Compile(preset) => editor.start_compile(&preset),
            AfterSave::RunMap => editor.run_map(),
        };
        match started {
            Ok(()) => {
                editor.compile_open = true;
                self.compile.tab = super::compile_window::Tab::Output;
            }
            Err(error) => editor.message = error,
        }
    }
}

/// Asks what becomes of a map with unsaved changes whose file another program wrote.
fn changed_dialog(ctx: &egui::Context, editor: &mut Editor) {
    let Some(question) = editor.disk_question() else {
        return;
    };
    let mut answer = None;
    super::dialogs::show(
        ctx,
        DockPane::ChangedOnDisk,
        "Map changed on disk",
        None,
        |window| window.collapsible(false).resizable(false),
        |ui| {
            ui.set_max_width(WIDTH);
            ui.label(format!(
                "Another program changed {} while it has unsaved changes in Mallet.",
                question.title
            ));
            ui.label(RichText::new(question.path.display().to_string()).color(MUTED));
            ui.add_space(6.0);
            for (label, hint, choice) in [
                (
                    "Keep my changes",
                    "The tab stays as it is. Mallet asks again before a save replaces the version on disk.",
                    Changed::Keep,
                ),
                (
                    "Save mine to another file, then load...",
                    "Your changes go to a file you name, and the tab then shows the version on disk.",
                    Changed::SaveApart,
                ),
                (
                    "Load the version on disk",
                    "Your unsaved changes are lost.",
                    Changed::Load,
                ),
            ] {
                if ui.button(label).clicked() {
                    answer = Some(choice);
                }
                ui.label(RichText::new(hint).color(MUTED));
                ui.add_space(4.0);
            }
        },
    );
    let Some(answer) = answer else {
        return;
    };
    match answer {
        Changed::Keep => editor.keep_changes(question.tab),
        Changed::Load => {
            let _ = editor.load_disk_version(question.tab);
        }
        Changed::SaveApart => {
            let format = crate::document::MapFormat::for_path(&question.path);
            let stem = question.path.file_stem().unwrap_or_default().to_string_lossy();
            let name = format!("{stem}{COPY_SUFFIX}.{}", format.extension());
            if let Some(copy) = map_save_dialog(&name, format, "Save your changes") {
                let _ = editor.save_changes_apart(question.tab, &copy);
            }
        }
    }
    ctx.request_repaint();
}

/// The line the questions about closing a map with unsaved changes add when its file is
/// newer, as their Save replaces it.
pub(super) fn newer_warning(ui: &mut egui::Ui) {
    ui.label(
        RichText::new("Another program changed its file meanwhile. Saving replaces that version with yours.")
            .color(Color32::from_rgb(230, 180, 70)),
    );
}
