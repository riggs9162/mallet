//! What the map is made of: the boxes, ids, corners and faces of its brushes and entities,
//! what is suspect about them, and everything Mallet holds about one of them.
//!
//! The overlays are about the selection, or about what is near while nothing is selected;
//! see [`focus`].

mod check;
mod draw;
mod focus;
mod inspector;
mod shape;

use std::collections::BTreeSet;
use std::time::Duration;

use eframe::egui;
use glam::DVec3;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::Vmf;

use self::check::{Finding, Kind, Scan};
use self::draw::{Labels, Pen};
use self::focus::Finder;
use super::{Area, Command, Item, View};
use crate::editor::{Editor, SelectMode};
use crate::scene::Owner;

/// How much of a frame looking for suspect geometry may take.
const SCAN_TIME: Duration = Duration::from_millis(4);
/// The most selected objects the `inspect` command prints.
const MOST_INSPECTED: usize = 8;
/// The most findings the `suspects` command prints.
const MOST_PRINTED: usize = 40;

const OVERLAYS: &[Item] = &[
    Item {
        name: "bounds",
        label: "Selection Bounds",
        about: "The boxes around everything selected: yellow what culling uses, blue what moves and snaps use",
    },
    Item {
        name: "ids",
        label: "Ids",
        about: "Brush, entity and side ids, of the selection or of what is near",
    },
    Item {
        name: "normals",
        label: "Face Normals",
        about: "Which way each face looks, of the selection or of what is near",
    },
    Item {
        name: "vertices",
        label: "Vertices",
        about: "Numbered brush corners: white on the grid, orange off the grid, red not on whole units",
    },
    Item {
        name: "axes",
        label: "Texture Axes",
        about: "Which way textures run on each face, red U and green V, with their scales and the lightmap scale",
    },
    Item {
        name: "displacements",
        label: "Displacements",
        about: "The triangles, start corner and power of displacements",
    },
    Item {
        name: "suspects",
        label: "Suspect Geometry",
        about: "Marks lost and tiny faces, very short edges, plane points off their face and brushes that are not convex",
    },
];

const WINDOWS: &[Item] = &[
    Item {
        name: "inspector",
        label: "Inspector",
        about: "Everything Mallet holds about the selected object, as text to copy",
    },
    Item {
        name: "suspects",
        label: "Suspect Geometry",
        about: "The list of suspect brushes; click one to select it, double-click to go there",
    },
];

const COMMANDS: &[Command] = &[
    Command {
        name: "select",
        arguments: "[brush|entity|side] <id>...",
        about: "Select objects by id; a plain number is a brush, else an entity, else a side",
    },
    Command {
        name: "goto",
        arguments: "[brush|entity|side] <id>, or <x> <y> <z>",
        about: "Select an object and centre the views on it, or centre them on a point",
    },
    Command {
        name: "inspect",
        arguments: "[[brush|entity|side] <id>...]",
        about: "Print everything about objects, or about the selection",
    },
    Command {
        name: "suspects",
        arguments: "",
        about: "Check every brush for suspect geometry and print what is found",
    },
];

/// What an id is the id of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdKind {
    Brush,
    Entity,
    Side,
}

/// The text the Inspector shows, and what it was written from.
#[derive(Default)]
struct Written {
    of: Option<(u64, u64)>,
    /// The objects there are to choose from, and the one the text is about.
    owners: Vec<Owner>,
    owner: Option<Owner>,
    text: String,
}

/// The geometry overlays' and windows' state.
#[derive(Default)]
pub struct Geometry {
    finder: Finder,
    labels: Labels,
    scan: Scan,
    /// Whether an overlay or window that shows suspect geometry was drawn this frame.
    scan_wanted: bool,
    /// The kinds of suspect geometry left out of the list and the views.
    hidden: BTreeSet<Kind>,
    /// Which of several selected objects the Inspector shows.
    inspected: usize,
    written: Written,
}

