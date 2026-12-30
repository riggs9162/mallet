//! The Object Properties window (Alt+Enter or double-click): Hammer's entity dialog laid
//! out as one resizable window. Keyvalues get editors that match their FGD type, help for
//! the hovered key shows at the bottom instead of in a side box, and every change is an
//! undoable edit. A field applies when it loses focus, and Apply at the bottom applies
//! whatever is still being typed, as Hammer's Apply does.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{self, Color32, RichText};
use egui_phosphor::regular as icon;
use mallet_content::model::ModelDetails;
use mallet_content::{ClassKind, EntityClass, Property};
use mallet_vmf::{Connection, Entity};

mod io;
pub(super) use io::{delay_text, fires, list_header, list_row, status, target_cell, Cell, INPUT_COLOR, OUTPUT_COLOR};

use super::completion::{self, Suggestion};
use super::MalletApp;
use crate::dock_layout::DockPane;
use crate::editor::{Editor, SelectMode, UserGroupRow};
use crate::scene::{entity_model_key, model_key, Owner};

const LABEL_WIDTH: f32 = 170.0;
const MAX_CLASS_ITEMS: usize = 300;
const WARNING: Color32 = Color32::from_rgb(235, 110, 90);
const MUTED: Color32 = Color32::from_gray(140);

/// The window's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Keyvalues,
    Outputs,
    Inputs,
    Flags,
    Model,
    VisGroups,
}

/// What the window remembers between frames.
#[derive(Default)]
pub(super) struct PropertiesState {
    tab: Tab,
    /// Shows every key as plain text, like Hammer with SmartEdit off.
    raw: bool,
    filter: String,
    /// Text being typed into a field, by field, until it loses focus.
    drafts: HashMap<String, String>,
    /// The map, by its document's serial number, and the entities the drafts belong to;
    /// drafts are dropped when this changes. A map read again is another document, whose
    /// ids may stand for other entities.
    drafts_for: (Option<u64>, Vec<u32>),
    io: io::IoState,
    new_key: (String, String),
    /// The Frame slider's place while it is dragged; the `cycle` key is set when it is let go.
    cycle: Option<f32>,
    /// Width of the value column, from the window's width at the start of the frame.
    /// Fields never ask for the space that is left, which would widen the window a
    /// little every frame.
    field_width: f32,
}

/// One entity's keys merged over the whole selection.
enum Value {
    Missing,
    Same(String),
    Different,
}

/// Everything the window shows, copied out of the editor so the UI code can collect
/// changes and apply them afterwards.
struct Snapshot {
    ids: Vec<u32>,
    classname: Option<String>,
    /// Keys in the order of the first entity, then any others.
    keys: Vec<(String, Value)>,
    class: Option<EntityClass>,
    class_names: Vec<String>,
    /// What the Outputs and Inputs tabs show.
    io: io::IoSnapshot,
    targetnames: Vec<String>,
    /// The side list key that clicks in the 3D view pick faces for, when it is picked
    /// for these entities.
    picking: Option<String>,
    /// The sound position key that the next click in the 3D view places, when it is
    /// picked for these entities.
    positioning: Option<String>,
    /// The map's VisGroups, each with how many of the selected objects are in it.
    visgroups: Vec<(UserGroupRow, usize)>,
    /// How many objects are selected, which the VisGroups tab changes.
    selected: usize,
    /// The model the selected entities all show, for the Model tab.
    model: Option<ModelSnapshot>,
}

/// The model of the selected entities, when they all have the same one.
struct ModelSnapshot {
    path: String,
    /// What the model has; `None` until it has loaded, or when it cannot be.
    details: Option<Arc<ModelDetails>>,
    /// Whether the sequence is named by a `DefaultAnim` key, as dynamic props name it,
    /// besides being numbered by the `sequence` key every animated entity has.
    default_anim: bool,
}

impl Change {
    /// Whether the change sets the class, by the class field or the raw `classname` key.
    fn sets_class(&self) -> bool {
        match self {
            Self::SetClass(_) => true,
            Self::SetKey(key, _) => key.eq_ignore_ascii_case("classname"),
            _ => false,
        }
    }
}

/// A change made in the window, applied after drawing it.
enum Change {
    SetKey(String, String),
    /// Change the class, adding the new class's default keyvalues.
    SetClass(String),
    RemoveKey(String),
    Flag(u32, bool),
    /// Set several keys as one undo step.
    SetKeys(Vec<(String, String)>),
    /// The new outputs of each entity that changes.
    Outputs(Vec<(u32, Vec<Connection>)>),
    /// Select these entities, and show a tab of theirs.
    Go(Vec<u32>, Option<&'static str>),
    /// Open the model browser to pick a model for this key.
    BrowseModel(String),
    /// Open the soundscape browser to pick a soundscape for this key.
    BrowseSoundscape(String),
    /// Open the sound browser to pick a sound file or a game sound for this key.
    BrowseSound(String),
    BrowseParticle(String),
    /// Open the sky browser to pick the map's sky.
    BrowseSky,
    BrowseInstance(String),
    /// Open the map an instance places, as its `file` key names it, in a tab of its own.
    OpenInstance(String),
    FlattenInstances,
    /// Start picking faces for this side list key in the 3D view, or stop when it is
    /// being picked already.
    PickFaces(String),
    /// Start picking where this sound position key is with a click in the 3D view, or
    /// stop when it is being picked already.
    PickPosition(String),
    /// Put the selected objects in a VisGroup, or take them out of it.
    VisGroup(u32, bool),
}

impl MalletApp {
    /// Opens the window on the Outputs tab of the selected entity with `connection`
    /// picked, ready to edit.
    pub(super) fn show_output(&mut self, editor: &mut Editor, connection: Connection) {
        editor.properties_open = true;
        editor.properties_world = false;
        editor.properties_tab = Some("outputs".to_owned());
        self.properties.io.focus = Some(connection);
    }

