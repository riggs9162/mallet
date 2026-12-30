//! Settings kept between runs, stored as JSON in `%APPDATA%\Mallet\config.json`, and the
//! programs Mallet runs to compile maps.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mallet_content::plain_io_error;
use serde::{Deserialize, Serialize};

use crate::dock_layout::DockLayout;
use crate::editor::ViewportLayout;

/// Game folders tried, in order, inside each Steam library when no game is configured.
/// `hl2_complete` comes before `hl2`, as it mounts Episode One and Episode Two as well.
const KNOWN_GAMES: [&str; 8] = [
    "GarrysMod/garrysmod",
    "Half-Life 2/hl2_complete",
    "Half-Life 2/hl2",
    "Source SDK Base 2013 Singleplayer/hl2",
    "Source SDK Base 2013 Multiplayer/hl2mp",
    "Counter-Strike Source/cstrike",
    "Alien Swarm/swarm",
    "Lambda Wars/lambdawars",
];

/// Where Steam is installed unless Mallet Options says otherwise.
#[cfg(windows)]
pub const DEFAULT_STEAM_DIR: &str = "C:/Program Files (x86)/Steam";

/// The Steam folders tried when `steam_dir` is not set, in order.
#[cfg(windows)]
pub fn default_steam_dirs() -> Vec<PathBuf> {
    vec![PathBuf::from(DEFAULT_STEAM_DIR)]
}

/// Where Steam is installed unless Mallet Options says otherwise: the link that Linux
/// installs of Steam create in the home folder.
#[cfg(not(windows))]
pub const DEFAULT_STEAM_DIR: &str = "~/.steam/steam";

/// The Steam folders tried when `steam_dir` is not set, in order: the link in the home
/// folder, the folder a manual install uses, then those of the Flatpak and Snap builds.
#[cfg(not(windows))]
pub fn default_steam_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        dirs.push(home.join(".steam/steam"));
        dirs.push(home.join(".local/share/Steam"));
        dirs.push(home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
        dirs.push(home.join("snap/steam/common/.local/share/Steam"));
    }
    dirs
}

/// The folder Mallet's own folder sits in: `%APPDATA%`.
#[cfg(windows)]
fn platform_data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

/// The folder Mallet's own folder sits in: `$XDG_CONFIG_HOME`, or `~/.config` when that
/// is not set.
#[cfg(not(windows))]
fn platform_data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
}

/// Settings kept between runs. Missing fields take their defaults, so older files load.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The game folder holding `gameinfo.txt`, such as `.../GarrysMod/garrysmod`.
    pub game_dir: Option<PathBuf>,
    /// Steam's install folder, searched with its libraries for a game to use; `None` for
    /// the usual place.
    pub steam_dir: Option<PathBuf>,
    /// FGD files to read, in order, in place of the game's default one; empty to use the
    /// default. Adding files in Options puts the default first, so they add to its classes.
    pub fgds: Vec<PathBuf>,
    /// Games listed in Garry's Mod's `cfg/mount.cfg` that Mallet leaves unmounted.
    pub unmounted_games: Vec<String>,
    /// Maps opened or saved lately, the latest first.
    pub recent_maps: Vec<PathBuf>,
    /// Programs chosen for each compile tool; a missing one is found automatically.
    pub tools: ToolPaths,
    pub compile: CompileOptions,
    pub view: ViewOptions,
    pub colors: ColorOptions,
    /// Personal tint for shared maps. None uses the guest slot's palette color.
    pub guest_color: Option<[u8; 3]>,
    pub editing: EditingOptions,
    pub files: FileOptions,
    pub autosave: AutosaveOptions,
    pub texture_browser: TextureBrowserOptions,
    /// What the texture browser shows, as it was last left.
    pub texture_browser_view: TextureBrowserView,
    /// What the model browser shows, as it was last left.
    pub model_browser_view: ModelBrowserView,
    /// What the soundscape browser shows, as it was last left.
    pub soundscape_browser_view: SoundscapeBrowserView,
    /// The sound browser's filters, kept between runs.
    pub sound_browser_view: SoundBrowserView,
    /// The particle browser's filters and layout.
    pub particle_browser_view: ParticleBrowserView,
    pub interface: InterfaceOptions,
    pub agents: AgentOptions,
    pub discord: DiscordOptions,
    pub updates: UpdateOptions,
    pub transform: TransformOptions,
    /// What the Propper window was last set to.
    pub propper: crate::editor::PropperOptions,
    pub lighting: LightingOptions,
    pub sound: SoundOptions,
}

/// How the 3D Lighting Preview viewport lights the map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LightingOptions {
    /// Read `_lightHDR`, `_ambientHDR` and the HDR scales, as an HDR compile does; off
    /// reads the LDR values.
    pub hdr: bool,
    /// Brightness of the picture in stops, from -6 to 6: +1 doubles it.
    pub exposure: f64,
    /// How light brighter than full white looks.
    pub tonemap: crate::lighting::Tonemap,
    /// How finely brush faces are lit: per luxel at their lightmap scale, or per pixel.
    pub detail: crate::lighting::LightingDetail,
    /// Blend luxels into their neighbours as the engine filters lightmaps; off shows each
    /// luxel as a square, as `mat_filterlightmaps 0` does.
    pub filter_luxels: bool,
    /// Light every surface gets, from 0 to 1, so unlit corners are not black.
    pub fill: f64,
    /// Light bounces between surfaces as VRAD's radiosity bounces it, each surface
    /// reflecting the share of light its texture does.
    pub bounced_light: bool,
    /// Fakes light bouncing off walls when bounced light is off: each light also adds
    /// this share of its light, without turning towards surfaces, wherever it reaches. 0
    /// turns it off.
    pub bounce: f64,
    /// light_environment and light_directional sunlight.
    pub sun: bool,
    /// light_environment's ambient sky light.
    pub sky_light: bool,
    /// Directions sky light is traced from to find what can see the sky, from 0 to 32;
    /// 0 lets sky light reach everywhere.
    pub sky_samples: u32,
    /// light_dynamic and env_projectedtexture.
    pub dynamic_lights: bool,
    /// Faces whose material is listed in `lights.rad` give off light, as VRAD's texture
    /// lights do.
    pub texture_lights: bool,
    /// `$selfillum` materials glow.
    pub self_illum: bool,
    /// Show lights that start dark (the "Initially dark" flag) as if they were on.
    pub dark_lights: bool,
    /// Play lights' appearances (flicker, pulse, strobe and custom patterns).
    pub animate: bool,
    /// Shadows from the sun and directional lights.
    pub sun_shadows: bool,
    /// Pixels across the sun's shadow map, which covers the whole map: larger is sharper.
    pub sun_shadow_size: u32,
    /// Shadows from point, spot and projected lights.
    pub light_shadows: bool,
    /// How many of those lights cast shadows, those nearest and brightest around the
    /// camera first.
    pub shadowed_lights: u32,
    /// Pixels across each light's shadow maps.
    pub shadow_size: u32,
    /// How many lights past those get small shadow maps, drawn a few at a time, so they
    /// do not shine through walls either.
    pub more_shadowed_lights: u32,
    /// Pixels across each small shadow map.
    pub small_shadow_size: u32,
    /// How soft shadow edges are, in shadow map pixels.
    pub shadow_softness: f64,
    /// Props cast shadows.
    pub prop_shadows: bool,
    /// env_fog_controller's fog.
    pub fog: bool,
    /// Glow sprites, light glows, the sun's glow and spotlight beams.
    pub glows: bool,
    /// Which lights show their range, cone or direction.
    pub helpers: crate::lighting::HelperMode,
    /// Lights end where they are dimmer than this share of full brightness: lower is more
    /// exact but slower.
    pub cutoff: f64,
    /// The most lights that may light one spot; the brightest are kept.
    pub lights_per_area: u32,
    /// Props add up only the lights that reach them past walls, found in the background
    /// with rays. Off, every pixel of a prop adds up every light in range, which is many
    /// times slower on a map with many lights and lets lights without shadow maps shine
    /// through walls.
    pub light_sight: bool,
    /// After an edit, faces keep showing the light baked before it until the new bake
    /// is ready, and only the edited faces are lit per pixel meanwhile. Off, every face
    /// is lit per pixel as soon as something changes: new shadows show at once, but the
    /// light looks different until the bake is done and the frames after an edit are
    /// slower.
    pub keep_baked_light: bool,
}

impl Default for LightingOptions {
    fn default() -> Self {
        Self {
            hdr: true,
            exposure: 0.0,
            tonemap: crate::lighting::Tonemap::Clamp,
            detail: crate::lighting::LightingDetail::Luxels,
            filter_luxels: true,
            fill: 0.0,
            bounced_light: true,
            bounce: 0.15,
            sun: true,
            sky_light: true,
            sky_samples: 12,
            dynamic_lights: true,
            texture_lights: true,
            self_illum: true,
            dark_lights: false,
            animate: false,
            sun_shadows: true,
            sun_shadow_size: 2048,
            light_shadows: true,
            shadowed_lights: 16,
            shadow_size: 512,
            more_shadowed_lights: 240,
            small_shadow_size: 128,
            shadow_softness: 1.0,
            prop_shadows: true,
            fog: true,
            glows: true,
            helpers: crate::lighting::HelperMode::Selected,
            cutoff: 0.004,
            lights_per_area: 64,
            light_sight: true,
            keep_baked_light: true,
        }
    }
}

