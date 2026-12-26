//! Export Selection: writing the selected geometry as a glTF 2.0 file.
//!
//! The selected brushes, displacements and prop models become one mesh with a primitive
//! per material, textured the way the 3D view shows them. A `.glb` holds everything in one
//! file; a `.gltf` is text beside a `.bin` of the geometry and a folder of PNG textures.
//! Source's Z-up space is turned to glTF's Y-up, which keeps every triangle facing the way
//! it did.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use glam::{DMat3, DMat4, DVec3, DVec4};
use mallet_content::vtf::Image;
use mallet_content::{AlphaMode, Material, Model, ModelMesh};
use mallet_vmf::displacement::Surface;
use mallet_vmf::TexAxis;
use serde_json::{json, Value};

use crate::editor::Editor;
use crate::scene::{Owner, SceneFace, WireMesh};

/// Metres in one Source unit: sixteen units to the foot.
const UNIT_METRES: f64 = 0.01905;

/// The longest side, in pixels, of an exported texture.
const MAX_TEXTURE_SIDE: u32 = 1024;

/// The texture size faces of a material without a texture are measured against, as the
/// 3D view does.
const MISSING_TEXTURE_SIZE: f64 = 128.0;

/// How far, in units, an overlay's or decal's piece is lifted off its face in a model, so
/// the two do not flicker through each other.
pub(crate) const DECAL_LIFT: f64 = 0.1;

/// How closely a piece's normal has to match a face's to lie on it.
const DECAL_FACING: f64 = 0.999;

/// How far, in units, a piece may be off a face's plane or past its edge and still lie on
/// it.
const DECAL_DEPTH: f64 = 0.5;

const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;
const FLOAT: u32 = 5126;
const UNSIGNED_INT: u32 = 5125;

/// Where an exported model's origin sits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GltfOrigin {
    /// The map's origin, so the geometry keeps its place in the map.
    Map,
    /// The middle of the box around the geometry.
    #[default]
    Center,
    /// The middle of the bottom of the box around the geometry, so the model stands on the
    /// ground.
    Base,
}

impl GltfOrigin {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "map" => Ok(Self::Map),
            "center" | "centre" => Ok(Self::Center),
            "base" | "bottom" => Ok(Self::Base),
            other => Err(format!("unknown origin \"{other}\"; use map, center or base")),
        }
    }
}

/// How Export Selection writes its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GltfOptions {
    /// Write each material's texture along with the geometry.
    pub textures: bool,
    /// Scale Source units to metres, glTF's unit; otherwise one unit stays one unit.
    pub metres: bool,
    /// Where the model's origin is.
    pub origin: GltfOrigin,
    /// Take along the overlays and decals that lie on the exported brushes, selected or
    /// not.
    pub decals: bool,
}

impl Default for GltfOptions {
    fn default() -> Self {
        Self {
            textures: true,
            metres: true,
            origin: GltfOrigin::Center,
            decals: true,
        }
    }
}

/// What an export wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GltfSummary {
    pub objects: usize,
    pub triangles: usize,
    pub materials: usize,
    pub textures: usize,
}

/// The triangles of one material.
#[derive(Clone, Default)]
pub(crate) struct Primitive {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

impl Primitive {
    fn push(&mut self, position: [f32; 3], normal: [f32; 3], uv: [f32; 2]) -> u32 {
        self.positions.push(position);
        self.normals.push(normal);
        self.uvs.push(uv);
        (self.positions.len() - 1) as u32
    }
}

/// Takes the map's space into the space geometry is written in.
#[derive(Clone, Copy)]
pub(crate) struct Space {
    matrix: DMat4,
    normals: DMat3,
    mirrored: bool,
}

impl Space {
    /// A space that `matrix` takes the map's into. Normals keep square to their faces
    /// under an uneven scale, and a mirroring matrix turns triangles back to face outward.
    pub(crate) fn new(matrix: DMat4) -> Self {
        let linear = DMat3::from_mat4(matrix);
        Self {
            matrix,
            normals: linear.inverse().transpose(),
            mirrored: linear.determinant() < 0.0,
        }
    }

    /// glTF's space: Y up in place of Z, which is a turn, so triangles keep their facing.
    fn gltf(scale: f64) -> Self {
        Self::new(DMat4::from_cols(
            DVec4::new(scale, 0.0, 0.0, 0.0),
            DVec4::new(0.0, 0.0, -scale, 0.0),
            DVec4::new(0.0, scale, 0.0, 0.0),
            DVec4::W,
        ))
    }

