//! Wireframe geometry prepared once per map change and shared by all four viewports,
//! plus hit testing for selection.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use eframe::egui::Color32;
use glam::{DMat3, DMat4, DVec2, DVec3, DVec4};
use mallet_content::model::ModelVariant;
use mallet_content::{parallel_map, EntityClass, GameData, Model};
use mallet_vmf::displacement::{collapsed_vertices, joined_normals, meeting_vertices, ray_triangle, Meeting, Surface};
use mallet_vmf::geometry::{faces_bounds, solid_faces, Bounds, Plane};
use mallet_vmf::edit::Touched;
use mallet_vmf::instance;
use mallet_vmf::light::MapLighting;
use mallet_vmf::overlay::{self, Piece};
use mallet_vmf::particles::ParticleEntity;
use mallet_vmf::scalable::SpawnScales;
use mallet_vmf::smoke::SmokeVolume;
use mallet_vmf::sound::MapSounds;
use mallet_vmf::{parse_vec3, Entity, Side, Solid, TexAxis, Vmf};

use crate::instances::{InstanceProblem, Placed, PlacedInstance};
use crate::model_loading::ModelCache;
use crate::rope::{self, Rope};
use crate::view2d::Axis2D;
use crate::world_text::WorldText;

/// Colour used when a brush or entity has no editor colour.
const DEFAULT_COLOR: Color32 = Color32::from_rgb(220, 220, 220);

/// Half-size of the box drawn for point entities until FGD sizes are loaded.
const POINT_ENTITY_HALF_SIZE: f64 = 8.0;

/// The model the 3D view shows for an entity: its own `model` key when that is a studio
/// model, or else the editor model its FGD class names with `studio("...")`, such as
/// the player figure of `info_player_start`.
pub fn entity_model<'a>(entity: &'a Entity, class: Option<&'a EntityClass>) -> Option<&'a str> {
    entity
        .get("model")
        .filter(|path| path.to_ascii_lowercase().ends_with(".mdl"))
        .or_else(|| class?.studio.as_deref())
}

/// The sprite the 3D view shows for a point entity. Entities the game draws as sprites,
/// such as env_sprite, show their own `model` the way the game draws it; others show the
/// editor icon their FGD class names with `iconsprite("...")`, such as the bulb of
/// `light` or the speaker of `ambient_generic`.
pub fn entity_sprite(entity: &Entity, class: Option<&EntityClass>) -> Option<Sprite> {
    let game = class.map_or_else(
        || {
            matches!(
                entity.classname().to_ascii_lowercase().as_str(),
                "env_sprite" | "env_sprite_oriented" | "env_glow" | "env_sprite_clientside"
            )
        },
        |class| class.sprite_from_model,
    );
    if game {
        let material = entity.get("model").and_then(sprite_material);
        if let Some(material) = material {
            return Some(Sprite {
                material,
                game: Some(GameSprite::read(entity)),
                tint: [255; 3],
            });
        }
    }
    Some(Sprite {
        material: sprite_material(class?.icon.as_deref()?)?,
        game: None,
        tint: icon_tint(entity),
    })
}

/// The colour Hammer tints an editor icon with: a light's `_light` colour, so the bulb of
/// a `light` shows the colour picked for it, and white for everything else.
fn icon_tint(entity: &Entity) -> [u8; 3] {
    let numbers: Vec<f64> = entity
        .get("_light")
        .map(|value| value.split_whitespace().filter_map(|number| number.parse().ok()).collect())
        .unwrap_or_default();
    match numbers.as_slice() {
        [red, green, blue, ..] => [*red, *green, *blue].map(|channel| channel.clamp(0.0, 255.0) as u8),
        _ => [255; 3],
    }
}

/// The material a sprite path names, as the game finds it: `sprites/glow01.spr` and
/// `materials/sprites/glow01.vmt` are both `sprites/glow01`.
fn sprite_material(path: &str) -> Option<String> {
    let path = path.trim().replace('\\', "/").to_ascii_lowercase();
    let path = path.strip_prefix("materials/").unwrap_or(&path);
    let path = path
        .strip_suffix(".vmt")
        .or_else(|| path.strip_suffix(".spr"))
        .unwrap_or(path);
    (!path.is_empty()).then(|| path.to_owned())
}

/// A sprite drawn for a point entity in the 3D view.
#[derive(Clone, Debug, PartialEq)]
pub struct Sprite {
    /// The material, as a path such as `editor/light` or `sprites/glow01`.
    pub material: String,
    /// How the game draws it, for entities that are sprites in the game; `None` for an
    /// editor icon.
    pub game: Option<GameSprite>,
    /// The colour an editor icon is tinted with.
    pub tint: [u8; 3],
}

/// How the game draws an env_sprite, from the entity's keys, read as the game reads them
/// when the sprite spawns.
#[derive(Clone, Debug, PartialEq)]
pub struct GameSprite {
    /// `rendermode`: 0 Normal, 1 Color, 2 Texture, 3 Glow, 4 Solid, 5 Additive, 7 Additive
    /// Fractional Frame, 8 Alpha Add, 9 World Space Glow, 10 Don't Render.
    pub mode: u8,
    /// `renderfx`, such as 14 for Constant Glow or 1 to 4 for pulses.
    pub fx: u8,
    /// `rendercolor` and `renderamt`.
    pub color: [u8; 3],
    pub amount: u8,
    /// `scale`, from 0 to 64. The game draws 0 at full size.
    pub scale: f64,
    /// `framerate`, in frames a second; the sprite animates when it is not 0 and its
    /// texture has more than two frames.
    pub framerate: f64,
    /// Pitch, yaw and roll in degrees, after the game's spawn swaps them: an env_sprite
    /// turns a yaw without roll into roll, and an env_sprite_oriented turns half way
    /// round.
    pub angles: DVec3,
    /// `GlowProxySize`: the radius around the origin that must be in sight for a glow to
    /// show.
    pub proxy: f64,
    /// `HDRColorScale`, which brightens the sprite in HDR.
    pub hdr_scale: f64,
    /// Named, and without the Start On flag: it stays hidden until something shows it.
    pub starts_off: bool,
    /// The entity's id, which sets apart the timing of its pulses and flickers.
    pub seed: u32,
}

/// The largest `scale` and `GlowProxySize` the game sends to its clients.
const MAX_SPRITE_SCALE: f64 = 64.0;

impl GameSprite {
    fn read(entity: &Entity) -> Self {
        let number = |key: &str| {
            entity
                .get(key)
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite())
        };
        let byte = |key: &str, default: u8| number(key).map_or(default, |value| value.clamp(0.0, 255.0) as u8);
        let color = entity
            .get("rendercolor")
            .map(|text| {
                let mut parts = text.split_whitespace().map(|part| part.parse::<f64>().unwrap_or(0.0));
                std::array::from_fn(|_| parts.next().unwrap_or(255.0).clamp(0.0, 255.0) as u8)
            })
            .unwrap_or([255; 3]);
        let mut angles = entity
            .get("angles")
            .and_then(parse_vec3)
            .or_else(|| number("angle").map(|yaw| DVec3::new(0.0, yaw, 0.0)))
            .unwrap_or(DVec3::ZERO);
        if entity.classname().eq_ignore_ascii_case("env_sprite_oriented") {
            angles.y = (angles.y + 180.0).rem_euclid(360.0);
        } else if angles.y != 0.0 && angles.z == 0.0 {
            angles = DVec3::new(angles.x, 0.0, angles.y);
        }
        let named = entity.get("targetname").is_some_and(|name| !name.trim().is_empty());
        let flags = number("spawnflags").unwrap_or(0.0) as i64;
        Self {
            mode: byte("rendermode", 0),
            fx: byte("renderfx", 0),
            color,
            amount: byte("renderamt", 255),
            scale: number("scale").unwrap_or(0.0).clamp(0.0, MAX_SPRITE_SCALE),
            framerate: number("framerate").unwrap_or(0.0),
            angles,
            proxy: number("GlowProxySize").unwrap_or(2.0).clamp(0.0, MAX_SPRITE_SCALE),
            hdr_scale: number("HDRColorScale").unwrap_or(1.0),
            starts_off: named && flags & 1 == 0,
            seed: entity.id().unwrap_or(0),
        }
    }
}

/// The box of a point entity without an FGD size, relative to its origin, as the
/// Half-Life 2 FGD gives it:
/// the standing player hull for spawn points and NPCs, a small cube otherwise.
fn point_entity_box(classname: &str) -> (DVec3, DVec3) {
    let classname = classname.to_ascii_lowercase();
    if classname.starts_with("info_player_") || classname.starts_with("npc_") {
        (DVec3::new(-16.0, -16.0, 0.0), DVec3::new(16.0, 16.0, 72.0))
    } else {
        let half = DVec3::splat(POINT_ENTITY_HALF_SIZE);
        (-half, half)
    }
}

/// Edge coordinates are rounded to this many steps per unit when removing shared edges.
const EDGE_QUANTIZE: f64 = 100.0;

/// How far in front of and behind its faces a click still picks an overlay or decal.
const DECAL_PICK_DEPTH: f64 = 1.0;
/// How far in front of and behind its letters a click still picks text standing in the
/// map.
const TEXT_PICK_DEPTH: f64 = 1.0;
/// The size of an `infodecal` whose texture is not known, in world units.
const DEFAULT_DECAL_SIZE: f64 = 64.0;
/// How many units nearer a face that squarely faces a point counts than one seen
/// edge-on, when looking for the face nearest to the point.
const FACING_BONUS: f64 = 0.01;
/// Faces must point this much the same way to carry one decal between them.
const DECAL_SAME_FACING: f64 = 0.99;

/// The size in world units of the picture each `infodecal` texture projects, by
/// [`decal_key`]; `None` for a material that has no texture.
pub type DecalSizes = HashMap<String, Option<DVec2>>;

/// The key of a material in [`DecalSizes`]: lower case with forward slashes.
pub fn decal_key(material: &str) -> String {
    material.trim().replace('\\', "/").to_ascii_lowercase()
}

/// What a mesh belongs to, and so what clicking it selects.
///
/// World brushes are selected one by one. Any part of an entity selects the whole entity,
/// like Hammer's default "groups" selection mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Owner {
    /// A world brush, by solid id.
    Solid(u32),
    /// A point or brush entity, by entity id.
    Entity(u32),
}

/// Half the side length, in pixels, of a selection handle.
pub const HANDLE_HALF_SIZE: f32 = 3.5;
/// How far beyond a drawn handle, in pixels, a press still grabs it.
pub const HANDLE_GRAB_PIXELS: f32 = 6.0;

/// An affine transform previewed on the selection while it is dragged: a move, a resize
/// from the handles, or a rotation, skew or gizmo drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Remap {
    pub matrix: DMat4,
}

impl Remap {
    /// Moves by `offset`.
    pub fn translate(offset: DVec3) -> Self {
        Self {
            matrix: DMat4::from_translation(offset),
        }
    }

    /// Stretches and shifts each axis so the box `from` lands on the box `to`. Along an
    /// axis where `from` is flat, points are only shifted.
    pub fn boxes(from: &Bounds, to: &Bounds) -> Self {
        let (from_size, to_size) = (from.size(), to.size());
        let scale = DVec3::select(
            from_size.cmpgt(DVec3::ZERO),
            to_size / from_size.max(DVec3::splat(f64::MIN_POSITIVE)),
            DVec3::ONE,
        );
        Self {
            matrix: DMat4::from_translation(to.min - from.min * scale) * DMat4::from_scale(scale),
        }
    }

    pub fn apply(&self, point: DVec3) -> DVec3 {
        self.matrix.transform_point3(point)
    }

    /// The same mapping as a matrix, to apply on top of a model's transform.
    pub fn matrix(&self) -> DMat4 {
        self.matrix
    }

    /// The box around a transformed box's eight corners.
    pub fn map_bounds(&self, bounds: &Bounds) -> Bounds {
        let mut mapped = Bounds::EMPTY;
        for corner in 0..8 {
            let pick = |bit: usize, axis: usize| {
                if corner & bit == 0 {
                    bounds.min[axis]
                } else {
                    bounds.max[axis]
                }
            };
            mapped.add_point(self.apply(DVec3::new(pick(1, 0), pick(2, 1), pick(4, 2))));
        }
        mapped
    }
}

/// Temporary shapes drawn on top of the map while a tool is in use.
#[derive(Clone, Debug, Default)]
pub struct Overlay {
    /// Where selected meshes are drawn while being moved or resized.
    pub transform: Option<Remap>,
    /// Whether letting go of the drag will clone the selection rather than move it, so
    /// the originals stay drawn where they are.
    pub cloning: bool,
    /// The block tool's box, waiting for Enter.
    pub block: Option<Bounds>,
    /// The boxes of the map's cordons: the ones in effect, or all of them while the
    /// Cordon tool is editing.
    pub cordons: Vec<CordonOutline>,
    /// A selection rectangle being dragged in one 2D view, as two world corners.
    pub marquee: Option<(Axis2D, DVec2, DVec2)>,
    /// The box that gets resize handles in the 2D views: the selection or the pending block.
    pub handles: Option<Bounds>,
    /// The entity tool's position for a new entity, waiting for Enter.
    pub entity: Option<DVec3>,
    /// The origin picked for Propper's model, shown while its window has it in use.
    pub origin_mark: Option<DVec3>,
    /// Faces selected with the texture tool are drawn without their red tint.
    pub hide_face_mask: bool,
    /// What the selection's handles do in the 2D views.
    pub handle_mode: crate::transform::HandleMode,
    /// Where rotations turn around, when placed away from the selection's centre.
    pub pivot: Option<DVec3>,
    /// The clipping tool's points, plane and the pieces it would keep.
    pub clip: Option<crate::clipper::ClipOverlay>,
    /// Edges of the camera an MCP agent looks through, drawn in the window's views while
    /// the agent works in the same tab in its own view. Empty when there is none.
    pub agent_camera: Vec<[DVec3; 2]>,
    /// The 3D view's camera, drawn in the 2D views when Mallet Options > Viewports shows
    /// it there. `None` when it is hidden.
    pub view_camera: Option<CameraPreview>,
    /// The picture the Overlay or Decal tool would place under the cursor, or the overlay
    /// being dragged to size, shown in the 3D views before the mouse button makes it real.
    pub picture: Option<PictureGhost>,
    /// The entity the Entity tool would make under the cursor, shown in the 3D views
    /// before a click makes it real.
    pub entity_ghost: Option<EntityGhost>,
    /// The outlines of the brush faces the selected overlay lists, with a line to each
    /// from the overlay's origin, drawn in the 3D views.
    pub listed_faces: Vec<[DVec3; 2]>,
}

/// An entity a tool is about to make, drawn where it would stand: its box, a cross on its
/// origin, and its model once that is loaded.
#[derive(Clone, Debug)]
pub struct EntityGhost {
    /// Where the entity's origin would be.
    pub origin: DVec3,
    /// The box the entity would be drawn with: its model's once that is loaded, and its
    /// class's until then and for a class that shows no model.
    pub bounds: Bounds,
    /// The entity's model where it would stand, once the model is loaded.
    pub model: Option<ModelInstance>,
}

impl EntityGhost {
    /// What `entity`, which need not be in the map, would be drawn as. `None` for an
    /// entity without an origin.
    pub fn of(entity: &Entity, game_data: Option<&GameData>, models: &ModelCache) -> Option<Self> {
        let class = game_data.and_then(|data| data.class(entity.classname()));
        let mesh = point_mesh(entity, class, models, DVec3::ONE)?;
        Some(Self {
            origin: entity.origin()?,
            bounds: mesh.bounds,
            model: mesh.model,
        })
    }

    /// Whether an entity is set down on a surface by its origin and not by its box: a
    /// decal and an overlay lie in the face they are put on.
    pub fn rests_on_origin(entity: &Entity) -> bool {
        is_overlay(entity) || is_decal(entity)
    }

    /// The lines that outline the ghost: its box and the cross on its origin.
    pub fn edges(&self) -> Vec<[DVec3; 2]> {
        let mut edges = box_edges(&self.bounds);
        edges.extend(entity_marker_edges(self.origin));
        edges
    }
}

/// A picture a tool is about to place on brush faces, drawn faded where it would go.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureGhost {
    pub material: String,
    /// The picture's pieces on the brush faces it would lie on.
    pub pieces: Vec<Piece>,
    /// The corners of the picture's quad.
    pub quad: [DVec3; 4],
    /// The length of each side of the quad on its own plane, from each corner to the
    /// next, which a quad drawn over a displacement no longer shows.
    pub sides: [f64; 4],
    /// Whether the quad's outline is drawn too, as while the picture is dragged to size.
    /// A view without textures always draws it, having nothing else to show.
    pub outlined: bool,
}

impl PictureGhost {
    /// The edges of the picture's quad.
    pub fn edges(&self) -> [[DVec3; 2]; 4] {
        std::array::from_fn(|index| [self.quad[index], self.quad[(index + 1) % 4]])
    }
}

/// Where the 3D view's camera stands and what it sees, for drawing it in the 2D views.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPreview {
    pub position: DVec3,
    /// The way the camera looks, of unit length.
    pub forward: DVec3,
    /// Horizontal field of view in degrees.
    pub fov: f64,
    /// Width over height of the 3D view's picture.
    pub aspect: f64,
    /// How far ahead of the camera its view pyramid reaches, in world units.
    pub length: f64,
}

impl CameraPreview {
    /// The edges of the camera's view pyramid.
    pub fn edges(&self) -> Vec<[DVec3; 2]> {
        camera_frustum_edges(self.position, self.forward, self.fov, self.aspect, self.length)
    }
}

impl Overlay {
    /// Whether the selection is drawn only where a drag is taking it, leaving nothing
    /// where it started. A clone drag keeps the originals in view.
    pub fn hides_selection(&self) -> bool {
        self.transform.is_some() && !self.cloning
    }
}

/// Half-size of the marker the entity tool draws where a new entity will go.
const ENTITY_MARKER_HALF_SIZE: f64 = 8.0;
/// Colour of the marker that shows where an MCP agent's camera is.
pub const AGENT_CAMERA_COLOR: Color32 = Color32::from_rgb(230, 110, 255);

/// The colour of the marker at the origin picked for Propper's model.
pub const ORIGIN_MARK_COLOR: Color32 = Color32::from_rgb(255, 210, 60);
/// Colour of the axis drawn at each selected prop model's origin.
pub const MODEL_ORIGIN_COLOR: Color32 = Color32::from_rgb(255, 220, 0);
/// How far a model origin's axis reaches in the 3D view, in world units.
pub const MODEL_ORIGIN_LENGTH: f64 = 16.0;
/// Colour of the prop model wireframes the 2D views can show.
pub const MODEL_WIRE_COLOR: Color32 = Color32::from_rgb(0, 220, 255);
/// How far in front of a camera marker its view pyramid reaches, in world units.
const CAMERA_MARKER_DEPTH: f64 = 64.0;
/// Half-size of the box drawn where a camera marker stands.
const CAMERA_MARKER_HALF_SIZE: f64 = 6.0;
/// Height of a camera marker's view pyramid as a share of its width.
const CAMERA_MARKER_ASPECT: f64 = 0.6;

/// The edges of a camera drawn into the views: a small box where it stands, a pyramid
/// as wide as its field of view towards where it looks, and a tick on the pyramid's top
/// edge that shows which way is up.
pub fn camera_marker_edges(position: DVec3, forward: DVec3, fov_degrees: f64) -> Vec<[DVec3; 2]> {
    let half = DVec3::splat(CAMERA_MARKER_HALF_SIZE);
    let mut edges = box_edges(&Bounds {
        min: position - half,
        max: position + half,
    });
    edges.extend(camera_frustum_edges(
        position,
        forward,
        fov_degrees,
        1.0 / CAMERA_MARKER_ASPECT,
        CAMERA_MARKER_DEPTH,
    ));
    edges
}

/// The edges of a camera's view pyramid: lines from `position` to the corners of a
/// picture `depth` units ahead, as wide as the horizontal field of view and `aspect`
/// times narrower than tall, with a tick on its top edge that shows which way is up.
pub fn camera_frustum_edges(
    position: DVec3,
    forward: DVec3,
    fov_degrees: f64,
    aspect: f64,
    depth: f64,
) -> Vec<[DVec3; 2]> {
    let mut edges = Vec::with_capacity(10);
    let forward = forward.normalize_or(DVec3::X);
    let right = forward.cross(DVec3::Z).normalize_or(DVec3::Y);
    let up = right.cross(forward);
    let half_width = depth * (fov_degrees.clamp(1.0, 170.0).to_radians() * 0.5).tan();
    let half_height = half_width / aspect.clamp(0.1, 10.0);
    let centre = position + forward * depth;
    let corners = [(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)]
        .map(|(x, y)| centre + right * (half_width * x) + up * (half_height * y));
    for (index, corner) in corners.iter().enumerate() {
        edges.push([position, *corner]);
        edges.push([*corner, corners[(index + 1) % 4]]);
    }
    let peak = centre + up * (half_height + half_width * 0.4);
    edges.push([corners[0], peak]);
    edges.push([peak, corners[1]]);
    edges
}

/// The edges of the entity tool's marker: a small box around the point with a cross
/// through it, so it is visible from any side.
pub fn entity_marker_edges(point: DVec3) -> Vec<[DVec3; 2]> {
    let half = DVec3::splat(ENTITY_MARKER_HALF_SIZE);
    let mut edges = box_edges(&Bounds {
        min: point - half,
        max: point + half,
    });
    for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
        let arm = axis * ENTITY_MARKER_HALF_SIZE * 2.0;
        edges.push([point - arm, point + arm]);
    }
    edges
}

/// The edges of the axis drawn at a model's origin: one line `length` long along each
/// of the model's own forward, left and up directions, whatever its `modelscale`.
pub fn model_origin_edges(transform: DMat4, length: f64) -> Vec<[DVec3; 2]> {
    let origin = transform.w_axis.truncate();
    [transform.x_axis, transform.y_axis, transform.z_axis]
        .into_iter()
        .map(|axis| [origin, origin + axis.truncate().normalize_or_zero() * length])
        .collect()
}

/// Every distinct edge of a model's triangles, in the model's own space. Edges that
/// several triangles share, or that run along a seam where vertices are split for their
/// texture coordinates, appear once.
pub fn model_wire_edges(model: &Model) -> Vec<[DVec3; 2]> {
    let point = |index: u32| model.vertices.get(index as usize).map(|vertex| vertex.position);
    let mut seen = HashSet::new();
    let mut edges = Vec::new();
    for mesh in &model.meshes {
        for triangle in mesh.indices.as_chunks::<3>().0 {
            for (a, b) in [(triangle[0], triangle[1]), (triangle[1], triangle[2]), (triangle[2], triangle[0])] {
                let (Some(a), Some(b)) = (point(a), point(b)) else {
                    continue;
                };
                let (key_a, key_b) = (a.map(f32::to_bits), b.map(f32::to_bits));
                if key_a == key_b || !seen.insert(if key_a < key_b { (key_a, key_b) } else { (key_b, key_a) }) {
                    continue;
                }
                edges.push([DVec3::from(a.map(f64::from)), DVec3::from(b.map(f64::from))]);
            }
        }
    }
    edges
}

/// A model's own edges, with the address of the model they were made from, so a model
/// loaded again is read again.
type LocalWires = (usize, Arc<[[DVec3; 2]]>);

/// Prop models to draw as wireframes: where each copy of a model stands, by model key.
pub type WireGroups = BTreeMap<String, Vec<DMat4>>;

