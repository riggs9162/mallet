//! The update notice in the menu bar and the Update Mallet window.
//!
//! Mallet asks GitHub for the newest release when it starts and again every five minutes
//! while it stays open (see [`crate::update`]), and Help > Check for Updates asks at once. A newer release
//! shows an "Update available" button in the menu bar, unless the user skipped that
//! version. Install and Restart downloads, checks and swaps in the new program, then
//! closes Mallet the normal way, so maps with unsaved changes are still asked about; the
//! new version starts as this one exits, with the map that was in front.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use eframe::egui::{self, RichText, ViewportCommand};
use egui_phosphor::regular as icon;

use super::MalletApp;
use crate::dock_layout::DockPane;
use crate::editor::Editor;
use crate::update::{self, InstallEvent, Release};

/// Where checking for and installing updates has got to.
#[derive(Debug, Default)]
enum Phase {
    #[default]
    Idle,
    Checking,
    CheckFailed(String),
    Downloading {
        done: u64,
        total: Option<u64>,
    },
    NotReady,
    InstallFailed(String),
    /// The new program is in place at this path and starts when Mallet next does.
    Installed(PathBuf),
}

/// The update check and install in progress, and the window showing them.
#[derive(Default)]
pub(super) struct Updates {
    /// The answer to a check still being waited for, and whether the user asked for it.
    check: Option<(Receiver<Result<Release, String>>, bool)>,
    /// Reports from an install still running.
    install: Option<Receiver<InstallEvent>>,
    phase: Phase,
    /// Whether the Update Mallet window is open.
    open: bool,
    /// Whether Mallet restarts as soon as the install it is running finishes.
    restart_when_installed: bool,
    /// The installed program to start, and the map to open in it, once this Mallet exits.
    relaunch: Option<(PathBuf, Option<PathBuf>)>,
}

impl Updates {
    /// The newest release known, when it is newer than this build.
    fn available(editor: &Editor) -> Option<&Release> {
        editor
            .config
            .updates
            .latest
            .as_ref()
            .filter(|release| release.is_newer())
    }

    /// Called when the user cancels closing Mallet: the new version waits for the next
    /// start instead.
    pub(super) fn cancel_restart(&mut self) {
        self.relaunch = None;
    }

    /// Starts the program this Mallet installed, as it exits.
    pub(super) fn relaunch_on_exit(&mut self) {
        let Some((exe, map)) = self.relaunch.take() else {
            return;
        };
        if let Err(error) = update::relaunch(&exe, map.as_deref()) {
            crate::debug::log::error(
                "update",
                format!("Could not start the updated Mallet at {}: {error}", exe.display()),
            );
        }
    }

    /// One line for Help > About Mallet on whether this is the newest version.
    pub(super) fn about_line(&self, editor: &Editor) -> String {
        if let Phase::Installed(_) = self.phase {
            return "An update is installed; restart Mallet to use it".to_owned();
        }
        if matches!(self.phase, Phase::Checking) {
            return "Checking...".to_owned();
        }
        match (&editor.config.updates.latest, Self::available(editor)) {
            (_, Some(release)) => format!("Version {} is available", display_version(release)),
            (Some(_), None) => "This is the newest version".to_owned(),
            (None, None) => "Not checked yet".to_owned(),
        }
    }
}

/// A release's version for showing, without its tag's `v`.
fn display_version(release: &Release) -> String {
    release
        .version()
        .map_or_else(|| release.tag.clone(), |version| version.to_string())
}

/// One line of release notes as the Update Mallet window shows it.
#[derive(Debug, PartialEq, Eq)]
enum NoteLine {
    Heading(String),
    Text(String),
    Gap,
}

