//! The line at the bottom of a 3D view that says what the mouse does right now.
//!
//! The line follows what is going on, not only the tool in hand: what is being dragged,
//! what the mouse rests on, whether the gizmo shows and in which mode, whether a block or
//! a paste is waiting. [`tool_hints`] works it out from a [`HintState`] alone, so the
//! wording can be tested without a window, and the most useful hint comes first, since a
//! narrow view only has room for the first few. Keys that can be bound are named as the
//! key map has them, so a hint never names a key that was bound to something else. Escape
//! and the mouse buttons are fixed and named as they are.

use eframe::egui::{self, Color32, Rect, Response};

use super::select_3d::{Press3D, Site};
use super::MalletApp;
use crate::editor::{Editor, Tool};
use crate::faces::TextureMode;
use crate::gizmo::Part as GizmoPart;
use crate::keymap::{Action, KeyMap};
use crate::scene::Owner;
use crate::transform::{GizmoMode, GizmoSpace};

/// One thing the mouse or a key does: what to do, and what comes of it. A hint without
/// `input` is a plain remark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hint {
    pub input: String,
    pub does: String,
}

fn hint(input: impl Into<String>, does: impl Into<String>) -> Hint {
    Hint {
        input: input.into(),
        does: does.into(),
    }
}

fn remark(text: impl Into<String>) -> Hint {
    hint("", text)
}

/// What the mouse is in the middle of in a 3D view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Doing {
    #[default]
    Nothing,
    /// Dragging a gizmo arrow or square.
    Moving,
    /// Dragging the move gizmo's centre over surfaces.
    SettingDown,
    /// Dragging the rotate gizmo's centre.
    MovingPivot,
    /// Dragging a gizmo ring.
    Rotating,
    /// Dragging a scale cube or a resize handle.
    Scaling,
    /// Pushing or pulling a face.
    PushingFace,
    /// Dragging a rubber band.
    BoxSelecting,
    /// Painting a selection with Ctrl held.
    PaintSelecting,
    /// Drawing a new block.
    DrawingBlock,
    /// Drawing a clip line on a face.
    DrawingClip,
}

/// What the mouse rests on in a 3D view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Over {
    #[default]
    Nothing,
    /// A part of the gizmo.
    Gizmo(GizmoPart),
    /// An object that is selected: `brush` when a face of it can be pushed.
    Selected { brush: bool },
    /// An object that is not selected.
    Unselected,
}

/// How far the Clip tool has got.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ClipStage<'a> {
    /// The clip plane is set by three points, and not by a line in a 2D view or on a face.
    pub three_point: bool,
    /// How many points stand: two make a line, three a plane in three-point mode.
    pub points: usize,
    /// Which side of the cut is kept, in words.
    pub keep: &'a str,
}

/// Everything the hint line depends on.
pub(super) struct HintState<'a> {
    pub tool: Tool,
    /// Mouselook is on, and clicks act on what the crosshair is on.
    pub looking: bool,
    /// A paste follows the mouse until a click sets it down.
    pub placing: bool,
    pub doing: Doing,
    pub over: Over,
    /// The mode of the gizmo, when it is switched on and something is selected for it to
    /// stand on, wherever it is on screen.
    pub gizmo: Option<GizmoMode>,
    /// How many objects are selected.
    pub selected: usize,
    /// The gizmo works along the selection's own axes.
    pub local_axes: bool,
    /// Rotations snap unless Shift is held; otherwise Shift makes them snap.
    pub snap_rotation: bool,
    /// The Block tool has a box waiting to be made.
    pub pending_block: bool,
    /// The class the Entity tool places.
    pub entity_class: &'a str,
    pub texture_mode: TextureMode,
    /// The texture tool paints displacements instead of picking faces.
    pub sculpting: bool,
    pub clip: ClipStage<'a>,
    /// The world axes the arrow keys nudge along in this view, the right arrow's first,
    /// when they nudge here at all: the option is on and there is something to move.
    pub nudge: Option<[char; 2]>,
    pub keys: &'a KeyMap,
}

/// A hint for a key the key map binds `action` to, or none when it has no key.
fn key_hint(keys: &KeyMap, action: Action, does: &str) -> Option<Hint> {
    let label = keys.label(action);
    (!label.is_empty()).then(|| hint(label, does))
}

/// What Shift does to a rotation being dragged.
fn rotation_shift(state: &HintState) -> Hint {
    hint("Shift", if state.snap_rotation { "turn freely" } else { "snap" })
}