    pub(crate) fn point(self, point: DVec3) -> [f32; 3] {
        self.matrix.transform_point3(point).as_vec3().to_array()
    }

    fn direction(self, direction: DVec3) -> [f32; 3] {
        (self.normals * direction).normalize_or(DVec3::Z).as_vec3().to_array()
    }
}

/// The binary buffer of a glTF file, with the views and accessors into it.
#[derive(Default)]
struct Buffer {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Buffer {
    fn view(&mut self, data: &[u8], target: Option<u32>) -> usize {
        while self.bytes.len() % 4 != 0 {
            self.bytes.push(0);
        }
        let mut view = json!({ "buffer": 0, "byteOffset": self.bytes.len(), "byteLength": data.len() });
        if let Some(target) = target {
            view["target"] = json!(target);
        }
        self.bytes.extend_from_slice(data);
        self.views.push(view);
        self.views.len() - 1
    }

    fn floats<const N: usize>(&mut self, values: &[[f32; N]], kind: &str, bounds: bool) -> usize {
        let view = self.view(bytemuck::cast_slice(values), Some(ARRAY_BUFFER));
        let mut accessor = json!({
            "bufferView": view,
            "componentType": FLOAT,
            "count": values.len(),
            "type": kind,
        });
        if bounds {
            let mut min = [f32::INFINITY; N];
            let mut max = [f32::NEG_INFINITY; N];
            for value in values {
                for axis in 0..N {
                    min[axis] = min[axis].min(value[axis]);
                    max[axis] = max[axis].max(value[axis]);
                }
            }
            accessor["min"] = json!(min.as_slice());
            accessor["max"] = json!(max.as_slice());
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    fn indices(&mut self, values: &[u32]) -> usize {
        let view = self.view(bytemuck::cast_slice(values), Some(ELEMENT_ARRAY_BUFFER));
        self.accessors.push(json!({
            "bufferView": view,
            "componentType": UNSIGNED_INT,
            "count": values.len(),
            "type": "SCALAR",
        }));
        self.accessors.len() - 1
    }
}

impl Editor {
    /// Whether the selection holds anything Export Selection can write: a textured brush
    /// face or a prop's model.
    pub fn can_export_geometry(&self) -> bool {
        let prop = |mesh: &WireMesh| self.mesh_model(mesh).is_some() || mesh.awaited.is_some();
        self.scene
            .meshes
            .iter()
            .any(|mesh| exportable(mesh) && (prop(mesh) || mesh.faces.iter().any(textured)))
    }

    /// Writes the selected brushes, displacements and props to `path` as glTF: a `.glb`,
    /// or a `.gltf` with its `.bin` and textures beside it.
    pub fn export_selection_gltf(&mut self, path: &Path, options: GltfOptions) -> Result<GltfSummary, String> {
        let binary = match path.extension().and_then(|extension| extension.to_str()) {
            Some(extension) if extension.eq_ignore_ascii_case("glb") => true,
            Some(extension) if extension.eq_ignore_ascii_case("gltf") => false,
            _ => return Err("the file name must end in .glb or .gltf".to_owned()),
        };
        if self.document.is_none() {
            return Err("no map is open".to_owned());
        }
        self.finish_selected_models();
        let space = Space::gltf(if options.metres { UNIT_METRES } else { 1.0 });
        let loader = self.materials.as_ref().map(|materials| materials.loader());
        let mut looks: BTreeMap<String, Material> = BTreeMap::new();
        let mut primitives: BTreeMap<String, Primitive> = BTreeMap::new();
        let mut objects = 0;
        let mut targets: Vec<&SceneFace> = Vec::new();
        for mesh in self.scene.meshes.iter().filter(|mesh| exportable(mesh)) {
            let before: usize = primitives.values().map(|primitive| primitive.indices.len()).sum();
            let mut look = |name: &str| {
                looks
                    .entry(name.to_owned())
                    .or_insert_with(|| match &loader {
                        Some(loader) if options.textures => loader.load_small(name, MAX_TEXTURE_SIDE),
                        Some(loader) => loader.measure(name),
                        None => Material::missing(),
                    })
                    .clone()
            };
            if let Some((model, transform)) = self.mesh_model(mesh) {
                add_model(&mut primitives, model, &model.meshes, transform, space);
            } else {
                for face in mesh.faces.iter().filter(|face| textured(face)) {
                    let name = material_name(face.material.as_deref().unwrap_or_default());
                    let material = look(&name);
                    add_face(primitives.entry(name).or_default(), face, &material, space);
                    targets.push(face);
                }
            }
            let after: usize = primitives.values().map(|primitive| primitive.indices.len()).sum();
            objects += usize::from(after > before);
        }
        let mut pictures: BTreeSet<String> = BTreeSet::new();
        if options.decals {
            for piece in decals_on(&self.scene.meshes, &targets).pieces {
                let name = material_name(piece.face.material.as_deref().unwrap_or_default());
                let material = looks.entry(name.clone()).or_insert_with(|| match &loader {
                    Some(loader) if options.textures => loader.load_small(&name, MAX_TEXTURE_SIDE),
                    Some(loader) => loader.measure(&name),
                    None => Material::missing(),
                });
                add_face(primitives.entry(name.clone()).or_default(), &lifted(piece.face, DECAL_LIFT), material, space);
                pictures.insert(name);
            }
        }
        primitives.retain(|_, primitive| !primitive.indices.is_empty());
        if primitives.is_empty() {
            return Err("select brushes, displacements or props to export first".to_owned());
        }
        place_origin(&mut primitives, options.origin);
        for name in primitives.keys() {
            looks.entry(name.clone()).or_insert_with(|| match &loader {
                Some(loader) if options.textures => loader.load_small(name, MAX_TEXTURE_SIDE),
                Some(loader) => loader.measure(name),
                None => Material::missing(),
            });
        }
        let name = path
            .file_stem()
            .map_or_else(|| "selection".to_owned(), |stem| stem.to_string_lossy().into_owned());
        let summary = write_gltf(path, &name, binary, &primitives, &looks, &pictures, objects)?;
        let noun = if summary.triangles == 1 { "triangle" } else { "triangles" };
        self.message = format!("Exported {} {noun} to {}", summary.triangles, path.display());
        Ok(summary)
    }

    /// The prop model a mesh shows, with where it stands; not an editor helper's.
    pub(crate) fn mesh_model<'a>(&'a self, mesh: &'a WireMesh) -> Option<(&'a Model, DMat4)> {
        let instance = mesh.model.as_ref().filter(|instance| !instance.helper)?;
        let model = self.models.get(&instance.key)?.as_deref()?;
        Some((model, instance.transform))
    }
}

/// Whether a mesh is geometry of the map, not a decal, a sprite or text.
pub(crate) fn drawn_geometry(mesh: &WireMesh) -> bool {
    !mesh.decal && mesh.text.is_none()
}

/// Whether a mesh is selected geometry of the map, not a decal, a sprite or text.
fn exportable(mesh: &WireMesh) -> bool {
    mesh.selected && drawn_geometry(mesh)
}

/// Whether a face shows a material, as brush faces do and point entity boxes do not.
pub(crate) fn textured(face: &SceneFace) -> bool {
    !face.decal && face.material.as_deref().is_some_and(|material| !material.trim().is_empty())
}

/// A material's name as glTF carries it: lower case with forward slashes.
pub(crate) fn material_name(material: &str) -> String {
    material.trim().replace('\\', "/").to_ascii_lowercase()
}

/// Adds a brush face, or the displacement on it, with Source's texture coordinates:
/// `u = (point · axis / scale + offset) / texture width`, and likewise for `v`, then the
/// material's `$basetexturetransform`.
pub(crate) fn add_face(primitive: &mut Primitive, face: &SceneFace, material: &Material, space: Space) {
    let uv = |point: DVec3| face_uv(face, material, point);
    if let Some(surface) = &face.displacement {
        add_displacement(primitive, surface, uv, space);
        return;
    }
    let points = &face.vertices;
    if points.len() < 3 {
        return;
    }
    let normal = space.direction(face.normal);
    let first = primitive.positions.len() as u32;
    for point in points {
        primitive.push(space.point(*point), normal, uv(*point));
    }
    let outward = (points[1] - points[0]).cross(points[2] - points[0]).dot(face.normal) >= 0.0;
    let counter_clockwise = outward != space.mirrored;
    for index in 1..points.len() as u32 - 1 {
        let (second, third) = if counter_clockwise {
            (index, index + 1)
        } else {
            (index + 1, index)
        };
        primitive.indices.extend([first, first + second, first + third]);
    }
}

/// A point's texture coordinates on a brush face, as the game works them out. The axes of
/// an overlay's or decal's piece run from 0 to 1 across its picture already.
pub(crate) fn face_uv(face: &SceneFace, material: &Material, point: DVec3) -> [f32; 2] {
    let size = match material.size {
        _ if face.decal => [1.0; 2],
        Some([width, height]) => [f64::from(width.max(1)), f64::from(height.max(1))],
        None => [MISSING_TEXTURE_SIZE; 2],
    };
    let coordinate = |axis: &TexAxis, size: f64| {
        let scale = if axis.scale == 0.0 { 1.0 } else { axis.scale };
        ((point.dot(axis.axis) / scale + axis.offset) / size) as f32
    };
    material
        .base_transform
        .apply([coordinate(&face.uaxis, size[0]), coordinate(&face.vaxis, size[1])])
}

/// The pieces of overlays and decals that lie on some faces, and the entities that lie on
/// them with every piece they have.
pub(crate) struct DecalsOn<'a> {
    pub pieces: Vec<DecalPiece<'a>>,
    pub whole: Vec<Owner>,
}

/// A piece of an overlay or decal on a brush face.
pub(crate) struct DecalPiece<'a> {
    pub face: &'a SceneFace,
    /// The number, among the faces looked on, of the one the piece lies on.
    pub target: usize,
}

/// Finds the pieces of the scene's overlays and decals that lie on `targets`: in the plane
/// of a flat face, facing as it does, with their middle inside it. This goes by where the
/// pieces are, so it does not matter which faces an overlay lists.
pub(crate) fn decals_on<'a>(meshes: &'a [WireMesh], targets: &[&SceneFace]) -> DecalsOn<'a> {
    let on = |piece: &SceneFace| {
        let middle = piece.vertices.iter().sum::<DVec3>() / piece.vertices.len().max(1) as f64;
        targets.iter().position(|target| {
            let Some(first) = target.vertices.first() else {
                return false;
            };
            target.displacement.is_none()
                && target.normal.dot(piece.normal) > DECAL_FACING
                && (middle - *first).dot(target.normal).abs() < DECAL_DEPTH
                && inside(&target.vertices, target.normal, middle)
        })
    };
    let mut found = DecalsOn {
        pieces: Vec::new(),
        whole: Vec::new(),
    };
    for mesh in meshes.iter().filter(|mesh| mesh.decal && !mesh.faces.is_empty()) {
        let before = found.pieces.len();
        for face in &mesh.faces {
            if let Some(target) = on(face) {
                found.pieces.push(DecalPiece { face, target });
            }
        }
        if found.pieces.len() - before == mesh.faces.len() {
            found.whole.extend(mesh.owner);
        }
    }
    found
}

