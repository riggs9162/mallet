//! The Outputs and Inputs tabs of the Object Properties window. Outputs are a list of
//! rows that say at a glance what fires what, with what is wrong marked on the row, and
//! an editor under the list for the picked row that offers only what fits: the outputs
//! the class fires, the names in the map, the inputs the target takes and a value of the
//! type the input reads. Several entities show the outputs they share, as in Hammer.

use std::collections::BTreeSet;

use eframe::egui::{self, Color32, RichText, Sense};
use egui_phosphor::regular as icon;
use mallet_content::EntityClass;
use mallet_vmf::io::{TargetPattern, RUNTIME_TARGETS};
use mallet_vmf::Connection;

use super::{completing_field, draft_text, Change, PropertiesState, Suggestion, MUTED, WARNING};
use crate::editor::Editor;
use crate::logic::{self, LogicIndex, Severity, Wire, UNIVERSAL_INPUTS, UNIVERSAL_OUTPUTS};

/// Colour of output names, the warm end of a connection.
pub(in crate::app) const OUTPUT_COLOR: Color32 = Color32::from_rgb(240, 176, 96);
/// Colour of input names, the cool end of a connection.
pub(in crate::app) const INPUT_COLOR: Color32 = Color32::from_rgb(120, 190, 250);
/// Colour of an output with nothing wrong.
pub(in crate::app) const FINE: Color32 = Color32::from_rgb(110, 200, 130);
/// Colour of an output that works but looks unintended.
pub(in crate::app) const CAUTION: Color32 = Color32::from_rgb(235, 190, 80);
const ROW_HEIGHT: f32 = 22.0;
/// How far a second copy of a bold cell's text is drawn from the first, as the fonts
/// have no bold face.
const BOLD_OFFSET: f32 = 0.6;
/// Fewest and most rows the output list shows before it scrolls; fewer while an output
/// is being edited under it, so the editor stays in view.
const LIST_MIN_ROWS: f32 = 3.0;
const LIST_MAX_ROWS: f32 = 12.0;
const LIST_MAX_ROWS_EDITING: f32 = 6.0;
/// Share of the list's width each column gets: status, output, target, input, parameter,
/// delay and how often it fires.
const OUTPUT_COLUMNS: [f32; 7] = [0.05, 0.2, 0.24, 0.2, 0.15, 0.08, 0.08];
const OUTPUT_HEADINGS: [&str; 7] = ["", "My output", "Target", "Input", "Parameter", "Delay", "Fires"];
const INPUT_COLUMNS: [f32; 7] = [0.05, 0.25, 0.2, 0.2, 0.14, 0.08, 0.08];
const INPUT_HEADINGS: [&str; 7] = ["", "From", "Its output", "My input", "Parameter", "Delay", "Fires"];

/// An input or output a class has: its name, parameter type and help.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PortInfo {
    pub name: String,
    pub kind: String,
    pub description: String,
}

/// One output shown on the Outputs tab.
pub(super) struct OutputRow {
    pub connection: Connection,
    /// What the map's logic says about it, from the first entity that has it.
    pub wire: Option<Wire>,
}

/// What the two tabs show, copied out of the editor.
#[derive(Default)]
pub(super) struct IoSnapshot {
    /// The outputs of each entity the window edits.
    lists: Vec<(u32, Vec<Connection>)>,
    /// The outputs shown: all of a single entity's, or those every entity has.
    pub rows: Vec<OutputRow>,
    /// How many outputs the entities have that are not shown because not all share them.
    unshared: usize,
    /// The outputs anywhere in the map that reach the entity, for a single entity.
    pub inputs: Vec<Wire>,
    logic: std::sync::Arc<LogicIndex>,
    class_outputs: Vec<PortInfo>,
    class_inputs: Vec<PortInfo>,
    /// The inputs the picked row's targets take.
    target_inputs: Vec<PortInfo>,
    /// The classes the map's entities use, for targeting by class.
    map_classes: Vec<(String, usize)>,
    /// Whether the window edits the world, which has no outputs.
    world: bool,
}

impl IoSnapshot {
    /// How many shown outputs have something wrong.
    pub fn output_issues(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.wire.as_ref().is_some_and(|wire| !wire.issues.is_empty()))
            .count()
    }

    /// How many outputs that reach the entity have something wrong.
    pub fn input_issues(&self) -> usize {
        self.inputs.iter().filter(|wire| !wire.issues.is_empty()).count()
    }
}

/// A target being picked with a click on an entity in a view.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TargetPick {
    /// The entities whose output gets the name.
    ids: Vec<u32>,
    /// The output as it was when the pick started.
    connection: Connection,
}

/// What the tabs remember between frames.
#[derive(Default)]
pub(super) struct IoState {
    /// The rows picked in the list.
    picked: BTreeSet<usize>,
    /// The row the editor under the list shows.
    current: Option<usize>,
    filter: String,
    /// Outputs copied with Copy, for Paste on any entity.
    copied: Vec<Connection>,
    /// The output to pick once the window shows the entity it belongs to.
    pub focus: Option<Connection>,
    pick: Option<TargetPick>,
    picked_input: Option<usize>,
}

