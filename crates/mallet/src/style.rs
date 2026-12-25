//! How the viewports are drawn: the colours and grid spacing chosen in Mallet Options.
//!
//! Drawing code reads the style with [`current`] rather than taking it through every call,
//! as the CPU and GPU views and the MCP screenshots all draw with it. The window copies the
//! settings in with [`set`] every frame, so changes show at once. Cached viewport images
//! hash the style into their signature, so a change redraws them.

use std::sync::RwLock;

use eframe::egui::Color32;

use crate::config::{ColorOptions, Rgb, ViewOptions};

/// Colours and grid spacing of every view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewStyle {
    pub background: Color32,
    pub grid: Color32,
    pub grid_highlight: Color32,
    pub grid_major: Color32,
    pub axis: Color32,
    pub selection: Color32,
    pub tool: Color32,
    pub handles: Color32,
    pub selected_faces: Color32,
    /// The 3D view's camera drawn in the 2D views.
    pub camera: Color32,
    /// Outlines of selected brushes, displacements and boxed entities in the 3D view.
    pub selection_3d: Color32,
    /// Boxes around selected props in the 3D view.
    pub prop_box_3d: Color32,
    /// The glow around selected props in the 3D view. The four glow colours are all the
    /// outline's when the settings give the glow one colour.
    pub glow_props: Color32,
    /// The glow around selected editor icons in the 3D view.
    pub glow_icons: Color32,
    /// The glow around selected sprites in the 3D view.
    pub glow_sprites: Color32,
    /// The glow around selected text in the 3D view.
    pub glow_text: Color32,
    /// The map border at ±16384 units, past which nothing compiles.
    pub map_border: Color32,
    /// Grid lines closer than this many pixels are thinned out by doubling their spacing.
    pub grid_min_pixels: u32,
    /// Units between highlighted grid lines; 0 for none.
    pub grid_highlight_every: u32,
    /// Units between major grid lines; 0 for none.
    pub grid_major_every: u32,
    /// Whether the 2D views draw the map border.
    pub border_2d: bool,
    /// Whether the 3D views draw the map border.
    pub border_3d: bool,
    /// Whether the 3D views draw the map border over brushes and props.
    pub border_through: bool,
    /// Whether the 2D views' grid ends at the map border.
    pub grid_stops_at_border: bool,
}

impl ViewStyle {
    /// Hammer's look, which the default settings give.
    pub const HAMMER: ViewStyle = ViewStyle {
        background: Color32::BLACK,
        grid: Color32::from_gray(38),
        grid_highlight: Color32::from_gray(65),
        grid_major: Color32::from_rgb(100, 46, 0),
        axis: Color32::from_rgb(0, 100, 100),
        selection: Color32::from_rgb(255, 0, 0),
        tool: Color32::WHITE,
        handles: Color32::WHITE,
        selected_faces: Color32::from_rgb(255, 210, 60),
        camera: Color32::from_rgb(255, 40, 40),
        selection_3d: Color32::from_rgb(255, 255, 0),
        prop_box_3d: Color32::from_rgb(64, 192, 255),
        glow_props: Color32::from_rgb(255, 255, 0),
        glow_icons: Color32::from_rgb(255, 140, 0),
        glow_sprites: Color32::from_rgb(255, 90, 255),
        glow_text: Color32::from_rgb(120, 255, 80),
        map_border: Color32::from_rgb(230, 90, 40),
        grid_min_pixels: 4,
        grid_highlight_every: 64,
        grid_major_every: 1024,
        border_2d: true,
        border_3d: true,
        border_through: false,
        grid_stops_at_border: true,
    };

    /// The style the settings describe, with spacings kept in a usable range.
    pub fn from_options(colors: &ColorOptions, view: &ViewOptions) -> Self {
        let color = |[r, g, b]: Rgb| Color32::from_rgb(r, g, b);
        let glow = |kind: Rgb| color(if colors.glow_by_kind { kind } else { colors.selection_3d });
        let spacing = |units: f64| {
            if units.is_finite() {
                units.clamp(0.0, 65_536.0) as u32
            } else {
                0
            }
        };
        let min_pixels = if view.grid_min_pixels.is_finite() {
            view.grid_min_pixels.clamp(2.0, 64.0) as u32
        } else {
            4
        };
        Self {
            background: color(colors.background),
            grid: color(colors.grid),
            grid_highlight: color(colors.grid_highlight),
            grid_major: color(colors.grid_major),
            axis: color(colors.axis),
            selection: color(colors.selection),
            tool: color(colors.tool),
            handles: color(colors.handles),
            selected_faces: color(colors.selected_faces),
            camera: color(colors.camera),
            selection_3d: color(colors.selection_3d),
            prop_box_3d: color(colors.prop_box_3d),
            glow_props: glow(colors.glow_props),
            glow_icons: glow(colors.glow_icons),
            glow_sprites: glow(colors.glow_sprites),
            glow_text: glow(colors.glow_text),
            map_border: color(colors.map_border),
            grid_min_pixels: min_pixels,
            grid_highlight_every: spacing(view.grid_highlight),
            grid_major_every: spacing(view.grid_major),
            border_2d: view.map_border_2d,
            border_3d: view.map_border_3d,
            border_through: view.map_border_through,
            grid_stops_at_border: view.grid_stops_at_border,
        }
    }

    /// The colour of the grid line at `value` units along an axis.
    pub fn grid_color(&self, value: f64) -> Color32 {
        let on = |every: u32| every > 0 && value % f64::from(every) == 0.0;
        if value == 0.0 {
            self.axis
        } else if on(self.grid_major_every) {
            self.grid_major
        } else if on(self.grid_highlight_every) {
            self.grid_highlight
        } else {
            self.grid
        }
    }
}

impl Default for ViewStyle {
    fn default() -> Self {
        Self::HAMMER
    }
}

static CURRENT: RwLock<ViewStyle> = RwLock::new(ViewStyle::HAMMER);

/// The style views draw with now.
pub fn current() -> ViewStyle {
    CURRENT.read().map_or(ViewStyle::HAMMER, |style| *style)
}

/// Makes `style` the one views draw with.
pub fn set(style: ViewStyle) {
    if current() == style {
        return;
    }
    if let Ok(mut current) = CURRENT.write() {
        *current = style;
    }
}
