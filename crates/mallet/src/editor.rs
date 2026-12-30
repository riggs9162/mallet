//! Editor state shared by the window and the MCP server.
//!
//! The window locks it once per frame; the MCP thread locks it for each tool call. Tool
//! calls therefore never wait for a frame, and keep working while the window is covered
//! or minimized.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::{Color32, Pos2, Rect, Vec2};
use glam::{DVec2, DVec3};
use mallet_vmf::build::box_solid;
use mallet_vmf::edit::{Edit, Touched};
use mallet_vmf::geometry::Bounds;
use mallet_vmf::kv::clean_text;
use mallet_vmf::overlay::DECAL_CLASS;
use mallet_vmf::sides::{CopiedSides, OtherFaces};
use mallet_vmf::transform::TextureLock;
use mallet_vmf::{format_vec3, Entity, IdAllocator, SavedCamera, Solid, Vmf, NO_VIEW_TYPE};

use std::sync::Arc;

use mallet_content::{default_fgd, fgd_folders, GameData, GameFs, Materials};
use mallet_content::model::ModelDetails;

use crate::canvas::PixmapCanvas;
use crate::compile::{CompileQueue, Preset};
use crate::config::{Config, ParticleShow};
use mallet_vmf::particles::PARTICLE_CLASS;
use crate::content_watch::ContentWatch;
use crate::document::Document;
use crate::input::InputFrame;
use crate::instances::{InstanceLibrary, Placed};
use crate::leak::Leak;
use crate::lighting::{load_texture_lights, TextureLights};
use crate::model_loading::{self, LoadedModel, ModelCache, ModelLoads};
use crate::particle_preview::ParticlePreview;
use crate::particles::ParticleLibrary;
use crate::render3d::{CameraStyle, FaceGrid, LightingInput, ParticlePlayback, Renderer3D, ViewFilter};
use crate::scene::{
    decal_key, entity_model_key, split_variant_key, CameraPreview, DecalSizes, FaceHit, Landing, ModelWires,
    Overlay, Owner, Scene, Seen2D, Sight, WireMesh,
};
use crate::view2d::{Axis2D, View2D};
use crate::view3d::Camera3D;

mod agent;
mod autosave;
#[cfg(test)]
mod bench;
mod brush_entities;
mod cameras;
mod carve;
mod clipboard;
mod cordon;
mod disk;
mod displacements;
mod drop;
mod entity_ghost;
mod face_push;
mod gizmo_frame;
mod groups;
mod hollow;
mod hover;
mod layout;
mod leak;
mod portals;
mod merge;
mod particles;
mod primitives;
mod propper;
mod sculpt;
mod seat;
mod selection_history;
mod views;
mod visgroups;
pub(crate) mod walkable;

use self::clipboard::{entity_editor, set_group, solid_editor};
use self::groups::CopyGroups;
use self::selection_history::SelectionHistory;

pub use agent::HistoryMark;
pub use autosave::{AutosaveState, Rescued};
pub use brush_entities::DEFAULT_SOLID_ENTITY;
pub use disk::{AfterSave, SaveOver};
pub use face_push::{FacePush, PushRefusal};
pub use seat::Seat;
pub use displacements::{
    displacement_count, effect_label, AxisChoice, DisplacementMode, DisplacementTool, DEFAULT_ALPHA,
    DEFAULT_DISTANCE, DEFAULT_POWER, DEFAULT_RADIUS, MAX_SMOOTH_PASSES,
};
pub use hollow::DEFAULT_HOLLOW_WIDTH;
pub use layout::{Edge, LayoutPreset, SplitAxis, Splitter, ViewportLayout, SLOTS};
pub use merge::{MergeFailure, MergeMode};
pub use primitives::DEFAULT_FACES;
pub use propper::{AtlasFormat, PropperOptions, PropperOrigin, PropperSkin, PropperState, PropperSwap, PROPPER_VISGROUP};
pub use visgroups::{GroupState, MoveOptions, UserGroupRow, VisGroupList};
pub use sculpt::{SculptDirection, SculptSettings, SculptTool, DEFAULT_SCULPT_RADIUS};

pub use clipboard::{Clipboard, PasteAt, PasteCursor, PasteOptions, PastePlacing, MAX_COPIES};

/// What the window must refresh of its own after game files changed.
#[derive(Debug, Default)]
pub struct ContentRefresh {
    /// Keys of the materials read again, such as `brick/brickwall001a`, sorted.
    pub materials: Vec<String>,
    /// Paths of the models whose files changed, such as `models/props/crate.mdl`, sorted.
    pub models: Vec<String>,
    /// Whether materials were added or removed, so the list of materials changed.
    pub materials_listed: bool,
    /// Whether models were added or removed, so the list of models changed.
    pub models_listed: bool,
    /// Game paths of the changed files under `materials/skybox/`, such as
    /// `materials/skybox/sky_day01_01bk.vtf`.
    pub skies: Vec<String>,
}

/// Whether a changed game file is a script the sound preview reads: a soundscape script,
/// the game sound scripts or their manifests.
fn is_sound_script(path: &str) -> bool {
    path.strip_prefix("scripts/")
        .is_some_and(|name| name.ends_with(".txt") && name.contains("sound"))
}

/// Added to the message of a newly set game folder when the game it builds on was not
/// found, so only the mod's own content shows. Names that game as Steam lists it where
/// Mallet knows it, and by its Steam number otherwise.
fn base_game_missing(game_dir: &Path) -> String {
    let app = mallet_content::steam::base_app(game_dir);
    let base = match app.as_deref() {
        Some("215") => "Source SDK Base 2006".to_owned(),
        Some("218") => "Source SDK Base 2007".to_owned(),
        Some("220") => "Half-Life 2".to_owned(),
        Some("240") => "Counter-Strike: Source".to_owned(),
        Some("420") => "Half-Life 2: Episode Two".to_owned(),
        Some("440") => "Team Fortress 2".to_owned(),
        Some("630") => "Alien Swarm".to_owned(),
        Some("4000") => "Garry's Mod".to_owned(),
        Some("243730") => "Source SDK Base 2013 Singleplayer".to_owned(),
        Some("243750") => "Source SDK Base 2013 Multiplayer".to_owned(),
        Some(app) => format!("the game with the Steam number {app}"),
        None => "the game it is based on".to_owned(),
    };
    format!(
        ". Many textures and models will be missing, because it also needs {base}, which was not found. Install that \
         in Steam, or if it is installed, set the Steam folder in Edit > Mallet Options > Game"
    )
}

/// The extensions of the files a model is made of, longest first, so `.dx90.vtx` is
/// taken off whole.
const MODEL_FILE_EXTENSIONS: [&str; 8] = [".dx90.vtx", ".dx80.vtx", ".sw.vtx", ".vtx", ".mdl", ".vvd", ".phy", ".ani"];

/// The models whose files are among `files`, as `models/props/crate.mdl`, sorted.
fn changed_models(files: &HashSet<String>) -> Vec<String> {
    let mut models: Vec<String> = files
        .iter()
        .filter(|path| path.starts_with("models/"))
        .filter_map(|path| {
            let stem = MODEL_FILE_EXTENSIONS
                .iter()
                .find_map(|extension| path.strip_suffix(extension))?;
            Some(format!("{stem}.mdl"))
        })
        .collect();
    models.sort();
    models.dedup();
    models
}

/// Material given to new brushes until a texture browser exists.
pub const DEFAULT_MATERIAL: &str = "DEV/DEV_MEASUREGENERIC01B";
/// Depth range used for the first block before any block has been created.
const DEFAULT_BLOCK: Bounds = Bounds {
    min: DVec3::ZERO,
    max: DVec3::splat(64.0),
};

/// The active editing tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    /// Hammer's Selection tool (Shift+S).
    Select,
    /// Hammer's Camera tool (Shift+C): drag in a 3D view to look around or move the
    /// camera, and in a 2D view place, add, move and aim the map's cameras.
    Camera,
    /// Hammer's Magnify tool (Shift+G): click a 2D view to zoom in, or right-click to zoom
    /// out.
    Magnify,
    /// Hammer's Block tool (Shift+B).
    Block,
    /// Hammer's Entity tool (Shift+E).
    Entity,
    /// Hammer's Texture Application tool (Shift+A): pick faces and change their material
    /// and alignment.
    Texture,
    /// Hammer's Clipping tool (Shift+X): cut brushes along a plane.
    Clip,
    /// Hammer's Vertex tool (Shift+V): drag the corners and edges of the selected brushes.
    Vertex,
    /// Hammer's Overlay tool (Shift+O): place overlays on brush faces and drag their
    /// corners.
    Overlay,
    /// Hammer's Decal tool (Shift+D): place decals on brush faces.
    Decal,
    /// Hammer's Edit Cordon Bounds, on Shift+K in Mallet: draw, move and resize the picked
    /// one of the map's cordons in the 2D views.
    Cordon,
}

/// The instance entities of `vmf` inside one of the `cordon` boxes, by id: the ones whose
/// contents the views show while cordons are switched on.
fn instances_within(vmf: &Vmf, cordon: &[Bounds]) -> HashSet<u32> {
    vmf.entities()
        .filter(|entity| mallet_vmf::instance::is_instance(entity))
        .filter(|entity| mallet_vmf::cordon::entity_reaches(entity, cordon))
        .filter_map(Entity::id)
        .collect()
}

/// Point entity classes offered by the entity tool's class list. Any other class name
/// can be typed in.
pub const ENTITY_CLASSES: &[&str] = &[
    "info_player_start",
    "info_player_combine",
    "info_player_rebel",
    "info_target",
    "info_node",
    "info_teleport_destination",
    "light",
    "light_spot",
    "light_environment",
    "env_sprite",
    "env_soundscape",
    "ambient_generic",
    "prop_static",
    "prop_dynamic",
    "prop_physics",
    "point_spotlight",
    "path_track",
    "logic_auto",
    "logic_relay",
    "npc_citizen",
    "npc_combine_s",
    "npc_metropolice",
];

/// A selection press in world space. Moving the pointer or navigating a view after
/// clicking must not redirect Page Up and Page Down.
#[derive(Clone, Copy)]
pub enum SelectionClick {
    View(Axis2D, DVec2, f64),
    Ray(usize, DVec3, DVec3),
}

/// How a selection change combines with what is already selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectMode {
    Replace,
    Add,
    Remove,
    Toggle,
}

/// What a click on the map picks, Hammer's selection modes in the side panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickMode {
    /// Clicking part of a group or an entity selects the whole group or entity.
    #[default]
    Groups,
    /// Clicking selects one object: a brush, or a whole entity, even inside a group.
    Objects,
    /// Clicking selects one brush, even one that belongs to a brush entity.
    Solids,
}

impl PickMode {
    pub const ALL: [PickMode; 3] = [PickMode::Groups, PickMode::Objects, PickMode::Solids];

    pub fn label(self) -> &'static str {
        match self {
            PickMode::Groups => "Groups",
            PickMode::Objects => "Objects",
            PickMode::Solids => "Solids",
        }
    }

    /// What a click picks in this mode, for the side panel's tooltip.
    pub fn hint(self) -> &'static str {
        match self {
            PickMode::Groups => "Clicking part of a group or entity selects the whole group or entity",
            PickMode::Objects => "Clicking selects one object, even inside a group",
            PickMode::Solids => "Clicking selects one brush, even inside a brush entity",
        }
    }
}

pub const MIN_GRID: f64 = 1.0;
pub const MAX_GRID: f64 = 512.0;
const DEFAULT_GRID: f64 = 64.0;
/// What drags snap to while Snap to Grid is off or Alt is held: fine enough to move
/// freely, yet coarse enough that coordinates stay short in the saved map.
const FREE_STEP: f64 = 1.0 / 64.0;
/// How long a screenshot holds the editor while it draws frame after frame to let textures
/// load, small shadow maps draw and luxels bake, before it shows what there is so far and
/// lets the window go on.
const SCREENSHOT_HOLD: Duration = Duration::from_millis(500);
/// Up to this many owners are looked for in the scene one by one when the selection
/// changes; more are checked against a list of everything in it, read once.
const FEW_OWNERS: usize = 4;
/// Up to this many models are waited for as long as [`FEW_MODELS_HOLD`], as an edit that
/// places a prop goes on to use its size.
const FEW_MODELS: usize = 8;
/// How long the editor waits for a few models before it goes on without them.
const FEW_MODELS_HOLD: Duration = Duration::from_secs(1);
/// How long the editor waits for a map's models before it goes on without them: enough for
/// a map whose files Windows still has in memory to open with every model in place.
const MODELS_HOLD: Duration = Duration::from_millis(300);
/// The shortest time between putting models that arrived into the scene, each of which
/// the views have to draw anew.
const MODELS_SHOW_INTERVAL: Duration = Duration::from_millis(200);
/// The longest time between them, however long the views take to draw.
const MAX_MODELS_SHOW_INTERVAL: Duration = Duration::from_secs(2);
/// How many times as long as drawing the models that arrived took the next ones wait.
const MODELS_COST_FACTOR: u32 = 8;
/// Pixels between neighbouring viewports.
pub const VIEWPORT_GAP: f32 = 4.0;
/// Smallest a viewport gets when the lines between the viewports are dragged, in points.
pub const MIN_VIEWPORT_SIZE: f32 = 80.0;
/// Viewport area assumed until the window has laid itself out.
const DEFAULT_AREA: Vec2 = Vec2::new(1600.0, 950.0);
const GAP_COLOR: Color32 = Color32::from_gray(30);

/// What one of the four viewport slots shows. Click a viewport's label to change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    /// Textures at full brightness, as Hammer's 3D Textured.
    Textured,
    /// Textures darkened by which way each face points, as Hammer's 3D Shaded Textured.
    Shaded,
    Wireframe,
    /// The textured camera lit by the map's lights, as Hammer++'s 3D Lighting Preview.
    Lighting,
    Top,
    Front,
    Side,
}

impl ViewMode {
    pub const ALL: [ViewMode; 7] = [
        Self::Textured,
        Self::Shaded,
        Self::Wireframe,
        Self::Lighting,
        Self::Top,
        Self::Front,
        Self::Side,
    ];

    /// The label in the viewport's corner, as Hammer prints it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Textured => "camera (textured)",
            Self::Shaded => "camera (shaded textured)",
            Self::Wireframe => "camera (wireframe)",
            Self::Lighting => "camera (lighting preview)",
            Self::Top => "top (x/y)",
            Self::Front => "front (y/z)",
            Self::Side => "side (x/z)",
        }
    }

    /// The entry in the viewport type menu.
    pub fn menu_label(self) -> &'static str {
        match self {
            Self::Textured => "3D Textured",
            Self::Shaded => "3D Shaded Textured",
            Self::Wireframe => "3D Wireframe",
            Self::Lighting => "3D Lighting Preview",
            Self::Top => "2D Top (x/y)",
            Self::Front => "2D Front (y/z)",
            Self::Side => "2D Side (x/z)",
        }
    }

    /// Which of the editor's three 2D views this shows, if it is a 2D mode.
    pub fn view_index(self) -> Option<usize> {
        match self {
            Self::Top => Some(0),
            Self::Front => Some(1),
            Self::Side => Some(2),
            Self::Textured | Self::Shaded | Self::Wireframe | Self::Lighting => None,
        }
    }

    /// How the camera draws, if this is a 3D mode.
    pub fn camera_style(self) -> Option<CameraStyle> {
        match self {
            Self::Textured => Some(CameraStyle::Textured),
            Self::Shaded => Some(CameraStyle::Shaded),
            Self::Wireframe => Some(CameraStyle::Wireframe),
            Self::Lighting => Some(CameraStyle::Lit),
            Self::Top | Self::Front | Self::Side => None,
        }
    }

    /// The name MCP tools use for this mode.
    pub fn key(self) -> &'static str {
        match self {
            Self::Textured => "textured",
            Self::Shaded => "shaded",
            Self::Wireframe => "wireframe",
            Self::Lighting => "lighting",
            Self::Top => "top",
            Self::Front => "front",
            Self::Side => "side",
        }
    }

    /// The name a map file keeps for a 3D mode, and [`NO_VIEW_TYPE`] for a 2D mode, which
    /// a map does not keep.
    fn saved_name(self) -> &'static str {
        match self.camera_style() {
            Some(_) => self.key(),
            None => NO_VIEW_TYPE,
        }
    }

    /// The 3D mode a map file keeps under this name.
    fn from_saved_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|mode| mode.camera_style().is_some() && mode.key().eq_ignore_ascii_case(name))
    }

    /// The modes a map file's 3D view types stand for, one for each viewport slot: its
    /// own where the map names a 3D type, and otherwise the first one the map names, so
    /// a map saved from another layout still shows its type. `None` when it names none.
    fn from_saved_names(names: &[&str]) -> Option<[Self; SLOTS]> {
        let first = names.iter().find_map(|name| Self::from_saved_name(name))?;
        let mut modes = [first; SLOTS];
        for (mode, name) in modes.iter_mut().zip(names) {
            *mode = Self::from_saved_name(name).unwrap_or(first);
        }
        Some(modes)
    }
}

/// The view types `shown` with the 3D types of `kept` in the slots that show the camera.
/// A slot that shows a 2D view keeps it.
fn with_camera_modes(shown: [ViewMode; SLOTS], kept: [ViewMode; SLOTS]) -> [ViewMode; SLOTS] {
    std::array::from_fn(|slot| match (shown[slot].camera_style(), kept[slot].camera_style()) {
        (Some(_), Some(_)) => kept[slot],
        _ => shown[slot],
    })
}

/// Part of the viewport area a screenshot covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShotTarget {
    All,
    Camera,
    Top,
    Front,
    Side,
}

/// Progress of a whole-window screenshot, which only the UI thread can take.
#[derive(Debug, Default)]
pub enum WindowShot {
    #[default]
    Idle,
    /// Asked for; the window sends the request on its next frame.
    Requested,
    /// Sent; waiting for the image.
    Waiting,
    /// The PNG, or why there is none.
    Done(Result<Vec<u8>, String>),
}

/// How long the parts of recent frames took, for finding slowdowns.
#[derive(Clone, Debug, Default)]
pub struct FrameTimings {
    /// Time in the app's update for the latest frame.
    pub update_ms: f32,
    /// Time drawing the camera viewport in the latest frame.
    pub camera_ms: f32,
    /// Time drawing the three 2D viewports in the latest frame.
    pub views_2d_ms: f32,
    /// CPU time of the whole previous frame, including egui's tessellation and painting.
    pub previous_frame_cpu_ms: f32,
    /// Time between recent back-to-back frames: shortest, average and longest.
    pub interval_min_ms: f32,
    pub interval_average_ms: f32,
    pub interval_max_ms: f32,
    /// The latest frame intervals, oldest first, for spotting uneven frame pacing.
    pub recent_intervals_ms: Vec<f32>,
}

/// One map's state while its tab is in the background. The active tab's state lives in
/// [`Editor`] itself, so everything else only ever deals with one map.
pub struct MapState {
    document: Option<Document>,
    scene: Scene,
    views: [View2D; 3],
    camera: Camera3D,
    selection: BTreeSet<Owner>,
    overlay: Overlay,
    last_block: Bounds,
    refit_on_layout: bool,
    pointfile: Option<Leak>,
    portal_file: Option<portals::LoadedPortals>,
    face_selection: BTreeSet<u32>,
    visgroups: VisGroupList,
    selection_history: SelectionHistory,
    /// Whether the document was replaced in the background, so the scene has to be built
    /// again before the tab shows.
    stale: bool,
    /// Whether the map shows the grid on brush faces in the 3D views, which each map
    /// saves for itself.
    show_grid_3d: bool,
}

/// A brush face under a ray from a 3D view, as [`Editor::face_under`] finds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceUnder {
    /// Where the ray meets the face.
    pub point: DVec3,
    /// The surface's outward normal there: a displacement's where it is sculpted.
    pub normal: DVec3,
    /// The flat face's own outward normal.
    pub flat: DVec3,
}

/// What a tab shows in the tab strip.
pub struct TabInfo {
    /// The tab's lasting id, which stays its own while tabs before it open or close.
    pub id: u64,
    pub title: String,
    /// Full path, or `untitled`.
    pub path: String,
    /// Whether the map has unsaved changes.
    pub dirty: bool,
    /// The autosaved copy that holds the map's unsaved changes, if one has been made.
    pub backup: Option<PathBuf>,
    /// Whether another program wrote a newer version of the map's file while the map has
    /// unsaved changes.
    pub newer_on_disk: bool,
}

fn default_views() -> [View2D; 3] {
    [
        View2D::new(Axis2D::Top),
        View2D::new(Axis2D::Front),
        View2D::new(Axis2D::Side),
    ]
}