const OFF_GRID: (&str, &str) = ("Alt", "off the grid");
const COPY: (&str, &str) = ("Shift+drag", "a copy");
const LOOK: (&str, &str) = ("Right-drag", "look around");

fn pair((input, does): (&str, &str)) -> Hint {
    hint(input, does)
}

/// The hints for what is being dragged, or none when nothing is.
fn doing_hints(state: &HintState) -> Option<Vec<Hint>> {
    let cancel = hint("Escape", "cancel");
    Some(match state.doing {
        Doing::Nothing => return None,
        Doing::Moving => vec![remark("Moving the selection"), pair(OFF_GRID), cancel],
        Doing::SettingDown => vec![
            remark("Point at a surface to set the selection down on it"),
            pair(OFF_GRID),
            cancel,
        ],
        Doing::MovingPivot => vec![
            remark("Point at a surface to put the pivot on it"),
            pair(OFF_GRID),
            hint("Escape", "put it back"),
        ],
        Doing::Rotating => vec![remark("Turning the selection"), rotation_shift(state), cancel],
        Doing::Scaling => vec![remark("Resizing the selection"), pair(OFF_GRID), cancel],
        Doing::PushingFace => vec![remark("Moving the face along its normal"), pair(OFF_GRID), cancel],
        Doing::BoxSelecting => vec![remark("Let go to select what the box covers"), cancel],
        Doing::PaintSelecting => vec![
            remark("Everything the mouse passes over joins the selection, or leaves it if the stroke began on it"),
            cancel,
        ],
        Doing::DrawingBlock => vec![remark("Let go to finish the box"), cancel],
        Doing::DrawingClip => vec![
            remark("Let go to place the clip line: it cuts straight into the face"),
            pair(OFF_GRID),
            hint("Escape", "drop it"),
        ],
    })
}

/// The hints for a part of the gizmo under the mouse. Shift held as a drag starts drags a
/// copy, whatever the part.
fn gizmo_hints(part: GizmoPart, mode: GizmoMode) -> Vec<Hint> {
    match (part, mode) {
        (GizmoPart::Center, GizmoMode::Move) => vec![
            hint("Drag", "set the selection down on a surface"),
            pair(COPY),
            hint("Click", "rotate mode"),
        ],
        (GizmoPart::Center, GizmoMode::Rotate) => vec![hint("Drag", "move the pivot"), hint("Click", "scale mode")],
        (GizmoPart::Center, GizmoMode::Scale) => {
            vec![
                hint("Drag up or down", "scale evenly"),
                pair(COPY),
                hint("Click", "move mode"),
            ]
        }
        (GizmoPart::Ring(_), _) => vec![hint("Drag", "turn around this axis"), pair(COPY)],
        (GizmoPart::Plane(_), _) => vec![hint("Drag", "move across this plane"), pair(COPY), pair(OFF_GRID)],
        (GizmoPart::Axis(_), GizmoMode::Scale) => {
            vec![hint("Drag", "stretch along this axis"), pair(COPY), pair(OFF_GRID)]
        }
        (GizmoPart::Axis(_), _) => vec![hint("Drag", "move along this axis"), pair(COPY), pair(OFF_GRID)],
        (GizmoPart::Box(_), _) => vec![hint("Drag", "resize from here"), pair(COPY), pair(OFF_GRID)],
    }
}