impl IoState {
    /// Forgets the picked rows, as when the window shows other entities.
    pub fn reset(&mut self) {
        self.picked.clear();
        self.current = None;
        self.picked_input = None;
    }

    fn pick_only(&mut self, row: usize) {
        self.picked = BTreeSet::from([row]);
        self.current = Some(row);
    }
}

fn ports(class: Option<&EntityClass>, inputs: bool) -> Vec<PortInfo> {
    let mut found: Vec<PortInfo> = class
        .map(|class| if inputs { &class.inputs } else { &class.outputs })
        .into_iter()
        .flatten()
        .map(|port| PortInfo {
            name: port.name.clone(),
            kind: port.kind.clone(),
            description: port.description.clone(),
        })
        .collect();
    let mut add = |name: &str, kind: &str, description: &str| {
        if !found.iter().any(|port| port.name.eq_ignore_ascii_case(name)) {
            found.push(PortInfo {
                name: name.to_owned(),
                kind: kind.to_owned(),
                description: description.to_owned(),
            });
        }
    };
    if inputs {
        for (name, kind, description) in UNIVERSAL_INPUTS {
            add(name, kind, description);
        }
    } else {
        for (name, description) in UNIVERSAL_OUTPUTS {
            add(name, "void", description);
        }
    }
    found
}

/// Copies what the tabs show out of the editor. `current` is the row the editor under
/// the list shows, whose targets decide which inputs are offered.
pub(super) fn snapshot(editor: &Editor, ids: &[u32], class: Option<&EntityClass>, state: &IoState) -> IoSnapshot {
    let logic = editor.logic();
    let world = editor.document.as_ref().and_then(|document| document.vmf.world()).and_then(|world| world.id());
    let lists: Vec<(u32, Vec<Connection>)> = ids
        .iter()
        .filter(|id| Some(**id) != world)
        .filter_map(|id| Some((*id, editor.entity(*id)?.connections())))
        .collect();
    let mut rows = Vec::new();
    let mut unshared = 0;
    if let Some((first, connections)) = lists.first() {
        let wires: Vec<&Wire> = logic.outputs_of(*first).collect();
        for (row, connection) in connections.iter().enumerate() {
            let shared = lists[1..].iter().all(|(_, other)| other.contains(connection));
            if shared {
                rows.push(OutputRow {
                    connection: connection.clone(),
                    wire: wires.get(row).filter(|wire| wire.connection == *connection).map(|wire| (*wire).clone()),
                });
            }
        }
        let total: usize = lists.iter().map(|(_, list)| list.len()).sum();
        unshared = total - rows.len() * lists.len();
    }
    let inputs = match lists.as_slice() {
        [(id, _)] => logic.inputs_of(*id).cloned().collect(),
        _ => Vec::new(),
    };
    let target_inputs = state
        .current
        .and_then(|row| rows.get(row))
        .map(|row| {
            let targets = row.wire.as_ref().map(|wire| wire.targets.as_slice()).unwrap_or_default();
            let mut classes: Vec<&EntityClass> = targets
                .iter()
                .filter_map(|id| editor.entity(*id))
                .filter_map(|entity| editor.entity_class(entity.classname()))
                .collect();
            classes.dedup_by(|a, b| a.name == b.name);
            let mut found: Vec<PortInfo> = Vec::new();
            for class in &classes {
                for port in ports(Some(class), true) {
                    if !found.iter().any(|known| known.name.eq_ignore_ascii_case(&port.name)) {
                        found.push(port);
                    }
                }
            }
            if found.is_empty() {
                found = ports(None, true);
            }
            found
        })
        .unwrap_or_default();
    IoSnapshot {
        world: lists.is_empty() && !ids.is_empty(),
        lists,
        rows,
        unshared,
        inputs,
        class_outputs: ports(class, false),
        class_inputs: ports(class, true),
        target_inputs,
        map_classes: editor.map_classnames(),
        logic,
    }
}

/// Finishes or drops a target being picked. Returns the entities to select again and the
/// change to make when an entity was clicked.
pub(super) fn finish_pick(editor: &mut Editor, state: &mut IoState) -> Option<Vec<(u32, Vec<Connection>)>> {
    let pick = state.pick.clone()?;
    if !editor.properties_open {
        state.pick = None;
        return None;
    }
    let now = editor.property_targets();
    if now == pick.ids {
        return None;
    }
    state.pick = None;
    let clicked = now.iter().find(|id| !pick.ids.contains(id)).or(now.first()).copied();
    let name = clicked
        .and_then(|id| editor.entity(id))
        .and_then(|entity| entity.get("targetname"))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let owners = pick.ids.iter().map(|id| crate::scene::Owner::Entity(*id));
    editor.select(owners, crate::editor::SelectMode::Replace);
    let Some(name) = name else {
        editor.message = "That entity has no name. Give it a name to target it.".to_owned();
        return None;
    };
    let mut edited = pick.connection.clone();
    edited.target = name;
    let lists = pick
        .ids
        .iter()
        .filter_map(|id| {
            let mut list = editor.entity(*id)?.connections();
            let at = list.iter().position(|connection| *connection == pick.connection)?;
            list[at] = edited.clone();
            Some((*id, list))
        })
        .collect();
    state.focus = Some(edited);
    Some(lists)
}