/// Everything about the open map and how it is being viewed.
pub struct Editor {
    pub document: Option<Document>,
    pub scene: Scene,
    /// Top, front and side views, in that order. Every slot showing one of these shares
    /// its pan and zoom.
    pub views: [View2D; 3],
    /// Which viewport slots are shown, where they lie in the viewport area and what each
    /// of the four shows. It starts as Hammer's layout: the camera top-left, then the top,
    /// front and side views top-right, bottom-left and bottom-right.
    pub layout: ViewportLayout,
    /// Set when the layout kept in the settings was changed from outside the window, as
    /// the `set_settings` tool does, so the window takes it over at its next frame.
    pub adopt_saved_layout: bool,
    /// The slot filling the whole viewport area, when one is maximized (Shift+Z).
    pub maximized: Option<usize>,
    /// The viewport slot the mouse was over last, which the view keys act on.
    pub active_slot: usize,
    /// Whether Object Properties shows the map's worldspawn, as Map > Map Properties
    /// opens it, rather than the selection.
    pub properties_world: bool,
    pub camera: Camera3D,
    pub grid: f64,
    /// Whether drags and new points snap to the grid, as Hammer's Map > Snap to Grid.
    pub snap_to_grid: bool,
    /// Whether the 2D views draw the grid, as Hammer's Map > Show Grid.
    pub show_grid: bool,
    /// Whether the 3D views draw the grid on brush faces, as Hammer's Map > Show 3D Grid.
    /// Each map keeps its own choice, in its tab and in its file.
    pub show_grid_3d: bool,
    /// Whether Alt is held, which lets a drag move freely of the grid, as in Hammer.
    pub snap_suspended: bool,
    /// Latest status line, shown at the bottom of the window.
    pub message: String,
    pub tool: Tool,
    /// The class the entity tool creates.
    pub entity_class: String,
    /// The shape the Block tool creates, from the Objects box of the side panel.
    pub block_shape: mallet_vmf::primitive::Shape,
    /// How many sides round shapes get, from the Faces box beside it.
    pub block_faces: u32,
    /// Selected world brushes and entities.
    pub selection: BTreeSet<Owner>,
    /// The lists of the VisGroups panel, kept up to date with the map.
    pub visgroups: VisGroupList,
    /// What a click picks: whole groups, single objects or single solids.
    pub pick_mode: PickMode,
    /// The geometry generation prevents reusing a click after an edit or in another map.
    selection_click: Option<(u64, SelectionClick)>,
    /// Tool previews drawn over the map.
    pub overlay: Overlay,
    /// The box a Cordon tool drag is making, until the drag ends and it becomes the box
    /// of the picked cordon.
    pub cordon_preview: Option<Bounds>,
    /// Which of the map's cordons the Cordon tool edits, by its place in the list. Undo
    /// and other maps can leave it past the end, so it is read through
    /// [`Editor::picked_cordon`].
    pub cordon_picked: usize,
    /// Material applied to new brushes.
    pub material: String,
    /// How props carve the brushes around them, as the selection menu's Carve with Props
    /// sets it and Carve uses it.
    pub prop_carve: crate::prop_brushes::PropCarveOptions,
    /// Synthetic input waiting to be fed to the window, one entry per frame.
    pub input_queue: VecDeque<InputFrame>,
    /// Frames the window has finished, used to wait for synthetic input to take effect.
    pub frames_drawn: u64,
    /// Where the time of recent frames went.
    pub timings: FrameTimings,
    /// The graphics adapter and backend the window draws with.
    pub gpu_info: String,
    /// Textures from the configured game, when one is set.
    pub materials: Option<Materials>,
    /// The particle systems of the game and the open map.
    pub particles: ParticleLibrary,
    /// How the 3D views play them.
    pub particle_playback: ParticlePlayback,
    /// What the particle preview tool draws with, made when it is first used.
    pub particle_preview: Option<ParticlePreview>,
    /// Watches the game files read so far, so edited materials show without a restart.
    content_watch: Option<ContentWatch>,
    /// Prop models loaded so far, shared by every tab.
    pub models: ModelCache,
    /// The threads that load the models still on their way.
    model_loads: ModelLoads,
    /// When models that arrived may next be put into the scene.
    models_shown_next: Instant,
    /// The maps instances place, read so far and shared by every tab.
    pub instances: InstanceLibrary,
    /// The prop model wireframes the 2D views show while they are turned on.
    pub model_wires: ModelWires,
    /// The camera slot the 2D views take what they show from while they show only what
    /// the 3D camera sees, and the stamp of what it had seen when they last asked.
    seen_2d_asked: Option<(usize, u64)>,
    /// The size of the picture each decal texture seen so far projects, shared by every
    /// tab.
    pub decal_sizes: DecalSizes,
    /// Entity classes from the game's FGD files, when they could be read.
    pub game_data: Option<Arc<GameData>>,
    /// Why the chosen FGD files could not be read the last time they were tried, shown in
    /// Options until a read works.
    pub fgd_error: Option<String>,
    /// The installs the mounted game's compile tools and FGD files can come from, its own
    /// first. A game that ships neither, such as one built on Alien Swarm, borrows them
    /// from the install of its engine's tools.
    pub tool_roots: Vec<PathBuf>,
    /// The mounted game's own FGD, read when no other is chosen.
    game_fgd: Option<PathBuf>,
    /// A screenshot of the whole window asked for by the MCP `screenshot` tool.
    pub window_shot: WindowShot,
    /// Whether the Object Properties window is showing.
    pub properties_open: bool,
    /// A tab the `show_properties` tool asked the window to switch to: keyvalues,
    /// outputs, inputs or flags.
    pub properties_tab: Option<String>,
    /// Why each model in [`Self::models`] that is `None` could not be loaded.
    pub model_errors: HashMap<String, String>,
    /// What each model in [`Self::models`] that loaded has, such as its skins and
    /// sequences, by the same key, for the Model tab of Object Properties.
    pub model_details: HashMap<String, Arc<ModelDetails>>,
    /// Settings kept between runs, edited in Mallet Options.
    pub config: Config,
    /// Compile presets, edited in the compile window.
    pub compile_presets: Vec<Preset>,
    /// The running compile, the ones waiting for their turn and the ones that ended.
    pub compiles: CompileQueue,
    /// Propper's built files and its run of the model compiler.
    pub propper: PropperState,
    /// Whether the compile window is showing.
    pub compile_open: bool,
    /// A tab the `show_compile` tool asked the compile window to switch to.
    pub compile_tab: Option<String>,
    /// Whether the Mallet Options window is showing, and a section an MCP tool asked for.
    pub options_open: bool,
    pub options_section: Option<String>,
    /// Words for Mallet Options to search for when it next draws, set by the MCP tool.
    pub options_search: Option<String>,
    /// Whether Help > About Mallet is showing.
    pub about_open: bool,
    /// Whether the Transform dialog is showing.
    pub transform_open: bool,
    /// Objects copied with Cut or Copy. It belongs to no tab, so it pastes into any map.
    pub clipboard: Clipboard,
    /// Text to put on the system clipboard, which only the window can do.
    pub system_clipboard: Option<String>,
    /// Where the mouse is over a viewport, which is where Paste puts objects.
    pub paste_cursor: Option<PasteCursor>,
    /// Whether the Paste Special dialog is showing, and where it pastes unless told to
    /// start at the original.
    pub paste_special_open: bool,
    pub paste_special_at: PasteAt,
    /// A paste made over a 3D view that is still following the mouse.
    pub paste_placing: Option<PastePlacing>,
    /// The 2D view (0 top, 1 front, 2 side) the mouse was over last, which Flip and Align
    /// work in.
    pub active_view: usize,
    /// The leak line VBSP traced, shown in the views, with where it leaks.
    pub pointfile: Option<Leak>,
    /// The portals VBSP cut the map's open space into, shown in the views.
    pub portal_file: Option<portals::LoadedPortals>,
    /// Brush faces the texture tool has selected, by side id.
    pub face_selection: BTreeSet<u32>,
    /// The selections Undo and Redo step through, beside the map's edit history.
    selection_history: SelectionHistory,
    /// The side list keyvalue that clicks in the 3D view pick faces for, if any.
    pub(crate) face_pick: Option<crate::face_pick::FacePick>,
    /// The sound position key that the next click in the 3D view places, when its
    /// button in Object Properties is on.
    pub(crate) position_pick: Option<crate::position_pick::PositionPick>,
    /// The clipping tool's points and settings.
    pub clipper: crate::clipper::Clipper,
    /// What a texture tool click does.
    pub texture_mode: crate::faces::TextureMode,
    /// The material and alignment last picked up from a face.
    pub lifted: Option<mallet_vmf::Side>,
    /// Materials applied lately, newest first, for the texture browser.
    pub recent_materials: Vec<String>,
    /// Every material of the game, listed once per game for MCP tools.
    material_list: Option<(PathBuf, Arc<Vec<String>>)>,
    /// Whether the texture browser is showing, and a filter an MCP tool asked for.
    pub texture_browser_open: bool,
    pub texture_browser_filter: Option<String>,
    /// Whether the model browser is showing, and a filter an MCP tool asked for.
    pub model_browser_open: bool,
    pub model_browser_filter: Option<String>,
    /// Whether the soundscape browser is showing, and a filter an MCP tool asked for.
    pub soundscape_browser_open: bool,
    pub soundscape_browser_filter: Option<String>,
    /// Whether the sound browser is showing, and a search an agent asked it to open with.
    pub sound_browser_open: bool,
    pub sound_browser_filter: Option<String>,
    /// How often another game was chosen. The browsers drop their search text and
    /// folder when it changes, as those were picked among the last game's content.
    pub game_changes: u32,
    pub sky_browser_open: bool,
    pub sky_browser_filter: Option<String>,
    /// Whether the instance browser is showing, and a filter an MCP tool asked for.
    pub instance_browser_open: bool,
    pub instance_browser_filter: Option<String>,
    /// The map the entity tool gives new `func_instance` entities as their `file`; empty
    /// to leave it blank.
    pub new_instance: String,
    /// The soundscape the entity tool gives new soundscape entities; empty to keep the
    /// class's own default.
    pub new_soundscape: String,
    /// The sound the entity tool gives new `ambient_generic` entities as their `message`:
    /// a file under `sound/` or a game sound's name; empty to leave it blank.
    pub new_sound: String,
    /// Whether the particle browser is open.
    pub particle_browser_open: bool,
    /// A search the particle browser takes over when it next draws.
    pub particle_browser_filter: Option<String>,
    /// The effect the entity tool gives new `info_particle_system` entities.
    pub new_particle: String,
    /// The model the entity tool gives new entities of a class that takes one, such as
    /// `models/props_c17/oildrum001.mdl`; empty to keep the class's own default.
    pub prop_model: String,
    /// Every model of the game, listed once per game for MCP tools.
    model_list: Option<(PathBuf, Arc<Vec<String>>)>,
    /// The GPU renderer for the textured camera view, created once the window has a GPU.
    pub gpu: Option<Renderer3D>,
    /// The texture lights of the game's `lights.rad` and the map's own `.rad` file, for
    /// the lighting preview.
    pub texture_lights: Arc<TextureLights>,
    /// The sound preview: the soundscape and ambient sounds heard at the 3D camera.
    pub sound: crate::sound::SoundPreview,
    /// When maps were last autosaved and which copies hold unsaved changes.
    pub autosave: AutosaveState,
    /// A save the window asks about, as it would replace a version of the map's file that
    /// another program wrote.
    pub save_over: Option<SaveOver>,
    /// The vertex tool's brushes and selected vertices.
    pub vertex: crate::vertex_tool::VertexState,
    /// The Displacement tab's tool and paint brush settings.
    pub displacement: DisplacementTool,
    /// Where the vertices are that Displacement Edge Collapse shows, and the geometry
    /// generation they were worked out for.
    collapsed_points: Option<(u64, Arc<Vec<DVec3>>)>,
    /// The open map's logic, and what it was worked out for.
    pub(crate) logic_cache: crate::logic::LogicCache,
    /// Where the triangles are that the Walkable Displacement Triangles view tints, and the
    /// geometry generation they were worked out for.
    walkable_triangles: Option<(u64, Arc<Vec<walkable::SlopeTriangle>>)>,
    /// The last block created; new blocks reuse its depth.
    last_block: Bounds,
    /// The part of the window the viewports share, from the latest window layout.
    viewport_area: Rect,
    /// Where each shown viewport slot lies in that area. A closed slot has no place, and
    /// neither have the others while one is maximized.
    viewport_rects: [Option<Rect>; SLOTS],
    /// Physical pixels per layout point in the window.
    pixels_per_point: f32,
    refit_on_layout: bool,
    /// One entry per open map tab: `None` for the active tab, whose state is held in the
    /// fields above, and the parked state of every other tab.
    tabs: Vec<Option<MapState>>,
    /// A lasting id for each tab in [`Self::tabs`], so a tab can be found again after
    /// tabs before it open or close.
    tab_ids: Vec<u64>,
    next_tab_id: u64,
    active_tab: usize,
    /// What each viewport slot showed in every tab the window has left, by the tab's id.
    /// Only the 3D types in it are used: see [`Self::show_tab_camera_modes`].
    tab_modes: HashMap<u64, [ViewMode; SLOTS]>,
    /// The tab the 3D view types in [`Self::layout`] belong to, by its id.
    modes_tab: u64,
    /// The tab, camera, selection and tools of an MCP agent working in its own view.
    agent: agent::AgentSession,
    other_agents: Vec<agent::AgentSession>,
    /// The shared tab whose guest overlay replaces the local MCP marker.
    pub(crate) agent_overlay_tab: Option<u64>,
    /// The tab the window shows, while a tool call runs in the agent's view.
    window_tab: Option<usize>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            document: None,
            scene: Scene::default(),
            views: default_views(),
            layout: ViewportLayout::default(),
            adopt_saved_layout: false,
            maximized: None,
            active_slot: 0,
            properties_world: false,
            camera: Camera3D::new(),
            grid: DEFAULT_GRID,
            snap_to_grid: true,
            show_grid: true,
            show_grid_3d: false,
            snap_suspended: false,
            message: "Open a map with File > Open or drop a .vmf or .mallet onto the window.".to_owned(),
            tool: Tool::Select,
            cordon_preview: None,
            cordon_picked: 0,
            entity_class: ENTITY_CLASSES[0].to_owned(),
            block_shape: mallet_vmf::primitive::Shape::Block,
            block_faces: DEFAULT_FACES,
            selection: BTreeSet::new(),
            visgroups: VisGroupList::default(),
            pick_mode: PickMode::default(),
            selection_click: None,
            overlay: Overlay::default(),
            material: DEFAULT_MATERIAL.to_owned(),
            prop_carve: crate::prop_brushes::PropCarveOptions::default(),
            input_queue: VecDeque::new(),
            frames_drawn: 0,
            timings: FrameTimings::default(),
            gpu_info: String::new(),
            materials: None,
            particles: ParticleLibrary::default(),
            particle_playback: ParticlePlayback::default(),
            particle_preview: None,
            content_watch: None,
            models: ModelCache::default(),
            model_loads: ModelLoads::default(),
            models_shown_next: Instant::now(),
            instances: InstanceLibrary::default(),
            model_wires: ModelWires::default(),
            seen_2d_asked: None,
            decal_sizes: DecalSizes::new(),
            model_errors: HashMap::new(),
            model_details: HashMap::new(),
            game_data: None,
            fgd_error: None,
            tool_roots: Vec::new(),
            game_fgd: None,
            properties_open: false,
            properties_tab: None,
            config: Config::default(),
            compile_presets: crate::compile::load_presets(),
            compiles: CompileQueue::default(),
            propper: PropperState::default(),
            compile_open: false,
            compile_tab: None,
            options_open: false,
            options_section: None,
            options_search: None,
            about_open: false,
            transform_open: false,
            clipboard: Clipboard::default(),
            system_clipboard: None,
            paste_cursor: None,
            paste_special_open: false,
            paste_special_at: PasteAt::Original,
            paste_placing: None,
            active_view: 0,
            pointfile: None,
            portal_file: None,
            face_selection: BTreeSet::new(),
            selection_history: SelectionHistory::default(),
            face_pick: None,
            position_pick: None,
            clipper: crate::clipper::Clipper::default(),
            recent_materials: Vec::new(),
            texture_mode: crate::faces::TextureMode::default(),
            lifted: None,
            material_list: None,
            texture_browser_open: false,
            texture_browser_filter: None,
            model_browser_open: false,
            model_browser_filter: None,
            soundscape_browser_open: false,
            soundscape_browser_filter: None,
            sound_browser_open: false,
            sound_browser_filter: None,
            game_changes: 0,
            sky_browser_open: false,
            sky_browser_filter: None,
            instance_browser_open: false,
            instance_browser_filter: None,
            new_instance: String::new(),
            new_soundscape: String::new(),
            new_sound: String::new(),
            particle_browser_open: false,
            particle_browser_filter: None,
            new_particle: String::new(),
            prop_model: String::new(),
            model_list: None,
            window_shot: WindowShot::Idle,
            gpu: None,
            texture_lights: Arc::new(TextureLights::new()),
            sound: crate::sound::SoundPreview::default(),
            autosave: AutosaveState::default(),
            save_over: None,
            vertex: Default::default(),
            displacement: DisplacementTool::default(),
            collapsed_points: None,
            logic_cache: Default::default(),
            walkable_triangles: None,
            last_block: DEFAULT_BLOCK,
            viewport_area: Rect::from_min_size(Pos2::ZERO, DEFAULT_AREA),
            viewport_rects: ViewportLayout::default().rects(Rect::from_min_size(Pos2::ZERO, DEFAULT_AREA), VIEWPORT_GAP),
            pixels_per_point: 1.0,
            refit_on_layout: false,
            tabs: vec![None],
            tab_ids: vec![0],
            next_tab_id: 1,
            active_tab: 0,
            tab_modes: HashMap::new(),
            modes_tab: 0,
            agent: agent::AgentSession::default(),
            other_agents: Vec::new(),
            agent_overlay_tab: None,
            window_tab: None,
        }
    }
}

/// Whether entities of a class name a soundscape of the game's scripts in their
/// `soundscape` key. A `trigger_soundscape` names an entity there instead, and a proxy
/// takes its main soundscape's.
pub fn class_plays_soundscape(classname: &str) -> bool {
    let classname = classname.trim();
    classname.eq_ignore_ascii_case("env_soundscape") || classname.eq_ignore_ascii_case("env_soundscape_triggerable")
}

/// The class whose sound the sound browser picks for new entities, and the key that
/// names it: a file under `sound/` or a game sound.
pub const AMBIENT_CLASS: &str = "ambient_generic";
pub const AMBIENT_SOUND_KEY: &str = "message";

