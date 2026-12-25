//! Where the Entity tool puts a new entity in a 3D view, and what it shows there before
//! the click.
//!
//! One entity is built for both: the chosen class with its defaults and the tool's keys.
//! It is set down where the ray from the cursor lands the way a paste is, so its box rests
//! on the surface while its origin keeps to the grid along it, and a prop stands on a
//! floor by its model instead of sinking in to its origin. The ghost is that entity as
//! the views would draw it, and the click creates it at the ghost's origin, so what is
//! shown is what is made.

use glam::DVec3;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::instance::is_instance;
use mallet_vmf::Entity;

use super::clipboard::{main_axis, paste_shift, resting_normal, PasteAt, SQUARE_FACE};
use super::Editor;
use crate::scene::{entity_model_key, EntityGhost, Landing};

/// What a seated origin is rounded to, a part of a unit, which takes out the error of the
/// ray that found the surface and keeps the saved number short.
const ORIGIN_STEPS: f64 = 1024.0;

impl Editor {
    /// The entity a click with the Entity tool makes, at `origin` and without an id.
    fn tool_entity(&self, origin: DVec3) -> Entity {
        self.point_entity(None, &self.entity_class, origin, &self.entity_tool_keys())
    }

    /// The key of the model the Entity tool's entity shows, if it shows one.
    fn tool_model_key(&self) -> Option<String> {
        let entity = self.tool_entity(DVec3::ZERO);
        let class = self
            .game_data
            .as_deref()
            .and_then(|data| data.class(entity.classname()));
        entity_model_key(&entity, class)
    }

    /// Starts loading the model of the Entity tool's entity on a background thread, unless
    /// it is loaded or on its way already. Until it arrives the ghost shows the class's box.
    fn start_tool_model(&mut self) {
        let (Some(key), Some(materials)) = (self.tool_model_key(), &self.materials) else {
            return;
        };
        if !self.models.contains_key(&key) && !self.models.is_loading(&key) {
            self.model_loads.start(vec![key], &materials.loader(), &mut self.models);
        }
    }

    /// Loads the model of the Entity tool's entity and waits for it, so the entity a click
    /// makes is set down by its model's real box.
    fn finish_tool_model(&mut self) {
        self.start_tool_model();
        if let Some(key) = self.tool_model_key() {
            self.finish_models(vec![key]);
        }
    }

    /// The Entity tool's entity set down where a ray from the 3D view in `slot` landed, as
    /// the views would draw it. Its origin keeps to the grid along the surface and its box
    /// rests on the surface; an instance, a decal and an overlay rest on it by their
    /// origin, the point they are placed by. `None` when no class is chosen.
    ///
    /// On a slope or on sculpted ground the surface is not where the ray landed once the
    /// origin has moved onto the grid, so it is looked for again straight under the
    /// origin, and the box rests there instead of on the next grid line above.
    fn seated_tool_entity(&self, slot: usize, landing: &Landing) -> Option<EntityGhost> {
        let game_data = self.game_data.as_deref();
        let unplaced = self.tool_entity(DVec3::ZERO);
        let point = Bounds {
            min: DVec3::ZERO,
            max: DVec3::ZERO,
        };
        let seat = if is_instance(&unplaced) || EntityGhost::rests_on_origin(&unplaced) {
            point
        } else {
            EntityGhost::of(&unplaced, game_data, &self.models)?.bounds
        };
        let normal = resting_normal(landing);
        let at = PasteAt::Surface {
            point: landing.point,
            normal,
        };
        let mut shift = paste_shift(at, &point, &seat, self.snap_step());
        let out = main_axis(normal);
        if normal[out].abs() <= SQUARE_FACE {
            let up = DVec3::AXES[out] * normal[out].signum();
            let touching = if normal[out] > 0.0 {
                seat.min[out]
            } else {
                seat.max[out]
            };
            let mut over = shift;
            over[out] = landing.point[out];
            let from = over + up * (2.0 * self.grid.max(1.0) + 1.0);
            if let Some(under) = self.landing_in(slot, from, -up, |_| true) {
                shift[out] = under.point[out] - touching;
            }
        }
        let origin = (shift * ORIGIN_STEPS).round() / ORIGIN_STEPS + DVec3::ZERO;
        EntityGhost::of(&self.tool_entity(origin), game_data, &self.models)
    }

