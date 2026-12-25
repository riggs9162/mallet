//! Setting objects down where a ray from a 3D view lands, for everything that follows the
//! mouse over surfaces: the Entity tool's ghost, the selection dragged by the gizmo's
//! centre and the rotation pivot.
//!
//! One rule seats them all, the one a paste follows: the box rests on the surface while
//! it keeps to the grid along it. What is placed by a single point, such as a point
//! entity's origin or the pivot, is looked up again straight under that point once it has
//! moved onto the grid, so it rests on a slope where it really stands.

use glam::DVec3;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::instance::is_instance;

use super::clipboard::{main_axis, paste_shift, resting_normal, PasteAt, SQUARE_FACE};
use super::{find_entity, Editor};
use crate::scene::{EntityGhost, Landing, Owner, WireMesh};

/// What a seated position is rounded to, a part of a unit, which takes out the error of
/// the ray that found the surface and keeps the saved number short.
pub(super) const SEAT_STEPS: f64 = 1024.0;

/// How far a box may be from a surface, in units, and still count as resting on it.
const TOUCHING: f64 = 0.5;

/// Rounds a coordinate to a [`SEAT_STEPS`] part of a unit.
fn rounded(value: f64) -> f64 {
    (value * SEAT_STEPS).round() / SEAT_STEPS + 0.0
}

/// What a selection dragged over surfaces is set down by, taken when the drag starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seat {
    /// The box that keeps to the grid along the surface and goes under the mouse by its
    /// middle. For point entities it is the one point moves snap them by.
    bounds: Bounds,
    /// The box that comes to rest on the surface.
    seat: Bounds,
}

impl Seat {
    /// Whether the selection is placed by a single point and not by a box.
    fn is_point(&self) -> bool {
        self.bounds.min == self.bounds.max
    }

    /// The point of the selection that goes where the mouse points on a surface facing
    /// `normal`: the middle of the side of its box that comes to rest there.
    pub fn foot(&self, normal: DVec3) -> DVec3 {
        let out = main_axis(normal);
        let mut foot = self.bounds.center();
        foot[out] = if normal[out] > 0.0 {
            self.seat.min[out]
        } else {
            self.seat.max[out]
        };
        foot
    }
}

impl Editor {
    /// How far objects have to move to stand where a ray from the 3D view in `slot`
    /// landed: `seat` rests on the surface while `bounds` keeps to the grid along it, as
    /// a paste does. Only what `wanted` lets count is stood on.
    ///
    /// When `bounds` is a single point and the surface is a slope or sculpted ground, the
    /// surface is not where the ray landed once the point has moved onto the grid, so it
    /// is looked for again straight under the point, and `seat` rests there instead of on
    /// the next grid line above.
    pub(super) fn seated_shift(
        &self,
        slot: usize,
        landing: &Landing,
        bounds: &Bounds,
        seat: &Bounds,
        wanted: impl Fn(&WireMesh) -> bool,
    ) -> DVec3 {
        let normal = resting_normal(landing);
        let at = PasteAt::Surface {
            point: landing.point,
            normal,
        };
        let mut shift = paste_shift(at, bounds, seat, self.snap_step());
        let out = main_axis(normal);
        if bounds.min != bounds.max || normal[out].abs() > SQUARE_FACE {
            return shift;
        }
        let up = DVec3::AXES[out] * normal[out].signum();
        let touching = if normal[out] > 0.0 {
            seat.min[out]
        } else {
            seat.max[out]
        };
        let mut over = bounds.min + shift;
        over[out] = landing.point[out];
        let from = over + up * (2.0 * self.grid.max(1.0) + 1.0);
        if let Some(under) = self.landing_in(slot, from, -up, wanted) {
            shift[out] = under.point[out] - touching;
        }
        shift
    }

    /// What the selection is set down by when it is dragged over surfaces. Point entities
    /// go by the origin that moves snap them by, and rest on their boxes; an instance, a
    /// decal or an overlay alone rests on its origin, the point it is placed by; anything
    /// else goes and rests by the selection's box. `None` when nothing is selected.
    pub fn selection_seat(&self) -> Option<Seat> {
        let bounds = self.scene.selection_bounds();
        if bounds.is_empty() {
            return None;
        }
        let Some(origin) = self.scene.selection_origin() else {
            return Some(Seat { bounds, seat: bounds });
        };
        let point = Bounds {
            min: origin,
            max: origin,
        };
        let vmf = self.document.as_ref().map(|document| &document.vmf);
        let on_origin = self.selection.iter().all(|owner| match (owner, vmf) {
            (Owner::Entity(id), Some(vmf)) => {
                find_entity(vmf, *id).is_ok_and(|entity| is_instance(entity) || EntityGhost::rests_on_origin(entity))
            }
            _ => false,
        });
        Some(Seat {
            bounds: point,
            seat: if on_origin { point } else { bounds },
        })
    }