/// Locks shared editor state, recovering it if a previous holder panicked.
pub fn lock(editor: &Mutex<Editor>) -> MutexGuard<'_, Editor> {
    editor.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Editor {
    /// The open tabs, in order.
    pub fn tabs(&self) -> Vec<TabInfo> {
        let describe = |id: u64, document: Option<&Document>| match document {
            Some(document) => TabInfo {
                id,
                title: document.file_name(),
                path: document.display_path(),
                dirty: document.dirty,
                backup: document
                    .backup
                    .as_ref()
                    .filter(|_| document.dirty)
                    .map(|backup| backup.file.clone()),
                newer_on_disk: document.dirty && document.file.newer.is_some(),
            },
            None => TabInfo {
                id,
                title: "empty".to_owned(),
                path: String::new(),
                dirty: false,
                backup: None,
                newer_on_disk: false,
            },
        };
        self.tabs
            .iter()
            .zip(&self.tab_ids)
            .enumerate()
            .map(|(index, (parked, id))| match parked {
                _ if index == self.active_tab => describe(*id, self.document.as_ref()),
                Some(map) => describe(*id, map.document.as_ref()),
                None => describe(*id, None),
            })
            .collect()
    }

    /// Index of the tab being edited.
    pub fn active_tab(&self) -> usize {
        self.active_tab
    }

    /// The lasting id of the tab being edited, which stays its own while tabs before it
    /// open or close.
    pub fn active_tab_id(&self) -> u64 {
        self.tab_ids[self.active_tab]
    }

    /// Brings another tab to the front.
    pub fn switch_tab(&mut self, index: usize) -> Result<(), String> {
        if index >= self.tabs.len() {
            return Err(format!("there is no tab {index}; {} are open", self.tabs.len()));
        }
        if index == self.active_tab {
            return Ok(());
        }
        self.bring_to_front(index);
        self.message = format!("Switched to {}", self.tabs()[index].title);
        Ok(())
    }

    /// Makes another tab the one being edited, parking the current one.
    fn bring_to_front(&mut self, index: usize) {
        if index == self.active_tab {
            return;
        }
        let current = self.take_map();
        self.tabs[self.active_tab] = Some(current);
        let next = self.tabs[index].take().expect("background tabs hold their state");
        self.put_map(next);
        self.active_tab = index;
        self.show_tab_camera_modes();
    }

    /// Gives the tab that came to the front the 3D view types it was left with, so each
    /// map keeps its own choice of textured, shaded textured, wireframe and lighting
    /// preview for every viewport that shows the camera. A tab that is new starts with
    /// those of the tab it was opened from.
    ///
    /// Which viewports show the camera and which a 2D view, and where they lie, stays
    /// the same for every tab, so a viewport that shows a 2D view now keeps it. The
    /// types now on show are kept for the next time Mallet starts. An agent's own layout
    /// is the same in every tab and is left alone.
    fn show_tab_camera_modes(&mut self) {
        let tab = self.tab_ids[self.active_tab];
        if self.in_agent_view() || tab == self.modes_tab {
            return;
        }
        let open = &self.tab_ids;
        self.tab_modes.retain(|id, _| open.contains(id));
        if self.tab_ids.contains(&self.modes_tab) {
            self.tab_modes.insert(self.modes_tab, self.layout.modes);
        }
        self.modes_tab = tab;
        if let Some(kept) = self.tab_modes.get(&tab).copied() {
            self.show_camera_modes(kept);
        }
    }

    /// Shows the 3D types among `modes` in the viewports that show the camera, and keeps
    /// them for the next time Mallet starts. A viewport that shows a 2D view keeps it.
    fn show_camera_modes(&mut self, modes: [ViewMode; SLOTS]) {
        self.layout.modes = with_camera_modes(self.layout.modes, modes);
        self.save_layout();
    }

    /// Whether [`Self::layout`] is the window's and shows the 3D view types of the tab
    /// being edited. It does not while an agent's layout is in its place, nor for a tab
    /// an agent fills behind the one the window shows.
    fn layout_shows_tab(&self) -> bool {
        !self.in_agent_view() && self.tab_ids[self.active_tab] == self.modes_tab
    }

    /// Notes the view types on show for the tab they belong to. An agent's layout is
    /// about to take the window's place, and this is where the tab's types are found
    /// meanwhile.
    fn keep_tab_camera_modes(&mut self) {
        self.tab_modes.insert(self.modes_tab, self.layout.modes);
    }

    /// The view types the window has for the tab being edited: the ones on show, or the
    /// ones it would show on bringing the tab to the front when the layout does not show
    /// it. `None` for a tab the window has not shown yet whose map came without any.
    fn tab_camera_modes(&self) -> Option<[ViewMode; SLOTS]> {
        if self.layout_shows_tab() {
            return Some(self.layout.modes);
        }
        let kept = self.tab_modes.get(&self.tab_ids[self.active_tab])?;
        let shown = self.tab_modes.get(&self.modes_tab)?;
        Some(with_camera_modes(*shown, *kept))
    }

    /// Gives the tab being edited the 3D view types its map was saved with: at once when
    /// the layout shows the tab, and otherwise when the window next brings it to the
    /// front.
    fn set_tab_camera_modes(&mut self, modes: [ViewMode; SLOTS]) {
        if self.layout_shows_tab() {
            self.show_camera_modes(modes);
        } else {
            self.tab_modes.insert(self.tab_ids[self.active_tab], modes);
        }
    }

    /// Opens a new tab with an empty map, after the current one.
    pub fn new_tab(&mut self) {
        self.add_tab();
        self.show_tab_camera_modes();
    }

    /// Adds a tab with an empty map after the current one and makes it the one being
    /// edited, without giving it 3D view types of its own: an agent adds its tabs this
    /// way while its own layout is in place of the window's.
    fn add_tab(&mut self) {
        let current = self.take_map();
        self.tabs[self.active_tab] = Some(current);
        self.active_tab += 1;
        self.tabs.insert(self.active_tab, None);
        self.tab_ids.insert(self.active_tab, self.next_tab_id);
        self.next_tab_id += 1;
        self.new_map();
    }

    /// Closes a tab, discarding unsaved changes; ask before calling this for a dirty tab.
    /// Closing the last tab leaves a new empty map.
    pub fn close_tab(&mut self, index: usize) -> Result<(), String> {
        if index >= self.tabs.len() {
            return Err(format!("there is no tab {index}; {} are open", self.tabs.len()));
        }
        if self.tabs.len() == 1 {
            self.new_map();
            return Ok(());
        }
        if index != self.active_tab {
            self.tabs.remove(index);
            self.tab_ids.remove(index);
            if index < self.active_tab {
                self.active_tab -= 1;
            }
            return Ok(());
        }
        self.tabs.remove(index);
        self.tab_ids.remove(index);
        self.active_tab = index.min(self.tabs.len() - 1);
        let next = self.tabs[self.active_tab]
            .take()
            .expect("background tabs hold their state");
        self.put_map(next);
        self.show_tab_camera_modes();
        Ok(())
    }

    /// Opens a map in a new tab, or in the current one when it is an untouched empty map.
    /// A map that is already open is brought to the front instead of opened twice.
    pub fn open_in_tab(&mut self, path: &Path) -> Result<(), String> {
        if let Some(index) = self.tab_of_path(path) {
            return self.switch_tab(index);
        }
        let reuse = self.tab_is_blank();
        if !reuse {
            self.new_tab();
        }
        let result = self.open(path);
        if result.is_err() && !reuse {
            let failure = self.message.clone();
            let _ = self.close_tab(self.active_tab);
            self.message = failure;
        }
        result
    }

    /// Whether the tab being edited holds an untouched empty map, which a map that is
    /// opened takes the place of.
    fn tab_is_blank(&self) -> bool {
        self.document
            .as_ref()
            .is_none_or(|document| document.path.is_none() && document.bundle.is_none() && !document.dirty)
            && self.scene.meshes.is_empty()
    }

    /// The tab that has the map at `path` open, if any.
    pub fn tab_of_path(&self, path: &Path) -> Option<usize> {
        let wanted = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        self.tabs().iter().position(|tab| {
            let open = Path::new(&tab.path);
            std::fs::canonicalize(open).is_ok_and(|open| open == wanted)
        })
    }

    fn take_map(&mut self) -> MapState {
        MapState {
            document: self.document.take(),
            scene: std::mem::take(&mut self.scene),
            views: std::mem::replace(&mut self.views, default_views()),
            camera: std::mem::take(&mut self.camera),
            selection: std::mem::take(&mut self.selection),
            overlay: std::mem::take(&mut self.overlay),
            last_block: std::mem::replace(&mut self.last_block, DEFAULT_BLOCK),
            refit_on_layout: std::mem::take(&mut self.refit_on_layout),
            pointfile: self.pointfile.take(),
            portal_file: self.portal_file.take(),
            face_selection: std::mem::take(&mut self.face_selection),
            visgroups: std::mem::take(&mut self.visgroups),
            selection_history: std::mem::take(&mut self.selection_history),
            stale: false,
            show_grid_3d: std::mem::take(&mut self.show_grid_3d),
        }
    }

    fn put_map(&mut self, map: MapState) {
        self.document = map.document;
        self.scene = map.scene;
        self.views = map.views;
        self.camera = map.camera;
        self.selection = map.selection;
        self.overlay = map.overlay;
        self.last_block = map.last_block;
        self.refit_on_layout = map.refit_on_layout;
        self.pointfile = map.pointfile;
        self.portal_file = map.portal_file;
        self.face_selection = map.face_selection;
        self.visgroups = map.visgroups;
        self.selection_history = map.selection_history;
        self.show_grid_3d = map.show_grid_3d;
        if map.stale || (self.scene.has_instances() && self.scene.instances_read != self.instances.generation()) {
            self.rebuild_scene();
        }
        self.refresh_face_marks();
        self.clear_clip_points();
    }

    /// Opens a map and frames it in every viewport.
    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        match Document::load(path) {
            Ok(document) => {
                self.show_document(document);
                self.message = format!("Loaded {}", path.display());
                self.remember_map(path);
                self.load_pointfile_beside_map();
                Ok(())
            }
            Err(error) => {
                self.message = format!("Could not open {}: {error}", path.display());
                Err(self.message.clone())
            }
        }
    }

    /// Makes a map that was just read the open one, with the grid and the 3D view types
    /// it was saved with, and frames it in every viewport. A map without 3D view types,
    /// as Hammer saves it, leaves the ones on show.
    fn show_document(&mut self, document: Document) {
        let view_types = ViewMode::from_saved_names(&document.vmf.camera_view_types());
        let grid = document.vmf.grid_spacing();
        let snap = document.vmf.view_flag("bSnapToGrid");
        let show = document.vmf.view_flag("bShowGrid");
        let show_3d = document.vmf.view_flag("bShow3DGrid");
        self.set_document(document);
        if let Some(grid) = grid.filter(|grid| (MIN_GRID..=MAX_GRID).contains(grid)) {
            self.grid = grid;
        }
        self.snap_to_grid = snap.unwrap_or(true);
        self.show_grid = show.unwrap_or(true);
        self.show_grid_3d = show_3d.unwrap_or(self.config.view.grid_3d_new_maps);
        if let Some(modes) = view_types {
            self.set_tab_camera_modes(modes);
        }
        self.frame_map();
        self.refit_on_layout = true;
    }

    /// Starts a shared copy without exposing the source file to remote writes.
    pub(crate) fn open_shared(&mut self, map: crate::shared_instances::SharedMap) {
        self.new_tab();
        let mut document = Document::untitled();
        document.vmf = map.vmf;
        document.bundle = map.bundle;
        document.dirty = true;
        self.show_document(document);
    }

    /// Replaces the open map with a new, empty, unsaved one, viewed from the origin.
    pub fn new_map(&mut self) {
        self.set_document(Document::untitled());
        self.views = default_views();
        self.camera = Camera3D::new();
        self.snap_to_grid = true;
        self.show_grid = true;
        self.show_grid_3d = self.config.view.grid_3d_new_maps;
        self.refit_on_layout = false;
        self.message = "New map".to_owned();
    }

    fn set_document(&mut self, document: Document) {
        self.scene = self.build_scene(&document);
        self.document = Some(document);
        self.selection.clear();
        self.selection_history = SelectionHistory::default();
        self.overlay = Overlay::default();
        self.reload_texture_lights();
        self.refresh_visgroups();
    }

    /// Reads the texture lights again: the game's `lights.rad`, then the open map's own
    /// `.rad` file beside it, as VRAD reads them.
    pub fn reload_texture_lights(&mut self) {
        let filesystem = self.materials.as_ref().map(Materials::filesystem);
        let map = self.document.as_ref().and_then(|document| document.path.as_deref());
        self.texture_lights = Arc::new(load_texture_lights(filesystem, map));
    }

    /// Like Hammer, keeps where the map was viewed from and its grid in the map, so it
    /// reopens the same way, and with them the 3D view type of every viewport that shows
    /// the camera. Those are the window's for this map, also when an agent saves it from
    /// its own view. This is not an edit: it does not dirty the map or go into the undo
    /// history.
    fn store_view(&mut self) -> Result<&mut Document, String> {
        let camera = SavedCamera {
            position: self.camera.position,
            look: self.camera.look_point(),
        };
        let (grid, snap, show) = (self.grid, self.snap_to_grid, self.show_grid);
        let show_3d = self.show_grid_3d;
        let view_types = self
            .tab_camera_modes()
            .map(|modes| modes.map(ViewMode::saved_name))
            .filter(|names| names.iter().any(|name| *name != NO_VIEW_TYPE));
        let document = self.document.as_mut().ok_or("no map is open")?;
        document.vmf.set_active_camera(camera);
        document.vmf.set_grid_spacing(grid);
        document.vmf.set_view_flag("bSnapToGrid", snap);
        document.vmf.set_view_flag("bShowGrid", show);
        document.vmf.set_view_flag("bShow3DGrid", show_3d);
        if let Some(names) = view_types {
            document.vmf.set_camera_view_types(&names);
        }
        Ok(document)
    }

    /// Saves the open map, first moving it to `path` when one is given. A map that has
    /// never been saved needs a path. The extension picks the format: `.mallet` for
    /// Mallet's own, anything else for VMF. When another program has changed the map's
    /// file since it was read or saved, nothing is written and this fails;
    /// [`Editor::save_over`] saves all the same.
    pub fn save(&mut self, path: Option<PathBuf>) -> Result<PathBuf, String> {
        self.check_save(path.as_deref())?;
        self.save_over(path)
    }

    /// Saves the open map as [`Editor::save`] does, also over a version of its file that
    /// another program wrote. Ask the user before calling this for such a file.
    pub fn save_over(&mut self, path: Option<PathBuf>) -> Result<PathBuf, String> {
        let document = self.store_view()?;
        let folder_before = document.path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        if let Some(path) = path {
            document.path = Some(path);
        }
        let moved = document.path.as_deref().and_then(Path::parent) != folder_before.as_deref();
        let result = document.save();
        if result.is_ok() {
            document.dirty = false;
            document.backup = None;
        }
        let message = match &result {
            Ok(()) => format!("Saved {}", document.display_path()),
            Err(error) => format!("Could not save {}: {error}", document.display_path()),
        };
        let saved = document.path.clone();
        self.message = message;
        match (result, saved) {
            (Ok(()), Some(path)) => {
                self.remember_map(&path);
                if moved && self.scene.has_instances() {
                    let message = std::mem::take(&mut self.message);
                    self.rebuild_scene();
                    self.message = message;
                }
                Ok(path)
            }
            _ => Err(self.message.clone()),
        }
    }

    /// Writes a copy of the open map to `path`, in the format its extension names,
    /// leaving the map's own file and unsaved state alone. A copy written to the map's own
    /// file counts as Mallet's own version of it, and like a save it does not replace one
    /// another program wrote.
    pub fn export_copy(&mut self, path: &Path) -> Result<(), String> {
        self.check_save(Some(path))?;
        let document = self.store_view()?;
        let own = document.path.as_deref().is_some_and(|open| disk::same_file(open, path));
        let result = document.export(path);
        if let (true, Ok(Some(version))) = (own, &result) {
            document.file = crate::disk::FileNotes::of(*version);
        }
        self.message = match &result {
            Ok(_) => format!("Exported a copy to {}", path.display()),
            Err(error) => format!("Could not export {}: {error}", path.display()),
        };
        result.map(|_| ()).map_err(|_| self.message.clone())
    }

    /// Whether the open map has never been saved, so saving needs a path.
    pub fn is_untitled(&self) -> bool {
        self.document.as_ref().is_some_and(|document| document.path.is_none())
    }

    /// Applies an edit through the undo history and refreshes the viewports. Keys, values
    /// and outputs are set as a map file can carry them (see [`Edit::cleaned`]), so pasted
    /// text or text from an automation client never breaks the saved map.
    pub fn apply_edit(&mut self, edit: &Edit) -> Result<(), String> {
        let edit = &*edit.cleaned();
        let document = self.document.as_mut().ok_or("no map is open")?;
        document
            .history
            .apply(&mut document.vmf, edit)
            .map_err(|error| error.to_string())?;
        document.dirty = true;
        self.update_scene(edit.touched());
        Ok(())
    }

    /// Applies an edit that continues the previous one when both have the same `group`,
    /// as each step of a drag does, so the whole drag undoes at once. Text is cleaned as in
    /// [`Editor::apply_edit`].
    pub fn apply_edit_grouped(&mut self, edit: &Edit, group: u64) -> Result<(), String> {
        let edit = &*edit.cleaned();
        let document = self.document.as_mut().ok_or("no map is open")?;
        document
            .history
            .apply_grouped(&mut document.vmf, edit, group)
            .map_err(|error| error.to_string())?;
        document.dirty = true;
        self.update_scene(edit.touched());
        Ok(())
    }

    /// Undoes or redoes one step. Returns whether anything changed.
    pub fn step_history(&mut self, redo: bool) -> Result<bool, String> {
        let document = self.document.as_mut().ok_or("no map is open")?;
        let next = if redo {
            document.history.next_redo()
        } else {
            document.history.next_undo()
        };
        let touched = next.and_then(Edit::touched);
        let result = if redo {
            document.history.redo(&mut document.vmf)
        } else {
            document.history.undo(&mut document.vmf)
        };
        match result {
            Ok(changed) => {
                if changed {
                    document.dirty = true;
                    self.update_scene(touched);
                }
                Ok(changed)
            }
            Err(error) => {
                self.message = format!("Could not {}: {error}", if redo { "redo" } else { "undo" });
                Err(self.message.clone())
            }
        }
    }

    /// Runs the sound preview for the 3D camera: one update of what a player standing
    /// there would hear. `focused` says whether Mallet is the active window. Returns
    /// whether the preview is running and wants another update soon.
    pub fn update_sound(&mut self, focused: bool) -> bool {
        let map_name = self
            .document
            .as_ref()
            .and_then(|document| document.path.as_ref())
            .and_then(|path| path.file_stem())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let frame = crate::sound::SoundFrame {
            options: &self.config.sound,
            focused,
            listener: mallet_vmf::sound::Listener {
                position: self.camera.position,
                forward: self.camera.forward(),
                right: self.camera.right(),
            },
            scene: &self.scene,
            materials: self.materials.as_mut(),
            map_name,
            tab: self.tab_ids[self.active_tab],
            open: self.document.is_some(),
            browsing: self.soundscape_browser_open,
            browsing_sounds: self.sound_browser_open,
        };
        self.sound.update(frame);
        self.sound.running()
    }

    /// Brings the wireframes up to the map after an edit. `touched` is what the edit
    /// changed where it stands, as [`Edit::touched`] gives it: only those brushes and
    /// entities are built again. Without it, or when that is not enough, everything is.
    /// The map's logic is worked out again only after an edit that may have changed it.
    pub(crate) fn update_scene(&mut self, touched: Option<Touched>) {
        if touched.as_ref().is_none_or(|touched| touched.wiring) {
            crate::logic::map_changed();
        }
        if !touched.is_some_and(|touched| self.patch_scene(&touched)) {
            self.rebuild_scene();
        }
    }

    /// Rebuilds the wireframes of the brushes and entities in `touched`. Returns `false`
    /// when the scene has to be built anew instead.
    fn patch_scene(&mut self, touched: &Touched) -> bool {
        if !self.scene.patches(touched) {
            return false;
        }
        let Some(document) = self.document.take() else {
            return false;
        };
        let instances: HashSet<u32> = touched
            .entities
            .iter()
            .copied()
            .filter(|id| self.scene.places_instance(&document.vmf, *id))
            .filter(|id| {
                document
                    .vmf
                    .entity_by_id(*id)
                    .is_none_or(|entity| self.scene.shows_entity(entity))
            })
            .collect();
        let placed = if instances.is_empty() {
            Placed::default()
        } else {
            self.instances.place_document(&document, Some(&instances))
        };
        let entities = || touched.entities.iter().filter_map(|id| document.vmf.entity_by_id(*id));
        self.ensure_models(entities().chain(placed.entities()));
        self.ensure_decal_sizes(entities().chain(placed.entities()));
        let patched = self.scene.patch(
            &document.vmf,
            &self.models,
            self.game_data.as_deref(),
            &self.decal_sizes,
            touched,
            placed,
        );
        self.document = Some(document);
        if patched {
            if touched.grouping {
                self.refresh_visgroups();
            }
            self.sync_selection();
        }
        patched
    }

    /// Cuts the overlays and decals on reshaped displacements again.
    pub(crate) fn recut_pictures(&mut self) {
        if let Some(document) = &self.document {
            self.scene
                .recut_pictures(&document.vmf, self.game_data.as_deref(), &self.decal_sizes);
        }
    }

    /// Rebuilds the wireframes after the map changed, dropping selected items that no
    /// longer exist.
    pub fn rebuild_scene(&mut self) {
        crate::logic::map_changed();
        if let Some(document) = self.document.take() {
            self.scene = self.build_scene(&document);
            self.document = Some(document);
            self.add_pointfile_to_scene();
            self.add_portals_to_scene();
        } else {
            self.scene = Scene::default();
        }
        self.refresh_visgroups();
        self.sync_selection();
    }

    /// Builds the scene of `document`, with what its instances place: their maps are read
    /// and their models and decal textures loaded as the map's own are.
    fn build_scene(&mut self, document: &Document) -> Scene {
        let cordon = mallet_vmf::cordon::active_boxes(&document.vmf);
        let placed = if cordon.is_empty() {
            self.instances.place_document(document, None)
        } else {
            let inside = instances_within(&document.vmf, &cordon);
            self.instances.place_document(document, Some(&inside))
        };
        self.ensure_models(document.vmf.entities().chain(placed.entities()));
        self.ensure_decal_sizes(document.vmf.entities().chain(placed.entities()));
        let mut scene = Scene::build_within(
            &document.vmf,
            cordon,
            &self.models,
            self.game_data.as_deref(),
            &self.decal_sizes,
        );
        scene.add_instances(
            &document.vmf,
            placed,
            &self.models,
            self.game_data.as_deref(),
            &self.decal_sizes,
        );
        scene.instances_read = self.instances.generation();
        scene
    }

    /// Builds a scene of another map on its own, saved at `path`, with its props' models,
    /// its decals and what its own instances place, as the instance browser shows it.
    pub fn preview_scene(&mut self, vmf: &Vmf, path: &Path) -> Scene {
        let placed = self.instances.place_all(vmf, Some(path));
        self.ensure_models(vmf.entities().chain(placed.entities()));
        self.ensure_decal_sizes(vmf.entities().chain(placed.entities()));
        let mut scene = Scene::build(vmf, &self.models, self.game_data.as_deref(), &self.decal_sizes);
        scene.add_instances(vmf, placed, &self.models, self.game_data.as_deref(), &self.decal_sizes);
        scene.instances_read = self.instances.generation();
        scene
    }

    /// Builds the scene again when a map an instance places has changed on disk since it
    /// was read, or a missing one has appeared. Returns whether it did.
    pub fn take_instance_changes(&mut self) -> bool {
        if self.instances.changed_on_disk() {
            self.message = "Read changed instances again".to_owned();
        }
        if !self.scene.has_instances() || self.scene.instances_read == self.instances.generation() {
            return false;
        }
        self.rebuild_scene();
        true
    }

    /// Reads every map the open map's instances place again and shows them anew.
    pub fn reload_instances(&mut self) {
        self.instances.forget();
        self.rebuild_scene();
        self.message = "Read the instances again".to_owned();
    }

    /// Drops selected brushes, entities and faces that are no longer in the map, and
    /// marks the rest as selected in the scene.
    fn sync_selection(&mut self) {
        if self.selection.len() <= FEW_OWNERS {
            let scene = &self.scene;
            self.selection.retain(|owner| scene.contains(*owner));
        } else {
            let selectable = self.scene.selectable();
            self.selection.retain(|owner| selectable.contains(owner));
        }
        self.scene.mark_selected(&self.selection);
        if !self.face_selection.is_empty() {
            let sides: HashSet<u32> = self
                .scene
                .meshes
                .iter()
                .flat_map(|mesh| &mesh.faces)
                .filter_map(|face| face.side)
                .collect();
            self.face_selection.retain(|side| sides.contains(side));
        }
        self.refresh_face_marks();
        self.refresh_clip_preview();
    }

    /// Every material of the game, listed on first use.
    pub fn material_list(&mut self) -> Result<Arc<Vec<String>>, String> {
        if let Some(list) = self.listed_materials() {
            return Ok(list);
        }
        let materials = self.materials.as_ref().ok_or("choose a game folder first")?;
        let game = materials.filesystem().game_dir().to_owned();
        let list = Arc::new(materials.loader().list());
        self.material_list = Some((game, Arc::clone(&list)));
        Ok(list)
    }

    /// The game's materials, when they have been listed for the mounted game already.
    pub fn listed_materials(&self) -> Option<Arc<Vec<String>>> {
        let (listed, list) = self.material_list.as_ref()?;
        (Some(listed.as_path()) == self.game_dir()).then(|| Arc::clone(list))
    }

    /// Keeps a list of the materials of the game in `game`, made without holding the
    /// editor up, so [`Editor::material_list`] need not list them again.
    pub fn keep_material_list(&mut self, game: PathBuf, list: Arc<Vec<String>>) {
        self.material_list = Some((game, list));
    }

    /// Every model the game mounts, such as `models/props_c17/oildrum001.mdl`, sorted.
    /// Listed once per game.
    pub fn model_list(&mut self) -> Result<Arc<Vec<String>>, String> {
        if let Some(list) = self.listed_models() {
            return Ok(list);
        }
        let materials = self.materials.as_ref().ok_or("choose a game folder first")?;
        let game = materials.filesystem().game_dir().to_owned();
        let models: Vec<String> = materials
            .loader()
            .list_models()
            .into_iter()
            .map(|(path, _)| path)
            .collect();
        let list = Arc::new(models);
        self.model_list = Some((game, Arc::clone(&list)));
        Ok(list)
    }

    /// The game's models, when they have been listed for the mounted game already.
    pub fn listed_models(&self) -> Option<Arc<Vec<String>>> {
        let (listed, list) = self.model_list.as_ref()?;
        (Some(listed.as_path()) == self.game_dir()).then(|| Arc::clone(list))
    }

    /// Keeps a list of the models of the game in `game`, as
    /// [`Editor::keep_material_list`] keeps its materials.
    pub fn keep_model_list(&mut self, game: PathBuf, list: Arc<Vec<String>>) {
        self.model_list = Some((game, list));
    }

    /// Whether entities of a class show a model of their own choosing: the class has a
    /// `model` key that names a studio model. Without game data, the `prop_` classes do.
    pub fn class_takes_model(&self, classname: &str) -> bool {
        match self.entity_class(classname.trim()) {
            Some(class) => class
                .property("model")
                .is_some_and(|property| property.kind == "studio"),
            None => self.game_data.is_none() && classname.trim().to_ascii_lowercase().starts_with("prop_"),
        }
    }

    /// The selected entities whose model can be changed: those with a `model` key that
    /// names a studio model, or of a class that takes one.
    pub fn model_targets(&self) -> Vec<u32> {
        self.selection
            .iter()
            .filter_map(|owner| match owner {
                Owner::Entity(id) => Some(*id),
                Owner::Solid(_) => None,
            })
            .filter(|id| {
                self.entity(*id).is_some_and(|entity| {
                    entity
                        .get("model")
                        .is_some_and(|model| model.to_ascii_lowercase().ends_with(".mdl"))
                        || self.class_takes_model(entity.classname())
                })
            })
            .collect()
    }

    /// The keys the entity tool adds to a new entity of the current class: the model
    /// picked in the model browser, when the class takes one, and the soundscape picked
    /// in the soundscape browser, when the class plays one, the sound picked in the sound
    /// browser, when the class is `ambient_generic`, and the map picked in the instance
    /// browser, when the class is `func_instance`.
    pub fn entity_tool_keys(&self) -> Vec<(String, String)> {
        let mut keys = Vec::new();
        let model = self.prop_model.trim();
        if !model.is_empty() && self.class_takes_model(&self.entity_class) {
            keys.push(("model".to_owned(), model.to_owned()));
        }
        let soundscape = self.new_soundscape.trim();
        if !soundscape.is_empty() && class_plays_soundscape(&self.entity_class) {
            keys.push(("soundscape".to_owned(), soundscape.to_owned()));
        }
        let sound = self.new_sound.trim();
        if !sound.is_empty() && self.entity_class.trim().eq_ignore_ascii_case(AMBIENT_CLASS) {
            keys.push((AMBIENT_SOUND_KEY.to_owned(), sound.to_owned()));
        }
        let particle = self.new_particle.trim();
        if !particle.is_empty() && self.entity_class.trim().eq_ignore_ascii_case(PARTICLE_CLASS) {
            keys.push(("effect_name".to_owned(), particle.to_owned()));
            keys.push(("start_active".to_owned(), "1".to_owned()));
        }
        let instance = self.new_instance.trim();
        if !instance.is_empty() && self.entity_class.trim().eq_ignore_ascii_case(mallet_vmf::instance::INSTANCE_CLASS) {
            keys.push(("file".to_owned(), instance.to_owned()));
        }
        keys
    }

    /// The selected `func_instance` entities, whose `file` the instance browser sets.
    pub fn instance_targets(&self) -> Vec<u32> {
        self.selection
            .iter()
            .filter_map(|owner| match owner {
                Owner::Entity(id) => Some(*id),
                Owner::Solid(_) => None,
            })
            .filter(|id| self.entity(*id).is_some_and(mallet_vmf::instance::is_instance))
            .collect()
    }

    /// The selected `ambient_generic` entities, whose `message` the sound browser sets.
    pub fn sound_targets(&self) -> Vec<u32> {
        self.selection
            .iter()
            .filter_map(|owner| match owner {
                Owner::Entity(id) => Some(*id),
                Owner::Solid(_) => None,
            })
            .filter(|id| {
                self.entity(*id)
                    .is_some_and(|entity| entity.classname().eq_ignore_ascii_case(AMBIENT_CLASS))
            })
            .collect()
    }

    /// The selected `info_particle_system` entities, whose `effect_name` the particle
    /// browser sets.
    pub fn particle_targets(&self) -> Vec<u32> {
        self.selection
            .iter()
            .filter_map(|owner| match owner {
                Owner::Entity(id) => Some(*id),
                Owner::Solid(_) => None,
            })
            .filter(|id| {
                self.entity(*id)
                    .is_some_and(|entity| entity.classname().eq_ignore_ascii_case(PARTICLE_CLASS))
            })
            .collect()
    }

    /// The selected entities whose `soundscape` key names a soundscape of the game's
    /// scripts, which the soundscape browser sets.
    pub fn soundscape_targets(&self) -> Vec<u32> {
        self.selection
            .iter()
            .filter_map(|owner| match owner {
                Owner::Entity(id) => Some(*id),
                Owner::Solid(_) => None,
            })
            .filter(|id| {
                self.entity(*id)
                    .is_some_and(|entity| class_plays_soundscape(entity.classname()))
            })
            .collect()
    }

    /// Changes the selection. Owners that are not in the map are ignored. The texture
    /// tool selects faces rather than brushes, so there it selects the owners' faces.
    pub fn select(&mut self, owners: impl IntoIterator<Item = Owner>, mode: SelectMode) {
        let mut owners: Vec<Owner> = owners.into_iter().collect();
        if owners.len() <= FEW_OWNERS {
            owners.retain(|owner| self.scene.contains(*owner));
        } else {
            let selectable = self.scene.selectable();
            owners.retain(|owner| selectable.contains(owner));
        }
        if self.tool == Tool::Texture {
            return self.select_owner_faces(&owners, mode);
        }
        let before = self.selection.clone();
        match mode {
            SelectMode::Replace => self.selection = owners.into_iter().collect(),
            SelectMode::Add => self.selection.extend(owners),
            SelectMode::Remove => {
                for owner in owners {
                    self.selection.remove(&owner);
                }
            }
            SelectMode::Toggle => {
                for owner in owners {
                    if !self.selection.remove(&owner) {
                        self.selection.insert(owner);
                    }
                }
            }
        }
        self.drop_covered_solids();
        self.show_selection(self.selection != before);
    }

    /// Marks the selection in the views after it was set. When it `changed`, the
    /// handles, the pivot and the clip preview start over for it.
    fn show_selection(&mut self, changed: bool) {
        if changed {
            self.overlay.handle_mode = crate::transform::HandleMode::for_gizmo(self.config.transform.gizmo_mode);
            self.overlay.pivot = None;
            self.refresh_clip_preview();
        }
        self.scene.mark_selected(&self.selection);
        if let Some(bounds) = self.selection_block() {
            self.last_block = bounds;
        }
    }

    /// Changes the selection with what a click or a box picked: in Groups mode each owner
    /// brings its whole group along. Other callers pass owners as they are, through
    /// [`Editor::select`].
    pub fn select_picked(&mut self, owners: impl IntoIterator<Item = Owner>, mode: SelectMode) {
        let owners = self.with_groups(owners.into_iter().collect());
        self.select(owners, mode);
    }

    /// Drops solids whose entity is selected too, so an entity's brushes are never listed
    /// twice, once as the entity and once as a solid.
    fn drop_covered_solids(&mut self) {
        let covered: Vec<u32> = self
            .scene
            .meshes
            .iter()
            .filter(|mesh| {
                matches!(mesh.owner, Some(Owner::Entity(_)))
                    && mesh.owner.is_some_and(|owner| self.selection.contains(&owner))
            })
            .filter_map(|mesh| mesh.solid)
            .collect();
        for id in covered {
            self.selection.remove(&Owner::Solid(id));
        }
    }

    /// Everything a click or a box on `owners` selects: in Groups mode, each owner and
    /// the whole Hammer group it is in (world brushes and entities that share its
    /// `groupid`); otherwise, or for owners in no group, the owners alone.
    fn with_groups(&self, owners: BTreeSet<Owner>) -> BTreeSet<Owner> {
        let Some(document) = self.document.as_ref().filter(|_| self.pick_mode == PickMode::Groups) else {
            return owners;
        };
        let vmf = &document.vmf;
        let groups: HashSet<&str> = owners
            .iter()
            .filter_map(|owner| self.pick_group(*owner))
            .collect();
        if groups.is_empty() {
            return owners;
        }
        let in_group = |editor: Option<&str>| editor.is_some_and(|group| groups.contains(group));
        let mut members = owners;
        for entity in vmf.all_entities() {
            if entity.classname().eq_ignore_ascii_case("worldspawn") {
                members.extend(
                    entity
                        .solids()
                        .filter(|solid| in_group(solid.editor().and_then(|block| block.get("groupid"))))
                        .filter_map(|solid| solid.id().map(Owner::Solid)),
                );
            } else if in_group(entity.editor().and_then(|block| block.get("groupid"))) {
                members.extend(entity.id().map(Owner::Entity));
            }
        }
        members
    }

    /// Whether clicks pick single brush solids, even inside brush entities.
    pub fn solid_picks(&self) -> bool {
        self.pick_mode == PickMode::Solids
    }

    pub fn set_pick_mode(&mut self, mode: PickMode) {
        if self.pick_mode != mode {
            self.pick_mode = mode;
            self.message = format!("Select mode: {}", mode.label());
        }
    }

    /// Ctrl+W: cycles the selection mode, Groups, then Objects, then Solids, then Groups.
    pub fn cycle_pick_mode(&mut self) {
        let mode = match self.pick_mode {
            PickMode::Groups => PickMode::Objects,
            PickMode::Objects => PickMode::Solids,
            PickMode::Solids => PickMode::Groups,
        };
        self.set_pick_mode(mode);
    }

    pub fn clear_selection(&mut self) {
        self.select([], SelectMode::Replace);
    }

    fn pick_group(&self, owner: Owner) -> Option<&str> {
        let vmf = &self.document.as_ref()?.vmf;
        match owner {
            Owner::Entity(id) => vmf.entity_by_id(id)?.editor()?.get("groupid"),
            Owner::Solid(id) => vmf.solid_by_id(id)?.editor()?.get("groupid"),
        }
    }

    /// Only successful clicks start a cycle. A miss also ends one when Ctrl or Shift
    /// leaves the selection intact.
    pub fn remember_click(&mut self, click: SelectionClick, hit: Option<Owner>) {
        self.selection_click = hit.map(|_| (self.scene.geometry_generation, click));
    }

    /// Page Down and Page Up repeat the original pick with the current visibility
    /// filters. Follow the selection so a held 3D press and undo also move the cursor.
    pub fn cycle_selection(&mut self, forward: bool) {
        let Some((generation, click)) = self.selection_click else { return };
        if generation != self.scene.geometry_generation || self.selection.is_empty() {
            return;
        }
        let mut owners = match click {
            SelectionClick::View(axis, point, tolerance) => {
                self.scene.pick_2d_all(axis, point, tolerance, self.solid_picks())
            }
            SelectionClick::Ray(slot, origin, direction) => self
                .pick_ray_all_in(slot, origin, direction)
                .into_iter()
                .map(|(owner, _)| owner)
                .collect(),
        };
        if self.pick_mode == PickMode::Groups {
            let mut groups = HashSet::new();
            owners.retain(|owner| self.pick_group(*owner).is_none_or(|group| groups.insert(group)));
        }
        let Some(current) = owners.iter().position(|owner| self.selection.contains(owner)) else {
            return;
        };
        if owners.len() < 2 {
            return;
        }
        let next = if forward { (current + 1) % owners.len() } else { (current + owners.len() - 1) % owners.len() };
        self.select_picked([owners[next]], SelectMode::Replace);
        self.message = match owners[next] {
            Owner::Solid(id) => format!("Selected brush {id}"),
            Owner::Entity(id) => format!("Selected entity {id}"),
        };
    }

    /// Ends a drag that changed the map live, one undo step per frame it moved: joins
    /// those `steps` into a single undo step.
    pub fn commit_live_steps(&mut self, steps: usize) {
        if let Some(document) = self.document.as_mut() {
            document.history.join_latest(steps);
        }
    }

    /// Cancels a drag that changed the map live: undoes its `steps` and selects
    /// `originals` again.
    pub fn cancel_live_steps(&mut self, steps: usize, originals: BTreeSet<Owner>) {
        if steps > 0 {
            self.commit_live_steps(steps);
            if let Err(error) = self.step_history(false) {
                self.message = error;
                return;
            }
        }
        self.select(originals, SelectMode::Replace);
        self.message = "Drag cancelled".to_owned();
    }

    pub fn select_all(&mut self) {
        let all = self.scene.owners();
        self.select(all, SelectMode::Replace);
    }

    /// A short description of the selection for the status bar, such as
    /// `2 objects selected, 128w 64l 32h`.
    pub fn selection_summary(&self) -> Option<String> {
        if self.selection.is_empty() {
            return None;
        }
        let size = self.scene.selection_bounds().size();
        let count = self.selection.len();
        let noun = if count == 1 { "object" } else { "objects" };
        Some(format!("{count} {noun} selected, {}w {}l {}h", size.x, size.y, size.z))
    }

    /// Moves the selection, with texture lock. Entity origins move with it, rounded to six
    /// decimals so a move along a turned axis leaves no long numbers behind, and so do
    /// overlays lying on the moved brushes while texture lock is on.
    pub fn move_selection(&mut self, offset: DVec3) -> Result<(), String> {
        let (solids, origins) = self.selection_parts()?;
        let riding = if self.config.transform.texture_lock {
            let moved = (solids.clone(), glam::DMat4::from_translation(offset), TextureLock::Full);
            self.riding_overlay_edits(&[moved])
        } else {
            Vec::new()
        };
        let mut edits = vec![if self.config.transform.texture_lock {
            Edit::Translate { solids, offset }
        } else {
            Edit::Transform {
                solids,
                matrix: glam::DMat4::from_translation(offset),
                lock: TextureLock::Off,
            }
        }];
        edits.extend(origin_edits(origins, |origin| mallet_vmf::transform::clean_vec3(origin + offset)));
        edits.extend(self.selected_overlay_edits(&glam::DMat4::from_translation(offset)));
        edits.extend(riding);
        self.apply_edit(&Edit::Batch(edits))?;
        if let Some(pivot) = self.overlay.pivot {
            self.overlay.pivot = Some(pivot + offset);
        }
        self.message = format!("Moved selection by {}", format_vec3(offset));
        Ok(())
    }

    /// Stretches the selection so its bounds become `to`, like dragging a selection handle.
    /// Entity origins are moved proportionally; textures follow the texture lock settings,
    /// pinned at the box's minimum corner when they keep their scale.
    pub fn resize_selection(&mut self, to: Bounds) -> Result<(), String> {
        let from = self.scene.selection_bounds();
        let flattened = (0..3).any(|axis| from.size()[axis] > 0.0 && to.size()[axis] <= 0.0);
        if flattened || from.is_empty() || to.is_empty() {
            return Err(mallet_vmf::edit::EditError::InvalidResize.to_string());
        }
        let matrix = crate::scene::Remap::boxes(&from, &to).matrix;
        self.transform_selection(matrix, false, from.min)?;
        let size = to.size();
        self.message = format!("Resized selection to {}w {}l {}h", size.x, size.y, size.z);
        Ok(())
    }

    /// Key edits that carry every selected overlay's plane and corners through a
    /// transform, to apply after the edits that move entity origins.
    pub(crate) fn selected_overlay_edits(&self, matrix: &glam::DMat4) -> Vec<Edit> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        self.selection
            .iter()
            .filter_map(|owner| match owner {
                Owner::Entity(id) => find_entity(&document.vmf, *id).ok(),
                Owner::Solid(_) => None,
            })
            .flat_map(|entity| overlay_edits(entity, matrix))
            .collect()
    }

    /// The brush ids and entity origins that moving or resizing the selection affects.
    fn selection_parts(&self) -> Result<(Vec<u32>, EntityOrigins), String> {
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        if self.selection.is_empty() {
            return Err("nothing is selected".to_owned());
        }
        let mut solids = Vec::new();
        let mut origins = Vec::new();
        for owner in &self.selection {
            match *owner {
                Owner::Solid(id) => solids.push(id),
                Owner::Entity(id) => {
                    let entity = find_entity(vmf, id)?;
                    solids.extend(entity.solids().filter_map(Solid::id));
                    origins.extend(entity.origin().map(|origin| (id, origin)));
                }
            }
        }
        Ok((solids, origins))
    }

    /// The box that gets resize handles: the pending block with the Block tool, otherwise
    /// the selection, following any move or resize being dragged.
    pub fn handle_box(&self) -> Option<Bounds> {
        match self.tool {
            Tool::Block => self.overlay.block,
            Tool::Cordon => self.cordon_box(),
            Tool::Entity
            | Tool::Texture
            | Tool::Clip
            | Tool::Vertex
            | Tool::Overlay
            | Tool::Decal
            | Tool::Camera
            | Tool::Magnify => None,
            Tool::Select => {
                if self.selection.is_empty() {
                    return None;
                }
                let bounds = self.scene.selection_bounds();
                (!bounds.is_empty()).then(|| self.overlay.transform.map_or(bounds, |remap| remap.map_bounds(&bounds)))
            }
        }
    }

    /// The 3D view's camera for the 2D views, when Mallet Options > Viewports shows it.
    pub fn view_camera_preview(&self) -> Option<CameraPreview> {
        let view = &self.config.view;
        view.camera_preview.then(|| CameraPreview {
            position: self.camera.position,
            forward: self.camera.forward(),
            fov: self.camera.fov,
            aspect: self.camera.aspect,
            length: view.camera_preview_length.max(1.0),
        })
    }

    /// The overlay to draw, including the resize handles.
    pub fn display_overlay(&self) -> Overlay {
        let handle_mode = if self.tool == Tool::Select {
            self.overlay.handle_mode
        } else {
            crate::transform::HandleMode::Scale
        };
        Overlay {
            handles: self.handle_box(),
            cordons: self.shown_cordons(),
            handle_mode,
            agent_camera: self.agent_camera_marker(),
            view_camera: self.view_camera_preview(),
            ..self.overlay.clone()
        }
    }

    /// Copies the selection with fresh ids, moves the copies by `offset` and selects them.
    /// Copies of grouped objects go into new groups, not the groups of their originals.
    ///
    /// A cloned overlay, or other entity that lists brush faces, names the clones of the
    /// faces cloned with it, and keeps the faces that were not cloned.
    pub fn clone_selection(&mut self, offset: DVec3) -> Result<(), String> {
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        if self.selection.is_empty() {
            return Err("nothing is selected".to_owned());
        }
        let world = vmf.world().and_then(Entity::id).ok_or("the map has no world")?;
        let mut ids = IdAllocator::for_map(vmf);
        let mut sides = CopiedSides::default();
        let mut edits = Vec::new();
        let mut copies = Vec::new();
        let mut copy_groups = CopyGroups::new(self.selection.iter().map(|owner| match *owner {
            Owner::Solid(id) => vmf.solid_by_id(id).and_then(Solid::editor),
            Owner::Entity(id) => vmf.entity_by_id(id).and_then(Entity::editor),
        }));
        for owner in &self.selection {
            match *owner {
                Owner::Solid(id) => {
                    let (entity, solid) = vmf
                        .solid_with_owner(id)
                        .ok_or_else(|| format!("no brush has id {id}"))?;
                    let entity = entity.id().ok_or("the brush's entity has no id")?;
                    let mut solid = solid.clone();
                    sides.renumber_solid(&mut solid, &mut ids);
                    solid.translate(offset);
                    if CopyGroups::is_grouped(solid.editor()) {
                        let group = copy_groups.group_for(solid.editor(), &mut ids, world, &mut edits);
                        set_group(solid_editor(&mut solid), group);
                    }
                    copies.extend(solid.id().map(Owner::Solid));
                    edits.push(Edit::AddSolid {
                        entity,
                        index: None,
                        solid,
                    });
                }
                Owner::Entity(id) => {
                    let mut entity = find_entity(vmf, id)?.clone();
                    sides.renumber_entity(&mut entity, &mut ids);
                    entity.translate(offset);
                    if CopyGroups::is_grouped(entity.editor()) {
                        let group = copy_groups.group_for(entity.editor(), &mut ids, world, &mut edits);
                        set_group(entity_editor(&mut entity), group);
                    }
                    copies.extend(entity.id().map(Owner::Entity));
                    edits.push(Edit::AddEntity { index: None, entity });
                }
            }
        }
        for edit in &mut edits {
            if let Edit::AddEntity { entity, .. } = edit {
                sides.remap_entity(entity, OtherFaces::Keep);
            }
        }
        self.apply_edit(&Edit::Batch(edits))?;
        self.message = format!("Cloned {} objects", copies.len());
        self.select(copies, SelectMode::Replace);
        Ok(())
    }

    /// Clones the selection where it is, then runs `change` on the copies, the way a
    /// Shift+drag of a resize, rotate or skew handle works in Hammer: the originals stay
    /// and the clone and its change undo together. When `change` fails, the clone is
    /// undone and the originals are selected again. `verb` names the change for the
    /// status bar, such as "rotated".
    pub fn clone_selection_and(
        &mut self,
        verb: &str,
        change: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let originals = self.selection.clone();
        self.clone_selection(DVec3::ZERO)?;
        let count = self.selection.len();
        if let Err(error) = change(self) {
            self.step_history(false)?;
            self.select(originals, SelectMode::Replace);
            return Err(error);
        }
        if let Some(document) = self.document.as_mut() {
            document.history.join_latest(2);
        }
        let noun = if count == 1 { "object" } else { "objects" };
        self.message = format!("Cloned and {verb} {count} {noun}");
        Ok(())
    }

    /// Hides the selected brushes and entities, as Hammer's Hide Selection does. Hidden
    /// objects leave the views and the selection until shown again. Undoable. Returns how
    /// many were hidden.
    pub fn hide_selection(&mut self) -> Result<usize, String> {
        if self.selection.is_empty() {
            return Err("nothing is selected".to_owned());
        }
        let (solids, entities) = Self::split_owners(self.selection.iter().copied());
        let count = solids.len() + entities.len();
        self.apply_edit(&Edit::SetHidden {
            solids,
            entities,
            hidden: true,
        })?;
        self.message = format!("Hid {count} objects");
        Ok(count)
    }

    /// Hides every brush and entity that is not selected, as Hammer's Hide Unselected does.
    /// Undoable. Returns how many were hidden.
    pub fn hide_unselected(&mut self) -> Result<usize, String> {
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let mut owners = Vec::new();
        if let Some(world) = vmf.world() {
            owners.extend(world.solids().filter_map(|solid| solid.id()).map(Owner::Solid));
        }
        owners.extend(vmf.entities().filter_map(Entity::id).map(Owner::Entity));
        owners.retain(|owner| !self.selection.contains(owner));
        let (solids, entities) = Self::split_owners(owners);
        let count = solids.len() + entities.len();
        if count == 0 {
            self.message = "Nothing to hide".to_owned();
            return Ok(0);
        }
        self.apply_edit(&Edit::SetHidden {
            solids,
            entities,
            hidden: true,
        })?;
        self.message = format!("Hid {count} objects");
        Ok(count)
    }

    /// Shows every brush and entity QuickHide hid again, as Hammer's Unhide QuickHide
    /// Objects does. Objects a VisGroup hides stay hidden. Undoable. Returns how many
    /// were shown.
    pub fn show_all_hidden(&mut self) -> Result<usize, String> {
        if self.document.is_none() {
            return Err("no map is open".to_owned());
        }
        let (solids, entities) = self.quick_hidden_ids();
        let count = solids.len() + entities.len();
        if count == 0 {
            self.message = "QuickHide hides no objects".to_owned();
            return Ok(0);
        }
        self.apply_edit(&Edit::SetHidden {
            solids,
            entities,
            hidden: false,
        })?;
        self.message = format!("Showed {count} hidden objects");
        Ok(count)
    }

    /// Splits owners into the ids of brushes and the ids of entities.
    fn split_owners(owners: impl IntoIterator<Item = Owner>) -> (Vec<u32>, Vec<u32>) {
        let mut solids = Vec::new();
        let mut entities = Vec::new();
        for owner in owners {
            match owner {
                Owner::Solid(id) => solids.push(id),
                Owner::Entity(id) => entities.push(id),
            }
        }
        (solids, entities)
    }

    /// Deletes the selected brushes and entities. Returns how many were removed.
    ///
    /// What stands last in the map is removed first, so nothing that is still to be
    /// removed has to move up, which keeps deleting a large selection quick.
    pub fn delete_selection(&mut self) -> Result<usize, String> {
        let edits = self.removal_edits()?;
        let count = edits.len();
        self.apply_edit(&Edit::Batch(edits))?;
        self.message = format!("Deleted {count} objects");
        Ok(count)
    }

    /// Removes in reverse document order, also when replacing the selection with an instance.
    fn removal_edits(&self) -> Result<Vec<Edit>, String> {
        if self.selection.is_empty() {
            return Err("nothing is selected".to_owned());
        }
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let mut placed: Vec<(Option<(usize, usize)>, Owner)> = self
            .selection
            .iter()
            .map(|owner| {
                let place = match *owner {
                    Owner::Solid(id) => vmf.solid_position(id),
                    Owner::Entity(id) => vmf.entity_position(id).map(|at| (at, usize::MAX)),
                };
                (place, *owner)
            })
            .collect();
        placed.sort_by_key(|(place, _)| std::cmp::Reverse(*place));
        let edits: Vec<Edit> = placed
            .into_iter()
            .map(|(_, owner)| match owner {
                Owner::Solid(solid) => Edit::RemoveSolid { solid },
                Owner::Entity(entity) => Edit::RemoveEntity { entity },
            })
            .collect();
        Ok(edits)
    }

    /// Creates a box brush in the world with the current material and selects it.
    /// Returns the new brush's id.
    pub fn create_block(&mut self, min: DVec3, max: DVec3) -> Result<u32, String> {
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let world_id = vmf.world().and_then(Entity::id).ok_or("the map has no world")?;
        let mut ids = IdAllocator::for_map(vmf);
        let solid = box_solid(min, max, &self.material, &mut ids).ok_or("the block has no volume")?;
        let id = solid.id().ok_or("the new block has no id")?;
        self.apply_edit(&Edit::AddSolid {
            entity: world_id,
            index: None,
            solid,
        })?;
        self.last_block = Bounds {
            min: min.min(max),
            max: min.max(max),
        };
        self.overlay.block = None;
        self.select([Owner::Solid(id)], SelectMode::Replace);
        self.message = format!("Created block {id}");
        Ok(id)
    }

    /// A point entity of the class `classname` at `origin`, not in the map: its id when one
    /// is given, the class, its FGD defaults (or zero angles without game data) and any
    /// extra keys. What [`Editor::create_entity`] adds to the map, and what the Entity
    /// tool shows before a click.
    fn point_entity(&self, id: Option<u32>, classname: &str, origin: DVec3, keys: &[(String, String)]) -> Entity {
        let classname = &*clean_text(classname.trim());
        let mut entity = Entity::default();
        if let Some(id) = id {
            entity.set("id", id.to_string());
        }
        entity.set("classname", classname);
        for (key, value) in self.class_defaults(classname) {
            entity.set(&key, value);
        }
        entity.set("origin", format_vec3(origin));
        for (key, value) in keys {
            entity.set(&clean_text(key), clean_text(value));
        }
        entity
    }

    /// Creates a point entity at `origin` with an id, the class, its FGD defaults (or zero
    /// angles without game data) and any extra keys, and selects it. Undoable. Returns the new entity's id.
    pub fn create_entity(&mut self, classname: &str, origin: DVec3, keys: &[(String, String)]) -> Result<u32, String> {
        let classname = &*clean_text(classname.trim());
        if classname.is_empty() {
            return Err("choose an entity class first".to_owned());
        }
        let vmf = &self.document.as_ref().ok_or("no map is open")?.vmf;
        let id = IdAllocator::for_map(vmf).object();
        let entity = self.point_entity(Some(id), classname, origin, keys);
        self.apply_edit(&Edit::AddEntity { index: None, entity })?;
        self.overlay.entity = None;
        self.select([Owner::Entity(id)], SelectMode::Replace);
        self.message = format!("Created {classname} {id}");
        Ok(id)
    }

    /// Creates an entity of the current class at the entity tool's marker.
    pub fn commit_entity(&mut self) -> Result<u32, String> {
        let origin = self
            .overlay
            .entity
            .ok_or("click in a 2D view to place the entity first")?;
        let classname = self.entity_class.clone();
        self.create_entity(&classname, origin, &self.entity_tool_keys())
    }

    /// Moves the entity tool's marker to a grid-snapped point in a 2D view. The axis
    /// the view looks along keeps the marker's previous value, so clicking in two views
    /// sets all three coordinates.
    pub fn place_entity_marker(&mut self, axis: Axis2D, point: DVec2) {
        let [horizontal, vertical, _] = axis.axes();
        let step = self.snap_step();
        let snapped = (point / step).round() * step;
        let mut marker = self.overlay.entity.unwrap_or(DVec3::ZERO);
        marker[horizontal] = snapped.x;
        marker[vertical] = snapped.y;
        self.overlay.entity = Some(marker);
    }

    /// Creates the block tool's current shape in its pending box.
    pub fn commit_block(&mut self) -> Result<u32, String> {
        let block = self.overlay.block.ok_or("draw a block in a view first")?;
        self.create_primitive(self.block_shape, block.min, block.max)
    }

    /// The box a block-tool drag between two snapped 2D corners describes. As in Hammer,
    /// its depth along the view's axis comes from the selection, or when nothing is
    /// selected, from the last brush selected or block created. `None` when it has no area.
    pub fn block_from_drag(&self, axis: Axis2D, a: DVec2, b: DVec2) -> Option<Bounds> {
        let [horizontal, vertical, _] = axis.axes();
        let depth = self.selection_block().unwrap_or(self.last_block);
        let mut min = depth.min;
        let mut max = depth.max;
        min[horizontal] = a.x.min(b.x);
        max[horizontal] = a.x.max(b.x);
        min[vertical] = a.y.min(b.y);
        max[vertical] = a.y.max(b.y);
        let bounds = Bounds { min, max };
        (bounds.size().min_element() > 0.0).then_some(bounds)
    }

    /// How far a block drawn on a surface in a 3D view reaches out of it along the world
    /// axis `axis`: as far as the selection is long there, or with nothing selected, the
    /// last brush selected or block created, which is where [`Editor::block_from_drag`]
    /// takes its depth from.
    pub fn block_reach(&self, axis: usize) -> f64 {
        self.selection_block().unwrap_or(self.last_block).size()[axis]
    }

    /// The selection's bounds, when it has volume along every axis, for new blocks to
    /// take their depth from.
    fn selection_block(&self) -> Option<Bounds> {
        let bounds = self.scene.selection_bounds();
        (!self.selection.is_empty() && !bounds.is_empty() && bounds.size().min_element() > 0.0).then_some(bounds)
    }

    pub fn change_grid(&mut self, factor: f64) {
        self.grid = (self.grid * factor).clamp(MIN_GRID, MAX_GRID);
    }

    /// The step drags and new points snap to: the grid while Snap to Grid is on and Alt
    /// is not held, as in Hammer, or half of it with half-grid snapping, and otherwise a
    /// step too fine to notice. Without a usable grid size, snapping goes to whole units.
    pub fn snap_step(&self) -> f64 {
        if !self.snap_to_grid || self.snap_suspended {
            return FREE_STEP;
        }
        let grid = if self.grid.is_finite() && self.grid > 0.0 { self.grid } else { 1.0 };
        if self.config.transform.half_grid_snap {
            grid * 0.5
        } else {
            grid
        }
    }

    /// Turns half-grid snapping on or off and saves the choice.
    pub fn toggle_half_grid_snap(&mut self) {
        let on = !self.config.transform.half_grid_snap;
        self.config.transform.half_grid_snap = on;
        self.message = format!("Half-grid snap {}", if on { "on" } else { "off" });
        self.save_config();
    }

    /// The grid the 3D views draw on brush faces: lines at the grid size, with the same
    /// highlighted and major lines as the 2D views, or none when Show 3D Grid is off.
    pub fn face_grid(&self) -> FaceGrid {
        if !self.show_grid_3d {
            return FaceGrid::default();
        }
        let style = crate::style::current();
        FaceGrid::new(self.grid, style.grid_highlight_every, style.grid_major_every)
    }

    /// Whether the 3D-first way of working is switched on as a whole: the transform
    /// gizmo, nudging with the arrow keys in the 3D view, and the 3D grid in new maps.
    /// It is not a setting of its own but what those three say together, so it can never
    /// disagree with them: with any one of them off, it is off.
    pub fn three_d_first(&self) -> bool {
        self.config.transform.gizmo && self.config.transform.arrow_nudge_3d && self.config.view.grid_3d_new_maps
    }

    /// Switches the 3D-first way of working on or off as a whole: the gizmo, the arrow
    /// nudge in the 3D view and the 3D grid, in new maps and in every map that is open
    /// now. Off is classic Hammer. A map opened later keeps the 3D grid it was saved
    /// with, and each of the three can still be changed by itself.
    pub fn set_three_d_first(&mut self, on: bool) {
        self.config.transform.gizmo = on;
        self.config.transform.arrow_nudge_3d = on;
        self.config.view.grid_3d_new_maps = on;
        self.show_grid_3d = on;
        for map in self.tabs.iter_mut().flatten() {
            map.show_grid_3d = on;
        }
        self.message = if on {
            "3D-first editing: the gizmo, the 3D grid and the arrow nudge in the 3D view are on".to_owned()
        } else {
            "Classic Hammer: the gizmo, the 3D grid and the arrow nudge in the 3D view are off".to_owned()
        };
        self.save_config();
    }

    /// Gives an untouched new map what the options say new maps start with. The first
    /// empty map is made before the saved options are read, so this runs once they are.
    pub fn adopt_new_map_options(&mut self) {
        if self.tab_is_blank() {
            self.show_grid_3d = self.config.view.grid_3d_new_maps;
        }
    }

    /// Shows or hides the grid on brush faces in the 3D views.
    pub fn toggle_grid_3d(&mut self) {
        self.show_grid_3d = !self.show_grid_3d;
        self.message = if self.show_grid_3d {
            format!("3D grid shown: lines every {} units on brush faces", self.grid)
        } else {
            "3D grid hidden".to_owned()
        };
    }

    /// The grid size the 2D views draw, or 0 when Show Grid is off.
    pub fn shown_grid(&self) -> f64 {
        if self.show_grid {
            self.grid
        } else {
            0.0
        }
    }

    /// Brings the prop model wireframes up to date with the map and `overlay` while they
    /// are turned on, and returns whether they are.
    pub fn refresh_model_wires(&mut self, overlay: &Overlay) -> bool {
        let shown = self.config.view.model_wireframes;
        if shown {
            self.model_wires.update(&self.scene, &self.models, overlay);
        }
        shown
    }

    /// Works out which objects the 2D views show while they show only what the 3D camera
    /// sees: what the first 3D view on show sees. Without that setting, a 3D view or the
    /// renderer, they show everything.
    pub fn refresh_seen_2d(&mut self) {
        self.seen_2d_asked = None;
        self.scene.hide_displacements_2d = !self.config.view.displacements_2d;
        let slot = self
            .first_showing(|mode| mode.camera_style().is_some())
            .filter(|_| self.config.view.only_seen_2d);
        let (Some(slot), Some(gpu)) = (slot, self.gpu.as_ref()) else {
            self.scene.only_2d = None;
            return;
        };
        let size = self.slot_pixels(slot);
        let stamp = gpu.seen_stamp(slot);
        self.seen_2d_asked = Some((slot, stamp));
        let mut hasher = DefaultHasher::new();
        (slot, stamp, size, self.scene.geometry_generation, self.scene.selection_generation).hash(&mut hasher);
        let camera = &self.camera;
        for value in [camera.position.x, camera.position.y, camera.position.z, camera.yaw, camera.pitch, camera.fov, camera.far] {
            value.to_bits().hash(&mut hasher);
        }
        let input = hasher.finish();
        if self.scene.only_2d.as_ref().is_some_and(|seen| seen.input == input) {
            return;
        }
        let shown = gpu.seen_mask(slot, &self.scene, &self.camera, size);
        self.scene.only_2d = Some(Seen2D::new(input, self.scene.geometry_generation, shown));
    }

    /// Whether the 3D view has been drawn since [`Self::refresh_seen_2d`] asked what it
    /// sees, so the 2D views should be drawn again with the newer answer.
    pub fn seen_2d_outdated(&self) -> bool {
        self.seen_2d_asked
            .zip(self.gpu.as_ref())
            .is_some_and(|((slot, stamp), gpu)| gpu.seen_stamp(slot) != stamp)
    }

    /// Fits the whole map into the three 2D views.
    pub fn fit_2d(&mut self) {
        for index in 0..self.views.len() {
            let rect = self.view_rect(index);
            self.views[index].fit(&self.scene.bounds, rect);
        }
    }

    /// The rectangle of the viewport showing a 2D view, or of some viewport when none
    /// shows it.
    fn view_rect(&self, view_index: usize) -> Rect {
        self.first_showing(|mode| mode.view_index() == Some(view_index))
            .and_then(|slot| self.slot_rect(slot))
            .or_else(|| self.viewport_rects.iter().flatten().next().copied())
            .unwrap_or(self.viewport_area)
    }

    /// The lowest-numbered viewport slot on show whose view type passes `wanted`. While a
    /// viewport is maximized it is the only one on show.
    fn first_showing(&self, wanted: impl Fn(ViewMode) -> bool) -> Option<usize> {
        (0..SLOTS).find(|slot| self.viewport_rects[*slot].is_some() && wanted(self.layout.mode(*slot)))
    }

    /// Where a viewport slot lies in the window, or `None` while it is not on show.
    pub fn slot_rect(&self, slot: usize) -> Option<Rect> {
        self.viewport_rects.get(slot).copied().flatten()
    }

    /// Where every viewport slot on show lies in the window.
    pub fn slot_rects(&self) -> [Option<Rect>; SLOTS] {
        self.viewport_rects
    }

    /// The part of the window the viewports share.
    pub fn viewport_area(&self) -> Rect {
        self.viewport_area
    }

    /// The viewport slot a screenshot or input target refers to: `camera` is the first
    /// 3D slot on show, `top`, `front` and `side` the first one showing that view.
    pub fn slot_for(&self, target: ShotTarget) -> Result<usize, String> {
        let (name, slot) = match target {
            ShotTarget::All => return Err("pick one viewport: camera, top, front or side".to_owned()),
            ShotTarget::Camera => ("camera", self.first_showing(|mode| mode.camera_style().is_some())),
            ShotTarget::Top => ("top", self.first_showing(|mode| mode == ViewMode::Top)),
            ShotTarget::Front => ("front", self.first_showing(|mode| mode == ViewMode::Front)),
            ShotTarget::Side => ("side", self.first_showing(|mode| mode == ViewMode::Side)),
        };
        slot.ok_or_else(|| format!("no viewport currently shows the {name} view"))
    }

    /// Fits the map into the 2D views, and puts the 3D camera where the map was saved
    /// from, or at the origin with level angles when the map holds no camera.
    fn frame_map(&mut self) {
        self.fit_2d();
        let saved = self.document.as_ref().and_then(|document| document.vmf.active_camera());
        match saved {
            Some(camera) => self.camera.set_view(camera.position, camera.look),
            None => self.camera.go_to_origin(),
        }
    }

    /// Moves the 3D camera back until the whole map is in view.
    pub fn fit_3d(&mut self) {
        self.camera.look_at(&self.scene.bounds);
    }

    /// Mounts a game folder, the one holding `gameinfo.txt`, so materials show their
    /// textures. Returns how many search paths were mounted.
    pub fn set_game_dir(&mut self, game_dir: &Path) -> Result<usize, String> {
        let mounts = self.mount_game(game_dir)?;
        self.load_game_fgd();
        self.reload_texture_lights();
        self.rebuild_scene();
        self.message = format!("Using the game in {} ({mounts} content folders and archives)", game_dir.display());
        let filesystem = self.materials.as_ref().map(Materials::shared_filesystem);
        if filesystem.is_some_and(|filesystem| filesystem.engine_missing()) {
            self.message.push_str(&base_game_missing(game_dir));
        }
        Ok(mounts)
    }

    /// Builds the game's file system and drops everything loaded from the one before.
    fn mount_game(&mut self, game_dir: &Path) -> Result<usize, String> {
        let skipped = self.config.unmounted_games.clone();
        let filesystem = GameFs::with_steam(game_dir, &self.config.steam_dirs(), &|name| {
            !skipped.iter().any(|skip| skip.eq_ignore_ascii_case(name))
        })
        .map_err(|error| error.to_string())?;
        let mounts = filesystem.mounts().len();
        self.instances.set_instance_folders(filesystem.instance_folders());
        self.tool_roots = mallet_content::steam::tool_roots(game_dir, &self.config.steam_dirs());
        self.game_fgd = default_fgd(game_dir, &fgd_folders(game_dir, &self.tool_roots));
        let materials = Materials::new(filesystem);
        self.content_watch = Some(ContentWatch::start(&materials.shared_filesystem()));
        self.particles.forget();
        self.materials = Some(materials);
        self.models.clear();
        self.model_loads = ModelLoads::default();
        self.decal_sizes.clear();
        self.model_errors.clear();
        self.model_details.clear();
        self.material_list = None;
        self.model_list = None;
        self.particle_preview = None;
        if let Some(gpu) = &mut self.gpu {
            gpu.clear_textures();
        }
        Ok(mounts)
    }

    /// Mounts addons installed while Mallet runs, such as a freshly ported map's content,
    /// so their models and materials show without a restart. The entity classes stay as
    /// they are. Returns the names of the new folders, empty when there were none.
    pub fn take_added_content(&mut self) -> Vec<String> {
        let Some(watch) = &self.content_watch else {
            return Vec::new();
        };
        let added = watch.take_added();
        let Some(game_dir) = self.game_dir().map(Path::to_owned).filter(|_| !added.is_empty()) else {
            return Vec::new();
        };
        let names: Vec<String> = added
            .iter()
            .filter_map(|folder| folder.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        if let Err(error) = self.mount_game(&game_dir) {
            self.message = format!("Could not load the newly installed addons: {error}");
            return Vec::new();
        }
        self.reload_texture_lights();
        self.rebuild_scene();
        self.message = format!("Mounted new content: {}", names.join(", "));
        names
    }

    /// Takes in the game files changed since the last call: the materials and models that
    /// use them are read again and the camera view loads them again. Returns what the
    /// window must refresh of its own.
    pub fn take_content_changes(&mut self) -> ContentRefresh {
        let Some(watch) = &self.content_watch else {
            return ContentRefresh::default();
        };
        let changes = watch.take();
        if changes.is_empty() {
            return ContentRefresh::default();
        }
        if changes.materials_listed {
            self.material_list = None;
        }
        if changes.models_listed {
            self.model_list = None;
        }
        let models = changed_models(&changes.files);
        let mut rebuild = self.forget_models(&models);
        let materials = self.forget_changed_materials(&changes.files, &mut rebuild);
        if rebuild {
            self.rebuild_scene();
        }
        if changes.files.iter().any(|path| path.starts_with("particles/") || path.ends_with("_particles.txt")) {
            self.particles.forget();
        }
        let scripts = changes.files.iter().any(|path| is_sound_script(path));
        if scripts {
            self.sound.reload_scripts();
        }
        let mut skies: Vec<String> = changes
            .files
            .iter()
            .filter(|path| path.starts_with("materials/skybox/"))
            .cloned()
            .collect();
        skies.sort();
        let reloaded = materials.len() + models.len();
        if reloaded > 0 {
            self.message = match (materials.as_slice(), models.as_slice()) {
                ([only], []) | ([], [only]) => format!("Reloaded {only}"),
                (materials, []) => format!("Reloaded {} materials", materials.len()),
                ([], models) => format!("Reloaded {} models", models.len()),
                (materials, models) => format!("Reloaded {} materials and {} models", materials.len(), models.len()),
            };
        } else if scripts {
            self.message = "Reloaded the sound scripts".to_owned();
        }
        ContentRefresh {
            materials,
            models,
            materials_listed: changes.materials_listed,
            models_listed: changes.models_listed,
            skies,
        }
    }

    /// Drops the loaded copies of `models`, such as `models/props/crate.mdl`, so they load
    /// again. Returns whether the map uses any of them.
    fn forget_models(&mut self, models: &[String]) -> bool {
        if models.is_empty() {
            return false;
        }
        let changed = |key: &str| models.binary_search_by(|model| model.as_str().cmp(split_variant_key(key).0)).is_ok();
        let forgotten = self.models.forget(changed);
        self.model_errors.retain(|key, _| !changed(key));
        self.model_details.retain(|key, _| !changed(key));
        if let Some(gpu) = &mut self.gpu {
            gpu.forget_models(models);
        }
        forgotten
    }

    /// Reads again the materials that use the changed `files`. Returns their keys, such as
    /// `brick/brickwall001a`, and sets `rebuild` when decals the map places changed size.
    fn forget_changed_materials(&mut self, files: &HashSet<String>, rebuild: &mut bool) -> Vec<String> {
        let Some(materials) = self.materials.as_mut() else {
            return Vec::new();
        };
        if !files.iter().any(|path| path.starts_with("materials/")) {
            return Vec::new();
        }
        let forgotten = materials.forget_changed(files);
        if let Some(gpu) = &mut self.gpu {
            gpu.reload_changed(files, materials);
        }
        let mut changed_materials: Vec<String> = files
            .iter()
            .filter_map(|path| {
                let path = path.strip_prefix("materials/")?;
                path.strip_suffix(".vmt").or_else(|| path.strip_suffix(".vtf"))
            })
            .map(str::to_owned)
            .chain(forgotten)
            .collect();
        changed_materials.sort();
        changed_materials.dedup();
        let decals_before = self.decal_sizes.len();
        self.decal_sizes.retain(|key, _| {
            let key = key.strip_prefix(crate::rope::SIZE_PREFIX).unwrap_or(key);
            let key = key.strip_prefix("materials/").unwrap_or(key);
            let key = key.strip_suffix(".vmt").unwrap_or(key);
            changed_materials.binary_search_by(|changed| changed.as_str().cmp(key)).is_err()
        });
        *rebuild |= self.decal_sizes.len() != decals_before;
        changed_materials
    }

    /// Pans every 2D view so a point is in its middle, keeping the zoom.
    pub fn center_2d_on(&mut self, point: DVec3) {
        for view in &mut self.views {
            view.center = view.axis.project(point);
        }
    }

    /// Mounts a game folder and remembers it. Another game's FGD choice would not fit,
    /// so the new game uses its own FGD.
    pub fn choose_game(&mut self, game_dir: &Path) -> Result<usize, String> {
        let another = self.config.game_dir.as_deref().is_some_and(|chosen| chosen != game_dir);
        let mounts = self.set_game_dir(game_dir)?;
        self.config.game_dir = Some(game_dir.to_owned());
        self.config.fgds.clear();
        if another {
            self.game_changes += 1;
            self.config.texture_browser_view.clear_search();
            self.config.model_browser_view.clear_search();
            self.config.soundscape_browser_view.clear_search();
            self.config.sound_browser_view.clear_search();
            self.config.particle_browser_view.clear_search();
        }
        self.save_config();
        Ok(mounts)
    }

    /// Reads entity classes from FGD files and remembers the choice; an empty list goes
    /// back to the game's default FGD.
    pub fn choose_fgds(&mut self, paths: Vec<PathBuf>) -> Result<usize, String> {
        let count = if paths.is_empty() {
            self.load_game_fgd();
            self.rebuild_scene();
            self.game_data.as_ref().map_or(0, |data| data.len())
        } else {
            self.set_fgds(&paths)?
        };
        self.config.fgds = paths;
        self.save_config();
        Ok(count)
    }

    /// The FGD files entity classes are read from, in order: the chosen ones, or the
    /// game's default FGD when none are chosen.
    pub fn fgd_list(&self) -> Vec<PathBuf> {
        if self.config.fgds.is_empty() {
            self.game_fgd.clone().into_iter().collect()
        } else {
            self.config.fgds.clone()
        }
    }

    /// Adds FGD files after the ones already read, so their classes join the game's
    /// rather than replace them, and remembers the list. Files already in it are skipped.
    pub fn add_fgds(&mut self, paths: Vec<PathBuf>) -> Result<usize, String> {
        let mut list = self.fgd_list();
        for path in paths {
            if !list.iter().any(|known| same_file(known, &path)) {
                list.push(path);
            }
        }
        self.choose_fgds(list)
    }

    /// Stops reading one FGD file of the list. Removing the last one, or every one but
    /// the game's default, goes back to the default.
    pub fn remove_fgd(&mut self, index: usize) -> Result<usize, String> {
        let mut list = self.fgd_list();
        if index >= list.len() {
            return Err(format!("There is no FGD file number {}", index + 1));
        }
        list.remove(index);
        let default = self.game_fgd.clone();
        let only_default = match (list.as_slice(), &default) {
            ([one], Some(default)) => same_file(one, default),
            _ => false,
        };
        if only_default {
            list.clear();
        }
        self.choose_fgds(list)
    }

    /// Puts a map at the top of File > Recent Maps and saves the list.
    pub fn remember_map(&mut self, path: &Path) {
        self.config.remember_map(path);
        self.save_config();
    }

    /// Switches the 3D gizmo to its next mode and the 2D views' handles to match, then
    /// saves the choice.
    pub fn cycle_gizmo_mode(&mut self) {
        let mode = self.config.transform.gizmo_mode.next();
        self.config.transform.gizmo_mode = mode;
        self.overlay.handle_mode = crate::transform::HandleMode::for_gizmo(mode);
        self.message = format!("Gizmo: {}", mode.label());
        self.save_config();
    }

    /// Switches the 3D gizmo between the world's axes and the selection's own, then saves
    /// the choice.
    pub fn toggle_gizmo_space(&mut self) {
        let space = self.config.transform.gizmo_space.other();
        self.config.transform.gizmo_space = space;
        self.message = match space {
            crate::transform::GizmoSpace::World => "Gizmo follows the world's axes".to_owned(),
            crate::transform::GizmoSpace::Local => "Gizmo follows the selection's own axes".to_owned(),
        };
        self.save_config();
    }

    /// Switches the 3D gizmo between moving and scaling, as a click on the selection does,
    /// then saves the choice. From rotating it goes to moving.
    pub fn toggle_gizmo_scale(&mut self) {
        let mode = match self.config.transform.gizmo_mode {
            crate::transform::GizmoMode::Move => crate::transform::GizmoMode::Scale,
            crate::transform::GizmoMode::Scale | crate::transform::GizmoMode::Rotate => crate::transform::GizmoMode::Move,
        };
        self.config.transform.gizmo_mode = mode;
        self.message = format!("Gizmo: {}", mode.label());
        self.save_config();
    }

    /// Writes the settings, reporting a failure in the status bar.
    pub fn save_config(&mut self) {
        if let Err(error) = self.config.save() {
            self.message = format!("Could not save settings: {error}");
        }
    }

    /// Reads entity classes from FGD files instead of the game's default FGD. Returns
    /// how many classes were read.
    pub fn set_fgds(&mut self, paths: &[PathBuf]) -> Result<usize, String> {
        let data = match GameData::load_with_includes(paths, &self.fgd_folders()) {
            Ok(data) => data,
            Err(error) => {
                self.fgd_error = Some(error.clone());
                return Err(error);
            }
        };
        self.fgd_error = None;
        let count = data.len();
        self.message = match missing_includes_note(&data) {
            Some(note) => format!("Read {count} entity classes. {note}"),
            None => format!("Read {count} entity classes"),
        };
        self.game_data = Some(Arc::new(data));
        self.rebuild_scene();
        Ok(count)
    }

    /// Reads the mounted game's own FGD, the one used when no other is chosen. A game
    /// without one has no entity classes; one that cannot be read says why in Options.
    fn load_game_fgd(&mut self) {
        self.fgd_error = None;
        self.game_data = None;
        let Some(fgd) = self.game_fgd.clone() else {
            return;
        };
        match GameData::load_with_includes(&[fgd], &self.fgd_folders()) {
            Ok(data) => self.game_data = Some(Arc::new(data)),
            Err(error) => self.fgd_error = Some(error),
        }
    }

    /// The folders FGD files are looked for in: the game folder, then the `bin` folder of
    /// each install its tools can come from.
    pub fn fgd_folders(&self) -> Vec<PathBuf> {
        self.game_dir()
            .map(|game_dir| fgd_folders(game_dir, &self.tool_roots))
            .unwrap_or_default()
    }

    /// Starts loading every prop model the map uses that is not loaded or on its way yet,
    /// on background threads, and waits a moment for them. A few models, as an edit brings,
    /// are nearly always there by then; those of a whole map that are not follow later,
    /// through [`Editor::take_loaded_models`], and their props show as boxes until then.
    fn ensure_models<'a>(&mut self, entities: impl Iterator<Item = &'a Entity>) {
        let Some(materials) = &self.materials else {
            return;
        };
        let game_data = self.game_data.as_deref();
        let mut missing: Vec<String> = entities
            .filter_map(|entity| entity_model_key(entity, game_data.and_then(|data| data.class(entity.classname()))))
            .filter(|key| !self.models.contains_key(key) && !self.models.is_loading(key))
            .collect();
        missing.sort();
        missing.dedup();
        if missing.is_empty() {
            return;
        }
        let hold = if missing.len() <= FEW_MODELS { FEW_MODELS_HOLD } else { MODELS_HOLD };
        let deadline = Instant::now() + hold;
        self.model_loads.start(missing.clone(), &materials.loader(), &mut self.models);
        while missing.iter().any(|key| self.models.is_loading(key)) {
            let Some((key, loaded)) = self.model_loads.next(&self.models, deadline) else {
                break;
            };
            self.keep_model(key, loaded);
        }
    }

    /// Keeps what loading the model `key` gave.
    fn keep_model(&mut self, key: String, loaded: LoadedModel) {
        match loaded {
            Ok((model, details)) => {
                self.model_details.insert(key.clone(), Arc::new(details));
                self.models.insert(key, Some(Arc::new(model)));
            }
            Err(error) => {
                self.model_errors.insert(key.clone(), error);
                self.models.insert(key, None);
            }
        }
    }

    /// Takes in the models that background threads have loaded since the last call and
    /// shows them on the props that waited for them. Nothing is put into the scene while
    /// a drag or a paste is moving the selection, so what is being placed keeps its
    /// shape, nor sooner after the last time than a large map can be redrawn. Returns
    /// whether props of the open map changed.
    pub fn take_loaded_models(&mut self) -> bool {
        while let Some((key, loaded)) = self.model_loads.next(&self.models, Instant::now()) {
            self.keep_model(key, loaded);
        }
        let due = self.models.loading() == 0 || Instant::now() >= self.models_shown_next;
        let shown = due && self.show_loaded_models();
        if shown {
            self.models_shown_next = Instant::now() + MODELS_SHOW_INTERVAL;
        }
        shown
    }

    /// Puts off showing the next models by what drawing the last ones took, `cost`, so the
    /// lighting preview of a large map does not spend all its time on props that arrive.
    pub fn pace_loaded_models(&mut self, cost: Duration) {
        let pause = (cost * MODELS_COST_FACTOR).clamp(MODELS_SHOW_INTERVAL, MAX_MODELS_SHOW_INTERVAL);
        self.models_shown_next = self.models_shown_next.max(Instant::now() + pause);
    }

    /// Shows the models that have arrived on the props of the open map that waited for
    /// them. Returns whether there were any.
    fn show_loaded_models(&mut self) -> bool {
        let placing = self.overlay.transform.is_some() || self.paste_placing.is_some();
        !placing && self.scene.show_models(&self.models)
    }

    /// Loads the models that the selected props still wait for, ahead of all others, and
    /// shows them, so what works on the selection has the props' real shapes.
    pub fn finish_selected_models(&mut self) {
        let keys = self.selected_awaited_models();
        self.finish_models(keys.into_iter().collect());
        self.scene.show_models(&self.models);
    }

    /// Does what [`Editor::finish_selected_models`] does when at most `most` models are
    /// missing. Returns how many the selection still waits for.
    pub fn finish_few_selected_models(&mut self, most: usize) -> usize {
        let missing = self.selected_awaited_models().len();
        if missing > most {
            return missing;
        }
        self.finish_selected_models();
        0
    }

    /// The models the selected props still wait for, by their keys.
    fn selected_awaited_models(&self) -> BTreeSet<String> {
        let selected = self.scene.meshes.iter().filter(|mesh| mesh.selected);
        selected.filter_map(WireMesh::awaited_model).map(str::to_owned).collect()
    }

    /// Loads the models that copied props still wait for, ahead of all others, so a paste
    /// rests on a surface by the props' real shapes.
    fn finish_copied_models(&mut self) {
        let game_data = self.game_data.as_deref();
        let class = |entity: &Entity| game_data.and_then(|data| data.class(entity.classname()));
        let entities = self.clipboard.entities.iter();
        let keys = entities.filter_map(|entity| entity_model_key(entity, class(entity))).collect();
        self.finish_models(keys);
    }

    /// Loads those of the models `keys` that are still on their way and waits for them.
    fn finish_models(&mut self, mut keys: Vec<String>) {
        let Some(materials) = &self.materials else {
            return;
        };
        keys.retain(|key| self.models.is_loading(key));
        keys.sort();
        keys.dedup();
        let loaded = model_loading::load_now(&keys, &materials.loader());
        for (key, loaded) in keys.into_iter().zip(loaded) {
            self.keep_model(key, loaded);
        }
    }

    /// Looks up the size of one decal texture, as [`Editor::ensure_decal_sizes`] does for
    /// the textures of the map's decals, so a decal can be shown with it before the map
    /// has one.
    pub(crate) fn ensure_decal_size(&mut self, material: &str) {
        let key = decal_key(material);
        if key.is_empty() || self.decal_sizes.contains_key(&key) {
            return;
        }
        let Some(materials) = &mut self.materials else {
            return;
        };
        let size = materials
            .materials(&[key.as_str()])
            .pop()
            .and_then(|material| picture_size(&material, f64::from(material.decal_scale)));
        self.decal_sizes.insert(key, size);
    }

    /// Looks up the size of every decal texture in the map that has not been seen yet,
    /// so the scene can draw each `infodecal` as large as the game does: the texture's
    /// size times the material's `$decalscale`. Rope textures are looked up as well,
    /// in texels, so a rope's texture repeats along it as often as in the game.
    fn ensure_decal_sizes<'a>(&mut self, entities: impl Iterator<Item = &'a Entity>) {
        let Some(materials) = &mut self.materials else {
            return;
        };
        let mut missing: Vec<String> = entities
            .filter_map(|entity| {
                if crate::rope::is_rope(entity) {
                    return Some(crate::rope::size_key(&crate::rope::material(entity)));
                }
                let decal = entity.classname().eq_ignore_ascii_case(DECAL_CLASS);
                entity.get("texture").filter(|_| decal).map(decal_key)
            })
            .filter(|key| !key.is_empty() && !self.decal_sizes.contains_key(key))
            .collect();
        missing.sort();
        missing.dedup();
        if missing.is_empty() {
            return;
        }
        let names: Vec<&str> = missing
            .iter()
            .map(|key| key.strip_prefix(crate::rope::SIZE_PREFIX).unwrap_or(key))
            .collect();
        let sizes: Vec<Option<DVec2>> = materials
            .materials(&names)
            .iter()
            .zip(&missing)
            .map(|(material, key)| {
                let rope = key.starts_with(crate::rope::SIZE_PREFIX);
                let scale = if rope { 1.0 } else { f64::from(material.decal_scale) };
                picture_size(material, scale)
            })
            .collect();
        self.decal_sizes.extend(missing.into_iter().zip(sizes));
    }

    /// The mounted game folder, if any.
    pub fn game_dir(&self) -> Option<&Path> {
        self.materials
            .as_ref()
            .map(|materials| materials.filesystem().game_dir())
    }

    /// The size in physical pixels of a viewport slot, or one pixel while it is not on
    /// show.
    pub fn slot_pixels(&self, slot: usize) -> [u32; 2] {
        let size = self.slot_size(slot) * self.pixels_per_point;
        [size.x.round().max(1.0) as u32, size.y.round().max(1.0) as u32]
    }

    /// The size in layout points of a viewport slot, or nothing while it is not on show.
    fn slot_size(&self, slot: usize) -> Vec2 {
        self.slot_rect(slot).map_or(Vec2::ZERO, |rect| rect.size())
    }

    /// Records the part of the window the viewports share and places them in it. A map
    /// opened before the first layout is framed again once the real viewport sizes are
    /// known.
    pub fn set_viewport_area(&mut self, area: Rect, pixels_per_point: f32) {
        self.viewport_area = area;
        self.pixels_per_point = pixels_per_point;
        self.place_viewports();
        if self.refit_on_layout {
            self.refit_on_layout = false;
            self.frame_map();
        }
    }

    /// Works out where each viewport slot lies from the layout, giving the whole area to
    /// a maximized one. A maximized slot that is closed, or is the only one on show
    /// anyway, is no longer maximized.
    pub fn place_viewports(&mut self) {
        let mut rects = self.layout.rects(self.viewport_area, VIEWPORT_GAP);
        let shown = rects.iter().flatten().count();
        self.maximized = self.maximized.filter(|slot| shown > 1 && rects.get(*slot).is_some_and(Option::is_some));
        if let Some(slot) = self.maximized {
            rects = [None; SLOTS];
            rects[slot] = Some(self.viewport_area);
        }
        self.viewport_rects = rects;
        if self.slot_rect(self.active_slot).is_none() {
            self.active_slot = (0..SLOTS).find(|slot| rects[*slot].is_some()).unwrap_or(0);
        }
    }

    /// Keeps the layout as the one Mallet starts with next time. An agent's own layout is
    /// never kept.
    pub fn save_layout(&mut self) {
        if self.in_agent_view() || self.config.interface.viewports == self.layout {
            return;
        }
        self.config.interface.viewports = self.layout.clone();
        self.save_config();
    }

    /// A point in a window screenshot, in pixels, as a point in the window.
    pub fn window_point(&self, at: DVec2) -> Pos2 {
        let scale = self.pixels_per_point.max(0.1);
        Pos2::new(at.x as f32 / scale, at.y as f32 / scale)
    }

    /// Converts a viewport position to a window position. In the 2D views `point` is in
    /// world units on the view's two axes; in the camera view it is pixels from the
    /// viewport's top-left corner.
    pub fn viewport_point(&self, target: ShotTarget, point: DVec2) -> Result<Pos2, String> {
        let slot = self.slot_for(target)?;
        let rect = self.slot_rect(slot).ok_or("that viewport is not on show")?;
        Ok(match self.layout.mode(slot).view_index() {
            None => rect.min + Vec2::new(point.x as f32, point.y as f32),
            Some(view) => self.views[view].to_screen(rect, point),
        })
    }

    /// Renders viewports offscreen at their on-screen size and encodes them as PNG.
    ///
    /// Uses the GPU renderer the window uses once it exists, so screenshots match the
    /// window, and the CPU drawing code before that. Neither needs the window to be
    /// visible. Viewport labels are left out.
    ///
    /// The picture is `share` of the viewports' on-screen size across, from a tenth to
    /// the whole.
    pub fn render_png(&mut self, target: ShotTarget, share: f32) -> Result<Vec<u8>, String> {
        let share = share.clamp(0.1, 1.0);
        if target != ShotTarget::All {
            let slot = self.slot_for(target)?;
            let (canvas, scale) = self.render_any(slot)?;
            if scale * share == 1.0 {
                return canvas.encode_png();
            }
            let size = self.slot_size(slot) * share;
            let mut scaled = canvas_for(size)?;
            scaled.draw_canvas_scaled(&canvas, 0.0, 0.0, scale * share);
            return scaled.encode_png();
        }
        let area = self.viewport_area;
        let mut canvas = canvas_for(area.size() * share)?;
        canvas.fill_all(GAP_COLOR);
        for (index, rect) in self.viewport_rects.into_iter().enumerate() {
            let Some(rect) = rect else { continue };
            let offset = (rect.min - area.min) * share;
            let (image, scale) = self.render_any(index)?;
            canvas.draw_canvas_scaled(&image, offset.x.round(), offset.y.round(), scale * share);
        }
        canvas.encode_png()
    }

    /// Renders one viewport, on the GPU when possible, and returns it with the scale that
    /// brings it to layout-point size.
    fn render_any(&mut self, slot: usize) -> Result<(PixmapCanvas, f32), String> {
        let mode = self.layout.mode(slot);
        let gpu_image = match (mode.camera_style(), mode.view_index()) {
            (Some(style), _) => self
                .render_camera_gpu(slot, style)
                .map(|image| (image, 1.0 / self.pixels_per_point)),
            (None, Some(view)) => self.render_view_gpu(slot, view).map(|image| (image, 1.0)),
            (None, None) => None,
        };
        match gpu_image {
            Some(image) => Ok(image),
            None => Ok((self.render_viewport(slot)?, 1.0)),
        }
    }

    /// Renders a 2D view on the GPU at layout-point size, with its handles and marquee
    /// drawn on top, and reads it back.
    fn render_view_gpu(&mut self, slot: usize, view: usize) -> Option<PixmapCanvas> {
        self.refresh_seen_2d();
        let overlay = self.display_overlay();
        let points = self.slot_size(slot);
        let pixels = [points.x.round().max(1.0) as u32, points.y.round().max(1.0) as u32];
        let grid = self.shown_grid();
        let wires = self.refresh_model_wires(&overlay).then_some(&self.model_wires);
        let gpu = self.gpu.as_mut()?;
        gpu.render_2d(
            slot,
            &self.views[view],
            points,
            pixels,
            &self.scene,
            &overlay,
            grid,
            wires,
        );
        let (width, height, rgba) = gpu.read_pixels(slot)?;
        let mut canvas = PixmapCanvas::from_rgba(width, height, rgba)?;
        let local = Rect::from_min_size(Pos2::ZERO, points);
        self.views[view].draw_overlay(&mut canvas, local, &overlay, false);
        Some(canvas)
    }

    /// Runs `pick` with what the 3D view in `slot` draws, so a click there picks only what
    /// can be seen. The wireframe view, and any view before the renderer is ready, sees
    /// everything.
    fn with_sight<T>(&self, slot: usize, pick: impl FnOnce(&Sight) -> T) -> T {
        let shaded = self
            .layout
            .mode(slot)
            .camera_style()
            .is_some_and(|style| style != CameraStyle::Wireframe);
        let Some(gpu) = self.gpu.as_ref().filter(|_| shaded) else {
            return pick(&Sight::EVERYTHING);
        };
        let filter = self.view_filter();
        let draws = |material: Option<&str>| gpu.draws_material(material, filter);
        let behind = |material: &str| gpu.draws_behind(material, filter);
        pick(&Sight {
            draws: &draws,
            helpers: filter.helpers,
            fade_eye: filter.prop_fades.then_some(self.camera.position),
            behind: &behind,
        })
    }

    /// The object a ray from the 3D view in `slot` picks, among what that view draws.
    pub fn pick_ray_in(&self, slot: usize, origin: DVec3, direction: DVec3) -> Option<Owner> {
        if !self.effects_hit(origin, direction).is_empty() {
            return self.pick_ray_all_in(slot, origin, direction).first().map(|(owner, _)| *owner);
        }
        let solids = self.solid_picks();
        self.with_sight(slot, |sight| self.scene.pick_ray_seen(origin, direction, &self.models, solids, sight))
    }

    /// Every object a ray from the 3D view in `slot` hits among what that view draws,
    /// nearest first, as [`Scene::pick_ray_all`] gives them.
    pub fn pick_ray_all_in(&self, slot: usize, origin: DVec3, direction: DVec3) -> Vec<(Owner, f64)> {
        let solids = self.solid_picks();
        let mut hits =
            self.with_sight(slot, |sight| self.scene.pick_ray_all(origin, direction, &self.models, solids, sight));
        for (owner, distance) in self.effects_hit(origin, direction) {
            if hits.iter().all(|(hit, _)| *hit != owner) {
                let place = hits.partition_point(|(_, other)| *other < distance);
                hits.insert(place, (owner, distance));
            }
        }
        hits
    }

    /// The entities whose particle effects a ray passes through the thick of, nearest
    /// first.
    fn effects_hit(&self, origin: DVec3, direction: DVec3) -> Vec<(Owner, f64)> {
        let hits = self.gpu.as_ref().map(|gpu| gpu.particles_hit(&self.scene, origin, direction));
        hits.unwrap_or_default().into_iter().map(|(entity, distance)| (Owner::Entity(entity), distance)).collect()
    }

    /// The brush face a ray from the 3D view in `slot` hits first among what that view
    /// draws, for the texture tool.
    pub fn pick_face_in(&self, slot: usize, origin: DVec3, direction: DVec3) -> Option<FaceHit> {
        self.with_sight(slot, |sight| self.scene.pick_face_seen(origin, direction, &self.models, sight))
    }

    /// What a ray from the 3D view in `slot` lands on first among what that view draws
    /// and `wanted` lets count, as [`Scene::landing`] finds it: a brush face, a prop,
    /// what an instance places or the box of another entity.
    pub fn landing_in(
        &self,
        slot: usize,
        origin: DVec3,
        direction: DVec3,
        wanted: impl Fn(&WireMesh) -> bool,
    ) -> Option<Landing> {
        self.with_sight(slot, |sight| {
            self.scene.landing(origin, direction, &self.models, sight, wanted)
        })
    }

    /// The brush face a ray from the 3D view in `slot` meets first among the faces that
    /// view draws, the faces instances place among them, for tools that work on a face:
    /// the Block tool draws on it and the Clip tool draws its line on it. A hidden tool,
    /// nodraw or sky face lets the ray through to what shows behind it.
    pub fn face_under(&self, slot: usize, origin: DVec3, direction: DVec3) -> Option<FaceUnder> {
        self.with_sight(slot, |sight| {
            let hit = self.scene.surface_seen(origin, direction, sight, |_| true)?;
            Some(FaceUnder {
                point: hit.point,
                normal: hit.normal,
                flat: hit.face.normal,
            })
        })
    }

    /// What the 3D views draw besides the map as the game shows it, from the toolbar's
    /// toggles.
    pub fn view_filter(&self) -> ViewFilter {
        ViewFilter {
            tool_textures: self.config.view.tool_textures,
            helpers: self.config.view.helpers,
            nodraw: self.config.view.nodraw,
            sky_textures: self.config.view.sky_textures,
            skybox_3d: self.config.view.skybox_3d,
            prop_fades: self.config.view.prop_fades,
            model_lods: self.config.view.model_lods,
            instances_hide_glows: self.config.view.instances_hide_glows,
            one_sided_props: self.config.view.one_sided_props,
            particles: self.config.view.particles,
            water: self.config.view.water_reflections,
            occlusion: self.config.view.occlusion_culling,
            brush_cells: self.config.view.occlusion_culling && self.config.view.only_seen_2d,
            shade: (self.config.view.shade_strength() * 100.0).round() as u8,
            grid: self.face_grid(),
        }
    }

    /// Whether the latest screenshot of `target` shows a 3D view before all its textures
    /// or models were loaded, all its light was worked out or it was known what is hidden.
    pub fn picture_unfinished(&self, target: ShotTarget) -> bool {
        if self.models.loading() > 0 && self.scene.awaits_models() {
            return true;
        }
        let Some(gpu) = &self.gpu else {
            return false;
        };
        let unfinished = |slot: usize| {
            let style = self.layout.mode(slot).camera_style();
            style.is_some_and(|style| gpu.unfinished(style) || gpu.occlusion_pending(slot))
        };
        match target {
            ShotTarget::All => (0..SLOTS).any(|slot| self.slot_rect(slot).is_some() && unfinished(slot)),
            _ => self.slot_for(target).is_ok_and(unfinished),
        }
    }

    /// Renders a 3D slot on the GPU, when the window has created the renderer, and reads
    /// it back. Waits up to [`SCREENSHOT_HOLD`] for textures and the lighting preview.
    fn render_camera_gpu(&mut self, slot: usize, style: CameraStyle) -> Option<PixmapCanvas> {
        self.refresh_particles();
        let plays = self.config.view.particles != ParticleShow::Off && !self.scene.particles.is_empty();
        if plays && self.particles.is_loading() {
            self.particles.wait();
            self.refresh_particles();
        }
        let overlay = self.display_overlay();
        let size = self.slot_pixels(slot);
        let lighting = LightingInput {
            options: &self.config.lighting,
            texture_lights: &self.texture_lights,
        };
        let filter = self.view_filter();
        let Self {
            gpu,
            scene,
            camera,
            materials,
            models,
            ..
        } = self;
        let gpu = gpu.as_mut()?;
        let mut draw = |gpu: &mut Renderer3D| {
            gpu.render(slot, style, scene, &overlay, camera, size, materials.as_mut(), models, lighting, filter);
        };
        draw(gpu);
        let lit = style == CameraStyle::Lit;
        let deadline = Instant::now() + SCREENSHOT_HOLD;
        while (gpu.occlusion_pending(slot) || gpu.unfinished(style)) && Instant::now() < deadline {
            gpu.finish_loading(deadline);
            if !gpu.sent_work().wait(deadline) {
                break;
            }
            draw(gpu);
            if lit {
                gpu.wait_for_lighting(deadline);
            }
        }
        if lit {
            draw(gpu);
        }
        let (width, height, rgba) = gpu.read_pixels(slot)?;
        PixmapCanvas::from_rgba(width, height, rgba)
    }

    /// Draws a slot on the CPU, the fallback before the GPU renderer exists.
    fn render_viewport(&self, slot: usize) -> Result<PixmapCanvas, String> {
        let size = self.slot_size(slot);
        let local = Rect::from_min_size(Pos2::ZERO, size);
        let mut canvas = canvas_for(size)?;
        let overlay = self.display_overlay();
        let mut wires = ModelWires::default();
        let wires = self.config.view.model_wireframes.then(|| {
            wires.update(&self.scene, &self.models, &overlay);
            &wires
        });
        match self.layout.mode(slot).view_index() {
            None => self.camera.draw(&mut canvas, local, &self.scene, false, &overlay),
            Some(view) => {
                let grid = self.shown_grid();
                self.views[view].draw(&mut canvas, local, &self.scene, grid, false, &overlay, wires);
            }
        }
        Ok(canvas)
    }
}

