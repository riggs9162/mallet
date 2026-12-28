//! How much memory Mallet uses, how much the computer has left, and what of it is taken up
//! by things Mallet can count.

use std::time::{Duration, Instant};

use mallet_content::Model;

use crate::editor::Editor;
use crate::scene::{SceneFace, WireMesh};

/// How long what was read stands before the window reads it again.
const READ_EVERY: Duration = Duration::from_secs(1);

/// What the system says about this program's memory, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Process {
    /// What is in physical memory now, and the most that ever was.
    pub working_set: u64,
    pub peak_working_set: u64,
    /// What belongs to Mallet alone, in physical memory or not.
    pub private: u64,
}

/// What the system says about the computer's memory, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Computer {
    pub physical: u64,
    pub physical_free: u64,
    /// The most memory all programs together can be promised, page file included, and how
    /// much of that is left. A program that asks for more than is left fails.
    pub commit_limit: u64,
    pub commit_left: u64,
}

/// Something Mallet holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub what: &'static str,
    pub count: usize,
    /// Roughly how many bytes that takes, where it can be told.
    pub bytes: Option<usize>,
}

impl Held {
    fn counted(what: &'static str, count: usize) -> Self {
        Self {
            what,
            count,
            bytes: None,
        }
    }
}

/// Sizes that take a walk over the whole map or every model, with what they were worked
/// out from.
#[derive(Default)]
struct Walked<K> {
    from: Option<K>,
    count: usize,
    bytes: usize,
}

impl<K: PartialEq> Walked<K> {
    fn update(&mut self, from: K, walk: impl FnOnce() -> (usize, usize)) {
        if self.from.as_ref() != Some(&from) {
            (self.count, self.bytes) = walk();
            self.from = Some(from);
        }
    }

    fn held(&self, what: &'static str) -> Held {
        Held {
            what,
            count: self.count,
            bytes: Some(self.bytes),
        }
    }
}

/// The memory window's readings.
#[derive(Default)]
pub struct Memory {
    read: Option<Instant>,
    pub process: Option<Process>,
    pub computer: Option<Computer>,
    pub held: Vec<Held>,
    faces: Walked<(Option<u64>, u64)>,
    models: Walked<(u64, usize)>,
}

impl Memory {
    /// Reads everything again when the last reading is old enough.
    pub fn refresh(&mut self, editor: &Editor) {
        if self.read.is_some_and(|read| read.elapsed() < READ_EVERY) {
            return;
        }
        self.read = Some(Instant::now());
        self.process = process();
        self.computer = computer();
        self.held = self.count(editor);
    }

    fn count(&mut self, editor: &Editor) -> Vec<Held> {
        let scene = &editor.scene;
        let document = editor.document.as_ref();
        let map = document.map(|document| document.serial());
        self.faces.update((map, scene.geometry_generation), || {
            let faces = scene.meshes.iter().map(|mesh| mesh.faces.len()).sum();
            (faces, scene.meshes.iter().map(mesh_bytes).sum())
        });
        self.models.update((editor.models.generation(), editor.models.len()), || {
            let loaded = editor.models.values().flatten();
            loaded.fold((0, 0), |(count, bytes), model| (count + 1, bytes + model_bytes(model)))
        });
        let mut held = vec![
            Held::counted("Open maps", editor.tabs().iter().filter(|tab| !tab.path.is_empty()).count()),
            Held::counted("Brushes", scene.solid_count),
            Held::counted("Entities", scene.entity_count),
            Held::counted("Instances", scene.instance_info.len()),
            Held::counted("Undo steps", document.map_or(0, |document| document.history.undo_steps())),
            Held::counted("Objects in the views", scene.meshes.len()),
            self.faces.held("Faces in the views"),
            self.models.held("Prop models"),
            Held::counted("Prop models loading", editor.models.loading()),
            Held::counted("Prop models that failed", editor.model_errors.len()),
        ];
        if let Some(gpu) = &editor.gpu {
            held.push(Held::counted("Chunks of faces", gpu.stats.chunks));
            held.push(Held::counted("Props the 3D view can draw", gpu.stats.models));
            held.push(Held::counted("Textures loading", gpu.textures_loading()));
            if let Some(light) = gpu.lighting_stats() {
                held.push(Held::counted("Lights in the preview", light.lights));
                held.push(Held::counted("Shadow map layers", light.shadow_layers));
                held.push(Held::counted("Lightmap luxels", light.luxels));
                held.push(Held::counted("Bounced light patches", light.bounce_patches));
            }
        }
        held
    }
}