    /// Draws the Object Properties window when it is open.
    pub(super) fn properties_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if !editor.properties_open {
            editor.stop_face_pick();
            editor.stop_position_pick();
            return;
        }
        let picked_target = io::finish_pick(editor, &mut self.properties.io);
        if let Some(Err(error)) = picked_target.map(|outputs| editor.set_outputs_on(outputs)) {
            editor.message = error;
        }
        let snapshot = snapshot(editor, self.properties.tab == Tab::VisGroups, &self.properties.io);
        let state = &mut self.properties;
        if let Some(tab) = editor.properties_tab.take() {
            state.tab = match tab.as_str() {
                "outputs" => Tab::Outputs,
                "inputs" => Tab::Inputs,
                "flags" => Tab::Flags,
                "model" => Tab::Model,
                "visgroups" => Tab::VisGroups,
                _ => Tab::Keyvalues,
            };
        }
        let shown = (editor.document.as_ref().map(|document| document.serial()), snapshot.ids.clone());
        if state.drafts_for != shown {
            state.drafts.clear();
            state.io.reset();
            state.drafts_for = shown;
        }
        let title = match (&snapshot.classname, snapshot.ids.len()) {
            (_, 0) => "Object Properties".to_owned(),
            (Some(classname), 1) => format!("Object Properties: {classname}"),
            (_, count) => format!("Object Properties: {count} entities"),
        };
        let mut open = true;
        let mut changes = Vec::new();
        let mut browse_model = None;
        let mut browse_soundscape = None;
        let mut browse_sound = None;
        let mut browse_particle = None;
        let mut browse_sky = false;
        let mut browse_instance = None;
        let mut open_instance = None;
        super::dialogs::show(
            ctx,
            DockPane::Properties,
            title,
            Some(&mut open),
            |window| {
                window
                    .id(egui::Id::new("object_properties"))
                    .default_size([640.0, 680.0])
                    .min_width(460.0)
                    .resizable(true)
                    .collapsible(false)
            },
            |ui| {
                if snapshot.ids.is_empty() {
                    ui.add_space(12.0);
                    ui.label(RichText::new("Select an entity or brush to see its properties.").color(MUTED));
                    return;
                }
                draw(ui, state, &snapshot, &mut changes);
            },
        );
        if !open {
            editor.properties_open = false;
            editor.properties_world = false;
        }
        let stale_pick = editor.face_pick.as_ref().is_some_and(|pick| {
            !editor.properties_open || pick.ids != snapshot.ids || pick.tab != editor.active_tab_id()
        });
        if stale_pick {
            editor.stop_face_pick();
        }
        let stale_position = editor
            .position_pick
            .as_ref()
            .is_some_and(|pick| pick.ids != snapshot.ids || pick.tab != editor.active_tab_id());
        if stale_position {
            editor.stop_position_pick();
        }
        changes.sort_by_key(|change| !change.sets_class());
        let mut ids = snapshot.ids.clone();
        for change in changes {
            let ids = &mut ids;
            let sets_class = change.sets_class();
            let result = match change {
                Change::SetClass(classname) | Change::SetKey(_, classname) if sets_class => {
                    editor.set_class_of_targets(ids, &classname).map(|shown| *ids = shown)
                }
                Change::SetKey(key, value) => editor.set_key_on(ids, &key, &value),
                Change::SetClass(classname) => editor.set_class_on(ids, &classname),
                Change::RemoveKey(key) => editor.remove_key_on(ids, &key),
                Change::Flag(bit, on) => editor.set_flag_on(ids, bit, on),
                Change::SetKeys(keys) => {
                    let keys: Vec<(String, Option<String>)> =
                        keys.into_iter().map(|(key, value)| (key, Some(value))).collect();
                    editor.set_keys_on(ids, &keys).map(|_| ())
                }
                Change::Outputs(outputs) => editor.set_outputs_on(outputs),
                Change::VisGroup(group, member) => editor.set_selection_in_visgroup(group, member).map(|_| ()),
                Change::Go(targets, tab) => {
                    editor.select(targets.into_iter().map(Owner::Entity), SelectMode::Replace);
                    editor.properties_world = false;
                    editor.properties_tab = tab.map(str::to_owned);
                    editor.center_2d_on_selection();
                    Ok(())
                }
                Change::BrowseModel(key) => {
                    browse_model = Some(key);
                    Ok(())
                }
                Change::BrowseSoundscape(key) => {
                    browse_soundscape = Some(key);
                    Ok(())
                }
                Change::BrowseSound(key) => {
                    browse_sound = Some(key);
                    Ok(())
                }
                Change::BrowseParticle(key) => {
                    browse_particle = Some(key);
                    Ok(())
                }
                Change::BrowseSky => {
                    browse_sky = true;
                    Ok(())
                }
                Change::BrowseInstance(key) => {
                    browse_instance = Some(key);
                    Ok(())
                }
                Change::OpenInstance(file) => {
                    open_instance = Some(file);
                    Ok(())
                }
                Change::FlattenInstances => editor.collapse_instances(),
                Change::PickFaces(key) => {
                    if snapshot.picking.as_ref() == Some(&key) {
                        editor.stop_face_pick();
                    } else {
                        editor.start_face_pick(ids.clone(), &key);
                    }
                    Ok(())
                }
                Change::PickPosition(key) => {
                    if snapshot.positioning.as_ref() == Some(&key) {
                        editor.stop_position_pick();
                    } else {
                        editor.start_position_pick(ids.clone(), &key);
                    }
                    Ok(())
                }
            };
            if let Err(error) = result {
                editor.message = error;
            }
        }
        if let Some(key) = browse_model {
            let pick = super::model_browser::Pick::Keys {
                ids: snapshot.ids.clone(),
                key,
            };
            self.open_model_browser(editor, pick);
        }
        if let Some(key) = browse_soundscape {
            let pick = super::model_browser::Pick::Keys {
                ids: snapshot.ids.clone(),
                key,
            };
            self.open_soundscape_browser(editor, pick);
        }
        if let Some(key) = browse_particle {
            let pick = super::model_browser::Pick::Keys {
                ids: snapshot.ids.clone(),
                key,
            };
            self.open_particle_browser(editor, pick);
        }
        if let Some(key) = browse_sound {
            let pick = super::model_browser::Pick::Keys {
                ids: snapshot.ids.clone(),
                key,
            };
            self.open_sound_browser(editor, pick);
        }
        if browse_sky {
            self.open_sky_browser(editor);
        }
        if let Some(key) = browse_instance {
            let pick = super::model_browser::Pick::Keys {
                ids: snapshot.ids.clone(),
                key,
            };
            self.open_instance_browser(editor, pick);
        }
        if let Some(file) = open_instance {
            if let Err(error) = super::instance_browser::open_instance_in_tab(editor, &file) {
                editor.message = error;
            }
        }
    }
}

/// Copies what the window shows out of the editor. `groups` asks for the selection's
/// VisGroups too, which only their tab needs.
fn snapshot(editor: &Editor, groups: bool, io_state: &io::IoState) -> Snapshot {
    let ids = editor.property_targets();
    let (group_counts, selected) = if groups {
        editor.selection_visgroups()
    } else {
        Default::default()
    };
    let entities: Vec<_> = ids.iter().filter_map(|id| editor.entity(*id)).collect();
    let mut keys: Vec<(String, Value)> = Vec::new();
    for (index, entity) in entities.iter().enumerate() {
        for item in &entity.items {
            let mallet_vmf::EntityItem::Key(pair) = item else {
                continue;
            };
            if keys.iter().any(|(key, _)| key.eq_ignore_ascii_case(&pair.key)) {
                continue;
            }
            // A key the earlier entities lack differs between them.
            let value = if index == 0 {
                Value::Same(pair.value.clone())
            } else {
                Value::Different
            };
            keys.push((pair.key.clone(), value));
        }
    }
    for (key, value) in &mut keys {
        if let Value::Same(first) = value {
            if entities.iter().any(|entity| entity.get(key) != Some(first.as_str())) {
                *value = Value::Different;
            }
        }
    }
    let classname = match entities.first() {
        Some(first) if entities.iter().all(|entity| entity.classname() == first.classname()) => {
            Some(first.classname().to_owned())
        }
        _ => None,
    };
    let class = classname.as_deref().and_then(|name| editor.entity_class(name)).cloned();
    let kind = class.as_ref().map_or(ClassKind::Point, |class| class.kind);
    let class_names = editor
        .game_data
        .as_deref()
        .map(|data| data.class_names(kind).into_iter().map(str::to_owned).collect())
        .unwrap_or_default();
    let io = io::snapshot(editor, &ids, class.as_ref(), io_state);
    let model = model_snapshot(editor, &entities, class.as_ref());
    let picking = editor
        .active_face_pick()
        .filter(|pick| pick.ids == ids)
        .map(|pick| pick.key.clone());
    let positioning = editor
        .active_position_pick()
        .filter(|pick| pick.ids == ids)
        .map(|pick| pick.key.clone());
    Snapshot {
        io,
        ids,
        classname,
        keys,
        class,
        class_names,
        targetnames: editor.targetnames(),
        picking,
        positioning,
        visgroups: editor
            .visgroups
            .user
            .iter()
            .map(|row| (row.clone(), group_counts.get(&row.id).copied().unwrap_or(0)))
            .collect(),
        selected,
        model,
    }
}