/// The hints for the Selection tool at rest.
fn select_hints(state: &HintState) -> Vec<Hint> {
    let keys = state.keys;
    match (state.over, state.gizmo) {
        (Over::Gizmo(part), Some(mode)) => gizmo_hints(part, mode),
        (Over::Selected { brush }, gizmo) => {
            let mut hints = Vec::new();
            if gizmo.is_none() {
                hints.extend(key_hint(keys, Action::ToggleGizmo, "show the gizmo to move it"));
            }
            if state.selected > 1 {
                hints.push(hint("Click", "select only this"));
            } else if gizmo.is_some() {
                hints.push(hint("Click", "switch between move and scale"));
            }
            if brush {
                hints.push(hint("Shift+drag a face", "push or pull it"));
            }
            hints.push(hint("Ctrl+click", "take it off the selection"));
            hints.push(hint("Hold the button", "step to what is behind"));
            hints
        }
        (Over::Unselected, _) => vec![
            hint("Click", "select"),
            hint("Ctrl+click or Shift+click", "add to the selection"),
            hint("Hold the button", "step to what is behind"),
            hint("Ctrl+drag", "paint select"),
        ],
        (Over::Nothing, Some(_)) => {
            let mut hints = vec![hint("Drag a handle of the gizmo", "move, turn or resize")];
            hints.extend(key_hint(keys, Action::CycleGizmoMode, "next gizmo mode"));
            let axes = if state.local_axes {
                "switch to the world's axes"
            } else {
                "switch to the selection's own axes"
            };
            hints.extend(key_hint(keys, Action::ToggleGizmoSpace, axes));
            hints.extend(key_hint(keys, Action::DropToFloor, "drop to the floor"));
            hints.push(hint("Drag empty space", "box select"));
            hints
        }
        (Over::Nothing | Over::Gizmo(_), None) if state.selected > 0 => {
            let mut hints = Vec::new();
            hints.extend(key_hint(
                keys,
                Action::ToggleGizmo,
                "show the gizmo to move the selection",
            ));
            hints.push(hint("Click", "select something else"));
            hints.extend(key_hint(keys, Action::DropToFloor, "drop to the floor"));
            hints.push(hint("Drag empty space", "box select"));
            hints
        }
        (Over::Nothing | Over::Gizmo(_), None) => {
            let mut hints = vec![
                hint("Click", "select an object"),
                hint("Drag", "box select"),
                hint("Ctrl+drag", "paint select"),
                pair(LOOK),
            ];
            hints.extend(key_hint(keys, Action::ToggleMouseLook, "mouselook"));
            hints
        }
    }
}

/// What a click on a face does in each of the texture tool's modes.
fn texture_click(mode: TextureMode) -> &'static str {
    match mode {
        TextureMode::LiftSelect => "select a face and pick up its texture",
        TextureMode::Lift => "pick up a face's texture",
        TextureMode::Select => "select a face",
        TextureMode::ApplyTexture => "put the texture on a face",
        TextureMode::ApplyAll => "put the texture and the picked-up alignment on a face",
        TextureMode::AlignToView => "project the texture onto a face from the camera",
    }
}

/// The hints for the texture tool at rest.
fn texture_hints(state: &HintState) -> Vec<Hint> {
    if state.sculpting {
        return vec![
            hint("Drag", "paint the selected displacements"),
            hint("Right-drag", "paint the other way"),
        ];
    }
    let mut hints = vec![hint("Click", texture_click(state.texture_mode))];
    hints.push(hint("Right-click", "put the current texture on a face"));
    if matches!(state.texture_mode, TextureMode::LiftSelect | TextureMode::Select) {
        hints.push(hint("Ctrl+click", "add or remove a face"));
    }
    hints.push(hint("Shift+right-drag", "paint the texture over faces"));
    hints.push(hint("Alt+right-click", "wrap it around the edge"));
    hints.push(hint("Alt+click", "select and pick up"));
    hints
}

/// The hints for the Clip tool, which follow how far the clip has got. Once a line or a
/// plane stands, the key that clips comes first.
fn clip_hints(state: &HintState) -> Vec<Hint> {
    let (keys, clip) = (state.keys, state.clip);
    if state.selected == 0 {
        return vec![
            remark("Select the brushes to cut with the Selection tool first"),
            pair(LOOK),
        ];
    }
    let side = format!("keep another side (now {})", clip.keep);
    let needed = if clip.three_point { 3 } else { 2 };
    let other = if clip.three_point {
        "two-point mode"
    } else {
        "three-point mode"
    };
    let mut hints = Vec::new();
    if clip.points >= needed {
        hints.extend(key_hint(keys, Action::CreateBlock, "clip"));
        let switch = match keys.label(Action::ClipTool) {
            label if label.is_empty() => "Click".to_owned(),
            label => format!("Click or {label}"),
        };
        hints.push(hint(switch, side));
        if !clip.three_point {
            hints.push(hint("Drag on a face", "draw a new line"));
        }
        hints.push(hint("Escape", "drop it"));
    } else if clip.three_point {
        let which = format!("place clip point {} of 3", clip.points + 1);
        hints.push(hint("Click a surface", which));
        hints.extend(key_hint(keys, Action::ClipTool, &side));
    } else {
        hints.push(hint(
            "Drag on a face",
            "draw the clip line, which cuts straight into it",
        ));
        hints.push(remark("or drag a line in a 2D view"));
        hints.extend(key_hint(keys, Action::ClipTool, &side));
    }
    hints.extend(key_hint(keys, Action::ClipThreePoint, other));
    hints
}

