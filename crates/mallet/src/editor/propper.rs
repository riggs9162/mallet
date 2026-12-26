//! Propper: turning the selected brushes, displacements and props into compiled models.
//!
//! Each group or brush entity of the selection, and each object in neither, becomes one
//! model. Build writes what the model compiler reads: a QC file, a reference mesh and a
//! collision mesh as SMD files, and model versions of the brush materials. Compile runs
//! StudioMDL on them, then puts a prop where the geometry was and keeps the geometry in
//! the hidden `Propper` VisGroup.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use glam::{DMat4, DVec2, DVec3};
use mallet_content::vtf::{self, WriteFormat};
use mallet_content::{
    load_collision, plain_io_error, Material, MaterialLoader, Model, ModelVariant, Surface, TextureTransform,
};
use mallet_kv::{Block, Item};
use mallet_vmf::geometry::{solid_faces, Bounds};
use mallet_vmf::hull::{convex_hull, convex_parts};
use mallet_vmf::transform::angles_matrix;
use mallet_vmf::{format_vec3, parse_vec3, Entity, Solid, Vmf};
use serde::{Deserialize, Serialize};

use super::{Editor, MoveOptions, SelectMode};

mod ao;
mod atlas;
use crate::config::ToolKind;
use crate::gltf_export::{
    add_face, add_model, decals_on, drawn_geometry, lifted, material_name, textured, Primitive, Space, DECAL_LIFT,
};
use crate::scene::{entity_transform, model_key, Owner, SceneFace, WireMesh};
use crate::view2d::Axis2D;

/// The VisGroup the geometry a model was made from is kept in.
pub const PROPPER_VISGROUP: &str = "Propper";

/// The name every triangle of a collision mesh carries in place of a material.
const PHYSICS_MATERIAL: &str = "propper_physics";

/// How far, in units, the hulls of a displacement's collision may stray from its surface
/// before a piece is split further.
const DISPLACEMENT_TOLERANCE: f64 = 4.0;

/// Textures beside `$basetexture` with a transform of their own: its key, then the key
/// that names the texture.
const SIDE_TRANSFORMS: [(&str, &str); 2] = [("$bumptransform", "$bumpmap"), ("$envmapmasktransform", "$envmapmask")];

/// How deep, in units, a flat piece of a displacement's collision is made.
const DISPLACEMENT_THICKNESS: f64 = 2.0;

/// The most convex pieces one displacement's collision is split into.
const MAX_DISPLACEMENT_PIECES: usize = 48;

/// Keys of the shaders that blend two or four textures on displacements, which a model's
/// shader has no use for.
const BLEND_KEYS: [&str; 16] = [
    "$basetexture2",
    "$basetexture3",
    "$basetexture4",
    "$basetexturetransform2",
    "$surfaceprop2",
    "$surfaceprop3",
    "$surfaceprop4",
    "$blendmodulatetexture",
    "$detail2",
    "$envmapmask2",
    "$lumblendfactor2",
    "$lumblendfactor3",
    "$lumblendfactor4",
    "$detailblendfactor2",
    "$detailblendfactor3",
    "$detailblendfactor4",
];

/// The most vertices one mesh file of a model holds; the compiler takes no more than
/// 65,536 a mesh, so a larger model is split over several.
const MAX_MESH_VERTICES: usize = 60_000;

/// The longest side, in pixels, of a decal's texture written out for a model.
const MAX_DECAL_SIDE: u32 = 1024;

/// The most triangles a model has after subdividing; past it the edges are left longer.
const MAX_SUBDIVIDED: usize = 200_000;

/// The most levels of detail a combined model keeps.
const MAX_LODS: usize = 6;

/// How far apart, in units, the props of one model can be before their shared collision
/// is worth a warning.
const SPREAD_OUT: f64 = 2048.0;

/// How close, in units, two vertices are to share a smoothed normal.
const SMOOTH_GRID: f32 = 0.05;

/// Where a model's origin sits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PropperOrigin {
    /// A single entity's own origin, or the middle of the geometry's box, as in Hammer++.
    #[default]
    Auto,
    /// The middle of the box around the geometry.
    Center,
    /// The middle of the bottom of the box, so the model stands on the ground.
    Base,
    /// The map's origin.
    Map,
    /// A point of the user's choosing, picked in a view or typed in.
    Picked,
}

impl PropperOrigin {
    pub const ALL: [Self; 5] = [Self::Auto, Self::Center, Self::Base, Self::Map, Self::Picked];

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "center" | "centre" => Ok(Self::Center),
            "base" | "bottom" => Ok(Self::Base),
            "map" => Ok(Self::Map),
            "point" | "picked" => Ok(Self::Picked),
            other => Err(format!("unknown origin \"{other}\"; use auto, center, base, map or point")),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Entity origin or center",
            Self::Center => "Center",
            Self::Base => "Bottom center",
            Self::Map => "Map origin",
            Self::Picked => "Picked point",
        }
    }
}

/// What Propper builds, with Hammer++'s names for the settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PropperOptions {
    /// Model Path + Name, under the game's `models` folder; `$vmf` stands for the map's
    /// name.
    pub model: String,
    /// Add `_0`, `_1` and so on when a model of that name exists already.
    pub suffix_existing: bool,
    /// Source file directory, in the game folder unless it is a full path.
    pub source_dir: String,
    /// Material path, under the game's `materials` folder.
    pub material_dir: String,
    /// Entity name as physics mesh: a targetname, `$self` for the geometry itself, or
    /// blank for no collision.
    pub physics: String,
    /// The class of the entity that takes the geometry's place.
    pub classname: String,
    /// `$surfaceprop`; blank picks the material covering the most area, or the most
    /// common model's.
    pub surfaceprop: String,
    pub scale: [f64; 3],
    /// `$mass`; blank lets the compiler work it out.
    pub mass: String,
    /// Brush normals closer than this many degrees are smoothed together; 0 leaves faces
    /// flat.
    pub smoothing: f64,
    pub relocate_materials: bool,
    pub rename_shaders: bool,
    pub remove_bump: bool,
    pub concave: bool,
    pub remove_bad_faces: bool,
    pub skip_nodraw: bool,
    pub create_entity: bool,
    pub move_to_visgroup: bool,
    pub cast_texture_shadows: bool,
    pub origin: PropperOrigin,
    /// The point the origin is at when it is a picked one, in the map.
    pub origin_point: [f64; 3],
    /// Give displacements collision of their own, in a few convex pieces each.
    pub displacement_collision: bool,
    /// Keep the levels of detail of the props that go into a model.
    pub keep_lods: bool,
    /// The model's extra skins, after the one it is built with.
    pub skins: Vec<PropperSkin>,
    /// Generate atlas: bake the model's materials into one texture with texture
    /// coordinates of its own, which lets VRAD light a static prop with a lightmap.
    pub atlas: bool,
    pub atlas_width: u32,
    pub atlas_height: u32,
    pub atlas_format: AtlasFormat,
    /// Pixels left between the pieces of the atlas.
    pub atlas_padding: u32,
    /// Blend between the texels of the materials as the atlas is painted from them.
    pub atlas_bilinear: bool,
    /// Lay the pieces out as their materials' textures are, joined where the texture
    /// runs on, rather than at an even texel size.
    pub atlas_old_algorithm: bool,
    /// Bake AO: darken the atlas where the model shuts out the sky around itself.
    pub ao: bool,
    /// Rays cast from each texel of the atlas.
    pub ao_samples: u32,
    /// How far, in units, the model shades itself.
    pub ao_radius: f64,
    /// Texels the shading is carried past the edges of the atlas's pieces.
    pub ao_margin: u32,
    /// How much of the shading shows, from 0 to 1.
    pub ao_opacity: f64,
    /// Save the shading as a texture of its own as well, beside the atlas.
    pub ao_texture: bool,
    /// The prop data a physics prop is based on, such as `Wooden.Medium`; blank picks one
    /// by the surface property.
    pub prop_data: String,
    /// Bake the overlays and decals that lie on the model's brushes into it, selected or
    /// not.
    pub bake_decals: bool,
    /// Split the model's triangles until no edge is longer than `subdivide_size`, so large
    /// faces get enough vertices for per-vertex lighting and small ones stay as they are.
    pub subdivide: bool,
    /// The longest edge, in units, a triangle keeps when subdividing.
    pub subdivide_size: f64,
}

/// The pixel format of an atlas texture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AtlasFormat {
    #[default]
    Dxt1,
    Dxt5,
    Rgb888,
    Rgba8888,
}

impl AtlasFormat {
    pub const ALL: [Self; 4] = [Self::Dxt1, Self::Dxt5, Self::Rgb888, Self::Rgba8888];

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "dxt1" => Ok(Self::Dxt1),
            "dxt5" => Ok(Self::Dxt5),
            "rgb888" => Ok(Self::Rgb888),
            "rgba8888" => Ok(Self::Rgba8888),
            other => Err(format!("unknown atlas format \"{other}\"; use dxt1, dxt5, rgb888 or rgba8888")),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dxt1 => "DXT1",
            Self::Dxt5 => "DXT5",
            Self::Rgb888 => "RGB888",
            Self::Rgba8888 => "RGBA8888",
        }
    }

    fn write_format(self) -> WriteFormat {
        match self {
            Self::Dxt1 => WriteFormat::Dxt1,
            Self::Dxt5 => WriteFormat::Dxt5,
            Self::Rgb888 => WriteFormat::Rgb888,
            Self::Rgba8888 => WriteFormat::Rgba8888,
        }
    }
}

/// One extra skin of a model: the materials it shows in place of others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PropperSkin {
    pub swaps: Vec<PropperSwap>,
}

/// A material a skin shows in place of one the model is built with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PropperSwap {
    pub from: String,
    pub to: String,
}

impl Default for PropperOptions {
    fn default() -> Self {
        Self {
            model: "propper/$vmf".to_owned(),
            suffix_existing: true,
            source_dir: "modelsrc/propper/$vmf".to_owned(),
            material_dir: "models/propper/$vmf".to_owned(),
            physics: "$self".to_owned(),
            classname: "prop_static".to_owned(),
            surfaceprop: String::new(),
            scale: [1.0; 3],
            mass: String::new(),
            smoothing: 0.0,
            relocate_materials: true,
            rename_shaders: true,
            remove_bump: true,
            concave: true,
            remove_bad_faces: true,
            skip_nodraw: true,
            create_entity: true,
            move_to_visgroup: true,
            cast_texture_shadows: false,
            origin: PropperOrigin::Auto,
            origin_point: [0.0; 3],
            displacement_collision: false,
            keep_lods: true,
            skins: Vec::new(),
            atlas: false,
            atlas_width: 1024,
            atlas_height: 1024,
            atlas_format: AtlasFormat::Dxt1,
            atlas_padding: 4,
            atlas_bilinear: true,
            atlas_old_algorithm: false,
            ao: false,
            ao_samples: 64,
            ao_radius: 64.0,
            ao_margin: 2,
            ao_opacity: 0.8,
            ao_texture: false,
            prop_data: String::new(),
            bake_decals: true,
            subdivide: false,
            subdivide_size: 64.0,
        }
    }
}

