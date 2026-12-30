//! The tools the MCP server exposes, run against the shared [`Editor`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use glam::{DVec2, DVec3};
use mallet_content::{ClassKind, EntityClass};
use mallet_vmf::clip::Keep;
use mallet_vmf::displacement::{self, Patch};
use mallet_vmf::edit::Edit;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::light::{Falloff, CATALOGUE};
use mallet_vmf::sound::{OutlineKind, SoundscapeKind};
use mallet_vmf::visgroup::AutoGroup;
use mallet_vmf::{Connection, Entity, EntityItem};
use serde_json::{json, Value};

use eframe::egui::Pos2;

use crate::compile::{self, Outcome, Preset, Severity};
use crate::config::{self, Config, ToolKind};
use crate::disk::FileState;
use crate::editor::{
    Editor, GroupState, HistoryMark, MoveOptions, SelectMode, ShotTarget, Tool, ViewMode, MAX_GRID, MIN_GRID,
};
use crate::face_pick::PickMode;
use crate::faces::{FaceChange, FaceInfo, FaceValues};
use crate::input::{self, InputFrame};
use crate::mcp::{Content, ToolResult};
use crate::editor::{AtlasFormat, PropperOptions, PropperOrigin, PropperSkin, PropperSwap};
use crate::gltf_export::{GltfOptions, GltfOrigin};
use crate::prop_brushes::{PropBrushOptions, PropCarveOptions, PropCut, PropShape};
use mallet_vmf::texture::Justify;

mod batch;
mod materials;
mod models;
mod objects;
mod particles;
mod sounds;
mod soundscapes;
mod user_view;

/// How many entities `list_entities` returns when no limit is given.
const DEFAULT_LIST_LIMIT: u64 = 200;

/// What a tool says when it needs the game's files and no game folder is set.
const NO_GAME: &str = "choose a game folder first, with set_game_dir or in Mallet Options";

/// What a screenshot says beside a picture whose textures were not all loaded, or whose light
/// the lighting preview had not all worked out, in time.
const UNFINISHED_PICTURE: &str = "This picture is not finished: Mallet is still loading models or textures, or working \
out the lighting preview's light, in the background, so some props, textures, baked light or bounced light may be \
missing. Take the screenshot again in a few seconds; get_status shows how many models are still loading under models \
and how far the light is under lighting_preview.";

/// What a screenshot of a 3D view says beside a picture that shows the map's 3D grid, so
/// the lines are not taken for part of the map.
const GRID_3D_SHOWN: &str = "This map has its 3D grid switched on, so the lines drawn on brush faces in the 3D view \
are the editor's grid and not part of the map. set_grid with show_3d false hides it.";

/// The tools that read and draw the game's content, which takes a while. Each gathers
/// what it needs from the editor and hands back a [`Job`] that does the rest.
const CONTENT_TOOLS: [&str; 7] = [
    "preview_materials",
    "describe_material",
    "preview_models",
    "describe_model",
    "list_soundscapes",
    "describe_soundscape",
    "list_sounds",
];

/// The slow part of a content tool, which runs without the editor: it has taken what it
/// needs along. It hands what it found out and is worth keeping to its argument.
pub type Job = Box<dyn FnOnce(&mut dyn FnMut(Learned)) -> ToolResult>;

/// What a [`Job`] found out that the editor keeps for the next call.
pub enum Learned {
    /// Every material of the game in `game`.
    Materials { game: PathBuf, list: Arc<Vec<String>> },
    /// Every model of the game in `game`.
    Models { game: PathBuf, list: Arc<Vec<String>> },
}

/// The `tools/list` entries for every tool [`run`] understands.
pub fn definitions() -> Value {
    let mut tools = editor_definitions();
    if let Value::Array(list) = &mut tools {
        list.push(batch::definition());
        list.extend(materials::definitions());
        list.extend(models::definitions());
        list.extend(objects::definitions());
        list.extend(soundscapes::definitions());
        list.extend(sounds::definitions());
        list.extend(particles::definitions());
        list.extend(user_view::definitions());
    }
    tools
}