/// What a click does in mouselook, where it acts on what the crosshair is on. `None`
/// for tools that do nothing with a click in a 3D view.
fn crosshair_click(state: &HintState) -> Option<Hint> {
    let does = match state.tool {
        Tool::Select => "select what the crosshair is on".to_owned(),
        Tool::Entity if !state.entity_class.is_empty() => {
            format!("place {} where the crosshair is", state.entity_class)
        }
        Tool::Texture | Tool::Clip | Tool::Vertex | Tool::Overlay | Tool::Decal => {
            "use the tool on what the crosshair is on".to_owned()
        }
        Tool::Entity | Tool::Block | Tool::Camera | Tool::Magnify | Tool::Cordon => return None,
    };
    Some(hint("Click", does))
}

/// The hints a 3D view shows for `state`, the most useful first. Never empty.
pub(super) fn tool_hints(state: &HintState) -> Vec<Hint> {
    let keys = state.keys;
    if state.placing {
        return vec![
            hint("Click", "set the paste down here"),
            hint("Escape", "cancel the paste"),
        ];
    }
    if let Some(hints) = doing_hints(state) {
        return hints;
    }
    if state.looking {
        let fly = [
            Action::MoveForward,
            Action::StrafeLeft,
            Action::MoveBack,
            Action::StrafeRight,
        ]
        .map(|action| keys.label(action))
        .join(" ");
        let mut hints = vec![remark("Mouselook")];
        hints.extend(crosshair_click(state));
        if !fly.trim().is_empty() {
            hints.push(hint(fly, "fly"));
        }
        let leave = match keys.label(Action::ToggleMouseLook) {
            label if label.is_empty() => "Escape".to_owned(),
            label => format!("{label} or Escape"),
        };
        hints.push(hint(leave, "leave mouselook"));
        return hints;
    }
    let mut hints = match state.tool {
        Tool::Select => select_hints(state),
        Tool::Block if state.pending_block => {
            let mut hints = vec![hint("Drag a handle", "resize the box")];
            hints.extend(key_hint(keys, Action::CreateBlock, "make the block"));
            hints.push(hint("Escape", "drop it"));
            hints.push(hint("Right-click", "other shapes"));
            hints
        }
        Tool::Block => vec![hint("Drag on a face or the ground", "draw a block"), pair(LOOK)],
        Tool::Entity if state.entity_class.is_empty() => {
            vec![remark("Choose an entity class in the side panel"), pair(LOOK)]
        }
        Tool::Entity => vec![
            hint("Click a surface", format!("place {}", state.entity_class)),
            pair(LOOK),
        ],
        Tool::Texture => texture_hints(state),
        Tool::Clip => clip_hints(state),
        Tool::Vertex if state.selected == 0 => {
            vec![hint("Click an object", "select it to edit its corners"), pair(LOOK)]
        }
        Tool::Vertex => {
            let mut hints = vec![
                hint("Drag a corner or an edge", "move it on the grid"),
                hint("Shift+drag", "straight up and down"),
                hint("Ctrl+click", "add or remove a corner"),
            ];
            hints.extend(key_hint(keys, Action::SplitFace, "split a face between two corners"));
            hints
        }
        Tool::Overlay => vec![
            hint("Click a face", "place the overlay"),
            hint("Drag on a face", "size a new one"),
            hint("Drag a corner", "resize"),
            hint("Shift+click", "select an overlay"),
            hint("Ctrl+click", "add or remove a face"),
        ],
        Tool::Decal => vec![
            hint("Click a face", "place the decal"),
            hint("Shift+click", "select a decal"),
            pair(LOOK),
        ],
        Tool::Camera => {
            let mut hints = vec![hint("Drag", "look around"), hint("Right-drag", "slide the camera")];
            let (back, on) = (keys.label(Action::PreviousCamera), keys.label(Action::NextCamera));
            if !back.is_empty() && !on.is_empty() {
                hints.push(hint(format!("{back} {on}"), "switch cameras"));
            }
            hints
        }
        Tool::Magnify | Tool::Cordon => vec![remark("This tool works in the 2D views"), pair(LOOK)],
    };
    if let Some([across, upward]) = state.nudge {
        let aside = matches!(state.over, Over::Gizmo(_) | Over::Unselected);
        let at = if aside { hints.len() } else { hints.len().min(2) };
        hints.insert(at, hint("Arrows", format!("nudge along {across} and {upward}")));
    }
    hints
}