/// The colour and icon that say how an output is doing.
pub(in crate::app) fn status(wire: Option<&Wire>) -> (&'static str, Color32) {
    match wire.and_then(Wire::severity) {
        Some(Severity::Error) => (icon::X_CIRCLE, WARNING),
        Some(Severity::Warning) => (icon::WARNING, CAUTION),
        None => (icon::CHECK_CIRCLE, FINE),
    }
}

/// How often an output fires, in a word.
pub(in crate::app) fn fires(refires: i32) -> String {
    match refires {
        1 => "once".to_owned(),
        count if count > 1 => format!("{count}×"),
        _ => "always".to_owned(),
    }
}

/// A delay for a list: empty when there is none.
pub(in crate::app) fn delay_text(delay: f64) -> String {
    if delay > 0.0 {
        logic::seconds(delay)
    } else {
        String::new()
    }
}

/// One cell of a list row.
pub(in crate::app) struct Cell {
    pub text: String,
    pub color: Option<Color32>,
    pub strong: bool,
    pub italics: bool,
}

impl Cell {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            color: None,
            strong: false,
            italics: false,
        }
    }

    pub fn colored(text: impl Into<String>, color: Color32) -> Self {
        Self {
            color: Some(color),
            ..Self::plain(text)
        }
    }
}

/// The headings of a list, laid out like its rows.
pub(in crate::app) fn list_header(ui: &mut egui::Ui, columns: &[f32], headings: &[&str]) {
    let cells: Vec<Cell> = headings.iter().map(|heading| Cell::colored(*heading, MUTED)).collect();
    list_row(ui, columns, &cells, false, Sense::hover());
}

/// One row of a list: cells cut to their columns, on a band that shows when the row is
/// picked or under the pointer.
pub(in crate::app) fn list_row(
    ui: &mut egui::Ui,
    columns: &[f32],
    cells: &[Cell],
    picked: bool,
    sense: Sense,
) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, ROW_HEIGHT), sense);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let visuals = ui.visuals();
    if picked {
        ui.painter().rect_filled(rect, 3.0, visuals.selection.bg_fill.gamma_multiply(0.55));
    } else if response.hovered() && sense != Sense::hover() {
        ui.painter().rect_filled(rect, 3.0, visuals.widgets.hovered.weak_bg_fill);
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut left = rect.left() + 4.0;
    for (share, cell) in columns.iter().zip(cells) {
        let cell_width = share * (width - 8.0);
        let cell_rect = egui::Rect::from_min_size(egui::pos2(left, rect.top()), egui::vec2(cell_width - 6.0, ROW_HEIGHT));
        let color = match (cell.color, cell.strong) {
            (Some(color), _) => color,
            (None, true) => visuals.strong_text_color(),
            (None, false) => visuals.text_color(),
        };
        let mut format = egui::TextFormat::simple(font.clone(), color);
        format.italics = cell.italics;
        let mut job = egui::text::LayoutJob::single_section(cell.text.clone(), format);
        job.wrap = egui::text::TextWrapping::truncate_at_width(cell_rect.width());
        let galley = ui.fonts(|fonts| fonts.layout_job(job));
        let at = egui::pos2(cell_rect.left(), cell_rect.center().y - galley.size().y * 0.5);
        let painter = ui.painter().with_clip_rect(cell_rect);
        if cell.strong {
            painter.galley(at + egui::vec2(BOLD_OFFSET, 0.0), galley.clone(), color);
        }
        painter.galley(at, galley, color);
        left += cell_width;
    }
    response
}

/// The target of an output as a list cell: bold when it reaches several entities, as in
/// Hammer, red when it reaches none, and slanted when only the game knows what it is.
pub(in crate::app) fn target_cell(connection: &Connection, wire: Option<&Wire>) -> Cell {
    let mut cell = Cell::plain(connection.target.clone());
    let Some(wire) = wire else { return cell };
    if wire.runtime || wire.instanced {
        cell.italics = true;
        cell.color = Some(MUTED);
    } else if wire.targets.is_empty() {
        cell.color = Some(WARNING);
    } else if wire.targets.len() > 1 {
        cell.strong = true;
        cell.text = format!("{} ({})", connection.target, wire.targets.len());
    }
    cell
}

fn output_cells(row: &OutputRow) -> Vec<Cell> {
    let connection = &row.connection;
    let (glyph, color) = status(row.wire.as_ref());
    vec![
        Cell::colored(glyph, color),
        Cell::colored(connection.output.clone(), OUTPUT_COLOR),
        target_cell(connection, row.wire.as_ref()),
        Cell::colored(connection.input.clone(), INPUT_COLOR),
        Cell::plain(connection.parameter.clone()),
        Cell::plain(delay_text(connection.delay)),
        Cell::colored(fires(connection.refires), MUTED),
    ]
}

