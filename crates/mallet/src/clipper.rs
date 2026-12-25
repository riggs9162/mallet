//! Hammer's Clipping tool (Shift+X): cuts the selected brushes along a plane.
//!
//! Dragging in a 2D view draws the clip line between two grid points; the plane runs
//! through it, straight along the axis the view looks down. Dragging on a brush face in a
//! 3D view draws the line on that face, and the plane runs through it straight into the
//! brush, along the face's normal: the same rule with the face in place of the view, so
//! a line on a floor cuts as the same line in the top view does. With three-point clipping (C,
//! as in Hammer++) the plane goes through three points placed in the 2D views or on
//! surfaces in the 3D view. As in Hammer, the selection stays red, the pieces a clip
//! keeps are outlined in white and the clip line is cyan between its two white points.
//! Clicking in a view away from the points, pressing Shift+X or clicking the tool again
//! cycles which pieces are kept: one side, then the other, then both. Dragging away from
//! the points draws a new line, Ctrl+dragging a point moves the whole line, O shows the
//! size of each kept piece in the 2D views, Enter clips and Esc drops the line, then
//! goes back to the selection tool.

use std::collections::HashMap;

use eframe::egui::Color32;
use glam::{DVec2, DVec3};
use mallet_vmf::clip::{remap_side_list, renumber_sides, split_solid, ClipError, Keep};
use mallet_vmf::edit::Edit;
use mallet_vmf::geometry::{base_polygon, clip_polygon, solid_faces, Bounds, Plane};
use mallet_vmf::{Entity, IdAllocator, Solid, Vmf};

use crate::editor::{find_entity, Editor, SelectMode, Tool};
use crate::scene::Owner;
use crate::view2d::Axis2D;

/// How far past the selection the drawn clip plane reaches, in world units.
const PLANE_MARGIN: f64 = 16.0;
/// Half-length of the cross the 3D view draws at each clip point, in world units.
const POINT_MARKER_SIZE: f64 = 4.0;
/// The colour of the clip line and plane: cyan, as in Hammer.
pub const CLIP_PLANE_COLOR: Color32 = Color32::from_rgb(0, 255, 255);

/// The least a mouse ray may lean out of a face's plane, as the cosine of its angle to the
/// face's normal, for the end of a clip line to follow it across that plane.
const MIN_FACING: f64 = 0.02;

/// Where a two-point clip line was drawn, which says which way its plane runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipLine {
    /// In a 2D view: the plane runs along the axis the view looks down.
    View(Axis2D),
    /// On a brush face in a 3D view: the plane runs along the face's outward normal.
    Face(DVec3),
}

impl ClipLine {
    /// The direction from the line towards whoever drew it, which the plane runs along:
    /// out of a 2D view, or out of the face.
    fn toward_viewer(self) -> DVec3 {
        match self {
            Self::View(axis) => {
                let [horizontal, vertical, _] = axis.axes();
                let (mut right, mut up) = (DVec3::ZERO, DVec3::ZERO);
                right[horizontal] = 1.0;
                up[vertical] = 1.0;
                right.cross(up)
            }
            Self::Face(normal) => normal,
        }
    }

    /// The 2D view the line was drawn in, which alone draws it as a line.
    fn view(self) -> Option<Axis2D> {
        match self {
            Self::View(axis) => Some(axis),
            Self::Face(_) => None,
        }
    }
}

/// A point moved onto the grid along a plane: its two coordinates across the axis the
/// plane's normal points most along are rounded to `step`, and the third puts it back on
/// the plane through `on_plane`. Those are the places where the 3D grid's lines cross on
/// a face, whether the face is square to the axes or not.
fn snapped_on_plane(point: DVec3, on_plane: DVec3, normal: DVec3, step: f64) -> DVec3 {
    let facing = normal.abs();
    let out = (0..3).fold(0, |best, axis| if facing[axis] > facing[best] { axis } else { best });
    let (u, v) = ((out + 1) % 3, (out + 2) % 3);
    let mut snapped = (point / step).round() * step;
    let across = normal[u] * (snapped[u] - on_plane[u]) + normal[v] * (snapped[v] - on_plane[v]);
    snapped[out] = on_plane[out] - across / normal[out];
    mallet_vmf::transform::clean_vec3(snapped)
}