/// One model Build wrote the source files of.
#[derive(Clone, Debug)]
pub struct BuiltModel {
    pub qc: PathBuf,
    /// The model's path as entities name it, such as `models/propper/chair.mdl`.
    pub model: String,
    /// Where the model's origin is in the map.
    pub origin: DVec3,
    /// The `angles` the entity placed with the model gets: a lone brush entity's own,
    /// which the model is built square to.
    pub angles: String,
    /// The objects the model was made from.
    pub owners: Vec<Owner>,
    pub triangles: usize,
    pub collision_pieces: usize,
    /// How many levels of detail the model has besides its full one.
    pub lods: usize,
    /// How many skins the model has.
    pub skins: usize,
}

/// What Build wrote, which Compile sends to the model compiler.
#[derive(Clone, Debug)]
pub struct PropperBuild {
    pub models: Vec<BuiltModel>,
    /// The folder holding the QC and SMD files.
    pub folder: PathBuf,
    /// What the user should know about the build, such as a material that was not found.
    pub notes: Vec<String>,
    options: PropperOptions,
    /// The tab of the map the models were built from.
    tab: u64,
}

/// An atlas texture still to be finished and written, which takes a while when ambient
/// occlusion is baked onto it.
struct PendingBake {
    /// The model's name, for the log.
    name: String,
    atlas: atlas::Atlas,
    texture: PathBuf,
    format: WriteFormat,
    occlusion: Option<atlas::AoSettings>,
    /// Where the shading is saved as a texture of its own, when it is.
    occlusion_texture: Option<PathBuf>,
}

impl PendingBake {
    /// Finishes the atlas and writes its texture. `progress` counts up to 1000 as
    /// ambient occlusion is baked, and setting `cancel` stops it.
    fn run(self, progress: &AtomicUsize, cancel: &AtomicBool) -> Result<(), String> {
        let (width, height) = (self.atlas.width, self.atlas.height);
        let baked = self.atlas.finish(self.occlusion, progress, cancel)?;
        let write = |path: &Path, pixels: &[u8], format: WriteFormat| {
            fs::write(path, vtf::encode(width, height, pixels, format))
                .map_err(|error| format!("could not write {}: {}", path.display(), plain_io_error(&error)))
        };
        write(&self.texture, &baked.rgba, self.format)?;
        match (&self.occlusion_texture, &baked.occlusion) {
            (Some(path), Some(pixels)) => write(path, pixels, WriteFormat::Dxt1),
            _ => Ok(()),
        }
    }
}

/// A running or finished run of the baking and the model compiler.
pub struct PropperJob {
    log: Arc<Mutex<Vec<String>>>,
    outcome: Arc<Mutex<Option<Result<(), String>>>>,
    /// How far the baking is, up to 1000.
    progress: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
    /// Whether ambient occlusion is being baked.
    baking: Arc<AtomicBool>,
    /// Whether the job compiles the models after baking, and so puts them in the map.
    compile: bool,
    /// Whether the job finishes atlas textures of the remembered build, which is then
    /// missing them if the job does not get through.
    owes_textures: bool,
}

impl PropperJob {
    /// How far the baking of ambient occlusion is, from 0 to 1, while it runs.
    pub fn progress(&self) -> Option<f32> {
        self.baking
            .load(Ordering::Relaxed)
            .then(|| self.progress.load(Ordering::Relaxed) as f32 / 1000.0)
    }

    /// Asks the job to stop; it ends as cancelled once it notices.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// What the compiler has printed so far.
    pub fn log(&self) -> Vec<String> {
        lock(&self.log).clone()
    }

    pub fn running(&self) -> bool {
        lock(&self.outcome).is_none()
    }
}

/// Propper's files and compiler run, between Build and Compile.
#[derive(Default)]
pub struct PropperState {
    pub build: Option<PropperBuild>,
    pub job: Option<PropperJob>,
    /// The compiler's output of the last run, kept after it finished.
    pub log: Vec<String>,
    /// The atlas textures of the build that are baked when the job runs.
    pending: Vec<PendingBake>,
    /// Whether the next clicks in the views place the picked origin.
    pub picking_origin: bool,
    /// The atlas last baked for a look at it, without building anything.
    pub preview: Arc<Mutex<Option<AtlasPicture>>>,
}

/// A baked atlas to look at.
#[derive(Clone)]
pub struct AtlasPicture {
    pub width: u32,
    pub height: u32,
    /// The pixels, row by row from the top.
    pub rgba: Vec<u8>,
    /// How many pieces the atlas holds, and how many texels a unit of the model gets.
    pub charts: usize,
    pub texels_per_unit: f64,
    /// The share of the atlas its pieces cover, from 0 to 1.
    pub filled: f64,
}

/// What a selection would become as models.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PropperPreview {
    /// One per group or brush entity, and one per object in neither.
    pub models: usize,
    pub props: usize,
    /// The draw calls the selected props take now: one per material of each prop.
    pub draw_calls: usize,
    /// The draw calls the models will take: one per material of each model.
    pub draw_calls_after: usize,
    /// Every material the selection shows, sorted.
    pub materials: Vec<String>,
}

/// The objects that become one model.
struct Unit {
    owners: Vec<Owner>,
}

/// A closed convex shape of a collision mesh, in the map's space.
struct Piece {
    points: Vec<DVec3>,
    triangles: Vec<[usize; 3]>,
}

impl Editor {
    /// Starts placing Propper's picked origin with clicks in the views: one in the 3D
    /// view puts it on the surface under the cursor and ends the picking, one in a 2D
    /// view moves it there along that view's two axes.
    pub fn start_origin_pick(&mut self) {
        self.stop_face_pick();
        self.propper.picking_origin = true;
        if self.config.propper.origin != PropperOrigin::Picked {
            self.config.propper.origin = PropperOrigin::Picked;
            if !self.scene.selection_bounds().is_empty() {
                self.config.propper.origin_point = self.scene.selection_bounds().center().to_array();
            }
        }
        self.message = "Picking the model's origin: click a surface in the 3D view, or click in the 2D views; Escape stops".to_owned();
    }

    /// Stops placing the picked origin. Returns whether it was being placed.
    pub fn stop_origin_pick(&mut self) -> bool {
        let picking = std::mem::take(&mut self.propper.picking_origin);
        if picking {
            let [x, y, z] = self.config.propper.origin_point;
            self.message = format!("The model's origin is at {x} {y} {z}");
        }
        picking
    }

    /// A click along a ray from the 3D view in `slot` while placing the origin: the point
    /// where it lands, snapped to the grid, becomes the origin and the placing ends. It
    /// lands on whatever that view shows there, as [`Editor::landing_in`] finds it.
    pub fn origin_pick_click(&mut self, slot: usize, origin: DVec3, direction: DVec3) {
        let Some(landing) = self.landing_in(slot, origin, direction, |_| true) else {
            self.message = "Click on a surface to put the model's origin there".to_owned();
            return;
        };
        let step = self.snap_step();
        let snapped = (landing.point / step).round() * step + DVec3::ZERO;
        self.config.propper.origin_point = snapped.to_array();
        self.propper.picking_origin = false;
        self.message = format!("The model's origin is at {} {} {}", snapped.x, snapped.y, snapped.z);
    }

    /// A click or drag in a 2D view while placing the origin: it moves there, snapped to
    /// the grid, along the view's two axes, and keeps where it was along the third.
    pub fn origin_pick_2d(&mut self, axis: Axis2D, point: DVec2) {
        let [horizontal, vertical, _] = axis.axes();
        let step = self.snap_step();
        let snapped = (point / step).round() * step;
        self.config.propper.origin_point[horizontal] = snapped.x;
        self.config.propper.origin_point[vertical] = snapped.y;
    }

    /// What the selection would become, for the Propper window to show before building.
    pub fn propper_preview(&self) -> PropperPreview {
        let units = self.propper_units().unwrap_or_default();
        let unit_of: HashMap<Owner, usize> = units
            .iter()
            .enumerate()
            .flat_map(|(index, unit)| unit.owners.iter().map(move |owner| (*owner, index)))
            .collect();
        let mut materials: Vec<BTreeSet<String>> = vec![BTreeSet::new(); units.len()];
        let mut preview = PropperPreview {
            models: units.len(),
            ..PropperPreview::default()
        };
        for mesh in self.scene.meshes.iter().filter(|mesh| drawn_geometry(mesh)) {
            let unit = mesh
                .owner
                .and_then(|owner| unit_of.get(&owner))
                .or_else(|| unit_of.get(&Owner::Solid(mesh.solid?)));
            let Some(unit) = unit else { continue };
            match self.mesh_model(mesh) {
                Some((model, _)) => {
                    preview.props += 1;
                    preview.draw_calls += model.meshes.len();
                    materials[*unit].extend(model.meshes.iter().map(|mesh| material_name(&mesh.material)));
                }
                None => materials[*unit].extend(
                    mesh.faces
                        .iter()
                        .filter(|face| textured(face))
                        .map(|face| material_name(face.material.as_deref().unwrap_or_default())),
                ),
            }
        }
        preview.draw_calls_after = materials.iter().map(BTreeSet::len).sum();
        preview.materials = materials.into_iter().flatten().collect::<BTreeSet<_>>().into_iter().collect();
        preview
    }