/// The prop model wireframes the 2D views can show.
///
/// Each model's own edges are made once, and every prop showing it is only a transform,
/// so the views draw each model's edges once per prop instead of keeping a copy of every
/// edge in world space: a city map's props come to some fifteen million edges. The
/// lists change only with the map and the loaded models, and while a drag hides the
/// selection, with the selection; the dragged models are kept apart, where the drag
/// puts them.
#[derive(Default)]
pub struct ModelWires {
    /// Each loaded model's own edges by model key.
    local: HashMap<String, LocalWires>,
    /// Changes whenever a model's own edges are made again, as when the model was loaded
    /// again, so what was drawn from the old edges is drawn anew.
    pub edges_version: u64,
    /// The [`Self::edges_version`] that [`Self::still`] was last worked out with.
    still_edges: u64,
    /// What [`Self::still`] was last worked out from.
    still_input: u64,
    /// Changes whenever [`Self::still`] does, and only then.
    pub still_key: u64,
    /// The models drawn where they stand: every one, or every one but the selected ones
    /// while a drag hides the selection.
    pub still: Arc<WireGroups>,
    /// What [`Self::moving`] was built from; changes whenever it does.
    pub moving_key: u64,
    /// The selected models where the current drag puts them; empty when nothing is
    /// being dragged.
    pub moving: WireGroups,
    /// Whether the lists have been built at least once.
    built: bool,
}

impl ModelWires {
    /// Rebuilds whichever lists no longer match `scene`, `models` and `overlay`.
    pub fn update(&mut self, scene: &Scene, models: &ModelCache, overlay: &Overlay) {
        let loaded = models.values().filter(|model| model.is_some()).count();
        let hiding = overlay.hides_selection();
        let key = |value: &dyn Fn(&mut DefaultHasher)| {
            let mut hasher = DefaultHasher::new();
            value(&mut hasher);
            hasher.finish()
        };
        let still_input = key(&|hasher| {
            (scene.geometry_generation, loaded, hiding, scene.key_2d()).hash(hasher);
            if scene.key_2d().is_some() {
                scene.selection_generation.hash(hasher);
            }
            if hiding {
                scene.selection_generation.hash(hasher);
            }
        });
        let moving_key = key(&|hasher| {
            (scene.geometry_generation, loaded, scene.selection_generation).hash(hasher);
            if let Some(remap) = &overlay.transform {
                for value in remap.matrix.to_cols_array() {
                    value.to_bits().hash(hasher);
                }
            }
        });
        if !self.built || still_input != self.still_input {
            let standing = scene.meshes_2d().filter(|mesh| !(hiding && mesh.selected));
            let still = self.groups(standing, models, |mesh| mesh.model.as_ref().map(|model| model.transform));
            if !self.built || still != *self.still || self.still_edges != self.edges_version {
                self.still = Arc::new(still);
                self.still_key = next_generation();
                self.still_edges = self.edges_version;
            }
            self.still_input = still_input;
        }
        if !self.built || moving_key != self.moving_key {
            self.moving = if overlay.transform.is_some() {
                let selected = scene.meshes.iter().filter(|mesh| mesh.selected);
                self.groups(selected, models, |mesh| mesh.model_transform(overlay, true))
            } else {
                WireGroups::new()
            };
            self.moving_key = moving_key;
        }
        self.built = true;
    }

    /// The model `key`'s own edges, with the address of the model they were made from,
    /// which changes when the model is loaded again.
    pub fn edges(&self, key: &str) -> Option<(usize, &Arc<[[DVec3; 2]]>)> {
        self.local.get(key).map(|(address, edges)| (*address, edges))
    }

    /// The edges of every model in `groups`, placed in the world.
    pub fn world_edges(&self, groups: &WireGroups) -> Vec<[DVec3; 2]> {
        let mut edges = Vec::new();
        for (key, transforms) in groups {
            let Some((_, local)) = self.edges(key) else {
                continue;
            };
            for transform in transforms {
                edges.extend(
                    local
                        .iter()
                        .map(|[a, b]| [transform.transform_point3(*a), transform.transform_point3(*b)]),
                );
            }
        }
        edges
    }

    /// Where the models `meshes` show stand, each placed by `transform`, making the
    /// edges of any model not seen before.
    fn groups<'a>(
        &mut self,
        meshes: impl Iterator<Item = &'a WireMesh>,
        models: &ModelCache,
        transform: impl Fn(&WireMesh) -> Option<DMat4>,
    ) -> WireGroups {
        let mut placed: HashMap<&'a str, Option<Vec<DMat4>>> = HashMap::new();
        for mesh in meshes {
            let (Some(instance), Some(transform)) = (&mesh.model, transform(mesh)) else {
                continue;
            };
            let key = instance.key.as_str();
            let list = match placed.get_mut(key) {
                Some(list) => list,
                None => {
                    let drawn = self.has_edges(key, models);
                    placed.entry(key).or_insert(drawn.then(Vec::new))
                }
            };
            if let Some(list) = list {
                list.push(transform);
            }
        }
        placed
            .into_iter()
            .filter_map(|(key, list)| Some((key.to_owned(), list?)))
            .collect()
    }

    /// Whether the model `key` is loaded and has edges to draw, making them when it was
    /// not seen before or was loaded again.
    fn has_edges(&mut self, key: &str, models: &ModelCache) -> bool {
        let Some(Some(model)) = models.get(key) else {
            return false;
        };
        let address = Arc::as_ptr(model) as usize;
        if self.local.get(key).is_none_or(|(built, _)| *built != address) {
            self.local
                .insert(key.to_owned(), (address, model_wire_edges(model).into()));
            self.edges_version = next_generation();
        }
        !self.local[key].1.is_empty()
    }
}

impl WireMesh {
    /// Whether this is a brush with displacements, which then draws only them.
    pub fn is_displaced(&self) -> bool {
        self.faces.iter().any(|face| face.displacement.is_some())
    }

    /// Where this mesh's prop model sits after the current overlay moves it: the model's
    /// transform, or `None` when the mesh shows no model or `helpers` is off and the
    /// model is an editor helper.
    pub fn model_transform(&self, overlay: &Overlay, helpers: bool) -> Option<DMat4> {
        let instance = self.model.as_ref().filter(|instance| helpers || !instance.helper)?;
        let (_, remap) = self.appearance(overlay);
        Some(remap.map_or(instance.transform, |remap| remap.matrix() * instance.transform))
    }

    /// The model this mesh waits for, by its key in the [`ModelCache`].
    pub fn awaited_model(&self) -> Option<&str> {
        self.awaited.as_deref().map(|awaited| awaited.instance.key.as_str())
    }

    /// This mesh with the model it waits for, or as the box of an entity without one when
    /// the model could not be loaded. `None` when it waits for none or the model has not
    /// arrived.
    fn with_awaited(&self, models: &ModelCache) -> Option<Self> {
        let awaited = self.awaited.as_deref()?;
        let arrived = models.get(&awaited.instance.key)?;
        let mut mesh = self.clone();
        mesh.awaited = None;
        match arrived {
            Some(model) => mesh.show_model(awaited.instance.clone(), awaited.hull, model),
            None => {
                mesh.faces = box_faces(&mesh.bounds);
                mesh.sprite = awaited.sprite.clone();
            }
        }
        Some(mesh)
    }

    /// Makes this the mesh of an entity that shows `model`: outlined, clicked and measured
    /// by the model's box, turned with it, or by `hull` where the entity's class has one.
    fn show_model(&mut self, instance: ModelInstance, hull: Option<Bounds>, model: &Model) {
        let local = Bounds {
            min: DVec3::from_array(model.min.map(f64::from)),
            max: DVec3::from_array(model.max.map(f64::from)),
        };
        let place = |point: DVec3| instance.transform.transform_point3(point);
        let (edges, bounds) = match hull {
            Some(bounds) => (box_edges(&bounds), bounds),
            None => {
                let edges: Vec<[DVec3; 2]> = box_edges(&local)
                    .into_iter()
                    .map(|[a, b]| [place(a), place(b)])
                    .collect();
                let mut bounds = Bounds::EMPTY;
                for point in edges.iter().flatten() {
                    bounds.add_point(*point);
                }
                (edges, bounds)
            }
        };
        self.edges = edges;
        self.faces = Vec::new();
        self.planes = box_planes(&bounds);
        self.bounds = bounds;
        self.geometry_bounds = bounds;
        self.sprite = None;
        self.model = Some(instance);
    }

    /// What [`Scene::patch`] leaves where a mesh was taken out: nothing to draw, pick
    /// or select, in a place that keeps the meshes after it where they are.
    fn hole() -> Self {
        Self {
            color: DEFAULT_COLOR,
            edges: Vec::new(),
            faces: Vec::new(),
            bounds: Bounds::EMPTY,
            geometry_bounds: Bounds::EMPTY,
            planes: Vec::new(),
            owner: None,
            solid: None,
            selected: false,
            model: None,
            awaited: None,
            sprite: None,
            text: None,
            origin: None,
            first_face: None,
            shadowless: false,
            decal: false,
            instanced: false,
        }
    }

    /// Whether this is a [`WireMesh::hole`].
    fn is_hole(&self) -> bool {
        self.owner.is_none() && self.bounds.is_empty()
    }

    /// Whether selecting `owner` covers this mesh: it is the owner, or a solid it draws.
    pub fn selects(&self, owner: Owner) -> bool {
        self.owner == Some(owner) || matches!(owner, Owner::Solid(id) if self.solid == Some(id))
    }

    /// Colour to draw this mesh with and where to move it, given the current overlay.
    pub fn appearance(&self, overlay: &Overlay) -> (Color32, Option<Remap>) {
        if self.selected {
            (crate::style::current().selection, overlay.transform)
        } else {
            (self.color, None)
        }
    }

    /// The mesh bounds after an optional remap.
    pub fn mapped_bounds(&self, remap: Option<&Remap>) -> Bounds {
        match remap {
            Some(remap) => remap.map_bounds(&self.bounds),
            None => self.bounds,
        }
    }

    /// The geometry bounds after an optional remap.
    pub fn mapped_geometry_bounds(&self, remap: Option<&Remap>) -> Bounds {
        match remap {
            Some(remap) => remap.map_bounds(&self.geometry_bounds),
            None => self.geometry_bounds,
        }
    }
}

/// One polygon of a brush or point entity box, for the textured 3D view.
#[derive(Clone)]
pub struct SceneFace {
    /// The face's material, or `None` for point entity boxes drawn in a flat colour.
    pub material: Option<String>,
    /// Convex polygon in winding order.
    pub vertices: Vec<DVec3>,
    /// Outward unit normal.
    pub normal: DVec3,
    pub uaxis: TexAxis,
    pub vaxis: TexAxis,
    /// The brush side this face shows, by id, so the texture tool can pick and edit it.
    pub side: Option<u32>,
    /// The brush the side belongs to.
    pub solid: Option<u32>,
    /// Whether the texture tool has this face selected.
    pub selected: bool,
    /// Units per luxel of the face's lightmap (the side's `lightmapscale`).
    pub lightmap_scale: f64,
    /// A piece of an overlay or decal: its texture axes give coordinates from 0 to 1
    /// across the picture whatever the texture's size, and it is drawn over the brush
    /// face it lies on, blended by the picture's alpha, without a lightmap of its own.
    pub decal: bool,
    /// The surface of a displacement face, which is drawn and picked in place of the flat
    /// polygon in `vertices`. Its texture coordinates come from where each vertex sits on
    /// the flat face, as the game's do.
    pub displacement: Option<Arc<Surface>>,
}

impl SceneFace {
    /// The face's edges: its displacement's triangles, or its polygon's sides.
    pub fn edges(&self) -> Vec<[DVec3; 2]> {
        match &self.displacement {
            Some(surface) => surface.edges(),
            None => {
                let count = self.vertices.len();
                (0..count)
                    .map(|index| [self.vertices[index], self.vertices[(index + 1) % count]])
                    .collect()
            }
        }
    }
}

/// A face hit by a ray, for the texture tool.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceHit {
    pub side: u32,
    pub solid: u32,
    /// Where the ray met the face.
    pub point: DVec3,
}

/// A brush face a ray hit, with the mesh it belongs to.
pub struct SurfaceHit<'a> {
    pub mesh: &'a WireMesh,
    pub face: &'a SceneFace,
    /// Where the ray met the face.
    pub point: DVec3,
    /// The face's outward normal there, a displacement's where it is sculpted.
    pub normal: DVec3,
}

/// Where a ray lands on what stands in the map, for setting objects down there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Landing {
    /// Where the ray met the surface.
    pub point: DVec3,
    /// The surface's outward unit normal there, on the side the ray came from.
    pub normal: DVec3,
    /// Whether the surface is a brush face, of the map or placed by an instance, rather
    /// than a triangle of a prop or the box of a point entity.
    pub brush: bool,
}

/// The cache key for a model path: lower case with forward slashes.
pub fn model_key(path: &str) -> String {
    path.trim().replace('\\', "/").to_ascii_lowercase()
}

/// The look of its model an entity shows, as the game shows it: the skin family its
/// `skin` key picks, the body groups its `body` (or `SetBodyGroup`) key packs, which
/// is the first choice of every group when it has none, with the handle the `hardware` key
/// of a `prop_door_rotating` picks in the second group whatever `body` says, and the pose of the sequence its
/// `DefaultAnim` key names, or else its `sequence` key numbers, which is the first
/// sequence's when it has neither, at the point of it its `cycle` key gives.
pub fn entity_variant(entity: &Entity) -> ModelVariant {
    let number = |key: &str| entity.get(key).and_then(|value| value.trim().parse::<u32>().ok());
    let named = entity
        .get("DefaultAnim")
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| !name.is_empty() && !name.contains('#'));
    let cycle = entity
        .get("cycle")
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|cycle| cycle.is_finite())
        .map_or(0, |cycle| (cycle.clamp(0.0, 1.0) * 1000.0).round() as u16);
    let body = number("body").or_else(|| number("SetBodyGroup")).unwrap_or(0);
    let hardware = entity
        .classname()
        .eq_ignore_ascii_case("prop_door_rotating")
        .then(|| number("hardware").unwrap_or(0))
        .filter(|hardware| *hardware != 0 || body != 0);
    ModelVariant {
        skin: number("skin").unwrap_or(0) as usize,
        body: Some(body),
        hardware,
        sequence: named.or_else(|| number("sequence").filter(|index| *index != 0).map(|index| index.to_string())),
        cycle,
    }
}

/// The cache key for a model in one look: the path's [`model_key`], followed by
/// `#skin=N`, `#body=N`, `#hardware=N`, `#anim=NAME` and `#cycle=N` when they are not the default.
pub fn variant_key(path: &str, variant: &ModelVariant) -> String {
    let mut key = model_key(path);
    if variant.skin != 0 {
        key.push_str(&format!("#skin={}", variant.skin));
    }
    if let Some(body) = variant.body.filter(|body| *body != 0) {
        key.push_str(&format!("#body={body}"));
    }
    if let Some(hardware) = variant.hardware {
        key.push_str(&format!("#hardware={hardware}"));
    }
    if let Some(sequence) = &variant.sequence {
        key.push_str(&format!("#anim={sequence}"));
    }
    if variant.cycle != 0 {
        key.push_str(&format!("#cycle={}", variant.cycle));
    }
    key
}

/// The model path and look a [`variant_key`] names.
pub fn split_variant_key(key: &str) -> (&str, ModelVariant) {
    let mut parts = key.split('#');
    let path = parts.next().unwrap_or_default();
    let mut variant = ModelVariant {
        skin: 0,
        body: Some(0),
        hardware: None,
        sequence: None,
        cycle: 0,
    };
    for part in parts {
        match part.split_once('=') {
            Some(("skin", value)) => variant.skin = value.parse().unwrap_or(0),
            Some(("body", value)) => variant.body = Some(value.parse().unwrap_or(0)),
            Some(("hardware", value)) => variant.hardware = value.parse().ok(),
            Some(("anim", value)) => variant.sequence = Some(value.to_owned()),
            Some(("cycle", value)) => variant.cycle = value.parse().unwrap_or(0),
            _ => {}
        }
    }
    (path, variant)
}

/// The cache key of the model an entity shows, in the look it shows it in.
pub fn entity_model_key(entity: &Entity, class: Option<&EntityClass>) -> Option<String> {
    entity_model(entity, class).map(|path| variant_key(path, &entity_variant(entity)))
}

/// A prop entity's model placed in the world.
#[derive(Clone, Debug)]
pub struct ModelInstance {
    /// Key into the [`ModelCache`].
    pub key: String,
    /// Model space to world: origin, then angles, then `modelscale`.
    pub transform: DMat4,
    /// Whether the model blocks light in the lighting preview: a prop's own model does
    /// unless `disableshadows` is set, while the editor models FGD classes show, such as
    /// a projected texture's lamp, are not in the game and do not.
    pub casts_shadows: bool,
    /// An editor model from the FGD class, such as an AI node's cube, rather than the
    /// entity's own model.
    pub helper: bool,
    /// The prop's `fademaxdist`: past this distance from the camera the game no longer
    /// draws it. Zero when it never fades.
    pub fade_max: f32,
}

/// What an entity whose model is still loading shows once it is there.
#[derive(Clone, Debug)]
pub struct AwaitedModel {
    instance: ModelInstance,
    /// The box of the entity's class, which an editor model is outlined by in place of
    /// its own.
    hull: Option<Bounds>,
    /// The sprite shown when the model turns out not to load.
    sprite: Option<Sprite>,
}

/// The geometry of one brush or point entity.
#[derive(Clone)]
pub struct WireMesh {
    pub color: Color32,
    pub edges: Vec<[DVec3; 2]>,
    /// Polygons for the textured 3D view.
    pub faces: Vec<SceneFace>,
    /// Everything the mesh draws, displaced surfaces included, which culling and the
    /// first test of a 2D outline click use.
    pub bounds: Bounds,
    /// The box the mesh is selected, moved and snapped by, as in Hammer: for a brush, the
    /// box of its own faces, leaving out the displacements sculpted on them, which can
    /// reach outside it; for everything else, the same as `bounds`.
    pub geometry_bounds: Bounds,
    /// Planes enclosing the mesh, used for 3D picking.
    pub planes: Vec<Plane>,
    /// `None` when the brush or entity has no id and cannot be selected.
    pub owner: Option<Owner>,
    /// The id of the brush this mesh draws, world or entity alike. Solids mode selects by
    /// it, where `owner` would select the whole entity.
    pub solid: Option<u32>,
    pub selected: bool,
    /// The prop model drawn for this entity in the 3D view, instead of `faces`.
    pub model: Option<ModelInstance>,
    /// The model this entity shows once it has loaded. Until then the mesh is a box
    /// without faces, so the 3D view need not build its cached faces again when the model
    /// takes the box's place.
    pub awaited: Option<Box<AwaitedModel>>,
    /// The sprite drawn for this point entity in the 3D view. Once its texture loads, the
    /// sprite replaces the entity's flat box, the way Hammer shows lights, sounds and cube
    /// maps.
    pub sprite: Option<Sprite>,
    /// The text this entity shows standing in the map. The mesh is the rectangle around
    /// it, and the 3D view draws the letters in place of a box.
    pub text: Option<WorldText>,
    /// The origin of a point entity, which moves snap to the grid instead of the
    /// corner of its box, as in Hammer.
    pub origin: Option<DVec3>,
    /// The number of the first of `faces` among all the scene's faces, counting mesh by
    /// mesh, so a renderer can keep data for each face; `None` for meshes made outside
    /// [`Scene::build`].
    pub first_face: Option<u32>,
    /// A brush entity told not to cast shadows, whose faces let light through in the
    /// lighting preview.
    pub shadowless: bool,
    /// The picture of an overlay or decal on brush faces. As in Hammer++, clicks and
    /// boxes pick the entity by its node, not its picture, except with the Overlay and
    /// Decal tools; the texture tool and tools that look for a surface see through it too.
    pub decal: bool,
    /// Part of what a `func_instance` places: shown, lit and picked as the instance
    /// entity that owns it, but not part of the map, so it has no brush or side ids of
    /// its own and nothing edits it.
    pub instanced: bool,
}

/// Everything the viewports draw.
#[derive(Default)]
pub struct Scene {
    pub meshes: Vec<WireMesh>,
    /// The boxes of the map's cordons that are in effect. While there are any, brushes
    /// and entities outside all of them have no mesh, so they are neither drawn nor
    /// picked, as in Hammer.
    pub cordon: Vec<Bounds>,
    /// Changes whenever the geometry changes, so renderers know when to rebuild cached
    /// buffers.
    pub geometry_generation: u64,
    /// Changes whenever the selection changes.
    pub selection_generation: u64,
    pub bounds: Bounds,
    pub solid_count: usize,
    pub entity_count: usize,
    /// Recent changes that only touched some meshes, oldest first, so a renderer that
    /// has drawn generation `from` of one can follow the chain to the current
    /// generation and update just those meshes.
    pub retextures: Vec<Retexture>,
    /// The map's lights, sky, fog and glows, for the lighting preview.
    pub lighting: MapLighting,
    /// The number the next new face gets: one more than the highest
    /// [`WireMesh::first_face`] numbering in use.
    next_face: u32,
    /// The map's soundscape entities and ambient sounds, for the sound preview.
    pub sounds: MapSounds,
    /// The map's `func_smokevolume` entities, which the 3D view fills with smoke.
    pub smoke: Vec<SmokeVolume>,
    /// The map's `info_particle_system` entities, and after them those its instances
    /// place.
    pub particles: Vec<ParticleEntity>,
    /// The sizes the map gives its scalable props as it starts.
    scales: SpawnScales,
    /// The particle systems the map's instances place, which [`Scene::particles`] holds
    /// as well.
    instance_particles: Vec<ParticleEntity>,
    /// The lights, glows and beams the map's instances place, which [`Scene::lighting`]
    /// holds as well.
    instance_lighting: Vec<PlacedLighting>,
    /// The soundscapes, triggers and ambient sounds the map's instances place, each
    /// noting its instance entity, which [`Scene::sounds`] holds as well.
    instance_sounds: MapSounds,
    /// The entities the lights, sounds, smoke and ropes were last read with that any of
    /// them may have read, by id: all but those [`read_by_none`] names.
    read_entities: HashSet<u32>,
    /// The ids of the instance entities that place meshes in the scene.
    instance_owners: HashSet<u32>,
    /// What each instance entity places, by its id.
    pub instance_info: HashMap<u32, InstanceInfo>,
    /// What kept any of the map's instances from showing.
    pub instance_problems: Vec<InstanceProblem>,
    /// The [`crate::instances::InstanceLibrary::generation`] the instances were placed
    /// from.
    pub instances_read: u64,
    /// The [`ModelCache::generation`] the meshes show the models of.
    models_seen: u64,
    /// Which meshes the 2D views show and let be clicked, while they show only what the
    /// 3D camera sees; `None` shows everything.
    pub only_2d: Option<Seen2D>,
    /// Leaves brushes with displacements out of the 2D views and their picking, unless
    /// they are selected.
    pub hide_displacements_2d: bool,
    /// The vertices left out of the displacements beside coarser neighbours.
    seams: Seams,
    /// The side ids and bounds of the displaced brushes [`Scene::retexture`] changed,
    /// whose pictures [`Scene::recut_pictures`] has yet to cut again.
    reshaped: (HashSet<u32>, Vec<Bounds>),
}

/// What [`Scene::join_displacements`] last found: the vertices left out of each
/// displacement of the scene, in order.
#[derive(Default)]
struct Seams {
    /// Stands for the corners and powers of the displacements, which alone decide it.
    key: u64,
    left_out: Vec<Vec<usize>>,
    /// Where the displacements' edges meet.
    meetings: Vec<Meeting>,
}

/// The meshes of a scene the 2D views show while they show only what the 3D camera sees.
pub struct Seen2D {
    /// Stands for everything `shown` was worked out from, so it is only worked out again
    /// when some of that changes.
    pub input: u64,
    /// Changes with `shown`, for what is cached by it.
    key: u64,
    /// The geometry generation of the scene `shown` is about.
    generation: u64,
    /// One answer per mesh of the scene, in order.
    shown: Vec<bool>,
}

impl Seen2D {
    pub fn new(input: u64, generation: u64, shown: Vec<bool>) -> Self {
        let mut hasher = DefaultHasher::new();
        (generation, &shown).hash(&mut hasher);
        Self {
            input,
            key: hasher.finish(),
            generation,
            shown,
        }
    }
}

/// What one instance entity places in the scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstanceInfo {
    /// The maps it reads, its own first, then those of the instances inside it.
    pub files: Vec<std::path::PathBuf>,
    pub solids: usize,
    /// The entities it places, the instances inside it left out.
    pub entities: usize,
    pub lights: usize,
}