impl LightingOptions {
    /// The exposure as a multiplier, from 1/64 to 64.
    pub fn exposure_scale(&self) -> f64 {
        2f64.powf(finite_or(self.exposure, 0.0).clamp(-6.0, 6.0))
    }

    /// The fill light, from 0 to 1.
    pub fn fill_light(&self) -> f64 {
        finite_or(self.fill, 0.0).clamp(0.0, 1.0)
    }

    /// The fake bounce share, from 0 to 1; 0 while real bounced light is on.
    pub fn bounce_share(&self) -> f64 {
        if self.bounced_light {
            return 0.0;
        }
        finite_or(self.bounce, 0.0).clamp(0.0, 1.0)
    }

    /// Sky light directions, from 0 to 32.
    pub fn sky_sample_count(&self) -> u32 {
        self.sky_samples.min(32)
    }

    /// The sun's shadow map size, a power of two from 512 to 8192.
    pub fn sun_map_size(&self) -> u32 {
        self.sun_shadow_size.clamp(512, 8192).next_power_of_two().min(8192)
    }

    /// Lights with shadows, from 0 to 64.
    pub fn shadowed_light_count(&self) -> usize {
        self.shadowed_lights.min(64) as usize
    }

    /// Each light's shadow map size, a power of two from 128 to 2048.
    pub fn light_map_size(&self) -> u32 {
        self.shadow_size.clamp(128, 2048).next_power_of_two().min(2048)
    }

    /// Lights with small shadow maps, from 0 to 1024.
    pub fn more_shadowed_count(&self) -> usize {
        self.more_shadowed_lights.min(1024) as usize
    }

    /// Each small shadow map's size, a power of two from 32 to 256.
    pub fn small_map_size(&self) -> u32 {
        self.small_shadow_size.clamp(32, 256).next_power_of_two().min(256)
    }

    /// Shadow softness in shadow map pixels, from 0 to 4.
    pub fn softness(&self) -> f64 {
        finite_or(self.shadow_softness, 1.0).clamp(0.0, 4.0)
    }

    /// The light cutoff, from 0.0005 to 0.05.
    pub fn light_cutoff(&self) -> f64 {
        finite_or(self.cutoff, 0.004).clamp(0.0005, 0.05)
    }

    /// Lights per spot, from 4 to 256.
    pub fn lights_per_spot(&self) -> usize {
        self.lights_per_area.clamp(4, 256) as usize
    }
}

/// `value`, or `fallback` when it is not a number.
fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

/// How selections are moved, rotated and scaled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransformOptions {
    /// Textures move and turn with brushes (Hammer's texture lock, Shift+L).
    pub texture_lock: bool,
    /// Textures also stretch when brushes are scaled (Hammer's texture scale lock).
    pub texture_scale_lock: bool,
    /// Degrees a snapped rotation turns in; 0 turns snapping off.
    pub rotation_snap: f64,
    /// Whether rotations snap to [`Self::rotation_snap`] without Shift. Holding Shift
    /// does the opposite.
    pub snap_rotation: bool,
    /// Whether the 3D view shows the transform gizmo on the selection.
    pub gizmo: bool,
    /// What dragging the gizmo does.
    pub gizmo_mode: crate::transform::GizmoMode,
    /// The axes the gizmo works along: the world's or the selection's own.
    pub gizmo_space: crate::transform::GizmoSpace,
    /// Arrow keys over a 2D view nudge the selection by one grid step (Ctrl: one unit).
    pub arrow_nudge: bool,
    /// Arrow keys over a 3D view nudge the selection too, instead of turning the camera,
    /// while there is something for them to move.
    pub arrow_nudge_3d: bool,
    /// Snap to half the grid size, for finer control than the grid gives.
    pub half_grid_snap: bool,
}

impl TransformOptions {
    /// The step a rotation snaps to, if any, with Shift held or not. Shift flips the
    /// rotation snap toggle for the length of the drag.
    pub fn angle_step(&self, shift: bool) -> Option<f64> {
        (self.snap_rotation != shift && self.rotation_snap > 0.0).then_some(self.rotation_snap)
    }

    /// The status bar hint for what Shift does to a rotation.
    pub fn rotation_hint(&self) -> &'static str {
        if self.snap_rotation {
            "hold Shift to rotate freely"
        } else {
            "hold Shift to snap"
        }
    }
}

impl Default for TransformOptions {
    fn default() -> Self {
        Self {
            texture_lock: true,
            texture_scale_lock: false,
            rotation_snap: 15.0,
            snap_rotation: true,
            gizmo: false,
            gizmo_mode: crate::transform::GizmoMode::Move,
            gizmo_space: crate::transform::GizmoSpace::World,
            arrow_nudge: true,
            arrow_nudge_3d: false,
            half_grid_snap: false,
        }
    }
}

/// How maps are saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileOptions {
    /// Save As offers Mallet's own `.mallet` format first for a map that has never been
    /// saved; when off, it offers VMF first.
    pub new_maps_as_mallet: bool,
    /// How many maps File > Recent Maps keeps.
    pub recent_maps: usize,
}

impl Default for FileOptions {
    fn default() -> Self {
        Self {
            new_maps_as_mallet: true,
            recent_maps: 20,
        }
    }
}

impl FileOptions {
    /// The recent map count, kept between 1 and [`MAX_RECENT_MAPS`].
    pub fn recent_map_count(&self) -> usize {
        self.recent_maps.clamp(1, MAX_RECENT_MAPS)
    }
}

/// How maps with unsaved changes are copied to the autosave folder, as Hammer's autosave
/// does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutosaveOptions {
    /// Copy every map with unsaved changes to the autosave folder every few minutes.
    /// Maps are copied when an error stops Mallet whether this is on or not.
    pub enabled: bool,
    /// Minutes between autosaves.
    pub minutes: u32,
    /// How many copies of each map the folder keeps; older ones are removed.
    pub copies: usize,
    /// The most megabytes the folder's copies may take; the oldest are removed past it.
    pub megabytes: u64,
    /// Where the copies go; `None` for the `autosave` folder beside Mallet's settings.
    pub folder: Option<PathBuf>,
}

impl Default for AutosaveOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            minutes: 5,
            copies: 5,
            megabytes: 500,
            folder: None,
        }
    }
}

impl AutosaveOptions {
    /// The longest time between autosaves that can be set, in minutes.
    pub const MAX_MINUTES: u32 = 120;
    /// The most copies of a map that can be kept.
    pub const MAX_COPIES: usize = 50;
    /// The least and the most space the copies can be given, in megabytes.
    pub const MEGABYTES: std::ops::RangeInclusive<u64> = 10..=100_000;

    /// The time between autosaves, from one minute to two hours.
    pub fn interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(u64::from(self.minutes.clamp(1, Self::MAX_MINUTES)) * 60)
    }

    /// How many copies of each map are kept, from 1 to [`Self::MAX_COPIES`].
    pub fn copy_count(&self) -> usize {
        self.copies.clamp(1, Self::MAX_COPIES)
    }

    /// The most bytes the folder's copies may take.
    pub fn byte_limit(&self) -> u64 {
        self.megabytes.clamp(*Self::MEGABYTES.start(), *Self::MEGABYTES.end()) * 1024 * 1024
    }

    /// The folder the copies go to: the chosen one, or `autosave` beside Mallet's
    /// settings. `None` when neither can be told.
    pub fn folder(&self) -> Option<PathBuf> {
        self.folder
            .clone()
            .filter(|folder| !folder.as_os_str().is_empty())
            .or_else(default_autosave_folder)
    }
}

/// Where autosaved copies go unless Mallet Options names another folder.
pub fn default_autosave_folder() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join("autosave"))
}

/// What new brushes, entities and lists start with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditingOptions {
    /// The material new brushes get when Mallet starts.
    pub default_material: String,
    /// The class the Entity tool creates when Mallet starts.
    pub default_entity: String,
    /// How many recently applied textures the texture tool lists.
    pub recent_textures: usize,
}

impl Default for EditingOptions {
    fn default() -> Self {
        Self {
            default_material: crate::editor::DEFAULT_MATERIAL.to_owned(),
            default_entity: crate::editor::ENTITY_CLASSES[0].to_owned(),
            recent_textures: 24,
        }
    }
}

impl EditingOptions {
    /// The default material, or Mallet's own when the setting is blank.
    pub fn material(&self) -> String {
        non_blank(&self.default_material, crate::editor::DEFAULT_MATERIAL)
    }

    /// The default entity class, or Mallet's own when the setting is blank.
    pub fn entity(&self) -> String {
        non_blank(&self.default_entity, crate::editor::ENTITY_CLASSES[0])
    }

    /// The recent texture count, kept between 1 and 100.
    pub fn recent_texture_count(&self) -> usize {
        self.recent_textures.clamp(1, 100)
    }
}

