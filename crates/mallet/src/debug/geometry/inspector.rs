//! Writes out everything Mallet holds about an object, for the Inspector window and the
//! `inspect` command.

use std::fmt::Write as _;

use glam::DVec3;
use mallet_vmf::geometry::{solid_faces, solid_volume, Bounds, Plane};
use mallet_vmf::{Entity, Side, Solid};

use super::check;
use super::draw::power;
use super::shape::{self, number, triple};
use crate::editor::Editor;
use crate::scene::{Owner, SceneFace, WireMesh};

/// The most meshes of one object that are written out; an instance can have thousands.
const MOST_MESHES: usize = 24;
/// The most faces and corners of one mesh that are written out.
const MOST_PARTS: usize = 64;

/// Lines of text with a heading for each part.
#[derive(Default)]
struct Sheet(String);

impl Sheet {
    fn heading(&mut self, text: impl AsRef<str>) {
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        self.0.push_str(text.as_ref());
        self.0.push('\n');
    }

    fn row(&mut self, name: &str, value: impl std::fmt::Display) {
        let _ = writeln!(self.0, "  {name:<18} {value}");
    }

    fn line(&mut self, text: impl std::fmt::Display) {
        let _ = writeln!(self.0, "  {text}");
    }

    /// Says that a list was cut short.
    fn more(&mut self, count: usize, shown: usize, what: &str) {
        if count > shown {
            self.line(format_args!("and {} more {what}", count - shown));
        }
    }
}

/// What an owner is called.
pub fn name(owner: Owner) -> String {
    match owner {
        Owner::Solid(id) => format!("Brush {id}"),
        Owner::Entity(id) => format!("Entity {id}"),
    }
}

/// Everything about the scene as a whole.
pub fn scene(editor: &Editor) -> String {
    let scene = &editor.scene;
    let mut sheet = Sheet::default();
    sheet.heading("Scene");
    sheet.row("brushes, entities", format_args!("{}, {}", scene.solid_count, scene.entity_count));
    sheet.row("meshes", scene.meshes.len());
    sheet.row("bounds", bounds(&scene.bounds));
    sheet.row("geometry", format_args!("generation {}", scene.geometry_generation));
    sheet.row("selection", format_args!("generation {}", scene.selection_generation));
    sheet.row("instances", format_args!("{} placed, generation {}", scene.instance_info.len(), scene.instances_read));
    sheet.0
}

/// Everything about one object: its entity and brush in the map, its meshes in the scene
/// and what is suspect about it.
pub fn describe(editor: &Editor, owner: Owner) -> String {
    let mut sheet = Sheet::default();
    let vmf = editor.document.as_ref().map(|document| &document.vmf);
    sheet.heading(name(owner));
    let entity = match owner {
        Owner::Entity(id) => vmf.and_then(|vmf| vmf.entity_by_id(id)),
        Owner::Solid(id) => vmf.and_then(|vmf| vmf.solid_with_owner(id)).map(|(entity, _)| entity),
    };
    if let Some(entity) = entity {
        match owner {
            Owner::Solid(_) => {
                let id = entity.id().map_or_else(|| "without an id".to_owned(), |id| id.to_string());
                sheet.row("belongs to", format_args!("{} {id}", entity.classname()));
            }
            Owner::Entity(_) => describe_entity(&mut sheet, entity),
        }
    }
    if let Owner::Entity(id) = owner {
        describe_instance(&mut sheet, editor, id);
    }
    let meshes: Vec<(usize, &WireMesh)> = editor
        .scene
        .meshes
        .iter()
        .enumerate()
        .filter(|(_, mesh)| mesh.selects(owner))
        .collect();
    sheet.row("meshes", meshes.len());
    for &(index, mesh) in meshes.iter().take(MOST_MESHES) {
        let solid = mesh.solid.and_then(|id| vmf?.solid_by_id(id));
        describe_mesh(&mut sheet, index, mesh);
        if let Some(solid) = solid {
            describe_solid(&mut sheet, solid);
        }
        describe_faces(&mut sheet, mesh, solid);
    }
    sheet.more(meshes.len(), MOST_MESHES, "meshes");
    sheet.0
}

