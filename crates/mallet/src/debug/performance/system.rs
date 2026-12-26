//! What Mallet runs on, and the report about it all that goes into a bug report.

use eframe::egui;

use super::frames::Recorder;
use super::memory::{bytes_text, Memory};
use crate::editor::Editor;

/// How many slow frames the report tells about.
const REPORT_SLOW: usize = 5;

/// What the window looks like, which only a frame knows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Screen {
    /// The interface scale from Mallet Options.
    zoom: f32,
    /// The scale the system asks for on this screen.
    native: f32,
    /// The window's size in pixels.
    size: [f32; 2],
}

impl Screen {
    pub fn read(ctx: &egui::Context) -> Self {
        let size = ctx.screen_rect().size() * ctx.pixels_per_point();
        Self {
            zoom: ctx.zoom_factor(),
            native: ctx.native_pixels_per_point().unwrap_or(1.0),
            size: size.into(),
        }
    }
}

/// One line of the System window and the report: what it is about, and what is so.
pub type Fact = (&'static str, String);

/// What Mallet is and runs on. `os` is what [`os_name`] gave.
pub fn facts(editor: &Editor, screen: &Screen, os: &str) -> Vec<Fact> {
    let build = if cfg!(debug_assertions) { "debug" } else { "release" };
    let (card, backend) = split_card(&editor.gpu_info);
    let threads = std::thread::available_parallelism().map_or(0, usize::from);
    let vsync = editor.config.interface.vsync;
    vec![
        ("Mallet", format!("{} ({build} build)", env!("CARGO_PKG_VERSION"))),
        ("System", format!("{os}, {}", std::env::consts::ARCH)),
        ("Processor threads", threads.to_string()),
        ("Graphics card", card.to_owned()),
        ("Graphics backend", backend.to_owned()),
        ("Present mode", present_mode(std::env::var("MALLET_PRESENT").ok().as_deref(), vsync)),
        (
            "Interface scale",
            format!("{:.0}% on a screen at {:.0}%", screen.zoom * 100.0, screen.native * 100.0),
        ),
        ("Window", format!("{:.0} x {:.0} pixels", screen.size[0], screen.size[1])),
    ]
}

/// The graphics card and its backend from [`Editor::gpu_info`], which has the backend in
/// brackets at its end.
fn split_card(info: &str) -> (&str, &str) {
    match info.strip_suffix(')').and_then(|info| info.rsplit_once(" (")) {
        Some(parts) => parts,
        None if info.is_empty() => ("not known", "not known"),
        None => (info, "not known"),
    }
}

/// How frames are shown, as Mallet asks for it when it starts: `MALLET_PRESENT` comes
/// before the setting.
fn present_mode(variable: Option<&str>, vsync: bool) -> String {
    let name = match variable {
        Some("fifo") => "Fifo",
        Some("mailbox") => "Mailbox",
        Some("immediate") => "Immediate",
        Some("novsync") => "AutoNoVsync",
        _ if vsync => return "AutoVsync, from the settings".to_owned(),
        _ => return "AutoNoVsync, from the settings".to_owned(),
    };
    format!("{name}, from MALLET_PRESENT")
}

/// The name and version of the system.
#[cfg(windows)]
pub fn os_name() -> String {
    /// `OSVERSIONINFOW`.
    #[repr(C)]
    struct Version {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(version: *mut Version) -> i32;
    }
    let mut version = Version {
        size: size_of::<Version>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        service_pack: [0; 128],
    };
    // SAFETY: `version` holds its own size, as the call asks, which fills the rest.
    if unsafe { RtlGetVersion(&mut version) } != 0 {
        return "Windows".to_owned();
    }
    windows_name(version.major, version.minor, version.build)
}

/// What a version of Windows is called. Windows 11 still says it is version 10, and only
/// its build number tells.
#[cfg(any(windows, test))]
fn windows_name(major: u32, minor: u32, build: u32) -> String {
    let name = match (major, minor) {
        (10, _) if build >= 22000 => "Windows 11",
        (10, _) => "Windows 10",
        (6, 3) => "Windows 8.1",
        _ => "Windows",
    };
    format!("{name} ({major}.{minor}.{build})")
}

/// The name and version of the system.
#[cfg(not(windows))]
pub fn os_name() -> String {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    unix_name(&release, &kernel)
}

/// What a Linux calls itself in `/etc/os-release`, with its kernel's version.
#[cfg(any(not(windows), test))]
fn unix_name(release: &str, kernel: &str) -> String {
    let name = release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map_or(std::env::consts::OS, |name| name.trim_matches('"'));
    match kernel.trim() {
        "" => name.to_owned(),
        kernel => format!("{name} ({kernel})"),
    }
}

/// The whole report as plain text. It names no map, folder or person, as it is made to be
/// posted in public.
pub fn report(facts: &[Fact], memory: &Memory, recorder: &Recorder) -> String {
    let mut lines: Vec<String> = facts.iter().map(|(what, value)| format!("{what}: {value}")).collect();
    lines.extend(memory_facts(memory).iter().map(|(what, value)| format!("{what}: {value}")));
    lines.push(String::new());
    lines.push("Mallet holds:".to_owned());
    for held in memory.held.iter().filter(|held| held.count > 0) {
        let size = held.bytes.map_or(String::new(), |bytes| format!(", about {}", bytes_text(bytes as u64)));
        lines.push(format!("  {}: {}{size}", held.what, held.count));
    }
    let whole = recorder.whole();
    lines.push(String::new());
    lines.push(format!(
        "Last {} frames: average {:.1} ms, worst {:.1} ms",
        whole.count,
        whole.average(),
        whole.worst
    ));
    for row in recorder.main_rows().iter().filter(|row| row.times.worst >= 0.1) {
        let indent = "  ".repeat(row.depth + 1);
        let (average, worst) = (row.times.average(), row.times.worst);
        lines.push(format!("{indent}{}: average {average:.1} ms, worst {worst:.1} ms", row.name));
    }
    let slow: Vec<_> = recorder.slow().collect();
    lines.push(String::new());
    lines.push(format!("Slow frames ({:.0} ms and more): {}", recorder.slow_ms(), slow.len()));
    for frame in slow.into_iter().take(REPORT_SLOW) {
        lines.push(format!("  {:.0} ms: {}", frame.ms(), frame.longest()));
    }
    lines.join("\n")
}

/// The memory of Mallet and the computer, as the window and the report put it.
pub fn memory_facts(memory: &Memory) -> Vec<Fact> {
    let mut facts = Vec::new();
    if let Some(process) = &memory.process {
        let peak = bytes_text(process.peak_working_set);
        facts.push(("Working set", format!("{} (at most {peak})", bytes_text(process.working_set))));
        facts.push(("Private bytes", bytes_text(process.private)));
    }
    if let Some(computer) = &memory.computer {
        let left = |left: u64, whole: u64| format!("{} left of {}", bytes_text(left), bytes_text(whole));
        facts.push(("Physical memory", left(computer.physical_free, computer.physical)));
        facts.push(("Commit limit", left(computer.commit_left, computer.commit_limit)));
    }
    if facts.is_empty() {
        facts.push(("Memory", "not known on this system".to_owned()));
    }
    facts
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::super::frames::tests::span;
    use super::*;

    #[test]
    fn the_card_and_its_backend_come_apart() {
        assert_eq!(split_card("Radeon (TM) 780M (Vulkan)"), ("Radeon (TM) 780M", "Vulkan"));
        assert_eq!(split_card(""), ("not known", "not known"));
        assert_eq!(split_card("Some card"), ("Some card", "not known"));
    }

    #[test]
    fn systems_are_named() {
        assert_eq!(windows_name(10, 0, 26300), "Windows 11 (10.0.26300)");
        assert_eq!(windows_name(10, 0, 19045), "Windows 10 (10.0.19045)");
        assert_eq!(unix_name("ID=arch\nPRETTY_NAME=\"Arch Linux\"\n", "6.9.1\n"), "Arch Linux (6.9.1)");
        assert_eq!(unix_name("", ""), std::env::consts::OS);
        assert!(os_name().contains(|letter: char| letter.is_ascii_digit()), "{}", os_name());
    }

    #[test]
    fn the_variable_comes_before_the_setting() {
        assert_eq!(present_mode(Some("mailbox"), true), "Mailbox, from MALLET_PRESENT");
        assert_eq!(present_mode(Some("nonsense"), false), "AutoNoVsync, from the settings");
        assert_eq!(present_mode(None, true), "AutoVsync, from the settings");
    }

    #[test]
    fn the_report_names_no_map_or_folder() {
        let mut editor = Editor::default();
        editor.gpu_info = "Card (Dx12)".to_owned();
        editor.message = "Opened C:\\Users\\Somebody\\secret.vmf".to_owned();
        let base = Instant::now();
        let mut recorder = Recorder::default();
        recorder.take(1, 0.0, vec![span(base, "main", "frame", 0, 0, 90)], base);
        recorder.take(2, 95.0, Vec::new(), base);
        let mut memory = Memory::default();
        memory.refresh(&editor);
        let text = report(&facts(&editor, &Screen::default(), "Windows 11"), &memory, &recorder);
        for secret in ["Somebody", "secret", ":\\", "Users", "/home"] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(text.contains("Graphics card: Card\nGraphics backend: Dx12"), "{text}");
        assert!(text.contains("Slow frames (50 ms and more): 1\n  95 ms: frame 90.0 ms"), "{text}");
    }
}
