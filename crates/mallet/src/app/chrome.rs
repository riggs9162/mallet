//! The window chrome around the viewports, laid out like Hammer++ to begin with: an icon
//! toolbar under the menus, browser-style map tabs, the tool palette on the left and the
//! object panel on the right. The bars can be moved to the other side of the window or
//! hidden, as `panels` lets the user do, and the panes of the object panel, which this
//! module draws, sit in the docks of `docks`.

use std::collections::HashMap;

use eframe::egui::{self, Color32, RichText, Sense, Vec2};
use egui_phosphor::regular as icon;
use mallet_vmf::light::{LightingGroup, CATALOGUE};
use mallet_vmf::primitive::Shape;

use super::panels::{self, Panel};
use super::{run, save_map, MalletApp};
use crate::config::PanelPlace;
use crate::dock_layout::DockPane;
use crate::editor::{Editor, PickMode, Tool};
use crate::keymap::Action;
use crate::transform::{GizmoMode, GizmoSpace, HandleMode};

const TOOLBAR_ICON_SIZE: f32 = 17.0;
const PALETTE_ICON_SIZE: f32 = 21.0;
const PALETTE_WIDTH: f32 = 46.0;
/// How wide the toolbar starts when it floats over the window, in points.
const FLOATING_TOOLBAR_WIDTH: f32 = 520.0;
/// How far from the edges of the viewports a floating bar starts, in points.
const FLOATING_BAR_MARGIN: f32 = 16.0;
const TEXTURE_PREVIEW_SIZE: f32 = 72.0;
/// Width of the name column of the object panel's rows, in points.
const FIELD_NAME_WIDTH: f32 = 54.0;
const ACTIVE_TAB: Color32 = Color32::from_gray(58);
const INACTIVE_TAB: Color32 = Color32::from_gray(36);
/// The mark on the tab of a map whose file another program changed.
const NEWER_ON_DISK: Color32 = Color32::from_rgb(230, 180, 70);

/// Previews of materials for the side panel, by material name. `None` when the material
/// has no texture.
pub(super) type TexturePreviews = HashMap<String, Option<(egui::TextureHandle, [u32; 2])>>;

/// What a tool palette button does.
#[derive(Clone, Copy)]
enum PaletteKind {
    /// Switches to a tool, with the action that does it from the keyboard.
    Tool(Tool, Action),
    /// Runs a command once, like Hammer's Apply Current Texture button.
    Command(Action),
    /// A tool Mallet does not have yet, shown greyed out.
    Missing,
}

/// A tool palette entry: its icon, name and what it does.
type PaletteEntry = (&'static str, &'static str, PaletteKind);

/// Hammer's tool palette, top to bottom. Tools Mallet does not have yet are shown greyed
/// out so the layout already matches.
const PALETTE: [PaletteEntry; 12] = [
    (
        icon::CURSOR,
        "Selection tool",
        PaletteKind::Tool(Tool::Select, Action::SelectionTool),
    ),
    (
        icon::MAGNIFYING_GLASS_PLUS,
        "Magnify tool",
        PaletteKind::Tool(Tool::Magnify, Action::MagnifyTool),
    ),
    (
        icon::CAMERA,
        "Camera tool",
        PaletteKind::Tool(Tool::Camera, Action::CameraTool),
    ),
    (
        icon::LIGHTBULB,
        "Entity tool",
        PaletteKind::Tool(Tool::Entity, Action::EntityTool),
    ),
    (icon::CUBE, "Block tool", PaletteKind::Tool(Tool::Block, Action::BlockTool)),
    (
        icon::PAINT_BRUSH,
        "Texture application",
        PaletteKind::Tool(Tool::Texture, Action::TextureTool),
    ),
    (
        icon::PAINT_ROLLER,
        "Apply current texture to the selection",
        PaletteKind::Command(Action::ApplyCurrentTexture),
    ),
    (icon::STAMP, "Apply decals", PaletteKind::Tool(Tool::Decal, Action::DecalTool)),
    (icon::STACK, "Overlays", PaletteKind::Tool(Tool::Overlay, Action::OverlayTool)),
    (
        icon::SCISSORS,
        "Clipping tool",
        PaletteKind::Tool(Tool::Clip, Action::ClipTool),
    ),
    (
        icon::POLYGON,
        "Vertex tool",
        PaletteKind::Tool(Tool::Vertex, Action::VertexTool),
    ),
    (icon::PATH, "Path tool", PaletteKind::Missing),
];