/// Entity ids paired with their origins.
type EntityOrigins = Vec<(u32, DVec3)>;

fn origin_edits(origins: EntityOrigins, map: impl Fn(DVec3) -> DVec3) -> impl Iterator<Item = Edit> {
    origins.into_iter().map(move |(entity, origin)| Edit::SetKey {
        entity,
        key: "origin".to_owned(),
        value: format_vec3(map(origin)),
    })
}

/// The size of a material's picture at `scale` world units per texel, or `None` when it
/// has no texture.
pub(crate) fn picture_size(material: &mallet_content::Material, scale: f64) -> Option<DVec2> {
    let [width, height] = material.size?;
    Some(DVec2::new(f64::from(width), f64::from(height)) * scale)
}

/// Key edits that carry one entity's overlay through a transform. Entities that are not
/// placed overlays give none.
pub(crate) fn overlay_edits(entity: &Entity, matrix: &glam::DMat4) -> Vec<Edit> {
    let Some(id) = entity.id() else {
        return Vec::new();
    };
    mallet_vmf::overlay::transform_keys(entity, matrix)
        .into_iter()
        .map(|(key, value)| Edit::SetKey {
            entity: id,
            key: key.to_owned(),
            value,
        })
        .collect()
}

pub(crate) fn find_entity(vmf: &Vmf, id: u32) -> Result<&Entity, String> {
    vmf.entity_by_id(id).ok_or_else(|| format!("no entity has id {id}"))
}


