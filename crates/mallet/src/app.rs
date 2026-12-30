//! Top-level editor window: menus, the viewports in the layout the user gave them and the
//! status bar. The
//! toolbar, map tabs, tool palette and side panel are in `chrome`.

mod addon_buttons;
mod block_tool;
mod camera_tool;
mod centre_drag;
mod clip_3d;
mod chrome;
mod compile_window;
mod completion;
mod context_menu;
mod brush_tools;
mod decal_tools;
mod dialogs;
mod disk_dialogs;
mod displacement_tool;
mod docks;
mod entity_report;
mod entity_ghost;
mod entity_tools;
mod face_push;
mod hints;
mod hover;
pub(crate) use compile_window::count;
mod cordon_window;
mod leak_panel;
mod logic_graph;
mod logic_lines;
mod logic_window;
mod map_dialogs;
mod asset_browser;
mod model_browser;
mod particle_browser;
mod particle_lines;
mod new_objects;
mod nudge_3d;
mod options;
mod paint_select;
mod panels;
mod paste_special;
mod problems_window;
mod propper_window;
mod properties;
mod quit;
mod recovery;
mod run_map;
mod select_3d;
mod sky_browser;
mod instance_browser;
mod sound_browser;
mod splitters;
mod soundscape_browser;
mod texture_browser;
mod texture_paint;
mod sheet_ui;
mod texture_tool;
mod thumbnail_cache;
mod transform_window;
mod multiplayer;
mod update_window;
mod viewport_move;
mod vertex_tool;
mod visgroups;
mod walkable_overlay;

use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, Id, Modifiers, PointerButton, Pos2, Rect, Response, Sense, ViewportCommand};
use glam::{DMat3, DMat4, DVec2, DVec3};
use mallet_vmf::geometry::Bounds;

use eframe::egui_wgpu;

use crate::branding;
use crate::canvas::{Canvas, PainterCanvas};
use crate::config::{self, Config};
use crate::decals::{DecalClick, OverlayClick};
use crate::dock_layout::DockPane;
use crate::document::MapFormat;
use crate::editor::{
    self, AfterSave, Edge, Editor, LayoutPreset, PasteCursor, SelectMode, SplitAxis, Tool, ViewMode, WindowShot, SLOTS,
};
use crate::gizmo::{Change as GizmoChange, Gizmo, GizmoDrag, Part as GizmoPart};
use crate::keymap::{self, Action, KeyMap};
use crate::look_buttons::{self, LookButtons};
use crate::debug::{self, timing};
use crate::netgraph::{NetGraph, NetGraphExtra};
use crate::presence::{Presence, Status};
use crate::render3d::{CameraStyle, LightingInput, Renderer3D};
use crate::config::ParticleShow;
use crate::scene::Remap;
use crate::translation_plane::{Constraint, TranslationPlane};
use select_3d::{LiveMove, Press3D, Site};
use crate::transform::{self, HandleMode};
use crate::view2d::{Axis2D, Handle, View2D};
use crate::view3d::Camera3D;
use crate::{mcp, tools};

/// How close, in pixels, a press has to be to a clip point to drag it.
const CLIP_POINT_REACH_PIXELS: f32 = 8.0;

/// How near, in pixels, the pointer has to be to the cross at Propper's picked origin to
/// drag it in a 2D view.
const ORIGIN_GRAB_PIXELS: f32 = 10.0;
/// The width the net graph takes at the bottom right of a 3D view, which the tool hints
/// stay clear of.
const NET_GRAPH_ROOM: f32 = 250.0;
/// How close, in pixels, a press has to be to the pivot to drag it.
const PIVOT_REACH_PIXELS: f32 = 7.0;
/// The margin, in pixels, a 2D view keeps around a nudged selection it scrolls to follow.
const NUDGE_MARGIN_PIXELS: f64 = 16.0;
/// How far, in pixels, an arrow key pans a 2D view with nothing to nudge.
const PAN_PIXELS: f64 = 64.0;
/// How far, in points, the mouse must move with a button held before the press counts
/// as a drag rather than a click.
pub const DRAG_THRESHOLD_PIXELS: f32 = 2.0;
/// How long `send_input` waits for the window to handle its input.
const INPUT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a `screenshot` call waits for models and textures to load and the lighting
/// preview to work out a map's light before it answers with what there is.
const PICTURE_TIMEOUT: Duration = Duration::from_secs(3);
/// How often the window looks for models that have arrived while a map's are loading.
const MODELS_POLL: Duration = Duration::from_millis(50);
/// How long a waiting `screenshot` call leaves the editor to the window between two looks.
const PICTURE_PAUSE: Duration = Duration::from_millis(50);
/// The invite to Mallet's Discord server, which never expires. The menu bar's Discord
/// button and Help > Join the Discord open it in the browser.
const DISCORD_INVITE: &str = "https://discord.gg/b5a8QB9A4p";

/// Actions checked against the keyboard every frame.
const KEY_ACTIONS: &[Action] = &[
    Action::NewFile,
    Action::CloseTab,
    Action::NextTab,
    Action::PreviousTab,
    Action::OpenFile,
    Action::SaveFile,
    Action::Undo,
    Action::Redo,
    Action::Cut,
    Action::Copy,
    Action::Paste,
    Action::PasteSpecial,
    Action::GridSmaller,
    Action::GridLarger,
    Action::ToggleSnapToGrid,
    Action::ToggleHalfGridSnap,
    Action::ToggleShowGrid,
    Action::ToggleShowGrid3D,
    Action::ToggleModelWireframes,
    Action::ToggleSeenOnly2D,
    Action::ToggleDisplacements2D,
    Action::ToggleToolTextures,
    Action::ToggleHelpers,
    Action::ToggleNodraw,
    Action::ToggleSkyTextures,
    Action::Toggle3DSkybox,
    Action::SelectionTool,
    Action::CameraTool,
    Action::MagnifyTool,
    Action::CordonTool,
    Action::ToggleCordon,
    Action::PreviousCamera,
    Action::NextCamera,
    Action::BlockTool,
    Action::EntityTool,
    Action::TextureTool,
    Action::ApplyCurrentTexture,
    Action::ClipTool,
    Action::ClipThreePoint,
    Action::ClipMeasurements,
    Action::VertexTool,
    Action::OverlayTool,
    Action::DecalTool,
    Action::SplitFace,
    Action::Properties,
    Action::TieToEntity,
    Action::MoveToWorld,
    Action::DropToFloor,
    Action::MergeBrushes,
    Action::Carve,
    Action::Propper,
    Action::Group,
    Action::Ungroup,
    Action::Compile,
    Action::CompileAgain,
    Action::CheckForLeaks,
    Action::GoToLeak,
    Action::NextLeakPoint,
    Action::PreviousLeakPoint,
    Action::SelectAll,
    Action::ClearSelection,
    Action::IgnoreGroups,
    Action::DeleteSelection,
    Action::HideSelection,
    Action::HideUnselected,
    Action::ShowAllHidden,
    Action::CreateBlock,
    Action::CenterViews2D,
    Action::CenterView3D,
    Action::MaximizeView,
    Action::AutosizeViews,
    Action::ViewTop,
    Action::ViewSide,
    Action::ViewFront,
    Action::ViewTextured,
    Action::ViewShaded,
    Action::ViewLighting,
    Action::GoToBrush,
    Action::SoundBrowser,
    Action::ParticleBrowser,
    Action::ParticlesOff,
    Action::ParticlesSelected,
    Action::ParticlesAll,
    Action::ToggleParticlePause,
    Action::RestartParticles,
    Action::CheckForProblems,
    Action::ReloadInstances,
    Action::FindEntities,
    Action::Transform,
    Action::SnapToGrid,
    Action::SnapToGridIndividually,
    Action::FlipHorizontal,
    Action::FlipVertical,
    Action::ToggleTextureLock,
    Action::ToggleGizmo,
    Action::CycleGizmoMode,
    Action::ToggleGizmoSpace,
    Action::ToggleRotationSnap,
];

/// A left-button drag in progress in one 2D view. `start` is the 2D world point where the
/// button went down; `bounds` is the box being moved or resized as it was at that moment,
/// and `anchor` the point a move snaps to the grid.
#[derive(Clone, Copy, Debug)]
enum Drag {
    /// Moving the selection, or a clone of it when Shift is held. The move itself is the
    /// app's live move, applied to the map as it goes.
    Move { view: usize },
    /// Resizing the selection with one of its handles.
    Resize {
        view: usize,
        start: DVec2,
        bounds: Bounds,
        handle: Handle,
    },
    /// Rotating the selection from a corner handle around `pivot`.
    Rotate { view: usize, start: DVec2, pivot: DVec3 },
    /// Skewing the selection from an edge handle.
    Skew {
        view: usize,
        start: DVec2,
        bounds: Bounds,
        handle: Handle,
    },
    /// Moving the pivot rotations turn around.
    Pivot { view: usize },
    /// Drawing a selection rectangle, which selects what it touches when let go: `mode`
    /// comes from the modifiers held at the press, so Ctrl toggles and Shift adds.
    Marquee { view: usize, start: DVec2, mode: SelectMode },
    /// Drawing a new block, from a grid-snapped corner.
    NewBlock { view: usize, start: DVec2 },
    /// Moving the pending block.
    MoveBlock { view: usize, start: DVec2, bounds: Bounds },
    /// Resizing the pending block with one of its handles.
    ResizeBlock {
        view: usize,
        start: DVec2,
        bounds: Bounds,
        handle: Handle,
    },
    /// Drawing a new cordon, from a grid-snapped corner.
    NewCordon { view: usize, start: DVec2 },
    /// Moving the cordon.
    MoveCordon { view: usize, start: DVec2, bounds: Bounds },
    /// Resizing the cordon with one of its handles.
    ResizeCordon {
        view: usize,
        start: DVec2,
        bounds: Bounds,
        handle: Handle,
    },
    /// Placing or moving one of the clipping tool's points. With `grabbed` the drag began
    /// on a point that was already placed, so holding Ctrl moves all
    /// of them together by the grabbed one.
    ClipPoint { view: usize, point: usize, grabbed: bool },
}

impl Drag {
    /// Whether holding Shift makes this drag change a clone of the selection instead,
    /// as in Hammer: moving, resizing, rotating and skewing all clone.
    fn clones(self) -> bool {
        matches!(
            self,
            Self::Move { .. } | Self::Resize { .. } | Self::Rotate { .. } | Self::Skew { .. }
        )
    }

    fn view(self) -> usize {
        match self {
            Self::Move { view, .. }
            | Self::Resize { view, .. }
            | Self::Rotate { view, .. }
            | Self::Skew { view, .. }
            | Self::Pivot { view }
            | Self::Marquee { view, .. }
            | Self::NewBlock { view, .. }
            | Self::MoveBlock { view, .. }
            | Self::ResizeBlock { view, .. }
            | Self::NewCordon { view, .. }
            | Self::MoveCordon { view, .. }
            | Self::ResizeCordon { view, .. }
            | Self::ClipPoint { view, .. } => view,
        }
    }
}

/// Pointer and keyboard state a 2D tool needs for one frame.
struct PointerState {
    position: Option<Pos2>,
    press_origin: Option<Pos2>,
    modifiers: Modifiers,
    /// Whether the left button is held.
    primary_down: bool,
}

/// The editor window. Map and view state live in the shared [`Editor`].
pub struct MalletApp {
    editor: Arc<Mutex<Editor>>,
    keymap: KeyMap,
    cursor: Option<DVec2>,
    title: String,
    mcp_url: Option<String>,
    drag: Option<Drag>,
    /// Whether Shift was held when the current 2D or gizmo drag began, so it clones.
    clone_drag: bool,
    /// Each viewport slot's GPU image as registered with egui.
    slot_textures: [Option<egui::TextureId>; SLOTS],
    /// Where the cursor was when mouselook started, to put it back afterwards.
    look_return: Option<Pos2>,
    /// A right-button press in a 3D view that turns into mouselook once the mouse moves
    /// past the drag threshold: the slot and where it went down.
    look_press: Option<(usize, Pos2)>,
    /// The 3D view whose Space and right button drag is strafing the camera.
    camera_strafe: Option<usize>,
    /// A move of the selection being dragged, live, in a 3D or 2D view.
    live_move: Option<LiveMove>,
    /// A left-button press with the Selection tool in a 3D view that is not a drag yet.
    press_3d: Option<Press3D>,
    /// What the cursor was over in a 3D view, by slot, position and scene generation, so
    /// the cursor's shape needs no new pick while the mouse stays still.
    hovered: Option<hover::Hovered>,
    /// A press on a gizmo part that is not a drag yet: the slot, the part and where.
    gizmo_press: Option<(usize, GizmoPart, Pos2)>,
    /// A left-button press in a 2D view: the view, where it went down, and whether it has
    /// moved past the drag threshold.
    press_2d: Option<(usize, Pos2, bool)>,
    /// The mouse buttons during mouselook, read so that no click through the crosshair is
    /// lost.
    look_buttons: LookButtons,
    /// The left and right clicks of this frame in mouselook, until a 3D view takes them.
    look_clicks: look_buttons::Buttons,
    /// The tab whose "unsaved changes" question is showing.
    closing: Option<usize>,
    /// Material previews for the side panel.
    texture_previews: chrome::TexturePreviews,
    /// Frame timing overlay in the camera viewport's bottom-right corner.
    net_graph: NetGraph,
    /// Debug mode's overlays, windows and commands.
    debug: debug::Debug,
    /// The frame rate limit's time between frames, as the last frame read it from the
    /// options, and when the next frame may start under it.
    frame_budget: Option<Duration>,
    next_frame: Instant,
    /// Milliseconds the last frame waited for its turn under the frame rate limit.
    frame_wait_ms: f32,
    /// The same for the frame before it, whose time the window reports this frame.
    last_frame_wait_ms: f32,
    /// Whether the last frame showed models that had just arrived, which made it slower.
    models_shown: bool,
    /// The compile window's preset, tab and other state.
    compile: compile_window::CompileWindowState,
    /// The Mallet Options window's section.
    options: options::OptionsState,
    /// Mallet's icon, for the menu bar and the About window; loaded on the first frame.
    logo: Option<egui::TextureHandle>,
    /// Face Edit and texture browser state for the texture tool.
    face_edit: texture_tool::FaceEditState,
    texture_browser: texture_browser::TextureBrowserState,
    /// The model browser's listing, thumbnails and preview.
    model_browser: model_browser::ModelBrowserState,
    /// The soundscape browser's list and filters.
    soundscape_browser: soundscape_browser::SoundscapeBrowserState,
    /// The sound browser's lists and filters.
    sound_browser: sound_browser::SoundBrowserState,
    particle_browser: particle_browser::ParticleBrowserState,
    sky_browser: sky_browser::SkyBrowserState,
    /// The instance browser's list of instance maps and previews.
    instance_browser: instance_browser::InstanceBrowserState,
    /// The Object Properties window's tab, drafts and other state.
    properties: properties::PropertiesState,
    /// The interface scale last applied from Mallet Options, so the window's own zoom
    /// keys keep working until the setting changes.
    applied_scale: Option<f32>,
    /// The Transform dialog's mode and numbers.
    transform: transform_window::TransformState,
    /// The 3D gizmo part being dragged, if any.
    gizmo_drag: Option<crate::gizmo::GizmoDrag>,
    /// The selection's own axes for the gizmo's local space and its box along them, with
    /// the selection and geometry generations they were worked out for.
    gizmo_box: std::cell::Cell<Option<(u64, u64, DMat3, Bounds)>>,
    /// The pivot as it was before the drag of the gizmo's centre that is moving it, which
    /// Escape puts back: `None` inside when it was at the selection's centre.
    pivot_before: Option<Option<DVec3>>,
    /// The viewport right-click menu's remembered choices.
    context_menu: context_menu::ContextMenuState,
    /// The vertex tool's drag in progress, if any.
    vertex_drag: Option<vertex_tool::VertexPointer>,
    /// The Block tool's drag in a 3D view in progress, if any.
    block_drag: Option<block_tool::BlockDrag>,
    /// The clip line being drawn on a face in a 3D view, if any.
    clip_drag: Option<clip_3d::ClipDrag>,
    /// The arrow keys that went down as nudges in a 3D view and are still held, which
    /// keep nudging as they repeat and never turn the camera.
    nudge_keys: std::collections::HashSet<egui::Key>,
    /// The Selection tool's push or pull of a brush face in a 3D view in progress, if any.
    face_push: Option<face_push::PushDrag>,
    /// The faces a push would move under the mouse, remembered while the mouse stays put.
    push_hover: Option<face_push::PushHover>,
    /// The overlay corner being dragged with the Overlay tool.
    overlay_drag: Option<decal_tools::CornerPointer>,
    /// The new overlay being dragged to size with the Overlay tool.
    overlay_sizing: Option<decal_tools::SizePointer>,
    /// Whether a 3D view showed the Overlay or Decal tool's picture under the cursor this frame.
    /// When none did, the picture left from the frame before is taken away.
    picture_shown: bool,
    /// Whether a 3D view showed the Entity tool's ghost this frame. When none did, the
    /// ghost left from the frame before is taken away.
    ghost_shown: bool,
    /// What the Entity tool's ghost was worked out for, so it is only worked out anew
    /// when that changes.
    ghost_key: Option<entity_ghost::GhostKey>,
    /// Where the Entity tool pointed when a click made an entity. The ghost stays away
    /// until the tool points elsewhere.
    ghost_hold: Option<(usize, Pos2, Rect, [u64; 6])>,
    /// The scene's geometry and selection generations the selected overlay's listed
    /// faces were last looked up for.
    listed_faces_key: Option<(u64, u64)>,
    /// The displacement paint stroke in progress, if any.
    paint_stroke: Option<displacement_tool::PaintStroke>,
    /// The Selection tool's Shift paint select stroke in progress, if any.
    paint_select: Option<paint_select::PaintSelect>,
    /// The Texture tool's Shift right-button texture paint stroke in progress, if any.
    texture_paint: Option<texture_paint::TexturePaint>,
    /// How many texture paint strokes have started, so each stroke undoes on its own.
    texture_strokes: u64,
    /// Where the displacement paint brush sits under the mouse.
    brush_spot: Option<displacement_tool::BrushSpot>,
    /// The displacement sculpt stroke in progress, if any.
    sculpt_stroke: Option<displacement_tool::SculptStroke>,
    /// The right-button drag resizing the sculpt brush, if any.
    brush_resize: Option<displacement_tool::BrushResize>,
    /// The viewport slot and point the sculpt brush is drawn at.
    sculpt_brush: Option<(usize, Pos2)>,
    /// The Paste Special dialog's settings, kept between pastes as Hammer does.
    paste_options: editor::PasteOptions,
    /// The modifiers held on their own and when they went down, for the key hints.
    hint_modifiers: Option<(egui::Modifiers, f64)>,
    /// What the docks drew and were asked in this frame, kept until the dialogs are drawn
    /// too and [`Self::finish_docks`] acts on it.
    dock_frame: Option<docks::DockFrame>,
    /// The group of panes that was just let go of over the window to float there, by its
    /// number, and where its window starts.
    float_at: Option<(u32, Pos2)>,
    /// The top edge of the bars along the bottom of the window, the status bar and any
    /// bar moved there, which the key hints sit just above.
    bottom_bars_top: f32,
    /// Tie to Entity's question when the selection already holds a brush entity.
    tie_prompt: Option<entity_tools::TiePrompt>,
    /// The Make Hollow dialog and the wall width it remembers.
    hollow: brush_tools::HollowDialog,
    /// The Merge Brushes question shown when the brushes do not form a convex shape.
    merge: brush_tools::MergeDialog,
    propper: propper_window::PropperWindow,
    /// The 2D view the cross at Propper's picked origin is being dragged in.
    origin_drag: Option<usize>,
    /// The Arch Properties dialog and the settings it remembers.
    arch: brush_tools::ArchDialog,
    /// Go to Brush Number, Go to Coordinates and Show Information.
    map_dialogs: map_dialogs::MapDialogs,
    visgroups: visgroups::VisGroupsUi,
    /// The Camera tool's drag in a 2D view, if any.
    camera_drag: Option<camera_tool::CameraDrag>,
    /// Whether the normal Run Map dialog is open.
    run_map_open: bool,
    /// The Check for Problems dialog's list.
    problems: problems_window::ProblemsDialog,
    /// The Entity Report's filters.
    entity_report: entity_report::EntityReport,
    logic_window: logic_window::LogicWindow,
    cordon_window: cordon_window::CordonWindow,
    /// The connection lines of the selection, kept until the map or selection changes.
    logic_lines: logic_lines::LineCache,
    particle_lines: particle_lines::LineCache,
    /// What Discord shows about this Mallet.
    presence: Presence,
    /// Looking for, installing and restarting into a newer Mallet.
    updates: update_window::Updates,
    multiplayer: multiplayer::Multiplayer,
    /// The autosaved copies an earlier Mallet left when it did not shut down correctly,
    /// until the user has said which to restore.
    recovery: Option<recovery::Recovery>,
    /// The questions about maps with unsaved changes, while Mallet is closing.
    quit: quit::Quit,
}