impl MalletApp {
    /// The icon toolbar, under the menus unless it was moved to the bottom of the window
    /// or hidden, with the buttons of Hammer's Map Operations and Map View toolbars that
    /// Mallet has. It wraps onto a second row when the window is too narrow for one.
    pub(super) fn toolbar(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let place = editor.config.interface.panels.toolbar();
        let floating = Panel::Toolbar.floats(&editor.config.interface.panels);
        if place == PanelPlace::Hidden && !floating {
            return;
        }
        let area = editor.viewport_area();
        let mut chosen = None;
        let contents = |ui: &mut egui::Ui| {
            panels::background_menu(ui, Panel::Toolbar, editor);
            ui.add_space(2.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                panels::grip(ui, Panel::Toolbar, area, editor);
                let groups: [&[(&str, &str, Action)]; 7] = [
                    &[
                        (icon::FILE_PLUS, "New map", Action::NewFile),
                        (icon::FOLDER_OPEN, "Open map", Action::OpenFile),
                        (icon::FLOPPY_DISK, "Save map", Action::SaveFile),
                    ],
                    &[
                        (icon::ARROW_U_UP_LEFT, "Undo", Action::Undo),
                        (icon::ARROW_U_UP_RIGHT, "Redo", Action::Redo),
                    ],
                    &[
                        (icon::SCISSORS, "Cut", Action::Cut),
                        (icon::COPY, "Copy", Action::Copy),
                        (icon::CLIPBOARD, "Paste", Action::Paste),
                    ],
                    &[
                        (
                            icon::SUBTRACT_SQUARE,
                            "Carve: cut the selected brushes' shape out of the brushes they overlap, or holes that fit the selected props",
                            Action::Carve,
                        ),
                        (icon::SELECTION, "Group the selected objects", Action::Group),
                        (icon::SELECTION_SLASH, "Ungroup", Action::Ungroup),
                    ],
                    &[
                        (icon::EYE_SLASH, "QuickHide the selected objects", Action::HideSelection),
                        (
                            icon::SELECTION_INVERSE,
                            "QuickHide every object that is not selected",
                            Action::HideUnselected,
                        ),
                        (icon::EYE, "Unhide every QuickHidden object", Action::ShowAllHidden),
                    ],
                    &[
                        (
                            icon::LINK,
                            "Tie the selected brushes to an entity (toEntity)",
                            Action::TieToEntity,
                        ),
                        (
                            icon::LINK_BREAK,
                            "Move the selected brush entities' brushes to the world (toWorld)",
                            Action::MoveToWorld,
                        ),
                        (
                            icon::CUBE_TRANSPARENT,
                            "Make Hollow: turn the selected brushes into walls",
                            Action::MakeHollow,
                        ),
                        (
                            icon::UNITE,
                            "Merge Brushes: join the selected brushes into one",
                            Action::MergeBrushes,
                        ),
                    ],
                    &[
                        (
                            icon::CROSSHAIR,
                            "Center the 2D views on the selection, or on the map with nothing selected",
                            Action::CenterViews2D,
                        ),
                        (
                            icon::CUBE_FOCUS,
                            "Center the 3D view on the selection, or on the map with nothing selected",
                            Action::CenterView3D,
                        ),
                        (
                            icon::CORNERS_OUT,
                            "Maximize the active viewport, or bring the other views back",
                            Action::MaximizeView,
                        ),
                    ],
                ];
                for (index, group) in groups.iter().enumerate() {
                    for (glyph, name, action) in *group {
                        let on = *action == Action::MaximizeView && editor.maximized.is_some();
                        if self
                            .icon_button(ui, glyph, name, Some(*action), on, TOOLBAR_ICON_SIZE)
                            .clicked()
                        {
                            chosen = Some(*action);
                        }
                    }
                    if index == 3 {
                        let hint = format!(
                            "Toggle group ignore: cycle the selection mode (now {})",
                            editor.pick_mode.label()
                        );
                        if self
                            .icon_button(
                                ui,
                                icon::SELECTION_FOREGROUND,
                                &hint,
                                Some(Action::IgnoreGroups),
                                editor.pick_mode != PickMode::Groups,
                                TOOLBAR_ICON_SIZE,
                            )
                            .clicked()
                        {
                            chosen = Some(Action::IgnoreGroups);
                        }
                    }
                    ui.separator();
                }
                if self
                    .icon_button(
                        ui,
                        icon::MINUS,
                        "Smaller grid",
                        Some(Action::GridSmaller),
                        false,
                        TOOLBAR_ICON_SIZE,
                    )
                    .clicked()
                {
                    chosen = Some(Action::GridSmaller);
                }
                ui.add_sized(
                    [46.0, 26.0],
                    egui::Label::new(format!("{} {}", icon::GRID_FOUR, editor.grid)),
                )
                .on_hover_text("Grid size");
                if self
                    .icon_button(
                        ui,
                        icon::PLUS,
                        "Larger grid",
                        Some(Action::GridLarger),
                        false,
                        TOOLBAR_ICON_SIZE,
                    )
                    .clicked()
                {
                    chosen = Some(Action::GridLarger);
                }
                let grid_toggles = [
                    (
                        icon::MAGNET,
                        "Snap to grid: drags and new points snap to the grid; hold Alt to move freely",
                        Action::ToggleSnapToGrid,
                        editor.snap_to_grid,
                    ),
                    (
                        icon::GRID_NINE,
                        "Show the grid in the 2D views",
                        Action::ToggleShowGrid,
                        editor.show_grid,
                    ),
                    (
                        icon::PERSPECTIVE,
                        "Show the grid on brush faces in the 3D views (P)",
                        Action::ToggleShowGrid3D,
                        editor.show_grid_3d,
                    ),
                    (
                        icon::GRAPH,
                        "Show prop models as a cyan wireframe in the 2D views",
                        Action::ToggleModelWireframes,
                        editor.config.view.model_wireframes,
                    ),
                    (
                        icon::BINOCULARS,
                        "Show only what the 3D camera sees in the 2D views",
                        Action::ToggleSeenOnly2D,
                        editor.config.view.only_seen_2d,
                    ),
                    (
                        icon::WAVES,
                        "Displacements: show displacements in the 2D views; hide them to see the brushwork of large terrain maps",
                        Action::ToggleDisplacements2D,
                        editor.config.view.displacements_2d,
                    ),
                ];
                let cordon_toggles = [
                    (
                        icon::BOUNDING_BOX,
                        "Cordon: compile only what reaches inside the cordons that are switched on",
                        Action::ToggleCordon,
                        editor.cordons().enabled,
                    ),
                    (
                        icon::CROP,
                        "Cordon tool: draw, move and resize the picked cordon in the 2D views, click another to pick it",
                        Action::CordonTool,
                        editor.tool == Tool::Cordon,
                    ),
                ];
                for (glyph, name, action, on) in grid_toggles.into_iter().chain(cordon_toggles) {
                    if self
                        .icon_button(ui, glyph, name, Some(action), on, TOOLBAR_ICON_SIZE)
                        .clicked()
                    {
                        chosen = Some(action);
                    }
                }
                ui.separator();
                let edit = &editor.config.transform;
                let toggles = [
                    (
                        if edit.texture_lock { icon::LOCK_SIMPLE } else { icon::LOCK_SIMPLE_OPEN },
                        "Texture lock: textures move and turn with brushes",
                        Action::ToggleTextureLock,
                        edit.texture_lock,
                    ),
                    (
                        icon::ARROWS_OUT,
                        "Texture scale lock: textures also stretch when brushes are scaled",
                        Action::ToggleTextureScaleLock,
                        edit.texture_scale_lock,
                    ),
                    (
                        icon::ANGLE,
                        "Rotation snap: rotations turn in steps; hold Shift to do the opposite",
                        Action::ToggleRotationSnap,
                        edit.snap_rotation,
                    ),
                    (
                        icon::ARROWS_OUT_CARDINAL,
                        "3D transform gizmo on the selection (X); click its centre or press Q to switch between move, rotate and scale, and drag its centre to set the selection down on a surface or to move the pivot",
                        Action::ToggleGizmo,
                        edit.gizmo,
                    ),
                    (
                        icon::TOOLBOX,
                        "Tool textures: show clip, trigger, hint, skip and the other tool faces the compilers remove in the 3D views",
                        Action::ToggleToolTextures,
                        editor.config.view.tool_textures,
                    ),
                    (
                        icon::PROHIBIT,
                        "Nodraw: show nodraw faces in the 3D views",
                        Action::ToggleNodraw,
                        editor.config.view.nodraw,
                    ),
                    (
                        icon::CLOUD_SUN,
                        "Sky textures: show sky faces in the 3D views; hide them to see the 2D skybox behind",
                        Action::ToggleSkyTextures,
                        editor.config.view.sky_textures,
                    ),
                    (
                        icon::MOUNTAINS,
                        "3D skybox: show the 3D skybox around the sky_camera behind the map's sky faces in the 3D views, scaled up as the game shows it and whatever the draw distance is",
                        Action::Toggle3DSkybox,
                        editor.config.view.skybox_3d,
                    ),
                    (
                        icon::STICKER,
                        "Editor helpers: show point entity boxes, editor sprites and editor models in the 3D views",
                        Action::ToggleHelpers,
                        editor.config.view.helpers,
                    ),
                    (
                        icon::DOTS_NINE,
                        "Displacement Edge Collapse: mark in pink the displacement vertices the compiler leaves out next to neighbours of a lower power",
                        Action::ToggleDisplacementEdgeCollapse,
                        editor.config.view.collapsed_vertices,
                    ),
                    (
                        icon::FOOTPRINTS,
                        "Walkable Displacement Triangles: tint displacement triangles red where they are too steep to walk on and yellow where they are too steep to build on, as Hammer tags them",
                        Action::ToggleWalkableTriangles,
                        editor.config.view.walkable_triangles,
                    ),
                ];
                for (glyph, name, action, on) in toggles {
                    if self
                        .icon_button(ui, glyph, name, Some(action), on, TOOLBAR_ICON_SIZE)
                        .clicked()
                    {
                        chosen = Some(action);
                    }
                }
                ui.separator();
                let checks: [(&str, &str, Action); 4] = [
                    (icon::WARNING, "Check for Problems", Action::CheckForProblems),
                    (icon::LIST_MAGNIFYING_GLASS, "Entity Report", Action::EntityReport),
                    (icon::FLOW_ARROW, "Map Logic: every output in the map and what it reaches", Action::MapLogic),
                    (icon::GLOBE, "Map Properties: the map's worldspawn", Action::MapProperties),
                ];
                for (glyph, name, action) in checks {
                    if self
                        .icon_button(ui, glyph, name, Some(action), false, TOOLBAR_ICON_SIZE)
                        .clicked()
                    {
                        chosen = Some(action);
                    }
                }
                ui.separator();
                if self
                    .icon_button(
                        ui,
                        icon::GAUGE,
                        "Net graph",
                        None,
                        editor.config.view.net_graph,
                        TOOLBAR_ICON_SIZE,
                    )
                    .clicked()
                {
                    editor.config.view.net_graph = !editor.config.view.net_graph;
                    editor.save_config();
                }
                let sound_on = editor.config.sound.preview;
                if self
                    .icon_button(
                        ui,
                        if sound_on { icon::SPEAKER_HIGH } else { icon::SPEAKER_NONE },
                        "Sound preview: hear the soundscape and the looping ambient sounds at the 3D camera",
                        None,
                        sound_on,
                        TOOLBAR_ICON_SIZE,
                    )
                    .clicked()
                {
                    editor.config.sound.preview = !sound_on;
                    editor.save_config();
                }
                ui.separator();
                let running = editor.compile_running();
                let compile = self
                    .icon_button(
                        ui,
                        icon::HAMMER,
                        "Run Map",
                        Some(Action::Compile),
                        editor.compile_open,
                        TOOLBAR_ICON_SIZE,
                    )
                    .on_hover_text(
                        "Compile the map with presets of VBSP, VVIS, VRAD, SourceCubemap and your own steps",
                    );
                if compile.clicked() {
                    chosen = Some(Action::Compile);
                }
                if running {
                    let (progress, map) = editor
                        .compiles
                        .current()
                        .map(|job| job.lock())
                        .map(|job| (job.progress(), job.title()))
                        .unwrap_or_default();
                    ui.add(egui::ProgressBar::new(progress).desired_width(60.0).desired_height(10.0))
                        .on_hover_text(match editor.compiles.waiting().len() {
                            0 => format!("Compiling {map}"),
                            waiting => format!("Compiling {map}, {waiting} waiting"),
                        });
                }
                let preset = editor.config.compile.last_preset.clone();
                let (glyph, hint) = if running {
                    (icon::QUEUE, format!("Queue this map to compile with \"{preset}\""))
                } else {
                    (icon::PLAY, format!("Compile again with \"{preset}\""))
                };
                if self
                    .icon_button(ui, glyph, &hint, Some(Action::CompileAgain), false, TOOLBAR_ICON_SIZE)
                    .clicked()
                {
                    chosen = Some(Action::CompileAgain);
                }
                if self
                    .icon_button(
                        ui,
                        icon::GEAR,
                        "Mallet Options",
                        None,
                        editor.options_open,
                        TOOLBAR_ICON_SIZE,
                    )
                    .clicked()
                {
                    editor.options_open = !editor.options_open;
                }
            });
            ui.add_space(2.0);
        };
        let docked = match bar_panel("toolbar", place).filter(|_| !floating) {
            Some(bar) => Some(bar.show(ctx, contents).response.rect),
            None => {
                floating_bar(ctx, Panel::Toolbar)
                    .resizable([true, false])
                    .default_width(FLOATING_TOOLBAR_WIDTH)
                    .show(ctx, contents);
                None
            }
        };
        if let Some(rect) = docked {
            self.note_bar(place, rect);
        }
        if let Some(action) = chosen {
            self.dispatch(action, editor);
        }
    }

    /// Browser-style tabs, one per open map, under the toolbar unless they were moved to
    /// the bottom of the window or hidden.
    pub(super) fn tab_strip(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let place = editor.config.interface.panels.tabs();
        let Some(bar) = bar_panel("tabs", place) else {
            return;
        };
        let area = editor.viewport_area();
        let mut switch = None;
        let mut close = None;
        let mut open_new = false;
        let shown = bar.show(ctx, |ui| {
            panels::background_menu(ui, Panel::Tabs, editor);
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                panels::grip(ui, Panel::Tabs, area, editor);
                let last = ui.id().with("last_map_tab");
                let reveal = ui.data_mut(|data| {
                    let changed = data.get_temp::<u64>(last) != Some(editor.active_tab_id());
                    data.insert_temp(last, editor.active_tab_id());
                    changed
                });
                egui::ScrollArea::horizontal().id_salt("map_tabs").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (index, tab) in editor.tabs().iter().enumerate() {
                            let active = index == editor.active_tab();
                            let child = editor.tab_document(tab.id).and_then(|doc| doc.shared_child.as_ref());
                            let shared = self.multiplayer.badge(tab.id, child.map(|link| link.parent));
                            let mut title = shared.map_or_else(|| tab.title.clone(), |(name, paused)| {
                                let status = if paused { "Paused" } else { "Shared" };
                                if let Some(link) = child {
                                    let pending = editor.tab_document(tab.id).is_some_and(|doc| doc.history.changes() != link.synced);
                                    let state = if pending && !paused { "Syncing" } else { status };
                                    format!("{} {state} · {name} / {}", icon::USERS, link.name)
                                } else {
                                    format!("{} {status} · {name}", icon::USERS)
                                }
                            });
                            if tab.dirty {
                                title.push_str(" •");
                            }
                            let text_color = if active {
                                Color32::WHITE
                            } else {
                                Color32::from_gray(170)
                            };
                            let (fill, text_color) = match shared {
                                Some((_, true)) => (
                                    if active { Color32::from_rgb(112, 62, 26) } else { Color32::from_rgb(67, 43, 26) },
                                    Color32::from_rgb(255, 206, 126),
                                ),
                                Some(_) => (
                                    if active { Color32::from_rgb(15, 97, 113) } else { Color32::from_rgb(22, 53, 62) },
                                    if active { Color32::WHITE } else { Color32::from_rgb(136, 227, 236) },
                                ),
                                None => (if active { ACTIVE_TAB } else { INACTIVE_TAB }, text_color),
                            };
                            let frame = egui::Frame::default()
                                .fill(fill)
                                .corner_radius(4)
                                .inner_margin(egui::Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let label = ui
                                            .add(egui::Label::new(RichText::new(title).color(text_color)).sense(Sense::click()))
                                            .on_hover_ui(|ui| {
                                                if let Some((name, paused)) = shared {
                                                    ui.strong(format!("Multiplayer · {name}"));
                                                    ui.label(if paused { "Sync paused. Open Multiplayer to rejoin." } else { "Syncing with the server" });
                                                }
                                                ui.label(&tab.path);
                                            });
                                        if tab.newer_on_disk {
                                            ui.label(RichText::new(icon::WARNING).size(12.0).color(NEWER_ON_DISK))
                                                .on_hover_text("Another program changed this map's file while it has unsaved changes here");
                                        }
                                        if label.clicked() {
                                            switch = Some(index);
                                        }
                                        if label.middle_clicked() {
                                            close = Some(index);
                                        }
                                        let close_button = egui::Button::new(RichText::new(icon::X).size(12.0)).frame(false);
                                        if ui.add(close_button).on_hover_text("Close tab (Ctrl+F4)").clicked() {
                                            close = Some(index);
                                        }
                                    });
                                });
                            if active && reveal {
                                frame.response.scroll_to_me(None);
                            }
                        }
                        let new_button = egui::Button::new(RichText::new(icon::PLUS).size(14.0)).frame(false);
                        if ui.add(new_button).on_hover_text("New map (Ctrl+N)").clicked() {
                            open_new = true;
                        }
                    });
                });
            });
            ui.add_space(3.0);
        });
        self.note_bar(place, shown.response.rect);
        if let Some(index) = switch {
            let _ = editor.switch_tab(index);
        }
        if let Some(index) = close {
            self.request_close(index, editor);
        }
        if open_new {
            editor.new_tab();
        }
    }

    /// Notes where a bar along the bottom of the window begins, for the key hints that
    /// sit just above the bottom bars.
    fn note_bar(&mut self, place: PanelPlace, rect: egui::Rect) {
        if place == PanelPlace::Bottom {
            self.bottom_bars_top = self.bottom_bars_top.min(rect.top());
        }
    }

    /// The vertical tool palette, on the left unless it was moved to the right of the
    /// window or hidden.
    pub(super) fn tool_palette(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let place = editor.config.interface.panels.tool_palette();
        let floating = Panel::ToolPalette.floats(&editor.config.interface.panels);
        if place == PanelPlace::Hidden && !floating {
            return;
        }
        let area = editor.viewport_area();
        let mut chosen = None;
        let contents = |ui: &mut egui::Ui| {
                panels::background_menu(ui, Panel::ToolPalette, editor);
                ui.add_space(2.0);
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    panels::grip(ui, Panel::ToolPalette, area, editor);
                    for (glyph, name, kind) in PALETTE {
                        match kind {
                            PaletteKind::Tool(tool, action) => {
                                let selected = editor.tool == tool;
                                if self
                                    .icon_button(ui, glyph, name, Some(action), selected, PALETTE_ICON_SIZE)
                                    .clicked()
                                {
                                    chosen = Some(action);
                                }
                            }
                            PaletteKind::Command(action) => {
                                if self
                                    .icon_button(ui, glyph, name, Some(action), false, PALETTE_ICON_SIZE)
                                    .clicked()
                                {
                                    chosen = Some(action);
                                }
                            }
                            PaletteKind::Missing => {
                                let button = egui::Button::new(RichText::new(glyph).size(PALETTE_ICON_SIZE))
                                    .min_size(Vec2::splat(34.0));
                                ui.add_enabled(false, button)
                                    .on_disabled_hover_text(format!("{name} (coming soon)"));
                            }
                        }
                    }
                });
        };
        match side_panel_at("tool_palette", place).filter(|_| !floating) {
            Some(side) => {
                side.resizable(false).exact_width(PALETTE_WIDTH).show(ctx, contents);
            }
            None => {
                floating_bar(ctx, Panel::ToolPalette)
                    .resizable(false)
                    .min_width(PALETTE_WIDTH)
                    .max_width(PALETTE_WIDTH)
                    .show(ctx, contents);
            }
        }
        if let Some(action) = chosen {
            self.dispatch(action, editor);
        }
    }

    /// The current texture: its name, a preview and the texture browser.
    pub(super) fn texture_section(&mut self, ui: &mut egui::Ui, editor: &mut Editor) {
        ui.add(egui::TextEdit::singleline(&mut editor.material).desired_width(f32::INFINITY))
            .on_hover_text("Material for new blocks and Apply Current Texture");
        ui.horizontal(|ui| {
            let preview = texture_preview(ui.ctx(), &mut self.texture_previews, editor);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(TEXTURE_PREVIEW_SIZE), Sense::hover());
            match &preview {
                Some((texture, _)) => {
                    let full = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                    ui.painter().image(texture.id(), rect, full, Color32::WHITE);
                }
                None => {
                    ui.painter().rect_filled(rect, 2.0, Color32::from_gray(45));
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "no preview",
                        egui::FontId::proportional(11.0),
                        Color32::GRAY,
                    );
                }
            }
            ui.vertical(|ui| {
                if let Some((_, [width, height])) = &preview {
                    ui.label(RichText::new(format!("{width} x {height}")).color(Color32::GRAY));
                }
                if ui
                    .button(format!("{} Browse...", icon::MAGNIFYING_GLASS))
                    .on_hover_text("Texture browser")
                    .clicked()
                {
                    editor.texture_browser_open = true;
                    self.texture_browser.pick = super::texture_browser::Pick::Current;
                }
            });
        });
    }

    /// What the Block and Entity tools make, and the brush entity buttons.
    pub(super) fn new_objects_section(&mut self, ui: &mut egui::Ui, editor: &mut Editor) {
        super::new_objects::primitive_row(ui, editor);
        field_row(ui, "Entity", "The class the Entity tool places", |ui| {
            super::new_objects::entity_class_menu(ui, editor);
            lighting_menu(ui, editor);
        });
        super::new_objects::entity_class_field(ui, editor);
        if editor.class_takes_model(&editor.entity_class) {
            let mut browse = false;
            ui.horizontal(|ui| {
                browse = ui
                    .button(icon::CUBE_FOCUS)
                    .on_hover_text("Model browser: pick the model for new props")
                    .clicked();
                ui.add(
                    egui::TextEdit::singleline(&mut editor.prop_model)
                        .desired_width(f32::INFINITY)
                        .hint_text("model (the class's default)"),
                )
                .on_hover_text("Model the entity tool gives new entities of this class");
            });
            if browse {
                self.open_model_browser(editor, super::model_browser::Pick::NewEntity);
            }
        }
        if crate::editor::class_plays_soundscape(&editor.entity_class) {
            let mut browse = false;
            ui.horizontal(|ui| {
                browse = ui
                    .button(icon::WAVEFORM)
                    .on_hover_text("Soundscape browser: pick the soundscape for new entities")
                    .clicked();
                ui.add(
                    egui::TextEdit::singleline(&mut editor.new_soundscape)
                        .desired_width(f32::INFINITY)
                        .hint_text("soundscape (the class's default)"),
                )
                .on_hover_text("Soundscape the entity tool gives new entities of this class");
            });
            if browse {
                self.open_soundscape_browser(editor, super::model_browser::Pick::NewEntity);
            }
        }
        if editor
            .entity_class
            .trim()
            .eq_ignore_ascii_case(crate::editor::AMBIENT_CLASS)
        {
            let mut browse = false;
            ui.horizontal(|ui| {
                browse = ui
                    .button(icon::SPEAKER_HIGH)
                    .on_hover_text("Sound browser: pick the sound for new entities")
                    .clicked();
                ui.add(
                    egui::TextEdit::singleline(&mut editor.new_sound)
                        .desired_width(f32::INFINITY)
                        .hint_text("sound (none)"),
                )
                .on_hover_text("Sound the entity tool gives new entities of this class");
            });
            if browse {
                self.open_sound_browser(editor, super::model_browser::Pick::NewEntity);
            }
        }
        if editor
            .entity_class
            .trim()
            .eq_ignore_ascii_case(mallet_vmf::particles::PARTICLE_CLASS)
        {
            let mut browse = false;
            ui.horizontal(|ui| {
                browse = ui
                    .button(icon::SPARKLE)
                    .on_hover_text("Particle browser: pick the effect for new entities")
                    .clicked();
                ui.add(
                    egui::TextEdit::singleline(&mut editor.new_particle)
                        .desired_width(f32::INFINITY)
                        .hint_text("effect (none)"),
                )
                .on_hover_text("Effect the entity tool gives new entities of this class, which start active");
            });
            if browse {
                self.open_particle_browser(editor, super::model_browser::Pick::NewEntity);
            }
        }
        if editor
            .entity_class
            .trim()
            .eq_ignore_ascii_case(mallet_vmf::instance::INSTANCE_CLASS)
        {
            let mut browse = false;
            ui.horizontal(|ui| {
                browse = ui
                    .button(icon::PUZZLE_PIECE)
                    .on_hover_text("Instance browser: pick the map new instances place")
                    .clicked();
                ui.add(
                    egui::TextEdit::singleline(&mut editor.new_instance)
                        .desired_width(f32::INFINITY)
                        .hint_text("file (the map to place)"),
                )
                .on_hover_text("Map the entity tool gives new func_instance entities as their file");
            });
            if browse {
                self.open_instance_browser(editor, super::model_browser::Pick::NewEntity);
            }
        }
        ui.add(
            egui::Label::new(
                RichText::new("Click a surface in 3D, or place in 2D and press Enter")
                    .small()
                    .color(Color32::GRAY),
            )
            .wrap(),
        );
        if let Some(action) = super::entity_tools::brush_entity_buttons(ui, editor, &self.keymap) {
            self.dispatch(action, editor);
        }
    }

    /// Asks before closing a tab with unsaved changes; closes it straight away otherwise.
    pub(super) fn request_close(&mut self, index: usize, editor: &mut Editor) {
        match editor.tabs().get(index) {
            Some(tab) if tab.dirty => self.closing = Some(index),
            Some(_) => {
                let _ = editor.close_tab(index);
            }
            None => {}
        }
    }

    /// The "unsaved changes" question shown while a dirty tab is being closed. For a map
    /// whose file is newer it says so, and its Save replaces that file.
    pub(super) fn close_dialog(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let Some(index) = self.closing else { return };
        let Some(tab) = editor.tabs().into_iter().nth(index) else {
            self.closing = None;
            return;
        };
        let mut answer = None;
        super::dialogs::show(
            ctx,
            DockPane::CloseUnsaved,
            "Unsaved changes",
            None,
            |window| window.collapsible(false).resizable(false),
            |ui| {
                ui.label(format!("Save changes to {} before closing it?", tab.title));
                if tab.newer_on_disk {
                    super::disk_dialogs::newer_warning(ui);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    for choice in ["Save", "Don't save", "Cancel"] {
                        if ui.button(choice).clicked() {
                            answer = Some(choice);
                        }
                    }
                });
            },
        );
        match answer {
            Some("Save") => {
                self.closing = None;
                if editor.switch_tab(index).is_err() {
                    return;
                }
                if tab.newer_on_disk {
                    let _ = editor.save_over(None);
                } else {
                    save_map(editor);
                }
                if !editor.tabs()[editor.active_tab()].dirty {
                    let _ = editor.close_tab(editor.active_tab());
                }
            }
            Some("Don't save") => {
                self.closing = None;
                let _ = editor.close_tab(index);
            }
            Some(_) => self.closing = None,
            None => {}
        }
    }

    /// Runs an action, handling the ones that need the window's own state.
    pub(super) fn dispatch(&mut self, action: Action, editor: &mut Editor) {
        match action {
            Action::CloseTab => self.request_close(editor.active_tab(), editor),
            Action::NextTab | Action::PreviousTab => {
                let count = editor.tabs().len();
                let step = if action == Action::NextTab { 1 } else { count - 1 };
                let _ = editor.switch_tab((editor.active_tab() + step) % count);
            }
            Action::Compile => self.run_map(editor),
            Action::TieToEntity => self.tie_to_entity(editor),
            Action::MakeHollow => self.open_hollow_dialog(editor),
            Action::MergeBrushes => self.merge_brushes(editor),
            Action::Propper => self.toggle_propper(),
            Action::GoToBrush => self.open_go_to_brush(),
            Action::SoundBrowser => editor.sound_browser_open = !editor.sound_browser_open,
            Action::ParticleBrowser => editor.particle_browser_open = !editor.particle_browser_open,
            Action::GoToCoordinates => self.open_go_to_point(editor),
            Action::MoveToVisGroup => self.open_move_to_visgroup(editor, None),
            Action::EditVisGroups => self.open_edit_visgroups(),
            Action::MapInformation => self.open_map_information(),
            Action::CheckForProblems => self.check_for_problems(editor),
            Action::EntityReport => self.open_entity_report(),
            Action::MapLogic => self.open_logic_window(),
            Action::ShowCordons => self.open_cordon_window(),
            Action::FindEntities => self.open_find_entities(),
            Action::CreateBlock if editor.tool == Tool::Block && editor.block_shape == Shape::Arch => {
                self.open_arch_dialog(editor)
            }
            Action::CheckForLeaks => {
                if editor.is_untitled() {
                    editor.message = "Save the map first, then check it for leaks".to_owned();
                } else {
                    if let Err(error) = editor.start_leak_check() {
                        editor.message = format!("Could not check for leaks: {error}");
                    }
                }
            }
            Action::CompileAgain => {
                let preset = editor.config.compile.last_preset.clone();
                if editor.is_untitled() {
                    self.open_compile_window(editor);
                    editor.message = "Save the map first, then compile it".to_owned();
                } else {
                    match super::compile_or_ask(editor, &preset) {
                        Ok(id) => self.compile.follow(id, editor),
                        Err(error) => {
                            self.open_compile_window(editor);
                            editor.message = error;
                        }
                    }
                }
            }
            _ => run(action, editor),
        }
    }

    /// Reacts to a compile that just ended: flashes the taskbar and shows the problems
    /// when there are errors.
    pub(super) fn finish_compile(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        let Some(finished) = editor.poll_compile() else { return };
        if editor.config.compile.notify {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
        if matches!(finished.outcome, crate::compile::Outcome::Failed(_)) && !finished.leak_shown {
            editor.compile_open = true;
            self.compile.show_problems_of(finished.id, editor);
        }
    }

    /// A square icon button with a tooltip naming the action and its shortcut.
    fn icon_button(
        &self,
        ui: &mut egui::Ui,
        glyph: &str,
        name: &str,
        action: Option<Action>,
        selected: bool,
        size: f32,
    ) -> egui::Response {
        let shortcut = action.map(|action| self.keymap.label(action)).unwrap_or_default();
        let hint = if shortcut.is_empty() {
            name.to_owned()
        } else {
            format!("{name} ({shortcut})")
        };
        let button = egui::Button::new(RichText::new(glyph).size(size))
            .selected(selected)
            .min_size(Vec2::splat(size + 12.0));
        ui.add(button).on_hover_text(hint)
    }
}