/// The lists of every edited entity after `edit` changed the entity's own copy of the
/// shown rows. With one entity the rows are its whole list; with several, each entity's
/// matching outputs are changed and the rest are left alone.
fn edited_lists(snapshot: &IoSnapshot, edit: &RowEdit) -> Vec<(u32, Vec<Connection>)> {
    snapshot
        .lists
        .iter()
        .map(|(id, list)| {
            let mut list = list.clone();
            match edit {
                RowEdit::Add(added) => list.extend(added.iter().cloned()),
                RowEdit::Replace(old, new) => {
                    if let Some(at) = list.iter().position(|connection| connection == old) {
                        list[at] = new.clone();
                    }
                }
                RowEdit::Remove(removed) => {
                    for connection in removed {
                        if let Some(at) = list.iter().position(|other| other == connection) {
                            list.remove(at);
                        }
                    }
                }
                RowEdit::Duplicate(copied) => {
                    for connection in copied {
                        if let Some(at) = list.iter().rposition(|other| other == connection) {
                            list.insert(at + 1, connection.clone());
                        }
                    }
                }
                RowEdit::Swap(a, b) => {
                    if *a < list.len() && *b < list.len() {
                        list.swap(*a, *b);
                    }
                }
            }
            (*id, list)
        })
        .collect()
}

/// A change to the shown outputs.
enum RowEdit {
    Add(Vec<Connection>),
    Replace(Connection, Connection),
    Remove(Vec<Connection>),
    Duplicate(Vec<Connection>),
    /// Swaps two rows of a single entity.
    Swap(usize, usize),
}

fn matches_filter(connection: &Connection, filter: &str) -> bool {
    let filter = filter.trim().to_ascii_lowercase();
    filter.is_empty()
        || [&connection.output, &connection.target, &connection.input, &connection.parameter]
            .iter()
            .any(|field| field.to_ascii_lowercase().contains(&filter))
}

pub(super) fn outputs_tab(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    snapshot: &IoSnapshot,
    changes: &mut Vec<Change>,
    help: &mut Option<(String, String)>,
) {
    if snapshot.world {
        ui.label(RichText::new("The world fires no outputs. Select an entity.").color(MUTED));
        return;
    }
    let rows = &snapshot.rows;
    if let Some(focus) = state.io.focus.take() {
        if let Some(row) = rows.iter().position(|row| row.connection == focus) {
            state.io.pick_only(row);
        }
    }
    state.io.picked.retain(|row| *row < rows.len());
    state.io.current = state.io.current.filter(|row| *row < rows.len());
    let single = snapshot.lists.len() == 1;
    let picked: Vec<Connection> = state.io.picked.iter().map(|row| rows[*row].connection.clone()).collect();
    let mut edit: Option<RowEdit> = None;

    ui.horizontal(|ui| {
        if ui
            .button(format!("{} Add", icon::PLUS))
            .on_hover_text("Add an output")
            .clicked()
        {
            let added = Connection {
                output: snapshot.class_outputs.first().map(|port| port.name.clone()).unwrap_or_default(),
                target: String::new(),
                input: String::new(),
                parameter: String::new(),
                delay: 0.0,
                refires: -1,
            };
            state.io.focus = Some(added.clone());
            edit = Some(RowEdit::Add(vec![added]));
        }
        let any = !picked.is_empty();
        if ui
            .add_enabled(any, egui::Button::new(icon::COPY_SIMPLE))
            .on_hover_text("Duplicate the picked outputs")
            .clicked()
        {
            edit = Some(RowEdit::Duplicate(picked.clone()));
        }
        if ui
            .add_enabled(any, egui::Button::new(icon::TRASH))
            .on_hover_text("Delete the picked outputs (Delete)")
            .clicked()
        {
            edit = Some(RowEdit::Remove(picked.clone()));
        }
        ui.separator();
        if ui
            .add_enabled(any, egui::Button::new(format!("{} Copy", icon::COPY)))
            .on_hover_text("Copy the picked outputs, to paste on this or another entity")
            .clicked()
        {
            state.io.copied.clone_from(&picked);
        }
        let paste = match state.io.copied.len() {
            0 => format!("{} Paste", icon::CLIPBOARD_TEXT),
            count => format!("{} Paste ({count})", icon::CLIPBOARD_TEXT),
        };
        if ui
            .add_enabled(!state.io.copied.is_empty(), egui::Button::new(paste))
            .on_hover_text("Add the copied outputs to the selected entities")
            .clicked()
        {
            state.io.focus = state.io.copied.first().cloned();
            edit = Some(RowEdit::Add(state.io.copied.clone()));
        }
        ui.separator();
        let current = state.io.current.filter(|_| single && state.io.filter.trim().is_empty());
        let up = current.filter(|row| *row > 0);
        if ui
            .add_enabled(up.is_some(), egui::Button::new(icon::ARROW_UP))
            .on_hover_text("Move the output up. Outputs that fire together fire in list order.")
            .clicked()
        {
            if let Some(row) = up {
                state.io.pick_only(row - 1);
                edit = Some(RowEdit::Swap(row, row - 1));
            }
        }
        let down = current.filter(|row| row + 1 < rows.len());
        if ui
            .add_enabled(down.is_some(), egui::Button::new(icon::ARROW_DOWN))
            .on_hover_text("Move the output down")
            .clicked()
        {
            if let Some(row) = down {
                state.io.pick_only(row + 1);
                edit = Some(RowEdit::Swap(row, row + 1));
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.io.filter)
                    .hint_text(format!("{} Filter", icon::MAGNIFYING_GLASS))
                    .desired_width(130.0),
            );
        });
    });
    ui.add_space(4.0);

    if !single {
        let note = match snapshot.unshared {
            0 => format!("Outputs all {} entities have. Changes go to every one.", snapshot.lists.len()),
            count => format!(
                "Outputs all {} entities have. {count} more are not shared and are hidden.",
                snapshot.lists.len()
            ),
        };
        ui.label(RichText::new(note).color(MUTED));
    }
    if rows.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("No outputs yet. Add one to make this entity fire inputs on others.").color(MUTED));
    } else {
        output_list(ui, state, snapshot, changes, &mut edit);
    }

    let remove_key = !picked.is_empty()
        && ui.memory(|memory| memory.focused().is_none())
        && ui.input(|input| input.key_pressed(egui::Key::Delete));
    if remove_key {
        edit = Some(RowEdit::Remove(picked));
    }

    if let Some(row) = state.io.current {
        ui.add_space(6.0);
        if let Some(changed) = output_editor(ui, state, snapshot, row, changes, help) {
            edit = Some(RowEdit::Replace(rows[row].connection.clone(), changed.clone()));
            state.io.focus = Some(changed);
        }
    } else if !rows.is_empty() {
        ui.add_space(6.0);
        ui.label(RichText::new("Click an output to edit it. Double-click one to go to its target.").color(MUTED));
    }

    if let Some(edit) = edit {
        if !matches!(edit, RowEdit::Replace(..)) {
            state.drafts.retain(|key, _| !key.starts_with("out:"));
        }
        if matches!(edit, RowEdit::Remove(_)) {
            state.io.picked.clear();
            state.io.current = None;
        }
        changes.push(Change::Outputs(edited_lists(snapshot, &edit)));
    }
}