    /// Writes the QC, SMD and material files of every model the selection makes, and
    /// remembers them for [`Editor::propper_compile`].
    pub fn propper_build(&mut self, options: &PropperOptions) -> Result<&PropperBuild, String> {
        let game_dir = self.game_dir().ok_or("choose a game folder first")?.to_path_buf();
        self.finish_selected_models();
        let units = self.propper_units()?;
        if units.is_empty() {
            return Err("select brushes, displacements or props first".to_owned());
        }
        let document = self.document.as_ref().ok_or("no map is open")?;
        let map_name = Path::new(&document.file_name())
            .file_stem()
            .map_or_else(|| "untitled".to_owned(), |stem| stem.to_string_lossy().into_owned());
        let expand = |text: &str| text.trim().replace("$vmf", &map_name).replace('\\', "/");
        let mut notes = Vec::new();
        let mut base = expand(&options.model);
        if base.to_ascii_lowercase().ends_with(".mdl") {
            base.truncate(base.len() - 4);
        }
        let base = base.trim_matches('/').to_owned();
        if base.is_empty() {
            return Err("give the model a path and name first".to_owned());
        }
        if base.contains(' ') {
            notes.push(
                "Spaces in the model name were written as underscores, which the model compiler needs.".to_owned(),
            );
        }
        let base = base.replace(' ', "_");
        let folder = in_folder(&game_dir, &expand(&options.source_dir));
        let material_dir = expand(&options.material_dir).trim_matches('/').to_ascii_lowercase();
        let writing = |error: std::io::Error| format!("could not write the model's files: {}", plain_io_error(&error));
        fs::create_dir_all(&folder).map_err(writing)?;
        let loader = self.materials.as_ref().ok_or("choose a game folder first")?.loader();
        let mut looks: HashMap<String, Material> = HashMap::new();
        let mut taken: BTreeSet<String> = BTreeSet::new();
        let mut models = Vec::new();
        let mut pending = Vec::new();
        let many = units.len() > 1;
        for (number, unit) in units.iter().enumerate() {
            let wanted = if many {
                format!("{base}_{}", number + 1)
            } else {
                base.clone()
            };
            let name = free_name(&game_dir, &wanted, options.suffix_existing, &mut taken);
            let file = name.rsplit('/').next().unwrap_or(&name).to_owned();
            let mut source = self.unit_source(unit, options, &loader, &mut looks)?;
            let mut atlas_material = None;
            if options.ao && !options.atlas {
                notes.push("Bake AO needs Generate atlas, so no ambient occlusion was baked.".to_owned());
            }
            if options.atlas {
                let mut atlas = self.propper_atlas(&unit.owners, options, source.space, &loader)?;
                let primitive = std::mem::take(&mut atlas.primitive);
                let short = format!("{file}_atlas");
                let material = format!("{material_dir}/{short}");
                let directory = game_dir.join("materials").join(&material_dir);
                fs::create_dir_all(&directory).map_err(writing)?;
                let format = options.atlas_format.write_format();
                let (translucent, cutout) = (atlas.translucent, atlas.cutout);
                let (width, height, charts, density) = (atlas.width, atlas.height, atlas.charts, atlas.texels_per_unit);
                let bake = PendingBake {
                    name: name.clone(),
                    atlas,
                    texture: directory.join(format!("{short}.vtf")),
                    format,
                    occlusion: options.ao.then(|| atlas::AoSettings {
                        samples: options.ao_samples.clamp(1, 4096),
                        radius: options.ao_radius.max(0.01) as f32,
                        margin: options.ao_margin.min(64),
                        opacity: options.ao_opacity.clamp(0.0, 1.0) as f32,
                    }),
                    occlusion_texture: (options.ao && options.ao_texture).then(|| directory.join(format!("{short}_ao.vtf"))),
                };
                if options.ao {
                    pending.push(bake);
                } else {
                    bake.run(&AtomicUsize::new(0), &AtomicBool::new(false))?;
                }
                let mut look = Block::new("VertexLitGeneric");
                look.push_pair("$basetexture", material.clone());
                look.push_pair("$surfaceprop", source.surfaceprop.clone());
                if format.has_alpha() && translucent {
                    look.push_pair("$translucent", "1");
                } else if format.has_alpha() && cutout {
                    look.push_pair("$alphatest", "1");
                }
                fs::write(directory.join(format!("{short}.vmt")), mallet_kv::write_block(&look)).map_err(writing)?;
                notes.push(format!(
                    "{name} shows one atlas of {width} by {height} with {charts} pieces, at {density:.2} texels a unit."
                ));
                if !source.lods.is_empty() || !options.skins.is_empty() {
                    notes.push(format!("{name} has an atlas, so it keeps no levels of detail and gets no skins."));
                }
                source.primitives = BTreeMap::from([(material.clone(), primitive)]);
                source.brush_materials.clear();
                source.lods.clear();
                atlas_material = Some((material, short));
            }
            if source.primitives.values().all(|primitive| primitive.indices.is_empty()) {
                notes.push(format!("{name} has nothing to draw and was left out."));
                continue;
            }
            let mut directories: Vec<String> = Vec::new();
            let mut names: BTreeMap<String, String> = BTreeMap::new();
            let used: BTreeSet<&String> = source
                .primitives
                .keys()
                .chain(source.lods.iter().flat_map(|(_, level)| level.keys()))
                .collect();
            for material in used {
                if let Some((_, short)) = atlas_material.as_ref().filter(|(atlas, _)| atlas == material) {
                    directories.push(material_dir.clone());
                    names.insert(material.clone(), short.clone());
                    continue;
                }
                let kind = (
                    source.brush_materials.contains(material),
                    source.decal_materials.contains(material),
                );
                let (directory, short) =
                    self.model_material(material, kind, options, &material_dir, &loader, &game_dir, &mut notes)?;
                if !directories.contains(&directory) {
                    directories.push(directory);
                }
                names.insert(material.clone(), short);
            }
            let mut families: Vec<Vec<String>> = Vec::new();
            let swapped: Vec<String> = names
                .keys()
                .filter(|_| atlas_material.is_none())
                .filter(|material| {
                    options
                        .skins
                        .iter()
                        .flat_map(|skin| &skin.swaps)
                        .any(|swap| material_name(&swap.from) == **material)
                })
                .cloned()
                .collect();
            if !swapped.is_empty() {
                families.push(swapped.iter().map(|material| names[material].clone()).collect());
                for skin in &options.skins {
                    let mut family = Vec::new();
                    for material in &swapped {
                        let swap = skin
                            .swaps
                            .iter()
                            .find(|swap| material_name(&swap.from) == *material)
                            .map(|swap| material_name(&swap.to))
                            .filter(|to| !to.is_empty());
                        let Some(to) = swap else {
                            family.push(names[material].clone());
                            continue;
                        };
                        let (directory, short) =
                            self.model_material(&to, (false, false), options, &material_dir, &loader, &game_dir, &mut notes)?;
                        if !directories.contains(&directory) {
                            directories.push(directory);
                        }
                        family.push(short);
                    }
                    families.push(family);
                }
            }
            for swap in options.skins.iter().flat_map(|skin| &skin.swaps) {
                let from = material_name(&swap.from);
                if atlas_material.is_none() && !from.is_empty() && !names.contains_key(&from) {
                    notes.push(format!("{name} does not use {from}, so no skin replaces it."));
                }
            }
            if options.subdivide {
                let before: usize = source.primitives.values().map(|primitive| primitive.indices.len() / 3).sum();
                let mut longest = options.subdivide_size.max(1.0) as f32;
                let split = loop {
                    let split: BTreeMap<String, Primitive> = source
                        .primitives
                        .iter()
                        .map(|(material, primitive)| (material.clone(), subdivided(primitive, longest)))
                        .collect();
                    let triangles: usize = split.values().map(|primitive| primitive.indices.len() / 3).sum();
                    if triangles <= MAX_SUBDIVIDED.max(before) {
                        break split;
                    }
                    longest *= 1.5;
                };
                let after: usize = split.values().map(|primitive| primitive.indices.len() / 3).sum();
                source.primitives = split;
                for (_, level) in &mut source.lods {
                    for primitive in level.values_mut() {
                        *primitive = subdivided(primitive, longest);
                    }
                }
                notes.push(format!(
                    "{name} was subdivided from {before} to {after} triangles, with no edge longer than {longest:.0} units."
                ));
            }
            let chunks = reference_smds(&source.primitives, &names);
            let references: Vec<String> = match chunks.len() {
                1 => vec![format!("{file}_ref.smd")],
                count => (1..=count).map(|chunk| format!("{file}_ref{chunk}.smd")).collect(),
            };
            for (reference, chunk) in references.iter().zip(&chunks) {
                fs::write(folder.join(reference), chunk).map_err(writing)?;
            }
            let mut levels: Vec<(f32, String)> = Vec::new();
            if chunks.len() > 1 {
                if !source.lods.is_empty() {
                    notes.push(format!(
                        "{name} is too large for one mesh, so it was split into {} and keeps no levels of detail.",
                        chunks.len()
                    ));
                }
            } else {
                for (level, (switch, primitives)) in source.lods.iter().enumerate() {
                    let mut meshes = reference_smds(primitives, &names);
                    if meshes.len() != 1 {
                        continue;
                    }
                    let lod = format!("{file}_lod{}.smd", level + 1);
                    fs::write(folder.join(&lod), meshes.remove(0)).map_err(writing)?;
                    levels.push((*switch, lod));
                }
            }
            let physics = format!("{file}_phys.smd");
            if !source.pieces.is_empty() {
                fs::write(folder.join(&physics), physics_smd(&source.pieces, source.space)).map_err(writing)?;
            }
            let mut qc = String::new();
            let _ = writeln!(qc, "$modelname \"{name}.mdl\"");
            let physics_prop = options.classname.trim().to_ascii_lowercase().starts_with("prop_physics");
            if !physics_prop {
                let _ = writeln!(qc, "$staticprop");
            }
            for (chunk, reference) in references.iter().enumerate() {
                let body = if references.len() == 1 { "Body".to_owned() } else { format!("Body{}", chunk + 1) };
                let _ = writeln!(qc, "$body \"{body}\" \"{reference}\"");
            }
            for (switch, lod) in &levels {
                let _ = writeln!(qc, "$lod {switch}\n{{\n\treplacemodel \"{}\" \"{lod}\"\n}}", references[0]);
            }
            let _ = writeln!(qc, "$surfaceprop \"{}\"", source.surfaceprop);
            for directory in &directories {
                let _ = writeln!(qc, "$cdmaterials \"{directory}\"");
            }
            if families.len() > 1 {
                let _ = writeln!(qc, "$texturegroup \"skinfamilies\"\n{{");
                for family in &families {
                    let row: Vec<String> = family.iter().map(|material| format!("\"{material}\"")).collect();
                    let _ = writeln!(qc, "\t{{ {} }}", row.join(" "));
                }
                let _ = writeln!(qc, "}}");
            }
            if options.cast_texture_shadows {
                let _ = writeln!(qc, "$casttextureshadows");
            }
            if let Some(illum) = source.illum {
                let _ = writeln!(qc, "$illumposition {:.3} {:.3} {:.3}", illum.x, illum.y, illum.z);
            }
            let _ = writeln!(qc, "$sequence \"idle\" \"{}\"", references[0]);
            if physics_prop {
                let base = match options.prop_data.trim() {
                    "" => prop_data_base(&source.surfaceprop),
                    chosen => chosen,
                };
                let _ = writeln!(qc, "$keyvalues\n{{\n\t\"prop_data\"\n\t{{\n\t\t\"base\" \"{base}\"\n\t}}\n}}");
            }
            if !source.pieces.is_empty() {
                let _ = writeln!(qc, "$collisionmodel \"{physics}\"\n{{");
                if options.concave {
                    let _ = writeln!(qc, "\t$concave");
                    let _ = writeln!(qc, "\t$maxconvexpieces {}", source.pieces.len().max(1));
                }
                match options.mass.trim().parse::<f64>() {
                    Ok(mass) if mass > 0.0 => {
                        let _ = writeln!(qc, "\t$mass {mass}");
                    }
                    _ => {
                        let _ = writeln!(qc, "\t$automass");
                    }
                }
                if options.remove_bad_faces {
                    let _ = writeln!(qc, "\t$remove2d");
                }
                let _ = writeln!(qc, "}}");
            }
            let qc_path = folder.join(format!("{file}.qc"));
            fs::write(&qc_path, qc).map_err(writing)?;
            notes.extend(combine_notes(&name, &source, &loader));
            models.push(BuiltModel {
                qc: qc_path,
                model: format!("models/{name}.mdl"),
                origin: source.origin,
                angles: source.angles.clone(),
                owners: unit.owners.clone(),
                triangles: source
                    .primitives
                    .values()
                    .map(|primitive| primitive.indices.len() / 3)
                    .sum(),
                collision_pieces: source.pieces.len(),
                lods: levels.len(),
                skins: families.len().max(1),
            });
        }
        if options.bake_decals {
            let owners: Vec<Owner> = units.iter().flat_map(|unit| unit.owners.iter().copied()).collect();
            let targets: Vec<&SceneFace> = self
                .owned_meshes(&owners)
                .flat_map(|mesh| &mesh.faces)
                .filter(|face| textured(face))
                .collect();
            let whole = decals_on(&self.scene.meshes, &targets).whole;
            if let Some(first) = models.first_mut() {
                first.owners.extend(whole);
            }
        }
        if models.is_empty() {
            return Err("the selection has nothing a model could draw".to_owned());
        }
        let noun = if models.len() == 1 { "model" } else { "models" };
        self.message = format!("Built the files of {} {noun} in {}", models.len(), folder.display());
        self.propper.pending = pending;
        Ok(self.propper.build.insert(PropperBuild {
            models,
            folder,
            notes,
            options: options.clone(),
            tab: self.tab_ids[self.active_tab],
        }))
    }