/// One step of [`Scene::retextures`]: these meshes changed from `from` to `to`.
#[derive(Debug, Clone)]
pub struct Retexture {
    pub from: u64,
    pub to: u64,
    pub meshes: Vec<usize>,
    /// Each mesh's bounds before the change, in the order of `meshes`, so a renderer
    /// also rebuilds where a reshaped mesh was; empty for a mesh that is new or had no
    /// faces to draw there.
    pub previous: Vec<Bounds>,
    /// Where each mesh was before the change, in the order of `meshes`, whether it had
    /// faces to draw or not: a prop has none of its own, yet its shadow has to leave
    /// the place it stood at. Empty for a mesh that is new.
    pub places: Vec<Bounds>,
    /// The meshes beside changed displacements of which only the normals shared along the
    /// edges changed ([`Surface::joined_normal`]). Only `$seamless_scale` materials show it.
    pub joined: Vec<usize>,
}

/// How many retexture steps a scene remembers; a renderer further behind rebuilds all.
const MAX_RETEXTURES: usize = 64;

/// The lighting of one map an instance places.
struct PlacedLighting {
    /// The instance entity, which owns the lights.
    owner: u32,
    /// Which of the instance's maps it is: 0 for its own, higher for one inside it.
    part: usize,
    lighting: MapLighting,
}

impl Scene {
    /// Builds wireframes for every visible brush and point entity in the map.
    ///
    /// World brushes use their own editor colour; brushes of brush entities use the
    /// entity's colour, matching Hammer's 2D views. Entities with a loaded `model` get the
    /// model, outlined by its rotated bounding box; others get the box their FGD class
    /// gives, or a small box. Point entities without their own colour use the class's.
    /// Overlays and decals also get their picture, cut to the brush faces it lies on;
    /// `decals` gives the size of each decal texture.
    pub fn build(vmf: &Vmf, models: &ModelCache, game_data: Option<&GameData>, decals: &DecalSizes) -> Self {
        Self::build_within(vmf, Vec::new(), models, game_data, decals)
    }

    /// Builds the scene as [`Scene::build`] does, leaving out what is outside every box
    /// of `cordon`: the brushes and entities a cordoned compile would leave out too.
    /// Hammer hides them the same way while cordons are switched on. No boxes leaves
    /// nothing out.
    pub fn build_within(
        vmf: &Vmf,
        cordon: Vec<Bounds>,
        models: &ModelCache,
        game_data: Option<&GameData>,
        decals: &DecalSizes,
    ) -> Self {
        let mut scene = Self {
            cordon,
            geometry_generation: next_generation(),
            selection_generation: next_generation(),
            models_seen: models.generation(),
            ..Self::default()
        };
        std::thread::scope(|scope| {
            let lighting = scope.spawn(|| MapLighting::read(vmf));
            let sounds = scope.spawn(|| MapSounds::read(vmf));
            scene.add_meshes(vmf, models, game_data, decals);
            scene.lighting = lighting.join().expect("reading the map's lights panicked");
            scene.sounds = sounds.join().expect("reading the map's sounds panicked");
        });
        scene.smoke = SmokeVolume::read_all(vmf);
        scene.particles = ParticleEntity::read_all(vmf);
        scene.read_entities = read_entities(vmf);
        scene
    }

    /// Fills an empty scene with the map's meshes, as [`Scene::build`] describes them.
    fn add_meshes(&mut self, vmf: &Vmf, models: &ModelCache, game_data: Option<&GameData>, decals: &DecalSizes) {
        let scene = self;
        scene.scales = SpawnScales::read(vmf);
        let mut parts = Vec::new();
        for entity in vmf.all_entities() {
            let is_world = is_worldspawn(entity);
            if !is_world {
                scene.entity_count += 1;
            }
            let class = game_data.and_then(|data| data.class(entity.classname()));
            let solids = entity.solids().count();
            scene.solid_count += solids;
            if !is_world && !scene.shows_entity(entity) {
                continue;
            }
            if solids == 0 && !is_world {
                parts.push(Part::Point(entity, class));
                continue;
            }
            parts.extend(
                entity
                    .solids()
                    .filter(|solid| !is_world || scene.shows_solid(solid))
                    .map(|solid| Part::Brush(entity, solid, class)),
            );
        }
        let meshes = map_many(&parts, |part| match *part {
            Part::Brush(entity, solid, class) => owned_brush_mesh(entity, solid, class),
            Part::Point(entity, class) => point_mesh(entity, class, models, scene.scales.of(entity)),
        });
        scene.meshes = meshes.into_iter().flatten().collect();
        scene.join_displacements(&mut PatchStep::default());
        scene.add_decals(vmf, game_data, decals);
        scene.add_ropes(vmf, game_data, decals);
        let mut faces = 0u32;
        for mesh in &mut scene.meshes {
            scene.bounds.add_bounds(&mesh.bounds);
            mesh.first_face = Some(faces);
            faces = faces.saturating_add(mesh.faces.len() as u32);
        }
        scene.next_face = faces;
    }

    /// Joins displacements to coarser neighbours as the game does at run time: vertices a
    /// neighbour along an edge lacks are left out of what is drawn, so no gap opens
    /// between them, and the map itself stays as it is. Displacements that instances
    /// place count too, as they are part of the world in the compiled map. The meshes
    /// this changes are noted in `step`.
    ///
    /// Which vertices are left out follows from corners and powers alone, so painting
    /// and sculpting work nothing out anew. The normals neighbours share along their edges
    /// follow from the shape, and are worked out again beside what changed.
    fn join_displacements(&mut self, step: &mut PatchStep) {
        let mut faces: Vec<(usize, usize)> = Vec::new();
        let mut surfaces: Vec<&Surface> = Vec::new();
        for (at, mesh) in self.meshes.iter().enumerate() {
            for (index, face) in mesh.faces.iter().enumerate() {
                if let Some(surface) = &face.displacement {
                    faces.push((at, index));
                    surfaces.push(surface);
                }
            }
        }
        let mut hasher = DefaultHasher::new();
        for surface in &surfaces {
            surface.size.hash(&mut hasher);
            for corner in surface.corners {
                corner.to_array().map(f64::to_bits).hash(&mut hasher);
            }
        }
        let key = hasher.finish();
        let moved = self.seams.key != key || self.seams.left_out.len() != surfaces.len();
        if moved {
            self.seams = Seams {
                key,
                left_out: collapsed_vertices(&surfaces),
                meetings: meeting_vertices(&surfaces),
            };
        }
        let mut joined: BTreeSet<usize> = BTreeSet::new();
        for (&(at, index), left_out) in faces.iter().zip(&self.seams.left_out) {
            let Some(surface) = &mut self.meshes[at].faces[index].displacement else {
                continue;
            };
            if surface.left_out() != left_out.as_slice() {
                Arc::make_mut(surface).leave_out(left_out.clone());
                joined.insert(at);
            }
        }
        let noted: HashSet<usize> = step.changed.iter().copied().collect();
        for at in joined {
            let mesh = &mut self.meshes[at];
            mesh.edges = displaced_edges(mesh.faces.iter().filter_map(|face| face.displacement.as_deref()));
            step.sides.extend(mesh.faces.iter().filter_map(|face| face.side));
            step.moved.push(mesh.bounds);
            if !noted.contains(&at) {
                step.changed.push(at);
                step.previous.push(mesh.bounds);
                step.places.push(mesh.bounds);
            }
        }
        self.join_normals(&faces, moved, step);
    }

    /// Gives the displacements at `faces` the normals they share with their neighbours: all
    /// of them when some `moved`, else those that changed and the ones beside them.
    fn join_normals(&mut self, faces: &[(usize, usize)], moved: bool, step: &mut PatchStep) {
        let normals = {
            let surfaces: Vec<&Surface> = faces
                .iter()
                .filter_map(|&(at, index)| self.meshes[at].faces[index].displacement.as_deref())
                .collect();
            joined_normals(&surfaces, &self.seams.meetings, moved)
        };
        let noted: HashSet<usize> = step.changed.iter().copied().collect();
        let mut joined: BTreeSet<usize> = BTreeSet::new();
        for (surface, normals) in normals {
            let (at, index) = faces[surface];
            let Some(surface) = &mut self.meshes[at].faces[index].displacement else {
                continue;
            };
            if surface.joined() != Some(normals.as_slice()) {
                Arc::make_mut(surface).join_normals(normals);
                if !noted.contains(&at) {
                    joined.insert(at);
                }
            }
        }
        step.joined.extend(joined);
    }

    /// Adds the pictures of the map's overlays and decals, each cut to the brush faces
    /// it lies on. An overlay lies on the faces its `sides` key lists; a decal on the
    /// face nearest to it and the faces that continue that face.
    fn add_decals(&mut self, vmf: &Vmf, game_data: Option<&GameData>, sizes: &DecalSizes) {
        let entities: Vec<&Entity> = vmf
            .entities()
            .filter(|entity| is_overlay(entity) || is_decal(entity))
            .filter(|entity| self.shows_entity(entity))
            .collect();
        if entities.is_empty() {
            return;
        }
        let by_side = entities
            .iter()
            .any(|entity| is_overlay(entity))
            .then(|| faces_by_side(&self.meshes));
        let brushes = self.meshes.as_slice();
        let added = map_many(&entities, |entity| {
            picture_mesh(entity, brushes, by_side.as_ref(), game_data, sizes)
        });
        self.meshes.extend(added.into_iter().flatten());
    }

    /// Adds what the map's ropes hang: for each `move_rope` and `keyframe_rope` the
    /// rope to the entity its `NextKey` names, as [`Rope`] describes it. `sizes` gives
    /// the size of each rope texture.
    fn add_ropes(&mut self, vmf: &Vmf, game_data: Option<&GameData>, sizes: &DecalSizes) {
        let entities: Vec<&Entity> = vmf
            .entities()
            .filter(|entity| rope::is_rope(entity) && self.shows_entity(entity))
            .collect();
        if entities.is_empty() {
            return;
        }
        let mut ends = rope::Ends::of(vmf);
        if entities.iter().any(|entity| rope::collides(entity)) {
            ends.gather_walls(vmf);
        }
        let added = map_many(&entities, |entity| rope_mesh(entity, &ends, game_data, sizes));
        self.meshes.extend(added.into_iter().flatten());
    }

    /// Adds what the map's instances place, each part built as a map of its own and then
    /// given to its instance entity: drawn in a colour between its own and the
    /// instance's, picked and selected as the instance, and lit and casting shadows
    /// like the map's own brushes and props. The lights it holds shine in the lighting
    /// preview, moving with the instance when it is dragged.
    ///
    /// The decals of `vmf`, the map the scene was built from, then land on the walls the
    /// instances placed as they do on the map's own, as in the compiled map, where
    /// instances are part of the world.
    pub fn add_instances(
        &mut self,
        vmf: &Vmf,
        placed: Placed,
        models: &ModelCache,
        game_data: Option<&GameData>,
        decals: &DecalSizes,
    ) {
        self.instance_problems = placed.problems;
        if placed.instances.is_empty() {
            return;
        }
        let own = self.meshes.len();
        let colors: HashMap<u32, Color32> = self
            .meshes
            .iter()
            .filter(|mesh| !mesh.instanced)
            .filter_map(|mesh| match mesh.owner {
                Some(Owner::Entity(id)) => Some((id, mesh.color)),
                _ => None,
            })
            .collect();
        for placed in &placed.instances {
            let marker = colors.get(&placed.entity).copied().unwrap_or(DEFAULT_COLOR);
            let meshes = self.take_instance(placed, marker, models, game_data, decals);
            for mut mesh in meshes {
                mesh.first_face = Some(self.number_faces(mesh.faces.len()));
                self.bounds.add_bounds(&mesh.bounds);
                self.meshes.push(mesh);
            }
        }
        let mut step = PatchStep::default();
        self.join_displacements(&mut step);
        self.reshaped.0.extend(step.sides);
        self.reshaped.1.extend(step.moved);
        self.recut_pictures(vmf, game_data, decals);
        self.land_decals_on_instances(vmf, game_data, decals, own);
        self.merge_instance_lighting(vmf);
        self.sounds.merge(&self.instance_sounds);
        self.merge_instance_particles();
    }

    /// Puts the particle systems of the instances after the map's own.
    fn merge_instance_particles(&mut self) {
        self.particles.retain(|system| system.instance.is_none());
        self.particles.extend(self.instance_particles.iter().cloned());
    }

    /// Cuts the pictures of the map's own decals again where an instance gives them
    /// walls to land on. The meshes from `own` on are what the instances placed; the
    /// decals were cut before those were there.
    fn land_decals_on_instances(&mut self, vmf: &Vmf, game_data: Option<&GameData>, sizes: &DecalSizes, own: usize) {
        let mut walls: HashMap<Owner, Bounds> = HashMap::new();
        for mesh in self.meshes[own..].iter().filter(|mesh| decal_targets(mesh).next().is_some()) {
            if let Some(owner) = mesh.owner {
                walls.entry(owner).or_insert(Bounds::EMPTY).add_bounds(&mesh.bounds);
            }
        }
        if walls.is_empty() {
            return;
        }
        let near: Vec<(usize, &Entity)> = self.meshes[..own]
            .iter()
            .enumerate()
            .filter(|(_, mesh)| mesh.decal)
            .filter_map(|(at, mesh)| {
                let Some(Owner::Entity(id)) = mesh.owner else {
                    return None;
                };
                let entity = vmf.entity_by_id(id).filter(|entity| is_decal(entity))?;
                let (origin, reach) = decal_reach(entity, sizes)?;
                walls
                    .values()
                    .any(|bounds| within(bounds, origin, reach))
                    .then_some((at, entity))
            })
            .collect();
        let cut = map_many(&near, |(_, entity)| picture_mesh(entity, &self.meshes, None, game_data, sizes));
        let mut step = PatchStep::default();
        for ((at, _), picture) in near.iter().zip(cut) {
            if picture.is_some() {
                self.put(Some(*at), picture, &mut step);
            }
        }
    }

    /// Builds what one instance places, each part as a map of its own, and returns its
    /// meshes, given to the instance entity and drawn towards its `marker` colour. Its
    /// lights, glows and beams join [`Scene::instance_lighting`], its sound entities
    /// [`Scene::instance_sounds`], and what it places is noted in
    /// [`Scene::instance_info`].
    fn take_instance(
        &mut self,
        placed: &PlacedInstance,
        marker: Color32,
        models: &ModelCache,
        game_data: Option<&GameData>,
        decals: &DecalSizes,
    ) -> Vec<WireMesh> {
        let owner = placed.entity;
        self.instance_owners.insert(owner);
        let mut info = InstanceInfo {
            files: placed.files.clone(),
            ..InstanceInfo::default()
        };
        let mut meshes = Vec::new();
        for (index, part) in placed.parts.iter().enumerate() {
            let built = Scene::build(part, models, game_data, decals);
            self.instance_sounds.adopt(built.sounds, owner, index);
            self.instance_particles
                .extend(built.particles.into_iter().map(|system| system.placed_by(owner, index)));
            info.solids += built.solid_count;
            info.entities += built.entity_count;
            info.lights += built.lighting.lights.len();
            for mut mesh in built.meshes.into_iter().filter(|mesh| !mesh.is_hole()) {
                mesh.owner = Some(Owner::Entity(owner));
                mesh.solid = None;
                mesh.instanced = true;
                mesh.color = instance_color(mesh.color, marker);
                mesh.first_face = None;
                for face in &mut mesh.faces {
                    face.side = None;
                    face.solid = None;
                    face.selected = false;
                }
                meshes.push(mesh);
            }
            let mut lighting = built.lighting;
            let owned = Some(owner);
            lighting.lights.iter_mut().for_each(|light| light.entity = owned);
            lighting.glows.iter_mut().for_each(|glow| glow.entity = owned);
            lighting.beams.iter_mut().for_each(|beam| beam.entity = owned);
            self.instance_lighting.push(PlacedLighting {
                owner,
                part: index,
                lighting,
            });
        }
        self.instance_info.insert(owner, info);
        meshes
    }

    /// Forgets what the instance entities `ids` placed: their lights, glows, beams and
    /// sound entities, what they place and what kept them from showing.
    fn forget_instances(&mut self, ids: &HashSet<u32>) {
        self.instance_lighting.retain(|placed| !ids.contains(&placed.owner));
        self.instance_sounds.forget_instances(&|owner| ids.contains(&owner));
        self.instance_particles.retain(|system| !system.instance.is_some_and(|owner| ids.contains(&owner)));
        self.instance_problems.retain(|problem| !ids.contains(&problem.entity));
        for id in ids {
            self.instance_owners.remove(id);
            self.instance_info.remove(id);
        }
    }

    /// Whether the entity `id` of `vmf` is an instance, or placed meshes in the scene as
    /// one before an edit, so the edit places it again.
    pub fn places_instance(&self, vmf: &Vmf, id: u32) -> bool {
        self.instance_owners.contains(&id)
            || self.instance_problems.iter().any(|problem| problem.entity == id)
            || vmf.entity_by_id(id).is_some_and(instance::is_instance)
    }

    /// Adds the instances' lights, glows and beams to the map's, and the sun and sky light
    /// of the first instance that has them when the map has none of its own.
    ///
    /// Instances go in the order of their entities in `vmf` and those inside other
    /// instances last, as VBSP merges them, so the same sun is picked whichever instance
    /// an edit placed again.
    fn merge_instance_lighting(&mut self, vmf: &Vmf) {
        if self.instance_lighting.is_empty() {
            return;
        }
        let order: HashMap<u32, usize> = vmf
            .entities()
            .enumerate()
            .filter_map(|(at, entity)| Some((entity.id()?, at)))
            .collect();
        self.instance_lighting
            .sort_by_key(|placed| (placed.part > 0, order.get(&placed.owner).copied(), placed.part));
        for placed in &self.instance_lighting {
            self.lighting.add_placed(&placed.lighting);
        }
    }

    /// Whether the map has instances, shown or not, so their maps are looked for again
    /// when the map moves to another folder or a map an instance reads changes.
    pub fn has_instances(&self) -> bool {
        !self.instance_info.is_empty() || !self.instance_problems.is_empty()
    }

    /// Whether an edit touched few enough brushes and entities for [`Scene::patch`] to
    /// be quicker than building the whole scene.
    pub fn patches(&self, touched: &Touched) -> bool {
        (touched.solids.len() + touched.entities.len()) * PATCH_SHARE <= self.meshes.len()
    }

    /// Brings the meshes of the brushes and entities an edit touched up to the map,
    /// with the pictures of the overlays and decals lying on or near them, keeping
    /// everything else, and notes them in [`Scene::retextures`]. A brush or entity that
    /// is new to the scene gets its meshes after all others, and one that left the map
    /// leaves a hole where its meshes were, so every other mesh keeps its place.
    ///
    /// Instance entities the edit touched have what they place built again from
    /// `placed`, which holds those instances placed anew, as
    /// [`crate::instances::InstanceLibrary::place_some`] gives them; their meshes reuse
    /// the places of the ones they replace, so moving an instance about leaves no holes.
    ///
    /// Returns `false` when the caller should build the whole scene instead: so much
    /// changed that building anew is as quick, or enough holes have gathered to be
    /// worth closing.
    pub fn patch(
        &mut self,
        vmf: &Vmf,
        models: &ModelCache,
        game_data: Option<&GameData>,
        sizes: &DecalSizes,
        touched: &Touched,
        placed: Placed,
    ) -> bool {
        if !self.patches(touched) || !self.scales.unchanged(vmf, touched.entities.iter().copied()) {
            return false;
        }
        let whole_entities = (!self.cordon.is_empty()).then(|| with_brush_owners(vmf, touched));
        let touched = whole_entities.as_ref().unwrap_or(touched);
        let instances: HashSet<u32> = touched
            .entities
            .iter()
            .copied()
            .filter(|id| self.places_instance(vmf, *id))
            .collect();
        let mut by_solid: HashMap<u32, usize> = HashMap::new();
        let mut bodies: HashMap<u32, Vec<usize>> = HashMap::new();
        let mut pictures: HashMap<u32, usize> = HashMap::new();
        let mut contents: Vec<usize> = Vec::new();
        let (mut holes, mut faces) = (0, 0);
        for (at, mesh) in self.meshes.iter().enumerate() {
            if mesh.is_hole() {
                holes += 1;
                continue;
            }
            faces += mesh.faces.len();
            if mesh.instanced {
                if matches!(mesh.owner, Some(Owner::Entity(id)) if instances.contains(&id)) {
                    contents.push(at);
                }
                continue;
            }
            match (mesh.owner, mesh.decal) {
                (Some(Owner::Entity(id)), true) => {
                    pictures.insert(id, at);
                    continue;
                }
                (Some(Owner::Entity(id)), false) if touched.entities.contains(&id) => {
                    bodies.entry(id).or_default().push(at);
                }
                _ => {}
            }
            if let Some(id) = mesh.solid.filter(|_| !mesh.decal) {
                by_solid.insert(id, at);
            }
        }
        if holes * HOLE_SHARE > self.meshes.len() || self.next_face as usize > faces * 2 + SPARE_FACES {
            return false;
        }
        let class_of = |entity: &Entity| game_data.and_then(|data| data.class(entity.classname()));
        let mut parts: Vec<(Option<usize>, Part)> = Vec::new();
        let mut gone: Vec<usize> = Vec::new();
        let mut planned: HashSet<u32> = HashSet::new();
        let mut claimed: HashSet<usize> = HashSet::new();
        let mut reread = false;
        let mut renamed = false;
        for id in &touched.solids {
            let at = by_solid.get(id).copied();
            match vmf.solid_with_owner(*id) {
                Some((entity, solid)) if !self.shows_brush(entity, solid) => {
                    reread |= !is_worldspawn(entity);
                    gone.extend(at);
                }
                Some((entity, solid)) => {
                    reread |= !is_worldspawn(entity);
                    planned.insert(*id);
                    claimed.extend(at);
                    parts.push((at, Part::Brush(entity, solid, class_of(entity))));
                }
                None => {
                    reread |= at.is_some_and(|at| matches!(self.meshes[at].owner, Some(Owner::Entity(_))));
                    gone.extend(at);
                }
            }
        }
        let mut leftovers: Vec<usize> = Vec::new();
        for id in &touched.entities {
            let body = bodies.get(id).map_or(&[][..], Vec::as_slice);
            let entity = vmf.entity_by_id(*id);
            if self.read_entities.contains(id) || entity.is_some_and(|entity| !read_by_none(entity)) {
                reread = true;
                renamed = true;
            }
            let Some(entity) = entity else {
                leftovers.extend(body);
                continue;
            };
            if is_worldspawn(entity) {
                continue;
            }
            if !self.shows_entity(entity) {
                leftovers.extend(body);
                continue;
            }
            let class = class_of(entity);
            let mut kept: HashSet<usize> = HashSet::new();
            let mut brushes = false;
            for solid in entity.solids() {
                let Some(solid_id) = solid.id() else {
                    return false;
                };
                brushes = true;
                let at = by_solid.get(&solid_id).copied();
                kept.extend(at);
                if planned.insert(solid_id) {
                    claimed.extend(at);
                    parts.push((at, Part::Brush(entity, solid, class)));
                }
            }
            if !brushes {
                let at = body.iter().copied().find(|at| self.meshes[*at].solid.is_none());
                kept.extend(at);
                claimed.extend(at);
                parts.push((at, Part::Point(entity, class)));
            }
            leftovers.extend(body.iter().filter(|at| !kept.contains(at)));
        }
        gone.extend(leftovers.into_iter().filter(|at| !claimed.contains(at)));
        let made = map_many(&parts, |(_, part)| match *part {
            Part::Brush(entity, solid, class) => owned_brush_mesh(entity, solid, class),
            Part::Point(entity, class) => point_mesh(entity, class, models, self.scales.of(entity)),
        });
        let mut step = PatchStep::default();
        for ((at, _), mesh) in parts.iter().zip(made) {
            self.put(*at, mesh, &mut step);
        }
        for at in gone {
            self.put(Some(at), None, &mut step);
        }
        if !instances.is_empty() {
            self.replace_instances(&instances, contents, placed, models, game_data, sizes, &mut step);
        }
        self.join_displacements(&mut step);
        let mut stale: Vec<(Option<usize>, Option<&Entity>)> = Vec::new();
        for (id, at) in &pictures {
            let entity = vmf.entity_by_id(*id);
            let lies_on_changed =
                entity.is_some_and(|entity| lies_on(entity, &step.sides, &step.moved, sizes));
            if lies_on_changed || entity.is_none() || touched.entities.contains(id) {
                stale.push((Some(*at), entity));
            }
        }
        for id in touched.entities.iter().filter(|id| !pictures.contains_key(id)) {
            if let Some(entity) = vmf.entity_by_id(*id) {
                stale.push((None, Some(entity)));
            }
        }
        let (mut ends, read) = std::thread::scope(|scope| {
            let lighting = reread.then(|| scope.spawn(|| MapLighting::read(vmf)));
            let sounds = reread.then(|| scope.spawn(|| MapSounds::read(vmf)));
            let rest = || (SmokeVolume::read_all(vmf), ParticleEntity::read_all(vmf), read_entities(vmf));
            let rest = reread.then(|| scope.spawn(rest));
            let draped = !step.moved.is_empty() && vmf.entities().any(rope::collides);
            let ends = ((renamed && vmf.entities().any(rope::is_rope)) || draped).then(|| rope::Ends::of(vmf));
            let read = lighting.zip(sounds).zip(rest).map(|((lighting, sounds), rest)| {
                (
                    lighting.join().expect("reading the map's lights panicked"),
                    sounds.join().expect("reading the map's sounds panicked"),
                    rest.join().expect("reading the map's smoke panicked"),
                )
            });
            (ends, read)
        });
        if let Some(ends) = &mut ends {
            let unsettled: Vec<_> = vmf.entities().filter(|entity| rope::is_rope(entity)).filter_map(|entity| {
                let id = entity.id().filter(|id| !touched.entities.contains(id))?;
                let at = pictures.get(&id).copied();
                let hung = Rope::read(entity, ends).filter(|_| self.shows_entity(entity));
                let settled = match (&hung, at) {
                    (Some(rope), _) if step.moved.iter().any(|bounds| rope.may_touch(bounds)) => false,
                    (Some(rope), Some(at)) => rope.spans(&self.meshes[at]),
                    (None, None) => true,
                    _ => false,
                };
                (!settled).then_some((at, Some(entity)))
            })
            .collect();
            stale.extend(unsettled);
            if stale.iter().any(|(_, entity)| entity.is_some_and(rope::collides)) {
                ends.gather_walls(vmf);
            }
        }
        let cordon = self.cordon.clone();
        let pictured = |entity: &&Entity| {
            (is_overlay(entity) || is_decal(entity) || rope::is_rope(entity))
                && (cordon.is_empty() || mallet_vmf::cordon::entity_reaches(entity, &cordon))
        };
        let by_side = stale
            .iter()
            .any(|(_, entity)| entity.is_some_and(is_overlay))
            .then(|| faces_by_side(&self.meshes));
        for (at, entity) in stale {
            let picture = entity.filter(pictured).and_then(|entity| match &ends {
                Some(ends) if rope::is_rope(entity) => rope_mesh(entity, ends, game_data, sizes),
                _ => picture_mesh(entity, &self.meshes, by_side.as_ref(), game_data, sizes),
            });
            self.put(at, picture, &mut step);
        }
        if touched.grouping {
            self.entity_count = vmf.entities().count();
            self.solid_count = vmf.all_entities().map(|entity| entity.solids().count()).sum();
        }
        if let Some((lighting, sounds, (smoke, particles, read_entities))) = read {
            self.lighting = lighting;
            self.sounds = sounds;
            self.smoke = smoke;
            self.particles = particles;
            self.read_entities = read_entities;
            self.merge_instance_lighting(vmf);
            self.sounds.merge(&self.instance_sounds);
        }
        self.merge_instance_particles();
        self.note_changed(step);
        true
    }

