//! Hammer's Map > Load Pointfile and Go to Leak, and more: showing VBSP's leak line, the
//! entity that leaks and the hole it gets out through, and walking along the line.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use glam::DVec3;
use mallet_vmf::geometry::Bounds;

use eframe::egui::Color32;

use super::{Editor, SelectMode};
use crate::leak::{read_pointfile, Leak};
use crate::scene::{next_generation, Owner, WireMesh};

/// The colour of the leak line in the scene, as in Hammer. The views draw it again on top
/// of the map; the scene's copy is what offscreen renders such as screenshots show.
const LEAK_MESH_COLOR: Color32 = Color32::from_rgb(255, 40, 40);

/// How far back from a point of the line the camera stands, looking along it.
const CAMERA_BACK: f64 = 96.0;
/// How far around the hole the 2D views show when going to it.
const HOLE_FRAME: f64 = 192.0;

impl Editor {
    /// The pointfile VBSP writes for the open map: beside the VMF the compilers read.
    pub fn pointfile_path(&self) -> Option<PathBuf> {
        Some(self.compile_vmf_path().ok()?.with_extension("lin"))
    }

    /// Shows a leak line read from VBSP's points, works out where it leaks and, when
    /// `go` is set, takes the views to the hole.
    pub fn show_leak(&mut self, points: Vec<DVec3>, file: Option<PathBuf>, go: bool) {
        let Some(document) = &self.document else { return };
        let mut leak = Leak::new(points, &document.vmf);
        leak.changes = Some(document.history.changes());
        leak.older_than_map = match (&file, &document.path) {
            (Some(file), Some(map)) => modified(file) < modified(map),
            _ => false,
        };
        leak.step = leak.hole.as_ref().map_or(0, |hole| hole.segment);
        leak.file = file;
        self.message = leak.summary();
        self.clear_pointfile();
        self.pointfile = Some(leak);
        self.add_pointfile_to_scene();
        if go {
            self.go_to_leak();
        }
    }

    /// Hammer's Load Pointfile: reads a `.lin` file and shows its leak line.
    pub fn load_pointfile(&mut self, path: &Path) -> Result<(), String> {
        if self.document.is_none() {
            return Err("open the map the pointfile belongs to first".to_owned());
        }
        let points = read_pointfile(path).ok_or_else(|| format!("{} is not a pointfile", path.display()))?;
        self.show_leak(points, Some(path.to_owned()), true);
        Ok(())
    }

    /// Shows the leak line left beside a map that was just opened, when there is one
    /// that is not older than the map file. The views stay where they are.
    pub fn load_pointfile_beside_map(&mut self) {
        if !self.config.compile.load_pointfile {
            return;
        }
        let (Some(file), Some(map)) = (
            self.pointfile_path(),
            self.document.as_ref().and_then(|document| document.path.clone()),
        ) else {
            return;
        };
        if !file.is_file() || modified(&file) < modified(&map) {
            return;
        }
        if let Some(points) = read_pointfile(&file) {
            self.show_leak(points, Some(file), false);
            self.message = format!("The map leaked when it was last compiled. {}", self.message);
        }
    }

    /// Hammer's Unload Pointfile: hides the leak line.
    pub fn clear_pointfile(&mut self) {
        if self.pointfile.take().is_some() {
            self.scene
                .meshes
                .retain(|mesh| mesh.owner.is_some() || mesh.color != LEAK_MESH_COLOR);
            self.scene.geometry_generation = next_generation();
        }
    }

    /// Adds the leak line to a freshly built scene. It belongs to nothing, so it cannot
    /// be picked or selected.
    pub fn add_pointfile_to_scene(&mut self) {
        let Some(leak) = &self.pointfile else { return };
        let edges: Vec<[DVec3; 2]> = leak.points.windows(2).map(|pair| [pair[0], pair[1]]).collect();
        let mut bounds = Bounds::EMPTY;
        for point in &leak.points {
            bounds.add_point(*point);
        }
        self.scene.meshes.push(WireMesh {
            color: LEAK_MESH_COLOR,
            edges,
            faces: Vec::new(),
            bounds,
            geometry_bounds: bounds,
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
        });
        self.scene.geometry_generation = next_generation();
    }

    /// Whether the leak line shown may no longer match the map.
    pub fn leak_stale(&self) -> bool {
        let changes = self.document.as_ref().map_or(0, |document| document.history.changes());
        self.pointfile.as_ref().is_some_and(|leak| leak.stale(changes))
    }

    /// Hammer's Go to Leak: points the camera at the hole the leak gets out through,
    /// from inside the map, and frames it in the 2D views. Without a hole it goes to the
    /// start of the line.
    pub fn go_to_leak(&mut self) {
        let Some(leak) = &self.pointfile else { return };
        let Some(hole) = &leak.hole else {
            self.go_to_leak_point(0);
            return;
        };
        let (point, direction, segment) = (hole.point, leak.direction_at(hole.segment), hole.segment);
        self.camera.set_view(point - direction * CAMERA_BACK, point);
        self.frame_2d_on(point, HOLE_FRAME);
        if let Some(leak) = &mut self.pointfile {
            leak.step = segment;
        }
    }

    /// Moves the walk along the leak line by `by` points, out towards the void when
    /// positive, back towards the entity when negative.
    pub fn step_leak(&mut self, by: isize) {
        let Some(leak) = &self.pointfile else { return };
        let last = leak.points.len() as isize - 1;
        let index = (leak.step as isize + by).clamp(0, last) as usize;
        self.go_to_leak_point(index);
    }

    /// Puts the camera just behind a point of the leak line, looking along it towards the
    /// void, and centres the 2D views on the point.
    pub fn go_to_leak_point(&mut self, index: usize) {
        let Some(leak) = &mut self.pointfile else { return };
        let index = index.min(leak.points.len() - 1);
        leak.step = index;
        let (point, direction) = (leak.points[index], leak.direction_at(index));
        let count = leak.points.len();
        self.camera.set_view(point - direction * CAMERA_BACK, point);
        self.center_2d_on(point);
        self.message = format!("Leak line point {} of {count}", index + 1);
    }

    /// Selects the entity the leak starts from and centres the views on it.
    pub fn select_leak_source(&mut self) {
        let Some(entity) = self
            .pointfile
            .as_ref()
            .and_then(|leak| leak.source.as_ref())
            .map(|source| source.entity)
        else {
            return;
        };
        self.select([Owner::Entity(entity)], SelectMode::Replace);
        self.center_2d_on_selection();
        self.center_3d_on_selection();
    }

    /// Selects the sealing world brushes around the hole, where the gap to close is.
    pub fn select_hole_brushes(&mut self) {
        let Some(around) = self
            .pointfile
            .as_ref()
            .and_then(|leak| leak.hole.as_ref())
            .map(|hole| hole.around.clone())
        else {
            return;
        };
        let count = around.len();
        self.select(around.into_iter().map(Owner::Solid), SelectMode::Replace);
        self.message = format!("Selected {count} brushes around the hole");
    }

    /// Centres and zooms every 2D view on a box of `reach` units around a point.
    fn frame_2d_on(&mut self, point: DVec3, reach: f64) {
        let mut bounds = Bounds::EMPTY;
        bounds.add_point(point - DVec3::splat(reach));
        bounds.add_point(point + DVec3::splat(reach));
        for index in 0..self.views.len() {
            let rect = self.view_rect(index);
            self.views[index].fit(&bounds, rect);
        }
    }
}

/// When a file was last written, or the start of time when that cannot be read.
fn modified(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}