    /// Starts the model compiler on what [`Editor::propper_build`] wrote, after baking the
    /// ambient occlusion it left for later. The window follows it with
    /// [`Editor::propper_poll`].
    pub fn propper_compile(&mut self) -> Result<(), String> {
        self.propper_start(true)
    }

    /// Bakes the ambient occlusion [`Editor::propper_build`] left for later without
    /// compiling, as Build Only does. Does nothing when the build left none.
    pub fn propper_bake(&mut self) -> Result<(), String> {
        if self.propper.pending.is_empty() {
            return Ok(());
        }
        self.propper_start(false)
    }

    /// Bakes the atlas the selection's first model would get, ambient occlusion included
    /// when it is on, into [`PropperState::preview`] for the window to show. Writes no
    /// files. The window follows the baking with [`Editor::propper_poll`].
    pub fn propper_preview_atlas(&mut self, options: &PropperOptions) -> Result<(), String> {
        if self.propper.job.as_ref().is_some_and(PropperJob::running) {
            return Err("Propper is still working".to_owned());
        }
        self.finish_selected_models();
        let units = self.propper_units()?;
        let unit = units.first().ok_or("select brushes, displacements or props first")?;
        let loader = self.materials.as_ref().ok_or("choose a game folder first")?.loader();
        let source = self.unit_source(unit, options, &loader, &mut HashMap::new())?;
        let atlas = self.propper_atlas(&unit.owners, options, source.space, &loader)?;
        let settings = options.ao.then(|| atlas::AoSettings {
            samples: options.ao_samples.clamp(1, 4096),
            radius: options.ao_radius.max(0.01) as f32,
            margin: options.ao_margin.min(64),
            opacity: options.ao_opacity.clamp(0.0, 1.0) as f32,
        });
        let log = Arc::new(Mutex::new(Vec::new()));
        let outcome = Arc::new(Mutex::new(None));
        let progress = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let baking = Arc::new(AtomicBool::new(settings.is_some()));
        let job = PropperJob {
            log,
            outcome: Arc::clone(&outcome),
            progress: Arc::clone(&progress),
            cancel: Arc::clone(&cancel),
            baking: Arc::clone(&baking),
            compile: false,
            owes_textures: false,
        };
        let preview = Arc::clone(&self.propper.preview);
        thread::Builder::new()
            .name("propper preview".to_owned())
            .spawn(move || {
                let (width, height, charts, texels_per_unit) = (atlas.width, atlas.height, atlas.charts, atlas.texels_per_unit);
                let filled = atlas.filled();
                let result = atlas.finish(settings, &progress, &cancel).map(|baked| {
                    *lock(&preview) = Some(AtlasPicture {
                        width,
                        height,
                        rgba: baked.rgba,
                        charts,
                        texels_per_unit,
                        filled,
                    });
                });
                baking.store(false, Ordering::Relaxed);
                *lock(&outcome) = Some(result);
            })
            .map_err(|error| format!("could not start Propper's work: {error}"))?;
        self.propper.job = Some(job);
        Ok(())
    }

    fn propper_start(&mut self, compile: bool) -> Result<(), String> {
        if self.propper.job.as_ref().is_some_and(PropperJob::running) {
            return Err("Propper is still working".to_owned());
        }
        let command = if compile { Some(self.propper_command()?) } else { None };
        let bakes = std::mem::take(&mut self.propper.pending);
        let log = Arc::new(Mutex::new(Vec::new()));
        let outcome = Arc::new(Mutex::new(None));
        let progress = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let baking = Arc::new(AtomicBool::new(!bakes.is_empty()));
        let job = PropperJob {
            log: Arc::clone(&log),
            outcome: Arc::clone(&outcome),
            progress: Arc::clone(&progress),
            cancel: Arc::clone(&cancel),
            baking: Arc::clone(&baking),
            compile,
            owes_textures: !bakes.is_empty(),
        };
        thread::Builder::new()
            .name("propper".to_owned())
            .spawn(move || {
                let result = run_bakes(bakes, &progress, &cancel, &log).and_then(|()| {
                    baking.store(false, Ordering::Relaxed);
                    match &command {
                        Some((program, game_dir, files)) => run_compiler(program, game_dir, files, &log),
                        None => Ok(()),
                    }
                });
                baking.store(false, Ordering::Relaxed);
                *lock(&outcome) = Some(result);
            })
            .map_err(|error| format!("could not start Propper's work: {error}"))?;
        self.propper.log.clear();
        self.propper.job = Some(job);
        Ok(())
    }

    /// Bakes what [`Editor::propper_build`] left for later, runs the model compiler on
    /// what it wrote and waits for it, then puts the models in the map. Returns the
    /// compiler's output.
    pub fn propper_compile_now(&mut self) -> Result<Vec<String>, String> {
        let (program, game_dir, files) = self.propper_command()?;
        let log = Mutex::new(Vec::new());
        let bakes = std::mem::take(&mut self.propper.pending);
        let owed = !bakes.is_empty();
        let baked = run_bakes(bakes, &AtomicUsize::new(0), &AtomicBool::new(false), &log);
        if owed && baked.is_err() {
            self.propper.build = None;
        }
        let result = baked.and_then(|()| run_compiler(&program, &game_dir, &files, &log));
        self.propper.log = log.into_inner().unwrap_or_else(PoisonError::into_inner);
        result?;
        self.propper_finish()?;
        Ok(self.propper.log.clone())
    }

    /// Bakes what [`Editor::propper_build`] left for later and waits for it, without
    /// compiling. A failed bake forgets the build, as its textures are missing then.
    pub fn propper_bake_now(&mut self) -> Result<(), String> {
        let bakes = std::mem::take(&mut self.propper.pending);
        let log = Mutex::new(Vec::new());
        let baked = run_bakes(bakes, &AtomicUsize::new(0), &AtomicBool::new(false), &log);
        self.propper.log = log.into_inner().unwrap_or_else(PoisonError::into_inner);
        if baked.is_err() {
            self.propper.build = None;
        }
        baked
    }

    /// Looks whether the work started by [`Editor::propper_compile`] or
    /// [`Editor::propper_bake`] is done, and if it compiled, puts the models in the map.
    /// Returns how it ended, once.
    pub fn propper_poll(&mut self) -> Option<Result<(), String>> {
        let job = self.propper.job.as_ref()?;
        let outcome = lock(&job.outcome).clone()?;
        let compiled = job.compile;
        let owed = job.owes_textures;
        self.propper.log = job.log();
        self.propper.job = None;
        if owed && outcome.is_err() {
            self.propper.build = None;
        }
        let outcome = outcome.and_then(|()| {
            if compiled {
                self.propper_finish()
            } else {
                self.message = "Propper finished baking".to_owned();
                Ok(())
            }
        });
        if let Err(error) = &outcome {
            self.message = format!("Propper: {error}");
        }
        Some(outcome)
    }

    /// The compiler, the game folder and the QC files of the remembered build.
    fn propper_command(&self) -> Result<(PathBuf, PathBuf, Vec<PathBuf>), String> {
        let build = self.propper.build.as_ref().ok_or("build the model's files first")?;
        let program = self
            .tool_path(ToolKind::Studiomdl)
            .ok_or_else(|| ToolKind::Studiomdl.missing())?;
        let game_dir = self.game_dir().ok_or("choose a game folder first")?.to_path_buf();
        Ok((
            program,
            game_dir,
            build.models.iter().map(|model| model.qc.clone()).collect(),
        ))
    }

