//! The tools that show AI agents the game's particle systems: a list of them, everything
//! about one, a picture sheet of one playing, and the playback of the 3D views.

use std::time::{Duration, Instant};

use mallet_particles::{Definition, FunctionKind, Program, Value as Setting};
use mallet_vmf::particles::PARTICLE_CLASS;
use serde_json::{json, Map, Value};

use super::materials::side_arg;
use super::{optional_flag, optional_number, optional_string, string_arg, tool, whole_number, Filter, NO_GAME};
use crate::editor::Editor;
use crate::mcp::{Content, ToolResult};
use crate::model_render::Picture;
use crate::particle_preview::{control_points, ParticlePreview, PreviewAngle};
use crate::particles::{Effect, Effects, LoadedBy};
use crate::render3d::ParticlePlayback;
use crate::sheet::{columns_for, Behind, Sheet, Tile};

/// How many systems `list_particle_systems` gives when no limit is asked for.
const DEFAULT_LISTED: u64 = 100;
/// The side of each frame of a preview unless one is asked for, in pixels.
const DEFAULT_FRAME: u64 = 320;
/// How many frames a preview has unless other times are asked for, and at most.
const DEFAULT_FRAMES: u64 = 6;
const MOST_FRAMES: u64 = 24;
/// How many seconds a preview covers unless asked, and the latest time it can show.
const DEFAULT_DURATION: f64 = 3.0;
const LATEST_TIME: f64 = 60.0;
/// The longest a preview waits for textures.
const LOADING_TIME: Duration = Duration::from_secs(20);
/// The most particles a preview shows.
const PREVIEW_PARTICLES: usize = 100_000;
/// The slowest and fastest the 3D views can be set to play.
const SPEEDS: (f64, f64) = (0.05, 10.0);

/// The `tools/list` entries of the particle tools.
pub fn definitions() -> Vec<Value> {
    vec![
        tool(
            "list_particle_systems",
            "The particle systems the game and the open map have, for an info_particle_system's effect_name: each \
             with its file, loaded_by (game, map or nothing) and how many child systems it starts. loaded_by \
             nothing means the game would not find the system unless the map's maps/<map>_particles.txt lists its \
             file, which check_for_problems with fix writes. Narrow the list with filter, file and loaded; it is \
             long.",
            json!({
                "filter": { "type": "string", "description": "Words that must all appear in the name. A word starting with ! must not appear." },
                "file": { "type": "string", "description": "Only systems of files whose path contains this, such as fire_01." },
                "loaded": { "type": "boolean", "description": "Only the systems the game would load for the open map." },
                "limit": { "type": "integer", "minimum": 1, "description": "Default 100." },
                "offset": { "type": "integer", "minimum": 0, "description": "How many matching systems to skip; default 0." }
            }),
            &[],
        ),
        tool(
            "describe_particle_system",
            "Everything about one particle system: its file and who loads it, material, child systems and their \
             delays, the control points it reads beside the first, its functions by kind with their settings, \
             the functions Mallet does not run (not_run_by_mallet), whether it goes on for ever, which entities of \
             the map play it, and how to place it with an info_particle_system.",
            json!({
                "name": { "type": "string", "description": "The system's name, as list_particle_systems gives it." },
                "settings": { "type": "boolean", "description": "false leaves out the settings of the system and its functions. Default true." }
            }),
            &["name"],
        ),
        tool(
            "preview_particle_system",
            "A picture sheet of one particle system on its own at several times after it starts, by default 6 \
             frames over 3 seconds. A system that goes on for ever is shown as it is once under way, and the times \
             count from there. Control points it reads are put 128 units apart along +X. Needs Mallet's window to \
             have made the graphics device.",
            json!({
                "name": { "type": "string", "description": "The system's name, as list_particle_systems gives it." },
                "times": { "type": "array", "items": { "type": "number", "minimum": 0, "maximum": LATEST_TIME }, "maxItems": MOST_FRAMES, "description": "The times to show, in seconds, in place of frames and duration." },
                "frames": { "type": "integer", "minimum": 1, "maximum": MOST_FRAMES, "description": "Default 6." },
                "duration": { "type": "number", "minimum": 0, "maximum": LATEST_TIME, "description": "The time of the last frame, in seconds; default 3." },
                "size": { "type": "integer", "minimum": 32, "maximum": 512, "description": "Side of each frame in pixels; default 320." },
                "yaw": { "type": "number", "description": "The direction the camera looks in, in degrees; default 45." },
                "pitch": { "type": "number", "description": "Degrees the camera looks down; default 15." },
                "zoom": { "type": "number", "description": "How many times closer than where all of it fits; default 1." }
            }),
            &["name"],
        ),
        tool(
            "play_particles",
            "Pause, resume, restart or change the speed of the particle systems in the 3D views, the user's as well \
             as yours. With no arguments, says how they play. Which systems are shown is view.particles in \
             set_settings (off, selected or all).",
            json!({
                "paused": { "type": "boolean", "description": "true holds every system still; false lets them run." },
                "restart": { "type": "boolean", "description": "true starts every system over." },
                "speed": { "type": "number", "minimum": SPEEDS.0, "maximum": SPEEDS.1, "description": "How many times faster than in the game; 1 is as in the game." }
            }),
            &[],
        ),
    ]
}