impl MalletApp {
    /// Creates the window around `editor`, starts the MCP server and the autosave thread,
    /// and opens `path` if one was given.
    ///
    /// The server listens on the port set in Mallet Options (7414 unless changed), or on
    /// `MALLET_MCP_PORT` when set; a value of `0` or `off` disables it, as does turning it
    /// off in Mallet Options.
    ///
    /// The first map opens once `content`, the game content mounted while the window
    /// was being made, has finished loading.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        path: Option<PathBuf>,
        editor: Arc<Mutex<Editor>>,
        content: thread::JoinHandle<()>,
        launch: &debug::launch::Launch,
    ) -> Self {
        // Always dark, like Hammer++, whatever Windows uses or a saved layout says.
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        let mut app = Self {
            editor,
            keymap: KeyMap::hammer_plus_plus_defaults(),
            cursor: None,
            title: String::new(),
            mcp_url: None,
            drag: None,
            clone_drag: false,
            slot_textures: [None; SLOTS],
            look_return: None,
            look_press: None,
            camera_strafe: None,
            live_move: None,
            press_3d: None,
            hovered: None,
            gizmo_press: None,
            press_2d: None,
            look_buttons: LookButtons::default(),
            look_clicks: [false; 2],
            closing: None,
            texture_previews: chrome::TexturePreviews::new(),
            net_graph: NetGraph::default(),
            debug: debug::Debug::new(launch),
            frame_budget: None,
            next_frame: Instant::now(),
            frame_wait_ms: 0.0,
            last_frame_wait_ms: 0.0,
            models_shown: false,
            compile: compile_window::CompileWindowState::default(),
            logo: None,
            face_edit: texture_tool::FaceEditState::default(),
            texture_browser: texture_browser::TextureBrowserState::default(),
            model_browser: model_browser::ModelBrowserState::default(),
            soundscape_browser: soundscape_browser::SoundscapeBrowserState::default(),
            sound_browser: sound_browser::SoundBrowserState::default(),
            particle_browser: Default::default(),
            sky_browser: sky_browser::SkyBrowserState::default(),
            instance_browser: instance_browser::InstanceBrowserState::default(),
            options: options::OptionsState::default(),
            properties: properties::PropertiesState::default(),
            applied_scale: None,
            transform: transform_window::TransformState::default(),
            gizmo_drag: None,
            gizmo_box: std::cell::Cell::new(None),
            pivot_before: None,
            context_menu: context_menu::ContextMenuState::default(),
            vertex_drag: None,
            block_drag: None,
            clip_drag: None,
            nudge_keys: std::collections::HashSet::new(),
            face_push: None,
            push_hover: None,
            overlay_drag: None,
            overlay_sizing: None,
            picture_shown: false,
            ghost_shown: false,
            ghost_key: None,
            ghost_hold: None,
            listed_faces_key: None,
            paint_stroke: None,
            paint_select: None,
            texture_paint: None,
            texture_strokes: 0,
            brush_spot: None,
            sculpt_stroke: None,
            brush_resize: None,
            sculpt_brush: None,
            paste_options: editor::PasteOptions::default(),
            hint_modifiers: None,
            dock_frame: None,
            float_at: None,
            bottom_bars_top: 0.0,
            tie_prompt: None,
            hollow: brush_tools::HollowDialog::default(),
            merge: brush_tools::MergeDialog::default(),
            propper: propper_window::PropperWindow::default(),
            origin_drag: None,
            arch: brush_tools::ArchDialog::default(),
            map_dialogs: map_dialogs::MapDialogs::default(),
            visgroups: visgroups::VisGroupsUi::default(),
            camera_drag: None,
            run_map_open: false,
            problems: problems_window::ProblemsDialog::default(),
            entity_report: entity_report::EntityReport::default(),
            logic_window: Default::default(),
            cordon_window: Default::default(),
            logic_lines: Default::default(),
            particle_lines: Default::default(),
            presence: Presence::start(),
            updates: update_window::Updates::default(),
            multiplayer: multiplayer::Multiplayer::default(),
            recovery: recovery::Recovery::find(),
            quit: quit::Quit::default(),
        };
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        cc.egui_ctx.set_fonts(fonts);
        app.start_mcp(&cc.egui_ctx);
        let _ = content.join();
        let mut editor = editor::lock(&app.editor);
        open_or_new(&mut editor, path);
        editor.begin_session();
        drop(editor);
        let ctx = cc.egui_ctx.clone();
        crate::autosave::start(Arc::clone(&app.editor), move || ctx.request_repaint());
        let ctx = cc.egui_ctx.clone();
        crate::disk::start(Arc::clone(&app.editor), move || ctx.request_repaint());
        app
    }

    fn start_mcp(&mut self, ctx: &egui::Context) {
        let port = match mcp::configured_port(&Config::load().agents) {
            Ok(Some(port)) => port,
            Ok(None) => return,
            Err(message) => {
                editor::lock(&self.editor).message = message;
                return;
            }
        };
        let shared = Arc::clone(&self.editor);
        let ctx = ctx.clone();
        let handler = move |client: &mcp::Client, name: &str, arguments: &serde_json::Value| {
            editor::lock(&shared).select_agent(client);
            if name == "batch" {
                return tools::batch(&shared, arguments, &mut |name, arguments| {
                    call_tool(&shared, &ctx, name, arguments)
                });
            }
            call_tool(&shared, &ctx, name, arguments).result
        };
        match mcp::start(port, tools::definitions(), handler) {
            Ok(url) => self.mcp_url = Some(url),
            Err(error) => {
                editor::lock(&self.editor).message = format!(
                    "AI tools cannot connect to Mallet, since port {port} could not be opened. Close other copies of Mallet, \
                     or choose another port in Options > Automation and restart. [{error}]"
                );
            }
        }
    }

    /// Sizes the interface as Mallet Options says, whenever that setting changes.
    fn apply_interface_options(&mut self, ctx: &egui::Context, editor: &Editor) {
        let scale = editor.config.interface.zoom();
        let dragging = ctx.input(|input| input.pointer.any_down());
        if self.applied_scale != Some(scale) && !dragging {
            ctx.set_zoom_factor(scale);
            self.applied_scale = Some(scale);
        }
    }

    /// Runs the key bindings pressed this frame, unless a text field has the keyboard.
    /// Drop to Floor is left alone while the mouse is over a window or a menu, as the
    /// browsers' lists use its key, End, themselves.
    fn handle_input(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let keymap = &self.keymap;
        let triggered = ctx.input(|input| {
            KEY_ACTIONS
                .iter()
                .copied()
                .filter(|action| keymap.pressed(input, *action))
                .collect::<Vec<_>>()
        });
        if ctx.wants_keyboard_input() {
            return;
        }
        let clipboard = ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| {
                    let action = keymap::clipboard_action(event, &input.modifiers)?;
                    let text = match event {
                        egui::Event::Paste(text) => Some(text.clone()),
                        _ => None,
                    };
                    Some((action, text))
                })
                .collect::<Vec<_>>()
        });
        for (action, text) in clipboard {
            if let Some(text) = text {
                editor.read_system_clipboard(&text);
            }
            self.dispatch(action, editor);
        }
        if triggered.contains(&Action::ClearSelection) && !editor.camera.mouse_look() {
            self.cancel_drags(editor);
        }
        let alt = ctx.input(|input| input.modifiers.alt);
        let over_window = ctx.is_pointer_over_area();
        for action in triggered {
            let crouching = alt && self.keymap.is_crouch_chord(action);
            if editor.camera.mouse_look() && (action == Action::ClearSelection || crouching) {
                continue;
            }
            if over_window && action == Action::DropToFloor {
                continue;
            }
            self.dispatch(action, editor);
        }
        let dropped = ctx.input(|input| input.raw.dropped_files.iter().find_map(|file| file.path.clone()));
        if let Some(path) = dropped {
            let _ = editor.open_in_tab(&path);
        }
    }

    /// Escape: cancels whatever the mouse is in the middle of in the viewports. A live move
    /// or a face push is undone, and presses, rubber bands and previewed transforms are
    /// dropped.
    fn cancel_drags(&mut self, editor: &mut Editor) {
        if let Some(live) = self.live_move.take() {
            live.cancel(editor);
        }
        self.cancel_face_push(editor);
        self.press_3d = None;
        self.press_2d = None;
        self.gizmo_press = None;
        self.gizmo_drag = None;
        self.clip_drag = None;
        if let Some(pivot) = self.pivot_before.take() {
            editor.set_pivot(pivot);
        }
        self.paint_select = None;
        self.texture_paint = None;
        if self.drag.take().is_some() {
            editor.overlay.transform = None;
            editor.overlay.marquee = None;
        }
    }

    fn update_title(&mut self, ctx: &egui::Context, editor: &Editor) {
        let name = if debug::on() { "Mallet (debug)" } else { "Mallet" };
        let title = match &editor.document {
            Some(document) => format!("{name} - {}", document.file_name()),
            None => name.to_owned(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn menu_bar(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let mut chosen = None;
        let mut save_as = false;
        let mut export = false;
        let mut choose_game = false;
        let mut choose_fgds = false;
        let mut browse_models = false;
        let mut browse_soundscapes = false;
        let mut browse_skies = false;
        let mut browse_instances = false;
        let mut recent = RecentChoice::None;
        let mut show_net_graph = editor.config.view.net_graph;
        let mut hover_highlight = editor.config.view.hover_highlight;
        let mut tool_hints = editor.config.view.tool_hints;
        let mut three_d_first = editor.three_d_first();
        let mut sound_preview = editor.config.sound.preview;
        let mut reload_sounds = false;
        let mut draw_distance = editor.config.view.draw_distance;
        let mut check_updates = false;
        let mut join_discord = false;
        egui::TopBottomPanel::top("menu_bar").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                let logo = self.logo.get_or_insert_with(|| branding::logo_texture(ctx)).id();
                ui.add(egui::Image::new((logo, egui::Vec2::splat(16.0))))
                    .on_hover_text(format!("Mallet {}", env!("CARGO_PKG_VERSION")));
                ui.menu_button("File", |ui| {
                    menu_item(ui, &self.keymap, "New", Action::NewFile, &mut chosen);
                    menu_item(ui, &self.keymap, "Open...", Action::OpenFile, &mut chosen);
                    recent_maps_menu(ui, &editor.config.recent_maps, &mut recent);
                    if ui.button("Multiplayer...").clicked() {
                        self.multiplayer.open = true;
                        ui.close_menu();
                    }
                    menu_item(ui, &self.keymap, "Save", Action::SaveFile, &mut chosen);
                    menu_item(ui, &self.keymap, "Close Tab", Action::CloseTab, &mut chosen);
                    if ui.button("Save As...").clicked() {
                        save_as = true;
                        ui.close_menu();
                    }
                    let open = editor.document.is_some();
                    let export_button = ui
                        .add_enabled(open, egui::Button::new("Export a Copy..."))
                        .on_hover_text(
                            "Write the map to another file, as a VMF or a .mallet map, and keep working on this one.",
                        );
                    if export_button.clicked() {
                        export = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    menu_item(ui, &self.keymap, "Run Map...", Action::Compile, &mut chosen);
                    menu_item(ui, &self.keymap, "Compile Again", Action::CompileAgain, &mut chosen);
                    ui.separator();
                    if ui.button("Exit").clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                        ui.close_menu();
                    }
                });
                ui.menu_button("Edit", |ui| {
                    menu_item(ui, &self.keymap, "Undo", Action::Undo, &mut chosen);
                    menu_item(ui, &self.keymap, "Redo", Action::Redo, &mut chosen);
                    ui.separator();
                    menu_item(ui, &self.keymap, "Cut", Action::Cut, &mut chosen);
                    menu_item(ui, &self.keymap, "Copy", Action::Copy, &mut chosen);
                    menu_item(ui, &self.keymap, "Paste", Action::Paste, &mut chosen);
                    menu_item(ui, &self.keymap, "Paste Special...", Action::PasteSpecial, &mut chosen);
                    menu_item(ui, &self.keymap, "Delete", Action::DeleteSelection, &mut chosen);
                    menu_item(ui, &self.keymap, "Select All", Action::SelectAll, &mut chosen);
                    menu_item(ui, &self.keymap, "Select None", Action::ClearSelection, &mut chosen);
                    menu_item(ui, &self.keymap, "Cycle Select Mode", Action::IgnoreGroups, &mut chosen);
                    menu_item(ui, &self.keymap, "Find Entities...", Action::FindEntities, &mut chosen);
                    ui.separator();
                    menu_item(
                        ui,
                        &self.keymap,
                        "Apply Current Texture",
                        Action::ApplyCurrentTexture,
                        &mut chosen,
                    );
                    ui.separator();
                    menu_item(ui, &self.keymap, "Properties", Action::Properties, &mut chosen);
                    ui.separator();
                    menu_item(ui, &self.keymap, "Mallet Options...", Action::Options, &mut chosen);
                });
                ui.menu_button("Map", |ui| {
                    let keymap = &self.keymap;
                    menu_toggle(ui, keymap, "Snap to Grid", editor.snap_to_grid, Action::ToggleSnapToGrid, &mut chosen);
                    let half = editor.config.transform.half_grid_snap;
                    menu_toggle(ui, keymap, "Snap to Half Grid", half, Action::ToggleHalfGridSnap, &mut chosen);
                    menu_toggle(ui, keymap, "Show Grid", editor.show_grid, Action::ToggleShowGrid, &mut chosen);
                    let grid_3d = editor.show_grid_3d;
                    menu_toggle(ui, keymap, "Show 3D Grid", grid_3d, Action::ToggleShowGrid3D, &mut chosen);
                    let cordoned = editor.cordons().enabled;
                    menu_toggle(ui, keymap, "Cordon", cordoned, Action::ToggleCordon, &mut chosen);
                    menu_item(ui, keymap, "Cordons...", Action::ShowCordons, &mut chosen);
                    let wires = editor.config.view.model_wireframes;
                    menu_toggle(ui, keymap, "Model Wireframes in 2D", wires, Action::ToggleModelWireframes, &mut chosen);
                    let seen_only = editor.config.view.only_seen_2d;
                    menu_toggle(ui, keymap, "Only What the Camera Sees in 2D", seen_only, Action::ToggleSeenOnly2D, &mut chosen);
                    let displacements = editor.config.view.displacements_2d;
                    menu_toggle(ui, keymap, "Displacements in 2D", displacements, Action::ToggleDisplacements2D, &mut chosen);
                    ui.menu_button("Grid Settings", |ui| {
                        menu_item(ui, keymap, "Smaller Grid", Action::GridSmaller, &mut chosen);
                        menu_item(ui, keymap, "Larger Grid", Action::GridLarger, &mut chosen);
                    });
                    ui.separator();
                    menu_item(ui, keymap, "Entity Report...", Action::EntityReport, &mut chosen);
                    menu_item(ui, keymap, "Map Logic...", Action::MapLogic, &mut chosen);
                    menu_item(ui, keymap, "Check for Problems...", Action::CheckForProblems, &mut chosen);
                    ui.separator();
                    menu_item(ui, keymap, "Check for Leaks", Action::CheckForLeaks, &mut chosen);
                    menu_item(ui, keymap, "Load Pointfile...", Action::LoadPointfile, &mut chosen);
                    let leak = editor.pointfile.is_some();
                    ui.add_enabled_ui(leak, |ui| {
                        menu_item(ui, keymap, "Unload Pointfile", Action::UnloadPointfile, &mut chosen);
                        menu_item(ui, keymap, "Go to Leak", Action::GoToLeak, &mut chosen);
                        menu_item(ui, keymap, "Next Leak Point", Action::NextLeakPoint, &mut chosen);
                        menu_item(ui, keymap, "Previous Leak Point", Action::PreviousLeakPoint, &mut chosen);
                    });
                    menu_item(ui, keymap, "Load Portal File...", Action::LoadPortalFile, &mut chosen);
                    let portals = editor.portal_file.is_some();
                    ui.add_enabled_ui(portals, |ui| {
                        menu_item(ui, keymap, "Unload Portal File", Action::UnloadPortalFile, &mut chosen);
                    });
                    menu_item(ui, keymap, "Show Information...", Action::MapInformation, &mut chosen);
                    menu_item(ui, keymap, "Map Properties...", Action::MapProperties, &mut chosen);
                    ui.separator();
                    menu_item(ui, keymap, "Reload Instances", Action::ReloadInstances, &mut chosen);
                });
                ui.menu_button("View", |ui| {
                    let keymap = &self.keymap;
                    menu_toggle(
                        ui,
                        keymap,
                        "Maximize Active View",
                        editor.maximized.is_some(),
                        Action::MaximizeView,
                        &mut chosen,
                    );
                    ui.menu_button("Active View", |ui| {
                        menu_item(ui, keymap, "2D Top (x/y)", Action::ViewTop, &mut chosen);
                        menu_item(ui, keymap, "2D Front (y/z)", Action::ViewFront, &mut chosen);
                        menu_item(ui, keymap, "2D Side (x/z)", Action::ViewSide, &mut chosen);
                        menu_item(ui, keymap, "Next 2D View", Action::NextViewType, &mut chosen);
                        ui.separator();
                        menu_item(ui, keymap, "3D Textured", Action::ViewTextured, &mut chosen);
                        menu_item(ui, keymap, "3D Shaded Textured", Action::ViewShaded, &mut chosen);
                        menu_item(ui, keymap, "3D Lighting Preview", Action::ViewLighting, &mut chosen);
                    });
                    ui.menu_button("Viewport Layout", |ui| {
                        for preset in LayoutPreset::ALL {
                            if ui.button(preset.label()).clicked() {
                                editor.arrange_viewports(preset);
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        let active = editor.active_slot;
                        let room = editor.layout.closed_slot().is_some();
                        if ui.add_enabled(room, egui::Button::new("Split Active View Right")).clicked() {
                            editor.split_viewport(active, SplitAxis::Columns);
                            ui.close_menu();
                        }
                        if ui.add_enabled(room, egui::Button::new("Split Active View Down")).clicked() {
                            editor.split_viewport(active, SplitAxis::Rows);
                            ui.close_menu();
                        }
                        let several = editor.layout.shown().len() > 1;
                        if ui.add_enabled(several, egui::Button::new("Close Active View")).clicked() {
                            editor.close_viewport(active);
                            ui.close_menu();
                        }
                        ui.separator();
                        menu_item(ui, keymap, "Autosize Views", Action::AutosizeViews, &mut chosen);
                        if ui.button("Reset Viewport Layout").clicked() {
                            editor.reset_viewports();
                            ui.close_menu();
                        }
                    });
                    ui.menu_button("Panels", |ui| panels::panels_menu(ui, editor));
                    ui.separator();
                    menu_item(ui, keymap, "Center Views on Selection", Action::CenterViews2D, &mut chosen);
                    menu_item(ui, keymap, "Center 3D Views on Selection", Action::CenterView3D, &mut chosen);
                    menu_item(ui, keymap, "Go to Coordinates...", Action::GoToCoordinates, &mut chosen);
                    menu_item(ui, keymap, "Go to Brush Number...", Action::GoToBrush, &mut chosen);
                    ui.separator();
                    menu_item(ui, keymap, "QuickHide Objects", Action::HideSelection, &mut chosen);
                    menu_item(ui, keymap, "QuickHide Unselected Objects", Action::HideUnselected, &mut chosen);
                    menu_item(ui, keymap, "Unhide QuickHide Objects", Action::ShowAllHidden, &mut chosen);
                    menu_item(
                        ui,
                        keymap,
                        "Convert QuickHide Objects to VisGroup",
                        Action::QuickHideToVisGroup,
                        &mut chosen,
                    );
                    ui.separator();
                    menu_item(ui, keymap, "Move Selection to VisGroup...", Action::MoveToVisGroup, &mut chosen);
                    menu_item(ui, keymap, "Show All VisGroups", Action::ShowAllVisGroups, &mut chosen);
                    menu_item(ui, keymap, "Edit VisGroups...", Action::EditVisGroups, &mut chosen);
                    ui.separator();
                    let tools = editor.config.view.tool_textures;
                    menu_toggle(ui, keymap, "Tool Textures", tools, Action::ToggleToolTextures, &mut chosen);
                    let helpers = editor.config.view.helpers;
                    menu_toggle(ui, keymap, "Editor Helpers", helpers, Action::ToggleHelpers, &mut chosen);
                    let connections = editor.config.view.connections;
                    menu_toggle(ui, keymap, "Show Connections", connections, Action::ToggleConnections, &mut chosen);
                    let nodraw = editor.config.view.nodraw;
                    menu_toggle(ui, keymap, "Nodraw", nodraw, Action::ToggleNodraw, &mut chosen);
                    let sky = editor.config.view.sky_textures;
                    menu_toggle(ui, keymap, "Sky Textures", sky, Action::ToggleSkyTextures, &mut chosen);
                    let skybox = editor.config.view.skybox_3d;
                    menu_toggle(ui, keymap, "3D Skybox", skybox, Action::Toggle3DSkybox, &mut chosen);
                    let shown = editor.config.view.particles;
                    let paused = editor.particle_playback.paused;
                    ui.menu_button("Particles", |ui| {
                        for (show, action) in [
                            (ParticleShow::Off, Action::ParticlesOff),
                            (ParticleShow::Selected, Action::ParticlesSelected),
                            (ParticleShow::All, Action::ParticlesAll),
                        ] {
                            menu_toggle(ui, keymap, show.label(), shown == show, action, &mut chosen);
                        }
                        ui.separator();
                        menu_toggle(ui, keymap, "Pause Particles", paused, Action::ToggleParticlePause, &mut chosen);
                        menu_item(ui, keymap, "Restart Particles", Action::RestartParticles, &mut chosen);
                    });
                    menu_toggle(
                        ui,
                        keymap,
                        "Displacement Edge Collapse",
                        editor.config.view.collapsed_vertices,
                        Action::ToggleDisplacementEdgeCollapse,
                        &mut chosen,
                    );
                    menu_toggle(
                        ui,
                        keymap,
                        "Walkable Displacement Triangles",
                        editor.config.view.walkable_triangles,
                        Action::ToggleWalkableTriangles,
                        &mut chosen,
                    );
                    if ui.checkbox(&mut show_net_graph, "Net Graph").clicked() {
                        ui.close_menu();
                    }
                    let outline = ui.checkbox(&mut hover_highlight, "Outline Under the Mouse in 3D").on_hover_text(
                        "Outline what a click in the 3D view would select, or the face the texture tool would pick.",
                    );
                    let hints = ui
                        .checkbox(&mut tool_hints, "Tool Hints in 3D")
                        .on_hover_text("Show a line at the bottom of the 3D view that says what the mouse does right now.");
                    let first = ui.checkbox(&mut three_d_first, "3D-First Editing").on_hover_text(
                        "One switch for working mostly in the 3D view: the transform gizmo, the 3D grid and nudging \
                         with the arrow keys in the 3D view, all on. Off is classic Hammer, with all three off.",
                    );
                    if outline.clicked() || hints.clicked() || first.clicked() {
                        ui.close_menu();
                    }
                    let sound_check = ui.checkbox(&mut sound_preview, "Sound Preview").on_hover_text(
                        "Hear what a player standing at the 3D camera would: the soundscape there, and the \
                         ambient_generics that are looped and do not start silent.",
                    );
                    if sound_check.clicked() {
                        ui.close_menu();
                    }
                    let reload = ui
                        .add_enabled(sound_preview, egui::Button::new("Reload Sound Scripts"))
                        .on_hover_text("Read the game's soundscape and sound scripts again after editing them.");
                    if reload.clicked() {
                        reload_sounds = true;
                        ui.close_menu();
                    }
                    let gizmo = editor.config.transform.gizmo;
                    menu_toggle(ui, &self.keymap, "3D Transform Gizmo", gizmo, Action::ToggleGizmo, &mut chosen);
                    let gizmo_mode = editor.config.transform.gizmo_mode.label();
                    let cycle_label = format!("Next Gizmo Mode (now {gizmo_mode})");
                    menu_item(ui, &self.keymap, &cycle_label, Action::CycleGizmoMode, &mut chosen);
                    let local = editor.config.transform.gizmo_space == transform::GizmoSpace::Local;
                    menu_toggle(ui, &self.keymap, "Local Gizmo Axes", local, Action::ToggleGizmoSpace, &mut chosen);
                    ui.horizontal(|ui| {
                        ui.label("3D draw distance");
                        ui.add(
                            egui::Slider::new(&mut draw_distance, 1024.0..=65536.0)
                                .logarithmic(true)
                                .integer(),
                        );
                    });
                });
                ui.menu_button("Tools", |ui| {
                    if ui.button("Game Folder...").clicked() {
                        choose_game = true;
                        ui.close_menu();
                    }
                    if ui.button("Add Game Data Files (FGD)...").clicked() {
                        choose_fgds = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    menu_item(ui, &self.keymap, "Selection Tool", Action::SelectionTool, &mut chosen);
                    menu_item(ui, &self.keymap, "Magnify Tool", Action::MagnifyTool, &mut chosen);
                    menu_item(ui, &self.keymap, "Camera Tool", Action::CameraTool, &mut chosen);
                    menu_item(ui, &self.keymap, "Block Tool", Action::BlockTool, &mut chosen);
                    menu_item(ui, &self.keymap, "Entity Tool", Action::EntityTool, &mut chosen);
                    menu_item(
                        ui,
                        &self.keymap,
                        "Texture Application",
                        Action::TextureTool,
                        &mut chosen,
                    );
                    menu_item(ui, &self.keymap, "Clipping Tool", Action::ClipTool, &mut chosen);
                    menu_item(ui, &self.keymap, "Vertex Tool", Action::VertexTool, &mut chosen);
                    menu_item(ui, &self.keymap, "Overlay Tool", Action::OverlayTool, &mut chosen);
                    menu_item(ui, &self.keymap, "Decal Tool", Action::DecalTool, &mut chosen);
                    menu_item(ui, &self.keymap, "Cordon Tool", Action::CordonTool, &mut chosen);
                    menu_item(ui, &self.keymap, "Split Face", Action::SplitFace, &mut chosen);
                    menu_item(ui, &self.keymap, "Create Block", Action::CreateBlock, &mut chosen);
                    ui.separator();
                    menu_item(ui, &self.keymap, "Carve", Action::Carve, &mut chosen);
                    menu_item(ui, &self.keymap, "Group", Action::Group, &mut chosen);
                    menu_item(ui, &self.keymap, "Ungroup", Action::Ungroup, &mut chosen);
                    menu_item(ui, &self.keymap, "Make Hollow...", Action::MakeHollow, &mut chosen);
                    menu_item(ui, &self.keymap, "Merge Brushes...", Action::MergeBrushes, &mut chosen);
                    menu_item(ui, &self.keymap, "Tie to Entity", Action::TieToEntity, &mut chosen);
                    menu_item(ui, &self.keymap, "Move to World", Action::MoveToWorld, &mut chosen);
                    menu_item(ui, &self.keymap, "Drop to Floor", Action::DropToFloor, &mut chosen);
                    menu_item(ui, &self.keymap, "Propper...", Action::Propper, &mut chosen);
                    ui.separator();
                    if ui
                        .button("Model Browser...")
                        .on_hover_text("Pick a model for the selected entities, or for new props")
                        .clicked()
                    {
                        browse_models = true;
                        ui.close_menu();
                    }
                    if ui
                        .button("Soundscape Browser...")
                        .on_hover_text(
                            "See what each of the game's soundscapes plays, listen to it, and pick one for the \
                             selected soundscape entities or for new ones",
                        )
                        .clicked()
                    {
                        browse_soundscapes = true;
                        ui.close_menu();
                    }
                    menu_item(ui, &self.keymap, "Sound Browser...", Action::SoundBrowser, &mut chosen);
                    menu_item(ui, &self.keymap, "Particle Browser...", Action::ParticleBrowser, &mut chosen);
                    if ui
                        .button("Sky Browser...")
                        .on_hover_text("Look around in each of the game's skies and pick the map's 2D skybox")
                        .clicked()
                    {
                        browse_skies = true;
                        ui.close_menu();
                    }
                    if ui
                        .button("Instance Browser...")
                        .on_hover_text(
                            "See the maps an instance can place, turn them around, and pick one for the selected \
                             func_instance entities or for new ones",
                        )
                        .clicked()
                    {
                        browse_instances = true;
                        ui.close_menu();
                    }
                    instance_browser::instance_menu(ui, editor);
                    menu_item(ui, &self.keymap, "Transform...", Action::Transform, &mut chosen);
                    menu_item(
                        ui,
                        &self.keymap,
                        "Snap Selected to Grid",
                        Action::SnapToGrid,
                        &mut chosen,
                    );
                    menu_item(
                        ui,
                        &self.keymap,
                        "Snap Selected to Grid Individually",
                        Action::SnapToGridIndividually,
                        &mut chosen,
                    );
                    ui.menu_button("Flip Objects", |ui| {
                        menu_item(ui, &self.keymap, "Horizontally", Action::FlipHorizontal, &mut chosen);
                        menu_item(ui, &self.keymap, "Vertically", Action::FlipVertical, &mut chosen);
                    });
                    ui.menu_button("Align Objects", |ui| {
                        menu_item(ui, &self.keymap, "To Left", Action::AlignLeft, &mut chosen);
                        menu_item(ui, &self.keymap, "To Right", Action::AlignRight, &mut chosen);
                        menu_item(ui, &self.keymap, "To Top", Action::AlignTop, &mut chosen);
                        menu_item(ui, &self.keymap, "To Bottom", Action::AlignBottom, &mut chosen);
                    });
                    ui.separator();
                    let transform = &editor.config.transform;
                    let keymap = &self.keymap;
                    let locks = [
                        ("Texture Lock", transform.texture_lock, Action::ToggleTextureLock),
                        (
                            "Texture Scale Lock",
                            transform.texture_scale_lock,
                            Action::ToggleTextureScaleLock,
                        ),
                        ("Rotation Snap", transform.snap_rotation, Action::ToggleRotationSnap),
                    ];
                    for (text, on, action) in locks {
                        menu_toggle(ui, keymap, text, on, action, &mut chosen);
                    }
                });
                self.multiplayer.indicator(ui);
                ui.menu_button("Help", |ui| {
                    if ui
                        .button("Check for Updates...")
                        .on_hover_text("Ask GitHub whether a newer version of Mallet is out.")
                        .clicked()
                    {
                        check_updates = true;
                        ui.close_menu();
                    }
                    if ui
                        .button("Join the Discord")
                        .on_hover_text(DISCORD_INVITE)
                        .clicked()
                    {
                        join_discord = true;
                        ui.close_menu();
                    }
                    let mut debugging = debug::on();
                    if ui
                        .checkbox(&mut debugging, "Debug Mode")
                        .on_hover_text(
                            "Add a Debug menu with overlays, measurements and a console, until Mallet closes. It turns \
                             on by itself when Mallet starts from a terminal.",
                        )
                        .changed()
                    {
                        debug::set_on(debugging);
                        ui.close_menu();
                    }
                    if ui.button("About Mallet").clicked() {
                        editor.about_open = true;
                        ui.close_menu();
                    }
                });
                if debug::on() {
                    self.debug.menu(ui);
                }
                self.update_notice(ui, editor);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = format!("{} Discord", egui_phosphor::regular::DISCORD_LOGO);
                    if ui
                        .button(label)
                        .on_hover_text(format!(
                            "Join Mallet's Discord server to ask questions, share maps and report problems.\n{DISCORD_INVITE}"
                        ))
                        .clicked()
                    {
                        join_discord = true;
                    }
                });
            });
        });
        if let Some(action) = chosen {
            self.dispatch(action, editor);
        }
        if check_updates {
            self.check_for_updates(ctx);
        }
        if join_discord {
            ctx.open_url(egui::OpenUrl::new_tab(DISCORD_INVITE));
        }
        if save_as {
            save_as_dialog(editor);
        }
        if export {
            export_dialog(editor);
        }
        if browse_models {
            editor.model_browser_open = true;
        }
        if browse_soundscapes {
            editor.soundscape_browser_open = true;
        }
        if browse_skies {
            editor.sky_browser_open = true;
        }
        if browse_instances {
            editor.instance_browser_open = true;
        }
        if choose_game {
            choose_game_dir(editor);
        }
        if choose_fgds {
            choose_fgd_files(editor);
        }
        match recent {
            RecentChoice::None => {}
            RecentChoice::Open(path) => {
                let _ = editor.open_in_tab(&path);
            }
            RecentChoice::ForgetMissing => {
                editor.config.recent_maps.retain(|path| path.is_file());
                editor.save_config();
            }
            RecentChoice::Clear => {
                editor.config.recent_maps.clear();
                editor.save_config();
            }
        }
        if sound_preview != editor.config.sound.preview {
            editor.config.sound.preview = sound_preview;
            editor.save_config();
        }
        if reload_sounds {
            editor.sound.reload_scripts();
            editor.message = "Reading the game's sound scripts again.".to_owned();
        }
        if three_d_first != editor.three_d_first() {
            editor.set_three_d_first(three_d_first);
        }
        if hover_highlight != editor.config.view.hover_highlight || tool_hints != editor.config.view.tool_hints {
            editor.config.view.hover_highlight = hover_highlight;
            editor.config.view.tool_hints = tool_hints;
            editor.save_config();
        }
        if show_net_graph != editor.config.view.net_graph || draw_distance != editor.config.view.draw_distance {
            editor.config.view.net_graph = show_net_graph;
            editor.config.view.draw_distance = draw_distance;
            if !ctx.input(|input| input.pointer.any_down()) {
                editor.save_config();
            }
        }
    }

    /// Help > About Mallet: the icon, version, and where things are.
    fn about_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if !editor.about_open {
            return;
        }
        let logo = self.logo.get_or_insert_with(|| branding::logo_texture(ctx)).id();
        let mut open = true;
        dialogs::show(
            ctx,
            DockPane::About,
            "About Mallet",
            Some(&mut open),
            |window| window.collapsible(false).resizable(false),
            |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    ui.add(egui::Image::new((logo, egui::Vec2::splat(112.0))));
                    ui.add_space(6.0);
                    ui.heading(egui::RichText::new("Mallet").size(26.0).strong());
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label(egui::RichText::new(env!("CARGO_PKG_DESCRIPTION")).color(egui::Color32::GRAY));
                    ui.add_space(10.0);
                });
                egui::Grid::new("about_details")
                    .num_columns(2)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("Game");
                        ui.label(
                            editor
                                .game_dir()
                                .map_or_else(|| "none".to_owned(), |dir| dir.display().to_string()),
                        );
                        ui.end_row();
                        ui.label("Graphics");
                        ui.label(if editor.gpu_info.is_empty() {
                            "starting"
                        } else {
                            editor.gpu_info.as_str()
                        });
                        ui.end_row();
                        ui.label("MCP server");
                        ui.label(self.mcp_url.as_deref().unwrap_or("off"));
                        ui.end_row();
                        ui.label("Settings");
                        ui.label(config::data_dir().map_or_else(String::new, |dir| dir.display().to_string()));
                        ui.end_row();
                        ui.label("Updates");
                        ui.label(self.updates.about_line(editor));
                        ui.end_row();
                        ui.label("Discord");
                        ui.hyperlink(DISCORD_INVITE);
                        ui.end_row();
                    });
                ui.add_space(6.0);
            },
        );
        if !open {
            editor.about_open = false;
        }
    }

    /// While Ctrl, Shift or Alt is held on its own for a moment, lists the shortcuts that
    /// use exactly those modifiers just above the status bar, as Blender does. It floats
    /// over the viewports so they keep their size, and hides as soon as another key or a
    /// mouse button goes down, so Ctrl+click and the like never flash it.
    fn key_hints(&mut self, ctx: &egui::Context, editor: &Editor) {
        const DELAY_SECONDS: f64 = 0.35;
        let (modifiers, quiet, now) = ctx.input(|input| {
            let quiet = input.keys_down.is_empty() && !input.pointer.any_down();
            (input.modifiers, quiet, input.time)
        });
        let held = modifiers.ctrl || modifiers.shift || modifiers.alt;
        if !held || !quiet || editor.camera.mouse_look() || ctx.wants_keyboard_input() {
            self.hint_modifiers = None;
            return;
        }
        let since = match self.hint_modifiers {
            Some((previous, since)) if previous == modifiers => since,
            _ => {
                self.hint_modifiers = Some((modifiers, now));
                now
            }
        };
        let waited = now - since;
        if waited < DELAY_SECONDS {
            ctx.request_repaint_after(Duration::from_secs_f64(DELAY_SECONDS - waited));
            return;
        }
        let hints = self.keymap.hints(&modifiers);
        if hints.is_empty() {
            return;
        }
        let screen = ctx.screen_rect();
        let lift = screen.bottom() - self.bottom_bars_top + 4.0;
        egui::Area::new(Id::new("key_hints"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(4.0, -lift))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    // A fixed width, so the hints wrap onto more rows instead of running
                    // off the window's edge.
                    ui.set_width(screen.width() - 32.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(16.0, 4.0);
                        for (action, chord) in hints {
                            // One label per hint, so a row only ever breaks between hints.
                            let mut job = egui::text::LayoutJob::default();
                            let style = ui.style();
                            egui::RichText::new(chord.label()).monospace().strong().append_to(
                                &mut job,
                                style,
                                egui::FontSelection::Default,
                                egui::Align::Center,
                            );
                            egui::RichText::new(format!("  {}", action.name())).append_to(
                                &mut job,
                                style,
                                egui::FontSelection::Default,
                                egui::Align::Center,
                            );
                            ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
                        }
                    });
                });
            });
    }

    fn status_bar(&mut self, ctx: &egui::Context, editor: &Editor) {
        let panel = egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(&editor.message);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let snap = if !editor.snap_to_grid {
                        "Off"
                    } else if editor.snap_suspended {
                        "Off (Alt)"
                    } else {
                        "On"
                    };
                    ui.label(format!("Snap: {snap}  Grid: {}", editor.grid));
                    if let Some(cursor) = self.cursor {
                        ui.label(format!("@{}, {}", cursor.x, cursor.y));
                    }
                    if let Some(summary) = editor.selection_summary() {
                        ui.label(summary);
                    }
                    if editor.document.is_some() {
                        ui.label(format!(
                            "{} solids, {} entities",
                            editor.scene.solid_count, editor.scene.entity_count
                        ));
                    }
                    compile_status(ui, editor);
                    models_status(ui, editor);
                });
            });
        });
        self.bottom_bars_top = panel.response.rect.top();
    }

    fn viewports(&mut self, ui: &mut egui::Ui, editor: &mut Editor, frame: &eframe::Frame) {
        let area = ui.available_rect_before_wrap();
        editor.sync_vertex_tool();
        if std::mem::take(&mut editor.adopt_saved_layout) {
            editor.layout = editor.config.interface.viewports.clone();
            editor.maximized = None;
        }
        editor.set_viewport_area(area, ui.ctx().pixels_per_point());
        let rects = editor.slot_rects();
        let mut change = None;
        let pointer = ui.input(|input| PointerState {
            position: input.pointer.latest_pos(),
            press_origin: input.pointer.press_origin(),
            modifiers: input.modifiers,
            primary_down: input.pointer.primary_down(),
        });
        let space_held = ui.input(|input| input.key_down(egui::Key::Space));
        self.end_look_on_focus_loss(ui.ctx(), editor);
        self.look_clicks = if editor.camera.mouse_look() {
            let (pressed, down, focus) = ui.input(|input| {
                let pointer = &input.pointer;
                (
                    [pointer.primary_pressed(), pointer.secondary_pressed()],
                    [pointer.primary_down(), pointer.secondary_down()],
                    input.focused,
                )
            });
            self.look_buttons.frame(pressed, down, focus)
        } else {
            self.look_buttons.idle();
            [false; 2]
        };
        let mut camera_updated = false;
        editor.refresh_seen_2d();
        editor.refresh_particles();
        let (mut camera_ms, mut views_ms) = (0.0, 0.0);
        self.cursor = None;
        editor.paste_cursor = None;
        self.picture_shown = false;
        self.ghost_shown = false;
        self.refresh_listed_faces(editor);
        self.end_paint_select_with_tool(editor);
        for (slot, rect) in rects.into_iter().enumerate() {
            let Some(rect) = rect else { continue };
            let started = Instant::now();
            let response = ui.interact(rect, Id::new(("viewport", slot)), Sense::click_and_drag());
            if response.hovered() {
                editor.active_slot = slot;
            }
            let mode = editor.layout.mode(slot);
            match (mode.camera_style(), mode.view_index()) {
                (Some(style), _) => {
                    self.camera_slot(
                        ui,
                        slot,
                        style,
                        rect,
                        &response,
                        editor,
                        frame,
                        &pointer,
                        &mut camera_updated,
                    );
                    camera_ms += elapsed_ms(started);
                }
                (None, Some(view)) => {
                    self.view_slot(ui, slot, view, rect, &response, editor, frame, &pointer, space_held);
                    views_ms += elapsed_ms(started);
                }
                (None, None) => {}
            }
            if debug::on() {
                let editor = &*editor;
                let kind = match (mode.camera_style(), mode.view_index()) {
                    (Some(style), _) => Some(debug::Kind::Camera(&editor.camera, style)),
                    (None, Some(view)) => Some(debug::Kind::Flat(&editor.views[view])),
                    (None, None) => None,
                };
                if let Some(kind) = kind {
                    let painter = &ui.painter_at(rect);
                    self.debug.draw(&debug::View { painter, rect, slot, kind }, editor);
                }
            }
            change = viewport_menu(ui, slot, rect, &rects, editor).or(change);
        }
        if editor.maximized.is_none() {
            splitters::viewport_splitters(ui, area, editor);
        }
        if let Some(change) = change {
            change.apply(editor);
            ui.ctx().request_repaint();
        }
        let unshown = !self.picture_shown && editor.overlay.picture.take().is_some();
        let unshown = self.clear_unshown_entity_ghost(editor) || unshown;
        if self.refresh_listed_faces(editor) || unshown {
            ui.ctx().request_repaint();
        }
        editor.timings.camera_ms = camera_ms;
        editor.timings.views_2d_ms = views_ms;
        if editor.seen_2d_outdated() {
            ui.ctx().request_repaint();
        }
    }

    /// Keeps the outlines of the brush faces the selected overlay lists up to date with
    /// the map and the selection. Returns whether they changed.
    fn refresh_listed_faces(&mut self, editor: &mut Editor) -> bool {
        let key = (editor.scene.geometry_generation, editor.scene.selection_generation);
        if self.listed_faces_key == Some(key) {
            return false;
        }
        self.listed_faces_key = Some(key);
        let edges = editor.listed_overlay_edges();
        let changed = edges != editor.overlay.listed_faces;
        editor.overlay.listed_faces = edges;
        changed
    }

    /// Handles and draws a 3D viewport slot. The camera is shared, so it only takes
    /// input once per frame: in the hovered 3D slot, or the first one during mouselook.
    ///
    /// While mouselook is on the cursor is kept at the viewport's centre, so it never
    /// wanders into another viewport (where the mouse wheel would zoom that view instead),
    /// and it goes back to where it was when mouselook ends.
    #[allow(clippy::too_many_arguments)]
    fn camera_slot(
        &mut self,
        ui: &mut egui::Ui,
        slot: usize,
        style: CameraStyle,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        frame: &eframe::Frame,
        pointer: &PointerState,
        camera_updated: &mut bool,
    ) {
        let ctx = ui.ctx().clone();
        if rect.height() >= 1.0 {
            editor.camera.aspect = f64::from(rect.width() / rect.height());
        }
        let mut moving = self.right_button_camera(&ctx, slot, rect, response, editor, pointer);
        let was_looking = editor.camera.mouse_look();
        let typing = ctx.wants_keyboard_input() && !was_looking;
        if !*camera_updated && !typing && (response.hovered() || was_looking) {
            *camera_updated = true;
            self.nudge_3d(ui, editor, pointer);
            moving |= editor
                .camera
                .update(&ctx, response.hovered() || was_looking, &self.keymap);
            let looking = editor.camera.mouse_look();
            if looking && !was_looking {
                self.look_return = pointer.position;
            }
            if looking {
                let center = rect.center();
                if pointer.position.is_none_or(|position| position.distance(center) > 1.0) {
                    ctx.send_viewport_cmd(ViewportCommand::CursorPosition(center));
                }
                crate::cursor_clip::clip(&ctx, Some(rect));
            } else if was_looking {
                self.end_look_cursor(&ctx);
            }
        }
        if response.hovered() && !typing {
            let (closer, further) = ui.input(|input| {
                let plain = !input.modifiers.ctrl && !input.modifiers.alt && !input.modifiers.shift;
                (
                    plain && input.key_pressed(egui::Key::Num1),
                    plain && input.key_pressed(egui::Key::Num2),
                )
            });
            if closer || further {
                editor.step_draw_distance(further);
                editor.save_config();
            }
        }
        let looking = editor.camera.mouse_look();
        let aim = if looking { Some(rect.center()) } else { pointer.position };
        if let (Some(aim), true) = (aim, response.hovered()) {
            let (origin, direction) = editor.camera.build_ray(rect, aim);
            editor.paste_cursor = Some(PasteCursor::Ray { slot, origin, direction });
        }
        let placing = editor.follow_paste_cursor();
        let picking = editor.active_face_pick().is_some();
        let positioning = editor.active_position_pick().is_some();
        let originating = editor.propper.picking_origin;
        let busy = picking || positioning || originating || placing;
        let painting = !busy && self.paint_displacements_3d(slot, rect, response, editor, pointer);
        let live = self.live_move_3d(slot, rect, editor, pointer);
        let pushing = self.face_push_3d(slot, rect, response, editor, pointer);
        let gizmo_hot = !busy
            && !self.paint_selecting(slot)
            && (live
                || pushing
                || self.use_gizmo(slot, rect, response, editor, pointer)
                || self.vertex_tool_3d(slot, rect, response, editor, pointer)
                || self.block_tool_3d(slot, rect, response, editor, pointer)
                || self.clip_tool_3d(slot, rect, response, editor, pointer)
                || self.overlay_tool_3d(slot, rect, response, editor, pointer)
                || painting);
        if !busy {
            self.decal_tool_3d(rect, response, editor, pointer);
            self.entity_ghost_3d(slot, rect, aim.filter(|_| response.hovered()), editor);
        }
        let selecting = !busy && self.paint_select_3d(slot, rect, response, editor, pointer, gizmo_hot);
        let texture_painting = !busy && !painting && self.texture_paint_3d(slot, rect, response, editor, pointer);
        if editor.tool == Tool::Select && !busy && !looking && !selecting {
            let pressing = self.press_3d.as_ref().is_some_and(|press| matches!(press, Press3D::Object { slot: at, .. } | Press3D::Empty { slot: at, .. } | Press3D::Marquee { slot: at, .. } if *at == slot));
            if pressing || !gizmo_hot {
                self.select_3d(slot, rect, response, editor, pointer);
            }
            if response.hovered() && (!gizmo_hot || live) {
                self.select_cursor_3d(slot, rect, response, editor, !moving);
            }
        }
        if (picking || positioning || originating) && response.hovered() && !looking {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let clicked = if looking {
            std::mem::take(&mut self.look_clicks[0])
        } else {
            response.clicked_by(PointerButton::Primary)
        };
        if placing {
            if clicked {
                editor.drop_paste();
            }
        } else if let (true, Some(aim), true) = (clicked, aim, picking) {
            let (origin, direction) = editor.camera.build_ray(rect, aim);
            editor.face_pick_click(origin, direction, pointer.modifiers.ctrl);
        } else if let (true, Some(aim), true) = (clicked, aim, positioning) {
            let (origin, direction) = editor.camera.build_ray(rect, aim);
            editor.position_pick_click(slot, origin, direction);
        } else if let (true, Some(aim), true) = (clicked, aim, originating) {
            let (origin, direction) = editor.camera.build_ray(rect, aim);
            editor.origin_pick_click(slot, origin, direction);
        } else if let (true, Some(aim), false) = (clicked, aim, gizmo_hot) {
            let (origin, direction) = editor.camera.build_ray(rect, aim);
            match editor.tool {
                Tool::Select if selecting || !looking => {}
                Tool::Select => {
                    let hit = editor.pick_ray_in(slot, origin, direction);
                    editor.remember_click(editor::SelectionClick::Ray(slot, origin, direction), hit);
                    pick(editor, hit, pointer.modifiers);
                }
                Tool::Entity => {
                    editor.entity_tool_click(slot, origin, direction);
                    self.hold_entity_ghost(slot, rect, aim, editor);
                }
                Tool::Texture => {
                    let hit = editor.pick_face_in(slot, origin, direction);
                    editor.texture_click(hit, pointer.modifiers);
                }
                Tool::Clip if editor.clipper.three_point && !editor.clipper.placed() => {
                    editor.clip_point_click(slot, origin, direction);
                }
                Tool::Clip => editor.cycle_clip_keep(),
                Tool::Vertex => {
                    if let Some(owner) = editor.pick_ray_in(slot, origin, direction) {
                        pick(editor, Some(owner), pointer.modifiers);
                    }
                }
                Tool::Overlay => {
                    let click = if pointer.modifiers.ctrl {
                        OverlayClick::ToggleFace
                    } else if pointer.modifiers.shift {
                        OverlayClick::Select
                    } else {
                        OverlayClick::Place
                    };
                    editor.overlay_tool_click(origin, direction, click);
                }
                Tool::Decal => {
                    let click = if pointer.modifiers.shift {
                        DecalClick::Select
                    } else {
                        DecalClick::Place
                    };
                    editor.decal_tool_click(origin, direction, click);
                }
                Tool::Block | Tool::Camera | Tool::Magnify | Tool::Cordon => {}
            }
        }
        if editor.tool == Tool::Camera && !looking {
            self.camera_tool_3d(response, editor);
        }
        if editor.tool == Tool::Select && !looking {
            let hit = match (response.secondary_clicked(), pointer.position) {
                (true, Some(position)) => {
                    let (origin, direction) = editor.camera.build_ray(rect, position);
                    editor.pick_ray_in(slot, origin, direction)
                }
                _ => None,
            };
            self.selection_context_menu(response, hit, editor);
        }
        if editor.tool == Tool::Block && !looking {
            self.block_context_menu(response, editor);
        }
        if editor.tool == Tool::Texture && !painting && !texture_painting {
            let applied = if looking {
                std::mem::take(&mut self.look_clicks[1])
            } else {
                response.clicked_by(PointerButton::Secondary)
            };
            if let (true, Some(aim)) = (applied, aim) {
                let (origin, direction) = editor.camera.build_ray(rect, aim);
                let hit = editor.pick_face_in(slot, origin, direction);
                editor.texture_apply_click(hit, crate::faces::ApplyHow::from_modifiers(pointer.modifiers));
            }
        }
        let active = response.hovered() || moving;
        let painter = ui.painter_at(rect);
        let canvas = &mut PainterCanvas(&painter);
        match frame.wgpu_render_state() {
            Some(render_state) => {
                let texture = self.render_camera(render_state, editor, slot, style);
                let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                painter.image(texture, rect, full, egui::Color32::WHITE);
                leak_panel::draw_leak_3d(&painter, &editor.camera, rect, editor);
                if editor.config.view.connections {
                    let lines = self.logic_lines.lines(editor);
                    logic_lines::draw_3d(&painter, &editor.camera, rect, &lines);
                    let lines = self.particle_lines.lines(editor);
                    particle_lines::draw_3d(&painter, &editor.camera, rect, &lines);
                }
                let label = match style {
                    CameraStyle::Textured | CameraStyle::Shaded | CameraStyle::Lit if editor.materials.is_none() => "camera (no game set)",
                    _ => editor.layout.mode(slot).label(),
                };
                let color = if active {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::GRAY
                };
                let turned = self
                    .gizmo_for(slot, rect, editor)
                    .filter(|gizmo| gizmo.frame() != DMat3::IDENTITY)
                    .and_then(|gizmo| Some((gizmo.frame(), gizmo.bounds()?)));
                let measured = turned.or_else(|| Some((DMat3::IDENTITY, editor.handle_box()?)));
                if let Some((frame, handles)) = measured {
                    let color = crate::style::current().tool;
                    editor.camera.draw_box_measurements(canvas, rect, &handles, frame, color);
                }
                canvas.label(rect.left_top() + egui::vec2(6.0, 4.0), label, color);
                if looking {
                    Camera3D::draw_crosshair(&painter, rect);
                }
                face_pick_notice(&painter, rect, editor);
                if !busy {
                    self.draw_gizmo(&painter, slot, rect, response, editor);
                    self.draw_select_3d(&painter, slot, rect, editor, pointer);
                    self.draw_block_3d(&painter, slot, rect, response, editor);
                    self.draw_face_push_3d(&painter, slot, rect, response, editor, pointer);
                    let resting = response.hovered() && !gizmo_hot && !selecting && !texture_painting;
                    let still = resting && !moving && !looking;
                    self.draw_hover_3d(&painter, slot, rect, aim.filter(|_| still), editor, pointer);
                }
                vertex_tool::draw_vertex_3d(&painter, &editor.camera, rect, editor);
                displacement_tool::draw_brush(
                    &painter,
                    &editor.camera,
                    rect,
                    slot,
                    self.brush_spot,
                    editor.displacement.radius,
                );
                displacement_tool::draw_sculpt_brush(
                    &painter,
                    slot,
                    self.sculpt_brush,
                    editor.displacement.sculpt.radius,
                );
                if editor.config.view.walkable_triangles {
                    let triangles = editor.walkable_triangle_overlay();
                    walkable_overlay::draw_walkable_triangles(&painter, &editor.camera, rect, &triangles);
                }
                if editor.config.view.collapsed_vertices {
                    let points = editor.collapsed_vertex_points();
                    displacement_tool::draw_collapsed_vertices(&painter, &editor.camera, rect, &points);
                }
                decal_tools::draw_overlay_handles(&painter, &editor.camera, rect, editor);
                let hinted = editor.config.view.tool_hints && !(picking || positioning || originating);
                let lift = if hinted {
                    let hints = self.hints_3d(slot, rect, response, editor, placing, !moving);
                    let reserved = if editor.config.view.net_graph { NET_GRAPH_ROOM } else { 0.0 };
                    hints::draw_hints(&painter, rect, &hints, reserved)
                } else {
                    0.0
                };
                sound_notice(&painter, rect, editor, lift);
                if style == CameraStyle::Lit {
                    lighting_notice(&painter, rect, editor, lift);
                    let animated = editor.config.lighting.animate
                        && editor.scene.lighting.lights.iter().any(|light| light.pattern.is_some());
                    if animated {
                        ctx.request_repaint_after(Duration::from_millis(100));
                    }
                    if editor.gpu.as_ref().is_some_and(Renderer3D::lighting_pending) {
                        ctx.request_repaint();
                    }
                }
                if editor.config.view.net_graph && style != CameraStyle::Wireframe {
                    let extra = editor.gpu.as_ref().map(|gpu| NetGraphExtra {
                        stats: gpu.stats,
                        reused: (0..SLOTS).filter(|slot| gpu.reused[*slot] && editor.slot_rect(*slot).is_some()).count(),
                        shown: editor.slot_rects().iter().flatten().count(),
                        loading: gpu.textures_loading(),
                    });
                    self.net_graph.draw(&painter, rect, &extra.unwrap_or_default());
                }
                if editor.gpu.as_ref().is_some_and(|gpu| gpu.textures_loading() > 0) {
                    ctx.request_repaint_after(Duration::from_millis(50));
                }
                if editor.gpu.as_ref().is_some_and(|gpu| gpu.occlusion_pending(slot)) {
                    ctx.request_repaint();
                }
                if editor.gpu.as_ref().is_some_and(|gpu| gpu.sprites_animating(slot)) {
                    ctx.request_repaint_after(Duration::from_millis(33));
                }
            }
            None => {
                editor
                    .camera
                    .draw(canvas, rect, &editor.scene, active, &editor.display_overlay());
                leak_panel::draw_leak_3d(&painter, &editor.camera, rect, editor);
            }
        }
        self.multiplayer.draw_cameras(
            &painter,
            rect,
            editor,
            |point| editor.camera.project(rect, point),
            |a, b| editor.camera.project_segment(rect, a, b),
        );
        if moving {
            ctx.request_repaint();
        }
    }

    /// Runs the right mouse button's camera controls in a 3D view, which take the button
    /// before any tool does. Holding it turns mouselook on once the mouse moves past the
    /// drag threshold, so a right-click that stays put still opens the menu or applies a
    /// texture, and letting it go turns mouselook off again. With Space held, a right drag
    /// strafes the camera across its view instead. The Camera tool, displacement
    /// painting and the Texture tool's Shift texture painting keep the right button for
    /// themselves. Returns whether the camera moved.
    fn right_button_camera(
        &mut self,
        ctx: &egui::Context,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        let (pressed, down, delta, space) = ctx.input(|input| {
            (
                input.pointer.button_pressed(PointerButton::Secondary),
                input.pointer.button_down(PointerButton::Secondary),
                input.pointer.delta(),
                input.key_down(egui::Key::Space),
            )
        });
        if editor.camera.held_look() {
            if !self.look_buttons.down()[1] {
                editor.camera.set_mouse_look(ctx, false, false);
                self.end_look_cursor(ctx);
            }
            return false;
        }
        if self.camera_strafe == Some(slot) {
            if down && space {
                editor.camera.strafe_by(delta);
                return delta != egui::Vec2::ZERO;
            }
            self.camera_strafe = None;
            return false;
        }
        let free = editor.tool != Tool::Camera
            && !(editor.tool == Tool::Texture && editor.displacement.painting())
            && !Self::texture_paint_press(editor, pointer);
        if pressed && free && response.hovered() && !editor.camera.mouse_look() {
            if space {
                self.camera_strafe = Some(slot);
                return false;
            }
            self.look_press = pointer.position.map(|position| (slot, position));
        }
        let Some((_, origin)) = self.look_press.filter(|(pressed_in, _)| *pressed_in == slot) else {
            return false;
        };
        if !down {
            self.look_press = None;
        } else if pointer
            .position
            .is_some_and(|position| position.distance(origin) > DRAG_THRESHOLD_PIXELS)
        {
            self.look_press = None;
            editor.camera.set_mouse_look(ctx, true, true);
            self.look_return = Some(origin);
            ctx.send_viewport_cmd(ViewportCommand::CursorPosition(rect.center()));
            crate::cursor_clip::clip(ctx, Some(rect));
        }
        false
    }

    /// Ends mouselook when another window takes the focus, such as after Alt+Tab, so the
    /// cursor is shown and free there. The cursor stays where it is instead of jumping
    /// back to where mouselook began, since it now belongs to the other window.
    fn end_look_on_focus_loss(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let focused = ctx.input(|input| input.focused);
        if focused || !editor.camera.mouse_look() {
            return;
        }
        editor.camera.set_mouse_look(ctx, false, false);
        crate::cursor_clip::clip(ctx, None);
        self.look_return = None;
        self.look_press = None;
    }

    /// Gives the cursor back after mouselook: unclipped, where it was when mouselook began.
    fn end_look_cursor(&mut self, ctx: &egui::Context) {
        crate::cursor_clip::clip(ctx, None);
        if let Some(position) = self.look_return.take() {
            ctx.send_viewport_cmd(ViewportCommand::CursorPosition(position));
        }
    }

    /// The axes the gizmo works along for the selection as it is now, and the selection's
    /// box along them: the world's axes and the selection's bounds, or in local space the
    /// selection's own. Those are worked out again only when the selection or the map
    /// changes, and the axes not while a move is being dragged, which cannot turn
    /// anything.
    fn gizmo_box(&self, editor: &Editor) -> (DMat3, Bounds) {
        if editor.config.transform.gizmo_space == transform::GizmoSpace::World {
            return (DMat3::IDENTITY, editor.scene.selection_bounds());
        }
        let (selection, geometry) = (editor.scene.selection_generation, editor.scene.geometry_generation);
        let known = self.gizmo_box.get().filter(|(at, ..)| *at == selection);
        if let Some((_, _, axes, extent)) = known.filter(|(_, at, ..)| *at == geometry) {
            return (axes, extent);
        }
        let axes = match known {
            Some((_, _, axes, _)) if self.live_move.is_some() => axes,
            _ => editor.gizmo_axes(),
        };
        let extent = editor.selection_extent(axes);
        self.gizmo_box.set(Some((selection, geometry, axes, extent)));
        (axes, extent)
    }

    /// The gizmo for the selection in a 3D view, while the selection tool has one. It
    /// sits at the centre of the selection's box, or at the rotation pivot in rotate
    /// mode, and works along the axes of [`Self::gizmo_box`]. During a rotate or scale
    /// drag it follows the previewed transform; a move is applied as it goes, so the
    /// gizmo follows the selection itself.
    fn gizmo_for(&self, slot: usize, rect: Rect, editor: &Editor) -> Option<Gizmo> {
        let shown = editor.tool == Tool::Select
            && editor.config.transform.gizmo
            && !editor.selection.is_empty()
            && !editor.camera.mouse_look();
        if !shown {
            return None;
        }
        if let Some(drag) = self.gizmo_drag.filter(|drag| drag.slot == slot) {
            let held = if drag.places_pivot() { editor.pivot() } else { drag.gizmo.center };
            let center = editor.overlay.transform.map_or(held, |remap| remap.apply(held));
            let frame = drag.gizmo.frame();
            let bounds = editor.overlay.transform.map_or(drag.bounds, |remap| {
                let matrix = DMat4::from_mat3(frame.transpose()) * remap.matrix * DMat4::from_mat3(frame);
                Remap { matrix }.map_bounds(&drag.bounds)
            });
            return Gizmo::new(&editor.camera, rect, center, drag.gizmo.mode)
                .map(|gizmo| gizmo.in_frame(frame).with_box(bounds));
        }
        let mode = editor.config.transform.gizmo_mode;
        let (frame, bounds) = self.gizmo_box(editor);
        let center = match mode {
            transform::GizmoMode::Rotate => editor.pivot(),
            transform::GizmoMode::Move | transform::GizmoMode::Scale => frame * bounds.center(),
        };
        Gizmo::new(&editor.camera, rect, center, mode).map(|gizmo| gizmo.in_frame(frame).with_box(bounds))
    }

    /// Runs the gizmo for one frame of a 3D view: a press on one of its parts becomes a
    /// drag once the mouse moves past the drag threshold, and a press on its centre that
    /// does not move switches its mode. Moves go through a [`TranslationPlane`] and are
    /// applied live: along an arrow the plane holds that axis and the other world axis
    /// most square to the view, constrained to the arrow; a square moves across its axis;
    /// the centre sets the selection down on the surfaces under the mouse. Rotations and
    /// scales are previewed and applied when the button comes up, and the rotate mode's
    /// centre moves the pivot as it is dragged. Returns whether the mouse is on the
    /// gizmo, so a click there does not also select.
    fn use_gizmo(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        let Some(gizmo) = self.gizmo_for(slot, rect, editor) else {
            if self.gizmo_drag.is_some_and(|drag| drag.slot == slot) {
                self.gizmo_drag = None;
                self.pivot_before = None;
                editor.overlay.transform = None;
            }
            if self.gizmo_press.is_some_and(|(at, ..)| at == slot) {
                self.gizmo_press = None;
            }
            return false;
        };
        let hovered = pointer
            .position
            .filter(|_| response.hovered())
            .and_then(|position| gizmo.hit(&editor.camera, rect, position));
        let pressed = response.ctx.input(|input| input.pointer.primary_pressed());
        let free = self.press_3d.is_none() && self.live_move.is_none() && self.gizmo_drag.is_none();
        if pressed && free && response.hovered() {
            if let (Some(part), Some(origin)) = (hovered, pointer.press_origin.or(pointer.position)) {
                self.gizmo_press = Some((slot, part, origin));
            }
        }
        if let Some((_, part, origin)) = self.gizmo_press.filter(|(at, ..)| *at == slot) {
            response.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            if !pointer.primary_down {
                self.gizmo_press = None;
                if part == GizmoPart::Center {
                    editor.cycle_gizmo_mode();
                }
            } else if pointer
                .position
                .is_some_and(|position| position.distance(origin) > DRAG_THRESHOLD_PIXELS)
            {
                self.gizmo_press = None;
                self.begin_gizmo_drag(slot, gizmo, part, rect, origin, editor, pointer);
            }
            return true;
        }
        let Some(drag) = self.gizmo_drag.filter(|drag| drag.slot == slot) else {
            if hovered.is_some() {
                response.ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }
            return hovered.is_some();
        };
        response.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        if drag.places_pivot() {
            self.drag_pivot(slot, rect, editor, pointer);
            return true;
        }
        let cloning = self.clone_drag || pointer.modifiers.shift;
        let angle_step = editor
            .config
            .transform
            .angle_step(pointer.modifiers.shift && !self.clone_drag);
        let change = pointer
            .position
            .and_then(|position| drag.change(&editor.camera, rect, position, editor.snap_step(), angle_step));
        if let Some(change) = change {
            editor.overlay.transform = Some(Remap {
                matrix: change.matrix(drag.gizmo.frame(), &drag.bounds),
            });
            editor.overlay.cloning = cloning;
            if let GizmoChange::Rotate(matrix) = change {
                let degrees = mallet_vmf::transform::matrix_angles(mallet_vmf::transform::linear_part(&matrix));
                editor.message = format!(
                    "Rotating {}; {}",
                    mallet_vmf::format_vec3(degrees),
                    editor.config.transform.rotation_hint()
                );
            }
        }
        if !pointer.primary_down {
            self.gizmo_drag = None;
            editor.overlay.transform = None;
            let pivot = drag.pivot();
            let result = match change {
                Some(GizmoChange::Rotate(matrix)) if matrix != glam::DMat4::IDENTITY && cloning => {
                    editor.clone_selection_and("rotated", |editor| editor.transform_selection(matrix, true, pivot))
                }
                Some(GizmoChange::Scale(matrix)) if matrix != glam::DMat4::IDENTITY && cloning => {
                    editor.clone_selection_and("scaled", |editor| editor.transform_selection(matrix, false, pivot))
                }
                Some(GizmoChange::Rotate(matrix)) if matrix != glam::DMat4::IDENTITY => editor
                    .transform_selection(matrix, true, pivot)
                    .map(|()| editor.message = "Rotated selection".to_owned()),
                Some(GizmoChange::Scale(matrix)) if matrix != glam::DMat4::IDENTITY => editor
                    .transform_selection(matrix, false, pivot)
                    .map(|()| editor.message = "Scaled selection".to_owned()),
                Some(resize @ GizmoChange::Resize(to)) if to != drag.bounds => {
                    let frame = drag.gizmo.frame();
                    let matrix = resize.matrix(frame, &drag.bounds);
                    let apply = |editor: &mut Editor| {
                        if frame == DMat3::IDENTITY {
                            return editor.resize_selection(to);
                        }
                        editor.transform_selection(matrix, false, drag.resize_anchor())?;
                        let size = to.size();
                        editor.message = format!("Resized selection to {}w {}l {}h", size.x, size.y, size.z);
                        Ok(())
                    };
                    if cloning {
                        editor.clone_selection_and("resized", apply)
                    } else {
                        apply(editor)
                    }
                }
                _ => Ok(()),
            };
            if let Err(error) = result {
                editor.message = error;
            }
        }
        true
    }

    /// Starts dragging a gizmo part from the press at `origin`: a live move for the move
    /// gizmo, or a previewed rotation or scale. Shift clones the selection first.
    #[allow(clippy::too_many_arguments)]
    fn begin_gizmo_drag(
        &mut self,
        slot: usize,
        gizmo: Gizmo,
        part: GizmoPart,
        rect: Rect,
        origin: Pos2,
        editor: &mut Editor,
        pointer: &PointerState,
    ) {
        self.clone_drag = pointer.modifiers.shift;
        if gizmo.mode != transform::GizmoMode::Move || matches!(part, GizmoPart::Box(_)) {
            let (_, bounds) = self.gizmo_box(editor);
            self.gizmo_drag = GizmoDrag::begin(slot, gizmo, part, &editor.camera, rect, origin, bounds);
            if self.gizmo_drag.is_some_and(|drag| drag.places_pivot()) {
                self.pivot_before = Some(editor.overlay.pivot);
            }
            return;
        }
        let forward = editor.camera.forward();
        let (plane, constraint) = match part {
            GizmoPart::Axis(axis) => TranslationPlane::along(gizmo.center, &gizmo.frame(), axis, forward),
            GizmoPart::Plane(axis) => (
                TranslationPlane::across(gizmo.center, &gizmo.frame(), axis),
                Constraint::Free,
            ),
            GizmoPart::Center | GizmoPart::Ring(_) | GizmoPart::Box(_) => {
                self.begin_surface_move(slot, rect, origin, editor, pointer);
                return;
            }
        };
        let (start, direction) = editor.camera.build_ray(rect, origin);
        let Some(plane) = plane.anchored(start, direction) else {
            editor.message = "That handle points at the camera; turn the view to drag it".to_owned();
            return;
        };
        self.live_move = LiveMove::begin(
            editor,
            Site::Slot(slot),
            plane,
            constraint,
            pointer.modifiers.shift,
            Some(part),
        );
    }

    /// Draws the gizmo over a 3D view, highlighting the part under the mouse or dragged.
    fn draw_gizmo(&self, painter: &egui::Painter, slot: usize, rect: Rect, response: &Response, editor: &Editor) {
        let Some(gizmo) = self.gizmo_for(slot, rect, editor) else {
            return;
        };
        let dragged = self
            .gizmo_drag
            .filter(|drag| drag.slot == slot)
            .map(|drag| drag.part)
            .or_else(|| {
                self.live_move
                    .as_ref()
                    .filter(|live| live.site == Site::Slot(slot))
                    .and_then(|live| live.part)
            })
            .or_else(|| self.gizmo_press.filter(|(at, ..)| *at == slot).map(|(_, part, _)| part));
        let hot = dragged.or_else(|| {
            response
                .hover_pos()
                .and_then(|position| gizmo.hit(&editor.camera, rect, position))
        });
        gizmo.draw(painter, &editor.camera, rect, hot);
    }

    /// Handles and draws a 2D viewport slot showing one of the editor's three 2D views.
    ///
    /// During mouselook the 2D views ignore the mouse: the cursor is only pulled back to the
    /// 3D view once per frame, so a quick flick can leave it over a 2D view for a moment, and
    /// a click there would otherwise undo the selection made through the crosshair.
    #[allow(clippy::too_many_arguments)]
    fn view_slot(
        &mut self,
        ui: &mut egui::Ui,
        slot: usize,
        view_index: usize,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        frame: &eframe::Frame,
        pointer: &PointerState,
        space_held: bool,
    ) {
        if !editor.camera.mouse_look() {
            let zoom_step = editor.config.view.zoom_step;
            editor.views[view_index].handle_input(ui, response, rect, zoom_step);
            if response.hovered() {
                view_keys(ui, view_index, editor);
            }
            // Zooming here, before the view is cloned below, lets this frame draw the new zoom.
            if editor.tool == Tool::Magnify && !space_held {
                editor.views[view_index].handle_click_zoom(response, rect, zoom_step);
            }
        }
        let view = editor.views[view_index].clone();
        if response.hovered() && !editor.camera.mouse_look() {
            editor.active_view = view_index;
            nudge(ui, view_index, rect, editor);
        }
        if editor.paste_placing.is_some() {
            if response.clicked_by(PointerButton::Primary) {
                editor.drop_paste();
            }
        } else if !space_held && !editor.camera.mouse_look() {
            self.use_tool_2d(slot, &view, rect, response, editor, pointer);
            if let Some(icon) = self.cursor_icon(slot, &view, rect, response, editor) {
                ui.ctx().set_cursor_icon(icon);
            }
            if editor.tool == Tool::Select {
                let hit = match (response.secondary_clicked(), pointer.position) {
                    (true, Some(position)) => {
                        let tolerance = pick_tolerance(editor) / view.scale;
                        editor.scene.pick_2d(view.axis, view.to_world(rect, position), tolerance, editor.solid_picks())
                    }
                    _ => None,
                };
                self.selection_context_menu(response, hit, editor);
            } else if editor.tool == Tool::Block {
                self.block_context_menu(response, editor);
            }
        }
        let painter = ui.painter_at(rect);
        let canvas = &mut PainterCanvas(&painter);
        let mut overlay = editor.display_overlay();
        let own_camera = self
            .multiplayer
            .camera_color(editor)
            .and_then(|color| overlay.view_camera.take().map(|camera| (camera, color)));
        match frame.wgpu_render_state() {
            Some(render_state) => {
                let texture = self.render_view(render_state, editor, slot, view_index, rect);
                let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                painter.image(texture, rect, full, egui::Color32::WHITE);
                view.draw_overlay(canvas, rect, &overlay, response.hovered());
                vertex_tool::draw_vertex_2d(canvas, &view, rect, editor);
            }
            None => {
                let wires = editor.refresh_model_wires(&overlay).then_some(&editor.model_wires);
                view.draw(canvas, rect, &editor.scene, editor.shown_grid(), response.hovered(), &overlay, wires);
            }
        }
        leak_panel::draw_leak_2d(&painter, &view, rect, editor);
        if editor.config.view.connections {
            let lines = self.logic_lines.lines(editor);
            logic_lines::draw_2d(&painter, &view, rect, &lines);
            let lines = self.particle_lines.lines(editor);
            particle_lines::draw_2d(&painter, &view, rect, &lines);
        }
        camera_tool::draw_cameras(&painter, &view, rect, editor);
        let project = |point| view.to_screen(rect, view.axis.project(point));
        self.multiplayer.draw_cameras(
            &painter,
            rect,
            editor,
            |point| Some(project(point)),
            |a, b| Some([project(a), project(b)]),
        );
        if let Some((camera, color)) = own_camera {
            view.draw_view_camera(canvas, rect, &camera, color);
        }
        if let Some(position) = response.hover_pos() {
            let point = snap(view.to_world(rect, position), editor.snap_step());
            self.cursor = Some(point);
            editor.paste_cursor = Some(PasteCursor::View { axis: view.axis, point });
            editor.follow_paste_cursor();
        }
    }

    /// Renders a 3D slot on the GPU and returns it as an egui texture.
    fn render_camera(
        &mut self,
        render_state: &egui_wgpu::RenderState,
        editor: &mut Editor,
        slot: usize,
        style: CameraStyle,
    ) -> egui::TextureId {
        let _time = timing::scope("draw 3D view");
        let overlay = editor.display_overlay();
        let size = editor.slot_pixels(slot);
        let lighting = LightingInput {
            options: &editor.config.lighting,
            texture_lights: &editor.texture_lights,
        };
        let filter = editor.view_filter();
        let renderer = editor.gpu.get_or_insert_with(|| new_renderer(render_state));
        let (view, recreated) = renderer.render(
            slot,
            style,
            &editor.scene,
            &overlay,
            &editor.camera,
            size,
            editor.materials.as_mut(),
            &editor.models,
            lighting,
            filter,
        );
        show_texture(render_state, &mut self.slot_textures[slot], view, recreated)
    }

    /// Renders a 2D slot on the GPU and returns it as an egui texture.
    fn render_view(
        &mut self,
        render_state: &egui_wgpu::RenderState,
        editor: &mut Editor,
        slot: usize,
        view_index: usize,
        rect: Rect,
    ) -> egui::TextureId {
        let _time = timing::scope("draw 2D view");
        let overlay = editor.display_overlay();
        let pixels = editor.slot_pixels(slot);
        let grid = editor.shown_grid();
        let wires_shown = editor.refresh_model_wires(&overlay);
        let renderer = editor.gpu.get_or_insert_with(|| new_renderer(render_state));
        let (view, recreated) = renderer.render_2d(
            slot,
            &editor.views[view_index],
            rect.size(),
            pixels,
            &editor.scene,
            &overlay,
            grid,
            wires_shown.then_some(&editor.model_wires),
        );
        show_texture(render_state, &mut self.slot_textures[slot], view, recreated)
    }

    /// With the Cordon tool, a press that misses the picked cordon's box and handles
    /// picks the cordon it lands in instead, so the drag that follows moves that one.
    fn pick_cordon_under(view: &View2D, rect: Rect, origin: Pos2, editor: &mut Editor) {
        if editor.tool != Tool::Cordon {
            return;
        }
        let start = view.to_world(rect, origin);
        let mode = editor.display_overlay().handle_mode;
        let on_picked = editor.handle_box().is_some_and(|bounds| {
            view.hit_handle(rect, &bounds, origin, mode).is_some() || box_contains(view.axis, &bounds, start)
        });
        if !on_picked {
            editor.pick_cordon_at(view.axis, start);
        }
    }

    /// Chooses the drag that a left-button press at `origin` starts with the active tool:
    /// resizing from a handle, moving from inside the box, or starting a new marquee or block.
    /// With the selection tool, Ctrl always starts a marquee that toggles what it touches,
    /// even over the selected objects or their handles.
    fn begin_drag(index: usize, view: &View2D, rect: Rect, origin: Pos2, editor: &Editor, modifiers: Modifiers) -> Drag {
        let start = view.to_world(rect, origin);
        let select = select_3d::select_mode(modifiers);
        if modifiers.ctrl && editor.tool == Tool::Select {
            return Drag::Marquee {
                view: index,
                start,
                mode: select,
            };
        }
        let target = editor.handle_box();
        let mode = editor.display_overlay().handle_mode;
        let handle = target.and_then(|bounds| view.hit_handle(rect, &bounds, origin, mode));
        let inside = target.is_some_and(|bounds| box_contains(view.axis, &bounds, start));
        let on_pivot = mode == HandleMode::Rotate
            && target.is_some()
            && view.to_screen(rect, view.axis.project(editor.pivot())).distance(origin) <= PIVOT_REACH_PIXELS;
        match (editor.tool, target, handle, inside) {
            (Tool::Select, Some(_), _, _) if on_pivot => Drag::Pivot { view: index },
            (Tool::Select, Some(_), Some(_), _) if mode == HandleMode::Rotate => Drag::Rotate {
                view: index,
                start,
                pivot: editor.pivot(),
            },
            (Tool::Select, Some(bounds), Some(handle), _) if mode == HandleMode::Skew => Drag::Skew {
                view: index,
                start,
                bounds,
                handle,
            },
            (Tool::Select, Some(bounds), Some(handle), _) => Drag::Resize {
                view: index,
                start,
                bounds,
                handle,
            },
            (Tool::Select, Some(_), None, true) => Drag::Move { view: index },
            (Tool::Select, ..) => Drag::Marquee {
                view: index,
                start,
                mode: select,
            },
            (Tool::Cordon, Some(bounds), Some(handle), _) => Drag::ResizeCordon {
                view: index,
                start,
                bounds,
                handle,
            },
            (Tool::Cordon, Some(bounds), None, true) => Drag::MoveCordon {
                view: index,
                start,
                bounds,
            },
            (Tool::Cordon, ..) => Drag::NewCordon {
                view: index,
                start: snap(start, editor.snap_step()),
            },
            (Tool::Block, Some(bounds), Some(handle), _) => Drag::ResizeBlock {
                view: index,
                start,
                bounds,
                handle,
            },
            (Tool::Block, Some(bounds), None, true) => Drag::MoveBlock {
                view: index,
                start,
                bounds,
            },
            (
                Tool::Entity
                | Tool::Texture
                | Tool::Clip
                | Tool::Vertex
                | Tool::Overlay
                | Tool::Decal
                | Tool::Camera
                | Tool::Magnify,
                ..,
            ) => Drag::Marquee {
                view: index,
                start,
                mode: select,
            },
            (Tool::Block, ..) => Drag::NewBlock {
                view: index,
                start: snap(start, editor.snap_step()),
            },
        }
    }

    /// The resize or move cursor while hovering a handle or the inside of the box, or
    /// while dragging one.
    fn cursor_icon(
        &self,
        index: usize,
        view: &View2D,
        rect: Rect,
        response: &Response,
        editor: &Editor,
    ) -> Option<egui::CursorIcon> {
        if self.paint_selecting(index) {
            return None;
        }
        match self.drag.filter(|drag| drag.view() == index) {
            Some(Drag::Resize { handle, .. } | Drag::ResizeBlock { handle, .. } | Drag::ResizeCordon { handle, .. }) => {
                return Some(handle.cursor())
            }
            Some(Drag::Skew { handle, .. }) => return Some(handle.skew_cursor()),
            Some(Drag::Rotate { .. }) => return Some(egui::CursorIcon::Grabbing),
            Some(Drag::Move { .. } | Drag::MoveBlock { .. } | Drag::MoveCordon { .. } | Drag::Pivot { .. }) => {
                return Some(egui::CursorIcon::Move)
            }
            Some(_) => return None,
            None => {}
        }
        let pointer = response.hover_pos()?;
        let bounds = editor.handle_box()?;
        let mode = editor.display_overlay().handle_mode;
        if mode == HandleMode::Rotate
            && view
                .to_screen(rect, view.axis.project(editor.pivot()))
                .distance(pointer)
                <= PIVOT_REACH_PIXELS
        {
            return Some(egui::CursorIcon::Move);
        }
        if let Some(handle) = view.hit_handle(rect, &bounds, pointer, mode) {
            return Some(match mode {
                HandleMode::Scale => handle.cursor(),
                HandleMode::Rotate => egui::CursorIcon::Grab,
                HandleMode::Skew => handle.skew_cursor(),
            });
        }
        box_contains(view.axis, &bounds, view.to_world(rect, pointer)).then_some(egui::CursorIcon::Move)
    }

    /// Runs the clipping tool in one 2D view, as Hammer does: a drag away from the points
    /// draws a new clip line (or, with three-point clipping, starts over with a new
    /// point), a drag from a point moves it, or with Ctrl held the whole line or every
    /// point, and a click away from the points switches which pieces are kept. A
    /// three-point clip that still lacks points takes the click as its next point.
    fn use_clip_2d(
        &mut self,
        index: usize,
        view: &View2D,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) {
        let reach = f64::from(CLIP_POINT_REACH_PIXELS) / view.scale;
        if response.drag_started_by(PointerButton::Primary) {
            if let Some(origin) = pointer.press_origin {
                let world = view.to_world(rect, origin);
                let (point, grabbed) = match editor.clip_point_at(view.axis, world, reach) {
                    Some(point) => (point, true),
                    None if editor.clipper.three_point => (editor.add_clip_point_2d(view.axis, world), false),
                    None => (editor.start_clip_line(view.axis, world), false),
                };
                self.drag = Some(Drag::ClipPoint {
                    view: index,
                    point,
                    grabbed,
                });
            }
        }
        if let Some(Drag::ClipPoint {
            view: dragged,
            point,
            grabbed,
        }) = self.drag
        {
            if dragged == index {
                response.ctx.set_cursor_icon(egui::CursorIcon::Move);
                if let Some(position) = pointer.position {
                    let world = view.to_world(rect, position);
                    if grabbed && pointer.modifiers.ctrl {
                        editor.move_clip_points(point, view.axis, world);
                    } else {
                        editor.move_clip_point(point, view.axis, world);
                    }
                }
                if response.drag_stopped() {
                    self.drag = None;
                }
            }
            return;
        }
        let hovered = response
            .hover_pos()
            .map(|position| view.to_world(rect, position))
            .and_then(|world| editor.clip_point_at(view.axis, world, reach));
        if hovered.is_some() {
            response.ctx.set_cursor_icon(egui::CursorIcon::Move);
        }
        if response.clicked_by(PointerButton::Primary) && hovered.is_none() {
            if let Some(position) = response.interact_pointer_pos().or(pointer.position) {
                editor.clip_click_2d(view.axis, view.to_world(rect, position));
            }
        }
    }

    /// Runs the active tool for a left-button click or drag in one 2D view.
    /// Lets the cross at the origin picked for Propper's model be dragged in a 2D view,
    /// whatever tool is in use: pressing on it and dragging moves the origin along the
    /// view's two axes, snapped to the grid. Returns whether the pointer is busy with it.
    fn drag_origin_mark(
        &mut self,
        index: usize,
        view: &View2D,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) -> bool {
        let Some(mark) = editor.overlay.origin_mark else {
            self.origin_drag = None;
            return false;
        };
        let at = view.to_screen(rect, view.axis.project(mark));
        let near = |position: Pos2| position.distance(at) <= ORIGIN_GRAB_PIXELS;
        let held = response.ctx.input(|input| input.pointer.primary_down());
        if self.origin_drag.is_none() && response.is_pointer_button_down_on() && held && pointer.press_origin.is_some_and(near) {
            self.origin_drag = Some(index);
        }
        if self.origin_drag == Some(index) {
            if !held {
                self.origin_drag = None;
                return true;
            }
            if let Some(position) = pointer.position {
                editor.origin_pick_2d(view.axis, view.to_world(rect, position));
            }
            response.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
            return true;
        }
        if self.origin_drag.is_none() && response.hovered() && pointer.position.is_some_and(near) {
            response.ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
        false
    }

    fn use_tool_2d(
        &mut self,
        index: usize,
        view: &View2D,
        rect: Rect,
        response: &Response,
        editor: &mut Editor,
        pointer: &PointerState,
    ) {
        if self.drag_origin_mark(index, view, rect, response, editor, pointer) {
            return;
        }
        let grid = editor.snap_step();
        if editor.tool == Tool::Camera {
            self.camera_tool_2d(index, view, rect, response, editor, pointer);
            return;
        }
        if editor.tool == Tool::Magnify {
            // The Magnify tool's clicks zoom the view, which view_slot handled already.
            return;
        }
        if editor.tool == Tool::Vertex {
            self.vertex_tool_2d(index, view, rect, response, editor, pointer);
            return;
        }
        if editor.tool == Tool::Texture {
            // In 2D the texture tool picks whole brushes, as faces overlap in these views.
            if response.clicked_by(PointerButton::Primary) {
                if let Some(position) = pointer.position {
                    let tolerance = pick_tolerance(editor) / view.scale;
                    let hit = editor
                        .scene
                        .pick_2d(view.axis, view.to_world(rect, position), tolerance, editor.solid_picks());
                    editor.texture_click_2d(hit, pointer.modifiers);
                }
            }
            return;
        }
        if editor.propper.picking_origin {
            let held = response.is_pointer_button_down_on() && response.ctx.input(|input| input.pointer.primary_down());
            if held || response.clicked_by(PointerButton::Primary) {
                if let Some(position) = pointer.position {
                    editor.origin_pick_2d(view.axis, view.to_world(rect, position));
                }
            }
            if response.hovered() {
                response.ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            return;
        }
        if editor.tool == Tool::Clip {
            self.use_clip_2d(index, view, rect, response, editor, pointer);
            return;
        }
        if editor.tool == Tool::Entity {
            // Hammer's entity tool: pressing or dragging in a 2D view moves the marker
            // for the new entity; Enter creates it.
            let held = response.is_pointer_button_down_on() && response.ctx.input(|input| input.pointer.primary_down());
            if held || response.clicked_by(PointerButton::Primary) {
                if let Some(position) = pointer.position {
                    editor.place_entity_marker(view.axis, view.to_world(rect, position));
                }
            }
            return;
        }
        if editor.tool == Tool::Select && self.paint_select_2d(index, view, rect, response, editor, pointer) {
            return;
        }
        let gesture = self.gesture_2d(index, response, pointer);
        if let Some(origin) = gesture.started {
            Self::pick_cordon_under(view, rect, origin, editor);
            let drag = Self::begin_drag(index, view, rect, origin, editor, pointer.modifiers);
            if let Drag::Move { .. } = drag {
                let pressed = view.axis.lift(view.to_world(rect, origin));
                let [horizontal, vertical, _] = view.axis.axes();
                let mut start = editor.scene.selection_bounds().center();
                start[horizontal] = pressed[horizontal];
                start[vertical] = pressed[vertical];
                let plane = TranslationPlane::for_view(start, view.axis);
                self.live_move = LiveMove::begin(
                    editor,
                    Site::View(index),
                    plane,
                    Constraint::Free,
                    pointer.modifiers.shift,
                    None,
                );
            }
            self.drag = Some(drag);
            self.clone_drag = pointer.modifiers.shift;
        }

        let Some(drag) = self.drag.filter(|drag| drag.view() == index) else {
            if let (true, Tool::Cordon, Some(position)) = (gesture.clicked, editor.tool, pointer.position) {
                editor.pick_cordon_at(view.axis, view.to_world(rect, position));
            }
            if gesture.clicked && editor.tool == Tool::Select {
                if let Some(position) = pointer.position {
                    let tolerance = pick_tolerance(editor) / view.scale;
                    let world = view.to_world(rect, position);
                    let hit = editor.scene.pick_2d(view.axis, world, tolerance, editor.solid_picks());
                    editor.remember_click(editor::SelectionClick::View(view.axis, world, tolerance), hit);
                    let plain = !pointer.modifiers.ctrl && !pointer.modifiers.shift;
                    match hit {
                        _ if plain && on_selection(editor, view.axis, world, hit) => {
                            editor.overlay.handle_mode = editor.overlay.handle_mode.next();
                            editor.message = format!("{} handles", editor.overlay.handle_mode.label());
                        }
                        _ => pick(editor, hit, pointer.modifiers),
                    }
                }
                if response.double_clicked_by(PointerButton::Primary) && !editor.selection.is_empty() {
                    editor.properties_open = true;
                }
            }
            return;
        };

        let cloning = drag.clones() && (self.clone_drag || pointer.modifiers.shift);
        editor.overlay.cloning = cloning;
        if let Some(position) = pointer.position {
            let world = view.to_world(rect, position);
            match drag {
                Drag::Move { .. } => {
                    if let Some(live) = self.live_move.as_mut().filter(|live| live.site == Site::View(index)) {
                        let (origin, direction) = live.plane().view_ray(view.axis.lift(world));
                        live.follow(editor, origin, direction);
                    }
                }
                Drag::Resize {
                    start, bounds, handle, ..
                } => {
                    let to = handle.resize(view.axis, &bounds, world - start, grid);
                    editor.overlay.transform = Some(Remap::boxes(&bounds, &to));
                }
                Drag::Rotate { start, pivot, .. } => {
                    let center = view.axis.project(pivot);
                    let (from, to) = (start - center, world - center);
                    let mut degrees = from.perp_dot(to).atan2(from.dot(to)).to_degrees();
                    let flip_snap = pointer.modifiers.shift && !self.clone_drag;
                    if let Some(step) = editor.config.transform.angle_step(flip_snap) {
                        degrees = transform::snap_angle(degrees, step);
                    }
                    let [horizontal, vertical, _] = view.axis.axes();
                    let turn = transform::plane_rotation(horizontal, vertical, degrees.to_radians());
                    editor.overlay.transform = Some(Remap {
                        matrix: mallet_vmf::transform::around(pivot, turn),
                    });
                    let hint = editor.config.transform.rotation_hint();
                    editor.message = format!("Rotating {degrees:.1}\u{b0}; {hint}");
                }
                Drag::Skew {
                    start, bounds, handle, ..
                } => {
                    editor.overlay.transform = handle
                        .skew(view.axis, &bounds, world - start, grid)
                        .map(|matrix| Remap { matrix });
                }
                Drag::Pivot { .. } => {
                    let mut pivot = editor.pivot();
                    let snapped = view.axis.lift(snap(world, grid));
                    let [horizontal, vertical, _] = view.axis.axes();
                    pivot[horizontal] = snapped[horizontal];
                    pivot[vertical] = snapped[vertical];
                    editor.set_pivot(Some(pivot));
                }
                Drag::Marquee { start, .. } => editor.overlay.marquee = Some((view.axis, start, world)),
                Drag::ClipPoint { point, .. } => editor.move_clip_point(point, view.axis, world),
                Drag::NewBlock { start, .. } => {
                    editor.overlay.block = editor.block_from_drag(view.axis, start, snap(world, grid));
                }
                Drag::MoveBlock { start, bounds, .. } => {
                    let offset = snapped_offset(view.axis, bounds.min, world - start, grid);
                    editor.overlay.block = Some(Remap::translate(offset).map_bounds(&bounds));
                }
                Drag::ResizeBlock {
                    start, bounds, handle, ..
                } => {
                    editor.overlay.block = Some(handle.resize(view.axis, &bounds, world - start, grid));
                }
                Drag::NewCordon { start, .. } => {
                    editor.cordon_preview = editor.cordon_from_drag(view.axis, start, snap(world, grid));
                }
                Drag::MoveCordon { start, bounds, .. } => {
                    let offset = snapped_offset(view.axis, bounds.min, world - start, grid);
                    editor.cordon_preview = Some(Remap::translate(offset).map_bounds(&bounds));
                }
                Drag::ResizeCordon {
                    start, bounds, handle, ..
                } => {
                    editor.cordon_preview = Some(handle.resize(view.axis, &bounds, world - start, grid));
                }
            }
        }

        if gesture.released {
            self.drag = None;
            if let Drag::Move { .. } = drag {
                if let Some(live) = self.live_move.take_if(|live| live.site == Site::View(index)) {
                    live.commit(editor);
                }
            } else if let Err(error) = finish_drag(drag, editor, cloning) {
                editor.message = error;
            }
        }
    }

    /// Follows the left button in a 2D view with the drag threshold: a press becomes a
    /// drag once the mouse moves more than [`DRAG_THRESHOLD_PIXELS`] from where it went
    /// down, and a press let go of before that is a click.
    fn gesture_2d(&mut self, index: usize, response: &Response, pointer: &PointerState) -> Gesture {
        let pressed = response.ctx.input(|input| input.pointer.primary_pressed());
        if pressed && response.hovered() {
            self.press_2d = pointer
                .press_origin
                .or(pointer.position)
                .map(|origin| (index, origin, false));
        }
        let Some((at, origin, dragging)) = self.press_2d.filter(|(at, ..)| *at == index) else {
            return Gesture::default();
        };
        if !pointer.primary_down {
            self.press_2d = None;
            return Gesture {
                started: None,
                clicked: !dragging,
                released: dragging,
            };
        }
        let moved = pointer
            .position
            .is_some_and(|position| position.distance(origin) > DRAG_THRESHOLD_PIXELS);
        if !dragging && moved {
            self.press_2d = Some((at, origin, true));
            return Gesture {
                started: Some(origin),
                ..Gesture::default()
            };
        }
        Gesture::default()
    }
}

/// What the left button did in a 2D view this frame.
#[derive(Clone, Copy, Debug, Default)]
struct Gesture {
    /// A press moved past the drag threshold: where it went down.
    started: Option<Pos2>,
    /// A press was let go of without becoming a drag.
    clicked: bool,
    /// A drag was let go of.
    released: bool,
}

/// Applies a finished drag: resizes, rotates or skews the selection, or with `cloning`
/// (Shift held) does that to a clone of it, or selects what the marquee touches. Moves
/// were applied while dragging. Block drags only change the pending block, which Enter
/// creates.
fn finish_drag(drag: Drag, editor: &mut Editor, cloning: bool) -> Result<(), String> {
    match drag {
        Drag::Move { .. } => Ok(()),
        Drag::Resize { bounds, .. } => match editor.overlay.transform.take() {
            Some(remap) if remap.map_bounds(&bounds) != bounds => {
                let to = remap.map_bounds(&bounds);
                if cloning {
                    editor.clone_selection_and("resized", |editor| editor.resize_selection(to))
                } else {
                    editor.resize_selection(to)
                }
            }
            _ => Ok(()),
        },
        Drag::Rotate { pivot, .. } => match editor.overlay.transform.take() {
            Some(remap) if remap.matrix != glam::DMat4::IDENTITY => {
                let rotate = |editor: &mut Editor| editor.transform_selection(remap.matrix, true, pivot);
                if cloning {
                    editor.clone_selection_and("rotated", rotate)
                } else {
                    rotate(editor)?;
                    editor.message = "Rotated selection".to_owned();
                    Ok(())
                }
            }
            _ => Ok(()),
        },
        Drag::Skew { bounds, .. } => match editor.overlay.transform.take() {
            Some(remap) if remap.matrix != glam::DMat4::IDENTITY => {
                let skew = |editor: &mut Editor| editor.transform_selection(remap.matrix, false, bounds.min);
                if cloning {
                    editor.clone_selection_and("skewed", skew)
                } else {
                    skew(editor)?;
                    editor.message = "Skewed selection".to_owned();
                    Ok(())
                }
            }
            _ => Ok(()),
        },
        Drag::Pivot { .. } | Drag::ClipPoint { .. } => Ok(()),
        Drag::NewCordon { .. } | Drag::MoveCordon { .. } | Drag::ResizeCordon { .. } => editor.commit_cordon_preview(),
        Drag::Marquee { mode, .. } => {
            if let Some((axis, a, b)) = editor.overlay.marquee.take() {
                let owners = editor.scene.owners_touching(axis, a, b, editor.solid_picks());
                editor.select_picked(owners, mode);
            }
            Ok(())
        }
        Drag::NewBlock { .. } | Drag::MoveBlock { .. } | Drag::ResizeBlock { .. } => Ok(()),
    }
}

/// The world offset that moves `anchor` by a dragged distance so it lands on the grid, the
/// way Hammer snaps moves: brushes by their minimum corner, point entities by their origin.
fn snapped_offset(axis: Axis2D, anchor: DVec3, dragged: DVec2, grid: f64) -> DVec3 {
    let corner = axis.project(anchor);
    axis.lift(snap(corner + dragged, grid) - corner)
}

fn box_contains(axis: Axis2D, bounds: &Bounds, point: DVec2) -> bool {
    point.cmpge(axis.project(bounds.min)).all() && point.cmple(axis.project(bounds.max)).all()
}

/// Whether a click in a 2D view lands on the selection, which switches its handles
/// instead of picking: anywhere inside the selection's box counts, so there is no need to
/// aim for an outline or a centre cross. An object that is not selected still takes the
/// click on its own outline or centre, so it can be picked from inside the box.
fn on_selection(editor: &Editor, axis: Axis2D, point: DVec2, hit: Option<crate::scene::Owner>) -> bool {
    match hit {
        Some(owner) => editor.selection.contains(&owner),
        None => editor
            .handle_box()
            .is_some_and(|bounds| box_contains(axis, &bounds, point)),
    }
}

/// How often the window redraws while the sound preview runs, so sounds follow the
/// camera and random sounds play on time while nothing else changes.
const SOUND_UPDATE_INTERVAL: Duration = Duration::from_millis(40);

impl MalletApp {
    /// Handles input and draws the window for one frame.
    /// Drops the window's own pictures of materials whose files were saved again, and
    /// looks for such files again about every second while a game is mounted. Addons
    /// installed meanwhile are mounted, which drops every picture.
    fn take_content_changes(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if editor.instances.watching() {
            ctx.request_repaint_after(crate::content_watch::POLL_INTERVAL);
            editor.take_instance_changes();
        }
        if editor.materials.is_none() {
            return;
        }
        ctx.request_repaint_after(crate::content_watch::POLL_INTERVAL);
        if !editor.take_added_content().is_empty() {
            self.texture_previews.clear();
            return;
        }
        let refresh = editor.take_content_changes();
        if refresh.materials_listed {
            self.texture_browser.relist();
        }
        if refresh.models_listed {
            self.model_browser.relist();
        }
        if !refresh.models.is_empty() {
            self.model_browser.forget(&refresh.models);
        }
        if !refresh.skies.is_empty() {
            self.sky_browser.forget(&refresh.skies, refresh.materials_listed);
        }
        let changed = refresh.materials;
        if changed.is_empty() {
            return;
        }
        self.texture_previews.retain(|name, _| {
            let key = name.replace('\\', "/").to_ascii_lowercase();
            changed.binary_search(&key).is_err()
        });
        self.texture_browser.forget(&changed);
    }

    fn frame(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame, editor: &mut Editor) {
        let frame_time = timing::scope("frame");
        let update_started = Instant::now();
        let waited = std::mem::take(&mut self.last_frame_wait_ms);
        editor.timings.previous_frame_cpu_ms =
            (frame.info().cpu_usage.map_or(0.0, |seconds| seconds * 1000.0) - waited).max(0.0);
        self.last_frame_wait_ms = self.frame_wait_ms;
        self.frame_budget = editor.config.view.frame_budget();
        let interval = ctx.input(|input| input.unstable_dt);
        if editor.gpu_info.is_empty() {
            if let Some(render_state) = frame.wgpu_render_state() {
                let info = render_state.adapter.get_info();
                editor.gpu_info = format!("{} ({:?})", info.name, info.backend);
            }
        }
        self.net_graph.record(editor.timings.previous_frame_cpu_ms, interval);
        let [min, average, max] = self.net_graph.interval_stats();
        editor.timings.interval_min_ms = min;
        editor.timings.interval_average_ms = average;
        editor.timings.interval_max_ms = max;
        editor.timings.recent_intervals_ms = self.net_graph.recent_intervals(40);
        editor.snap_suspended = ctx.input(|input| input.modifiers.alt);
        editor.autosave.pointer_held = ctx.input(|input| input.pointer.any_down());
        let content_time = timing::scope("changed content");
        self.take_content_changes(ctx, editor);
        drop(content_time);
        if std::mem::take(&mut self.models_shown) {
            let cost = editor.timings.previous_frame_cpu_ms.max(0.0) / 1000.0;
            editor.pace_loaded_models(Duration::from_secs_f64(cost.into()));
        }
        self.models_shown = editor.take_loaded_models();
        if editor.models.loading() > 0 {
            ctx.request_repaint_after(MODELS_POLL);
        }
        self.read_texture_browser_keys(ctx, editor);
        self.read_model_browser_keys(ctx, editor);
        let input_time = timing::scope("input");
        self.handle_input(ctx, editor);
        drop(input_time);
        take_window_shot(ctx, editor);
        self.update_title(ctx, editor);
        self.presence.set(presence_status(editor));
        let panels_time = timing::scope("menus and panels");
        self.menu_bar(ctx, editor);
        self.status_bar(ctx, editor);
        self.toolbar(ctx, editor);
        self.tab_strip(ctx, editor);
        self.key_hints(ctx, editor);
        self.docks(ctx, editor);
        self.tool_palette(ctx, editor);
        drop(panels_time);
        let windows_time = timing::scope("windows");
        self.quit_dialog(ctx, editor);
        self.close_dialog(ctx, editor);
        self.disk_dialogs(ctx, editor);
        self.recovery_window(ctx, editor);
        self.tie_prompt_window(ctx, editor);
        self.hollow_window(ctx, editor);
        self.merge_window(ctx, editor);
        self.propper_window(ctx, editor);
        self.arch_window(ctx, editor);
        self.map_dialogs(ctx, editor);
        self.visgroup_windows(ctx, editor);
        self.problems_window(ctx, editor);
        self.leak_window(ctx, editor);
        self.entity_report_window(ctx, editor);
        self.logic_window(ctx, editor);
        self.cordon_window(ctx, editor);
        self.properties_window(ctx, editor);
        self.run_map_window(ctx, editor);
        self.compile_window(ctx, editor);
        self.face_edit_window(ctx, editor);
        self.vertex_merge_window(ctx, editor);
        self.texture_browser_window(ctx, editor);
        self.model_browser_window(ctx, editor);
        self.soundscape_browser_window(ctx, editor);
        self.sound_browser_window(ctx, editor);
        self.particle_browser_window(ctx, frame, editor);
        self.sky_browser_window(ctx, editor);
        self.instance_browser_window(ctx, frame, editor);
        self.options_window(ctx, editor);
        self.about_window(ctx, editor);
        self.updates(ctx, editor);
        self.multiplayer.show(ctx, editor, self.live_move.is_some());
        self.transform_window(ctx, editor);
        self.paste_special_window(ctx, editor);
        self.finish_docks(ctx, editor);
        drop(windows_time);
        if let Some(text) = editor.system_clipboard.take() {
            ctx.copy_text(text);
        }
        self.finish_compile(ctx, editor);
        apply_view_options(editor);
        self.apply_interface_options(ctx, editor);
        let views_time = timing::scope("viewports");
        let viewports = egui::CentralPanel::default()
            .frame(egui::Frame::default().fill(egui::Color32::from_gray(30)))
            .show(ctx, |ui| self.viewports(ui, editor, frame))
            .response
            .rect;
        drop(views_time);
        draw_festive(ctx, editor, viewports);
        let sound_time = timing::scope("sound");
        if editor.update_sound(ctx.input(|input| input.focused)) {
            ctx.request_repaint_after(SOUND_UPDATE_INTERVAL);
        }
        drop(sound_time);
        if !ctx.input(|input| input.pointer.any_down()) {
            editor.observe_selection();
        }
        editor.timings.update_ms = elapsed_ms(update_started);
        editor.frames_drawn += 1;
        drop(frame_time);
        self.debug.frame(ctx, editor);
    }
}

impl MalletApp {
    /// Waits until the frame rate limit lets the next frame start. The editor is not
    /// held meanwhile, so tool calls go on as the window waits.
    fn pace_frame(&mut self) {
        let now = Instant::now();
        let Some(budget) = self.frame_budget else {
            self.next_frame = now;
            self.frame_wait_ms = 0.0;
            return;
        };
        let wait = self.next_frame.saturating_duration_since(now).min(budget);
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
        self.frame_wait_ms = wait.as_secs_f32() * 1000.0;
        self.next_frame = (now + wait).max(self.next_frame) + budget;
    }
}

impl eframe::App for MalletApp {
    /// Draws one frame. An error in it does not just close the window: the editor is
    /// still held here, so [`crate::crash::stop`] can copy the unsaved maps to the
    /// autosave folder and say what happened before Mallet ends.
    ///
    /// During mouselook the frame's cursor icon is always none. A tool's hover icon
    /// changes as the camera moves over the map, and each change makes the window show
    /// the cursor again.
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.pace_frame();
        let shared = Arc::clone(&self.editor);
        let mut editor = editor::lock(&shared);
        let drawn = panic::catch_unwind(AssertUnwindSafe(|| self.frame(ctx, frame, &mut editor)));
        if drawn.is_err() {
            crate::crash::stop(&mut editor);
        }
        if editor.camera.mouse_look() {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
    }

    /// Mallet is shutting down correctly, so its marker goes and the next start has
    /// nothing to offer back. After Install and Restart, the new version starts here.
    fn on_exit(&mut self) {
        editor::lock(&self.editor).end_session();
        self.updates.relaunch_on_exit();
    }

    /// Feeds one frame of queued synthetic input from the `send_input` tool.
    ///
    /// A plain Tab is Hammer's next 2D view key. Unless a text field is being typed in,
    /// it is taken out of the input here, before egui would move the keyboard focus to a
    /// button of the side panel with it.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let mut editor = editor::lock(&self.editor);
        if let Some(frame) = editor.input_queue.pop_front() {
            raw_input.modifiers = frame.modifiers;
            raw_input.events.extend(frame.events);
            ctx.request_repaint();
        }
        if ctx.wants_keyboard_input() {
            return;
        }
        let before = raw_input.events.len();
        raw_input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key { key: egui::Key::Tab, pressed: true, modifiers, .. } if modifiers.is_none()
            )
        });
        if raw_input.events.len() < before {
            let slot = editor.active_slot;
            editor.cycle_2d_view(slot);
        }
    }
}