/// What to tell the user about the files the FGDs include that were found nowhere, if
/// there are any.
pub fn missing_includes_note(data: &GameData) -> Option<String> {
    let missing = &data.missing_includes;
    let verb = match missing.len() {
        0 => return None,
        1 => "was",
        _ => "were",
    };
    let pronoun = if missing.len() == 1 { "it" } else { "them" };
    Some(format!(
        "{} {verb} not found, though the chosen FGD files need {pronoun}. Some entities may miss settings \
         in Object Properties. Put {pronoun} in the same folder as the FGD file that needs {pronoun}.",
        missing.join(", ")
    ))
}

/// Whether two paths name the same file, ignoring case and slash direction as Windows
/// does, and following links when both exist.
fn same_file(a: &Path, b: &Path) -> bool {
    if let (Ok(a), Ok(b)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return a == b;
    }
    let key = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    key(a) == key(b)
}

fn canvas_for(size: Vec2) -> Result<PixmapCanvas, String> {
    PixmapCanvas::new(size.x.round() as u32, size.y.round() as u32).ok_or_else(|| "the viewport has no area".to_owned())
}

#[cfg(test)]
mod pick_mode_tests {
    use super::*;

    /// Two brushes pasted as one Hammer group, selected.
    fn editor_with_group() -> (Editor, Vec<Owner>) {
        let mut editor = Editor::default();
        editor.new_map();
        editor.create_block(DVec3::splat(-64.0), DVec3::splat(64.0)).unwrap();
        editor.create_block(DVec3::splat(128.0), DVec3::splat(192.0)).unwrap();
        editor.select_all();
        editor.copy_selection().unwrap();
        let options = PasteOptions {
            copies: 1,
            offset: DVec3::new(0.0, 512.0, 0.0),
            start_at_original: true,
            group: true,
            ..PasteOptions::default()
        };
        editor.paste(PasteAt::Original, &options).unwrap();
        let pasted: Vec<Owner> = editor.selection.iter().copied().collect();
        assert_eq!(pasted.len(), 2);
        (editor, pasted)
    }