/// Roughly how many bytes an object of the views takes.
fn mesh_bytes(mesh: &WireMesh) -> usize {
    size_of::<WireMesh>()
        + size_of_val(mesh.edges.as_slice())
        + size_of_val(mesh.planes.as_slice())
        + mesh.faces.iter().map(face_bytes).sum::<usize>()
}

fn face_bytes(face: &SceneFace) -> usize {
    let surface = face.displacement.as_deref().map_or(0, |surface| {
        size_of_val(surface)
            + size_of_val(surface.flat.as_slice())
            + size_of_val(surface.positions.as_slice())
            + size_of_val(surface.normals.as_slice())
            + surface.joined().map_or(0, size_of_val)
            + size_of_val(surface.alphas.as_slice())
    });
    size_of::<SceneFace>()
        + size_of_val(face.vertices.as_slice())
        + face.material.as_ref().map_or(0, String::len)
        + surface
}

/// Roughly how many bytes a model takes, leaving out what clicks on it worked out.
fn model_bytes(model: &Model) -> usize {
    let lower = model.lods.iter().flat_map(|lod| &lod.meshes);
    let indices = model.meshes.iter().chain(lower).map(|mesh| size_of_val(mesh.indices.as_slice()));
    size_of::<Model>() + size_of_val(model.vertices.as_slice()) + indices.sum::<usize>()
}