/// The window a bar floats in: without a title bar, as the bar's own grip moves it. It
/// starts near the top of the room the bars drawn so far have left, the toolbar in the
/// middle and the tool palette on the left, clear of the middle where a floating part of
/// the object panel starts. A bar that was just let go of to float is put where its grip
/// was let go.
fn floating_bar(ctx: &egui::Context, panel: Panel) -> egui::Window<'static> {
    let area = ctx.available_rect();
    let left = match panel {
        Panel::ToolPalette => area.left() + FLOATING_BAR_MARGIN,
        _ => area.center().x - FLOATING_TOOLBAR_WIDTH * 0.5,
    };
    let window = egui::Window::new(panel.label())
        .id(egui::Id::new(("floating_bar", panel)))
        .title_bar(false)
        .collapsible(false)
        .default_pos(egui::pos2(left, area.top() + FLOATING_BAR_MARGIN));
    match panels::take_float_at(ctx, panel) {
        Some(at) => window.current_pos(at),
        None => window,
    }
}

/// The egui panel of a bar that runs across the window, or `None` while it is hidden.
fn bar_panel(id: &'static str, place: PanelPlace) -> Option<egui::TopBottomPanel> {
    match place {
        PanelPlace::Hidden => None,
        PanelPlace::Bottom => Some(egui::TopBottomPanel::bottom(id)),
        _ => Some(egui::TopBottomPanel::top(id)),
    }
}