/// The entries of the tools that work on the editor itself.
fn editor_definitions() -> Value {
    let vec3 = json!({ "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 });
    let vec2 = json!({ "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 });
    let id = json!({ "type": "integer", "minimum": 0, "description": "Entity id; the world is usually 1." });
    json!([
        tool(
            "get_status",
            "Show the open map, its brush and entity counts and bounds, the grid size, the 3D camera, \
             the 2D view positions, and whether undo or redo is available. on_disk says how the map's file \
             stands to it: same, newer when another program changed it, unreadable when what it wrote is not a \
             map, missing when it was deleted or moved, or null for a map that was never saved.",
            json!({}),
            &[],
        ),
        tool(
            "set_agent_name",
            "Set your own MCP session's multiplayer guest nickname. Other sessions keep their names and views.",
            json!({ "name": { "type": "string", "minLength": 1, "maxLength": mallet_session::presence::NAME_LIMIT,
                "description": "Letters, numbers, spaces, dots, underscores and hyphens." } }),
            &["name"],
        ),
        tool(
            "set_game_dir",
            "Mount a Source game's content so the 3D view shows textures, and remember it for next time. \
             The folder is the one that contains gameinfo.txt, such as .../GarrysMod/garrysmod or \
             .../Half-Life 2/hl2.",
            json!({ "path": { "type": "string", "description": "Absolute path to the game folder." } }),
            &["path"],
        ),
        tool(
            "new_map",
            "Open a new tab with an empty, unsaved map and switch to it. Save it with save_map and a path.",
            json!({}),
            &[],
        ),
        tool(
            "open_map",
            "Open a map, a .vmf or a .mallet file, in a new tab and switch to it. An untouched empty map in \
             the current tab is replaced instead. Prop models that take longer to read load in the background: \
             until get_status shows 0 under models.loading, props still waiting for theirs count as small boxes.",
            json!({
                "path": { "type": "string", "description": "Absolute path to the .vmf or .mallet file." },
                "focus": { "type": "boolean", "description": "Also bring the Mallet window to the front; default false." }
            }),
            &["path"],
        ),
        tool(
            "list_tabs",
            "List the open map tabs, which one is active, which have unsaved changes, and the autosaved copy \
             that holds those changes once one has been made. on_disk says how each map's file stands to it, as \
             in get_status. Mallet reads a newer file again by itself within about two seconds when the tab has \
             no unsaved changes, so newer on a tab with unsaved changes means that the user is being asked.",
            json!({}),
            &[]
        ),
        tool(
            "switch_tab",
            "Make another map tab the one every other tool works on.",
            json!({ "index": { "type": "integer", "minimum": 0 } }),
            &["index"],
        ),
        tool(
            "close_tab",
            "Close a map tab. A tab with unsaved changes is only closed with discard set to true.",
            json!({
                "index": { "type": "integer", "minimum": 0, "description": "Default: the active tab." },
                "discard": { "type": "boolean", "description": "Close even with unsaved changes." }
            }),
            &[],
        ),
        tool(
            "save_map",
            "Save the open map. Overwrites its file unless a new path is given, which then becomes the map's \
             path. A new map needs a path. The extension picks the format: .mallet is Mallet's own binary \
             format (much faster to open and save, about a tenth of the size), anything else is VMF text. A \
             file another program changed since it was read or saved is only replaced with overwrite set to true.",
            json!({
                "path": { "type": "string", "description": "Optional absolute path to save to instead." },
                "overwrite": { "type": "boolean", "description": "Save even over a version of the map's file that another program wrote, which is lost." }
            }),
            &[],
        ),
        tool(
            "export_map",
            "Write a copy of the open map to another file without making it the map's file, such as a VMF \
             of a .mallet map for another tool. The extension picks the format, as for save_map.",
            json!({ "path": { "type": "string", "description": "Absolute path of the copy, ending .vmf or .mallet." } }),
            &["path"],
        ),
        tool(
            "reload_map",
            "Read the open map's file again in place of what is open, for a map another program has written \
             since, such as a generator. Mallet does this by itself within about two seconds for a map without \
             unsaved changes; this is for when it should happen now, or for a map with unsaved changes, which is \
             only read again with discard set to true. The tab, the camera, the 2D views, the grid and what the \
             VisGroups hide stay as they are, and so does the selection where its objects are still there; the \
             undo history starts over. A file that is empty or broken is refused and the open map stays.",
            json!({
                "discard": { "type": "boolean", "description": "Read the file again even with unsaved changes, which are lost." }
            }),
            &[],
        ),
        tool(
            "reload_instances",
            "Read every map the open map's func_instance entities place again from disk and show them anew.              Mallet notices saved instance maps by itself within about a second; this is for when it should              happen now. Says for each instance which files it read, how many brushes, entities and lights it              places, and why it shows nothing when its map cannot be found or read.",
            json!({}),
            &[],
        ),
        tool(
            "insert_map",
            "Paste every brush and entity of another map file, a .vmf or a .mallet, into the open map and \
             select them, as one undo step: the way to bring a generated piece or a prefab into a map without \
             opening it in a tab. The objects get fresh ids, overlays keep to the faces that come with them, \
             objects the file hides come in shown, and the file's VisGroups come along, each joining the open \
             map's group of the same name or added to it. They land where the file has them, or with at \
             centred on a point; copies, offset, rotation, prefix, suffix, unique_names and group work as in \
             paste.",
            json!({
                "path": { "type": "string", "description": "Absolute path to the .vmf or .mallet file to insert." },
                "at": { "description": "\"original\" (default): where the file has the objects; or [x, y, z] to centre them there." },
                "copies": { "type": "integer", "minimum": 1, "maximum": crate::editor::MAX_COPIES },
                "offset": vec3,
                "rotation": vec3,
                "prefix": { "type": "string" },
                "suffix": { "type": "string" },
                "unique_names": { "type": "boolean" },
                "group": { "type": "boolean" }
            }),
            &["path"],
        ),
        tool(
            "list_entities",
            "List entities with their id, classname, targetname, origin and brush count, and any other keys \
             asked for. Includes the world. The filters narrow each other down: by class, by name, by the \
             values of keys, by place and by the selection. With summary, how many entities of each class \
             there are instead, for a first look at a map.",
            json!({
                "classname": {
                    "type": "string",
                    "description": "Only this classname; * stands for any text, as in trigger_* or *door*."
                },
                "targetname": { "type": "string", "description": "Only entities with this name; * stands for any text." },
                "where": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Only entities whose keys have these values, such as {\"model\": \"*oildrum*\"}; * stands for any text."
                },
                "box": {
                    "type": "object",
                    "properties": { "min": vec3, "max": vec3 },
                    "required": ["min", "max"],
                    "description": "Only entities inside this box, or with touching, entities that reach into it. Hidden entities are left out."
                },
                "touching": { "type": "boolean" },
                "selected_only": { "type": "boolean", "description": "Only selected entities." },
                "keys": { "type": "array", "items": { "type": "string" }, "description": "Keys to give for each entity, such as [\"model\", \"angles\"]." },
                "summary": { "type": "boolean", "description": "Count the entities by class instead of listing them." },
                "limit": { "type": "integer", "minimum": 1, "description": "Maximum entities to return; default 200." },
                "offset": { "type": "integer", "minimum": 0, "description": "How many matching entities to skip; default 0." }
            }),
            &[],
        ),
        tool(
            "get_entity",
            "Show every key, output connection and brush id of one entity. For a func_instance, also the              maps it reads and how many brushes, entities and lights it places, which the views show and              light but which are not part of the open map.",
            json!({ "id": id }),
            &["id"],
        ),
        tool(
            "set_entity_key",
            "Set a key on an entity, adding it if missing. Undoable. A value is one line of text: line breaks in \
             it become spaces and quotation marks become apostrophes, as a map file cannot hold them. Keys that \
             show several lines, such as an editor_text message, take a backslash and an n for a line break.",
            json!({ "id": id, "key": { "type": "string" }, "value": { "type": "string" } }),
            &["id", "key", "value"],
        ),
        tool(
            "remove_entity_key",
            "Remove a key from an entity. Undoable.",
            json!({ "id": id, "key": { "type": "string" } }),
            &["id", "key"],
        ),
        tool(
            "get_selection",
            "List what is selected and the selection's bounds. World brushes are selected one by one; \
             entities are selected whole. Up to 100 ids of a kind come as solids and entities; more come as \
             solid_ranges and entity_ranges, where a number is one id and [first, last] a run of ids, or are \
             left out when even that would be long: list_entities and list_solids page through them with \
             selected_only.",
            json!({}),
            &[],
        ),
        tool(
            "select",
            "Change the selection: by ids, by what objects are and where they are, or all at once. Unknown \
             ids are ignored. classname, material and box narrow each other down, so classname prop_static \
             with a box selects the static props in that box; what they find is combined with the ids given \
             and with the current selection as mode says. Answers like get_selection.",
            json!({
                "solids": { "type": "array", "items": { "type": "integer" }, "description": "World brush ids." },
                "entities": { "type": "array", "items": { "type": "integer" }, "description": "Entity ids." },
                "all": { "type": "boolean", "description": "Everything that is not hidden, as Hammer's Select All." },
                "classname": { "type": "string", "description": "Entities of this class; * stands for any text, as in prop_*." },
                "material": { "type": "string", "description": "Brushes, and brush entities, with a face of this material; * stands for any text, as in tools/*." },
                "box": {
                    "type": "object",
                    "properties": { "min": vec3, "max": vec3 },
                    "required": ["min", "max"],
                    "description": "Objects inside this box, or with touching, objects that reach into it."
                },
                "touching": { "type": "boolean" },
                "user_selection": {
                    "type": "boolean",
                    "description": "Also what the user has selected in the window, as get_user_view lists it. Needs your tab to be the one the window shows."
                },
                "mode": {
                    "type": "string",
                    "enum": ["replace", "add", "remove", "toggle"],
                    "description": "How to combine with the current selection; default replace."
                }
            }),
            &[],
        ),
        tool("clear_selection", "Deselect everything.", json!({}), &[]),
        tool(
            "move_selection",
            "Move the selection with texture lock. Entity origins move too, and while texture lock is on, so do \
             overlays whose faces are all on the moved brushes. Undoable.",
            json!({ "offset": vec3 }),
            &["offset"],
        ),
        tool(
            "clone_selection",
            "Copy the selection with fresh ids, move the copies by offset and select them, like Shift-dragging \
             in Hammer. An overlay cloned with its brushes lists the clones' faces in sides. Undoable.",
            json!({ "offset": vec3 }),
            &["offset"],
        ),
        tool(
            "props_to_brushes",
            "Mesh to Geometry: rebuild the selected props as brushes with the current material, then select the \
             new brushes. shape \"collision\" uses each prop's collision model (.phy), one brush per convex \
             piece; \"mesh\" splits the visual mesh into nearly convex parts, closer to how the prop looks but \
             with more brushes. Brushes go into a func_detail per prop unless detail is false, and the props are \
             removed unless keep_props is true. Undoable.",
            json!({
                "shape": { "type": "string", "enum": ["collision", "mesh"] },
                "detail": { "type": "boolean" },
                "keep_props": { "type": "boolean" }
            }),
            &["shape"],
        ),
        tool(
            "propper",
            "Propper: turn the selected brushes, displacements and props into compiled models, as Hammer++'s \
             Propper++ does. Each group or brush entity of the selection becomes one model, and so does each \
             object in neither; group the selection first for a single model. Writes a QC, a reference SMD and \
             a collision SMD into source_dir and model versions of the brush materials into material_dir, runs \
             StudioMDL, then puts an entity with the model where the geometry was and keeps the geometry in the \
             hidden Propper VisGroup, as one undo step. Every setting but model is optional and starts as in the \
             Propper window; $vmf in a path stands for the map's name. Needs a game folder and StudioMDL, and \
             writes into the game folder. Returns each model's path, triangle count and collision pieces, notes \
             on what went wrong and the compiler's last lines.",
            json!({
                "model": { "type": "string", "description": "Model path and name under models/, without .mdl, such as propper/mychair." },
                "compile": { "type": "boolean", "description": "False only writes the files, to edit them before compiling." },
                "suffix_existing": { "type": "boolean", "description": "Name the model _0, _1 and so on instead of writing over one of that name. Default true." },
                "source_dir": { "type": "string" },
                "material_dir": { "type": "string" },
                "physics": { "type": "string", "description": "A targetname whose brushes are the collision, \"$self\" (default) or \"\" for none." },
                "classname": { "type": "string" },
                "surfaceprop": { "type": "string" },
                "prop_data": { "type": "string", "description": "For a prop_physics classname: the prop data base, such as Wooden.Medium; picked by the surface property when left out." },
                "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                "mass": { "type": "number" },
                "smoothing": { "type": "number", "description": "Degrees; 0 keeps brush faces flat." },
                "origin": { "type": "string", "enum": ["auto", "center", "base", "map", "point"] },
                "origin_point": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "A point in the map to put the model's origin at; giving it sets origin to point." },
                "relocate_materials": { "type": "boolean" },
                "rename_shaders": { "type": "boolean" },
                "remove_bump": { "type": "boolean" },
                "concave": { "type": "boolean" },
                "remove_bad_faces": { "type": "boolean" },
                "skip_nodraw": { "type": "boolean" },
                "create_entity": { "type": "boolean" },
                "move_to_visgroup": { "type": "boolean", "description": "False deletes the geometry once the model has taken its place." },
                "cast_texture_shadows": { "type": "boolean" },
                "displacement_collision": { "type": "boolean" },
                "keep_lods": { "type": "boolean", "description": "Keep the levels of detail of the props that go into the model. Default true." },
                "bake_decals": { "type": "boolean", "description": "Bake the overlays and decals lying on the model's brushes into it, selected or not: painted into the atlas, or drawn just above the faces without one. Default true." },
                "subdivide": { "type": "boolean", "description": "Split triangles until no edge is longer than subdivide_size, so large faces get vertices for per-vertex lighting and small ones stay as they are." },
                "subdivide_size": { "type": "number", "description": "The longest edge kept, in units; default 64." },
                "atlas": { "type": "boolean", "description": "Bake every material of the model into one texture with texture coordinates of its own, so it takes one draw call and VRAD can light it with a lightmap. Displacements that blend two or four textures are baked in mixed; without an atlas they show their first texture alone. Leaves out levels of detail and skins." },
                "atlas_width": { "type": "integer", "description": "A power of two; default 1024." },
                "atlas_height": { "type": "integer", "description": "A power of two; default 1024." },
                "atlas_format": { "type": "string", "enum": ["dxt1", "dxt5", "rgb888", "rgba8888"], "description": "dxt5 and rgba8888 keep alpha. Default dxt1." },
                "atlas_padding": { "type": "integer", "description": "Pixels between the pieces of the atlas; default 4." },
                "atlas_bilinear": { "type": "boolean" },
                "atlas_old_algorithm": { "type": "boolean", "description": "Lay pieces out as their textures are instead of at an even texel size." },
                "ao": { "type": "boolean", "description": "Bake ambient occlusion onto the atlas, darkening the model's creases and corners. Needs atlas. The call waits for the bake, which takes longer the more samples and the larger the atlas." },
                "ao_samples": { "type": "integer", "description": "Rays cast from each texel; default 64." },
                "ao_radius": { "type": "number", "description": "How far, in units, the model shades itself; default 64." },
                "ao_margin": { "type": "integer", "description": "Texels the shading is carried past the pieces' edges; default 2." },
                "ao_opacity": { "type": "number", "description": "How much of the shading shows, from 0 to 1; default 0.8." },
                "ao_texture": { "type": "boolean", "description": "Also save the shading as a texture of its own, beside the atlas with _ao." },
                "skins": {
                    "type": "array",
                    "description": "The model's extra skins, after the one it is built with: each an object from a material the model uses to the material that skin shows instead, such as {\"brick/brickfloor001a\": \"brick/brickwall001a\"}.",
                    "items": { "type": "object", "additionalProperties": { "type": "string" } }
                }
            }),
            &["model"],
        ),
        tool(
            "export_selection",
            "Export Selection: write the selected brushes, displacements and prop models as a glTF 2.0 file for \
             a modelling program or another engine, as one mesh with a primitive per material, textured as the \
             3D view shows it, except that displacements that blend textures come with their first one \
             alone. A path ending .glb gives one binary file; .gltf gives text with a .bin and a \
             folder of PNG textures beside it. Y is up in the file. Textures are written unless textures is \
             false, units are scaled to metres (0.01905 a unit) unless metres is false, and origin says where \
             the model's origin is: \"center\", the middle of the geometry's box (the default), \"base\", the \
             middle of the box's bottom so the model stands on the ground, or \"map\", which keeps map \
             positions. Changes nothing in the map.",
            json!({
                "origin": { "type": "string", "enum": ["center", "base", "map"] },
                "decals": { "type": "boolean", "description": "Take along the overlays and decals lying on the exported brushes, selected or not. Default true." },
                "path": { "type": "string", "description": "Absolute path of the file, ending .glb or .gltf." },
                "textures": { "type": "boolean" },
                "metres": { "type": "boolean" }
            }),
            &["path"],
        ),
        tool(
            "copy_selection",
            "Copy the selected brushes and entities to Mallet's clipboard, like Ctrl+C in Hammer. The clipboard \
             belongs to no tab, so the objects paste into any open map; they also go on the system clipboard as \
             VMF text.",
            json!({}),
            &[],
        ),
        tool(
            "cut_selection",
            "Copy the selection to the clipboard, then delete it, like Ctrl+X in Hammer. Undoable.",
            json!({}),
            &[],
        ),
        tool(
            "paste",
            "Paste the clipboard into the open map with fresh ids and select the copies, as one undoable step. \
             With no options this is Hammer's Paste: one copy. The other options are Hammer's Paste Special: \
             copies, each moved by offset and turned by rotation (degrees about X, Y, Z) more than the one \
             before, around the copies' centre or, with around_pivot, the pivot placed when they were copied; \
             prefix and suffix for entity names; unique_names numbers names no other entity has, with outputs \
             between pasted entities following; group puts each copy in a group of its own. An overlay pasted \
             with its brushes lists the pasted faces in sides; faces that were not pasted leave the list.",
            json!({
                "at": { "description": "\"original\" (default): where the objects were copied from; \"cursor\": \
                    under the mouse in a 2D view, or the middle of the 2D view used last, snapped to the grid; or \
                    [x, y, z] to centre the first copy's start there." },
                "copies": { "type": "integer", "minimum": 1, "maximum": crate::editor::MAX_COPIES },
                "offset": vec3,
                "rotation": vec3,
                "around_pivot": { "type": "boolean" },
                "prefix": { "type": "string" },
                "suffix": { "type": "string" },
                "unique_names": { "type": "boolean" },
                "group": { "type": "boolean" }
            }),
            &[],
        ),
        tool(
            "resize_selection",
            "Stretch the selection so its bounding box becomes min..max, like dragging Hammer's selection \
             handles. Brushes scale along each axis; entity origins move proportionally; textures follow the \
             texture lock settings (by default they keep their scale, pinned at the box's minimum corner). \
             Undoable.",
            json!({ "min": vec3, "max": vec3 }),
            &["min", "max"],
        ),
        tool(
            "transform_selection",
            "Scale, then rotate, then move the selection as one undoable step, like Hammer's Transform dialog \
             (Ctrl+M). rotate is degrees about X, then Y, then Z; scale is a factor per axis (negative mirrors); \
             both work around pivot: \"center\" of the selection (default), \"pivot\" placed with set_pivot, \
             \"origin\", or a point. Rotations and mirrors turn entity angles too. texture_lock and \
             texture_scale_lock default to the toolbar's settings.",
            json!({
                "rotate": vec3,
                "scale": vec3,
                "move": vec3,
                "pivot": { "description": "\"center\", \"pivot\", \"origin\" or [x, y, z]." },
                "texture_lock": { "type": "boolean" },
                "texture_scale_lock": { "type": "boolean" }
            }),
            &[],
        ),
        tool(
            "flip_selection",
            "Mirror the selection along a world axis through its centre, like Hammer's Flip Objects. Entity \
             angles are mirrored too. Undoable.",
            json!({ "axis": { "type": "string", "enum": ["x", "y", "z"] } }),
            &["axis"],
        ),
        tool(
            "snap_selection_to_grid",
            "Move the selection so its bounds' minimum corner lands on the grid (Ctrl+B), or each selected \
             object on its own with individually (Ctrl+Shift+B). Undoable.",
            json!({ "individually": { "type": "boolean" } }),
            &[],
        ),
        tool(
            "align_selection",
            "Line every selected object up with the minimum or maximum side of the selection's bounds along a \
             world axis, like Hammer's Align Objects. Undoable.",
            json!({
                "axis": { "type": "string", "enum": ["x", "y", "z"] },
                "side": { "type": "string", "enum": ["min", "max"] }
            }),
            &["axis", "side"],
        ),
        tool(
            "set_pivot",
            "Place the pivot that rotations, the rotation handles and the 3D gizmo turn around, or pass no point \
             to put it back at the selection's centre. Changing the selection resets it.",
            json!({ "point": vec3 }),
            &[],
        ),
        tool(
            "delete_selection",
            "Delete the selected brushes and entities. Undoable.",
            json!({}),
            &[]
        ),
        tool(
            "tie_to_entity",
            "Hammer's Tie to Entity (Ctrl+T): make the selected world brushes, and the brushes of selected brush \
             entities, into one new brush entity of classname (func_detail unless given) with the class's \
             default keyvalues, or with into, add them to that brush entity instead. A selected brush that belongs to a brush entity leaves it for the new one. Emptied entities are \
             removed. Selects the entity. Undoable. Returns its id.",
            json!({
                "classname": { "type": "string", "description": "Class of the new entity, such as func_door; default func_detail." },
                "into": { "type": "integer", "description": "Id of a brush entity to add the brushes to instead of making a new one." }
            }),
            &[],
        ),
        tool(
            "group_selection",
            "Hammer's Group (Ctrl+G): put the selected brushes and entities in a new group, so clicking one in \
             Groups selection mode selects them all. Undoable.",
            json!({}),
            &[],
        ),
        tool(
            "ungroup_selection",
            "Hammer's Ungroup (Ctrl+U): break up every group the selection is in. Undoable.",
            json!({}),
            &[],
        ),
        tool(
            "check_for_problems",
            "Hammer's Check for Problems (Alt+P): a missing player start, entities with no class or a class the \
             game data does not know, brush entities with no brushes, invalid brushes, outputs, keys and \
             parents naming entities that do not exist, unused \
             keyvalues, line breaks and quotation marks in keys, values and outputs, which can stop VBSP reading the \
             map (fix takes them out), lightmap scales of 0, displacements whose lightmaps are more than 125 luxels a side \
             at their luxel scale (fix gives each the finest scale that fits), brushes whose corners saved for \
             Hammer++ are not where the brush is (fix takes the corners out) and duplicate ids. It also finds props whose class loses their \
             model in the map compiler or in game, such as a model with prop data on a prop_static, and says \
             why. For particle systems, the instances' too, it finds an info_particle_system with no effect or \
             one no file has, control points naming nothing, files the game will not load for this map (fix \
             lists them in maps/<map>_particles.txt, which undo leaves as it is) and files that manifest \
             lists but that do not exist. With fix, also fixes the ones that can be fixed (as one undo step) and checks again; a prop \
             with the wrong class is given the class its entry names under fix, such as prop_dynamic_override.",
            json!({ "fix": { "type": "boolean", "description": "Fix what can be fixed first." } }),
            &[],
        ),
        tool(
            "carve",
            "Hammer's Carve (Ctrl+Shift+C): cut the shape of the selected brushes out of every other brush they \
             overlap, in the world and in brush entities. Each brush is left as slabs beyond the carver's bounds and one \
             convex piece per carving face around the hole. New faces take the carving face's material. With \
             props selected and no brushes, the props carve as carve_with_props does. Undoable.",
            json!({}),
            &[],
        ),
        tool(
            "carve_with_props",
            "Carve with Props: cut a hole that fits each selected prop into the brushes it reaches into, such as \
             a doorway for a door or an opening for a window. The props stay in the map and stay selected. With \
             brushes selected as well, only those are cut. shape \"box\" (the default) cuts the box around the \
             model, grown by padding units on every side and, unless snap is false, with its sides moved onto \
             grid lines within 2 units of them (of the grid, or of finer halves of it down to whole units) when \
             Snap to Grid is on and the prop is not turned off the grid's axes; \
             \"collision\" cuts the collision model (.phy), as for a pipe. Unless through is false, the cut is \
             carried on through each brush, up to 64 units either way, so a thin door opens a doorway in a \
             thicker wall: a flat prop cuts along its own thin direction, any other where the brush is \
             thinnest, and one already passing through is cut as it stands. With through false it leaves a \
             pocket the size of the prop. A brush the prop reaches less than a unit into, such as the floor \
             under a door, is left whole. Cut faces take the material of the brush they are cut into. Undoable.",
            json!({
                "shape": { "type": "string", "enum": ["box", "collision"] },
                "through": { "type": "boolean" },
                "snap": { "type": "boolean" },
                "padding": { "type": "number", "description": "Units the box is grown by on every side; default 0." }
            }),
            &[],
        ),
        tool(
            "make_hollow",
            "Hammer's Make Hollow: turn every selected brush into one wall per face, thickness units deep \
             (default 32), around the space it filled, or outside it when thickness is negative. The walls of \
             a world brush are grouped, as in Hammer, and selected. Undoable.",
            json!({ "thickness": { "type": "number", "description": "Wall width in units; negative builds the walls outside." } }),
            &[],
        ),
        tool(
            "merge_brushes",
            "Merge Brushes (Ctrl+Shift+M): join the selected brushes, world brushes or the brushes of one brush              entity, into one. With mode exact (the default) they must fill a convex shape together, such as              two boxes side by side; faces keep their materials and texture alignment, faces in one plane become              one, and overlays follow them. Brushes that do not form a convex shape fail with a message saying              how much space their convex hull would add. Mode hull wraps them in one convex brush, as a convex              collision hull, filling the gaps with the material most of their faces use. Mode parts merges only              the groups of brushes that form convex shapes and leaves the rest. Brushes with displacements are              refused. The result is selected. Undoable.",
            json!({ "mode": { "type": "string", "enum": ["exact", "parts", "hull"] } }),
            &[],
        ),
        tool(
            "move_to_world",
            "Hammer's Move to World (Ctrl+Shift+W): put the brushes of the selected brush entities back into the \
             world and remove those entities. Selects the brushes. Undoable.",
            json!({}),
            &[],
        ),
        tool(
            "hide_selection",
            "Hide the selected brushes and entities, as Hammer's Hide Selection does. Hidden objects leave \
             the views and the selection until show_all_hidden. Undoable.",
            json!({}),
            &[]
        ),
        tool(
            "hide_unselected",
            "Hide every brush and entity that is not selected, as Hammer's Hide Unselected does. Undoable.",
            json!({}),
            &[]
        ),
        tool(
            "show_all_hidden",
            "Show every brush and entity QuickHide hid again, as Hammer's Unhide QuickHide Objects does. Objects \
             a VisGroup hides stay hidden: show those with set_visgroup_visible. Undoable.",
            json!({}),
            &[]
        ),
        tool(
            "list_visgroups",
            "List the map's VisGroups, Hammer's named sets of objects that show and hide together: the user's \
             groups (id, name, colour, nesting depth, member count and whether they show) and the automatic \
             groups Mallet fills by what objects are (such as lights, props or tool brushes), plus how many \
             objects QuickHide hides.",
            json!({}),
            &[]
        ),
        tool(
            "create_visgroup",
            "Create a VisGroup, by default from the selected brushes and entities, which leave their other \
             VisGroups. Undoable. Returns the new group's id.",
            json!({
                "name": { "type": "string", "description": "Name of the group; default is VisGroup and its number." },
                "color": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3, "description": "Red, green and blue from 0 to 255 for an empty group; a group made from the selection picks its own." },
                "empty": { "type": "boolean", "description": "Create the group without members. Default false." },
                "hide": { "type": "boolean", "description": "Hide the group once the selection is in it. Default false." }
            }),
            &[]
        ),
        tool(
            "move_selection_to_visgroup",
            "Hammer's Move Selection to VisGroup: put the selected brushes and entities in a VisGroup, or take \
             them out of it with remove. Undoable.",
            json!({
                "id": { "type": "integer", "description": "The VisGroup's id, from list_visgroups." },
                "keep_others": { "type": "boolean", "description": "Keep the objects in their other VisGroups too. Default false." },
                "hide": { "type": "boolean", "description": "Hide the objects once they are in the group. Default false." },
                "remove": { "type": "boolean", "description": "Take the selection out of the group instead. Default false." }
            }),
            &["id"]
        ),
        tool(
            "set_visgroup_visible",
            "Show or hide a VisGroup and the groups nested in it, or one of the automatic groups. With neither \
             id nor auto, visible true shows every VisGroup again. Hidden objects stay in the map and leave the \
             views and the selection. Undoable.",
            json!({
                "id": { "type": "integer", "description": "A user VisGroup's id, from list_visgroups." },
                "auto": { "type": "string", "description": "An automatic group's key, from list_visgroups, such as lights, props or tool_brushes." },
                "visible": { "type": "boolean", "description": "true to show, false to hide." }
            }),
            &["visible"]
        ),
        tool(
            "edit_visgroup",
            "Rename or recolour a VisGroup. Its members take the new colour. Undoable.",
            json!({
                "id": { "type": "integer", "description": "The VisGroup's id, from list_visgroups." },
                "name": { "type": "string", "description": "New name." },
                "color": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3, "description": "Red, green and blue from 0 to 255." }
            }),
            &["id"]
        ),
        tool(
            "delete_visgroup",
            "Remove a VisGroup and the groups nested in it. Their objects stay in the map and show again when \
             no other group holds them. With purge_empty, remove every VisGroup without objects instead. Undoable.",
            json!({
                "id": { "type": "integer", "description": "The VisGroup's id, from list_visgroups." },
                "purge_empty": { "type": "boolean", "description": "Remove every empty VisGroup; id is not needed. Default false." }
            }),
            &[]
        ),
        tool(
            "select_visgroup",
            "Select the members of a VisGroup, or of an automatic group, that are not hidden, as Hammer's Mark \
             button does.",
            json!({
                "id": { "type": "integer", "description": "A user VisGroup's id, from list_visgroups." },
                "auto": { "type": "string", "description": "An automatic group's key, from list_visgroups." }
            }),
            &[]
        ),
        tool(
            "create_block",
            "Create a brush in the world filling the box between two corners, like the Block tool, and select \
             it: a box, or one of Hammer's primitives (a wedge rising to the north, or an upright cylinder, \
             spike or sphere with faces sides around). side_materials gives faces their own material by the \
             way they face, so a floor is one call: material tools/toolsnodraw with side_materials \
             {\"top\": ...}. Undoable as one step. Returns the new brush id.",
            json!({
                "min": vec3,
                "max": vec3,
                "material": { "type": "string", "description": "Material for every face; default is the editor's current material." },
                "side_materials": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Materials for the faces that face a way: top (+Z), bottom (-Z), north (+Y), south (-Y), east (+X), west (-X), or sides for all four of the last. A slanted face counts by the way it faces most."
                },
                "shape": { "type": "string", "enum": ["block", "wedge", "cylinder", "spike", "sphere"], "description": "Default block." },
                "faces": { "type": "integer", "minimum": 3, "maximum": 100, "description": "Sides around a cylinder, spike or sphere; default the Block tool's." }
            }),
            &["min", "max"],
        ),
        tool(
            "create_arch",
            "Create an arch in the box between two corners, as Hammer's Arch Properties dialog does: sides \
             brushes around the ellipse filling the box from above, wall_width thick, going arc degrees round \
             from start_angle (counter-clockwise from east), each piece add_height higher than the last. The \
             pieces are grouped and selected. Undoable. Returns their ids.",
            json!({
                "min": vec3,
                "max": vec3,
                "material": { "type": "string", "description": "Material for every face; default is the editor's current material." },
                "wall_width": { "type": "number", "description": "Default 32." },
                "sides": { "type": "integer", "minimum": 3, "maximum": 100, "description": "Default 8." },
                "arc": { "type": "number", "minimum": 8, "maximum": 360, "description": "Degrees; default 360." },
                "start_angle": { "type": "number", "description": "Degrees; default 0." },
                "add_height": { "type": "number", "description": "Default 0." }
            }),
            &["min", "max"],
        ),
        tool(
            "clip_selection",
            "Cut the selected brushes, and the brushes of selected entities, along the plane through \
             three points, like the Clipping tool. The points are wound like a VMF side's plane: the \
             front is the side (a - b) x (c - b) points to. Brushes the plane misses are left alone. A \
             displaced face the plane cuts is fitted to each part, keeping its shape, as long as each part \
             has four corners; a brush whose cut would leave a displaced face with three or five corners is \
             skipped. The new faces get the editor's current material. Overlays on \
             cut faces follow them. Undoable as one step. Returns how many brushes were cut.",
            json!({
                "points": {
                    "type": "array",
                    "items": vec3,
                    "minItems": 3,
                    "maxItems": 3,
                    "description": "Three points on the clip plane."
                },
                "keep": {
                    "type": "string",
                    "enum": ["both", "front", "back"],
                    "description": "Which halves survive; default both, as two brushes."
                }
            }),
            &["points"],
        ),
        tool(
            "create_entity",
            "Create a point entity such as info_player_start or light at a position and select it. \
             Undoable. It gets an id and \"angles\" \"0 0 0\" unless keys override them. Returns the new \
             entity id.",
            json!({
                "classname": { "type": "string" },
                "origin": vec3,
                "keys": {
                    "type": "object",
                    "additionalProperties": { "type": "string" },
                    "description": "Extra keyvalues, such as {\"model\": \"models/props_c17/oildrum001.mdl\"}."
                }
            }),
            &["classname", "origin"],
        ),
        tool(
            "create_overlay",
            "Place an info_overlay, a picture such as a poster, stain or road marking, on a brush face and \
             select it. It is centred on point, pushed onto the face, upright on walls and with its top to the \
             north on floors. Its sides list the face and the faces in the same plane the picture reaches, and \
             its basis keys are filled in, so it compiles as placed. Moving, rotating or resizing the selection \
             carries overlays along. Undoable. Returns the new entity id and the sides it lists.",
            json!({
                "point": { "allOf": [vec3], "description": "Where the overlay's centre goes, on or near the face." },
                "side": { "type": "integer", "description": "Side id of the face, from get_faces or pick_face; default: the brush face nearest to point, within 8 units." },
                "material": { "type": "string", "description": "The overlay's material, such as decals/decal_posters001a; default is the editor's current material." },
                "size": { "allOf": [vec2], "description": "Width and height in units; default is the texture's size at 0.25 units per texel." }
            }),
            &["point"],
        ),
        tool(
            "create_decal",
            "Place an infodecal at a point on a brush face and select it. The game projects its texture onto \
             that face at the texture's own size, upright on walls. The face may be one a func_instance \
             places, such as a building's wall. Undoable. Returns the new entity id.",
            json!({
                "point": { "allOf": [vec3], "description": "A point on a brush face, or within 8 units of one." },
                "material": { "type": "string", "description": "The decal's texture, such as decals/decalgraffiti001c; default is the editor's current material." }
            }),
            &["point"],
        ),
        tool(
            "set_entity_outputs",
            "Replace all outputs (I/O connections) of an entity. Undoable. Each output fires `input` on the \
             entities named `target` when `output` happens.",
            json!({
                "id": id,
                "outputs": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "output": { "type": "string" },
                            "target": { "type": "string" },
                            "input": { "type": "string" },
                            "parameter": { "type": "string" },
                            "delay": { "type": "number" },
                            "refires": { "type": "integer", "description": "-1 (default) fires every time." }
                        },
                        "required": ["output", "target", "input"]
                    }
                }
            }),
            &["id", "outputs"],
        ),
        tool(
            "add_entity_outputs",
            "Add outputs (I/O connections) to an entity, keeping the ones it has. Undoable. Returns all of the              entity's outputs with the entities each reaches and anything wrong with it, such as a target no              entity has, an input the target's class does not take or a parameter of the wrong type.",
            json!({
                "id": id,
                "outputs": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "output": { "type": "string" },
                            "target": { "type": "string", "description": "A targetname, a classname, either ending in * for any text, or a ! name such as !activator or !self." },
                            "input": { "type": "string" },
                            "parameter": { "type": "string", "description": "Leave out to pass the value the output carries, if any." },
                            "delay": { "type": "number" },
                            "refires": { "type": "integer", "description": "-1 (default) fires every time, 1 once." }
                        },
                        "required": ["output", "target", "input"]
                    }
                }
            }),
            &["id", "outputs"],
        ),
        tool(
            "list_connections",
            "List the map's outputs (I/O connections): for each, the entity that fires it, the target, input,              parameter, delay and refires, the ids of the entities it reaches, and any issues. Use it to read a              map's logic and to check it after wiring.",
            json!({
                "entity": { "type": "integer", "description": "Only outputs this entity fires or receives." },
                "filter": { "type": "string", "description": "Only outputs whose entity name, class, output, target, input or parameter holds this text." },
                "problems_only": { "type": "boolean", "description": "Only outputs with an issue." },
                "limit": { "type": "integer", "minimum": 1, "description": "Most outputs to return; default 200." }
            }),
            &[],
        ),
        tool(
            "describe_entity_class",
            "Describe an entity class from the loaded FGD files: its keyvalues with types, defaults, help and \
             choices, its spawnflags, inputs and outputs, and editor size, colour and model.",
            json!({ "classname": { "type": "string" } }),
            &["classname"],
        ),
        tool(
            "list_entity_classes",
            "List entity class names from the loaded FGD files.",
            json!({
                "kind": { "type": "string", "enum": ["point", "solid"], "description": "Default point." },
                "filter": { "type": "string", "description": "Only names containing this text." }
            }),
            &[],
        ),
        tool(
            "set_fgds",
            "Read entity classes from exactly these FGD files, in order, in place of the game's default FGD, and              remember the choice. To add to the game's classes, list its default FGD first (get_settings shows the              current list). An empty list goes back to the default. @include looks beside the file, then in the              game folder and the bin folders of the game and of the install its tools come from; one found              nowhere is left out and reported.",
            json!({ "paths": { "type": "array", "items": { "type": "string" } } }),
            &["paths"],
        ),
        tool(
            "get_settings",
            "Read Mallet Options: game and Steam folders, FGD files, compile tool paths (with the programs found \
             on this computer), compile behaviour, viewport options and colours, editing defaults, files, \
             autosave, the texture browser, the interface and the MCP server.",
            json!({}),
            &[],
        ),
        tool(
            "set_settings",
            "Change Mallet Options and save them. Pass only what changes, in the shape get_settings returns under \
             \"config\", e.g. {\"tools\": {\"sourcecubemap\": \"D:/scm/sourcecubemap.exe\"}} or \
             {\"view\": {\"camera_speed\": 600}}. A tool path of null means find it automatically. \
             {\"interface\": {\"viewports\": {\"panes\": [\"columns\", 0.6, 0, [\"rows\", 0.5, 1, 3]]}}} arranges the \
             window's viewports: a part is a slot number from 0 to 3, or a list of columns or rows, the share \
             the first part takes, and the two parts. Slots left out are closed. \
             {\"interface\": {\"docks\": {\"left\": [{\"tabs\": [\"selection\", \"texture\"]}]}}} arranges the parts of \
             the object panel (selection, texture, transform, new_objects, visgroups) and the dialogs \
             (properties, face_edit, entity_report, problems, logic, cordons, leak, edit_visgroups, propper, \
             compile, textures, models, sounds, soundscapes, skies, instances, options, transform_dialog, \
             paste_special, replace_textures, map_information, atlas_preview, update, about, run_map, \
             go_to_brush, go_to_coordinates, make_hollow, arch, merge_brushes, merge_vertices, \
             move_to_visgroup, tie_to_entity, close_unsaved, quit_unsaved, changed_on_disk, recovery): each \
             dock, left, right and bottom, is a list of groups, the tabs of a group share its place, floating lists the groups \
             in windows of their own and hidden the parts of the object panel not shown; pass all five lists \
             together. A dialog in no list has its own window, and compile, options and the browsers only go \
             in bottom or floating. A docked dialog shows while it is open, and a question that waits for an \
             answer comes to the front of its group. \
             {\"interface\": {\"panels\": {\"toolbar\": \"bottom\", \"tool_palette_floating\": true}}} moves the bars.",
            json!({ "settings": { "type": "object" } }),
            &["settings"],
        ),
        tool(
            "list_compile_presets",
            "List compile presets with their steps and options, and the command each enabled step would run for \
             the open map.",
            json!({}),
            &[],
        ),
        tool(
            "set_compile_preset",
            "Create or replace a compile preset (matched by name). Steps have kind (vbsp, vvis, vrad, vbspinfo, \
             source_cubemap, pack, repack, addons, copy_to_game, run_game, custom), enabled, options [{flag, value}], \
             extra_args, and for custom steps name, program, args and working_dir. Arguments may use {map}, {vmf}, \
             {bsp}, {mapdir}, {gamedir}, {gamemaps} and {bindir}. An addons step goes last and writes the map's \
             content as Workshop add-ons with a report, <map>_report.md; with -dryrun only the report.",
            json!({ "preset": { "type": "object" } }),
            &["preset"],
        ),
        tool(
            "delete_compile_preset",
            "Delete a compile preset by name.",
            json!({ "name": { "type": "string" } }),
            &["name"],
        ),
        tool(
            "compile_map",
            "Save the open map and compile it with a preset (default: the one used last). While another compile \
             runs, the map waits in the queue for its turn (state \"waiting\", with its place). Returns at once \
             with the plan and the compile's id, or waits up to wait_seconds for that compile to finish and \
             returns its result. Check on it with compile_status and its id. As with save_map, a \
             file another program changed is only replaced with overwrite set to true.",
            json!({
                "preset": { "type": "string" },
                "overwrite": { "type": "boolean", "description": "Save even over a version of the map's file that another program wrote, which is lost." },
                "wait_seconds": { "type": "number", "minimum": 0, "maximum": 3600 }
            }),
            &[],
        ),
        tool(
            "compile_status",
            "The running or last compile, or the one with an id: its map, each step's status and time, progress, \
             errors and warnings with the brush or position they name, whether the map leaked, and the last lines \
             of output. Also lists the compiles waiting in the queue and the ones that ended before.",
            json!({
                "id": { "type": "integer", "minimum": 1, "description": "The compile's id, from compile_map." },
                "lines": { "type": "integer", "minimum": 0, "description": "Output lines to include; default 40." }
            }),
            &[],
        ),
        tool(
            "cancel_compile",
            "Stop the running compile; the next one in the queue then starts. With id, stop that compile or take \
             it out of the queue. With all, stop the running one and empty the queue. The user's compiles are in \
             the same queue, so give the id of your own.",
            json!({
                "id": { "type": "integer", "minimum": 1, "description": "The compile's id, from compile_map." },
                "all": { "type": "boolean" }
            }),
            &[],
        ),
        tool(
            "show_compile",
            "Open or close the compile window (F9), optionally on a tab.",
            json!({
                "open": { "type": "boolean" },
                "tab": { "type": "string", "enum": ["steps", "output", "problems", "queue"] }
            }),
            &[],
        ),
        tool(
            "show_options",
            "Open or close Mallet Options, optionally on a section, or searching every setting for words.",
            json!({
                "open": { "type": "boolean" },
                "search": { "type": "string", "description": "Words to search the settings for; shows every matching setting across all sections." },
                "section": { "type": "string", "enum": ["game", "tools", "compiling", "viewports", "lighting", "sound", "colors", "editing", "files", "texture_browser", "interface", "keyboard", "agents"] }
            }),
            &[],
        ),
        tool(
            "list_materials",
            "List the game's materials, such as brick/brickwall001a, for the texture tool. Model, particle and \
             interface materials are left out unless all_folders is set.",
            json!({
                "filter": { "type": "string", "description": "Words that must all appear in the name. A word starting with ! must not appear." },
                "used_only": { "type": "boolean", "description": "Only materials the map's brushes use, with counts." },
                "all_folders": { "type": "boolean" },
                "limit": { "type": "integer", "minimum": 1, "description": "Default 200." }
            }),
            &[],
        ),
        tool(
            "get_faces",
            "Brush faces with their side id, material, normal, centre, texture axes, scale, shift, rotation and \
             lightmap scale. Pass solids or sides, or nothing for the faces the texture tool has selected.",
            json!({
                "solids": { "type": "array", "items": { "type": "integer" } },
                "sides": { "type": "array", "items": { "type": "integer" } }
            }),
            &[],
        ),
        tool(
            "select_faces",
            "Select brush faces for the texture tool, by side id or every face of some brushes. Switches to the \
             texture tool (Shift+A), which a tool that selects or works on objects leaves again.",
            json!({
                "sides": { "type": "array", "items": { "type": "integer" } },
                "solids": { "type": "array", "items": { "type": "integer" } },
                "mode": { "type": "string", "enum": ["replace", "add", "remove", "toggle"] }
            }),
            &[],
        ),
        tool(
            "pick_face",
            "The brush face under a point of the camera viewport, in pixels from its top-left corner, as a \
             screenshot of the camera shows it. Pass entities to pick that face for a keyvalue listing brush \
             faces, as the Pick button of Object Properties does: key is the side list, such as sides on \
             info_overlay or env_cubemap and sides2 on info_overlay_transition (default sides), and mode \
             replace (default) lists only this face, add or remove changes the list, and toggle takes it off \
             when every entity lists it and adds it otherwise. Picking for entities sees through entities, \
             props, overlays and decals. Undoable.",
            json!({
                "point": vec2,
                "entities": { "type": "array", "items": { "type": "integer" } },
                "key": { "type": "string" },
                "mode": { "type": "string", "enum": ["replace", "add", "remove", "toggle"] }
            }),
            &["point"],
        ),
        tool(
            "set_faces",
            "Change brush faces like Face Edit: material, scale, shift, rotation, lightmap scale (a \
             displacement never goes finer than the finest scale at which its lightmap fits in 125 luxels a \
             side, as in Hammer; the answer shows the scale it got), alignment to world or face, and justify (left, right, top, bottom, center, fit). Fit on a hotspot texture (one \
             whose VMT names a .rect file with %rectanglemap) fits each face into the rectangle closest to its proportions, then size, \
             as in Hammer++. Applies to the given sides, the selected faces, or every face of the selected \
             brushes. Undoable.",
            json!({
                "sides": { "type": "array", "items": { "type": "integer" } },
                "material": { "type": "string" },
                "scale": vec2,
                "shift": vec2,
                "rotation": { "type": "number" },
                "lightmap_scale": { "type": "integer", "minimum": 1 },
                "align": { "type": "string", "enum": ["world", "face"] },
                "justify": { "type": "string", "enum": ["left", "right", "top", "bottom", "center", "fit", "fit_width", "fit_height"] },
                "treat_as_one": { "type": "boolean", "description": "Justify the faces together." },
                "alternates": { "type": "boolean", "description": "With justify fit on a hotspot texture, use only its alternate rectangles." }
            }),
            &[],
        ),
        tool(
            "replace_material",
            "Replace one material with another on every brush face in the map, or only on the selected faces. \
             Undoable.",
            json!({
                "find": { "type": "string" },
                "replace": { "type": "string" },
                "selected_only": { "type": "boolean" }
            }),
            &["find", "replace"],
        ),
        tool(
            "create_displacement",
            "Hammer's Create from the Face Edit sheet's Displacement tab: make four-sided brush faces into flat \
             displacements of power 2, 3 or 4 (5, 9 or 17 vertices a side; default 3). The rest of a \
             displacement's brush is hidden, as the game leaves it out. A face that already is one starts over. \
             As in Hammer, a face whose lightmap would be more than 125 luxels a side at its lightmap scale \
             gets the finest scale at which it fits. Applies to the given sides, the selected faces, or every face of the selected brushes. Undoable.",
            json!({
                "sides": { "type": "array", "items": { "type": "integer" } },
                "power": { "type": "integer", "minimum": 2, "maximum": 4 }
            }),
            &[],
        ),
        tool(
            "destroy_displacement",
            "Hammer's Destroy: turn displacements back into plain brush faces. Applies to the given sides, the \
             selected faces, or every face of the selected brushes. Undoable.",
            json!({ "sides": { "type": "array", "items": { "type": "integer" } } }),
            &[],
        ),
        tool(
            "get_displacement",
            "The displacements among the given sides, the selected faces, or every face of the selected brushes: \
             side and brush id, power, vertices a side, start position, elevation, collision flags, the face's \
             corners in row order, the box around the surface, the range of its alpha, and the vertices the \
             compiler collapses where it meets a neighbour of a lower power (collapsed, as indices, as Hammer's \
             Displacement Edge Collapse shows them). With vertices, also every vertex's position and alpha (0 \
             shows a blended material's first texture, 255 its second) and, for four-texture blends, its \
             texture weights, row by row: rows run from the first corner towards the second, each row towards \
             the fourth, and vertex index = row * size + column.",
            json!({
                "sides": { "type": "array", "items": { "type": "integer" } },
                "vertices": { "type": "boolean" }
            }),
            &[],
        ),
        tool(
            "paint_displacement",
            "Hammer's Paint Geometry and Paint Alpha: apply the brush at each point in turn, as one stroke that \
             undoes in one step. Paints only displacements among the given sides, the selected faces, or every \
             face of the selected brushes. Points are world positions, such as get_displacement gives; every \
             vertex within radius (default 64) of a point is painted, at full strength in the middle and fading \
             out with falloff soft (default), or evenly with hard. Mode geometry (default) moves vertices along \
             axis face_normal (default), x, y or z: effect raise (default) by distance (default 8; below zero \
             lowers), raise_to the given distance from the flat face, or smooth towards their neighbours; \
             autosew (default true) then joins the edges the painted displacements share. Mode alpha paints \
             the blend of a two-texture material: raise adds value (default 64; below zero takes away), \
             raise_to sets it, smooth evens it out; alpha runs from 0 to 255.",
            json!({
                "sides": { "type": "array", "items": { "type": "integer" } },
                "points": { "type": "array", "items": vec3.clone(), "minItems": 1 },
                "mode": { "type": "string", "enum": ["geometry", "alpha"] },
                "effect": { "type": "string", "enum": ["raise", "raise_to", "smooth"] },
                "axis": { "type": "string", "enum": ["face_normal", "x", "y", "z"] },
                "distance": { "type": "number" },
                "value": { "type": "number" },
                "radius": { "type": "number", "exclusiveMinimum": 0 },
                "falloff": { "type": "string", "enum": ["soft", "hard"] },
                "autosew": { "type": "boolean" }
            }),
            &["points"],
        ),
        tool(
            "sculpt_displacement",
            "Hammer's Sculpt tool: a brush that is a circle on the camera viewport, dragged through points given \
             in pixels from its top-left corner as a screenshot of the camera shows them, as one stroke that \
             undoes in one step. Sculpts only displacements among the given sides, the selected faces, or every \
             face of the selected brushes. Tool push (default) moves the vertices under the brush along \
             direction, most in the middle: brush_center (default) follows the surface under the middle of the \
             brush, screen moves towards the camera, x, y or z along an axis; reverse pulls instead of pushing. \
             carve moves them by profile (heights from 0 to 1 at even steps across the stroke from its left \
             edge to its right; default a trench) along the stroke from point to point. smooth evens them out. \
             blend paints texture 1 to 4 of a four-texture blend material such as Lightmapped_4WayBlend by \
             amount percent a step (default 25), reverse taking it away. radius is in pixels (default 60); \
             distance is in units (default 8), or with offset_mode adaptive, percent of the brush's size in the \
             world; smoothing, falloff_position (default 25) and falloff_final (default 0) are percentages; \
             density attenuated moves each vertex once a stroke instead of every step; autosew (default true) \
             joins the edges sculpted displacements share.",
            json!({
                "sides": { "type": "array", "items": { "type": "integer" } },
                "points": { "type": "array", "items": vec2.clone(), "minItems": 1 },
                "tool": { "type": "string", "enum": ["push", "carve", "smooth", "blend"] },
                "radius": { "type": "number", "exclusiveMinimum": 0 },
                "direction": { "type": "string", "enum": ["brush_center", "screen", "x", "y", "z"] },
                "reverse": { "type": "boolean" },
                "offset_mode": { "type": "string", "enum": ["absolute", "adaptive"] },
                "distance": { "type": "number" },
                "percent": { "type": "number" },
                "smoothing": { "type": "number", "minimum": 0, "maximum": 100 },
                "density": { "type": "string", "enum": ["additive", "attenuated"] },
                "falloff_position": { "type": "number", "minimum": 0, "maximum": 100 },
                "falloff_final": { "type": "number", "minimum": 0, "maximum": 100 },
                "profile": { "type": "array", "items": { "type": "number" }, "minItems": 2 },
                "texture": { "type": "integer", "minimum": 1, "maximum": 4 },
                "amount": { "type": "number", "minimum": 0, "maximum": 100 },
                "autosew": { "type": "boolean" }
            }),
            &["points"],
        ),
        tool(
            "edit_displacements",
            "Hammer's other displacement tools, on the displacements among the given sides, the selected faces, \
             or every face of the selected brushes, as one undo step. sew joins the edges and corners they \
             share so no gaps open; select_adjacent adds every shown displacement that meets one of them, along \
             any of its four edges or at a corner, to the face selection (each call grows it by one ring); \
             subdivide rounds them off as one smooth surface (all must have one power); \
             noise raises every vertex by a smooth random amount from min (default 0) to max (default 16), \
             rougher as rockiness goes from 0 to 1 (default 0.5); invert_alpha swaps the two textures of a \
             blended material; elevation lifts them that far off their faces; scale multiplies how far every \
             vertex moves by factor; power gives them power 2, 3 or 4, keeping their shape; flags turns the \
             collision flags no_physics, no_hull and no_ray on (true) or off (false), leaving those not given \
             alone; reset_shape flattens them onto their faces, keeping their alpha; reset_alpha shows the \
             first texture all over again, keeping their shape; smooth smooths them as one surface across \
             the edges they share, strength 0 to 1 (default 0.5) a pass for passes passes (default 4), \
             keeping the outer edge of the selection in place; blend paints a texture where the surface is \
             steep (by slope, in degrees from level ground) or high (by height, in world units): nothing \
             below from, full strength from to on (to below from paints low or level ground instead), times \
             strength 0 to 1 (default 1), mixed into what is painted already. texture is first or second for \
             a two-texture blend material, or 1 to 4 for a four-texture blend such as Lightmapped_4WayBlend.",
            json!({
                "action": {
                    "type": "string",
                    "enum": [
                        "sew", "select_adjacent", "subdivide", "noise", "invert_alpha", "elevation", "scale", "power",
                        "flags", "reset_shape", "reset_alpha", "smooth", "blend"
                    ]
                },
                "sides": { "type": "array", "items": { "type": "integer" } },
                "min": { "type": "number" },
                "max": { "type": "number" },
                "rockiness": { "type": "number", "minimum": 0, "maximum": 1 },
                "elevation": { "type": "number" },
                "factor": { "type": "number" },
                "power": { "type": "integer", "minimum": 2, "maximum": 4 },
                "no_physics": { "type": "boolean" },
                "no_hull": { "type": "boolean" },
                "no_ray": { "type": "boolean" },
                "strength": { "type": "number", "minimum": 0, "maximum": 1 },
                "passes": { "type": "integer", "minimum": 1, "maximum": 64 },
                "by": { "type": "string", "enum": ["slope", "height"] },
                "from": { "type": "number" },
                "to": { "type": "number" },
                "texture": {
                    "description": "first or second for a two-texture blend, 1 to 4 for a four-texture blend; default second",
                    "type": ["string", "integer"]
                }
            }),
            &["action"],
        ),
        tool(
            "show_texture_browser",
            "Open or close the texture browser, optionally searching for something.",
            json!({ "open": { "type": "boolean" }, "filter": { "type": "string" } }),
            &[],
        ),
        tool(
            "show_model_browser",
            "Open or close the model browser, optionally searching for something. A model picked there goes on \
             the selected entities, or on new props when none is selected.",
            json!({ "open": { "type": "boolean" }, "filter": { "type": "string" } }),
            &[],
        ),
        tool(
            "show_sky_browser",
            "Open or close the sky browser, optionally searching for something. It lists the game's 2D skyboxes              with a live preview to look around in, and a sky picked there becomes the map's skyname.",
            json!({ "open": { "type": "boolean" }, "filter": { "type": "string" } }),
            &[],
        ),
        tool(
            "show_instance_browser",
            "Open or close the instance browser, optionally searching for something. It lists the maps a \
             func_instance can place, found where VBSP looks, with a wireframe preview, their contents and \
             $parameters. A map picked there goes on the selected func_instance entities, or on new ones \
             when none is selected.",
            json!({ "open": { "type": "boolean" }, "filter": { "type": "string" } }),
            &[],
        ),
        tool(
            "show_sound_browser",
            "Open or close the sound browser, optionally searching for something. It lists the game's sound              files and game sounds and plays them; a sound picked there goes on the selected ambient_generic              entities, or on new ones when none is selected.",
            json!({ "open": { "type": "boolean" }, "filter": { "type": "string" } }),
            &[],
        ),
        tool(
            "show_soundscape_browser",
            "Open or close the soundscape browser, optionally searching for something. A soundscape picked \
             there goes on the selected env_soundscape entities, or on new ones when none is selected.",
            json!({ "open": { "type": "boolean" }, "filter": { "type": "string" } }),
            &[],
        ),
        tool(
            "list_models",
            "List the game's models, such as models/props_c17/oildrum001.mdl, to use as an entity's model key.",
            json!({
                "filter": {
                    "type": "string",
                    "description": "Words that must all appear in the path. A word starting with ! must not appear."
                },
                "used_only": { "type": "boolean", "description": "Only models the map's entities use, with counts." },
                "limit": { "type": "integer", "minimum": 1, "description": "Default 200." }
            }),
            &[],
        ),
        tool(
            "list_recent_maps",
            "The maps opened or saved lately, the latest first, as File > Recent Maps lists them. Open one \
             with open_map.",
            json!({}),
            &[],
        ),
        tool(
            "show_about",
            "Open or close Help > About Mallet.",
            json!({ "open": { "type": "boolean" } }),
            &[],
        ),
        tool(
            "load_pointfile",
            "Show a VBSP leak line (.lin) in the views and move the camera to the hole it leaks through. \
             Defaults to the open map's. Returns the entity that leaks, the hole and the brushes around it.",
            json!({ "path": { "type": "string" } }),
            &[],
        ),
        tool("clear_pointfile", "Hide the leak line.", json!({}), &[]),
        tool(
            "load_portal_file",
            "Outline the portals of a VBSP portal file (.prt) in the views, as Map > Load Portal File does. \
             Defaults to the open map's, which VBSP writes when the map does not leak. Returns how many \
             portals and visleaves it has and the 512-unit areas with the most portals, where func_detail \
             most helps vis.",
            json!({ "path": { "type": "string" } }),
            &[],
        ),
        tool("clear_portal_file", "Hide the portals.", json!({}), &[]),
        tool(
            "check_for_leaks",
            "Run VBSP alone on a copy of the map as it is now, saved or not, as Map > Check for Leaks does. \
             It takes seconds; read compile_status until it ends. A leak loads its line; load_pointfile then \
             reports the entity, the hole and the brushes around it.",
            json!({}),
            &[],
        ),
        tool(
            "show_properties",
            "Open or close the Object Properties window for the current selection, as Alt+Enter does.",
            json!({
                "open": { "type": "boolean", "description": "Default true." },
                "tab": { "type": "string", "enum": ["keyvalues", "outputs", "inputs", "flags", "model", "visgroups"] }
            }),
            &[],
        ),
        tool(
            "send_input",
            "Feed keyboard and mouse input to the editor window, frame by frame, as if a user did it, then \
             wait until it has been handled. Use it to test tools and shortcuts. The window must not be \
             minimized. Each action is one of: {\"key\": \"Enter\"} using egui key names such as A, Enter, \
             Escape, Delete, OpenBracket; {\"click\": [x, y]}; {\"drag\": [[x1, y1], [x2, y2]]}. Clicks and \
             drags need \"viewport\" (camera, top, front, side or window); in 2D views coordinates are world \
             units on the view's axes, in the camera view they are pixels from its top-left corner, and for \
             window they are pixels of a window screenshot, to reach menus, panels and dialogs. Any action may add \
             \"modifiers\" (ctrl, shift, alt) and clicks and drags may add \"button\" (primary, secondary, middle). \
             {\"move\": [x, y]} puts the pointer somewhere without pressing anything and leaves it there, to see what \
             the editor shows under a resting mouse in a window screenshot taken next.",
            json!({
                "actions": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "key": { "type": "string" },
                            "hold_frames": { "type": "integer", "minimum": 1, "description": "Frames to hold the key before releasing it; default 1." },
                            "modifier_frames": { "type": "integer", "minimum": 1, "description": "Frames the modifiers stay held, to let go of them before the key; default until the key is released." },
                            "click": vec2,
                            "move": vec2,
                            "drag": { "type": "array", "items": vec2, "minItems": 2, "maxItems": 2 },
                            "viewport": { "type": "string", "enum": ["camera", "top", "front", "side", "window"] },
                            "modifiers": { "type": "array", "items": { "type": "string", "enum": ["ctrl", "shift", "alt"] } },
                            "button": { "type": "string", "enum": ["primary", "secondary", "middle"] }
                        }
                    }
                }
            }),
            &["actions"],
        ),
        tool(
            "undo",
            "Undo the last edit, whether it was made by hand or by a tool.",
            json!({}),
            &[]
        ),
        tool("redo", "Redo the last undone edit.", json!({}), &[]),
        tool(
            "set_grid",
            "Set the grid size in world units, and turn snapping to the grid (Hammer's Snap to Grid, \
             Shift+W), drawing it in the 2D views (Show Grid, Shift+R) and drawing it on brush faces in the 3D \
             views (Show 3D Grid, P) on or off. The 3D grid shows in screenshots of the camera, so switch it off \
             again before taking pictures of how a map looks.",
            json!({
                "size": { "type": "number", "description": "A power of two from 1 to 512." },
                "snap": { "type": "boolean", "description": "Whether drags and new points snap to the grid." },
                "show": { "type": "boolean", "description": "Whether the 2D views draw the grid." },
                "show_3d": {
                    "type": "boolean",
                    "description": "Whether the 3D views draw the grid on brush faces, in the textured, shaded and \
                                    lighting views."
                }
            }),
            &[],
        ),
        tool(
            "set_cordon",
            "Add, change or remove one of the map's cordons, Hammer's boxes that limit a compile to the brushes and \
             entities that reach inside one of them, sealed by skybox brushes so the cut does not leak. A map may \
             hold several cordons, each with a name and its own switch, under one switch for all of them. While any \
             is in effect, everything outside all of them is also hidden from the views and from picking, in the \
             user's window too. A cordon is named by \"index\", its place in the list get_status reports; without \
             one the call changes the picked cordon, and makes the map's first when it has none. Give \"min\" and \
             \"max\" to place its box, \"name\" to rename it and \"active\" to switch it on or off; switching one \
             on switches cordons on as well unless \"enabled\" says otherwise. \"add\": true makes a new cordon \
             instead, a 2048 unit cube around the origin unless a box is given, and \"remove\": true removes one. \
             \"enabled\" switches all cordons on or off. One undo step. Finish a map with cordons off: a cordoned \
             compile hides leaks outside the boxes.",
            json!({
                "index": { "type": "integer", "minimum": 0, "description": "The cordon's place in the list. Omit for the picked cordon." },
                "name": { "type": "string", "description": "The name the cordon is listed under." },
                "active": { "type": "boolean", "description": "Whether this cordon takes part in compiles." },
                "min": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "The box's smallest corner, [x, y, z]." },
                "max": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "The box's largest corner, [x, y, z]." },
                "add": { "type": "boolean", "description": "Add a new cordon with what is given instead of changing one." },
                "remove": { "type": "boolean", "description": "Remove the cordon." },
                "enabled": { "type": "boolean", "description": "Whether cordons are switched on for the map." }
            }),
            &[],
        ),
        tool(
            "center_views",
            "Fit the whole map into the three 2D views and move the 3D camera back until the map is in view.",
            json!({}),
            &[],
        ),
        tool(
            "set_camera",
            "Move or aim the 3D camera. Source coordinates: Z is up, yaw 0 looks along +X, positive pitch looks up.",
            json!({
                "position": vec3,
                "yaw": { "type": "number", "description": "Degrees." },
                "pitch": { "type": "number", "description": "Degrees, clamped to -90..90." },
                "look_at": { "allOf": [vec3], "description": "Aim at this point after moving; overrides yaw and pitch." },
                "draw_distance": { "type": "number", "description": "How far the 3D view draws the map, like Hammer's back clipping plane; default 5000. The 3D skybox shows whatever it is." }
            }),
            &[],
        ),
        tool(
            "set_view_2d",
            "Pan or zoom one 2D view. Top shows X/Y, front shows Y/Z, side shows X/Z.",
            json!({
                "view": { "type": "string", "enum": ["top", "front", "side"] },
                "center": { "allOf": [vec2], "description": "World position at the view centre, in the view's two axes." },
                "pixels_per_unit": { "type": "number", "description": "Zoom; 1 means one pixel per world unit." }
            }),
            &["view"],
        ),
        tool(
            "set_viewport_type",
            "Change what one of the four viewport slots shows, like clicking its label. In your own view the \
             slots are 0 top-left, 1 top-right, 2 bottom-left, 3 bottom-right; in the window the user can split, \
             close and move viewports, so a slot of theirs may lie elsewhere or be closed. In the window each map \
             tab keeps its own 3D type (textured, shaded, wireframe or lighting) for a slot that shows the camera, \
             so this changes the tab on show only; a 2D type is the same in every tab. save_map keeps the window's 3D types for the \
             map in its file, never those of your own view, and opening the map brings them back. shaded is 3D Shaded Textured: textures darkened by which \
             way each face points, as strongly as \"view\": {\"shade_strength\"} in set_settings says. lighting is the 3D Lighting Preview: the map lit by its \
             lights with shadows, sky light, texture lights, the skybox and fog, set up in Mallet Options > \
             Lighting preview (get_settings and set_settings under \"lighting\").",
            json!({
                "slot": { "type": "integer", "minimum": 0, "maximum": 3 },
                "type": { "type": "string", "enum": ["textured", "shaded", "wireframe", "lighting", "top", "front", "side"] }
            }),
            &["slot", "type"],
        ),
        tool(
            "list_lights",
            "The open map's lighting as the lighting preview reads it, with VRAD's maths: every light entity's \
             class, id, kind, position, direction, colour and brightness for LDR and HDR compiles (1 shows a \
             texture at full brightness), falloff, how far it reaches, cone, appearance, and whether it starts \
             dark, casts shadows or is dynamic; light_environment's sky light, the fog, the sky, glows and \
             spotlight beams; the materials of the map that lights.rad makes texture lights; and what the \
             latest preview frame drew. With catalogue, also every lighting entity class Mallet knows.",
            json!({
                "classname": { "type": "string", "description": "Only lights of this class; light_* matches a prefix." },
                "catalogue": { "type": "boolean", "description": "Also list the lighting entity classes." }
            }),
            &[],
        ),
        tool(
            "sound_preview",
            "The sound preview: what a player standing at the window's 3D camera would hear, by the game's own \
             rules. Returns whether it runs, the sound device, the sound scripts read, the soundscape entity in \
             charge and whether it is still in range and in sight, every sound playing with its volume, pitch, \
             sound level, position, distance and the gain of each speaker, and the peak level of the mix since \
             the last update. With entities, also the map's soundscape entities, trigger_soundscapes and \
             ambient_generics as the game sets them up, those that instances place included. A sound an \
             instance places has from_instance true and the func_instance's id as its entity. With \
             soundscapes, also the names of the game's soundscapes that contain that text, and with describe \
             what one soundscape plays, line by line with \
             the sound positions it needs; both need the preview on, the soundscape browser open or a soundscape \
             being listened to, so the scripts are read, which list_soundscapes and describe_soundscape do \
             not. listen plays a soundscape by name around the camera in \
             place of the map's, as the game's playsoundscape command does, and an empty name goes back to the \
             map's. enabled turns the preview on or off; reload reads the game's soundscape and sound scripts \
             again. Settings are under \"sound\" in get_settings and \
             set_settings. The preview follows the window, so it only updates while the window is drawing.",
            json!({
                "enabled": { "type": "boolean", "description": "Turn the preview on or off first." },
                "reload": { "type": "boolean", "description": "Read the sound scripts again first." },
                "entities": { "type": "boolean", "description": "Also list the map's sound entities." },
                "soundscapes": { "type": "string", "description": "Also list the game's soundscapes whose name contains this text; empty for all of them." },
                "describe": { "type": "string", "description": "Also say what the soundscape of this name plays." },
                "listen": { "type": "string", "description": "Play this soundscape around the camera in place of the map's; empty to stop." }
            }),
            &[],
        ),
        tool(
            "screenshot",
            "Render viewports to a PNG at their on-screen size, or smaller with scale. Works while the window \
             is covered or minimized. With viewport all, your own view is camera top-left, top top-right, front \
             bottom-left, side bottom-right, and view user is laid out as the user arranged the window's \
             viewports, without the ones they closed; viewport labels are not drawn. While view.only_seen_2d is set \n             (Map > Only What the Camera Sees in 2D), the top, front and side viewports show only what the 3D \n             camera sees; clear it with set_settings to see the whole map. On a large map the picture may come \
             before every texture is loaded or the lighting preview's light is worked out; a note beside it then says so.",
            json!({
                "viewport": {
                    "type": "string",
                    "enum": ["all", "camera", "top", "front", "side", "window"],
                    "description": "Which viewport to render; default all of them. \"window\" captures the whole editor window with its menus, panels and dialogs such as Object Properties; it needs the window to be visible."
                },
                "scale": {
                    "type": "number",
                    "minimum": 0.1,
                    "maximum": 1,
                    "description": "The picture's size as a share of the viewports' own; default 1. A smaller picture is quicker to take in when detail does not matter. The pixel positions other tools take stay those of the full size, and a window capture is never scaled."
                },
                "view": {
                    "type": "string",
                    "enum": ["own", "user"],
                    "description": "Whose view to render: \"own\" (default) is yours, \"user\" the user's tab, camera, 2D views and selection as the window shows them. Works while the window is covered or minimized."
                }
            }),
            &[],
        ),
    ])
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        }
    })
}

