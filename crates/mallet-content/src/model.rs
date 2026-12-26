//! Studio models (`.mdl` with its `.vvd` and `.vtx`), as placed by prop entities.

use glam::DVec3;
use mallet_kv::{Block, Item};
use vmdl::mdl::BodyPart;
use vmdl::{Mdl, Vtx, Vvd};

use crate::pose;
use crate::ray_tree::RayCache;
use crate::vpk::normalize;
use crate::GameFs;

/// One vertex of a model, in the model's own space (X forward, Y left, Z up).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// The triangles of a model that share one material.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelMesh {
    /// Material path under `materials/`, without extension, such as
    /// `models/props_c17/oildrum001`.
    pub material: String,
    /// Triangle list indices into [`Model::vertices`]. Seen from the side the game draws, a
    /// triangle's corners run counter-clockwise; the files store them the other way round.
    pub indices: Vec<u32>,
}

/// One of a model's lower levels of detail: fewer triangles over the same vertices, which
/// the game swaps in once the model is small enough on screen.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelLod {
    /// When the game switches to this level: the `$lod` value it was compiled with, which
    /// it compares with 100 divided by the height in pixels of a sphere of half a unit's
    /// radius at the model's origin.
    pub switch_point: f32,
    pub meshes: Vec<ModelMesh>,
}

/// A model's geometry with its default skin: the highest detail, and the lower levels of
/// detail it was compiled with.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub vertices: Vec<ModelVertex>,
    /// The highest level of detail.
    pub meshes: Vec<ModelMesh>,
    /// The lower levels of detail, in order, each switched in further away than the one
    /// before; empty for a model compiled with one level. They index [`Model::vertices`].
    pub lods: Vec<ModelLod>,
    /// Smallest corner of the model's box: the hull the model was compiled with, as
    /// Hammer and the game use, or the geometry's bounds when it has none.
    pub min: [f32; 3],
    /// Largest corner of the model's box.
    pub max: [f32; 3],
    /// What the model has worked out for rays so far; a new model starts with
    /// `RayCache::default()`.
    pub rays: RayCache,
}

impl Model {
    /// Number of triangles in all meshes.
    pub fn triangle_count(&self) -> usize {
        self.meshes.iter().map(|mesh| mesh.indices.len() / 3).sum()
    }

    /// How far along a ray, in lengths of `direction`, it first meets a triangle of the
    /// highest level of detail, nearer than `reach`. The ray is in the model's own space.
    /// `behind` says of a material whether the ray meets its triangles from behind too, or
    /// goes through them to what they do not hide. The first ray sorts the triangles into a
    /// tree, which later rays walk instead of trying every triangle.
    pub fn ray_hit(
        &self,
        origin: DVec3,
        direction: DVec3,
        reach: f64,
        behind: impl Fn(&str) -> bool,
    ) -> Option<f64> {
        self.rays
            .nearest(&self.vertices, &self.meshes, origin, direction, reach, behind)
    }

    /// As [`Model::ray_hit`], with the unit normal of the triangle the ray meets, in the
    /// model's own space and on the side the ray comes from.
    pub fn ray_face(
        &self,
        origin: DVec3,
        direction: DVec3,
        reach: f64,
        behind: impl Fn(&str) -> bool,
    ) -> Option<(f64, DVec3)> {
        self.rays
            .nearest_face(&self.vertices, &self.meshes, origin, direction, reach, behind)
    }

    /// Whether a ray in the model's own space meets any triangle of the highest level of
    /// detail nearer than `reach`, which takes less work than finding the nearest.
    /// `behind` counts as in [`Model::ray_hit`].
    pub fn ray_blocked(&self, origin: DVec3, direction: DVec3, reach: f64, behind: impl Fn(&str) -> bool) -> bool {
        self.rays
            .blocked(&self.vertices, &self.meshes, origin, direction, reach, behind)
    }

    /// The smallest and largest coordinates of the model's vertices. The model's box,
    /// [`Model::min`] to [`Model::max`], is the hull it was compiled with, which the
    /// vertices can reach outside of. A model without vertices has an empty extent, its
    /// smallest corner above its largest.
    pub fn extent(&self) -> ([f32; 3], [f32; 3]) {
        self.rays.extent(&self.vertices)
    }
}

/// Which look of a model to load.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ModelVariant {
    /// The skin family, as an entity's `skin` key numbers them. One the model lacks
    /// loads the first.
    pub skin: usize,
    /// The body groups to show, as an entity's `body` key packs them. `None` loads the
    /// sub-models of every group at once.
    pub body: Option<u32>,
    /// The choice of the second body group, whatever `body` packs for it, as the
    /// `hardware` key of a `prop_door_rotating` picks its handle. `None`, or a choice the
    /// group lacks, leaves the group to `body`. Only counts when `body` is given.
    pub hardware: Option<u32>,
    /// The sequence that poses the model, by its name or activity, as a dynamic prop's
    /// `DefaultAnim` names it, or by its number, as an entity's `sequence` key gives it.
    /// `None`, or a sequence the model lacks, poses it in its first sequence, as the game
    /// does.
    pub sequence: Option<String>,
    /// How far through the sequence the pose is, in thousandths: 0 for its first frame
    /// and 1000 for its last, as an entity's `cycle` key gives it times 1000.
    pub cycle: u16,
}

/// One body group of a model: a part that can be swapped between sub-models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyGroup {
    /// The sub-models the group chooses between, by the name they were compiled with. A
    /// sub-model without meshes shows nothing, as the `blank` choice of a group does.
    pub choices: Vec<String>,
}

/// The prop data a model was compiled with: the `prop_data` section of its `$keyvalues`,
/// which makes it a physics prop to the game and the compilers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PropData {
    /// The entry of the game's `scripts/propdata.txt` it builds on, such as `Wooden.Large`.
    pub base: Option<String>,
    /// `allowstatic`: the model may be a static prop all the same.
    pub allow_static: bool,
}

/// What decides which prop classes take a model: whether it was compiled as a static
/// prop, and its prop data. Both are read from the start of a model's file and its
/// keyvalues, without the rest of the model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PropTraits {
    /// Compiled with `$staticprop`, as `prop_static` needs.
    pub static_prop: bool,
    /// The model's prop data, when it has any.
    pub prop_data: Option<PropData>,
}

/// The prop classes a map usually places a model with, in the order a class is picked
/// for a model: a static prop where the compiler takes it, then a physics prop, then a
/// dynamic one.
pub const PROP_CLASSES: [&str; 3] = ["prop_static", "prop_physics", "prop_dynamic"];