impl Geometry {
    fn inspector(&mut self, ui: &mut egui::Ui, editor: &Editor) {
        let of = Some((editor.scene.geometry_generation, editor.scene.selection_generation));
        let changed = self.written.of != of;
        if changed {
            self.written.of = of;
            self.written.owners = inspectable(editor);
        }
        let owners = &self.written.owners;
        self.inspected = self.inspected.min(owners.len().saturating_sub(1));
        ui.horizontal(|ui| {
            if owners.len() > 1 {
                if ui.add_enabled(self.inspected > 0, egui::Button::new("Previous")).clicked() {
                    self.inspected -= 1;
                }
                if ui
                    .add_enabled(self.inspected + 1 < owners.len(), egui::Button::new("Next"))
                    .clicked()
                {
                    self.inspected += 1;
                }
                ui.label(format!("{} of {}", self.inspected + 1, owners.len()));
            }
            let owner = owners.get(self.inspected).copied();
            ui.strong(owner.map_or_else(|| "Nothing is selected".to_owned(), inspector::name));
            if changed || self.written.owner != owner {
                let mut text = owner.map(|owner| inspector::describe(editor, owner)).unwrap_or_default();
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&inspector::scene(editor));
                self.written.owner = owner;
                self.written.text = text;
            }
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(self.written.text.clone());
            }
        });
        egui::ScrollArea::both().max_height(460.0).auto_shrink([false, true]).show(ui, |ui| {
            let text = egui::RichText::new(&self.written.text).monospace();
            ui.add(egui::Label::new(text).selectable(true).extend());
        });
    }

    fn suspects(&mut self, ui: &mut egui::Ui, editor: &mut Editor) {
        self.scan_wanted = true;
        let checked = self.scan.brushes.saturating_sub(self.scan.left());
        ui.label(format!("Checked {checked} of {} brushes", self.scan.brushes))
            .on_hover_text("Brushes inside instances are not checked. What Check for Problems finds is not repeated here.");
        ui.horizontal_wrapped(|ui| {
            for kind in Kind::ALL {
                let count = self.scan.findings().filter(|finding| finding.kind == kind).count();
                let mut shown = !self.hidden.contains(&kind);
                let label = format!("{} ({count})", kind.label());
                if ui.checkbox(&mut shown, label).on_hover_text(kind.about()).changed() {
                    if shown {
                        self.hidden.remove(&kind);
                    } else {
                        self.hidden.insert(kind);
                    }
                }
            }
        });
        let shown = |finding: &&Finding| !self.hidden.contains(&finding.kind);
        let mut rows: Vec<&Finding> = self.scan.findings().filter(shown).collect();
        rows.sort_by_key(|finding| finding.kind);
        if ui.add_enabled(!rows.is_empty(), egui::Button::new("Copy List")).clicked() {
            let lines: Vec<String> = rows.iter().map(|finding| line(finding)).collect();
            ui.ctx().copy_text(lines.join("\n"));
        }
        ui.separator();
        if rows.is_empty() {
            ui.label(if self.scan.left() == 0 { "Nothing suspect was found." } else { "Nothing suspect so far." });
        }
        let height = ui.spacing().interact_size.y;
        let mut picked = None;
        let list = egui::ScrollArea::both().max_height(320.0).auto_shrink([false, true]);
        list.show_rows(ui, height, rows.len(), |ui, range| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            for finding in &rows[range] {
                let selected = editor.selection.contains(&Owner::Solid(finding.solid));
                let row = ui.selectable_label(selected, line(finding));
                if row.clicked() || row.double_clicked() {
                    picked = Some((finding.solid, row.double_clicked()));
                }
            }
        });
        if let Some((solid, go)) = picked {
            let owner = Owner::Solid(solid);
            let done = select(editor, &[owner]);
            if let Err(error) = done {
                editor.message = error;
            } else if go {
                centre(editor, owner);
            }
        }
    }

    /// Checks every brush now and says what was found.
    fn print_suspects(&mut self, editor: &Editor) -> Result<String, String> {
        let vmf = map(editor)?;
        self.scan.follow(&editor.scene);
        while self.scan.left() > 0 {
            self.scan.step(vmf, Duration::MAX);
        }
        let mut found: Vec<&Finding> = self.scan.findings().collect();
        found.sort_by_key(|finding| finding.kind);
        let mut out = format!("{} suspect places in {} brushes", found.len(), self.scan.brushes);
        for finding in found.iter().take(MOST_PRINTED) {
            out.push_str("\n  ");
            out.push_str(&line(finding));
        }
        if found.len() > MOST_PRINTED {
            out.push_str(&format!("\n  and {} more, in the Suspect Geometry window", found.len() - MOST_PRINTED));
        }
        Ok(out)
    }
}