    /// Shows the models that have arrived since the scene was built, or last asked this,
    /// on the props that waited for them, wherever they are: in the map or in what an
    /// instance places. A model that turned out not to load leaves its prop the box of an
    /// entity without one. Returns whether anything changed.
    pub fn show_models(&mut self, models: &ModelCache) -> bool {
        if self.models_seen == models.generation() {
            return false;
        }
        self.models_seen = models.generation();
        let ready: Vec<(usize, WireMesh)> = self
            .meshes
            .iter()
            .enumerate()
            .filter_map(|(at, mesh)| Some((at, mesh.with_awaited(models)?)))
            .collect();
        if ready.is_empty() {
            return false;
        }
        let mut step = PatchStep::default();
        for (at, mesh) in ready {
            self.put(Some(at), Some(mesh), &mut step);
        }
        self.bounds = Bounds::EMPTY;
        for mesh in self.meshes.iter().filter(|mesh| mesh.first_face.is_some()) {
            self.bounds.add_bounds(&mesh.bounds);
        }
        self.note_changed(step);
        true
    }

    /// Whether any prop still waits for its model.
    pub fn awaits_models(&self) -> bool {
        self.meshes.iter().any(|mesh| mesh.awaited.is_some())
    }

    /// Whether the views show a world brush: always without a cordon, and with one when
    /// the brush reaches into it.
    fn shows_solid(&self, solid: &Solid) -> bool {
        self.cordon.is_empty() || mallet_vmf::cordon::solid_reaches(solid, &self.cordon)
    }

    /// Whether the views show an entity other than the world: always without a cordon,
    /// and with one when a cordoned compile would keep it.
    pub fn shows_entity(&self, entity: &Entity) -> bool {
        self.cordon.is_empty() || mallet_vmf::cordon::entity_reaches(entity, &self.cordon)
    }

    /// Whether the views show a brush of `entity`: a world brush by itself, any other
    /// with its entity, which is shown or left out whole.
    fn shows_brush(&self, entity: &Entity, solid: &Solid) -> bool {
        if is_worldspawn(entity) {
            self.shows_solid(solid)
        } else {
            self.shows_entity(entity)
        }
    }

    /// Makes the mesh at `at` what `mesh` is and notes the change in `step`: a mesh is
    /// replaced, keeping what the old one had selected, or left as a hole when there is
    /// no new one, and a mesh without a place is added after all others. Faces keep
    /// their numbers where the new mesh has no more of them than the old one.
    fn put(&mut self, at: Option<usize>, mesh: Option<WireMesh>, step: &mut PatchStep) {
        let Some(at) = at else {
            let Some(mut mesh) = mesh else {
                return;
            };
            mesh.first_face = Some(self.number_faces(mesh.faces.len()));
            step.note(&mesh);
            step.changed.push(self.meshes.len());
            step.previous.push(Bounds::EMPTY);
            step.places.push(Bounds::EMPTY);
            self.bounds.add_bounds(&mesh.bounds);
            self.meshes.push(mesh);
            return;
        };
        step.note(&self.meshes[at]);
        step.changed.push(at);
        let old = &self.meshes[at];
        step.previous.push(if old.faces.is_empty() { Bounds::EMPTY } else { old.bounds });
        step.places.push(old.bounds);
        let Some(mut mesh) = mesh else {
            self.meshes[at] = WireMesh::hole();
            return;
        };
        let old = &self.meshes[at];
        mesh.selected = old.selected;
        if mesh.faces.len() == old.faces.len() {
            for (face, old_face) in mesh.faces.iter_mut().zip(&old.faces) {
                face.selected = old_face.selected;
            }
        }
        let numbered = old.first_face.filter(|_| mesh.faces.len() <= old.faces.len());
        mesh.first_face = Some(numbered.unwrap_or_else(|| self.number_faces(mesh.faces.len())));
        step.note(&mesh);
        self.bounds.add_bounds(&mesh.bounds);
        self.meshes[at] = mesh;
    }

    /// Builds again what the instance entities `ids` place, from `placed`, putting the
    /// new meshes where the old ones at `old` were and any extra ones after all others.
    #[allow(clippy::too_many_arguments)]
    fn replace_instances(
        &mut self,
        ids: &HashSet<u32>,
        old: Vec<usize>,
        placed: Placed,
        models: &ModelCache,
        game_data: Option<&GameData>,
        decals: &DecalSizes,
        step: &mut PatchStep,
    ) {
        self.forget_instances(ids);
        self.instance_problems.extend(placed.problems);
        let markers: HashMap<u32, Color32> = self
            .meshes
            .iter()
            .filter(|mesh| !mesh.instanced && !mesh.decal)
            .filter_map(|mesh| match mesh.owner {
                Some(Owner::Entity(id)) if ids.contains(&id) => Some((id, mesh.color)),
                _ => None,
            })
            .collect();
        let mut made = Vec::new();
        for instance in placed
            .instances
            .iter()
            .filter(|instance| ids.contains(&instance.entity))
        {
            let marker = markers.get(&instance.entity).copied().unwrap_or(DEFAULT_COLOR);
            made.extend(self.take_instance(instance, marker, models, game_data, decals));
        }
        let mut old = old.into_iter();
        for mesh in made {
            self.put(old.next(), Some(mesh), step);
        }
        for at in old {
            self.put(Some(at), None, step);
        }
    }

    /// The numbers of the faces that let light through in the lighting preview because
    /// their brush entity does not cast shadows.
    pub fn shadowless_faces(&self) -> HashSet<u32> {
        self.meshes
            .iter()
            .filter(|mesh| mesh.shadowless)
            .filter_map(|mesh| Some((mesh.first_face?, mesh.faces.len() as u32)))
            .flat_map(|(first, count)| first..first.saturating_add(count))
            .collect()
    }

    /// Takes the next `count` face numbers and returns the first.
    fn number_faces(&mut self, count: usize) -> u32 {
        let first = self.next_face;
        self.next_face = first.saturating_add(count as u32);
        first
    }

    /// Moves the scene on to a new geometry generation in which only the meshes `step`
    /// notes differ, and remembers it for renderers.
    fn note_changed(&mut self, step: PatchStep) {
        let from = self.geometry_generation;
        self.geometry_generation = next_generation();
        self.retextures.push(Retexture {
            from,
            to: self.geometry_generation,
            meshes: step.changed,
            previous: step.previous,
            places: step.places,
            joined: step.joined,
        });
        if self.retextures.len() > MAX_RETEXTURES {
            self.retextures.remove(0);
        }
    }

    /// Whether any mesh belongs to `owner`.
    pub fn contains(&self, owner: Owner) -> bool {
        self.meshes.iter().any(|mesh| mesh.selects(owner))
    }

    /// Everything a selection may hold: each mesh's owner, and each brush's own solid,
    /// which Solids mode selects.
    pub fn selectable(&self) -> HashSet<Owner> {
        let mut owners = HashSet::with_capacity(self.meshes.len());
        for mesh in &self.meshes {
            owners.extend(mesh.owner);
            owners.extend(mesh.solid.map(Owner::Solid));
        }
        owners
    }

    /// Flags the meshes the selection covers: those whose owner is selected, and brushes
    /// whose own solid is selected, as in Solids mode.
    pub fn mark_selected(&mut self, selection: &BTreeSet<Owner>) {
        for mesh in &mut self.meshes {
            mesh.selected = mesh.owner.is_some_and(|owner| selection.contains(&owner))
                || mesh.solid.is_some_and(|id| selection.contains(&Owner::Solid(id)));
        }
        self.selection_generation = next_generation();
    }

    /// Bounds of every selected mesh; empty when nothing is selected.
    pub fn selection_bounds(&self) -> Bounds {
        let mut bounds = Bounds::EMPTY;
        for mesh in self.meshes.iter().filter(|mesh| mesh.selected) {
            bounds.add_bounds(&mesh.geometry_bounds);
        }
        bounds
    }

    /// The point that moves of the selection snap to the grid: the origin of the first
    /// selected point entity when only point entities are selected, as Hammer snaps them
    /// by their origin, or else the minimum corner of the selection's bounds.
    pub fn selection_anchor(&self) -> DVec3 {
        self.selection_origin()
            .unwrap_or_else(|| self.selection_bounds().min)
    }

    /// The origin of the first selected point entity when only point entities are
    /// selected, the point moves snap them by. `None` when a brush is selected, or
    /// nothing is.
    pub fn selection_origin(&self) -> Option<DVec3> {
        let mut selected = self
            .meshes
            .iter()
            .filter(|mesh| mesh.selected && !mesh.instanced)
            .peekable();
        let first = selected.peek().and_then(|mesh| mesh.origin)?;
        selected.all(|mesh| mesh.origin.is_some()).then_some(first)
    }

    /// Every selectable owner, without duplicates.
    pub fn owners(&self) -> BTreeSet<Owner> {
        self.meshes.iter().filter_map(|mesh| mesh.owner).collect()
    }

    /// What [`Self::only_2d`] says while it is about this scene as it is now. A scene
    /// that has changed since shows everything until it is worked out again.
    fn seen_2d(&self) -> Option<&Seen2D> {
        self.only_2d
            .as_ref()
            .filter(|seen| seen.generation == self.geometry_generation)
    }

    /// Changes with which meshes the 2D views show; `None` while they show everything.
    pub fn key_2d(&self) -> Option<u64> {
        let seen = self.seen_2d().map(|seen| seen.key);
        if !self.hide_displacements_2d {
            return seen;
        }
        let mut hasher = DefaultHasher::new();
        (seen, "without displacements").hash(&mut hasher);
        Some(hasher.finish())
    }

    /// The meshes the 2D views show and let be clicked: all of them, or only what the 3D
    /// camera sees, without displacements while those are hidden. Selected meshes always
    /// show.
    pub fn meshes_2d(&self) -> impl Iterator<Item = &WireMesh> {
        let seen = self.seen_2d();
        let hide_displacements = self.hide_displacements_2d;
        self.meshes.iter().enumerate().filter_map(move |(index, mesh)| {
            let shown = mesh.selected
                || (seen.is_none_or(|seen| seen.shown.get(index).copied().unwrap_or(true))
                    && !(hide_displacements && mesh.is_displaced()));
            shown.then_some(mesh)
        })
    }

