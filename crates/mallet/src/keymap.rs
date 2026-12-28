//! Editor actions and their key bindings, starting from Hammer++'s bindings.
//!
//! Bindings live in one table so they can be rebound later without touching the code
//! that reacts to them.

use std::collections::HashSet;

use eframe::egui::{Event, InputState, Key, Modifiers};

/// Something the user can trigger from the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    NewFile,
    CloseTab,
    NextTab,
    PreviousTab,
    OpenFile,
    SaveFile,
    Undo,
    Redo,
    /// Copy the selection to the clipboard, then delete it.
    Cut,
    /// Copy the selection to the clipboard.
    Copy,
    /// Paste the clipboard under the cursor.
    Paste,
    /// Open the Paste Special dialog.
    PasteSpecial,
    GridSmaller,
    GridLarger,
    /// Turn snapping to the grid on or off, as Hammer's Map > Snap to Grid does.
    ToggleSnapToGrid,
    /// Snap to half the grid size instead of the whole of it, for finer control.
    ToggleHalfGridSnap,
    /// Show or hide the grid in the 2D views, as Hammer's Map > Show Grid does.
    ToggleShowGrid,
    /// Show or hide the grid on brush faces in the 3D views, as Hammer's Map > Show 3D
    /// Grid does.
    ToggleShowGrid3D,
    /// Show the displacement vertices the compiler collapses where a displacement meets a
    /// neighbour of a lower power, as Hammer's Displacement Edge Collapse button does.
    ToggleDisplacementEdgeCollapse,
    /// Tint the displacement triangles a player cannot walk on in the 3D views, red where
    /// they are too steep to walk on and yellow where they are too steep to build on, as
    /// Hammer tags them.
    ToggleWalkableTriangles,
    /// Show or hide the cyan wireframe of every prop model in the 2D views.
    ToggleModelWireframes,
    /// Show everything in the 2D views, or only what the 3D camera sees.
    ToggleSeenOnly2D,
    /// Show or hide brushes with displacements in the 2D views.
    ToggleDisplacements2D,
    /// Show or hide tool textures (clip, trigger, hint and the like) in the 3D views.
    ToggleToolTextures,
    /// Show or hide editor-only helpers (entity boxes, editor sprites and editor models)
    /// in the 3D views.
    ToggleHelpers,
    /// Show or hide nodraw faces in the 3D views.
    ToggleNodraw,
    /// Show or hide sky faces in the 3D views, which uncovers the 2D skybox behind them.
    ToggleSkyTextures,
    /// Show or hide the 3D skybox behind the map's sky faces in the 3D views.
    Toggle3DSkybox,
    SelectionTool,
    /// Switch to the Camera tool.
    CameraTool,
    /// Switch to the Magnify tool.
    MagnifyTool,
    /// Switch to the Cordon tool, Hammer's Edit Cordon Bounds.
    CordonTool,
    /// Switch the map's cordons on or off, as Hammer's Toggle Cordon State does.
    ToggleCordon,
    /// With the Camera tool, show the previous camera.
    PreviousCamera,
    /// With the Camera tool, show the next camera.
    NextCamera,
    BlockTool,
    EntityTool,
    TextureTool,
    /// Put the current texture on the selected brushes or faces.
    ApplyCurrentTexture,
    /// Switch to the Clipping tool, or with it active, cycle which halves it keeps.
    ClipTool,
    /// Toggle the Clipping tool between two-point and three-point clipping.
    ClipThreePoint,
    /// With the Clipping tool active, show or hide the size of each piece a clip keeps,
    /// as the O key does in Hammer.
    ClipMeasurements,
    VertexTool,
    /// Switch to the Overlay tool.
    OverlayTool,
    /// Switch to the Decal tool.
    DecalTool,
    /// Split the face between the two selected vertices.
    SplitFace,
    Properties,
    /// Make the selected brushes a brush entity, or add them to the selected one, as
    /// Hammer's Tie to Entity does.
    TieToEntity,
    /// Ask for a wall width and turn the selected brushes into walls, as Hammer's Make
    /// Hollow does.
    MakeHollow,
    /// Merge the selected brushes into one, asking whether to use their convex hull or
    /// merge only what fits when they do not form a convex shape together.
    MergeBrushes,
    /// Open the Propper window, which turns the selection into a compiled model, as
    /// Hammer++'s Propper++ does.
    Propper,
    /// Cut the selected brushes' shape out of the brushes they overlap, as Hammer's Carve
    /// does, or holes that fit the selected props when no brush is selected.
    Carve,
    /// Put the selected objects in a group of their own.
    Group,
    /// Break up the groups the selection is in.
    Ungroup,
    /// Turn the selected brush entities back into world brushes, as Hammer's Move to
    /// World does.
    MoveToWorld,
    /// Set each selected object down on what lies below it.
    DropToFloor,
    /// Open the compile window (Hammer's Run Map).
    Compile,
    /// Compile again with the preset used last.
    CompileAgain,
    /// Show a leak line from a VBSP pointfile, as Hammer's Load Pointfile does.
    LoadPointfile,
    /// Hide the leak line, as Hammer's Unload Pointfile does.
    UnloadPointfile,
    /// Outline the portals of a VBSP portal file, as Hammer's Load Portal File does.
    LoadPortalFile,
    /// Hide the portals, as Hammer's Unload Portal File does.
    UnloadPortalFile,
    /// Point the camera at the hole the leak line gets out through.
    GoToLeak,
    /// Move along the leak line one point out towards the void.
    NextLeakPoint,
    /// Move along the leak line one point back towards the entity that leaks.
    PreviousLeakPoint,
    /// Run only VBSP on the map, to see whether it leaks.
    CheckForLeaks,
    /// Open Mallet Options.
    Options,
    SelectAll,
    ClearSelection,
    /// Cycle the selection mode: groups, objects, solids.
    IgnoreGroups,
    DeleteSelection,
    /// Hide the selected objects, as Hammer's Hide Selection does.
    HideSelection,
    /// Hide every object that is not selected.
    HideUnselected,
    /// Show every hidden object again.
    ShowAllHidden,
    /// Put the objects QuickHide hides in a new VisGroup.
    QuickHideToVisGroup,
    /// Ask which VisGroup the selection moves to.
    MoveToVisGroup,
    /// Show every VisGroup again.
    ShowAllVisGroups,
    /// Open the Edit VisGroups window.
    EditVisGroups,
    CreateBlock,
    CenterViews2D,
    CenterView3D,
    /// Fill the viewport area with the viewport under the mouse, or bring the others back.
    MaximizeView,
    /// Give the viewports on both sides of every line between them the same room.
    AutosizeViews,
    /// Show the top 2D view in the viewport under the mouse.
    ViewTop,
    /// Show the side 2D view in the viewport under the mouse.
    ViewSide,
    /// Show the front 2D view in the viewport under the mouse.
    ViewFront,
    /// Show the textured 3D view in the viewport under the mouse.
    ViewTextured,
    /// Show the shaded textured 3D view in the viewport under the mouse.
    ViewShaded,
    /// Show the 3D lighting preview in the viewport under the mouse.
    ViewLighting,
    /// Switch the 2D viewport under the mouse to the next 2D view.
    NextViewType,
    /// Select a brush by its number and centre the views on it.
    GoToBrush,
    SoundBrowser,
    /// Centre the views on typed coordinates.
    GoToCoordinates,
    /// Open Object Properties for the map's worldspawn.
    MapProperties,
    /// Show counts of the map's brushes, faces, entities and textures.
    MapInformation,
    /// Check the map for problems, as Hammer's Check for Problems does.
    CheckForProblems,
    /// Read the maps the map's instances place again from disk.
    ReloadInstances,
    /// List the map's entities with filters, as Hammer's Entity Report does.
    EntityReport,
    /// List every output in the map, with what each reaches and what is wrong with it.
    MapLogic,
    /// List the map's cordons, to add, rename, remove and switch them.
    ShowCordons,
    /// Show or hide the lines between the selected entities and the entities their
    /// outputs reach, as Hammer's Show Connections does.
    ToggleConnections,
    /// Open or close the particle browser.
    ParticleBrowser,
    /// Play no particle effects in the 3D views.
    ParticlesOff,
    /// Play the particle effects of the selected entities only.
    ParticlesSelected,
    /// Play every particle effect that starts active, and the selected ones.
    ParticlesAll,
    /// Stop the particle effects where they are, or let them go on.
    ToggleParticlePause,
    /// Start every particle effect over.
    RestartParticles,
    /// Find entities by name, as Hammer's Find Entities does.
    FindEntities,
    /// Open the Transform dialog.
    Transform,
    /// Move the selection so its corner lands on the grid.
    SnapToGrid,
    /// Snap each selected object to the grid on its own.
    SnapToGridIndividually,
    /// Mirror the selection left to right in the 2D view used last.
    FlipHorizontal,
    /// Mirror the selection top to bottom in the 2D view used last.
    FlipVertical,
    /// Line the selected objects up with an edge of the selection in the 2D view used last.
    AlignLeft,
    AlignRight,
    AlignTop,
    AlignBottom,
    ToggleTextureLock,
    ToggleTextureScaleLock,
    /// Show or hide the 3D transform gizmo.
    ToggleGizmo,
    /// Switch the 3D transform gizmo to its next mode: move, rotate, then scale.
    CycleGizmoMode,
    /// Switch the 3D transform gizmo between the world's axes and the selection's own.
    ToggleGizmoSpace,
    /// Turn snapping rotations to the rotation step on or off.
    ToggleRotationSnap,
    ToggleMouseLook,
    MoveForward,
    MoveBack,
    StrafeLeft,
    StrafeRight,
    /// Fly the 3D camera straight up the world's Z axis.
    StrafeUp,
    /// Fly the 3D camera straight down the world's Z axis.
    StrafeDown,
    TurnLeft,
    TurnRight,
    LookUp,
    LookDown,
}