/// The model every one of `entities` has as its own `model` key, with what it has once
/// it has loaded. `None` when they have none or not all the same one.
fn model_snapshot(editor: &Editor, entities: &[&Entity], class: Option<&EntityClass>) -> Option<ModelSnapshot> {
    let own_model = |entity: &Entity| {
        entity
            .get("model")
            .map(model_key)
            .filter(|path| path.ends_with(".mdl"))
    };
    let first = entities.first()?;
    let path = own_model(first)?;
    if entities.iter().any(|entity| own_model(entity).as_deref() != Some(path.as_str())) {
        return None;
    }
    let details = entity_model_key(first, class).and_then(|key| editor.model_details.get(&key).cloned());
    let default_anim = class.is_some_and(|class| class.property("DefaultAnim").is_some())
        || entities.iter().any(|entity| entity.get("DefaultAnim").is_some());
    Some(ModelSnapshot {
        path,
        details,
        default_anim,
    })
}

fn draw(ui: &mut egui::Ui, state: &mut PropertiesState, snapshot: &Snapshot, changes: &mut Vec<Change>) {
    state.field_width = (ui.available_width() - LABEL_WIDTH - 48.0).max(140.0);
    header(ui, state, snapshot, changes);
    ui.add_space(4.0);
    let flags = snapshot
        .class
        .as_ref()
        .and_then(|class| class.property("spawnflags"))
        .filter(|property| !property.choices.is_empty());
    ui.horizontal(|ui| {
        ui.selectable_value(
            &mut state.tab,
            Tab::Keyvalues,
            format!("{} Keyvalues", icon::LIST_BULLETS),
        );
        let badge = |issues: usize| if issues > 0 { format!(" {}", icon::WARNING) } else { String::new() };
        ui.selectable_value(
            &mut state.tab,
            Tab::Outputs,
            format!(
                "{} Outputs ({}){}",
                icon::ARROW_SQUARE_OUT,
                snapshot.io.rows.len(),
                badge(snapshot.io.output_issues())
            ),
        );
        ui.selectable_value(
            &mut state.tab,
            Tab::Inputs,
            format!(
                "{} Inputs ({}){}",
                icon::ARROW_SQUARE_IN,
                snapshot.io.inputs.len(),
                badge(snapshot.io.input_issues())
            ),
        );
        if flags.is_some() {
            ui.selectable_value(&mut state.tab, Tab::Flags, format!("{} Flags", icon::FLAG));
        }
        if snapshot.model.is_some() {
            ui.selectable_value(&mut state.tab, Tab::Model, format!("{} Model", icon::CUBE));
        }
        ui.selectable_value(&mut state.tab, Tab::VisGroups, format!("{} VisGroups", icon::EYE));
    });
    if flags.is_none() && state.tab == Tab::Flags || snapshot.model.is_none() && state.tab == Tab::Model {
        state.tab = Tab::Keyvalues;
    }
    ui.separator();

    // The help box sits at the bottom; the tab gets the space above it.
    let mut help: Option<(String, String)> = None;
    let help_height = 74.0;
    let body_height = (ui.available_height() - help_height - 40.0).max(120.0);
    egui::ScrollArea::vertical()
        .id_salt(("properties_tab", state.tab as u8))
        .max_height(body_height)
        .auto_shrink([false, false])
        .show(ui, |ui| match state.tab {
            Tab::Keyvalues => keyvalues_tab(ui, state, snapshot, changes, &mut help),
            Tab::Outputs => io::outputs_tab(ui, state, &snapshot.io, changes, &mut help),
            Tab::Inputs => io::inputs_tab(ui, state, &snapshot.io, changes, &mut help),
            Tab::Flags => {
                if let Some(flags) = flags {
                    flags_tab(ui, snapshot, flags, changes);
                }
            }
            Tab::Model => {
                if let Some(model) = &snapshot.model {
                    model_tab(ui, state, snapshot, model, changes, &mut help);
                }
            }
            Tab::VisGroups => visgroups_tab(ui, snapshot, changes),
        });
    ui.separator();
    let (title, text) = help.unwrap_or_else(|| match &snapshot.class {
        Some(class) => (class.name.clone(), class.description.clone()),
        None => (
            "No FGD class".to_owned(),
            "Mallet has no game data for this class. Keys can still be edited as text.".to_owned(),
        ),
    });
    egui::ScrollArea::vertical()
        .id_salt("properties_help")
        .max_height(help_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.label(RichText::new(title).strong());
            ui.label(RichText::new(text).color(MUTED));
        });
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let pending = !state.drafts.is_empty();
        if ui
            .add_enabled(pending, egui::Button::new("Apply"))
            .on_hover_text("Apply what is still being typed; other changes apply as you make them")
            .clicked()
        {
            apply_drafts(state, changes);
        }
        if snapshot
            .classname
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(mallet_vmf::instance::INSTANCE_CLASS))
        {
            let label = if snapshot.ids.len() == 1 { "Flatten Instance" } else { "Flatten Instances" };
            if ui
                .add_enabled(!pending && changes.is_empty(), egui::Button::new(label))
                .on_hover_text("Make nested contents editable in this VMF. Other copies stay linked.")
                .on_disabled_hover_text("Apply pending property changes before flattening.")
                .clicked()
            {
                changes.push(Change::FlattenInstances);
            }
        }
    });
}

/// A tick box per VisGroup: ticked when every selected object is in the group, half
/// ticked when only some are.
fn visgroups_tab(ui: &mut egui::Ui, snapshot: &Snapshot, changes: &mut Vec<Change>) {
    if snapshot.visgroups.is_empty() {
        ui.label(
            RichText::new("The map has no VisGroups. Make one with View > Move Selection to VisGroup.").color(MUTED),
        );
        return;
    }
    if snapshot.selected == 0 {
        ui.label(RichText::new("Select brushes or entities to change their VisGroups.").color(MUTED));
    }
    for (row, count) in &snapshot.visgroups {
        ui.horizontal(|ui| {
            ui.add_space(14.0 * row.depth as f32);
            let mut member = *count > 0 && *count == snapshot.selected;
            let partial = *count > 0 && *count < snapshot.selected;
            let tick = egui::Checkbox::new(&mut member, row.name.as_str()).indeterminate(partial);
            if ui.add_enabled(snapshot.selected > 0, tick).clicked() {
                changes.push(Change::VisGroup(row.id, partial || member));
            }
        });
    }
}

