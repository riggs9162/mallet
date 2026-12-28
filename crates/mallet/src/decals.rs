//! Placing and shaping overlays and decals: Hammer's Overlay and Decal tools.
//!
//! The Overlay tool shows the current material faded on the brush face under the cursor,
//! puts an `info_overlay` there on a click or as large as a drag makes it, lists the
//! faces of that wall the picture reaches, and gives the selected overlay a handle on
//! each corner. The Decal tool shows the current material the same way and puts an
//! `infodecal` on the face under the cursor, which may be one an instance places.
//! Overlays also ride along with the brushes they lie on when those are moved with
//! texture lock.

use std::collections::{HashMap, HashSet};

use glam::{DMat4, DVec2, DVec3};
use mallet_vmf::edit::Edit;
use mallet_vmf::overlay::{
    follow_keys, surface_axes, Overlay, DECAL_CLASS, OVERLAY_CLASS, OVERLAY_TEXEL_SIZE, UPRIGHT_TEXTURE_KEYS,
};
use mallet_vmf::transform::TextureLock;

use crate::editor::{picture_size, Editor, SelectMode};
use crate::face_pick::PickMode;
use crate::scene::{Owner, PictureGhost};

/// The size of a new overlay whose material has no texture to measure, in world units.
const DEFAULT_OVERLAY_SIZE: f64 = 64.0;
/// The smallest width and height a drag leaves an overlay, in world units.
const MIN_OVERLAY_SIZE: f64 = 1.0;

/// How a dragged corner handle reshapes an overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CornerDrag {
    /// The two corners next to the dragged one follow it, so a rectangle stays one.
    Rectangle,
    /// Only the dragged corner moves, as in Hammer.
    Free,
}

/// A place on a brush face where the Overlay tool can put an overlay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlaySpot {
    /// The face's side id.
    pub side: u32,
    /// The face's outward normal.
    pub normal: DVec3,
    /// A corner of the face, which with the normal gives the plane it lies in.
    pub anchor: DVec3,
    /// Where the cursor's ray met the face.
    pub point: DVec3,
    /// The point of the flat face that is drawn there, which differs from `point` on a
    /// displacement.
    pub base: DVec3,
}

impl OverlaySpot {
    /// A point pushed straight onto the face's plane.
    fn on_plane(&self, point: DVec3) -> DVec3 {
        point - self.normal * self.normal.dot(point - self.anchor)
    }

    /// Where a ray meets the face's plane, in front of where the ray starts. On a
    /// displacement, [`Scene::flat_under`] comes first.
    pub fn meet(&self, origin: DVec3, direction: DVec3) -> Option<DVec3> {
        let facing = direction.dot(self.normal);
        if facing.abs() < 1e-6 {
            return None;
        }
        let distance = (self.anchor - origin).dot(self.normal) / facing;
        (distance > 0.0).then(|| origin + direction * distance)
    }
}

/// What the Overlay tool points at along a ray.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverlayAim {
    /// The node of an overlay, by entity id, which a click selects.
    Node(u32),
    /// A brush face, where a click places an overlay.
    Face(OverlaySpot),
    /// Neither.
    Nothing,
}

/// Where a decal placed at `point` is kept: the point rounded to hundredths of a unit.
fn decal_origin(point: DVec3) -> DVec3 {
    (point * 100.0).round() / 100.0 + DVec3::ZERO
}

/// What the Decal tool points at along a ray.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DecalAim {
    /// The node of a decal, by entity id, which a click selects.
    Node(u32),
    /// A point on a brush face, where a click places a decal.
    Face(DVec3),
    /// Neither.
    Nothing,
}

/// What a click of the Decal tool does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecalClick {
    /// Places a new decal, or selects the decal whose node is clicked.
    Place,
    /// Selects the decal whose picture is clicked.
    Select,
}

/// What a click of the Overlay tool does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayClick {
    /// Places a new overlay, or selects the overlay whose node is clicked.
    Place,
    /// Selects the overlay whose picture is clicked.
    Select,
    /// Adds the clicked face to the selected overlay, or takes it off it.
    ToggleFace,
}