impl MalletApp {
    /// What the mouse is in the middle of in the 3D view in `slot`.
    fn doing_3d(&self, slot: usize) -> Doing {
        if let Some(live) = self.live_move.as_ref().filter(|live| live.site == Site::Slot(slot)) {
            return if live.surface.is_some() {
                Doing::SettingDown
            } else {
                Doing::Moving
            };
        }
        if let Some(drag) = self.gizmo_drag.filter(|drag| drag.slot == slot) {
            return match (drag.gizmo.mode, drag.part) {
                _ if drag.places_pivot() => Doing::MovingPivot,
                (GizmoMode::Rotate, GizmoPart::Ring(_)) => Doing::Rotating,
                _ => Doing::Scaling,
            };
        }
        if self.face_push.as_ref().is_some_and(|push| push.in_slot(slot)) {
            return Doing::PushingFace;
        }
        if matches!(&self.press_3d, Some(Press3D::Marquee { slot: at, .. }) if *at == slot) {
            return Doing::BoxSelecting;
        }
        if self.paint_selecting(slot) {
            return Doing::PaintSelecting;
        }
        if self.block_drag.as_ref().is_some_and(|drag| drag.draws_in(slot)) {
            return Doing::DrawingBlock;
        }
        if self.clip_drag.is_some_and(|drag| drag.in_slot(slot)) {
            return Doing::DrawingClip;
        }
        Doing::Nothing
    }

    /// What the mouse rests on in the 3D view in `slot` with the Selection tool: a part of
    /// the gizmo, or an object and whether it is selected.
    fn over_3d(&mut self, slot: usize, rect: Rect, response: &Response, editor: &Editor) -> Over {
        let Some(at) = response.hover_pos().filter(|_| editor.tool == Tool::Select) else {
            return Over::Nothing;
        };
        let part = self
            .gizmo_for(slot, rect, editor)
            .and_then(|gizmo| gizmo.hit(&editor.camera, rect, at));
        if let Some(part) = part {
            return Over::Gizmo(part);
        }
        let Some(owner) = self.hovered_owner(slot, rect, at, editor) else {
            return Over::Nothing;
        };
        if !editor.selection.contains(&owner) {
            return Over::Unselected;
        }
        let brush = match owner {
            Owner::Solid(_) => true,
            Owner::Entity(id) => editor
                .document
                .as_ref()
                .and_then(|document| document.vmf.entity_by_id(id))
                .is_some_and(|entity| entity.solids().next().is_some()),
        };
        Over::Selected { brush }
    }

    /// The hints the 3D view in `slot` shows this frame. `placing` says a paste follows
    /// the mouse, and `still` that the camera is not moving: what the mouse is over is
    /// not looked up while it flies.
    pub(super) fn hints_3d(
        &mut self,
        slot: usize,
        rect: Rect,
        response: &Response,
        editor: &Editor,
        placing: bool,
        still: bool,
    ) -> Vec<Hint> {
        let looking = editor.camera.mouse_look();
        let doing = self.doing_3d(slot);
        let over = if doing == Doing::Nothing && !looking && !placing && still {
            self.over_3d(slot, rect, response, editor)
        } else {
            Over::Nothing
        };
        let shown = editor.tool == Tool::Select && editor.config.transform.gizmo && !editor.selection.is_empty();
        let nudging = editor.config.transform.arrow_nudge_3d && super::nudgeable(editor);
        let letter = |axis: glam::DVec3| {
            let along = axis.abs();
            let most = (0..3).fold(0, |best, index| if along[index] > along[best] { index } else { best });
            ['X', 'Y', 'Z'][most]
        };
        tool_hints(&HintState {
            tool: editor.tool,
            looking,
            placing,
            doing,
            over,
            gizmo: shown.then_some(editor.config.transform.gizmo_mode),
            selected: editor.selection.len(),
            local_axes: editor.config.transform.gizmo_space == GizmoSpace::Local,
            snap_rotation: editor.config.transform.snap_rotation,
            pending_block: editor.overlay.block.is_some(),
            entity_class: &editor.entity_class,
            texture_mode: editor.texture_mode,
            sculpting: editor.displacement.painting(),
            clip: ClipStage {
                three_point: editor.clipper.three_point,
                points: editor.clipper.points.len(),
                keep: editor.clipper.keep.label(),
            },
            nudge: nudging.then(|| editor.camera.nudge_axes().map(letter)),
            keys: &self.keymap,
        })
    }
}