/// What Discord should show for the editor's current state, or `None` when Rich
/// Presence is turned off in Mallet Options.
fn presence_status(editor: &Editor) -> Option<Status> {
    let options = &editor.config.discord;
    if !options.enabled {
        return None;
    }
    let details = match &editor.document {
        Some(document) if options.show_map_name => format!("Editing {}", document.file_name()),
        Some(_) => "Editing a map".to_owned(),
        None => "No map open".to_owned(),
    };
    let compiling = editor.compile_running();
    let open = editor.tabs().len();
    let state = if compiling {
        "Compiling".to_owned()
    } else if open > 1 {
        format!("{open} maps open")
    } else {
        String::new()
    };
    Some(Status { details, state })
}

/// What was picked in File > Recent Maps.
enum RecentChoice {
    None,
    Open(PathBuf),
    ForgetMissing,
    Clear,
}

/// File > Recent Maps: the latest first, numbered like Hammer's, with the folder beside
/// each name. Maps that no longer exist are greyed out.
fn recent_maps_menu(ui: &mut egui::Ui, maps: &[PathBuf], choice: &mut RecentChoice) {
    ui.add_enabled_ui(!maps.is_empty(), |ui| {
        ui.menu_button("Recent Maps", |ui| {
            let mut missing = false;
            for (index, path) in maps.iter().enumerate() {
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                let folder = path.parent().map(short_folder).unwrap_or_default();
                let exists = path.is_file();
                missing |= !exists;
                let label = if index < 9 {
                    format!("{}  {name}", index + 1)
                } else {
                    format!("    {name}")
                };
                // One line per map: the menu widens to fit instead of squeezing the name
                // beside a long folder, which wrapped it a letter per line.
                let button = egui::Button::new(label)
                    .shortcut_text(folder)
                    .wrap_mode(egui::TextWrapMode::Extend);
                let response = ui.add_enabled(exists, button);
                if exists {
                    if response.on_hover_text(path.display().to_string()).clicked() {
                        *choice = RecentChoice::Open(path.clone());
                        ui.close_menu();
                    }
                } else {
                    response.on_disabled_hover_text(format!("{} no longer exists", path.display()));
                }
            }
            ui.separator();
            if missing && ui.button("Forget missing maps").clicked() {
                *choice = RecentChoice::ForgetMissing;
                ui.close_menu();
            }
            if ui.button("Clear the list").clicked() {
                *choice = RecentChoice::Clear;
                ui.close_menu();
            }
        });
    });
}