/// What a tool call answered, and what it did to the undo history of the map it worked
/// on: where the history stood before the call and after it. `None` for calls that
/// cannot change a map.
pub struct Called {
    pub result: ToolResult,
    pub history: Option<(HistoryMark, HistoryMark)>,
}

/// Runs one tool call for the MCP server, holding the editor only as long as the tool
/// needs it. A content tool lets go of it before it reads and draws, so the window keeps
/// drawing and the user keeps working meanwhile.
pub fn call(shared: &Mutex<Editor>, name: &str, args: &Value) -> Called {
    if !CONTENT_TOOLS.contains(&name) {
        let mut editor = crate::editor::lock(shared);
        editor.take_loaded_models();
        let before = editor.tool_history_mark();
        let result = run(&mut editor, name, args);
        let after = editor.tool_history_mark();
        return Called {
            result,
            history: before.zip(after),
        };
    }
    let job = {
        let mut editor = crate::editor::lock(shared);
        in_view(&mut editor, |editor| content_job(editor, name, args))
    };
    let result = match job {
        Ok(job) => job(&mut |learned| keep(&mut crate::editor::lock(shared), learned)),
        Err(message) => ToolResult::error(message),
    };
    Called { result, history: None }
}

/// Whether a `screenshot` call answered with a picture that was not finished in time.
pub fn picture_unfinished(result: &ToolResult) -> bool {
    result
        .content
        .iter()
        .any(|content| matches!(content, Content::Text(text) if text == UNFINISHED_PICTURE))
}

/// Runs the `batch` tool: several calls in one request. `call` runs one of them the way
/// the server runs a call that comes alone.
pub fn batch(shared: &Mutex<Editor>, args: &Value, call: &mut dyn FnMut(&str, &Value) -> Called) -> ToolResult {
    batch::run(shared, args, call)
}

/// Runs `work` where MCP tools work: in the agent's own view while Mallet Options keeps
/// agents there, and otherwise in the window's.
fn in_view<R>(editor: &mut Editor, work: impl FnOnce(&mut Editor) -> R) -> R {
    if editor.config.agents.own_view {
        editor.with_agent_view(work)
    } else {
        work(editor)
    }
}

/// The job of a content tool, with what it needs from the editor.
fn content_job(editor: &mut Editor, name: &str, args: &Value) -> Result<Job, String> {
    match name {
        "preview_materials" => materials::preview(editor, args),
        "describe_material" => materials::describe(editor, args),
        "preview_models" => models::preview(editor, args),
        "describe_model" => models::describe(editor, args),
        "list_soundscapes" => soundscapes::list(editor, args),
        "describe_soundscape" => soundscapes::describe(editor, args),
        "list_sounds" => sounds::list(editor, args),
        _ => Err(format!("unknown tool \"{name}\"")),
    }
}

/// Keeps what a job found out.
fn keep(editor: &mut Editor, learned: Learned) {
    match learned {
        Learned::Materials { game, list } => editor.keep_material_list(game, list),
        Learned::Models { game, list } => editor.keep_model_list(game, list),
    }
}

/// Runs one tool call. Failures come back as error results the agent can read.
///
/// While Mallet Options keeps agents in their own view the call runs there, apart from
/// the window. A map handed over by a second copy of Mallet (`open_map` with `focus`)
/// is the user's own and always opens in the window.
pub fn run(editor: &mut Editor, name: &str, args: &Value) -> ToolResult {
    let user_args = match name {
        "select" => user_view::select_args(editor, args),
        _ => Ok(None),
    };
    let args = match &user_args {
        Ok(Some(resolved)) => resolved,
        Ok(None) => args,
        Err(message) => return ToolResult::error(message.clone()),
    };
    let handed_over = name == "open_map" && args.get("focus").and_then(Value::as_bool) == Some(true);
    let result = if editor.config.agents.own_view && !handed_over {
        run_in_own_view(editor, name, args)
    } else {
        run_checked(editor, name, args)
    };
    result.unwrap_or_else(ToolResult::error)
}

/// Tools that drive the window, which an agent in its own view may not use.
const WINDOW_TOOLS: [&str; 11] = [
    "send_input",
    "show_compile",
    "show_options",
    "show_about",
    "show_properties",
    "show_texture_browser",
    "show_model_browser",
    "show_soundscape_browser",
    "show_sound_browser",
    "show_sky_browser",
    "show_instance_browser",
];

/// Runs a tool call in the agent's own view. Tab tools move only the agent between
/// tabs, and tools that would drive the window are refused.
fn run_in_own_view(editor: &mut Editor, name: &str, args: &Value) -> Result<ToolResult, String> {
    if WINDOW_TOOLS.contains(&name) {
        return Err(format!(
            "{name} would take over the user's window, and Mallet Options > Automation keeps connected programs in their own view; ask the user to turn off \"Connected programs work in their own view\" if this is needed"
        ));
    }
    match name {
        "new_map" => {
            editor.agent_new_tab();
            Ok(ToolResult::json(&editor.with_agent_view(|editor| status_json(editor))))
        }
        "open_map" => {
            editor.agent_open(&PathBuf::from(string_arg(args, "path")?))?;
            Ok(ToolResult::json(&editor.with_agent_view(|editor| status_json(editor))))
        }
        "list_tabs" => Ok(ToolResult::json(&tabs_json(editor))),
        "get_user_view" => Ok(ToolResult::json(&user_view::get(editor))),
        "screenshot" if user_view::of_user(args)? => run_checked(editor, name, args),
        "switch_tab" => {
            let index = args
                .get("index")
                .and_then(Value::as_u64)
                .ok_or("\"index\" must be a whole number")?;
            editor.agent_switch_tab(index as usize)?;
            Ok(ToolResult::json(&tabs_json(editor)))
        }
        "close_tab" => {
            let index = args
                .get("index")
                .and_then(Value::as_u64)
                .map_or(editor.agent_tab(), |index| index as usize);
            check_discard(editor, index, args)?;
            editor.agent_close_tab(index)?;
            Ok(ToolResult::json(&tabs_json(editor)))
        }
        "set_settings" if changes_agent_settings(args) => Err(
            "the Automation settings are the user's to change in Mallet Options while connected programs work in their own view"
                .to_owned(),
        ),
        _ => editor.with_agent_view(|editor| run_checked(editor, name, args)),
    }
}