fn describe_entity(sheet: &mut Sheet, entity: &Entity) {
    sheet.row("class", entity.classname());
    sheet.row("brushes", entity.solids().count());
    let keys: Vec<_> = entity.keys().collect();
    for pair in keys.iter().take(MOST_PARTS) {
        sheet.row(&pair.key, format_args!("\"{}\"", pair.value));
    }
    sheet.more(keys.len(), MOST_PARTS, "keys");
    let outputs = entity.connections();
    for output in outputs.iter().take(MOST_PARTS) {
        sheet.row(
            &output.output,
            format_args!("{} {} \"{}\" after {}", output.target, output.input, output.parameter, output.delay),
        );
    }
    sheet.more(outputs.len(), MOST_PARTS, "outputs");
}

fn describe_instance(sheet: &mut Sheet, editor: &Editor, id: u32) {
    if let Some(info) = editor.scene.instance_info.get(&id) {
        sheet.heading("Instance");
        for file in &info.files {
            sheet.row("file", file.display());
        }
        sheet.row(
            "places",
            format_args!("{} brushes, {} entities, {} lights", info.solids, info.entities, info.lights),
        );
    }
    for problem in editor.scene.instance_problems.iter().filter(|problem| problem.entity == id) {
        sheet.row("instance problem", &problem.detail);
    }
}

fn describe_mesh(sheet: &mut Sheet, index: usize, mesh: &WireMesh) {
    let title = mesh.solid.map_or_else(String::new, |id| format!(", brush {id}"));
    sheet.heading(format!("Mesh {index}{title}"));
    let flags = [
        (mesh.selected, "selected"),
        (mesh.instanced, "instanced"),
        (mesh.decal, "picture on a face"),
        (mesh.shadowless, "casts no shadow"),
        (mesh.is_displaced(), "displaced"),
    ];
    let flags: Vec<&str> = flags.into_iter().filter(|(on, _)| *on).map(|(_, name)| name).collect();
    sheet.row("flags", if flags.is_empty() { "none".to_owned() } else { flags.join(", ") });
    let [red, green, blue, _] = mesh.color.to_array();
    sheet.row("colour", format_args!("{red} {green} {blue}"));
    sheet.row("culled by", bounds(&mesh.bounds));
    if mesh.geometry_bounds != mesh.bounds {
        sheet.row("snapped by", bounds(&mesh.geometry_bounds));
    }
    if let Some(origin) = mesh.origin {
        sheet.row("origin", triple(origin));
    }
    sheet.row(
        "parts",
        format_args!("{} faces, {} edges, {} planes", mesh.faces.len(), mesh.edges.len(), mesh.planes.len()),
    );
    if let Some(first) = mesh.first_face {
        sheet.row("first face", format_args!("number {first} in the scene"));
    }
    if let Some(model) = &mesh.model {
        let (scale, turn, at) = model.transform.to_scale_rotation_translation();
        let (yaw, pitch, roll) = turn.to_euler(glam::EulerRot::ZYX);
        let angles = DVec3::new(pitch, yaw, roll).map(f64::to_degrees);
        sheet.row("model", &model.key);
        sheet.row("model at", triple(at));
        sheet.row("model angles", format_args!("{} (pitch yaw roll)", triple(angles)));
        sheet.row("model scale", triple(scale));
        sheet.row("model shadow", model.casts_shadows);
        sheet.row("model helper", model.helper);
        sheet.row("model fades at", number(f64::from(model.fade_max)));
    }
    if let Some(model) = mesh.awaited_model() {
        sheet.row("waits for model", model);
    }
    if let Some(sprite) = &mesh.sprite {
        sheet.row("sprite", &sprite.material);
    }
    if let Some(text) = &mesh.text {
        sheet.row("text", format_args!("{:?}", text.lines.join(" / ")));
    }
}