/// How the texture browser loads its thumbnails.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextureBrowserOptions {
    /// Largest side of a thumbnail in pixels; larger looks sharper but loads slower.
    pub thumbnail_size: u32,
    /// Background threads loading thumbnails.
    pub threads: usize,
    /// Thumbnails kept in memory before they are dropped and reloaded as needed.
    pub cache: usize,
}

impl Default for TextureBrowserOptions {
    fn default() -> Self {
        Self {
            thumbnail_size: 256,
            threads: 4,
            cache: 2500,
        }
    }
}

impl TextureBrowserOptions {
    /// The thumbnail size, kept between 64 and 1024 pixels.
    pub fn thumbnail_side(&self) -> u32 {
        self.thumbnail_size.clamp(64, 1024)
    }

    /// The thread count, kept between 1 and 32.
    pub fn thread_count(&self) -> usize {
        self.threads.clamp(1, 32)
    }

    /// The cache size, kept between 200 and 50000 thumbnails.
    pub fn cache_size(&self) -> usize {
        self.cache.clamp(200, 50_000)
    }
}

/// The texture browser's filters and layout, kept between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextureBrowserView {
    /// How many cards fit across the grid.
    pub per_row: usize,
    /// Put the cards under a heading for each folder.
    pub group_by_folder: bool,
    /// Show the pane that describes the clicked material.
    pub show_details: bool,
    /// Materials used last, the latest first.
    pub recent: Vec<String>,
    /// Materials starred to keep at hand.
    pub favourites: Vec<String>,
    /// Show only materials the map uses.
    pub used_only: bool,
    /// Hide model, particle, sprite and interface materials.
    pub brush_only: bool,
    /// Text the search box held.
    pub filter: String,
    /// Earlier searches, the latest first.
    pub filter_history: Vec<String>,
    /// `%keywords` every shown material must have.
    pub keywords: String,
    /// The folder the list is narrowed to, if any, such as `brick` or `metal/trim`.
    pub folder: Option<String>,
    /// Folders and archives whose materials are hidden, by path.
    pub hidden_sources: Vec<PathBuf>,
    pub show_opaque: bool,
    pub show_translucent: bool,
    pub show_self_illum: bool,
    pub show_envmap: bool,
    pub show_errors: bool,
    pub show_alpha: bool,
}

impl Default for TextureBrowserView {
    fn default() -> Self {
        Self {
            per_row: 7,
            group_by_folder: true,
            show_details: true,
            recent: Vec::new(),
            favourites: Vec::new(),
            used_only: false,
            brush_only: true,
            filter: String::new(),
            filter_history: Vec::new(),
            keywords: String::new(),
            folder: None,
            hidden_sources: Vec::new(),
            show_opaque: true,
            show_translucent: true,
            show_self_illum: true,
            show_envmap: true,
            show_errors: true,
            show_alpha: false,
        }
    }
}

/// Which models the model browser lists, by what they can be used as.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKinds {
    #[default]
    All,
    /// Models `prop_static` can show: compiled as static props, without prop data.
    Static,
    /// Models `prop_physics` takes: with prop data and a collision model.
    Physics,
}

/// The soundscape browser's filters, kept between runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundscapeBrowserView {
    /// Show only soundscapes the map's entities use.
    pub used_only: bool,
    /// Text the search box held.
    pub filter: String,
    /// Earlier searches, the latest first.
    pub filter_history: Vec<String>,
    /// The script file the list is narrowed to, if any, such as
    /// `scripts/soundscapes_town.txt`.
    pub file: Option<String>,
    /// Play each soundscape as soon as it is picked in the list, without pressing
    /// Listen.
    #[serde(alias = "follow_selection")]
    pub listen_on_select: bool,
}

/// What water mirrors in the 3D views, as the game's Water Detail setting has it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterReflections {
    /// The 2D skybox alone, which costs next to nothing.
    Sky,
    /// The world's brushes and displacements, and props where the material asks for them:
    /// "Reflect world" in the game, and what it starts with.
    #[default]
    World,
    /// Props on all water: "Reflect all" in the game.
    Everything,
}

impl WaterReflections {
    pub const ALL: [Self; 3] = [Self::Sky, Self::World, Self::Everything];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sky => "Sky only",
            Self::World => "World",
            Self::Everything => "World and props",
        }
    }
}

/// Which particle systems the 3D views play.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParticleShow {
    /// None.
    Off,
    /// Those of the selected entities.
    Selected,
    /// Those that play when the map starts, and those of the selected entities.
    #[default]
    All,
}

impl ParticleShow {
    pub const ALL: [Self; 3] = [Self::Off, Self::Selected, Self::All];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Selected => "Selected only",
            Self::All => "All",
        }
    }
}

/// Which of the game's sounds the sound browser lists.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundKinds {
    /// The sound files under `sound/`.
    #[default]
    Files,
    /// The game sounds the sound scripts and Lua files define.
    Scripts,
}

/// The sound browser's filters, kept between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundBrowserView {
    pub kinds: SoundKinds,
    /// Show only sounds the map's entities use.
    pub used_only: bool,
    /// Show only starred sounds.
    pub starred_only: bool,
    /// Text the search box held.
    pub filter: String,
    /// Earlier searches, the latest first.
    pub filter_history: Vec<String>,
    /// The folder under `sound/` the files are narrowed to, if any, such as
    /// `ambient/atmosphere`.
    pub folder: Option<String>,
    /// The script or Lua file the game sounds are narrowed to, if any, such as
    /// `scripts/game_sounds_ambient_generic.txt`.
    pub script: Option<String>,
    /// Folders and archives whose sound files are hidden, by path.
    pub hidden_sources: Vec<PathBuf>,
    /// Sounds used last, the latest first.
    pub recent: Vec<String>,
    /// Sounds starred to keep at hand.
    pub favourites: Vec<String>,
    /// Play each sound as soon as it is picked in the list, without pressing Play.
    pub listen_on_select: bool,
    /// Which kinds of file show.
    pub show_wav: bool,
    pub show_mp3: bool,
    pub show_ogg: bool,
}

impl Default for SoundBrowserView {
    fn default() -> Self {
        Self {
            kinds: SoundKinds::Files,
            used_only: false,
            starred_only: false,
            filter: String::new(),
            filter_history: Vec::new(),
            folder: None,
            script: None,
            hidden_sources: Vec::new(),
            recent: Vec::new(),
            favourites: Vec::new(),
            listen_on_select: true,
            show_wav: true,
            show_mp3: true,
            show_ogg: true,
        }
    }
}

impl SoundBrowserView {
    /// Drops what narrows the list to part of a game's sounds: the search text, the
    /// folder and the script file.
    pub fn clear_search(&mut self) {
        self.filter.clear();
        self.folder = None;
        self.script = None;
    }
}

impl TextureBrowserView {
    /// Drops what narrows the list to part of a game's materials: the search text, the
    /// keywords and the folder.
    pub fn clear_search(&mut self) {
        self.filter.clear();
        self.keywords.clear();
        self.folder = None;
    }
}

impl ModelBrowserView {
    /// Drops what narrows the list to part of a game's models: the search text and the
    /// folder.
    pub fn clear_search(&mut self) {
        self.filter.clear();
        self.folder = None;
    }
}

impl SoundscapeBrowserView {
    /// Drops what narrows the list to part of a game's soundscapes: the search text and
    /// the script file.
    pub fn clear_search(&mut self) {
        self.filter.clear();
        self.file = None;
    }
}

/// The particle browser's filters and layout, kept between runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParticleBrowserView {
    /// Text the search box held.
    pub filter: String,
    /// Earlier searches, the latest first.
    pub filter_history: Vec<String>,
    /// The particle file the list is narrowed to, if any, such as `particles/fire_01.pcf`.
    pub file: Option<String>,
    /// Show only effects the map's entities play.
    pub used_only: bool,
    /// Show only starred effects.
    pub starred_only: bool,
    /// Show only effects the game would load.
    pub loaded_only: bool,
    /// Effects starred to keep at hand.
    pub favourites: Vec<String>,
    /// How many times faster than in the game the preview plays.
    pub speed: f64,
    /// Width and height of the window when it was last open.
    pub size: [f32; 2],
}

impl Default for ParticleBrowserView {
    fn default() -> Self {
        Self {
            filter: String::new(),
            filter_history: Vec::new(),
            file: None,
            used_only: false,
            starred_only: false,
            loaded_only: false,
            favourites: Vec::new(),
            speed: 1.0,
            size: [1120.0, 700.0],
        }
    }
}

impl ParticleBrowserView {
    /// Drops what narrows the list to part of a game's effects: the search text and the
    /// file.
    pub fn clear_search(&mut self) {
        self.filter.clear();
        self.file = None;
    }
}