fn output_list(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    snapshot: &IoSnapshot,
    changes: &mut Vec<Change>,
    edit: &mut Option<RowEdit>,
) {
    let rows = &snapshot.rows;
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(4))
        .show(ui, |ui| {
            list_header(ui, &OUTPUT_COLUMNS, &OUTPUT_HEADINGS);
            let most = if state.io.current.is_some() { LIST_MAX_ROWS_EDITING } else { LIST_MAX_ROWS };
            let height = (rows.len() as f32).clamp(LIST_MIN_ROWS, most) * (ROW_HEIGHT + 2.0);
            egui::ScrollArea::vertical()
                .id_salt("output_rows")
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (index, row) in rows.iter().enumerate() {
                        if !matches_filter(&row.connection, &state.io.filter) {
                            continue;
                        }
                        let picked = state.io.picked.contains(&index);
                        let response = list_row(ui, &OUTPUT_COLUMNS, &output_cells(row), picked, Sense::click());
                        let response = match row.wire.as_ref().filter(|wire| !wire.issues.is_empty()) {
                            Some(wire) => response.on_hover_text(wire.issue_text()),
                            None => response.on_hover_text(logic::sentence(&row.connection)),
                        };
                        let targets = row.wire.as_ref().map(|wire| wire.targets.clone()).unwrap_or_default();
                        if response.double_clicked() && !targets.is_empty() {
                            changes.push(Change::Go(targets.clone(), Some("inputs")));
                        } else if response.clicked() {
                            let modifiers = ui.input(|input| input.modifiers);
                            if modifiers.command {
                                if !state.io.picked.remove(&index) {
                                    state.io.picked.insert(index);
                                    state.io.current = Some(index);
                                }
                            } else if let (true, Some(anchor)) = (modifiers.shift, state.io.current) {
                                state.io.picked = (anchor.min(index)..=anchor.max(index)).collect();
                            } else {
                                state.io.pick_only(index);
                            }
                        }
                        response.context_menu(|ui| {
                            if !picked {
                                state.io.pick_only(index);
                            }
                            let chosen: Vec<Connection> =
                                state.io.picked.iter().filter_map(|row| rows.get(*row)).map(|row| row.connection.clone()).collect();
                            let go = ui.add_enabled(!targets.is_empty(), egui::Button::new("Go to target"));
                            if go.clicked() {
                                changes.push(Change::Go(targets.clone(), Some("inputs")));
                                ui.close_menu();
                            }
                            ui.separator();
                            if ui.button("Duplicate").clicked() {
                                *edit = Some(RowEdit::Duplicate(chosen.clone()));
                                ui.close_menu();
                            }
                            if ui.button("Copy").clicked() {
                                state.io.copied.clone_from(&chosen);
                                ui.close_menu();
                            }
                            if ui.button("Delete").clicked() {
                                *edit = Some(RowEdit::Remove(chosen));
                                ui.close_menu();
                            }
                        });
                    }
                });
        });
}