    /// How far the selection has moved from where a drag over surfaces started once it
    /// stands where a ray from the 3D view in `slot` lands, on whatever that view shows
    /// there that is not selected. `seat` is what [`Editor::selection_seat`] gave when the
    /// drag started. `None` when the ray lands on nothing.
    pub fn surface_move(&self, slot: usize, origin: DVec3, direction: DVec3, seat: &Seat) -> Option<DVec3> {
        let off_selection = |mesh: &WireMesh| !mesh.selected;
        let landing = self.landing_in(slot, origin, direction, off_selection)?;
        let mut shift = self.seated_shift(slot, &landing, &seat.bounds, &seat.seat, off_selection);
        let out = main_axis(resting_normal(&landing));
        if seat.is_point() {
            let placed = seat.bounds.min;
            shift = DVec3::from_array(std::array::from_fn(|axis| {
                rounded(placed[axis] + shift[axis]) - placed[axis]
            }));
        } else {
            let touching = if landing.normal[out] > 0.0 {
                seat.seat.min[out]
            } else {
                seat.seat.max[out]
            };
            shift[out] = rounded(touching + shift[out]) - touching;
        }
        Some(shift)
    }

    /// The side the selection rests on as it stands: the normal of a surface that its
    /// `seat` touches among what the 3D view in `slot` draws and is not selected, looking
    /// below it first, then above, then to its sides. `None` when it touches nothing.
    pub fn resting_side(&self, slot: usize, seat: &Seat) -> Option<DVec3> {
        let (center, half) = (seat.seat.center(), seat.seat.size() * 0.5);
        [DVec3::NEG_Z, DVec3::Z, DVec3::NEG_X, DVec3::X, DVec3::NEG_Y, DVec3::Y]
            .into_iter()
            .find(|toward| {
                let reach = half.dot(toward.abs());
                self.landing_in(slot, center, *toward, |mesh| !mesh.selected)
                    .is_some_and(|landing| ((landing.point - center).dot(*toward) - reach).abs() <= TOUCHING)
            })
            .map(|toward| -toward)
    }

    /// The normal of what a ray from the 3D view in `slot` lands on that is not selected,
    /// as objects set down there rest against it. `None` when the ray lands on nothing.
    pub fn surface_normal(&self, slot: usize, origin: DVec3, direction: DVec3) -> Option<DVec3> {
        self.landing_in(slot, origin, direction, |mesh| !mesh.selected)
            .map(|landing| resting_normal(&landing))
    }