/// The model browser's filters and layout, kept between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelBrowserView {
    /// How many cards fit across the grid.
    pub per_row: usize,
    /// Put the cards under a heading for each folder.
    pub group_by_folder: bool,
    /// Models used last, the latest first.
    pub recent: Vec<String>,
    /// Models starred to keep at hand.
    pub favourites: Vec<String>,
    /// Show only models the map's entities use.
    pub used_only: bool,
    /// Text the search box held.
    pub filter: String,
    /// Earlier searches, the latest first.
    pub filter_history: Vec<String>,
    /// The folder under `models/` the list is narrowed to, if any, such as
    /// `props_c17` or `props/de_dust`.
    pub folder: Option<String>,
    /// Folders and archives whose models are hidden, by path.
    pub hidden_sources: Vec<PathBuf>,
    pub kinds: ModelKinds,
    /// Show the pane that previews the clicked model.
    pub show_preview: bool,
    /// Draw a checkerboard behind the preview.
    pub show_backdrop: bool,
}

impl Default for ModelBrowserView {
    fn default() -> Self {
        Self {
            per_row: 6,
            group_by_folder: true,
            recent: Vec::new(),
            favourites: Vec::new(),
            used_only: false,
            filter: String::new(),
            filter_history: Vec::new(),
            folder: None,
            hidden_sources: Vec::new(),
            kinds: ModelKinds::All,
            show_preview: true,
            show_backdrop: false,
        }
    }
}

/// How the window itself looks and draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InterfaceOptions {
    /// Size of menus, panels and text, where 1 is normal.
    pub scale: f32,
    /// Wait for the screen's refresh before showing each frame. Takes effect on restart;
    /// `MALLET_PRESENT` overrides it.
    pub vsync: bool,
    /// When the Christmas look shows: snow over the window and a garland along the top
    /// of the viewports.
    pub festive: crate::festive::FestiveMode,
    /// Steps a second a held spin arrow takes when it starts repeating. It speeds up to five
    /// times this the longer the arrow is held.
    pub spin_repeat: f64,
    /// Seconds a spin arrow has to be held before it starts repeating, so a short press
    /// takes a single step.
    pub spin_delay: f64,
    /// Where the panes of the object panel sit: stacked or tabbed in the docks on the left
    /// and right of the window, floating over it, or hidden, and how wide the docks are.
    pub docks: DockLayout,
    /// The width of the object panel in settings saved before it was split into panes that
    /// dock on either side. It is read once, into [`Self::docks`], and not written again.
    #[serde(skip_serializing)]
    side_panel_width: Option<f32>,
    /// Which viewports are shown, where they lie and what each one shows. Dragging the
    /// lines between the viewports, splitting, closing and moving them and changing their
    /// view types set it.
    pub viewports: ViewportLayout,
    /// Where the bars and panels around the viewports sit, and which of them are hidden.
    pub panels: PanelOptions,
    /// Where the four viewports met in settings saved before viewports could be split,
    /// closed and moved. It is read once, into [`Self::viewports`], and not written again.
    #[serde(skip_serializing)]
    viewport_split: Option<[f32; 2]>,
}

impl Default for InterfaceOptions {
    fn default() -> Self {
        Self {
            scale: 1.0,
            vsync: true,
            festive: crate::festive::FestiveMode::default(),
            spin_repeat: 4.0,
            spin_delay: 0.5,
            docks: DockLayout::default(),
            side_panel_width: None,
            viewports: ViewportLayout::default(),
            panels: PanelOptions::default(),
            viewport_split: None,
        }
    }
}

/// Where a bar or panel around the viewports sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelPlace {
    Top,
    Bottom,
    Left,
    Right,
    Hidden,
}

impl PanelPlace {
    /// The places a bar that runs across the window can take.
    pub const BAR: [PanelPlace; 3] = [Self::Top, Self::Bottom, Self::Hidden];
    /// The places a panel that runs down the window can take.
    pub const SIDE: [PanelPlace; 3] = [Self::Left, Self::Right, Self::Hidden];

    /// The place's name in menus and Mallet Options.
    pub fn label(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Bottom => "Bottom",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Hidden => "Hidden",
        }
    }

    /// This place if it is one of `allowed`, and `fallback` otherwise.
    fn among(self, allowed: [PanelPlace; 3], fallback: PanelPlace) -> PanelPlace {
        if allowed.contains(&self) {
            self
        } else {
            fallback
        }
    }
}

/// Where the bars around the viewports sit. The toolbar and the map tabs go along the top
/// or the bottom of the window and the tool palette along its left or right side, and any
/// of them can be hidden. The toolbar and the tool palette can float over the window
/// instead. The panes of the object panel have places of their own in
/// [`InterfaceOptions::docks`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelOptions {
    pub toolbar: PanelPlace,
    pub tabs: PanelPlace,
    pub tool_palette: PanelPlace,
    /// Whether the toolbar floats over the window, wherever [`Self::toolbar`] has it.
    pub toolbar_floating: bool,
    /// Whether the tool palette floats over the window, wherever [`Self::tool_palette`]
    /// has it.
    pub tool_palette_floating: bool,
    /// Where the whole object panel sat in settings saved before it was split into panes.
    /// It is read once, into [`InterfaceOptions::docks`], and not written again.
    #[serde(skip_serializing)]
    object_panel: Option<PanelPlace>,
}

impl Default for PanelOptions {
    fn default() -> Self {
        Self {
            toolbar: PanelPlace::Top,
            tabs: PanelPlace::Top,
            tool_palette: PanelPlace::Left,
            toolbar_floating: false,
            tool_palette_floating: false,
            object_panel: None,
        }
    }
}

impl PanelOptions {
    /// Where the toolbar sits: along the top unless it is at the bottom or hidden.
    pub fn toolbar(&self) -> PanelPlace {
        self.toolbar.among(PanelPlace::BAR, PanelPlace::Top)
    }

    /// Where the map tabs sit: along the top unless they are at the bottom or hidden.
    pub fn tabs(&self) -> PanelPlace {
        self.tabs.among(PanelPlace::BAR, PanelPlace::Top)
    }

    /// Where the tool palette sits: on the left unless it is on the right or hidden.
    pub fn tool_palette(&self) -> PanelPlace {
        self.tool_palette.among(PanelPlace::SIDE, PanelPlace::Left)
    }
}

/// Width a dock of the object panel starts at, in points.
pub const DEFAULT_SIDE_PANEL_WIDTH: f32 = 264.0;

/// Narrowest and widest a dock of the object panel can be dragged, in points.
pub const SIDE_PANEL_WIDTHS: std::ops::RangeInclusive<f32> = 200.0..=720.0;

impl InterfaceOptions {
    /// Brings settings read from a file into a state Mallet can use. A viewport layout or
    /// a dock layout that cannot be shown is put right. What older settings held instead of
    /// them is carried over: the place the four viewports met becomes a viewport layout,
    /// and the side and width of the whole object panel become those of the docks.
    pub fn upgrade(&mut self) {
        if let Some(shares) = self.viewport_split.take() {
            if self.viewports == ViewportLayout::default() {
                self.viewports = ViewportLayout::quad(shares);
            }
        }
        self.viewports = std::mem::take(&mut self.viewports).sanitized();
        if let Some(width) = self.side_panel_width.take() {
            self.docks.left_width = width;
            self.docks.right_width = width;
        }
        match self.panels.object_panel.take() {
            Some(PanelPlace::Left) => self.docks.move_all_left(),
            Some(PanelPlace::Hidden) => self.docks.hide_all(),
            _ => {}
        }
        self.docks = std::mem::take(&mut self.docks).sanitized();
    }

    /// The interface scale, kept between 0.5 and 3.
    pub fn zoom(&self) -> f32 {
        if self.scale.is_finite() {
            self.scale.clamp(0.5, 3.0)
        } else {
            1.0
        }
    }

    /// The spin arrow repeat rate in steps a second, kept between 1 and 20.
    pub fn spin_repeat_rate(&self) -> f64 {
        if self.spin_repeat.is_finite() {
            self.spin_repeat.clamp(1.0, 20.0)
        } else {
            4.0
        }
    }

    /// The spin arrow hold delay in seconds, kept between 0.1 and 2.
    pub fn spin_delay_seconds(&self) -> f64 {
        if self.spin_delay.is_finite() {
            self.spin_delay.clamp(0.1, 2.0)
        } else {
            0.5
        }
    }
}

/// The MCP server AI agents connect to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentOptions {
    /// Run the server. Takes effect on restart.
    pub enabled: bool,
    /// The port it listens on, on 127.0.0.1. Takes effect on restart.
    pub port: u16,
    /// Give agents their own tab, camera, views, grid, selection and tools, and refuse
    /// the tools that drive the window, so the user can keep working while an agent
    /// edits. Takes effect at once.
    pub own_view: bool,
    /// Publish the independent MCP camera in shared tabs.
    pub share_camera: bool,
    pub guest_color: Option<[u8; 3]>,
    pub nickname: String,
}

impl Default for AgentOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            port: crate::mcp::DEFAULT_PORT,
            own_view: true,
            share_camera: true,
            guest_color: None,
            nickname: "Codex".into(),
        }
    }
}

/// How the sound preview plays a map's soundscapes and ambient sounds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundOptions {
    /// Play what a player standing at the 3D camera would hear.
    pub preview: bool,
    /// The preview's volume, 1 being the game's own at full volume.
    pub volume: f64,
    /// Play the soundscape the camera is in.
    pub soundscapes: bool,
    /// Play the `ambient_generic`s that are looped and do not start silent.
    pub ambient_generics: bool,
    /// Make sounds behind world brushes quieter, as the game does.
    pub occlusion: bool,
    /// Fall silent while another program's window is the active one.
    pub mute_unfocused: bool,
    /// Name the soundscape playing in the 3D view's corner.
    pub show_status: bool,
}