    /// Checks the compiled models are there, then, when the build asked for it, puts an
    /// entity with each model where its geometry was and moves the geometry to the hidden
    /// Propper VisGroup, or deletes it. All of it is one undo step.
    fn propper_finish(&mut self) -> Result<(), String> {
        let build = self.propper.build.clone().ok_or("build the model's files first")?;
        let game_dir = self.game_dir().ok_or("choose a game folder first")?.to_path_buf();
        for model in &build.models {
            if !game_dir.join(&model.model).is_file() {
                return Err(format!("the compiler did not write {}; see its output", model.model));
            }
        }
        if let Some(materials) = &self.materials {
            materials.filesystem().forget_missing_directories();
        }
        let count = build.models.len();
        let noun = if count == 1 { "model" } else { "models" };
        if !build.options.create_entity {
            self.message = format!("Compiled {count} {noun}");
            return Ok(());
        }
        if self.tab_ids[self.active_tab] != build.tab {
            return Err(format!(
                "compiled {count} {noun}, but left the map alone: the map they were built from is not the open tab"
            ));
        }
        let mut steps = 0;
        let mut placed = Vec::new();
        for model in &build.models {
            let built = model_key(&model.model);
            self.models.forget(|key| key == built);
            self.model_errors.remove(&model_key(&model.model));
            self.model_details.remove(&model_key(&model.model));
            self.select(model.owners.iter().copied(), SelectMode::Replace);
            if self.selection.is_empty() {
                continue;
            }
            if build.options.move_to_visgroup {
                let known = self
                    .visgroups
                    .user
                    .iter()
                    .find(|group| group.name.eq_ignore_ascii_case(PROPPER_VISGROUP))
                    .map(|group| group.id);
                let group = match known {
                    Some(group) => group,
                    None => {
                        steps += 1;
                        self.create_visgroup(PROPPER_VISGROUP, None)?
                    }
                };
                let options = MoveOptions {
                    leave_others: false,
                    hide: true,
                };
                self.selection_to_visgroup(group, options)?;
            } else {
                self.delete_selection()?;
            }
            let keys = [
                ("model".to_owned(), model.model.clone()),
                ("angles".to_owned(), model.angles.clone()),
            ];
            placed.push(Owner::Entity(self.create_entity(
                &build.options.classname,
                model.origin,
                &keys,
            )?));
            steps += 2;
        }
        if let Some(document) = self.document.as_mut() {
            document.history.join_latest(steps);
        }
        self.select(placed, SelectMode::Replace);
        self.message = format!("Compiled {count} {noun} and put them in the map");
        Ok(())
    }

    /// The selection split into the objects of each model: every group and brush entity
    /// together, every other object alone.
    fn propper_units(&self) -> Result<Vec<Unit>, String> {
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let mut units: BTreeMap<String, Vec<Owner>> = BTreeMap::new();
        for owner in &self.selection {
            let editor = match *owner {
                Owner::Solid(id) => vmf.world_solid(id).and_then(Solid::editor),
                Owner::Entity(id) => vmf.entity_by_id(id).and_then(Entity::editor),
            };
            let group = editor
                .and_then(|editor| editor.get("groupid"))
                .map(str::trim)
                .filter(|group| !group.is_empty());
            let key = match (group, owner) {
                (Some(group), _) => format!("group {group}"),
                (None, Owner::Solid(id)) => format!("solid {id}"),
                (None, Owner::Entity(id)) => format!("entity {id}"),
            };
            units.entry(key).or_default().push(*owner);
        }
        Ok(units.into_values().map(|owners| Unit { owners }).collect())
    }

    /// The meshes of the scene that draw the given objects.
    fn owned_meshes<'a>(&'a self, owners: &'a [Owner]) -> impl Iterator<Item = &'a WireMesh> {
        self.scene.meshes.iter().filter(move |mesh| {
            drawn_geometry(mesh)
                && (mesh.owner.is_some_and(|owner| owners.contains(&owner))
                    || mesh.solid.is_some_and(|id| owners.contains(&Owner::Solid(id))))
        })
    }

    /// Everything of one model that comes from the map: its triangles by material, its
    /// collision pieces and where it sits.
    fn unit_source(
        &self,
        unit: &Unit,
        options: &PropperOptions,
        loader: &MaterialLoader,
        looks: &mut HashMap<String, Material>,
    ) -> Result<Source, String> {
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let mut bounds = Bounds::EMPTY;
        for mesh in self.owned_meshes(&unit.owners) {
            bounds.add_bounds(&mesh.bounds);
        }
        let lone_entity = match unit.owners.as_slice() {
            [Owner::Entity(id)] => vmf.entity_by_id(*id).and_then(Entity::origin),
            _ => None,
        };
        let center = if bounds.is_empty() {
            DVec3::ZERO
        } else {
            bounds.center()
        };
        let origin = match options.origin {
            PropperOrigin::Auto => lone_entity.unwrap_or(center),
            PropperOrigin::Center => center,
            PropperOrigin::Base => DVec3::new(center.x, center.y, if bounds.is_empty() { 0.0 } else { bounds.min.z }),
            PropperOrigin::Map => DVec3::ZERO,
            PropperOrigin::Picked => DVec3::from_array(options.origin_point),
        };
        let brush_entity = match unit.owners.as_slice() {
            [Owner::Entity(id)] => vmf.entity_by_id(*id).filter(|entity| entity.solids().next().is_some()),
            _ => None,
        };
        let angles = brush_entity
            .and_then(|entity| parse_vec3(entity.get("angles")?))
            .filter(|angles| angles.is_finite() && *angles != DVec3::ZERO);
        let own_scale = brush_entity
            .and_then(|entity| entity.get("modelscale")?.trim().parse::<f64>().ok())
            .filter(|scale| scale.is_finite() && *scale > 0.0)
            .unwrap_or(1.0);
        let unturn = angles.map_or(DMat4::IDENTITY, |angles| DMat4::from_mat3(angles_matrix(angles).transpose()));
        let scale = DVec3::from_array(options.scale.map(|axis| if axis == 0.0 { 1.0 } else { axis })) * own_scale;
        let space = Space::new(model_turn() * DMat4::from_scale(scale) * unturn * DMat4::from_translation(-origin));
        let mut primitives: BTreeMap<String, Primitive> = BTreeMap::new();
        let mut areas: HashMap<String, f64> = HashMap::new();
        let mut brush_materials = BTreeSet::new();
        let mut decal_materials = BTreeSet::new();
        let mut targets: Vec<&SceneFace> = Vec::new();
        for mesh in self.owned_meshes(&unit.owners) {
            if self.mesh_model(mesh).is_some() {
                continue;
            }
            for face in mesh.faces.iter().filter(|face| textured(face)) {
                let name = material_name(face.material.as_deref().unwrap_or_default());
                let look = looks.entry(name.clone()).or_insert_with(|| model_look(loader, &name));
                if options.skip_nodraw && look.surface != Surface::Normal {
                    continue;
                }
                *areas.entry(name.clone()).or_default() += polygon_area(&face.vertices);
                add_face(primitives.entry(name.clone()).or_default(), face, look, space);
                brush_materials.insert(name);
                targets.push(face);
            }
        }
        if options.bake_decals {
            let found = decals_on(&self.scene.meshes, &targets);
            for piece in &found.pieces {
                let name = material_name(piece.face.material.as_deref().unwrap_or_default());
                let look = looks.entry(name.clone()).or_insert_with(|| model_look(loader, &name));
                add_face(primitives.entry(name.clone()).or_default(), &lifted(piece.face, DECAL_LIFT), look, space);
                brush_materials.insert(name.clone());
                decal_materials.insert(name);
            }
        }
        if options.smoothing > 0.0 {
            smooth_normals(&mut primitives, options.smoothing);
        }
        let brushes = primitives.clone();
        let placed: Vec<(&Model, DMat4)> = self
            .owned_meshes(&unit.owners)
            .filter_map(|mesh| self.mesh_model(mesh))
            .collect();
        let mut switches: Vec<f32> = placed
            .iter()
            .flat_map(|(model, _)| &model.lods)
            .map(|lod| lod.switch_point)
            .filter(|switch| switch.is_finite() && *switch > 0.0)
            .collect();
        switches.sort_by(f32::total_cmp);
        switches.dedup_by(|a, b| (*a - *b).abs() < 1.0);
        switches.truncate(MAX_LODS);
        let lods = if options.keep_lods { switches } else { Vec::new() }
            .into_iter()
            .map(|switch| {
                let mut level = brushes.clone();
                for (model, transform) in &placed {
                    let meshes = model
                        .lods
                        .iter()
                        .rev()
                        .find(|lod| lod.switch_point <= switch + 0.5)
                        .map_or(&model.meshes, |lod| &lod.meshes);
                    add_model(&mut level, model, meshes, *transform, space);
                }
                (switch, level)
            })
            .collect();
        let mut model_surfaces: HashMap<String, usize> = HashMap::new();
        for mesh in self.owned_meshes(&unit.owners) {
            let Some((model, transform)) = self.mesh_model(mesh) else {
                continue;
            };
            add_model(&mut primitives, model, &model.meshes, transform, space);
            let Some(Owner::Entity(id)) = mesh.owner else {
                continue;
            };
            let Some(entity) = vmf.entity_by_id(id) else {
                continue;
            };
            if let Some(path) = entity.get("model") {
                if let Ok((_, details)) = loader.model_variant(path, ModelVariant::default()) {
                    *model_surfaces.entry(details.surface_prop).or_default() += 1;
                }
            }
        }
        let illum = unit
            .owners
            .iter()
            .filter_map(|owner| match owner {
                Owner::Entity(id) => vmf.entity_by_id(*id)?.get("lightingorigin"),
                Owner::Solid(_) => None,
            })
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .find_map(|name| named_entities(vmf, name).into_iter().find_map(Entity::origin));
        let surfaceprop = if !options.surfaceprop.trim().is_empty() {
            options.surfaceprop.trim().to_owned()
        } else {
            let mut by_area: Vec<(&String, &f64)> = areas.iter().collect();
            by_area.sort_by(|a, b| b.1.total_cmp(a.1).then(a.0.cmp(b.0)));
            let from_brushes = by_area.into_iter().find_map(|(material, _)| {
                flat_material(loader, material, 0)?
                    .get("$surfaceprop")
                    .map(str::to_owned)
            });
            let mut by_count: Vec<(&String, &usize)> =
                model_surfaces.iter().filter(|(name, _)| !name.is_empty()).collect();
            by_count.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            from_brushes
                .or_else(|| by_count.first().map(|(name, _)| (*name).clone()))
                .unwrap_or_else(|| "default".to_owned())
        };
        let physics = options.physics.trim();
        let pieces = if physics.is_empty() {
            Vec::new()
        } else if physics.eq_ignore_ascii_case("$self") {
            self.collision_pieces(&unit.owners, options)
        } else {
            let named: Vec<Owner> = named_entities(vmf, physics)
                .into_iter()
                .filter_map(Entity::id)
                .map(Owner::Entity)
                .collect();
            if named.is_empty() {
                return Err(format!("no entity is named \"{physics}\" to use as the physics mesh"));
            }
            self.collision_pieces(&named, options)
        };
        Ok(Source {
            primitives,
            brush_materials,
            decal_materials,
            pieces,
            origin,
            angles: angles.map_or_else(|| "0 0 0".to_owned(), format_vec3),
            space,
            illum: illum.map(|point| DVec3::from_array(space.point(point).map(f64::from))),
            surfaceprop,
            lods,
            props: placed.len(),
            reach: if bounds.is_empty() { 0.0 } else { bounds.size().length() },
        })
    }