impl PropTraits {
    /// Why entities of a prop class lose a model with these traits, by the rules of the
    /// Source SDK: VBSP's `IsStaticProp` for `prop_static`, and the game's
    /// `CBaseProp::Spawn` for the classes it spawns. `None` when the class takes the
    /// model. `collision` says whether the model has a collision model.
    pub fn class_problem(&self, classname: &str, collision: bool) -> Option<&'static str> {
        let classname = classname.trim().to_ascii_lowercase();
        let physics_data = self.prop_data.as_ref().is_some_and(|data| !data.allow_static);
        match classname.as_str() {
            "prop_static" if !self.static_prop => {
                Some("It was not compiled with $staticprop, so VBSP leaves it out of the map.")
            }
            "prop_static" if physics_data => {
                Some("It has prop data, which makes it a physics prop, so VBSP leaves it out of the map.")
            }
            "prop_dynamic" | "prop_dynamic_ornament" if physics_data => Some(
                "It has prop data, which makes it a physics prop, so the game removes it; prop_dynamic_override takes it.",
            ),
            name if (name.starts_with("prop_physics") || name == "prop_ragdoll") && !collision => {
                Some("It has no collision model, so the game removes it as a physics prop.")
            }
            "prop_physics" if self.prop_data.is_none() => {
                Some("It has no prop data, so the game removes it; prop_physics_override takes it.")
            }
            _ => None,
        }
    }

    /// Whether entities of a prop class keep a model with these traits.
    pub fn works_as(&self, classname: &str, collision: bool) -> bool {
        self.class_problem(classname, collision).is_none()
    }

    /// The class to place a model with these traits as: the first of [`PROP_CLASSES`]
    /// that takes it, or `prop_dynamic_override`, which takes any model.
    pub fn default_class(&self, collision: bool) -> &'static str {
        PROP_CLASSES
            .into_iter()
            .find(|class| self.works_as(class, collision))
            .unwrap_or("prop_dynamic_override")
    }

    /// The class to turn a prop into when its own class loses a model with these traits:
    /// one that keeps the model and leaves the prop doing what it did. A static prop
    /// becomes a dynamic one, which stays where it is put all the same, and a dynamic or
    /// a physics prop becomes the `_override` class that stands in for it. `None` when
    /// the class keeps the model, and when no class stands in for it, as for a physics
    /// prop without a collision model.
    pub fn replacement_class(&self, classname: &str, collision: bool) -> Option<&'static str> {
        self.class_problem(classname, collision)?;
        let replacement = match classname.trim().to_ascii_lowercase().as_str() {
            "prop_static" if self.works_as("prop_dynamic", collision) => "prop_dynamic",
            "prop_static" | "prop_dynamic" => "prop_dynamic_override",
            "prop_physics" => "prop_physics_override",
            _ => return None,
        };
        self.works_as(replacement, collision).then_some(replacement)
    }
}

/// What a model is, beyond its geometry, for the model browser.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelDetails {
    /// How many skin families the model has; at least one.
    pub skins: usize,
    pub body_groups: Vec<BodyGroup>,
    /// Compiled with `$staticprop`, as `prop_static` needs.
    pub static_prop: bool,
    /// The model's prop data, when it has any.
    pub prop_data: Option<PropData>,
    /// The surface property the model was compiled with, such as `metal`.
    pub surface_prop: String,
    pub bones: usize,
    /// The names of the model's animation sequences.
    pub sequences: Vec<String>,
    /// The sequence whose first frame the model is drawn in, as the game draws it; `None`
    /// when it is drawn as stored, as a static prop is.
    pub posed_by: Option<String>,
    pub vertices: usize,
}

impl ModelDetails {
    /// What decides which prop classes take this model.
    pub fn prop_traits(&self) -> PropTraits {
        PropTraits {
            static_prop: self.static_prop,
            prop_data: self.prop_data.clone(),
        }
    }

    /// Why entities of a prop class lose this model, as [`PropTraits::class_problem`]
    /// tells it; `None` when the class takes the model.
    pub fn prop_class_problem(&self, classname: &str, collision: bool) -> Option<&'static str> {
        self.prop_traits().class_problem(classname, collision)
    }

    /// The `body` value that shows the given choice of each body group.
    pub fn body_value(&self, choices: &[usize]) -> u32 {
        let mut value = 0_u32;
        let mut base = 1_u32;
        for (group, choice) in self.body_groups.iter().zip(choices) {
            let count = group.choices.len().max(1) as u32;
            value = value.saturating_add(base.saturating_mul((*choice as u32).min(count - 1)));
            base = base.saturating_mul(count);
        }
        value
    }
}

/// The choice a `body` value makes in each body group with these many sub-models.
fn body_choices(counts: &[usize], body: u32) -> Vec<usize> {
    let mut base = 1_u32;
    counts
        .iter()
        .map(|count| {
            let count = (*count).max(1) as u32;
            let choice = (body / base.max(1)) % count;
            base = base.saturating_mul(count);
            choice as usize
        })
        .collect()
}

/// The body group the game shows a door's hardware with.
const HARDWARE_GROUP: usize = 1;

/// The choice a variant shows of each body group with these many sub-models; `None` when
/// it shows them all.
fn shown_choices(counts: &[usize], variant: &ModelVariant) -> Option<Vec<usize>> {
    let mut choices = body_choices(counts, variant.body?);
    let hardware = variant.hardware.map(|hardware| hardware as usize);
    if let (Some(choice), Some(count), Some(hardware)) =
        (choices.get_mut(HARDWARE_GROUP), counts.get(HARDWARE_GROUP), hardware)
    {
        if hardware < *count {
            *choice = hardware;
        }
    }
    Some(choices)
}

/// The four bytes every compiled model's `.mdl` file starts with.
const MODEL_MAGIC: &[u8; 4] = b"IDST";
/// How much of a `.mdl` file's start holds everything [`prop_traits`] reads from it.
const TRAITS_HEADER_BYTES: usize = 320;
/// Where the flags of a compiled model lie in its `.mdl` file.
const FLAGS_OFFSET: usize = 152;
/// Where a `.mdl` file says where its keyvalues start, and after it how long they are.
const KEY_VALUES_OFFSET: usize = 312;
/// The flag `$staticprop` sets.
const STATIC_PROP_FLAG: u32 = 0x10;
/// The longest keyvalues [`prop_traits`] reads. Real ones are a few hundred bytes.
const MAX_KEY_VALUES_BYTES: u64 = 1024 * 1024;

