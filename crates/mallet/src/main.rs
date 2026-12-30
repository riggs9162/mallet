//! Mallet: a Hammer-style level editor for Source engine VMF maps.
//!
//! Pass a `.vmf` or `.mallet` path as the first argument to open it on start, or drop one onto
//! the window. When Mallet is already running, a map passed this way opens in a tab of that
//! Mallet instead, which is what double-clicking a map in Explorer does.
//! The window always opens centred on the main monitor, keeping the size and maximized state
//! it had when Mallet last closed.
//! AI agents can drive the editor through its MCP server; see `mcp`.
//! When an error stops Mallet, every map with unsaved changes is copied to the autosave
//! folder first; see `crash`.
//! Started from a terminal, it turns on its debug mode and logs there; see `debug`.
//! Mallet looks for newer releases and can install one in place of itself; see `update`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![recursion_limit = "512"]

mod app;
mod autosave;
mod branding;
mod canvas;
mod clipper;
mod compile;
mod config;
mod content_watch;
mod crash;
mod cursor_clip;
mod debug;
mod decals;
mod disk;
mod dock_layout;
mod document;
mod editor;
mod face_pick;
mod faces;
mod festive;
mod gizmo;
mod gltf_export;
mod handoff;
mod input;
mod instances;
mod shared_instances;
mod shared_merge;
mod keymap;
mod leak;
mod lighting;
mod logic;
mod look_buttons;
mod mcp;
mod model_loading;
mod model_render;
#[cfg(windows)]
mod native_crash;
mod netgraph;
mod particle_preview;
mod particles;
mod portals;
mod position_pick;
mod presence;
mod problems;
mod prop_brushes;
mod properties;
mod render3d;
mod rope;
mod scene;
mod sheet;
mod shell;
mod sky_render;
mod sound;
mod srgb;
mod style;
mod tools;
mod transform;
mod update;
mod translation_plane;
mod vertex_tool;
mod view2d;
mod view3d;
mod world_text;

use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

use eframe::egui;

/// Where the main window starts when `MALLET_OFFSCREEN` is set, in points: left of and
/// above every monitor. It stays within what Windows can report in a move message at
/// 250% scaling.
const OFFSCREEN: [f32; 2] = [-12000.0, -12000.0];

/// The main window as it starts. With `offscreen` it is put at [`OFFSCREEN`] and does not
/// take the keyboard, so a copy driven by a program never opens over your work; it still
/// draws, so screenshots of it and input fed to it work as usual. The caller must then
/// neither centre the window nor restore its remembered place, since both bring it back
/// onto a monitor.
fn main_window(app_id: &str, offscreen: bool) -> egui::ViewportBuilder {
    let window = egui::ViewportBuilder::default()
        .with_title("Mallet")
        .with_app_id(app_id)
        .with_icon(std::sync::Arc::new(branding::window_icon()))
        .with_inner_size([1600.0, 1000.0])
        .with_drag_and_drop(true);
    if offscreen {
        window.with_position(OFFSCREEN).with_active(false)
    } else {
        window
    }
}

fn main() -> eframe::Result {
    crash::install_hook();
    #[cfg(windows)]
    {
        native_crash::note_main_thread();
        native_crash::install();
        native_crash::fault_if_asked();
    }
    let launch = debug::launch::begin();
    let path = launch.path.clone();
    let settings = config::Config::load();
    let restarted = update::wait_for_previous();
    update::remove_leftovers();
    // A map opened from Explorer while Mallet runs goes to that Mallet, as in Hammer.
    let stays_apart = restarted || launch.asks_for_debug();
    if let (false, Some(path), Ok(Some(port))) = (stays_apart, &path, mcp::configured_port(&settings.agents)) {
        if handoff::hand_off(path, port) {
            debug::log::info(
                "debug",
                "The Mallet already running opened the map. mallet --debug opens it in one of its own.",
            );
            return Ok(());
        }
    }
    let present_mode = match std::env::var("MALLET_PRESENT").as_deref() {
        Ok("fifo") => eframe::wgpu::PresentMode::Fifo,
        Ok("mailbox") => eframe::wgpu::PresentMode::Mailbox,
        Ok("immediate") => eframe::wgpu::PresentMode::Immediate,
        Ok("novsync") => eframe::wgpu::PresentMode::AutoNoVsync,
        _ if settings.interface.vsync => eframe::wgpu::PresentMode::AutoVsync,
        _ => eframe::wgpu::PresentMode::AutoNoVsync,
    };
    let latency = std::env::var("MALLET_FRAME_LATENCY")
        .ok()
        .and_then(|value| value.parse().ok())
        .or(Some(1));
    // eframe keeps the window's size and place and every panel's position and size in
    // %APPDATA%\<app id>\data. MALLET_PROFILE picks a separate store, so test copies do
    // not move your windows around.
    let app_id = config::app_folder();
    let offscreen = config::starts_offscreen();
    let options = eframe::NativeOptions {
        persist_window: !offscreen,
        centered: !offscreen,
        viewport: main_window(&app_id, offscreen),
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            present_mode,
            desired_maximum_frame_latency: latency,
            wgpu_setup: render3d::wgpu_setup(),
            ..Default::default()
        },
        ..Default::default()
    };
    let editor = Arc::new(Mutex::new(editor::Editor::default()));
    let content = app::load_game_content_in_background(Arc::clone(&editor));
    #[cfg(windows)]
    debug::launch::protect_maps(&editor);
    let shared = Arc::clone(&editor);
    let run = move || {
        eframe::run_native(
            &app_id,
            options,
            Box::new(move |cc| Ok(Box::new(app::MalletApp::new(cc, path, shared, content, &launch)))),
        )
    };
    match panic::catch_unwind(AssertUnwindSafe(run)) {
        Ok(result) => result,
        Err(_) => crash::stop(&mut editor::lock(&editor)),
    }
}