/// Whether a point in a convex polygon's plane lies inside it, or just on its edge.
fn inside(polygon: &[DVec3], normal: DVec3, point: DVec3) -> bool {
    let sides = (0..polygon.len()).map(|index| {
        let (a, b) = (polygon[index], polygon[(index + 1) % polygon.len()]);
        (b - a).cross(point - a).dot(normal)
    });
    let (mut left, mut right) = (false, false);
    for side in sides {
        left |= side > DECAL_DEPTH;
        right |= side < -DECAL_DEPTH;
    }
    !(left && right)
}

/// A face moved `by` units along its normal, as a decal's piece is to stand clear of the
/// face it lies on.
pub(crate) fn lifted(face: &SceneFace, by: f64) -> SceneFace {
    let mut face = face.clone();
    for vertex in &mut face.vertices {
        *vertex += face.normal * by;
    }
    face
}

/// Adds a displacement's surface: each vertex shaded by its own normal and textured from
/// where it sits on the flat face.
fn add_displacement(primitive: &mut Primitive, surface: &Surface, uv: impl Fn(DVec3) -> [f32; 2], space: Space) {
    let first = primitive.positions.len() as u32;
    for index in 0..surface.positions.len() {
        primitive.push(
            space.point(surface.positions[index]),
            space.direction(surface.normals[index]),
            uv(surface.flat[index]),
        );
    }
    for [a, b, c] in surface.triangles() {
        let triangle = if space.mirrored { [a, c, b] } else { [a, b, c] };
        primitive.indices.extend(triangle.map(|index| first + index as u32));
    }
}