/// Release notes made readable without a Markdown renderer: headings lose their `#`, the
/// `<details>` wrapper GitHub folds the commit list in goes, and runs of blank lines become
/// one gap.
fn note_lines(notes: &str) -> Vec<NoteLine> {
    let mut lines = Vec::new();
    for raw in notes.lines() {
        let line = raw.trim();
        if matches!(line, "<details>" | "</details>") {
            continue;
        }
        let line = line
            .trim_start_matches("<summary>")
            .trim_end_matches("</summary>")
            .trim();
        let next = if line.is_empty() {
            NoteLine::Gap
        } else if line.starts_with('#') {
            NoteLine::Heading(line.trim_start_matches('#').trim().to_owned())
        } else {
            NoteLine::Text(line.to_owned())
        };
        let repeated_gap = next == NoteLine::Gap && matches!(lines.last(), None | Some(NoteLine::Gap));
        if !repeated_gap {
            lines.push(next);
        }
    }
    while lines.last() == Some(&NoteLine::Gap) {
        lines.pop();
    }
    lines
}

impl MalletApp {
    /// Runs the automatic check when it is due, takes in the answers of checks and
    /// installs, and draws the Update Mallet window.
    pub(super) fn updates(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        self.automatic_update_check(ctx, editor);
        self.poll_update_check(editor);
        self.poll_update_install(ctx, editor);
        self.update_window(ctx, editor);
    }

    /// Asks GitHub for the newest release when Mallet starts and every five minutes after,
    /// unless that is turned off or an update is being installed. While the next check is
    /// not due, Mallet asks to be woken for it, so an idle window still checks.
    fn automatic_update_check(&mut self, ctx: &egui::Context, editor: &Editor) {
        let options = &editor.config.updates;
        let busy = self.updates.check.is_some()
            || self.updates.install.is_some()
            || matches!(self.updates.phase, Phase::Installed(_));
        if !options.check_on_start || !update::checks_by_itself() || busy {
            return;
        }
        let wait = update::next_check_in(options.last_check, update::now_secs());
        if wait.is_zero() {
            self.start_update_check(ctx, false);
        } else {
            ctx.request_repaint_after(wait);
        }
    }

    /// Help > Check for Updates: asks GitHub now and opens the window with the answer.
    pub(super) fn check_for_updates(&mut self, ctx: &egui::Context) {
        self.updates.open = true;
        if self.updates.install.is_none() && !matches!(self.updates.phase, Phase::Installed(_)) {
            self.start_update_check(ctx, true);
        }
    }

    fn start_update_check(&mut self, ctx: &egui::Context, asked: bool) {
        if self.updates.check.is_some() {
            if asked {
                if let Some((_, by_user)) = &mut self.updates.check {
                    *by_user = true;
                }
            }
            return;
        }
        let waker = ctx.clone();
        self.updates.check = Some((update::spawn_check(move || waker.request_repaint()), asked));
        self.updates.phase = Phase::Checking;
    }