/// The clipping tool's points and settings, kept while the tool is in use.
#[derive(Clone, Debug, Default)]
pub struct Clipper {
    /// The points placed so far: up to two in two-point mode, three in three-point mode.
    pub points: Vec<DVec3>,
    /// Where a two-point line was drawn, in a 2D view or on a face, which says which way
    /// the plane runs.
    pub line: Option<ClipLine>,
    /// Which halves Enter keeps.
    pub keep: Keep,
    /// Whether the plane goes through three points instead of a line in one view.
    pub three_point: bool,
    /// Whether the 2D views show the size of each piece a clip keeps (O in Hammer).
    pub measurements: bool,
}

/// What the views draw for the clipping tool.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipOverlay {
    /// The tool's points, drawn as handles.
    pub points: Vec<DVec3>,
    /// The axis a two-point line was drawn along, so only its view draws the line. A line
    /// drawn on a face in a 3D view has none, and every 2D view shows its points.
    pub axis: Option<Axis2D>,
    /// The two ends of a two-point line, which the 3D views draw.
    pub line: Option<[DVec3; 2]>,
    /// Edges of the pieces that clipping would keep.
    pub kept: Vec<[DVec3; 2]>,
    /// The outline of the clip plane where it crosses the selection.
    pub plane: Vec<[DVec3; 2]>,
    /// The bounds of each kept piece, while measurements are shown.
    pub measured: Vec<Bounds>,
}

impl ClipOverlay {
    /// What the 2D views draw in world space: the kept pieces in white. As in Hammer, a
    /// two-point clip shows no plane, only its line in the view it was drawn in, which
    /// [`crate::view2d`] draws with the points; three-point clipping, which has no such
    /// line, also outlines its plane.
    pub fn edges_2d(&self) -> Vec<([DVec3; 2], Color32)> {
        let mut edges = self.kept_edges();
        if self.axis.is_none() {
            edges.extend(self.plane.iter().map(|edge| (*edge, CLIP_PLANE_COLOR)));
        }
        edges
    }

    /// What the 3D view draws: the kept pieces, the plane's outline, a two-point line
    /// and a small cross at each point.
    pub fn edges_3d(&self) -> Vec<([DVec3; 2], Color32)> {
        let mut edges = self.kept_edges();
        edges.extend(self.plane.iter().map(|edge| (*edge, CLIP_PLANE_COLOR)));
        edges.extend(self.line.map(|line| (line, CLIP_PLANE_COLOR)));
        for point in &self.points {
            for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
                let arm = axis * POINT_MARKER_SIZE;
                edges.push(([*point - arm, *point + arm], CLIP_PLANE_COLOR));
            }
        }
        edges
    }

    /// The edges of the kept pieces, in the tool colour (white by default).
    fn kept_edges(&self) -> Vec<([DVec3; 2], Color32)> {
        let tool = crate::style::current().tool;
        self.kept.iter().map(|edge| (*edge, tool)).collect()
    }
}

/// One brush the clipping tool cuts, with the entity that owns it.
struct Target {
    owner: u32,
    solid: Solid,
}

impl Clipper {
    /// The three plane points, wound so their normal points to the front, once enough
    /// points are placed. The front of a two-point line is on the right of the way it was
    /// drawn, in every 2D view and on a face seen from outside: below a line drawn from
    /// left to right.
    pub fn plane_points(&self) -> Option<[DVec3; 3]> {
        if self.three_point {
            let [a, b, c] = self.points.as_slice().try_into().ok()?;
            Plane::from_points([a, b, c])?;
            return Some([a, b, c]);
        }
        let [a, b] = self.points.as_slice().try_into().ok()?;
        let points = [a, a + self.line?.toward_viewer() * 64.0, b];
        Plane::from_points(points)?;
        Some(points)
    }

    /// Whether a clip is ready for Enter: a line in two-point mode, or all three points.
    pub fn placed(&self) -> bool {
        self.points.len() == if self.three_point { 3 } else { 2 }
    }
}

