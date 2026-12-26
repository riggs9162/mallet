//! Portal files: the `.prt` file VBSP writes beside a map that does not leak, read for
//! Hammer's Map > Load Portal File.
//!
//! VBSP cuts the map's open space into visleaves and writes every opening between two of
//! them as a portal: the polygon VVIS sees through. Many small portals around detailed
//! world brushes show where `func_detail` would make vis faster.
//!
//! The file is text. Its first line is `PRT1`, the next two the number of visleaves and
//! portals, and each line after that one portal: its number of points, the two visleaves
//! it joins, then each point as `(x y z)`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use glam::DVec3;

/// One opening between two visleaves.
#[derive(Clone, Debug, PartialEq)]
pub struct Portal {
    /// The visleaves the portal joins.
    pub leaves: [u32; 2],
    /// The corners of the portal's polygon, in order.
    pub points: Vec<DVec3>,
}

/// What a portal file holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortalFile {
    /// How many visleaves the map's open space is cut into, as the file says.
    pub leaves: usize,
    pub portals: Vec<Portal>,
}

impl PortalFile {
    /// Reads the portal file at `path`.
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|error| mallet_content::plain_io_error(&error))?;
        Self::parse(&text)
    }

    /// Reads a portal file's text. Lines that are not portals are skipped.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        if !lines.next().is_some_and(|line| line.starts_with("PRT1")) {
            return Err("it is not a portal file; choose the .prt file that VBSP writes beside the map".to_owned());
        }
        let mut count = || lines.next().and_then(|line| line.parse::<usize>().ok());
        let leaves = count().ok_or("the number of visleaves is missing")?;
        let expected = count().ok_or("the number of portals is missing")?;
        let portals: Vec<Portal> = lines.filter_map(parse_portal).collect();
        if portals.is_empty() && expected > 0 {
            return Err("it lists no portals".to_owned());
        }
        Ok(Self { leaves, portals })
    }

    /// A line saying how many portals and visleaves the file has.
    pub fn summary(&self) -> String {
        format!(
            "{} portals between {} visleaves",
            self.portals.len(),
            self.leaves
        )
    }

    /// The `count` cubes of side `size`, on a grid of that size, that hold the most
    /// portal centres, busiest first, as each cube's centre and its number of portals.
    /// Many portals in one place mean many small visleaves there, which is where
    /// `func_detail` most helps vis.
    pub fn busiest_areas(&self, size: f64, count: usize) -> Vec<(DVec3, usize)> {
        let mut cells: HashMap<[i64; 3], usize> = HashMap::new();
        for portal in &self.portals {
            let center = portal.points.iter().sum::<DVec3>() / portal.points.len() as f64;
            *cells.entry((center / size).floor().as_i64vec3().to_array()).or_default() += 1;
        }
        let mut cells: Vec<([i64; 3], usize)> = cells.into_iter().collect();
        cells.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        cells
            .into_iter()
            .take(count)
            .map(|(cell, portals)| ((glam::I64Vec3::from_array(cell).as_dvec3() + 0.5) * size, portals))
            .collect()
    }
}

/// One portal line: `points leaf leaf (x y z) (x y z) ...`.
fn parse_portal(line: &str) -> Option<Portal> {
    let cleaned = line.replace(['(', ')'], " ");
    let mut numbers = cleaned.split_whitespace();
    let count = numbers.next()?.parse::<usize>().ok()?;
    let leaves = [numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?];
    let values: Vec<f64> = numbers.map(str::parse).collect::<Result<_, _>>().ok()?;
    if count < 3 || values.len() != count * 3 || values.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let points = values.chunks_exact(3).map(|xyz| DVec3::new(xyz[0], xyz[1], xyz[2])).collect();
    Some(Portal { leaves, points })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_portals_and_skips_what_is_not_one() {
        let text = "PRT1\n3\n2\n4 0 1 (0 0 0 ) (0 64 0 ) (0 64 64 ) (0 0 64 ) \n\
                    3 1 2 (64 0 0) (64 64 0) (64 0 64)\nnot a portal\n";
        let file = PortalFile::parse(text).unwrap();
        assert_eq!(file.leaves, 3);
        assert_eq!(file.portals.len(), 2);
        assert_eq!(file.portals[0].leaves, [0, 1]);
        assert_eq!(file.portals[0].points[2], DVec3::new(0.0, 64.0, 64.0));
        assert!(PortalFile::parse("PRT2\n1\n0\n").is_err());
        let busiest = file.busiest_areas(512.0, 1);
        assert_eq!(busiest, [(DVec3::splat(256.0), 2)]);
    }
}