    #[test]
    fn page_keys_step_once_per_group_and_respect_solid_picking() {
        let mut editor = Editor::default();
        editor.new_map();
        let mut block = |size: f64| Owner::Solid(editor.create_block(DVec3::splat(-size), DVec3::splat(size)).unwrap());
        let large = block(64.0);
        let medium = block(32.0);
        let small = block(16.0);
        let click = SelectionClick::View(Axis2D::Top, DVec2::ZERO, 1.0);
        editor.select([small, medium], SelectMode::Replace);
        editor.group_selection().unwrap();
        editor.remember_click(click, Some(small));
        editor.cycle_selection(true);
        assert_eq!(editor.selection, [large].into());
        editor.cycle_selection(false);
        assert_eq!(editor.selection, [small, medium].into());

        editor.ungroup_selection().unwrap();
        let entity = Owner::Entity(editor.tie_to_new_entity("func_detail").unwrap());
        editor.cycle_selection(true);
        assert_eq!(editor.selection, [entity].into(), "an edit invalidates the old click");
        editor.set_pick_mode(PickMode::Objects);
        editor.remember_click(click, Some(entity));
        editor.cycle_selection(true);
        assert_eq!(editor.selection, [large].into());
        editor.set_pick_mode(PickMode::Solids);
        editor.cycle_selection(true);
        assert_eq!(editor.selection, [small].into());
        editor.cycle_selection(true);
        assert_eq!(editor.selection, [medium].into());
    }