/// The egui panel of a panel that runs down the window, or `None` while it is hidden.
fn side_panel_at(id: &'static str, place: PanelPlace) -> Option<egui::SidePanel> {
    match place {
        PanelPlace::Hidden => None,
        PanelPlace::Left => Some(egui::SidePanel::left(id)),
        _ => Some(egui::SidePanel::right(id)),
    }
}

/// A row of the object panel: a name in a column of its own on the left, shortened with an
/// ellipsis when it does not fit, and the row's controls after it, wrapping as a group
/// under one another when the panel is narrow.
pub(super) fn field_row<R>(
    ui: &mut egui::Ui,
    name: &str,
    hint: &str,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.horizontal(|ui| {
        let size = Vec2::new(FIELD_NAME_WIDTH, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(size);
            ui.add(egui::Label::new(RichText::new(name).color(Color32::GRAY)).truncate())
                .on_hover_text(hint);
        });
        ui.horizontal_wrapped(add_contents).inner
    })
    .inner
}

/// A label that shortens itself with an ellipsis when the panel is too narrow for it,
/// showing the whole text when hovered.
fn fitted_label(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(egui::Label::new(text).truncate())
}

/// A row of label and value pairs that line up in two columns.
fn info_grid(ui: &mut egui::Ui, id: &str, rows: &[(&str, String)]) {
    egui::Grid::new(id).num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
        for (name, value) in rows {
            ui.label(RichText::new(*name).color(Color32::GRAY));
            fitted_label(ui, value.as_str());
            ui.end_row();
        }
    });
}