    /// The convex pieces that make the collision of the given objects: one per brush, the
    /// pieces of each prop's own collision model, and, when asked for, a few per
    /// displacement.
    fn collision_pieces(&self, owners: &[Owner], options: &PropperOptions) -> Vec<Piece> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        let vmf = &document.vmf;
        let mut pieces = Vec::new();
        let mut add_hull = |points: &[DVec3]| {
            if let Some(hull) = convex_hull(points) {
                pieces.push(Piece {
                    points: hull.points,
                    triangles: hull.triangles,
                });
            }
        };
        for owner in owners {
            let (solids, entity): (Vec<&Solid>, Option<&Entity>) = match *owner {
                Owner::Solid(id) => (vmf.world_solid(id).into_iter().collect(), None),
                Owner::Entity(id) => {
                    let entity = vmf.entity_by_id(id);
                    (entity.into_iter().flat_map(Entity::solids).collect(), entity)
                }
            };
            for solid in solids {
                if solid.sides().any(|side| side.dispinfo().is_some()) {
                    continue;
                }
                let points: Vec<DVec3> = solid_faces(solid).into_iter().flat_map(|face| face.vertices).collect();
                add_hull(&points);
            }
            let prop = entity.and_then(|entity| Some((entity, entity.get("model")?, entity.origin()?)));
            if let (Some((entity, path, origin)), Some(materials)) = (prop, &self.materials) {
                let transform = entity_transform(origin, entity);
                if let Ok(collision) = load_collision(materials.filesystem(), path) {
                    for piece in collision.solids.iter().flat_map(|solid| &solid.pieces) {
                        let points: Vec<DVec3> = piece
                            .iter()
                            .map(|point| transform.transform_point3(DVec3::from_array(point.map(f64::from))))
                            .collect();
                        add_hull(&points);
                    }
                }
            }
        }
        if options.displacement_collision {
            for surface in self
                .owned_meshes(owners)
                .flat_map(|mesh| &mesh.faces)
                .filter_map(|face| face.displacement.as_ref())
            {
                let triangles: Vec<[u32; 3]> = surface
                    .triangles()
                    .into_iter()
                    .map(|triangle| triangle.map(|index| index as u32))
                    .collect();
                for hull in convex_parts(
                    &surface.positions,
                    &triangles,
                    DISPLACEMENT_TOLERANCE,
                    DISPLACEMENT_THICKNESS,
                    MAX_DISPLACEMENT_PIECES,
                ) {
                    pieces.push(Piece {
                        points: hull.points,
                        triangles: hull.triangles,
                    });
                }
            }
        }
        pieces
    }

    /// Where the compiler finds one of a model's materials, and the name the mesh calls it
    /// by. A brush material gets a version models can use, written into the material path
    /// when materials are relocated and over its own place otherwise.
    #[allow(clippy::too_many_arguments)]
    fn model_material(
        &self,
        material: &str,
        (brush_material, decal): (bool, bool),
        options: &PropperOptions,
        material_dir: &str,
        loader: &MaterialLoader,
        game_dir: &Path,
        notes: &mut Vec<String>,
    ) -> Result<(String, String), String> {
        let (own_directory, short) = material.rsplit_once('/').unwrap_or(("", material));
        let Some(mut block) = flat_material(loader, material, 0) else {
            notes.push(format!(
                "The material {material} was not found, so the model will show it as missing."
            ));
            return Ok((own_directory.to_owned(), short.to_owned()));
        };
        if !brush_material && !lightmapped(&block) {
            return Ok((own_directory.to_owned(), short.to_owned()));
        }
        let mut changed = convert_material(&mut block, options);
        if brush_material {
            changed |= settle_transforms(&mut block, model_look(loader, material).base_transform);
        }
        let relocate = options.relocate_materials || decal;
        if decal {
            changed = true;
            if block.name.eq_ignore_ascii_case("decalmodulate") {
                let texture = loader.load_small(material, MAX_DECAL_SIDE).texture;
                if let Some(image) = texture {
                    let short = format!("{}_decal", material.replace('/', "_"));
                    let folder = game_dir.join("materials").join(material_dir);
                    let path = folder.join(format!("{short}.vtf"));
                    let writing = |error: std::io::Error| {
                        format!("could not write {}: {}", path.display(), plain_io_error(&error))
                    };
                    fs::create_dir_all(&folder).map_err(writing)?;
                    let pixels = vtf::encode(image.pixel_width, image.pixel_height, &image.rgba, WriteFormat::Dxt5);
                    fs::write(&path, pixels).map_err(writing)?;
                    block.items.retain(|item| !matches!(item, Item::Pair(pair) if pair.key.eq_ignore_ascii_case("$basetexture")));
                    block.push_pair("$basetexture", format!("{material_dir}/{short}"));
                }
            }
            if !block.name.eq_ignore_ascii_case("unlitgeneric") {
                block.name = "VertexLitGeneric".to_owned();
            }
            block.items.retain(|item| {
                !matches!(item, Item::Pair(pair) if ["$decalscale", "$modelmaterial", "$decal", "$vertexcolor", "$vertexalpha"].iter().any(|key| pair.key.eq_ignore_ascii_case(key)))
            });
            block.push_pair("$decal", "1");
            if block.get("$translucent").is_none() && block.get("$alphatest").is_none() {
                block.push_pair("$translucent", "1");
            }
        }
        let (directory, short) = if relocate {
            let flat = material.replace('/', "_");
            (material_dir.to_owned(), flat)
        } else {
            (own_directory.to_owned(), short.to_owned())
        };
        if relocate || changed {
            let path = game_dir.join("materials").join(&directory).join(format!("{short}.vmt"));
            let writing =
                |error: std::io::Error| format!("could not write {}: {}", path.display(), plain_io_error(&error));
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(writing)?;
            }
            if !relocate {
                let backup = path.with_extension("vmt.before_propper");
                if path.is_file() && !backup.exists() {
                    fs::copy(&path, &backup).map_err(writing)?;
                }
                notes.push(format!(
                    "The material {material} now has its version for models in the game folder, so brushes that use \
                     it will look wrong; a file that was there before is kept beside it as .vmt.before_propper. \
                     Relocate materials avoids this."
                ));
            }
            fs::write(&path, mallet_kv::write_block(&block)).map_err(writing)?;
        }
        Ok((directory, short))
    }
}

/// What one model is made from.
struct Source {
    primitives: BTreeMap<String, Primitive>,
    /// The materials that came from brush faces, which need a version for models.
    brush_materials: BTreeSet<String>,
    /// Those of them that are overlays' and decals', which are drawn over the faces.
    decal_materials: BTreeSet<String>,
    pieces: Vec<Piece>,
    /// The model's origin in the map.
    origin: DVec3,
    /// The `angles` of the entity placed with the model.
    angles: String,
    space: Space,
    /// `$illumposition`, in the model's space.
    illum: Option<DVec3>,
    surfaceprop: String,
    /// The lower levels of detail, nearest first: when the game switches to each, and
    /// what the model draws then.
    lods: Vec<(f32, BTreeMap<String, Primitive>)>,
    /// How many props went into the model.
    props: usize,
    /// How far the model reaches from corner to corner, in units.
    reach: f64,
}

/// The turn the model compiler gives a static prop's meshes, undone ahead of it so the
/// model stands in the map as its geometry did.
fn model_turn() -> DMat4 {
    DMat4::from_rotation_z(-std::f64::consts::FRAC_PI_2)
}

/// The prop data a physics prop of this surface property is based on, which the game
/// needs before it lets the model be a `prop_physics`.
fn prop_data_base(surfaceprop: &str) -> &'static str {
    let surface = surfaceprop.to_ascii_lowercase();
    let made_of = |words: &[&str]| words.iter().any(|word| surface.contains(word));
    if made_of(&["metal", "chain", "weapon", "canister", "computer"]) {
        "Metal.Medium"
    } else if made_of(&["wood"]) {
        "Wooden.Medium"
    } else if made_of(&["glass"]) {
        "Glass.Window"
    } else if made_of(&["plastic", "rubber"]) {
        "Plastic.Medium"
    } else if made_of(&["cardboard", "paper"]) {
        "Cardboard.Medium"
    } else if made_of(&["flesh"]) {
        "Flesh.Small"
    } else {
        "Stone.Medium"
    }
}

/// A folder named in a setting: as it is when it is a full path, in the game folder
/// otherwise.
fn in_folder(game_dir: &Path, folder: &str) -> PathBuf {
    let path = Path::new(folder);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        game_dir.join(folder)
    }
}

/// A model name no other model of this build has, and, when asked for, no model in the
/// game folder either, by adding `_0`, `_1` and so on.
fn free_name(game_dir: &Path, wanted: &str, avoid_existing: bool, taken: &mut BTreeSet<String>) -> String {
    let exists = |name: &str| avoid_existing && game_dir.join("models").join(format!("{name}.mdl")).is_file();
    let mut name = wanted.to_owned();
    let mut suffix = 0;
    while taken.contains(&name) || exists(&name) {
        name = format!("{wanted}_{suffix}");
        suffix += 1;
    }
    taken.insert(name.clone());
    name
}

/// The entities with a targetname, ignoring case.
fn named_entities<'a>(vmf: &'a Vmf, name: &str) -> Vec<&'a Entity> {
    vmf.all_entities()
        .filter(|entity| {
            entity
                .get("targetname")
                .is_some_and(|own| own.trim().eq_ignore_ascii_case(name))
        })
        .collect()
}

/// The area of a polygon.
fn polygon_area(points: &[DVec3]) -> f64 {
    let Some((first, rest)) = points.split_first() else {
        return 0.0;
    };
    rest.windows(2)
        .map(|pair| (pair[0] - *first).cross(pair[1] - *first))
        .sum::<DVec3>()
        .length()
        * 0.5
}

/// Gives vertices at one place the average of their normals that lie within `degrees` of
/// each other, as VRAD's `-smooth` does for brushes.
fn smooth_normals(primitives: &mut BTreeMap<String, Primitive>, degrees: f64) {
    let limit = degrees.to_radians().cos() as f32;
    let cell = |position: [f32; 3]| position.map(|axis| (axis / SMOOTH_GRID).round() as i64);
    let mut places: HashMap<[i64; 3], Vec<[f32; 3]>> = HashMap::new();
    for primitive in primitives.values() {
        for (position, normal) in primitive.positions.iter().zip(&primitive.normals) {
            places.entry(cell(*position)).or_default().push(*normal);
        }
    }
    for primitive in primitives.values_mut() {
        for (position, normal) in primitive.positions.iter().zip(&mut primitive.normals) {
            let own = glam::Vec3::from_array(*normal);
            let sum: glam::Vec3 = places[&cell(*position)]
                .iter()
                .map(|other| glam::Vec3::from_array(*other))
                .filter(|other| other.dot(own) >= limit)
                .sum();
            *normal = sum.normalize_or(own).to_array();
        }
    }
}

