//! Brings the `.vtx` files of the Alien Swarm engine branch into the layout older
//! engines write, which is the one the model parser reads.
//!
//! Alien Swarm, Left 4 Dead 2, Portal 2 and the games built on them end each strip group
//! header and each strip header with two more numbers, a topology index count and
//! offset. The headers sit in arrays, so a reader that expects the shorter ones finds
//! every header after the first of an array in the wrong place. Nothing in the file says
//! which layout it has: it is the one under which every strip group's strips account for
//! exactly its indices.

/// Sizes of the records that are the same in both layouts.
const FILE_HEADER: usize = 36;
const BODY_PART: usize = 8;
const MODEL: usize = 8;
const LOD: usize = 12;
const MESH: usize = 9;
const VERTEX: usize = 9;
const INDEX: usize = 2;

/// The sizes of a strip group header and a strip header in one layout.
#[derive(Clone, Copy)]
struct Layout {
    group: usize,
    strip: usize,
}

const CLASSIC: Layout = Layout { group: 25, strip: 27 };
const EXTENDED: Layout = Layout { group: 33, strip: 35 };

/// The file in the classic layout: as it is when it already reads well that way or fits
/// neither layout, and with its strip group and strip headers shortened when only the
/// extended layout fits.
pub fn classic(mut data: Vec<u8>) -> Vec<u8> {
    let Some(meshes) = mesh_headers(&data) else {
        return data;
    };
    if fits(&data, &meshes, CLASSIC) || !fits(&data, &meshes, EXTENDED) {
        return data;
    }
    for mesh in meshes {
        shorten_mesh(&mut data, mesh);
    }
    data
}

fn int(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    usize::try_from(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])).ok()
}

/// The start of each of the `count` records of `size` bytes that an array at `at` holds,
/// when the whole array lies inside the file.
fn records(data: &[u8], at: usize, count: usize, size: usize) -> Option<impl Iterator<Item = usize>> {
    let end = at.checked_add(count.checked_mul(size)?)?;
    (end <= data.len()).then(|| (0..count).map(move |index| at + index * size))
}

/// The children of a record that starts with a count and an offset from its own start.
fn children(data: &[u8], record: usize, size: usize) -> Option<impl Iterator<Item = usize>> {
    records(data, record + int(data, record + 4)?, int(data, record)?, size)
}

/// Where every mesh header of the file starts. Everything above the strip groups is laid
/// out the same way in both layouts.
fn mesh_headers(data: &[u8]) -> Option<Vec<usize>> {
    if data.len() < FILE_HEADER {
        return None;
    }
    let mut meshes = Vec::new();
    for part in records(data, int(data, 32)?, int(data, 28)?, BODY_PART)? {
        for model in children(data, part, MODEL)? {
            for lod in children(data, model, LOD)? {
                meshes.extend(children(data, lod, MESH)?);
            }
        }
    }
    Some(meshes)
}

/// Whether every strip group of the file reads soundly in a layout: its vertices,
/// indices and strips lie inside the file, and its strips follow one another through
/// exactly its indices.
fn fits(data: &[u8], meshes: &[usize], layout: Layout) -> bool {
    let group_fits = |group: usize| -> Option<bool> {
        let vertices = int(data, group)?;
        let indices = int(data, group + 8)?;
        let _vertex_data = records(data, group + int(data, group + 4)?, vertices, VERTEX)?;
        let _index_data = records(data, group + int(data, group + 12)?, indices, INDEX)?;
        let strips = records(data, group + int(data, group + 20)?, int(data, group + 16)?, layout.strip)?;
        let mut next_index = 0;
        for strip in strips {
            let within = int(data, strip + 12)?.checked_add(int(data, strip + 8)?)? <= vertices;
            if int(data, strip + 4)? != next_index || !within {
                return Some(false);
            }
            next_index += int(data, strip)?;
        }
        Some(next_index == indices)
    };
    meshes.iter().all(|mesh| {
        children(data, *mesh, layout.group)
            .is_some_and(|mut groups| groups.all(|group| group_fits(group) == Some(true)))
    })
}

fn put(data: &mut [u8], at: usize, value: usize) {
    data[at..at + 4].copy_from_slice(&(value as i32).to_le_bytes());
}

