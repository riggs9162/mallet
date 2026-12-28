//! The normals of displacements along the edges they share. The compilers even them out
//! between neighbours, so that light runs on from one displacement to the next, as
//! `SmoothNeighboringDispSurfNormals` in the Source SDK's `disp_vrad.cpp` does. Materials
//! with `$seamless_scale` lay their textures on by these normals and would break along
//! every edge without them.

use std::collections::HashMap;

use glam::DVec3;

use super::Surface;

/// How many steps a unit is divided into to find the vertices at one place.
const STEPS_PER_UNIT: f64 = 8.0;

/// The vertices of different surfaces at one place of the flat faces, each as the surface's
/// index and its own.
pub type Meeting = Vec<(usize, usize)>;

/// Where the edges of `surfaces` meet: at corners, along whole edges, and along the halves
/// of a longer edge. It follows from corners and powers alone.
pub fn meeting_vertices(surfaces: &[&Surface]) -> Vec<Meeting> {
    let mut places: HashMap<[i64; 3], Meeting> = HashMap::new();
    for (index, surface) in surfaces.iter().enumerate() {
        for edge in 0..4 {
            for vertex in surface.edge_vertices(edge).into_iter().skip(1) {
                let place = (surface.flat[vertex] * STEPS_PER_UNIT).round().as_i64vec3().to_array();
                places.entry(place).or_default().push((index, vertex));
            }
        }
    }
    let mut meetings: Vec<Meeting> = places
        .into_values()
        .filter(|meeting| meeting.iter().any(|(surface, _)| *surface != meeting[0].0))
        .collect();
    meetings.sort_unstable();
    meetings
}

/// The normals the surfaces share where they meet, sorted by vertex, for each surface that
/// one of the `meetings` it takes part in has to be worked out again for: those not joined
/// since they last changed, and their neighbours. With `all`, for every surface.
pub fn joined_normals(surfaces: &[&Surface], meetings: &[Meeting], all: bool) -> Vec<(usize, Vec<(usize, DVec3)>)> {
    let changed: Vec<bool> = surfaces.iter().map(|surface| all || surface.joined.is_none()).collect();
    if !changed.contains(&true) {
        return Vec::new();
    }
    let mut wanted = changed.clone();
    for meeting in meetings {
        if meeting.iter().any(|(surface, _)| changed[*surface]) {
            meeting.iter().for_each(|(surface, _)| wanted[*surface] = true);
        }
    }
    let mut normals: Vec<Vec<(usize, DVec3)>> = vec![Vec::new(); surfaces.len()];
    for meeting in meetings {
        if !meeting.iter().any(|(surface, _)| wanted[*surface]) {
            continue;
        }
        let sum: DVec3 = meeting.iter().map(|&(surface, vertex)| surfaces[surface].normals[vertex]).sum();
        for &(surface, vertex) in meeting.iter().filter(|(surface, _)| wanted[*surface]) {
            normals[surface].push((vertex, sum.normalize_or(surfaces[surface].normals[vertex])));
        }
    }
    normals
        .into_iter()
        .enumerate()
        .filter(|(surface, _)| wanted[*surface])
        .map(|(surface, mut normals)| {
            normals.sort_unstable_by_key(|(vertex, _)| *vertex);
            (surface, normals)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::Displacement;
    use super::*;

    /// A surface over the face with these corners.
    fn surface(polygon: [[f64; 3]; 4], power: u32) -> Surface {
        let polygon = polygon.map(DVec3::from_array);
        let normal = (polygon[2] - polygon[0]).cross(polygon[1] - polygon[0]).normalize();
        let displacement = Displacement::create(&polygon, normal, power).unwrap();
        Surface::new(&displacement, &polygon, normal).unwrap()
    }

    fn floor(power: u32) -> Surface {
        let floor = surface([[0.0, 0.0, 0.0], [0.0, 64.0, 0.0], [64.0, 64.0, 0.0], [64.0, 0.0, 0.0]], power);
        assert_eq!(floor.normal, DVec3::Z);
        floor
    }

    /// A wall that stands on the edge of the floor at x 64, from `from` to `to` along it.
    fn wall(from: f64, to: f64, power: u32) -> Surface {
        let wall = surface([[64.0, from, 0.0], [64.0, to, 0.0], [64.0, to, 64.0], [64.0, from, 64.0]], power);
        assert_eq!(wall.normal, DVec3::NEG_X);
        wall
    }

    fn join(surfaces: &mut [Surface], all: bool) -> Vec<usize> {
        let joined = {
            let surfaces: Vec<&Surface> = surfaces.iter().collect();
            joined_normals(&surfaces, &meeting_vertices(&surfaces), all)
        };
        joined
            .into_iter()
            .map(|(at, normals)| {
                surfaces[at].join_normals(normals);
                at
            })
            .collect()
    }

    #[test]
    fn a_floor_and_a_wall_share_the_normals_of_their_edge_alone() {
        let mut surfaces = [floor(3), wall(0.0, 64.0, 3)];
        assert_eq!(join(&mut surfaces, false), [0, 1]);
        let between = (DVec3::Z - DVec3::X).normalize();
        for surface in &surfaces {
            for (vertex, place) in surface.flat.iter().enumerate() {
                let on_edge = place.x == 64.0 && place.z == 0.0;
                let wanted = if on_edge { between } else { surface.normal };
                assert!(surface.joined_normal(vertex).abs_diff_eq(wanted, 1e-9), "{place}");
                assert_eq!(surface.normals[vertex], surface.normal, "its own normals stay");
            }
        }
    }

    #[test]
    fn two_short_edges_join_the_halves_of_a_long_one() {
        let mut surfaces = [floor(3), wall(0.0, 32.0, 2), wall(32.0, 64.0, 2)];
        join(&mut surfaces, false);
        let normal_at = |surface: &Surface, y: f64| {
            let vertex = surface.flat.iter().position(|place| *place == DVec3::new(64.0, y, 0.0)).unwrap();
            surface.joined_normal(vertex)
        };
        for y in [0.0, 8.0, 32.0, 56.0, 64.0] {
            let half = if y <= 32.0 { 1 } else { 2 };
            assert!(normal_at(&surfaces[0], y).abs_diff_eq(normal_at(&surfaces[half], y), 1e-9), "{y}");
        }
        assert_eq!(normal_at(&surfaces[1], 32.0), normal_at(&surfaces[2], 32.0));
    }

    #[test]
    fn only_what_changed_and_its_neighbours_are_worked_out_again() {
        let mut surfaces = [floor(2), wall(0.0, 64.0, 2), wall(256.0, 320.0, 2)];
        assert_eq!(join(&mut surfaces, false), [0, 1, 2]);
        assert!(join(&mut surfaces, false).is_empty());
        surfaces[1] = wall(0.0, 64.0, 2);
        assert_eq!(join(&mut surfaces, false), [0, 1]);
        assert_eq!(join(&mut surfaces, true), [0, 1, 2]);
    }
}