    /// Picks what is under a 2D view point the way Hammer does: a brush's centre cross
    /// first, then its outline. Clicking empty space inside a brush picks nothing, so a
    /// selection rectangle can start there. Among several hits the smallest brush wins.
    /// `tolerance` is how close, in world units, the point must be.
    /// With `solids`, a brush of an entity picks its own solid rather than the entity.
    pub fn pick_2d(&self, axis: Axis2D, point: DVec2, tolerance: f64, solids: bool) -> Option<Owner> {
        [true, false].into_iter().find_map(|centres| {
            self.hits_2d(axis, point, tolerance, solids, centres)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(owner, _)| owner)
        })
    }

    /// The full click order, keeping scene order for equal areas. A brush may hit both
    /// passes and several brushes can belong to the same entity.
    pub fn pick_2d_all(&self, axis: Axis2D, point: DVec2, tolerance: f64, solids: bool) -> Vec<Owner> {
        let mut seen = HashSet::new();
        let mut owners = Vec::new();
        for centres in [true, false] {
            let mut hits: Vec<_> = self.hits_2d(axis, point, tolerance, solids, centres).collect();
            hits.sort_by(|a, b| a.1.total_cmp(&b.1));
            owners.extend(hits.into_iter().map(|(owner, _)| owner).filter(|owner| seen.insert(*owner)));
        }
        owners
    }

    fn hits_2d(
        &self,
        axis: Axis2D,
        point: DVec2,
        tolerance: f64,
        solids: bool,
        centres: bool,
    ) -> impl Iterator<Item = (Owner, f64)> + '_ {
        self.meshes_2d().filter(|mesh| !mesh.decal).filter_map(move |mesh| {
            let hit = if centres {
                (axis.project(mesh.geometry_bounds.center()) - point).abs().max_element() <= tolerance
            } else {
                let min = axis.project(mesh.bounds.min) - DVec2::splat(tolerance);
                let max = axis.project(mesh.bounds.max) + DVec2::splat(tolerance);
                point.cmpge(min).all()
                    && point.cmple(max).all()
                    && mesh
                        .edges
                        .iter()
                        .any(|[a, b]| segment_distance(point, axis.project(*a), axis.project(*b)) <= tolerance)
            };
            hit.then_some(())?;
            Some((picked(mesh, solids)?, projected_area(axis, &mesh.geometry_bounds)))
        })
    }

    /// Picks the nearest mesh hit by a ray, the way Hammer does: a prop counts where the
    /// ray meets its model's triangles, so clicking through a gap in a fence picks what is
    /// behind it. Only when the ray hits nothing at all is a prop picked by its bounding
    /// box, so thin or hollow models can still be clicked.
    /// With `solids`, a brush of an entity picks its own solid rather than the entity.
    #[cfg(test)]
    pub fn pick_ray(&self, origin: DVec3, direction: DVec3, models: &ModelCache, solids: bool) -> Option<Owner> {
        self.pick_ray_seen(origin, direction, models, solids, &Sight::EVERYTHING)
    }

    /// [`Scene::pick_ray`] that sees only what `sight` says the 3D view draws, so a click
    /// goes through hidden tool faces, helpers and faded props to what shows behind them.
    pub fn pick_ray_seen(
        &self,
        origin: DVec3,
        direction: DVec3,
        models: &ModelCache,
        solids: bool,
        sight: &Sight,
    ) -> Option<Owner> {
        self.pick_ray_through(origin, direction, models, solids, false, sight)
    }

    /// The mesh a ray meets first among those `wanted` lets count, where `sight` says the
    /// 3D view draws it, met as [`Scene::pick_ray_seen`] meets it: a prop counts by its
    /// box only when the ray meets nothing at all.
    pub fn first_mesh_seen(
        &self,
        origin: DVec3,
        direction: DVec3,
        models: &ModelCache,
        sight: &Sight,
        wanted: impl Fn(&WireMesh) -> bool,
    ) -> Option<&WireMesh> {
        fn nearest<'a>(hits: impl Iterator<Item = (&'a WireMesh, f64)>) -> Option<&'a WireMesh> {
            hits.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(mesh, _)| mesh)
        }
        let counted = || self.meshes.iter().filter(|mesh| !mesh.decal && wanted(mesh));
        nearest(counted().filter_map(|mesh| Some((mesh, seen_hit(mesh, origin, direction, models, sight)?)))).or_else(
            || {
                let boxed = counted().filter(|mesh| mesh.model.is_some() && sight.sees_model(mesh));
                nearest(boxed.filter_map(|mesh| Some((mesh, ray_box(origin, direction, &mesh.bounds)?))))
            },
        )
    }

    /// [`Scene::pick_ray`] that also picks overlays and decals by their pictures, as the
    /// Overlay and Decal tools do to select one already placed.
    pub fn pick_ray_pictures(&self, origin: DVec3, direction: DVec3, models: &ModelCache) -> Option<Owner> {
        self.pick_ray_through(origin, direction, models, false, true, &Sight::EVERYTHING)
    }

    /// The nearest mesh a ray picks among those `sight` sees; overlay and decal pictures
    /// only when `pictures` is set.
    fn pick_ray_through(
        &self,
        origin: DVec3,
        direction: DVec3,
        models: &ModelCache,
        solids: bool,
        pictures: bool,
        sight: &Sight,
    ) -> Option<Owner> {
        let nearest = |hits: &mut dyn Iterator<Item = (Owner, f64)>| {
            hits.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(owner, _)| owner)
        };
        nearest(
            &mut self
                .meshes
                .iter()
                .filter(|mesh| pictures || !mesh.decal)
                .filter_map(|mesh| Some((picked(mesh, solids)?, seen_hit(mesh, origin, direction, models, sight)?))),
        )
        .or_else(|| {
            nearest(
                &mut self
                    .meshes
                    .iter()
                    .filter(|mesh| mesh.model.is_some() && sight.sees_model(mesh))
                    .filter_map(|mesh| Some((picked(mesh, solids)?, ray_box(origin, direction, &mesh.bounds)?))),
            )
        })
    }

    /// Every owner a ray hits with how far along the ray it is, nearest first and each
    /// once, for stepping through objects stacked behind one another. Props count where
    /// the ray meets their triangles; only when nothing at all is hit do their boxes
    /// count, as in [`Scene::pick_ray`]. Only what `sight` sees is hit.
    pub fn pick_ray_all(
        &self,
        origin: DVec3,
        direction: DVec3,
        models: &ModelCache,
        solids: bool,
        sight: &Sight,
    ) -> Vec<(Owner, f64)> {
        let in_order = |hits: Vec<(Owner, f64)>| {
            let mut hits = hits;
            hits.sort_by(|a, b| a.1.total_cmp(&b.1));
            let mut seen = HashSet::new();
            hits.into_iter()
                .filter(|(owner, _)| seen.insert(*owner))
                .collect::<Vec<(Owner, f64)>>()
        };
        let hits = in_order(
            self.meshes
                .iter()
                .filter(|mesh| !mesh.decal)
                .filter_map(|mesh| Some((picked(mesh, solids)?, seen_hit(mesh, origin, direction, models, sight)?)))
                .collect(),
        );
        if !hits.is_empty() {
            return hits;
        }
        in_order(
            self.meshes
                .iter()
                .filter(|mesh| mesh.model.is_some() && sight.sees_model(mesh))
                .filter_map(|mesh| Some((picked(mesh, solids)?, ray_box(origin, direction, &mesh.bounds)?)))
                .collect(),
        )
    }

    /// The meshes that can stand in a sight line's way, sorted into a tree of boxes for
    /// [`Scene::line_blocked`]. It holds mesh numbers, so it is good for this scene until
    /// its geometry changes or a model arrives. With `instances`, the brushes that
    /// instances place stand in the way as the map's own do; without, only their props.
    pub fn blockers(&self, models: &ModelCache, instances: bool) -> Blockers {
        Blockers::new(
            self.meshes
                .iter()
                .enumerate()
                .filter(|(_, mesh)| blocks_lines(mesh, instances))
                .filter_map(|(index, mesh)| Some((index as u32, blocker_box(mesh, models)?)))
                .collect(),
            instances,
        )
    }

    /// Whether something drawn in the game stands between `from` and `to`, as for a glow
    /// sprite's visibility test: a brush whose face the line enters through is
    /// `drawn`, or a prop's triangles, those that face away from `from` only where
    /// `behind` says that their material shows both sides. Point entity boxes and decals
    /// do not count.
    /// `blockers` is this scene's [`Scene::blockers`], which names the few meshes the
    /// line passes; without it every mesh of the map would be tried for every line.
    pub fn line_blocked(
        &self,
        blockers: &Blockers,
        from: DVec3,
        to: DVec3,
        models: &ModelCache,
        drawn: impl Fn(&SceneFace) -> bool,
        behind: impl Fn(&str) -> bool,
    ) -> bool {
        let offset = to - from;
        let length = offset.length();
        if length <= f64::EPSILON {
            return false;
        }
        let line = Line {
            from,
            direction: offset / length,
            length,
            bounds: Bounds {
                min: from.min(to),
                max: from.max(to),
            },
        };
        let sorted = blockers.any_along(&line, |index| {
            self.meshes
                .get(index)
                .is_some_and(|mesh| blocks_line(mesh, &line, models, &drawn, &behind))
        });
        sorted
            || blockers.loose.iter().any(|index| {
                self.meshes.get(*index as usize).is_some_and(|mesh| {
                    blocks_lines(mesh, blockers.instances) && blocks_line(mesh, &line, models, &drawn, &behind)
                })
            })
    }

    /// Whether a brush stands between `from` and `to`, as a brush-only trace in the game:
    /// props and point entities never count. `counts` says whether a brush stops the
    /// trace, given its mesh and the face the line enters through; a line that starts
    /// inside a brush is stopped by it when any of its faces counts. A brush with a
    /// displacement is only as solid as the displacement's surface.
    pub fn brush_line_blocked(&self, from: DVec3, to: DVec3, counts: impl Fn(&WireMesh, &SceneFace) -> bool) -> bool {
        let offset = to - from;
        let length = offset.length();
        if length <= f64::EPSILON {
            return false;
        }
        let direction = offset / length;
        let line = Bounds {
            min: from.min(to),
            max: from.max(to),
        };
        self.meshes
            .iter()
            .filter(|mesh| {
                !mesh.decal
                    && mesh.owner.is_some()
                    && mesh.model.is_none()
                    && mesh.sprite.is_none()
                    && mesh.bounds.min.cmple(line.max).all()
                    && mesh.bounds.max.cmpge(line.min).all()
                    && mesh.faces.iter().any(|face| face.side.is_some())
            })
            .any(|mesh| {
                if mesh.faces.iter().any(|face| face.displacement.is_some()) {
                    return displacement_hit(mesh, from, direction)
                        .is_some_and(|(distance, face)| distance < length && counts(mesh, &mesh.faces[face]));
                }
                if !mesh.planes.is_empty() && mesh.planes.iter().all(|plane| plane.distance(from) <= 0.0) {
                    return mesh.faces.iter().any(|face| counts(mesh, face));
                }
                ray_convex_face(from, direction, &mesh.planes).is_some_and(|(distance, plane)| {
                    distance < length
                        && plane
                            .and_then(|plane| mesh.faces.get(plane))
                            .is_none_or(|face| counts(mesh, face))
                })
            })
    }

    /// The brush face a ray hits first, for the texture tool. Point entities and props
    /// block the ray but are not faces; a prop blocks it only where its model is.
    pub fn pick_face(&self, origin: DVec3, direction: DVec3, models: &ModelCache) -> Option<FaceHit> {
        self.pick_face_seen(origin, direction, models, &Sight::EVERYTHING)
    }

    /// [`Scene::pick_face`] that sees only what `sight` says the 3D view draws, so a click
    /// goes through hidden tool faces, helpers and faded props to the face behind them.
    pub fn pick_face_seen(&self, origin: DVec3, direction: DVec3, models: &ModelCache, sight: &Sight) -> Option<FaceHit> {
        let (mesh, distance, plane) = self
            .meshes
            .iter()
            .filter(|mesh| mesh.owner.is_some() && !mesh.decal)
            .filter_map(|mesh| {
                if mesh.model.is_some() {
                    return Some((mesh, seen_hit(mesh, origin, direction, models, sight)?, None));
                }
                let (distance, face) = seen_face_hit(mesh, origin, direction, sight)?;
                Some((mesh, distance, face))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let face = mesh.faces.get(plane?)?;
        Some(FaceHit {
            side: face.side?,
            solid: face.solid?,
            point: origin + direction * distance,
        })
    }

    /// Rebuilds the meshes of brushes whose materials, texture alignment or displacements
    /// changed, keeping everything else, and notes them in [`Scene::retextures`]. Returns
    /// `false` when a brush has no mesh, so the caller should rebuild the whole scene.
    pub fn retexture(&mut self, solids: &[Solid]) -> bool {
        let index: HashMap<u32, usize> = self
            .meshes
            .iter()
            .enumerate()
            .filter_map(|(at, mesh)| Some((mesh.faces.first()?.solid?, at)))
            .collect();
        let mut step = PatchStep::default();
        for solid in solids {
            let Some(&at) = solid.id().and_then(|id| index.get(&id)) else {
                return false;
            };
            let old = &self.meshes[at];
            let Some(mut mesh) = brush_mesh(solid, old.color, old.owner) else {
                return false;
            };
            if mesh.faces.len() != old.faces.len() {
                return false;
            }
            mesh.selected = old.selected;
            mesh.first_face = old.first_face;
            mesh.shadowless = old.shadowless;
            for (face, old_face) in mesh.faces.iter_mut().zip(&old.faces) {
                face.selected = old_face.selected;
            }
            step.previous.push(old.bounds);
            step.places.push(old.bounds);
            step.changed.push(at);
            if old.is_displaced() || mesh.is_displaced() {
                step.note(old);
                step.note(&mesh);
            }
            self.bounds.add_bounds(&mesh.bounds);
            self.meshes[at] = mesh;
        }
        self.join_displacements(&mut step);
        self.reshaped.0.extend(step.sides.drain());
        self.reshaped.1.append(&mut step.moved);
        self.note_changed(step);
        true
    }

    /// Cuts the pictures of the overlays and decals again that lie on a displacement
    /// [`Scene::retexture`] reshaped since the last call. Nothing to do, at no cost, when
    /// it reshaped none.
    pub fn recut_pictures(&mut self, vmf: &Vmf, game_data: Option<&GameData>, sizes: &DecalSizes) {
        let (sides, moved) = std::mem::take(&mut self.reshaped);
        if sides.is_empty() && moved.is_empty() {
            return;
        }
        let stale: Vec<(usize, &Entity)> = self
            .meshes
            .iter()
            .enumerate()
            .filter(|(_, mesh)| mesh.decal && !mesh.instanced)
            .filter_map(|(at, mesh)| {
                let Some(Owner::Entity(id)) = mesh.owner else {
                    return None;
                };
                let entity = vmf.entity_by_id(id)?;
                lies_on(entity, &sides, &moved, sizes).then_some((at, entity))
            })
            .collect();
        if stale.is_empty() {
            return;
        }
        let listed: HashSet<u32> = stale
            .iter()
            .filter(|(_, entity)| is_overlay(entity))
            .flat_map(|(_, entity)| overlay_sides(entity))
            .collect();
        let by_side = (!listed.is_empty()).then(|| places_of_sides(&self.meshes, &listed));
        let mut step = PatchStep::default();
        for (at, entity) in stale {
            let picture = picture_mesh(entity, &self.meshes, by_side.as_ref(), game_data, sizes);
            self.put(Some(at), picture, &mut step);
        }
        self.note_changed(step);
    }

    /// Where `point` of the face an overlay lies on is drawn: on the displacement of
    /// one of the faces `sides` lists that covers it, or else where it is.
    pub fn over_faces(&self, sides: &[u32], point: DVec3) -> DVec3 {
        self.faces_listed(sides)
            .filter_map(|face| face.displacement.as_deref())
            .find_map(|surface| surface.over(point))
            .unwrap_or(point)
    }

    /// Where a ray meets a displacement whose face lies in the plane through `anchor`
    /// facing `normal`, as the point of that plane it was sculpted from.
    pub fn flat_under(&self, anchor: DVec3, normal: DVec3, origin: DVec3, direction: DVec3) -> Option<DVec3> {
        self.meshes
            .iter()
            .filter(|mesh| !mesh.decal && !mesh.instanced)
            .flat_map(|mesh| &mesh.faces)
            .filter(|face| in_plane(face, normal, anchor))
            .filter_map(|face| face.displacement.as_deref()?.flat_hit(origin, direction))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, point)| point)
    }

    /// The map's brush faces with these side ids.
    fn faces_listed<'a>(&'a self, sides: &'a [u32]) -> impl Iterator<Item = &'a SceneFace> {
        self.meshes
            .iter()
            .filter(|mesh| !mesh.decal)
            .flat_map(|mesh| &mesh.faces)
            .filter(|face| face.side.is_some_and(|side| sides.contains(&side)))
    }

    /// Marks the faces whose side ids are in `sides` as selected, for drawing.
    pub fn mark_faces(&mut self, sides: &BTreeSet<u32>) {
        for face in self.meshes.iter_mut().flat_map(|mesh| mesh.faces.iter_mut()) {
            face.selected = face.side.is_some_and(|side| sides.contains(&side));
        }
        self.selection_generation = next_generation();
    }

    /// The brush face a ray hits first and where, seeing through point entities, props,
    /// overlays and decals. Used to place overlays and decals on the face under the cursor.
    pub fn surface_face(&self, origin: DVec3, direction: DVec3) -> Option<(FaceHit, DVec3)> {
        self.surface_face_where(origin, direction, |_| true)
    }

    /// The brush face a ray hits first among the brushes `wanted` lets count, its hit
    /// point and its outward normal, seeing through point entities, props, overlays and
    /// decals as [`Scene::surface_face`] does. Faces that instances place are seen
    /// through too, as they cannot be edited.
    pub fn surface_face_where(
        &self,
        origin: DVec3,
        direction: DVec3,
        wanted: impl Fn(&WireMesh) -> bool,
    ) -> Option<(FaceHit, DVec3)> {
        let hit = self.first_surface(origin, direction, false, None, wanted)?;
        let face_hit = FaceHit {
            side: hit.face.side?,
            solid: hit.face.solid?,
            point: hit.point,
        };
        Some((face_hit, hit.normal))
    }

    /// The brush face a ray hits first among the brushes `wanted` lets count, including
    /// the faces instances place, as a line traced through the compiled map meets them.
    pub fn surface_where(
        &self,
        origin: DVec3,
        direction: DVec3,
        wanted: impl Fn(&WireMesh) -> bool,
    ) -> Option<SurfaceHit<'_>> {
        self.first_surface(origin, direction, true, None, wanted)
    }

    /// [`Scene::surface_where`] among the faces `sight` says the 3D view draws: the ray
    /// goes on through a brush whose face it would enter by is hidden, such as a trigger
    /// or a hint brush while tool textures are off, to the face that shows behind it.
    pub fn surface_seen(
        &self,
        origin: DVec3,
        direction: DVec3,
        sight: &Sight,
        wanted: impl Fn(&WireMesh) -> bool,
    ) -> Option<SurfaceHit<'_>> {
        self.first_surface(origin, direction, true, Some(sight), wanted)
    }

    /// The first face a ray hits among the brush faces of meshes `wanted` lets count,
    /// with instanced brush faces among them when `instanced` is set, and only faces
    /// that `sight` sees when one is given.
    fn first_surface(
        &self,
        origin: DVec3,
        direction: DVec3,
        instanced: bool,
        sight: Option<&Sight>,
        wanted: impl Fn(&WireMesh) -> bool,
    ) -> Option<SurfaceHit<'_>> {
        let brush_face = |mesh: &WireMesh, face: &SceneFace| {
            face.side.is_some() || (instanced && mesh.instanced && face.material.is_some())
        };
        let (mesh, distance, plane) = self
            .meshes
            .iter()
            .filter(|mesh| wanted(mesh))
            .filter(|mesh| mesh.model.is_none() && !mesh.decal && mesh.faces.iter().any(|face| brush_face(mesh, face)))
            .filter_map(|mesh| {
                if let Some(sight) = sight {
                    let (distance, plane) = seen_face_hit(mesh, origin, direction, sight)?;
                    return Some((mesh, distance, plane?));
                }
                if let Some((distance, face)) = displacement_hit(mesh, origin, direction) {
                    return Some((mesh, distance, face));
                }
                let (distance, plane) = ray_convex_face(origin, direction, &mesh.planes)?;
                Some((mesh, distance, plane?))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let face = mesh.faces.get(plane)?;
        let point = origin + direction * distance;
        Some(SurfaceHit {
            mesh,
            face,
            point,
            normal: normal_at(face, point),
        })
    }

    /// What a ray lands on first of everything that stands in the map, `sight` sees and
    /// `wanted` lets count, as a click there picks it: a brush face, those instances
    /// place included, a prop where the ray meets its model's triangles, or the box of
    /// any other point entity. A prop whose model has not loaded counts by its box.
    /// Overlays and decals are seen through, pictures and nodes alike. `wanted` leaves
    /// out what the ray should pass through, such as objects that are being placed and
    /// are shown somewhere other than where they are.
    pub fn landing(
        &self,
        origin: DVec3,
        direction: DVec3,
        models: &ModelCache,
        sight: &Sight,
        wanted: impl Fn(&WireMesh) -> bool,
    ) -> Option<Landing> {
        let pictured = self.pictured();
        let (distance, normal, brush) = self
            .meshes
            .iter()
            .filter(|mesh| !mesh.decal && wanted(mesh))
            .filter(|mesh| !mesh.owner.is_some_and(|owner| pictured.contains(&owner)))
            .filter_map(|mesh| landing_on(mesh, origin, direction, models, sight))
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        Some(Landing {
            point: origin + direction * distance,
            normal,
            brush,
        })
    }

    /// The overlays and decals that show a picture on brush faces.
    fn pictured(&self) -> HashSet<Owner> {
        self.meshes
            .iter()
            .filter(|mesh| mesh.decal)
            .filter_map(|mesh| mesh.owner)
            .collect()
    }

    /// The brush face of the map itself nearest to a point and no further than `reach`
    /// from it, passing over tool faces: its side id, the face's point nearest to the
    /// given one, and its outward normal.
    pub fn nearest_face(&self, point: DVec3, reach: f64) -> Option<(u32, DVec3, DVec3)> {
        let (face, nearest, _) = nearest_target(&self.meshes, point, reach, true)?;
        Some((face.side?, nearest, face.normal))
    }

    /// Where a decal at `point` lands: the nearest point of the brush face nearest to it
    /// within `reach`, the map's own or one an instance places, and that face's outward
    /// normal.
    pub fn nearest_decal_face(&self, point: DVec3, reach: f64) -> Option<(DVec3, DVec3)> {
        nearest_target(&self.meshes, point, reach, false).map(|(face, _, drawn)| (drawn, face.normal))
    }

    /// The picture a decal with the texture `material` shows when it is put at `origin`:
    /// its quad and the quad's pieces on the brush faces it lands on, as for the map's
    /// own decals. `sizes` gives the size of each decal texture.
    pub fn decal_picture(&self, origin: DVec3, material: &str, sizes: &DecalSizes) -> (overlay::Overlay, Vec<Piece>) {
        decal_pieces(origin, material, &self.meshes, sizes)
    }

    /// The brush face of the map itself that a ray hits first, with its mesh, seeing
    /// through what [`Scene::surface_face`] sees through.
    pub fn surface_on_map(&self, origin: DVec3, direction: DVec3) -> Option<SurfaceHit<'_>> {
        self.first_surface(origin, direction, false, None, |_| true)
    }

    /// The overlay or decal of the map whose node a ray enters first among those `wanted`
    /// lets count, by entity id, and how far along the ray that is. The node is the
    /// entity's own box, as against the picture it puts on brush faces. What instances
    /// place is passed over, as it is picked as its instance.
    pub fn picture_node_hit(
        &self,
        origin: DVec3,
        direction: DVec3,
        wanted: impl Fn(u32) -> bool,
    ) -> Option<(u32, f64)> {
        let pictured = self.pictured();
        self.meshes
            .iter()
            .filter(|mesh| !mesh.decal && !mesh.instanced)
            .filter_map(|mesh| {
                let owner = mesh.owner.filter(|owner| pictured.contains(owner))?;
                let Owner::Entity(id) = owner else {
                    return None;
                };
                let distance = ray_convex(origin, direction, &mesh.planes)?;
                wanted(id).then_some((id, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The outward normal of the brush face with side id `side` and one of its corners,
    /// which together give the plane it lies in.
    pub fn face_plane(&self, side: u32) -> Option<(DVec3, DVec3)> {
        self.meshes
            .iter()
            .flat_map(|mesh| &mesh.faces)
            .find(|face| face.side == Some(side))
            .and_then(|face| Some((face.normal, *face.vertices.first()?)))
    }

    /// Where the picture `placed` lands on the wall through `anchor` that faces `normal`:
    /// the side ids of the brush faces in that plane it reaches, and its pieces on them.
    /// A picture put on one face runs on over the neighbouring brushes of the same wall.
    pub fn picture_on_plane(&self, placed: &overlay::Overlay, normal: DVec3, anchor: DVec3) -> (Vec<u32>, Vec<Piece>) {
        let mut around = Bounds::EMPTY;
        for corner in placed.world_corners() {
            around.add_point(corner);
        }
        let touches = |bounds: &Bounds| bounds.min.cmple(around.max).all() && bounds.max.cmpge(around.min).all();
        let (mut sides, mut pieces) = (Vec::new(), Vec::new());
        for mesh in self
            .meshes
            .iter()
            .filter(|mesh| !mesh.decal && (touches(&mesh.bounds) || touches(&mesh.geometry_bounds)))
        {
            for face in mesh.faces.iter().filter(|face| in_plane(face, normal, anchor)) {
                let Some(side) = face.side else {
                    continue;
                };
                let before = pieces.len();
                pieces_on_face(placed, &overlay::UPRIGHT_TEXTURE, face, &mut pieces);
                if pieces.len() > before && !sides.contains(&side) {
                    sides.push(side);
                }
            }
        }
        (sides, pieces)
    }

    /// The edges that show which brush faces an overlay lists: the outline of each face
    /// in `sides`, and a line to its middle from `origin`.
    pub fn listed_face_edges(&self, sides: &[u32], origin: DVec3) -> Vec<[DVec3; 2]> {
        let mut edges = Vec::new();
        for face in self
            .meshes
            .iter()
            .filter(|mesh| !mesh.decal)
            .flat_map(|mesh| &mesh.faces)
            .filter(|face| face.side.is_some_and(|side| sides.contains(&side)))
        {
            let count = face.vertices.len();
            if count == 0 {
                continue;
            }
            let middle = face.vertices.iter().sum::<DVec3>() / count as f64;
            match &face.displacement {
                Some(surface) => {
                    edges.extend(surface.outline());
                    edges.push([origin, surface.over(middle).unwrap_or(middle)]);
                }
                None => {
                    edges.extend((0..count).map(|index| [face.vertices[index], face.vertices[(index + 1) % count]]));
                    edges.push([origin, middle]);
                }
            }
        }
        edges
    }

    /// Every owner whose centre cross lies inside the rectangle between two corners in a
    /// 2D view, as a marquee selects. A brush the rectangle only crosses the edge of is
    /// left out, so dragging over a large floor or wall does not pick it up.
    /// With `solids`, brushes of entities count as their own solids rather than entities.
    pub fn owners_touching(&self, axis: Axis2D, corner_a: DVec2, corner_b: DVec2, solids: bool) -> BTreeSet<Owner> {
        let (min, max) = (corner_a.min(corner_b), corner_a.max(corner_b));
        self.meshes_2d()
            .filter(|mesh| !mesh.decal && !mesh.geometry_bounds.is_empty())
            .filter(|mesh| {
                let centre = axis.project(mesh.geometry_bounds.center());
                centre.cmpge(min).all() && centre.cmple(max).all()
            })
            .filter_map(|mesh| picked(mesh, solids))
            .collect()
    }

    /// Every owner whose centre lies inside a convex volume, given as planes whose normals
    /// point inwards: `(normal, distance)` keeps the points where `normal · point >=
    /// distance`. This is how a rectangle dragged in the 3D view selects through its
    /// frustum, picking only what is centred in the part of the view it covers.
    pub fn owners_in_volume(&self, planes: &[(DVec3, f64)], solids: bool) -> BTreeSet<Owner> {
        self.meshes
            .iter()
            .filter(|mesh| !mesh.decal && !mesh.geometry_bounds.is_empty())
            .filter(|mesh| {
                let centre = mesh.geometry_bounds.center();
                planes.iter().all(|(normal, distance)| normal.dot(centre) >= *distance)
            })
            .filter_map(|mesh| picked(mesh, solids))
            .collect()
    }
}

#[cfg(test)]
impl Scene {
    /// Everything the scene shows, mesh by mesh in an order that does not depend on
    /// theirs, so two scenes can be compared whatever way they were put together.
    pub fn outline(&self) -> Vec<String> {
        let mut meshes: Vec<String> = self
            .meshes
            .iter()
            .filter(|mesh| !mesh.is_hole())
            .map(|mesh| {
                let faces: Vec<String> = mesh
                    .faces
                    .iter()
                    .map(|face| {
                        format!(
                            "{:?} {:?} {:?} {:?} {:?}",
                            face.side, face.solid, face.material, face.vertices, face.normal
                        )
                    })
                    .collect();
                let mut edges: Vec<String> = mesh.edges.iter().map(|edge| format!("{edge:?}")).collect();
                edges.sort();
                format!(
                    "{:?} {:?} decal={} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {edges:?} {faces:?}",
                    mesh.owner,
                    mesh.solid,
                    mesh.decal,
                    mesh.color,
                    mesh.bounds,
                    mesh.geometry_bounds,
                    mesh.origin,
                    mesh.model.as_ref().map(|model| (&model.key, model.transform)),
                    mesh.sprite,
                    mesh.text,
                )
            })
            .collect();
        meshes.sort();
        meshes
    }
}

/// The owner a click on `mesh` selects: the mesh's own solid when `solids` is set and it
/// has one, otherwise its owner. A mesh without an owner cannot be picked.
fn picked(mesh: &WireMesh, solids: bool) -> Option<Owner> {
    let owner = mesh.owner?;
    match mesh.solid {
        Some(id) if solids => Some(Owner::Solid(id)),
        _ => Some(owner),
    }
}

fn projected_area(axis: Axis2D, bounds: &Bounds) -> f64 {
    let size = axis.project(bounds.size());
    size.x * size.y
}

/// Shortest distance from a point to a line segment.
fn segment_distance(point: DVec2, a: DVec2, b: DVec2) -> f64 {
    let along = b - a;
    let length = along.length_squared();
    let t = if length > 0.0 {
        ((point - a).dot(along) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    point.distance(a + along * t)
}

/// What a 3D view draws, so clicks there pick only what can be seen and pass through
/// what is hidden to whatever shows behind it.
pub struct Sight<'a> {
    /// Whether faces of a material are drawn; `None` asks about a point entity's box.
    pub draws: &'a dyn Fn(Option<&str>) -> bool,
    /// Whether the editor models some point entity classes show are drawn.
    pub helpers: bool,
    /// Where the camera is, when props past their fade distance are left out.
    pub fade_eye: Option<DVec3>,
    /// Whether the faces of a prop with a material are drawn when seen from behind.
    pub behind: &'a dyn Fn(&str) -> bool,
}

impl Sight<'_> {
    /// Sees everything in the map, as the wireframe view and the tools do.
    pub const EVERYTHING: Sight<'static> = Sight {
        draws: &draws_everything,
        helpers: true,
        fade_eye: None,
        behind: &shows_both_sides,
    };

    /// Whether the prop or editor model a mesh shows is drawn.
    fn sees_model(&self, mesh: &WireMesh) -> bool {
        let Some(instance) = &mesh.model else {
            return true;
        };
        if instance.helper && !self.helpers {
            return false;
        }
        self.fade_eye.is_none_or(|eye| {
            let distance = instance.transform.w_axis.truncate().distance(eye);
            instance.fade_max <= 0.0 || distance <= f64::from(instance.fade_max)
        })
    }

    /// Whether a face is drawn.
    fn sees_face(&self, face: &SceneFace) -> bool {
        (self.draws)(face.material.as_deref())
    }
}

fn draws_everything(_: Option<&str>) -> bool {
    true
}

fn shows_both_sides(_: &str) -> bool {
    true
}

/// How far along a ray it meets a mesh where the mesh is drawn: a prop must be shown and
/// is hit where one of its faces shows on the side the ray comes from, and a brush is hit
/// only where the face the ray enters through is drawn, since faces are seen from the
/// front only.
fn seen_hit(mesh: &WireMesh, origin: DVec3, direction: DVec3, models: &ModelCache, sight: &Sight) -> Option<f64> {
    if !sight.sees_model(mesh) {
        return None;
    }
    let loaded = mesh
        .model
        .as_ref()
        .and_then(|instance| Some((instance, models.get(&instance.key)?.as_deref()?)));
    match loaded {
        Some((instance, model)) => ray_model(origin, direction, instance, model, sight.behind),
        None => seen_face_hit(mesh, origin, direction, sight).map(|(distance, _)| distance),
    }
}

/// How far along a ray it meets a brush or box where the face it enters through is
/// drawn, and that face's index; a displacement counts where its surface is.
fn seen_face_hit(mesh: &WireMesh, origin: DVec3, direction: DVec3, sight: &Sight) -> Option<(f64, Option<usize>)> {
    if mesh.decal && mesh.planes.is_empty() {
        return picture_hit(mesh, origin, direction).map(|distance| (distance, None));
    }
    if let Some((distance, face)) = displacement_hit(mesh, origin, direction) {
        return sight.sees_face(&mesh.faces[face]).then_some((distance, Some(face)));
    }
    let (distance, plane) = ray_convex_face(origin, direction, &mesh.planes)?;
    let seen = match plane.and_then(|plane| mesh.faces.get(plane)) {
        Some(face) => sight.sees_face(face),
        None => mesh.faces.is_empty() || mesh.faces.iter().any(|face| sight.sees_face(face)),
    };
    seen.then_some((distance, plane))
}

/// A face's outward normal at `point` on it: a displacement's where it is sculpted.
fn normal_at(face: &SceneFace, point: DVec3) -> DVec3 {
    face.displacement
        .as_ref()
        .and_then(|surface| Some(surface.normals[surface.nearest_vertex(point)?]))
        .unwrap_or(face.normal)
}

/// How far along a ray it lands on a mesh where `sight` sees it, the outward normal
/// there and whether that is a brush face, for [`Scene::landing`]. A loaded model is met
/// at its triangles alone, so the ray passes through the gaps in a fence; its box is
/// tried first, which costs less, unless it is an editor model outlined by its class's
/// box instead of its own.
fn landing_on(
    mesh: &WireMesh,
    origin: DVec3,
    direction: DVec3,
    models: &ModelCache,
    sight: &Sight,
) -> Option<(f64, DVec3, bool)> {
    if !sight.sees_model(mesh) {
        return None;
    }
    let loaded = mesh
        .model
        .as_ref()
        .and_then(|instance| Some((instance, models.get(&instance.key)?.as_deref()?)));
    if let Some((instance, model)) = loaded {
        if !instance.helper {
            ray_box(origin, direction, &mesh.bounds)?;
        }
        let (local_origin, local_direction) = model_ray(origin, direction, instance, model)?;
        let (distance, normal) = model.ray_face(local_origin, local_direction, f64::INFINITY, sight.behind)?;
        let outward = DMat3::from_mat4(instance.transform).inverse().transpose() * normal;
        return Some((distance, outward.try_normalize()?, false));
    }
    if let Some((distance, index)) = displacement_hit(mesh, origin, direction) {
        let face = &mesh.faces[index];
        let normal = normal_at(face, origin + direction * distance);
        return sight.sees_face(face).then_some((distance, normal, true));
    }
    let (distance, plane) = ray_convex_face(origin, direction, &mesh.planes)?;
    let plane = plane?;
    let face = mesh.faces.get(plane);
    let seen = match face {
        Some(face) => sight.sees_face(face),
        None => mesh.faces.is_empty() || mesh.faces.iter().any(|face| sight.sees_face(face)),
    };
    let brush = face.is_some_and(|face| face.material.is_some());
    seen.then_some((distance, mesh.planes[plane].normal, brush))
}

/// The nearest displacement surface of a mesh that a ray meets: how far along the ray,
/// and the face's index among the mesh's faces.
fn displacement_hit(mesh: &WireMesh, origin: DVec3, direction: DVec3) -> Option<(f64, usize)> {
    mesh.faces
        .iter()
        .enumerate()
        .filter_map(|(index, face)| Some((face.displacement.as_ref()?.ray_hit(origin, direction)?, index)))
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// How far along a ray it meets the picture of an overlay or decal that does not lie in
/// one plane, a little before the surface it is on so the picture is picked over it.
fn picture_hit(mesh: &WireMesh, origin: DVec3, direction: DVec3) -> Option<f64> {
    mesh.faces
        .iter()
        .flat_map(|face| {
            let corners = &face.vertices;
            (1..corners.len().saturating_sub(1))
                .filter_map(move |next| ray_triangle(origin, direction, corners[0], corners[next], corners[next + 1]))
        })
        .min_by(f64::total_cmp)
        .map(|distance| (distance - DECAL_PICK_DEPTH).max(0.0))
}

/// A ray in the space of a placed model, when it passes through the model's box: where it
/// starts and its direction there. An affine transform keeps distances along the ray in
/// proportion, so a distance found with it is the distance in the world.
fn model_ray(origin: DVec3, direction: DVec3, instance: &ModelInstance, model: &Model) -> Option<(DVec3, DVec3)> {
    if instance.transform.determinant().abs() < 1e-12 {
        return None;
    }
    let inverse = instance.transform.inverse();
    let local_origin = inverse.transform_point3(origin);
    let local_direction = inverse.transform_vector3(direction);
    let local_bounds = Bounds {
        min: DVec3::from_array(model.min.map(f64::from)),
        max: DVec3::from_array(model.max.map(f64::from)),
    };
    ray_box(local_origin, local_direction, &local_bounds)?;
    Some((local_origin, local_direction))
}

/// Distance along a ray to the nearest triangle of a placed model. Triangles met from
/// behind count when `behind` says so of their material. Nothing places a model mirrored,
/// so its triangles face the same way in the model's own space.
fn ray_model(
    origin: DVec3,
    direction: DVec3,
    instance: &ModelInstance,
    model: &Model,
    behind: impl Fn(&str) -> bool,
) -> Option<f64> {
    let (local_origin, local_direction) = model_ray(origin, direction, instance, model)?;
    model.ray_hit(local_origin, local_direction, f64::INFINITY, behind)
}

/// A sight line: where it starts, its unit direction, how long it is and the box around
/// it.
struct Line {
    from: DVec3,
    direction: DVec3,
    length: f64,
    bounds: Bounds,
}

/// Whether a mesh is of a kind that can stand in a sight line's way at all: a prop, or a
/// brush with faces of its own, which with `instances` includes the brushes that
/// instances place. Decals, point entity boxes and meshes that belong to nothing never
/// do.
fn blocks_lines(mesh: &WireMesh, instances: bool) -> bool {
    let brush_face =
        |face: &SceneFace| face.side.is_some() || (instances && mesh.instanced && face.material.is_some());
    !mesh.decal
        && mesh.owner.is_some()
        && (mesh.model.is_some() || (mesh.sprite.is_none() && mesh.faces.iter().any(brush_face)))
}

/// Whether a mesh that [`blocks_lines`] stands in the way of `line`: a prop when the line
/// meets one of its triangles, or its box while its model is not loaded, and a brush when
/// the face the line enters it through, or its displacement where the line meets it, is
/// `drawn`. A prop's triangle that faces away from the start of the line counts when
/// `behind` says so of its material.
fn blocks_line(
    mesh: &WireMesh,
    line: &Line,
    models: &ModelCache,
    drawn: &impl Fn(&SceneFace) -> bool,
    behind: &impl Fn(&str) -> bool,
) -> bool {
    if !(mesh.bounds.min.cmple(line.bounds.max).all() && mesh.bounds.max.cmpge(line.bounds.min).all()) {
        return false;
    }
    let (from, direction, length) = (line.from, line.direction, line.length);
    if let Some(instance) = &mesh.model {
        return match models.get(&instance.key).and_then(Option::as_deref) {
            Some(model) => model_ray(from, direction, instance, model)
                .is_some_and(|(origin, direction)| model.ray_blocked(origin, direction, length, behind)),
            None => displacement_hit(mesh, from, direction)
                .map(|(distance, _)| distance)
                .or_else(|| ray_convex(from, direction, &mesh.planes))
                .is_some_and(|distance| distance < length),
        };
    }
    if let Some((distance, face)) = displacement_hit(mesh, from, direction) {
        return distance < length && drawn(&mesh.faces[face]);
    }
    ray_convex_face(from, direction, &mesh.planes).is_some_and(|(distance, plane)| {
        distance < length && plane.and_then(|plane| mesh.faces.get(plane)).is_none_or(drawn)
    })
}

/// The box a sight line must pass for a mesh to stand in its way: everything the mesh
/// draws and its own geometry, and for a prop every vertex of its model, which can reach
/// outside the model's box. `None` for a mesh without a box.
fn blocker_box(mesh: &WireMesh, models: &ModelCache) -> Option<Bounds> {
    let mut bounds = mesh.bounds;
    for corner in [mesh.geometry_bounds.min, mesh.geometry_bounds.max] {
        if !mesh.geometry_bounds.is_empty() {
            bounds.add_point(corner);
        }
    }
    let model = mesh
        .model
        .as_ref()
        .and_then(|instance| Some((instance, models.get(&instance.key)?.as_deref()?)));
    if let Some((instance, model)) = model {
        let (min, max) = model.extent();
        if (0..3).all(|axis| min[axis] <= max[axis]) {
            for corner in 0..8 {
                let point: [f32; 3] = std::array::from_fn(|axis| if corner >> axis & 1 == 0 { min[axis] } else { max[axis] });
                bounds.add_point(instance.transform.transform_point3(DVec3::from_array(point.map(f64::from))));
            }
        }
    }
    bounds.min.cmple(bounds.max).all().then_some(bounds)
}

/// The most meshes a leaf of [`Blockers`] holds.
const BLOCKER_LEAF: usize = 4;
/// How far a box of [`Blockers`] is grown, plus [`BLOCKER_PAD_SHARE`] of each coordinate:
/// more than its corners lose when they are stored as single-precision numbers.
const BLOCKER_PAD: f64 = 0.25;
const BLOCKER_PAD_SHARE: f64 = 1.0e-6;

/// One box of [`Blockers`].
#[derive(Clone, Copy)]
struct BlockerNode {
    min: [f32; 3],
    max: [f32; 3],
    /// A leaf's first mesh, or an inner node's first child; the second follows it.
    first: u32,
    /// A leaf's meshes; 0 for an inner node.
    count: u32,
}

/// The meshes of a scene that can stand in a sight line's way, by their number among the
/// scene's meshes, sorted into a tree of boxes. A line then tries the few meshes whose
/// boxes it passes instead of every mesh of the map: a city has tens of thousands of
/// meshes and hundreds of glows, each asking every frame the camera moves.
///
/// Sorting the tree takes milliseconds on such a map, too long to do after every edit,
/// so an edit only sets the meshes it changed loose ([`Blockers::loosen`]): the tree no
/// longer speaks for those, and a line tries each of them itself.
#[derive(Default)]
pub struct Blockers {
    nodes: Vec<BlockerNode>,
    meshes: Vec<u32>,
    /// Whether the brushes that instances place were sorted in.
    instances: bool,
    /// The meshes that changed since the tree was sorted, by number.
    loose: Vec<u32>,
    /// Whether each mesh number is in `loose`. It is as long as the largest loose number
    /// needs; a number past its end is not loose.
    is_loose: Vec<bool>,
}

impl Blockers {
    /// The most meshes that can be loose before sorting the tree again is the better
    /// deal: every line tries all of them.
    const LOOSE_MOST: usize = 256;

    /// Sorts meshes, each with its number and its box, into a tree. `instances` says
    /// whether the brushes that instances place are among them.
    fn new(mut boxes: Vec<(u32, Bounds)>, instances: bool) -> Self {
        let mut nodes = vec![BlockerNode {
            min: [0.0; 3],
            max: [0.0; 3],
            first: 0,
            count: boxes.len() as u32,
        }];
        let mut pending = vec![0usize];
        while let Some(index) = pending.pop() {
            let BlockerNode { first, count, .. } = nodes[index];
            let range = first as usize..(first + count) as usize;
            let mut around = Bounds::EMPTY;
            let mut middles = Bounds::EMPTY;
            for (_, bounds) in &boxes[range.clone()] {
                around.add_point(bounds.min);
                around.add_point(bounds.max);
                middles.add_point(bounds.min + bounds.max);
            }
            let pad = |value: f64| BLOCKER_PAD + value.abs() * BLOCKER_PAD_SHARE;
            nodes[index].min = around.min.to_array().map(|value| (value - pad(value)) as f32);
            nodes[index].max = around.max.to_array().map(|value| (value + pad(value)) as f32);
            if range.len() <= BLOCKER_LEAF {
                continue;
            }
            let spread = middles.max - middles.min;
            let axis = if spread.x >= spread.y && spread.x >= spread.z {
                0
            } else if spread.y >= spread.z {
                1
            } else {
                2
            };
            let half = range.len() / 2;
            boxes[range].select_nth_unstable_by(half, |a, b| (a.1.min + a.1.max)[axis].total_cmp(&(b.1.min + b.1.max)[axis]));
            let children = nodes.len() as u32;
            nodes[index].first = children;
            nodes[index].count = 0;
            let child = |first, count| BlockerNode {
                min: [0.0; 3],
                max: [0.0; 3],
                first,
                count,
            };
            nodes.push(child(first, half as u32));
            nodes.push(child(first + half as u32, count - half as u32));
            pending.push(children as usize);
            pending.push(children as usize + 1);
        }
        Self {
            nodes,
            meshes: boxes.into_iter().map(|(mesh, _)| mesh).collect(),
            instances,
            loose: Vec::new(),
            is_loose: Vec::new(),
        }
    }

    /// Sets the meshes numbered `changed` loose, after an edit that changed only them,
    /// so the tree need not be sorted again. Returns `false` when too many meshes are
    /// loose by now, and the scene's [`Scene::blockers`] should be made anew.
    pub fn loosen(&mut self, changed: &[usize]) -> bool {
        for &index in changed {
            if self.is_loose.len() <= index {
                self.is_loose.resize(index + 1, false);
            }
            if !std::mem::replace(&mut self.is_loose[index], true) {
                self.loose.push(index as u32);
            }
        }
        self.loose.len() <= Self::LOOSE_MOST
    }

    /// Whether `blocks` says yes for any of the meshes whose boxes `line` passes, given
    /// each one's number among the scene's meshes. Loose meshes are left to the caller.
    fn any_along(&self, line: &Line, mut blocks: impl FnMut(usize) -> bool) -> bool {
        if self.meshes.is_empty() {
            return false;
        }
        let mut stack = [0u32; 64];
        let mut depth = 1;
        while depth > 0 {
            depth -= 1;
            let node = &self.nodes[stack[depth] as usize];
            if !line_passes(line, node) {
                continue;
            }
            if node.count == 0 {
                stack[depth] = node.first;
                stack[depth + 1] = node.first + 1;
                depth += 2;
                continue;
            }
            let leaf = node.first as usize..(node.first + node.count) as usize;
            let sorted = self.meshes[leaf]
                .iter()
                .filter(|mesh| !self.is_loose.get(**mesh as usize).is_some_and(|loose| *loose));
            if sorted.into_iter().any(|mesh| blocks(*mesh as usize)) {
                return true;
            }
        }
        false
    }
}

/// Whether a sight line passes through a box of [`Blockers`].
fn line_passes(line: &Line, node: &BlockerNode) -> bool {
    let mut near = 0.0f64;
    let mut far = line.length;
    for axis in 0..3 {
        let (low, high) = (f64::from(node.min[axis]), f64::from(node.max[axis]));
        let (start, step) = (line.from[axis], line.direction[axis]);
        if step == 0.0 {
            if start < low || start > high {
                return false;
            }
            continue;
        }
        let (first, second) = ((low - start) / step, (high - start) / step);
        near = near.max(first.min(second));
        far = far.min(first.max(second));
        if near > far {
            return false;
        }
    }
    true
}

/// Distance along a ray to an axis-aligned box, or 0 when it starts inside.
fn ray_box(origin: DVec3, direction: DVec3, bounds: &Bounds) -> Option<f64> {
    let mut near = f64::NEG_INFINITY;
    let mut far = f64::INFINITY;
    for axis in 0..3 {
        let (start, step) = (origin[axis], direction[axis]);
        let (low, high) = (bounds.min[axis], bounds.max[axis]);
        if step.abs() < 1e-12 {
            if start < low || start > high {
                return None;
            }
            continue;
        }
        let (t1, t2) = ((low - start) / step, (high - start) / step);
        near = near.max(t1.min(t2));
        far = far.min(t1.max(t2));
    }
    (near <= far && far >= 0.0).then_some(near.max(0.0))
}

/// Distance along the ray to where it enters a convex volume, or `None` on a miss.
/// A ray starting inside the volume misses it, so clicking from inside a brush picks
/// what is beyond it, as faces seen from inside are not drawn either.
fn ray_convex(origin: DVec3, direction: DVec3, planes: &[Plane]) -> Option<f64> {
    ray_convex_face(origin, direction, planes).map(|(distance, _)| distance)
}

/// Like [`ray_convex`], also giving the index of the plane the ray enters through.
pub(crate) fn ray_convex_face(origin: DVec3, direction: DVec3, planes: &[Plane]) -> Option<(f64, Option<usize>)> {
    if planes.is_empty() || planes.iter().all(|plane| plane.distance(origin) <= 0.0) {
        return None;
    }
    let mut enter: f64 = 0.0;
    let mut entered = None;
    let mut exit = f64::INFINITY;
    for (index, plane) in planes.iter().enumerate() {
        let facing = plane.normal.dot(direction);
        let distance = plane.distance(origin);
        if facing.abs() < 1e-12 {
            if distance > 0.0 {
                return None;
            }
            continue;
        }
        let t = -distance / facing;
        if facing < 0.0 {
            if t > enter || entered.is_none() {
                enter = enter.max(t);
                entered = Some(index);
            }
        } else {
            exit = exit.min(t);
        }
        if enter > exit {
            return None;
        }
    }
    Some((enter, entered))
}

/// How far towards its instance's colour the 2D views draw what an instance places.
const INSTANCE_COLOR_SHARE: f32 = 0.6;

/// The colour of a mesh an instance places: its own, drawn most of the way towards the
/// instance entity's, so the contents read as one instance in the 2D views.
fn instance_color(own: Color32, instance: Color32) -> Color32 {
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * INSTANCE_COLOR_SHARE).round() as u8;
    Color32::from_rgb(mix(own.r(), instance.r()), mix(own.g(), instance.g()), mix(own.b(), instance.b()))
}

fn to_color(color: Option<[u8; 3]>) -> Color32 {
    color.map_or(DEFAULT_COLOR, |[r, g, b]| Color32::from_rgb(r, g, b))
}

/// An edge by its two quantized ends, the smaller first, so both directions match.
type EdgeKey = ([i64; 3], [i64; 3]);

fn quantize(point: DVec3) -> [i64; 3] {
    (point * EDGE_QUANTIZE).round().as_i64vec3().to_array()
}

/// `touched` with the brush entity of every brush it names. Under a cordon a brush
/// entity is shown or left out whole, so moving one of its brushes across the cordon
/// changes all of them.
fn with_brush_owners(vmf: &Vmf, touched: &Touched) -> Touched {
    let mut whole = touched.clone();
    let owners = touched
        .solids
        .iter()
        .filter_map(|id| vmf.solid_with_owner(*id))
        .filter(|(entity, _)| !is_worldspawn(entity))
        .filter_map(|(entity, _)| entity.id());
    whole.entities.extend(owners);
    whole
}

/// One mesh to build: a brush of the world or of an entity, or a point entity.
#[derive(Clone, Copy)]
enum Part<'a> {
    Brush(&'a Entity, &'a Solid, Option<&'a EntityClass>),
    Point(&'a Entity, Option<&'a EntityClass>),
}

/// What [`Scene::patch`] has changed so far.
#[derive(Default)]
struct PatchStep {
    /// The meshes replaced, taken out or added.
    changed: Vec<usize>,
    /// Their bounds before, in the same order; empty for an added mesh, and for one
    /// that had no faces.
    previous: Vec<Bounds>,
    /// Where they were before, in the same order, faces or not; empty for an added mesh.
    places: Vec<Bounds>,
    /// The meshes of which only the normals shared with a neighbour changed.
    joined: Vec<usize>,
    /// The side ids of changed brushes' faces, old and new, which overlays may list.
    sides: HashSet<u32>,
    /// The bounds of changed brushes and entities, old and new, which decals may lie on.
    moved: Vec<Bounds>,
}

impl PatchStep {
    /// Notes a mesh as it was before a change or as it is after it, for the overlays
    /// and decals that lie on it.
    fn note(&mut self, mesh: &WireMesh) {
        if !mesh.decal && !mesh.is_hole() {
            self.sides.extend(mesh.faces.iter().filter_map(|face| face.side));
            self.moved.push(mesh.bounds);
        }
    }
}

/// A patch that would rebuild more than one mesh in this many gives way to building
/// the whole scene, which is spread over every processor core.
const PATCH_SHARE: usize = 3;

/// Once more than one mesh in this many is a hole, the whole scene is built again.
const HOLE_SHARE: usize = 8;

/// Face numbers may run this far past twice the number of faces before the whole scene
/// is built again and its faces are numbered from 0.
const SPARE_FACES: usize = 4096;

/// Below this many items [`map_many`] works on the calling thread, as starting threads
/// would take longer than the work.
const MANY: usize = 64;

/// Maps `items` in order, on every processor core when there are many of them.
fn map_many<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < MANY {
        items.iter().map(work).collect()
    } else {
        parallel_map(items, work)
    }
}

/// Whether nothing but the entity's own mesh is read from it: a point entity without a
/// name that is a prop, an overlay or a decal. The map's lights, sounds, smoke and ropes
/// read named entities, brush entities and entities of their own classes, so a change
/// to one of these leaves all of them as they are.
fn read_by_none(entity: &Entity) -> bool {
    let class = entity.classname();
    let prop = class.get(..5).is_some_and(|start| start.eq_ignore_ascii_case("prop_"));
    let plain = prop || is_overlay(entity) || is_decal(entity);
    plain && entity.get("targetname").is_none() && entity.solids().next().is_none()
}

/// The ids of the entities of `vmf` that its lights, sounds, smoke or ropes may read.
fn read_entities(vmf: &Vmf) -> HashSet<u32> {
    vmf.entities()
        .filter(|entity| !read_by_none(entity))
        .filter_map(Entity::id)
        .collect()
}

fn is_worldspawn(entity: &Entity) -> bool {
    entity.classname().eq_ignore_ascii_case("worldspawn")
}

fn is_overlay(entity: &Entity) -> bool {
    entity.classname().eq_ignore_ascii_case(overlay::OVERLAY_CLASS)
}

fn is_decal(entity: &Entity) -> bool {
    entity.classname().eq_ignore_ascii_case(overlay::DECAL_CLASS)
}

/// The box a click in 3D picks an overlay's or decal's node by: its own box, grown to at
/// least an ordinary point entity's, as the picture no longer picks it and its FGD box
/// is far smaller than the icon drawn there.
fn node_pick_bounds(origin: DVec3, bounds: &Bounds) -> Bounds {
    let half = DVec3::splat(POINT_ENTITY_HALF_SIZE);
    Bounds {
        min: bounds.min.min(origin - half),
        max: bounds.max.max(origin + half),
    }
}

/// The mesh of one brush of `entity`. A world brush has its own editor colour and is
/// selected by itself; a brush of an entity has the entity's colour and selects it.
fn owned_brush_mesh(entity: &Entity, solid: &Solid, class: Option<&EntityClass>) -> Option<WireMesh> {
    let (color, owner) = if is_worldspawn(entity) {
        (solid.editor_color(), solid.id().map(Owner::Solid))
    } else {
        let color = entity.editor_color().or_else(|| class.and_then(|class| class.color));
        (color.or_else(|| solid.editor_color()), entity.id().map(Owner::Entity))
    };
    let mut mesh = brush_mesh(solid, to_color(color), owner)?;
    mesh.shadowless = !is_worldspawn(entity) && shadows_off(entity);
    Some(mesh)
}

/// Whether an entity's keys tell it not to cast shadows: `disableshadows` set, or
/// `vrad_brush_cast_shadows` cleared, which keeps a brush entity out of the compiled
/// lightmaps' shadows.
fn shadows_off(entity: &Entity) -> bool {
    let key_is = |key: &str, wanted: &str| entity.get(key).is_some_and(|value| value.trim() == wanted);
    key_is("disableshadows", "1") || key_is("vrad_brush_cast_shadows", "0")
}

/// The box an entity without brushes takes up in the world: its loaded model's rotated
/// bounds, or else its FGD class's box, as the views draw it. `None` for an entity
/// without an origin.
pub fn point_entity_bounds(entity: &Entity, game_data: Option<&GameData>, models: &ModelCache) -> Option<Bounds> {
    let class = game_data.and_then(|data| data.class(entity.classname()));
    point_mesh(entity, class, models, DVec3::ONE).map(|mesh| mesh.bounds)
}

/// The mesh of an entity without brushes: its loaded model, outlined by the model's
/// rotated bounding box, or else the box its FGD class gives, or a small box, which also
/// stands in for a model that is still loading. `scale` stretches the model along the
/// world's axes. `None` for an entity without an origin.
fn point_mesh(
    entity: &Entity,
    class: Option<&EntityClass>,
    models: &ModelCache,
    scale: DVec3,
) -> Option<WireMesh> {
    let origin = entity.origin()?;
    let color = to_color(entity.editor_color().or_else(|| class.and_then(|class| class.color)));
    let owner = entity.id().map(Owner::Entity);
    if let Some(text) = WorldText::read(entity, class, origin) {
        return Some(text_mesh(text, color, owner));
    }
    let class_box = class.and_then(|class| class.size).map(|(min, max)| Bounds {
        min: origin + DVec3::from_array(min),
        max: origin + DVec3::from_array(max),
    });
    let bounds = class_box.unwrap_or_else(|| {
        let (min, max) = point_entity_box(entity.classname());
        Bounds {
            min: origin + min,
            max: origin + max,
        }
    });
    let picked = if is_overlay(entity) || is_decal(entity) {
        node_pick_bounds(origin, &bounds)
    } else {
        bounds
    };
    let mut mesh = WireMesh {
        color,
        edges: box_edges(&bounds),
        faces: Vec::new(),
        bounds,
        geometry_bounds: bounds,
        planes: box_planes(&picked),
        owner,
        solid: None,
        selected: false,
        model: None,
        awaited: None,
        sprite: None,
        text: None,
        origin: Some(origin),
        first_face: None,
        shadowless: false,
        decal: false,
        instanced: false,
    };
    let sprite = entity_sprite(entity, class);
    let key = entity_model_key(entity, class).filter(|key| match models.get(key) {
        Some(model) => model.is_some(),
        None => models.is_loading(key),
    });
    let Some(key) = key else {
        mesh.faces = box_faces(&bounds);
        mesh.sprite = sprite;
        return Some(mesh);
    };
    let model = models.get(&key).cloned().flatten();
    let own_model = entity
        .get("model")
        .is_some_and(|path| path.trim().to_ascii_lowercase().ends_with(".mdl"));
    let instance = ModelInstance {
        key,
        transform: if class.is_some_and(|class| class.light_prop) {
            light_prop_transform(origin, entity)
        } else {
            stretched(entity_transform(origin, entity), scale)
        },
        casts_shadows: own_model && !shadows_off(entity),
        helper: !own_model,
        fade_max: if own_model { fade_distance(entity) } else { 0.0 },
    };
    let hull = class_box.filter(|_| !own_model);
    match model {
        Some(model) => mesh.show_model(instance, hull, &model),
        None => {
            mesh.awaited = Some(Box::new(AwaitedModel { instance, hull, sprite }));
        }
    }
    Some(mesh)
}

/// The mesh of an entity that shows text: the rectangle around the text, which is what is
/// outlined, clicked and measured. The 3D view draws the letters themselves.
fn text_mesh(text: WorldText, color: Color32, owner: Option<Owner>) -> WireMesh {
    let corners = text.corners();
    let normal = text.normal();
    let depth = normal * TEXT_PICK_DEPTH;
    let mut bounds = Bounds::EMPTY;
    for corner in corners {
        bounds.add_point(corner + depth);
        bounds.add_point(corner - depth);
    }
    let across = (corners[1] - corners[0]).normalize_or_zero();
    let along = (corners[3] - corners[0]).normalize_or_zero();
    let facing = |normal: DVec3, point: DVec3| Plane {
        normal,
        dist: normal.dot(point),
    };
    WireMesh {
        color,
        edges: (0..4).map(|at| [corners[at], corners[(at + 1) % 4]]).collect(),
        faces: Vec::new(),
        planes: vec![
            facing(normal, corners[0] + depth),
            facing(-normal, corners[0] - depth),
            facing(-across, corners[0]),
            facing(across, corners[1]),
            facing(-along, corners[0]),
            facing(along, corners[3]),
        ],
        bounds,
        geometry_bounds: bounds,
        owner,
        solid: None,
        selected: false,
        model: None,
        awaited: None,
        sprite: None,
        origin: Some(text.origin),
        text: Some(text),
        first_face: None,
        shadowless: false,
        decal: false,
        instanced: false,
    }
}

/// Where each brush face is among `meshes`, by side id: the mesh's index and the face's
/// index in it.
fn faces_by_side(meshes: &[WireMesh]) -> HashMap<u32, (usize, usize)> {
    meshes
        .iter()
        .enumerate()
        .flat_map(|(mesh_index, mesh)| {
            mesh.faces
                .iter()
                .enumerate()
                .filter_map(move |(face_index, face)| Some((face.side?, (mesh_index, face_index))))
        })
        .collect()
}

/// [`faces_by_side`] of the faces with these side ids alone.
fn places_of_sides(meshes: &[WireMesh], sides: &HashSet<u32>) -> HashMap<u32, (usize, usize)> {
    meshes
        .iter()
        .enumerate()
        .flat_map(|(mesh_index, mesh)| {
            mesh.faces.iter().enumerate().filter_map(move |(face_index, face)| {
                let side = face.side.filter(|side| sides.contains(side))?;
                Some((side, (mesh_index, face_index)))
            })
        })
        .collect()
}

/// The side ids an overlay's `sides` key lists.
fn overlay_sides(entity: &Entity) -> impl Iterator<Item = u32> + '_ {
    entity
        .get("sides")
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|word| word.parse::<u32>().ok())
}