    /// What a click with the Entity tool along a ray from the 3D view in `slot` would
    /// make, where it would stand: on whatever that view shows there, as
    /// [`Editor::landing_in`] finds it. Its model starts loading if it has to. `None` when
    /// the ray lands on nothing.
    pub fn entity_tool_ghost(&mut self, slot: usize, origin: DVec3, direction: DVec3) -> Option<EntityGhost> {
        let landing = self.landing_in(slot, origin, direction, |_| true)?;
        self.start_tool_model();
        self.seated_tool_entity(slot, &landing)
    }

    /// A click along a ray from the 3D view in `slot` with the Entity tool: makes an
    /// entity of the chosen class where [`Editor::entity_tool_ghost`] shows it.
    pub fn entity_tool_click(&mut self, slot: usize, origin: DVec3, direction: DVec3) {
        let Some(landing) = self.landing_in(slot, origin, direction, |_| true) else {
            self.message = "Click on a surface to place the entity".to_owned();
            return;
        };
        self.finish_tool_model();
        let Some(ghost) = self.seated_tool_entity(slot, &landing) else {
            self.message = "Choose an entity class first".to_owned();
            return;
        };
        let classname = self.entity_class.clone();
        let keys = self.entity_tool_keys();
        if let Err(error) = self.create_entity(&classname, ghost.origin, &keys) {
            self.message = error;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::Tool;
    use mallet_vmf::format_vec3;

    /// An editor with a floor from -256 to 256 whose top is at 16, with the Entity tool.
    fn editor_with_floor() -> Editor {
        let mut editor = Editor::default();
        editor.new_map();
        editor
            .create_block(DVec3::new(-256.0, -256.0, 0.0), DVec3::new(256.0, 256.0, 16.0))
            .unwrap();
        editor.clear_selection();
        editor.set_tool(Tool::Entity);
        editor
    }

    fn down_at(x: f64, y: f64) -> (DVec3, DVec3) {
        (DVec3::new(x, y, 512.0), DVec3::NEG_Z)
    }

    #[test]
    fn the_click_makes_the_entity_where_the_ghost_stood() {
        let mut editor = editor_with_floor();
        editor.entity_class = "light".to_owned();
        let (origin, direction) = down_at(37.0, -70.0);
        let ghost = editor.entity_tool_ghost(0, origin, direction).unwrap();
        editor.entity_tool_click(0, origin, direction);
        let vmf = &editor.document.as_ref().unwrap().vmf;
        let made = vmf.entities().find(|entity| entity.classname() == "light").unwrap();
        assert_eq!(made.get("origin"), Some(format_vec3(ghost.origin).as_str()));
    }

    #[test]
    fn a_box_rests_on_the_floor_with_its_origin_on_the_grid() {
        let mut editor = editor_with_floor();
        editor.entity_class = "light".to_owned();
        editor.grid = 16.0;
        let (origin, direction) = down_at(37.0, -70.0);
        let ghost = editor.entity_tool_ghost(0, origin, direction).unwrap();
        assert_eq!((ghost.origin.x, ghost.origin.y), (32.0, -64.0));
        assert_eq!(ghost.bounds.min.z, 16.0);
    }

    #[test]
    fn on_a_slope_the_box_rests_on_the_surface_under_the_origin() {
        let mut editor = editor_with_floor();
        editor
            .create_primitive(
                mallet_vmf::primitive::Shape::Wedge,
                DVec3::new(-128.0, -128.0, 16.0),
                DVec3::new(128.0, 128.0, 144.0),
            )
            .unwrap();
        editor.clear_selection();
        editor.entity_class = "light".to_owned();
        editor.grid = 16.0;
        let (origin, direction) = down_at(5.0, 21.0);
        let ghost = editor.entity_tool_ghost(0, origin, direction).unwrap();
        assert_eq!((ghost.origin.x, ghost.origin.y), (0.0, 16.0));
        let above = DVec3::new(ghost.origin.x, ghost.origin.y, 512.0);
        let under = editor.landing_in(0, above, DVec3::NEG_Z, |_| true).unwrap();
        assert!(under.point.z > 16.5, "the ray should land on the slope, not the floor");
        assert!((ghost.bounds.min.z - under.point.z).abs() < 0.01);
    }

    #[test]
    fn nothing_under_the_ray_gives_no_ghost() {
        let mut editor = editor_with_floor();
        assert!(editor
            .entity_tool_ghost(0, DVec3::new(4096.0, 0.0, 512.0), DVec3::NEG_Z)
            .is_none());
    }
}