/// Whether a `set_settings` call touches the AI agents section.
fn changes_agent_settings(args: &Value) -> bool {
    args.get("settings")
        .and_then(|settings| settings.get("agents"))
        .is_some()
}

/// Refuses to save the open map over a version of its file that another program wrote, and
/// says what can be done instead.
fn refuse_saving_over(editor: &mut Editor, path: Option<&Path>) -> Result<(), String> {
    if !editor.saves_over_newer(path) {
        return Ok(());
    }
    let map = editor.document.as_ref().map(|document| document.display_path()).unwrap_or_default();
    Err(format!(
        "{map} has changed on disk since Mallet read or saved it, so saving would replace a version the open map does not have; read it with reload_map (discard: true loses the open map's unsaved changes), save to another path, or pass overwrite: true to replace it"
    ))
}

/// Refuses to close a tab with unsaved changes unless the call passes `discard`.
fn check_discard(editor: &Editor, index: usize, args: &Value) -> Result<(), String> {
    let discard = args.get("discard").and_then(Value::as_bool).unwrap_or(false);
    let dirty = editor
        .tabs()
        .get(index)
        .ok_or_else(|| format!("there is no tab {index}"))?
        .dirty;
    if dirty && !discard {
        return Err(format!(
            "tab {index} has unsaved changes; save it first or pass discard: true"
        ));
    }
    Ok(())
}

/// Tools that select objects or work on the selected ones. The texture tool selects faces
/// in place of objects, so a call to one of these leaves it for the selection tool.
const OBJECT_TOOLS: [&str; 35] = [
    "select",
    "select_visgroup",
    "move_selection",
    "clone_selection",
    "props_to_brushes",
    "propper",
    "export_selection",
    "copy_selection",
    "cut_selection",
    "paste",
    "insert_map",
    "resize_selection",
    "transform_selection",
    "flip_selection",
    "snap_selection_to_grid",
    "align_selection",
    "tie_to_entity",
    "group_selection",
    "ungroup_selection",
    "carve",
    "carve_with_props",
    "make_hollow",
    "merge_brushes",
    "move_to_world",
    "delete_selection",
    "hide_selection",
    "hide_unselected",
    "create_visgroup",
    "move_selection_to_visgroup",
    "clip_selection",
    "create_block",
    "create_arch",
    "create_entity",
    "create_overlay",
    "create_decal",
];