/// Longest folder File > Recent Maps shows beside a map, in characters.
const RECENT_FOLDER_CHARS: usize = 48;

/// A folder short enough for a menu: the drive, then as many of the last folders as fit,
/// such as `C:\…\maps_rp_city24\maps`. The full path shows when hovering.
fn short_folder(folder: &Path) -> String {
    let full = folder.display().to_string();
    if full.chars().count() <= RECENT_FOLDER_CHARS {
        return full;
    }
    let separator = std::path::MAIN_SEPARATOR;
    let root: String = folder
        .components()
        .take_while(|part| matches!(part, std::path::Component::Prefix(_) | std::path::Component::RootDir))
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let names: Vec<String> = folder
        .components()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let mut tail = String::new();
    for name in names.iter().rev() {
        let longer = if tail.is_empty() {
            name.clone()
        } else {
            format!("{name}{separator}{tail}")
        };
        if root.chars().count() + 2 + longer.chars().count() > RECENT_FOLDER_CHARS && !tail.is_empty() {
            break;
        }
        tail = longer;
    }
    format!("{root}…{separator}{tail}")
}

/// Copies the viewport settings from Mallet Options onto the camera and the view style
/// every frame, so changes show at once.
fn apply_view_options(editor: &mut Editor) {
    let view = &editor.config.view;
    editor.camera.far = view.draw_distance;
    editor.camera.fov = view.fov;
    editor.camera.move_speed = view.camera_speed;
    editor.camera.look_sensitivity = view.look_sensitivity;
    editor.camera.turn_speed = view.turn_speed;
    editor.camera.acceleration = view.flight_acceleration;
    editor.camera.wheel_step = view.wheel_step;
    editor.camera.crouch_speed = view.crouch_speed;
    crate::style::set(crate::style::ViewStyle::from_options(&editor.config.colors, view));
}