    #[test]
    fn groups_mode_selects_the_whole_group() {
        let (mut editor, pasted) = editor_with_group();
        editor.select_picked([pasted[0]], SelectMode::Replace);
        assert_eq!(editor.selection.len(), 2, "the click brings the whole group along");
        assert!(editor.scene.meshes.iter().filter(|mesh| mesh.selected).count() >= 2);
    }

    #[test]
    fn objects_and_solids_modes_select_one_object() {
        let (mut editor, pasted) = editor_with_group();
        editor.set_pick_mode(PickMode::Objects);
        editor.select_picked([pasted[0]], SelectMode::Replace);
        assert_eq!(editor.selection.len(), 1);
        editor.set_pick_mode(PickMode::Solids);
        editor.select_picked([pasted[1]], SelectMode::Replace);
        assert_eq!(editor.selection.len(), 1);
        assert!(editor.solid_picks());
    }

    #[test]
    fn ctrl_w_cycles_through_the_three_modes() {
        let (mut editor, _) = editor_with_group();
        assert_eq!(editor.pick_mode, PickMode::Groups);
        editor.cycle_pick_mode();
        assert_eq!(editor.pick_mode, PickMode::Objects);
        editor.cycle_pick_mode();
        assert_eq!(editor.pick_mode, PickMode::Solids);
        editor.cycle_pick_mode();
        assert_eq!(editor.pick_mode, PickMode::Groups);
    }
}

#[cfg(test)]
mod landing_tests {
    use super::*;

    fn editor_with_floor() -> Editor {
        let mut editor = Editor::default();
        editor.new_map();
        editor
            .create_block(DVec3::new(-256.0, -256.0, -16.0), DVec3::new(256.0, 256.0, 0.0))
            .unwrap();
        editor
    }