/// What decides which prop classes take a model, read from the start of its `.mdl` and
/// its keyvalues alone: two short reads, where loading the model reads all of it and
/// its vertex files. `None` when the file is missing, cut short or not a model.
pub fn prop_traits(filesystem: &GameFs, path: &str) -> Option<PropTraits> {
    let file = filesystem.open(&normalize(path))?;
    let header = file.read(0, TRAITS_HEADER_BYTES as u64)?;
    if header.len() < TRAITS_HEADER_BYTES || !header.starts_with(MODEL_MAGIC) {
        return None;
    }
    let number = |at: usize| i32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
    let (start, length) = (number(KEY_VALUES_OFFSET), number(KEY_VALUES_OFFSET + 4));
    let key_values = (start > 0 && length > 0)
        .then(|| file.read(start as u64, (length as u64).min(MAX_KEY_VALUES_BYTES)))
        .flatten()
        .unwrap_or_default();
    let text = key_values.split(|byte| *byte == 0).next().unwrap_or_default();
    Some(PropTraits {
        static_prop: number(FLAGS_OFFSET) as u32 & STATIC_PROP_FLAG != 0,
        prop_data: prop_data(&String::from_utf8_lossy(text)),
    })
}

/// Loads a model such as `models/props_c17/oildrum001.mdl` from the game's files.
///
/// Uses the first level of detail, the default skin and the model's idle orientation.
/// Each mesh's material is looked up in the model's material folders in order, like the
/// engine does.
pub fn load_model(filesystem: &GameFs, path: &str) -> Result<Model, String> {
    load_model_variant(filesystem, path, ModelVariant::default()).map(|(model, _)| model)
}

/// Loads a model like [`load_model`], with the chosen skin and body groups, and says
/// what the model is.
pub fn load_model_variant(
    filesystem: &GameFs,
    path: &str,
    variant: ModelVariant,
) -> Result<(Model, ModelDetails), String> {
    // The parser panics on some model features it does not support yet, such as
    // animations stored in a separate block, so a panic counts as a failed load.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read_model(filesystem, path, variant)))
        .unwrap_or_else(|_| {
            Err(format!(
                "Mallet cannot show {path}, because it is damaged or made in a way Mallet does not know yet"
            ))
        })
}

/// Where the model's own name sits in an `.mdl` header: after the id, version and checksum.
const HEADER_NAME: usize = 12;
/// Where the header keeps its body part count and the offset of the first body part.
const BODY_PARTS_OFFSET: usize = 232;
/// The sizes of a body part record, of a sub-model record, which starts with its name,
/// and of a mesh record.
const BODY_PART_SIZE: usize = 16;
const SUBMODEL_SIZE: usize = 148;
const MESH_SIZE: usize = 116;
/// The size of one vertex in the `.vvd`, which a sub-model's first vertex is counted in.
const VERTEX_SIZE: i32 = 48;
const NAME_SIZE: usize = 64;

/// A fixed 64-byte name the parser takes: one that ends in a zero and is plain text.
/// Studiomdl fills the whole field when a name is 64 characters or longer, and the
/// engine copies it with a length limit, but the parser refuses a name with no zero.
/// Ported models named after long source meshes hit this.
fn readable_name(mut name: [u8; NAME_SIZE]) -> [u8; NAME_SIZE] {
    name[NAME_SIZE - 1] = 0;
    let length = name.iter().position(|byte| *byte == 0).unwrap_or(0);
    if std::str::from_utf8(&name[..length]).is_err() {
        for byte in name.iter_mut().filter(|byte| !byte.is_ascii()) {
            *byte = b'?';
        }
    }
    name
}

/// The `.mdl` as the parser is given it: with a name it can read, and without its body
/// parts, which [`body_parts`] reads instead.
fn without_body_parts(mdl: &[u8]) -> Vec<u8> {
    let mut data = mdl.to_vec();
    if let Some(name) = data.get_mut(HEADER_NAME..HEADER_NAME + NAME_SIZE) {
        let mut fixed = [0; NAME_SIZE];
        fixed.copy_from_slice(name);
        name.copy_from_slice(&readable_name(fixed));
    }
    if let Some(count) = data.get_mut(BODY_PARTS_OFFSET..BODY_PARTS_OFFSET + 4) {
        count.fill(0);
    }
    data
}

/// The body parts of an `.mdl` with the sub-models each chooses between and their meshes;
/// `None` when a record lies outside the file.
///
/// The parser takes a sub-model record for four bytes shorter than it is, so it finds
/// every sub-model after the first of a body part in the wrong place, without a name or
/// meshes.
fn body_parts(mdl: &[u8]) -> Option<Vec<BodyPart>> {
    let int = |at: usize| -> Option<i32> { Some(i32::from_le_bytes(mdl.get(at..at.checked_add(4)?)?.try_into().ok()?)) };
    let records = |record: usize, count_at: usize, offset_at: usize, size: usize| -> Option<Vec<usize>> {
        let count = usize::try_from(int(record + count_at)?).unwrap_or(0);
        if count == 0 {
            return Some(Vec::new());
        }
        let start = record.checked_add_signed(int(record + offset_at)? as isize)?;
        let end = start.checked_add(count.checked_mul(size)?)?;
        (end <= mdl.len()).then(|| (0..count).map(|index| start + index * size).collect())
    };
    let mesh = |at: usize| -> Option<vmdl::mdl::Mesh> {
        Some(vmdl::mdl::Mesh {
            material: int(at)?,
            vertex_offset: int(at + 12)?,
        })
    };
    let sub_model = |at: usize| -> Option<vmdl::mdl::Model> {
        let name: [u8; NAME_SIZE] = mdl.get(at..at + NAME_SIZE)?.try_into().ok()?;
        Some(vmdl::mdl::Model {
            name: readable_name(name).try_into().ok()?,
            ty: int(at + 64)?,
            bounding_radius: f32::from_bits(int(at + 68)? as u32),
            meshes: records(at, 72, 76, MESH_SIZE)?.into_iter().map(mesh).collect::<Option<_>>()?,
            vertex_offset: int(at + 84)? / VERTEX_SIZE,
        })
    };
    let first = usize::try_from(int(BODY_PARTS_OFFSET + 4)?).ok()?;
    let count = usize::try_from(int(BODY_PARTS_OFFSET)?).unwrap_or(0);
    let end = first.checked_add(count.checked_mul(BODY_PART_SIZE)?)?;
    if count > 0 && end > mdl.len() {
        return None;
    }
    (0..count)
        .map(|index| first + index * BODY_PART_SIZE)
        .map(|part| {
            Some(BodyPart {
                name_index: int(part)?,
                models: records(part, 4, 12, SUBMODEL_SIZE)?
                    .into_iter()
                    .map(sub_model)
                    .collect::<Option<_>>()?,
            })
        })
        .collect()
}