/// Draws the Christmas decorations when Mallet Options has them showing now. A
/// screenshot of the window taken for an agent is left without them.
fn draw_festive(ctx: &egui::Context, editor: &Editor, viewports: egui::Rect) {
    let shooting = !matches!(editor.window_shot, WindowShot::Idle);
    if !shooting && editor.config.interface.festive.active(std::time::SystemTime::now()) {
        crate::festive::draw(ctx, viewports);
    }
}

/// How close, in pixels, a 2D click must be to a brush's outline to select it.
fn pick_tolerance(editor: &Editor) -> f64 {
    let tolerance = editor.config.view.pick_tolerance;
    if tolerance.is_finite() {
        tolerance.clamp(1.0, 32.0)
    } else {
        4.0
    }
}

/// How many prop models are still loading in the background, in the status bar.
fn models_status(ui: &mut egui::Ui, editor: &Editor) {
    let noun = match editor.models.loading() {
        0 => return,
        1 => "model",
        _ => "models",
    };
    ui.label(format!("Loading {} {noun}", editor.models.loading()))
        .on_hover_text("Props show as boxes until their models are loaded.");
}

/// A small progress readout of the running or last compile, in the status bar.
fn compile_status(ui: &mut egui::Ui, editor: &Editor) {
    let Some(job) = editor.compiles.current() else { return };
    let job = job.lock();
    let text = match &job.outcome {
        None => {
            let step = job
                .steps
                .iter()
                .find(|step| step.status == crate::compile::StepStatus::Running)
                .map_or("Starting", |step| step.title.as_str());
            ui.add(
                egui::ProgressBar::new(job.progress())
                    .desired_width(90.0)
                    .desired_height(12.0),
            );
            let waiting = match editor.compiles.waiting().len() {
                0 => String::new(),
                waiting => format!(", {waiting} waiting"),
            };
            format!("Compiling {}: {step} {:.0}%{waiting}", job.title(), job.progress() * 100.0)
        }
        Some(crate::compile::Outcome::Succeeded) => format!("Compiled {}", job.title()),
        Some(crate::compile::Outcome::Failed(_)) => format!("Compile of {} failed", job.title()),
        Some(crate::compile::Outcome::Cancelled) => format!("Compile of {} cancelled", job.title()),
    };
    ui.label(text);
}