    #[test]
    fn the_entity_tool_places_on_the_floor_or_on_an_entity_under_the_click() {
        let mut editor = editor_with_floor();
        editor.entity_class = "info_target".to_owned();
        editor.grid = 16.0;
        let placed = |editor: &Editor| -> Vec<DVec3> {
            let vmf = &editor.document.as_ref().unwrap().vmf;
            vmf.entities().filter_map(Entity::origin).collect()
        };

        editor.entity_tool_click(0, DVec3::new(31.6, -0.2, 512.0), DVec3::NEG_Z);
        assert_eq!(placed(&editor), [DVec3::new(32.0, 0.0, 8.0)]);
        let vmf = &editor.document.as_ref().unwrap().vmf;
        assert_eq!(vmf.entities().next().unwrap().get("origin"), Some("32 0 8"));

        editor.entity_tool_click(0, DVec3::new(34.0, 2.0, 512.0), DVec3::NEG_Z);
        assert_eq!(placed(&editor), [DVec3::new(32.0, 0.0, 8.0), DVec3::new(32.0, 0.0, 24.0)]);

        editor.entity_tool_click(0, DVec3::new(34.0, 2.0, 512.0), DVec3::Z);
        assert_eq!(placed(&editor).len(), 2);
        assert_eq!(editor.message, "Click on a surface to place the entity");
    }

    #[test]
    fn clip_points_land_on_the_floor_or_on_an_entity_under_the_click() {
        let mut editor = editor_with_floor();
        editor.grid = 8.0;
        editor.create_entity("light", DVec3::new(64.0, 0.0, 32.0), &[]).unwrap();

        editor.clip_point_click(0, DVec3::new(64.0, 0.0, 512.0), DVec3::NEG_Z);
        editor.clip_point_click(0, DVec3::new(-64.0, 0.0, 512.0), DVec3::NEG_Z);
        assert_eq!(editor.clipper.points, [DVec3::new(64.0, 0.0, 40.0), DVec3::new(-64.0, 0.0, 0.0)]);
        editor.clip_point_click(0, DVec3::new(64.0, 0.0, 512.0), DVec3::Z);
        assert_eq!(editor.clipper.points.len(), 2);
        assert_eq!(editor.message, "Click on a surface to place a clip point");
    }

    #[test]
    fn the_propper_origin_lands_on_an_entity_under_the_click() {
        let mut editor = editor_with_floor();
        editor.grid = 8.0;
        editor.create_entity("light", DVec3::new(64.0, 0.0, 32.0), &[]).unwrap();

        editor.propper.picking_origin = true;
        editor.origin_pick_click(0, DVec3::new(64.0, 0.0, 512.0), DVec3::Z);
        assert!(editor.propper.picking_origin);
        editor.origin_pick_click(0, DVec3::new(64.0, 0.0, 512.0), DVec3::NEG_Z);
        assert!(!editor.propper.picking_origin);
        assert_eq!(editor.config.propper.origin_point, [64.0, 0.0, 40.0]);
    }
}

#[cfg(test)]
mod hide_tests {
    use super::*;

    #[test]
    fn hidden_objects_leave_the_views_and_return_when_shown() {
        let mut editor = Editor::default();
        editor.new_map();
        let first = editor.create_block(DVec3::splat(-64.0), DVec3::splat(64.0)).unwrap();
        let _second = editor.create_block(DVec3::splat(128.0), DVec3::splat(192.0)).unwrap();
        let entity = editor.create_entity("info_target", DVec3::ZERO, &[]).unwrap();

        editor.select([Owner::Solid(first)], SelectMode::Replace);
        assert_eq!(editor.hide_selection().unwrap(), 1);
        assert!(!editor.scene.owners().contains(&Owner::Solid(first)));
        assert!(editor.selection.is_empty(), "a hidden object leaves the selection");

        assert_eq!(editor.hide_unselected().unwrap(), 2);
        assert!(editor.scene.owners().is_empty());

        assert_eq!(editor.show_all_hidden().unwrap(), 3);
        let owners = editor.scene.owners();
        assert!(owners.contains(&Owner::Solid(first)));
        assert!(owners.contains(&Owner::Entity(entity)));

        assert!(editor.step_history(false).unwrap());
        assert!(editor.scene.owners().is_empty());
    }
}

#[cfg(test)]
mod scene_update_tests {
    use super::*;

    /// A map with a grid of brushes and a row of lights: large enough that an edit
    /// updates the scene where it changed instead of building it anew.
    fn editor_with_grid() -> (Editor, Vec<u32>, Vec<u32>) {
        let mut editor = Editor::default();
        editor.new_map();
        let mut brushes = Vec::new();
        let mut lights = Vec::new();
        for x in 0..8 {
            for y in 0..8 {
                let min = DVec3::new(f64::from(x) * 256.0, f64::from(y) * 256.0, 0.0);
                brushes.push(editor.create_block(min, min + DVec3::splat(128.0)).unwrap());
            }
            let origin = DVec3::new(f64::from(x) * 256.0 + 64.0, 64.0, 256.0);
            lights.push(editor.create_entity("light", origin, &[]).unwrap());
        }
        editor.clear_selection();
        (editor, brushes, lights)
    }

    /// Checks that the scene an edit left behind shows the same as one built anew from
    /// the map, and that the edit did not build it anew itself.
    #[track_caller]
    fn check(editor: &Editor, step: &str) {
        let document = editor.document.as_ref().unwrap();
        let fresh = Scene::build(
            &document.vmf,
            &editor.models,
            editor.game_data.as_deref(),
            &editor.decal_sizes,
        );
        assert!(editor.scene.outline() == fresh.outline(), "the scene is out of date after {step}");
        assert_eq!(
            (editor.scene.solid_count, editor.scene.entity_count),
            (fresh.solid_count, fresh.entity_count),
            "after {step}"
        );
        assert!(!editor.scene.retextures.is_empty(), "{step} built the whole scene anew");
    }

    /// The side id of the top face of a brush and the middle of that face.
    fn top_face(editor: &Editor, brush: u32) -> (u32, DVec3) {
        let mesh = editor
            .scene
            .meshes
            .iter()
            .find(|mesh| mesh.solid == Some(brush))
            .unwrap();
        let face = mesh.faces.iter().find(|face| face.normal.z > 0.9).unwrap();
        let middle = face.vertices.iter().sum::<DVec3>() / face.vertices.len() as f64;
        (face.side.unwrap(), middle)
    }

    #[test]
    fn a_step_remembers_where_each_changed_mesh_was() {
        let (mut editor, brushes, lights) = editor_with_grid();
        for owner in [Owner::Entity(lights[0]), Owner::Solid(brushes[9])] {
            let mesh = editor.scene.meshes.iter().find(|mesh| mesh.selects(owner));
            let before = mesh.unwrap().bounds;
            editor.select([owner], SelectMode::Replace);
            editor.move_selection(DVec3::new(0.0, 0.0, 512.0)).unwrap();
            let step = editor.scene.retextures.last().unwrap();
            assert!(step.places.contains(&before), "{owner:?} left no trace of where it was");
            assert_eq!(step.places.len(), step.meshes.len());
            let agree = step.previous.iter().zip(&step.places);
            assert!(agree.clone().all(|(previous, place)| previous.is_empty() || previous == place));
        }
    }

    #[test]
    fn moves_clones_and_deletes_update_the_scene_in_place() {
        let (mut editor, brushes, _) = editor_with_grid();
        editor.select([Owner::Solid(brushes[0])], SelectMode::Replace);
        editor.move_selection(DVec3::new(16.0, 0.0, 0.0)).unwrap();
        check(&editor, "a move");
        editor.clone_selection(DVec3::new(0.0, 0.0, 256.0)).unwrap();
        check(&editor, "a clone");
        assert_eq!(editor.selection.len(), 1, "the clone is selected");
        assert_eq!(editor.delete_selection().unwrap(), 1);
        check(&editor, "a delete");
        for step in ["undoing the delete", "undoing the clone", "undoing the move"] {
            assert!(editor.step_history(false).unwrap());
            check(&editor, step);
        }
        for step in ["redoing the move", "redoing the clone", "redoing the delete"] {
            assert!(editor.step_history(true).unwrap());
            check(&editor, step);
        }
        editor.select([Owner::Solid(brushes[7])], SelectMode::Replace);
        let bounds = editor.scene.selection_bounds();
        editor
            .resize_selection(Bounds {
                min: bounds.min,
                max: bounds.max + DVec3::new(64.0, 32.0, 16.0),
            })
            .unwrap();
        check(&editor, "a resize");
    }

    #[test]
    fn brush_entities_hollows_and_hiding_update_the_scene_in_place() {
        let (mut editor, brushes, _) = editor_with_grid();
        editor.select([Owner::Solid(brushes[1]), Owner::Solid(brushes[2])], SelectMode::Replace);
        let detail = editor.tie_to_new_entity("func_detail").unwrap();
        check(&editor, "tying to an entity");
        editor.select([Owner::Entity(detail)], SelectMode::Replace);
        editor.move_selection(DVec3::new(0.0, 0.0, 64.0)).unwrap();
        check(&editor, "moving a brush entity");
        editor.move_to_world().unwrap();
        check(&editor, "moving to the world");
        assert!(editor.step_history(false).unwrap());
        check(&editor, "undoing the move to the world");

        editor.select([Owner::Solid(brushes[4]), Owner::Entity(detail)], SelectMode::Replace);
        assert_eq!(editor.hide_selection().unwrap(), 2);
        check(&editor, "hiding");
        assert_eq!(editor.show_all_hidden().unwrap(), 2);
        check(&editor, "showing");

        editor.select([Owner::Solid(brushes[3])], SelectMode::Replace);
        assert!(editor.make_hollow(8.0).unwrap() > 1);
        check(&editor, "making hollow");
        assert!(editor.step_history(false).unwrap());
        check(&editor, "undoing the hollow");
    }

    #[test]
    fn a_brush_picked_out_of_a_brush_entity_is_tied_to_its_own_entity() {
        let (mut editor, brushes, _) = editor_with_grid();
        editor.select([Owner::Solid(brushes[1]), Owner::Solid(brushes[2])], SelectMode::Replace);
        let detail = editor.tie_to_new_entity("func_detail").unwrap();

        editor.select([Owner::Solid(brushes[1])], SelectMode::Replace);
        let split = editor.tie_to_new_entity("func_detail").unwrap();
        check(&editor, "tying one brush of a brush entity");
        let ids = |editor: &Editor, entity| -> Vec<u32> {
            editor.entity(entity).unwrap().solids().filter_map(Solid::id).collect()
        };
        assert_ne!(split, detail);
        assert_eq!(ids(&editor, split), [brushes[1]]);
        assert_eq!(ids(&editor, detail), [brushes[2]]);

        editor.select([Owner::Solid(brushes[2])], SelectMode::Replace);
        let last = editor.tie_to_new_entity("func_detail").unwrap();
        check(&editor, "tying the last brush of a brush entity");
        assert_eq!(ids(&editor, last), [brushes[2]]);
        assert!(editor.entity(detail).is_none(), "the emptied entity is removed");

        editor.select([Owner::Solid(brushes[1])], SelectMode::Replace);
        editor.tie_to_existing_entity(last).unwrap();
        assert_eq!(ids(&editor, last), [brushes[2], brushes[1]]);
        assert!(editor.entity(split).is_none());
        assert!(editor.step_history(false).unwrap());
        check(&editor, "undoing the join");
        assert_eq!(ids(&editor, split), [brushes[1]]);
    }

    #[test]
    fn entity_keys_overlays_and_decals_update_the_scene_in_place() {
        let (mut editor, brushes, lights) = editor_with_grid();
        editor.set_key_on(&[lights[0]], "origin", "8 16 320").unwrap();
        check(&editor, "setting an origin");
        editor.set_key_on(&[lights[1]], "classname", "info_target").unwrap();
        check(&editor, "setting a classname");

        let (side, middle) = top_face(&editor, brushes[5]);
        let overlay = editor
            .create_overlay(side, middle, "decals/test", Some(glam::DVec2::splat(32.0)))
            .unwrap();
        check(&editor, "placing an overlay");
        editor.select([Owner::Solid(brushes[5])], SelectMode::Replace);
        editor.move_selection(DVec3::new(0.0, 0.0, 32.0)).unwrap();
        check(&editor, "moving a brush under an overlay");
        editor.select([Owner::Entity(overlay)], SelectMode::Replace);
        editor.move_selection(DVec3::new(16.0, 0.0, 0.0)).unwrap();
        check(&editor, "moving an overlay");

        let (_, middle) = top_face(&editor, brushes[6]);
        let decal = editor.create_decal(middle + DVec3::Z, "decals/test").unwrap();
        check(&editor, "placing a decal");
        editor.select([Owner::Solid(brushes[6])], SelectMode::Replace);
        editor.move_selection(DVec3::new(0.0, 0.0, 256.0)).unwrap();
        check(&editor, "moving a brush out from under a decal");
        assert!(editor.step_history(false).unwrap());
        check(&editor, "moving it back");
        editor.select([Owner::Entity(decal), Owner::Solid(brushes[6])], SelectMode::Replace);
        assert_eq!(editor.delete_selection().unwrap(), 2);
        check(&editor, "deleting a decal and its brush");
    }

    fn sides(editor: &Editor, brush: u32) -> usize {
        let vmf = &editor.document.as_ref().unwrap().vmf;
        vmf.solid_by_id(brush).unwrap().sides().count()
    }

    fn vertex_tool_on(editor: &mut Editor, owner: Owner) {
        editor.set_tool(Tool::Select);
        editor.select([owner], SelectMode::Replace);
        editor.set_tool(Tool::Vertex);
        editor.sync_vertex_tool();
    }

    /// Nudges the corners `inside` accepts by `offset` with the vertex tool, then checks
    /// the scene.
    #[track_caller]
    fn nudge(editor: &mut Editor, inside: impl Fn(DVec3) -> bool, offset: DVec3, step: &str) {
        editor.vertex_select_where(inside, false);
        let changes = editor.document.as_ref().unwrap().history.changes();
        editor.nudge_vertices(offset);
        assert_ne!(
            editor.document.as_ref().unwrap().history.changes(),
            changes,
            "{step} was refused: {}",
            editor.message
        );
        check(editor, step);
    }

    #[test]
    fn vertex_drags_update_the_scene_in_place() {
        let (mut editor, brushes, _) = editor_with_grid();
        vertex_tool_on(&mut editor, Owner::Solid(brushes[0]));
        let corner = |point: DVec3| point.x < 1.0 && point.y < 1.0 && point.z > 64.0;
        nudge(&mut editor, |point| point.z > 64.0, DVec3::new(0.0, 0.0, 16.0), "raising the top");
        nudge(&mut editor, corner, DVec3::new(0.0, 0.0, 16.0), "raising one corner");
        assert!(sides(&editor, brushes[0]) > 6, "bent faces are cut");
        nudge(&mut editor, corner, DVec3::new(128.0, 0.0, -16.0), "merging a corner");
        editor.answer_vertex_merge(true);
        for step in ["undoing the merge", "undoing the raised corner", "undoing the raised top"] {
            assert!(editor.step_history(false).unwrap());
            check(&editor, step);
        }
        assert_eq!(sides(&editor, brushes[0]), 6);
    }

    #[test]
    fn vertex_drags_of_brush_entities_and_displacements_update_the_scene_in_place() {
        let (mut editor, brushes, _) = editor_with_grid();
        editor.select([Owner::Solid(brushes[1])], SelectMode::Replace);
        let detail = editor.tie_to_new_entity("func_detail").unwrap();
        vertex_tool_on(&mut editor, Owner::Entity(detail));
        nudge(
            &mut editor,
            |point| point.z > 64.0,
            DVec3::new(0.0, 0.0, 16.0),
            "raising the top of a brush entity",
        );
        assert!(editor.step_history(false).unwrap());
        check(&editor, "undoing the raised top of a brush entity");

        editor.set_tool(Tool::Select);
        let (top, _) = top_face(&editor, brushes[2]);
        editor.create_displacements(&BTreeSet::from([top]), 2).unwrap();
        vertex_tool_on(&mut editor, Owner::Solid(brushes[2]));
        nudge(
            &mut editor,
            |point| point.x < 1.0,
            DVec3::new(-32.0, 0.0, 0.0),
            "stretching a displacement brush",
        );
        assert!(editor.step_history(false).unwrap());
        check(&editor, "undoing the stretched displacement brush");
    }

    #[test]
    fn a_vertex_drag_that_merges_a_face_away_sorts_the_brush_into_its_groups_again() {
        let (mut editor, brushes, _) = editor_with_grid();
        let (top, _) = top_face(&editor, brushes[0]);
        let others: BTreeSet<u32> = editor
            .scene
            .meshes
            .iter()
            .filter(|mesh| mesh.solid == Some(brushes[0]))
            .flat_map(|mesh| &mesh.faces)
            .filter_map(|face| face.side)
            .filter(|side| *side != top)
            .collect();
        assert_eq!(others.len(), 5);
        editor.apply_material(&others, "tools/toolsnodraw").unwrap();
        let nodraw = |editor: &Editor| {
            editor
                .visgroups
                .auto
                .iter()
                .find(|row| row.group == mallet_vmf::visgroup::AutoGroup::Nodraw)
                .map(|row| row.members)
        };
        assert_eq!(nodraw(&editor), Some(0));

        vertex_tool_on(&mut editor, Owner::Solid(brushes[0]));
        nudge(
            &mut editor,
            |point| point.x < 1.0 && point.z > 64.0,
            DVec3::new(128.0, 0.0, 0.0),
            "merging the top face away",
        );
        editor.answer_vertex_merge(true);
        assert_eq!(sides(&editor, brushes[0]), 5);
        assert_eq!(nodraw(&editor), Some(1), "the brush is all nodraw now");
        assert!(editor.step_history(false).unwrap());
        check(&editor, "undoing the merged face");
        assert_eq!(nodraw(&editor), Some(0));
    }
}

#[cfg(test)]
mod face_grid_tests {
    use super::*;

    #[test]
    fn the_3d_grid_starts_hidden_and_follows_the_grid_size() {
        let mut editor = Editor::default();
        editor.new_map();
        assert_eq!(editor.view_filter().grid, FaceGrid::default());
        editor.grid = 32.0;
        editor.toggle_grid_3d();
        let style = crate::style::current();
        let shown = FaceGrid::new(32.0, style.grid_highlight_every, style.grid_major_every);
        assert_eq!(editor.view_filter().grid, shown);
        assert_ne!(shown, FaceGrid::default());
        editor.toggle_grid_3d();
        assert_eq!(editor.view_filter().grid, FaceGrid::default());
    }

    #[test]
    fn the_3d_first_switch_is_what_its_three_settings_say_together() {
        let mut editor = Editor::default();
        editor.new_map();
        assert!(!editor.three_d_first(), "classic Hammer is the default");
        editor.new_tab();
        editor.set_three_d_first(true);
        assert!(editor.three_d_first());
        assert!(editor.config.transform.gizmo && editor.config.transform.arrow_nudge_3d);
        assert!(editor.show_grid_3d, "the map in front shows the grid");
        editor.switch_tab(0).unwrap();
        assert!(editor.show_grid_3d, "and so does a map in a background tab");
        editor.new_tab();
        assert!(editor.show_grid_3d, "a new map starts with it");

        editor.config.transform.gizmo = false;
        assert!(!editor.three_d_first(), "one part off shows the switch off");
        editor.config.transform.gizmo = true;

        editor.set_three_d_first(false);
        assert!(!editor.three_d_first());
        assert!(!editor.config.transform.gizmo && !editor.config.transform.arrow_nudge_3d);
        assert!(!editor.show_grid_3d);
        editor.switch_tab(0).unwrap();
        assert!(!editor.show_grid_3d);
        editor.new_tab();
        assert!(!editor.show_grid_3d);
    }

    #[test]
    fn an_opened_map_keeps_the_3d_grid_it_was_saved_with() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.set_three_d_first(true);
        let mut saved_off = Document::untitled();
        saved_off.vmf.set_view_flag("bShow3DGrid", false);
        editor.show_document(saved_off);
        assert!(!editor.show_grid_3d, "what the file says wins over the switch");
        let mut saved_on = Document::untitled();
        saved_on.vmf.set_view_flag("bShow3DGrid", true);
        editor.set_three_d_first(false);
        editor.show_document(saved_on);
        assert!(editor.show_grid_3d);
    }

    #[test]
    fn a_map_whose_file_says_nothing_about_the_3d_grid_follows_the_option() {
        let bare = "world\n{\n\t\"id\" \"1\"\n\t\"classname\" \"worldspawn\"\n}\n";
        let open = |editor: &mut Editor| {
            let mut document = Document::untitled();
            document.vmf = mallet_vmf::Vmf::parse(bare).unwrap();
            assert_eq!(document.vmf.view_flag("bShow3DGrid"), None);
            editor.show_document(document);
        };
        let mut editor = Editor::default();
        editor.new_map();
        open(&mut editor);
        assert!(!editor.show_grid_3d);
        editor.set_three_d_first(true);
        open(&mut editor);
        assert!(editor.show_grid_3d);
    }

    #[test]
    fn each_map_keeps_its_own_3d_grid() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.toggle_grid_3d();
        editor.new_tab();
        assert!(!editor.show_grid_3d);
        editor.switch_tab(0).unwrap();
        assert!(editor.show_grid_3d);
        let vmf = &editor.store_view().unwrap().vmf;
        assert_eq!(vmf.view_flag("bShow3DGrid"), Some(true));
    }
}
