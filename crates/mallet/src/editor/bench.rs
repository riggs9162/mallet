//! A frame-time benchmark of the viewport renderer on a real map, run by hand:
//!
//! ```text
//! MALLET_BENCH_MAP=path/to/map.vmf MALLET_BENCH_GAME=path/to/game cargo test --release -p mallet bench_renderer -- --ignored --nocapture
//! ```
//!
//! It mounts the game folder from the saved settings, opens the map, renders the 3D view
//! and the three 2D views on the first graphics card wgpu finds, and prints how long each
//! frame took with the GPU work finished. The camera moves a little every frame, as it
//! does while flying, so no frame is served from the renderer's cache. Setting
//! `MALLET_BENCH_OCCLUSION` turns occlusion culling on for the 3D view.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::wgpu;
use glam::DVec3;

use super::Editor;
use crate::config::Config;
use crate::render3d::{CameraStyle, LightingInput, Renderer3D, ViewFilter};
use crate::scene::ModelWires;

/// Runs a future that wgpu completes without needing an executor.
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
    fn noop(_: *const ()) {}
    fn clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
    let waker = unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) };
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Times `frames` calls of `draw`, each followed by waiting for the GPU, and prints the
/// median and the slowest tenth.
fn time(label: &str, device: &wgpu::Device, frames: usize, mut draw: impl FnMut(usize)) {
    let mut times = Vec::with_capacity(frames);
    let verbose = std::env::var_os("MALLET_BENCH_VERBOSE").is_some();
    for frame in 0..frames {
        let start = Instant::now();
        draw(frame);
        let cpu = start.elapsed().as_secs_f64() * 1000.0;
        device.poll(wgpu::Maintain::Wait);
        let total = start.elapsed().as_secs_f64() * 1000.0;
        if verbose {
            println!("  frame {frame:3}: cpu {cpu:8.2} ms, with gpu {total:8.2} ms");
        }
        times.push(total);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "{label:<44} median {:7.2} ms   p90 {:7.2} ms",
        times[times.len() / 2],
        times[times.len() * 9 / 10]
    );
}

#[test]
#[ignore = "needs a map, the game content and a graphics card"]
fn bench_renderer() {
    let Some(map) = std::env::var_os("MALLET_BENCH_MAP").map(PathBuf::from) else {
        eprintln!("set MALLET_BENCH_MAP to a .vmf file");
        return;
    };
    let mut editor = Editor {
        config: Config::load(),
        ..Default::default()
    };
    // Settings are not read in tests, so the game folder comes from MALLET_BENCH_GAME.
    let game_dir = std::env::var_os("MALLET_BENCH_GAME")
        .map(PathBuf::from)
        .or_else(|| editor.config.game_dir.clone())
        .expect("MALLET_BENCH_GAME set to the game folder");
    editor.set_game_dir(&game_dir).expect("game folder mounts");
    editor.open(&map).expect("map opens");
    while editor.models.loading() > 0 {
        editor.take_loaded_models();
        std::thread::sleep(Duration::from_millis(10));
    }

    let instance = wgpu::Instance::default();
    let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .expect("a graphics card");
    println!("GPU: {:?}", adapter.get_info().name);
    let (device, queue) = block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        },
        None,
    ))
    .expect("a device");
    editor.gpu = Some(Renderer3D::new(&device, &queue, false));

    let size = [
        std::env::var("MALLET_BENCH_WIDTH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1700),
        std::env::var("MALLET_BENCH_HEIGHT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(970),
    ];
    // Looking over the whole map from above one corner, as in the report that started this,
    // unless MALLET_BENCH_CAMERA gives "x y z yaw pitch".
    let view: Vec<f64> = std::env::var("MALLET_BENCH_CAMERA")
        .unwrap_or_else(|_| "-3800 5200 2600 35 -18".to_owned())
        .split_whitespace()
        .filter_map(|v| v.parse().ok())
        .collect();
    editor.camera.position = DVec3::new(view[0], view[1], view[2]);
    editor.camera.yaw = view[3];
    editor.camera.pitch = view[4];
    editor.camera.fov = editor.config.view.fov;
    editor.camera.far = editor.config.view.draw_distance;

    let overlay = editor.display_overlay();
    let filter = ViewFilter {
        occlusion: std::env::var_os("MALLET_BENCH_OCCLUSION").is_some(),
        ..editor.view_filter()
    };
    let lighting_options = editor.config.lighting.clone();
    let texture_lights = editor.texture_lights.clone();
    let lighting = LightingInput {
        options: &lighting_options,
        texture_lights: &texture_lights,
    };

    // Load every texture first, so the timed frames only draw.
    {
        let gpu = editor.gpu.as_mut().unwrap();
        for _ in 0..200 {
            gpu.render(
                0,
                CameraStyle::Textured,
                &editor.scene,
                &overlay,
                &editor.camera,
                size,
                editor.materials.as_mut(),
                &editor.models,
                lighting,
                filter,
            );
            if gpu.textures_loading() == 0 {
                break;
            }
            gpu.finish_loading(Instant::now() + Duration::from_secs(60));
        }
    }
    let base = editor.camera.position;
    let stats = {
        let Editor {
            gpu,
            scene,
            camera,
            materials,
            models,
            ..
        } = &mut editor;
        let gpu = gpu.as_mut().unwrap();
        time("3D textured, camera moving", &device, 60, |frame| {
            camera.position = base + DVec3::new(frame as f64 * 0.5, 0.0, 0.0);
            gpu.render(
                0,
                CameraStyle::Textured,
                scene,
                &overlay,
                camera,
                size,
                materials.as_mut(),
                models,
                lighting,
                filter,
            );
        });
        gpu.stats
    };
    println!("3D stats: {stats:?}");

    let mut wires = ModelWires::default();
    wires.update(&editor.scene, &editor.models, &overlay);
    let grid = editor.shown_grid();
    let points = eframe::egui::Vec2::new(850.0, 490.0);
    let pixels = [850, 490];
    for (index, wired) in [(0usize, false), (0, true)] {
        let Editor { gpu, scene, views, .. } = &mut editor;
        let gpu = gpu.as_mut().unwrap();
        let label = format!("2D top view, model wireframes {}", if wired { "on" } else { "off" });
        let view0 = views[index].clone();
        time(&label, &device, 30, |frame| {
            let mut view = view0.clone();
            view.center.x += frame as f64;
            gpu.render_2d(1, &view, points, pixels, scene, &overlay, grid, wired.then_some(&wires));
        });
    }
    let _ = &queue;
}