impl Editor {
    /// Key edits that take overlays along with the brushes they lie on, the way texture
    /// lock takes those brushes' textures along. Each group is the brushes one transform
    /// moves, the transform, and how their textures follow it.
    ///
    /// An overlay follows when every brush face it lists is moved by the same group, so
    /// a poster that also lies on a brush left behind stays where it is. Selected
    /// overlays are left out, since they are transformed in their own right.
    pub(crate) fn riding_overlay_edits(&self, groups: &[(Vec<u32>, DMat4, TextureLock)]) -> Vec<Edit> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        if groups.iter().all(|(_, _, lock)| *lock == TextureLock::Off) {
            return Vec::new();
        }
        let riders: Vec<(u32, &mallet_vmf::Entity)> = document
            .vmf
            .entities()
            .filter(|entity| entity.classname().eq_ignore_ascii_case(OVERLAY_CLASS) && entity.get("sides").is_some())
            .filter_map(|entity| Some((entity.id()?, entity)))
            .filter(|(id, _)| !self.selection.contains(&Owner::Entity(*id)))
            .collect();
        if riders.is_empty() {
            return Vec::new();
        }
        let group_of: HashMap<u32, usize> = groups
            .iter()
            .enumerate()
            .flat_map(|(index, (solids, _, _))| solids.iter().map(move |solid| (*solid, index)))
            .collect();
        let moved_sides: HashSet<u32> = group_of
            .keys()
            .filter_map(|id| document.vmf.solid_by_id(*id))
            .flat_map(|solid| solid.sides().map(|side| side.id))
            .collect();
        let listed = |entity: &mallet_vmf::Entity| {
            let sides = entity.get("sides").unwrap_or_default();
            sides
                .split_whitespace()
                .any(|word| word.parse().is_ok_and(|side: u32| moved_sides.contains(&side)))
        };
        if !riders.iter().any(|(_, entity)| listed(entity)) {
            return Vec::new();
        }
        let mut side_group: HashMap<u32, Option<usize>> = HashMap::new();
        for solid in document.vmf.all_entities().flat_map(mallet_vmf::Entity::solids) {
            let group = solid.id().and_then(|id| group_of.get(&id).copied());
            side_group.extend(solid.sides().map(|side| (side.id, group)));
        }
        let mut edits = Vec::new();
        for (id, entity) in riders {
            let mut listed = entity
                .get("sides")
                .unwrap_or_default()
                .split_whitespace()
                .filter_map(|word| side_group.get(&word.parse::<u32>().ok()?).copied());
            let Some(Some(group)) = listed.next() else {
                continue;
            };
            if listed.any(|other| other != Some(group)) {
                continue;
            }
            let (_, matrix, lock) = &groups[group];
            edits.extend(
                follow_keys(entity, matrix, *lock)
                    .into_iter()
                    .map(|(key, value)| Edit::SetKey {
                        entity: id,
                        key: key.to_owned(),
                        value,
                    }),
            );
        }
        edits
    }

    /// The size a new overlay with `material` gets: its texture at the scale new brush
    /// faces use, so the picture keeps its shape.
    pub fn overlay_size(&mut self, material: &str) -> DVec2 {
        self.materials
            .as_mut()
            .and_then(|materials| materials.materials(&[material]).pop())
            .and_then(|material| picture_size(&material, OVERLAY_TEXEL_SIZE))
            .unwrap_or(DVec2::splat(DEFAULT_OVERLAY_SIZE))
    }

    /// Places an `info_overlay` with `material` on the brush face with side id `side`,
    /// centred on `point` pushed onto that face, and selects it. It is `size` units wide
    /// and high, or as large as its texture at 0.25 units per texel. Its `sides` list the
    /// face and every face in the same plane that the picture reaches. Undoable. Returns
    /// the new entity's id.
    pub fn create_overlay(
        &mut self,
        side: u32,
        point: DVec3,
        material: &str,
        size: Option<DVec2>,
    ) -> Result<u32, String> {
        let material = material.trim();
        if material.is_empty() {
            return Err("choose a material for the overlay first".to_owned());
        }
        let (normal, anchor) = self
            .scene
            .face_plane(side)
            .ok_or_else(|| format!("no brush face has side id {side}"))?;
        let size = match size {
            Some(size) if size.min_element() > 0.0 => size,
            Some(_) => return Err("the overlay's size must be larger than zero".to_owned()),
            None => self.overlay_size(material),
        };
        let on_face = point - normal * normal.dot(point - anchor);
        self.place_overlay(side, &Overlay::on_surface(on_face, normal, size), material)
    }

    /// Places an `info_overlay` with `material` and the quad `placed` on the brush face
    /// with side id `side`, and selects it. Its `sides` list that face and every face in
    /// the same plane that the picture reaches. Undoable. Returns the new entity's id.
    pub fn place_overlay(&mut self, side: u32, placed: &Overlay, material: &str) -> Result<u32, String> {
        let material = material.trim();
        if material.is_empty() {
            return Err("choose a material for the overlay first".to_owned());
        }
        let (normal, anchor) = self
            .scene
            .face_plane(side)
            .ok_or_else(|| format!("no brush face has side id {side}"))?;
        let mut sides = vec![side];
        let (reached, _) = self.scene.picture_on_plane(placed, normal, anchor);
        sides.extend(reached.into_iter().filter(|other| *other != side));
        let listed = sides.iter().map(u32::to_string).collect::<Vec<_>>().join(" ");
        let mut keys: Vec<(String, String)> = [("material", material), ("sides", listed.as_str())]
            .into_iter()
            .chain(UPRIGHT_TEXTURE_KEYS)
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        keys.extend(placed.keys().into_iter().map(|(key, value)| (key.to_owned(), value)));
        let id = self.create_entity(OVERLAY_CLASS, placed.origin, &keys)?;
        let count = sides.len();
        let faces = if count == 1 { "face" } else { "faces" };
        self.message = format!("Placed overlay {id} on {count} {faces}");
        Ok(id)
    }

    /// The brush face a ray hits first, as a place for the Overlay tool to put an overlay.
    pub fn overlay_spot(&self, origin: DVec3, direction: DVec3) -> Option<OverlaySpot> {
        let hit = self.scene.surface_on_map(origin, direction)?;
        let base = hit
            .face
            .displacement
            .as_deref()
            .and_then(|surface| surface.flat_hit(origin, direction))
            .map_or(hit.point, |(_, flat)| flat);
        Some(OverlaySpot {
            base,
            side: hit.face.side?,
            normal: hit.face.normal,
            anchor: *hit.face.vertices.first()?,
            point: hit.point,
        })
    }

    /// The quad of the overlay a click on `spot` places: the current material at its
    /// texture's size, centred on the click rounded to whole units.
    pub fn clicked_overlay(&mut self, spot: &OverlaySpot) -> Overlay {
        let material = self.material.clone();
        let size = self.overlay_size(&material);
        Overlay::on_surface(spot.on_plane(spot.base.round()) + DVec3::ZERO, spot.normal, size)
    }

    /// The quad of the overlay a drag from `spot` to `to` places: a rectangle across the
    /// face with one corner where the drag began and the opposite one at `to`, both
    /// snapped to the grid. With `proportions`, a width and height, the rectangle is as
    /// wide as the drag and keeps that shape. `None` while the drag is too short to give
    /// the overlay a size.
    pub fn dragged_overlay(&self, spot: &OverlaySpot, to: DVec3, proportions: Option<DVec2>) -> Option<Overlay> {
        let grid = self.snap_step();
        let start = spot.on_plane((spot.base / grid).round() * grid);
        let (u, down) = surface_axes(spot.normal);
        let v = -down;
        let offset = spot.on_plane(to) - start;
        let mut across = (DVec2::new(offset.dot(u), offset.dot(v)) / grid).round() * grid;
        if let Some(shape) = proportions.filter(|shape| shape.min_element() > 0.0) {
            let height = across.x.abs() * shape.y / shape.x;
            across.y = if across.y < 0.0 { -height } else { height };
        }
        let size = across.abs();
        if size.min_element() < MIN_OVERLAY_SIZE {
            return None;
        }
        let centre = start + u * (across.x * 0.5) + v * (across.y * 0.5);
        Some(Overlay::on_surface(centre + DVec3::ZERO, spot.normal, size))
    }

    /// The quad `placed` on the wall of `spot` with the current material, for the 3D
    /// views to show before it is placed. `outlined` draws the quad's outline too.
    pub fn overlay_ghost(&self, spot: &OverlaySpot, placed: &Overlay, outlined: bool) -> PictureGhost {
        let (_, pieces) = self.scene.picture_on_plane(placed, spot.normal, spot.anchor);
        PictureGhost {
            material: self.material.clone(),
            pieces,
            quad: placed
                .world_corners()
                .map(|corner| self.scene.over_faces(&[spot.side], corner)),
            sides: [
                placed.corners[0].distance(placed.corners[1]),
                placed.corners[1].distance(placed.corners[2]),
                placed.corners[2].distance(placed.corners[3]),
                placed.corners[3].distance(placed.corners[0]),
            ],
            outlined,
        }
    }

    /// What the Overlay tool points at along a ray: the node of an overlay when the ray
    /// enters one before it meets a brush, and otherwise the brush face it meets first.
    pub fn overlay_aim(&self, origin: DVec3, direction: DVec3) -> OverlayAim {
        let spot = self.overlay_spot(origin, direction);
        let node = self.node_before(origin, direction, OVERLAY_CLASS, spot.map(|spot| spot.point));
        match (node, spot) {
            (Some(id), _) => OverlayAim::Node(id),
            (None, Some(spot)) => OverlayAim::Face(spot),
            (None, None) => OverlayAim::Nothing,
        }
    }

    /// What the Decal tool points at along a ray: the node of a decal when the ray enters
    /// one before it meets a brush, and otherwise where it meets a brush face.
    pub fn decal_aim(&self, origin: DVec3, direction: DVec3) -> DecalAim {
        let spot = self.decal_spot(origin, direction);
        match (self.node_before(origin, direction, DECAL_CLASS, spot), spot) {
            (Some(id), _) => DecalAim::Node(id),
            (None, Some(point)) => DecalAim::Face(point),
            (None, None) => DecalAim::Nothing,
        }
    }

    /// The overlay or decal of class `classname` whose node a ray enters first, by entity
    /// id, unless the ray passes `wall` before it: the point where it meets a brush.
    fn node_before(&self, origin: DVec3, direction: DVec3, classname: &str, wall: Option<DVec3>) -> Option<u32> {
        let length = direction.length_squared();
        let reach = wall.map_or(f64::INFINITY, |point| (point - origin).dot(direction) / length);
        let of_class = |id: u32| {
            self.entity(id)
                .is_some_and(|entity| entity.classname().eq_ignore_ascii_case(classname))
        };
        self.scene
            .picture_node_hit(origin, direction, of_class)
            .filter(|(_, distance)| *distance <= reach)
            .map(|(id, _)| id)
    }

    /// The corners of an overlay's quad where the 3D views show them: on the
    /// displacement under each corner, where the faces the overlay lists are sculpted.
    pub fn drawn_corners(&self, entity: u32, placed: &Overlay) -> [DVec3; 4] {
        let sides = self.listed_sides(entity);
        placed
            .world_corners()
            .map(|corner| self.scene.over_faces(&sides, corner))
    }

    /// The side ids an overlay entity lists.
    fn listed_sides(&self, entity: u32) -> Vec<u32> {
        self.entity(entity)
            .and_then(|entity| entity.get("sides"))
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|word| word.parse().ok())
            .collect()
    }

    /// The edges that show which brush faces the selected overlay lists: each face's
    /// outline and a line to it from the overlay's origin. Nothing unless one overlay is
    /// all that is selected.
    pub fn listed_overlay_edges(&self) -> Vec<[DVec3; 2]> {
        let Some((id, placed)) = self.handled_overlay() else {
            return Vec::new();
        };
        let sides = self.listed_sides(id);
        if sides.is_empty() {
            return Vec::new();
        }
        self.scene.listed_face_edges(&sides, placed.origin)
    }

    /// Places an `infodecal` with `material` at `point`, which should lie on a brush
    /// face, and selects it. Undoable. Returns the new entity's id.
    pub fn create_decal(&mut self, point: DVec3, material: &str) -> Result<u32, String> {
        let material = material.trim();
        if material.is_empty() {
            return Err("choose a material for the decal first".to_owned());
        }
        let keys = [("texture".to_owned(), material.to_owned())];
        let id = self.create_entity(DECAL_CLASS, decal_origin(point), &keys)?;
        self.message = format!("Placed decal {id}");
        Ok(id)
    }

    /// The picture a decal with the current material shows when a click places it at
    /// `point`, for the 3D views to show before the click.
    pub fn decal_ghost(&mut self, point: DVec3) -> PictureGhost {
        let material = self.material.clone();
        self.ensure_decal_size(&material);
        let (placed, pieces) = self
            .scene
            .decal_picture(decal_origin(point), &material, &self.decal_sizes);
        PictureGhost {
            material,
            pieces,
            quad: placed.world_corners(),
            sides: [0.0; 4],
            outlined: false,
        }
    }

    /// A click of the Overlay tool along a ray. A plain click on an overlay's node selects
    /// that overlay; anywhere else on a brush face it places a new overlay with the
    /// current material, centred on the click rounded to whole units, also on top of the
    /// overlays already there. [`OverlayClick::Select`] selects the overlay whose picture
    /// is under the ray, and [`OverlayClick::ToggleFace`] adds the face under it to the one
    /// selected overlay or takes it off it.
    pub fn overlay_tool_click(&mut self, origin: DVec3, direction: DVec3, click: OverlayClick) {
        let result = match click {
            OverlayClick::Select => {
                if !self.select_class_under(origin, direction, OVERLAY_CLASS) {
                    self.message = "No overlay is under the cursor".to_owned();
                }
                return;
            }
            OverlayClick::ToggleFace => match (self.overlay_spot(origin, direction), self.handled_overlay()) {
                (None, _) => Err("Click on a brush face to add it to the overlay or take it off".to_owned()),
                (Some(_), None) => Err("select one overlay to add faces to it or take them off".to_owned()),
                (Some(spot), Some((entity, _))) => self.toggle_overlay_face(entity, spot.side),
            },
            OverlayClick::Place => match self.overlay_aim(origin, direction) {
                OverlayAim::Node(node) => {
                    self.select([Owner::Entity(node)], SelectMode::Replace);
                    return;
                }
                OverlayAim::Face(spot) => {
                    let placed = self.clicked_overlay(&spot);
                    let material = self.material.clone();
                    self.place_overlay(spot.side, &placed, &material).map(drop)
                }
                OverlayAim::Nothing => Err("Click on a brush face to place an overlay".to_owned()),
            },
        };
        if let Err(error) = result {
            self.message = error;
        }
    }

    /// A click of the Decal tool along a ray. A plain click on a decal's node selects that
    /// decal; anywhere else on a brush face, the map's own or one an instance places, it
    /// places a new decal with the current material, also on top of the decals already
    /// there. [`DecalClick::Select`] selects the decal whose picture is under the ray.
    pub fn decal_tool_click(&mut self, origin: DVec3, direction: DVec3, click: DecalClick) {
        let point = match click {
            DecalClick::Select => {
                if !self.select_class_under(origin, direction, DECAL_CLASS) {
                    self.message = "No decal is under the cursor".to_owned();
                }
                return;
            }
            DecalClick::Place => match self.decal_aim(origin, direction) {
                DecalAim::Node(node) => {
                    self.select([Owner::Entity(node)], SelectMode::Replace);
                    return;
                }
                DecalAim::Face(point) => point,
                DecalAim::Nothing => {
                    self.message = "Click on a brush face to place a decal".to_owned();
                    return;
                }
            },
        };
        let material = self.material.clone();
        if let Err(error) = self.create_decal(point, &material) {
            self.message = error;
        }
    }

    /// Where on a brush face a ray puts a decal: the first face it meets, counting the
    /// faces instances place, which a decal lands on like the map's own.
    pub fn decal_spot(&self, origin: DVec3, direction: DVec3) -> Option<DVec3> {
        self.scene.surface_where(origin, direction, |_| true).map(|hit| hit.point)
    }

    /// Selects the entity a ray hits first when it is of class `classname`. Returns
    /// whether it did.
    fn select_class_under(&mut self, origin: DVec3, direction: DVec3, classname: &str) -> bool {
        let Some(Owner::Entity(id)) = self.scene.pick_ray_pictures(origin, direction, &self.models) else {
            return false;
        };
        let matches = self
            .entity(id)
            .is_some_and(|entity| entity.classname().eq_ignore_ascii_case(classname));
        if matches {
            self.select([Owner::Entity(id)], SelectMode::Replace);
        }
        matches
    }

    /// The overlay the Overlay tool shows corner handles for: the one selected entity,
    /// when it is a placed overlay.
    pub fn handled_overlay(&self) -> Option<(u32, Overlay)> {
        let mut selected = self.selection.iter();
        let (Some(Owner::Entity(id)), None) = (selected.next(), selected.next()) else {
            return None;
        };
        Some((*id, Overlay::of(self.entity(*id)?)?))
    }

    /// Moves corner `corner` (0 to 3) of an overlay to `point`, pushed onto the
    /// overlay's plane and snapped to the grid along its axes. Steps with the same
    /// `group` undo together, as one drag.
    pub fn move_overlay_corner(
        &mut self,
        entity: u32,
        corner: usize,
        point: DVec3,
        drag: CornerDrag,
        group: u64,
    ) -> Result<(), String> {
        let grid = self.snap_step();
        let mut placed = self
            .entity(entity)
            .and_then(Overlay::of)
            .ok_or_else(|| format!("entity {entity} is not a placed overlay"))?;
        if corner >= 4 {
            return Err("an overlay has corners 0 to 3".to_owned());
        }
        let offset = point - placed.origin;
        let target = (DVec2::new(offset.dot(placed.u), offset.dot(placed.v)) / grid).round() * grid + DVec2::ZERO;
        let before = placed.corners;
        placed.corners[corner] = target;
        if drag == CornerDrag::Rectangle {
            placed.corners[corner ^ 1].x = target.x;
            placed.corners[3 - corner].y = target.y;
            let size = (placed.corners[corner] - placed.corners[(corner + 2) % 4]).abs();
            if size.min_element() < MIN_OVERLAY_SIZE {
                return Ok(());
            }
        }
        if placed.corners == before {
            return Ok(());
        }
        let mut edits: Vec<Edit> = placed
            .keys()
            .into_iter()
            .filter(|(key, _)| key.starts_with("uv"))
            .map(|(key, value)| Edit::SetKey {
                entity,
                key: key.to_owned(),
                value,
            })
            .collect();
        edits.extend(self.grown_sides(entity, &placed).map(|value| Edit::SetKey {
            entity,
            key: "sides".to_owned(),
            value,
        }));
        self.apply_edit_grouped(&Edit::Batch(edits), group)?;
        let size = (placed.corners[2] - placed.corners[0]).abs();
        self.message = format!("Overlay {entity} is {}w {}h", size.x, size.y);
        Ok(())
    }

    /// An overlay's `sides` once its quad is reshaped to `placed`: as listed, with the
    /// faces added that the quad has grown onto in the plane of the first face it lists.
    /// Faces it no longer reaches stay listed, as they may have been picked by hand.
    /// `None` for an overlay that lists no face to grow from.
    ///
    /// Every step of a corner drag writes this value, changed or not: the steps of one
    /// undo group have to change the same keys for the first step's inverse to restore
    /// them all, the list included.
    fn grown_sides(&self, entity: u32, placed: &Overlay) -> Option<String> {
        let listed = self.entity(entity)?.get("sides")?;
        let mut sides: Vec<u32> = listed.split_whitespace().filter_map(|word| word.parse().ok()).collect();
        let (normal, anchor) = self.scene.face_plane(*sides.first()?)?;
        let known = sides.len();
        let (reached, _) = self.scene.picture_on_plane(placed, normal, anchor);
        for side in reached {
            if !sides.contains(&side) {
                sides.push(side);
            }
        }
        Some(if sides.len() > known {
            sides.iter().map(u32::to_string).collect::<Vec<_>>().join(" ")
        } else {
            listed.to_owned()
        })
    }

    /// Adds a brush face to an overlay's `sides`, or takes it off when it is listed.
    pub fn toggle_overlay_face(&mut self, entity: u32, side: u32) -> Result<(), String> {
        self.entity(entity)
            .filter(|target| target.classname().eq_ignore_ascii_case(OVERLAY_CLASS))
            .ok_or_else(|| format!("entity {entity} is not an overlay"))?;
        self.pick_side(&[entity], "sides", side, PickMode::Toggle).map(drop)
    }
}