/// The size in world units of the picture a decal entity projects.
fn decal_size(material: &str, sizes: &DecalSizes) -> DVec2 {
    sizes
        .get(&decal_key(material))
        .copied()
        .flatten()
        .unwrap_or(DVec2::splat(DEFAULT_DECAL_SIZE))
}

/// A decal entity's origin and how far from it a brush can be and still carry part of
/// its picture.
fn decal_reach(entity: &Entity, sizes: &DecalSizes) -> Option<(DVec3, f64)> {
    let size = decal_size(entity.get("texture")?, sizes);
    Some((entity.origin()?, size.length().max(overlay::DECAL_REACH)))
}

/// Whether `point` is inside `bounds` or no further than `reach` from it along each axis.
fn within(bounds: &Bounds, point: DVec3, reach: f64) -> bool {
    let reach = DVec3::splat(reach);
    point.cmpge(bounds.min - reach).all() && point.cmple(bounds.max + reach).all()
}

/// The picture of one overlay or decal entity, cut to the faces of `brushes` it lies
/// on. `by_side` is [`faces_by_side`] of the same brushes, which overlays need. `None`
/// for an entity without a material or a place.
fn picture_mesh(
    entity: &Entity,
    brushes: &[WireMesh],
    by_side: Option<&HashMap<u32, (usize, usize)>>,
    game_data: Option<&GameData>,
    sizes: &DecalSizes,
) -> Option<WireMesh> {
    let (material, placed, pieces) = if is_overlay(entity) {
        let pieces = by_side.map_or_else(Vec::new, |by_side| overlay_pieces(entity, brushes, by_side));
        (entity.get("material"), overlay::Overlay::of(entity), pieces)
    } else {
        let placed = entity
            .origin()
            .zip(entity.get("texture"))
            .map(|(origin, material)| decal_pieces(origin, material, brushes, sizes));
        let (placed, pieces) = placed.map_or((None, Vec::new()), |(placed, pieces)| (Some(placed), pieces));
        (entity.get("texture"), placed, pieces)
    };
    let material = material.filter(|name| !name.trim().is_empty())?;
    let placed = placed?;
    let class = game_data.and_then(|data| data.class(entity.classname()));
    let color = entity.editor_color().or_else(|| class.and_then(|class| class.color));
    Some(decal_mesh(entity, material, &placed, pieces, to_color(color)))
}

