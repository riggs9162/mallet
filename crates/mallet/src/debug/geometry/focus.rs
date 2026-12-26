//! What the geometry overlays are about: the selection, or with nothing selected what is
//! near the camera and not behind something.
//!
//! A city has tens of thousands of meshes and several overlays ask in every viewport and
//! every frame, so what a view shows is kept until the view, the map or the selection
//! changes.

use std::collections::HashMap;
use std::rc::Rc;

use eframe::egui::Rect;
use glam::{DMat3, DVec2, DVec3};
use mallet_vmf::geometry::{Bounds, Plane};

use crate::debug::view::{Kind, View};
use crate::editor::Editor;
use crate::scene::{Remap, Scene, WireMesh};
use crate::view2d::View2D;
use crate::view3d::Camera3D;

/// How far from the camera things count as near.
const NEAR: f64 = 1024.0;
/// The most meshes near the camera that are looked at for being behind something.
const MOST_TRIED: usize = 256;
/// The most meshes the overlays draw on when nothing is selected.
const MOST_NEAR: usize = 48;
/// The most selected meshes the overlays draw on in one view.
const MOST_SELECTED: usize = 160;
/// How large something has to be in a 2D view, in points, to count when it is not
/// selected.
const SMALLEST_2D: f64 = 64.0;

/// The meshes the overlays draw on in one view.
#[derive(Debug, Default)]
pub struct Focus {
    /// Their places in the scene, nearest first.
    pub meshes: Vec<usize>,
    /// Whether they are the selection, not just near.
    pub selected: bool,
    /// Whether only their selected faces count, as the texture tool selects faces.
    pub faces_only: bool,
}

/// What is needed of a mesh to tell whether a view shows it.
struct Entry {
    mesh: usize,
    bounds: Bounds,
    /// Whether it hides what is behind it.
    solid: bool,
    displaced: bool,
    /// Whether the 2D views show it.
    flat: bool,
}

/// Everything that decides what a view shows.
#[derive(Clone, PartialEq)]
struct Stamp {
    geometry: u64,
    selection: u64,
    flat: Option<u64>,
    rect: Rect,
    eye: DVec3,
    /// The camera's yaw, pitch and field of view, or the 2D view's scale.
    aim: DVec3,
    /// Where a drag has moved the selection.
    moved: Option<Remap>,
}

/// Finds the meshes to draw on and remembers them by view.
#[derive(Default)]
pub struct Finder {
    /// The geometry generation `entries` is about, and the 2D filter and selection
    /// generation while there is a filter, which always shows the selection.
    listed: Option<(u64, Option<(u64, u64)>)>,
    entries: Vec<Entry>,
    /// The generations `selection` is about.
    marked: Option<(u64, u64)>,
    /// The places in `entries` of the selection.
    selection: Vec<usize>,
    /// Where a drag has moved the selection.
    moved: Option<Remap>,
    faces_only: bool,
    /// What each viewport showed last, for all meshes and for displacements alone.
    seen: HashMap<(usize, bool), (Stamp, Rc<Focus>)>,
}

impl Finder {
    /// The meshes to draw on in `view`; with `displaced`, only displacements.
    pub fn find(&mut self, view: &View<'_>, editor: &Editor, displaced: bool) -> Rc<Focus> {
        let scene = &editor.scene;
        let (eye, aim) = match view.kind {
            Kind::Camera(camera, _) => (camera.position, DVec3::new(camera.yaw, camera.pitch, camera.fov)),
            Kind::Flat(flat) => (flat.axis.lift(flat.center), DVec3::new(flat.scale, 0.0, 0.0)),
        };
        let stamp = Stamp {
            geometry: scene.geometry_generation,
            selection: scene.selection_generation,
            flat: scene.key_2d(),
            rect: view.rect,
            eye,
            aim,
            moved: editor.overlay.transform,
        };
        let slot = (view.slot, displaced);
        if let Some((_, focus)) = self.seen.get(&slot).filter(|(seen, _)| *seen == stamp) {
            return Rc::clone(focus);
        }
        self.list(scene);
        self.mark(scene);
        self.moved = editor.overlay.transform.filter(|_| !self.faces_only);
        let focus = Rc::new(match view.kind {
            Kind::Camera(camera, _) => self.in_camera(scene, &Cone::new(camera, view.rect), displaced),
            Kind::Flat(flat) => self.in_flat(flat, view.rect, displaced),
        });
        self.seen.insert(slot, (stamp, Rc::clone(&focus)));
        focus
    }