impl Default for SoundOptions {
    fn default() -> Self {
        Self {
            preview: false,
            volume: 1.0,
            soundscapes: true,
            ambient_generics: true,
            occlusion: true,
            mute_unfocused: true,
            show_status: true,
        }
    }
}

/// What Mallet shows on the user's Discord profile while it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordOptions {
    /// Show Mallet as the current activity when Discord is running. Takes effect at once.
    pub enabled: bool,
    /// Name the map being edited; off shows only that a map is being edited.
    pub show_map_name: bool,
}

impl Default for DiscordOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            show_map_name: true,
        }
    }
}

/// Whether Mallet looks for newer releases, and what it last found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateOptions {
    /// Ask GitHub for a newer release when Mallet starts and every two minutes while it
    /// is open. The name is kept from when it only checked at start, so saved settings load.
    pub check_on_start: bool,
    /// A release whose notice the user chose not to see again, by its tag.
    pub skipped: Option<String>,
    /// When Mallet last asked GitHub, in seconds since 1970.
    pub last_check: Option<u64>,
    /// The newest release GitHub named then, offered until the next check.
    pub latest: Option<crate::update::Release>,
}

impl Default for UpdateOptions {
    fn default() -> Self {
        Self {
            check_on_start: true,
            skipped: None,
            last_check: None,
            latest: None,
        }
    }
}

/// A colour of the views, as red, green and blue from 0 to 255.
pub type Rgb = [u8; 3];

/// The colours the viewports are drawn with, Hammer's by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorOptions {
    /// Behind everything in every view.
    pub background: Rgb,
    /// Ordinary grid lines in the 2D views.
    pub grid: Rgb,
    /// Grid lines at every highlight spacing.
    pub grid_highlight: Rgb,
    /// Grid lines at every major spacing.
    pub grid_major: Rgb,
    /// The lines through the world origin.
    pub axis: Rgb,
    /// Selected brushes and entities.
    pub selection: Rgb,
    /// The Block tool's box, the entity marker and the selection marquee.
    pub tool: Rgb,
    /// The box and handles around the selection.
    pub handles: Rgb,
    /// The outline of faces the texture tool has selected.
    pub selected_faces: Rgb,
    /// The 3D view's camera drawn in the 2D views.
    pub camera: Rgb,
    /// Outlines of selected brushes, displacements and boxed entities in the 3D view, and
    /// the glow around everything selected while `glow_by_kind` is off.
    pub selection_3d: Rgb,
    /// Boxes around selected props in the 3D view.
    pub prop_box_3d: Rgb,
    /// Whether each kind of selected thing glows in its own colour in the 3D view. Off,
    /// as it is at first, they all glow in `selection_3d`, as Hammer++ draws its one glow.
    pub glow_by_kind: bool,
    /// The glow around selected props in the 3D view.
    pub glow_props: Rgb,
    /// The glow around selected editor icons in the 3D view.
    pub glow_icons: Rgb,
    /// The glow around selected sprites in the 3D view.
    pub glow_sprites: Rgb,
    /// The glow around selected text in the 3D view.
    pub glow_text: Rgb,
    /// The map border at ±16384 units, past which nothing compiles.
    pub map_border: Rgb,
}

impl Default for ColorOptions {
    fn default() -> Self {
        Self {
            background: [0, 0, 0],
            grid: [38, 38, 38],
            grid_highlight: [65, 65, 65],
            grid_major: [100, 46, 0],
            axis: [0, 100, 100],
            selection: [255, 0, 0],
            tool: [255, 255, 255],
            handles: [255, 255, 255],
            selected_faces: [255, 210, 60],
            camera: [255, 40, 40],
            selection_3d: [255, 255, 0],
            prop_box_3d: [64, 192, 255],
            glow_by_kind: false,
            glow_props: [255, 255, 0],
            glow_icons: [255, 140, 0],
            glow_sprites: [255, 90, 255],
            glow_text: [120, 255, 80],
            map_border: [230, 90, 40],
        }
    }
}

/// `value` trimmed, or `fallback` when it is blank.
fn non_blank(value: &str, fallback: &str) -> String {
    let value = value.trim();
    if value.is_empty() { fallback } else { value }.to_owned()
}

/// Programs chosen in Mallet Options. `None` means "find it automatically".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolPaths {
    pub vbsp: Option<PathBuf>,
    pub vvis: Option<PathBuf>,
    pub vrad: Option<PathBuf>,
    pub vbspinfo: Option<PathBuf>,
    pub bspzip: Option<PathBuf>,
    pub sourcecubemap: Option<PathBuf>,
    pub game: Option<PathBuf>,
    pub studiomdl: Option<PathBuf>,
}

impl ToolPaths {
    pub fn get(&self, tool: ToolKind) -> Option<&PathBuf> {
        match tool {
            ToolKind::Vbsp => self.vbsp.as_ref(),
            ToolKind::Vvis => self.vvis.as_ref(),
            ToolKind::Vrad => self.vrad.as_ref(),
            ToolKind::Vbspinfo => self.vbspinfo.as_ref(),
            ToolKind::Bspzip => self.bspzip.as_ref(),
            ToolKind::SourceCubemap => self.sourcecubemap.as_ref(),
            ToolKind::Game => self.game.as_ref(),
            ToolKind::Studiomdl => self.studiomdl.as_ref(),
        }
    }

    pub fn set(&mut self, tool: ToolKind, path: Option<PathBuf>) {
        let slot = match tool {
            ToolKind::Vbsp => &mut self.vbsp,
            ToolKind::Vvis => &mut self.vvis,
            ToolKind::Vrad => &mut self.vrad,
            ToolKind::Vbspinfo => &mut self.vbspinfo,
            ToolKind::Bspzip => &mut self.bspzip,
            ToolKind::SourceCubemap => &mut self.sourcecubemap,
            ToolKind::Game => &mut self.game,
            ToolKind::Studiomdl => &mut self.studiomdl,
        };
        *slot = path;
    }

    /// The folders of the compile tools chosen by hand, in the order of the tools. The
    /// other tools are looked for there too, so choosing one program of a set finds the
    /// rest.
    pub fn folders(&self) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = Vec::new();
        for tool in ToolKind::COMPILERS {
            let folder = self
                .get(tool)
                .and_then(|path| path.parent())
                .filter(|folder| !folder.as_os_str().is_empty());
            if let Some(folder) = folder {
                if !folders.iter().any(|known| known == folder) {
                    folders.push(folder.to_path_buf());
                }
            }
        }
        folders
    }
}

/// How compiles behave.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompileOptions {
    /// Save the map before compiling it, so the compile sees the latest changes.
    pub save_before: bool,
    /// Run the compilers below normal priority so the editor stays responsive.
    pub low_priority: bool,
    /// Flash the taskbar button when a compile ends.
    pub notify: bool,
    /// Show the leak line in the views when VBSP finds a leak.
    pub load_pointfile: bool,
    /// Keep each compile's log in `%APPDATA%\Mallet\logs`.
    pub keep_logs: bool,
    /// The folder beside a `.mallet` map that its VMF copy, BSP and logs are compiled in.
    pub compile_folder: String,
    /// Lines of compiler output the compile window keeps; older ones are dropped.
    pub output_lines: usize,
    /// The preset the compile window starts with and Shift+F9 runs.
    pub last_preset: String,
    /// Whether F9 opens the compile window rather than the normal Run Map dialog, as
    /// Hammer remembers its expert mode.
    pub expert: bool,
    /// The normal Run Map dialog's choices.
    pub run_map: crate::compile::RunMapOptions,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            save_before: true,
            low_priority: true,
            notify: true,
            load_pointfile: true,
            keep_logs: true,
            compile_folder: crate::compile::COMPILE_FOLDER.to_owned(),
            output_lines: 50_000,
            last_preset: "Normal".to_owned(),
            expert: false,
            run_map: crate::compile::RunMapOptions::default(),
        }
    }
}

impl CompileOptions {
    /// The compile folder's name, or Mallet's own when the setting is blank or names
    /// anything but a plain folder beside the map.
    pub fn folder_name(&self) -> String {
        let name = self.compile_folder.trim();
        let plain = !name.is_empty() && !name.contains(['/', '\\', ':']) && name != "." && name != "..";
        if plain { name } else { crate::compile::COMPILE_FOLDER }.to_owned()
    }

    /// The output line limit, kept between 1000 and 1000000.
    pub fn line_limit(&self) -> usize {
        self.output_lines.clamp(1000, 1_000_000)
    }
}

/// Default reach of the 3D camera's view pyramid in the 2D views, in units.
pub const DEFAULT_CAMERA_PREVIEW_LENGTH: f64 = 256.0;
/// How strongly 3D Shaded Textured shades faces until the options say otherwise.
pub const DEFAULT_SHADE_STRENGTH: f64 = 0.9;