/// The mesh of the rope `entity` hangs towards the entity its `NextKey` names, which
/// `ends` finds; `None` for an entity that hangs none.
fn rope_mesh(
    entity: &Entity,
    ends: &rope::Ends,
    game_data: Option<&GameData>,
    sizes: &DecalSizes,
) -> Option<WireMesh> {
    let class = game_data.and_then(|data| data.class(entity.classname()));
    let color = entity.editor_color().or_else(|| class.and_then(|class| class.color));
    Rope::read(entity, ends)?.mesh(entity, sizes, to_color(color))
}

/// The pieces of an overlay on the faces its `sides` key lists.
fn overlay_pieces(entity: &Entity, brushes: &[WireMesh], by_side: &HashMap<u32, (usize, usize)>) -> Vec<Piece> {
    let Some(placed) = overlay::Overlay::of(entity) else {
        return Vec::new();
    };
    let texture = overlay::texture_corners(entity);
    let mut pieces = Vec::new();
    for side in overlay_sides(entity) {
        if let Some(face) = by_side
            .get(&side)
            .and_then(|(mesh, face)| brushes.get(*mesh)?.faces.get(*face))
        {
            pieces_on_face(&placed, &texture, face, &mut pieces);
        }
    }
    pieces
}

/// Adds to `out` the pieces of an overlay or decal on one brush face, or on the
/// displacement sculpted on it.
fn pieces_on_face(placed: &overlay::Overlay, texture: &[DVec2; 4], face: &SceneFace, out: &mut Vec<Piece>) {
    match &face.displacement {
        Some(surface) => placed.pieces_on_surface(texture, surface, out),
        None => placed.pieces_on(texture, &face.vertices, face.normal, out),
    }
}

/// Whether a brush face lies in the plane through `anchor` facing `normal`.
fn in_plane(face: &SceneFace, normal: DVec3, anchor: DVec3) -> bool {
    face.normal.dot(normal) > DECAL_SAME_FACING
        && face
            .vertices
            .first()
            .is_some_and(|vertex| (*vertex - anchor).dot(normal).abs() < mallet_vmf::geometry::EPSILON)
}

/// Whether an overlay or decal lies on changed brushes: an overlay on one of the faces
/// with these side ids, a decal near one of these boxes.
fn lies_on(entity: &Entity, sides: &HashSet<u32>, moved: &[Bounds], sizes: &DecalSizes) -> bool {
    if is_overlay(entity) {
        overlay_sides(entity).any(|side| sides.contains(&side))
    } else {
        decal_reach(entity, sizes)
            .is_some_and(|(origin, reach)| moved.iter().any(|bounds| within(bounds, origin, reach)))
    }
}

/// Where a decal with the texture `material` at `origin` lands and its pieces: on the
/// brush face nearest to it within [`overlay::DECAL_REACH`], the map's own or one an
/// instance places, and on the faces that lie in the same plane. Tool faces are passed
/// over, as the game's trace passes through most of them. A decal that reaches no face
/// has no pieces and lies flat where it is.
fn decal_pieces(
    origin: DVec3,
    material: &str,
    brushes: &[WireMesh],
    sizes: &DecalSizes,
) -> (overlay::Overlay, Vec<Piece>) {
    let size = decal_size(material, sizes);
    let Some((face, point, _)) = nearest_target(brushes, origin, overlay::DECAL_REACH, false) else {
        return (overlay::Overlay::on_surface(origin, DVec3::Z, size), Vec::new());
    };
    let normal = face.normal;
    let placed = overlay::Overlay::on_surface(point, normal, size);
    let texture = overlay::UPRIGHT_TEXTURE;
    let mut pieces = Vec::new();
    for face in brushes
        .iter()
        .filter(|mesh| reaches(mesh, origin, size.length()))
        .flat_map(decal_targets)
    {
        let same_plane = face.normal.dot(normal) > DECAL_SAME_FACING
            && face
                .vertices
                .first()
                .is_some_and(|vertex| (*vertex - point).dot(normal).abs() < DECAL_PICK_DEPTH);
        if same_plane {
            pieces_on_face(&placed, &texture, face, &mut pieces);
        }
    }
    (placed, pieces)
}

/// Each edge once, by the places of its ends, whichever way it runs.
fn unique_edges(edges: impl Iterator<Item = [DVec3; 2]>) -> Vec<[DVec3; 2]> {
    let mut seen = HashSet::new();
    edges
        .filter(|&[a, b]| {
            let (from, to) = (quantize(a), quantize(b));
            seen.insert(if from <= to { (from, to) } else { (to, from) })
        })
        .collect()
}

/// The edges a brush with these displacements shows: those of the triangles drawn.
fn displaced_edges<'a>(surfaces: impl Iterator<Item = &'a Surface>) -> Vec<[DVec3; 2]> {
    unique_edges(surfaces.flat_map(Surface::edges))
}

/// The mesh of a brush. A brush with displacements shows only them, as VBSP leaves its
/// other faces out of the game: their surfaces are its faces, their triangles its edges,
/// and rays are tested against the triangles instead of the brush's planes.
fn brush_mesh(solid: &Solid, color: Color32, owner: Option<Owner>) -> Option<WireMesh> {
    let faces = solid_faces(solid);
    if faces.is_empty() {
        return None;
    }
    let sides: Vec<&Side> = solid.sides().collect();
    let surfaces: Vec<Option<Arc<Surface>>> = faces
        .iter()
        .map(|face| {
            let displacement = sides.get(face.side)?.displacement()?;
            Surface::new(&displacement, &face.vertices, face.plane.normal).map(Arc::new)
        })
        .collect();
    let displaced = surfaces.iter().any(Option::is_some);
    let edges = if displaced {
        displaced_edges(surfaces.iter().flatten().map(Arc::as_ref))
    } else {
        unique_edges(faces.iter().flat_map(|face| {
            let count = face.vertices.len();
            (0..count).map(move |index| [face.vertices[index], face.vertices[(index + 1) % count]])
        }))
    };
    let geometry_bounds = faces_bounds(&faces);
    let mut bounds = geometry_bounds;
    for surface in surfaces.iter().flatten() {
        bounds.add_bounds(&surface.bounds);
    }
    // Faces and planes stay in the same order, so the plane a ray enters through names
    // the face it hit.
    let (scene_faces, planes): (Vec<SceneFace>, Vec<Plane>) = faces
        .iter()
        .zip(surfaces)
        .filter(|(_, surface)| !displaced || surface.is_some())
        .filter_map(|(face, surface)| {
            let side = sides.get(face.side)?;
            let scene_face = SceneFace {
                material: Some(side.material.clone()),
                vertices: face.vertices.clone(),
                normal: face.plane.normal,
                uaxis: side.uaxis,
                vaxis: side.vaxis,
                side: Some(side.id),
                solid: solid.id(),
                selected: false,
                lightmap_scale: f64::from(side.lightmap_scale.unwrap_or(16).max(1)),
                decal: false,
                displacement: surface,
            };
            Some((scene_face, face.plane))
        })
        .unzip();
    Some(WireMesh {
        color,
        edges,
        faces: scene_faces,
        bounds,
        geometry_bounds,
        planes: if displaced { Vec::new() } else { planes },
        owner,
        solid: solid.id(),
        selected: false,
        model: None,
        awaited: None,
        sprite: None,
        text: None,
        origin: None,
        first_face: None,
        shadowless: false,
        decal: false,
        instanced: false,
    })
}

/// Whether a point is inside a mesh's bounds grown by `reach` on every side.
fn reaches(mesh: &WireMesh, point: DVec3, reach: f64) -> bool {
    let reach = DVec3::splat(reach);
    point.cmpge(mesh.bounds.min - reach).all() && point.cmple(mesh.bounds.max + reach).all()
}

/// The face among `meshes` that a decal can land on nearest to `point` and within
/// `reach` of it, with its point nearest to the given one: on the flat face, and where
/// that point is drawn, which a displacement puts elsewhere. With `map_only`, the faces
/// instances place do not count, as for an overlay, which lists its faces by side id.
/// Between faces just as near, as at the corner of a brush, the one that faces the point
/// most squarely wins.
fn nearest_target(meshes: &[WireMesh], point: DVec3, reach: f64, map_only: bool) -> Option<(&SceneFace, DVec3, DVec3)> {
    meshes
        .iter()
        .filter(|mesh| !(map_only && mesh.instanced) && reaches(mesh, point, reach))
        .flat_map(decal_targets)
        .filter_map(|face| {
            let (distance, drawn, flat, normal) = match &face.displacement {
                Some(surface) => surface.nearest_on_surface(point)?,
                None => {
                    let (distance, nearest) = overlay::nearest_on_polygon(point, &face.vertices, face.normal)?;
                    (distance, nearest, nearest, face.normal)
                }
            };
            let facing = normal.dot((point - drawn).normalize_or_zero());
            (distance <= reach).then_some((distance - facing * FACING_BONUS, face, flat, drawn))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, face, flat, drawn)| (face, flat, drawn))
}

/// The faces of a mesh a decal can land on: a brush's, whether the map's own or one an
/// instance places, all but tool faces. Pictures, ropes, props and the boxes of point
/// entities carry none.
fn decal_targets(mesh: &WireMesh) -> impl Iterator<Item = &SceneFace> {
    let brush = !mesh.decal && mesh.model.is_none();
    mesh.faces.iter().filter(move |face| {
        let of_brush = face.side.is_some() || (mesh.instanced && face.material.is_some());
        brush
            && of_brush
            && !face
                .material
                .as_deref()
                .is_some_and(|material| decal_key(material).starts_with("tools/"))
    })
}

/// The mesh of an overlay's or decal's picture: its pieces as faces, their outline as
/// edges, and for picking the slab of its quad just in front of and behind the faces.
/// Without pieces, as when it lists no faces, hangs in the air or is wound so that the
/// game leaves it out, only the quad's outline is drawn, so it can still be found and
/// picked.
fn decal_mesh(
    entity: &Entity,
    material: &str,
    placed: &overlay::Overlay,
    pieces: Vec<Piece>,
    color: Color32,
) -> WireMesh {
    let corners = placed.world_corners();
    let mut counts: HashMap<EdgeKey, ([DVec3; 2], usize)> = HashMap::new();
    for piece in &pieces {
        let count = piece.vertices.len();
        for index in 0..count {
            let (a, b) = (piece.vertices[index], piece.vertices[(index + 1) % count]);
            let (qa, qb) = (quantize(a), quantize(b));
            let key = if qa <= qb { (qa, qb) } else { (qb, qa) };
            counts.entry(key).or_insert(([a, b], 0)).1 += 1;
        }
    }
    let mut edges: Vec<[DVec3; 2]> = counts
        .into_values()
        .filter_map(|(edge, count)| (count == 1).then_some(edge))
        .collect();
    let mut bounds = Bounds::EMPTY;
    for vertex in pieces.iter().flat_map(|piece| &piece.vertices) {
        bounds.add_point(*vertex);
    }
    if pieces.is_empty() {
        edges = (0..4).map(|index| [corners[index], corners[(index + 1) % 4]]).collect();
        for corner in corners {
            bounds.add_point(corner);
        }
    }
    let (normal, on_face) = pieces.first().map_or((placed.normal, placed.origin), |piece| {
        (piece.normal, piece.vertices[0])
    });
    let centre = corners.iter().sum::<DVec3>() * 0.25;
    let mut planes = vec![
        Plane {
            normal,
            dist: normal.dot(on_face) + DECAL_PICK_DEPTH,
        },
        Plane {
            normal: -normal,
            dist: -normal.dot(on_face) + DECAL_PICK_DEPTH,
        },
    ];
    for index in 0..4 {
        let (a, b) = (corners[index], corners[(index + 1) % 4]);
        if let Some(mut outward) = (b - a).cross(placed.normal).try_normalize() {
            if outward.dot(centre - a) > 0.0 {
                outward = -outward;
            }
            planes.push(Plane {
                normal: outward,
                dist: outward.dot(a),
            });
        }
    }
    let flat = pieces
        .iter()
        .flat_map(|piece| &piece.vertices)
        .all(|vertex| normal.dot(*vertex - on_face).abs() < DECAL_PICK_DEPTH);
    if !flat {
        planes.clear();
    }
    let faces = pieces
        .into_iter()
        .map(|piece| SceneFace {
            material: Some(material.to_owned()),
            vertices: piece.vertices,
            normal: piece.normal,
            uaxis: piece.uaxis,
            vaxis: piece.vaxis,
            side: None,
            solid: None,
            selected: false,
            lightmap_scale: 16.0,
            decal: true,
            displacement: None,
        })
        .collect();
    WireMesh {
        color,
        edges,
        faces,
        bounds,
        geometry_bounds: bounds,
        planes,
        owner: entity.id().map(Owner::Entity),
        solid: None,
        selected: false,
        model: None,
        awaited: None,
        sprite: None,
        text: None,
        origin: entity.origin(),
        first_face: None,
        shadowless: false,
        decal: true,
        instanced: false,
    }
}

/// The colour of a cordon that is switched on.
pub const CORDON_COLOR: Color32 = Color32::from_rgb(255, 64, 32);
/// The colour of a cordon that is switched off, shown while the Cordon tool edits it.
pub const CORDON_OFF_COLOR: Color32 = Color32::from_rgb(140, 70, 56);
/// The colour of the cordon the Cordon tool is editing.
pub const CORDON_PICKED_COLOR: Color32 = Color32::from_rgb(255, 200, 64);

/// One cordon box as the views draw it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CordonOutline {
    /// The box.
    pub bounds: Bounds,
    /// Whether the box limits compiles: its cordon and the map's cordons are switched on.
    pub active: bool,
    /// Whether this is the box the Cordon tool is editing.
    pub picked: bool,
}

/// The colour the views draw a cordon box in.
pub fn cordon_color(cordon: &CordonOutline) -> Color32 {
    if cordon.picked {
        CORDON_PICKED_COLOR
    } else if cordon.active {
        CORDON_COLOR
    } else {
        CORDON_OFF_COLOR
    }
}

/// The 12 edges of an axis-aligned box.
pub fn box_edges(bounds: &Bounds) -> Vec<[DVec3; 2]> {
    let (min, max) = (bounds.min, bounds.max);
    let corner = |x: bool, y: bool, z: bool| {
        DVec3::new(
            if x { max.x } else { min.x },
            if y { max.y } else { min.y },
            if z { max.z } else { min.z },
        )
    };
    let mut edges = Vec::with_capacity(12);
    for a in [false, true] {
        for b in [false, true] {
            edges.push([corner(false, a, b), corner(true, a, b)]);
            edges.push([corner(a, false, b), corner(a, true, b)]);
            edges.push([corner(a, b, false), corner(a, b, true)]);
        }
    }
    edges
}

/// The six outward-facing quads of an axis-aligned box, without a material.
pub fn box_faces(bounds: &Bounds) -> Vec<SceneFace> {
    let flat_axis = TexAxis {
        axis: DVec3::ZERO,
        offset: 0.0,
        scale: 1.0,
    };
    box_planes(bounds)
        .into_iter()
        .map(|plane| {
            let normal = plane.normal;
            let (u, v) = if normal.z.abs() > 0.5 {
                (DVec3::X, DVec3::Y)
            } else {
                (DVec3::Z, normal.cross(DVec3::Z))
            };
            let center = bounds.center() + normal * (bounds.size() * 0.5).dot(normal.abs());
            let half = bounds.size() * 0.5;
            let (du, dv) = (u * half.dot(u.abs()), v * half.dot(v.abs()));
            let mut vertices = vec![center - du - dv, center + du - dv, center + du + dv, center - du + dv];
            if (vertices[1] - vertices[0]).cross(vertices[2] - vertices[0]).dot(normal) < 0.0 {
                vertices.reverse();
            }
            SceneFace {
                material: None,
                vertices,
                normal,
                uaxis: flat_axis,
                vaxis: flat_axis,
                side: None,
                solid: None,
                selected: false,
                lightmap_scale: 16.0,
                decal: false,
                displacement: None,
            }
        })
        .collect()
}

/// A prop's `fademaxdist`, the distance past which the game stops drawing it; zero when
/// the key is missing, unreadable or not above zero, as the game then never fades it.
pub fn fade_distance(entity: &Entity) -> f32 {
    entity
        .get("fademaxdist")
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|distance| distance.is_finite() && *distance > 0.0)
        .unwrap_or(0.0)
}