impl Editor {
    /// Toggles between two-point and three-point clipping, dropping the points placed.
    pub fn toggle_three_point_clip(&mut self) {
        self.clipper.three_point = !self.clipper.three_point;
        self.clipper.points.clear();
        self.clipper.line = None;
        self.message = if self.clipper.three_point {
            "Three-point clipping: place three points in the 2D views or on faces in the 3D view"
        } else {
            "Two-point clipping: drag a line in a 2D view or on a face in the 3D view"
        }
        .to_owned();
        self.refresh_clip_preview();
    }

    /// Moves on to keeping the next half, in Hammer's order: front, back, both.
    pub fn cycle_clip_keep(&mut self) {
        self.clipper.keep = self.clipper.keep.next();
        self.message = format!("Clipping keeps {}", self.clipper.keep.label());
        self.refresh_clip_preview();
    }

    /// A click in a 2D view away from the clip points. As in Hammer it switches which
    /// pieces are kept, like Shift+X; while a three-point clip still lacks points it
    /// places the next one instead.
    pub fn clip_click_2d(&mut self, axis: Axis2D, at: DVec2) {
        if self.clipper.three_point && !self.clipper.placed() {
            self.add_clip_point_2d(axis, at);
        } else {
            self.cycle_clip_keep();
        }
    }

    /// The status bar hint for the clipping tool, shown when it is picked.
    pub fn clip_tool_hint(&self) -> String {
        if self.selection.is_empty() {
            return "Clipping tool: select the brushes to cut with the selection tool first".to_owned();
        }
        let place = if self.clipper.three_point {
            "place three points in the 2D views or on faces in the 3D view"
        } else {
            "drag a line across the selection in a 2D view or on a face in the 3D view"
        };
        format!(
            "Clipping tool: {place}; click or Shift+X switches the kept side (now {}), Enter clips",
            self.clipper.keep.label()
        )
    }

    /// Drops the clip points. Returns whether there were any.
    pub fn clear_clip_points(&mut self) -> bool {
        let had = !self.clipper.points.is_empty();
        self.clipper.points.clear();
        self.clipper.line = None;
        self.refresh_clip_preview();
        had
    }

    /// Starts a two-point line at a grid point of a 2D view, replacing any line placed
    /// before. Returns the index of the point that follows the pointer.
    pub fn start_clip_line(&mut self, axis: Axis2D, at: DVec2) -> usize {
        let point = self.clip_point_in_view(axis, at, None);
        self.clipper.points = vec![point, point];
        self.clipper.line = Some(ClipLine::View(axis));
        self.message = format!(
            "Clip line: Enter clips, keeping {}; click away from the line to switch sides",
            self.clipper.keep.label()
        );
        self.refresh_clip_preview();
        1
    }

    /// Starts a two-point line on the brush face a ray from the 3D view in `slot` meets
    /// among the faces that view draws ([`Editor::face_under`]), at the nearest place on
    /// it where the grid's lines cross, replacing any line placed before. The line's end
    /// starts on the same place and follows [`Editor::drag_clip_line_on_face`]. Returns
    /// whether the ray met a face.
    pub fn start_clip_line_on_face(&mut self, slot: usize, origin: DVec3, direction: DVec3) -> bool {
        let step = self.snap_step();
        let Some(face) = self.face_under(slot, origin, direction) else {
            self.message = "Start the clip line on a brush face".to_owned();
            return false;
        };
        let (point, normal) = (face.point, face.flat);
        let start = snapped_on_plane(point, point, normal, step);
        self.clipper.points = vec![start, start];
        self.clipper.line = Some(ClipLine::Face(normal));
        self.message = "Drag across the face to draw the clip line".to_owned();
        self.refresh_clip_preview();
        true
    }

    /// Whether a two-point line drawn on a face is there to drag or to clip with.
    pub fn clip_line_on_face(&self) -> bool {
        matches!(self.clipper.line, Some(ClipLine::Face(_))) && self.clipper.points.len() == 2
    }