fn read_model(filesystem: &GameFs, path: &str, variant: ModelVariant) -> Result<(Model, ModelDetails), String> {
    let path = normalize(path);
    let base = path.strip_suffix(".mdl").unwrap_or(&path);
    let read = |suffix: &str| {
        filesystem
            .read(&format!("{base}{suffix}"))
            .ok_or_else(|| format!("{base}{suffix} was not found in the game or its addons"))
    };
    let mdl_data = read(".mdl")?;
    let mdl = parse_mdl(&mdl_data)?;
    let vtx_data = crate::vtx_layout::classic(read(".dx90.vtx").or_else(|_| read(".vtx"))?);
    let vtx = Vtx::read(&vtx_data).map_err(|error| error.to_string())?;
    let vvd = Vvd::read(&read(".vvd")?).map_err(|error| error.to_string())?;
    let body_groups: Vec<BodyGroup> = mdl
        .body_parts
        .iter()
        .map(|part| BodyGroup {
            choices: part.models.iter().map(|model| model.name.as_str().to_owned()).collect(),
        })
        .collect();
    let mesh_owners: Vec<(usize, usize)> = mdl
        .body_parts
        .iter()
        .enumerate()
        .flat_map(|(group, part)| {
            part.models
                .iter()
                .enumerate()
                .flat_map(move |(choice, model)| model.meshes.iter().map(move |_| (group, choice)))
        })
        .collect();
    let group_sizes: Vec<usize> = body_groups.iter().map(|group| group.choices.len()).collect();
    let shown = shown_choices(&group_sizes, &variant);
    let mut details = ModelDetails {
        skins: 1,
        body_groups,
        static_prop: mdl.header.flags.contains(vmdl::mdl::ModelFlags::STATIC_PROP),
        prop_data: mdl.key_values.as_deref().and_then(prop_data),
        surface_prop: mdl.surface_prop.clone(),
        bones: mdl.bones.len(),
        sequences: mdl
            .animation_sequences
            .iter()
            .map(|sequence| sequence.label.clone())
            .collect(),
        posed_by: None,
        vertices: 0,
    };
    let lower_lods = lower_lod_strips(&mdl, &vtx);
    let model = vmdl::Model::from_parts(mdl, vtx, vvd);
    details.skins = model.skin_tables().count().max(1);
    let (hull_min, hull_max) = model.bounding_box();

    let animation_file = |name: &str| filesystem.read(&normalize(name));
    let pose = (!details.static_prop)
        .then(|| pose::sequence_pose(
                &mdl_data,
                variant.sequence.as_deref(),
                f32::from(variant.cycle) / 1000.0,
                &animation_file,
            ))
        .flatten();
    let vertices: Vec<ModelVertex> = match pose {
        Some(pose) => {
            details.posed_by = Some(pose.sequence);
            model
                .vertices()
                .iter()
                .map(|vertex| skin(&pose.matrices, vertex))
                .collect()
        }
        None => {
            let (basis, animated) = root_basis(&model);
            let offset = if animated && !details.static_prop {
                root_offset(&model)
            } else {
                [0.0; 3]
            };
            model
                .vertices()
                .iter()
                .map(|vertex| ModelVertex {
                    position: add(turn(&basis, vertex.position), offset),
                    normal: turn(&basis, vertex.normal),
                    uv: vertex.texture_coordinates,
                })
                .collect()
        }
    };

    let directories: Vec<String> = model
        .texture_directories()
        .iter()
        .map(|directory| normalize(directory).trim_end_matches('/').to_owned())
        .collect();
    let skin = model
        .skin_tables()
        .nth(variant.skin)
        .or_else(|| model.skin_tables().next());
    // One mesh of a level of detail: `number` counts meshes across the whole model, as
    // the body groups own them; `None` when its body group choice is not shown or it has
    // no whole triangle.
    let mesh_of = |number: usize, material_index: i32, strip: &mut dyn Iterator<Item = usize>| {
        let hidden = shown.as_ref().is_some_and(|shown| {
            mesh_owners
                .get(number)
                .is_some_and(|(group, choice)| shown.get(*group) != Some(choice))
        });
        if hidden {
            return None;
        }
        let texture = skin
            .as_ref()
            .and_then(|skin| skin.texture(material_index))
            .or_else(|| {
                model
                    .textures()
                    .get(material_index as usize)
                    .map(|info| info.name.as_str())
            })
            .unwrap_or_default();
        let indices: Vec<u32> = strip
            .filter(|index| *index < vertices.len())
            .map(|index| index as u32)
            .collect();
        (indices.len() >= 3).then(|| ModelMesh {
            material: resolve_material(filesystem, &directories, texture),
            indices,
        })
    };
    let meshes: Vec<ModelMesh> = model
        .meshes()
        .enumerate()
        .filter_map(|(number, mesh)| {
            mesh_of(
                number,
                mesh.material_index(),
                &mut mesh.vertex_strip_indices().flatten(),
            )
        })
        .collect();
    let lods: Vec<ModelLod> = lower_lods
        .into_iter()
        .map(|(switch_point, strips)| ModelLod {
            switch_point,
            meshes: strips
                .into_iter()
                .filter_map(|(number, material, indices)| mesh_of(number, material, &mut indices.into_iter()))
                .collect(),
        })
        .filter(|lod| !lod.meshes.is_empty())
        .collect();

    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for vertex in &vertices {
        for axis in 0..3 {
            min[axis] = min[axis].min(vertex.position[axis]);
            max[axis] = max[axis].max(vertex.position[axis]);
        }
    }
    if vertices.is_empty() {
        return Err(format!("{base}.mdl has no visible mesh, so there is nothing to show"));
    }
    let (hull_min, hull_max) = (
        [hull_min.x, hull_min.y, hull_min.z],
        [hull_max.x, hull_max.y, hull_max.z],
    );
    if (0..3).all(|axis| hull_max[axis] > hull_min[axis]) {
        (min, max) = (hull_min, hull_max);
    }
    details.vertices = vertices.len();
    Ok((
        Model {
            vertices,
            meshes,
            lods,
            min,
            max,
            rays: RayCache::default(),
        },
        details,
    ))
}