/// Class name with a picker, and the entity id. The class field suggests the game's
/// classes as they are typed.
fn header(ui: &mut egui::Ui, state: &mut PropertiesState, snapshot: &Snapshot, changes: &mut Vec<Change>) {
    ui.horizontal(|ui| {
        let glyph = match snapshot.class.as_ref().map(|class| class.kind) {
            Some(ClassKind::Solid) => icon::CUBE,
            _ => icon::LIGHTBULB,
        };
        ui.label(RichText::new(glyph).size(20.0));
        let current = snapshot.classname.clone().unwrap_or_default();
        let hint = if snapshot.classname.is_none() {
            "(different classes)"
        } else {
            "classname"
        };
        let (_, committed) = completing_field(
            ui,
            &mut state.drafts,
            "classname".to_owned(),
            &current,
            hint,
            220.0,
            || completion::plain(&snapshot.class_names),
        );
        if let Some(value) = committed {
            changes.push(Change::SetClass(value));
        }
        ui.menu_button(icon::CARET_DOWN, |ui| {
            ui.set_max_height(360.0);
            let typed = state
                .drafts
                .get("classname")
                .cloned()
                .unwrap_or_default()
                .to_ascii_lowercase();
            egui::ScrollArea::vertical().show(ui, |ui| {
                let matching = snapshot
                    .class_names
                    .iter()
                    .filter(|name| typed.is_empty() || name.to_ascii_lowercase().contains(&typed));
                for name in matching.take(MAX_CLASS_ITEMS) {
                    if ui
                        .selectable_label(Some(name) == snapshot.classname.as_ref(), name)
                        .clicked()
                    {
                        state.drafts.remove("classname");
                        changes.push(Change::SetClass(name.clone()));
                        ui.close_menu();
                    }
                }
            });
        })
        .response
        .on_hover_text("Change the class");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ids = if snapshot.ids.len() == 1 {
                format!("id {}", snapshot.ids[0])
            } else {
                format!("{} entities", snapshot.ids.len())
            };
            ui.label(RichText::new(ids).color(MUTED));
        });
    });
}

fn keyvalues_tab(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    snapshot: &Snapshot,
    changes: &mut Vec<Change>,
    help: &mut Option<(String, String)>,
) {
    ui.horizontal(|ui| {
        ui.label(icon::MAGNIFYING_GLASS);
        ui.add(
            egui::TextEdit::singleline(&mut state.filter)
                .hint_text("Filter keys")
                .desired_width(180.0),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut smart = !state.raw;
            ui.toggle_value(&mut smart, "SmartEdit")
                .on_hover_text("Turn off to show every key as plain text and add keys of your own, as in Hammer");
            state.raw = !smart;
        });
    });
    ui.add_space(4.0);
    let filter = state.filter.to_ascii_lowercase();
    let shown = |name: &str, display: &str| {
        filter.is_empty()
            || name.to_ascii_lowercase().contains(&filter)
            || display.to_ascii_lowercase().contains(&filter)
    };
    let value_of = |key: &str| {
        snapshot
            .keys
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map_or(&Value::Missing, |(_, value)| value)
    };

    if state.raw || snapshot.class.is_none() {
        egui::Grid::new("raw_keys")
            .num_columns(3)
            .striped(true)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                for (key, value) in &snapshot.keys {
                    if key.eq_ignore_ascii_case("id") || !shown(key, key) {
                        continue;
                    }
                    key_label(ui, key);
                    let (current, hint) = current_and_hint(value, "");
                    let width = state.field_width - 30.0;
                    let (_, committed) = completing_field(
                        ui,
                        &mut state.drafts,
                        format!("raw:{key}"),
                        &current,
                        &hint,
                        width,
                        || value_suggestions(snapshot, key),
                    );
                    if let Some(text) = committed {
                        changes.push(Change::SetKey(key.clone(), text));
                    }
                    let removable = !key.eq_ignore_ascii_case("classname");
                    if ui
                        .add_enabled(removable, egui::Button::new(icon::TRASH).small())
                        .on_hover_text("Remove this key")
                        .clicked()
                    {
                        changes.push(Change::RemoveKey(key.clone()));
                    }
                    ui.end_row();
                }
                let (new_key, new_value) = &mut state.new_key;
                completion::completing_text_edit(
                    ui,
                    egui::Id::new("properties_new_key"),
                    new_key,
                    || key_suggestions(snapshot),
                    |edit| edit.hint_text("new key").desired_width(LABEL_WIDTH),
                );
                let width = state.field_width - 30.0;
                let typed_key = new_key.trim().to_owned();
                completion::completing_text_edit(
                    ui,
                    egui::Id::new("properties_new_value"),
                    new_value,
                    || value_suggestions(snapshot, &typed_key),
                    |edit| edit.hint_text("value").desired_width(width),
                );
                let valid = !new_key.trim().is_empty();
                if ui
                    .add_enabled(valid, egui::Button::new(icon::PLUS).small())
                    .on_hover_text("Add the key")
                    .clicked()
                {
                    changes.push(Change::SetKey(new_key.trim().to_owned(), new_value.clone()));
                    new_key.clear();
                    new_value.clear();
                }
                ui.end_row();
            });
        return;
    }

    let class = snapshot.class.as_ref().expect("checked above");
    egui::Grid::new("smart_keys")
        .num_columns(2)
        .striped(true)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            for property in &class.properties {
                if property.kind == "flags" || !shown(&property.name, &property.display) {
                    continue;
                }
                let label =
                    key_label(ui, &property.display).on_hover_text(format!("{} ({})", property.name, property.kind));
                let editor = property_editor(ui, state, snapshot, property, value_of(&property.name), changes);
                if label.hovered() || editor.hovered() || editor.has_focus() {
                    *help = Some((
                        format!("{} ({})", property.display, property.name),
                        property.description.clone(),
                    ));
                }
                ui.end_row();
            }
        });

    // Keys the entity has that its class does not describe.
    let extra: Vec<&(String, Value)> = snapshot
        .keys
        .iter()
        .filter(|(key, _)| {
            !["id", "classname", "spawnflags"]
                .iter()
                .any(|skip| key.eq_ignore_ascii_case(skip))
                && class.property(key).is_none()
                && shown(key, key)
        })
        .collect();
    if !extra.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new("Other keys").strong())
            .on_hover_text("Keys this entity has that its FGD class does not list");
        egui::Grid::new("extra_keys")
            .num_columns(2)
            .striped(true)
            .spacing([10.0, 4.0])
            .show(ui, |ui| {
                for (key, value) in extra {
                    key_label(ui, key);
                    let (current, hint) = current_and_hint(value, "");
                    let width = state.field_width;
                    let (_, committed) = completing_field(
                        ui,
                        &mut state.drafts,
                        format!("key:{key}"),
                        &current,
                        &hint,
                        width,
                        || value_suggestions(snapshot, key),
                    );
                    if let Some(text) = committed {
                        changes.push(Change::SetKey(key.clone(), text));
                    }
                    ui.end_row();
                }
            });
    }
}