/// The selection section: what clicks select, and the size and centre of what is selected.
pub(super) fn selection_section(ui: &mut egui::Ui, editor: &mut Editor) {
    field_row(ui, "Select", "What a click selects (Ctrl+W switches)", |ui| {
        for mode in PickMode::ALL {
            let button = egui::Button::new(mode.label()).selected(editor.pick_mode == mode);
            if ui.add(button).on_hover_text(mode.hint()).clicked() {
                editor.set_pick_mode(mode);
            }
        }
    });
    let bounds = editor.scene.selection_bounds();
    if bounds.is_empty() {
        ui.label(RichText::new("Nothing selected").color(Color32::GRAY));
        return;
    }
    let (size, centre) = (bounds.size(), bounds.center());
    info_grid(
        ui,
        "side_selection_info",
        &[
            ("Selected", editor.selection.len().to_string()),
            (
                "Size",
                format!("{} x {} x {}", short(size.x), short(size.y), short(size.z)),
            ),
            (
                "Centre",
                format!("{} {} {}", short(centre.x), short(centre.y), short(centre.z)),
            ),
        ],
    );
}

/// The preview texture of the current material, loaded once per material name.
pub(super) fn texture_preview(
    ctx: &egui::Context,
    previews: &mut TexturePreviews,
    editor: &mut Editor,
) -> Option<(egui::TextureHandle, [u32; 2])> {
    let name = editor.material.clone();
    material_preview(ctx, previews, editor, &name)
}