/// A material's keys with every `patch` it is made of worked in, under the name of its
/// shader. `None` when the material or one it includes cannot be read.
fn flat_material(loader: &MaterialLoader, material: &str, depth: usize) -> Option<Block> {
    if depth > 8 {
        return None;
    }
    let text = loader.source_text(material)?;
    let root = mallet_kv::parse(&text).ok()?.into_iter().find_map(|item| match item {
        Item::Block(block) => Some(block),
        Item::Pair(_) => None,
    })?;
    if !root.name.eq_ignore_ascii_case("patch") {
        return Some(root);
    }
    let include = root.get("include")?.replace('\\', "/").to_ascii_lowercase();
    let include = include.strip_prefix("materials/").unwrap_or(&include);
    let include = include.strip_suffix(".vmt").unwrap_or(include);
    let mut base = flat_material(loader, include, depth + 1)?;
    for section in ["insert", "replace"] {
        for block in root.blocks_named(section) {
            for item in &block.items {
                let name = match item {
                    Item::Pair(pair) => &pair.key,
                    Item::Block(block) => &block.name,
                };
                base.items.retain(|old| match old {
                    Item::Pair(pair) => !pair.key.eq_ignore_ascii_case(name),
                    Item::Block(block) => !block.name.eq_ignore_ascii_case(name),
                });
                base.items.push(item.clone());
            }
        }
    }
    Some(base)
}

/// A material measured as the game measures it: by its `$basetexture`, where the editor
/// goes by a `%tooltexture` that stands in for it, which can be another size.
fn model_look(loader: &MaterialLoader, material: &str) -> Material {
    let mut look = loader.measure(material);
    let Some(block) = flat_material(loader, material, 0) else {
        return look;
    };
    if block.get("%tooltexture").is_none() {
        return look;
    }
    if let Some(image) = block.get("$basetexture").and_then(|texture| loader.texture_image(texture, 1)) {
        look.size = Some([image.width, image.height]);
    }
    if let Some(transform) = block.get("$basetexturetransform").and_then(TextureTransform::parse) {
        look.base_transform = transform;
    }
    look
}

/// Whether a material mixes four textures on displacements.
fn four_way(block: &Block) -> bool {
    block.name.eq_ignore_ascii_case("lightmapped_4wayblend")
}

/// Whether a material's shader is one for brushes, which models cannot be drawn with.
fn lightmapped(block: &Block) -> bool {
    let shader = block.name.to_ascii_lowercase();
    shader == "lightmappedgeneric"
        || shader == "worldvertextransition"
        || shader.starts_with("water")
        || four_way(block)
}

/// Whether `key` is one of the `$textureN_` keys that set how a four-texture material mixes
/// its textures, such as `$texture2_uvscale`.
fn mixes_texture(key: &str) -> bool {
    key.strip_prefix("$texture")
        .and_then(|rest| rest.strip_prefix(['1', '2', '3', '4']))
        .is_some_and(|rest| rest.starts_with('_'))
}

/// Makes a brush material one a model can use, as the settings ask: the shader renamed
/// to `VertexLitGeneric`, bump maps and Phong taken out, and the compilers' `%` keys
/// dropped. Returns whether anything changed.
fn convert_material(block: &mut Block, options: &PropperOptions) -> bool {
    let before = block.clone();
    if options.rename_shaders && lightmapped(block) {
        block.name = "VertexLitGeneric".to_owned();
        for item in &mut block.items {
            let Item::Pair(pair) = item else { continue };
            if pair.key.eq_ignore_ascii_case("$color") {
                pair.key = "$color2".to_owned();
                if let Ok(shade) = pair.value.trim().parse::<f64>() {
                    pair.value = format!("[{shade} {shade} {shade}]");
                }
            }
        }
    }
    let renamed = block.name != before.name;
    block.items.retain(|item| {
        let Item::Pair(pair) = item else { return true };
        let key = pair.key.to_ascii_lowercase();
        let bump = key.starts_with("$bumpmap") || key.starts_with("$phong") || key == "$normalmap" || key == "$ssbump";
        let blend = BLEND_KEYS.contains(&key.as_str())
            || mixes_texture(&key)
            || four_way(&before) && key == "$bumpmap2";
        !(key.starts_with('%') || options.remove_bump && bump || renamed && blend)
    });
    *block != before
}

/// Takes out of a material what already went into the mesh: `baked` is the
/// `$basetexturetransform` its texture coordinates were worked out with, which the game
/// would otherwise apply once more. The other textures were placed without it, so each
/// one's own transform gets it undone. Returns whether anything changed.
fn settle_transforms(block: &mut Block, baked: TextureTransform) -> bool {
    if baked.is_identity() {
        return false;
    }
    let own = SIDE_TRANSFORMS.map(|(key, texture)| {
        let transform = block.get(key).and_then(TextureTransform::parse).unwrap_or_default();
        (key, block.get(texture).is_some(), transform)
    });
    block.items.retain(|item| {
        let Item::Pair(pair) = item else { return true };
        !pair.key.eq_ignore_ascii_case("$basetexturetransform")
            && !SIDE_TRANSFORMS.iter().any(|(key, _)| pair.key.eq_ignore_ascii_case(key))
    });
    let Some(undone) = baked.inverse() else {
        return true;
    };
    for (key, used, transform) in own {
        let settled = transform.after(&undone);
        if used && transform != baked && !settled.is_identity() {
            block.push_pair(key, settled.text());
        }
    }
    true
}

/// A mesh with every triangle split in two across its longest edge, again and again,
/// until no edge is longer than `longest`. An edge is always cut at its middle, whichever
/// triangle it is cut for, so neighbours stay joined without gaps; small triangles are
/// left as they are. Positions, normals and texture coordinates are carried along the
/// edges, and corners that end up alike are shared.
fn subdivided(primitive: &Primitive, longest: f32) -> Primitive {
    type Corner = ([f32; 3], [f32; 3], [f32; 2]);
    let limit = longest * longest;
    let corner = |index: u32| -> Corner {
        let index = index as usize;
        (primitive.positions[index], primitive.normals[index], primitive.uvs[index])
    };
    let length = |a: &Corner, b: &Corner| glam::Vec3::from_array(a.0).distance_squared(glam::Vec3::from_array(b.0));
    let between = |a: &Corner, b: &Corner| -> Corner {
        let position = (glam::Vec3::from_array(a.0) + glam::Vec3::from_array(b.0)) * 0.5;
        let own = glam::Vec3::from_array(a.1);
        let normal = (own + glam::Vec3::from_array(b.1)).normalize_or(own);
        let uv = [(a.2[0] + b.2[0]) * 0.5, (a.2[1] + b.2[1]) * 0.5];
        (position.to_array(), normal.to_array(), uv)
    };
    let mut out = Primitive::default();
    let mut shared: HashMap<[u32; 8], u32> = HashMap::new();
    let mut emit = |out: &mut Primitive, corner: &Corner| {
        let key = [
            corner.0[0].to_bits(),
            corner.0[1].to_bits(),
            corner.0[2].to_bits(),
            corner.1[0].to_bits(),
            corner.1[1].to_bits(),
            corner.1[2].to_bits(),
            corner.2[0].to_bits(),
            corner.2[1].to_bits(),
        ];
        let index = *shared.entry(key).or_insert_with(|| {
            out.positions.push(corner.0);
            out.normals.push(corner.1);
            out.uvs.push(corner.2);
            (out.positions.len() - 1) as u32
        });
        out.indices.push(index);
    };
    let mut waiting: Vec<[Corner; 3]> = primitive
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|triangle| triangle.map(corner))
        .collect();
    while let Some([a, b, c]) = waiting.pop() {
        let lengths = [length(&a, &b), length(&b, &c), length(&c, &a)];
        let widest = (0..3).max_by(|x, y| lengths[*x].total_cmp(&lengths[*y])).unwrap_or(0);
        if lengths[widest] <= limit || !lengths[widest].is_finite() {
            for corner in [&a, &b, &c] {
                emit(&mut out, corner);
            }
            continue;
        }
        let (from, to, across) = match widest {
            0 => (a, b, c),
            1 => (b, c, a),
            _ => (c, a, b),
        };
        let middle = between(&from, &to);
        waiting.push([from, middle, across]);
        waiting.push([middle, to, across]);
    }
    out
}

/// The reference mesh as SMD files: one bone at the origin and every triangle under its
/// material's short name. A mesh with more vertices than the compiler takes is split
/// over several files. SMD counts texture rows from the bottom.
fn reference_smds(primitives: &BTreeMap<String, Primitive>, names: &BTreeMap<String, String>) -> Vec<String> {
    let mut files = Vec::new();
    let mut out = smd_header();
    let mut seen: HashSet<(usize, u32)> = HashSet::new();
    for (number, (material, primitive)) in primitives.iter().enumerate() {
        let name = names.get(material).map_or(material.as_str(), String::as_str);
        for triangle in primitive.indices.as_chunks::<3>().0 {
            let fresh = triangle.iter().filter(|index| !seen.contains(&(number, **index))).count();
            if seen.len() + fresh > MAX_MESH_VERTICES {
                out.push_str("end\n");
                files.push(std::mem::replace(&mut out, smd_header()));
                seen.clear();
            }
            let _ = writeln!(out, "{name}");
            for index in triangle {
                seen.insert((number, *index));
                let index = *index as usize;
                let [x, y, z] = primitive.positions[index];
                let [nx, ny, nz] = primitive.normals[index];
                let [u, v] = primitive.uvs[index];
                let _ = writeln!(out, "0 {x:.6} {y:.6} {z:.6} {nx:.6} {ny:.6} {nz:.6} {u:.6} {:.6}", 1.0 - v);
            }
        }
    }
    out.push_str("end\n");
    files.push(out);
    files
}

