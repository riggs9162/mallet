//! The keyvalues Hammer works out for a `func_breakable_surf` when it saves a map. The
//! game shatters the glass pane by pane across the rectangle these corners give; without
//! them the whole surface breaks at once.

use std::borrow::Cow;

use glam::DVec3;

use crate::geometry::{solid_faces, Face};
use crate::{format_vec3, Entity, TopLevel, Vmf};

/// The class of a brush whose one textured face is a pane of breakable glass.
pub const BREAKABLE_SURF_CLASS: &str = "func_breakable_surf";

/// The `error` value of a surface the game can shatter.
const NO_ERROR: &str = "0";
/// The `error` value when the brush does not have exactly one face that is not nodraw.
const MULTIPLE_TEXTURES: &str = "1";
/// The `error` value when the glass face does not have four corners.
const NOT_FOUR_CORNERS: &str = "2";

/// The map as it is saved: every `func_breakable_surf` has the `lowerleft`, `lowerright`,
/// `upperleft` and `upperright` corners of its glass face and the `error` Hammer writes.
/// Borrows the map when nothing needs to change.
pub fn with_breakable_corners(vmf: &Vmf) -> Cow<'_, Vmf> {
    let mut saved = Cow::Borrowed(vmf);
    for (at, item) in vmf.items.iter().enumerate() {
        let TopLevel::Entity(entity) = item else { continue };
        if !entity.classname().eq_ignore_ascii_case(BREAKABLE_SURF_CLASS) {
            continue;
        }
        let keys = surface_keys(entity);
        if keys.iter().all(|(key, value)| entity.get(key) == Some(value.as_str())) {
            continue;
        }
        if let TopLevel::Entity(entity) = &mut saved.to_mut().items[at] {
            for (key, value) in keys {
                entity.set(key, value);
            }
        }
    }
    saved
}

/// The keyvalues a `func_breakable_surf` is saved with: its four corners and no error,
/// or only the error that says why it has no usable glass face.
pub fn surface_keys(entity: &Entity) -> Vec<(&'static str, String)> {
    let glass: Vec<Face> = entity
        .solids()
        .flat_map(|solid| {
            let drawn: Vec<bool> = solid.sides().map(|side| !is_nodraw(&side.material)).collect();
            solid_faces(solid).into_iter().filter(move |face| drawn[face.side])
        })
        .collect();
    let [face] = glass.as_slice() else {
        return vec![("error", MULTIPLE_TEXTURES.to_owned())];
    };
    let Some([lower_left, lower_right, upper_right, upper_left]) = corners(face) else {
        return vec![("error", NOT_FOUR_CORNERS.to_owned())];
    };
    vec![
        ("lowerleft", format_vec3(lower_left)),
        ("lowerright", format_vec3(lower_right)),
        ("upperleft", format_vec3(upper_left)),
        ("upperright", format_vec3(upper_right)),
        ("error", NO_ERROR.to_owned()),
    ]
}

/// The corners of a four-sided face in Hammer's order: lower left, lower right, upper
/// right and upper left, going around the face so that lower left to lower right crossed
/// with lower left to upper left points into the brush.
fn corners(face: &Face) -> Option<[DVec3; 4]> {
    let [first, second, third, fourth] = *face.vertices.as_slice() else {
        return None;
    };
    let inward = (second - first).cross(fourth - first).dot(face.plane.normal) < 0.0;
    Some(if inward {
        [first, second, third, fourth]
    } else {
        [first, fourth, third, second]
    })
}

fn is_nodraw(material: &str) -> bool {
    material.to_ascii_lowercase().contains("nodraw")
}