/// The triangles of every level of detail below the highest, read from the `.vtx` the way
/// the parser reads the highest one: for each level, its switch point and, for each of
/// its meshes, the mesh's number across the whole model, its material index and its
/// triangle list as indices into the model's vertices. A shadow level (switch point
/// below zero) is left out, as the game does not draw it.
///
/// Every level indexes the same vertices: the `.vvd`'s vertices for the highest level
/// are all of them, and a lower level's strips name vertices of their mesh as the
/// highest level's do.
#[allow(clippy::type_complexity)]
fn lower_lod_strips(mdl: &Mdl, vtx: &Vtx) -> Vec<(f32, Vec<(usize, i32, Vec<usize>)>)> {
    let levels = vtx
        .body_parts
        .iter()
        .flat_map(|part| part.models.iter())
        .map(|model| model.lods.len())
        .max()
        .unwrap_or(0);
    (1..levels)
        .filter_map(|level| {
            let mut switch_point = None;
            let mut meshes = Vec::new();
            let mut number = 0;
            let parts = mdl.body_parts.iter().zip(&vtx.body_parts);
            for (mdl_part, vtx_part) in parts {
                for (mdl_model, vtx_model) in mdl_part.models.iter().zip(&vtx_part.models) {
                    // A sub-model with fewer levels draws its lowest one from there on.
                    let lod = vtx_model.lods.get(level).or_else(|| vtx_model.lods.last());
                    if let Some(lod) = vtx_model.lods.get(level) {
                        switch_point =
                            Some(switch_point.map_or(lod.switch_point, |point: f32| point.max(lod.switch_point)));
                    }
                    let model_offset = mdl_model.vertex_offset as usize;
                    for (index, mdl_mesh) in mdl_model.meshes.iter().enumerate() {
                        let strip = lod.and_then(|lod| lod.meshes.get(index)).map(|vtx_mesh| {
                            let offset = mdl_mesh.vertex_offset as usize + model_offset;
                            vtx_mesh
                                .strip_groups
                                .iter()
                                .flat_map(|group| {
                                    group.strips.iter().flat_map(move |strip| {
                                        strip.indices().filter_map(move |index| {
                                            let vertex = group.vertices.get(*group.indices.get(index)? as usize)?;
                                            Some(vertex.original_mesh_vertex_id as usize + offset)
                                        })
                                    })
                                })
                                .collect::<Vec<usize>>()
                        });
                        meshes.push((number, mdl_mesh.material, strip.unwrap_or_default()));
                        number += 1;
                    }
                }
            }
            switch_point.filter(|point| *point >= 0.0).map(|point| (point, meshes))
        })
        .collect()
}

/// The `prop_data` section of a model's keyvalues, which lies at their top or inside
/// the block that wraps them. Text that cannot be read as keyvalues counts as having
/// the section when it names it.
fn prop_data(key_values: &str) -> Option<PropData> {
    let named = |block: &&Block| block.name.eq_ignore_ascii_case("prop_data");
    let Ok(items) = mallet_kv::parse(key_values) else {
        let text = key_values.to_ascii_lowercase();
        return text.contains("prop_data").then(|| PropData {
            base: None,
            allow_static: text.contains("allowstatic"),
        });
    };
    let top: Vec<&Block> = items
        .iter()
        .filter_map(|item| match item {
            Item::Block(block) => Some(block),
            Item::Pair(_) => None,
        })
        .collect();
    let section = top
        .iter()
        .copied()
        .find(|block| named(block))
        .or_else(|| top.iter().flat_map(|block| block.blocks()).find(named))?;
    let set = |key: &str| {
        section
            .get(key)
            .and_then(|value| value.trim().parse::<f32>().ok())
            .is_some_and(|value| value != 0.0)
    };
    Some(PropData {
        base: section
            .get("base")
            .map(|base| base.trim().to_owned())
            .filter(|base| !base.is_empty()),
        allow_static: set("allowstatic"),
    })
}

/// Reads a model's `.mdl`. The parser stops on animations kept in an `.ani` file, so a
/// model it cannot read whole is read again without its local animations, which the pose
/// is read from separately. The body parts are read by [`body_parts`].
fn parse_mdl(data: &[u8]) -> Result<Mdl, String> {
    let body_parts = body_parts(data).ok_or("the model file is damaged: it ends too early")?;
    let data = without_body_parts(data);
    let parsed = std::panic::catch_unwind(|| Mdl::read(&data));
    let mut mdl = match parsed {
        Ok(result) => result,
        Err(_) => Mdl::read(&pose::without_local_animations(&data)),
    }
    .map_err(|error| error.to_string())?;
    mdl.body_parts = body_parts;
    Ok(mdl)
}

/// Moves a vertex from the model's reference pose by the bones it is weighted to, as the
/// game skins it.
fn skin(pose: &[pose::Matrix], vertex: &vmdl::vvd::Vertex) -> ModelVertex {
    let weights: Vec<(usize, f32)> = vertex
        .bone_weights
        .weights()
        .filter(|weight| weight.weight > 0.0 && (weight.bone_id as usize) < pose.len())
        .map(|weight| (weight.bone_id as usize, weight.weight))
        .collect();
    let total: f32 = weights.iter().map(|(_, weight)| weight).sum();
    let stored_position = [vertex.position.x, vertex.position.y, vertex.position.z];
    let stored_normal = [vertex.normal.x, vertex.normal.y, vertex.normal.z];
    let (mut position, mut normal) = ([0.0_f32; 3], [0.0_f32; 3]);
    if total <= 0.0 {
        (position, normal) = (stored_position, stored_normal);
    }
    for (bone, weight) in &weights {
        let share = weight / total;
        let moved = pose::transform_point(&pose[*bone], stored_position);
        let turned = pose::transform_direction(&pose[*bone], stored_normal);
        for axis in 0..3 {
            position[axis] += moved[axis] * share;
            normal[axis] += turned[axis] * share;
        }
    }
    let length = normal.iter().map(|value| value * value).sum::<f32>().sqrt();
    if length > 0.0 {
        normal = normal.map(|value| value / length);
    }
    ModelVertex {
        position,
        normal,
        uv: vertex.texture_coordinates,
    }
}