    /// Moves the end of a line drawn on a face to where a ray from a 3D view meets the
    /// face's plane, on the grid. The plane goes on past the face's edges, so the line
    /// can run off the face and across other brushes. The end stays where it is while
    /// the ray runs along the plane or meets it behind the camera.
    pub fn drag_clip_line_on_face(&mut self, origin: DVec3, direction: DVec3) {
        let (Some(ClipLine::Face(normal)), [start, end]) = (self.clipper.line, self.clipper.points.as_slice()) else {
            return;
        };
        let (start, end) = (*start, *end);
        let facing = direction.dot(normal);
        let distance = (start - origin).dot(normal) / facing;
        if facing.abs() < MIN_FACING || !(distance > 0.0 && distance.is_finite()) {
            return;
        }
        let point = snapped_on_plane(origin + direction * distance, start, normal, self.snap_step());
        if point != end {
            self.clipper.points[1] = point;
            self.refresh_clip_preview();
        }
    }

    /// Ends the drag of a line drawn on a face. A line that never left its start is
    /// dropped; otherwise it stays for Enter. Returns whether a line stays.
    pub fn finish_clip_line_on_face(&mut self) -> bool {
        if !self.clip_line_on_face() {
            return false;
        }
        if self.clipper.points[0] == self.clipper.points[1] {
            self.clear_clip_points();
            self.message = "Drag further across the face to draw a clip line".to_owned();
            return false;
        }
        self.message = format!(
            "Clip line: Enter clips, keeping {}; click to switch sides",
            self.clipper.keep.label()
        );
        true
    }

    /// Adds a three-point clip point at a grid point of a 2D view. Its depth is the
    /// centre of the selection, or of the points already placed. Once three points exist
    /// the next one starts over. Returns its index.
    pub fn add_clip_point_2d(&mut self, axis: Axis2D, at: DVec2) -> usize {
        if self.clipper.points.len() >= 3 {
            self.clipper.points.clear();
        }
        let point = self.clip_point_in_view(axis, at, None);
        self.add_clip_point(point)
    }

    /// A click along a ray from the 3D view in `slot` while placing three-point clip
    /// points: adds a point where the ray lands, on whatever that view shows there, as
    /// [`Editor::landing_in`] finds it.
    pub fn clip_point_click(&mut self, slot: usize, origin: DVec3, direction: DVec3) {
        match self.landing_in(slot, origin, direction, |_| true) {
            Some(landing) => {
                self.add_clip_point_3d(landing.point);
            }
            None => self.message = "Click on a surface to place a clip point".to_owned(),
        }
    }

    /// Adds a three-point clip point where the 3D view's ray meets a surface, on the grid.
    /// Once three points exist the next one starts over.
    pub fn add_clip_point_3d(&mut self, point: DVec3) -> usize {
        let step = self.snap_step();
        let snapped = (point / step).round() * step + DVec3::ZERO;
        self.add_clip_point(snapped)
    }

    fn add_clip_point(&mut self, point: DVec3) -> usize {
        if self.clipper.points.len() >= 3 {
            self.clipper.points.clear();
        }
        self.clipper.points.push(point);
        let count = self.clipper.points.len();
        self.message = match count {
            3 => format!(
                "Clip plane placed; Enter clips, keeping {}; click away from the points to switch sides",
                self.clipper.keep.label()
            ),
            _ => format!("Clip point {count} of 3 placed"),
        };
        self.refresh_clip_preview();
        count - 1
    }

    /// Moves a clip point to a grid point of a 2D view, keeping its depth.
    pub fn move_clip_point(&mut self, index: usize, axis: Axis2D, at: DVec2) {
        let Some(&old) = self.clipper.points.get(index) else {
            return;
        };
        let point = self.clip_point_in_view(axis, at, Some(old));
        if point != old {
            self.clipper.points[index] = point;
            self.refresh_clip_preview();
        }
    }

    /// Moves every clip point by as much as moving point `index` to a grid point of a 2D
    /// view takes, as Ctrl+dragging a point does in Hammer. Depths stay as they are.
    pub fn move_clip_points(&mut self, index: usize, axis: Axis2D, at: DVec2) {
        let Some(&old) = self.clipper.points.get(index) else {
            return;
        };
        let offset = self.clip_point_in_view(axis, at, Some(old)) - old;
        if offset != DVec3::ZERO {
            for point in &mut self.clipper.points {
                *point += offset;
            }
            self.refresh_clip_preview();
        }
    }