fn run_checked(editor: &mut Editor, name: &str, args: &Value) -> Result<ToolResult, String> {
    if editor.tool == Tool::Texture && OBJECT_TOOLS.contains(&name) {
        editor.set_tool(Tool::Select);
    }
    match name {
        "get_status" => Ok(ToolResult::json(&status_json(editor))),
        "set_agent_name" => {
            editor.set_agent_name(string_arg(args, "name")?)?;
            Ok(ToolResult::json(&json!({ "agent_name": editor.agent_name() })))
        }
        "set_game_dir" => {
            let path = PathBuf::from(string_arg(args, "path")?);
            let mounts = editor.choose_game(&path)?;
            Ok(ToolResult::text(format!(
                "Mounted {} with {mounts} search paths.",
                path.display()
            )))
        }
        "new_map" => {
            editor.new_tab();
            Ok(ToolResult::json(&status_json(editor)))
        }
        "open_map" => {
            editor.open_in_tab(&PathBuf::from(string_arg(args, "path")?))?;
            Ok(ToolResult::json(&status_json(editor)))
        }
        "list_tabs" => Ok(ToolResult::json(&tabs_json(editor))),
        "get_user_view" => Ok(ToolResult::json(&user_view::get(editor))),
        "switch_tab" => {
            let index = args
                .get("index")
                .and_then(Value::as_u64)
                .ok_or("\"index\" must be a whole number")?;
            editor.switch_tab(index as usize)?;
            Ok(ToolResult::json(&tabs_json(editor)))
        }
        "close_tab" => {
            let index = args
                .get("index")
                .and_then(Value::as_u64)
                .map_or(editor.active_tab(), |index| index as usize);
            check_discard(editor, index, args)?;
            editor.close_tab(index)?;
            Ok(ToolResult::json(&tabs_json(editor)))
        }
        "save_map" => {
            let path = optional_string(args, "path")?.map(PathBuf::from);
            let saved = if optional_flag(args, "overwrite")? == Some(true) {
                editor.save_over(path)?
            } else {
                refuse_saving_over(editor, path.as_deref())?;
                editor.save(path)?
            };
            Ok(ToolResult::text(format!("Saved {}", saved.display())))
        }
        "export_map" => {
            let path = PathBuf::from(string_arg(args, "path")?);
            editor.export_copy(&path)?;
            Ok(ToolResult::text(format!("Exported a copy to {}", path.display())))
        }
        "reload_instances" => {
            if editor.document.is_none() {
                return Err("no map is open".to_owned());
            }
            editor.reload_instances();
            let instances: Vec<Value> = editor
                .document
                .as_ref()
                .into_iter()
                .flat_map(|document| document.vmf.entities())
                .filter(|entity| mallet_vmf::instance::is_instance(entity))
                .filter_map(Entity::id)
                .map(|id| {
                    let mut value = instance_json(editor, id);
                    value["id"] = json!(id);
                    value
                })
                .collect();
            Ok(ToolResult::json(&json!({ "instances": instances })))
        }
        "reload_map" => {
            let unsaved = editor.document.as_ref().is_some_and(|document| document.dirty);
            let discard = optional_flag(args, "discard")? == Some(true);
            if unsaved && !discard {
                return Err(
                    "the map has unsaved changes; save it first, to another path when its own file is newer, or pass discard: true to lose them"
                        .to_owned(),
                );
            }
            editor.reload()?;
            Ok(ToolResult::json(&status_json(editor)))
        }
        "insert_map" => {
            let path = PathBuf::from(string_arg(args, "path")?);
            let (at, options) = paste_options(editor, args)?;
            if options.around_pivot {
                return Err("a map file has no pivot to turn its objects around; leave around_pivot out".to_owned());
            }
            let count = editor.insert_map(&path, at, &options)?;
            let mut selection = selection_json(editor);
            selection["inserted"] = json!(count);
            Ok(ToolResult::json(&selection))
        }
        "batch" => Err("batch is run by the MCP server itself, and a batch cannot hold another batch".to_owned()),
        "list_entities" => Ok(ToolResult::json(&objects::list_entities(editor, args)?)),
        "list_solids" => Ok(ToolResult::json(&objects::list_solids(editor, args)?)),
        "set_entity_keys" => objects::set_entity_keys(editor, args),
        "trace_line" => objects::trace_line(editor, args),
        "get_entity" => {
            let id = id_arg(args)?;
            let entity = editor
                .document
                .as_ref()
                .ok_or("no map is open")?
                .vmf
                .all_entities()
                .find(|entity| entity.id() == Some(id))
                .ok_or_else(|| format!("no entity has id {id}"))?;
            let mut details = entity_details(entity);
            if mallet_vmf::instance::is_instance(entity) {
                details["instance"] = instance_json(editor, id);
            }
            let class = editor.entity_class(entity.classname());
            details["fgd_class"] = json!(class.map(|class| class.name.clone()));
            let logic = editor.logic();
            details["outputs"] = Value::Array(logic.outputs_of(id).map(|wire| wire_json(&logic, wire)).collect());
            details["inputs"] = Value::Array(logic.inputs_of(id).map(|wire| wire_json(&logic, wire)).collect());
            Ok(ToolResult::json(&details))
        }
        "set_entity_outputs" => {
            let id = id_arg(args)?;
            let outputs = args
                .get("outputs")
                .and_then(Value::as_array)
                .ok_or("\"outputs\" must be an array")?
                .iter()
                .enumerate()
                .map(|(index, value)| connection_arg(value).map_err(|error| format!("output {index}: {error}")))
                .collect::<Result<Vec<_>, _>>()?;
            edited(editor.set_outputs(id, outputs))
        }
        "add_entity_outputs" => {
            let id = id_arg(args)?;
            let added = args
                .get("outputs")
                .and_then(Value::as_array)
                .ok_or("\"outputs\" must be an array")?
                .iter()
                .enumerate()
                .map(|(index, value)| connection_arg(value).map_err(|error| format!("output {index}: {error}")))
                .collect::<Result<Vec<_>, _>>()?;
            let mut outputs = editor
                .entity(id)
                .ok_or_else(|| format!("no entity has id {id}"))?
                .connections();
            outputs.extend(added);
            editor.set_outputs(id, outputs)?;
            let logic = editor.logic();
            let outputs: Vec<Value> = logic.outputs_of(id).map(|wire| wire_json(&logic, wire)).collect();
            Ok(ToolResult::json(&json!({ "id": id, "outputs": outputs })))
        }
        "list_connections" => {
            let entity = match args.get("entity") {
                None | Some(Value::Null) => None,
                Some(_) => Some(id_arg(&json!({ "id": args["entity"] }))?),
            };
            let filter = optional_string(args, "filter")?.unwrap_or("").trim().to_ascii_lowercase();
            let problems_only = optional_flag(args, "problems_only")?.unwrap_or(false);
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(200).max(1) as usize;
            let logic = editor.logic();
            let matching: Vec<&crate::logic::Wire> = logic
                .wires
                .iter()
                .filter(|wire| entity.is_none_or(|id| wire.source == id || wire.targets.contains(&id)))
                .filter(|wire| !problems_only || !wire.issues.is_empty())
                .filter(|wire| {
                    let label = logic.label(wire.source);
                    let connection = &wire.connection;
                    filter.is_empty()
                        || [
                            connection.output.as_str(),
                            connection.target.as_str(),
                            connection.input.as_str(),
                            connection.parameter.as_str(),
                            label.map_or("", |label| label.name.as_str()),
                            label.map_or("", |label| label.classname.as_str()),
                        ]
                        .iter()
                        .any(|field| field.to_ascii_lowercase().contains(&filter))
                })
                .collect();
            let connections: Vec<Value> = matching.iter().take(limit).map(|wire| wire_json(&logic, wire)).collect();
            Ok(ToolResult::json(&json!({
                "total": logic.wires.len(),
                "matching": matching.len(),
                "with_issues": logic.issue_count(),
                "connections": connections,
            })))
        }
        "describe_entity_class" => {
            let name = string_arg(args, "classname")?;
            let class = editor
                .entity_class(name)
                .ok_or_else(|| format!("no FGD class \"{name}\"; is a game folder with FGD files set?"))?;
            Ok(ToolResult::json(&class_json(class)))
        }
        "list_entity_classes" => {
            let data = editor.game_data.as_deref().ok_or("no FGD files are loaded")?;
            let kind = match optional_string(args, "kind")?.unwrap_or("point") {
                "point" => ClassKind::Point,
                "solid" => ClassKind::Solid,
                other => return Err(format!("unknown kind \"{other}\"")),
            };
            let filter = optional_string(args, "filter")?.unwrap_or("").to_ascii_lowercase();
            let names: Vec<&str> = data
                .class_names(kind)
                .into_iter()
                .filter(|name| name.to_ascii_lowercase().contains(&filter))
                .collect();
            Ok(ToolResult::json(&json!({ "count": names.len(), "classes": names })))
        }
        "set_fgds" => {
            let paths: Vec<PathBuf> = args
                .get("paths")
                .and_then(Value::as_array)
                .ok_or("\"paths\" must be an array of strings")?
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect();
            let count = editor.choose_fgds(paths)?;
            let note = editor.game_data.as_deref().and_then(crate::editor::missing_includes_note);
            Ok(ToolResult::text(match note {
                Some(note) => format!("Read {count} entity classes. {note}"),
                None => format!("Read {count} entity classes."),
            }))
        }
        "get_settings" => {
            let tools: serde_json::Map<String, Value> = ToolKind::ALL
                .into_iter()
                .map(|tool| {
                    let found: Vec<String> = editor
                        .tool_candidates(tool)
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect();
                    let value = json!({
                        "using": editor.tool_path(tool).map(|path| path.display().to_string()),
                        "found": found,
                    });
                    (tool.key().to_owned(), value)
                })
                .collect();
            Ok(ToolResult::json(&json!({
                "config": serde_json::to_value(&editor.config).map_err(|error| error.to_string())?,
                "tools": tools,
                "data_dir": config::data_dir().map(|dir| dir.display().to_string()),
            })))
        }
        "set_settings" => {
            let changes = args
                .get("settings")
                .filter(|value| value.is_object())
                .ok_or("\"settings\" must be an object")?;
            let mut value = serde_json::to_value(&editor.config).map_err(|error| error.to_string())?;
            merge(&mut value, changes);
            let mut updated: Config =
                serde_json::from_value(value).map_err(|error| format!("invalid settings: {error}"))?;
            updated.interface.upgrade();
            if updated.interface.viewports != editor.config.interface.viewports {
                editor.adopt_saved_layout = true;
            }
            let game_changed = updated.game_dir != editor.config.game_dir;
            let fgds_changed = updated.fgds != editor.config.fgds;
            let (game_dir, fgds) = (updated.game_dir.clone(), updated.fgds.clone());
            editor.config = updated;
            if game_changed {
                if let Some(game_dir) = game_dir {
                    editor.choose_game(&game_dir)?;
                }
            }
            if fgds_changed || game_changed {
                editor.choose_fgds(fgds)?;
            }
            editor.config.save()?;
            Ok(ToolResult::json(
                &serde_json::to_value(&editor.config).map_err(|error| error.to_string())?,
            ))
        }
        "list_compile_presets" => {
            let presets: Vec<Value> = editor
                .compile_presets
                .iter()
                .map(|preset| {
                    let mut value = serde_json::to_value(preset).unwrap_or(Value::Null);
                    value["commands"] = match editor.preview_preset(preset) {
                        Ok(commands) => json!(commands),
                        Err(error) => json!({ "error": error }),
                    };
                    value
                })
                .collect();
            Ok(ToolResult::json(&json!({
                "last_used": editor.config.compile.last_preset,
                "presets": presets,
            })))
        }
        "set_compile_preset" => {
            let preset: Preset = serde_json::from_value(args.get("preset").cloned().unwrap_or(Value::Null))
                .map_err(|error| format!("invalid preset: {error}"))?;
            if preset.name.trim().is_empty() {
                return Err("the preset needs a name".to_owned());
            }
            let name = preset.name.clone();
            match editor
                .compile_presets
                .iter_mut()
                .find(|existing| existing.name.eq_ignore_ascii_case(&name))
            {
                Some(existing) => *existing = preset,
                None => editor.compile_presets.push(preset),
            }
            compile::save_presets(&editor.compile_presets)?;
            Ok(ToolResult::text(format!("Saved the preset \"{name}\".")))
        }
        "delete_compile_preset" => {
            let name = string_arg(args, "name")?;
            let before = editor.compile_presets.len();
            editor
                .compile_presets
                .retain(|preset| !preset.name.eq_ignore_ascii_case(name));
            if editor.compile_presets.len() == before {
                return Err(format!("there is no preset named \"{name}\""));
            }
            compile::save_presets(&editor.compile_presets)?;
            Ok(ToolResult::text(format!("Deleted the preset \"{name}\".")))
        }
        "compile_map" => {
            let preset = optional_string(args, "preset")?
                .map(str::to_owned)
                .unwrap_or_else(|| editor.config.compile.last_preset.clone());
            let overwrite = optional_flag(args, "overwrite")? == Some(true);
            if editor.compile_saves_first() {
                if overwrite {
                    editor.save_over(None)?;
                } else {
                    refuse_saving_over(editor, None)?;
                }
            }
            let id = editor.start_compile(&preset)?;
            Ok(ToolResult::json(&compile_status_json(editor, Some(id), 10)?))
        }
        "compile_status" => {
            editor.poll_compile();
            let lines = optional_number(args, "lines")?.unwrap_or(40.0) as usize;
            let id = optional_number(args, "id")?.map(|id| id as u64);
            Ok(ToolResult::json(&compile_status_json(editor, id, lines)?))
        }
        "cancel_compile" => {
            let id = optional_number(args, "id")?.map(|id| id as u64);
            let all = optional_flag(args, "all")? == Some(true);
            cancel_compile(editor, id, all).map(ToolResult::text)
        }
        "show_compile" => {
            editor.compile_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            editor.compile_tab = optional_string(args, "tab")?.map(str::to_owned);
            Ok(ToolResult::text(if editor.compile_open {
                "The compile window is open."
            } else {
                "The compile window is closed."
            }))
        }
        "show_options" => {
            editor.options_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            editor.options_section = optional_string(args, "section")?.map(str::to_owned);
            editor.options_search = optional_string(args, "search")?.map(str::to_owned);
            Ok(ToolResult::text(if editor.options_open {
                "Mallet Options is open."
            } else {
                "Mallet Options is closed."
            }))
        }
        "list_materials" => {
            let limit = optional_number(args, "limit")?.unwrap_or(200.0).max(1.0) as usize;
            let filter = Filter::parse(optional_string(args, "filter")?.unwrap_or(""));
            let matches = |name: &str| filter.matches(name);
            if args.get("used_only").and_then(Value::as_bool).unwrap_or(false) {
                let used: Vec<Value> = editor
                    .used_materials()
                    .into_iter()
                    .filter(|(name, _)| matches(name))
                    .take(limit)
                    .map(|(name, faces)| json!({ "material": name, "faces": faces }))
                    .collect();
                return Ok(ToolResult::json(&json!({ "materials": used })));
            }
            let all_folders = args.get("all_folders").and_then(Value::as_bool).unwrap_or(false);
            let list = editor.material_list()?;
            let found: Vec<&String> = list
                .iter()
                .filter(|name| all_folders || !NON_BRUSH_FOLDERS.iter().any(|folder| name.starts_with(folder)))
                .filter(|name| matches(name))
                .collect();
            Ok(ToolResult::json(&json!({
                "total": found.len(),
                "materials": found.iter().take(limit).collect::<Vec<_>>(),
            })))
        }
        "get_faces" => {
            let solids = id_list(args, "solids")?;
            let sides = id_list(args, "sides")?;
            let faces = if !solids.is_empty() {
                editor.brush_faces(&solids)
            } else if !sides.is_empty() {
                editor.faces(&sides.into_iter().collect())
            } else {
                editor.faces(&editor.face_selection.clone())
            };
            let faces: Vec<Value> = faces.iter().map(face_json).collect();
            Ok(ToolResult::json(&json!({ "faces": faces })))
        }
        "select_faces" => {
            let mode = match optional_string(args, "mode")?.unwrap_or("replace") {
                "replace" => SelectMode::Replace,
                "add" => SelectMode::Add,
                "remove" => SelectMode::Remove,
                "toggle" => SelectMode::Toggle,
                other => return Err(format!("unknown mode \"{other}\"")),
            };
            let solids = id_list(args, "solids")?;
            let mut sides = id_list(args, "sides")?;
            sides.extend(editor.brush_faces(&solids).iter().map(|face| face.side.id));
            if editor.tool != Tool::Texture {
                editor.set_tool(Tool::Texture);
            }
            editor.select_faces(sides, mode);
            Ok(ToolResult::json(&json!({ "selected": editor.face_selection })))
        }
        "pick_face" => {
            let [x, y] = optional_numbers::<2>(args, "point")?.ok_or("\"point\" is required")?;
            let slot = editor.slot_for(ShotTarget::Camera)?;
            let rect = editor.slot_rect(slot).ok_or("the camera viewport is not on show")?;
            let at = editor.viewport_point(ShotTarget::Camera, DVec2::new(x, y))?;
            let (origin, direction) = editor.camera.build_ray(rect, at);
            let entities = id_list(args, "entities")?;
            let hit = if entities.is_empty() {
                editor.scene.pick_face(origin, direction, &editor.models)
            } else {
                editor.scene.surface_face(origin, direction).map(|(hit, _)| hit)
            };
            let Some(hit) = hit else {
                return Ok(ToolResult::json(&json!({ "hit": null })));
            };
            let face = editor.faces(&[hit.side].into_iter().collect()).pop();
            let mut result = json!({
                "hit": {
                    "side": hit.side,
                    "solid": hit.solid,
                    "point": [hit.point.x, hit.point.y, hit.point.z],
                    "material": face.map(|face| face.side.material),
                }
            });
            if !entities.is_empty() {
                let mode = match optional_string(args, "mode")?.unwrap_or("replace") {
                    "replace" => PickMode::Replace,
                    "add" => PickMode::Add,
                    "remove" => PickMode::Remove,
                    "toggle" => PickMode::Toggle,
                    other => return Err(format!("unknown mode \"{other}\"")),
                };
                let key = optional_string(args, "key")?.unwrap_or("sides");
                let lists = editor.pick_side(&entities, key, hit.side, mode)?;
                let lists: serde_json::Map<String, Value> =
                    lists.into_iter().map(|(id, sides)| (id.to_string(), json!(sides))).collect();
                result["key"] = json!(key);
                result["lists"] = Value::Object(lists);
            }
            Ok(ToolResult::json(&result))
        }
        "set_faces" => {
            let mut sides: std::collections::BTreeSet<u32> = id_list(args, "sides")?.into_iter().collect();
            if sides.is_empty() {
                sides = editor.texture_targets();
            }
            if sides.is_empty() {
                return Err("pass sides, or select faces or brushes first".to_owned());
            }
            let align = match optional_string(args, "align")? {
                None => None,
                Some("world") => Some(false),
                Some("face") => Some(true),
                Some(other) => return Err(format!("unknown alignment \"{other}\"")),
            };
            let justify = match optional_string(args, "justify")? {
                None => None,
                Some("left") => Some(Justify::Left),
                Some("right") => Some(Justify::Right),
                Some("top") => Some(Justify::Top),
                Some("bottom") => Some(Justify::Bottom),
                Some("center") => Some(Justify::Center),
                Some("fit") => Some(Justify::Fit),
                Some("fit_width") => Some(Justify::FitWidth),
                Some("fit_height") => Some(Justify::FitHeight),
                Some(other) => return Err(format!("unknown justify \"{other}\"")),
            };
            let scale = optional_numbers::<2>(args, "scale")?;
            let shift = optional_numbers::<2>(args, "shift")?;
            let change = FaceChange {
                material: optional_string(args, "material")?.map(str::to_owned),
                align,
                values: FaceValues {
                    scale: scale.map_or([None, None], |[x, y]| [Some(x), Some(y)]),
                    shift: shift.map_or([None, None], |[x, y]| [Some(x), Some(y)]),
                    rotation: optional_number(args, "rotation")?,
                    lightmap_scale: optional_number(args, "lightmap_scale")?.map(|value| value.max(1.0) as u32),
                    ..FaceValues::default()
                },
                justify,
                as_one: args.get("treat_as_one").and_then(Value::as_bool).unwrap_or(false),
                alternates: args.get("alternates").and_then(Value::as_bool).unwrap_or(false),
            };
            if change.material.is_none()
                && change.align.is_none()
                && change.justify.is_none()
                && change.values == FaceValues::default()
            {
                return Err(
                    "nothing to change: pass material, scale, shift, rotation, lightmap_scale, align or justify"
                        .to_owned(),
                );
            }
            editor.change_faces(&sides, &change)?;
            let faces: Vec<Value> = editor.faces(&sides).iter().map(face_json).collect();
            Ok(ToolResult::json(&json!({ "faces": faces })))
        }
        "replace_material" => {
            let selected = editor.face_selection.clone();
            let within = args
                .get("selected_only")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                .then_some(&selected);
            let count = editor.replace_material(string_arg(args, "find")?, string_arg(args, "replace")?, within)?;
            Ok(ToolResult::text(format!(
                "Replaced the material on {count} faces. Undo with the undo tool."
            )))
        }
        "create_displacement" | "destroy_displacement" | "get_displacement" | "paint_displacement"
        | "sculpt_displacement" | "edit_displacements" => displacement_tool(editor, name, args),
        "show_texture_browser" => {
            editor.texture_browser_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            editor.texture_browser_filter = optional_string(args, "filter")?.map(str::to_owned);
            Ok(ToolResult::text(if editor.texture_browser_open {
                "The texture browser is open."
            } else {
                "The texture browser is closed."
            }))
        }
        "show_model_browser" => {
            editor.model_browser_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            editor.model_browser_filter = optional_string(args, "filter")?.map(str::to_owned);
            Ok(ToolResult::text(if editor.model_browser_open {
                "The model browser is open."
            } else {
                "The model browser is closed."
            }))
        }
        "show_soundscape_browser" => {
            editor.soundscape_browser_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            editor.soundscape_browser_filter = optional_string(args, "filter")?.map(str::to_owned);
            Ok(ToolResult::text(if editor.soundscape_browser_open {
                "The soundscape browser is open."
            } else {
                "The soundscape browser is closed."
            }))
        }
        "show_sound_browser" => {
            editor.sound_browser_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            editor.sound_browser_filter = optional_string(args, "filter")?.map(str::to_owned);
            Ok(ToolResult::text(if editor.sound_browser_open {
                "The sound browser is open."
            } else {
                "The sound browser is closed."
            }))
        }
        "show_sky_browser" => {
            editor.sky_browser_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            editor.sky_browser_filter = optional_string(args, "filter")?.map(str::to_owned);
            Ok(ToolResult::text(if editor.sky_browser_open {
                "The sky browser is open."
            } else {
                "The sky browser is closed."
            }))
        }
        "show_instance_browser" => {
            editor.instance_browser_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            editor.instance_browser_filter = optional_string(args, "filter")?.map(str::to_owned);
            Ok(ToolResult::text(if editor.instance_browser_open {
                "The instance browser is open."
            } else {
                "The instance browser is closed."
            }))
        }
        "list_models" => {
            let limit = optional_number(args, "limit")?.unwrap_or(200.0).max(1.0) as usize;
            let filter = Filter::parse(optional_string(args, "filter")?.unwrap_or(""));
            let matches = |path: &str| filter.matches(path);
            if args.get("used_only").and_then(Value::as_bool).unwrap_or(false) {
                let used: Vec<Value> = editor
                    .used_models()
                    .into_iter()
                    .filter(|(path, _)| matches(path))
                    .take(limit)
                    .map(|(path, entities)| json!({ "model": path, "entities": entities }))
                    .collect();
                return Ok(ToolResult::json(&json!({ "models": used })));
            }
            let list = editor.model_list()?;
            let found: Vec<&String> = list.iter().filter(|path| matches(path)).collect();
            Ok(ToolResult::json(&json!({
                "total": found.len(),
                "models": found.iter().take(limit).collect::<Vec<_>>(),
            })))
        }
        "list_recent_maps" => {
            let maps: Vec<Value> = editor
                .config
                .recent_maps
                .iter()
                .map(|path| json!({ "path": path.display().to_string(), "exists": path.is_file() }))
                .collect();
            Ok(ToolResult::json(&json!({ "maps": maps })))
        }
        "show_about" => {
            editor.about_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            Ok(ToolResult::text(if editor.about_open {
                "About Mallet is open."
            } else {
                "About Mallet is closed."
            }))
        }
        "load_pointfile" => {
            let path = match optional_string(args, "path")? {
                Some(path) => PathBuf::from(path),
                None => editor.compile_vmf_path()?.with_extension("lin"),
            };
            editor.load_pointfile(&path)?;
            Ok(ToolResult::text(leak_report(editor)))
        }
        "load_portal_file" => {
            let path = match optional_string(args, "path")? {
                Some(path) => PathBuf::from(path),
                None => editor.compile_vmf_path()?.with_extension("prt"),
            };
            editor.load_portal_file(&path)?;
            Ok(ToolResult::text(portal_report(editor)))
        }
        "clear_portal_file" => {
            editor.clear_portal_file();
            Ok(ToolResult::text("The portals are hidden."))
        }
        "check_for_leaks" => {
            let id = editor.start_leak_check()?;
            Ok(ToolResult::text(match editor.compiles.place(id) {
                None => format!("Checking the map for leaks. Read compile_status with id {id} until it ends."),
                Some(_) => format!(
                    "Another compile is running, so the leak check is next. Read compile_status with id {id} \
                     until it ends."
                ),
            }))
        }
        "clear_pointfile" => {
            editor.clear_pointfile();
            Ok(ToolResult::text("The leak line is hidden."))
        }
        "show_properties" => {
            editor.properties_open = args.get("open").and_then(Value::as_bool).unwrap_or(true);
            editor.properties_tab = optional_string(args, "tab")?.map(str::to_owned);
            Ok(ToolResult::text(if editor.properties_open {
                "Object Properties is open."
            } else {
                "Object Properties is closed."
            }))
        }
        "set_entity_key" => edited(editor.apply_edit(&Edit::SetKey {
            entity: id_arg(args)?,
            key: string_arg(args, "key")?.to_owned(),
            value: string_arg(args, "value")?.to_owned(),
        })),
        "remove_entity_key" => edited(editor.apply_edit(&Edit::RemoveKey {
            entity: id_arg(args)?,
            key: string_arg(args, "key")?.to_owned(),
        })),
        "get_selection" => Ok(ToolResult::json(&selection_json(editor))),
        "select" => objects::select(editor, args),
        "clear_selection" => {
            editor.clear_selection();
            Ok(ToolResult::text("Selection cleared."))
        }
        "move_selection" => {
            editor.move_selection(required_vec3(args, "offset")?)?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "clone_selection" => {
            editor.clone_selection(required_vec3(args, "offset")?)?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "props_to_brushes" => {
            let shape = PropShape::parse(args.get("shape").and_then(Value::as_str).unwrap_or_default())?;
            let defaults = PropBrushOptions::default();
            let options = PropBrushOptions {
                detail: args.get("detail").and_then(Value::as_bool).unwrap_or(defaults.detail),
                keep_props: args
                    .get("keep_props")
                    .and_then(Value::as_bool)
                    .unwrap_or(defaults.keep_props),
            };
            let brushes = editor.props_to_brushes(shape, options)?;
            Ok(ToolResult::json(&json!({
                "brushes": brushes,
                "message": editor.message,
                "selection": selection_json(editor),
            })))
        }
        "propper" => {
            let mut options = PropperOptions {
                model: string_arg(args, "model")?.to_owned(),
                ..PropperOptions::default()
            };
            let text = |key: &str, slot: &mut String| -> Result<(), String> {
                if let Some(value) = optional_string(args, key)? {
                    *slot = value.to_owned();
                }
                Ok(())
            };
            text("source_dir", &mut options.source_dir)?;
            text("material_dir", &mut options.material_dir)?;
            text("physics", &mut options.physics)?;
            text("classname", &mut options.classname)?;
            text("surfaceprop", &mut options.surfaceprop)?;
            text("prop_data", &mut options.prop_data)?;
            let flag = |key: &str, slot: &mut bool| -> Result<(), String> {
                if let Some(value) = optional_flag(args, key)? {
                    *slot = value;
                }
                Ok(())
            };
            flag("suffix_existing", &mut options.suffix_existing)?;
            flag("relocate_materials", &mut options.relocate_materials)?;
            flag("rename_shaders", &mut options.rename_shaders)?;
            flag("remove_bump", &mut options.remove_bump)?;
            flag("concave", &mut options.concave)?;
            flag("remove_bad_faces", &mut options.remove_bad_faces)?;
            flag("skip_nodraw", &mut options.skip_nodraw)?;
            flag("create_entity", &mut options.create_entity)?;
            flag("move_to_visgroup", &mut options.move_to_visgroup)?;
            flag("cast_texture_shadows", &mut options.cast_texture_shadows)?;
            flag("displacement_collision", &mut options.displacement_collision)?;
            flag("keep_lods", &mut options.keep_lods)?;
            flag("bake_decals", &mut options.bake_decals)?;
            flag("subdivide", &mut options.subdivide)?;
            if let Some(size) = optional_number(args, "subdivide_size")? {
                options.subdivide_size = size;
            }
            flag("atlas", &mut options.atlas)?;
            flag("atlas_bilinear", &mut options.atlas_bilinear)?;
            flag("atlas_old_algorithm", &mut options.atlas_old_algorithm)?;
            let pixels = |key: &str, slot: &mut u32| -> Result<(), String> {
                if let Some(value) = optional_number(args, key)? {
                    *slot = value.clamp(0.0, 8192.0) as u32;
                }
                Ok(())
            };
            pixels("atlas_width", &mut options.atlas_width)?;
            pixels("atlas_height", &mut options.atlas_height)?;
            pixels("atlas_padding", &mut options.atlas_padding)?;
            pixels("ao_samples", &mut options.ao_samples)?;
            pixels("ao_margin", &mut options.ao_margin)?;
            flag("ao", &mut options.ao)?;
            flag("ao_texture", &mut options.ao_texture)?;
            if let Some(radius) = optional_number(args, "ao_radius")? {
                options.ao_radius = radius;
            }
            if let Some(opacity) = optional_number(args, "ao_opacity")? {
                options.ao_opacity = opacity;
            }
            if let Some(format) = optional_string(args, "atlas_format")? {
                options.atlas_format = AtlasFormat::parse(format)?;
            }
            if let Some(skins) = args.get("skins").filter(|skins| !skins.is_null()) {
                let wrong = "\"skins\" must be an array of objects from material to material";
                for skin in skins.as_array().ok_or(wrong)? {
                    let swaps = skin
                        .as_object()
                        .ok_or(wrong)?
                        .iter()
                        .map(|(from, to)| {
                            Ok(PropperSwap {
                                from: from.clone(),
                                to: to.as_str().ok_or(wrong)?.to_owned(),
                            })
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    options.skins.push(PropperSkin { swaps });
                }
            }
            if let Some(scale) = optional_numbers::<3>(args, "scale")? {
                options.scale = scale;
            }
            if let Some(mass) = optional_number(args, "mass")? {
                options.mass = mass.to_string();
            }
            if let Some(smoothing) = optional_number(args, "smoothing")? {
                options.smoothing = smoothing;
            }
            if let Some(origin) = optional_string(args, "origin")? {
                options.origin = PropperOrigin::parse(origin)?;
            }
            if let Some(point) = optional_numbers::<3>(args, "origin_point")? {
                options.origin_point = point;
                options.origin = PropperOrigin::Picked;
            }
            let build = editor.propper_build(&options)?;
            let models: Vec<Value> = build
                .models
                .iter()
                .map(|model| {
                    json!({
                        "model": model.model,
                        "qc": model.qc.display().to_string(),
                        "triangles": model.triangles,
                        "collision_pieces": model.collision_pieces,
                        "lods": model.lods,
                        "skins": model.skins,
                    })
                })
                .collect();
            let notes = build.notes.clone();
            let folder = build.folder.display().to_string();
            let compiled = optional_flag(args, "compile")? != Some(false);
            let log = if compiled {
                editor.propper_compile_now()?
            } else {
                editor.propper_bake_now()?;
                Vec::new()
            };
            let tail = log.len().saturating_sub(12);
            Ok(ToolResult::json(&json!({
                "models": models,
                "folder": folder,
                "compiled": compiled,
                "notes": notes,
                "compiler_output": &log[tail..],
                "message": editor.message,
                "selection": selection_json(editor),
            })))
        }
        "export_selection" => {
            let path = PathBuf::from(string_arg(args, "path")?);
            let defaults = GltfOptions::default();
            let options = GltfOptions {
                textures: optional_flag(args, "textures")?.unwrap_or(defaults.textures),
                metres: optional_flag(args, "metres")?.unwrap_or(defaults.metres),
                origin: optional_string(args, "origin")?.map_or(Ok(defaults.origin), GltfOrigin::parse)?,
                decals: optional_flag(args, "decals")?.unwrap_or(defaults.decals),
            };
            let summary = editor.export_selection_gltf(&path, options)?;
            Ok(ToolResult::json(&json!({
                "path": path.display().to_string(),
                "objects": summary.objects,
                "triangles": summary.triangles,
                "materials": summary.materials,
                "textures": summary.textures,
            })))
        }
        "copy_selection" => {
            editor.copy_selection()?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "cut_selection" => {
            editor.cut_selection()?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "paste" => {
            paste(editor, args)?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "resize_selection" => {
            let to = Bounds {
                min: required_vec3(args, "min")?,
                max: required_vec3(args, "max")?,
            };
            editor.finish_selected_models();
            editor.resize_selection(to)?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "transform_selection" => {
            editor.finish_selected_models();
            transform_selection(editor, args)?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "flip_selection" => {
            editor.flip_selection(axis_arg(args, "axis")?)?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "snap_selection_to_grid" => {
            let individually = args.get("individually").and_then(Value::as_bool).unwrap_or(false);
            editor.snap_selection_to_grid(individually)?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "align_selection" => {
            let max = match string_arg(args, "side")? {
                "min" => false,
                "max" => true,
                other => return Err(format!("\"side\" must be min or max, not \"{other}\"")),
            };
            editor.align_selection(axis_arg(args, "axis")?, max)?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "set_pivot" => {
            let point = optional_numbers::<3>(args, "point")?.map(DVec3::from_array);
            editor.set_pivot(point);
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "tie_to_entity" => {
            let into = args.get("into").and_then(Value::as_u64);
            let id = match into {
                Some(into) => {
                    let into = u32::try_from(into).map_err(|_| "\"into\" is not an entity id")?;
                    editor.tie_to_existing_entity(into)?;
                    into
                }
                None => {
                    let classname = args
                        .get("classname")
                        .and_then(Value::as_str)
                        .unwrap_or(crate::editor::DEFAULT_SOLID_ENTITY);
                    editor.tie_to_new_entity(classname)?
                }
            };
            Ok(ToolResult::json(&json!({ "entity": id, "message": editor.message })))
        }
        "group_selection" => {
            editor.group_selection()?;
            Ok(ToolResult::text(editor.message.clone()))
        }
        "ungroup_selection" => {
            editor.ungroup_selection()?;
            Ok(ToolResult::text(editor.message.clone()))
        }
        "check_for_problems" => {
            editor.reread_particles();
            if args.get("fix").and_then(Value::as_bool) == Some(true) {
                let problems = editor.check_for_problems();
                editor.fix_problems(&problems)?;
                editor.wait_for_particles();
            }
            let problems: Vec<Value> = editor
                .check_for_problems()
                .iter()
                .map(|problem| {
                    let mut entry = json!({
                        "kind": problem.kind.label(),
                        "detail": problem.detail,
                        "fixable": problem.fixable(),
                        "object": problem.object.map(|owner| match owner {
                            crate::scene::Owner::Solid(id) => json!({ "solid": id }),
                            crate::scene::Owner::Entity(id) => json!({ "entity": id }),
                        }),
                    });
                    if let Some(note) = problem.fix_note() {
                        entry["fix"] = json!(note);
                    }
                    entry
                })
                .collect();
            Ok(ToolResult::json(&json!({ "problems": problems })))
        }
        "carve" => {
            editor.carve()?;
            Ok(ToolResult::text(format!("{}. Undo with the undo tool or Ctrl+Z.", editor.message)))
        }
        "carve_with_props" => {
            let defaults = PropCarveOptions::default();
            let flag = |key: &str, default: bool| args.get(key).and_then(Value::as_bool).unwrap_or(default);
            let options = PropCarveOptions {
                cut: PropCut::parse(args.get("shape").and_then(Value::as_str).unwrap_or_default())?,
                through: flag("through", defaults.through),
                snap: flag("snap", defaults.snap),
                padding: optional_number(args, "padding")?.unwrap_or(defaults.padding),
            };
            let brushes = editor.carve_with_props(options)?;
            Ok(ToolResult::json(&json!({
                "brushes": brushes,
                "message": editor.message,
                "selection": selection_json(editor),
            })))
        }
        "make_hollow" => {
            let thickness = optional_number(args, "thickness")?.unwrap_or(crate::editor::DEFAULT_HOLLOW_WIDTH);
            editor.make_hollow(thickness)?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "merge_brushes" => {
            let mode = match args.get("mode").and_then(Value::as_str).unwrap_or("exact") {
                "exact" => crate::editor::MergeMode::Exact,
                "parts" => crate::editor::MergeMode::Parts,
                "hull" => crate::editor::MergeMode::Hull,
                other => return Err(format!("unknown mode {other:?}; use exact, parts or hull")),
            };
            let made = editor.merge_brushes(mode).map_err(|failure| match failure {
                crate::editor::MergeFailure::NotConvex { .. } => {
                    format!("{failure}. Use mode hull to wrap them in one convex brush, or parts to merge only what fits.")
                }
                crate::editor::MergeFailure::Other(message) => message,
            })?;
            Ok(ToolResult::json(&json!({
                "brushes": made,
                "message": editor.message,
                "selection": selection_json(editor),
            })))
        }
        "move_to_world" => {
            editor.move_to_world()?;
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "delete_selection" => {
            let count = editor.delete_selection()?;
            Ok(ToolResult::text(format!(
                "Deleted {count} objects. Undo with the undo tool or Ctrl+Z."
            )))
        }
        "hide_selection" => {
            let count = editor.hide_selection()?;
            Ok(ToolResult::text(format!(
                "Hid {count} objects. Show them with show_all_hidden. Undo with the undo tool or Ctrl+Z."
            )))
        }
        "hide_unselected" => {
            let count = editor.hide_unselected()?;
            Ok(ToolResult::text(format!(
                "Hid {count} objects. Show them with show_all_hidden. Undo with the undo tool or Ctrl+Z."
            )))
        }
        "show_all_hidden" => {
            let count = editor.show_all_hidden()?;
            Ok(ToolResult::text(format!(
                "Showed {count} hidden objects. Undo with the undo tool or Ctrl+Z."
            )))
        }
        "list_visgroups" => Ok(ToolResult::json(&visgroups_json(editor))),
        "create_visgroup" => {
            let name = optional_string(args, "name")?.unwrap_or_default();
            let id = if optional_flag(args, "empty")? == Some(true) {
                editor.create_visgroup(name, color_arg(args)?)?
            } else {
                let options = MoveOptions {
                    leave_others: true,
                    hide: optional_flag(args, "hide")? == Some(true),
                };
                editor.selection_to_new_visgroup(name, options)?
            };
            Ok(ToolResult::json(&json!({ "id": id, "message": editor.message })))
        }
        "move_selection_to_visgroup" => {
            let id = id_arg(args)?;
            if optional_flag(args, "remove")? == Some(true) {
                editor.set_selection_in_visgroup(id, false)?;
            } else {
                let options = MoveOptions {
                    leave_others: optional_flag(args, "keep_others")? != Some(true),
                    hide: optional_flag(args, "hide")? == Some(true),
                };
                editor.selection_to_visgroup(id, options)?;
            }
            Ok(ToolResult::text(editor.message.clone()))
        }
        "set_visgroup_visible" => {
            let visible = optional_flag(args, "visible")?.ok_or("\"visible\" must be true or false")?;
            match (args.get("id").filter(|id| !id.is_null()), auto_group_arg(args)?) {
                (Some(_), _) => editor.set_visgroup_shown(id_arg(args)?, visible)?,
                (None, Some(group)) => editor.set_auto_visgroup_shown(group, visible)?,
                (None, None) if visible => editor.show_all_visgroups()?,
                (None, None) => return Err("give the \"id\" or the \"auto\" group to hide".to_owned()),
            };
            Ok(ToolResult::text(editor.message.clone()))
        }
        "edit_visgroup" => {
            let id = id_arg(args)?;
            let row = editor
                .visgroups
                .user
                .iter()
                .find(|row| row.id == id)
                .ok_or_else(|| format!("no VisGroup has id {id}"))?;
            let name = optional_string(args, "name")?.unwrap_or(&row.name).to_owned();
            let color = color_arg(args)?.unwrap_or(row.color);
            editor.edit_visgroup(id, &name, color)?;
            Ok(ToolResult::text(editor.message.clone()))
        }
        "delete_visgroup" => {
            if optional_flag(args, "purge_empty")? == Some(true) {
                editor.purge_empty_visgroups()?;
            } else {
                editor.delete_visgroup(id_arg(args)?)?;
            }
            Ok(ToolResult::text(editor.message.clone()))
        }
        "select_visgroup" => {
            match auto_group_arg(args)? {
                Some(group) => editor.select_auto_visgroup(group)?,
                None => editor.select_visgroup(id_arg(args)?)?,
            };
            Ok(ToolResult::json(&selection_json(editor)))
        }
        "clip_selection" => {
            let points = args
                .get("points")
                .and_then(Value::as_array)
                .filter(|points| points.len() == 3)
                .ok_or("\"points\" must be three [x, y, z] points")?
                .iter()
                .map(|point| {
                    let numbers: Option<Vec<f64>> = point.as_array()?.iter().map(Value::as_f64).collect();
                    let [x, y, z] = numbers?.try_into().ok()?;
                    Some(DVec3::new(x, y, z))
                })
                .collect::<Option<Vec<DVec3>>>()
                .ok_or("each point must be [x, y, z]")?;
            let keep = match optional_string(args, "keep")?.unwrap_or("both") {
                "both" => Keep::Both,
                "front" => Keep::Front,
                "back" => Keep::Back,
                other => return Err(format!("\"keep\" must be both, front or back, not \"{other}\"")),
            };
            let cut = editor.clip_selection([points[0], points[1], points[2]], keep)?;
            Ok(ToolResult::json(&json!({ "clipped": cut, "message": editor.message })))
        }
        "create_block" => {
            let min = required_vec3(args, "min")?;
            let max = required_vec3(args, "max")?;
            let shape = match optional_string(args, "shape")? {
                Some(name) => mallet_vmf::primitive::Shape::from_label(name)
                    .filter(|shape| *shape != mallet_vmf::primitive::Shape::Arch)
                    .ok_or_else(|| format!("unknown shape \"{name}\"; use block, wedge, cylinder, spike or sphere"))?,
                None => mallet_vmf::primitive::Shape::Block,
            };
            let faces = args.get("faces").and_then(Value::as_u64).map(|faces| faces.clamp(3, 100) as u32);
            let side_materials = side_materials_arg(args)?;
            let previous = optional_string(args, "material")?
                .map(|material| std::mem::replace(&mut editor.material, material.to_owned()));
            let previous_faces = faces.map(|faces| std::mem::replace(&mut editor.block_faces, faces));
            let result = editor.create_primitive(shape, min, max);
            if let Some(previous) = previous {
                editor.material = previous;
            }
            if let Some(previous) = previous_faces {
                editor.block_faces = previous;
            }
            let solid = result?;
            if !side_materials.is_empty() {
                paint_sides(editor, solid, &side_materials)?;
            }
            Ok(ToolResult::json(&json!({ "solid": solid })))
        }
        "create_arch" => {
            let min = required_vec3(args, "min")?;
            let max = required_vec3(args, "max")?;
            let defaults = mallet_vmf::primitive::Arch::default();
            let arch = mallet_vmf::primitive::Arch {
                wall_width: optional_number(args, "wall_width")?.unwrap_or(defaults.wall_width),
                sides: args
                    .get("sides")
                    .and_then(Value::as_u64)
                    .map_or(defaults.sides, |sides| sides.clamp(3, 100) as u32),
                arc: optional_number(args, "arc")?.unwrap_or(defaults.arc),
                start_angle: optional_number(args, "start_angle")?.unwrap_or(defaults.start_angle),
                add_height: optional_number(args, "add_height")?.unwrap_or(defaults.add_height),
            };
            let previous = optional_string(args, "material")?
                .map(|material| std::mem::replace(&mut editor.material, material.to_owned()));
            let result = editor.create_arch(min, max, &arch);
            if let Some(previous) = previous {
                editor.material = previous;
            }
            Ok(ToolResult::json(&json!({ "solids": result? })))
        }
        "create_entity" => {
            let classname = optional_string(args, "classname")?
                .ok_or("\"classname\" is required")?
                .to_owned();
            let origin = required_vec3(args, "origin")?;
            let mut keys = Vec::new();
            if let Some(object) = args.get("keys") {
                let object = object.as_object().ok_or("\"keys\" must be an object of strings")?;
                for (key, value) in object {
                    let value = value
                        .as_str()
                        .ok_or_else(|| format!("key \"{key}\" must have a string value"))?;
                    keys.push((key.clone(), value.to_owned()));
                }
            }
            let id = editor.create_entity(&classname, origin, &keys)?;
            Ok(ToolResult::json(&json!({ "entity": id })))
        }
        "create_overlay" => {
            let point = required_vec3(args, "point")?;
            let side = match args.get("side") {
                None | Some(Value::Null) => {
                    editor
                        .scene
                        .nearest_face(point, mallet_vmf::overlay::DECAL_REACH)
                        .ok_or("no brush face is within 8 units of that point; pass a side id")?
                        .0
                }
                Some(value) => value
                    .as_u64()
                    .and_then(|side| u32::try_from(side).ok())
                    .ok_or("\"side\" must be a side id")?,
            };
            let material = optional_string(args, "material")?.map_or_else(|| editor.material.clone(), str::to_owned);
            let size = optional_numbers::<2>(args, "size")?.map(glam::DVec2::from_array);
            let id = editor.create_overlay(side, point, &material, size)?;
            let sides = editor
                .entity(id)
                .and_then(|entity| entity.get("sides"))
                .unwrap_or_default()
                .split_whitespace()
                .filter_map(|word| word.parse::<u32>().ok())
                .collect::<Vec<_>>();
            Ok(ToolResult::json(&json!({ "entity": id, "sides": sides })))
        }
        "create_decal" => {
            let point = required_vec3(args, "point")?;
            let material = optional_string(args, "material")?.map_or_else(|| editor.material.clone(), str::to_owned);
            let on_face = editor
                .scene
                .nearest_decal_face(point, mallet_vmf::overlay::DECAL_REACH)
                .map_or(point, |(nearest, _)| nearest);
            let id = editor.create_decal(on_face, &material)?;
            Ok(ToolResult::json(&json!({ "entity": id })))
        }
        "send_input" => {
            let actions = args
                .get("actions")
                .and_then(Value::as_array)
                .ok_or("\"actions\" must be an array")?;
            let mut frames = Vec::new();
            for (index, action) in actions.iter().enumerate() {
                frames.extend(input_action(editor, action).map_err(|error| format!("action {index}: {error}"))?);
            }
            let count = frames.len();
            editor.input_queue.extend(frames);
            Ok(ToolResult::text(format!("Delivered {count} frames of input.")))
        }
        "undo" | "redo" => {
            let changed = editor.step_history(name == "redo")?;
            let text = match (changed, name) {
                (true, _) => "Done.",
                (false, "undo") => "Nothing to undo.",
                (false, _) => "Nothing to redo.",
            };
            Ok(ToolResult::text(text))
        }
        "set_grid" => {
            let size = optional_number(args, "size")?;
            let snap = args.get("snap").and_then(Value::as_bool);
            let show = args.get("show").and_then(Value::as_bool);
            let show_3d = args.get("show_3d").and_then(Value::as_bool);
            if size.is_none() && snap.is_none() && show.is_none() && show_3d.is_none() {
                return Err("give \"size\", \"snap\", \"show\" or \"show_3d\"".to_owned());
            }
            if let Some(size) = size {
                let valid =
                    (MIN_GRID..=MAX_GRID).contains(&size) && size.fract() == 0.0 && (size as u32).is_power_of_two();
                if !valid {
                    return Err(format!(
                        "grid size must be a power of two from {MIN_GRID} to {MAX_GRID}"
                    ));
                }
                editor.grid = size;
            }
            if let Some(snap) = snap {
                editor.snap_to_grid = snap;
            }
            if let Some(show) = show {
                editor.show_grid = show;
            }
            if let Some(show_3d) = show_3d {
                editor.show_grid_3d = show_3d;
            }
            Ok(ToolResult::text(format!(
                "Grid is now {}, snapping {}, {} in the 2D views and {} on faces in the 3D views.",
                editor.grid,
                if editor.snap_to_grid { "on" } else { "off" },
                if editor.show_grid { "shown" } else { "hidden" },
                if editor.show_grid_3d { "shown" } else { "hidden" }
            )))
        }
        "set_cordon" => {
            set_cordon(editor, args)?;
            Ok(ToolResult::json(&cordons_status(editor)))
        }
        "center_views" => {
            editor.fit_2d();
            editor.fit_3d();
            Ok(ToolResult::text("Views centred on the map."))
        }
        "set_camera" => set_camera(editor, args),
        "set_viewport_type" => {
            let slot = args
                .get("slot")
                .and_then(Value::as_u64)
                .filter(|slot| *slot < 4)
                .ok_or("\"slot\" must be 0 to 3")? as usize;
            let name = string_arg(args, "type")?;
            let mode = ViewMode::ALL
                .into_iter()
                .find(|mode| mode.key() == name)
                .ok_or_else(|| format!("unknown viewport type \"{name}\""))?;
            editor.layout.set_mode(slot, mode);
            Ok(ToolResult::json(&layout_json(editor)))
        }
        "set_view_2d" => set_view_2d(editor, args),
        "list_lights" => Ok(ToolResult::json(&lights_json(editor, args)?)),
        "soundscape_at" => soundscapes::at_points(editor, args),
        "list_particle_systems" => particles::list(editor, args),
        "describe_particle_system" => particles::describe(editor, args),
        "preview_particle_system" => particles::preview(editor, args),
        "play_particles" => particles::play(editor, args),
        "sound_preview" => {
            if let Some(enabled) = optional_flag(args, "enabled")? {
                editor.config.sound.preview = enabled;
                editor.config.save()?;
            }
            if optional_flag(args, "reload")? == Some(true) {
                editor.sound.reload_scripts();
            }
            if let Some(name) = optional_string(args, "listen")? {
                editor.sound.listen(Some(name));
            }
            let entities = optional_flag(args, "entities")? == Some(true);
            let mut value = sound_json(editor, entities);
            value["listening"] = json!(editor.sound.listening());
            if let Some(name) = optional_string(args, "describe")? {
                value["description"] = match editor.sound.library().outline(name) {
                    Some(outline) => json!({
                        "soundscape": name,
                        "positions": outline.positions,
                        "plays": outline
                            .rows
                            .iter()
                            .map(|row| {
                                json!({
                                    "depth": row.depth,
                                    "kind": match row.kind {
                                        OutlineKind::Dsp => "dsp",
                                        OutlineKind::Loop => "loop",
                                        OutlineKind::Random => "random",
                                        OutlineKind::Wave => "wave",
                                        OutlineKind::Soundscape => "soundscape",
                                        OutlineKind::Problem => "problem",
                                    },
                                    "text": row.text,
                                    "detail": row.detail,
                                })
                            })
                            .collect::<Vec<_>>(),
                    }),
                    None => json!({ "soundscape": name, "problem": "No script read so far defines this soundscape." }),
                };
            }
            if let Some(filter) = optional_string(args, "soundscapes")? {
                value["soundscapes"] = json!(editor.sound.soundscape_names(filter));
            }
            Ok(ToolResult::json(&value))
        }
        name if CONTENT_TOOLS.contains(&name) => {
            let job = content_job(editor, name, args)?;
            let mut learned = Vec::new();
            let result = job(&mut |found| learned.push(found));
            for found in learned {
                keep(editor, found);
            }
            Ok(result)
        }
        "screenshot" => {
            user_view::of_user(args)?;
            let target = match optional_string(args, "viewport")?.unwrap_or("all") {
                "all" => ShotTarget::All,
                "camera" => ShotTarget::Camera,
                "top" => ShotTarget::Top,
                "front" => ShotTarget::Front,
                "side" => ShotTarget::Side,
                "window" => return Err("window screenshots are taken by the window itself".to_owned()),
                other => return Err(format!("unknown viewport \"{other}\"")),
            };
            let share = optional_number(args, "scale")?.unwrap_or(1.0);
            if !(0.1..=1.0).contains(&share) {
                return Err("\"scale\" must be from 0.1 to 1".to_owned());
            }
            let mut result = ToolResult::png(editor.render_png(target, share as f32)?);
            if editor.picture_unfinished(target) {
                result.content.push(Content::Text(UNFINISHED_PICTURE.to_owned()));
            }
            if editor.show_grid_3d && matches!(target, ShotTarget::All | ShotTarget::Camera) {
                result.content.push(Content::Text(GRID_3D_SHOWN.to_owned()));
            }
            Ok(result)
        }
        _ => Err(format!("unknown tool \"{name}\"")),
    }
}

fn edited(result: Result<(), String>) -> Result<ToolResult, String> {
    result.map(|()| ToolResult::text("Done. Undo with the undo tool or Ctrl+Z."))
}

/// Where each 2D view looks and how far it is zoomed.
fn views_2d_json(editor: &Editor) -> Vec<Value> {
    editor
        .views
        .iter()
        .map(|view| {
            json!({
                "view": view.axis.label(),
                "center": [view.center.x, view.center.y],
                "pixels_per_unit": view.scale,
            })
        })
        .collect()
}

/// Where the 3D camera is and which way it looks.
fn camera_json(editor: &Editor) -> Value {
    json!({
        "position": editor.camera.position.to_array(),
        "yaw": editor.camera.yaw,
        "pitch": editor.camera.pitch,
        "fov": editor.camera.fov,
        "draw_distance": editor.camera.far,
    })
}

/// The name tools give the editing tool in use.
fn tool_label(tool: Tool) -> &'static str {
    match tool {
        Tool::Select => "selection",
        Tool::Camera => "camera",
        Tool::Magnify => "magnify",
        Tool::Block => "block",
        Tool::Entity => "entity",
        Tool::Texture => "texture",
        Tool::Clip => "clip",
        Tool::Vertex => "vertex",
        Tool::Overlay => "overlay",
        Tool::Decal => "decal",
        Tool::Cordon => "cordon",
    }
}

fn status_json(editor: &Editor) -> Value {
    let bounds = &editor.scene.bounds;
    let views = views_2d_json(editor);
    let history = editor.document.as_ref().map(|document| &document.history);
    json!({
        "map": editor.document.as_ref().map(|document| document.display_path()),
        "on_disk": editor.document.as_ref().and_then(|document| document.file_state()).map(FileState::key),
        "solids": editor.scene.solid_count,
        "entities": editor.scene.entity_count,
        "bounds": (!bounds.is_empty()).then(|| json!({
            "min": bounds.min.to_array(),
            "max": bounds.max.to_array(),
        })),
        "grid": editor.grid,
        "snap_to_grid": editor.snap_to_grid,
        "show_grid": editor.show_grid,
        "show_grid_3d": editor.show_grid_3d,
        "game_dir": editor.game_dir().map(|dir| dir.display().to_string()),
        "textured_3d": editor.gpu.is_some(),
        "gpu": editor.gpu_info,
        "viewports": layout_json(editor),
        "tab": editor.active_tab(),
        "tab_count": editor.tabs().len(),
        "own_view": editor.in_agent_view(),
        "agent_name": editor.agent_name(),
        "window_tab": editor.window_tab(),
        "timings_ms": {
            "update": editor.timings.update_ms,
            "camera": editor.timings.camera_ms,
            "views_2d": editor.timings.views_2d_ms,
            "previous_frame_cpu": editor.timings.previous_frame_cpu_ms,
            "recent_frame_interval": {
                "min": editor.timings.interval_min_ms,
                "average": editor.timings.interval_average_ms,
                "max": editor.timings.interval_max_ms,
            },
            "recent_intervals": editor.timings.recent_intervals_ms.iter().map(|ms| (ms * 100.0).round() / 100.0).collect::<Vec<_>>(),
        },
        "camera_culling": editor.gpu.as_ref().map(|gpu| json!({
            "chunks": gpu.stats.chunks,
            "chunks_drawn": gpu.stats.chunks_drawn,
            "triangles_drawn": gpu.stats.triangles_drawn,
            "props": gpu.stats.models,
            "props_drawn": gpu.stats.models_drawn,
            "chunks_occluded": gpu.stats.chunks_occluded,
            "props_occluded": gpu.stats.models_occluded,
            "occlusion_boxes_asked": gpu.stats.occlusion_asked,
            "occlusion_boxes_unasked": gpu.stats.occlusion_unasked,
        })),
        "lighting_preview": editor.gpu.as_ref().and_then(|gpu| gpu.lighting_stats()).map(|stats| lighting_stats_json(&stats)),
        "models": {
            "loaded": editor.models.values().filter(|model| model.is_some()).count(),
            "loading": editor.models.loading(),
            "failed": editor.model_errors.len(),
            "failures": model_failures(editor),
        },
        "tool": tool_label(editor.tool),
        "cordons": cordons_status(editor),
        "clip": {
            "points": editor.clipper.points.iter().map(|point| point.to_array()).collect::<Vec<_>>(),
            "keep": match editor.clipper.keep {
                Keep::Both => "both",
                Keep::Front => "front",
                Keep::Back => "back",
            },
            "three_point": editor.clipper.three_point,
        },
        "entity_class": editor.entity_class,
        "fgd": editor.game_data.as_deref().map(|data| json!({
            "files": data.files.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
            "classes": data.len(),
            "missing_includes": data.missing_includes,
        })),
        "properties_open": editor.properties_open,
        "entity_marker": editor.overlay.entity.map(|point| [point.x, point.y, point.z]),
        "selected": editor.selection.len(),
        "material": editor.material,
        "camera": camera_json(editor),
        "views_2d": views,
        "can_undo": history.is_some_and(|history| history.can_undo()),
        "can_redo": history.is_some_and(|history| history.can_redo()),
    })
}

/// Turns one `send_input` action into the frames that perform it.
fn input_action(editor: &Editor, action: &Value) -> Result<Vec<InputFrame>, String> {
    let names: Vec<&str> = match action.get("modifiers") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().ok_or("\"modifiers\" must be strings"))
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("\"modifiers\" must be an array".to_owned()),
    };
    let modifiers = input::parse_modifiers(&names)?;
    if let Some(key) = optional_string(action, "key")? {
        let frames = action.get("hold_frames").and_then(Value::as_u64).unwrap_or(1) as usize;
        let modifier_frames = action
            .get("modifier_frames")
            .and_then(Value::as_u64)
            .map(|frames| frames as usize);
        return input::key_press(key, modifiers, frames, modifier_frames);
    }
    let button = input::parse_button(optional_string(action, "button")?.unwrap_or("primary"))?;
    // `None` for the whole window, in screenshot pixels.
    let viewport = match string_arg(action, "viewport")? {
        "camera" => Some(ShotTarget::Camera),
        "top" => Some(ShotTarget::Top),
        "front" => Some(ShotTarget::Front),
        "side" => Some(ShotTarget::Side),
        "window" => None,
        other => return Err(format!("unknown viewport \"{other}\"")),
    };
    let to_screen = |at: DVec2| match viewport {
        Some(viewport) => editor.viewport_point(viewport, at),
        None => Ok(editor.window_point(at)),
    };
    if let Some(at) = optional_numbers::<2>(action, "click")? {
        let at = to_screen(DVec2::from_array(at))?;
        return Ok(input::click(at, button, modifiers));
    }
    if let Some(at) = optional_numbers::<2>(action, "move")? {
        return Ok(input::move_to(to_screen(DVec2::from_array(at))?, modifiers));
    }
    let path = match action.get("drag").and_then(Value::as_array) {
        Some(points) if points.len() == 2 => points,
        _ => return Err("an action needs \"key\", \"click\", \"move\" or \"drag\" with two points".to_owned()),
    };
    let point = |value: &Value| -> Result<Pos2, String> {
        let pair = match value.as_array().map(Vec::as_slice) {
            Some([x, y]) => x.as_f64().zip(y.as_f64()),
            _ => None,
        };
        let (x, y) = pair.ok_or("drag points must be [x, y]")?;
        to_screen(DVec2::new(x, y))
    };
    Ok(input::drag(point(&path[0])?, point(&path[1])?, button, modifiers))
}

fn tabs_json(editor: &Editor) -> Value {
    let tabs: Vec<Value> = editor
        .tabs()
        .into_iter()
        .zip(editor.file_states())
        .map(|(tab, file)| {
            json!({
                "title": tab.title,
                "path": tab.path,
                "unsaved": tab.dirty,
                "on_disk": file.map(FileState::key),
                "autosave": tab.backup.map(|copy| copy.display().to_string()),
            })
        })
        .collect();
    let agent = editor.config.agents.own_view.then(|| editor.agent_tab());
    json!({ "active": editor.window_tab(), "agent": agent, "tabs": tabs })
}

fn layout_json(editor: &Editor) -> Value {
    json!(editor.layout.modes.iter().map(|mode| mode.label()).collect::<Vec<_>>())
}

/// Builds and applies the matrix the `transform_selection` tool describes.
fn transform_selection(editor: &mut Editor, args: &Value) -> Result<(), String> {
    use crate::transform::{rotation_xyz, Pivot};
    let pivot = match args.get("pivot") {
        None | Some(Value::Null) => Pivot::Center,
        Some(Value::String(name)) => match name.as_str() {
            "center" | "centre" => Pivot::Center,
            "pivot" => Pivot::Placed,
            "origin" => Pivot::Origin,
            other => return Err(format!("unknown pivot \"{other}\"")),
        },
        Some(_) => Pivot::Point(required_vec3(args, "pivot")?),
    };
    let rotate = optional_numbers::<3>(args, "rotate")?.map_or(DVec3::ZERO, DVec3::from_array);
    let scale = optional_numbers::<3>(args, "scale")?.map_or(DVec3::ONE, DVec3::from_array);
    let offset = optional_numbers::<3>(args, "move")?.map_or(DVec3::ZERO, DVec3::from_array);
    let center = editor.pivot_point(pivot);
    let linear = rotation_xyz(rotate) * glam::DMat3::from_diagonal(scale);
    let matrix = glam::DMat4::from_translation(offset) * mallet_vmf::transform::around(center, linear);
    let turn = rotate != DVec3::ZERO || scale.x * scale.y * scale.z < 0.0;
    let saved = editor.config.transform.clone();
    if let Some(lock) = args.get("texture_lock").and_then(Value::as_bool) {
        editor.config.transform.texture_lock = lock;
    }
    if let Some(lock) = args.get("texture_scale_lock").and_then(Value::as_bool) {
        editor.config.transform.texture_scale_lock = lock;
    }
    let result = editor.transform_selection(matrix, turn, center);
    editor.config.transform = saved;
    result?;
    editor.message = "Transformed selection".to_owned();
    Ok(())
}

/// A way a brush face can face, as `create_block` names them for `side_materials`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Facing {
    Top,
    Bottom,
    North,
    South,
    East,
    West,
}

impl Facing {
    /// The way a face with this outward normal faces most.
    fn of(normal: DVec3) -> Self {
        let size = normal.abs();
        if size.z >= size.x && size.z >= size.y {
            if normal.z >= 0.0 {
                Self::Top
            } else {
                Self::Bottom
            }
        } else if size.y >= size.x {
            if normal.y >= 0.0 {
                Self::North
            } else {
                Self::South
            }
        } else if normal.x >= 0.0 {
            Self::East
        } else {
            Self::West
        }
    }
}

/// The `side_materials` argument: the material for each way of facing it names. `sides`
/// stands for the four ways a wall faces, and a way named on its own wins over it.
fn side_materials_arg(args: &Value) -> Result<Vec<(Facing, String)>, String> {
    let named = match args.get("side_materials") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Object(named)) => named,
        Some(_) => return Err("\"side_materials\" must be an object of ways to face and their materials".to_owned()),
    };
    let walls = [Facing::North, Facing::South, Facing::East, Facing::West];
    let mut materials: Vec<(Facing, String)> = Vec::new();
    let set = |facing: Facing, material: &str, materials: &mut Vec<(Facing, String)>| {
        materials.retain(|(other, _)| *other != facing);
        materials.push((facing, material.to_owned()));
    };
    let mut entries: Vec<(&String, &Value)> = named.iter().collect();
    entries.sort_by_key(|(way, _)| !way.eq_ignore_ascii_case("sides"));
    for (way, material) in entries {
        let material = material
            .as_str()
            .map(str::trim)
            .filter(|material| !material.is_empty())
            .ok_or_else(|| format!("the material for \"{way}\" must be a material's name"))?;
        let facings: &[Facing] = match way.to_ascii_lowercase().as_str() {
            "top" => &[Facing::Top],
            "bottom" => &[Facing::Bottom],
            "north" => &[Facing::North],
            "south" => &[Facing::South],
            "east" => &[Facing::East],
            "west" => &[Facing::West],
            "sides" => &walls,
            _ => {
                return Err(format!(
                    "\"{way}\" is not a way a face can face; use top, bottom, north, south, east, west or sides"
                ))
            }
        };
        for facing in facings {
            set(*facing, material, &mut materials);
        }
    }
    Ok(materials)
}

/// Gives the faces of a brush that was just made the materials `side_materials` names
/// for the way each faces, and joins that to the step that made the brush.
fn paint_sides(editor: &mut Editor, solid: u32, side_materials: &[(Facing, String)]) -> Result<(), String> {
    let chosen: std::collections::HashMap<u32, &String> = editor
        .brush_faces(&[solid])
        .iter()
        .filter_map(|face| {
            let facing = Facing::of(face.normal());
            let (_, material) = side_materials.iter().find(|(wanted, _)| *wanted == facing)?;
            Some((face.side.id, material))
        })
        .collect();
    if chosen.is_empty() {
        return Ok(());
    }
    let sides: std::collections::BTreeSet<u32> = chosen.keys().copied().collect();
    editor.edit_sides(&sides, None, |side, _| {
        if let Some(material) = chosen.get(&side.id) {
            side.material.clone_from(material);
        }
    })?;
    if let Some(document) = editor.document.as_mut() {
        document.history.join_latest(2);
    }
    Ok(())
}

/// The `paste` tool: pastes the clipboard where and how the arguments say.
fn paste(editor: &mut Editor, args: &Value) -> Result<(), String> {
    let (at, options) = paste_options(editor, args)?;
    if options.around_pivot && editor.clipboard.pivot.is_none() {
        return Err(
            "no pivot was placed when the objects were copied; set one with set_pivot and copy again".to_owned(),
        );
    }
    editor.paste(at, &options)?;
    Ok(())
}

/// Where to paste and the Paste Special options, as `paste` and `insert_map` take them.
fn paste_options(
    editor: &Editor,
    args: &Value,
) -> Result<(crate::editor::PasteAt, crate::editor::PasteOptions), String> {
    use crate::editor::{PasteAt, PasteOptions};
    let at = match args.get("at") {
        None | Some(Value::Null) => PasteAt::Original,
        Some(Value::String(name)) => match name.as_str() {
            "original" => PasteAt::Original,
            "cursor" => editor.paste_point(),
            other => return Err(format!("unknown paste point \"{other}\"")),
        },
        Some(_) => PasteAt::Center(required_vec3(args, "at")?),
    };
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
    let copies = match args.get("copies") {
        None | Some(Value::Null) => 1,
        Some(value) => value
            .as_u64()
            .and_then(|copies| u32::try_from(copies).ok())
            .ok_or("copies must be a whole number")?,
    };
    let options = PasteOptions {
        copies,
        start_at_original: false,
        offset: optional_numbers::<3>(args, "offset")?.map_or(DVec3::ZERO, DVec3::from_array),
        rotation: optional_numbers::<3>(args, "rotation")?.map_or(DVec3::ZERO, DVec3::from_array),
        around_pivot: flag("around_pivot"),
        prefix: text("prefix"),
        suffix: text("suffix"),
        unique_names: flag("unique_names"),
        group: flag("group"),
    };
    Ok((at, options))
}

/// A world axis named `x`, `y` or `z`, as an index.
fn axis_arg(args: &Value, key: &str) -> Result<usize, String> {
    match string_arg(args, key)?.to_ascii_lowercase().as_str() {
        "x" => Ok(0),
        "y" => Ok(1),
        "z" => Ok(2),
        other => Err(format!("\"{key}\" must be x, y or z, not \"{other}\"")),
    }
}

fn selection_json(editor: &mut Editor) -> Value {
    objects::selection_json(editor)
}

fn set_camera(editor: &mut Editor, args: &Value) -> Result<ToolResult, String> {
    let camera = &mut editor.camera;
    if let Some(position) = optional_numbers::<3>(args, "position")? {
        camera.position = DVec3::from_array(position);
    }
    if let Some(yaw) = optional_number(args, "yaw")? {
        camera.yaw = yaw.rem_euclid(360.0);
    }
    if let Some(pitch) = optional_number(args, "pitch")? {
        camera.set_pitch(pitch);
    }
    if let Some(distance) = optional_number(args, "draw_distance")? {
        camera.far = distance.clamp(256.0, 1_048_576.0);
    }
    if let Some(target) = optional_numbers::<3>(args, "look_at")? {
        let direction = DVec3::from_array(target) - camera.position;
        if direction.length_squared() > 0.0 {
            let target = DVec3::from_array(target);
            camera.set_view(camera.position, target);
        }
    }
    Ok(ToolResult::json(&json!({
        "position": camera.position.to_array(),
        "yaw": camera.yaw,
        "pitch": camera.pitch,
        "draw_distance": camera.far,
    })))
}

fn set_view_2d(editor: &mut Editor, args: &Value) -> Result<ToolResult, String> {
    let index = match string_arg(args, "view")? {
        "top" => 0,
        "front" => 1,
        "side" => 2,
        other => return Err(format!("unknown view \"{other}\"; use top, front or side")),
    };
    let view = &mut editor.views[index];
    if let Some(center) = optional_numbers::<2>(args, "center")? {
        view.center = DVec2::from_array(center);
    }
    if let Some(scale) = optional_number(args, "pixels_per_unit")? {
        view.set_scale(scale);
    }
    Ok(ToolResult::json(&json!({
        "view": view.axis.label(),
        "center": [view.center.x, view.center.y],
        "pixels_per_unit": view.scale,
    })))
}

/// What the lighting preview drew in its latest frame.
fn lighting_stats_json(stats: &crate::render3d::LightingStats) -> Value {
    json!({
        "lights": stats.lights,
        "texture_light_patches": stats.texture_lights,
        "lit_everywhere": stats.everywhere,
        "grid_cells": stats.grid_cells,
        "most_lights_in_a_cell": stats.busiest_cell,
        "shadowed_lights": stats.shadowed,
        "lights_with_small_shadows": stats.small_shadowed,
        "lights_waiting_for_small_shadows": stats.waiting,
        "3d_skybox": stats.skybox.map(|bounds| json!({ "min": bounds.min.to_array(), "max": bounds.max.to_array() })),
        "luxels": stats.luxels,
        "luxels_coarser_than_asked": stats.luxel_scale,
        "luxel_bake_progress": stats.baking,
        "faces_show_baked_luxels": stats.luxels_shown,
        "shadow_map_layers": stats.shadow_layers,
        "shadow_maps_drawn_last_frame": stats.shadow_maps_drawn,
        "glows": stats.glows,
        "bounced_light": {
            "patches": stats.bounce_patches,
            "ambient_cubes": stats.bounce_cubes,
            "shown": stats.bounce_shown,
            "working": stats.bounce_working,
            "average_reflectivity": stats.bounce_reflectivity,
            "average_bounced": stats.bounce_average,
        },
    })
}

/// The `sound_preview` tool: what the preview plays and, with `entities`, the map's
/// sound entities as the game sets them up.
fn sound_json(editor: &Editor, entities: bool) -> Value {
    let mut value = json!({
        "enabled": editor.config.sound.preview,
        "status": serde_json::to_value(editor.sound.status()).unwrap_or(Value::Null),
    });
    if entities {
        let sounds = &editor.scene.sounds;
        let point = |point: glam::DVec3| json!([point.x, point.y, point.z]);
        let soundscapes: Vec<Value> = sounds
            .soundscapes
            .iter()
            .map(|soundscape| {
                json!({
                    "entity": soundscape.instance.unwrap_or(soundscape.entity),
                    "from_instance": soundscape.instance.is_some(),
                    "kind": match soundscape.kind {
                        SoundscapeKind::Normal => "env_soundscape",
                        SoundscapeKind::Proxy => "env_soundscape_proxy",
                        SoundscapeKind::Triggerable => "env_soundscape_triggerable",
                    },
                    "targetname": soundscape.targetname,
                    "origin": point(soundscape.origin),
                    "radius": soundscape.radius,
                    "soundscape": soundscape.soundscape,
                    "enabled": soundscape.enabled,
                    "positions": soundscape.positions.iter().map(|position| position.map(point)).collect::<Vec<_>>(),
                    "problem": soundscape.problem,
                })
            })
            .collect();
        let triggers: Vec<Value> = sounds
            .triggers
            .iter()
            .map(|trigger| {
                json!({
                    "entity": trigger.instance.unwrap_or(trigger.entity),
                    "from_instance": trigger.instance.is_some(),
                    "soundscape_entity": trigger.soundscape.map(|id| sounds.shown_id(id)),
                    "min": point(trigger.bounds.min),
                    "max": point(trigger.bounds.max),
                    "enabled": trigger.enabled,
                })
            })
            .collect();
        let ambients: Vec<Value> = sounds
            .ambients
            .iter()
            .map(|ambient| {
                json!({
                    "entity": ambient.instance.unwrap_or(ambient.entity),
                    "from_instance": ambient.instance.is_some(),
                    "targetname": ambient.targetname,
                    "origin": point(ambient.origin),
                    "sound": ambient.sound,
                    "volume": ambient.volume,
                    "pitch": ambient.pitch,
                    "radius": ambient.radius,
                    "soundlevel": ambient.soundlevel,
                    "everywhere": ambient.everywhere,
                    "start_silent": ambient.start_silent,
                    "looped": ambient.looped,
                    "plays_at_start": ambient.plays_at_start(),
                })
            })
            .collect();
        value["soundscape_entities"] = json!(soundscapes);
        value["trigger_soundscapes"] = json!(triggers);
        value["ambient_generics"] = json!(ambients);
    }
    value
}

/// The `list_lights` tool: the map's lighting as the preview reads it.
fn lights_json(editor: &Editor, args: &Value) -> Result<Value, String> {
    let pattern = optional_string(args, "classname")?.unwrap_or("");
    let options = &editor.config.lighting;
    let lighting = &editor.scene.lighting;
    let lights: Vec<Value> = lighting
        .lights
        .iter()
        .filter(|light| pattern.is_empty() || classname_matches(pattern, &light.classname))
        .map(|light| {
            let falloff = match light.falloff {
                Falloff::Inverse {
                    constant,
                    linear,
                    quadratic,
                    cap,
                    fade_start,
                    fade_end,
                    max_distance,
                } => json!({
                    "type": "inverse",
                    "constant": constant,
                    "linear": linear,
                    "quadratic": quadratic,
                    "cap": cap.is_finite().then_some(cap),
                    "fade": (fade_end > fade_start).then_some([fade_start, fade_end]),
                    "max_distance": (max_distance > 0.0).then_some(max_distance),
                }),
                Falloff::Projected { far } => json!({ "type": "projected", "far": far }),
                Falloff::Radius { radius } => json!({ "type": "radius", "radius": radius }),
                Falloff::None => json!({ "type": "none" }),
            };
            json!({
                "entity": light.entity,
                "classname": light.classname,
                "kind": format!("{:?}", light.kind).to_lowercase(),
                "origin": light.origin.to_array(),
                "direction": light.direction.to_array(),
                "ldr": light.ldr.to_array(),
                "hdr": light.hdr.to_array(),
                "falloff": falloff,
                "reach": light.reach(options.hdr, options.light_cutoff()),
                "cone": light.cone.map(|cone| json!({
                    "inner_degrees": cone.inner_degrees(),
                    "outer_degrees": cone.outer_degrees(),
                    "focus": cone.exponent,
                })),
                "appearance": light.pattern,
                "starts_dark": light.starts_dark,
                "casts_shadows": light.shadows,
                "dynamic": light.dynamic,
                "lights": format!("{:?}", light.receivers).to_lowercase(),
                "projection": light.projection.as_ref().map(|projection| json!({
                    "texture": projection.texture,
                    "fov": projection.fov,
                    "near": projection.near,
                })),
                "sun_spread_degrees": (light.spread > 0.0).then_some(light.spread),
            })
        })
        .collect();
    let mut used: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for face in editor.scene.meshes.iter().flat_map(|mesh| &mesh.faces) {
        let Some(material) = &face.material else {
            continue;
        };
        let key = material.replace('\\', "/").to_ascii_lowercase();
        if editor.texture_lights.contains_key(&key) {
            *used.entry(key).or_default() += 1;
        }
    }
    let texture_lights: Vec<Value> = used
        .into_iter()
        .map(|(material, faces)| {
            let light = editor.texture_lights[&material];
            json!({ "material": material, "faces": faces, "ldr": light.ldr.to_array(), "hdr": light.hdr.to_array() })
        })
        .collect();
    let mut result = json!({
        "hdr": options.hdr,
        "lights": lights,
        "sky_light": lighting.ambient.map(|ambient| json!({ "ldr": ambient.ldr.to_array(), "hdr": ambient.hdr.to_array() })),
        "fog": lighting.fog.map(|fog| json!({
            "color": fog.color.to_array(),
            "start": fog.start,
            "end": fog.end,
            "max_density": fog.max_density,
            "blend": fog.blend.map(|(color, direction)| json!({ "color": color.to_array(), "direction": direction.to_array() })),
        })),
        "sky": {
            "name": lighting.sky.name,
            "painted": lighting.sky.paint.is_some(),
            "sun_glow": lighting.sky.sun.map(|(toward, color, size)| json!({
                "toward": toward.to_array(),
                "color": color.to_array(),
                "size_degrees": size,
            })),
        },
        "glows": lighting.glows.len(),
        "beams": lighting.beams.len(),
        "texture_lights_listed": editor.texture_lights.len(),
        "texture_lights_in_map": texture_lights,
        "preview": editor.gpu.as_ref().and_then(|gpu| gpu.lighting_stats()).map(|stats| lighting_stats_json(&stats)),
    });
    if args.get("catalogue").and_then(Value::as_bool) == Some(true) {
        result["catalogue"] = CATALOGUE
            .iter()
            .map(|class| {
                json!({
                    "classname": class.classname,
                    "group": class.group.label(),
                    "description": class.description,
                    "preview": class.preview,
                })
            })
            .collect();
    }
    Ok(result)
}

fn classname_matches(pattern: &str, classname: &str) -> bool {
    objects::matches_pattern(pattern, classname)
}

/// Merges `changes` into `target`: objects merge key by key, anything else replaces.
fn merge(target: &mut Value, changes: &Value) {
    match (target, changes) {
        (Value::Object(target), Value::Object(changes)) => {
            for (key, change) in changes {
                merge(target.entry(key.clone()).or_insert(Value::Null), change);
            }
        }
        (target, change) => *target = change.clone(),
    }
}

/// The id of the compile a `compile_map` result is about.
pub fn asked_compile(result: &ToolResult) -> Option<u64> {
    let Some(Content::Text(text)) = result.content.first() else {
        return None;
    };
    serde_json::from_str::<Value>(text).ok()?.get("id")?.as_u64()
}

/// Stops the running compile, the one with an id, or every compile that runs or waits.
fn cancel_compile(editor: &mut Editor, id: Option<u64>, all: bool) -> Result<String, String> {
    if all {
        let waiting = editor.compiles.clear_waiting();
        let running = if editor.cancel_compile() { "Cancelling the running compile" } else { "No compile is running" };
        return Ok(format!("{running}; took {waiting} out of the queue."));
    }
    let Some(id) = id else {
        return Ok(if editor.cancel_compile() { "Cancelling the compile." } else { "No compile is running." }.to_owned());
    };
    if editor.compiles.remove(id) {
        return Ok(format!("Took compile {id} out of the queue."));
    }
    let running = editor.compiles.job(id).ok_or_else(|| format!("there is no compile with id {id}"))?.is_running();
    if running {
        editor.cancel_compile();
        Ok(format!("Cancelling compile {id}."))
    } else {
        Ok(format!("Compile {id} has already ended."))
    }
}

/// How a compile stands in one word, and why it failed.
fn compile_state(outcome: Option<&Outcome>) -> (&'static str, Option<&str>) {
    match outcome {
        None => ("running", None),
        Some(Outcome::Succeeded) => ("succeeded", None),
        Some(Outcome::Failed(error)) => ("failed", Some(error)),
        Some(Outcome::Cancelled) => ("cancelled", None),
    }
}

/// A compile for `compile_map` and `compile_status`: the one with an id, or the running or
/// last one, with the rest of the queue.
pub fn compile_status_json(editor: &Editor, id: Option<u64>, lines: usize) -> Result<Value, String> {
    let queue: Vec<Value> = editor
        .compiles
        .waiting()
        .map(|waiting| {
            json!({
                "id": waiting.id,
                "map": waiting.request.map,
                "file": waiting.request.file,
                "preset": waiting.request.preset,
            })
        })
        .collect();
    let finished: Vec<Value> = editor
        .compiles
        .finished()
        .map(|job| {
            let state = job.lock();
            json!({
                "id": job.id(),
                "map": state.map,
                "preset": state.preset,
                "state": compile_state(state.outcome.as_ref()).0,
                "errors": state.errors(),
                "warnings": state.warnings(),
            })
        })
        .collect();
    if let Some((id, place)) = id.and_then(|id| Some((id, editor.compiles.place(id)?))) {
        let waiting = &queue[place - 1];
        return Ok(json!({
            "id": id,
            "state": "waiting",
            "place": place,
            "map": waiting["map"],
            "preset": waiting["preset"],
            "running": editor.compiles.current().map(|job| job.lock().map.clone()),
            "queue": queue,
        }));
    }
    let job = match id {
        Some(id) => Some(editor.compiles.job(id).ok_or_else(|| format!("there is no compile with id {id}"))?),
        None => editor.compiles.current(),
    };
    let Some(job) = job else {
        return Ok(json!({ "state": "none", "message": "Nothing has been compiled yet." }));
    };
    let id = job.id();
    let job = job.lock();
    let (state, error) = compile_state(job.outcome.as_ref());
    let steps: Vec<Value> = job
        .steps
        .iter()
        .map(|step| {
            json!({
                "title": step.title,
                "status": format!("{:?}", step.status).to_lowercase(),
                "seconds": step.time().map(|time| (time.as_secs_f64() * 10.0).round() / 10.0),
                "progress": step.progress,
                "command": step.command,
            })
        })
        .collect();
    let problems: Vec<Value> = job
        .problems
        .iter()
        .take(100)
        .map(|problem| {
            json!({
                "severity": if problem.severity == Severity::Error { "error" } else { "warning" },
                "step": job.steps.get(problem.step).map(|step| step.title.clone()),
                "text": problem.text,
                "brush": problem.brush,
                "position": problem.position.map(|point| [point.x, point.y, point.z]),
            })
        })
        .collect();
    let tail: Vec<&str> = job
        .lines
        .iter()
        .skip(job.lines.len().saturating_sub(lines))
        .map(|line| line.text.as_str())
        .collect();
    Ok(json!({
        "id": id,
        "state": state,
        "error": error,
        "map": job.map,
        "file": job.file,
        "preset": job.preset,
        "seconds": (job.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        "progress": (job.progress() * 100.0).round() / 100.0,
        "steps": steps,
        "errors": job.errors(),
        "warnings": job.warnings(),
        "problems": problems,
        "leaked": job.leaked,
        "leak_line_shown": editor.pointfile.is_some(),
        "output": tail,
        "queue": queue,
        "finished": finished,
    }))
}

/// Folders whose materials are not meant for brushes.
const NON_BRUSH_FOLDERS: [&str; 9] = [
    "models/",
    "particle/",
    "particles/",
    "vgui/",
    "hud/",
    "console/",
    "sprites/",
    "editor/",
    "effects/",
];

fn face_json(face: &FaceInfo) -> Value {
    let axis = |axis: &mallet_vmf::TexAxis| {
        json!({
            "axis": [axis.axis.x, axis.axis.y, axis.axis.z],
            "shift": axis.offset,
            "scale": axis.scale,
        })
    };
    let normal = face.normal();
    let center = face.center();
    json!({
        "side": face.side.id,
        "solid": face.solid,
        "material": face.side.material,
        "normal": [normal.x, normal.y, normal.z],
        "center": [center.x, center.y, center.z],
        "u": axis(&face.side.uaxis),
        "v": axis(&face.side.vaxis),
        "rotation": face.side.rotation.unwrap_or(0.0),
        "lightmap_scale": face.side.lightmap_scale,
    })
}

fn connection_json(connection: &Connection) -> Value {
    json!({
        "output": connection.output,
        "target": connection.target,
        "input": connection.input,
        "parameter": connection.parameter,
        "delay": connection.delay,
        "refires": connection.refires,
    })
}

/// An output with where it comes from, the entities it reaches and what is wrong with it.
fn wire_json(logic: &crate::logic::LogicIndex, wire: &crate::logic::Wire) -> Value {
    let mut value = connection_json(&wire.connection);
    value["source"] = json!(wire.source);
    value["source_name"] = json!(logic.short_label(wire.source));
    value["row"] = json!(wire.row);
    value["targets"] = json!(wire.targets);
    if !wire.issues.is_empty() {
        value["issues"] = json!(wire.issues.iter().map(|issue| issue.text.as_str()).collect::<Vec<_>>());
    }
    value
}

fn connection_arg(value: &Value) -> Result<Connection, String> {
    let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
    let connection = Connection {
        output: text("output"),
        target: text("target"),
        input: text("input"),
        parameter: text("parameter"),
        delay: value.get("delay").and_then(Value::as_f64).unwrap_or(0.0),
        refires: value.get("refires").and_then(Value::as_i64).unwrap_or(-1) as i32,
    };
    if connection.output.is_empty() || connection.input.is_empty() {
        return Err("\"output\" and \"input\" are required".to_owned());
    }
    Ok(connection)
}

fn class_json(class: &EntityClass) -> Value {
    let properties: Vec<Value> = class
        .properties
        .iter()
        .map(|property| {
            let mut value = json!({
                "name": property.name,
                "type": property.kind,
                "display": property.display,
                "default": property.default,
                "description": property.description,
            });
            if !property.choices.is_empty() {
                value["choices"] = property
                    .choices
                    .iter()
                    .map(
                        |choice| json!({ "value": choice.value, "name": choice.name, "default_on": choice.default_on }),
                    )
                    .collect();
            }
            if property.read_only {
                value["read_only"] = json!(true);
            }
            value
        })
        .collect();
    let ports = |ports: &[mallet_content::Port]| -> Vec<Value> {
        ports
            .iter()
            .map(|port| json!({ "name": port.name, "type": port.kind, "description": port.description }))
            .collect()
    };
    json!({
        "name": class.name,
        "kind": match class.kind {
            ClassKind::Base => "base",
            ClassKind::Point => "point",
            ClassKind::Solid => "solid",
        },
        "description": class.description,
        "bases": class.bases,
        "size": class.size,
        "color": class.color,
        "model": class.studio,
        "uses_model_key": class.studio_from_model,
        "properties": properties,
        "inputs": ports(&class.inputs),
        "outputs": ports(&class.outputs),
    })
}

/// What the instance entity `id` places, as get_entity and reload_instances give it.
fn instance_json(editor: &Editor, id: u32) -> Value {
    let problems: Vec<&str> = editor
        .scene
        .instance_problems
        .iter()
        .filter(|problem| problem.entity == id)
        .map(|problem| problem.detail.as_str())
        .collect();
    match editor.scene.instance_info.get(&id) {
        Some(info) => json!({
            "shown": true,
            "files": info.files.iter().map(|path| path.display().to_string()).collect::<Vec<_>>(),
            "solids": info.solids,
            "entities": info.entities,
            "lights": info.lights,
            "problems": problems,
        }),
        None => json!({ "shown": false, "problems": problems }),
    }
}

fn entity_details(entity: &Entity) -> Value {
    let keys: Vec<[&str; 2]> = entity
        .items
        .iter()
        .filter_map(|item| match item {
            EntityItem::Key(pair) => Some([pair.key.as_str(), pair.value.as_str()]),
            _ => None,
        })
        .collect();
    let connections: Vec<[&str; 2]> = entity
        .items
        .iter()
        .filter_map(|item| match item {
            EntityItem::Other(block) if block.name.eq_ignore_ascii_case("connections") => Some(block),
            _ => None,
        })
        .flat_map(|block| block.pairs().map(|pair| [pair.key.as_str(), pair.value.as_str()]))
        .collect();
    let solids: Vec<Option<u32>> = entity.solids().map(|solid| solid.id()).collect();
    json!({
        "id": entity.id(),
        "classname": entity.classname(),
        "keys": keys,
        "connections": connections,
        "solids": solids,
        "editor_color": entity.editor_color(),
    })
}

/// The displacement tools: Create, Destroy, reading displacements, painting them, and
/// Sew, Subdivide, Noise, Invert Alpha and the elevation and scale attributes.
fn displacement_tool(editor: &mut Editor, name: &str, args: &Value) -> Result<ToolResult, String> {
    let mut sides: std::collections::BTreeSet<u32> = id_list(args, "sides")?.into_iter().collect();
    if sides.is_empty() {
        sides = editor.displacement_sides();
    }
    if sides.is_empty() {
        return Err("pass sides, or select faces or brushes first".to_owned());
    }
    let report = |editor: &Editor, vertices: bool| {
        let collapsed = editor.collapsed_vertices_by_side();
        let patches: Vec<Value> = editor
            .displacement_patches(&sides)
            .iter()
            .map(|(solid, patch)| displacement_json(*solid, patch, vertices, collapsed.get(&patch.side)))
            .collect();
        ToolResult::json(&json!({ "displacements": patches }))
    };
    match name {
        "create_displacement" => {
            let power = optional_number(args, "power")?.map_or(crate::editor::DEFAULT_POWER, |power| power as u32);
            editor.create_displacements(&sides, power)?;
            Ok(report(editor, false))
        }
        "destroy_displacement" => {
            let count = editor.destroy_displacements(&sides)?;
            Ok(ToolResult::text(format!(
                "Destroyed {}. Undo with the undo tool.",
                crate::editor::displacement_count(count)
            )))
        }
        "get_displacement" => Ok(report(
            editor,
            args.get("vertices").and_then(Value::as_bool).unwrap_or(false),
        )),
        "paint_displacement" => {
            let points = args
                .get("points")
                .and_then(Value::as_array)
                .filter(|points| !points.is_empty())
                .ok_or("\"points\" must be a list of [x, y, z] positions")?;
            let points = points
                .iter()
                .map(|point| {
                    let numbers: Option<Vec<f64>> = point.as_array()?.iter().map(Value::as_f64).collect();
                    let [x, y, z]: [f64; 3] = numbers?.try_into().ok()?;
                    Some(DVec3::new(x, y, z))
                })
                .collect::<Option<Vec<DVec3>>>()
                .ok_or("every point must be three numbers")?;
            let alpha = match optional_string(args, "mode")?.unwrap_or("geometry") {
                "geometry" => false,
                "alpha" => true,
                other => return Err(format!("unknown mode \"{other}\"")),
            };
            let effect = match optional_string(args, "effect")?.unwrap_or("raise") {
                "raise" => displacement::Effect::Raise,
                "raise_to" => displacement::Effect::RaiseTo,
                "smooth" => displacement::Effect::Smooth,
                other => return Err(format!("unknown effect \"{other}\"")),
            };
            let axis = match optional_string(args, "axis")?.unwrap_or("face_normal") {
                "face_normal" => displacement::PaintAxis::FaceNormal,
                "x" => displacement::PaintAxis::Direction(DVec3::X),
                "y" => displacement::PaintAxis::Direction(DVec3::Y),
                "z" => displacement::PaintAxis::Direction(DVec3::Z),
                other => return Err(format!("unknown axis \"{other}\"")),
            };
            let falloff = match optional_string(args, "falloff")?.unwrap_or("soft") {
                "soft" => displacement::Falloff::Soft,
                "hard" => displacement::Falloff::Hard,
                other => return Err(format!("unknown falloff \"{other}\"")),
            };
            let radius = optional_number(args, "radius")?.unwrap_or(crate::editor::DEFAULT_RADIUS);
            if radius.is_nan() || radius <= 0.0 {
                return Err("\"radius\" must be above zero".to_owned());
            }
            let (channel, amount) = if alpha {
                (
                    displacement::Channel::Alpha,
                    optional_number(args, "value")?.unwrap_or(crate::editor::DEFAULT_ALPHA),
                )
            } else {
                (
                    displacement::Channel::Geometry,
                    optional_number(args, "distance")?.unwrap_or(crate::editor::DEFAULT_DISTANCE),
                )
            };
            let autosew = !alpha && args.get("autosew").and_then(Value::as_bool).unwrap_or(true);
            let stroke = crate::scene::next_generation();
            let mut touched = false;
            for center in points {
                let dab = displacement::Dab {
                    center,
                    radius,
                    falloff,
                    effect,
                    channel,
                    amount,
                    axis,
                };
                touched |= editor.paint_displacements(&sides, &dab, autosew, stroke)? > 0;
            }
            if !touched {
                return Err(format!(
                    "no vertex of the displacements lies within {radius} units of the points"
                ));
            }
            Ok(report(editor, false))
        }
        "sculpt_displacement" => {
            let points = args
                .get("points")
                .and_then(Value::as_array)
                .filter(|points| !points.is_empty())
                .ok_or("\"points\" must be a list of [x, y] pixels of the camera viewport")?
                .iter()
                .map(|point| {
                    let numbers: Option<Vec<f64>> = point.as_array()?.iter().map(Value::as_f64).collect();
                    let [x, y]: [f64; 2] = numbers?.try_into().ok()?;
                    Some(DVec2::new(x, y))
                })
                .collect::<Option<Vec<DVec2>>>()
                .ok_or("every point must be two numbers")?;
            let mut settings = crate::editor::SculptSettings::default();
            let tool = optional_string(args, "tool")?.unwrap_or("push");
            settings.tool = match tool {
                "push" | "smooth" => crate::editor::SculptTool::Push,
                "carve" => crate::editor::SculptTool::Carve,
                "blend" => crate::editor::SculptTool::Blend,
                other => return Err(format!("unknown tool \"{other}\"")),
            };
            settings.direction = match optional_string(args, "direction")?.unwrap_or("brush_center") {
                "brush_center" => crate::editor::SculptDirection::BrushCenter,
                "screen" => crate::editor::SculptDirection::Screen,
                "x" => crate::editor::SculptDirection::X,
                "y" => crate::editor::SculptDirection::Y,
                "z" => crate::editor::SculptDirection::Z,
                other => return Err(format!("unknown direction \"{other}\"")),
            };
            settings.adaptive = match optional_string(args, "offset_mode")?.unwrap_or("absolute") {
                "absolute" => false,
                "adaptive" => true,
                other => return Err(format!("unknown offset mode \"{other}\"")),
            };
            settings.attenuated = match optional_string(args, "density")?.unwrap_or("additive") {
                "additive" => false,
                "attenuated" => true,
                other => return Err(format!("unknown density \"{other}\"")),
            };
            let percentage = |key: &str, default: f64| -> Result<f64, String> {
                Ok(optional_number(args, key)?.unwrap_or(default).clamp(0.0, 100.0))
            };
            settings.distance = optional_number(args, "distance")?.unwrap_or(settings.distance);
            settings.percent = optional_number(args, "percent")?.unwrap_or(settings.percent);
            settings.smoothing = percentage("smoothing", settings.smoothing)?;
            settings.falloff_position = percentage("falloff_position", settings.falloff_position)?;
            settings.falloff_final = percentage("falloff_final", settings.falloff_final)?;
            settings.blend_amount = percentage("amount", settings.blend_amount)?;
            settings.texture = optional_number(args, "texture")?.map_or(settings.texture, |texture| {
                (texture.round() as i64).clamp(1, 4) as usize - 1
            });
            settings.autosew = args.get("autosew").and_then(Value::as_bool).unwrap_or(true);
            if let Some(profile) = args.get("profile").filter(|profile| !profile.is_null()) {
                settings.profile = profile
                    .as_array()
                    .and_then(|values| {
                        values
                            .iter()
                            .map(|value| Some(value.as_f64()?.clamp(0.0, 1.0)))
                            .collect()
                    })
                    .filter(|profile: &Vec<f64>| profile.len() >= 2)
                    .ok_or("\"profile\" must be a list of at least two numbers from 0 to 1")?;
            }
            let reverse = args.get("reverse").and_then(Value::as_bool).unwrap_or(false);
            let radius = optional_number(args, "radius")?.unwrap_or(crate::editor::DEFAULT_SCULPT_RADIUS);
            if radius.is_nan() || radius <= 0.0 {
                return Err("\"radius\" must be above zero".to_owned());
            }
            let slot = editor.slot_for(ShotTarget::Camera)?;
            let rect = editor.slot_rect(slot).ok_or("the camera viewport is not on show")?;
            let to_window = |editor: &Editor, point: DVec2| -> Result<DVec2, String> {
                let at = editor.viewport_point(ShotTarget::Camera, point)?;
                Ok(DVec2::new(f64::from(at.x), f64::from(at.y)))
            };
            settings.radius = to_window(editor, points[0] + DVec2::X * radius)?.distance(to_window(editor, points[0])?);
            let stroke = crate::scene::next_generation();
            let mut memory = mallet_vmf::displacement::StrokeMemory::default();
            let mut previous = None;
            let mut changed = 0;
            for point in points {
                let center = to_window(editor, point)?;
                changed += editor.sculpt_step(
                    &sides,
                    &settings,
                    rect,
                    center,
                    previous.unwrap_or(center),
                    reverse,
                    tool == "smooth",
                    &mut memory,
                    stroke,
                )?;
                previous = Some(center);
            }
            if changed == 0 {
                return Err(
                    "the brush changed nothing: put it over the displacements, with brush_center or adaptive over \
                     one of them, and give carve at least two points"
                        .to_owned(),
                );
            }
            Ok(report(editor, false))
        }
        "edit_displacements" => {
            if string_arg(args, "action")? == "select_adjacent" {
                let added = editor.select_adjacent_displacements(&sides)?;
                let mut result = report(editor, false);
                result.content.insert(
                    0,
                    crate::mcp::Content::Text(format!(
                        "Added {} to the face selection.",
                        crate::editor::displacement_count(added)
                    )),
                );
                return Ok(result);
            }
            let count = match string_arg(args, "action")? {
                "sew" => editor.sew_displacements(&sides)?,
                "subdivide" => editor.subdivide_displacements(&sides)?,
                "noise" => editor.displacement_noise(
                    &sides,
                    optional_number(args, "min")?.unwrap_or(0.0),
                    optional_number(args, "max")?.unwrap_or(16.0),
                    optional_number(args, "rockiness")?.unwrap_or(0.5),
                )?,
                "invert_alpha" => editor.invert_displacement_alpha(&sides)?,
                "elevation" => editor.set_displacement_elevation(
                    &sides,
                    optional_number(args, "elevation")?.ok_or("\"elevation\" is required")?,
                )?,
                "scale" => editor.scale_displacements(
                    &sides,
                    optional_number(args, "factor")?.ok_or("\"factor\" is required")?,
                )?,
                "power" => editor.set_displacement_power(
                    &sides,
                    optional_number(args, "power")?.ok_or("\"power\" is required")? as u32,
                )?,
                "flags" => {
                    let (mut on, mut off) = (0, 0);
                    for (key, flag) in [
                        ("no_physics", mallet_vmf::displacement::FLAG_NO_PHYSICS),
                        ("no_hull", mallet_vmf::displacement::FLAG_NO_HULL),
                        ("no_ray", mallet_vmf::displacement::FLAG_NO_RAY),
                    ] {
                        match args.get(key).and_then(Value::as_bool) {
                            Some(true) => on |= flag,
                            Some(false) => off |= flag,
                            None => {}
                        }
                    }
                    if on | off == 0 {
                        return Err("pass no_physics, no_hull or no_ray as true or false".to_owned());
                    }
                    editor.set_displacement_flags(&sides, on, off)?
                }
                "reset_shape" => editor.reset_displacement_shape(&sides)?,
                "reset_alpha" => editor.reset_displacement_alpha(&sides)?,
                "smooth" => editor.smooth_displacements(
                    &sides,
                    optional_number(args, "strength")?.unwrap_or(0.5),
                    optional_number(args, "passes")?.map_or(4, |passes| passes.max(1.0) as usize),
                )?,
                "blend" => editor.blend_displacements(&sides, &blend_rule_of(args)?)?,
                other => return Err(format!("unknown action \"{other}\"")),
            };
            let mut result = report(editor, false);
            result.content.insert(
                0,
                crate::mcp::Content::Text(format!("Changed {}.", crate::editor::displacement_count(count))),
            );
            Ok(result)
        }
        other => Err(format!("unknown displacement tool \"{other}\"")),
    }
}

/// The rule the edit_displacements tool's blend action paints with.
fn blend_rule_of(args: &Value) -> Result<mallet_vmf::displacement::BlendRule, String> {
    use mallet_vmf::displacement::{BlendMeasure, BlendRule, BlendTarget};
    let measure = match args.get("by").and_then(Value::as_str).unwrap_or("slope") {
        "slope" => BlendMeasure::Slope,
        "height" => BlendMeasure::Height,
        other => return Err(format!("by must be slope or height, not \"{other}\"")),
    };
    let target = match args.get("texture") {
        None => BlendTarget::Alpha { second: true },
        Some(Value::String(name)) => match name.as_str() {
            "first" => BlendTarget::Alpha { second: false },
            "second" => BlendTarget::Alpha { second: true },
            other => match other.parse::<usize>() {
                Ok(texture @ 1..=4) => BlendTarget::FourWay(texture - 1),
                _ => return Err(format!("texture must be first, second or 1 to 4, not \"{other}\"")),
            },
        },
        Some(value) => match value.as_u64() {
            Some(texture @ 1..=4) => BlendTarget::FourWay(texture as usize - 1),
            _ => return Err("texture must be first, second or 1 to 4".to_owned()),
        },
    };
    Ok(BlendRule {
        measure,
        from: optional_number(args, "from")?.ok_or("\"from\" is required")?,
        to: optional_number(args, "to")?.ok_or("\"to\" is required")?,
        target,
        strength: optional_number(args, "strength")?.unwrap_or(1.0),
    })
}

/// A displacement as the MCP tools report it, with every vertex when `vertices` is set.
fn displacement_json(solid: u32, patch: &Patch, vertices: bool, collapsed: Option<&Vec<usize>>) -> Value {
    let round = |value: f64| (value * 1000.0).round() / 1000.0 + 0.0;
    let point = |point: DVec3| json!([round(point.x), round(point.y), round(point.z)]);
    let surface = &patch.surface;
    let data = &patch.displacement;
    let (lowest, highest) = surface
        .alphas
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), alpha| {
            (low.min(*alpha), high.max(*alpha))
        });
    let mut json = json!({
        "side": patch.side,
        "solid": solid,
        "power": data.power,
        "size": surface.size,
        "start": point(data.start),
        "elevation": round(data.elevation),
        "flags": data.flags,
        "subdivided": data.subdivided,
        "corners": surface.corners.iter().map(|corner| point(*corner)).collect::<Vec<_>>(),
        "min": point(surface.bounds.min),
        "max": point(surface.bounds.max),
        "alpha": [round(lowest), round(highest)],
    });
    if let Some(collapsed) = collapsed {
        json["collapsed"] = json!(collapsed);
    }
    if vertices {
        let rows = |values: Vec<Value>| -> Vec<Value> { values.chunks(surface.size).map(|row| json!(row)).collect() };
        json["positions"] = json!(rows(
            surface.positions.iter().map(|position| point(*position)).collect()
        ));
        json["alphas"] = json!(rows(surface.alphas.iter().map(|alpha| json!(round(*alpha))).collect()));
        if let Some(weights) = &surface.weights {
            json["weights"] = json!(rows(weights.iter().map(|weights| json!(weights.map(round))).collect()));
        }
    }
    json
}

/// The lists of the VisGroups panel, for agents.
fn visgroups_json(editor: &Editor) -> Value {
    let state = |state: GroupState| match state {
        GroupState::Shown => "shown",
        GroupState::Partial => "partly hidden",
        GroupState::Hidden => "hidden",
    };
    let user: Vec<Value> = editor
        .visgroups
        .user
        .iter()
        .map(|row| {
            json!({
                "id": row.id,
                "name": row.name,
                "color": row.color,
                "depth": row.depth,
                "members": row.members,
                "state": state(row.state),
            })
        })
        .collect();
    let auto: Vec<Value> = editor
        .visgroups
        .auto
        .iter()
        .map(|row| {
            json!({
                "auto": row.group.key(),
                "name": row.group.label(),
                "parent": row.group.parent().map(AutoGroup::key),
                "members": row.members,
                "state": state(row.state),
            })
        })
        .collect();
    json!({ "user": user, "auto": auto, "quick_hidden": editor.visgroups.quick_hidden })
}

/// The automatic VisGroup the "auto" argument names, when it is given.
fn auto_group_arg(args: &Value) -> Result<Option<AutoGroup>, String> {
    let Some(key) = optional_string(args, "auto")? else {
        return Ok(None);
    };
    AutoGroup::from_key(key).map(Some).ok_or_else(|| {
        let keys: Vec<&str> = AutoGroup::ALL.iter().map(|group| group.key()).collect();
        format!("\"{key}\" is not an automatic group; use one of {}", keys.join(", "))
    })
}

/// The "color" argument as red, green and blue from 0 to 255, when it is given.
fn color_arg(args: &Value) -> Result<Option<[u8; 3]>, String> {
    let Some(color) = optional_numbers::<3>(args, "color")? else {
        return Ok(None);
    };
    if color.iter().any(|part| !(0.0..=255.0).contains(part)) {
        return Err("\"color\" must be three numbers from 0 to 255".to_owned());
    }
    Ok(Some(color.map(|part| part.round() as u8)))
}

/// The words of a filter: every plain word must be in a name, and no word that starts
/// with `!` may be. Names are compared in lower case with forward slashes.
struct Filter {
    wanted: Vec<String>,
    unwanted: Vec<String>,
}

impl Filter {
    fn parse(text: &str) -> Self {
        let mut filter = Self {
            wanted: Vec::new(),
            unwanted: Vec::new(),
        };
        for word in text.split_whitespace() {
            let word = word.replace('\\', "/").to_ascii_lowercase();
            match word.strip_prefix('!') {
                Some("") => {}
                Some(unwanted) => filter.unwanted.push(unwanted.to_owned()),
                None => filter.wanted.push(word),
            }
        }
        filter
    }

    fn matches(&self, name: &str) -> bool {
        let name = name.replace('\\', "/").to_ascii_lowercase();
        self.wanted.iter().all(|word| name.contains(word.as_str()))
            && !self.unwanted.iter().any(|word| name.contains(word.as_str()))
    }
}

/// The strings of an array argument, or `None` when it is not given.
fn string_list(args: &Value, key: &str) -> Result<Option<Vec<String>>, String> {
    let error = || format!("\"{key}\" must be an array of strings");
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned).ok_or_else(error))
            .collect::<Result<Vec<String>, String>>()
            .map(Some),
        Some(_) => Err(error()),
    }
}

/// A whole number argument of zero or more, or `None` when it is not given.
fn whole_number(args: &Value, key: &str) -> Result<Option<u64>, String> {
    let whole = |number: f64| (number >= 0.0 && number.fract() == 0.0).then_some(number as u64);
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .or_else(|| value.as_f64().and_then(whole))
            .map(Some)
            .ok_or_else(|| format!("\"{key}\" must be a whole number of 0 or more")),
    }
}

fn string_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("\"{key}\" must be a string"))
}

/// What the leak line shown says: what leaks, the hole and the brushes around it, as
/// `load_pointfile` reports it.
/// The portal file shown: its path, counts, whether the map changed since, and the
/// busiest areas.
fn portal_report(editor: &Editor) -> String {
    let Some(portals) = &editor.portal_file else {
        return "No portal file is loaded.".to_owned();
    };
    let areas: Vec<Value> = portals
        .file
        .busiest_areas(512.0, 8)
        .into_iter()
        .map(|(center, count)| json!({ "center": [center.x, center.y, center.z], "portals": count }))
        .collect();
    json!({
        "path": portals.path.display().to_string(),
        "portals": portals.file.portals.len(),
        "visleaves": portals.file.leaves,
        "map_changed_since": editor.portals_stale(),
        "busiest_areas": areas,
    })
    .to_string()
}

fn leak_report(editor: &Editor) -> String {
    let Some(leak) = &editor.pointfile else {
        return "No leak line is shown.".to_owned();
    };
    let mut lines = vec![format!("{}.", leak.summary()), format!("The line has {} points.", leak.points.len())];
    if let Some(hole) = &leak.hole {
        if !hole.around.is_empty() {
            let ids: Vec<String> = hole.around.iter().map(u32::to_string).collect();
            lines.push(format!("World brushes around the hole: {}.", ids.join(", ")));
        }
        lines.extend(hole.notes.iter().cloned());
    }
    if editor.leak_stale() {
        lines.push("The line may be out of date: the map changed after it was traced.".to_owned());
    }
    lines.join("\n")
}

/// The map's cordons as get_status and set_cordon report them.
fn cordons_status(editor: &Editor) -> Value {
    let set = editor.cordons();
    json!({
        "enabled": set.enabled,
        "in_effect": editor.cordoned(),
        "picked": editor.picked_cordon().map(|(index, _)| index),
        "list": set.list.iter().enumerate().map(|(index, cordon)| json!({
            "index": index,
            "name": cordon.name,
            "active": cordon.active,
            "min": cordon.bounds.min.to_array(),
            "max": cordon.bounds.max.to_array(),
        })).collect::<Vec<_>>(),
    })
}

/// Runs the set_cordon tool: adds, changes or removes one cordon and sets the switch
/// for all of them, as one undo step.
fn set_cordon(editor: &mut Editor, args: &Value) -> Result<(), String> {
    use mallet_vmf::cordon::{Change, Cordon};
    let index = match args.get("index") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .and_then(|index| usize::try_from(index).ok())
                .ok_or("\"index\" must be a whole number from 0")?,
        ),
    };
    let name = optional_string(args, "name")?.map(str::trim);
    let active = optional_flag(args, "active")?;
    let enabled = optional_flag(args, "enabled")?;
    let add = optional_flag(args, "add")?.unwrap_or(false);
    let remove = optional_flag(args, "remove")?.unwrap_or(false);
    let min = optional_numbers::<3>(args, "min")?;
    let max = optional_numbers::<3>(args, "max")?;
    if min.is_some() != max.is_some() {
        return Err("give both \"min\" and \"max\"".to_owned());
    }
    if name.is_some_and(str::is_empty) {
        return Err("\"name\" must not be empty".to_owned());
    }
    if add && (remove || index.is_some()) {
        return Err("\"add\" makes a new cordon: leave out \"index\" and \"remove\"".to_owned());
    }
    let changes_one = name.is_some() || active.is_some() || min.is_some();
    if remove && changes_one {
        return Err("\"remove\" takes only \"index\"".to_owned());
    }
    if !(add || remove || changes_one || enabled.is_some()) {
        return Err("give \"active\", \"enabled\", \"name\", \"min\" and \"max\", \"add\" or \"remove\"".to_owned());
    }
    let bounds = min.zip(max).map(|(min, max)| {
        let (a, b) = (DVec3::from_array(min), DVec3::from_array(max));
        Bounds {
            min: a.min(b),
            max: a.max(b),
        }
    });
    let set = editor.cordons();
    let picked = editor.picked_cordon();
    let target = match index {
        Some(index) if index >= set.list.len() => return Err(format!("the map has no cordon {index}")),
        Some(index) => Some(index),
        None => picked.as_ref().map(|(index, _)| *index),
    };
    let mut changes = Vec::new();
    let mut pick = None;
    if remove {
        let index = target.ok_or("the map has no cordon to remove")?;
        changes.push(Change::Remove(index));
        let was = picked.map_or(0, |(picked, _)| picked);
        pick = Some(if index < was { was - 1 } else { was });
    } else if add || ((changes_one || enabled == Some(true)) && target.is_none()) {
        let at = set.list.len();
        let mut cordon = Cordon::default();
        if at > 0 {
            cordon.name = format!("{} {}", mallet_vmf::cordon::DEFAULT_NAME, at + 1);
        }
        if let Some(name) = name {
            cordon.name = name.to_owned();
        }
        cordon.bounds = bounds.unwrap_or(cordon.bounds);
        cordon.active = active.unwrap_or(true);
        changes.push(Change::Add(cordon));
        pick = Some(at);
    } else if let (true, Some(index)) = (changes_one, target) {
        let mut cordon = set.list[index].clone();
        if let Some(name) = name {
            cordon.name = name.to_owned();
        }
        cordon.bounds = bounds.unwrap_or(cordon.bounds);
        cordon.active = active.unwrap_or(cordon.active);
        changes.push(Change::Set(index, cordon));
    }
    let first = set.list.is_empty() && !remove;
    match enabled {
        Some(enabled) => changes.push(Change::Enable(enabled)),
        None if active == Some(true) || first => changes.push(Change::Enable(true)),
        None => {}
    }
    editor.change_cordons(&changes)?;
    if let Some(pick) = pick {
        editor.cordon_picked = pick;
        editor.cordon_preview = None;
    }
    Ok(())
}