    /// Where the rotation pivot goes when it is dragged along a ray from the 3D view in
    /// `slot`: onto whatever that view shows there, the selection included, so it can sit
    /// on the corner a door turns around. It keeps to the grid along the surface. `None`
    /// when the ray lands on nothing.
    pub fn pivot_on_surface(&self, slot: usize, origin: DVec3, direction: DVec3) -> Option<DVec3> {
        let landing = self.landing_in(slot, origin, direction, |_| true)?;
        let point = Bounds {
            min: DVec3::ZERO,
            max: DVec3::ZERO,
        };
        let shift = self.seated_shift(slot, &landing, &point, &point, |_| true);
        Some(DVec3::new(rounded(shift.x), rounded(shift.y), rounded(shift.z)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::SelectMode;

    /// An editor with a floor whose top is at 16 and a wall along its far side whose face
    /// is at y 192.
    fn editor_with_room() -> Editor {
        let mut editor = Editor::default();
        editor.new_map();
        editor
            .create_block(DVec3::new(-256.0, -256.0, 0.0), DVec3::new(256.0, 256.0, 16.0))
            .unwrap();
        editor
            .create_block(DVec3::new(-256.0, 192.0, 16.0), DVec3::new(256.0, 256.0, 256.0))
            .unwrap();
        editor.grid = 16.0;
        editor
    }

    fn block(editor: &mut Editor, min: DVec3, max: DVec3) -> u32 {
        editor.create_block(min, max).unwrap();
        let Some(Owner::Solid(id)) = editor.selection.iter().next().copied() else {
            panic!("the new block is selected");
        };
        id
    }

    #[test]
    fn a_dragged_brush_rests_on_the_floor_under_the_mouse() {
        let mut editor = editor_with_room();
        block(&mut editor, DVec3::new(0.0, 0.0, 100.0), DVec3::new(32.0, 32.0, 164.0));
        let seat = editor.selection_seat().unwrap();
        let shift = editor
            .surface_move(0, DVec3::new(-100.0, -90.0, 300.0), DVec3::NEG_Z, &seat)
            .unwrap();
        assert_eq!(shift, DVec3::new(-112.0, -112.0, -84.0));
    }

    #[test]
    fn a_dragged_brush_rests_against_a_wall() {
        let mut editor = editor_with_room();
        block(&mut editor, DVec3::new(0.0, 0.0, 16.0), DVec3::new(32.0, 32.0, 80.0));
        let seat = editor.selection_seat().unwrap();
        let shift = editor
            .surface_move(0, DVec3::new(64.0, 0.0, 128.0), DVec3::Y, &seat)
            .unwrap();
        assert_eq!(shift, DVec3::new(48.0, 160.0, 80.0));
    }

    #[test]
    fn a_dragged_brush_does_not_land_on_itself() {
        let mut editor = editor_with_room();
        block(&mut editor, DVec3::new(0.0, 0.0, 16.0), DVec3::new(32.0, 32.0, 80.0));
        let seat = editor.selection_seat().unwrap();
        let shift = editor
            .surface_move(0, DVec3::new(16.0, 16.0, 300.0), DVec3::NEG_Z, &seat)
            .unwrap();
        assert_eq!(shift, DVec3::ZERO);
    }

    #[test]
    fn a_dragged_point_entity_keeps_its_origin_on_the_grid() {
        let mut editor = editor_with_room();
        let id = editor
            .create_entity("info_target", DVec3::new(3.0, 5.0, 100.0), &[])
            .unwrap();
        editor.select([Owner::Entity(id)], SelectMode::Replace);
        let seat = editor.selection_seat().unwrap();
        let box_bottom = editor.scene.selection_bounds().min.z;
        let shift = editor
            .surface_move(0, DVec3::new(70.0, -40.0, 300.0), DVec3::NEG_Z, &seat)
            .unwrap();
        assert_eq!((3.0 + shift.x, 5.0 + shift.y), (64.0, -48.0));
        assert_eq!(box_bottom + shift.z, 16.0);
    }

    #[test]
    fn a_brush_on_the_floor_rests_on_its_underside() {
        let mut editor = editor_with_room();
        block(&mut editor, DVec3::new(0.0, 0.0, 16.0), DVec3::new(32.0, 32.0, 80.0));
        let seat = editor.selection_seat().unwrap();
        assert_eq!(editor.resting_side(0, &seat), Some(DVec3::Z));
        assert_eq!(seat.foot(DVec3::Z), DVec3::new(16.0, 16.0, 16.0));
        block(
            &mut editor,
            DVec3::new(0.0, 160.0, 100.0),
            DVec3::new(32.0, 192.0, 164.0),
        );
        let seat = editor.selection_seat().unwrap();
        assert_eq!(editor.resting_side(0, &seat), Some(DVec3::NEG_Y));
        block(&mut editor, DVec3::new(0.0, 0.0, 100.0), DVec3::new(32.0, 32.0, 164.0));
        let seat = editor.selection_seat().unwrap();
        assert_eq!(editor.resting_side(0, &seat), None);
    }

    #[test]
    fn nothing_under_the_mouse_gives_no_move() {
        let mut editor = editor_with_room();
        block(&mut editor, DVec3::new(0.0, 0.0, 16.0), DVec3::new(32.0, 32.0, 80.0));
        let seat = editor.selection_seat().unwrap();
        assert_eq!(
            editor.surface_move(0, DVec3::new(0.0, 0.0, 500.0), DVec3::Z, &seat),
            None
        );
    }

    #[test]
    fn the_pivot_lands_on_the_selection_and_on_the_grid() {
        let mut editor = editor_with_room();
        let id = block(&mut editor, DVec3::new(0.0, 0.0, 16.0), DVec3::new(32.0, 32.0, 80.0));
        editor.select([Owner::Solid(id)], SelectMode::Replace);
        let pivot = editor.pivot_on_surface(0, DVec3::new(30.0, 3.0, 300.0), DVec3::NEG_Z);
        assert_eq!(pivot, Some(DVec3::new(32.0, 0.0, 80.0)));
        let on_wall = editor.pivot_on_surface(0, DVec3::new(-100.0, 0.0, 100.0), DVec3::Y);
        assert_eq!(on_wall, Some(DVec3::new(-96.0, 192.0, 96.0)));
    }
}
