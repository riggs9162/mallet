//! The tool that tells AI agents which sounds a game has: the files under its `sound/`
//! folders, and the game sounds its sound scripts and Lua files define, for an
//! `ambient_generic`'s `message` and the other keys that name a sound.
//!
//! It lists the files and reads the scripts itself, every time, so it needs neither the
//! sound preview nor the sound browser.

use mallet_vmf::sound::{Interval, ScriptSound};
use serde_json::{json, Value};

use super::{optional_string, tool, whole_number, Filter, Job, NO_GAME};
use crate::editor::Editor;
use crate::mcp::ToolResult;
use crate::sound::{load_lua_sounds, load_scripts};

/// How many sounds `list_sounds` gives when no limit is asked for.
const DEFAULT_LISTED: u64 = 200;
/// The kinds of sound file the engine plays.
const EXTENSIONS: [&str; 3] = [".wav", ".mp3", ".ogg"];

/// The `tools/list` entries of the sound tools.
pub fn definitions() -> Vec<Value> {
    vec![tool(
        "list_sounds",
        "The sounds the game has, for an ambient_generic's message and other keys that name a sound. With \
         kind files (the default): the WAV, MP3 and OGG files under the game's sound folders, by their path \
         under sound/ as an entity names them. With kind game_sounds: the named sounds the game's sound \
         scripts define (scripts/game_sounds_manifest.txt, scripts/sounds/ and the open map's own \
         maps/<map>_level_sounds.txt) and the ones its Lua files register with sound.Add, each with its \
         channel, sound level, volume and pitch ranges, the files it picks from and the script that defines \
         it. The Lua files are read as text and never run, so only sound.Add calls written out with plain \
         values are found. Narrow the list with filter and folder; it is long.",
        json!({
            "kind": { "type": "string", "enum": ["files", "game_sounds"], "description": "Default files." },
            "filter": { "type": "string", "description": "Words that must all appear in the path or name. A word starting with ! must not appear." },
            "folder": { "type": "string", "description": "For files: only those under this folder of sound/, such as ambient/water." },
            "limit": { "type": "integer", "minimum": 1, "description": "Default 200." }
        }),
        &[],
    )]
}

/// The `list_sounds` tool: gathers what it needs from the editor and leaves the reading
/// to the job.
pub fn list(editor: &mut Editor, args: &Value) -> Result<Job, String> {
    let filesystem = editor.materials.as_ref().ok_or(NO_GAME)?.shared_filesystem();
    let filter = Filter::parse(optional_string(args, "filter")?.unwrap_or(""));
    let limit = whole_number(args, "limit")?.unwrap_or(DEFAULT_LISTED).max(1) as usize;
    let game_sounds = match optional_string(args, "kind")?.unwrap_or("files") {
        "files" => false,
        "game_sounds" => true,
        other => return Err(format!("kind is files or game_sounds, not \"{other}\"")),
    };
    let folder = optional_string(args, "folder")?
        .unwrap_or("")
        .replace('\\', "/")
        .trim_matches('/')
        .to_ascii_lowercase();
    let map_name = editor
        .document
        .as_ref()
        .and_then(|document| document.path.as_ref())
        .and_then(|path| path.file_stem())
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    Ok(Box::new(move |_| {
        if !game_sounds {
            let prefix = if folder.is_empty() {
                "sound/".to_owned()
            } else {
                format!("sound/{folder}/")
            };
            let files: Vec<String> = filesystem
                .list(&prefix, "")
                .into_iter()
                .filter(|path| EXTENSIONS.iter().any(|extension| path.ends_with(extension)))
                .filter_map(|path| path.strip_prefix("sound/").map(str::to_owned))
                .filter(|path| filter.matches(path))
                .collect();
            let shown: Vec<&String> = files.iter().take(limit).collect();
            return ToolResult::json(&json!({ "total": files.len(), "shown": shown.len(), "sounds": shown }));
        }
        let scripts = load_scripts(&filesystem, &map_name, true);
        let lua = load_lua_sounds(&filesystem);
        let scripted = scripts.game_sounds.iter().flat_map(|sounds| sounds.iter());
        let mut sounds: Vec<(&ScriptSound, bool)> = scripted
            .map(|sound| (sound, false))
            .chain(
                lua.iter()
                    .filter(|sound| {
                        scripts
                            .game_sounds
                            .as_ref()
                            .is_none_or(|sounds| sounds.get(&sound.name).is_none())
                    })
                    .map(|sound| (sound, true)),
            )
            .filter(|(sound, _)| filter.matches(&sound.name))
            .collect();
        sounds.sort_by_key(|(sound, _)| sound.name.to_ascii_lowercase());
        let range = |interval: &Interval| json!([interval.start, interval.start + interval.range]);
        let shown: Vec<Value> = sounds
            .iter()
            .take(limit)
            .map(|(sound, lua)| {
                json!({
                    "name": sound.name,
                    "defined_in": sound.file,
                    "lua": lua,
                    "channel": sound.channel,
                    "soundlevel": sound.soundlevel,
                    "volume": range(&sound.volume),
                    "pitch": range(&sound.pitch),
                    "waves": sound.waves,
                })
            })
            .collect();
        let mut summary = json!({ "total": sounds.len(), "shown": shown.len(), "sounds": shown });
        if !scripts.errors.is_empty() {
            summary["problems"] = json!(scripts.errors);
        }
        ToolResult::json(&summary)
    }))
}