/// Reads the particle files of the game and the open map, which takes a moment the first
/// time.
fn read_library(editor: &mut Editor) -> Result<(), String> {
    if editor.materials.is_none() {
        return Err(NO_GAME.to_owned());
    }
    editor.wait_for_particles();
    Ok(())
}

fn loaded_label(loaded_by: LoadedBy) -> &'static str {
    match loaded_by {
        LoadedBy::Nothing => "nothing",
        LoadedBy::Game => "game",
        LoadedBy::Map => "map",
    }
}

fn find<'a>(effects: &'a Effects, name: &str) -> Result<&'a Effect, String> {
    effects
        .get(name)
        .ok_or_else(|| format!("there is no particle system \"{name}\"; find one with list_particle_systems"))
}

/// The `list_particle_systems` tool.
pub fn list(editor: &mut Editor, args: &Value) -> Result<ToolResult, String> {
    let filter = Filter::parse(optional_string(args, "filter")?.unwrap_or(""));
    let file = optional_string(args, "file")?.unwrap_or("").replace('\\', "/").to_ascii_lowercase();
    let loaded_only = optional_flag(args, "loaded")? == Some(true);
    let limit = whole_number(args, "limit")?.unwrap_or(DEFAULT_LISTED).max(1) as usize;
    let offset = whole_number(args, "offset")?.unwrap_or(0) as usize;
    read_library(editor)?;
    let effects = editor.particles.effects();
    let matching: Vec<&Effect> = effects
        .iter()
        .filter(|effect| !loaded_only || effect.loaded_by != LoadedBy::Nothing)
        .filter(|effect| effect.file.contains(&file) && filter.matches(&effect.definition.name))
        .collect();
    let shown: Vec<Value> = matching
        .iter()
        .skip(offset)
        .take(limit)
        .map(|effect| {
            json!({
                "name": effect.definition.name,
                "file": &*effect.file,
                "loaded_by": loaded_label(effect.loaded_by),
                "children": effect.definition.children.len(),
            })
        })
        .collect();
    let mut summary = json!({ "total": matching.len(), "offset": offset, "shown": shown.len() });
    if offset + shown.len() < matching.len() {
        summary["next_offset"] = json!(offset + shown.len());
    }
    summary["systems"] = json!(shown);
    if !effects.unreadable.is_empty() {
        let unreadable: Vec<String> = effects.unreadable.iter().map(|(file, why)| format!("{file}: {why}")).collect();
        summary["unreadable_files"] = json!(unreadable);
    }
    if !effects.missing.is_empty() {
        summary["missing_files_the_map_manifest_lists"] = json!(effects.missing);
    }
    Ok(ToolResult::json(&summary))
}