fn optional_string<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("\"{key}\" must be a string")),
    }
}

fn optional_flag(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(format!("\"{key}\" must be true or false")),
    }
}

fn optional_number(args: &Value, key: &str) -> Result<Option<f64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .map(Some)
            .ok_or_else(|| format!("\"{key}\" must be a number")),
    }
}

fn optional_numbers<const N: usize>(args: &Value, key: &str) -> Result<Option<[f64; N]>, String> {
    let error = || format!("\"{key}\" must be an array of {N} numbers");
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) if items.len() == N => {
            let mut numbers = [0.0; N];
            for (number, item) in numbers.iter_mut().zip(items) {
                *number = item.as_f64().ok_or_else(error)?;
            }
            Ok(Some(numbers))
        }
        Some(_) => Err(error()),
    }
}

fn required_vec3(args: &Value, key: &str) -> Result<DVec3, String> {
    optional_numbers::<3>(args, key)?
        .map(DVec3::from_array)
        .ok_or_else(|| format!("\"{key}\" is required"))
}

fn id_list(args: &Value, key: &str) -> Result<Vec<u32>, String> {
    let error = || format!("\"{key}\" must be an array of whole numbers");
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_u64().and_then(|id| u32::try_from(id).ok()).ok_or_else(error))
            .collect(),
        Some(_) => Err(error()),
    }
}