/// Adds a prop's model where its entity stands, each of its meshes under its own material.
/// `meshes` are the ones to add: the model's own, or those of one of its levels of detail.
pub(crate) fn add_model(
    primitives: &mut BTreeMap<String, Primitive>,
    model: &Model,
    meshes: &[ModelMesh],
    transform: DMat4,
    space: Space,
) {
    let flipped = (transform.determinant() < 0.0) != space.mirrored;
    for mesh in meshes {
        let primitive = primitives.entry(material_name(&mesh.material)).or_default();
        let mut placed: BTreeMap<u32, u32> = BTreeMap::new();
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let corners = triangle.map(|index| {
                *placed.entry(index).or_insert_with(|| {
                    let Some(vertex) = model.vertices.get(index as usize) else {
                        return primitive.push([0.0; 3], [0.0, 1.0, 0.0], [0.0; 2]);
                    };
                    let position = transform.transform_point3(DVec3::from_array(vertex.position.map(f64::from)));
                    let normal = transform.transform_vector3(DVec3::from_array(vertex.normal.map(f64::from)));
                    primitive.push(space.point(position), space.direction(normal), vertex.uv)
                })
            });
            if flipped {
                primitive.indices.extend([corners[0], corners[2], corners[1]]);
            } else {
                primitive.indices.extend(corners);
            }
        }
    }
}