    /// The selected meshes.
    pub fn selected(&mut self, scene: &Scene) -> impl Iterator<Item = usize> + '_ {
        self.list(scene);
        self.mark(scene);
        self.selection.iter().map(|&at| self.entries[at].mesh)
    }

    /// Lists the scene's meshes again when they changed.
    fn list(&mut self, scene: &Scene) {
        let filter = scene.key_2d().map(|key| (key, scene.selection_generation));
        let key = (scene.geometry_generation, filter);
        if self.listed == Some(key) {
            return;
        }
        self.listed = Some(key);
        self.marked = None;
        self.entries.clear();
        let mut flat = scene.meshes_2d().peekable();
        for (index, mesh) in scene.meshes.iter().enumerate() {
            let shown = flat.next_if(|shown| std::ptr::eq(*shown, mesh)).is_some();
            if !mesh.bounds.is_empty() {
                self.entries.push(Entry {
                    mesh: index,
                    bounds: mesh.bounds,
                    solid: hides(mesh),
                    displaced: mesh.is_displaced(),
                    flat: shown,
                });
            }
        }
    }

    /// Lists the selection again when it changed.
    fn mark(&mut self, scene: &Scene) {
        let key = (scene.geometry_generation, scene.selection_generation);
        if self.marked == Some(key) {
            return;
        }
        self.marked = Some(key);
        let chosen = |by: &dyn Fn(&WireMesh) -> bool| -> Vec<usize> {
            (0..self.entries.len())
                .filter(|&at| by(&scene.meshes[self.entries[at].mesh]))
                .collect()
        };
        let mut selection = chosen(&|mesh| mesh.selected);
        self.faces_only = false;
        if selection.is_empty() {
            selection = chosen(&|mesh| mesh.faces.iter().any(|face| face.selected));
            self.faces_only = !selection.is_empty();
        }
        self.selection = selection;
    }

    /// The selected entries, or without any every entry that `near` lets count, each with
    /// how far away `distance` says it is, nearest first. `distance` answers `None` for
    /// what is out of view.
    fn sorted(
        &self,
        displaced: bool,
        near: impl Fn(&Entry, f64) -> bool,
        distance: impl Fn(&Bounds) -> Option<f64>,
    ) -> Vec<(f64, &Entry)> {
        let all = self.selection.is_empty();
        let count = if all { self.entries.len() } else { self.selection.len() };
        let mut found: Vec<(f64, &Entry)> = (0..count)
            .map(|index| &self.entries[if all { index } else { self.selection[index] }])
            .filter(|entry| entry.displaced || !displaced)
            .filter_map(|entry| {
                let moved = self.moved.filter(|_| !all).map(|moved| moved.map_bounds(&entry.bounds));
                Some((distance(&moved.unwrap_or(entry.bounds))?, entry))
            })
            .filter(|(distance, entry)| !all || near(entry, *distance))
            .collect();
        found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        found
    }

    fn focus(&self, meshes: Vec<usize>) -> Focus {
        Focus {
            meshes,
            selected: !self.selection.is_empty(),
            faces_only: self.faces_only,
        }
    }

    fn in_camera(&self, scene: &Scene, cone: &Cone, displaced: bool) -> Focus {
        let near = |_: &Entry, distance: f64| distance <= NEAR;
        let found = self.sorted(displaced, near, |bounds| cone.distance(bounds));
        if !self.selection.is_empty() {
            return self.focus(found.iter().take(MOST_SELECTED).map(|(_, entry)| entry.mesh).collect());
        }
        let everything;
        let walls = if displaced {
            everything = self.sorted(false, near, |bounds| cone.distance(bounds));
            &everything
        } else {
            &found
        };
        let walls: Vec<&Entry> = walls
            .iter()
            .map(|(_, entry)| *entry)
            .filter(|entry| entry.solid)
            .take(MOST_TRIED)
            .collect();
        let meshes = found
            .iter()
            .take(MOST_TRIED)
            .map(|(_, entry)| *entry)
            .filter(|entry| {
                let target = entry.bounds.center();
                !walls.iter().any(|wall| {
                    wall.mesh != entry.mesh
                        && passes(cone.eye, target, &wall.bounds)
                        && blocks(&scene.meshes[wall.mesh].planes, cone.eye, target)
                })
            })
            .take(MOST_NEAR)
            .map(|entry| entry.mesh)
            .collect();
        self.focus(meshes)
    }

    fn in_flat(&self, flat: &View2D, rect: Rect, displaced: bool) -> Focus {
        let reach = DVec2::new(f64::from(rect.width()), f64::from(rect.height())) * 0.5 / flat.scale;
        let large = |entry: &Entry, _: f64| {
            let size = flat.axis.project(entry.bounds.size());
            entry.flat && size.max_element() * flat.scale >= SMALLEST_2D
        };
        let found = self.sorted(displaced, large, |bounds| {
            let (min, max) = (flat.axis.project(bounds.min), flat.axis.project(bounds.max));
            let shown = min.cmple(flat.center + reach).all() && max.cmpge(flat.center - reach).all();
            shown.then(|| flat.center.distance((min + max) * 0.5))
        });
        let most = if self.selection.is_empty() { MOST_NEAR } else { MOST_SELECTED };
        self.focus(found.iter().take(most).map(|(_, entry)| entry.mesh).collect())
    }
}