fn id_arg(args: &Value) -> Result<u32, String> {
    args.get("id")
        .and_then(Value::as_u64)
        .and_then(|id| u32::try_from(id).ok())
        .ok_or_else(|| "\"id\" must be a whole number".to_owned())
}

/// Up to ten models that failed to load, with the reason, sorted by path.
fn model_failures(editor: &Editor) -> Value {
    let mut failures: Vec<(&String, &String)> = editor.model_errors.iter().collect();
    failures.sort();
    failures
        .into_iter()
        .take(10)
        .map(|(path, error)| json!({ "model": path, "error": error }))
        .collect()
}

#[cfg(test)]
pub(crate) mod test_game {
    //! A small game folder for the tests that need a game's files: a `gameinfo.txt` that
    //! mounts the folder itself, and whatever files a test writes into it.

    use std::fs;
    use std::path::PathBuf;

    use serde_json::Value;

    use crate::editor::Editor;
    use crate::mcp::{Content, ToolResult};

    /// A game folder in the system's temporary folder, removed again when dropped.
    pub struct TestGame {
        pub dir: PathBuf,
    }

    impl TestGame {
        /// Makes an empty game named after the test that uses it.
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("mallet-tools-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let game = Self { dir };
            game.write(
                "gameinfo.txt",
                b"\"GameInfo\"\n{\n\tgame \"Test\"\n\tFileSystem\n\t{\n\t\tSearchPaths\n\t\t{\n\t\t\tgame \"|gameinfo_path|.\"\n\t\t}\n\t}\n}\n",
            );
            game
        }

