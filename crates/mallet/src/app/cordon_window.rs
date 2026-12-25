//! The Cordons window: the map's cordons with their names, sizes and switches, the
//! switch for all of them, and the buttons that add and remove one. The row that is
//! picked is the cordon the Cordon tool edits in the 2D views.

use eframe::egui::{self, Color32, RichText, TextEdit};
use egui_phosphor::regular as icon;
use mallet_vmf::cordon::{Cordon, Cordons};

use super::MalletApp;
use crate::dock_layout::DockPane;
use crate::editor::{Editor, Tool};

const MUTED: Color32 = Color32::from_gray(150);
/// The window's width.
const WINDOW_WIDTH: f32 = 340.0;
/// How wide a cordon's name field is.
const NAME_WIDTH: f32 = 130.0;

/// The Cordons window's state.
#[derive(Default)]
pub(super) struct CordonWindow {
    open: bool,
    /// The name being typed and the place in the list of the cordon it belongs to, until
    /// the field loses focus and the cordon is renamed.
    rename: Option<(usize, String)>,
}

/// What a control in the Cordons window asks for.
enum Command {
    Enable(bool),
    Add,
    Remove(usize),
    Pick(usize),
    Set(usize, Cordon),
    EditBox,
}

impl MalletApp {
    /// Opens the Cordons window.
    pub(super) fn open_cordon_window(&mut self) {
        self.cordon_window.open = true;
    }

    /// Draws the Cordons window when it is open.
    pub(super) fn cordon_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if !self.cordon_window.open {
            return;
        }
        let set = editor.cordons();
        let picked = editor.picked_cordon().map(|(index, _)| index);
        let editing = editor.tool == Tool::Cordon;
        let state = &mut self.cordon_window;
        let mut open = true;
        let mut commands = Vec::new();
        let start = ctx.screen_rect().right_top() + egui::vec2(-WINDOW_WIDTH - 24.0, 64.0);
        super::dialogs::show(
            ctx,
            DockPane::Cordons,
            format!("{} Cordons", icon::BOUNDING_BOX),
            Some(&mut open),
            |window| {
                window
                    .id(egui::Id::new("cordons_window"))
                    .default_pos(start)
                    .default_width(WINDOW_WIDTH)
                    .resizable(false)
                    .collapsible(true)
            },
            |ui| contents(ui, state, &set, picked, editing, &mut commands),
        );
        state.open = open;
        for command in commands {
            let done = match command {
                Command::Enable(enabled) => editor.set_cordons_enabled(enabled),
                Command::Add => editor.add_cordon(None, None).map(|_| editor.set_tool(Tool::Cordon)),
                Command::Remove(index) => editor.remove_cordon(index),
                Command::Pick(index) => editor.pick_cordon(index),
                Command::Set(index, cordon) => editor.set_cordon(index, cordon),
                Command::EditBox => {
                    editor.set_tool(Tool::Cordon);
                    Ok(())
                }
            };
            if let Err(error) = done {
                editor.message = error;
            }
        }
    }
}

fn contents(
    ui: &mut egui::Ui,
    state: &mut CordonWindow,
    set: &Cordons,
    picked: Option<usize>,
    editing: bool,
    commands: &mut Vec<Command>,
) {
    let mut enabled = set.enabled;
    if ui
        .checkbox(&mut enabled, "Compile and show only what is inside")
        .on_hover_text("Switches every cordon on or off at once. Each cordon below also has its own switch.")
        .changed()
    {
        commands.push(Command::Enable(enabled));
    }
    ui.separator();
    if set.list.is_empty() {
        ui.label(RichText::new("The map has no cordon. Add one, or drag in a 2D view with the Cordon tool.").color(MUTED));
    }
    egui::Grid::new("cordon_rows").num_columns(5).show(ui, |ui| {
        for (index, cordon) in set.list.iter().enumerate() {
            row(ui, state, index, cordon, picked == Some(index), commands);
            ui.end_row();
        }
    });
    ui.separator();
    ui.horizontal(|ui| {
        if ui
            .button(format!("{} Add", icon::PLUS))
            .on_hover_text("Add a cordon around the selection, or a 2048 unit cube around the origin")
            .clicked()
        {
            commands.push(Command::Add);
        }
        let edit = egui::Button::new(format!("{} Edit box", icon::CROP)).selected(editing);
        if ui
            .add_enabled(!set.list.is_empty(), edit)
            .on_hover_text("Switch to the Cordon tool to move and resize the picked cordon in the 2D views")
            .clicked()
        {
            commands.push(Command::EditBox);
        }
    });
}

fn row(
    ui: &mut egui::Ui,
    state: &mut CordonWindow,
    index: usize,
    cordon: &Cordon,
    picked: bool,
    commands: &mut Vec<Command>,
) {
    if ui
        .radio(picked, "")
        .on_hover_text("Pick this cordon for the Cordon tool")
        .clicked()
    {
        commands.push(Command::Pick(index));
    }
    let mut active = cordon.active;
    if ui
        .checkbox(&mut active, "")
        .on_hover_text("Whether this cordon takes part in compiles")
        .changed()
    {
        commands.push(Command::Set(index, Cordon { active, ..cordon.clone() }));
    }
    let mut name = match &state.rename {
        Some((at, text)) if *at == index => text.clone(),
        _ => cordon.name.clone(),
    };
    let field = ui.add(TextEdit::singleline(&mut name).desired_width(NAME_WIDTH));
    if field.changed() {
        state.rename = Some((index, name));
    }
    if field.lost_focus() {
        if let Some((at, text)) = state.rename.take() {
            let text = text.trim();
            if at == index && !text.is_empty() && text != cordon.name {
                commands.push(Command::Set(
                    index,
                    Cordon {
                        name: text.to_owned(),
                        ..cordon.clone()
                    },
                ));
            }
        }
    }
    let size = cordon.bounds.size();
    ui.label(RichText::new(format!("{} x {} x {}", size.x, size.y, size.z)).color(MUTED));
    if ui
        .add(egui::Button::new(icon::TRASH).small())
        .on_hover_text("Remove this cordon")
        .clicked()
    {
        commands.push(Command::Remove(index));
    }
}