/// Runs one MCP tool call, with the parts of it only the window can do: taking a
/// screenshot of itself, coming to the front for a map handed over by a second copy,
/// as when one is opened from Explorer, and handling input fed to it. The waits run
/// without holding the editor.
fn call_tool(shared: &Mutex<Editor>, ctx: &egui::Context, name: &str, arguments: &serde_json::Value) -> tools::Called {
    let answer = |result: mcp::ToolResult| tools::Called { result, history: None };
    if name == "screenshot" && arguments.get("viewport").and_then(serde_json::Value::as_str) == Some("window") {
        return answer(match window_screenshot(shared, ctx) {
            Ok(png) => mcp::ToolResult::png(png),
            Err(message) => mcp::ToolResult::error(message),
        });
    }
    let mut outcome = match name {
        "screenshot" => viewport_screenshot(shared, arguments),
        _ => tools::call(shared, name, arguments),
    };
    ctx.request_repaint();
    let focus = arguments.get("focus").and_then(serde_json::Value::as_bool) == Some(true);
    if name == "open_map" && focus {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }
    if name == "compile_map" && !outcome.result.is_error {
        let wait = arguments
            .get("wait_seconds")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        if let Some(id) = tools::asked_compile(&outcome.result).filter(|_| wait > 0.0) {
            wait_for_compile(shared, ctx, id, Duration::from_secs_f64(wait.min(3600.0)));
            outcome.result = match tools::compile_status_json(&editor::lock(shared), Some(id), 40) {
                Ok(status) => mcp::ToolResult::json(&status),
                Err(message) => mcp::ToolResult::error(message),
            };
        }
    }
    if name == "send_input" && !outcome.result.is_error {
        if let Err(message) = wait_for_input(shared, ctx) {
            outcome.result = mcp::ToolResult::error(message);
        }
    }
    outcome
}

/// Takes a screenshot, and takes it again while models or textures were loading or the
/// lighting preview had not worked out all its light, until [`PICTURE_TIMEOUT`] has passed.
/// The window has the editor to itself in between.
fn viewport_screenshot(shared: &Mutex<Editor>, arguments: &serde_json::Value) -> tools::Called {
    let deadline = Instant::now() + PICTURE_TIMEOUT;
    let sent = editor::lock(shared).gpu.as_ref().map(Renderer3D::sent_work);
    if let Some(sent) = sent {
        sent.wait(deadline);
    }
    loop {
        let outcome = tools::call(shared, "screenshot", arguments);
        if !tools::picture_unfinished(&outcome.result) || !wait_for_picture(shared, deadline) {
            return outcome;
        }
    }
}

/// Leaves the editor to the window until the models still loading are there and the graphics
/// card and the lighting preview's worker threads are done with what they have, so there is
/// something new to draw. Returns whether that was before `deadline`.
fn wait_for_picture(shared: &Mutex<Editor>, deadline: Instant) -> bool {
    while Instant::now() < deadline {
        thread::sleep(PICTURE_PAUSE);
        let sent = {
            let mut editor = editor::lock(shared);
            editor.take_loaded_models();
            if editor.models.loading() > 0 {
                continue;
            }
            let Some(gpu) = editor.gpu.as_mut() else {
                return true;
            };
            if gpu.lighting_on_workers() {
                continue;
            }
            gpu.sent_work()
        };
        return sent.wait(deadline);
    }
    false
}

/// Waits, without holding the editor in between, until a compile has had its turn and the
/// window has dealt with its end, or the time is up.
fn wait_for_compile(shared: &Mutex<Editor>, ctx: &egui::Context, id: u64, limit: Duration) {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline && editor::lock(shared).compiles.is_pending(id) {
        ctx.request_repaint();
        thread::sleep(Duration::from_millis(100));
    }
}

/// Asks the window for a screenshot of itself and waits for the PNG.
fn window_screenshot(shared: &Mutex<Editor>, ctx: &egui::Context) -> Result<Vec<u8>, String> {
    editor::lock(shared).window_shot = WindowShot::Requested;
    let deadline = Instant::now() + INPUT_TIMEOUT;
    while Instant::now() < deadline {
        {
            let mut editor = editor::lock(shared);
            if let WindowShot::Done(_) = editor.window_shot {
                let WindowShot::Done(result) = std::mem::take(&mut editor.window_shot) else {
                    unreachable!("matched above");
                };
                return result;
            }
        }
        ctx.request_repaint();
        thread::sleep(Duration::from_millis(5));
    }
    editor::lock(shared).window_shot = WindowShot::Idle;
    Err("the window did not take the screenshot in time; it may be minimized".to_owned())
}

