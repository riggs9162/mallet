//! Hammer's Map > Load Portal File: drawing the portals VBSP cut the map's open space
//! into, so dense clusters show where vis needs help from `func_detail` or hints.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use eframe::egui::Color32;
use glam::DVec3;
use mallet_vmf::geometry::Bounds;

use super::Editor;
use crate::portals::PortalFile;
use crate::scene::{next_generation, WireMesh};

/// The colour of portal outlines in the views.
const PORTAL_MESH_COLOR: Color32 = Color32::from_rgb(90, 210, 255);

/// Edge coordinates are rounded to this many steps per unit to find edges two portals share.
const EDGE_STEPS: f64 = 8.0;

/// A portal file shown in the views.
pub struct LoadedPortals {
    pub file: PortalFile,
    pub path: PathBuf,
    /// The map's change count when the file was loaded, to tell when it may be stale.
    pub changes: u64,
}

impl Editor {
    /// The portal file VBSP writes for the open map: beside the VMF the compilers read.
    pub fn portal_file_path(&self) -> Option<PathBuf> {
        Some(self.compile_vmf_path().ok()?.with_extension("prt"))
    }

    /// Hammer's Load Portal File: reads a `.prt` file and outlines its portals.
    pub fn load_portal_file(&mut self, path: &Path) -> Result<(), String> {
        let Some(document) = &self.document else {
            return Err("open the map the portal file belongs to first".to_owned());
        };
        let changes = document.history.changes();
        let file = PortalFile::read(path).map_err(|error| format!("{} is not a portal file: {error}", path.display()))?;
        self.message = match file.busiest_areas(512.0, 1).first() {
            Some((center, count)) => format!(
                "Loaded {}; the most, {count}, are around {:.0} {:.0} {:.0}",
                file.summary(),
                center.x,
                center.y,
                center.z
            ),
            None => format!("Loaded {}", file.summary()),
        };
        self.clear_portal_file();
        self.portal_file = Some(LoadedPortals {
            file,
            path: path.to_owned(),
            changes,
        });
        self.add_portals_to_scene();
        Ok(())
    }

    /// Hammer's Unload Portal File: hides the portals.
    pub fn clear_portal_file(&mut self) {
        if self.portal_file.take().is_some() {
            self.scene
                .meshes
                .retain(|mesh| mesh.owner.is_some() || mesh.color != PORTAL_MESH_COLOR);
            self.scene.geometry_generation = next_generation();
        }
    }

    /// Whether the map has changed since the portals shown were loaded.
    pub fn portals_stale(&self) -> bool {
        let changes = self.document.as_ref().map_or(0, |document| document.history.changes());
        self.portal_file.as_ref().is_some_and(|portals| portals.changes != changes)
    }

    /// Adds the portal outlines to a freshly built scene, each edge once. They belong to
    /// nothing, so they cannot be picked or selected.
    pub fn add_portals_to_scene(&mut self) {
        let Some(portals) = &self.portal_file else { return };
        let key = |point: DVec3| (point * EDGE_STEPS).round().as_i64vec3().to_array();
        let mut seen = HashSet::new();
        let mut edges = Vec::new();
        let mut bounds = Bounds::EMPTY;
        for portal in &portals.file.portals {
            for (index, &start) in portal.points.iter().enumerate() {
                let end = portal.points[(index + 1) % portal.points.len()];
                bounds.add_point(start);
                let (a, b) = (key(start), key(end));
                if seen.insert(if a <= b { (a, b) } else { (b, a) }) {
                    edges.push([start, end]);
                }
            }
        }
        if edges.is_empty() {
            return;
        }
        self.scene.meshes.push(WireMesh {
            color: PORTAL_MESH_COLOR,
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
}