/// The editor for one output. Returns the output as edited when a field changed.
fn output_editor(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    snapshot: &IoSnapshot,
    row: usize,
    changes: &mut Vec<Change>,
    help: &mut Option<(String, String)>,
) -> Option<Connection> {
    let shown = &snapshot.rows[row];
    let output = &shown.connection;
    let wire = shown.wire.as_ref();
    let mut edited = output.clone();
    let mut changed = false;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            sentence(ui, output, wire);
        });
        for issue in wire.into_iter().flat_map(|wire| &wire.issues) {
            let color = match issue.kind.severity() {
                Severity::Error => WARNING,
                Severity::Warning => CAUTION,
            };
            ui.label(RichText::new(format!("{} {}", icon::WARNING, issue.text)).color(color));
        }
        ui.add_space(4.0);
        let width = (ui.available_width() - 150.0).max(160.0);
        egui::Grid::new("output_editor")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label("My output");
                if let Some(text) = port_field(
                    ui,
                    state,
                    format!("out:{row}:output"),
                    &output.output,
                    &snapshot.class_outputs,
                    width,
                    help,
                ) {
                    edited.output = text;
                    changed = true;
                }
                ui.end_row();

                ui.label("Target entity");
                ui.horizontal(|ui| {
                    let key = format!("out:{row}:target");
                    let (_, committed) =
                        completing_field(ui, &mut state.drafts, key, &output.target, "name, class or name*", width - 62.0, || {
                            target_suggestions(snapshot)
                        });
                    if let Some(text) = committed {
                        edited.target = text;
                        changed = true;
                    }
                    let picking = state.io.pick.is_some();
                    let dropper = ui
                        .add(egui::Button::new(icon::EYEDROPPER).selected(picking))
                        .on_hover_text("Pick the target: click a named entity in a view");
                    if dropper.clicked() {
                        state.io.pick = (!picking).then(|| TargetPick {
                            ids: snapshot.lists.iter().map(|(id, _)| *id).collect(),
                            connection: output.clone(),
                        });
                    }
                    let targets = wire.map(|wire| wire.targets.clone()).unwrap_or_default();
                    let go = ui
                        .add_enabled(!targets.is_empty(), egui::Button::new(icon::ARROW_BEND_UP_RIGHT))
                        .on_hover_text("Go to the target and show what fires its inputs");
                    if go.clicked() {
                        changes.push(Change::Go(targets, Some("inputs")));
                    }
                });
                ui.end_row();

                ui.label("Via this input");
                if let Some(text) = port_field(
                    ui,
                    state,
                    format!("out:{row}:input"),
                    &output.input,
                    &snapshot.target_inputs,
                    width,
                    help,
                ) {
                    edited.input = text;
                    changed = true;
                }
                ui.end_row();

                ui.label("Parameter");
                if let Some(text) = parameter_field(ui, state, snapshot, row, width) {
                    edited.parameter = text;
                    changed = true;
                }
                ui.end_row();

                ui.label("Delay");
                ui.horizontal(|ui| {
                    let delay = egui::DragValue::new(&mut edited.delay)
                        .speed(0.05)
                        .range(0.0..=f64::MAX)
                        .suffix(" s");
                    if ui.add(delay).on_hover_text("Seconds to wait before the input is sent").changed() {
                        changed = true;
                    }
                    ui.add_space(16.0);
                    let mut once = edited.refires == 1;
                    let tick = ui
                        .checkbox(&mut once, "Fire once only")
                        .on_hover_text("The output is removed after it fires the first time");
                    if tick.changed() {
                        edited.refires = if once { 1 } else { -1 };
                        changed = true;
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new("Limit").color(MUTED));
                    let limit = egui::DragValue::new(&mut edited.refires)
                        .range(-1..=i32::MAX)
                        .custom_formatter(|value, _| if value < 1.0 { "none".to_owned() } else { format!("{value}") })
                        .custom_parser(|text| text.trim().parse::<f64>().ok().or(Some(-1.0)));
                    if ui.add(limit).on_hover_text("How many times the output may fire").changed() {
                        if edited.refires == 0 {
                            edited.refires = -1;
                        }
                        changed = true;
                    }
                });
                ui.end_row();
            });
    });
    if state.io.pick.is_some() {
        ui.label(
            RichText::new(format!("{} Click a named entity in a view to target it. Esc cancels.", icon::EYEDROPPER))
                .color(CAUTION),
        );
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            state.io.pick = None;
        }
    }
    (changed && edited != *output).then_some(edited)
}

/// The output in words, with each part in the colour its column has.
fn sentence(ui: &mut egui::Ui, output: &Connection, wire: Option<&Wire>) {
    let blank = |text: &str| if text.trim().is_empty() { "…".to_owned() } else { text.trim().to_owned() };
    ui.label(RichText::new("When").color(MUTED));
    ui.label(RichText::new(blank(&output.output)).color(OUTPUT_COLOR).strong());
    ui.label(RichText::new("fires, send").color(MUTED));
    ui.label(RichText::new(blank(&output.input)).color(INPUT_COLOR).strong());
    ui.label(RichText::new("to").color(MUTED));
    let reach = match wire {
        Some(wire) if wire.runtime => " (decided in game)".to_owned(),
        Some(wire) if wire.instanced => " (inside an instance)".to_owned(),
        Some(wire) if wire.targets.len() > 1 => format!(" ({} entities)", wire.targets.len()),
        _ => String::new(),
    };
    ui.label(RichText::new(format!("{}{reach}", blank(&output.target))).strong());
    if !output.parameter.trim().is_empty() {
        ui.label(RichText::new("with").color(MUTED));
        ui.label(RichText::new(format!("\"{}\"", output.parameter.trim())).strong());
    }
    if output.delay > 0.0 {
        ui.label(RichText::new("after").color(MUTED));
        ui.label(RichText::new(logic::seconds(output.delay)).strong());
    }
    match output.refires {
        1 => {
            ui.label(RichText::new("once only").color(MUTED));
        }
        count if count > 1 => {
            ui.label(RichText::new(format!("at most {count} times")).color(MUTED));
        }
        _ => {}
    }
}