/// The actions that move or turn the 3D camera while their key is held.
const MOVEMENT_ACTIONS: [Action; 10] = [
    Action::MoveForward,
    Action::MoveBack,
    Action::StrafeLeft,
    Action::StrafeRight,
    Action::StrafeUp,
    Action::StrafeDown,
    Action::TurnLeft,
    Action::TurnRight,
    Action::LookUp,
    Action::LookDown,
];

impl Action {
    /// A readable name built from the variant's name: `CenterViews2D` reads as
    /// "Center views 2D".
    pub fn name(&self) -> String {
        let debug = format!("{self:?}");
        let mut name = String::new();
        let mut previous: Option<char> = None;
        for c in debug.chars() {
            match previous {
                // A letter right after a digit, as in "2D", stays with it.
                Some(before) if before.is_ascii_digit() => name.push(c),
                Some(_) if c.is_ascii_digit() => {
                    name.push(' ');
                    name.push(c);
                }
                Some(_) if c.is_ascii_uppercase() => {
                    name.push(' ');
                    name.push(c.to_ascii_lowercase());
                }
                _ => name.push(c),
            }
            previous = Some(c);
        }
        name
    }
}

/// A key plus the exact modifiers that must be held with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Chord {
    /// The key on its own.
    pub const fn key(key: Key) -> Self {
        Self {
            key,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    /// Ctrl plus the key.
    pub const fn ctrl(key: Key) -> Self {
        Self {
            ctrl: true,
            ..Self::key(key)
        }
    }

    /// Shift plus the key.
    pub const fn shift(key: Key) -> Self {
        Self {
            shift: true,
            ..Self::key(key)
        }
    }

    /// Alt plus the key.
    pub const fn alt(key: Key) -> Self {
        Self {
            alt: true,
            ..Self::key(key)
        }
    }

    /// Ctrl+Shift plus the key.
    pub const fn ctrl_shift(key: Key) -> Self {
        Self {
            ctrl: true,
            shift: true,
            ..Self::key(key)
        }
    }

    fn modifiers_match(&self, modifiers: &Modifiers) -> bool {
        modifiers.ctrl == self.ctrl && modifiers.shift == self.shift && modifiers.alt == self.alt
    }

    /// Whether the held modifiers trigger this chord. Brackets also count when typed
    /// with AltGr, which Windows reports as Ctrl+Alt, because keyboards such as the German
    /// one have no other way to type them.
    fn triggered_by(&self, modifiers: &Modifiers) -> bool {
        let alt_gr = modifiers.ctrl && modifiers.alt && !self.ctrl && !self.alt;
        let typed_with_alt_gr = matches!(self.key, Key::OpenBracket | Key::CloseBracket) && alt_gr;
        self.modifiers_match(modifiers) || (typed_with_alt_gr && modifiers.shift == self.shift)
    }

    /// Text shown next to menu entries, such as `Ctrl+O`.
    pub fn label(&self) -> String {
        let mut label = String::new();
        if self.ctrl {
            label.push_str("Ctrl+");
        }
        if self.shift {
            label.push_str("Shift+");
        }
        if self.alt {
            label.push_str("Alt+");
        }
        label.push_str(self.key.symbol_or_name());
        label
    }
}

/// The table of bindings.
pub struct KeyMap {
    bindings: Vec<(Action, Chord)>,
}

impl KeyMap {
    /// Hammer++'s bindings for the actions Mallet supports so far, as its keybindings
    /// file sets them. Actions Hammer++ has no key for keep Mallet's own, unless that key
    /// does something else in Hammer++: closing a tab uses Ctrl+F4 because Hammer++ puts
    /// group ignore on Ctrl+W. In the 3D view the arrow keys turn the camera, unless
    /// Mallet Options lets them nudge the selection there, and R and F fly it straight up
    /// and down. Stock Hammer's keys that the Valve Developer Community tutorials
    /// teach work as well where nothing else uses them: `[` and `]` (or Alt+A and Alt+S)
    /// for the grid size and Shift+R to show or hide the grid.
    pub fn hammer_plus_plus_defaults() -> Self {
        Self {
            bindings: vec![
                (Action::NewFile, Chord::ctrl(Key::N)),
                (Action::CloseTab, Chord::ctrl(Key::F4)),
                (Action::NextTab, Chord::ctrl(Key::Tab)),
                (Action::PreviousTab, Chord::ctrl_shift(Key::Tab)),
                (Action::OpenFile, Chord::ctrl(Key::O)),
                (Action::SaveFile, Chord::ctrl(Key::S)),
                (Action::Undo, Chord::ctrl(Key::Z)),
                (Action::Redo, Chord::ctrl(Key::Y)),
                (Action::Cut, Chord::ctrl(Key::X)),
                (Action::Cut, Chord::shift(Key::Delete)),
                (Action::Copy, Chord::ctrl(Key::C)),
                (Action::Copy, Chord::ctrl(Key::Insert)),
                (Action::Paste, Chord::ctrl(Key::V)),
                (Action::Paste, Chord::shift(Key::Insert)),
                (Action::PasteSpecial, Chord::ctrl_shift(Key::V)),
                (Action::GridSmaller, Chord::key(Key::Minus)),
                (Action::GridLarger, Chord::key(Key::Plus)),
                (Action::GridSmaller, Chord::key(Key::OpenBracket)),
                (Action::GridLarger, Chord::key(Key::CloseBracket)),
                (Action::GridSmaller, Chord::alt(Key::A)),
                (Action::GridLarger, Chord::alt(Key::S)),
                (Action::ToggleSnapToGrid, Chord::shift(Key::W)),
                (Action::ToggleShowGrid, Chord::shift(Key::R)),
                (Action::ToggleShowGrid3D, Chord::key(Key::P)),
                (Action::SelectionTool, Chord::shift(Key::S)),
                (Action::CameraTool, Chord::shift(Key::C)),
                (Action::CordonTool, Chord::shift(Key::K)),
                (Action::ToggleCordon, Chord::ctrl_shift(Key::K)),
                (Action::MagnifyTool, Chord::shift(Key::G)),
                (Action::PreviousCamera, Chord::key(Key::PageUp)),
                (Action::NextCamera, Chord::key(Key::PageDown)),
                (Action::BlockTool, Chord::shift(Key::B)),
                (Action::EntityTool, Chord::shift(Key::E)),
                (Action::TextureTool, Chord::shift(Key::A)),
                (Action::ApplyCurrentTexture, Chord::shift(Key::T)),
                (Action::ClipTool, Chord::shift(Key::X)),
                (Action::ClipThreePoint, Chord::key(Key::C)),
                (Action::ClipMeasurements, Chord::key(Key::O)),
                (Action::VertexTool, Chord::shift(Key::V)),
                (Action::OverlayTool, Chord::shift(Key::O)),
                (Action::DecalTool, Chord::shift(Key::D)),
                (Action::SplitFace, Chord::ctrl(Key::F)),
                (Action::Properties, Chord::alt(Key::Enter)),
                (Action::TieToEntity, Chord::ctrl(Key::T)),
                (Action::MoveToWorld, Chord::ctrl_shift(Key::W)),
                (Action::DropToFloor, Chord::key(Key::End)),
                (Action::MergeBrushes, Chord::ctrl_shift(Key::M)),
                (Action::Carve, Chord::ctrl_shift(Key::C)),
                (Action::Group, Chord::ctrl(Key::G)),
                (Action::Ungroup, Chord::ctrl(Key::U)),
                (Action::Compile, Chord::key(Key::F9)),
                (Action::CompileAgain, Chord::shift(Key::F9)),
                (Action::CheckForLeaks, Chord::ctrl(Key::F9)),
                (Action::GoToLeak, Chord::ctrl_shift(Key::L)),
                (Action::NextLeakPoint, Chord::alt(Key::PageDown)),
                (Action::PreviousLeakPoint, Chord::alt(Key::PageUp)),
                (Action::SelectAll, Chord::ctrl_shift(Key::A)),
                (Action::IgnoreGroups, Chord::ctrl(Key::W)),
                (Action::ClearSelection, Chord::shift(Key::Q)),
                (Action::ClearSelection, Chord::key(Key::Escape)),
                (Action::DeleteSelection, Chord::key(Key::Delete)),
                (Action::HideSelection, Chord::key(Key::H)),
                (Action::HideUnselected, Chord::ctrl(Key::H)),
                (Action::ShowAllHidden, Chord::key(Key::U)),
                (Action::CreateBlock, Chord::key(Key::Enter)),
                (Action::CenterViews2D, Chord::ctrl(Key::E)),
                (Action::CenterView3D, Chord::ctrl(Key::R)),
                (Action::CenterView3D, Chord::ctrl_shift(Key::E)),
                (Action::MaximizeView, Chord::shift(Key::Z)),
                (Action::AutosizeViews, Chord::ctrl(Key::A)),
                (Action::ViewTop, Chord::key(Key::F2)),
                (Action::ViewSide, Chord::key(Key::F3)),
                (Action::ViewFront, Chord::key(Key::F4)),
                (Action::ViewTextured, Chord::key(Key::F5)),
                (Action::ViewShaded, Chord::shift(Key::F5)),
                (Action::ViewLighting, Chord::ctrl(Key::F5)),
                (Action::ToggleToolTextures, Chord::ctrl_shift(Key::F2)),
                (Action::ToggleHelpers, Chord::alt(Key::O)),
                (Action::NextViewType, Chord::key(Key::Tab)),
                (Action::GoToBrush, Chord::ctrl_shift(Key::G)),
                (Action::SoundBrowser, Chord::ctrl_shift(Key::S)),
                (Action::ParticleBrowser, Chord::ctrl_shift(Key::J)),
                (Action::CheckForProblems, Chord::alt(Key::P)),
                (Action::Propper, Chord::ctrl_shift(Key::P)),
                (Action::FindEntities, Chord::ctrl_shift(Key::F)),
                (Action::Transform, Chord::ctrl(Key::M)),
                (Action::SnapToGrid, Chord::ctrl(Key::B)),
                (Action::SnapToGridIndividually, Chord::ctrl_shift(Key::B)),
                (Action::FlipHorizontal, Chord::ctrl(Key::L)),
                (Action::FlipVertical, Chord::ctrl(Key::I)),
                (Action::ToggleTextureLock, Chord::shift(Key::L)),
                (Action::ToggleGizmo, Chord::key(Key::X)),
                (Action::CycleGizmoMode, Chord::key(Key::Q)),
                (Action::ToggleGizmoSpace, Chord::ctrl(Key::J)),
                (Action::ToggleMouseLook, Chord::key(Key::Z)),
                (Action::MoveForward, Chord::key(Key::W)),
                (Action::MoveBack, Chord::key(Key::S)),
                (Action::StrafeLeft, Chord::key(Key::A)),
                (Action::StrafeRight, Chord::key(Key::D)),
                (Action::StrafeUp, Chord::key(Key::R)),
                (Action::StrafeDown, Chord::key(Key::F)),
                (Action::TurnLeft, Chord::key(Key::ArrowLeft)),
                (Action::TurnRight, Chord::key(Key::ArrowRight)),
                (Action::LookUp, Chord::key(Key::ArrowUp)),
                (Action::LookDown, Chord::key(Key::ArrowDown)),
            ],
        }
    }

    /// Every binding, in table order.
    pub fn bindings(&self) -> &[(Action, Chord)] {
        &self.bindings
    }

    /// The first chord bound to an action, for display in menus.
    pub fn chord(&self, action: Action) -> Option<Chord> {
        self.bindings
            .iter()
            .find(|(bound, _)| *bound == action)
            .map(|(_, chord)| *chord)
    }

    /// Menu label for an action's shortcut, or an empty string when it has none.
    pub fn label(&self, action: Action) -> String {
        self.chord(action).map(|chord| chord.label()).unwrap_or_default()
    }

    /// The bindings that use exactly the held modifiers, one per action, for the key hints
    /// shown while a modifier is held. Empty when no modifier is held, and movement keys
    /// are left out because they act while held rather than as shortcuts.
    pub fn hints(&self, modifiers: &Modifiers) -> Vec<(Action, Chord)> {
        if !modifiers.ctrl && !modifiers.shift && !modifiers.alt {
            return Vec::new();
        }
        let mut hints: Vec<(Action, Chord)> = Vec::new();
        for (action, chord) in &self.bindings {
            if chord.modifiers_match(modifiers)
                && !MOVEMENT_ACTIONS.contains(action)
                && !hints.iter().any(|(shown, _)| shown == action)
            {
                hints.push((*action, *chord));
            }
        }
        hints
    }

    /// Whether the action was triggered this frame, with exactly its modifiers held.
    ///
    /// The window turns the clipboard actions' keys into copy, cut and paste events, which
    /// [`clipboard_action`] reads, so this only sees those keys in synthetic input.
    pub fn pressed(&self, input: &InputState, action: Action) -> bool {
        self.bindings.iter().any(|(bound, chord)| {
            *bound == action && input.key_pressed(chord.key) && chord.triggered_by(&input.modifiers)
        })
    }

    /// Whether a movement action's key is held. Ctrl suppresses it, Alt does too unless
    /// `mouselook` is set (there Alt is crouch), and so does a key in `blocked`: one that
    /// went down as part of a shortcut such as Ctrl+S, which must not move the camera when
    /// Ctrl is let go first.
    pub fn held(&self, input: &InputState, action: Action, blocked: &HashSet<Key>, mouselook: bool) -> bool {
        (mouselook || !input.modifiers.alt)
            && !input.modifiers.ctrl
            && self
                .bindings
                .iter()
                .any(|(bound, chord)| *bound == action && input.key_down(chord.key) && !blocked.contains(&chord.key))
    }

    /// Whether an action has an Alt chord on a movement key, such as Alt+S for a larger
    /// grid. In mouselook Alt is crouch, so these chords slow the camera instead of firing.
    pub fn is_crouch_chord(&self, action: Action) -> bool {
        self.bindings
            .iter()
            .any(|(bound, chord)| *bound == action && chord.alt && !chord.ctrl && self.is_movement_key(chord.key))
    }

    /// Whether a key is bound to moving or turning the 3D camera.
    pub fn is_movement_key(&self, key: Key) -> bool {
        self.bindings
            .iter()
            .any(|(action, chord)| chord.key == key && MOVEMENT_ACTIONS.contains(action))
    }
}

/// The action a copy, cut or paste event from the window stands for, given the modifiers
/// held with it. The window sends Ctrl+Shift+C as a copy event too; it is Hammer's Carve.
pub fn clipboard_action(event: &Event, modifiers: &Modifiers) -> Option<Action> {
    match event {
        Event::Cut => Some(Action::Cut),
        Event::Copy if modifiers.ctrl && modifiers.shift => Some(Action::Carve),
        Event::Copy if !modifiers.shift => Some(Action::Copy),
        Event::Paste(_) if modifiers.ctrl && modifiers.shift => Some(Action::PasteSpecial),
        Event::Paste(_) => Some(Action::Paste),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(ctrl: bool, shift: bool, alt: bool) -> Modifiers {
        Modifiers {
            ctrl,
            shift,
            alt,
            ..Modifiers::NONE
        }
    }

    #[test]
    fn hints_list_only_chords_with_exactly_the_held_modifiers() {
        let keymap = KeyMap::hammer_plus_plus_defaults();
        let ctrl = keymap.hints(&held(true, false, false));
        assert!(ctrl.iter().any(|(action, _)| *action == Action::SaveFile));
        assert!(ctrl.iter().all(|(_, chord)| chord.ctrl && !chord.shift && !chord.alt));
        assert!(!ctrl.iter().any(|(action, _)| *action == Action::SelectAll));
        let ctrl_shift = keymap.hints(&held(true, true, false));
        assert!(ctrl_shift.iter().any(|(action, _)| *action == Action::SelectAll));
    }

    #[test]
    fn hints_are_empty_without_a_modifier_and_list_each_action_once() {
        let keymap = KeyMap::hammer_plus_plus_defaults();
        assert!(keymap.hints(&Modifiers::NONE).is_empty());
        let shift = keymap.hints(&held(false, true, false));
        let cuts = shift.iter().filter(|(action, _)| *action == Action::Cut).count();
        assert_eq!(cuts, 1);
    }

    #[test]
    fn brackets_typed_with_alt_gr_change_the_grid() {
        let bracket = Chord::key(Key::OpenBracket);
        assert!(bracket.triggered_by(&Modifiers::NONE));
        assert!(bracket.triggered_by(&held(true, false, true)));
        assert!(!bracket.triggered_by(&held(true, false, false)));
        assert!(!Chord::alt(Key::A).triggered_by(&held(true, false, true)));
    }

    #[test]
    fn q_cycles_the_gizmo_mode() {
        let keymap = KeyMap::hammer_plus_plus_defaults();
        assert_eq!(keymap.chord(Action::CycleGizmoMode), Some(Chord::key(Key::Q)));
        assert_eq!(Action::CycleGizmoMode.name(), "Cycle gizmo mode");
        assert_eq!(Action::CenterViews2D.name(), "Center views 2D");
        assert_eq!(Action::CenterView3D.name(), "Center view 3D");
    }

    #[test]
    fn p_shows_the_3d_grid() {
        let keymap = KeyMap::hammer_plus_plus_defaults();
        assert_eq!(keymap.chord(Action::ToggleShowGrid3D), Some(Chord::key(Key::P)));
        assert_eq!(Action::ToggleShowGrid3D.name(), "Toggle show grid 3D");
    }
}