/// How the viewports look and move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewOptions {
    pub net_graph: bool,
    /// Show the displacement vertices the compiler collapses, as pink squares in the 3D
    /// views: Hammer's Displacement Edge Collapse.
    pub collapsed_vertices: bool,
    /// Tint the displacement triangles a player cannot walk on in the 3D views: red where
    /// they are too steep to walk on, yellow where they are too steep to build on, as Hammer
    /// tags them.
    pub walkable_triangles: bool,
    /// Draw lines between the selected entities and the entities their outputs reach.
    pub connections: bool,
    /// Draw every prop model's triangles as a cyan wireframe in the 2D views.
    pub model_wireframes: bool,
    /// Show and let be clicked in the 2D views only what the 3D camera sees.
    pub only_seen_2d: bool,
    /// Draw brushes with displacements in the 2D views. Hidden, terrain neither clutters
    /// the 2D views nor is picked there, which helps on large outdoor maps.
    pub displacements_2d: bool,
    /// Draw tool faces the compilers remove in the 3D views: clip, trigger, hint, skip,
    /// origin, areaportal and the like.
    pub tool_textures: bool,
    /// Draw nodraw faces in the 3D views.
    pub nodraw: bool,
    /// Draw sky faces in the 3D views; hidden, the 2D skybox behind them shows through.
    pub sky_textures: bool,
    /// Draw the 3D skybox behind the map's sky faces in the 3D views, around the
    /// sky_camera and scaled up as the game shows it.
    pub skybox_3d: bool,
    /// Hide props in the 3D views past their fade distance (`fademaxdist`), as the game
    /// does.
    pub prop_fades: bool,
    /// Draw props with the simpler level-of-detail meshes their models carry as they get
    /// smaller on screen, at the distances the game switches them.
    pub model_lods: bool,
    /// Leave out brush faces and props in the 3D views that are wholly hidden behind
    /// what is in front of them.
    pub occlusion_culling: bool,
    /// Let the brushes that instances place hide the glow sprites behind them in the 3D
    /// views, as they do in the game. Turned off, those brushes hide no glow; the map's
    /// own brushes and every prop, those of instances too, still do.
    pub instances_hide_glows: bool,
    /// Leave out the faces of props seen from behind in the 3D views and in the pictures
    /// of models, as the game does, unless their material has `$nocull`. Turned off, every
    /// face of a prop shows from both sides.
    pub one_sided_props: bool,
    /// Which particle systems the 3D views play.
    pub particles: ParticleShow,
    /// The most particles the 3D views show at once, from 1000 to 100000.
    pub particle_limit: u32,
    /// How far away particle systems still play, in units; 0 for as far as the game shows
    /// each of them.
    pub particle_distance: f64,
    /// What water mirrors in the 3D views.
    pub water_reflections: WaterReflections,
    /// Draw editor-only helpers in the 3D views: point entity boxes, editor sprites and
    /// the editor models some classes show.
    pub helpers: bool,
    /// How far the 3D view draws the map, in units. The 3D skybox shows whatever this is.
    pub draw_distance: f64,
    /// Horizontal field of view of the 3D view, in degrees.
    pub fov: f64,
    /// The most frames Mallet draws each second, from 10 to 1000; 0 for no limit.
    pub fps_limit: u32,
    /// How strongly 3D Shaded Textured darkens faces that point away from its light, from
    /// 0 for none to 1 for the most.
    pub shade_strength: f64,
    /// Draw the 3D view's camera and what it sees in the 2D views.
    pub camera_preview: bool,
    /// How far ahead of the camera its view pyramid reaches in the 2D views, in units.
    pub camera_preview_length: f64,
    /// 3D camera speed in units per second.
    pub camera_speed: f64,
    /// Degrees turned per point of mouse movement in mouselook.
    pub look_sensitivity: f64,
    /// Grid size of new maps.
    pub default_grid: f64,
    /// How far one mouse wheel notch scrolls the texture browser, as a share of a card's
    /// height, from 0.25 to 2.
    pub texture_scroll: f64,
    /// Degrees per second the arrow keys turn the 3D camera.
    pub turn_speed: f64,
    /// How fast the movement keys speed the 3D camera up, in units per second squared.
    pub flight_acceleration: f64,
    /// Units one mouse wheel notch moves the 3D camera.
    pub wheel_step: f64,
    /// The share of the camera speed flown while holding Alt in mouselook.
    pub crouch_speed: f64,
    /// How much one mouse wheel notch zooms a 2D view.
    pub zoom_step: f64,
    /// Grid lines closer than this many pixels are thinned out.
    pub grid_min_pixels: f64,
    /// Units between highlighted grid lines; 0 for none.
    pub grid_highlight: f64,
    /// Units between major grid lines; 0 for none.
    pub grid_major: f64,
    /// How close, in pixels, a click must be to a brush's outline to select it.
    pub pick_tolerance: f64,
    /// For debugging: draw the plane a move drag slides the selection along in the 3D view.
    pub debug_drag_plane: bool,
    /// Outline what the mouse is over in the 3D views: what a click would select, or the
    /// face the texture tool would pick.
    pub hover_highlight: bool,
    /// Show a line in the 3D view that says what the mouse does with the tool in hand.
    pub tool_hints: bool,
    /// New maps start with the grid shown on brush faces in the 3D views. A map that was
    /// saved keeps what it was saved with.
    pub grid_3d_new_maps: bool,
    /// Draw the map border at ±16384 units in the 2D views.
    pub map_border_2d: bool,
    /// Draw the map border at ±16384 units in the 3D views.
    pub map_border_3d: bool,
    /// Draw the 3D views' map border over brushes and props instead of hiding it behind
    /// them.
    pub map_border_through: bool,
    /// End the 2D views' grid at the map border, as Hammer does.
    pub grid_stops_at_border: bool,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            net_graph: true,
            collapsed_vertices: false,
            walkable_triangles: false,
            connections: true,
            model_wireframes: false,
            only_seen_2d: false,
            displacements_2d: true,
            tool_textures: true,
            helpers: true,
            nodraw: true,
            sky_textures: true,
            skybox_3d: true,
            prop_fades: true,
            model_lods: true,
            occlusion_culling: true,
            instances_hide_glows: true,
            one_sided_props: true,
            particles: ParticleShow::All,
            particle_limit: 20_000,
            particle_distance: 0.0,
            water_reflections: WaterReflections::World,
            draw_distance: crate::view3d::DEFAULT_DRAW_DISTANCE,
            fov: crate::view3d::DEFAULT_FOV,
            fps_limit: 0,
            shade_strength: DEFAULT_SHADE_STRENGTH,
            camera_preview: true,
            camera_preview_length: DEFAULT_CAMERA_PREVIEW_LENGTH,
            camera_speed: crate::view3d::DEFAULT_MOVE_SPEED,
            look_sensitivity: crate::view3d::DEFAULT_LOOK_SENSITIVITY,
            default_grid: 64.0,
            texture_scroll: 1.0,
            turn_speed: crate::view3d::DEFAULT_TURN_SPEED,
            flight_acceleration: crate::view3d::DEFAULT_ACCELERATION,
            wheel_step: crate::view3d::DEFAULT_WHEEL_STEP,
            crouch_speed: crate::view3d::DEFAULT_CROUCH_SPEED,
            zoom_step: crate::view2d::DEFAULT_ZOOM_STEP,
            grid_min_pixels: 4.0,
            grid_highlight: 64.0,
            grid_major: 1024.0,
            pick_tolerance: 4.0,
            debug_drag_plane: false,
            hover_highlight: true,
            tool_hints: true,
            grid_3d_new_maps: false,
            map_border_2d: true,
            map_border_3d: true,
            map_border_through: false,
            grid_stops_at_border: true,
        }
    }
}

impl ViewOptions {
    /// What [`Self::particle_limit`] may be.
    pub const PARTICLE_LIMITS: std::ops::RangeInclusive<u32> = 1000..=100_000;

    /// The most particles the 3D views show at once.
    pub fn particle_limit(&self) -> u32 {
        self.particle_limit.clamp(*Self::PARTICLE_LIMITS.start(), *Self::PARTICLE_LIMITS.end())
    }

    /// The least time between the starts of two frames under the frame rate limit, or
    /// `None` when there is no limit.
    pub fn frame_budget(&self) -> Option<Duration> {
        (self.fps_limit > 0).then(|| Duration::from_secs_f64(1.0 / f64::from(self.fps_limit.clamp(10, 1000))))
    }

    /// How strongly 3D Shaded Textured shades faces, from 0 to 1.
    pub fn shade_strength(&self) -> f32 {
        finite_or(self.shade_strength, DEFAULT_SHADE_STRENGTH).clamp(0.0, 1.0) as f32
    }
}

impl Config {
    /// Loads the settings, or defaults when there are none yet or they cannot be read.
    pub fn load() -> Self {
        let Some(path) = config_path() else {
            return Self::default();
        };
        if path.is_file() || profile().is_none() {
            return Self::load_from(&path);
        }
        // A new profile starts from the main settings, without their map history.
        let main = platform_data_dir().map(|dir| dir.join("Mallet").join("config.json"));
        let mut config = main.map_or_else(Self::default, |main| Self::load_from(&main));
        config.recent_maps.clear();
        config
    }