/// Size of the hint line's text.
const TEXT_SIZE: f32 = 12.0;
/// Space between the view's edge and the line, and between two hints.
const MARGIN: f32 = 8.0;
const INPUT_COLOR: Color32 = Color32::from_gray(245);
const DOES_COLOR: Color32 = Color32::from_gray(185);

/// The first `count` hints laid out on one line: what to do in white, what comes of it in
/// grey.
fn laid_out(painter: &egui::Painter, hints: &[Hint], count: usize) -> std::sync::Arc<egui::Galley> {
    let format = |color| egui::TextFormat {
        font_id: egui::FontId::proportional(TEXT_SIZE),
        color,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    for (index, hint) in hints.iter().take(count).enumerate() {
        let gap = if index == 0 { 0.0 } else { MARGIN * 2.0 };
        if hint.input.is_empty() {
            job.append(&hint.does, gap, format(INPUT_COLOR));
        } else {
            job.append(&hint.input, gap, format(INPUT_COLOR));
            job.append(&hint.does, MARGIN * 0.6, format(DOES_COLOR));
        }
    }
    painter.layout_job(job)
}

/// Draws the hint line in the bottom-left corner of a 3D view, leaving `reserved` pixels
/// free at the right for what else sits in the bottom row. Hints that do not fit are left
/// off the end. Returns the height the line takes, which what is drawn above it rises by.
pub(super) fn draw_hints(painter: &egui::Painter, rect: Rect, hints: &[Hint], reserved: f32) -> f32 {
    let room = rect.width() - MARGIN * 2.0 - 10.0 - reserved;
    let mut count = hints.len();
    let mut galley = laid_out(painter, hints, count);
    while count > 1 && galley.size().x > room {
        count -= 1;
        galley = laid_out(painter, hints, count);
    }
    if count == 0 || galley.size().x > room {
        return 0.0;
    }
    let corner = rect.left_bottom() + egui::vec2(MARGIN + 5.0, -MARGIN - galley.size().y);
    let backdrop = Rect::from_min_size(corner, galley.size()).expand2(egui::vec2(5.0, 2.0));
    painter.rect_filled(backdrop, 3.0, Color32::from_black_alpha(170));
    painter.galley(corner, galley, INPUT_COLOR);
    backdrop.height() + 4.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(keys: &KeyMap, tool: Tool) -> HintState<'_> {
        HintState {
            tool,
            looking: false,
            placing: false,
            doing: Doing::Nothing,
            over: Over::Nothing,
            gizmo: None,
            selected: 0,
            local_axes: false,
            snap_rotation: true,
            pending_block: false,
            entity_class: "prop_static",
            texture_mode: TextureMode::LiftSelect,
            sculpting: false,
            clip: ClipStage {
                three_point: false,
                points: 0,
                keep: "the front half",
            },
            nudge: None,
            keys,
        }
    }

    fn text(hints: &[Hint]) -> String {
        hints
            .iter()
            .map(|hint| format!("{} {}", hint.input, hint.does))
            .collect::<Vec<_>>()
            .join(" | ")
    }

    #[test]
    fn every_tool_has_hints() {
        let keys = KeyMap::hammer_plus_plus_defaults();
        for tool in [
            Tool::Select,
            Tool::Camera,
            Tool::Magnify,
            Tool::Block,
            Tool::Entity,
            Tool::Texture,
            Tool::Clip,
            Tool::Vertex,
            Tool::Overlay,
            Tool::Decal,
            Tool::Cordon,
        ] {
            let hints = tool_hints(&state(&keys, tool));
            assert!(!hints.is_empty(), "{tool:?}");
            assert!(hints.iter().all(|hint| !hint.does.is_empty()), "{tool:?}");
        }
    }

    #[test]
    fn the_selection_tool_follows_what_the_mouse_is_on() {
        let keys = KeyMap::hammer_plus_plus_defaults();
        let mut state = state(&keys, Tool::Select);
        assert!(text(&tool_hints(&state)).contains("Click select an object"));
        state.over = Over::Unselected;
        assert!(text(&tool_hints(&state)).starts_with("Click select |"));
        state.over = Over::Selected { brush: true };
        state.selected = 1;
        let resting = text(&tool_hints(&state));
        assert!(resting.contains("Shift+drag a face push or pull it"), "{resting}");
        assert!(resting.starts_with("X show the gizmo to move it"), "{resting}");
        state.gizmo = Some(GizmoMode::Move);
        state.over = Over::Gizmo(GizmoPart::Center);
        assert!(text(&tool_hints(&state)).starts_with("Drag set the selection down on a surface"));
        state.gizmo = Some(GizmoMode::Rotate);
        assert!(text(&tool_hints(&state)).starts_with("Drag move the pivot"));
    }

    #[test]
    fn a_drag_and_a_paste_come_before_the_tool() {
        let keys = KeyMap::hammer_plus_plus_defaults();
        let mut state = state(&keys, Tool::Select);
        state.doing = Doing::Rotating;
        assert!(text(&tool_hints(&state)).contains("Shift turn freely"));
        state.snap_rotation = false;
        assert!(text(&tool_hints(&state)).contains("Shift snap"));
        state.placing = true;
        assert!(text(&tool_hints(&state)).starts_with("Click set the paste down here"));
    }

    #[test]
    fn keys_are_named_as_they_are_bound() {
        let keys = KeyMap::hammer_plus_plus_defaults();
        let mut state = state(&keys, Tool::Block);
        state.pending_block = true;
        assert!(text(&tool_hints(&state)).contains("Enter make the block"));
        state.tool = Tool::Select;
        state.looking = true;
        let looking = text(&tool_hints(&state));
        assert!(looking.contains("W A S D fly"), "{looking}");
        assert!(looking.contains("Z or Escape leave mouselook"), "{looking}");
    }

    #[test]
    fn the_clip_tool_says_what_stage_it_is_at() {
        let keys = KeyMap::hammer_plus_plus_defaults();
        let mut state = state(&keys, Tool::Clip);
        assert!(text(&tool_hints(&state)).starts_with(" Select the brushes to cut"));
        state.selected = 1;
        let line = text(&tool_hints(&state));
        assert!(line.starts_with("Drag on a face draw the clip line"), "{line}");
        assert!(
            line.contains("Shift+X keep another side (now the front half)"),
            "{line}"
        );
        state.clip.points = 2;
        let placed = text(&tool_hints(&state));
        assert!(
            placed.starts_with("Enter clip | Click or Shift+X keep another side"),
            "{placed}"
        );
        state.clip.three_point = true;
        state.clip.points = 1;
        assert!(text(&tool_hints(&state)).starts_with("Click a surface place clip point 2 of 3"));
        state.clip.points = 3;
        assert!(text(&tool_hints(&state)).starts_with("Enter clip | Click or Shift+X keep another side"));
        state.doing = Doing::DrawingClip;
        assert!(text(&tool_hints(&state)).starts_with(" Let go to place the clip line"));
    }

    #[test]
    fn arrows_that_nudge_are_named_with_their_axes() {
        let keys = KeyMap::hammer_plus_plus_defaults();
        let mut state = state(&keys, Tool::Select);
        state.selected = 1;
        assert!(!text(&tool_hints(&state)).contains("Arrows"));
        state.nudge = Some(['Y', 'Z']);
        assert!(text(&tool_hints(&state)).contains("Arrows nudge along Y and Z"));
        state.looking = true;
        assert!(!text(&tool_hints(&state)).contains("Arrows"));
    }

    #[test]
    fn mouselook_names_a_click_only_for_tools_that_have_one() {
        let keys = KeyMap::hammer_plus_plus_defaults();
        let mut state = state(&keys, Tool::Select);
        state.looking = true;
        assert!(text(&tool_hints(&state)).contains("Click select what the crosshair is on"));
        state.tool = Tool::Block;
        assert!(!text(&tool_hints(&state)).contains("Click"));
    }

    #[test]
    fn a_ring_names_shift_for_what_it_does_as_a_drag_starts() {
        let keys = KeyMap::hammer_plus_plus_defaults();
        let mut state = state(&keys, Tool::Select);
        state.selected = 1;
        state.gizmo = Some(GizmoMode::Rotate);
        state.over = Over::Gizmo(GizmoPart::Ring(2));
        assert_eq!(
            text(&tool_hints(&state)),
            "Drag turn around this axis | Shift+drag a copy"
        );
    }
}
