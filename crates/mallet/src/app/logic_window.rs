//! Map > Map Logic: every output in the map in one list, so the whole of a map's logic
//! can be read, searched and checked without opening entities one at a time. Rows show
//! the same colours and marks as the Outputs tab; a click selects the entity that fires
//! the output and a double-click opens it there. The Graph view draws the same outputs as
//! arrows between cards, one card to an entity.

use eframe::egui::{self, RichText, Sense};
use egui_phosphor::regular as icon;

use super::logic_graph::{self, GraphState};
use super::properties::{delay_text, fires, list_header, list_row, status, target_cell, Cell, INPUT_COLOR, OUTPUT_COLOR};
use super::MalletApp;
use crate::dock_layout::DockPane;
use crate::editor::{Editor, SelectMode};
use std::sync::Arc;

use crate::logic::{self, LogicIndex, Severity, Wire};
use crate::scene::Owner;

const COLUMNS: [f32; 8] = [0.04, 0.2, 0.15, 0.19, 0.15, 0.13, 0.07, 0.07];
const HEADINGS: [&str; 8] = ["", "Entity", "Output", "Target", "Input", "Parameter", "Delay", "Fires"];
const ROW_HEIGHT: f32 = 22.0;

/// What the window remembers between frames.
#[derive(Default)]
pub(super) struct LogicWindow {
    open: bool,
    filter: String,
    problems_only: bool,
    /// Only outputs that the selected entities fire or receive.
    selection_only: bool,
    /// The picked output: the entity that fires it and its place among that entity's
    /// outputs.
    picked: Option<(u32, usize)>,
    /// Whether the outputs are drawn as a graph instead of listed.
    graph_view: bool,
    graph: GraphState,
}

/// What a click in the list or the graph asks for.
pub(super) enum Click {
    /// Select these entities.
    Select(Vec<u32>),
    /// Edit this output of an entity.
    Open(u32, mallet_vmf::Connection),
    /// Edit an entity's outputs.
    Edit(u32),
}

impl MalletApp {
    /// Map > Map Logic.
    pub(super) fn open_logic_window(&mut self) {
        self.logic_window.open = true;
    }

    /// Draws the Map Logic window when it is open.
    pub(super) fn logic_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if !self.logic_window.open {
            return;
        }
        let logic = editor.logic();
        let selected: Vec<u32> = editor
            .selection
            .iter()
            .filter_map(|owner| match owner {
                Owner::Entity(id) => Some(*id),
                Owner::Solid(_) => None,
            })
            .collect();
        let state = &mut self.logic_window;
        let mut open = true;
        let mut click = None;
        super::dialogs::show(
            ctx,
            DockPane::Logic,
            "Map Logic",
            Some(&mut open),
            |window| {
                window
                    .id(egui::Id::new("map_logic"))
                    .default_size([760.0, 440.0])
                    .min_width(520.0)
                    .resizable(true)
                    .collapsible(false)
            },
            |ui| {
                click = draw(ui, state, &logic, &selected);
            },
        );
        state.open = open;
        match click {
            Some(Click::Select(ids)) => {
                editor.select(ids.into_iter().map(Owner::Entity), SelectMode::Replace);
                editor.center_2d_on_selection();
            }
            Some(Click::Open(source, connection)) => {
                editor.select([Owner::Entity(source)], SelectMode::Replace);
                editor.center_2d_on_selection();
                self.show_output(editor, connection);
            }
            Some(Click::Edit(source)) => {
                editor.select([Owner::Entity(source)], SelectMode::Replace);
                editor.center_2d_on_selection();
                editor.properties_open = true;
                editor.properties_world = false;
                editor.properties_tab = Some("outputs".to_owned());
            }
            None => {}
        }
    }
}

fn shown(state: &LogicWindow, logic: &LogicIndex, wire: &Wire, selected: &[u32]) -> bool {
    if state.problems_only && wire.issues.is_empty() {
        return false;
    }
    if state.selection_only && !selected.contains(&wire.source) && !wire.targets.iter().any(|id| selected.contains(id)) {
        return false;
    }
    let filter = state.filter.trim().to_ascii_lowercase();
    if filter.is_empty() {
        return true;
    }
    let connection = &wire.connection;
    let label = logic.label(wire.source);
    [
        connection.output.as_str(),
        connection.target.as_str(),
        connection.input.as_str(),
        connection.parameter.as_str(),
        label.map_or("", |label| label.name.as_str()),
        label.map_or("", |label| label.classname.as_str()),
    ]
    .iter()
    .any(|field| field.to_ascii_lowercase().contains(&filter))
}