/// A key's name in the left column, left-aligned and cut short when too long.
fn key_label(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.allocate_ui_with_layout(
        egui::vec2(LABEL_WIDTH, 18.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(LABEL_WIDTH);
            ui.set_max_width(LABEL_WIDTH);
            ui.add(egui::Label::new(text).truncate().sense(egui::Sense::hover()))
        },
    )
    .inner
}

/// The text a field shows and its grey hint: the value, nothing with "(different)" when
/// the selection disagrees, or nothing with the default when the key is missing.
fn current_and_hint(value: &Value, default: &str) -> (String, String) {
    match value {
        Value::Same(text) => (text.clone(), String::new()),
        Value::Different => (String::new(), "(different)".to_owned()),
        Value::Missing => (String::new(), default.to_owned()),
    }
}

/// An editor matching the keyvalue's FGD type. Returns its response for help on hover.
fn property_editor(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    snapshot: &Snapshot,
    property: &Property,
    value: &Value,
    changes: &mut Vec<Change>,
) -> egui::Response {
    let width = state.field_width;
    let (current, hint) = current_and_hint(value, &property.default);
    let draft_key = format!("key:{}", property.name);
    if property.read_only {
        return ui.add_enabled(
            false,
            egui::TextEdit::singleline(&mut current.clone()).desired_width(width),
        );
    }
    let names_soundscape = property.name.eq_ignore_ascii_case("soundscape")
        && snapshot
            .classname
            .as_deref()
            .is_some_and(crate::editor::class_plays_soundscape);
    let names_position = snapshot
        .classname
        .as_deref()
        .is_some_and(|classname| crate::position_pick::is_position_key(classname, &property.name));
    let names_sound = property.kind == "sound"
        || (property.name.eq_ignore_ascii_case(crate::editor::AMBIENT_SOUND_KEY)
            && snapshot
                .classname
                .as_deref()
                .is_some_and(|class| class.eq_ignore_ascii_case(crate::editor::AMBIENT_CLASS)));
    let names_particle = property.name.eq_ignore_ascii_case("effect_name")
        && snapshot
            .classname
            .as_deref()
            .is_some_and(|class| class.eq_ignore_ascii_case(mallet_vmf::particles::PARTICLE_CLASS));
    let names_sky = property.name.eq_ignore_ascii_case("skyname") && snapshot.classname.as_deref() == Some("worldspawn");
    let names_instance = property.name.eq_ignore_ascii_case("file")
        && snapshot
            .classname
            .as_deref()
            .is_some_and(|classname| classname.eq_ignore_ascii_case(mallet_vmf::instance::INSTANCE_CLASS));
    match property.kind.as_str() {
        _ if names_sky => {
            ui.horizontal(|ui| {
                let width = (width - 92.0).max(80.0);
                let (response, committed) =
                    text_field_response(ui, &mut state.drafts, draft_key.clone(), &current, &hint, width);
                if let Some(text) = committed {
                    changes.push(Change::SetKey(property.name.clone(), text));
                }
                if ui
                    .button(format!("{} Browse...", icon::CLOUD_SUN))
                    .on_hover_text("Sky browser: look around in each of the game's skies and pick one")
                    .clicked()
                {
                    state.drafts.remove(&draft_key);
                    changes.push(Change::BrowseSky);
                }
                response
            })
            .inner
        }
        _ if names_instance => {
            ui.horizontal(|ui| {
                let width = (width - 170.0).max(80.0);
                let (response, committed) =
                    text_field_response(ui, &mut state.drafts, draft_key.clone(), &current, &hint, width);
                if let Some(text) = committed {
                    changes.push(Change::SetKey(property.name.clone(), text));
                }
                if ui
                    .button(format!("{} Browse...", icon::PUZZLE_PIECE))
                    .on_hover_text("Instance browser: see the maps an instance can place and pick one")
                    .clicked()
                {
                    state.drafts.remove(&draft_key);
                    changes.push(Change::BrowseInstance(property.name.clone()));
                }
                let file = current.trim();
                if ui
                    .add_enabled(!file.is_empty(), egui::Button::new(format!("{} Open", icon::ARROW_SQUARE_OUT)))
                    .on_hover_text("Edit the instance map in a tab of its own")
                    .on_disabled_hover_text("Name the instance's map first")
                    .clicked()
                {
                    changes.push(Change::OpenInstance(file.to_owned()));
                }
                response
            })
            .inner
        }
        _ if names_position => {
            ui.horizontal(|ui| {
                let (response, committed) = target_field(
                    ui,
                    state,
                    draft_key.clone(),
                    &current,
                    &hint,
                    &snapshot.targetnames,
                    &[],
                    width - 34.0,
                );
                if let Some(text) = committed {
                    changes.push(Change::SetKey(property.name.clone(), text));
                }
                let positioning = snapshot.positioning.as_deref() == Some(property.name.as_str());
                let tip = if positioning {
                    "Stop picking the position (Escape)"
                } else {
                    "Pick the position in the 3D view: click a surface to put an info_target there and name \
                     it here. A position that has an info_target of its own already moves it there."
                };
                if ui
                    .selectable_label(positioning, icon::CROSSHAIR)
                    .on_hover_text(tip)
                    .clicked()
                {
                    state.drafts.remove(&draft_key);
                    changes.push(Change::PickPosition(property.name.clone()));
                }
                response
            })
            .inner
        }
        _ if names_soundscape => {
            ui.horizontal(|ui| {
                let width = (width - 92.0).max(80.0);
                let (response, committed) =
                    text_field_response(ui, &mut state.drafts, draft_key.clone(), &current, &hint, width);
                if let Some(text) = committed {
                    changes.push(Change::SetKey(property.name.clone(), text));
                }
                if ui
                    .button(format!("{} Browse...", icon::WAVEFORM))
                    .on_hover_text("Soundscape browser: see what each soundscape plays, listen and pick one")
                    .clicked()
                {
                    state.drafts.remove(&draft_key);
                    changes.push(Change::BrowseSoundscape(property.name.clone()));
                }
                response
            })
            .inner
        }
        "choices" if !property.choices.is_empty() => {
            let effective = if matches!(value, Value::Missing) {
                property.default.as_str()
            } else {
                current.as_str()
            };
            let selected = match value {
                Value::Different => "(different)".to_owned(),
                _ => property
                    .choices
                    .iter()
                    .find(|choice| choice.value.trim() == effective.trim())
                    .map_or_else(|| effective.to_owned(), |choice| choice.name.clone()),
            };
            egui::ComboBox::from_id_salt(&draft_key)
                .selected_text(selected)
                .width(width - 8.0)
                .show_ui(ui, |ui| {
                    for choice in &property.choices {
                        let chosen = effective.trim() == choice.value.trim();
                        if ui
                            .selectable_label(chosen, &choice.name)
                            .on_hover_text(&choice.value)
                            .clicked()
                            && !chosen
                        {
                            changes.push(Change::SetKey(property.name.clone(), choice.value.clone()));
                        }
                    }
                })
                .response
        }
        "color255" | "color1" => {
            let scale = if property.kind == "color1" { 255.0 } else { 1.0 };
            let source = if current.is_empty() {
                property.default.clone()
            } else {
                current.clone()
            };
            let numbers: Vec<f32> = source.split_whitespace().filter_map(|n| n.parse().ok()).collect();
            let mut rgb = [0u8; 3];
            for (channel, number) in rgb.iter_mut().zip(&numbers) {
                *channel = (number * scale).round().clamp(0.0, 255.0) as u8;
            }
            ui.horizontal(|ui| {
                let picker = ui.color_edit_button_srgb(&mut rgb).on_hover_text("Pick color");
                if picker.changed() {
                    let mut parts: Vec<String> = rgb
                        .iter()
                        .map(|channel| {
                            if scale == 1.0 {
                                channel.to_string()
                            } else {
                                format!("{:.3}", f32::from(*channel) / scale)
                            }
                        })
                        .collect();
                    parts.extend(numbers.iter().skip(3).map(|n| n.to_string()));
                    changes.push(Change::SetKey(property.name.clone(), parts.join(" ")));
                }
                let width = state.field_width - 44.0;
                if let Some(text) = text_field(ui, &mut state.drafts, draft_key.clone(), &current, &hint, width) {
                    changes.push(Change::SetKey(property.name.clone(), text));
                }
                picker
            })
            .inner
        }
        _ if names_particle => {
            ui.horizontal(|ui| {
                let width = (width - 92.0).max(80.0);
                let (response, committed) =
                    text_field_response(ui, &mut state.drafts, draft_key.clone(), &current, &hint, width);
                if let Some(text) = committed {
                    changes.push(Change::SetKey(property.name.clone(), text));
                }
                if ui
                    .button(format!("{} Browse...", icon::SPARKLE))
                    .on_hover_text("Particle browser: watch the game's particle effects and pick one")
                    .clicked()
                {
                    state.drafts.remove(&draft_key);
                    changes.push(Change::BrowseParticle(property.name.clone()));
                }
                response
            })
            .inner
        }
        _ if names_sound => {
            ui.horizontal(|ui| {
                let width = (width - 92.0).max(80.0);
                let (response, committed) =
                    text_field_response(ui, &mut state.drafts, draft_key.clone(), &current, &hint, width);
                if let Some(text) = committed {
                    changes.push(Change::SetKey(property.name.clone(), text));
                }
                if ui
                    .button(format!("{} Browse...", icon::SPEAKER_HIGH))
                    .on_hover_text("Sound browser: listen to the game's sound files and game sounds and pick one")
                    .clicked()
                {
                    state.drafts.remove(&draft_key);
                    changes.push(Change::BrowseSound(property.name.clone()));
                }
                response
            })
            .inner
        }
        "studio" => {
            ui.horizontal(|ui| {
                let width = (width - 92.0).max(80.0);
                let (response, committed) =
                    text_field_response(ui, &mut state.drafts, draft_key.clone(), &current, &hint, width);
                if let Some(text) = committed {
                    changes.push(Change::SetKey(property.name.clone(), text));
                }
                if ui
                    .button(format!("{} Browse...", icon::CUBE_FOCUS))
                    .on_hover_text("Model browser: pick a model")
                    .clicked()
                {
                    state.drafts.remove(&draft_key);
                    changes.push(Change::BrowseModel(property.name.clone()));
                }
                response
            })
            .inner
        }
        "sidelist" => {
            ui.horizontal(|ui| {
                let width = (width - 34.0).max(80.0);
                let (response, committed) =
                    text_field_response(ui, &mut state.drafts, draft_key.clone(), &current, &hint, width);
                if let Some(text) = committed {
                    changes.push(Change::SetKey(property.name.clone(), text));
                }
                let picking = snapshot.picking.as_deref() == Some(property.name.as_str());
                let tip = if picking {
                    "Stop picking faces (Escape)"
                } else {
                    "Pick faces in the 3D view: click a face to list only it, Ctrl+click to add or take off a face"
                };
                if ui
                    .selectable_label(picking, icon::EYEDROPPER)
                    .on_hover_text(tip)
                    .clicked()
                {
                    state.drafts.remove(&draft_key);
                    changes.push(Change::PickFaces(property.name.clone()));
                }
                response
            })
            .inner
        }
        "angle" => angle_editor(ui, state, property, value, changes),
        "target_destination" | "target_name_or_class" => {
            let classes: &[String] = if property.kind == "target_name_or_class" {
                &snapshot.class_names
            } else {
                &[]
            };
            let (response, committed) =
                target_field(ui, state, draft_key, &current, &hint, &snapshot.targetnames, classes, width);
            if let Some(text) = committed {
                changes.push(Change::SetKey(property.name.clone(), text));
            }
            response
        }
        _ => {
            let (response, committed) = completing_field(
                ui,
                &mut state.drafts,
                draft_key,
                &current,
                &hint,
                width,
                || value_suggestions(snapshot, &property.name),
            );
            if let Some(text) = committed {
                changes.push(Change::SetKey(property.name.clone(), text));
            }
            response
        }
    }
}