    /// Shows or hides the size of each piece a clip keeps, as O does in Hammer.
    pub fn toggle_clip_measurements(&mut self) {
        self.clipper.measurements = !self.clipper.measurements;
        self.message = if self.clipper.measurements {
            "Clipping tool shows the size of the pieces it keeps"
        } else {
            "Clipping tool hides the size of the pieces it keeps"
        }
        .to_owned();
        self.refresh_clip_preview();
    }

    /// The clip point under a 2D position, within `reach` world units.
    pub fn clip_point_at(&self, axis: Axis2D, at: DVec2, reach: f64) -> Option<usize> {
        if !self.clipper.three_point && self.clipper.line != Some(ClipLine::View(axis)) {
            return None;
        }
        self.clipper
            .points
            .iter()
            .enumerate()
            .map(|(index, point)| (index, axis.project(*point).distance(at)))
            .filter(|(_, distance)| *distance <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }

    /// A grid point in a 2D view lifted to 3D. The depth comes from `keep_depth`, else
    /// from the points already placed, else from the centre of the selection.
    fn clip_point_in_view(&self, axis: Axis2D, at: DVec2, keep_depth: Option<DVec3>) -> DVec3 {
        let step = self.snap_step();
        let snapped = (at / step).round() * step;
        let [horizontal, vertical, depth] = axis.axes();
        let mut point = keep_depth.unwrap_or_else(|| {
            let placed = &self.clipper.points;
            if placed.is_empty() {
                let bounds = self.scene.selection_bounds();
                if bounds.is_empty() {
                    DVec3::ZERO
                } else {
                    (bounds.center() / step).round() * step
                }
            } else {
                placed.iter().sum::<DVec3>() / placed.len() as f64
            }
        });
        point[horizontal] = snapped.x;
        point[vertical] = snapped.y;
        point[depth] = point[depth].round();
        point + DVec3::ZERO
    }

    /// Clips with the tool's points, keeping the halves Shift+X chose.
    pub fn apply_clip(&mut self) -> Result<usize, String> {
        let points = self
            .clipper
            .plane_points()
            .ok_or("draw the clip line first, in a 2D view or on a face in the 3D view")?;
        let count = self.clip_selection(points, self.clipper.keep)?;
        self.clear_clip_points();
        Ok(count)
    }

    /// Cuts every selected brush, including the brushes of selected entities, along the
    /// plane through `points` (wound so their normal points to the front). Brushes the
    /// plane misses are left alone. A displaced face the plane cuts is fitted to each
    /// part; a brush whose cut would leave a displaced face without four corners is
    /// skipped. Overlays and other
    /// entities that list cut faces in `sides` are given the faces those became. The
    /// whole clip is one undo step. Returns how many brushes were cut.
    pub fn clip_selection(&mut self, points: [DVec3; 3], keep: Keep) -> Result<usize, String> {
        Plane::from_points(points).ok_or("the clip points do not make a plane")?;
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let targets = clip_targets(vmf, &self.selection)?;
        let mut ids = IdAllocator::for_map(vmf);
        let mut edits = Vec::new();
        let mut faces: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut new_brushes = Vec::new();
        let mut cut = 0;
        let mut displacements = 0;
        for target in targets {
            let split = match split_solid(&target.solid, points, &self.material, &mut ids) {
                Ok(split) => split,
                Err(ClipError::Displacement) => {
                    displacements += 1;
                    continue;
                }
                Err(ClipError::Uncut | ClipError::NoPlane) => continue,
            };
            cut += 1;
            let originals: Vec<u32> = target.solid.sides().map(|side| side.id).collect();
            let (first, second) = match keep {
                Keep::Back => (split.back, None),
                Keep::Front => (split.front, None),
                Keep::Both => (split.back, Some(split.front)),
            };
            for id in &originals {
                let mapped = faces.entry(*id).or_default();
                if first.sides().any(|side| side.id == *id) {
                    mapped.push(*id);
                }
            }
            edits.push(Edit::ReplaceSolids(vec![first]));
            if let Some(mut second) = second {
                for (old, new) in renumber_sides(&mut second, &mut ids) {
                    if originals.contains(&old) {
                        faces.entry(old).or_default().push(new);
                    }
                }
                if target.owner == world_id(vmf)? {
                    new_brushes.extend(second.id().map(Owner::Solid));
                }
                edits.push(Edit::AddSolid {
                    entity: target.owner,
                    index: None,
                    solid: second,
                });
            }
        }
        if cut == 0 {
            return Err(match displacements {
                0 => "the clip plane does not cut any selected brush".to_owned(),
                _ => "the cut would leave a displacement without four corners; cut straight across it, from one \
                      edge to the opposite one"
                    .to_owned(),
            });
        }
        edits.extend(side_list_edits(vmf, &faces));
        self.apply_edit(&Edit::Batch(edits))?;
        self.select(new_brushes, SelectMode::Add);
        let noun = if cut == 1 { "brush" } else { "brushes" };
        self.message = match displacements {
            0 => format!("Clipped {cut} {noun}, keeping {}", keep.label()),
            skipped => format!(
                "Clipped {cut} {noun}, keeping {}; skipped {skipped} whose displacements would be left without four corners",
                keep.label()
            ),
        };
        Ok(cut)
    }

    /// Recomputes what the views draw for the clipping tool: its points, the outline of
    /// the plane and the pieces Enter would keep.
    pub fn refresh_clip_preview(&mut self) {
        if self.tool != Tool::Clip {
            self.overlay.clip = None;
            return;
        }
        let two_point = !self.clipper.three_point;
        let line = match self.clipper.points.as_slice() {
            [a, b] if two_point => Some([*a, *b]),
            _ => None,
        };
        let mut preview = ClipOverlay {
            points: self.clipper.points.clone(),
            axis: self.clipper.line.filter(|_| two_point).and_then(ClipLine::view),
            line,
            ..ClipOverlay::default()
        };
        if let (Some(points), Some(document)) = (self.clipper.plane_points(), self.document.as_ref()) {
            let keep = self.clipper.keep;
            let mut ids = IdAllocator::for_map(&document.vmf);
            let targets = clip_targets(&document.vmf, &self.selection).unwrap_or_default();
            let mut cut_bounds = Bounds::EMPTY;
            for target in &targets {
                let Ok(split) = split_solid(&target.solid, points, &self.material, &mut ids) else {
                    continue;
                };
                for (piece, kept) in [(&split.back, keep.back()), (&split.front, keep.front())] {
                    let piece_faces = solid_faces(piece);
                    let mut piece_bounds = Bounds::EMPTY;
                    for face in &piece_faces {
                        for vertex in &face.vertices {
                            cut_bounds.add_point(*vertex);
                            piece_bounds.add_point(*vertex);
                        }
                        if kept {
                            preview.kept.extend(polygon_edges(&face.vertices));
                        }
                    }
                    if kept && self.clipper.measurements && !piece_bounds.is_empty() {
                        preview.measured.push(piece_bounds);
                    }
                }
            }
            let bounds = if cut_bounds.is_empty() {
                self.scene.selection_bounds()
            } else {
                cut_bounds
            };
            if let Some(plane) = Plane::from_points(points).filter(|_| !bounds.is_empty()) {
                preview.plane = polygon_edges(&plane_in_box(&plane, &bounds));
            }
        }
        self.overlay.clip = Some(preview);
    }
}

/// The brushes a clip cuts: selected world brushes and the brushes of selected entities.
fn clip_targets(vmf: &Vmf, selection: &std::collections::BTreeSet<Owner>) -> Result<Vec<Target>, String> {
    let world = vmf.world().ok_or("the map has no world")?;
    let world_id = world.id().ok_or("the world has no id")?;
    let mut targets = Vec::new();
    for owner in selection {
        match *owner {
            Owner::Solid(id) => {
                if let Some(solid) = vmf.world_solid(id) {
                    targets.push(Target {
                        owner: world_id,
                        solid: solid.clone(),
                    });
                }
            }
            Owner::Entity(id) => {
                let entity = find_entity(vmf, id)?;
                targets.extend(entity.solids().map(|solid| Target {
                    owner: id,
                    solid: solid.clone(),
                }));
            }
        }
    }
    Ok(targets)
}

fn world_id(vmf: &Vmf) -> Result<u32, String> {
    vmf.world().and_then(Entity::id).ok_or_else(|| "the world has no id".to_owned())
}

/// Key edits that point every entity listing cut faces in `sides`, such as overlays and
/// cube maps, at the faces those became.
fn side_list_edits(vmf: &Vmf, faces: &HashMap<u32, Vec<u32>>) -> Vec<Edit> {
    vmf.entities()
        .filter_map(|entity| {
            let id = entity.id()?;
            let value = remap_side_list(entity.get("sides")?, faces)?;
            Some(Edit::SetKey {
                entity: id,
                key: "sides".to_owned(),
                value,
            })
        })
        .collect()
}

/// The edges around a polygon.
fn polygon_edges(points: &[DVec3]) -> Vec<[DVec3; 2]> {
    (0..points.len())
        .map(|index| [points[index], points[(index + 1) % points.len()]])
        .collect()
}

/// The part of a plane inside a box grown by [`PLANE_MARGIN`].
fn plane_in_box(plane: &Plane, bounds: &Bounds) -> Vec<DVec3> {
    let min = bounds.min - DVec3::splat(PLANE_MARGIN);
    let max = bounds.max + DVec3::splat(PLANE_MARGIN);
    let mut polygon = base_polygon(plane);
    for axis in 0..3 {
        let mut normal = DVec3::ZERO;
        normal[axis] = 1.0;
        polygon = clip_polygon(&polygon, &Plane { normal, dist: max[axis] });
        polygon = clip_polygon(&polygon, &Plane {
            normal: -normal,
            dist: -min[axis],
        });
        if polygon.len() < 3 {
            return Vec::new();
        }
    }
    polygon
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An editor with the Clip tool in hand and one selected block from the origin to
    /// (128, 64, 64).
    fn editor_with_block() -> (Editor, u32) {
        let mut editor = Editor::default();
        editor.new_map();
        editor.grid = 16.0;
        editor.create_block(DVec3::ZERO, DVec3::new(128.0, 64.0, 64.0)).unwrap();
        let Some(Owner::Solid(id)) = editor.selection.iter().next().copied() else {
            panic!("the new block is selected");
        };
        editor.tool = Tool::Clip;
        (editor, id)
    }

    fn solid_bounds(editor: &Editor) -> Vec<Bounds> {
        let vmf = &editor.document.as_ref().unwrap().vmf;
        let mut boxes: Vec<Bounds> = vmf
            .world()
            .unwrap()
            .solids()
            .map(|solid| {
                let mut bounds = Bounds::EMPTY;
                for vertex in solid_faces(solid).iter().flat_map(|face| &face.vertices) {
                    bounds.add_point(*vertex);
                }
                bounds
            })
            .collect();
        boxes.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
        boxes
    }

    #[test]
    fn a_line_on_the_top_face_cuts_as_the_same_line_in_the_top_view() {
        let (mut on_face, _) = editor_with_block();
        assert!(on_face.start_clip_line_on_face(0, DVec3::new(47.0, 2.0, 300.0), DVec3::NEG_Z));
        on_face.drag_clip_line_on_face(DVec3::new(49.0, 61.0, 300.0), DVec3::NEG_Z);
        assert_eq!(on_face.clipper.points, [DVec3::new(48.0, 0.0, 64.0), DVec3::new(48.0, 64.0, 64.0)]);
        assert!(on_face.finish_clip_line_on_face());

        let (mut in_view, _) = editor_with_block();
        let end = in_view.start_clip_line(Axis2D::Top, DVec2::new(48.0, 0.0));
        in_view.move_clip_point(end, Axis2D::Top, DVec2::new(48.0, 64.0));

        let normal = |editor: &Editor| Plane::from_points(editor.clipper.plane_points().unwrap()).unwrap().normal;
        assert_eq!(normal(&on_face), normal(&in_view));
        assert_eq!(on_face.apply_clip(), Ok(1));
        assert_eq!(in_view.apply_clip(), Ok(1));
        let kept = solid_bounds(&on_face);
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].min, kept[0].max), (solid_bounds(&in_view)[0].min, solid_bounds(&in_view)[0].max));
    }

    #[test]
    fn a_line_on_a_wall_cuts_straight_into_it_and_may_run_past_its_edge() {
        let (mut editor, _) = editor_with_block();
        editor.clipper.keep = Keep::Both;
        assert!(editor.start_clip_line_on_face(0, DVec3::new(62.0, -300.0, 60.0), DVec3::Y));
        assert_eq!(editor.clipper.points[0], DVec3::new(64.0, 0.0, 64.0));
        editor.drag_clip_line_on_face(DVec3::new(66.0, -300.0, -40.0), DVec3::Y);
        assert_eq!(editor.clipper.points[1], DVec3::new(64.0, 0.0, -48.0));
        assert_eq!(editor.clipper.line, Some(ClipLine::Face(DVec3::NEG_Y)));
        assert_eq!(editor.apply_clip(), Ok(1));
        let pieces = solid_bounds(&editor);
        assert_eq!(pieces.len(), 2);
        assert_eq!((pieces[0].max.x, pieces[1].min.x), (64.0, 64.0));
    }

    #[test]
    fn the_end_holds_while_the_ray_runs_along_the_face() {
        let (mut editor, _) = editor_with_block();
        assert!(editor.start_clip_line_on_face(0, DVec3::new(32.0, 32.0, 300.0), DVec3::NEG_Z));
        editor.drag_clip_line_on_face(DVec3::new(96.0, 32.0, 300.0), DVec3::NEG_Z);
        let end = editor.clipper.points[1];
        editor.drag_clip_line_on_face(DVec3::new(0.0, 0.0, 300.0), DVec3::X);
        editor.drag_clip_line_on_face(DVec3::new(0.0, 0.0, 300.0), DVec3::Z);
        assert_eq!(editor.clipper.points[1], end);
    }

    #[test]
    fn a_line_that_never_left_its_start_is_dropped_and_nothing_starts_off_a_face() {
        let (mut editor, _) = editor_with_block();
        assert!(!editor.start_clip_line_on_face(0, DVec3::new(500.0, 500.0, 300.0), DVec3::NEG_Z));
        assert!(editor.clipper.points.is_empty());
        assert!(editor.start_clip_line_on_face(0, DVec3::new(32.0, 32.0, 300.0), DVec3::NEG_Z));
        assert!(!editor.finish_clip_line_on_face());
        assert!(editor.clipper.points.is_empty());
        assert_eq!(editor.clipper.line, None);
    }

    #[test]
    fn dropping_the_points_ends_a_line_that_is_being_drawn() {
        let (mut editor, _) = editor_with_block();
        assert!(editor.start_clip_line_on_face(0, DVec3::new(32.0, 32.0, 300.0), DVec3::NEG_Z));
        editor.drag_clip_line_on_face(DVec3::new(96.0, 32.0, 300.0), DVec3::NEG_Z);
        assert!(editor.clip_line_on_face());
        assert!(editor.clear_clip_points());
        assert!(!editor.clip_line_on_face());
        editor.drag_clip_line_on_face(DVec3::new(96.0, 48.0, 300.0), DVec3::NEG_Z);
        assert!(editor.clipper.points.is_empty());
        assert!(!editor.finish_clip_line_on_face());
    }

    #[test]
    fn points_on_a_slope_stay_on_it_where_the_grid_crosses() {
        let normal = DVec3::new(0.0, -1.0, 1.0).normalize();
        let on_plane = DVec3::new(0.0, 0.0, 16.0);
        let snapped = snapped_on_plane(DVec3::new(37.0, 21.0, 37.0), on_plane, normal, 16.0);
        assert_eq!((snapped.x, snapped.z), (32.0, 32.0));
        assert!((snapped - on_plane).dot(normal).abs() < 1e-9);
    }
}