/// The preview of any material, loaded once per name. `None` when it has no texture.
pub(super) fn material_preview(
    ctx: &egui::Context,
    previews: &mut TexturePreviews,
    editor: &mut Editor,
    name: &str,
) -> Option<(egui::TextureHandle, [u32; 2])> {
    let name = name.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    if let Some(cached) = previews.get(&name) {
        return cached.clone();
    }
    let image = editor.materials.as_mut()?.texture(&name);
    let preview = image.map(|image| {
        let pixels = egui::ColorImage::from_rgba_unmultiplied(
            [image.pixel_width as usize, image.pixel_height as usize],
            &image.rgba,
        );
        let handle = ctx.load_texture(format!("material:{name}"), pixels, egui::TextureOptions::LINEAR);
        (handle, [image.width, image.height])
    });
    previews.insert(name, preview.clone());
    preview
}

/// The entity tool's Lighting menu: every lighting class of the catalogue, grouped as
/// baked lights, dynamic lights, glows and sky, atmosphere and helpers, each with what it
/// does in the game and in the lighting preview.
fn lighting_menu(ui: &mut egui::Ui, editor: &mut Editor) {
    ui.menu_button(format!("{} Lighting", icon::LIGHTBULB), |ui| {
        ui.set_min_width(190.0);
        for (index, group) in LightingGroup::ALL.into_iter().enumerate() {
            if index > 0 {
                ui.separator();
            }
            ui.label(RichText::new(group.label()).small().color(Color32::GRAY));
            for class in CATALOGUE.iter().filter(|class| class.group == group) {
                let chosen = editor.entity_class.eq_ignore_ascii_case(class.classname);
                let hint = format!("{}\n\nLighting preview: {}", class.description, class.preview);
                if ui
                    .selectable_label(chosen, class.classname)
                    .on_hover_text(hint)
                    .clicked()
                {
                    editor.entity_class = class.classname.to_owned();
                    ui.close_menu();
                }
            }
        }
    })
    .response
    .on_hover_text("Every Source lighting entity: lights, glows, sky, fog, tone mapping and helpers");
}