/// Hammer's angle editor: the angles as text, a menu with Up, Down and the eight compass
/// directions, and a compass to click or drag the yaw on, in steps of 15 degrees (whole
/// degrees with Shift). A key holding one number, such as an old `angle`, stays one
/// number.
fn angle_editor(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    property: &Property,
    value: &Value,
    changes: &mut Vec<Change>,
) -> egui::Response {
    let (current, hint) = current_and_hint(value, &property.default);
    let draft_key = format!("key:{}", property.name);
    let source = if current.is_empty() {
        property.default.clone()
    } else {
        current.clone()
    };
    let numbers: Vec<f64> = source.split_whitespace().filter_map(|number| number.parse().ok()).collect();
    let single = numbers.len() == 1;
    let (pitch, yaw, roll) = match numbers.as_slice() {
        [pitch, yaw, roll] => (*pitch, *yaw, *roll),
        [yaw] => (0.0, *yaw, 0.0),
        _ => (0.0, 0.0, 0.0),
    };
    let write = |pitch: f64, yaw: f64| {
        if single {
            angle_text(yaw)
        } else {
            format!("{} {} {}", angle_text(pitch), angle_text(yaw), angle_text(roll))
        }
    };
    ui.horizontal(|ui| {
        let width = (state.field_width - 64.0).max(80.0);
        let (response, committed) = text_field_response(ui, &mut state.drafts, draft_key.clone(), &current, &hint, width);
        if let Some(text) = committed {
            changes.push(Change::SetKey(property.name.clone(), text));
        }
        ui.menu_button(icon::CARET_DOWN, |ui| {
            let mut presets: Vec<(String, f64, f64)> = Vec::new();
            if !single {
                presets.push(("Up".to_owned(), -90.0, 0.0));
                presets.push(("Down".to_owned(), 90.0, 0.0));
            }
            presets.extend((0..8).map(|step| (format!("{}\u{b0}", step * 45), 0.0, f64::from(step * 45))));
            for (label, pitch, yaw) in presets {
                if ui.button(label).clicked() {
                    state.drafts.remove(&draft_key);
                    changes.push(Change::SetKey(property.name.clone(), write(pitch, yaw)));
                    ui.close_menu();
                }
            }
        })
        .response
        .on_hover_text("Up, Down or a compass direction");
        let (rect, compass) = ui.allocate_exact_size(egui::Vec2::splat(22.0), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect.expand(1.0));
        let centre = rect.center();
        let radius = rect.width() * 0.5 - 1.0;
        painter.circle_filled(centre, radius, Color32::BLACK);
        painter.circle_stroke(centre, radius, egui::Stroke::new(1.0_f32, Color32::from_gray(160)));
        let vertical = pitch.abs() >= 89.5;
        if vertical {
            let marker = if pitch < 0.0 { "U" } else { "D" };
            painter.text(centre, egui::Align2::CENTER_CENTER, marker, egui::FontId::proportional(11.0), Color32::WHITE);
        } else {
            let (sin, cos) = yaw.to_radians().sin_cos();
            let tip = centre + egui::vec2(cos as f32, -sin as f32) * (radius - 2.0);
            painter.line_segment([centre, tip], egui::Stroke::new(2.0_f32, Color32::WHITE));
        }
        if compass.clicked() || compass.dragged() {
            if let Some(pointer) = compass.interact_pointer_pos() {
                let offset = pointer - centre;
                if offset.length() > 2.0 {
                    let degrees = f64::from((-offset.y).atan2(offset.x)).to_degrees().rem_euclid(360.0);
                    let step = if ui.input(|input| input.modifiers.shift) { 1.0 } else { 15.0 };
                    let snapped = ((degrees / step).round() * step).rem_euclid(360.0);
                    let pitch = if vertical { 0.0 } else { pitch };
                    state.drafts.remove(&draft_key);
                    changes.push(Change::SetKey(property.name.clone(), write(pitch, snapped)));
                }
            }
        }
        compass.on_hover_text("Click or drag to aim; Shift for whole degrees");
        response
    })
    .inner
}