/// A number of bytes as people read it, such as `1.4 GB`.
pub fn bytes_text(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["bytes", "KB", "MB"] {
        if value < 1000.0 {
            return if unit == "bytes" || value >= 100.0 {
                format!("{value:.0} {unit}")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{value:.1} GB")
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;

    use super::{Computer, Process};

    /// `PROCESS_MEMORY_COUNTERS_EX`.
    #[repr(C)]
    #[derive(Default)]
    pub struct ProcessCounters {
        size: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quotas: [usize; 4],
        pagefile: usize,
        peak_pagefile: usize,
        private: usize,
    }

    /// `MEMORYSTATUSEX`.
    #[repr(C)]
    #[derive(Default)]
    pub struct MemoryStatus {
        size: u32,
        load: u32,
        physical: u64,
        physical_free: u64,
        commit_limit: u64,
        commit_left: u64,
        addresses: [u64; 3],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32GetProcessMemoryInfo(process: *mut c_void, counters: *mut ProcessCounters, size: u32) -> i32;
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    }

    pub fn process() -> Option<Process> {
        let size = size_of::<ProcessCounters>() as u32;
        let mut counters = ProcessCounters {
            size,
            ..Default::default()
        };
        // SAFETY: the handle stands for this process and needs no closing, and `counters`
        // is a structure of the size given, which the call fills.
        let read = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
        (read != 0).then_some(Process {
            working_set: counters.working_set as u64,
            peak_working_set: counters.peak_working_set as u64,
            private: counters.private as u64,
        })
    }

    pub fn computer() -> Option<Computer> {
        let mut status = MemoryStatus {
            size: size_of::<MemoryStatus>() as u32,
            ..Default::default()
        };
        // SAFETY: `status` holds its own size, as the call asks, which fills the rest.
        let read = unsafe { GlobalMemoryStatusEx(&mut status) };
        (read != 0).then_some(Computer {
            physical: status.physical,
            physical_free: status.physical_free,
            commit_limit: status.commit_limit,
            commit_left: status.commit_left,
        })
    }
}

#[cfg(windows)]
use windows::{computer, process};

#[cfg(not(windows))]
fn process() -> Option<Process> {
    read_process(&std::fs::read_to_string("/proc/self/status").ok()?)
}

#[cfg(not(windows))]
fn computer() -> Option<Computer> {
    read_computer(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

/// The bytes a line such as `VmRSS:  1024 kB` of a file in `/proc` gives for `key`.
#[cfg(any(not(windows), test))]
fn proc_bytes(text: &str, key: &str) -> Option<u64> {
    let value = text
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))?;
    Some(value.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}

/// Reads `/proc/self/status`. What Linux moved out to swap is Mallet's own as well.
#[cfg(any(not(windows), test))]
fn read_process(text: &str) -> Option<Process> {
    Some(Process {
        working_set: proc_bytes(text, "VmRSS")?,
        peak_working_set: proc_bytes(text, "VmHWM")?,
        private: proc_bytes(text, "RssAnon")? + proc_bytes(text, "VmSwap").unwrap_or(0),
    })
}

/// Reads `/proc/meminfo`.
#[cfg(any(not(windows), test))]
fn read_computer(text: &str) -> Option<Computer> {
    let limit = proc_bytes(text, "CommitLimit")?;
    Some(Computer {
        physical: proc_bytes(text, "MemTotal")?,
        physical_free: proc_bytes(text, "MemAvailable")?,
        commit_limit: limit,
        commit_left: limit.saturating_sub(proc_bytes(text, "Committed_AS")?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_fills_the_structures() {
        assert_eq!(size_of::<windows::ProcessCounters>(), 80);
        assert_eq!(size_of::<windows::MemoryStatus>(), 64);
        let process = process().unwrap();
        assert!(process.working_set > 1 << 20 && process.private > 1 << 20, "{process:?}");
        assert!(process.peak_working_set >= process.working_set, "{process:?}");
        let computer = computer().unwrap();
        assert!(computer.physical_free < computer.physical, "{computer:?}");
        assert!(computer.commit_left < computer.commit_limit, "{computer:?}");
        assert!(computer.commit_limit > process.private, "{computer:?}");
    }

    #[test]
    fn proc_files_are_read() {
        let status = "Name:\tmallet\nVmHWM:\t2048 kB\nVmRSS:\t1024 kB\nRssAnon:\t512 kB\nVmSwap:\t8 kB\n";
        let process = read_process(status).unwrap();
        assert_eq!((process.working_set, process.peak_working_set), (1 << 20, 2 << 20));
        assert_eq!(process.private, 520 * 1024);
        let meminfo = "MemTotal: 100 kB\nMemFree: 5 kB\nMemAvailable: 40 kB\nCommitLimit: 80 kB\nCommitted_AS: 90 kB\n";
        let computer = read_computer(meminfo).unwrap();
        assert_eq!((computer.physical, computer.physical_free), (100 * 1024, 40 * 1024));
        assert_eq!((computer.commit_limit, computer.commit_left), (80 * 1024, 0));
        assert_eq!(read_computer("nothing"), None);
    }

    #[test]
    fn bytes_are_readable() {
        assert_eq!(bytes_text(0), "0 bytes");
        assert_eq!(bytes_text(999), "999 bytes");
        assert_eq!(bytes_text(1536), "1.5 KB");
        assert_eq!(bytes_text(300 << 20), "300 MB");
        assert_eq!(bytes_text(1000 << 20), "1.0 GB");
        assert_eq!(bytes_text(5 << 30), "5.0 GB");
    }

    #[test]
    fn long_walks_are_only_made_after_a_change() {
        let mut walked = Walked::default();
        walked.update(1, || (2, 3));
        walked.update(1, || unreachable!());
        assert_eq!(walked.held("things").bytes, Some(3));
        walked.update(2, || (4, 5));
        assert_eq!(walked.held("things").count, 4);
    }

    #[test]
    fn an_empty_editor_can_be_counted() {
        let mut memory = Memory::default();
        memory.refresh(&Editor::default());
        assert!(memory.held.iter().all(|held| held.count == 0), "{:?}", memory.held);
    }
}