    /// Puts a map at the top of the recent list, keeping it short and free of repeats.
    pub fn remember_map(&mut self, path: &Path) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        let key = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
        let wanted = key(&path);
        self.recent_maps.retain(|recent| key(recent) != wanted);
        self.recent_maps.insert(0, path);
        self.recent_maps.truncate(self.files.recent_map_count());
    }

    /// Loads settings from a file, or defaults when it is missing or unreadable.
    ///
    /// A file that is there but cannot be read as settings is copied aside as
    /// `config.unreadable.json` first, so the defaults saved over it later do not lose it.
    pub fn load_from(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(mut config) => {
                config.interface.upgrade();
                config
            }
            Err(_) => {
                let _ = fs::copy(path, path.with_file_name("config.unreadable.json"));
                Self::default()
            }
        }
    }

    /// Writes the settings, creating the folder if needed.
    pub fn save(&self) -> Result<(), String> {
        let path = config_path().ok_or("Mallet's settings folder is unavailable, so settings cannot be saved")?;
        self.save_to(&path)
    }

    /// Writes the settings to a file beside `path`, then moves it into place, so a write
    /// cut short, such as when Mallet is closed mid-save, never leaves half a file.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(|error| plain_io_error(&error))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        let partial = path.with_extension("json.partial");
        fs::write(&partial, text).map_err(|error| plain_io_error(&error))?;
        fs::rename(&partial, path).map_err(|error| plain_io_error(&error))
    }
}

/// The most maps File > Recent Maps can be set to keep.
pub const MAX_RECENT_MAPS: usize = 50;

/// The `MALLET_PROFILE` in use, if any: a separate set of settings and layouts, as test
/// copies use.
pub fn profile() -> Option<String> {
    std::env::var("MALLET_PROFILE")
        .ok()
        .map(|profile| profile.trim().to_owned())
        .filter(|profile| !profile.is_empty())
}

/// Whether `MALLET_OFFSCREEN` asks for the main window to start off the screen and
/// without taking the keyboard, as test copies driven by a program do, so they never
/// open over your work. Any value turns it on except an empty one, `0` and `off`.
pub fn starts_offscreen() -> bool {
    std::env::var("MALLET_OFFSCREEN").is_ok_and(|value| !matches!(value.trim(), "" | "0" | "off"))
}

/// The name of Mallet's folder in `%APPDATA%`: `Mallet`, or `Mallet-<profile>`.
pub fn app_folder() -> String {
    match profile() {
        Some(profile) => format!("Mallet-{profile}"),
        None => "Mallet".to_owned(),
    }
}

/// Mallet's folder holding settings, presets and compile logs.
///
/// Tests get a folder of their own in the temporary folder, so a test that opens a map
/// or changes a setting never writes over the settings of the Mallet you use.
pub fn data_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(std::env::temp_dir().join(format!("mallet-test-settings-{}", std::process::id())));
    }
    platform_data_dir().map(|dir| dir.join(app_folder()))
}

fn config_path() -> Option<PathBuf> {
    data_dir().map(|dir| dir.join("config.json"))
}

/// A program Mallet runs while compiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolKind {
    Vbsp,
    Vvis,
    Vrad,
    Vbspinfo,
    Bspzip,
    SourceCubemap,
    Game,
    Studiomdl,
}

impl ToolKind {
    pub const ALL: [ToolKind; 8] = [
        ToolKind::Vbsp,
        ToolKind::Vvis,
        ToolKind::Vrad,
        ToolKind::Vbspinfo,
        ToolKind::Bspzip,
        ToolKind::SourceCubemap,
        ToolKind::Game,
        ToolKind::Studiomdl,
    ];

    /// The tools that come as a set, in one folder: the compilers and BSPZip.
    pub const COMPILERS: [ToolKind; 5] = [
        ToolKind::Vbsp,
        ToolKind::Vvis,
        ToolKind::Vrad,
        ToolKind::Vbspinfo,
        ToolKind::Bspzip,
    ];

    /// What to tell the user when the tool is not found.
    pub fn missing(self) -> String {
        let hint = match self {
            _ if cfg!(windows) => "",
            ToolKind::Vbsp | ToolKind::Vvis | ToolKind::Vrad | ToolKind::Bspzip => {
                " On Linux, download the free Tools++ compilers, then choose the file vbsp++ there; \
                 Mallet finds the others beside it."
            }
            ToolKind::Vbspinfo | ToolKind::SourceCubemap | ToolKind::Game | ToolKind::Studiomdl => "",
        };
        format!(
            "{} was not found. Set it in Edit > Mallet Options > Compile tools.{hint}",
            self.label()
        )
    }

    /// The file names the tool goes by in a folder of compile tools, best first: the
    /// game's own build, then the Hammer++ or Tools++ build.
    fn file_names(self) -> Vec<String> {
        let name = self.key();
        if cfg!(windows) {
            vec![format!("{name}.exe"), format!("{name}plusplus.exe")]
        } else {
            vec![name.to_owned(), format!("{name}++")]
        }
    }

    /// The name shown in Mallet Options.
    pub fn label(self) -> &'static str {
        match self {
            ToolKind::Vbsp => "VBSP",
            ToolKind::Vvis => "VVIS",
            ToolKind::Vrad => "VRAD",
            ToolKind::Vbspinfo => "VBSPInfo",
            ToolKind::Bspzip => "BSPZip",
            ToolKind::SourceCubemap => "SourceCubemap",
            ToolKind::Game => "Game",
            ToolKind::Studiomdl => "StudioMDL",
        }
    }

    /// The name used in settings and MCP tools.
    pub fn key(self) -> &'static str {
        match self {
            ToolKind::Vbsp => "vbsp",
            ToolKind::Vvis => "vvis",
            ToolKind::Vrad => "vrad",
            ToolKind::Vbspinfo => "vbspinfo",
            ToolKind::Bspzip => "bspzip",
            ToolKind::SourceCubemap => "sourcecubemap",
            ToolKind::Game => "game",
            ToolKind::Studiomdl => "studiomdl",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ToolKind::Vbsp => "Turns the VMF into a BSP: brushes, entities and props.",
            ToolKind::Vvis => "Works out what can be seen from where, so the engine draws less.",
            ToolKind::Vrad => "Bakes the lighting.",
            ToolKind::Vbspinfo => "Prints what a compiled map contains and how close it is to the limits.",
            ToolKind::Bspzip => "Packs files into a BSP.",
            ToolKind::SourceCubemap => "Builds cubemaps on the graphics card without starting the game.",
            ToolKind::Game => "The game to test the map in.",
            ToolKind::Studiomdl => "Compiles models, which Propper uses to turn brushes and props into a model.",
        }
    }

    /// Every existing program that could be this tool, best first: the game's 64-bit
    /// tools, its 32-bit ones and the Hammer++ builds, or for SourceCubemap and the game,
    /// the usual install places. On Linux these are the game's own Linux tools, the
    /// Tools++ builds in its folders or on `PATH`, and the game's start script, then its
    /// Windows build, which the compile starts through Steam and Proton; other Windows
    /// programs are left out, as they cannot be started there. A compile tool is also
    /// looked for in the other installs in `tool_roots`, which a game that ships no
    /// compilers borrows them from, and in `tool_folders`, the folders of the tools chosen
    /// by hand, after the game's own.
    pub fn candidates(self, game_dir: Option<&Path>, tool_roots: &[PathBuf], tool_folders: &[PathBuf]) -> Vec<PathBuf> {
        let root = game_dir.and_then(Path::parent);
        let mut found: Vec<PathBuf> = Vec::new();
        let mut add = |path: PathBuf| {
            // Rebuilding from components gives one kind of slash on Windows.
            let path: PathBuf = path.components().collect();
            if path.is_file() && !found.contains(&path) {
                found.push(path);
            }
        };
        match self {
            ToolKind::SourceCubemap => {
                for folder in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
                    add(folder.join(format!("sourcecubemap{}", std::env::consts::EXE_SUFFIX)));
                }
                #[cfg(windows)]
                {
                    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                        add(Path::new(&local).join("Programs/SourceCubemap/sourcecubemap.exe"));
                    }
                    for program_files in ["ProgramFiles", "ProgramFiles(x86)"] {
                        if let Some(folder) = std::env::var_os(program_files) {
                            add(Path::new(&folder).join("SourceCubemap/sourcecubemap.exe"));
                        }
                    }
                    if let Some(home) = std::env::var_os("USERPROFILE") {
                        add(Path::new(&home).join("SourceCubemap/sourcecubemap.exe"));
                    }
                    for drive in ["C:", "D:", "E:"] {
                        add(PathBuf::from(format!(
                            "{drive}/Github/SourceCubemap/build/release/sourcecubemap.exe"
                        )));
                        add(PathBuf::from(format!("{drive}/SourceCubemap/sourcecubemap.exe")));
                    }
                }
                #[cfg(not(windows))]
                if let Some(home) = std::env::var_os("HOME") {
                    let home = Path::new(&home);
                    add(home.join(".local/bin/sourcecubemap"));
                    add(home.join("SourceCubemap/sourcecubemap"));
                }
            }
            ToolKind::Game => {
                let Some(root) = root else { return found };
                #[cfg(windows)]
                {
                    for name in ["gmod.exe", "hl2.exe", "hl2_win64.exe", "bin/win64/gmod.exe", "csgo.exe"] {
                        add(root.join(name));
                    }
                    if let Some(game) = game_dir.and_then(Path::file_name) {
                        add(root.join(format!("{}.exe", game.to_string_lossy())));
                    }
                }
                #[cfg(not(windows))]
                {
                    add(root.join("hl2.sh"));
                    for name in ["bin/win64/gmod.exe", "gmod.exe", "hl2.exe", "hl2_win64.exe"] {
                        add(root.join(name));
                    }
                }
            }
            _ => {
                let name = self.key();
                let beside_chosen = |add: &mut dyn FnMut(PathBuf)| {
                    for folder in tool_folders {
                        for file in self.file_names() {
                            add(folder.join(file));
                        }
                    }
                };
                let roots: Vec<&Path> = root
                    .into_iter()
                    .chain(tool_roots.iter().map(PathBuf::as_path).filter(|other| Some(*other) != root))
                    .collect();
                if roots.is_empty() {
                    beside_chosen(&mut add);
                    return found;
                }
                #[cfg(windows)]
                for root in &roots {
                    for folder in ["bin/win64", "bin"] {
                        add(root.join(folder).join(format!("{name}.exe")));
                    }
                    for folder in ["bin/win64", "bin"] {
                        add(root.join(folder).join(format!("{name}plusplus.exe")));
                    }
                }
                #[cfg(not(windows))]
                {
                    for root in &roots {
                        for folder in ["bin/linux64", "bin"] {
                            add(root.join(folder).join(name));
                        }
                        for folder in ["bin/linux64", "bin", "bin/win64"] {
                            add(root.join(folder).join(format!("{name}++")));
                        }
                    }
                    for folder in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
                        add(folder.join(format!("{name}++")));
                    }
                }
                beside_chosen(&mut add);
            }
        }
        found
    }
}