impl Area for Geometry {
    fn overlays(&self) -> &'static [Item] {
        OVERLAYS
    }

    fn draw(&mut self, overlay: &'static str, view: &View<'_>, editor: &Editor) {
        let mut pen = Pen::new(view, editor, &mut self.labels);
        match overlay {
            "bounds" => pen.bounds(self.finder.selected(&editor.scene)),
            "suspects" => {
                self.scan_wanted = true;
                let hidden = &self.hidden;
                pen.suspects(self.scan.findings().filter(|finding| !hidden.contains(&finding.kind)));
            }
            _ => {
                let focus = self.finder.find(view, editor, overlay == "displacements");
                match overlay {
                    "ids" => pen.ids(&focus),
                    "normals" => pen.normals(&focus),
                    "vertices" => pen.vertices(&focus),
                    "axes" => pen.axes(&focus),
                    "displacements" => pen.displacements(&focus),
                    _ => {}
                }
            }
        }
    }

    fn windows(&self) -> &'static [Item] {
        WINDOWS
    }

    fn window(&mut self, window: &'static str, ui: &mut egui::Ui, editor: &mut Editor) {
        match window {
            "inspector" => self.inspector(ui, editor),
            "suspects" => self.suspects(ui, editor),
            _ => {}
        }
    }

    fn frame(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if !std::mem::take(&mut self.scan_wanted) {
            return;
        }
        self.scan.follow(&editor.scene);
        if let Some(document) = editor.document.as_ref().filter(|_| self.scan.left() > 0) {
            self.scan.step(&document.vmf, SCAN_TIME);
            ctx.request_repaint();
        }
    }

    fn commands(&self) -> &'static [Command] {
        COMMANDS
    }

    fn run(&mut self, command: &'static str, arguments: &[&str], editor: &mut Editor) -> Result<String, String> {
        match command {
            "select" => {
                let found = resolve_all(map(editor)?, arguments)?;
                let owners: Vec<Owner> = found.iter().map(|(owner, _)| *owner).collect();
                select(editor, &owners)?;
                let names: Vec<&str> = found.iter().map(|(_, name)| name.as_str()).collect();
                Ok(format!("Selected {}", names.join(", ")))
            }
            "goto" => {
                if let Some(point) = point(arguments) {
                    editor.go_to_point(point);
                    return Ok(format!("Centred on {}", shape::triple(point)));
                }
                let found = resolve_all(map(editor)?, arguments)?;
                let [(owner, name)] = found.as_slice() else {
                    return Err("Use: goto <id>, or goto <x> <y> <z>".to_owned());
                };
                select(editor, &[*owner])?;
                centre(editor, *owner);
                Ok(format!("Went to {name}"))
            }
            "inspect" => {
                let owners: Vec<Owner> = if arguments.is_empty() {
                    inspectable(editor)
                } else {
                    let found = resolve_all(map(editor)?, arguments)?;
                    found.into_iter().map(|(owner, _)| owner).collect()
                };
                if owners.is_empty() {
                    return Ok(inspector::scene(editor));
                }
                let shown = owners.iter().take(MOST_INSPECTED);
                let mut sheets: Vec<String> = shown.map(|owner| inspector::describe(editor, *owner)).collect();
                if owners.len() > MOST_INSPECTED {
                    sheets.push(format!("and {} more objects", owners.len() - MOST_INSPECTED));
                }
                Ok(sheets.join("\n"))
            }
            "suspects" => self.print_suspects(editor),
            _ => Ok(String::new()),
        }
    }
}

/// A finding as one line.
fn line(finding: &Finding) -> String {
    format!("Brush {}: {}: {}", finding.solid, finding.kind.label(), finding.detail)
}

fn map(editor: &Editor) -> Result<&Vmf, String> {
    let document = editor.document.as_ref().ok_or("No map is open")?;
    Ok(&document.vmf)
}

/// What the Inspector can show: the selection, or the brushes whose faces the texture tool
/// has selected.
fn inspectable(editor: &Editor) -> Vec<Owner> {
    if !editor.selection.is_empty() || editor.face_selection.is_empty() {
        return editor.selection.iter().copied().collect();
    }
    let brushes: BTreeSet<u32> = editor
        .scene
        .meshes
        .iter()
        .filter(|mesh| mesh.faces.iter().any(|face| face.selected))
        .filter_map(|mesh| mesh.solid)
        .collect();
    brushes.into_iter().map(Owner::Solid).collect()
}

/// Selects objects in place of the selection.
fn select(editor: &mut Editor, owners: &[Owner]) -> Result<(), String> {
    if let Some(gone) = owners.iter().find(|owner| !editor.scene.contains(**owner)) {
        return Err(format!("{} is hidden or has no shape, so it cannot be selected", inspector::name(*gone)));
    }
    editor.select(owners.iter().copied(), SelectMode::Replace);
    Ok(())
}

/// Centres every view on an object, whether or not the tool in use can select it.
fn centre(editor: &mut Editor, owner: Owner) {
    let mut bounds = Bounds::EMPTY;
    for mesh in editor.scene.meshes.iter().filter(|mesh| mesh.selects(owner)) {
        bounds.add_bounds(&mesh.geometry_bounds);
    }
    if !bounds.is_empty() {
        editor.center_2d_on(bounds.center());
        editor.camera.look_at(&bounds);
    }
}

/// Three numbers as a point, with or without commas; `None` for anything else.
fn point(arguments: &[&str]) -> Option<DVec3> {
    let numbers: Vec<f64> = arguments
        .iter()
        .flat_map(|argument| argument.split(','))
        .filter(|number| !number.is_empty())
        .map(|number| number.parse().ok().filter(|number: &f64| number.is_finite()))
        .collect::<Option<_>>()?;
    let [x, y, z]: [f64; 3] = numbers.try_into().ok()?;
    Some(DVec3::new(x, y, z))
}