/// Moves the primitives so `origin` of the box around all of them is at the file's origin.
/// Up is Y, as the primitives are in glTF's space already.
fn place_origin(primitives: &mut BTreeMap<String, Primitive>, origin: GltfOrigin) {
    if origin == GltfOrigin::Map {
        return;
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for position in primitives.values().flat_map(|primitive| &primitive.positions) {
        for axis in 0..3 {
            min[axis] = min[axis].min(position[axis]);
            max[axis] = max[axis].max(position[axis]);
        }
    }
    let mut offset = [0, 1, 2].map(|axis| (min[axis] + max[axis]) * 0.5);
    if origin == GltfOrigin::Base {
        offset[1] = min[1];
    }
    for position in primitives.values_mut().flat_map(|primitive| &mut primitive.positions) {
        for axis in 0..3 {
            position[axis] -= offset[axis];
        }
    }
}

/// Lays the primitives out in a buffer and writes the file, with the `.bin` and textures
/// of a `.gltf` beside it.
fn write_gltf(
    path: &Path,
    name: &str,
    binary: bool,
    primitives: &BTreeMap<String, Primitive>,
    looks: &BTreeMap<String, Material>,
    pictures: &BTreeSet<String>,
    objects: usize,
) -> Result<GltfSummary, String> {
    let failed = |error: std::io::Error| {
        format!(
            "could not write {}: {}",
            path.display(),
            mallet_content::plain_io_error(&error)
        )
    };
    let folder = format!("{name}_textures");
    let mut buffer = Buffer::default();
    let mut materials = Vec::new();
    let mut images = Vec::new();
    let mut textures = Vec::new();
    let mut parts = Vec::new();
    let mut triangles = 0;
    for (index, (material, primitive)) in primitives.iter().enumerate() {
        let position = buffer.floats(&primitive.positions, "VEC3", true);
        let normal = buffer.floats(&primitive.normals, "VEC3", false);
        let uv = buffer.floats(&primitive.uvs, "VEC2", false);
        let indices = buffer.indices(&primitive.indices);
        triangles += primitive.indices.len() / 3;
        parts.push(json!({
            "attributes": { "POSITION": position, "NORMAL": normal, "TEXCOORD_0": uv },
            "indices": indices,
            "material": index,
            "mode": 4,
        }));
        let look = looks.get(material);
        let alpha = look.map_or(AlphaMode::Opaque, |look| look.alpha);
        let mut surface = json!({ "metallicFactor": 0.0, "roughnessFactor": 1.0 });
        let png = look
            .and_then(|look| look.texture.as_deref())
            .and_then(|image| encode_png(image, alpha));
        if let Some(png) = png {
            let image = if binary {
                json!({ "bufferView": buffer.view(&png, None), "mimeType": "image/png", "name": material })
            } else {
                let file = format!("{}.png", file_safe(material));
                let directory = path.with_file_name(&folder);
                fs::create_dir_all(&directory).map_err(failed)?;
                fs::write(directory.join(&file), &png).map_err(failed)?;
                json!({ "uri": format!("{}/{file}", uri_encode(&folder)), "name": material })
            };
            images.push(image);
            textures.push(json!({ "source": images.len() - 1, "sampler": 0 }));
            surface["baseColorTexture"] = json!({ "index": textures.len() - 1 });
        }
        let mut entry = json!({ "name": material, "pbrMetallicRoughness": surface });
        match alpha {
            AlphaMode::Opaque if pictures.contains(material) => entry["alphaMode"] = json!("BLEND"),
            AlphaMode::Opaque => {}
            AlphaMode::Test(reference) => {
                entry["alphaMode"] = json!("MASK");
                entry["alphaCutoff"] = json!(reference);
            }
            AlphaMode::Blend(_) | AlphaMode::Add { .. } => entry["alphaMode"] = json!("BLEND"),
        }
        materials.push(entry);
    }
    while buffer.bytes.len() % 4 != 0 {
        buffer.bytes.push(0);
    }
    let mut buffer_entry = json!({ "byteLength": buffer.bytes.len() });
    if !binary {
        let file = format!("{name}.bin");
        fs::write(path.with_file_name(&file), &buffer.bytes).map_err(failed)?;
        buffer_entry["uri"] = json!(uri_encode(&file));
    }
    let mut document = json!({
        "asset": { "version": "2.0", "generator": concat!("Mallet ", env!("CARGO_PKG_VERSION")) },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "name": name }],
        "meshes": [{ "name": name, "primitives": parts }],
        "materials": materials,
        "accessors": buffer.accessors,
        "bufferViews": buffer.views,
        "buffers": [buffer_entry],
    });
    if !images.is_empty() {
        document["images"] = json!(images);
        document["textures"] = json!(textures);
        document["samplers"] = json!([{ "magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497 }]);
    }
    let text = serde_json::to_vec(&document).map_err(|error| error.to_string())?;
    let file = if binary { glb(text, &buffer.bytes) } else { text };
    fs::write(path, file).map_err(failed)?;
    Ok(GltfSummary {
        objects,
        triangles,
        materials: primitives.len(),
        textures: images.len(),
    })
}

/// Packs a glTF document and its buffer as one binary file: a header, the JSON chunk
/// padded with spaces and the buffer chunk.
fn glb(mut text: Vec<u8>, buffer: &[u8]) -> Vec<u8> {
    while text.len() % 4 != 0 {
        text.push(b' ');
    }
    let length = 12 + 8 + text.len() + 8 + buffer.len();
    let mut file = Vec::with_capacity(length);
    file.extend_from_slice(b"glTF");
    file.extend_from_slice(&2u32.to_le_bytes());
    file.extend_from_slice(&(length as u32).to_le_bytes());
    file.extend_from_slice(&(text.len() as u32).to_le_bytes());
    file.extend_from_slice(b"JSON");
    file.extend_from_slice(&text);
    file.extend_from_slice(&(buffer.len() as u32).to_le_bytes());
    file.extend_from_slice(b"BIN\0");
    file.extend_from_slice(buffer);
    file
}

/// A texture as a PNG. An opaque material's texture loses its alpha, which Source uses for
/// other things there, such as how shiny each pixel is.
fn encode_png(image: &Image, alpha: AlphaMode) -> Option<Vec<u8>> {
    let size = tiny_skia::IntSize::from_wh(image.pixel_width, image.pixel_height)?;
    let opaque = alpha == AlphaMode::Opaque;
    let mut pixels = image.rgba.clone();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if opaque {
            pixel[3] = 255;
        } else {
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
    tiny_skia::Pixmap::from_vec(pixels, size)?.encode_png().ok()
}

/// A material's name as a file name: its path with everything but letters, digits, dashes
/// and dots turned to underscores.
fn file_safe(material: &str) -> String {
    material
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

/// A file name as a relative URI, with every byte a URI cannot carry as it is escaped.
fn uri_encode(name: &str) -> String {
    name.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}