/// Whether a mesh hides what is behind it: a brush that is neither a tool brush, which
/// can be seen through, nor a displacement or a picture on a face.
fn hides(mesh: &WireMesh) -> bool {
    let see_through = |material: &str| {
        let material = material.to_ascii_lowercase();
        material.starts_with("tools/") && !material.ends_with("nodraw") && !material.ends_with("black")
    };
    !mesh.decal
        && !mesh.planes.is_empty()
        && mesh
            .faces
            .first()
            .and_then(|face| face.material.as_deref())
            .is_some_and(|material| !see_through(material))
}

/// Whether the straight line between two points comes near a box at all, a quick test
/// before [`blocks`].
fn passes(from: DVec3, to: DVec3, bounds: &Bounds) -> bool {
    from.min(to).cmple(bounds.max).all() && from.max(to).cmpge(bounds.min).all()
}

/// Whether a convex brush is between two points. One the first point is inside of does not
/// count, nor one that only touches the second.
fn blocks(planes: &[Plane], from: DVec3, to: DVec3) -> bool {
    let (mut enter, mut leave) = (f64::NEG_INFINITY, f64::INFINITY);
    for plane in planes {
        let (start, end) = (plane.distance(from), plane.distance(to));
        if start > 0.0 && end > 0.0 {
            return false;
        }
        if start == end {
            continue;
        }
        let at = start / (start - end);
        if start > end {
            enter = enter.max(at);
        } else {
            leave = leave.min(at);
        }
    }
    enter > 0.0 && enter < leave && enter < 0.999
}

/// What a camera sees, as a pyramid.
struct Cone {
    eye: DVec3,
    /// The camera's right, up and forward as rows.
    turn: DMat3,
    /// How far the view reaches to the side and up for each unit forward.
    spread: DVec2,
}

impl Cone {
    fn new(camera: &Camera3D, rect: Rect) -> Self {
        let across = (camera.fov.to_radians() * 0.5).tan();
        let aspect = f64::from(rect.aspect_ratio()).max(0.01);
        Self {
            eye: camera.position,
            turn: DMat3::from_cols(camera.right(), camera.up(), camera.forward()).transpose(),
            spread: DVec2::new(across, across / aspect),
        }
    }

    /// How far a box is from the camera, or `None` when the ball around it is out of view.
    fn distance(&self, bounds: &Bounds) -> Option<f64> {
        let radius = bounds.size().length() * 0.5;
        let at = self.turn * (bounds.center() - self.eye);
        let out = |side: f64, spread: f64| side.abs() - at.z * spread > radius * (1.0 + spread * spread).sqrt();
        let hidden = at.z < -radius || out(at.x, self.spread.x) || out(at.y, self.spread.y);
        (!hidden).then(|| self.eye.distance(self.eye.clamp(bounds.min, bounds.max)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    fn cube(center: DVec3, half: f64) -> Bounds {
        Bounds {
            min: center - DVec3::splat(half),
            max: center + DVec3::splat(half),
        }
    }

    fn planes(bounds: &Bounds) -> Vec<Plane> {
        [DVec3::X, DVec3::Y, DVec3::Z]
            .into_iter()
            .flat_map(|normal| {
                [
                    Plane {
                        normal,
                        dist: normal.dot(bounds.max),
                    },
                    Plane {
                        normal: -normal,
                        dist: -normal.dot(bounds.min),
                    },
                ]
            })
            .collect()
    }

    #[test]
    fn walls_block_only_what_is_behind_them() {
        let wall = planes(&cube(DVec3::new(100.0, 0.0, 0.0), 16.0));
        assert!(blocks(&wall, DVec3::ZERO, DVec3::new(200.0, 0.0, 0.0)));
        assert!(!blocks(&wall, DVec3::ZERO, DVec3::new(50.0, 0.0, 0.0)));
        assert!(!blocks(&wall, DVec3::ZERO, DVec3::new(84.0, 0.0, 0.0)));
        assert!(!blocks(&wall, DVec3::ZERO, DVec3::new(0.0, 200.0, 0.0)));
        assert!(!blocks(&wall, DVec3::new(100.0, 0.0, 0.0), DVec3::new(200.0, 0.0, 0.0)));
    }

    #[test]
    fn the_camera_sees_what_is_in_front_of_it() {
        let mut camera = Camera3D::new();
        camera.position = DVec3::ZERO;
        camera.yaw = 0.0;
        camera.pitch = 0.0;
        camera.fov = 90.0;
        let cone = Cone::new(&camera, Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 100.0)));
        let ahead = cone.distance(&cube(DVec3::new(100.0, 0.0, 0.0), 10.0)).unwrap();
        assert!((ahead - 90.0).abs() < 1e-9);
        assert_eq!(cone.distance(&cube(DVec3::new(-100.0, 0.0, 0.0), 10.0)), None);
        assert_eq!(cone.distance(&cube(DVec3::new(100.0, 200.0, 0.0), 10.0)), None);
        assert_eq!(cone.distance(&cube(DVec3::new(100.0, 0.0, 90.0), 10.0)), None);
        assert!(cone.distance(&cube(DVec3::new(100.0, 90.0, 0.0), 10.0)).is_some());
    }
}