/// A setting as JSON; `None` for links between elements and data no system uses.
fn setting(value: &Setting) -> Option<Value> {
    let number = |number: f32| json!((f64::from(number) * 10_000.0).round() / 10_000.0);
    Some(match value {
        Setting::Int(value) => json!(value),
        Setting::Float(value) => number(*value),
        Setting::Bool(value) => json!(value),
        Setting::Text(value) => json!(value),
        Setting::Color(value) => json!(value),
        Setting::Vector(values) => values.iter().map(|value| number(*value)).collect(),
        Setting::Element(_) | Setting::Other | Setting::Array(_) => return None,
    })
}

fn settings_json<'a>(settings: impl IntoIterator<Item = (&'a str, &'a Setting)>) -> Map<String, Value> {
    settings
        .into_iter()
        .filter(|(name, _)| *name != "functionname")
        .filter_map(|(name, value)| Some((name.to_owned(), setting(value)?)))
        .collect()
}

fn functions_json(definition: &Definition, with_settings: bool) -> Map<String, Value> {
    FunctionKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let functions: Vec<Value> = definition
                .of_kind(kind)
                .map(|function| {
                    if with_settings {
                        json!({ "name": function.name, "settings": settings_json(function.settings.sorted()) })
                    } else {
                        json!(function.name)
                    }
                })
                .collect();
            (!functions.is_empty()).then(|| (kind.label().to_owned(), Value::Array(functions)))
        })
        .collect()
}

/// The `describe_particle_system` tool.
pub fn describe(editor: &mut Editor, args: &Value) -> Result<ToolResult, String> {
    let name = string_arg(args, "name")?;
    let with_settings = optional_flag(args, "settings")? != Some(false);
    read_library(editor)?;
    let effects = editor.particles.effects();
    let effect = find(effects, name)?;
    let definition = &effect.definition;
    let program = Program::new(
        &definition.name,
        &|name| effects.get(name).map(|effect| effect.definition.clone()),
        &|_| Vec::new(),
    )
    .ok_or("this system could not be made ready to run")?;
    let mut not_run: Vec<Value> = program
        .all()
        .iter()
        .flat_map(|program| {
            let partial = program.partial.iter().map(|function| (function, true));
            let all = program.unsupported.iter().map(|function| (function, false)).chain(partial);
            all.map(|((kind, function), in_part)| {
                json!({ "system": program.name, "kind": kind.label(), "name": function, "runs_in_part": in_part })
            })
        })
        .collect();
    not_run.dedup();
    let children: Vec<Value> = definition
        .children
        .iter()
        .map(|child| match effects.get(&child.system) {
            Some(found) => json!({
                "name": found.definition.name,
                "delay": child.delay,
                "file": &*found.file,
                "loaded_by": loaded_label(found.loaded_by),
            }),
            None => json!({ "name": child.system, "delay": child.delay, "missing": true }),
        })
        .collect();
    let points = control_points(effects, &definition.name);
    let mut keys = json!({ "classname": PARTICLE_CLASS, "effect_name": definition.name, "start_active": "1" });
    for point in &points {
        keys[format!("cpoint{point}")] = json!(format!("<targetname of an info_target for point {point}>"));
    }
    let used_by: Vec<u32> = editor
        .scene
        .particles
        .iter()
        .filter(|system| system.effect.eq_ignore_ascii_case(&definition.name))
        .map(|system| system.owner())
        .collect();
    let mut summary = json!({
        "name": definition.name,
        "file": &*effect.file,
        "loaded_by": loaded_label(effect.loaded_by),
        "material": definition.material(),
        "goes_on_for_ever": program.is_endless(),
        "children": children,
        "control_points": points,
        "functions": functions_json(definition, with_settings),
        "not_run_by_mallet": not_run,
        "used_by_entities": used_by,
        "placement": keys,
    });
    if with_settings {
        summary["settings"] = Value::Object(settings_json(definition.settings.sorted()));
    }
    let unloaded: Vec<&str> = {
        let mut files: Vec<&str> = effects
            .family(name)
            .into_iter()
            .filter(|effect| effect.loaded_by == LoadedBy::Nothing)
            .map(|effect| &*effect.file)
            .collect();
        files.sort_unstable();
        files.dedup();
        files
    };
    if !unloaded.is_empty() {
        summary["problems"] = json!([format!(
            "The game does not load {}, so it would not show this system unless the map's maps/<map>_particles.txt \
             lists it; place the entity, then use check_for_problems with fix.",
            unloaded.join(" and ")
        )]);
    }
    Ok(ToolResult::json(&summary))
}