/// The objects that ids mean, each with what to call it. A word before an id says what it
/// is the id of, for the ids after it as well.
fn resolve_all(vmf: &Vmf, arguments: &[&str]) -> Result<Vec<(Owner, String)>, String> {
    let mut kind = None;
    let mut found = Vec::new();
    for argument in arguments {
        match argument.to_ascii_lowercase().as_str() {
            "brush" | "solid" => kind = Some(IdKind::Brush),
            "entity" => kind = Some(IdKind::Entity),
            "side" | "face" => kind = Some(IdKind::Side),
            id => {
                let id = id.parse().map_err(|_| format!("\"{id}\" is not an id"))?;
                found.push(resolve(vmf, kind, id)?);
            }
        }
    }
    if found.is_empty() {
        return Err("Give an id, such as 12, side 40 or entity 7".to_owned());
    }
    Ok(found)
}

/// The object an id means: the brush with it, or else the entity, or else the brush with
/// that side.
fn resolve(vmf: &Vmf, kind: Option<IdKind>, id: u32) -> Result<(Owner, String), String> {
    let wanted = |other| kind.is_none_or(|kind| kind == other);
    if wanted(IdKind::Brush) && vmf.solid_by_id(id).is_some() {
        return Ok((Owner::Solid(id), format!("brush {id}")));
    }
    if wanted(IdKind::Entity) {
        if let Some(entity) = vmf.entity_by_id(id) {
            return Ok((Owner::Entity(id), format!("entity {id}, {}", entity.classname())));
        }
    }
    if wanted(IdKind::Side) {
        let solid = vmf
            .all_entities()
            .flat_map(|entity| entity.solids())
            .find(|solid| solid.sides().any(|side| side.id == id))
            .and_then(|solid| solid.id());
        if let Some(solid) = solid {
            return Ok((Owner::Solid(solid), format!("brush {solid}, which has side {id}")));
        }
    }
    Err(match kind {
        Some(IdKind::Brush) => format!("No brush has the id {id}"),
        Some(IdKind::Entity) => format!("No entity has the id {id}"),
        Some(IdKind::Side) => format!("No side has the id {id}"),
        None => format!("Nothing has the id {id}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor_with_block() -> (Editor, u32) {
        let mut editor = Editor::default();
        editor.new_map();
        let id = editor.create_block(DVec3::ZERO, DVec3::splat(64.0)).unwrap();
        editor.clear_selection();
        (editor, id)
    }

    #[test]
    fn points_are_read_with_and_without_commas() {
        let wanted = Some(DVec3::new(1.0, -2.0, 3.5));
        assert_eq!(point(&["1", "-2", "3.5"]), wanted);
        assert_eq!(point(&["1,-2,3.5"]), wanted);
        assert_eq!(point(&["1,", "-2,", "3.5"]), wanted);
        assert_eq!(point(&["1", "2"]), None);
        assert_eq!(point(&["1", "2", "nan"]), None);
    }

    #[test]
    fn ids_select_brushes_by_themselves_or_by_a_side() {
        let (mut editor, id) = editor_with_block();
        let mut area = Geometry::default();
        let side = editor.scene.meshes[0].faces[0].side.unwrap();
        let brush = Owner::Solid(id);
        assert!(area.run("select", &[&id.to_string()], &mut editor).is_ok());
        assert!(editor.selection.contains(&brush));
        editor.clear_selection();
        let answer = area.run("select", &["side", &side.to_string()], &mut editor).unwrap();
        assert_eq!(answer, format!("Selected brush {id}, which has side {side}"));
        assert!(editor.selection.contains(&brush));
        assert!(area.run("select", &["99999"], &mut editor).is_err());
        assert!(area.run("select", &["entity", &id.to_string()], &mut editor).is_err());
        assert!(area.run("select", &[], &mut editor).is_err());
    }

    #[test]
    fn going_somewhere_moves_the_views() {
        let (mut editor, id) = editor_with_block();
        let mut area = Geometry::default();
        assert!(area.run("goto", &["512", "0", "0"], &mut editor).is_ok());
        assert_eq!(editor.views[0].center.x, 512.0);
        assert!(area.run("goto", &[&id.to_string()], &mut editor).is_ok());
        assert_eq!(editor.views[0].center.x, 32.0);
        assert!(area.run("goto", &["1", "2"], &mut editor).is_err());
    }

    #[test]
    fn suspects_are_counted() {
        let (mut editor, _) = editor_with_block();
        editor.create_block(DVec3::ZERO, DVec3::new(64.0, 64.0, 0.125)).unwrap();
        let answer = Geometry::default().run("suspects", &[], &mut editor).unwrap();
        assert!(answer.starts_with("4 suspect places in 2 brushes\n  Brush"), "{answer}");
    }
}