/// Rewrites the strip groups of one mesh, and their strips, as classic headers packed at
/// the start of the arrays they are in. A header moves towards the start of the file, so
/// the offsets it holds, which count from its own start, grow by as much. The file was
/// found to fit the extended layout first, so every read here is inside it.
fn shorten_mesh(data: &mut [u8], mesh: usize) {
    let groups = mesh + int(data, mesh + 4).unwrap_or(0);
    for index in 0..int(data, mesh).unwrap_or(0) {
        let from = groups + index * EXTENDED.group;
        let to = groups + index * CLASSIC.group;
        let field = |data: &[u8], at: usize| int(data, from + at).unwrap_or(0);
        let strips = from + field(data, 20);
        let strip_count = field(data, 16);
        for strip in 0..strip_count {
            let from = strips + strip * EXTENDED.strip;
            let to = strips + strip * CLASSIC.strip;
            let changes = from + int(data, from + 23).unwrap_or(0);
            data.copy_within(from..from + CLASSIC.strip, to);
            put(data, to + 23, changes - to);
        }
        let vertices = from + field(data, 4);
        let indices = from + field(data, 12);
        data.copy_within(from..from + CLASSIC.group, to);
        put(data, to + 4, vertices - to);
        put(data, to + 12, indices - to);
        put(data, to + 20, strips - to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(data: &mut Vec<u8>, values: &[i32]) {
        for value in values {
            data.extend_from_slice(&value.to_le_bytes());
        }
    }

    /// A file with one mesh of two strip groups, the first with two strips and the second
    /// with one, in a layout. Each group has three vertices.
    fn file(layout: Layout) -> Vec<u8> {
        let mut data = Vec::new();
        push(&mut data, &[7, 24, 0, 1, 0, 1, 0, 1, FILE_HEADER as i32]);
        push(&mut data, &[1, BODY_PART as i32]);
        push(&mut data, &[1, MODEL as i32]);
        push(&mut data, &[1, LOD as i32, 0]);
        let mesh = data.len();
        push(&mut data, &[2, MESH as i32]);
        data.push(0);
        let groups = data.len();
        let strip_counts = [2, 1];
        let index_counts: [&[i32]; 2] = [&[3, 3], &[3]];
        let strips_at = groups + 2 * layout.group;
        let strips_total: usize = 3 * layout.strip;
        let payload = strips_at + strips_total;
        let group_payload = 3 * VERTEX + 6 * INDEX;
        let mut strip_cursor = strips_at;
        for group in 0..2 {
            let here = groups + group * layout.group;
            let vertices = payload + group * group_payload;
            let indices = vertices + 3 * VERTEX;
            let index_total: i32 = index_counts[group].iter().sum();
            push(
                &mut data,
                &[
                    3,
                    (vertices - here) as i32,
                    index_total,
                    (indices - here) as i32,
                    strip_counts[group],
                    (strip_cursor - here) as i32,
                ],
            );
            data.push(group as u8 + 1);
            data.resize(here + layout.group, 0);
            strip_cursor += strip_counts[group] as usize * layout.strip;
        }
        for counts in index_counts {
            let mut first = 0;
            for count in counts {
                let here = data.len();
                push(&mut data, &[*count, first, 3, 0]);
                data.extend_from_slice(&[0, 0, 5]);
                push(&mut data, &[0, 0]);
                data.resize(here + layout.strip, 0);
                first += count;
            }
        }
        for group in 0..2_u8 {
            data.extend(std::iter::repeat_n(group + 10, 3 * VERTEX));
            data.extend(std::iter::repeat_n(group + 20, 6 * INDEX));
        }
        assert_eq!(mesh_headers(&data), Some(vec![mesh]));
        data
    }

    /// What a classic reader finds: per strip group its flags, first vertex byte, first
    /// index byte and each strip's index count, first index and flags.
    fn read_classic(data: &[u8]) -> Vec<(u8, u8, u8, Vec<(usize, usize, u8)>)> {
        let mesh = mesh_headers(data).unwrap()[0];
        children(data, mesh, CLASSIC.group)
            .unwrap()
            .map(|group| {
                let field = |at: usize| int(data, group + at).unwrap();
                let strips = records(data, group + field(20), field(16), CLASSIC.strip)
                    .unwrap()
                    .map(|strip| (int(data, strip).unwrap(), int(data, strip + 4).unwrap(), data[strip + 18]))
                    .collect();
                (data[group + 24], data[group + field(4)], data[group + field(12)], strips)
            })
            .collect()
    }

    #[test]
    fn a_classic_file_is_left_as_it_is() {
        let data = file(CLASSIC);
        assert_eq!(classic(data.clone()), data);
    }

    #[test]
    fn an_extended_file_reads_like_the_classic_one_afterwards() {
        let extended = file(EXTENDED);
        assert!(!fits(&extended, &mesh_headers(&extended).unwrap(), CLASSIC));
        let converted = classic(extended);
        let expected = vec![(1, 10, 20, vec![(3, 0, 5), (3, 3, 5)]), (2, 11, 21, vec![(3, 0, 5)])];
        assert_eq!(read_classic(&converted), expected);
        assert_eq!(read_classic(&file(CLASSIC)), expected);
    }

    #[test]
    fn a_file_that_fits_neither_layout_is_left_as_it_is() {
        let mut data = file(EXTENDED);
        data.truncate(data.len() - 40);
        assert_eq!(classic(data.clone()), data);
        assert_eq!(classic(vec![1, 2, 3]), vec![1, 2, 3]);
    }
}