/// Sends a requested window screenshot to the GPU and encodes the image when it arrives.
fn take_window_shot(ctx: &egui::Context, editor: &mut Editor) {
    match editor.window_shot {
        WindowShot::Requested => {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
            editor.window_shot = WindowShot::Waiting;
            ctx.request_repaint();
        }
        WindowShot::Waiting => {
            let image = ctx.input(|input| {
                input.raw.events.iter().find_map(|event| match event {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            match image {
                Some(image) => editor.window_shot = WindowShot::Done(encode_screenshot(&image)),
                None => ctx.request_repaint(),
            }
        }
        _ => {}
    }
}

fn encode_screenshot(image: &egui::ColorImage) -> Result<Vec<u8>, String> {
    let [width, height] = image.size;
    let size = tiny_skia::IntSize::from_wh(width as u32, height as u32).ok_or("the window has no area")?;
    let bytes: Vec<u8> = image.pixels.iter().flat_map(|pixel| pixel.to_array()).collect();
    let pixmap = tiny_skia::Pixmap::from_vec(bytes, size).ok_or("the screenshot has the wrong size")?;
    pixmap.encode_png().map_err(|error| error.to_string())
}

/// Waits until the window has handled all queued synthetic input, including the frame
/// that consumed the last of it.
fn wait_for_input(shared: &Mutex<Editor>, ctx: &egui::Context) -> Result<(), String> {
    let deadline = Instant::now() + INPUT_TIMEOUT;
    let mut drained_at = None;
    while Instant::now() < deadline {
        {
            let editor = editor::lock(shared);
            match drained_at {
                None if editor.input_queue.is_empty() => drained_at = Some(editor.frames_drawn),
                Some(frame) if editor.frames_drawn > frame => return Ok(()),
                _ => {}
            }
        }
        ctx.request_repaint();
        thread::sleep(Duration::from_millis(5));
    }
    editor::lock(shared).input_queue.clear();
    Err("the window did not handle the input in time; it may be minimized".to_owned())
}

/// Mounts the game content and reads the entity classes on a thread of their own, so
/// they load while the window and its graphics device are being made instead of after.
/// [`MalletApp::new`] waits for the returned thread before it opens the first map.
pub fn load_game_content_in_background(editor: Arc<Mutex<Editor>>) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("mallet game content".to_owned())
        .spawn(move || load_game_content(&mut editor::lock(&editor)))
        .expect("the game content thread starts")
}

/// Mounts the configured game folder, or finds an installed Source game the first time
/// and remembers it.
fn load_game_content(editor: &mut Editor) {
    editor.config = Config::load();
    editor.layout = editor.config.interface.viewports.clone();
    editor.place_viewports();
    editor.grid = editor.config.view.default_grid;
    editor.adopt_new_map_options();
    editor.material = editor.config.editing.material();
    editor.entity_class = editor.config.editing.entity();
    let config = editor.config.clone();
    let detected = config.game_dir.is_none();
    let found = || config::detect_game_dir(config.steam_dir.as_deref());
    let Some(game_dir) = config.game_dir.clone().or_else(found) else {
        return;
    };
    if editor.set_game_dir(&game_dir).is_ok() && detected {
        editor.config.game_dir = Some(game_dir);
        editor.save_config();
    }
    if !config.fgds.is_empty() {
        if let Err(error) = editor.set_fgds(&config.fgds) {
            editor.message = format!("Could not read the chosen FGD files: {error}");
        }
    }
}

/// Asks for FGD files to read entity classes from as well as the ones already read, reads
/// them and remembers them.
fn choose_fgd_files(editor: &mut Editor) {
    let mut dialog = rfd::FileDialog::new()
        .set_title("Add FGD files")
        .add_filter("Forge Game Data", &["fgd"]);
    if let Some(bin) = editor
        .game_dir()
        .and_then(Path::parent)
        .map(|parent| parent.join("bin"))
    {
        dialog = dialog.set_directory(bin);
    }
    let Some(paths) = dialog.pick_files() else {
        return;
    };
    if let Err(error) = editor.add_fgds(paths) {
        editor.message = format!("Could not read the FGD files: {error}");
    }
}

/// Asks for the game folder that holds `gameinfo.txt`, mounts it and remembers it.
fn choose_game_dir(editor: &mut Editor) {
    let Some(folder) = rfd::FileDialog::new()
        .set_title("Choose the game folder that contains gameinfo.txt")
        .pick_folder()
    else {
        return;
    };
    if let Err(error) = editor.choose_game(&folder) {
        editor.message = error;
    }
}

/// Opens the map given on the command line, or starts a new map like Hammer when there is
/// none or it fails to load. A load failure stays in the status bar.
fn open_or_new(editor: &mut Editor, path: Option<PathBuf>) {
    let Some(path) = path else {
        editor.new_map();
        return;
    };
    if editor.open(&path).is_err() {
        let failure = std::mem::take(&mut editor.message);
        editor.new_map();
        editor.message = failure;
    }
}

/// A change to the viewport layout asked for from a viewport's label. It is made once
/// every viewport of the frame is drawn, so none of them is drawn in a place it has left.
#[derive(Clone, Copy)]
enum LayoutChange {
    Split(usize, SplitAxis),
    Close(usize),
    Maximize(usize),
    Swap(usize, usize),
    Dock(usize, usize, Edge),
}

impl LayoutChange {
    fn apply(self, editor: &mut Editor) {
        match self {
            Self::Split(slot, axis) => editor.split_viewport(slot, axis),
            Self::Close(slot) => editor.close_viewport(slot),
            Self::Maximize(slot) => editor.toggle_maximized(slot),
            Self::Swap(slot, other) => editor.swap_viewports(slot, other),
            Self::Dock(slot, target, edge) => editor.dock_viewport(slot, target, edge),
        }
    }
}

/// Draws a viewport's label as a button: clicking it opens a menu to switch the slot
/// between the 3D and 2D view types, split it, maximize it or close it, and dragging it
/// onto another viewport moves this one there. A lighting preview also gets a sun button
/// beside its label with the lighting settings used most. Returns the change to the layout
/// the user asked for, if any.
fn viewport_menu(
    ui: &mut egui::Ui,
    slot: usize,
    rect: Rect,
    rects: &[Option<Rect>; SLOTS],
    editor: &mut Editor,
) -> Option<LayoutChange> {
    let mode = editor.layout.mode(slot);
    let mut change = None;
    let font = egui::FontId::proportional(13.0);
    let width = ui.fonts(|fonts| {
        fonts
            .layout_no_wrap(mode.label().to_owned(), font, egui::Color32::WHITE)
            .size()
            .x
    });
    let label = Rect::from_min_size(rect.left_top() + egui::vec2(3.0, 2.0), egui::vec2(width + 8.0, 19.0));
    let response = ui
        .interact(label, Id::new(("viewport_label", slot)), Sense::click_and_drag())
        .on_hover_text("Change this viewport's type, split it or close it; drag it onto another viewport to move it");
    let pointer = ui.input(|input| input.pointer.interact_pos());
    let drop = pointer
        .filter(|_| response.dragged() || response.drag_stopped())
        .and_then(|pointer| Some((viewport_move::drop_at(rects, slot, pointer)?, pointer)));
    if response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if let Some((drop, pointer)) = drop {
            viewport_move::draw_drop(ui.ctx(), rects, drop, pointer, mode.label());
        }
    } else if let (true, Some((drop, _))) = (response.drag_stopped(), drop) {
        change = Some(match drop {
            viewport_move::Drop::Swap(other) => LayoutChange::Swap(slot, other),
            viewport_move::Drop::Dock(target, edge) => LayoutChange::Dock(slot, target, edge),
        });
    } else if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter_at(rect).rect_stroke(
            label,
            2.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(120)),
            egui::StrokeKind::Inside,
        );
    }
    let popup = Id::new(("viewport_menu", slot));
    if response.clicked() {
        ui.memory_mut(|memory| memory.toggle_popup(popup));
    }
    egui::popup::popup_below_widget(ui, popup, &response, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(140.0);
        for (index, choice) in ViewMode::ALL.into_iter().enumerate() {
            let first_2d =
                index > 0 && choice.view_index().is_some() && ViewMode::ALL[index - 1].view_index().is_none();
            if first_2d {
                ui.separator();
            }
            if ui.selectable_label(choice == mode, choice.menu_label()).clicked() {
                editor.set_slot_mode(slot, choice);
            }
        }
        ui.separator();
        let room = editor.layout.closed_slot().is_some();
        let several = editor.layout.shown().len() > 1;
        let maximize = if editor.maximized.is_some() { "Restore Views" } else { "Maximize" };
        let entries = [
            ("Split Right", room, LayoutChange::Split(slot, SplitAxis::Columns)),
            ("Split Down", room, LayoutChange::Split(slot, SplitAxis::Rows)),
            (maximize, several, LayoutChange::Maximize(slot)),
            ("Close Viewport", several, LayoutChange::Close(slot)),
        ];
        for (text, enabled, entry) in entries {
            if ui.add_enabled(enabled, egui::SelectableLabel::new(false, text)).clicked() {
                change = Some(entry);
            }
        }
    });
    let mut beside = label;
    if mode == ViewMode::Lighting {
        beside = lighting_button(ui, slot, rect, label, editor);
    }
    if mode.view_index().is_none() {
        camera_button(ui, slot, rect, beside, editor);
    }
    change
}

/// The camera button beside a 3D viewport's label, which opens the field of view, draw
/// distance and the camera's preview in the 2D views; Mallet Options > Viewports has
/// every viewport setting.
fn camera_button(ui: &mut egui::Ui, slot: usize, rect: Rect, beside: Rect, editor: &mut Editor) {
    let button = Rect::from_min_size(beside.right_top() + egui::vec2(2.0, 0.0), egui::vec2(20.0, 19.0));
    let response = ui
        .interact(button, Id::new(("camera_button", slot)), Sense::click_and_drag())
        .on_hover_text("Camera settings");
    let painter = ui.painter_at(rect);
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        painter.rect_stroke(
            button,
            2.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(120)),
            egui::StrokeKind::Inside,
        );
    }
    painter.text(
        button.center(),
        egui::Align2::CENTER_CENTER,
        egui_phosphor::regular::VIDEO_CAMERA,
        egui::FontId::proportional(14.0),
        crate::style::current().camera,
    );
    settings_popup(ui, Id::new(("camera_settings", slot)), &response, |ui| {
        let mut more = false;
        let changed = options::camera_quick_settings(ui, editor, &mut more);
        if more {
            editor.options_open = true;
            editor.options_section = Some("viewports".to_owned());
        }
        let busy = ui.input(|input| input.pointer.any_down());
        let unsaved = ui.memory(|memory| memory.data.get_temp::<bool>(response.id).unwrap_or(false)) || changed;
        if unsaved && !busy {
            editor.save_config();
        }
        ui.memory_mut(|memory| memory.data.insert_temp(response.id, unsaved && busy));
        more
    });
}

/// The sun button beside a lighting preview's label, which opens the lighting settings
/// used most; Mallet Options > Lighting preview has every one.
fn lighting_button(ui: &mut egui::Ui, slot: usize, rect: Rect, label: Rect, editor: &mut Editor) -> Rect {
    let button = Rect::from_min_size(label.right_top() + egui::vec2(2.0, 0.0), egui::vec2(20.0, 19.0));
    let response = ui
        .interact(button, Id::new(("lighting_button", slot)), Sense::click_and_drag())
        .on_hover_text("Lighting preview settings");
    let painter = ui.painter_at(rect);
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        painter.rect_stroke(
            button,
            2.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(120)),
            egui::StrokeKind::Inside,
        );
    }
    painter.text(
        button.center(),
        egui::Align2::CENTER_CENTER,
        egui_phosphor::regular::SUN,
        egui::FontId::proportional(14.0),
        egui::Color32::from_rgb(255, 214, 120),
    );
    settings_popup(ui, Id::new(("lighting_settings", slot)), &response, |ui| {
        ui.set_min_width(250.0);
        let before = editor.config.lighting.clone();
        let mut more = false;
        options::lighting_quick_settings(ui, editor, &mut more);
        let stats = editor.gpu.as_ref().and_then(Renderer3D::lighting_stats);
        if let Some(stats) = stats {
            ui.separator();
            let waiting = if stats.waiting > 0 {
                format!(", {} more coming", stats.waiting)
            } else {
                String::new()
            };
            let luxels = match (stats.baking, stats.luxels_shown) {
                (Some(done), _) => format!("\nBaking {} luxels: {:.0}%", stats.luxels, done * 100.0),
                (None, true) => format!("\nFaces lit from {} baked luxels", stats.luxels),
                (None, false) => String::new(),
            };
            ui.label(
                egui::RichText::new(format!(
                    "{} lights ({} from textures), {} with shadows and {} with small shadows{waiting}{luxels}",
                    stats.lights, stats.texture_lights, stats.shadowed, stats.small_shadowed
                ))
                .small()
                .color(egui::Color32::GRAY),
            );
        }
        if more {
            editor.options_open = true;
            editor.options_section = Some("lighting".to_owned());
        }
        let busy = ui.input(|input| input.pointer.any_down());
        if editor.config.lighting != before && !busy {
            editor.save_config();
        }
        more
    });
    button
}

/// A settings panel that opens below `anchor` when it is clicked and stays open while the
/// drop-downs inside it are used. It closes when `anchor` is clicked again, on Escape, on a
/// press outside it while none of its drop-downs is open, or when `add_contents` returns
/// true.
fn settings_popup(ui: &egui::Ui, id: Id, anchor: &Response, add_contents: impl FnOnce(&mut egui::Ui) -> bool) {
    let ctx = ui.ctx().clone();
    let mut open = ctx.data(|data| data.get_temp::<bool>(id).unwrap_or(false));
    if anchor.clicked() {
        open = !open;
    }
    if !open {
        ctx.data_mut(|data| data.remove::<bool>(id));
        return;
    }
    let shown = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(anchor.rect.left_bottom() + egui::vec2(0.0, 2.0))
        .constrain(true)
        .show(&ctx, |ui| {
            egui::Frame::popup(ui.style())
                .show(ui, |ui| {
                    ui.set_min_width(250.0);
                    add_contents(ui)
                })
                .inner
        });
    let inner_popup_open = ctx.memory(|memory| memory.any_popup_open());
    let pressed_outside = ctx.input(|input| {
        input.pointer.any_pressed()
            && input
                .pointer
                .interact_pos()
                .is_some_and(|at| !shown.response.rect.contains(at) && !anchor.rect.contains(at))
    });
    let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
    if shown.inner || (!inner_popup_open && (pressed_outside || escape)) {
        open = false;
    }
    ctx.data_mut(|data| data.insert_temp(id, open));
}

/// A hint at the bottom of a lighting preview whose map gives off no light at all, `lift`
/// pixels up to stand clear of the tool hints.
fn lighting_notice(painter: &egui::Painter, rect: Rect, editor: &Editor, lift: f32) {
    let lighting = &editor.scene.lighting;
    let dark = lighting.lights.is_empty()
        && lighting.ambient.is_none()
        && editor.texture_lights.is_empty()
        && editor.config.lighting.fill <= 0.0;
    if !dark || editor.document.is_none() {
        return;
    }
    painter.text(
        rect.left_bottom() + egui::vec2(8.0, -8.0 - lift),
        egui::Align2::LEFT_BOTTOM,
        "No lights: place one from the side panel's Lighting menu, or raise the fill light",
        egui::FontId::proportional(12.0),
        egui::Color32::from_gray(160),
    );
}

/// Names what the sound preview plays, above the 3D view's bottom-left corner, `lift`
/// pixels up to stand clear of the tool hints.
fn sound_notice(painter: &egui::Painter, rect: Rect, editor: &Editor, lift: f32) {
    if !editor.config.sound.show_status {
        return;
    }
    let Some((text, warning)) = editor.sound.status().notice(&editor.scene.sounds) else {
        return;
    };
    let color = if warning {
        egui::Color32::from_rgb(255, 190, 80)
    } else {
        egui::Color32::from_gray(200)
    };
    let galley = painter.layout_no_wrap(
        format!("{}  {text}", egui_phosphor::regular::SPEAKER_HIGH),
        egui::FontId::proportional(12.0),
        color,
    );
    let corner = rect.left_bottom() + egui::vec2(8.0, -26.0 - lift - galley.size().y);
    let backdrop = Rect::from_min_size(corner, galley.size()).expand2(egui::vec2(5.0, 2.0));
    painter.rect_filled(backdrop, 3.0, egui::Color32::from_black_alpha(170));
    painter.galley(corner, galley, color);
}

/// Tells what clicks in the 3D view do while they pick faces for a keyvalue.
fn face_pick_notice(painter: &egui::Painter, rect: Rect, editor: &Editor) {
    let Some(pick) = editor.active_face_pick() else {
        position_pick_notice(painter, rect, editor);
        return;
    };
    painter.text(
        rect.center_top() + egui::vec2(0.0, 26.0),
        egui::Align2::CENTER_TOP,
        format!(
            "Picking faces for {}: click lists one face, Ctrl+click adds or takes off, Escape stops",
            pick.key
        ),
        egui::FontId::proportional(13.0),
        egui::Color32::from_rgb(255, 210, 60),
    );
}

/// Tells what the next click in the 3D view does while it places a sound position or
/// the origin of Propper's model.
fn position_pick_notice(painter: &egui::Painter, rect: Rect, editor: &Editor) {
    if editor.propper.picking_origin {
        painter.text(
            rect.center_top() + egui::vec2(0.0, 26.0),
            egui::Align2::CENTER_TOP,
            "Picking the model's origin: click a surface to put it there, Escape stops",
            egui::FontId::proportional(13.0),
            egui::Color32::from_rgb(255, 210, 60),
        );
    }
    let Some(pick) = editor.active_position_pick() else {
        return;
    };
    painter.text(
        rect.center_top() + egui::vec2(0.0, 26.0),
        egui::Align2::CENTER_TOP,
        format!("Picking {}: click a surface to put it there, Escape stops", pick.key),
        egui::FontId::proportional(13.0),
        egui::Color32::from_rgb(255, 210, 60),
    );
}

/// Makes the viewport renderer for the window's graphics card.
fn new_renderer(render_state: &egui_wgpu::RenderState) -> Renderer3D {
    let gamma_view = render_state
        .adapter
        .get_downlevel_capabilities()
        .flags
        .contains(eframe::wgpu::DownlevelFlags::VIEW_FORMATS);
    Renderer3D::new(&render_state.device, &render_state.queue, gamma_view)
}

/// Registers a GPU image with egui the first time, and refreshes egui's reference when the
/// image was recreated.
fn show_texture(
    render_state: &egui_wgpu::RenderState,
    slot: &mut Option<egui::TextureId>,
    view: &eframe::wgpu::TextureView,
    recreated: bool,
) -> egui::TextureId {
    let mut egui_renderer = render_state.renderer.write();
    let filter = eframe::wgpu::FilterMode::Nearest;
    match *slot {
        Some(id) if !recreated => id,
        Some(id) => {
            egui_renderer.update_egui_texture_from_wgpu_texture(&render_state.device, view, filter, id);
            id
        }
        None => {
            let id = egui_renderer.register_native_texture(&render_state.device, view, filter);
            *slot = Some(id);
            id
        }
    }
}

fn elapsed_ms(started: Instant) -> f32 {
    started.elapsed().as_secs_f32() * 1000.0
}

fn snap(point: DVec2, grid: f64) -> DVec2 {
    (point / grid).round() * grid
}

/// Applies a click: selects what was hit, toggles it with Ctrl or adds it with Shift.
/// Clicking empty space without either clears the selection.
fn pick(editor: &mut Editor, hit: Option<crate::scene::Owner>, modifiers: Modifiers) {
    match hit {
        Some(owner) => editor.select_picked([owner], select_3d::select_mode(modifiers)),
        None if modifiers.ctrl || modifiers.shift => {}
        None => editor.clear_selection(),
    }
}