/// Where the stored X, Y and Z axes of a model's vertices point in the model's own space.
///
/// A static prop stores its vertices as they are shown. Any other model stores them a
/// quarter turn about the up axis away, and the parser works the turn out from the root
/// bone and the idle animation. For some characters it reads another animation than the
/// idle one and ends up with a model on its head; a turn that does not keep up pointing
/// up is replaced by the quarter turn. Says whether the turn came from the model rather
/// than that replacement.
fn root_basis(model: &vmdl::Model) -> ([[f32; 3]; 3], bool) {
    let axis = |x: f32, y: f32, z: f32| {
        let turned = model.apply_root_transform(vmdl::Vector { x, y, z });
        [turned.x, turned.y, turned.z]
    };
    let basis = [axis(1.0, 0.0, 0.0), axis(0.0, 1.0, 0.0), axis(0.0, 0.0, 1.0)];
    let [across, along, up] = basis[2];
    if across.abs() < 0.01 && along.abs() < 0.01 && (up - 1.0).abs() < 0.01 {
        (basis, true)
    } else {
        ([[0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]], false)
    }
}

/// Where the idle animation puts the root bone, which the game draws the model from. Doors,
/// for one, stand about a unit off their bind pose this way. Only a position stored as it
/// is counts; one stored as compressed steps would need the bone's scale and base, which
/// the parser does not apply.
fn root_offset(model: &vmdl::Model) -> [f32; 3] {
    model
        .animations()
        .find_map(|description| description.animations.iter().find(|animation| animation.bone == 0))
        .filter(|animation| animation.flags.contains(vmdl::mdl::AnimationFlags::STUDIO_ANIM_RAWPOS))
        .map(|animation| animation.position(0))
        .filter(|position| [position.x, position.y, position.z].iter().all(|value| value.is_finite()))
        .map_or([0.0; 3], |position| [position.x, position.y, position.z])
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Turns a stored position or normal into the model's own space.
fn turn(basis: &[[f32; 3]; 3], vector: vmdl::Vector) -> [f32; 3] {
    [0, 1, 2].map(|axis| vector.x * basis[0][axis] + vector.y * basis[1][axis] + vector.z * basis[2][axis])
}

/// The first `directory/texture` that has a material file, or the first candidate when
/// none does, so the renderer shows its missing-texture pattern.
fn resolve_material(filesystem: &GameFs, directories: &[String], texture: &str) -> String {
    let texture = normalize(texture);
    let candidates: Vec<String> = if directories.is_empty() {
        vec![texture.clone()]
    } else {
        directories
            .iter()
            .map(|directory| {
                if directory.is_empty() {
                    texture.clone()
                } else {
                    format!("{directory}/{texture}")
                }
            })
            .collect()
    };
    candidates
        .iter()
        .find(|candidate| filesystem.exists(&format!("materials/{candidate}.vmt")))
        .cloned()
        .unwrap_or_else(|| candidates[0].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn details(static_prop: bool, prop_data: Option<PropData>) -> ModelDetails {
        ModelDetails {
            static_prop,
            prop_data,
            ..ModelDetails::default()
        }
    }

    #[test]
    fn prop_data_is_found_in_a_models_keyvalues() {
        let wrapped = "mdlkeyvalue\n{\n\tprop_data\n\t{\n\t\t\"base\" \"Wooden.Large\"\n\t}\n}\n";
        assert_eq!(
            prop_data(wrapped),
            Some(PropData {
                base: Some("Wooden.Large".to_owned()),
                allow_static: false,
            })
        );
        let bare = "\"Prop_Data\" { \"base\" \"Metal.Medium\" \"allowstatic\" \"1\" }";
        assert!(prop_data(bare).unwrap().allow_static);
        assert_eq!(prop_data("mdlkeyvalue { \"qc_path\" { \"value\" \"a.qc\" } }"), None);
        assert_eq!(prop_data(""), None);
        assert!(prop_data("prop_data { \"base\" \"unclosed").is_some());
    }

    #[test]
    fn prop_classes_follow_the_rules_of_the_compiler_and_the_game() {
        let physics = Some(PropData {
            base: Some("Wooden.Large".to_owned()),
            allow_static: false,
        });
        let either = Some(PropData {
            base: None,
            allow_static: true,
        });
        let plain = details(true, None);
        assert_eq!(plain.prop_class_problem("prop_static", false), None);
        assert_eq!(plain.prop_class_problem("prop_dynamic", false), None);
        assert!(plain.prop_class_problem("prop_physics", true).unwrap().contains("no prop data"));
        assert_eq!(plain.prop_class_problem("prop_physics_override", true), None);
        let neither = plain.prop_class_problem("prop_physics", false).unwrap();
        assert!(neither.contains("no collision model"), "{neither}");

        let bench = details(true, physics.clone());
        assert!(bench.prop_class_problem("prop_static", true).unwrap().contains("VBSP"));
        assert!(bench.prop_class_problem("PROP_DYNAMIC", true).unwrap().contains("prop_dynamic_override"));
        assert_eq!(bench.prop_class_problem("prop_dynamic_override", true), None);
        assert_eq!(bench.prop_class_problem("prop_physics", true), None);
        assert!(bench.prop_class_problem("prop_physics", false).unwrap().contains("collision"));
        assert!(bench.prop_class_problem("prop_physics_multiplayer", false).is_some());

        let allowed = details(true, either);
        assert_eq!(allowed.prop_class_problem("prop_static", true), None);
        assert_eq!(allowed.prop_class_problem("prop_dynamic", true), None);
        assert_eq!(allowed.prop_class_problem("prop_physics", true), None);

        let animated = details(false, None);
        assert!(animated.prop_class_problem("prop_static", true).unwrap().contains("$staticprop"));
        assert_eq!(animated.prop_class_problem("prop_dynamic", true), None);
        assert_eq!(animated.prop_class_problem("npc_citizen", false), None);
    }

    #[test]
    fn a_model_is_placed_as_the_first_class_that_takes_it() {
        let data = |allow_static: bool| {
            Some(PropData {
                base: Some("Wooden.Large".to_owned()),
                allow_static,
            })
        };
        let traits = |static_prop: bool, prop_data: Option<PropData>| PropTraits { static_prop, prop_data };
        assert_eq!(traits(true, None).default_class(true), "prop_static");
        assert_eq!(traits(true, data(false)).default_class(true), "prop_physics");
        assert_eq!(traits(true, data(false)).default_class(false), "prop_dynamic_override");
        assert_eq!(traits(true, data(true)).default_class(true), "prop_static");
        assert_eq!(traits(false, data(true)).default_class(true), "prop_physics");
        assert_eq!(traits(false, None).default_class(true), "prop_dynamic");
        assert!(traits(true, None).works_as("prop_static", false));
        assert!(!traits(true, data(false)).works_as("prop_static", true));
    }

    #[test]
    fn a_prop_that_loses_its_model_gets_a_class_that_does_the_same() {
        let data = Some(PropData {
            base: Some("Metal.Medium".to_owned()),
            allow_static: false,
        });
        let drum = PropTraits {
            static_prop: true,
            prop_data: data,
        };
        let lamp = PropTraits {
            static_prop: true,
            prop_data: None,
        };
        let citizen = PropTraits::default();
        let (dynamic, physics) = (Some("prop_dynamic_override"), Some("prop_physics_override"));
        assert_eq!(drum.replacement_class("prop_static", true), dynamic);
        assert_eq!(drum.replacement_class("Prop_Dynamic", true), dynamic);
        assert_eq!(drum.replacement_class("prop_physics", true), None, "it keeps the model");
        assert_eq!(drum.replacement_class("prop_physics", false), None, "nothing stands in");
        assert_eq!(drum.replacement_class("prop_dynamic_ornament", true), None);
        assert_eq!(citizen.replacement_class("prop_static", true), Some("prop_dynamic"));
        assert_eq!(lamp.replacement_class("prop_static", false), None);
        assert_eq!(lamp.replacement_class("prop_physics", true), physics);
        assert_eq!(lamp.replacement_class("prop_physics", false), None);
        assert_eq!(lamp.replacement_class("prop_ragdoll", false), None);
    }

    /// The start of a `.mdl` file with these flags, followed by its keyvalues.
    fn model_file(flags: u32, key_values: &str) -> Vec<u8> {
        let mut file = vec![0_u8; TRAITS_HEADER_BYTES];
        file[..4].copy_from_slice(MODEL_MAGIC);
        file[FLAGS_OFFSET..FLAGS_OFFSET + 4].copy_from_slice(&flags.to_le_bytes());
        if !key_values.is_empty() {
            let start = (TRAITS_HEADER_BYTES as i32 + 16).to_le_bytes();
            let length = (key_values.len() as i32 + 1).to_le_bytes();
            file[KEY_VALUES_OFFSET..KEY_VALUES_OFFSET + 4].copy_from_slice(&start);
            file[KEY_VALUES_OFFSET + 4..KEY_VALUES_OFFSET + 8].copy_from_slice(&length);
            file.extend([0xAA; 16]);
            file.extend(key_values.as_bytes());
            file.push(0);
            file.extend(b"what follows the keyvalues");
        }
        file
    }

    #[test]
    fn prop_traits_are_read_from_the_start_of_a_model_file() {
        let dir = std::env::temp_dir().join(format!("mallet-prop-traits-{}", std::process::id()));
        let models = dir.join("models").join("test");
        std::fs::create_dir_all(&models).unwrap();
        let gameinfo = "\"GameInfo\"\n{\n\tFileSystem\n\t{\n\t\tSearchPaths\n\t\t{\n\t\t\tgame \"|gameinfo_path|.\"\n\t\t}\n\t}\n}\n";
        std::fs::write(dir.join("gameinfo.txt"), gameinfo).unwrap();
        let bench = "mdlkeyvalue\n{\n\tprop_data\n\t{\n\t\t\"base\" \"Wooden.Large\"\n\t}\n}\n";
        std::fs::write(models.join("bench.mdl"), model_file(STATIC_PROP_FLAG | 0x4000, bench)).unwrap();
        std::fs::write(models.join("lamp.mdl"), model_file(STATIC_PROP_FLAG, "")).unwrap();
        std::fs::write(models.join("citizen.mdl"), model_file(0x4000, "mdlkeyvalue { }")).unwrap();
        std::fs::write(models.join("short.mdl"), &model_file(STATIC_PROP_FLAG, "")[..200]).unwrap();
        std::fs::write(models.join("other.mdl"), vec![b'x'; TRAITS_HEADER_BYTES]).unwrap();
        let filesystem = GameFs::from_gameinfo(&dir).unwrap();
        let read = |name: &str| prop_traits(&filesystem, &format!("Models\\Test\\{name}.mdl"));

        let bench = read("bench").unwrap();
        assert!(bench.static_prop);
        assert_eq!(bench.prop_data.unwrap().base.as_deref(), Some("Wooden.Large"));
        assert_eq!(
            read("lamp"),
            Some(PropTraits {
                static_prop: true,
                prop_data: None,
            })
        );
        assert_eq!(read("citizen"), Some(PropTraits::default()));
        assert_eq!(read("short"), None, "a file cut short is not read");
        assert_eq!(read("other"), None, "a file that is not a model is not read");
        assert_eq!(read("missing"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The body parts of an `.mdl`: a door with one choice, and a handle group of these
    /// choices, each by name with the material and first vertex of its only mesh, or
    /// `None` for a blank one.
    fn door_file(handles: &[(&[u8], Option<(i32, i32)>)]) -> Vec<u8> {
        let put = |file: &mut Vec<u8>, at: usize, value: usize| {
            file[at..at + 4].copy_from_slice(&(value as i32).to_le_bytes());
        };
        let parts = 400;
        let door = parts + 2 * BODY_PART_SIZE;
        let first_handle = door + SUBMODEL_SIZE;
        let meshes = first_handle + handles.len() * SUBMODEL_SIZE;
        let mut file = vec![0_u8; meshes + (handles.len() + 1) * MESH_SIZE];
        put(&mut file, BODY_PARTS_OFFSET, 2);
        put(&mut file, BODY_PARTS_OFFSET + 4, parts);
        put(&mut file, parts + 4, 1);
        put(&mut file, parts + 12, door - parts);
        let handle_part = parts + BODY_PART_SIZE;
        put(&mut file, handle_part + 4, handles.len());
        put(&mut file, handle_part + 12, first_handle - handle_part);
        let door_model: (&[u8], Option<(i32, i32)>) = (b"door", Some((0, 0)));
        for (index, (name, mesh)) in std::iter::once(&door_model).chain(handles).enumerate() {
            let model = door + index * SUBMODEL_SIZE;
            file[model..model + name.len()].copy_from_slice(name);
            put(&mut file, model + 84, index * 100 * VERTEX_SIZE as usize);
            if let Some((material, vertex)) = mesh {
                let at = meshes + index * MESH_SIZE;
                put(&mut file, model + 72, 1);
                put(&mut file, model + 76, at - model);
                put(&mut file, at, *material as usize);
                put(&mut file, at + 12, *vertex as usize);
            }
        }
        file
    }

    #[test]
    fn choices_after_a_blank_one_keep_their_names_and_meshes() {
        let long = [b'a'; NAME_SIZE];
        let file = door_file(&[(b"", None), (b"lever.smd", Some((3, 7))), (&long, Some((4, 9)))]);
        let parts = body_parts(&file).unwrap();
        let read: Vec<Vec<(String, i32, Vec<(i32, i32)>)>> = parts
            .iter()
            .map(|part| {
                part.models
                    .iter()
                    .map(|model| {
                        let meshes = model.meshes.iter().map(|mesh| (mesh.material, mesh.vertex_offset));
                        (model.name.as_str().to_owned(), model.vertex_offset, meshes.collect())
                    })
                    .collect()
            })
            .collect();
        let expected = vec![
            vec![("door".to_owned(), 0, vec![(0, 0)])],
            vec![
                (String::new(), 100, vec![]),
                ("lever.smd".to_owned(), 200, vec![(3, 7)]),
                ("a".repeat(NAME_SIZE - 1), 300, vec![(4, 9)]),
            ],
        ];
        assert_eq!(read, expected);
        assert!(body_parts(&file[..file.len() - 1]).is_none(), "a file cut short");
    }

    #[test]
    fn door_hardware_picks_the_second_body_group() {
        let shown = |body: Option<u32>, hardware: Option<u32>| {
            let variant = ModelVariant {
                body,
                hardware,
                ..ModelVariant::default()
            };
            shown_choices(&[2, 4, 3], &variant)
        };
        assert_eq!(shown(Some(0), Some(2)), Some(vec![0, 2, 0]));
        assert_eq!(shown(Some(11), None), Some(vec![1, 1, 1]));
        assert_eq!(shown(Some(11), Some(0)), Some(vec![1, 0, 1]));
        assert_eq!(shown(Some(11), Some(9)), Some(vec![1, 1, 1]), "a choice the group lacks");
        assert_eq!(shown(None, Some(2)), None);
        let one_group = ModelVariant {
            body: Some(0),
            hardware: Some(1),
            ..ModelVariant::default()
        };
        assert_eq!(shown_choices(&[2], &one_group), Some(vec![0]));
    }

    #[test]
    fn a_real_door_shows_the_handle_its_hardware_picks() {
        let Some(dir) = std::env::var_os("MALLET_GAME_DIR") else {
            return;
        };
        let filesystem = GameFs::with_mounts(std::path::Path::new(&dir), &|_| false).unwrap();
        let triangles = |body: u32, hardware: Option<u32>| {
            let variant = ModelVariant {
                body: Some(body),
                hardware,
                ..ModelVariant::default()
            };
            let (model, details) =
                load_model_variant(&filesystem, "models/props_c17/door01_left.mdl", variant).unwrap();
            assert_eq!(details.body_groups[1].choices[1], "door01_left_handle01_reference.smd");
            model.triangle_count()
        };
        assert!(triangles(1, None) > triangles(0, None));
        assert_eq!(triangles(0, Some(1)), triangles(1, None));
        assert_eq!(triangles(1, Some(0)), triangles(0, None));
    }

    /// Six times the volume inside a model's triangles, which is positive when they run
    /// counter-clockwise seen from outside.
    fn wound_volume(model: &Model, meshes: &[ModelMesh]) -> f64 {
        let at = |index: u32| DVec3::from_array(model.vertices[index as usize].position.map(f64::from));
        meshes
            .iter()
            .flat_map(|mesh| mesh.indices.as_chunks::<3>().0)
            .map(|&[a, b, c]| at(a).dot(at(b).cross(at(c))))
            .sum()
    }

    #[test]
    fn closed_models_are_wound_to_show_their_outside() {
        let Some(dir) = std::env::var_os("MALLET_GAME_DIR") else {
            return;
        };
        let filesystem = GameFs::with_mounts(std::path::Path::new(&dir), &|_| false).unwrap();
        for path in [
            "models/props_c17/oildrum001.mdl",
            "models/props_junk/wood_crate001a.mdl",
            "models/props_junk/watermelon01.mdl",
            "models/props_c17/door01_left.mdl",
            "models/humans/group01/male_07.mdl",
        ] {
            let model = load_model(&filesystem, path).unwrap();
            assert!(wound_volume(&model, &model.meshes) > 0.0, "{path}");
            for (level, lod) in model.lods.iter().enumerate() {
                assert!(wound_volume(&model, &lod.meshes) > 0.0, "{path}, level of detail {}", level + 1);
            }
        }
        let drum = load_model(&filesystem, "models/props_c17/oildrum001.mdl").unwrap();
        let center = DVec3::new(0.0, 0.0, 22.0);
        let one_sided = |_: &str| false;
        assert!(drum.ray_hit(center, DVec3::X, 100.0, one_sided).is_none(), "seen from inside");
        assert!(drum.ray_hit(center - DVec3::X * 50.0, DVec3::X, 50.0, one_sided).is_some());
        assert!(drum.ray_hit(center, DVec3::X, 100.0, |_| true).is_some());
    }

    #[test]
    fn the_quick_read_agrees_with_loading_the_whole_model() {
        let Some(dir) = std::env::var_os("MALLET_GAME_DIR") else {
            return;
        };
        let filesystem = GameFs::with_mounts(std::path::Path::new(&dir), &|_| false).unwrap();
        for model in [
            "models/props_c17/oildrum001.mdl",
            "models/props_c17/bench01a.mdl",
            "models/props_c17/lamppost03a_on.mdl",
            "models/props_c17/lamppost03a_off_dynamic.mdl",
            "models/humans/group01/male_07.mdl",
        ] {
            let (_, details) = load_model_variant(&filesystem, model, ModelVariant::default()).unwrap();
            assert_eq!(prop_traits(&filesystem, model), Some(details.prop_traits()), "{model}");
        }
        let bench = prop_traits(&filesystem, "models/props_c17/bench01a.mdl").unwrap();
        assert_eq!(bench.default_class(true), "prop_physics");
    }
}