/// What the user should know about a model that combines props: when it saves no draw
/// calls, when its collision is spread thin, and when its lighting will look off.
fn combine_notes(name: &str, source: &Source, loader: &MaterialLoader) -> Vec<String> {
    let mut notes = Vec::new();
    if source.props < 2 {
        return notes;
    }
    let materials = source.primitives.len();
    if materials > 1 {
        notes.push(format!(
            "{name} combines {} props but shows {materials} materials, each a draw call of its own; combining \
             saves the most for props that share their materials.",
            source.props
        ));
    }
    if !source.pieces.is_empty() && source.reach > SPREAD_OUT {
        notes.push(format!(
            "{name} is {:.0} units across with collision, which the physics engine handles poorly; leave Entity name \
             as physics mesh blank or name a simple brush entity.",
            source.reach
        ));
    }
    let blocks: Vec<Block> = source
        .primitives
        .keys()
        .filter(|material| !source.brush_materials.contains(*material))
        .filter_map(|material| flat_material(loader, material, 0))
        .collect();
    let has = |key: &str| blocks.iter().any(|block| block.get(key).is_some());
    if has("$bumpmap") || has("$phong") {
        notes.push(format!(
            "{name} has bump mapped or Phong materials, which are lit from one point; across a shadow edge the whole \
             model takes one side's light."
        ));
    }
    if blocks.iter().any(|block| block.get("$envmap").is_some_and(|map| map.eq_ignore_ascii_case("env_cubemap"))) {
        notes.push(format!(
            "{name} has reflective materials, and a model reflects one cubemap only; keep it within one cubemap's \
             area."
        ));
    }
    notes
}

/// The collision mesh as an SMD file: every convex piece as its own closed shell, shaded
/// smooth from its middle, which is how the compiler tells the pieces apart under
/// `$concave`.
fn physics_smd(pieces: &[Piece], space: Space) -> String {
    let mut out = smd_header();
    for piece in pieces {
        let points: Vec<DVec3> = piece
            .points
            .iter()
            .map(|point| DVec3::from_array(space.point(*point).map(f64::from)))
            .collect();
        let center = points.iter().copied().sum::<DVec3>() / points.len().max(1) as f64;
        for [a, b, c] in &piece.triangles {
            let mut corners = [points[*a], points[*b], points[*c]];
            let facing = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
            if facing.dot(corners[0] - center) < 0.0 {
                corners.swap(1, 2);
            }
            let _ = writeln!(out, "{PHYSICS_MATERIAL}");
            for corner in corners {
                let normal = (corner - center).normalize_or(DVec3::Z);
                let _ = writeln!(
                    out,
                    "0 {:.6} {:.6} {:.6} {:.6} {:.6} {:.6} 0 0",
                    corner.x, corner.y, corner.z, normal.x, normal.y, normal.z
                );
            }
        }
    }
    out.push_str("end\n");
    out
}

/// The start of an SMD file with one bone at the origin, up to its triangles.
fn smd_header() -> String {
    "version 1\nnodes\n0 \"root\" -1\nend\nskeleton\ntime 0\n0 0 0 0 0 0 0\nend\ntriangles\n".to_owned()
}

/// Finishes the atlas textures a build left for later, one after another, saying so in
/// `log`.
fn run_bakes(bakes: Vec<PendingBake>, progress: &AtomicUsize, cancel: &AtomicBool, log: &Mutex<Vec<String>>) -> Result<(), String> {
    for bake in bakes {
        progress.store(0, Ordering::Relaxed);
        lock(log).push(format!("Baking ambient occlusion for {}...", bake.name));
        let started = std::time::Instant::now();
        bake.run(progress, cancel)?;
        lock(log).push(format!("Baked in {:.1} seconds.", started.elapsed().as_secs_f32()));
    }
    Ok(())
}

/// Runs the model compiler on each QC file in turn, adding what it prints to `log`. When
/// the 64-bit compiler fails and the game has a 32-bit one beside it, that one is tried,
/// as some games ship a 64-bit compiler that does not work.
fn run_compiler(program: &Path, game_dir: &Path, files: &[PathBuf], log: &Mutex<Vec<String>>) -> Result<(), String> {
    let first = run_compiler_once(program, game_dir, files, log);
    let other = program
        .parent()
        .filter(|folder| {
            folder
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("win64") || name.eq_ignore_ascii_case("x64"))
        })
        .and_then(Path::parent)
        .zip(program.file_name())
        .map(|(folder, name)| folder.join(name))
        .filter(|other| other.is_file());
    match (first, other) {
        (Err(error), Some(other)) => {
            lock(log).push(format!("{error}. Trying the 32-bit compiler, {}.", other.display()));
            run_compiler_once(&other, game_dir, files, log)
        }
        (first, _) => first,
    }
}

/// Runs one model compiler on each QC file in turn.
fn run_compiler_once(
    program: &Path,
    game_dir: &Path,
    files: &[PathBuf],
    log: &Mutex<Vec<String>>,
) -> Result<(), String> {
    for file in files {
        lock(log).push(format!(
            "> {} -game \"{}\" -nop4 \"{}\"",
            program.display(),
            game_dir.display(),
            file.display()
        ));
        let mut command = Command::new(program);
        command
            .arg("-game")
            .arg(game_dir)
            .arg("-nop4")
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(folder) = file.parent() {
            command.current_dir(folder);
        }
        hide_window(&mut command);
        let mut child = command
            .spawn()
            .map_err(|error| format!("could not start {}: {}", program.display(), plain_io_error(&error)))?;
        thread::scope(|scope| {
            if let Some(errors) = child.stderr.take() {
                scope.spawn(|| read_lines(errors, log));
            }
            if let Some(output) = child.stdout.take() {
                read_lines(output, log);
            }
        });
        let status = child.wait().map_err(|error| error.to_string())?;
        if !status.success() {
            return Err(match status.code() {
                Some(code) => {
                    format!("the model compiler stopped because of an error; its output says why (exit code {code})")
                }
                None => "the model compiler was stopped".to_owned(),
            });
        }
    }
    Ok(())
}

/// Adds every line a program prints on one of its pipes to `log`.
fn read_lines(pipe: impl Read, log: &Mutex<Vec<String>>) {
    let mut reader = BufReader::new(pipe);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
        let text = String::from_utf8_lossy(&line).trim_end().to_owned();
        if !text.is_empty() {
            lock(log).push(text);
        }
        line.clear();
    }
}

#[cfg(windows)]
fn hide_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_window(_command: &mut Command) {}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn material(keys: &[(&str, &str)]) -> Block {
        let mut block = Block::new("VertexLitGeneric");
        for (key, value) in keys {
            block.push_pair(*key, *value);
        }
        block
    }

    fn transform(block: &Block, key: &str) -> Option<TextureTransform> {
        block.get(key).and_then(TextureTransform::parse)
    }

    #[test]
    fn leaves_a_texture_scale_in_the_mesh_only() {
        const FOUR: &str = "center 0 0 scale 4 4 rotate 0 translate 0 0";
        let mut block = material(&[
            ("$basetexture", "wall"),
            ("$basetexturetransform", FOUR),
            ("$bumpmap", "wall_normal"),
            ("$bumptransform", FOUR),
            ("$envmapmask", "wall_mask"),
        ]);
        let baked = transform(&block, "$basetexturetransform").unwrap();
        assert!(settle_transforms(&mut block, baked));
        assert_eq!(block.get("$basetexture"), Some("wall"));
        assert_eq!(block.get("$basetexturetransform"), None);
        assert_eq!(block.get("$bumptransform"), None, "the bump map lies as the texture does");
        let mask = transform(&block, "$envmapmasktransform").unwrap();
        assert_eq!(mask.apply(baked.apply([0.5, 0.25])), [0.5, 0.25], "the mask was not scaled");
    }

    /// The keys left of a material with `shader`, sorted, after it is converted for models.
    fn converted(shader: &str, keys: &[(&str, &str)], options: &PropperOptions) -> (String, Vec<String>) {
        let mut block = material(keys);
        block.name = shader.to_owned();
        assert!(convert_material(&mut block, options));
        let mut left: Vec<String> = keys
            .iter()
            .filter(|(key, _)| block.get(key).is_some())
            .map(|(key, _)| (*key).to_owned())
            .collect();
        left.sort();
        (block.name, left)
    }

    const FOUR_TEXTURES: [(&str, &str); 18] = [
        ("$basetexture", "road/a"),
        ("$basetexture2", "road/b"),
        ("$basetexture3", "road/c"),
        ("$basetexture4", "road/d"),
        ("$bumpmap", "road/a_normal"),
        ("$bumpmap2", "road/b_normal"),
        ("$surfaceprop", "concrete"),
        ("$surfaceprop2", "dirt"),
        ("$surfaceprop4", "grass"),
        ("$Texture1_LumStart", "0.16"),
        ("$texture2_uvscale", "[2 2]"),
        ("$texture3_blendmode", "1"),
        ("$texture4_bumpblendfactor", "0.3"),
        ("$lumblendfactor2", "0.15"),
        ("$lumblendfactor4", "0.45"),
        ("$detailblendfactor3", "0.2"),
        ("$detail", "detail/noise"),
        ("$detailblendfactor", "0.5"),
    ];

    #[test]
    fn four_texture_ground_becomes_a_plain_model_material() {
        let (shader, left) = converted("Lightmapped_4WayBlend", &FOUR_TEXTURES, &PropperOptions::default());
        assert_eq!(shader, "VertexLitGeneric");
        assert_eq!(left, ["$basetexture", "$detail", "$detailblendfactor", "$surfaceprop"]);
        let bumped = PropperOptions {
            remove_bump: false,
            ..PropperOptions::default()
        };
        let (_, left) = converted("Lightmapped_4WayBlend", &FOUR_TEXTURES, &bumped);
        assert_eq!(left, ["$basetexture", "$bumpmap", "$detail", "$detailblendfactor", "$surfaceprop"]);
    }

    #[test]
    fn four_texture_ground_keeps_its_keys_with_its_shader() {
        let options = PropperOptions {
            rename_shaders: false,
            remove_bump: false,
            ..PropperOptions::default()
        };
        let mut block = material(&FOUR_TEXTURES);
        block.name = "Lightmapped_4WayBlend".to_owned();
        assert!(!convert_material(&mut block, &options));
    }

    #[test]
    fn two_texture_ground_is_converted_as_before() {
        let keys = [
            ("$basetexture", "nature/dirt"),
            ("$basetexture2", "nature/grass"),
            ("$blendmodulatetexture", "nature/edge"),
            ("$bumpmap2", "nature/grass_normal"),
            ("$surfaceprop2", "grass"),
            ("$texturescale", "2"),
        ];
        let bumped = PropperOptions {
            remove_bump: false,
            ..PropperOptions::default()
        };
        let (shader, left) = converted("WorldVertexTransition", &keys, &bumped);
        assert_eq!(shader, "VertexLitGeneric");
        assert_eq!(left, ["$basetexture", "$bumpmap2", "$texturescale"]);
    }

    #[test]
    fn keeps_a_transform_the_mesh_does_not_have() {
        let mut block = material(&[("$basetexture", "belt"), ("$basetexturetransform", "scale 2 2")]);
        assert!(!settle_transforms(&mut block, TextureTransform::IDENTITY));
        assert_eq!(block.get("$basetexturetransform"), Some("scale 2 2"));
    }
}