fn run(action: Action, editor: &mut Editor) {
    match action {
        Action::OpenFile => {
            let both = [MapFormat::Mallet.extension(), MapFormat::Vmf.extension()];
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("Maps", &both)
                .add_filter(MapFormat::Mallet.name(), &[MapFormat::Mallet.extension()])
                .add_filter(MapFormat::Vmf.name(), &[MapFormat::Vmf.extension()])
                .pick_file()
            {
                let _ = editor.open_in_tab(&path);
            }
        }
        Action::LoadPointfile => {
            let mut dialog = rfd::FileDialog::new().add_filter("VBSP pointfiles", &["lin"]);
            if let Some(folder) = editor.pointfile_path().and_then(|path| path.parent().map(Path::to_owned)) {
                dialog = dialog.set_directory(folder);
            }
            if let Some(path) = dialog.pick_file() {
                if let Err(error) = editor.load_pointfile(&path) {
                    editor.message = format!("Could not load the pointfile: {error}");
                }
            }
        }
        Action::LoadPortalFile => {
            let mut dialog = rfd::FileDialog::new().add_filter("VBSP portal files", &["prt"]);
            if let Some(folder) = editor.portal_file_path().and_then(|path| path.parent().map(Path::to_owned)) {
                dialog = dialog.set_directory(folder);
            }
            if let Some(path) = dialog.pick_file() {
                if let Err(error) = editor.load_portal_file(&path) {
                    editor.message = format!("Could not load the portal file: {error}");
                }
            }
        }
        Action::UnloadPortalFile => {
            editor.clear_portal_file();
            editor.message = "The portals are hidden".to_owned();
        }
        Action::UnloadPointfile => {
            editor.clear_pointfile();
            editor.message = "The leak line is hidden".to_owned();
        }
        Action::GoToLeak if editor.pointfile.is_none() => {
            editor.message = "No leak line is loaded: use Map > Check for Leaks or Load Pointfile".to_owned();
        }
        Action::GoToLeak => editor.go_to_leak(),
        Action::NextLeakPoint => editor.step_leak(1),
        Action::PreviousLeakPoint => editor.step_leak(-1),
        Action::NewFile => editor.new_tab(),
        Action::SaveFile => save_map(editor),
        Action::Undo => {
            let _ = editor.undo();
        }
        Action::Redo => {
            let _ = editor.redo();
        }
        Action::Cut => report(editor.cut_selection().map(drop), editor),
        Action::Copy => report(editor.copy_selection().map(drop), editor),
        Action::Paste => report(editor.paste_at_cursor().map(drop), editor),
        Action::PasteSpecial => report(editor.open_paste_special(), editor),
        Action::ReloadInstances => editor.reload_instances(),
        Action::GridSmaller => editor.change_grid(0.5),
        Action::GridLarger => editor.change_grid(2.0),
        Action::ToggleSnapToGrid => {
            editor.snap_to_grid = !editor.snap_to_grid;
            editor.message = format!("Snap to grid {}", on_off(editor.snap_to_grid));
        }
        Action::ToggleHalfGridSnap => editor.toggle_half_grid_snap(),
        Action::ToggleShowGrid => {
            editor.show_grid = !editor.show_grid;
            editor.message = format!("Grid {}", if editor.show_grid { "shown" } else { "hidden" });
        }
        Action::ToggleShowGrid3D => editor.toggle_grid_3d(),
        Action::ToggleModelWireframes => {
            let shown = !editor.config.view.model_wireframes;
            editor.config.view.model_wireframes = shown;
            editor.save_config();
            editor.message = format!("Model wireframes in the 2D views {}", on_off(shown));
        }
        Action::ToggleSeenOnly2D => {
            let only = !editor.config.view.only_seen_2d;
            editor.config.view.only_seen_2d = only;
            editor.save_config();
            editor.message = if only {
                "The 2D views show only what the 3D camera sees".to_owned()
            } else {
                "The 2D views show the whole map".to_owned()
            };
        }
        Action::ToggleDisplacements2D => {
            let shown = !editor.config.view.displacements_2d;
            editor.config.view.displacements_2d = shown;
            editor.save_config();
            editor.message = format!("Displacements in the 2D views {}", if shown { "shown" } else { "hidden" });
        }
        Action::ToggleToolTextures => {
            let shown = !editor.config.view.tool_textures;
            editor.config.view.tool_textures = shown;
            editor.save_config();
            editor.message = format!("Tool textures in the 3D views {}", if shown { "shown" } else { "hidden" });
        }
        Action::ToggleNodraw => {
            let shown = !editor.config.view.nodraw;
            editor.config.view.nodraw = shown;
            editor.save_config();
            editor.message = format!("Nodraw in the 3D views {}", if shown { "shown" } else { "hidden" });
        }
        Action::Toggle3DSkybox => {
            let shown = !editor.config.view.skybox_3d;
            editor.config.view.skybox_3d = shown;
            editor.save_config();
            editor.message = format!("3D skybox in the 3D views {}", if shown { "shown" } else { "hidden" });
        }
        Action::ToggleSkyTextures => {
            let shown = !editor.config.view.sky_textures;
            editor.config.view.sky_textures = shown;
            editor.save_config();
            editor.message = format!("Sky textures in the 3D views {}", if shown { "shown" } else { "hidden" });
        }
        Action::ToggleHelpers => {
            let shown = !editor.config.view.helpers;
            editor.config.view.helpers = shown;
            editor.save_config();
            editor.message = format!("Editor helpers in the 3D views {}", if shown { "shown" } else { "hidden" });
        }
        Action::ToggleDisplacementEdgeCollapse => {
            let shown = !editor.config.view.collapsed_vertices;
            editor.config.view.collapsed_vertices = shown;
            editor.save_config();
            editor.message = if shown {
                "Showing in pink the displacement vertices the compiler collapses next to lower-power neighbours"
            } else {
                "Hiding the collapsed displacement vertices"
            }
            .to_owned();
        }
        Action::ToggleConnections => {
            let shown = !editor.config.view.connections;
            editor.config.view.connections = shown;
            editor.save_config();
            editor.message = format!("Connection lines {}", if shown { "shown" } else { "hidden" });
        }
        Action::ParticlesOff | Action::ParticlesSelected | Action::ParticlesAll => {
            editor.config.view.particles = match action {
                Action::ParticlesOff => ParticleShow::Off,
                Action::ParticlesSelected => ParticleShow::Selected,
                _ => ParticleShow::All,
            };
            editor.save_config();
            editor.message = format!("Particles in the 3D views: {}", editor.config.view.particles.label());
        }
        Action::ToggleParticlePause => {
            let paused = !editor.particle_playback.paused;
            editor.particle_playback.paused = paused;
            editor.message = format!("Particles {}", if paused { "paused" } else { "playing" });
        }
        Action::RestartParticles => {
            editor.restart_particles();
            editor.message = "Started every particle effect over".to_owned();
        }
        Action::ToggleWalkableTriangles => {
            let shown = !editor.config.view.walkable_triangles;
            editor.config.view.walkable_triangles = shown;
            editor.save_config();
            editor.message = if shown {
                "Tinting in red the displacement triangles too steep to walk on, and in yellow those too steep to build on"
            } else {
                "Hiding the walkable displacement triangles"
            }
            .to_owned();
        }
        Action::SelectionTool => editor.set_tool(Tool::Select),
        Action::CameraTool => {
            editor.set_tool(Tool::Camera);
            editor.message = "Camera tool: drag in a 2D view to place the camera (Shift adds one); Page Up and Page Down switch cameras; drag in 3D to look (left) or move (right)"
                .to_owned();
        }
        Action::MagnifyTool => {
            editor.set_tool(Tool::Magnify);
            editor.message = "Magnify tool: click a 2D view to zoom in, right-click to zoom out".to_owned();
        }
        Action::CordonTool => {
            editor.set_tool(Tool::Cordon);
            editor.message = "Cordon tool: drag the picked cordon's handles to resize it or its inside to move it, click another cordon to pick it, drag elsewhere to redraw it"
                .to_owned();
        }
        Action::ToggleCordon => report(editor.toggle_cordon(), editor),
        Action::PreviousCamera | Action::NextCamera if editor.tool == Tool::Camera => {
            editor.step_camera(action == Action::NextCamera);
        }
        Action::PreviousCamera | Action::NextCamera if editor.tool == Tool::Select => {
            editor.cycle_selection(action == Action::NextCamera);
        }
        Action::PreviousCamera | Action::NextCamera => {}
        Action::DeleteSelection if editor.tool == Tool::Camera => report(editor.delete_camera(), editor),
        Action::BlockTool => {
            editor.set_tool(Tool::Block);
            editor.message =
                "Block tool: drag in a 2D view, or on a face or the ground in the 3D view, to draw a box; Enter creates it"
                    .to_owned();
        }
        Action::EntityTool => editor.set_tool(Tool::Entity),
        Action::TextureTool => editor.set_tool(Tool::Texture),
        Action::ApplyCurrentTexture => report(editor.apply_current_texture().map(drop), editor),
        Action::ClipTool if editor.tool == Tool::Clip => editor.cycle_clip_keep(),
        Action::ClipTool => {
            editor.set_tool(Tool::Clip);
            editor.message = editor.clip_tool_hint();
        }
        Action::ClipThreePoint if editor.tool == Tool::Clip => editor.toggle_three_point_clip(),
        Action::ClipThreePoint => {}
        Action::ClipMeasurements if editor.tool == Tool::Clip => editor.toggle_clip_measurements(),
        Action::ClipMeasurements => {}
        Action::VertexTool => {
            editor.set_tool(Tool::Vertex);
            editor.message = if editor.selection.is_empty() {
                "Vertex tool: select brushes to edit their vertices".to_owned()
            } else {
                "Vertex tool: drag corners and edges; Ctrl+F splits a face between two corners".to_owned()
            };
        }
        Action::OverlayTool => {
            editor.set_tool(Tool::Overlay);
            editor.message =
                "Overlay tool: click a face in the 3D view to place the current material, or drag across it to size \
                 it; drag a corner to resize"
                    .to_owned();
        }
        Action::DecalTool => {
            editor.set_tool(Tool::Decal);
            editor.message = "Decal tool: click a face in the 3D view to place the current material".to_owned();
        }
        Action::SplitFace => report(editor.split_vertex_face(), editor),
        Action::SelectAll => editor.select_all(),
        Action::IgnoreGroups => editor.cycle_pick_mode(),
        Action::ClearSelection if editor.cancel_paste() => {}
        Action::ClearSelection if editor.stop_face_pick() => {}
        Action::ClearSelection if editor.stop_position_pick() => {}
        Action::ClearSelection if editor.stop_origin_pick() => {}
        Action::ClearSelection => {
            let pending = editor.overlay.block.take().is_some()
                | editor.overlay.entity.take().is_some()
                | (editor.tool == Tool::Clip && editor.clear_clip_points());
            if editor.tool == Tool::Texture {
                editor.clear_face_selection();
            } else if editor.tool == Tool::Vertex && (editor.vertex.merge_prompt || editor.clear_vertex_selection()) {
            } else if matches!(editor.tool, Tool::Clip | Tool::Cordon) && !pending {
                editor.set_tool(Tool::Select);
                editor.message = "Selection tool".to_owned();
            } else if !pending {
                editor.clear_selection();
            }
        }
        Action::DeleteSelection => {
            let _ = editor.delete_selection();
        }
        Action::HideSelection => {
            let _ = editor.hide_selection();
        }
        Action::HideUnselected => {
            let _ = editor.hide_unselected();
        }
        Action::ShowAllHidden => {
            let _ = editor.show_all_hidden();
        }
        Action::QuickHideToVisGroup => {
            if let Err(error) = editor.quick_hidden_to_visgroup() {
                editor.message = error;
            }
        }
        Action::ShowAllVisGroups => {
            let _ = editor.show_all_visgroups();
        }
        Action::CreateBlock => {
            let result = match editor.tool {
                Tool::Block => editor.commit_block().map(|_| ()),
                Tool::Entity => editor.commit_entity().map(|_| ()),
                Tool::Clip => editor.apply_clip().map(|_| ()),
                Tool::Select
                | Tool::Texture
                | Tool::Vertex | Tool::Overlay | Tool::Decal | Tool::Camera | Tool::Magnify | Tool::Cordon => Ok(()),
            };
            if let Err(error) = result {
                editor.message = error;
            }
        }
        Action::CenterViews2D => editor.center_2d_on_selection(),
        Action::CenterView3D => editor.center_3d_on_selection(),
        Action::MaximizeView => editor.toggle_maximized(editor.active_slot),
        Action::AutosizeViews => editor.even_out_viewports(),
        Action::ViewTop => editor.set_slot_mode(editor.active_slot, ViewMode::Top),
        Action::ViewSide => editor.set_slot_mode(editor.active_slot, ViewMode::Side),
        Action::ViewFront => editor.set_slot_mode(editor.active_slot, ViewMode::Front),
        Action::ViewTextured => editor.set_slot_mode(editor.active_slot, ViewMode::Textured),
        Action::ViewShaded => editor.set_slot_mode(editor.active_slot, ViewMode::Shaded),
        Action::ViewLighting => editor.set_slot_mode(editor.active_slot, ViewMode::Lighting),
        Action::NextViewType => editor.cycle_2d_view(editor.active_slot),
        Action::MapProperties => {
            editor.properties_world = true;
            editor.properties_open = true;
        }
        Action::Properties => {
            editor.properties_world = false;
            editor.properties_open = true;
        }
        Action::MoveToWorld => report(editor.move_to_world().map(drop), editor),
        Action::DropToFloor => report(editor.drop_to_floor().map(drop), editor),
        Action::Carve => report(editor.carve().map(drop), editor),
        Action::Group => report(editor.group_selection(), editor),
        Action::Ungroup => report(editor.ungroup_selection(), editor),
        Action::Options => editor.options_open = true,
        Action::Transform => editor.transform_open = true,
        Action::SnapToGrid | Action::SnapToGridIndividually => report(
            editor.snap_selection_to_grid(action == Action::SnapToGridIndividually),
            editor,
        ),
        Action::FlipHorizontal | Action::FlipVertical => {
            report(editor.flip_in_view(action == Action::FlipVertical), editor)
        }
        Action::AlignLeft => report(editor.align_in_view(false, false), editor),
        Action::AlignRight => report(editor.align_in_view(false, true), editor),
        Action::AlignTop => report(editor.align_in_view(true, true), editor),
        Action::AlignBottom => report(editor.align_in_view(true, false), editor),
        Action::ToggleTextureLock => {
            editor.config.transform.texture_lock = !editor.config.transform.texture_lock;
            editor.message = format!("Texture lock {}", on_off(editor.config.transform.texture_lock));
            editor.save_config();
        }
        Action::ToggleTextureScaleLock => {
            editor.config.transform.texture_scale_lock = !editor.config.transform.texture_scale_lock;
            editor.message = format!(
                "Texture scale lock {}",
                on_off(editor.config.transform.texture_scale_lock)
            );
            editor.save_config();
        }
        Action::ToggleGizmo => {
            editor.config.transform.gizmo = !editor.config.transform.gizmo;
            editor.message = format!("3D gizmo {}", on_off(editor.config.transform.gizmo));
            editor.save_config();
        }
        Action::CycleGizmoMode => editor.cycle_gizmo_mode(),
        Action::ToggleGizmoSpace => editor.toggle_gizmo_space(),
        Action::ToggleRotationSnap => {
            let transform = &mut editor.config.transform;
            transform.snap_rotation = !transform.snap_rotation;
            editor.message = format!(
                "Rotation snap {} ({}\u{b0})",
                on_off(transform.snap_rotation),
                transform.rotation_snap
            );
            editor.save_config();
        }
        _ => {}
    }
}

const ARROWS: [(egui::Key, DVec2); 4] = [
    (egui::Key::ArrowLeft, DVec2::NEG_X),
    (egui::Key::ArrowRight, DVec2::X),
    (egui::Key::ArrowUp, DVec2::Y),
    (egui::Key::ArrowDown, DVec2::NEG_Y),
];

/// Whether the arrow keys have something to move: the selection with the Selection tool,
/// or the selected corners and edges with the Vertex tool.
fn nudgeable(editor: &Editor) -> bool {
    editor.nudges_vertices() || (editor.tool == Tool::Select && !editor.selection.is_empty())
}

/// Whether the arrow keys nudge in the 2D views: the option for it is on and they have
/// something to move.
fn nudges(editor: &Editor) -> bool {
    editor.config.transform.arrow_nudge && nudgeable(editor)
}

/// Moves the selection with the arrow keys in a hovered 2D view, along the view's axes
/// (right is +X in the top view and +Y in the front view): one grid step while Snap to
/// Grid is on, or one unit with Ctrl or without snapping. Shift moves a copy instead,
/// leaving the selection where it was. With the Vertex tool the selected corners and
/// edges move instead of the whole brushes.
///
/// When the selection was wholly in view before the nudge and still fits in the view, the
/// view scrolls as needed to keep all of it in view, with a small margin.
fn nudge(ui: &egui::Ui, view_index: usize, rect: Rect, editor: &mut Editor) {
    if !nudges(editor) || ui.ctx().wants_keyboard_input() {
        return;
    }
    // A quick tap can release Shift before this frame. Use the modifiers on the
    // arrow press itself, keeping simultaneous directions together as one nudge.
    let arrows = ui.input(|input| {
        input
            .events
            .iter()
            .filter_map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.alt && ARROWS.iter().any(|(arrow, _)| arrow == key) => Some((*key, *modifiers)),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    for (direction, modifiers) in arrow_directions(&arrows) {
        let offset = editor.views[view_index].axis.lift(direction * nudge_step(editor, modifiers));
        nudge_by(editor, Some((view_index, rect)), offset, modifiers.shift);
    }
}

/// Arrow presses turned into nudges: presses that came together with the same modifiers
/// make one, with x to the right and y up, so two arrows at once move diagonally.
fn arrow_directions(presses: &[(egui::Key, Modifiers)]) -> Vec<(DVec2, Modifiers)> {
    let mut nudges = Vec::new();
    for together in presses.chunk_by(|a, b| a.1 == b.1) {
        let modifiers = together[0].1;
        let mut direction = DVec2::ZERO;
        for (key, way) in ARROWS {
            if together.contains(&(key, modifiers)) {
                direction += way;
            }
        }
        if direction != DVec2::ZERO {
            nudges.push((direction, modifiers));
        }
    }
    nudges
}

/// How far one arrow press nudges: one grid step while Snap to Grid is on, or one unit
/// with Ctrl or without snapping.
fn nudge_step(editor: &Editor, modifiers: Modifiers) -> f64 {
    if modifiers.ctrl || !editor.snap_to_grid {
        1.0
    } else {
        editor.snap_step()
    }
}

/// Nudges what the arrow keys move by `offset`: the selected corners and edges with the
/// Vertex tool, else the selection, or a copy of it with `clone`. A nudge from a 2D view
/// names that view and its rectangle, and the view scrolls along with the selection as
/// [`nudge`] describes.
fn nudge_by(editor: &mut Editor, view: Option<(usize, Rect)>, offset: DVec3, clone: bool) {
    if editor.nudges_vertices() {
        editor.nudge_vertices(offset);
        return;
    }
    let before = editor.scene.selection_bounds();
    let result = if clone {
        editor.clone_selection(offset)
    } else {
        editor.move_selection(offset)
    };
    report(result, editor);
    let Some((view_index, rect)) = view else {
        return;
    };
    let after = editor.scene.selection_bounds();
    let view = &mut editor.views[view_index];
    if !before.is_empty() && !after.is_empty() && view.shows_all(rect, &before, 0.0) {
        view.keep_in_view(rect, &after, NUDGE_MARGIN_PIXELS);
    }
}

/// Hammer's keys over a 2D view: 1 to 9 and 0 pick a preset zoom, Ctrl with the mouse
/// wheel zooms every 2D view together, and the arrow keys pan the view when they have no
/// selection to nudge.
fn view_keys(ui: &egui::Ui, view_index: usize, editor: &mut Editor) {
    if ui.ctx().wants_keyboard_input() {
        return;
    }
    let (digit, synced, pan) = ui.input(|input| {
        let plain = !input.modifiers.ctrl && !input.modifiers.alt && !input.modifiers.shift;
        let digits = [
            egui::Key::Num0,
            egui::Key::Num1,
            egui::Key::Num2,
            egui::Key::Num3,
            egui::Key::Num4,
            egui::Key::Num5,
            egui::Key::Num6,
            egui::Key::Num7,
            egui::Key::Num8,
            egui::Key::Num9,
        ];
        let digit = digits
            .iter()
            .position(|key| plain && input.key_pressed(*key))
            .map(|digit| digit as u32);
        let synced = input.modifiers.ctrl && input.raw_scroll_delta.y != 0.0;
        let mut pan = DVec2::ZERO;
        for (key, direction) in ARROWS {
            if plain && input.key_pressed(key) {
                pan += direction;
            }
        }
        (digit, synced, pan)
    });
    if let Some(digit) = digit {
        editor.preset_zoom(view_index, digit);
    }
    if synced {
        let scale = editor.views[view_index].scale;
        for view in &mut editor.views {
            view.set_scale(scale);
        }
    }
    if pan != DVec2::ZERO && !nudges(editor) {
        let view = &mut editor.views[view_index];
        view.center += pan * PAN_PIXELS / view.scale;
    }
}

/// Shows why a command failed in the status bar.
fn report(result: Result<(), String>, editor: &mut Editor) {
    if let Err(error) = result {
        editor.message = error;
    }
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// File > Save: saves the open map, asking where to when it has never been saved. The map
/// keeps its unsaved changes when that question is cancelled or the file cannot be written.
/// When another program has changed the file since, the window asks first and nothing is
/// saved yet.
fn save_map(editor: &mut Editor) {
    if editor.is_untitled() {
        save_as_dialog(editor);
    } else if !editor.ask_before_saving_over(AfterSave::Nothing) {
        let _ = editor.save(None);
    }
}

/// Compiles the open map with a preset. When that saves the map first and would replace a
/// version of its file that another program wrote, the window asks about that instead and
/// compiles after the answer. Returns the compile's id.
fn compile_or_ask(editor: &mut Editor, preset: &str) -> Result<u64, String> {
    if editor.compile_saves_first() && editor.ask_before_saving_over(AfterSave::Compile(preset.to_owned())) {
        return Err("The map's file has changed on disk; answer the question to go on".to_owned());
    }
    editor.start_compile(preset)
}

/// File > Save As. The map's own format is offered first (for a new map, the one chosen
/// in Mallet Options > Files), and the other one beside it, so saving a VMF as a `.mallet`
/// map is a pick away.
fn save_as_dialog(editor: &mut Editor) {
    let Some(document) = &editor.document else {
        return;
    };
    let format = if document.path.is_some() {
        document.format()
    } else if editor.config.files.new_maps_as_mallet {
        MapFormat::Mallet
    } else {
        MapFormat::Vmf
    };
    if let Some(path) = map_save_dialog(&document.file_name(), format, "Save As") {
        if editor.saves_over_newer(Some(&path)) {
            editor.ask_before_saving_over(AfterSave::Nothing);
        } else {
            let _ = editor.save(Some(path));
        }
    }
}

/// File > Export a Copy: writes the map elsewhere, in either format, without making the
/// copy the map's file. The other format is offered first, as that is the usual reason.
fn export_dialog(editor: &mut Editor) {
    let Some(document) = &editor.document else {
        return;
    };
    let format = match document.format() {
        MapFormat::Mallet => MapFormat::Vmf,
        MapFormat::Vmf => MapFormat::Mallet,
    };
    if let Some(path) = map_save_dialog(&document.file_name(), format, "Export a Copy") {
        let _ = editor.export_copy(&path);
    }
}

/// A save dialog offering both map formats, `first` preselected. A name typed without an
/// extension gets the preselected one.
fn map_save_dialog(file_name: &str, first: MapFormat, title: &str) -> Option<PathBuf> {
    let second = match first {
        MapFormat::Mallet => MapFormat::Vmf,
        MapFormat::Vmf => MapFormat::Mallet,
    };
    let stem = Path::new(file_name)
        .file_stem()
        .map_or_else(|| file_name.to_owned(), |stem| stem.to_string_lossy().into_owned());
    let path = rfd::FileDialog::new()
        .set_title(title)
        .add_filter(first.name(), &[first.extension()])
        .add_filter(second.name(), &[second.extension()])
        .set_file_name(format!("{stem}.{}", first.extension()))
        .save_file()?;
    if path.extension().is_some() {
        Some(path)
    } else {
        Some(path.with_extension(first.extension()))
    }
}

fn menu_item(ui: &mut egui::Ui, keymap: &KeyMap, text: &str, action: Action, chosen: &mut Option<Action>) {
    if ui
        .add(egui::Button::new(text).shortcut_text(keymap.label(action)))
        .clicked()
    {
        *chosen = Some(action);
        ui.close_menu();
    }
}

/// A menu entry that turns a setting on or off, ticked while it is on, with the
/// action's shortcut beside it.
fn menu_toggle(ui: &mut egui::Ui, keymap: &KeyMap, text: &str, on: bool, action: Action, chosen: &mut Option<Action>) {
    let tick = if on { egui_phosphor::regular::CHECK } else { "  " };
    let button = egui::Button::new(format!("{tick} {text}")).shortcut_text(keymap.label(action));
    if ui.add(button).clicked() {
        *chosen = Some(action);
        ui.close_menu();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press_arrow(editor: &mut Editor, view: usize, key: egui::Key, modifiers: Modifiers) {
        // A quick tap can release Shift before egui draws the frame containing the press.
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        let _ = egui::Context::default().run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                view_keys(ui, view, editor);
                nudge(ui, view, ui.max_rect(), editor);
            });
        });
        editor.observe_selection();
    }

    #[test]
    fn shift_arrow_nudges_a_separate_group_in_one_undo_step() {
        use crate::scene::Owner;

        let mut editor = Editor::default();
        editor.new_map();
        editor.grid = 16.0;
        let block = editor.create_block(DVec3::ZERO, DVec3::splat(64.0)).unwrap();
        let light = editor.create_entity("light", DVec3::splat(128.0), &[]).unwrap();
        editor.select([Owner::Solid(block), Owner::Entity(light)], SelectMode::Replace);
        editor.group_selection().unwrap();
        editor.observe_selection();
        let before = editor.document.as_ref().unwrap().vmf.clone();
        let originals = editor.selection.clone();
        let bounds = editor.scene.selection_bounds();

        // Right in the front view moves along Y.
        press_arrow(&mut editor, 1, egui::Key::ArrowRight, Modifiers::SHIFT);
        let copies = editor.selection.clone();
        assert_eq!(copies.len(), 2);
        assert!(copies.is_disjoint(&originals));
        assert_eq!(editor.scene.owners().len(), 4);
        assert_eq!(editor.scene.selection_bounds().min, bounds.min + 16.0 * DVec3::Y);
        assert_eq!(editor.scene.selection_bounds().max, bounds.max + 16.0 * DVec3::Y);
        let vmf = &editor.document.as_ref().unwrap().vmf;
        assert_eq!(vmf.solid_by_id(block), before.solid_by_id(block));
        assert_eq!(vmf.entity_by_id(light), before.entity_by_id(light));
        editor.select_picked([*copies.first().unwrap()], SelectMode::Replace);
        assert_eq!(editor.selection, copies);

        assert!(editor.undo().unwrap());
        assert_eq!(editor.document.as_ref().unwrap().vmf, before);
    }

    #[test]
    fn shift_arrow_uses_the_same_step_as_a_plain_nudge() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.grid = 16.0;
        editor.create_block(DVec3::ZERO, DVec3::splat(64.0)).unwrap();
        let original = editor.selection.clone();

        press_arrow(&mut editor, 0, egui::Key::ArrowLeft, Modifiers::NONE);
        assert_eq!(editor.selection, original);
        assert_eq!(editor.scene.owners().len(), 1);
        assert_eq!(editor.scene.selection_bounds().min, -16.0 * DVec3::X);

        press_arrow(&mut editor, 2, egui::Key::ArrowUp, Modifiers::CTRL | Modifiers::SHIFT);
        assert_eq!(editor.scene.owners().len(), 2);
        assert_eq!(editor.scene.selection_bounds().min, DVec3::new(-16.0, 0.0, 1.0));

        editor.snap_to_grid = false;
        press_arrow(&mut editor, 0, egui::Key::ArrowDown, Modifiers::SHIFT);
        assert_eq!(editor.scene.owners().len(), 3);
        assert_eq!(editor.scene.selection_bounds().min, DVec3::new(-16.0, -1.0, 1.0));
    }

    #[cfg(windows)]
    #[test]
    fn long_folders_keep_the_drive_and_their_last_folders() {
        let folder = Path::new(
            r"C:\Program Files (x86)\Steam\steamapps\common\GarrysMod\garrysmod\addons\maps_rp_city24_v4_resilience\maps",
        );
        let short = short_folder(folder);
        assert_eq!(short, r"C:\…\addons\maps_rp_city24_v4_resilience\maps");
        assert!(short.chars().count() <= RECENT_FOLDER_CHARS);
        assert_eq!(short_folder(Path::new(r"D:\maps")), r"D:\maps");
        // A single folder longer than the limit is still shown whole.
        let long = format!(r"C:\{}", "x".repeat(60));
        assert_eq!(short_folder(Path::new(&long)), format!(r"C:\…\{}", "x".repeat(60)));
    }

    #[test]
    fn page_keys_follow_the_last_ray_and_still_switch_cameras() {
        use crate::scene::Owner;
        let mut editor = Editor::default();
        editor.new_map();
        let mut block = |x: f64, y: f64| {
            let centre = DVec3::new(x, y, 0.0);
            Owner::Solid(editor.create_block(centre - DVec3::splat(8.0), centre + DVec3::splat(8.0)).unwrap())
        };
        let far = block(96.0, 0.0);
        let near = block(32.0, 0.0);
        let _off_ray = block(32.0, 64.0);
        let middle = block(64.0, 0.0);
        editor.select([near], SelectMode::Replace);
        run(Action::NextCamera, &mut editor);
        assert_eq!(editor.selection, [near].into());

        let ray = editor::SelectionClick::Ray(0, DVec3::ZERO, DVec3::X);
        editor.remember_click(ray, Some(near));
        for (action, expected) in [
            (Action::PreviousCamera, far),
            (Action::NextCamera, near),
            (Action::NextCamera, middle),
            (Action::NextCamera, far),
        ] {
            run(action, &mut editor);
            assert_eq!(editor.selection, [expected].into());
        }
        editor.add_camera(DVec3::Y, DVec3::X);
        run(Action::CameraTool, &mut editor);
        run(Action::NextCamera, &mut editor);
        assert_eq!(editor.camera_list().1, 0);
        run(Action::PreviousCamera, &mut editor);
        assert_eq!(editor.camera_list().1, 1);
        assert_eq!(editor.selection, [far].into());

        run(Action::SelectionTool, &mut editor);
        editor.remember_click(editor::SelectionClick::Ray(0, DVec3::ZERO, -DVec3::X), None);
        run(Action::NextCamera, &mut editor);
        assert_eq!(editor.selection, [far].into(), "a modified miss breaks the old cycle");
    }
}