/// What only the map file knows of a brush: its volume, the sides without a face and
/// what is suspect.
fn describe_solid(sheet: &mut Sheet, solid: &Solid) {
    let built = solid_faces(solid);
    let sides: Vec<&Side> = solid.sides().collect();
    sheet.row("sides, faces", format_args!("{}, {}", sides.len(), built.len()));
    sheet.row("volume", number(solid_volume(solid)));
    for (index, side) in sides.iter().enumerate() {
        if built.iter().all(|face| face.side != index) {
            sheet.row("no face", format_args!("side {} {}", side.id, side.material));
        }
    }
    for finding in check::check(solid) {
        sheet.row("suspect", format_args!("{}: {}", finding.kind.label(), finding.detail));
    }
}

fn describe_faces(sheet: &mut Sheet, mesh: &WireMesh, solid: Option<&Solid>) {
    let (corners, numbers) = shape::corners(mesh);
    if !corners.is_empty() {
        sheet.heading("Corners");
        for (index, corner) in corners.iter().enumerate().take(MOST_PARTS) {
            sheet.row(&index.to_string(), triple(*corner));
        }
        sheet.more(corners.len(), MOST_PARTS, "corners");
    }
    for (index, (face, numbers)) in mesh.faces.iter().zip(&numbers).enumerate().take(MOST_PARTS) {
        let side = solid.and_then(|solid| solid.sides().find(|side| Some(side.id) == face.side));
        describe_face(sheet, index, face, numbers, mesh.planes.get(index), side);
    }
    sheet.more(mesh.faces.len(), MOST_PARTS, "faces");
}

fn describe_face(
    sheet: &mut Sheet,
    index: usize,
    face: &SceneFace,
    numbers: &[usize],
    plane: Option<&Plane>,
    side: Option<&Side>,
) {
    let title = face.side.map_or_else(String::new, |id| format!(", side {id}"));
    let selected = if face.selected { ", selected" } else { "" };
    sheet.heading(format!("Face {index}{title}{selected}"));
    sheet.row("material", face.material.as_deref().unwrap_or("none, a flat colour"));
    sheet.row("normal", triple(face.normal));
    if let Some(plane) = plane {
        sheet.row("plane distance", number(plane.dist));
    }
    let numbers: Vec<String> = numbers.iter().map(usize::to_string).collect();
    sheet.row("corners", numbers.join(" "));
    sheet.row("area", number(shape::area(&face.vertices)));
    if face.material.is_some() {
        sheet.row("u axis", face.uaxis);
        sheet.row("v axis", face.vaxis);
        sheet.row("lightmap scale", number(face.lightmap_scale));
    }
    if let Some(surface) = &face.displacement {
        sheet.row("displacement", format_args!("power {}, {} vertices", power(surface), surface.positions.len()));
        sheet.row("starts at", triple(surface.corners[0]));
        sheet.row("surface", bounds(&surface.bounds));
    }
    if let Some(side) = side {
        sheet.row("points", side.plane.map(triple).join(", "));
        if let Some(rotation) = side.rotation {
            sheet.row("rotation", number(rotation));
        }
        if let Some(groups) = side.smoothing_groups {
            sheet.row("smoothing groups", groups);
        }
    }
}

fn bounds(bounds: &Bounds) -> String {
    if bounds.is_empty() {
        return "nothing".to_owned();
    }
    format!("{} to {}, size {}", triple(bounds.min), triple(bounds.max), triple(bounds.size()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::SelectMode;

    #[test]
    fn a_brush_is_written_out() {
        let mut editor = Editor::default();
        editor.new_map();
        let id = editor.create_block(DVec3::ZERO, DVec3::new(64.0, 32.0, 16.0)).unwrap();
        editor.select([Owner::Solid(id)], SelectMode::Replace);
        let text = describe(&editor, Owner::Solid(id));
        for part in [
            "belongs to         worldspawn",
            "0 0 0 to 64 32 16, size 64 32 16",
            "volume             32768",
            "Face 5, side",
            "sides, faces       6, 6",
            "flags              selected",
        ] {
            assert!(text.contains(part), "{part} is missing in\n{text}");
        }
        assert!(!text.contains("suspect"));
    }

    #[test]
    fn an_empty_box_is_nothing() {
        assert_eq!(bounds(&Bounds::EMPTY), "nothing");
    }
}