    fn poll_update_check(&mut self, editor: &mut Editor) {
        let Some((receiver, asked)) = &self.updates.check else {
            return;
        };
        let asked = *asked;
        let answer = match receiver.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("The update check stopped unexpectedly.".to_owned()),
        };
        self.updates.check = None;
        match answer {
            Ok(release) => {
                self.updates.phase = Phase::Idle;
                let options = &mut editor.config.updates;
                options.last_check = Some(update::now_secs());
                options.latest = Some(release);
                editor.save_config();
            }
            Err(reason) => {
                self.updates.phase = Phase::CheckFailed(reason);
                if !asked {
                    editor.config.updates.last_check = Some(update::now_secs());
                    editor.save_config();
                }
            }
        }
    }

    fn poll_update_install(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let Some(receiver) = &self.updates.install else {
            return;
        };
        let mut finished = false;
        loop {
            let event = match receiver.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    InstallEvent::Failed("The install stopped unexpectedly; nothing was replaced.".to_owned())
                }
            };
            self.updates.phase = match event {
                InstallEvent::Progress { done, total } => Phase::Downloading { done, total },
                InstallEvent::Installed { exe } => Phase::Installed(exe),
                InstallEvent::NotReady => Phase::NotReady,
                InstallEvent::Failed(reason) => Phase::InstallFailed(reason),
            };
            if !matches!(self.updates.phase, Phase::Downloading { .. }) {
                finished = true;
                break;
            }
        }
        if !finished {
            return;
        }
        self.updates.install = None;
        let restart = std::mem::take(&mut self.updates.restart_when_installed);
        if let Phase::Installed(_) = self.updates.phase {
            if restart {
                self.restart_into_update(ctx, editor);
            }
        }
    }

    /// Closes Mallet the normal way and starts the installed version once it has exited.
    fn restart_into_update(&mut self, ctx: &egui::Context, editor: &Editor) {
        let Phase::Installed(exe) = &self.updates.phase else {
            return;
        };
        let map = editor.document.as_ref().and_then(|document| document.path.clone());
        self.updates.relaunch = Some((exe.clone(), map));
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn start_update_install(&mut self, ctx: &egui::Context, release: Release) {
        let waker = ctx.clone();
        self.updates.install = Some(update::spawn_install(release, move || waker.request_repaint()));
        self.updates.phase = Phase::Downloading { done: 0, total: None };
        self.updates.restart_when_installed = true;
    }

    /// The menu bar's notice of a newer release, which opens the Update Mallet window.
    pub(super) fn update_notice(&mut self, ui: &mut egui::Ui, editor: &Editor) {
        let installed = matches!(self.updates.phase, Phase::Installed(_));
        let text = match Updates::available(editor) {
            _ if installed => format!("{} Restart to update", icon::ARROW_CLOCKWISE),
            Some(release) if editor.config.updates.skipped.as_deref() != Some(release.tag.as_str()) => {
                format!(
                    "{} Update available: {}",
                    icon::DOWNLOAD_SIMPLE,
                    display_version(release)
                )
            }
            _ => return,
        };
        let accent = ui.visuals().selection.bg_fill;
        let button = egui::Button::new(RichText::new(text).color(egui::Color32::WHITE)).fill(accent);
        if ui
            .add(button)
            .on_hover_text("A newer version of Mallet is out. Click to see what changed and install it.")
            .clicked()
        {
            self.updates.open = true;
        }
    }

    fn update_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if !self.updates.open {
            return;
        }
        let mut open = true;
        let mut install = None;
        let mut restart = false;
        let mut skip = None;
        let mut later = false;
        let mut retry = false;
        super::dialogs::show(
            ctx,
            DockPane::Update,
            "Update Mallet",
            Some(&mut open),
            |window| window.id(egui::Id::new("update_mallet")).collapsible(false).resizable(false).default_width(460.0),
            |ui| {
                ui.set_width(460.0);
                let available = Updates::available(editor).cloned();
                egui::Grid::new("update_versions")
                    .num_columns(2)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("Installed");
                        ui.label(update::current().to_string());
                        ui.end_row();
                        ui.label("Newest");
                        ui.label(match &editor.config.updates.latest {
                            Some(release) => display_version(release),
                            None if matches!(self.updates.phase, Phase::Checking) => "checking...".to_owned(),
                            None => "unknown".to_owned(),
                        });
                        ui.end_row();
                    });
                ui.add_space(6.0);
                if let Some(release) = &available {
                    let lines = note_lines(&release.notes);
                    if !lines.is_empty() {
                        ui.label(RichText::new("What's new").strong());
                        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                            for line in &lines {
                                match line {
                                    NoteLine::Heading(text) => {
                                        ui.label(RichText::new(text).strong());
                                    }
                                    NoteLine::Text(text) => {
                                        ui.label(text);
                                    }
                                    NoteLine::Gap => ui.add_space(4.0),
                                };
                            }
                        });
                        ui.add_space(6.0);
                    }
                }
                match &self.updates.phase {
                    Phase::Idle if available.is_none() && editor.config.updates.latest.is_some() => {
                        ui.label(format!("{} Mallet is up to date.", icon::CHECK_CIRCLE));
                    }
                    Phase::Idle => {}
                    Phase::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Asking GitHub for the newest release...");
                        });
                    }
                    Phase::CheckFailed(reason) => {
                        ui.colored_label(ui.visuals().warn_fg_color, reason);
                    }
                    Phase::Downloading { done, total } => {
                        let megabytes = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
                        let bar = match total {
                            Some(total) if *total > 0 => egui::ProgressBar::new(*done as f32 / *total as f32)
                                .text(format!("{:.1} of {:.1} MB", megabytes(*done), megabytes(*total))),
                            _ => egui::ProgressBar::new(0.0)
                                .animate(true)
                                .text(format!("{:.1} MB", megabytes(*done))),
                        };
                        ui.add(bar);
                    }
                    Phase::NotReady => {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            "This release's download for your system is not uploaded yet. Try again in a few minutes.",
                        );
                    }
                    Phase::InstallFailed(reason) => {
                        ui.colored_label(ui.visuals().warn_fg_color, reason);
                    }
                    Phase::Installed(_) => {
                        ui.label(format!(
                            "{} The new version is installed. Restart Mallet to use it; it starts next time otherwise.",
                            icon::CHECK_CIRCLE
                        ));
                    }
                }
                ui.add_space(8.0);
                let busy = self.updates.install.is_some() || self.updates.check.is_some();
                ui.horizontal(|ui| {
                    if let Phase::Installed(_) = self.updates.phase {
                        if ui.button("Restart Now").clicked() {
                            restart = true;
                        }
                        if ui.button("Later").clicked() {
                            later = true;
                        }
                        return;
                    }
                    if let Some(release) = &available {
                        let supported = update::asset_name(&release.tag).is_some();
                        let label = match self.updates.phase {
                            Phase::NotReady | Phase::InstallFailed(_) => "Try Again",
                            _ => "Install and Restart",
                        };
                        let response = ui
                            .add_enabled(!busy && supported, egui::Button::new(label))
                            .on_hover_text(
                                "Download the new version, check it against the release's checksum, put it in place \
                                 of this one and restart. You are asked about unsaved maps first.",
                            )
                            .on_disabled_hover_text(if supported {
                                "Busy."
                            } else {
                                "Mallet publishes no download for this system; get it from the release page."
                            });
                        if response.clicked() {
                            install = Some(release.clone());
                        }
                    }
                    let url = available.as_ref().map_or_else(update::releases_url, Release::page_url);
                    if ui.button("Release Page").on_hover_text(&url).clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(url));
                    }
                    if let Some(release) = &available {
                        if ui
                            .add_enabled(!busy, egui::Button::new("Skip This Version"))
                            .on_hover_text("Hide the menu bar notice until a newer version comes out.")
                            .clicked()
                        {
                            skip = Some(release.tag.clone());
                        }
                    } else if ui.add_enabled(!busy, egui::Button::new("Check Again")).clicked() {
                        retry = true;
                    }
                    if ui.button(if available.is_some() { "Later" } else { "Close" }).clicked() {
                        later = true;
                    }
                });
            },
        );
        if let Some(release) = install {
            self.start_update_install(ctx, release);
        }
        if restart {
            self.restart_into_update(ctx, editor);
        }
        if let Some(tag) = skip {
            editor.config.updates.skipped = Some(tag);
            editor.save_config();
            later = true;
        }
        if retry {
            self.start_update_check(ctx, true);
        }
        if !open || later {
            self.updates.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_notes_lose_their_markup() {
        let notes = "## Additions
- Added a thing.


<details>
<summary>2 commits in this release</summary>

- abc Fix
</details>

";
        let text = |line: &str| NoteLine::Text(line.to_owned());
        assert_eq!(
            note_lines(notes),
            vec![
                NoteLine::Heading("Additions".to_owned()),
                text("- Added a thing."),
                NoteLine::Gap,
                text("2 commits in this release"),
                NoteLine::Gap,
                text("- abc Fix"),
            ]
        );
        assert!(note_lines(
            "  

"
        )
        .is_empty());
    }
}