/// The side panel's transform controls: the 2D handle mode, the gizmo's mode, the pivot
/// and quick flips.
pub(super) fn transform_section(ui: &mut egui::Ui, editor: &mut Editor) {
    let usable = !editor.selection.is_empty() && editor.tool == Tool::Select;
    let hint = "What the 2D handles do; click a selected object to switch";
    field_row(ui, "Handles", hint, |ui| {
        for mode in [HandleMode::Scale, HandleMode::Rotate, HandleMode::Skew] {
            let button = egui::Button::new(mode.label()).selected(editor.overlay.handle_mode == mode);
            if ui.add_enabled(usable, button).clicked() {
                editor.overlay.handle_mode = mode;
            }
        }
    });
    let hint = "The transform gizmo on the selection in the 3D view";
    field_row(ui, "Gizmo", hint, |ui| {
        ui.add(egui::Checkbox::without_text(&mut editor.config.transform.gizmo))
            .on_hover_text("Show the transform gizmo on the selection in the 3D view");
        for mode in GizmoMode::ALL {
            let selected = editor.config.transform.gizmo_mode == mode;
            if ui.add(egui::Button::new(mode.label()).selected(selected)).clicked() {
                editor.config.transform.gizmo_mode = mode;
                editor.config.transform.gizmo = true;
                editor.save_config();
            }
        }
    });
    field_row(ui, "Space", "The axes the 3D gizmo works along", |ui| {
        for space in GizmoSpace::ALL {
            let selected = editor.config.transform.gizmo_space == space;
            let button = egui::Button::new(space.label()).selected(selected);
            if ui.add(button).on_hover_text(space.hint()).clicked() && !selected {
                editor.config.transform.gizmo_space = space;
                editor.save_config();
            }
        }
    });
    if usable {
        let pivot = editor.pivot();
        let placed = editor.overlay.pivot.is_some();
        field_row(ui, "Pivot", "The point rotations turn around", |ui| {
            let reset = placed
                && ui
                    .small_button("Reset")
                    .on_hover_text("Turn around the centre again")
                    .clicked();
            let centre = if placed { "" } else { " (centre)" };
            fitted_label(
                ui,
                format!("{} {} {}{centre}", short(pivot.x), short(pivot.y), short(pivot.z)),
            )
            .on_hover_text("Rotations turn around the pivot. Drag it in a 2D view with the rotate handles, or drag the centre of the 3D gizmo in its rotate mode.");
            if reset {
                editor.set_pivot(None);
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                usable,
                egui::Button::new(format!("{} Transform...", icon::ARROWS_OUT_CARDINAL)),
            )
            .on_hover_text("Rotate, scale or move by exact amounts (Ctrl+M)")
            .clicked()
        {
            editor.transform_open = true;
        }
        for (glyph, hint, vertical) in [
            (
                icon::FLIP_HORIZONTAL,
                "Flip horizontally in the last 2D view (Ctrl+L)",
                false,
            ),
            (
                icon::FLIP_VERTICAL,
                "Flip vertically in the last 2D view (Ctrl+I)",
                true,
            ),
        ] {
            if ui
                .add_enabled(usable, egui::Button::new(glyph))
                .on_hover_text(hint)
                .clicked()
            {
                if let Err(error) = editor.flip_in_view(vertical) {
                    editor.message = error;
                }
            }
        }
    });
}

/// A coordinate with at most two decimals and no trailing zeros, so float noise such as
/// 29.000000953674316 reads as 29.
fn short(value: f64) -> String {
    let text = format!("{value:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}