/// An angle written without a fraction when it is whole, as Hammer writes them.
fn angle_text(degrees: f64) -> String {
    let rounded = (degrees * 100.0).round() / 100.0 + 0.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        rounded.to_string()
    }
}

/// Hammer's Apply: every field still being typed in applies now, as if it lost focus.
fn apply_drafts(state: &mut PropertiesState, changes: &mut Vec<Change>) {
    let typed: Vec<(String, String)> = state.drafts.extract_if(|key, _| !key.starts_with("out:")).collect();
    for (key, text) in typed {
        if key == "classname" {
            changes.push(Change::SetClass(text));
        } else if let Some(name) = key.strip_prefix("key:").or_else(|| key.strip_prefix("raw:")) {
            changes.push(Change::SetKey(name.to_owned(), text));
        }
    }
}

fn draft_text(drafts: &HashMap<String, String>, key: &str, current: &str) -> String {
    drafts.get(key).cloned().unwrap_or_else(|| current.to_owned())
}

/// A text field that keeps what is typed as a draft and returns the new text once, when
/// the field loses focus (Enter, Tab or clicking elsewhere) with a changed value.
fn text_field(
    ui: &mut egui::Ui,
    drafts: &mut HashMap<String, String>,
    key: String,
    current: &str,
    hint: &str,
    width: f32,
) -> Option<String> {
    text_field_response(ui, drafts, key, current, hint, width).1
}

fn text_field_response(
    ui: &mut egui::Ui,
    drafts: &mut HashMap<String, String>,
    key: String,
    current: &str,
    hint: &str,
    width: f32,
) -> (egui::Response, Option<String>) {
    completing_field(ui, drafts, key, current, hint, width, Vec::new)
}

/// A text field like [`text_field_response`] that suggests names as they are typed. A
/// suggestion taken from the list applies at once.
fn completing_field(
    ui: &mut egui::Ui,
    drafts: &mut HashMap<String, String>,
    key: String,
    current: &str,
    hint: &str,
    width: f32,
    suggestions: impl FnOnce() -> Vec<Suggestion>,
) -> (egui::Response, Option<String>) {
    let mut text = draft_text(drafts, &key, current);
    let id = egui::Id::new(("properties_field", &key));
    let (response, taken) = completion::completing_text_edit(ui, id, &mut text, suggestions, |edit| {
        edit.hint_text(hint).desired_width(width)
    });
    if let Some(name) = taken {
        drafts.remove(&key);
        return (response, (name != current).then_some(name));
    }
    if response.changed() {
        drafts.insert(key.clone(), text);
    }
    let mut committed = None;
    if response.lost_focus() {
        if let Some(draft) = drafts.remove(&key) {
            if draft != current {
                committed = Some(draft);
            }
        }
    }
    (response, committed)
}

/// A text field with a menu of the map's targetnames, filtered by what is typed. The
/// field suggests the targetnames, and `classes` after them, as they are typed.
#[allow(clippy::too_many_arguments)]
fn target_field(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    key: String,
    current: &str,
    hint: &str,
    targetnames: &[String],
    classes: &[String],
    width: f32,
) -> (egui::Response, Option<String>) {
    let inner = ui.horizontal(|ui| {
        let (response, mut committed) = completing_field(
            ui,
            &mut state.drafts,
            key.clone(),
            current,
            hint,
            (width - 34.0).max(80.0),
            || target_suggestions(targetnames, classes),
        );
        let typed = draft_text(&state.drafts, &key, current).to_ascii_lowercase();
        ui.menu_button(icon::CARET_DOWN, |ui| {
            ui.set_max_height(300.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                let matching: Vec<&String> = targetnames
                    .iter()
                    .filter(|name| typed.is_empty() || name.to_ascii_lowercase().contains(&typed))
                    .take(MAX_CLASS_ITEMS)
                    .collect();
                if matching.is_empty() {
                    ui.label(RichText::new("No named entities").color(MUTED));
                }
                for name in matching {
                    if ui.selectable_label(name == current, name).clicked() {
                        state.drafts.remove(&key);
                        committed = Some(name.clone());
                        ui.close_menu();
                    }
                }
            });
        })
        .response
        .on_hover_text("Pick a named entity");
        (response, committed)
    });
    inner.inner
}

/// Keys the class describes that the entities do not set yet, with their display names,
/// for the new key field.
fn key_suggestions(snapshot: &Snapshot) -> Vec<Suggestion> {
    let Some(class) = &snapshot.class else {
        return Vec::new();
    };
    class
        .properties
        .iter()
        .filter(|property| {
            property.kind != "flags"
                && !snapshot
                    .keys
                    .iter()
                    .any(|(key, _)| key.eq_ignore_ascii_case(&property.name))
        })
        .map(|property| Suggestion::noted(&property.name, &property.display))
        .collect()
}

/// What a key's value field suggests: the key's choices with their names, the map's
/// targetnames for keys that name an entity, or classes for keys that name a class.
fn value_suggestions(snapshot: &Snapshot, key: &str) -> Vec<Suggestion> {
    let property = snapshot.class.as_ref().and_then(|class| class.property(key));
    if let Some(property) = property.filter(|property| !property.choices.is_empty()) {
        return property
            .choices
            .iter()
            .map(|choice| Suggestion::noted(choice.value.trim(), &choice.name))
            .collect();
    }
    let kind = property.map_or("", |property| property.kind.as_str());
    match kind {
        "target_destination" | "filterclass" => completion::plain(&snapshot.targetnames),
        "target_name_or_class" => target_suggestions(&snapshot.targetnames, &snapshot.class_names),
        "pointentityclass" => completion::plain(&snapshot.class_names),
        "npcclass" => snapshot
            .class_names
            .iter()
            .filter(|name| name.starts_with("npc_"))
            .map(Suggestion::plain)
            .collect(),
        _ if property.is_none() && NAMES_ENTITY.iter().any(|name| key.eq_ignore_ascii_case(name)) => {
            completion::plain(&snapshot.targetnames)
        }
        _ => Vec::new(),
    }
}