/// Names to offer for a target: the map's names with how many entities have each, the
/// names only the game knows, and the classes the map uses.
fn target_suggestions(snapshot: &IoSnapshot) -> Vec<Suggestion> {
    let names = snapshot.logic.names.iter().map(|(name, count)| match count {
        1 => Suggestion::plain(name),
        count => Suggestion::noted(name, format!("{count} entities")),
    });
    let runtime = RUNTIME_TARGETS.iter().map(|(name, note)| Suggestion::noted(*name, *note));
    let classes = snapshot
        .map_classes
        .iter()
        .map(|(name, count)| Suggestion::noted(name, format!("class, {count} in map")));
    names.chain(runtime).chain(classes).collect()
}

/// A text field for an output or input name, with a menu of the names on offer and their
/// help. The field suggests those names, with their help, as they are typed.
fn port_field(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    key: String,
    current: &str,
    ports: &[PortInfo],
    width: f32,
    help: &mut Option<(String, String)>,
) -> Option<String> {
    ui.horizontal(|ui| {
        let (response, mut committed) =
            completing_field(ui, &mut state.drafts, key.clone(), current, "", width - 34.0, || {
                ports
                    .iter()
                    .map(|port| Suggestion::noted(&port.name, &port.description))
                    .collect()
            });
        if response.hovered() || response.has_focus() {
            if let Some(port) = ports.iter().find(|port| port.name.eq_ignore_ascii_case(current)) {
                *help = Some((format!("{} ({})", port.name, kind_label(&port.kind)), port.description.clone()));
            }
        }
        let typed = draft_text(&state.drafts, &key, current).to_ascii_lowercase();
        ui.add_enabled_ui(!ports.is_empty(), |ui| {
            ui.menu_button(icon::CARET_DOWN, |ui| {
                ui.set_max_height(320.0);
                ui.set_min_width(260.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for port in ports {
                        let name = port.name.to_ascii_lowercase();
                        if !typed.is_empty() && !name.contains(&typed) && !current.eq_ignore_ascii_case(&typed) {
                            continue;
                        }
                        let label = match port.kind.as_str() {
                            "" | "void" => port.name.clone(),
                            kind => format!("{}  ‹{kind}›", port.name),
                        };
                        let item = ui.selectable_label(port.name.eq_ignore_ascii_case(current), label);
                        let item = if port.description.is_empty() {
                            item
                        } else {
                            item.on_hover_text(&port.description)
                        };
                        if item.clicked() {
                            state.drafts.remove(&key);
                            committed = Some(port.name.clone());
                            ui.close_menu();
                        }
                    }
                });
            });
        });
        committed
    })
    .inner
}

/// A parameter type as the help line names it.
fn kind_label(kind: &str) -> String {
    match kind {
        "" | "void" => "no value".to_owned(),
        kind => format!("takes {}", logic::kind_words(kind)),
    }
}

/// The parameter field, with the editor that fits the type the input reads: a colour
/// button for colours, names for entity parameters, on and off for a bool, and a hint of
/// what to type for the rest.
fn parameter_field(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    snapshot: &IoSnapshot,
    row: usize,
    width: f32,
) -> Option<String> {
    let shown = &snapshot.rows[row];
    let output = &shown.connection;
    let wire = shown.wire.as_ref();
    let kind = wire.and_then(|wire| wire.input_kind.clone()).unwrap_or_default();
    let kind = kind.to_ascii_lowercase();
    let passes = wire.is_some_and(|wire| wire.passes_value);
    let void = matches!(kind.as_str(), "void");
    let hint = if void {
        "this input takes no value".to_owned()
    } else if passes {
        format!("empty uses the value {} passes", output.output.trim())
    } else if kind.is_empty() {
        "none".to_owned()
    } else {
        logic::kind_words(&kind).to_owned()
    };
    let key = format!("out:{row}:parameter");
    let mut committed = None;
    ui.horizontal(|ui| {
        let entity_names = matches!(kind.as_str(), "target_destination" | "target_source" | "target_name_or_class" | "ehandle");
        let extra = match kind.as_str() {
            "color255" | "bool" | "boolean" => 34.0,
            _ => 0.0,
        };
        let (_, text) = completing_field(ui, &mut state.drafts, key.clone(), &output.parameter, &hint, width - extra, || {
            if entity_names {
                target_suggestions(snapshot)
            } else {
                Vec::new()
            }
        });
        committed = text;
        match kind.as_str() {
            "color255" => {
                let mut parts = output.parameter.split_whitespace().filter_map(|part| part.parse::<f32>().ok());
                let mut next = || parts.next().unwrap_or(255.0).clamp(0.0, 255.0) as u8;
                let mut color = [next(), next(), next()];
                if ui.color_edit_button_srgb(&mut color).changed() {
                    state.drafts.remove(&key);
                    committed = Some(format!("{} {} {}", color[0], color[1], color[2]));
                }
            }
            "bool" | "boolean" => {
                let mut on = matches!(output.parameter.trim(), "1" | "true" | "yes");
                if ui.checkbox(&mut on, "").on_hover_text("On sends 1, off sends 0").changed() {
                    state.drafts.remove(&key);
                    committed = Some(if on { "1" } else { "0" }.to_owned());
                }
            }
            _ => {}
        }
    });
    committed
}