fn cells(logic: &LogicIndex, wire: &Wire) -> Vec<Cell> {
    let connection = &wire.connection;
    let (glyph, color) = status(Some(wire));
    vec![
        Cell::colored(glyph, color),
        Cell::plain(logic.short_label(wire.source)),
        Cell::colored(connection.output.clone(), OUTPUT_COLOR),
        target_cell(connection, Some(wire)),
        Cell::colored(connection.input.clone(), INPUT_COLOR),
        Cell::plain(connection.parameter.clone()),
        Cell::plain(delay_text(connection.delay)),
        Cell::plain(fires(connection.refires)),
    ]
}

fn draw(ui: &mut egui::Ui, state: &mut LogicWindow, logic: &Arc<LogicIndex>, selected: &[u32]) -> Option<Click> {
    let mut click = None;
    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.graph_view, false, format!("{} List", icon::LIST_BULLETS));
        ui.selectable_value(&mut state.graph_view, true, format!("{} Graph", icon::FLOW_ARROW))
            .on_hover_text("Draw the outputs as arrows between the entities");
        ui.separator();
        ui.add(
            egui::TextEdit::singleline(&mut state.filter)
                .hint_text(format!("{} Filter by entity, output, target, input or value", icon::MAGNIFYING_GLASS))
                .desired_width(260.0),
        );
        ui.checkbox(&mut state.problems_only, "Problems only");
        ui.checkbox(&mut state.selection_only, "Selection only")
            .on_hover_text("Only outputs the selected entities fire or receive");
    });
    let rows: Vec<&Wire> = logic.wires.iter().filter(|wire| shown(state, logic, wire, selected)).collect();
    let problems = logic.issue_count();
    ui.horizontal(|ui| {
        let total = logic.wires.len();
        let count = if rows.len() == total {
            format!("{total} outputs")
        } else {
            format!("{} of {total} outputs", rows.len())
        };
        ui.label(RichText::new(count).weak());
        if problems > 0 {
            let color = ui.visuals().warn_fg_color;
            ui.label(RichText::new(format!("{} {problems} with problems", icon::WARNING)).color(color));
        }
    });
    ui.add_space(2.0);

    let picked = state
        .picked
        .and_then(|(source, row)| logic.outputs_of(source).find(|wire| wire.row == row));
    let footer = if picked.is_some() { 64.0 } else { 24.0 };
    if state.graph_view {
        let height = (ui.available_height() - footer).max(120.0);
        click = logic_graph::draw(ui, &mut state.graph, logic, &rows, selected, &mut state.picked, height);
    } else {
        list(ui, state, logic, &rows, footer, &mut click);
    }
    match picked {
        Some(wire) => {
            ui.label(logic::sentence(&wire.connection));
            for issue in &wire.issues {
                let color = match issue.kind.severity() {
                    Severity::Error => ui.visuals().error_fg_color,
                    Severity::Warning => ui.visuals().warn_fg_color,
                };
                ui.label(RichText::new(format!("{} {}", icon::WARNING, issue.text)).color(color));
            }
        }
        None if logic.wires.is_empty() => {
            ui.label(RichText::new("No entity in the map has an output yet.").weak());
        }
        None => {
            ui.label(RichText::new("Click an output to select its entity. Double-click to edit it.").weak());
        }
    }
    click
}

/// The outputs as a list of rows.
fn list(
    ui: &mut egui::Ui,
    state: &mut LogicWindow,
    logic: &LogicIndex,
    rows: &[&Wire],
    footer: f32,
    click: &mut Option<Click>,
) {
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(4))
        .show(ui, |ui| {
            list_header(ui, &COLUMNS, &HEADINGS);
            let height = (ui.available_height() - footer).max(80.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical()
                .id_salt("map_logic_rows")
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false])
                .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                    for wire in &rows[range] {
                        let is_picked = state.picked == Some((wire.source, wire.row));
                        let response = list_row(ui, &COLUMNS, &cells(logic, wire), is_picked, Sense::click());
                        let response = if wire.issues.is_empty() {
                            response
                        } else {
                            response.on_hover_text(wire.issue_text())
                        };
                        if response.double_clicked() {
                            *click = Some(Click::Open(wire.source, wire.connection.clone()));
                        } else if response.clicked() {
                            state.picked = Some((wire.source, wire.row));
                            *click = Some(Click::Select(vec![wire.source]));
                        }
                        response.context_menu(|ui| {
                            if ui.button("Edit this output").clicked() {
                                *click = Some(Click::Open(wire.source, wire.connection.clone()));
                                ui.close_menu();
                            }
                            if ui.button("Go to the entity that fires it").clicked() {
                                *click = Some(Click::Select(vec![wire.source]));
                                ui.close_menu();
                            }
                            let go = ui.add_enabled(!wire.targets.is_empty(), egui::Button::new("Go to its target"));
                            if go.clicked() {
                                *click = Some(Click::Select(wire.targets.clone()));
                                ui.close_menu();
                            }
                        });
                    }
                });
        });
}