/// Model space to world for a prop: `origin`, then `angles` (pitch, yaw, roll in degrees,
/// applied roll first, then pitch, then yaw, like the engine), then `modelscale`.
pub fn entity_transform(origin: DVec3, entity: &Entity) -> DMat4 {
    let [pitch, yaw, roll] = entity
        .get("angles")
        .and_then(parse_vec3)
        .map_or([0.0; 3], |angles| angles.to_array().map(f64::to_radians));
    let scale = entity
        .get("modelscale")
        .and_then(|value| value.trim().parse::<f64>().ok())
        .filter(|scale| *scale > 0.0)
        .unwrap_or(1.0);
    let rotation = DMat3::from_rotation_z(yaw) * DMat3::from_rotation_y(pitch) * DMat3::from_rotation_x(roll);
    DMat4::from_translation(origin) * DMat4::from_mat3(rotation) * DMat4::from_scale(DVec3::splat(scale))
}

/// A model's transform with the model stretched along the world's axes about its origin.
fn stretched(transform: DMat4, scale: DVec3) -> DMat4 {
    let axis = |column: DVec4| column * scale.extend(1.0);
    DMat4::from_cols(axis(transform.x_axis), axis(transform.y_axis), axis(transform.z_axis), transform.w_axis)
}

/// Model space to world for a `lightprop()` model, such as light_spot's lamp: turned so
/// its front points the way the light shines, as the compiler reads `angles`, `angle`
/// and `pitch`, keeping the roll from `angles`.
fn light_prop_transform(origin: DVec3, entity: &Entity) -> DMat4 {
    let direction = mallet_vmf::light::vrad_direction(entity);
    let roll = entity
        .get("angles")
        .and_then(parse_vec3)
        .map_or(0.0, |angles| angles.z.to_radians());
    let yaw = direction.y.atan2(direction.x);
    let pitch = -direction.z.clamp(-1.0, 1.0).asin();
    let rotation = DMat3::from_rotation_z(yaw) * DMat3::from_rotation_y(pitch) * DMat3::from_rotation_x(roll);
    DMat4::from_translation(origin) * DMat4::from_mat3(rotation)
}

static GENERATION: AtomicU64 = AtomicU64::new(1);

pub fn next_generation() -> u64 {
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

fn box_planes(bounds: &Bounds) -> Vec<Plane> {
    [DVec3::X, DVec3::Y, DVec3::Z]
        .into_iter()
        .flat_map(|axis| {
            [
                Plane {
                    normal: axis,
                    dist: axis.dot(bounds.max),
                },
                Plane {
                    normal: -axis,
                    dist: -axis.dot(bounds.min),
                },
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use mallet_content::{ModelMesh, ModelVertex};

    use super::*;

    #[test]
    fn fade_distance_reads_only_positive_distances() {
        let mut entity = Entity::default();
        assert_eq!(fade_distance(&entity), 0.0);
        entity.set("fademaxdist", " 1500 ");
        assert_eq!(fade_distance(&entity), 1500.0);
        entity.set("fademaxdist", "-1");
        assert_eq!(fade_distance(&entity), 0.0);
        entity.set("fademaxdist", "far");
        assert_eq!(fade_distance(&entity), 0.0);
    }

    #[test]
    fn a_rotating_door_shows_the_handle_its_hardware_key_picks() {
        let key = |class: &str, keys: &[(&str, &str)]| {
            let mut entity = Entity::default();
            entity.set("classname", class);
            for (name, value) in keys {
                entity.set(name, *value);
            }
            let variant = entity_variant(&entity);
            let key = variant_key("models/door.mdl", &variant);
            assert_eq!(split_variant_key(&key), ("models/door.mdl", variant));
            key
        };
        assert_eq!(key("prop_door_rotating", &[("hardware", "2")]), "models/door.mdl#hardware=2");
        assert_eq!(key("prop_door_rotating", &[]), "models/door.mdl");
        assert_eq!(
            key("prop_door_rotating", &[("body", "1")]),
            "models/door.mdl#body=1#hardware=0"
        );
        assert_eq!(key("prop_dynamic", &[("hardware", "2")]), "models/door.mdl");
    }

    fn box_mesh(owner: Owner, min: DVec3, max: DVec3) -> WireMesh {
        let bounds = Bounds { min, max };
        WireMesh {
            color: DEFAULT_COLOR,
            edges: box_edges(&bounds),
            faces: Vec::new(),
            planes: box_planes(&bounds),
            bounds,
            geometry_bounds: bounds,
            owner: Some(owner),
            solid: None,
            selected: false,
            model: None,
            awaited: None,
            sprite: None,
            text: None,
            origin: None,
            first_face: None,
            shadowless: false,
            decal: false,
            instanced: false,
        }
    }

    #[test]
    fn picks_in_2d_order_centres_before_edges_and_skip_filtered_meshes() {
        let centred = |id, size: f64| box_mesh(Owner::Solid(id), DVec3::splat(-size), DVec3::splat(size));
        let edge = box_mesh(Owner::Solid(1), DVec3::ZERO, DVec3::splat(4.0));
        let mut decal = centred(2, 3.0);
        decal.decal = true;
        let mut scene = Scene {
            meshes: vec![edge, centred(3, 64.0), centred(5, 16.0), centred(4, 16.0), decal, centred(6, 8.0)],
            ..Scene::default()
        };
        scene.only_2d = Some(Seen2D::new(0, scene.geometry_generation, vec![true, true, true, true, true, false]));
        let hits = scene.pick_2d_all(Axis2D::Top, DVec2::ZERO, 1.0, false);
        assert_eq!(hits, [5, 4, 3, 1].map(Owner::Solid));
        assert_eq!(scene.pick_2d(Axis2D::Top, DVec2::ZERO, 1.0, false), hits.first().copied());
        assert!(scene.pick_2d_all(Axis2D::Top, DVec2::splat(32.0), 1.0, false).is_empty());
    }

    /// A prop whose model is one upright triangle in the plane x = 0, filling only the
    /// lower corner of its 64-unit bounding box.
    fn fence() -> (WireMesh, ModelCache) {
        let vertex = |position: [f32; 3]| ModelVertex {
            position,
            normal: [1.0, 0.0, 0.0],
            uv: [0.0, 0.0],
        };
        let model = Model {
            vertices: vec![
                vertex([0.0, -32.0, 0.0]),
                vertex([0.0, 0.0, 0.0]),
                vertex([0.0, -32.0, 32.0]),
            ],
            meshes: vec![ModelMesh {
                material: "fence".to_owned(),
                indices: vec![0, 1, 2],
            }],
            lods: Vec::new(),
            min: [-32.0, -32.0, 0.0],
            max: [32.0, 32.0, 64.0],
            rays: Default::default(),
        };
        let transform = DMat4::from_translation(DVec3::new(100.0, 0.0, 0.0));
        let mut prop = box_mesh(
            Owner::Entity(7),
            DVec3::new(68.0, -32.0, 0.0),
            DVec3::new(132.0, 32.0, 64.0),
        );
        prop.model = Some(ModelInstance {
            key: "fence.mdl".to_owned(),
            transform,
            casts_shadows: true,
            helper: false,
            fade_max: 0.0,
        });
        let models = ModelCache::from([("fence.mdl".to_owned(), Some(Arc::new(model)))]);
        (prop, models)
    }

    #[test]
    fn sight_lines_try_the_meshes_they_pass_and_miss_none() {
        let (fence, models) = fence();
        let noise = |seed: u32| {
            let mut bits = seed.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
            bits ^= bits >> 16;
            bits = bits.wrapping_mul(0x7FEB_352D);
            bits ^= bits >> 15;
            f64::from(bits >> 8) / f64::from(1u32 << 24)
        };
        let place = |seed: u32| {
            DVec3::new(noise(seed) * 4000.0 - 2000.0, noise(seed + 1) * 4000.0 - 2000.0, noise(seed + 2) * 400.0)
        };
        let mut scene = Scene::default();
        for index in 0..400u32 {
            let mut prop = fence.clone();
            let instance = prop.model.as_mut().unwrap();
            instance.transform = DMat4::from_translation(place(index * 3)) * DMat4::from_rotation_z(noise(index + 9000) * 6.0);
            if index % 4 == 0 {
                instance.key = "missing.mdl".to_owned();
            }
            let mut bounds = Bounds::EMPTY;
            for corner in 0..8 {
                let at = |axis: usize, low: f64, high: f64| if corner >> axis & 1 == 0 { low } else { high };
                bounds.add_point(
                    instance
                        .transform
                        .transform_point3(DVec3::new(at(0, -32.0, 32.0), at(1, -32.0, 32.0), at(2, 0.0, 64.0))),
                );
            }
            prop.owner = Some(Owner::Entity(index + 10));
            prop.planes = box_planes(&bounds);
            prop.bounds = bounds;
            prop.geometry_bounds = bounds;
            scene.meshes.push(prop);
        }
        let mut decal = scene.meshes[0].clone();
        decal.decal = true;
        scene.meshes.push(decal);
        scene.meshes.push(box_mesh(Owner::Solid(1), DVec3::splat(-3000.0), DVec3::splat(3000.0)));

        let agree = |scene: &Scene, blockers: &Blockers| {
            let mut blocked = 0;
            for index in 0..3000u32 {
                let (from, to) = (place(50_000 + index * 6), place(50_003 + index * 6));
                let offset = to - from;
                let line = Line {
                    from,
                    direction: offset / offset.length(),
                    length: offset.length(),
                    bounds: Bounds {
                        min: from.min(to),
                        max: from.max(to),
                    },
                };
                let expected = scene
                    .meshes
                    .iter()
                    .filter(|mesh| blocks_lines(mesh, true))
                    .any(|mesh| blocks_line(mesh, &line, &models, &|_| true, &|_| true));
                assert_eq!(scene.line_blocked(blockers, from, to, &models, |_| true, |_| true), expected, "line {index}");
                blocked += usize::from(expected);
            }
            blocked
        };
        let mut blockers = scene.blockers(&models, true);
        let blocked = agree(&scene, &blockers);
        assert!(blocked > 100 && blocked < 2900, "{blocked} of 3000 lines were blocked");

        let moved: Vec<usize> = (0..scene.meshes.len()).step_by(7).take(40).collect();
        for &index in &moved {
            let mesh = &mut scene.meshes[index];
            let shift = DVec3::new(noise(index as u32 + 70_000) * 900.0 - 450.0, 300.0, 0.0);
            if let Some(instance) = mesh.model.as_mut() {
                instance.transform = DMat4::from_translation(shift) * instance.transform;
            }
            mesh.bounds = Bounds {
                min: mesh.bounds.min + shift,
                max: mesh.bounds.max + shift,
            };
            mesh.geometry_bounds = mesh.bounds;
            mesh.planes = box_planes(&mesh.bounds);
        }
        assert!(blockers.loosen(&moved), "a few changed meshes need no new tree");
        let after = agree(&scene, &blockers);
        assert!(after > 100 && after != blocked, "{after} lines were blocked after the move, {blocked} before");
        let every: Vec<usize> = (0..scene.meshes.len()).collect();
        assert!(!blockers.loosen(&every), "a change to most of the map does");
        assert!(!Scene::default().line_blocked(&Blockers::default(), DVec3::ZERO, DVec3::X, &models, |_| true, |_| true));
    }

    /// A map with a prop at 100 0 0 that shows `fence.mdl`, and what an instance placing
    /// the same prop 1000 units further along places.
    fn fence_map() -> (Vmf, Placed) {
        let prop = |id: u32, x: f64| {
            let mut entity = Entity::default();
            entity.set("id", id.to_string());
            entity.set("classname", "prop_static");
            entity.set("model", "fence.mdl");
            entity.set("origin", format!("{x} 0 0"));
            let mut vmf = Vmf::new_map();
            vmf.items.push(mallet_vmf::TopLevel::Entity(entity));
            vmf
        };
        let placed = Placed {
            instances: vec![PlacedInstance {
                entity: 50,
                parts: vec![prop(7, 1100.0)],
                files: Vec::new(),
            }],
            problems: Vec::new(),
        };
        (prop(7, 100.0), placed)
    }

    #[test]
    fn props_are_boxes_until_their_models_arrive() {
        let (_, loaded) = fence();
        let (vmf, placed) = fence_map();
        let mut models = ModelCache::default();
        models.expect("fence.mdl".to_owned(), 1);
        let mut scene = Scene::build(&vmf, &models, None, &DecalSizes::new());
        scene.add_instances(&vmf, placed, &models, None, &DecalSizes::new());
        scene.mark_selected(&BTreeSet::from([Owner::Entity(7)]));
        assert!(scene.awaits_models());
        assert!(!scene.show_models(&models), "nothing has arrived yet");
        let waiting = &scene.meshes[0];
        assert!(waiting.model.is_none() && waiting.faces.is_empty());
        assert_eq!(waiting.bounds.size(), DVec3::splat(POINT_ENTITY_HALF_SIZE * 2.0));

        let before = scene.geometry_generation;
        models.insert("fence.mdl".to_owned(), loaded["fence.mdl"].clone());
        assert!(scene.show_models(&models));
        assert!(!scene.awaits_models() && !scene.show_models(&models));
        assert_eq!(scene.retextures.last().map(|step| step.from), Some(before));
        assert_eq!(scene.retextures.last().map(|step| step.meshes.len()), Some(2));
        assert!(scene.meshes[0].selected, "the prop stays selected");
        assert_eq!(scene.meshes[0].bounds.min, DVec3::new(68.0, -32.0, 0.0));
        assert_eq!(scene.meshes[1].bounds.max, DVec3::new(1132.0, 32.0, 64.0));
        assert_eq!(scene.bounds.min, DVec3::new(68.0, -32.0, 0.0));
        assert_eq!(scene.bounds.max, DVec3::new(1132.0, 32.0, 64.0));
        for (at, x, owner) in [(0, 100.0, 7), (1, 1100.0, 50)] {
            let eye = |y: f64| DVec3::new(x + 20.0, y, 4.0);
            let hit = |y: f64| seen_hit(&scene.meshes[at], eye(y), DVec3::NEG_X, &models, &Sight::EVERYTHING);
            assert_eq!(
                scene.pick_ray(eye(-28.0), DVec3::NEG_X, &models, false),
                Some(Owner::Entity(owner))
            );
            assert_eq!(hit(-28.0), Some(20.0), "a click hits the model's own surface");
            assert_eq!(hit(28.0), None, "a ray beside the model, in its box, goes past it");
        }
        let (vmf, placed) = fence_map();
        let mut built = Scene::build(&vmf, &models, None, &DecalSizes::new());
        built.add_instances(&vmf, placed, &models, None, &DecalSizes::new());
        for (streamed, built) in scene.meshes.iter().zip(&built.meshes) {
            assert_eq!(streamed.edges, built.edges, "the prop is as if its model had been there");
            assert_eq!(streamed.color, built.color);
            assert_eq!(streamed.instanced, built.instanced);
        }
    }

    #[test]
    fn props_whose_model_does_not_load_stay_solid_boxes() {
        let (vmf, _) = fence_map();
        let mut models = ModelCache::default();
        models.expect("fence.mdl".to_owned(), 1);
        let mut scene = Scene::build(&vmf, &models, None, &DecalSizes::new());
        models.insert("fence.mdl".to_owned(), None);
        assert!(scene.show_models(&models));
        assert!(!scene.awaits_models());
        assert_eq!(scene.meshes[0].faces.len(), 6);
        assert!(scene.meshes[0].model.is_none());
    }

    /// A map whose only entity is a decal at 4 0 32, and an instance that places a wall
    /// whose face at x = 0 looks at the decal.
    fn decal_by_an_instance_wall() -> (Vmf, Placed) {
        let mut decal = Entity::default();
        decal.set("id", "9");
        decal.set("classname", "infodecal");
        decal.set("texture", "decals/decal_posters001a");
        decal.set("origin", "4 0 32");
        let mut vmf = Vmf::new_map();
        vmf.items.push(mallet_vmf::TopLevel::Entity(decal));
        let mut part = Vmf::new_map();
        let world = part.world().and_then(Entity::id).expect("a new map has a world");
        let mut ids = mallet_vmf::IdAllocator::for_map(&part);
        let (min, max) = (DVec3::new(-16.0, -128.0, 0.0), DVec3::new(0.0, 128.0, 128.0));
        let solid = mallet_vmf::build::box_solid(min, max, "brick/brickwall001a", &mut ids)
            .expect("the wall has volume");
        let add = mallet_vmf::edit::Edit::AddSolid {
            entity: world,
            index: None,
            solid,
        };
        add.apply(&mut part).expect("the wall joins the part's world");
        let placed = Placed {
            instances: vec![PlacedInstance {
                entity: 50,
                parts: vec![part],
                files: Vec::new(),
            }],
            problems: Vec::new(),
        };
        (vmf, placed)
    }

    #[test]
    fn a_wall_an_instance_places_hides_a_glow_when_asked_to() {
        let (vmf, placed) = decal_by_an_instance_wall();
        let (models, sizes) = (ModelCache::default(), DecalSizes::new());
        let mut scene = Scene::build(&vmf, &models, None, &sizes);
        scene.add_instances(&vmf, placed, &models, None, &sizes);
        let (from, to) = (DVec3::new(64.0, 0.0, 64.0), DVec3::new(-64.0, 0.0, 64.0));
        let blocked = |instances: bool, drawn: bool, aside: f64| {
            let aside = DVec3::new(0.0, aside, 0.0);
            scene.line_blocked(&scene.blockers(&models, instances), from + aside, to + aside, &models, |_| drawn, |_| true)
        };
        assert!(blocked(true, true, 0.0), "the instance's wall stands in the way");
        assert!(!blocked(false, true, 0.0), "without the option only props of instances do");
        assert!(!blocked(true, false, 0.0), "a face the game does not draw hides nothing");
        assert!(!blocked(true, true, 300.0), "a line past the wall is free");
    }

    #[test]
    fn a_map_decal_lands_on_a_wall_an_instance_places() {
        let (vmf, placed) = decal_by_an_instance_wall();
        let (models, sizes) = (ModelCache::default(), DecalSizes::new());
        let mut scene = Scene::build(&vmf, &models, None, &sizes);
        let picture = |scene: &Scene| scene.meshes.iter().find(|mesh| mesh.decal).map(|mesh| mesh.faces.clone());
        assert!(
            picture(&scene).is_some_and(|faces| faces.is_empty()),
            "the map alone gives the decal no wall"
        );
        scene.add_instances(&vmf, placed, &models, None, &sizes);
        let faces = picture(&scene).expect("the decal keeps its picture");
        assert!(!faces.is_empty(), "the instance's wall takes the decal");
        for face in &faces {
            assert_eq!(face.normal, DVec3::X);
            assert!(face.vertices.iter().all(|vertex| vertex.x.abs() < 1e-9));
        }
        let decal = DVec3::new(4.0, 0.0, 32.0);
        assert_eq!(
            scene.nearest_decal_face(decal, overlay::DECAL_REACH),
            Some((DVec3::new(0.0, 0.0, 32.0), DVec3::X))
        );
        assert_eq!(
            scene.nearest_face(decal, overlay::DECAL_REACH),
            None,
            "an overlay cannot list the face of an instance"
        );
    }

    #[test]
    fn clicks_pass_through_what_the_view_hides() {
        let face = |material: &str| SceneFace {
            material: Some(material.to_owned()),
            vertices: Vec::new(),
            normal: DVec3::ZERO,
            uaxis: TexAxis {
                axis: DVec3::Y,
                offset: 0.0,
                scale: 0.25,
            },
            vaxis: TexAxis {
                axis: DVec3::Z,
                offset: 0.0,
                scale: 0.25,
            },
            side: Some(1),
            solid: Some(1),
            selected: false,
            lightmap_scale: 16.0,
            decal: false,
            displacement: None,
        };
        let mut trigger = box_mesh(
            Owner::Entity(3),
            DVec3::new(64.0, -64.0, 0.0),
            DVec3::new(80.0, 64.0, 64.0),
        );
        trigger.faces = (0..6).map(|_| face("tools/toolstrigger")).collect();
        let mut wall = box_mesh(
            Owner::Solid(1),
            DVec3::new(200.0, -64.0, 0.0),
            DVec3::new(216.0, 64.0, 64.0),
        );
        wall.faces = (0..6).map(|_| face("brick/wall")).collect();
        let scene = Scene {
            meshes: vec![trigger, wall],
            ..Scene::default()
        };
        let models = ModelCache::default();
        let origin = DVec3::new(0.0, 0.0, 32.0);
        let no_tools = |material: Option<&str>| material != Some("tools/toolstrigger");
        let hidden = Sight {
            draws: &no_tools,
            helpers: true,
            fade_eye: None,
            behind: &shows_both_sides,
        };
        assert_eq!(
            scene.pick_ray_seen(origin, DVec3::X, &models, false, &Sight::EVERYTHING),
            Some(Owner::Entity(3))
        );
        assert_eq!(
            scene.pick_ray_seen(origin, DVec3::X, &models, false, &hidden),
            Some(Owner::Solid(1))
        );
        let behind: Vec<Owner> = scene
            .pick_ray_all(origin, DVec3::X, &models, false, &hidden)
            .into_iter()
            .map(|(owner, _)| owner)
            .collect();
        assert_eq!(behind, vec![Owner::Solid(1)]);
    }

    #[test]
    fn a_one_sided_prop_face_lets_clicks_and_glows_through_from_behind() {
        let (prop, models) = fence();
        let wall = box_mesh(
            Owner::Solid(1),
            DVec3::new(200.0, -64.0, 0.0),
            DVec3::new(216.0, 64.0, 64.0),
        );
        let scene = Scene {
            meshes: vec![prop, wall],
            ..Scene::default()
        };
        let blockers = scene.blockers(&models, true);
        let met = |from: f64, direction: DVec3, behind: &dyn Fn(&str) -> bool| {
            let start = DVec3::new(from, -20.0, 8.0);
            let sight = Sight {
                behind,
                ..Sight::EVERYTHING
            };
            let picked = scene.pick_ray_seen(start, direction, &models, false, &sight);
            let landed = scene.landing(start, direction, &models, &sight, |_| true);
            let end = start + direction * 150.0;
            let blocked = scene.line_blocked(&blockers, start, end, &models, |_| true, behind);
            (picked, landed.map(|landing| landing.point.x), blocked)
        };
        let on_fence = (Some(Owner::Entity(7)), Some(100.0), true);
        let on_wall = (Some(Owner::Solid(1)), Some(200.0), false);
        assert_eq!(met(128.0, DVec3::NEG_X, &|_| false), on_fence, "from the front");
        assert_eq!(met(0.0, DVec3::X, &|_| false), on_wall, "from behind");
        assert_eq!(met(0.0, DVec3::X, &|material| material == "fence"), on_fence, "two-sided");
    }

    #[test]
    fn props_are_picked_by_their_triangles_before_their_box() {
        let (prop, models) = fence();
        let wall = box_mesh(
            Owner::Solid(1),
            DVec3::new(200.0, -64.0, 0.0),
            DVec3::new(216.0, 64.0, 64.0),
        );
        let scene = Scene {
            meshes: vec![prop.clone(), wall],
            ..Scene::default()
        };
        let along_x = DVec3::X;
        // Through the model's triangle: the prop, even though the wall is behind it.
        let on_model = scene.pick_ray(DVec3::new(0.0, -20.0, 8.0), along_x, &models, false);
        assert_eq!(on_model, Some(Owner::Entity(7)));
        // Through the empty part of its box: the wall behind it.
        let through_gap = scene.pick_ray(DVec3::new(0.0, 20.0, 40.0), along_x, &models, false);
        assert_eq!(through_gap, Some(Owner::Solid(1)));
        // Nothing behind it: the box still picks the prop.
        let alone = Scene {
            meshes: vec![prop],
            ..Scene::default()
        };
        assert_eq!(
            alone.pick_ray(DVec3::new(0.0, 20.0, 40.0), along_x, &models, false),
            Some(Owner::Entity(7))
        );
        assert_eq!(alone.pick_ray(DVec3::new(0.0, 200.0, 40.0), along_x, &models, false), None);
    }
}