fn input_cells(logic: &LogicIndex, wire: &Wire) -> Vec<Cell> {
    let connection = &wire.connection;
    let (glyph, color) = status(Some(wire));
    let source = match logic.label(wire.source) {
        Some(label) if !label.name.is_empty() => format!("{} ({})", label.name, label.classname),
        _ => logic.short_label(wire.source),
    };
    vec![
        Cell::colored(glyph, color),
        Cell::plain(source),
        Cell::colored(connection.output.clone(), OUTPUT_COLOR),
        Cell::colored(connection.input.clone(), INPUT_COLOR),
        Cell::plain(connection.parameter.clone()),
        Cell::plain(delay_text(connection.delay)),
        Cell::colored(fires(connection.refires), MUTED),
    ]
}

pub(super) fn inputs_tab(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    snapshot: &IoSnapshot,
    changes: &mut Vec<Change>,
    help: &mut Option<(String, String)>,
) {
    if snapshot.lists.len() != 1 {
        ui.label(RichText::new("Select a single entity to see what fires its inputs.").color(MUTED));
        return;
    }
    let inputs = &snapshot.inputs;
    state.io.picked_input = state.io.picked_input.filter(|row| *row < inputs.len());
    ui.horizontal(|ui| {
        let picked = state.io.picked_input.map(|row| &inputs[row]);
        if ui
            .add_enabled(picked.is_some(), egui::Button::new(format!("{} Go to source", icon::ARROW_BEND_UP_LEFT)))
            .on_hover_text("Select the entity that fires this input and show its outputs (double-click)")
            .clicked()
        {
            if let Some(wire) = picked {
                changes.push(Change::Go(vec![wire.source], Some("outputs")));
                state.io.focus = Some(wire.connection.clone());
            }
        }
        let mut sources: Vec<u32> = inputs.iter().map(|wire| wire.source).collect();
        sources.sort_unstable();
        sources.dedup();
        if ui
            .add_enabled(!sources.is_empty(), egui::Button::new("Select all sources"))
            .on_hover_text("Select every entity that fires an input of this one")
            .clicked()
        {
            changes.push(Change::Go(sources, Some("outputs")));
        }
    });
    ui.add_space(4.0);
    if inputs.is_empty() {
        ui.label(RichText::new("No output in the map reaches this entity.").color(MUTED));
    } else {
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::same(4))
            .show(ui, |ui| {
                list_header(ui, &INPUT_COLUMNS, &INPUT_HEADINGS);
                ui.spacing_mut().item_spacing.y = 2.0;
                for (index, wire) in inputs.iter().enumerate() {
                    let picked = state.io.picked_input == Some(index);
                    let cells = input_cells(&snapshot.logic, wire);
                    let response = list_row(ui, &INPUT_COLUMNS, &cells, picked, Sense::click());
                    let hover = if wire.issues.is_empty() {
                        let via = TargetPattern::new(&wire.connection.target);
                        if via.is_wildcard() {
                            format!("Reaches this entity through the wildcard {}", wire.connection.target)
                        } else {
                            logic::sentence(&wire.connection)
                        }
                    } else {
                        wire.issue_text()
                    };
                    let response = response.on_hover_text(hover);
                    if response.double_clicked() {
                        changes.push(Change::Go(vec![wire.source], Some("outputs")));
                        state.io.focus = Some(wire.connection.clone());
                    } else if response.clicked() {
                        state.io.picked_input = Some(index);
                    }
                }
            });
    }
    ui.add_space(8.0);
    let heading = format!("Inputs this entity takes ({})", snapshot.class_inputs.len());
    egui::CollapsingHeader::new(heading)
        .id_salt("class_inputs")
        .default_open(inputs.is_empty())
        .show(ui, |ui| {
            for port in &snapshot.class_inputs {
                let used = inputs
                    .iter()
                    .filter(|wire| wire.connection.input.trim().eq_ignore_ascii_case(&port.name))
                    .count();
                let response = ui
                    .horizontal(|ui| {
                        ui.label(RichText::new(&port.name).color(INPUT_COLOR));
                        if !matches!(port.kind.as_str(), "" | "void") {
                            ui.label(RichText::new(format!("‹{}›", port.kind)).color(MUTED));
                        }
                        if used > 0 {
                            ui.label(RichText::new(format!("{} {used}", icon::ARROW_SQUARE_IN)).color(FINE));
                        }
                    })
                    .response;
                if response.hovered() {
                    *help = Some((format!("{} ({})", port.name, kind_label(&port.kind)), port.description.clone()));
                }
            }
        });
}