        /// Writes a game file, such as `materials/test/wall.vmt`.
        pub fn write(&self, path: &str, bytes: &[u8]) {
            let file = self.dir.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        }

        /// Writes a material and, with `pixels`, a texture of that size under the same name.
        pub fn material(&self, name: &str, vmt: &str, pixels: Option<(u32, u32, [u8; 4])>) {
            self.write(&format!("materials/{name}.vmt"), vmt.as_bytes());
            if let Some((width, height, color)) = pixels {
                self.write(&format!("materials/{name}.vtf"), &vtf(width, height, color));
            }
        }

        /// Writes the start of a model's `.mdl`, which is all that tells which prop classes
        /// keep the model: whether it was compiled as a static prop, and the entry its prop
        /// data builds on when it has any. With `collision`, a `.phy` lies beside it.
        pub fn model(&self, name: &str, static_prop: bool, prop_data: Option<&str>, collision: bool) {
            let mut file = vec![0_u8; 320];
            file[0..4].copy_from_slice(b"IDST");
            file[152..156].copy_from_slice(&(u32::from(static_prop) * 0x10).to_le_bytes());
            if let Some(base) = prop_data {
                let key_values = format!("mdlkeyvalue\n{{\n\tprop_data\n\t{{\n\t\t\"base\" \"{base}\"\n\t}}\n}}\n\0");
                file[312..316].copy_from_slice(&320_i32.to_le_bytes());
                file[316..320].copy_from_slice(&(key_values.len() as i32).to_le_bytes());
                file.extend(key_values.as_bytes());
            }
            self.write(&format!("models/{name}.mdl"), &file);
            if collision {
                self.write(&format!("models/{name}.phy"), b"");
            }
        }

        /// An editor with a new map open and this game mounted.
        pub fn editor(&self) -> Editor {
            let mut editor = Editor::default();
            editor.new_map();
            editor.set_game_dir(&self.dir).unwrap();
            editor
        }
    }

    impl Drop for TestGame {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// A VTF file of one colour: version 7.1, RGBA8888, without smaller sizes.
    pub fn vtf(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        let mut file = vec![0_u8; 64];
        file[0..4].copy_from_slice(b"VTF\0");
        file[4..8].copy_from_slice(&7_u32.to_le_bytes());
        file[8..12].copy_from_slice(&1_u32.to_le_bytes());
        file[12..16].copy_from_slice(&64_u32.to_le_bytes());
        file[16..18].copy_from_slice(&(width as u16).to_le_bytes());
        file[18..20].copy_from_slice(&(height as u16).to_le_bytes());
        file[24..26].copy_from_slice(&1_u16.to_le_bytes());
        file[56] = 1;
        file[57..61].copy_from_slice(&(-1_i32).to_le_bytes());
        file.extend(color.iter().copied().cycle().take((width * height * 4) as usize));
        file
    }

    /// Runs a tool call the way the server does and gives its answer.
    pub fn call(shared: &std::sync::Mutex<Editor>, name: &str, args: &Value) -> ToolResult {
        super::call(shared, name, args).result
    }

    /// The JSON a tool answered with.
    pub fn json_of(result: &ToolResult) -> Value {
        let text = result
            .content
            .iter()
            .find_map(|content| match content {
                Content::Text(text) => Some(text.as_str()),
                Content::Png(_) => None,
            })
            .expect("the tool answered with text");
        assert!(!result.is_error, "the tool failed: {text}");
        serde_json::from_str(text).unwrap_or_else(|_| panic!("the tool answered with JSON, not: {text}"))
    }

    /// What a tool that failed said.
    pub fn error_of(result: &ToolResult) -> String {
        assert!(result.is_error, "the tool should have failed");
        match &result.content[0] {
            Content::Text(text) => text.clone(),
            Content::Png(_) => panic!("an error is text"),
        }
    }

    /// The width and height of the picture a tool answered with, if it sent one.
    pub fn picture_of(result: &ToolResult) -> Option<[u32; 2]> {
        result.content.iter().find_map(|content| match content {
            Content::Png(png) => {
                assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
                let number = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
                Some([number(16), number(20)])
            }
            Content::Text(_) => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use glam::DVec3;
    use serde_json::json;

    use super::test_game::{error_of, json_of};
    use super::*;
    use crate::editor::MoveOptions;
    use crate::scene::Owner;
    use mallet_vmf::visgroup;

    /// A file in the system's temporary folder, removed again when dropped.
    struct TempMap(PathBuf);

    impl TempMap {
        fn new(name: &str) -> Self {
            Self(std::env::temp_dir().join(format!("mallet-tools-{name}-{}.vmf", std::process::id())))
        }

        fn path(&self) -> String {
            self.0.display().to_string()
        }

        /// Writes the editor's map to the file without making it the editor's file.
        fn write(&self, editor: &mut Editor) {
            editor.document.as_ref().unwrap().export(&self.0).unwrap();
        }
    }

    impl Drop for TempMap {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn editor() -> Editor {
        let mut editor = Editor::default();
        editor.new_map();
        editor
    }

    fn block(editor: &mut Editor, x: f64) -> u32 {
        editor
            .create_block(DVec3::new(x, 0.0, 0.0), DVec3::new(x + 32.0, 32.0, 32.0))
            .unwrap()
    }

    #[test]
    fn selecting_objects_leaves_the_texture_tool() {
        let mut editor = editor();
        let solid = block(&mut editor, 0.0);
        run(&mut editor, "select_faces", &json!({ "solids": [solid] }));
        assert_eq!(json_of(&run(&mut editor, "get_status", &json!({})))["tool"], "texture");
        let selected = json_of(&run(&mut editor, "select", &json!({ "solids": [solid] })));
        assert_eq!(selected["solid_count"], 1, "the brush is selected, not its faces");
        assert_eq!(json_of(&run(&mut editor, "get_status", &json!({})))["tool"], "selection");
    }

    #[test]
    fn a_block_takes_materials_by_the_way_its_faces_face() {
        let mut editor = editor();
        let args = json!({
            "min": [0, 0, 0],
            "max": [64, 64, 16],
            "material": "tools/toolsnodraw",
            "side_materials": { "top": "concrete/floor", "sides": "brick/wall", "north": "glass/window" }
        });
        let solid = json_of(&run(&mut editor, "create_block", &args))["solid"].as_u64().unwrap() as u32;
        let faces = editor.brush_faces(&[solid]);
        let of = |way: DVec3| {
            let face = faces.iter().find(|face| face.normal().dot(way) > 0.9).unwrap();
            face.side.material.clone()
        };
        assert_eq!(of(DVec3::Z), "concrete/floor");
        assert_eq!(of(DVec3::NEG_Z), "tools/toolsnodraw");
        assert_eq!(of(DVec3::Y), "glass/window", "a way named on its own wins over sides");
        assert_eq!(of(DVec3::NEG_Y), "brick/wall");
        assert_eq!(of(DVec3::X), "brick/wall");
        assert_eq!(of(DVec3::NEG_X), "brick/wall");
        assert_eq!(editor.material, crate::editor::DEFAULT_MATERIAL, "the current material is left alone");
        assert!(editor.step_history(false).unwrap());
        assert_eq!(editor.scene.solid_count, 0, "the brush and its materials undo together");

        let wrong = json!({ "min": [0, 0, 0], "max": [8, 8, 8], "side_materials": { "upward": "a" } });
        assert!(error_of(&run(&mut editor, "create_block", &wrong)).contains("is not a way a face can face"));
        assert_eq!(editor.scene.solid_count, 0, "nothing is made when the arguments are wrong");
    }

    #[test]
    fn a_screenshot_can_be_made_smaller() {
        let mut editor = editor();
        block(&mut editor, 0.0);
        let size = |editor: &mut Editor, args: Value| {
            super::test_game::picture_of(&run(editor, "screenshot", &args)).expect("a screenshot is a picture")
        };
        let part = |side: u32, share: f32| (side as f32 * share).round() as u32;
        let [width, height] = size(&mut editor, json!({ "viewport": "top" }));
        let half = size(&mut editor, json!({ "viewport": "top", "scale": 0.5 }));
        assert_eq!(half, [part(width, 0.5), part(height, 0.5)]);
        let [all_width, _] = size(&mut editor, json!({}));
        let [small_width, _] = size(&mut editor, json!({ "scale": 0.25 }));
        assert_eq!(small_width, part(all_width, 0.25));
        assert!(small_width < width, "all four viewports at a quarter are smaller than one at full size");
        let wrong = run(&mut editor, "screenshot", &json!({ "scale": 3 }));
        assert!(error_of(&wrong).contains("from 0.1 to 1"));
    }

    #[test]
    fn a_map_is_read_again_from_its_file() {
        let file = TempMap::new("reload");
        let mut editor = editor();
        block(&mut editor, 0.0);
        file.write(&mut editor);
        let document = editor.document.as_mut().unwrap();
        document.path = Some(file.0.clone());
        document.dirty = false;

        let mut generator = self::editor();
        block(&mut generator, 0.0);
        block(&mut generator, 64.0);
        generator.create_entity("info_target", DVec3::ZERO, &[]).unwrap();
        file.write(&mut generator);

        editor.camera.position = DVec3::new(1.0, 2.0, 3.0);
        let status = json_of(&run(&mut editor, "reload_map", &json!({})));
        assert_eq!((status["solids"].as_u64(), status["entities"].as_u64()), (Some(2), Some(1)));
        assert_eq!(status["can_undo"], false, "the undo history starts over");
        assert_eq!(editor.camera.position, DVec3::new(1.0, 2.0, 3.0), "the camera stays");

        block(&mut editor, 128.0);
        let refused = run(&mut editor, "reload_map", &json!({}));
        assert!(error_of(&refused).contains("unsaved changes"));
        assert_eq!(editor.scene.solid_count, 3);
        let status = json_of(&run(&mut editor, "reload_map", &json!({ "discard": true })));
        assert_eq!(status["solids"], 2);

        editor.select([crate::scene::Owner::Solid(2)], crate::editor::SelectMode::Replace);
        let kept = editor.selection.clone();
        run(&mut editor, "reload_map", &json!({}));
        assert_eq!(editor.selection, kept, "what is selected and still there stays selected");
        std::fs::write(&file.0, "").unwrap();
        assert!(error_of(&run(&mut editor, "reload_map", &json!({}))).contains("holds no map"));
        assert_eq!(editor.scene.solid_count, 2, "an empty file does not replace the open map");

        let mut unsaved = self::editor();
        assert!(error_of(&run(&mut unsaved, "reload_map", &json!({}))).contains("never been saved"));
    }

    #[test]
    fn tools_say_when_the_file_is_newer_and_do_not_replace_it_unasked() {
        let file = TempMap::new("newer");
        let on_disk = |editor: &mut Editor| {
            let status = json_of(&run(editor, "get_status", &json!({})))["on_disk"].clone();
            let tabs = json_of(&run(editor, "list_tabs", &json!({})));
            assert_eq!(tabs["tabs"][0]["on_disk"], status);
            status
        };
        let mut editor = editor();
        block(&mut editor, 0.0);
        assert_eq!(on_disk(&mut editor), Value::Null, "a map that was never saved has no file");
        run(&mut editor, "save_map", &json!({ "path": file.path() }));
        assert_eq!(on_disk(&mut editor), "same");

        let mut generator = self::editor();
        block(&mut generator, 0.0);
        block(&mut generator, 64.0);
        file.write(&mut generator);
        let written = std::fs::read(&file.0).unwrap();
        block(&mut editor, 128.0);
        assert_eq!(on_disk(&mut editor), "newer");
        let refused = error_of(&run(&mut editor, "save_map", &json!({})));
        assert!(refused.contains("changed on disk") && refused.contains("overwrite: true"), "{refused}");
        assert_eq!(std::fs::read(&file.0).unwrap(), written, "the newer file is left alone");
        let same_path = run(&mut editor, "save_map", &json!({ "path": file.path() }));
        assert!(error_of(&same_path).contains("changed on disk"));

        run(&mut editor, "save_map", &json!({ "overwrite": true }));
        assert_ne!(std::fs::read(&file.0).unwrap(), written);
        assert_eq!(on_disk(&mut editor), "same");
        std::fs::remove_file(&file.0).unwrap();
        assert_eq!(on_disk(&mut editor), "missing");
        run(&mut editor, "save_map", &json!({}));
        assert_eq!(on_disk(&mut editor), "same", "a missing file is written again without a question");
    }

    #[test]
    fn another_map_is_inserted_with_its_visgroups() {
        let file = TempMap::new("insert");
        let mut piece = editor();
        block(&mut piece, 0.0);
        block(&mut piece, 64.0);
        piece.select_all();
        piece.selection_to_new_visgroup("Walls", MoveOptions::default()).unwrap();
        let hidden = block(&mut piece, 128.0);
        piece.select([Owner::Solid(hidden)], SelectMode::Replace);
        piece.selection_to_new_visgroup("Props", MoveOptions::default()).unwrap();
        piece.hide_selection().unwrap();
        piece.create_entity("info_target", DVec3::new(16.0, 16.0, 64.0), &[]).unwrap();
        file.write(&mut piece);

        let mut editor = editor();
        block(&mut editor, -512.0);
        let walls = editor.create_visgroup("walls", None).unwrap();
        editor.clear_selection();
        let steps = editor.document.as_ref().unwrap().history.undo_steps();

        let args = json!({ "path": file.path(), "offset": [0, 256, 0] });
        let inserted = json_of(&run(&mut editor, "insert_map", &args));
        assert_eq!(inserted["inserted"], 4);
        assert_eq!(inserted["solids"].as_array().unwrap().len(), 3, "the hidden brush comes in shown");
        assert_eq!(inserted["bounds"]["min"], json!([0, 256, 0]));
        assert_eq!((editor.scene.solid_count, editor.scene.entity_count), (4, 1));

        let vmf = &editor.document.as_ref().unwrap().vmf;
        let groups = visgroup::groups(vmf);
        let names: Vec<&str> = groups.iter().map(|group| group.name.as_str()).collect();
        assert_eq!(names, ["walls", "Props"], "a group of the same name is joined, another is added");
        let members = |id: u32| {
            visgroup::objects(vmf)
                .iter()
                .filter(|object| object.groups.contains(&id))
                .count()
        };
        assert_eq!(members(walls), 2);
        assert_eq!(members(groups[1].id), 1);
        assert!(visgroup::objects(vmf).iter().all(|object| !object.hidden));

        assert_eq!(editor.document.as_ref().unwrap().history.undo_steps(), steps + 1);
        assert!(editor.step_history(false).unwrap());
        assert_eq!((editor.scene.solid_count, editor.scene.entity_count), (1, 0));
        let groups = visgroup::groups(&editor.document.as_ref().unwrap().vmf);
        assert_eq!(groups.len(), 1, "undo takes the added group back too");

        let missing = run(&mut editor, "insert_map", &json!({ "path": "Z:/no/such/map.vmf" }));
        assert!(error_of(&missing).contains("Could not open"));
    }
}