impl Config {
    /// The Steam installs to look in, in order: the one chosen in Mallet Options, then
    /// the usual places.
    pub fn steam_dirs(&self) -> Vec<PathBuf> {
        let chosen = self.steam_dir.clone().into_iter();
        chosen.chain(default_steam_dirs()).collect()
    }
}

/// Looks for an installed Source game: the first known game folder found in the Steam
/// libraries listed by the Steam install at `steam_dir`, or in the usual place, in the
/// order Steam lists them.
pub fn detect_game_dir(steam_dir: Option<&Path>) -> Option<PathBuf> {
    let installs = match steam_dir {
        Some(steam) => vec![steam.to_path_buf()],
        None => default_steam_dirs(),
    };
    let mut libraries = installs.clone();
    for steam in &installs {
        let listing = fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
        libraries.extend(
            listing
                .lines()
                .filter(|line| line.trim_start().starts_with("\"path\""))
                .filter_map(|line| line.split('"').nth(3))
                .map(|path| PathBuf::from(path.replace("\\\\", "\\"))),
        );
    }
    libraries.dedup();
    libraries.iter().find_map(|library| {
        KNOWN_GAMES
            .iter()
            .map(|game| library.join("steamapps").join("common").join(game))
            .find(|dir| dir.join("gameinfo.txt").is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_files_load_with_defaults_and_round_trip() {
        let folder = std::env::temp_dir().join(format!("mallet-config-{}", std::process::id()));
        let path = folder.join("config.json");
        fs::create_dir_all(&folder).unwrap();
        fs::write(&path, r#"{ "game_dir": "C:/Games/hl2", "fgds": ["a.fgd"] }"#).unwrap();
        let mut config = Config::load_from(&path);
        assert_eq!(config.game_dir, Some(PathBuf::from("C:/Games/hl2")));
        assert_eq!(config.fgds, [PathBuf::from("a.fgd")]);
        assert!(config.compile.save_before);
        assert_eq!(config.tools.get(ToolKind::Vrad), None);

        config
            .tools
            .set(ToolKind::SourceCubemap, Some(PathBuf::from("D:/scm.exe")));
        for map in ["C:/maps/a.vmf", "C:/maps/b.vmf", "C:\\MAPS\\A.vmf"] {
            config.remember_map(Path::new(map));
        }
        assert_eq!(
            config.recent_maps.len(),
            2,
            "the same map in another case or slash is one map"
        );
        assert!(config.recent_maps[0]
            .to_string_lossy()
            .to_lowercase()
            .ends_with("a.vmf"));
        config.view.camera_speed = 500.0;
        config.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path), config);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn where_the_four_viewports_met_becomes_a_layout() {
        let folder = std::env::temp_dir().join(format!("mallet-layout-{}", std::process::id()));
        let path = folder.join("config.json");
        fs::create_dir_all(&folder).unwrap();
        fs::write(&path, r#"{ "interface": { "viewport_split": [0.7, 0.25] } }"#).unwrap();
        let config = Config::load_from(&path);
        assert_eq!(config.interface.viewports, ViewportLayout::quad([0.7, 0.25]));

        config.save_to(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("viewport_split"), "the old setting is not written again");
        assert_eq!(Config::load_from(&path), config);

        fs::write(&path, r#"{ "interface": { "viewports": { "panes": ["rows", 9.0, 1, 1] } } }"#).unwrap();
        assert_eq!(Config::load_from(&path).interface.viewports, ViewportLayout::default());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_object_panel_of_older_settings_becomes_docks() {
        let folder = std::env::temp_dir().join(format!("mallet-docks-{}", std::process::id()));
        let path = folder.join("config.json");
        fs::create_dir_all(&folder).unwrap();
        let older = r#"{ "interface": { "side_panel_width": 400.0, "panels": { "toolbar": "bottom", "object_panel": "left" } } }"#;
        fs::write(&path, older).unwrap();
        let config = Config::load_from(&path);
        let docks = &config.interface.docks;
        assert_eq!((docks.left.len(), docks.right.len()), (5, 0));
        assert_eq!((docks.left_width, docks.right_width), (400.0, 400.0));
        assert_eq!(config.interface.panels.toolbar(), PanelPlace::Bottom);

        config.save_to(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("side_panel_width") && !saved.contains("object_panel"));
        assert_eq!(Config::load_from(&path), config);

        fs::write(&path, r#"{ "interface": { "panels": { "object_panel": "hidden" } } }"#).unwrap();
        let hidden = Config::load_from(&path).interface.docks;
        assert_eq!(hidden.hidden.len(), 5);
        assert!(hidden.left.is_empty() && hidden.right.is_empty());

        let twice = r#"{ "interface": { "docks": { "right": [{ "id": 1, "tabs": ["texture", "texture"] }] } } }"#;
        fs::write(&path, twice).unwrap();
        let fixed = Config::load_from(&path).interface.docks;
        assert_eq!(fixed.right[0].tabs, [crate::dock_layout::DockPane::Texture]);
        assert_eq!(fixed.right.len(), 5, "the panes the settings left out are shown");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn choosing_one_compiler_finds_the_others_beside_it() {
        let folder = std::env::temp_dir().join(format!("mallet-tools-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let name = |tool: ToolKind| tool.file_names().pop().unwrap();
        for tool in [ToolKind::Vbsp, ToolKind::Vvis] {
            fs::write(folder.join(name(tool)), b"").unwrap();
        }
        let mut tools = ToolPaths::default();
        assert!(tools.folders().is_empty());
        tools.set(ToolKind::Vbsp, Some(folder.join(name(ToolKind::Vbsp))));
        tools.set(ToolKind::Game, Some(PathBuf::from("/elsewhere/hl2.sh")));
        assert_eq!(tools.folders(), [folder.clone()]);

        let found = ToolKind::Vvis.candidates(None, &[], &tools.folders());
        assert_eq!(found, [folder.join(name(ToolKind::Vvis))]);
        assert!(ToolKind::Vrad.candidates(None, &[], &tools.folders()).is_empty());
        assert!(ToolKind::Vvis.candidates(None, &[], &[]).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_game_without_compilers_borrows_those_of_another_install() {
        let folder = std::env::temp_dir().join(format!("mallet-borrowed-tools-{}", std::process::id()));
        let game = folder.join("game/mymod");
        let own = folder.join("game/bin");
        let other = folder.join("other/bin");
        for made in [&game, &own, &other] {
            fs::create_dir_all(made).unwrap();
        }
        let file = ToolKind::Vbsp.file_names().remove(0);
        fs::write(other.join(&file), b"").unwrap();
        let roots = [folder.join("game"), folder.join("other")];

        let found = ToolKind::Vbsp.candidates(Some(&game), &roots, &[]);
        assert_eq!(found, [other.join(&file)]);
        assert!(ToolKind::Vbsp.candidates(Some(&game), &roots[..1], &[]).is_empty());

        fs::write(own.join(&file), b"").unwrap();
        let found = ToolKind::Vbsp.candidates(Some(&game), &roots, &[]);
        assert_eq!(found, [own.join(&file), other.join(&file)]);
        fs::remove_dir_all(folder).unwrap();
    }
}