/// Keys that name another entity on any class, for entities the FGD does not describe.
const NAMES_ENTITY: [&str; 5] = ["target", "parentname", "filtername", "damagefilter", "lightingorigin"];

/// The map's targetnames, then classes noted as such.
fn target_suggestions(targetnames: &[String], classes: &[String]) -> Vec<Suggestion> {
    targetnames
        .iter()
        .map(Suggestion::plain)
        .chain(classes.iter().map(|name| Suggestion::noted(name, "class")))
        .collect()
}

fn flags_tab(ui: &mut egui::Ui, snapshot: &Snapshot, flags: &Property, changes: &mut Vec<Change>) {
    let value = snapshot
        .keys
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("spawnflags"))
        .map(|(_, value)| value);
    let (bits, mixed) = match value {
        Some(Value::Same(text)) => (text.trim().parse::<u32>().unwrap_or(0), false),
        Some(Value::Different) => (0, true),
        _ => (0, false),
    };
    for choice in &flags.choices {
        let Ok(bit) = choice.value.trim().parse::<u32>() else {
            continue;
        };
        let mut on = bits & bit != 0;
        let checkbox = egui::Checkbox::new(&mut on, format!("[{bit}] {}", choice.name)).indeterminate(mixed);
        if ui.add(checkbox).on_hover_text(format!("Bit {bit}")).changed() {
            changes.push(Change::Flag(bit, on));
        }
    }
}

/// The value of a key over the selection: its text when every entity has the same one.
fn same_value<'a>(snapshot: &'a Snapshot, key: &str) -> Option<&'a str> {
    match snapshot.keys.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)) {
        Some((_, Value::Same(text))) => Some(text.as_str()),
        _ => None,
    }
}

/// Whether the selected entities differ in a key.
fn differs(snapshot: &Snapshot, key: &str) -> bool {
    snapshot
        .keys
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case(key) && matches!(value, Value::Different))
}

/// Picks the model's skin, the sequence it is posed in and how far through that sequence,
/// as Hammer's Model tab does. The 3D view shows the pose, and the game starts the entity
/// in it: a ragdoll falls from it, and a dynamic prop plays on from it.
fn model_tab(
    ui: &mut egui::Ui,
    state: &mut PropertiesState,
    snapshot: &Snapshot,
    model: &ModelSnapshot,
    changes: &mut Vec<Change>,
    help: &mut Option<(String, String)>,
) {
    ui.label(RichText::new(&model.path).color(MUTED));
    ui.add_space(4.0);
    let Some(details) = &model.details else {
        ui.label(RichText::new("The model has not loaded, so its skins and sequences are not known yet.").color(MUTED));
        return;
    };
    let mixed = RichText::new("(different)").color(MUTED);
    egui::Grid::new("model_tab").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Skin");
        let skin = same_value(snapshot, "skin").and_then(|text| text.trim().parse::<usize>().ok());
        let skin_text = match skin {
            _ if differs(snapshot, "skin") => mixed.clone(),
            skin => RichText::new(format!("Skin {}", skin.unwrap_or(0))),
        };
        let response = egui::ComboBox::from_id_salt("model_skin")
            .selected_text(skin_text)
            .width(state.field_width)
            .show_ui(ui, |ui| {
                for choice in 0..details.skins {
                    if ui.selectable_label(skin == Some(choice), format!("Skin {choice}")).clicked() {
                        changes.push(Change::SetKey("skin".to_owned(), choice.to_string()));
                    }
                }
            });
        if response.response.hovered() {
            *help = Some((
                "Skin".to_owned(),
                format!("Which of the model's {} skins it is drawn with.", details.skins),
            ));
        }
        ui.end_row();

        let animated = !details.static_prop && !details.sequences.is_empty();
        ui.label("Sequence");
        let named = model
            .default_anim
            .then(|| same_value(snapshot, "DefaultAnim"))
            .flatten()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .and_then(|name| details.sequences.iter().position(|label| label.eq_ignore_ascii_case(name)));
        let numbered = same_value(snapshot, "sequence").and_then(|text| text.trim().parse::<usize>().ok());
        let sequence = named.or(numbered).unwrap_or(0);
        let sequence_mixed = differs(snapshot, "sequence") || model.default_anim && differs(snapshot, "DefaultAnim");
        let sequence_text = match details.sequences.get(sequence) {
            _ if sequence_mixed => mixed.clone(),
            Some(label) => RichText::new(format!("{sequence}: {label}")),
            None => RichText::new(format!("{sequence}")),
        };
        let response = ui.add_enabled_ui(animated, |ui| {
            egui::ComboBox::from_id_salt("model_sequence")
                .selected_text(sequence_text)
                .width(state.field_width)
                .height(360.0)
                .show_ui(ui, |ui| {
                    for (index, label) in details.sequences.iter().enumerate() {
                        if ui.selectable_label(index == sequence, format!("{index}: {label}")).clicked() {
                            let mut keys = vec![("sequence".to_owned(), index.to_string())];
                            if model.default_anim {
                                keys.push(("DefaultAnim".to_owned(), label.clone()));
                            }
                            keys.push(("cycle".to_owned(), "0".to_owned()));
                            changes.push(Change::SetKeys(keys));
                        }
                    }
                })
        });
        if response.response.hovered() {
            *help = Some((
                "Sequence".to_owned(),
                if animated {
                    "The animation the entity is posed in, as its sequence key numbers it. A ragdoll \
                     falls from this pose, and a dynamic prop starts playing it."
                        .to_owned()
                } else if details.static_prop {
                    "A static prop is drawn as the model is stored, so it has no sequence.".to_owned()
                } else {
                    "The model has no sequences.".to_owned()
                },
            ));
        }
        ui.end_row();

        ui.label("Frame");
        let stored = same_value(snapshot, "cycle")
            .and_then(|text| text.trim().parse::<f32>().ok())
            .filter(|cycle| cycle.is_finite())
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        let mut cycle = state.cycle.unwrap_or(stored);
        ui.spacing_mut().slider_width = (state.field_width - 64.0).max(80.0);
        let response = ui
            .add_enabled(
                animated,
                egui::Slider::new(&mut cycle, 0.0..=1.0)
                    .fixed_decimals(3)
                    .custom_formatter(|value, _| format!("{:.0}%", value * 100.0)),
            )
            .on_hover_text("How far through the sequence the pose is, as the cycle key gives it");
        if response.dragged() {
            state.cycle = Some(cycle);
        } else if response.drag_stopped() || response.changed() {
            state.cycle = None;
            let value = format!("{:.3}", cycle).trim_end_matches('0').trim_end_matches('.').to_owned();
            changes.push(Change::SetKey("cycle".to_owned(), if value.is_empty() { "0".to_owned() } else { value }));
        }
        ui.end_row();
    });
}