/// A finite number argument within limits, or `None` when it is not given.
fn bounded(args: &Value, key: &str, least: f64, most: f64) -> Result<Option<f64>, String> {
    match optional_number(args, key)? {
        Some(value) if !(least..=most).contains(&value) => {
            Err(format!("\"{key}\" must be a number from {least} to {most}"))
        }
        value => Ok(value),
    }
}

/// The times a preview shows, earliest first.
fn times_arg(args: &Value) -> Result<Vec<f64>, String> {
    let error = || format!("\"times\" must be an array of 1 to {MOST_FRAMES} numbers from 0 to {LATEST_TIME}");
    let mut times = match args.get("times") {
        None | Some(Value::Null) => {
            let frames = whole_number(args, "frames")?.unwrap_or(DEFAULT_FRAMES).clamp(1, MOST_FRAMES);
            let duration = bounded(args, "duration", 0.0, LATEST_TIME)?.unwrap_or(DEFAULT_DURATION);
            (1..=frames).map(|frame| duration * frame as f64 / frames as f64).collect()
        }
        Some(Value::Array(items)) if (1..=MOST_FRAMES as usize).contains(&items.len()) => items
            .iter()
            .map(|item| item.as_f64().filter(|time| (0.0..=LATEST_TIME).contains(time)).ok_or_else(error))
            .collect::<Result<Vec<f64>, String>>()?,
        Some(_) => return Err(error()),
    };
    times.sort_by(f64::total_cmp);
    Ok(times)
}

/// Draws the system on show and waits until everything it needs has been loaded.
fn draw_loaded(
    editor: &mut Editor,
    preview: &mut ParticlePreview,
    angle: PreviewAngle,
    playback: ParticlePlayback,
    side: u32,
) -> bool {
    let deadline = Instant::now() + LOADING_TIME;
    preview.draw(editor, angle, playback, [side, side]);
    while preview.is_loading() && Instant::now() < deadline {
        preview.renderer().finish_loading(deadline);
        if !preview.renderer().sent_work().wait(deadline) {
            break;
        }
        preview.draw(editor, angle, playback, [side, side]);
    }
    !preview.is_loading()
}

/// Plays the system from its start and gives a picture and the number of particles at each
/// of `times`. A first pass learns how much room it takes, so every frame is drawn from
/// the same distance.
fn frames(
    editor: &mut Editor,
    preview: &mut ParticlePreview,
    name: &str,
    angle: PreviewAngle,
    times: &[f64],
    side: u32,
) -> Result<(Vec<(Picture, usize)>, bool), String> {
    let playback = ParticlePlayback {
        paused: true,
        most: PREVIEW_PARTICLES,
        ..ParticlePlayback::default()
    };
    preview.show(editor, name)?;
    preview.restart();
    let loaded = draw_loaded(editor, preview, angle, playback, side);
    let mut played = 0.0;
    for &time in times {
        preview.skip(time - played);
        played = time;
        preview.draw(editor, angle, playback, [side, side]);
    }
    preview.renderer().restart_particles();
    preview.draw(editor, angle, playback, [side, side]);
    let mut played = 0.0;
    let mut frames = Vec::with_capacity(times.len());
    for &time in times {
        preview.skip(time - played);
        played = time;
        preview.draw(editor, angle, playback, [side, side]);
        let (width, height, rgba) = preview
            .renderer()
            .read_pixels(0)
            .ok_or("the picture could not be read back from the graphics card")?;
        frames.push((Picture { width, height, rgba }, preview.particle_count()));
    }
    Ok((frames, loaded))
}

/// The `preview_particle_system` tool.
pub fn preview(editor: &mut Editor, args: &Value) -> Result<ToolResult, String> {
    let name = string_arg(args, "name")?;
    let times = times_arg(args)?;
    let side = side_arg(args, DEFAULT_FRAME)?;
    let usual = PreviewAngle::default();
    let angle = PreviewAngle {
        yaw: bounded(args, "yaw", -3600.0, 3600.0)?.unwrap_or(usual.yaw),
        pitch: bounded(args, "pitch", -89.0, 89.0)?.unwrap_or(usual.pitch),
        zoom: bounded(args, "zoom", 0.1, 20.0)?.unwrap_or(usual.zoom),
    };
    read_library(editor)?;
    let effects = editor.particles.effects();
    let effect = find(effects, name)?;
    let (name, file) = (effect.definition.name.clone(), effect.file.to_string());
    let endless = Program::new(
        &name,
        &|name| effects.get(name).map(|effect| effect.definition.clone()),
        &|_| Vec::new(),
    )
    .is_some_and(|program| program.is_endless());
    let mut preview = match editor.particle_preview.take() {
        Some(preview) => preview,
        None => ParticlePreview::new(
            editor
                .gpu
                .as_ref()
                .ok_or("there is no graphics card to draw with yet; try again once Mallet's window has drawn")?
                .sibling(),
        ),
    };
    let drawn = frames(editor, &mut preview, &name, angle, &times, side);
    editor.particle_preview = Some(preview);
    let (drawn, loaded) = drawn?;
    let seconds = |time: f64| (time * 100.0).round() / 100.0;
    let shown: Vec<Value> = times
        .iter()
        .zip(&drawn)
        .map(|(&time, (_, particles))| json!({ "seconds": seconds(time), "particles": particles }))
        .collect();
    let tiles: Vec<Tile> = times
        .iter()
        .zip(drawn)
        .map(|(&time, (picture, particles))| Tile {
            picture: Ok(picture),
            behind: Behind::Nothing,
            caption: vec![format!("{} s", seconds(time)), format!("{particles} particles")],
        })
        .collect();
    let mut summary = json!({ "name": name, "file": file, "goes_on_for_ever": endless, "frames": shown });
    if !loaded {
        summary["note"] = json!("Its textures were still loading, so the pictures may be unfinished; ask again.");
    }
    let png = Sheet::of_tiles(&tiles, side, columns_for(side, tiles.len()), 2).png()?;
    Ok(ToolResult {
        content: vec![Content::Text(crate::mcp::json_text(&summary)), Content::Png(png)],
        is_error: false,
    })
}

/// The `play_particles` tool.
pub fn play(editor: &mut Editor, args: &Value) -> Result<ToolResult, String> {
    let paused = optional_flag(args, "paused")?;
    let restart = optional_flag(args, "restart")? == Some(true);
    let speed = bounded(args, "speed", SPEEDS.0, SPEEDS.1)?;
    let playback = &mut editor.particle_playback;
    playback.paused = paused.unwrap_or(playback.paused);
    playback.speed = speed.unwrap_or(playback.speed);
    if restart {
        editor.restart_particles();
    }
    editor.refresh_particles();
    Ok(ToolResult::json(&json!({
        "paused": editor.particle_playback.paused,
        "speed": editor.particle_playback.speed,
        "restarted": restart,
        "show": editor.config.view.particles,
        "systems_in_map": editor.scene.particles.len(),
    })))
}
