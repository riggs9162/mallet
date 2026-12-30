# Mallet architecture

Mallet is a Hammer-style editor for Source engine VMF maps, written in Rust. It aims to
match Hammer's viewports, tools and default key bindings, and to let AI agents work on
maps through a built-in MCP server.

## Crates

| Crate | Purpose |
| --- | --- |
| `mallet-kv` | Reads and writes Valve KeyValues text. Keeps every key, block and duplicate in order and writes Hammer's exact layout (tabs, CRLF). `clean_text` turns text into what a quoted string can hold, and the writer applies it to every key, value and block name. |
| `mallet-vmf` | Typed VMF model on top of `mallet-kv`, brush geometry, the edit/undo layer, Source's lighting rules (`light`), where VBSP puts a face's luxels (`lightmap`) and Source's ambient sound rules (`sound`). No UI dependencies. |
| `mallet-format` | The `.mallet` map format: the `Vmf` model as compact binary, with a checksum per section and room for the editor's own state. |
| `mallet-content` | Game content: `gameinfo.txt` search paths, VPK archives, VMT materials, VTF textures, MDL models, WAV and MP3 sounds and FGD entity classes. |
| `mallet-particles` | Source engine particle systems: reads PCF files (binary DMX) and simulates the systems in them. Knows nothing of files on disk, materials or drawing. |
| `mallet` | The editor application: window, viewports, key bindings and the MCP server. |

The icon lives in `branding/`: `make_icons.py` draws the mallet once and writes the SVG,
PNGs and the multi-size `.ico` (with a simpler drawing at 24 pixels and below). `build.rs`
embeds the `.ico` and version details in the executable on Windows; `branding.rs` gives the
window, menu bar, About window and MCP server's `serverInfo` the same picture.

## Lossless loading and saving

A VMF is parsed into `Vmf`, whose world, entities, solids and sides are typed while every
other block (`versioninfo`, `visgroups`, `connections`, `hidden`, `cordons` and so on) is kept
verbatim, as is a face's `dispinfo` until a displacement tool changes it (see
[Displacements](#displacements)). Saving writes the same structure back, so
opening and saving a map changes nothing except number formatting that parses back to the
same values. Files that are not valid UTF-8 are read byte-for-byte and written back the same
way. A face's `smoothing_groups` bitmask is written as a signed integer, as Hammer writes it,
so a face in group 32 has a negative value; reading accepts that and unsigned values alike.

The one thing saving adds is where the map was viewed from, as Hammer does: the 3D camera
goes into the active entry of the `cameras` block (other cameras are kept) and the grid
size, Snap to Grid and Show Grid into `viewsettings`. Opening a map puts the camera and grid back, in Mallet and in
Hammer. This is not an edit, so it neither dirties the map nor enters the undo history.

Mallet adds one setting of its own to `viewsettings`: `mallet3DViewTypes`, the 3D view type
of every viewport slot by its MCP name (`textured`, `shaded`, `wireframe`, `lighting`),
with `-` for a slot that shows a 2D view, as in `"lighting - - -"`. `Vmf::camera_view_types`
and `set_camera_view_types` in `view.rs` read and write it as text. It sits in an
`Other` block, so the `.mallet` format carries it without knowing it.

Saving also writes the keyvalues Hammer works out as it saves. `breakable::with_breakable_corners`
gives every `func_breakable_surf` the `lowerleft`, `lowerright`, `upperleft` and `upperright`
corners of its one face that is not nodraw, and `error` 0, or `error` 1 when it does not
have exactly one such face and 2 when that face does not have four corners. The game needs
the corners to shatter the glass pane by pane. Only the written file gets them; the open
map is not changed.

## The .mallet format

`mallet-format` writes the `Vmf` model straight to bytes, without going through KeyValues
text. Sides are fixed records: their id, plane points and texture axes are numbers (whole
numbers as zigzag varints of one to three bytes, anything else as the exact `f64`), and
every key, value, block name and material is an index into a string table that holds each
string once. Everything `Vmf` keeps verbatim is kept the same way, along with where a
side's extra items sat among its typed fields, so VMF to `.mallet` to VMF gives the same
bytes. The map section is LZ4 compressed.

A file is a signature (`89 'MALL' 0D 0A 1A`, which catches text-mode copies), a format
version and a list of sections, each tagged, sized and checksummed with CRC-32. `MAP ` holds
the map; `META` is JSON that `Document` fills in, currently the writing Mallet's version and
the text encoding the map had as a VMF, so exporting it again writes the same bytes.
Readers skip sections they do not know, and refuse a newer format version with a clear
message.

`Document::load` tells the formats apart by the signature, and `Document::save` and
`Document::export` choose by the extension. On City 17 (28.5 MB of VMF, 9,289 brushes and
9,504 entities) a release build reads the map in 119 ms against 328 ms for VMF and writes
it in 140 ms against 554 ms, and the file is 2.8 MB. `MALLET_BIG_VMF=<map> cargo test
--release -p mallet-format big -- --nocapture` measures it on any map.

The compilers read VMF only. For a `.mallet` map, `Editor::compile_context` points the
compile at `mallet_compile/<name>.vmf` beside the map (or the folder Mallet Options names).
`start_compile` takes that copy's bytes while the map is in front, so the copy is the map as
it is, saved or not, and keeps them in memory until the compile's turn. The runner thread
writes the copy just before the first step, since a running compile of the same map may
still read the old file.

`shell.rs` sets up the Windows file types from Mallet Options > Files, for the current
user only (`HKEY_CURRENT_USER\Software\Classes`, no administrator rights): `.mallet` points
at the `Mallet.Map` program id, and `Mallet.Vmf` is added to `.vmf\OpenWithProgids` so the
default program for VMF files is left alone. Both open `"<mallet.exe>" "%1"`. When Mallet
starts with a map, `handoff.rs` first offers it to a Mallet already listening on the MCP
port (`open_map` with `focus`, after `AllowSetForegroundWindow` so that copy may come to
the front) and exits if one takes it, so double-clicking maps fills tabs of one window.
Copies with their own `MALLET_MCP_PORT` stay apart.

`presence.rs` shows Mallet on the user's Discord profile through the Discord client's
local IPC pipe. A background thread owns the connection; each frame the window hands it
the wanted status (the map's name, and whether it is compiling), only sending it on when
it changes. While Discord is not running the thread retries every 15 seconds, and
turning presence off in Mallet Options clears the activity at once.

`festive.rs` draws the Christmas decorations: snow over the whole window and a garland
along the top of the viewports. Both go on layers of their own that take no input: the
snow in front of everything, the garland over the panels but behind windows and menus, so
it never crosses a dialog. Each snowflake's place is worked out from its number and the
time, so nothing is kept between frames. While they show and the window is focused, a
frame is asked for about thirty times a second; the viewports reuse their images on those
frames, so only the interface is drawn again. Whether they show is `FestiveMode` in the
interface options, and a window screenshot taken for an agent skips them.

## Edits and undo

Every change to a map is an `Edit` (`mallet_vmf::edit`). Applying an edit returns its
inverse, and `History` keeps undo and redo stacks of those inverses. The keyboard, menus and
MCP tools all go through this one path, so an edit made by an agent can be undone with
Ctrl+Z and the other way round. New editing features add `Edit` variants rather than
mutating the map directly.

`History::apply_grouped` makes the steps of a drag one undo step by keeping only the first
step's inverse. When the steps replace brushes, a brush that a later step changes first is
added to that inverse, so a paint stroke that reaches more displacements as it goes still
undoes at once.

Selecting is not an edit, so it stays out of `History`: it never dirties the map and never
moves `History::changes` or the step counts that autosave, tool batches and
`History::join_latest` rely on. `editor/selection_history.rs` keeps the selections Undo and
Redo step through beside it, one journal per map tab. A selection there is both the
selected objects and the texture tool's selected faces; faces are only put back while the
texture tool is active, since leaving it lets go of them. The window calls
`Editor::observe_selection` once a frame while no mouse button is held; when the selection
differs from the last one seen and the map has not changed since, the earlier selection
becomes a step, tagged with how many edits could be undone at that moment. A selection
that changed together with the map, as cloning, pasting and deleting change it, belongs to
that edit and adds no step. `Editor::undo` and `Editor::redo`, which Ctrl+Z and Ctrl+Y
call, compare that tag with the history's depth to take selection steps and edits in the
order they happened, and skip a step whose objects are gone. `Editor::step_history` still
steps edits only: tools rolling back their own edit and the MCP `undo` and `redo` tools
use it, and an agent working in its own view never adds selection steps.

Edits that add brushes or entities carry them with ids already assigned by
`IdAllocator`, which starts above every id in the map, including ids inside blocks kept
verbatim. Moving a brush shifts its texture offsets so textures stay locked to it, and
moves a displacement's start position with it. Resizing (`Edit::Rescale`) maps every plane
point from the old bounding box to the new one; its undo is `Edit::ReplaceSolids` holding
the original brushes, so undo is exact instead of scaling back with rounding errors.

Rotations, skews, mirrors and the editor's own resizes are `Edit::Transform`: an affine
matrix applied to every plane point (`mallet_vmf::transform`). A mirroring matrix reverses
each side's plane points so normals still point out. Texture lock carries each texture
axis through the inverse transpose of the matrix's linear part; `TextureLock::Full` also
lets the texture stretch, `Align` keeps its scale and pins it at an anchor point, and
`Off` leaves it in world space. Displacement normals, distances and offsets go through
the linear part, and coordinates within a millionth of a whole number snap to it, so a
90° turn stays on the grid. Its undo is `ReplaceSolids`, like resizing.

Hammer++ saves each face's corners next to its plane, in a `vertices_plus` block that
Mallet keeps but builds no geometry from. All of these edits, pasting and collapsing instances go
through `Side::transform`, which carries those corners along with the plane points; a
mirror also reverses their order. Edits that give faces a new shape call
`Solid::drop_saved_corners` or `Side::drop_saved_corners` instead: clipping, carving,
hollowing, merging, pushing a face and editing vertices. A new edit that reshapes a brush
has to do one or the other, or the file would hold corners that contradict its planes.
Mallet up to 0.166.0 did neither for most edits, so Check for Problems
(`ProblemKind::StaleCorners`, from `geometry::stale_corner_sides`) finds brushes with a
corner more than 0.1 units from every saved one, and its Fix drops the block.

`crates/mallet/src/transform.rs` builds the matrices for the editor's commands (around
the pivot, the selection's centre or the world origin) and turns entity `angles` by
carrying their forward and up directions through the matrix and squaring them up again,
which also handles mirrors. The pivot is a placed point, the origin of an entity selected
on its own, or the selection's centre. The 2D views preview a resize, rotation or skew
drag through `Overlay::transform`, a general matrix, so they show live in every view,
models included. `gizmo.rs` places the 3D gizmo at a fixed size on screen at the centre
of the selection (the pivot in rotate mode), hit-tests its parts in screen space with a
6-pixel margin, and turns a rotate or scale drag into a matrix: a rotation is the mouse's
angle around the gizmo's centre on screen, and stretching along an axis holds the
opposite face of the selection still. The result goes through the same commands as the
2D handles. The gizmo works along a `frame`, three axes as the columns of a matrix: the world's, or in local space (`GizmoSpace::Local`, Ctrl+J) the selection's own from `Editor::gizmo_axes` in `editor/gizmo_frame.rs`. A point entity gives its `angles`; a brush gives the three directions square to each other that most of its surface faces (`brush_axes`), named by the world axes they are nearest (`named_by_world`); objects that do not agree give the world's. `Editor::selection_extent` measures the selection's box along those axes, and the `BoxHandle`s, the scale cubes and the 3D view's edge labels all use that box, so `Change::Resize` carries a box in the frame's coordinates and `Change::matrix` turns it into a world matrix. `MalletApp::gizmo_box` caches the axes and that box by the scene's selection and geometry generations, so a large selection is measured once per change and not once per frame. In move and scale modes the gizmo also carries `BoxHandle`s: one on the middle of each of the six faces of the selection's bounds and one on each of the eight corners. A face handle follows the mouse ray along its axis, and a corner follows it on the plane across the two axes that face the view, which is the plane perpendicular to the box's axis the camera looks along most. `BoxHandle::resize` snaps the way the 2D `Handle::resize` does, the drag previews through `Remap::boxes`, and it ends in `Editor::resize_selection`, the same command the 2D handles use. On a turned box a face moves in whole grid steps from where it was, since it lies on no grid line, and the drag ends in `Editor::transform_selection` with the matrix from `Change::matrix`.

`app/block_tool.rs` runs the Block tool in the 3D views. A press picks a `WorkPlane`: the
plane across the world axis that the normal of the brush face under it points most along
(`Editor::face_under`, so faces placed by instances count and faces the view hides do not), at the face's own height when
the face is square to that axis and at the nearest grid line when it slopes, or the level
plane through the origin when the ray hits no face. The plane stays fixed for the drag.
Each frame the mouse ray meets it, the two in-plane coordinates snap to `Editor::snap_step`,
and the pending box (`Overlay::block`) spans the two corners and reaches
`Editor::block_reach` out of the plane on the side the face points: the size of the
selection, or of the last block, along that axis. The pending box carries the same
`BoxHandle`s as the selection's box, whatever the gizmo setting, dragged through `BoxDrag`.
A drag ends itself once the editor's pending box is no longer the one it showed last,
which is how Escape and a change of tool cancel it.

Pushing and pulling a face is the one 3D drag on an object that changes it.
`mallet_vmf::push::push_side` moves one side of a brush along its normal: the side's three
plane points move, every other side keeps its plane, all texture axes stay, and
`vertices_plus` is dropped. The moved plane is written through three of the face's new
corners, so corners that land on whole units are saved exactly. The result is refused when a side that had a face is left
without one, which stops the face short of closing the brush, or when the brush would leave
the map. `editor/face_push.rs` builds a `FacePush` from the face under a press
(`Editor::face_push_at`): the pressed side, the side of every other selected brush in the
same plane, and those brushes as they are. Each step (`Editor::push_faces`) rebuilds from
those originals at the total distance and applies one `Edit::ReplaceSolids` through
`History::apply_grouped`, so the drag is one undo step. Letting go carries the overlays
that lie only on moved sides along with `follow_keys` and joins that edit to the step.
`app/face_push.rs` starts the push from `select_3d`, when a Shift press on a brush that was
already selected crosses the drag threshold. It measures the mouse on a `DragPlane` fixed at
the press: through the point that was hit, along the face's normal and turned about it to
face the camera, so the mouse ray meets it at one point however far the mouse goes; a view
that looks along the normal is refused. A face square to a world axis snaps its plane to
grid lines, and a sloping one moves in steps of one grid step along the axis it faces most.
A refused step is halved back towards the last allowed one, so the face stops as far as it
can go. The faces are washed and outlined with egui while Shift is held over them or they
are dragged, and nothing is looked up on frames where there is neither.

Moves are not previewed but applied as they are dragged. Every move drag, from the gizmo or
from the selection's body in a 2D view, goes through one `TranslationPlane`
(`translation_plane.rs`): a plane fixed when the drag
starts, through the point it started on and spanned by two world axes, or in local space by two
of the gizmo's own axes (`TranslationPlane::along` and `TranslationPlane::across` take the axes).
A gizmo arrow uses its axis and the other axis most square to the view, with a
`Constraint` that drops the second; a 2D view uses its own two axes. Each frame the mouse
ray meets the plane, the two in-plane coordinates of the difference from the start are
snapped to `Editor::snap_step` (the grid, half of it with half-grid snapping, whole units
without a grid, or 1/64 while Alt is held), and `app/select_3d.rs`'s `LiveMove` applies
the change since the last frame with `move_selection`. Letting go joins those undo steps
into one with `History::join_latest`; Escape undoes them. A Shift drag clones first, and
a clone that ends where it started is taken back. A drag that starts on an object in the
3D view deliberately moves nothing.

`app/centre_drag.rs` handles a drag of the gizmo's centre. In the move mode it starts a `LiveMove` that carries a `SurfaceFollow` instead of sliding on its plane: each frame `Editor::surface_move` (`editor/seat.rs`) lands a ray on what the view shows that is not selected (`Editor::landing_in`) and returns the whole move since the drag started that sets the selection down there, from a `Seat` taken when the drag started: the box that keeps to the grid and the box that rests on the surface. `Editor::seated_shift` is the one rule for that, shared with the Entity tool's ghost and the pivot: `paste_shift` on the surface, and for something placed by a single point on a slope a second ray straight under the point. The ray does not go through the mouse but through the mouse moved by the distance on screen between the press and the selection's foot (`Seat::foot`, the middle of the side that `Editor::resting_side` finds resting on a surface), so a selection that already stands on a floor does not jump when the drag starts. In the rotate mode the drag is a `GizmoDrag` for which `places_pivot` is true: each frame `Editor::pivot_on_surface` lands the ray on anything, the selection included, and `Editor::set_pivot` takes the point; Escape puts back the pivot kept in `MalletApp::pivot_before`.

`app/hover.rs` keeps one pick per place in a 3D view: `MalletApp::hovered_at` keeps what is known of the place under an `Aim`, each part worked out when it is first asked for (`hovered_owner` picks the object), which holds the slot, the mouse position, the camera's pose, the scene's geometry and model generations, the `ViewFilter` and the pick mode, so the cursor (`select_cursor_3d`), the outline and the hints share it and nothing is picked twice. `draw_hover_3d` outlines what a click would act on with egui over the view's picture, so the mouse never makes the view render again and the outline stays out of `screenshot`: `Editor::click_outline` (`editor/hover.rs`) gives the edges of the object and of its group in Groups mode, past 1500 lines only the piece the ray meets (`Scene::first_mesh_seen`), and nothing when the outline would box the camera in, and `Editor::face_outline` gives the face the texture tool would pick. There is no pick while the camera moves, in mouselook, during a press or a drag, or over the gizmo. `app/hints.rs` writes the hint line: `MalletApp::hints_3d` gathers a `HintState` (the tool, `Doing`, `Over`, the gizmo's mode, the selection, the pending block, a following paste, mouselook, the key map) and the pure `tool_hints` turns it into `Hint`s, the most useful first, which `draw_hints` lays out on one line and drops from the end until they fit. Key names come from `KeyMap::label`, so a hint follows a rebound key; Escape and the mouse buttons are fixed.

`app/nudge_3d.rs` lets the arrow keys nudge in a 3D view when `TransformOptions::arrow_nudge_3d` is on. It runs once a frame just before `Camera3D::update`, which would otherwise turn the camera with the same keys. `owned_presses` decides per key press: an arrow that goes down while a nudge is possible joins `MalletApp::nudge_keys` and is handed to `Camera3D::block_key`, so the camera leaves it alone until it is let go, and only such keys nudge on their repeats; an arrow that went down as a turn stays the camera's, and every fresh press decides anew, so a release missed while the mouse was elsewhere cannot carry an old answer over (`Camera3D::unblock_key`). What the arrows can move is `nudgeable`, shared with the 2D nudge, whose own option is separate. `Camera3D::nudge_axes` gives the two directions: the two world axes of `TranslationPlane::facing` for the view direction, signed by the camera's right and up, so the arrows move things the way they point on screen. The step and the move are the 2D nudge's own (`nudge_step`, `arrow_directions`, `nudge_by`), so Ctrl, Shift, the Vertex tool and one undo step per press work the same in both kinds of view.

The 3D-first switch (View > 3D-First Editing, and Mallet Options > Editing) stores nothing of its own. `Editor::three_d_first` is true while `TransformOptions::gizmo`, `TransformOptions::arrow_nudge_3d` and `ViewOptions::grid_3d_new_maps` are all on, so the switch cannot disagree with its parts, whatever changed them. `Editor::set_three_d_first` sets the three and, because the 3D grid is kept per map, also sets `Editor::show_grid_3d` for the map in front and `MapState::show_grid_3d` for every background tab. `Editor::new_map` starts a map with `grid_3d_new_maps`, `Editor::show_document` uses it only for a map whose file says nothing, so an opened map keeps the grid it was saved with, and `Editor::adopt_new_map_options` gives it to the first empty map once the saved options are read at startup.

Brushes and entities are found by id through `mallet_vmf::index`: a map remembers where
each one was (`Vmf::entity_by_id`, `solid_by_id`, `solid_with_owner`, `world_solid`),
checks every remembered position before using it, looks next to it when the map has
shifted, and reads the whole map again only when that fails. Edits tell it what they add,
so an id it does not hold is absent. This keeps moving, copying, deleting or just drawing
a selection of tens of thousands of objects from reading the map once per object.

After an edit the editor does not build the scene anew. `Edit::touched` names the brushes
and entities the edit changed, added, removed, hid or showed, and `Scene::patch` brings
only their meshes up to the map: a changed mesh is replaced where it stands, a new one
goes after all others, and one that left the map leaves a hole, so every other mesh keeps
its place and its face numbers. The pictures of overlays and decals lying on or near what
changed are cut again. A `func_instance` the edit touched is placed again on its own
(`InstanceLibrary::place_some`), and what it places takes the places of its old meshes,
so moving, turning or retargeting one instance no longer builds the map and every other
instance anew. Each patch is a step in `Scene::retextures`, which the renderer
follows to redo only the chunks, edges and textures of those meshes. When an edit touches
more than a third of the scene, or too many holes have gathered, `Scene::build` runs
instead, with the meshes built on every processor core. `editor::scene_update_tests`
checks a patched scene against a built one after each kind of edit.

A patch reads the map's lights, sounds, smoke and rope ends again only when the edit could
change them. Those read named entities, brush entities and entities of their own classes,
so `Scene::read_entities` remembers every entity but the unnamed props, overlays and
decals (`read_by_none`), and an edit that touches none of the remembered ones and leaves
none of them behind skips the reads. When they are needed they run side by side on
their own threads. `MapSounds::read` lists the named entities once (`Named`) instead of
searching the map for every name a sound points at, which on a city map with a few
hundred soundscapes and ambient sounds took a second per edit, and a `light_dynamic`'s
trace measures only the brushes its line meets. A 3D drag applies an edit on every frame
it moves, so everything a patch does is paid once per frame of the drag. For the same
reason `Editor::update_scene` only tells the logic index (`logic::map_changed`) to work the
map's outputs out again when `Touched::wiring` says the edit could change them: with Show
Connections on and an entity selected, every step of a drag used to read the outputs of
every entity in the map.

`instance::candidate_paths` is the one place an instance's `file` is resolved, and it
follows VBSP's `CMapFile::DeterminePath` step for step: beside the file that holds the
instance with the extension set to `.vmf`, then below the first `maps` folder in that
file's path, then the name as written below each game instance folder. Those folders come
from `GameFs::instance_folders`: the `InstancePath` of `gameinfo.txt`
(`steam::instance_path`) below each loose folder of the game's own search paths
(`GameFs::game_loose_roots`, leaving out mounted games and add-ons the compilers do not
see). `InstanceLibrary` keeps them, set when the game is mounted, and an instance inside
another looks beside its own file only, as VBSP does. Nothing else is searched, so an
instance Mallet shows is one VBSP compiles, and one it cannot find is a Check for Problems
entry instead of a failed compile.

`instance::place` adds the instance's name to every key `instance::is_name_key` lists. VBSP
does so for each key the FGD gives a target type; Mallet places instances without the FGD,
so the list holds the keys something in Mallet looks an entity up by (`NextKey` of ropes,
`SourceEntityName`, `MainSoundscapeName`, `position0` to `position7`, and `soundscape` in
a `trigger_soundscape` only, as other classes name a soundscape with it). A new feature that
follows a name inside an instance has to add its key there.

`app/instance_browser.rs` lists the maps an instance can place. On another thread it walks
the open map's folder, its `maps` folder when that is not inside it and each game instance
folder, a few levels deep, and names each map it finds by the shortest name (down from the
map's folder, up out of it with `../`, below the `maps` folder or below an instance folder)
that `candidate_paths` leads back to that same file, so the name it writes into `file` is
one VBSP resolves the same way. A map VBSP cannot reach from the open map gets no name, and
Other map... says so rather than writing a full path, which VBSP does not take. A picked map is read on another thread, with the `parmNN` keys of its
`func_instance_parms`, then placed at the origin by `instance::place` with those defaults,
or the picked instance's own `replaceNN` values, filled in. `Editor::preview_scene` builds
a `Scene` of it with its models, decals and nested instances, and a second `Renderer3D`,
owned by the browser and dropped when it closes, draws it from an orbiting `Camera3D` in
any camera style, so the viewports' caches of the open map are never disturbed. Without
a graphics card it falls back to a wireframe drawn with the egui painter. It shares the model browser's `Pick`: the selected instances' key, or
`Editor::new_instance`, which `entity_tool_keys` gives new `func_instance` entities.

## Selection

The Selection pane's selection mode (`PickMode`) decides what a click picks, as in Hammer.
Groups, the default, picks the whole VMF group a brush or entity is in (its `groupid`),
and clicking any part of an entity selects the whole entity. Objects picks one brush, or one whole entity, even inside a group. Solids picks one brush
even inside a brush entity. Ctrl+W cycles the three modes. `Scene::pick_2d`, `pick_ray` and `owners_inside` take a
`solids` flag for Solids mode; `Editor::select_picked` expands groups in Groups mode, and
`select` keeps an entity's brushes out of the selection while the entity is selected. The
selection lives in `Editor` as a set of `Owner`s, so the window and MCP tools share it. 2D clicks pick, like Hammer, a brush's
centre × first and then its outline, preferring the smallest brush; empty space inside a
brush picks nothing. 3D clicks cast a ray against each brush's planes, skipping a brush
the camera is inside; in mouselook the ray goes through the crosshair. Props are tested
against their model's triangles, in model space through the inverse of their placement
and the tree the model sorts its triangles into for rays (`Model::ray_hit`),
so a click through a gap in a fence picks the wall behind it; only when the ray hits
nothing at all does a prop's bounding box count, so thin or hollow models can still be
picked. The texture tool uses the same test, so props block it only where they are.
Clicks in the textured and lighting views see only what the view draws: `Editor::with_sight`
builds a `Sight` from the toolbar's view filter, asking the renderer
(`Renderer3D::draws_material`) whether each material is drawn, and `Scene::pick_ray_seen`,
`pick_ray_all` and `pick_face_seen` then count a brush only where the face the ray enters
through is drawn, since faces are seen from the front only, and skip hidden editor models
and props past their fade distance. A prop's triangle met from behind counts only where
the renderer draws its back (`Renderer3D::draws_behind`), so a click goes through the back
of a one-sided face. The wireframe view sees everything, from both sides.

The 3D camera (`view3d.rs`) is a position, a pitch clamped to ±90° and an unbounded yaw.
`Camera3D::build_view_matrix` rotates by pitch about X, then yaw about Z, applied to the
camera's own axes, and translates by the negated position; the projection has the
horizontal field of view (90° by default), a near plane at 1 and the draw distance as
its far plane. Clicks unproject their pixel onto the near plane through the inverse
view-projection matrix (`build_ray`). The movement keys drive one signed velocity per
axis (forward, right and world up) that grows by the acceleration times the frame time
up to the camera speed, starts from rest when the direction reverses and is zero the
moment the keys are let go; frame times are clamped to 0.3 seconds. The right mouse
button, Space with the right button and the wheel go to the camera before any tool sees
them: holding the right button turns mouselook on once the mouse moves 2 pixels, so a
right-click that stays put still reaches the tool, and on Windows the hidden cursor is
clipped to the viewport with `ClipCursor`.

In the 3D view the Selection tool (`app/select_3d.rs`) selects on the press, with
`Scene::pick_ray_all` listing every hit along the ray nearest first; holding the button
still steps through them every half second. A press past the 2-pixel drag threshold on
the selection becomes a live move; one from empty space becomes a rubber band, whose
screen rectangle `marquee_volume` turns into the planes of the part of the view it covers
for `Scene::owners_in_volume`, which keeps the objects whose centres lie inside. Ctrl toggles, Shift adds.

Paint select (`app/paint_select.rs`) runs while Ctrl and the left button are held with the
Selection tool. Each frame it picks at points along the path the cursor took since the last
frame, every 4 pixels in 2D and every 8 in 3D, where each pick casts a ray at the whole map,
and adds what it finds through `select_picked`, or removes it when the stroke's first object
was already selected, which makes a Ctrl+click toggle. A stroke picks each object once, so
holding the cursor still does not redo the selection every frame. In 2D a stroke only starts
on an object where the press would otherwise draw a marquee, so a Ctrl drag from empty space
still draws an adding marquee, and in 3D only off the gizmo.

QuickHide (H, Ctrl+H and U) hides objects the way Hammer saves them: `Edit::SetHidden` wraps a
brush or entity in a `hidden` block where it stands, so the map keeps and saves it while the scene,
the views and the selection skip it, and unwraps it again to show it. Each hide or show is one undo
step, and `edit::hidden_ids` finds the hidden objects again.

VisGroups (`mallet_vmf::visgroup`) are stored as Hammer stores them. The map's top-level
`visgroups` block lists the groups, which may nest, and `Edit::SetVisGroups` replaces it. A world
brush or an entity names its groups with `visgroupid` keys in its `editor` block, where
`visgroupshown` and `visgroupautoshown` say whether a user group or an automatic group hides it;
`Edit::SetEditors` rewrites those blocks, for hidden objects too, without showing them. An object a
group hides is wrapped in a `hidden` block exactly like a QuickHidden one, so nothing else in the
editor needs to know about groups. The two flags tell them apart: hidden with both flags on means
QuickHide, which is why U leaves group members alone. `visgroup::change_objects` turns a list of
per-object changes (groups, flags, colour) into one batch of `SetEditors` and `SetHidden`.

Automatic groups (`AutoGroup`) are not stored. `visgroup::objects` sorts every world brush and
entity, read from `hidden` blocks too, by class name and materials: world geometry, displacements,
skybox, tool brushes and their kinds, point and brush entities, lights, nodes, triggers, details and
props. `Editor::refresh_visgroups` runs after every edit that may change the groups (`Touched::grouping`), and keeps the
panel's rows (`Editor::visgroups`): member counts and whether a group shows, is hidden or is partly
hidden, read from the members' flags. `editor/visgroups.rs` holds the operations, each one undo
step, and `app/visgroups.rs` the VisGroups pane, the Move Selection to VisGroup dialog and the
Edit VisGroups window. A group's members take its colour in the 2D views, as in Hammer.

A box dragged with the Selection tool in a 2D view selects the objects whose centre crosses
lie inside it when the mouse is let go (`Scene::owners_touching`), with the same Ctrl and Shift rules as clicks.

Paste at the cursor (`editor/clipboard.rs`) asks `Scene::landing` what the ray through the
cursor meets first, with the `Sight` of the 3D view the cursor is over, so it lands on what a
click there would pick: a brush face, those of instances included, a prop where the ray meets
its triangles (`Model::ray_face` gives the triangle's normal, turned to world space with the
inverse transpose of the prop's transform), or the box of another point entity. Overlays and
decals are left out, nodes and pictures alike. A `Landing` says whether it is a brush face:
`resting_normal` keeps a brush face's own normal, so objects on a slope stay on the grid, and
squares any other normal to the world axis it faces most, so objects rest exactly on a prop.
While a paste follows the mouse the pasted objects are still where they were pasted, so
it has `landing` pass over selected meshes, which covers everything a selected instance
places.
`Clipboard::seat_bounds` is the box that rests on the surface: brush faces, each point
entity's box or model, and for an instance its origin alone.

`Editor::landing_in` runs `Scene::landing` for a view. Besides paste, the Entity tool
(`entity_tool_click`), the sound position pick, three-point clip points (`clip_point_click`)
and the Propper origin pick take their point from it, without passing over the selection,
so every tool that sets something down in the 3D view lands on the same things. The
position pick passes over the `info_target` it is about to move, which would otherwise
climb onto its own box when picked again in the same place.

The Entity tool shows what a click would make before it is made. `editor/entity_ghost.rs`
builds that entity once for both (`Editor::point_entity`, which `create_entity` uses too)
and sets it down where the ray lands with the paste's own `paste_shift` and
`resting_normal`: a point box at the origin keeps the origin on the grid along the surface
while the entity's drawn box, from `EntityGhost::of`, rests on it. Instances, decals and
overlays rest by their origin. The ghost (`Overlay::entity_ghost`) is that entity as
`point_mesh` would draw it, and the click finishes loading the model and creates the entity
at the ghost's origin. `app/entity_ghost.rs` sets the ghost each frame as the Overlay and
Decal tools set their picture. It is worked out anew only when the aim, the camera, the map,
the model cache, the grid or the tool's class and keys change, and it is held back after a
click until the aim changes. The hover never waits for a model: `start_tool_model` starts
the load on a background thread and the ghost shows the class's box until
`take_loaded_models` brings the model. In the renderer the ghost's box and origin cross are
outline edges. `load_ghost_model` uploads a model the map does not use yet and starts its
textures, and `model_instances` adds one tinted row for it in the main pass, outside
occlusion culling; the ghost is left out of the occlusion signature, so mouse moves do not
invalidate it.

`editor/drop.rs` is Drop to Floor. Each selected object, or the selected members of a group
as one, sends rays down from just under the top of its box, at the middle and halfway to
each corner, through `landing_in` against everything that is not selected. The highest
landing is the floor and the bottom of the box goes there. The moves go into one
`Edit::Batch`, built as `move_selection` builds its own.

## Map tabs

Several maps can be open at once, one per tab. The active tab's map state (document and
undo history, scene, views, camera, selection, tool previews) lives directly in `Editor`,
so all other code only ever deals with one map; switching tabs parks that state in a
`MapState` and moves the other tab's state in. Settings, the game's materials and the GPU
renderer are shared, so textures load once for every tab. GPU caches are keyed by the
scene's generation numbers, which are unique across tabs, so a switch simply redraws.

Closing a tab with unsaved changes asks first (`MalletApp::close_dialog`), and closing
the window asks about every such tab (`app/quit.rs`). The frame that sees the close
request answers it with `ViewportCommand::CancelClose` and starts asking, one tab at a
time, each brought to the front for its question. A tab the user chooses not to save is
only remembered by its lasting id, so nothing is thrown away before the window really
closes and Cancel leaves every map as it was. Once no tab is left to ask about,
`ViewportCommand::Close` is sent and that close request is let through. Mallet then shuts
down correctly and removes its autosave marker, so maps given up this way are not offered
back at the next start.

## Maps written by other programs

`disk.rs` tells whether another program wrote an open map's file. A document's `FileNotes`
hold the `FileVersion` it stands for: the time and length of the file, and a hash of its
bytes. `Document::load` takes it before it reads the file, and `Document::save` takes it from
the temporary file before the rename, so Mallet's own saves never look like a change and a
write right after one is not missed. Autosaved copies and the VMF a compile reads are files
of their own and touch no document's notes. `InstanceLibrary` compares the same `stamp`s for
the maps instances place, and keeps its own look at them, so a map that is open in a tab and
placed as an instance in another updates in both.

A thread started with the window looks at the files every half second (`Watch::round`). It
locks the editor only to list the maps (`Editor::watched_maps`) and to hand over what it found,
so files are looked at, read and parsed without holding the window up, and it goes on while
the window is minimized. `Seen::look` decides what a look means: a changed file has to stay the
same for a second first, which joins quick writes into one reading, and on Windows it is not
read while another program still has it open for writing (`being_written`). A map the user is
dragging or looking around in waits as well.

`Editor::take_disk_version` (`editor/disk.rs`) decides what becomes of a complete reading.
The same bytes as before only bring the notes up to date. Something that is no map, or holds no
world while the open one does, is reported and left alone. A map without unsaved changes is
replaced by `Editor::replace_map`, which `Editor::reload` and the `reload_map` tool use too: it
applies `visgroup::keep_visibility` to the new map, keeps the selection for `sync_selection` to
trim, and starts the undo and selection histories over. `History::after` goes on with the
count of changes, so a leak line or portals loaded before are marked as out of date. A tab in the background gets the new
document at once and is marked `stale`, so its scene is built when it comes to the front. For a
map with unsaved changes the version is noted as `newer`, `Editor::disk_question` names the map,
and `app/disk_dialogs.rs` asks. Keeping the changes notes the version as `kept`, which ends the
question until the file changes again.

`Editor::save` compares the file with the notes itself (`Document::changed_on_disk`), so it
refuses to replace a newer version even before the thread has come to it; `Editor::save_over`
replaces it. The window turns the refusal into a question through
`Editor::ask_before_saving_over`, whose `AfterSave` says what to go on with, such as the compile
that wanted the save. MCP tools never wait for a question: `list_tabs` and `get_status` report
`on_disk`, and `save_map` and `compile_map` fail unless they pass `overwrite`.

## Autosave and crash recovery

`autosave.rs` keeps copies of maps with unsaved changes in the autosave folder, named
`<map>_autosave_<number>` with the map's own extension. `write_copy` numbers a new copy
after the map's newest, and `prune` removes the copies past the limits Mallet Options
sets: all but the newest few of each map, then the oldest of any map until the rest fit
the space allowed. Only files named that way are ever touched, so the folder may hold
other things.

A thread started with the window asks the editor every two seconds for an
`Editor::autosave_pass` (`editor/autosave.rs`). Once the time between autosaves has
passed, and no mouse button is held and mouselook is off (which puts it off for up to
thirty seconds), the pass holds a `Snapshot` of every map whose `Document::needs_backup`
says its unsaved changes are in no copy yet. `History::changes` counts every edit, undo
and redo, and a document's `Backup` remembers the count its copy was made at, so an
unchanged map is not copied twice. A snapshot is the map as `.mallet` bytes, which is
quicker to make than a copy of the map in memory: 85 ms against 100 ms on a 38 MB VMF.
The thread writes it after the editor is unlocked, turning it back into VMF text first
for a VMF map, and has the file reach the disk before renaming it into place.
`autosave_done` then records each copy on its document.

Each running Mallet keeps a marker in `sessions` in its settings folder: a `.lock` file
it holds locked with `File::try_lock`, and a `.json` list of the copies that hold unsaved
changes now, written again whenever that set changes, as after an autosave, a save or a
closed tab. The system lets go of the lock when the process ends, however it ends, so
`autosave::unfinished` finds the markers of Mallets that crashed, were killed or lost
power by taking their locks, without trusting process ids. A Mallet that shuts down
correctly removes its marker in `on_exit`. While a marker's copies are being offered its
lock stays taken, so two Mallets starting together do not both offer them, and a copy
that any marker lists is never pruned.

`app/recovery.rs` shows the offer. `Editor::restore_copy` loads a copy and gives the
document the map's own path, unsaved changes and the copy as its `Backup`, so it is
listed again at once and saving writes the map's own file. When that file was saved after the
copy, `Editor::restored_file` notes it as newer, so the save asks first.

`crash.rs` handles errors on the main thread. The panic hook writes `crash.log` and keeps
a one-line summary. `MalletApp::update` runs the frame inside `catch_unwind` while it
holds the editor's lock, so an error in the frame reaches `crash::stop` with the editor
in hand and nothing torn down yet. `Editor::rescue_maps` copies every map with unsaved
changes straight from its document, each inside its own `catch_unwind`, a native message
box names the error and the copies, and the process exits with code 101. `main` catches
errors from outside the frame the same way once they have unwound out of
`eframe::run_native`. The hook itself never ends Mallet: code that recovers from its own
panics, as the model parser does, would set it off.

`native_crash.rs` (Windows only) covers what the panic hook cannot: faults in native code,
such as access violations in a driver and stack overflows. `main` starts a watcher thread
and installs an unhandled-exception filter. The faulting thread may have no stack left,
so the filter only stores the exception pointers, wakes the watcher and waits. The
watcher writes `crash.log` with the fault code and the faulting module and offset, writes
a minidump to `crashes/` (keeping the newest five) and shows a plain `MessageBoxW`. The
filter then returns `EXCEPTION_CONTINUE_SEARCH`, so Windows Error Reporting still runs
when it is on. The editor is not touched after such a fault, so no maps are rescued; the
session marker makes the next start offer the autosave copies. Setting
`MALLET_TEST_NATIVE_CRASH` makes Mallet read a null pointer at startup to test this.

## Debug mode

`debug.rs` and the files in `debug/` hold debug mode, which is part of every build. One flag,
`debug::on()`, decides whether any of it runs. `launch.rs` reads the options and sets the flag:
an option decides first, then `MALLET_DEBUG`, then whether Mallet was started from a terminal.
A release build is a window program and gets no console, so `terminal.rs` joins the one of the
program that started it with `AttachConsole`. Output that was sent to a file stays there. A
program that joins a console also gets its events, so the same file ignores Ctrl+C and calls
`Editor::rescue_maps` before Windows ends Mallet with the terminal.

Each kind of tool is an `Area` in a file of its own: `performance.rs`, `rendering.rs`,
`geometry.rs` and `console.rs`. An area lists its overlays, windows and commands by name, and
`Debug` builds the Debug menu, `--overlays`, `--windows` and the console's `help` from those
lists, so a new tool needs no other change. Overlays get a `View`, which projects, draws lines
and writes labels the same way in a 3D and a 2D view. `render3d/debug_info.rs` answers what they
ask about the renderer; it only reads.

`log.rs` keeps the latest 2,000 entries whether debug mode is on or not, so turning it on shows
what led up to it, and prints them only while it is on. It also takes in what libraries such as
wgpu log, each different message once. `timing::scope` times a piece of work on any thread until
its result is dropped, and costs one read of the flag while debug mode is off.

## Window layout

The chrome around the viewports lives in `app/chrome.rs`, laid out like Hammer++ by
default: an icon toolbar (Phosphor icons) under the menus, the tab strip, the tool palette
on the left and the object panel on the right. Keyboard shortcuts are ignored while a text
field has focus.

The toolbar and the map tabs can sit along the top or the bottom of the window. The tool
palette can sit along its left or right side. Any of the three can be hidden. The toolbar
and the tool palette can also float over the window, in a window of their own. The menu bar
and the status bar always stay where they are. `app/panels.rs` makes the three bars movable.
Each has a grip, the six dots at the start of a bar or at the top of a panel. Dragging the
grip to the other side of the window moves it, and the edge of the viewport area lights up
where it will go. Letting go of the grip within a quarter of the window from a side docks
the toolbar or the tool palette there. Letting it go further in floats it where the grip was
let go. The map tabs do not float. Their grip docks them to the nearer edge. `Panel` is
`Toolbar`, `Tabs` or `ToolPalette`, and a `Spot` is `At(PanelPlace)` or `Floating`.
`Panel::spots` lists the spots a panel can take, `spot` and `set_spot` read and set them,
and `spot_at` gives the spot for the point where a grip is let go. A floating bar keeps the
side it was last docked on, which is where a version of Mallet without floating bars shows
it. `grip` draws the grip and handles that drag and its right-click menu. `background_menu`
opens the same menu from an empty part of the bar or panel. `panels_menu` holds the View >
Panels entries: the spots of each bar, the places of each part of the object panel, the
places of each dialog, which the Dialogs entry groups in a submenu for each kind from
`DockPane::dialog_menus`, and Reset Panels. Reset Panels puts the bars back where they
started and every part of the object panel back in the right dock, unfolded, at the starting
width, and gives every dialog its own window again. `PanelPlace` in `config.rs` is one
place. `PanelOptions` in `InterfaceOptions::panels` keeps each panel's place, and
`toolbar_floating` and `tool_palette_floating` say whether those two float. Its accessors
(`toolbar()`, `tabs()` and `tool_palette()`) fall back to the starting place when the saved
place is not one that panel can take. Mallet Options > Interface > Panels offers the same
spots. `bar_panel` and `side_panel_at` in `app/chrome.rs` return the egui panel for a place,
or `None` while the panel is hidden. `floating_bar` in `app/chrome.rs` builds the window of
a floating bar. A bar let go to float leaves its position in egui's temporary data, and
`panels::take_float_at` reads it for the window's first frame.

`MalletApp::frame` draws the menu bar, the status bar, the toolbar, the map tabs, the key
hints, the docks and the tool palette in that order, then the dialogs, all before the
viewports. `finish_docks` runs after the dialogs and before the viewports, so it sees the
windows they drew. `MalletApp::docks` draws the bottom dock first, then the two side docks
and each floating group. The bottom dock comes before the side docks, so it spans the whole
width of the window and the side docks stand on it. The status bar comes before the toolbar
and the map tabs, so it stays lowest when either sits at the bottom. The tool palette comes
after the docks, so on a shared side it sits next to the viewports.
`MalletApp::bottom_bars_top` is the top edge of the bars along the bottom, which the key
hints sit above.

The panes of the object panel are the `DockPane` values: Selection, Texture, Transform, New
objects and VisGroups. Every dialog is a pane too, with a variant each for the thirty-seven in
`DockPane::DIALOGS`; `DockPane::ALL` still holds the five parts. `is_dialog` tells a dialog
from a part, and `is_browser` picks out the six browsers. `is_wide` marks Compile, Mallet
Options and the browsers, which dock only along the bottom. `has_cross` says whether a
dialog's window has a cross, which its tab then has too. `is_question` marks the thirteen
dialogs that have no cross and are not Leak: the ones that wait for an answer. `urgency`
ranks the questions for the one in front of a group, from 5 for Unsaved changes on exit down
to 1 for the other questions, and is 0 for every other pane. `opens_centred` marks the
questions, Update Mallet and About Mallet, which open in the middle of the Mallet window.
`dialog_menus` gives the three slices of `DIALOGS` that the Dialogs submenus list, with
their names. `fills` marks the panes whose contents fill their room: the wide ones, Object
Properties, Entity Report and Map Logic. `min_width`, `places` and `docks_at` give the least
width a pane needs, the places it can be put and whether a dock can take it. Only the nine
narrow tool dialogs have a `min_width`: the width any other dialog needs is learnt when its
contents are cut off. `DockLayout` in `dock_layout.rs` says where each one is, and it is
kept in `InterfaceOptions::docks`. Its `left`, `right` and `bottom` fields hold the groups
of the three docks, `floating` holds the groups that float in windows of their own, and
`hidden` holds the parts that are not shown. A `TabGroup` is one or more panes that share a
place as tabs. Its `id` names the group, and `shown` is the index of the tab on show.
`DockSide` is `Left`, `Right` or `Bottom`: `DockSide::SIDES` lists the two side docks and
`DockSide::ALL` all three. `PanePlace` is `Docked(DockSide)`, `Floating` or `Hidden`. A
dialog in no group has its own window: `place_of` gives it `Floating`, and it is never in
`hidden`. Mallet starts with each part of the object panel in a group of its own in the
right dock, and with every dialog in its own window. `left_width` and `right_width` hold the
widths of the side docks, kept within `SIDE_PANEL_WIDTHS` in `config.rs`. `bottom_height`
holds the height of the bottom dock, kept within `BOTTOM_HEIGHTS`, and `heights` holds the
box heights of the dialogs that fill their room in a side dock, kept within `PANE_HEIGHTS`.
A pane name from a newer version reads as `DockPane::Unknown`, so settings from that version
still open. The operations are `tab_into`, `tab_before`, `stack`, `float`, `hide`,
`show_tab`, `put` for the menus, `reset`, `size` and `set_size` for a dock's size, and
`height` and `set_height` for a dialog's box.

`sanitized` puts a layout into a state Mallet can show. Every part of the object panel ends
up in exactly one place, and every pane is in at most one group. Empty groups go, every
group gets a number of its own, and the sizes come within range, including `bottom_height`
and `heights`. A part of the object panel the layout does not mention gets a group of its
own at the bottom of the right dock. For dialogs, it drops one from a side dock it is too
wide for, and it keeps only dialogs in `heights`. A dialog in no group stays in its own
window: `sanitized` never puts it in a dock, and it is never listed in `hidden`. Group
numbers are never given out twice. `next_id` only grows, `reset` keeps it, and a number
names a floating group's window and keys whether a docked group is folded. So a new floating
window never takes over the place an old one was left in. Settings from before the panes
were split are read once by `InterfaceOptions::upgrade`, which also runs `sanitized`.
`side_panel_width` sets the width of both side docks. `PanelOptions::object_panel` moves
every group to the left dock for `PanelPlace::Left`, or hides every part of the object panel
for `PanelPlace::Hidden`. Neither is written again. New places are new fields, so a version
of Mallet from before still reads the settings file.

`app/docks.rs` draws the docks. `MalletApp::docks` draws the bottom dock first, a
`TopBottomPanel` whose groups sit side by side in `ui.columns`, and only while it holds a
pane on show. Then it draws a `SidePanel` for each side dock that holds one, and an
`egui::Window` without a title bar for each floating group, all from a copy of the layout.
Each dock draws the groups that `shown_groups` finds, which are the groups with a pane on
show: a part of the object panel, or a dialog that is open. `shown_groups` also picks the
pane in front of each group. An open question with the highest `urgency` is in front, so
another tab cannot be shown over it. Of several with the same urgency, the picked tab (the
one `shown` names) is in front if it is one of them, and otherwise the first. With no open
question, the picked tab is in front, or else the first. `stacked_group` draws a group of a
side dock, with egui's `CollapsingState` for its fold arrow and the pane in front under its
names. It keeps the fold open while the pane in front is a question, so a question cannot be
folded away. `boxed_group` draws a group that fills its room, in the bottom dock or in a
floating window: its names, and under them the pane in front. A part of the object panel is
drawn in a scroll area, and a dialog reserves its room with `dialogs::reserve`. A floating
part also gets a cross that hides it. `floating_group` draws a floating group in a window of
its own through `boxed_group`. `stacked_dialog` reserves a dialog's room in a side dock: a
box of the height `heights` gives it when it fills its room, with an edge under it that
drags that height, and otherwise as much room as its contents last took. `pane_names` draws
a group's names: one name for a group with a single pane, or a tab for each. It draws them
in a child `Ui` as wide as the group, where they go on to a further row when one is full,
and a name longer than a row is cut short. A row that reached past its group would make egui
lay the dock out wider than it is drawn. A click on a name shows that pane's tab, or in a
side dock folds the group when its pane is in front already. A right-click opens the menu of
places. A dialog's name ends in a cross that closes it when `has_cross` is true, so the
questions and Leak have none. Each name's interaction id is its pane under the `dock_tab`
tag, so a drag survives the row being laid out anew. The side docks' scroll areas ignore the
wheel while the pointer is over a dialog's room (`dialogs::pointer_over_slot`), so the
dialog's own lists scroll. While the docks are drawn, a `DockFrame` collects the
`DrawnGroup`s (their rectangles, the rectangles of their names and their layers), the
rectangles of the docks, the pane being dragged and the `DockChange`s asked for, and it is
kept in `MalletApp::dock_frame` for `finish_docks`. A `DockChange` shows a pane's tab, puts
a pane in a place picked from a menu or from the cross of a floating part, folds a group,
or, as `DockChange::Close`, closes a dialog from the cross on its tab.

Letting go of a dragged pane is resolved by `drop_at` in `app/docks.rs`, which is separate
from the viewports' `Drop` in `app/viewport_move.rs`. The result is a `Drop::Tab`, a
`Drop::Stack` or a `Drop::Float`. A `Drop::Tab` names the pane that the dragged one goes
before, or the end of the group when there is none; the names are read row by row, as they
wrap. For a pane dragged by its name, a floating group counts only where its window is on
top, as `Context::layer_id_at` says, and a dock only where nothing floats over it. A pane
too wide for a side dock is not taken by one. A dialog dragged by the title bar of its own
window (`DraggedPane::window`) is taken only by a row of names or an edge band of the
viewports, so that moving a window across a dock does not dock it, and the window's own
layer is looked through. `draw_drop` shows what letting go would do while the drag lasts.
`finish_docks` runs after the dialogs, from the `DockFrame` kept in `MalletApp::dock_frame`,
because a window's drag is only known once its dialog has drawn it. It brings a docked
dialog that has just opened to the front of its group, unless an open question presses more.
It unfolds that group, applies the `DockChange`s, and then resolves the drag. On release,
the layout changes and the settings are saved. On a `Drop::Float` for a part, `finish_docks`
sets the `float_at` field of `MalletApp`, which `floating_group` uses as the new window's
`default_pos`. For a dialog it calls `dialogs::float_at`, so the dialog's own window opens
there. A window dragged by its title bar that is let go anywhere else has only moved. A side
dock scrolls when its groups are taller than the window. `dock_edge` drags a dock's size
from the edge that turns to the viewports, and a double-click on that edge returns the dock
to its starting size. The bottom dock's height is capped at 0.6 of the window's height
(`TALLEST_BOTTOM`). A side dock's width is capped at 0.6 of the window's width, or at 0.3
each when both side docks are on show, and never goes below the narrowest width a dock can
have. It is at least as wide as the widest of `min_width` and `dialogs::needed_width` of the
panes in front in it, up to that cap. For a form whose rows do not wrap, Mallet learns
`needed_width` when the contents would be cut off, and widens the dock to fit them. A dock
the user made wider can always be made narrower again. Rows in a pane's contents wrap, and
their labels truncate, so only a row that does not wrap, or a `min_width`, can force a dock
wider than the width the user chose.

`app/dialogs.rs` decides where a dockable dialog is drawn. Each dockable dialog calls
`dialogs::show(ctx, pane, title, open, configure, add_contents)` in place of
`egui::Window::new(title)`: `configure` sets the window up, and `open` is the flag its cross
clears. In no group, `show` shows that window as before, at the position it was left unless
`dialogs::float_at` gives one, and it notes in `Hosts` when the window is dragged. For a
dialog whose `opens_centred` is true, `show` gives the window a centre pivot and a default
position in the middle of the Mallet window, and sets that position on the frame the dialog
opens, so the window opens in the middle each time. These windows are not anchored, because
an anchored egui window cannot be dragged, so they can be docked by their title bar. In a
group, `show` draws the contents into the `Slot` the docks kept for the dialog: a `Ui` made
by `egui::Ui::new` on the dock's layer, clipped to the room that can be seen. It returns the
room as the response's rectangle, which the browsers use to route their keys. Without a
slot, because the tab is behind another or its group is folded, the contents are left out
and `None` comes back. A docked question whose room lies under a window, which `is_covered`
reads from `Context::layer_id_at`, is shown in its own window for as long, so it is never
asked out of sight. `show` also clears `open` when the cross of the dialog's tab was
clicked. For a dialog that takes the room it needs in a side dock, `show_docked` notes how
far its contents reached past the room. The `needed` map in `Hosts` keeps the dock width at
which they would fit, which is the dock's width plus what was lacking, and
`dialogs::needed_width` gives that width to the docks. It is learnt only from contents that
reached past their room, so widening a dock never raises it. `MalletApp::docks` tells the
host the width of the side dock showing each group's pane in front, with
`dialogs::dock_width`, so `show_docked` knows the width the contents were drawn in. Every
dialog function still runs exactly once a frame from `MalletApp::frame`, docked or not, so
what it does around its window goes on: Propper follows its job, Compile routes its tab, and
the browsers stop a sound and free their preview when they close. The docks are drawn before
the dialogs, so the two tell each other what they know through `Hosts`, which is kept in
egui's temporary data (`with_hosts`). The docks call `dialogs::begin` to say which dialogs
are in a group, and `dialogs::reserve` to keep a `Slot` for one. `dialogs::is_open` tells
whether a dialog called `show` in this frame or the one before, which is how the docks know
it is open. `dialogs::natural_height` gives how tall a dialog's contents were, and
`dialogs::close` asks a docked dialog to close, as its window's cross would.
`dialogs::float_at` says where a dialog's own window goes after it is dragged out of a dock.
`dialogs::take_news` gives the dialogs that have just opened and the window being dragged,
and it asks for another frame when a dock kept room for a dialog that has closed. The
converted call sites are `properties.rs`, `texture_tool.rs` (Face Edit and Replace
Textures), `entity_report.rs`, `problems_window.rs`, `logic_window.rs`, `cordon_window.rs`,
`leak_panel.rs`, `visgroups.rs` (Edit VisGroups and Move Selection to VisGroup),
`propper_window.rs` (Propper and Atlas preview), `compile_window.rs`, `brush_tools.rs`
(Merge Brushes, Make Hollow and Arch Properties), `chrome.rs` (Unsaved changes on close),
`entity_tools.rs` (Tie to Entity), `map_dialogs.rs` (Go to Brush Number, Go to Coordinates
and Map Information), `options/mod.rs` (Mallet Options), `paste_special.rs` (Paste Special),
`quit.rs` (Unsaved changes on exit), `disk_dialogs.rs` (Map changed on disk), `recovery.rs`
(Restore unsaved maps), `run_map.rs` (Run Map), `transform_window.rs` (Transform Dialog),
`update_window.rs` (Update Mallet), `vertex_tool.rs` (Merge vertices), `app.rs` (About Mallet),
and the six browser files:
`texture_browser.rs`, `model_browser.rs`, `sound_browser.rs`, `soundscape_browser.rs`,
`sky_browser.rs` and `instance_browser.rs`. A dialog must not use up one-shot state, such as
a flag that gives a field the keyboard focus, outside the contents it passes to `show`,
because a docked dialog's contents are not drawn on the frame it opens. The Go-to dialogs in
`map_dialogs.rs` and Move Selection to VisGroup in `visgroups.rs` take their focus flag
inside the contents for that reason.

`ViewportLayout` in `editor/layout.rs` says which viewports are on show and where. Its
`modes` hold what each of the four slots shows, also while the slot is closed. Its `panes`
hold a `Pane` tree: a `Pane` is either a `Slot` or a `Split` with an axis
(`SplitAxis::Columns` for two parts side by side, `SplitAxis::Rows` for two one above the
other), the share of the area the first part takes, and its two parts. A slot in no part
of the tree is closed. `ViewportLayout::default()` is Hammer's four views: the camera
top-left, the top view top-right, the front view bottom-left and the side view
bottom-right, meeting in the middle. `rects` and `splitters` turn the tree into viewport
rectangles and drag lines for an area. Each line keeps every viewport at least
`MIN_VIEWPORT_SIZE` across when there is room. `sanitized` falls back to the four views
for a tree that names a slot twice or names a slot that does not exist, and it keeps every
share between 0.05 and 0.95.

`Editor::layout` is the layout in use. Each frame `viewports` in `app.rs` passes the
viewport area to `Editor::set_viewport_area`, which calls `place_viewports`. That fills
`viewport_rects` with a rectangle for each slot on show. A closed slot has none, and while
a viewport is maximized, only that one has a rectangle. `slot_rect(slot)` returns the
rectangle as an `Option`. The `Editor` methods `split_viewport`, `close_viewport`,
`swap_viewports`, `dock_viewport`, `arrange_viewports` and `even_out_viewports` call the
`ViewportLayout` operations `split`, `close`, `swap`, `dock`, `arrange` and `even_out`.
When one of them makes a change, it calls `changed_layout`, which places the viewports
again and saves the layout. `reset_viewports` puts back `ViewportLayout::default()`, and
Ctrl+A (`Action::AutosizeViews`) calls `even_out_viewports`.

`Editor::save_layout` copies the layout into `InterfaceOptions::viewports` and saves the
settings, so Mallet starts with the same layout next time. It does nothing while a tool
call runs in the agent's own view. `set_settings` sets `Editor::adopt_saved_layout` when
the saved layout changes, and `viewports` takes the saved layout over at its next frame.
In the settings a slot is its number and a division is a list (`SavedPane`), so
`set_settings` replaces the whole tree. Settings written by an older version hold
`InterfaceOptions::viewport_split`, the point where the four viewports met.
`InterfaceOptions::upgrade` turns that into a layout once, when the settings are loaded,
and it is not written again. It also makes sure the saved layout can be shown.

`app/splitters.rs` adds the drag handles over the viewports, so they sit on top of them.
`viewport_splitters` builds a handle for each piece of a line and one for each point where
lines cross, from `ViewportLayout::splitters`. Each handle's id is its division and piece,
so a line keeps its handle when a crossing at its end comes or goes. A line's handles stop
short of a crossing, so the crossing handle always wins. `continuation` finds the lines
that continue a line, and `crossings` finds the points where two such lines cross a third.
Two lines that continue each other across a third, as the level lines of Hammer's four
views do, move together, and the point where they cross the third line moves all three.
The lines a drag moves are kept from its press to its release, and each move goes through
`ViewportLayout::set_line`. Holding Shift moves only the line under the pointer. A line
dragged on its own to within a few pixels of the line it could continue joins that line
again. Double-clicking a line or a crossing puts it back in the middle with
`ViewportLayout::set_share`, and a drag saves the layout when it ends.

Dragging a viewport's label onto another viewport moves it. `app/viewport_move.rs` has
`drop_at`, which says whether a drop swaps the two viewports (`Drop::Swap`) or docks the
dragged one against an edge of the other (`Drop::Dock`), and `draw_drop`, which tints the
place the dragged viewport would take. `viewport_menu` in `app.rs` returns a
`LayoutChange` (split, close, maximize, swap or dock) for the label's menu and for a drag.
`viewports` applies that change once every viewport of the frame is drawn, so no viewport
is drawn where it has just left.

The buttons drawn over a viewport (its view type label and the camera and sun buttons)
sense drags as well as clicks; a click-only widget would leave the press-and-drag to the
viewport underneath, which then selected what was behind the button. The camera and
lighting settings open in `settings_popup`, an `Area` with its own open state instead of
an egui popup, because egui keeps only one popup open at a time and opening a drop-down
inside a popup closed the popup.

The menu bar itself is drawn by `menu_bar` in `app.rs`. Its right end holds the Discord
button, which opens the `DISCORD_INVITE` link in the browser, as Help > Join the Discord
does; the About window shows the same link. The invite is a constant because it never expires; the website instead reads the
current invite from Discord's widget.

## Shared editor state

`Editor` (in `crates/mallet/src/editor.rs`) owns the open document, the wireframe scene,
the camera, the 2D views and the grid. It sits behind a mutex shared by:

- the window, which locks it once per frame to handle input and draw;
- the MCP server thread, which locks it once per tool call.

Tool calls therefore never wait for a frame. They keep working while the window is covered
or minimized, because Windows sends no repaints to a minimized window.

## Game content

`GameFs` mounts the `game` search paths of a game's `gameinfo.txt` in priority order:
loose folders, `folder/*` wildcards such as GMod's addons, and VPK archives (only their
directory trees are read up front). `|all_source_engine_paths|` and relative paths start
from the folder the game folder sits in, and when nothing is there, from the install of
the Steam app the `SteamAppId` of `gameinfo.txt` names, found through the app manifests
of the Steam libraries (`mallet_content::steam`). That is how a mod in
`steamapps/sourcemods` mounts the Half-Life 2 content of Source SDK Base 2013. The pack
step resolves archives the same way, so that content is never packed. A search path
folder that holds a `pak01_dir.vpk` gets that archive mounted after it: the engines of the
Alien Swarm branch (Alien Swarm, Lambda Wars, Left 4 Dead 2, Portal 2) load it on their
own, so `gameinfo.txt` never lists it. Next come the `sourceengine/content_*_dir.vpk`
archives Garry's Mod ships in its install, such as `content_cstrike` for Counter-Strike:
Source: the engine mounts them itself, so `gameinfo.txt` does not list them. After them
come the games Garry's Mod lists in
`cfg/mount.cfg`, each folder with every `*_dir.vpk` in it, unless Mallet Options turns
them off. Every mount belongs to a `Source` (a game VPK or folder, a mounted game, an
addon or downloads), and listings say which source each file is read from, so the texture
browser can filter by them.

A game with its addons and mounted games is a hundred or more mounts listing hundreds of
thousands of files, and a map looks thousands of files up, so lookups are kept cheap. A
mounted folder remembers which of its directories exist and is skipped without touching
the disk when it lacks the file's directory; a directory found missing is looked for
again after five seconds, so content added while Mallet runs shows up. A `folder/*`
wildcard remembers the subfolders it mounted, and the content watch thread lists its
folder every five seconds: a new subfolder, such as an addon installed while Mallet runs,
makes the editor build the game's file system again, keeping the entity classes, and drop
the models, textures and lists read from the old one. The same thread also takes the
operating system's change notifications (the `notify` crate) for the `materials`,
`models` and `scripts` folders of every loose mount, and for each mount's root so those folders are
seen when they are made. Notifications are gathered until a poll finds none new, or for
at most five seconds, then handed over as one `ContentChanges`: the changed game paths,
and whether materials or models were added or removed. Changed paths go the same way as
files read and saved again; `Editor::take_content_changes` also drops the changed models
from the model cache and the GPU. An added or removed file marks the browser's `Catalog`
stale, and it is listed again in the background while the old listing stays in view; only
the entries it lacks are forgotten and only new ones described. The sky browser lists
again the same way and drops the loaded skies whose `materials/skybox/` files changed, and
a changed script under `scripts/` whose name has `sound` in it reloads the sound scripts,
which the soundscape browser's list follows through `library_generation`. A VPK's tree is
kept as folders sorted by path, each with its files sorted by name and all names in one
string, which takes half the memory of a table of whole paths and finds a file with two
binary searches.

A folder reached by two paths, such as a mounted game listed twice, is mounted once. Each
folder's root is resolved on disk once when it is mounted and compared with the roots kept
so far; resolving every pair again took over a third of a second for a hundred folders.
Mallet mounts the game content on a thread of its own as it starts, while the window and
its graphics device are made, and `MalletApp::new` waits for that thread before it opens
the first map, so the content no longer adds to the time before the window shows.

A map's instances are placed on several threads at once (`InstanceLibrary::place_all`):
carrying every brush of a city's instance maps into the map was most of the time such a
map took to open. The maps read are shared under a lock taken only to find and read a
file, so each instance map is still read once.

`Materials` turns a material name into the texture the 3D views show: `%tooltexture`
first, then `$basetexture`, following `patch` materials.
Blends are the exception (`Properties::draws_base_texture`): `WorldVertexTransition` and
`Lightmapped_4WayBlend` materials always show `$basetexture`, and are measured by it, as
their `%tooltexture` is a picture of the finished mix for the texture browser. Valve's
shader for `WorldVertexTransition` draws the two base textures in Hammer too, the material
system reads `%tooltexture` only for the preview picture and its size, and VBSP turns such a
material on a plain brush face into `LightmappedGeneric` with `$basetexture` alone. The
engine divides texture coordinates by `GetMappingWidth`, the size of `$basetexture`, as it
draws, so that is the size that counts even though Hammer and VBSP ask for the preview
picture's. Other materials keep the stand-in, as the base texture of a monitor, for one, is
only there while the game runs. Thumbnails always go by the `%tooltexture`.

`Materials` caches what each material is and how large its texture is, read from the texture
file's header, but no pixels: the viewports keep theirs on the graphics card. A VTF keeps
its picture at many sizes, smallest first, and only its header and the sizes no bigger than
512 pixels are read from the file (`GameFs::open` reads a file a part at a time). DXT
pictures go to the graphics card as the file stores them when it can sample them, which
takes a quarter to an eighth of the memory of decoded pixels; other formats are decoded, and
a texture stored without small sizes is scaled down to fit. Materials that cannot be found
render as Hammer's pink and black checkers.

`load_model` reads a studio model's `.mdl`, `.dx90.vtx` and `.vvd` through `vmdl` with
skin 0: the first level of detail as `meshes`, and each lower one in `lods` with its switch
point. `vmdl` refuses a fixed 64-byte name with no terminating zero, which studiomdl writes
for names of 64 characters or more and the engine accepts, so `readable_name` puts a
zero at the end of the header's name and each sub-model's. `vmdl` also steps through the
sub-models of a body part in records of 144 bytes where they are 148, which left every
choice after the first without a name or meshes, so `body_parts` reads the body parts
itself and `vmdl` is given a header without any. The `.vtx` files of the Alien Swarm branch end each strip group and strip header with two more numbers, which `vmdl` would misread without end, so `vtx_layout::classic` shortens those headers first when only that layout accounts for every strip group's indices. `vmdl` builds only the first level, so `lower_lod_strips` walks the `.vtx` itself for
the others; every level indexes the same vertices. Shadow levels (negative switch points)
are left out. Each mesh's material is resolved against the
model's `$cdmaterials` folders in order, as the engine does. The parser panics on some
features it lacks, so a panic counts as a failed load; a model whose animations live in an
`.ani` file is read again with its local animations left out of the header.

A model that a `prop_door_rotating` shows takes the choice of its second body group from the
`hardware` key (`ModelVariant::hardware`) whatever `body` packs for that group, as
the game does; a missing key counts as 0, and a choice the group lacks leaves the group to
`body`. The box Carve with Prop cuts (`prop_box`) leaves the handle out, so it stays as deep
as the door.

A model that is not a static prop is drawn in a frame of the sequence it starts on
(`ModelVariant::sequence`, from `DefaultAnim`, else the `sequence` key's number, else
sequence 0), at the point `ModelVariant::cycle` gives in thousandths, from the `cycle` key.
`pose.rs` (`sequence_pose`) picks the frame from the animation's frame count, finds its
section the way `mstudioanimdesc_t::pAnim` does, and reads it straight from the `.mdl` bytes (and the `.ani` block it points at) the way the
engine's bone setup does: raw 48/64-bit quaternions and half-float positions, compressed
animation value streams scaled by each bone's `rotscale`/`posscale` and added to its base
pose, sections, the sequence's bone weights and delta flags. It chains the bones to model
space and multiplies each by its `poseToBone`; `skin` then moves every `.vvd` vertex by its
weighted bones. When no pose can be read, the older root-bone turn is used. Delta
sequences, blends beyond the first animation, bone controllers and procedural bones are
not applied. `ModelDetails::posed_by` names the sequence used.
The editor loads every model a map uses when the map opens and keeps them in a cache shared
by all tabs, with the error for each model that failed.

Models load on background threads (`model_loading.rs`), as reading a city's 500 models from
a cold disk takes ten seconds or more, and everything else about opening it half a second.
`Editor::ensure_models` starts the threads and waits 0.3 seconds (`MODELS_HOLD`), enough for
a map whose files Windows still has in memory to open complete, or up to a second for a
handful of models (`FEW_MODELS`), as an edit brings, whose sizes are used right away. The
rest arrive later:

- `ModelCache` knows which models are on their way. A prop whose model is becomes a box
  without faces that holds what it will show (`WireMesh::awaited`): the model's key, where it
  stands and what its class says. That is enough to finish it without the entity, so props in
  instances need not be placed again.
- `Editor::take_loaded_models` takes in what has arrived, each frame and before each tool
  call, and `Scene::show_models` turns the boxes into models, at most a few times a second
  and never while a drag or a paste is moving the selection. It is noted as a change to those
  meshes only (`Scene::retextures`), so the renderer keeps its cached faces.
- Each scene remembers the `ModelCache::generation` it shows, so the scene of a parked tab or
  of an agent's tab catches up when it comes to the front.
- Tools that answer with the selection's bounds load up to 64 models it waits for first, and
  with more say under `models_loading` how many are missing.
- What works out something lasting from a prop's size or shape, such as aligning, pasting,
  exporting or Propper, first calls `Editor::finish_selected_models`, which loads the models
  the selection still waits for ahead of the others.
- Changing the game or a model's files drops the loads under way: every load has a number,
  and what arrives for a key under another number is thrown away.

## Error messages

`mallet_content::plain_io_error` turns a file error into plain words with a next step and
puts the system's own text last in square brackets. It goes by the error's kind and number,
never its text, which Windows translates. `ContentError` and `DocumentError` use it when
displayed; code that formats an `io::Error` for people calls it directly.

## Entity classes

`GameData` reads FGD files, following `@include` (beside the including file, then in the
folders `GameData::load_with_includes` is given, which the editor sets to
`fgd_folders`: the game folder and the `bin` folder of each install in
`steam::tool_roots`, as Hammer finds includes in its own `bin`). An include found nowhere
is left out and listed in `GameData::missing_includes`, which Options and `set_fgds`
report, since a game such as Lambda Wars includes files it does not ship. It merges each class with its base
classes: keyvalues with types, defaults, help and choices, spawnflags, inputs and outputs,
and the `size()`, `color()`, `studio()`, `iconsprite()`, `sprite()` and `worldtext()` helpers. Base classes have their
own namespace, since `base.fgd` has both a `Light` base class and a `light` point class.
Mallet reads the game's own FGD (`default_fgd`) unless `Config::fgds` lists others: the
file `gameinfo.txt` names with `GameData`, as games of the Alien Swarm branch do, else
the one named after the game folder (such as `garrysmod.fgd`), else a known fallback,
each looked for in `fgd_folders`. `steam::tool_roots` is the game's engine roots, the
install of its `ToolsAppId`, and for a game that mounts `swarm_base` the install of Alien
Swarm, whose `bin` has the `base.fgd` and compilers such games leave out. Adding files in Options or Tools >
Add Game Data Files (`Editor::add_fgds`) seeds that list with the default FGD, so added
classes join the game's; `Editor::fgd_error` keeps the last read failure for Options to
show. The scene uses a class's
size and colour for point entities and shows its `studio()` model, such as the player
figure of `info_player_start`. New entities start with their class's defaults.

Classes that belong to the editor and to no game are written in `fgd::EDITOR_CLASSES`
and read before the game's files, so every game has them and a file that lists one
replaces it. So far that is `editor_text`, which Hammer++ reads from its own FGD.

Outputs are `Connection`s read from and written to an entity's `connections` block, and
change through the undoable `Edit::SetConnections`. A value with fields left off the end
reads with the game's defaults, and a comma separated value with too many fields keeps
the commas in its parameter, so no output is dropped by an edit. Writing keeps the
separator the map uses, and switches a block to the escape character when a field holds a
comma.

`mallet_vmf::io::TargetPattern` finds what a target reaches as the game does: entities
with a matching targetname, or with a matching classname when no name matches, with a
trailing `*` for any text; names starting with `!` are only known in game.

`logic::LogicIndex` is the map's logic worked out once: every output as a `Wire` with its
source, the entities it reaches and its `Issue`s (missing target, output or input the
FGD class lacks, parameter of the wrong type or missing, no target or input, a quotation
mark or line break). `Editor::logic` caches it until the map or the game data changes. The Outputs and
Inputs tabs, Map Logic, the Entity Report's links, Check for Problems, the connection
lines and the `get_entity`, `add_entity_outputs` and `list_connections` tools all read
it, so they agree. Targets inside an instance (the instance's name before or after a
dash) are not reported missing, and inputs every entity takes (`Kill`, `AddOutput`,
`FireUser1` and the rest) are known without the FGD listing them.

## Object Properties

Alt+Enter, Edit > Properties or a double-click opens one window for the selected entities
(the world for world brushes, and Map > Map Properties always the world). It edits every
selected entity at once and shows "(different)" where they disagree. The world's class
is fixed: `Edit::SetKey` and `Edit::RemoveKey` refuse to change it, a `world` block read
with another class is put back to `worldspawn`, and a class chosen in the window while
world brushes are selected ties those brushes to a new entity instead
(`Editor::set_class_of_targets`). Tabs: Keyvalues,
with an editor per FGD type (choices, colour pickers, target names from the map, a model
Browse... button, and for angles a compass with Up and Down) and SmartEdit, which turned
off shows every key as plain text; Outputs and Inputs (`app/properties/io.rs`), rows
from the logic index with an editor for the picked output, where several entities show
the outputs they share and an edit becomes one `Edit::Batch`; and Flags. Map > Map Logic
(`app/logic_window.rs`) lists every wire with the same rows, or draws them as a graph
(`app/logic_graph.rs`: one card to an entity, one arrow for all the wires between two
cards, columns from the longest path once arrows that point back are set aside, rows
ordered by where their neighbours are, and unconnected chains stacked), and View > Show Connections
(`app/logic_lines.rs`) draws the selection's wires in the views. Help for the hovered key shows at the bottom. Text fields commit
when they lose focus, and every change is an undoable edit; Apply commits whatever is
still being typed, as Hammer's Apply does.

A map file has no way to write a line break or a quotation mark inside a value, so
`mallet_kv::clean_text` takes them out in three places. `app/completion.rs` cleans text as
it is pasted into a field, since egui keeps the line breaks of a paste even in a
single-line field. `Editor::apply_edit` applies `Edit::cleaned`, which covers the
automation tools and typed quotation marks; undo goes past it, so it restores exactly what
the map held. The VMF writer cleans whatever is left, such as text from a map that was
opened with it. Check for Problems (`ProblemKind::UnsafeText`) reports such text in an open
map, and its Fix rewrites it with `Edit::ReplaceKeys` and `Edit::SetConnections`.

Fields that name something suggest names as they are typed: the class field, target
fields, the new key field, keys with choices or that name a class, and output and input
names. `app/completion.rs` draws the list under the field in its own foreground area, so
the window neither clips it nor grows, and builds the suggestions only for the focused
field. A press on a row is read before the field loses the focus to it, so taking a
suggestion applies once. The Entity tool's class field and the Entity Report's filters use
the same list, the report's from what the map holds (`Editor::map_classnames`, `map_keys`
and `map_values`).

Side list keyvalues (FGD type `sidelist`, such as `sides` and `sides2`) get a Pick button.
It starts a face pick (`face_pick.rs`): `Editor::face_pick` names the key, the entities and
the tab. While it is active in the tab the window shows, clicks in the 3D view go to
`face_pick_click` instead of the current tool, the gizmo and tool handles are left out, and
`refresh_face_marks` marks the listed faces in place of the texture tool's selection.
`pick_side` makes the change for every entity as one undo step; the Overlay tool's
Ctrl+click and the `pick_face` MCP tool use it too. The pick ends with Escape, the button,
closing the window, or a selection or tab change.

`position0` to `position7` of an entity that plays a soundscape get a crosshair button next
to their target name field. It starts a position pick (`position_pick.rs`), which takes
the next click in the 3D view the same way: `position_pick_click` finds the point with
`Editor::landing_in` and `place_position` adds an `info_target` there with a free targetname and sets the key
to it in one batch edit, or moves the single `info_target` the key already names. One
click ends the pick, and a face pick and a position pick never run together.

## Texturing

`mallet_vmf::texture` holds the Face Edit math, tested on its own: Hammer's world axes
(Quake's base axes, floors first), face axes that follow slopes, rotation about the face
normal, and justify and fit, all on `u = point · axis / scale + offset`. Hotspot fit
(`Side::hotspot`) reads `.rect` rectangles (`Hotspot::parse_rect_file`) and scores each one,
and its quarter turn when allowed, against the face at 0.25 units per texel, whatever
`$basetexturetransform` the material sets (it is only undone when the axes are set). With `a`
and `b` the logarithms of the width and height ratios, the score is `|a - b| + 0.25 |a + b|`, so
a rectangle of the face's proportions beats one of a nearer size that would be stretched; scores within 0.05 of the best tie and are picked between at
random. `Materials::rectangle_file` finds the file through the VMT's `%rectanglemap`,
following `patch` includes, and caches it.

The texture tool works on faces only: switching to it trades the selected brushes for their
faces, and while it is active `Editor::select` selects, adds or removes the owners' faces
(`select_owner_faces`) and leaves the brush selection empty. Outside it,
`Editor::texture_targets` falls back to every face of the selected brushes when no face is
selected, for the texture browser and MCP.

The texture tool keeps a set of selected side ids per tab; scene faces carry their side and
brush ids, so a ray picks one face through the plane it enters. Every face change replaces
the brushes involved with `Edit::ReplaceSolids`, which undoes exactly. A drag passes a group
to `History::apply_grouped`, which keeps only the first step's inverse, so the whole drag
undoes at once. Texture painting (Shift and the right button held in a 3D view, in
`app/texture_paint.rs`) picks faces along the rays between last frame's aim and this
frame's, the cursor's or in mouselook the crosshair's, and puts the current
material on each one through `Editor::paint_texture`, which leaves the face selection alone;
every face of a stroke shares one group key, so the stroke undoes as one step.

Texture changes do not change shape, so they skip the full scene rebuild: `Scene::retexture`
rebuilds only the meshes of the brushes involved and records the step in
`Scene::retextures`. The renderer keeps every chunk's triangles on the CPU; when it can
follow the recorded steps from what it last drew to the current generation, it
re-triangulates only the chunks those meshes are in. A face edit on City 17 (9,289 brushes)
takes about 10 ms instead of 250.

The texture browser lists materials with their sources on a thread, describes every VMT in
the background for the kind filters (`MaterialInfo`), and loads thumbnails on four worker
threads, newest request first, so what is on screen loads before what scrolled past.

The model browser (`app/model_browser.rs`) works the same way for `.mdl` files. Its listing
thread also collects which models have a `.phy` beside them. Which prop classes keep a model
depends on that, on the static prop flag in its `.mdl` and on the prop data in its keyvalues
(`PropTraits`), which are learned for free when its thumbnail is drawn. Only the "Static
props" and "Physics props" filters need them for models not yet seen, and then one thread
reads the start of the `.mdl` and its keyvalues (`mallet_content::prop_traits`, two short
reads) of the models the other filters let through, one after another, and stops when the
filters change: a game's files often sit on a slow disk, and reading all of them is not
worth it. The physics filter reads only the models that have a `.phy`. Thumbnails and
the preview are drawn on the CPU by `model_render.rs`, a small depth-buffered triangle
filler with perspective-correct texturing, half-Lambert lighting and alpha test and blend.
It leaves out faces seen from behind as the 3D views do, by the way their corners turn in
the picture, and works out `$selfillum` and `$EmissiveBlendEnabled` in linear light, with
their proxies as they stand when the game starts.
That keeps model pictures off the graphics card and away from the 3D views' renderer:
worker threads paint thumbnails newest request first, and one preview thread keeps the
selected model loaded and redraws it for the newest camera angle only, at a lower quality
while it is being dragged. `load_model_variant` loads a model with a chosen skin and body
groups and returns `ModelDetails` (skins, body groups, static prop flag, prop data,
sequences, the sequence it is posed in) for the preview and the
3D views; `load_model` loads the first skin with every body group.

## Clipping

`mallet_vmf::clip::split_solid` cuts a brush along a plane the way Hammer does: each half
is the brush plus one new side on the cut (the current material, aligned to the world),
minus the sides left without area. Both halves keep the brush's id and side ids; when both
are kept, the front one is renumbered and added next to the back one in the same entity, so
brush entities stay whole. Entities that list faces in `sides` (overlays, cube maps) are
pointed at the faces the cut ones became. The whole clip is one `Edit::Batch`.

Displaced faces are fitted to the cut rather than refused. Before cutting, `split_solid`
builds the `Surface` of every displaced side; after it, each displaced side of each half is
compared with its old polygon. A face the cut left whole keeps its `dispinfo` as it was. A
face left with four corners gets a new displacement from
`mallet_vmf::displacement::resample`: same power, flags and elevation, rows starting at
the corner nearest the old start, and each vertex of the new flat grid placed on the old
grid by inverse bilinear (`Surface::grid_place`), then given the position, alpha and
four-texture blend of the old triangle covering that place (`Surface::weights_at`, which
follows the diamond diagonals VBSP draws). Offsets from Subdivide are folded into the
positions. The halves of a cut sample the same places along the cut, so they meet exactly.
A face left with three or five corners makes the brush's clip fail with
`ClipError::Displacement`. Carve still refuses displacement brushes.

Carve cuts a brush along the sides of the box around the carver first and then shares what
is left inside the box between the carver's faces. The box runs along the world's axes,
except around a carver that is itself a box turned off them, which it matches (`Frame` in
`mallet-vmf/src/carve.rs`), so a turned box leaves three pieces around a doorway as a
square one does.

Carve with Props (`Editor::carve_with_props`) carves with shapes that are no brushes of the
map. Each selected prop gives the corner points of its convex shapes: the box around the
model as drawn, turned and scaled with the prop (`Editor::prop_box`), or the pieces of its
collision model. `Carver::from_points` turns a point set into a carver whose cuts take the
cut brush's own material. A brush is cut only when the model itself reaches into it: a
probe carver, the model's box drawn in by a unit, must take something out of it, so a
door standing a hair deep in its floor leaves the floor alone while padding and snapping
only widen the hole; the pieces of a collision model are drawn in towards their middles
the same way. For each brush that is cut, `through_points` stretches the shapes until
they pass right through it, unless either side lies more than 64 units away. Shapes that
already pass through the brush where it is thinnest stay as they are. A flat prop, whose
box is at least three times as far along its other edges as across, is stretched across
itself, so a door cuts the trim above it the way it cuts its wall; any other is stretched
along the direction in which the brush is thinnest, read from its faces. A box whose edges run
along the world's axes has each side moved onto the coarsest grid line within 2 units,
trying the grid and then its halves down to whole units. The pieces go through the same
loop as Carve's (`carve_brushes`), which renumbers their sides and points overlays at the
faces theirs became.

Merge Brushes (`mallet_vmf::merge`, `mallet-vmf/src/merge.rs`) merges brushes into one:
exactly when they fill a convex shape, else into their convex hull or into the groups
that do. `editor/merge.rs` holds the command and the window that asks which to use when
they do not form a convex shape.

`mallet_vmf::lightmap` also holds the displacement lightmap limit. VBSP sizes a
displacement's lightmap by its edges, not its texture axes (`CalcLuxelCoords` in the SDK's
`builddisp.cpp`): along each direction, the longer of the two opposite edges divided by the
lightmap scale, rounded down, plus one, squeezed to `MAX_DISP_LIGHTMAP_DIM_WITHOUT_BORDER`
(125). `displacement_luxels` counts them and `smallest_displacement_scale` finds the finest
whole scale that fits. `Side::fit_displacement_lightmap` raises a displaced face's scale to
that, as Hammer does; Create and Face Edit's luxel scale call it, Face Edit shows the count,
and Check for Problems reports displacements over the limit with a fix.

`crates/mallet/src/clipper.rs` holds the tool. Two-point clipping drags a line in a 2D view
and runs the plane along that view's depth, or on a brush face in a 3D view and runs it along
that face's normal; three-point clipping (C) takes three points from
the 2D views or from whatever a click lands on in the 3D view. As in Hammer, a click away from the points,
Shift+X or clicking the tool again cycles the halves kept (one side, the other, then both),
a drag away from the points draws a new line, Enter clips and Esc drops the line, then goes
back to the selection tool. The front of a two-point line is on the right of the way it was
drawn, in every 2D view. Ctrl+dragging a point moves the whole
line, and O labels the size of each kept piece in the 2D views. As in Hammer, the 2D views
draw the kept pieces in white and a two-point line in cyan between white points, with no
plane outline. The preview (kept pieces, the plane's outline and the sizes) is recomputed
only when the points, the selection or the map change, and travels in `Overlay::clip`, so
every view draws it.

A two-point line remembers where it was drawn in `Clipper::line`, a `ClipLine`: `View(Axis2D)`
for a line dragged in a 2D view, `Face(normal)` for one dragged on a brush face in a 3D view.
`Clipper::plane_points` builds the plane the same way for both, through the two points and
along `ClipLine::toward_viewer` (out of the view, or out of the face), so a line on a floor cuts
as the same line in the top view does and the front is on the right of the way the line was
drawn. `app/clip_3d.rs` runs the drag: `Editor::start_clip_line_on_face` takes the face under the
press with `Editor::face_under`, as the Block tool does, and keeps its flat normal. That lookup
goes through the view's `Sight` (`Scene::surface_seen`), so hidden tool, nodraw and sky faces let
the ray through to what shows behind them;
`Editor::drag_clip_line_on_face` meets the mouse ray with that face's whole plane and holds the
end while the ray grazes it; `snapped_on_plane` rounds the two coordinates across the normal's
main axis to `Editor::snap_step` and puts the point back on the plane, which is where the 3D
grid's lines cross. `ClipOverlay::line` lets the 3D views draw the segment, and a face line has
no `ClipOverlay::axis`, so the 2D views show its points and the plane's outline as they do for
three-point clipping.

## Overlays and decals

`mallet_vmf::overlay` holds what an `info_overlay` stores and what the compilers make of
it. `Overlay` is the quad: `BasisOrigin`, the axes `BasisU` and `BasisV` its picture runs
along, `BasisNormal`, and the corners `uv0` to `uv3` measured along the axes. The corners
take the texture coordinates (`StartU`, `StartV`), (`StartU`, `EndV`), (`EndU`, `EndV`)
and (`EndU`, `StartV`).

The game only draws an overlay whose corners run clockwise seen from in front of its
faces; one wound the other way compiles into the BSP with its faces and is then left
out. Every overlay in the maps checked (769 of them, made in Hammer or decompiled) is
wound that way. Hammer gets there with U to the picture's right and V up it, so
`U x V` is the normal, the first corner at the bottom left, and `StartV` 1 with `EndV` 0
to turn the picture the right way up. `Overlay::on_surface` builds new overlays the
same, on the directions `surface_axes` gives, which follow the game's
`R_DecalComputeBasis`: upright on walls, top to the north on floors. `shows_in_game`
tests the winding, and an overlay that fails it gets no picture in Mallet either, only
its outline.

`Overlay::pieces_on` cuts the quad to one brush face. The quad is two triangles; each is
pushed along the normal onto the face, clipped by the face's polygon, and given texture
axes that are affine in world space, so a `Piece` is drawn like any face whose
coordinates run from 0 to 1. `Overlay::transformed` carries an overlay through any affine
matrix: the normal goes through the inverse transpose, the axes are squared up again, and
the corners are measured anew from the moved quad, so resizing stretches the picture. A
mirror would reverse the winding, so after one U is turned back, the corners are
numbered in reverse and `StartU` and `EndU` trade places: the picture is mirrored and
the game still draws it. Every path that moves entities calls it: `Entity::translate` for
clones, the clipboard's paste, and `Editor::selected_overlay_edits` for moves and
`Edit::Transform`, as `Edit::SetKey` edits beside the one that moves `origin`.

Texture lock takes overlays along with the brushes under them. `Editor::riding_overlay_edits`
gets the brushes each transform moves, its matrix and its `TextureLock`, and finds the
unselected overlays whose listed faces all belong to brushes moved by the same
transform; an overlay with a face on a brush left behind stays. `overlay::follow_keys`
then follows the lock: `Off` changes nothing, `Full` is `Overlay::transformed`, and
`Align` is `Overlay::carried`, which moves the origin with the matrix and turns the
overlay onto the transformed plane but keeps its corners, so it does not stretch.
Moves, `Edit::Transform` and the per-object moves of snapping and aligning all add
these edits to their batch, so they undo with the move.

`mallet_vmf::sides` keeps face lists right across copies. `CopiedSides` records each
copied face's new id as brushes are renumbered, and `remap_entity` rewrites `sides` (and
`sides2` of `info_overlay_transition`) through it. A paste drops listed faces that were
not copied, since the map pasted into may use those ids for other faces; a clone keeps
them, since they are still the same faces.

`Scene::build` ends with `add_decals`, which gives every overlay and decal a second mesh
beside its helper model: the pieces as `SceneFace`s marked `decal`, their outline as
edges, and a thin slab around the quad for picking. A face with a displacement is cut by
`Overlay::pieces_on_surface`: the quad is cut to each drawn triangle where its vertices
lie on the flat face, and every piece is then carried with its triangle to the displaced
one, with its texture axes worked out for it. That is how the public SDK maps a point of
the base face onto a displacement (`CCoreDispInfo::DispUVToSurf`); the engine's own
overlay code is not public. So pictures are cut after `join_displacements`, which decides
the triangles drawn, and `recut_pictures` cuts them again after `retexture` reshaped a
displacement. A picture that does not lie in one plane has no slab and is picked by its
pieces. An overlay is cut to the faces its
`sides` list, found through an index of side ids built only when the map has overlays. A
decal lands on the nearest brush face within eight units that is not a tool face, takes
its size from `Editor::decal_sizes` (the texture's size times `$decalscale`, looked up
once per material) and runs on over faces in the same plane. Meshes marked `decal` are
skipped by `pick_face` and `Scene::landing`, so the texture tool and the tools that place
things on surfaces look through them.

A decal also lands on the brush faces an instance places, as it does in the compiled
map, where instances are part of the world. Those faces have no side id, so
`decal_targets` knows a brush's faces another way: a face with a material on a mesh that
is instanced and is neither a picture nor a prop. `nearest_target` finds the face for a
decal among all of them; `Scene::nearest_face`, which overlays use, keeps to the map's
own, since an overlay lists faces by id. The map's decals are cut in `Scene::build`,
before `add_instances` brings the instances' meshes, so `add_instances` ends with
`land_decals_on_instances`, which cuts again the decals within reach of an instance.
`Scene::patch` needs nothing more: a moved instance notes its old and new bounds like any
changed brush, and the decals near them are cut again against every mesh. A decal inside
an instance is still cut only against that instance's own brushes, as its part is built
as a map of its own.

The Decal tool follows the Overlay tool. `Editor::decal_aim` is a decal's node or else
the point where the ray meets a brush face, found with `Scene::surface_where`, which
counts instance faces; `decal_ghost` cuts the picture a click would place with the same
`decal_pieces` the scene uses, after `ensure_decal_size` has looked up a texture no decal
in the map uses yet, and `MalletApp::decal_tool_3d` shows it under the cursor.

The renderer treats `decal` faces as blended whatever their material says: they join the
translucent faces, sorted back to front, with texture coordinates taken as they are
instead of divided by the texture's size, lifted a sixteenth of a unit off their face.
The blended pipelines also carry a small depth bias, which scales with depth precision,
so decals do not flicker far away. They take no luxels and cast no shadows in the
lighting preview. Materials with the `DecalModulate` shader multiply what is under them
in the game; `modulate_to_blend` rewrites their pixels into a dark tint or white haze of
matching alpha, which a plain blend can show.

`crates/mallet/src/decals.rs` holds the tools. `overlay_aim` says what the Overlay tool
points at: an overlay's node, which a click selects, when `Scene::picture_node_hit` finds
the ray entering one before it meets a brush, and otherwise an `OverlaySpot`, the brush
face under the cursor with its plane. Only the boxes of entities that have a picture are
tried, so the test stays cheap on a large map. `clicked_overlay` builds the quad a click
gives on a spot, at the texture's size, and `dragged_overlay` the rectangle between the
spot and the mouse, snapped to the grid along the axes `surface_axes` gives. `place_overlay` makes either
real and lists the faces in that plane which a piece actually lands on, as
`Scene::picture_on_plane` finds them; `create_overlay`, which the MCP tool calls, builds
its quad from a point and a size and goes the same way. `move_overlay_corner` is the
corner drag: the mouse ray's hit on the overlay's plane, snapped to the grid along the
overlay's own axes, with the neighbouring corners following unless Shift asked for a free
corner; `grown_sides` adds the faces in that plane the reshaped quad newly reaches, and
each step goes through `History::apply_grouped`, so a drag is one undo step. Every step
writes `sides`, changed or not, because the first step's inverse is the whole drag's and
has to hold the list as it was.

The picture under the cursor never enters the scene, which would rebuild chunks on every
mouse move. `Editor::overlay_ghost` cuts the quad with the same `picture_on_plane` and
puts the pieces in `scene::Overlay::picture`, the tool shapes every view is drawn with.
`Renderer3D::ghost_faces` triangulates them like `decal` faces, at half opacity through
the per-vertex alpha both face shaders read, and sorts them in front of everything else
see-through; `load_ghost_texture` asks for the material's texture, which the map may not
use yet. A view without textures draws the quad's outline instead. The image of a 2D
view and the 3D views' occlusion questions leave the picture out of what they are keyed
by, since it hides nothing, so moving it redraws only the 3D views. `MalletApp::overlay_tool_3d` sets the
picture each frame it has one to show, and `viewports` takes it away when no view did.
`scene::Overlay::listed_faces` holds the outlines of the faces the selected overlay
lists, which `MalletApp::refresh_listed_faces` looks up again only when the map or the
selection changes.

## Vertex editing

`mallet_vmf::vertex::BrushMesh` holds a brush as welded corners and faces that list them,
each face remembering the side its material comes from. `build` turns a mesh back into a
brush: corners on top of each other merge, faces bent out of their plane become a fan of
triangles (the first fan that stays convex), faces left in one plane become one side again,
and each side's plane is written through three of its real corners so grid-aligned brushes
stay exact. The result is refused unless every corner is behind every face and VBSP-style
clipping of the new planes gives back the same corners. Hammer++'s `vertices_plus` is
dropped from changed sides.

A face with a displacement also remembers, as `MeshFace::start`, the corner nearest the
displacement's `startposition`, the one `Surface::new` lays the rows out from. `build`
writes that corner's new position back with `Side::set_displacement_start` and leaves the
rows alone, so the surface stretches with its face and keeps its orientation however far
the corner moves. A displacement needs a flat face with four corners, so `build` returns
`VertexError::Displacement` unless the new brush has as many displaced sides as before and
`solid_faces` gives each of them four corners, which catches a bent face cut into
triangles, a corner merged away and a face lost altogether. `split_face` refuses a
displaced face for the same reason.

`crates/mallet/src/vertex_tool.rs` keeps a mesh per selected brush, read again whenever the
brush changes outside the tool, so split faces live only in the tool until a corner on the
split moves. Selected corners and edges are remembered by position, which survives
rebuilds. A drag rebuilds from the meshes it started with on every grid step and applies
`Edit::ReplaceSolids` through `History::apply_grouped`, so the brush updates live and the
whole drag undoes at once; a refused shape is drawn red and leaves the last good one in
place, and the status bar gives the reason `build` returned. `app/vertex_tool.rs` does the
picking, the 3D drag planes and the merge question.

A step costs what the dragged brushes cost, whatever the size of the map. It goes through
`Editor::update_scene` with the edit's `Touched`, so `Scene::patch` builds only those
brushes again and the renderer keeps its buffers, as for a move. `ReplaceSolids` marks
`Touched::grouping`, which makes the patch count the map's objects and work out the
VisGroups again; a vertex step clears it unless a brush's set of materials changed, which
is all that sorts a brush into the automatic groups and happens only when a face is merged
away. The ids for new sides are read from the map once when the drag begins and each step
starts from a copy, so the same split face gets the same id at every step; the allocator is
read again when the map's change count shows that something else edited it in between.

## Displacements

`mallet_vmf::displacement` holds Hammer's displacements, tested on its own. A face's
`dispinfo` block stays verbatim in `Side::extra` until a tool changes it. `Displacement::read`
turns it into typed rows (normals, distances, offsets, offset normals, alphas, triangle tags,
allowed vertices and, when a face has them, the four-texture blend's `multiblend`,
`alphablend` and `multiblend_color` blocks), and `to_block` writes it back in Hammer's order with the keys and
blocks it does not know where they were, so an untouched displacement saves byte for byte
and an edited one as Hammer would write it.

`Surface::new` builds the surface the way VBSP's `CCoreDispInfo` does. The face's four
corners are put in VBSP's winding (clockwise seen from in front) and turned so the one
nearest `startposition` comes first. Rows run from it towards the next corner and each row
towards the corner before the start, so vertex `row * size + column` is the one a VMF's
`rowN` lists at place `column`. A vertex is its spot on the flat face, plus the face normal
times `elevation`, its normal times its distance and its offset. The diagonals of the grid
squares follow VBSP's rule (`index % 2`), which makes Source's diamond pattern, and triangles
are wound counter-clockwise seen from in front, as the renderer wants them. After every edit
`update_tags` tags triangles walkable (normal height at least 0.7) and buildable (at least
0.8), keeping the bits that force a tag.

Edits work on `Patch`es, a side's id with its data and surface. `paint` applies one `Dab`: a
centre and radius with a soft (cosine) or hard falloff, and Raise, Raise To or Smooth, on
positions along the face normal or an axis, or on alpha. A vertex moves by turning the offset
it needs into a direction and a distance that is never negative, as Hammer stores them. `sew`
finds the corners and edges patches share by welding corner positions, moves their vertices
to the average, and lays the in-between vertices of a finer edge on the coarser one.
`touches` says whether two patches' faces meet: a corner of either lies, within the weld
distance, on an edge of the other, which catches shared edges, neighbours of other sizes
and corner contacts. Select Adjacent adds the shown patches that touch a selected one.
`subdivide` takes the patches' faces as one mesh of quads joined at their corners and runs
Catmull-Clark subdivision once per power, with boundary edges as creases and lone corners
fixed, so each face becomes its displacement's vertex grid; the result goes into the offsets
and offset normals, under any painted distances. `noise` adds fractal Perlin noise read at
each vertex's flat spot, so patches still meet where they share an edge. Each octave reads
the noise turned about a skew axis and shifted by a fraction of a cell: gradient noise is
zero on its lattice, and without that a coarse displacement on the map grid put every
vertex on the lattice and rose flat by half the range.

`displacement::resample` fits a displacement onto a four-cornered face inside its old one,
or the same one, at any power: each new vertex is placed on the old grid by inverse
bilinear and takes the position, alpha and blend of the old triangle covering it. The
clipping tool uses it for cut faces and `Editor::set_displacement_power` for the Power
attribute, so a power change keeps the shape; going up keeps every old vertex exactly.

`displacement::terrain` holds the tools that treat the selection as one stretch of
terrain. `relax` is Laplacian smoothing along each face's normal: every pass moves each
vertex towards the average of its eight neighbours, and vertices on an edge two patches
share (found by the weld keys of their flat spots) average over both. Edges no other patch
shares are locked, so the selection's outer edge stays put, and the patches are sewn
afterwards. `blend_by_rule` paints a `BlendRule`: a measure (slope in degrees from the
vertex normal, or world height), a from and to range read through smoothstep, and a
strength, mixed into the alpha of a two-texture blend or the weights of a four-texture one
so that rules layer. `Displacement::reset_shape` and `reset_alpha` put a displacement back
as Create leaves it, one half at a time.

`displacement::sculpt` is Hammer's Sculpt tool, whose brush is a circle on the screen: it
takes a `project` function from world points to the screen, so it is tested without a
camera. Push weighs each vertex by how far its projection is from the brush's centre, full
out to the falloff position and falling in a straight line to the final falloff at the edge;
Carve reads a profile, sampled at even steps, at the vertex's signed distance across the
segment from the previous brush position to this one; Smooth pulls vertices towards their
neighbours' average along the direction; Blend adds to or takes from one of a vertex's four
texture weights and scales them back to a sum of 1. A `StrokeMemory` keeps how far each
vertex has moved in the stroke, which Attenuated density caps at one step's worth.

`displacement::collapsed_vertices` ports VBSP's `SetupAllowedVerts` from the Source SDK's
`disp_common.cpp`, for joined edges and Displacement Edge Collapse. `PowerInfo` rebuilds
VBSP's node tree for powers 2 to 4: each node depends on two of its parent's side vertices
and its four side vertices depend on it. Neighbours are found as `SetupEdgeNeighbors` finds them, by corners
within 0.01 units along every axis: a whole edge, half of a longer edge, or one of two
shorter edges meeting at its middle, with spans named running up or to the right. A side
vertex on an edge whose neighbour, its power shifted by the spans, lacks it, or has removed
it, is removed with everything that depends on it, and the passes repeat until nothing
changes. VBSP starts from every vertex and ignores the `allowed_verts` a map file holds, so
joining belongs in what is drawn and nothing is saved.

`Surface::leave_out` takes those vertices out of a surface. `reduced_triangles` makes the
triangles that are left as `TesselateDisplacement` in `disp_tesselate.h` does: each node of
the tree is a fan over the kept vertices around it, except in quarters covered by a child.
The vertices left out move onto those triangles, as `SnapRemainingVertsToSurface` in VBSP
moves them, and their own places are kept so that they can come back. Kept vertices never
move, so two that differ in height stay apart, as in the game. `Surface::drawn_triangles`
gives the triangles to draw and to test rays against, while `Surface::triangles` is always
the whole grid, which triangle tags are stored by.

`displacement/joined.rs` evens out the normals of vertices that several surfaces share, as
`SmoothNeighboringDispSurfNormals` in VRAD's `disp_vrad.cpp` does: `meeting_vertices` finds
the edge vertices at one place of the flat faces, and `joined_normals` averages what meets
there, again only for surfaces that changed and those beside them. `Surface::normals` stays
as it is; `Surface::joined_normal` gives the evened out one, which only `$seamless_scale`
materials are drawn with, as their texture goes by it.

`Scene::join_displacements` applies this to every displacement of the scene, those that
instances place included, after a build, a patch and a retexture. The result depends on
corners and powers alone, so it is kept with a hash of them, and painting or sculpting works
nothing out anew. A neighbour that changes without being edited itself joins the step noted in
`Scene::retextures`, so the renderer draws it again. One of which only the shared normals
changed is listed in `Retexture::joined` instead, and is drawn again only when its material
is seamless. Editing tools work on `Patch`es read
from the map, whose surfaces are never reduced.

`Editor::collapsed_vertex_points` caches the result by geometry generation for the
pink squares the window draws, and `get_displacement` reports it by vertex index.
`Editor::walkable_triangle_overlay` (`editor/walkable.rs`) caches the same way the
triangles the Walkable Displacement Triangles view tints, rated from their normals by
`tag_for`, and `app/walkable_overlay.rs` draws those near the camera that face it as one
translucent egui mesh over the 3D view, so, like the pink squares, they show through
walls.

In the scene, a brush with displacements shows only them, as VBSP turns its other faces into
nodraw. Its `SceneFace`s are the displacement faces, each carrying its `Surface`; its edges
are their triangles, which the 2D views draw as a wireframe; and it has no planes, so every
ray test (selection, the texture tool, placing entities, overlays and decals, sprite glows)
uses the triangles instead. Its mesh keeps two boxes: `bounds` holds everything drawn, for
culling and the first test of a 2D outline click, while `geometry_bounds` is the box of the
brush's own faces, which the selection box, its handles, the pivot, the centre cross, moves
and Snap to Grid use, as Hammer does. A raised or sculpted surface can reach outside it, and
moving the brush still lands its corner on the grid. The renderer draws the grid with each vertex's own normal and the
texture coordinates of its flat spot, as the game does. A blended material's `$basetexture2`
loads under the key `<material>#blend`; where alpha is painted, the triangles are drawn again
with it as a translucent layer, each vertex as opaque as its alpha, with texture coordinates
divided by the first texture's size as in the game. A `MultiBlend` material
(`MaterialFacts::four_way`) is drawn the same way with up to three layers instead, textures
2 to 4 under the keys `#blend`, `#blend3` and `#blend4`: layer `n` is as opaque as its
weight's share of the first `n` weights, so drawn in order over the first texture they give
the weighted mix. A `Lightmapped_4WayBlend` material (`MaterialFacts::four_way_mix`) has no
layers: its displacements are opaque faces that the shaders mix in one go, described under
the 3D view's materials. Layers of one displacement share a centre, and the stable back to
front
sort keeps them in order. The lighting preview lights displacements per pixel instead of from
luxels laid out on the flat face.

`editor/displacements.rs` holds the commands, which the Face Edit sheet and the MCP tools
share. They read the target faces' patches from the map, change them and write the brushes
back with `Edit::ReplaceSolids`. `Scene::retexture` then rebuilds only those brushes' meshes
and records their old bounds, so the renderer rebuilds the chunks a reshaped brush left as
well as the ones it is in. `app/displacement_tool.rs` is the Displacement tab and the 3D
view's strokes. Both tabs of the Face Edit Sheet are laid out with `app/sheet_ui.rs`: titled
cards drawn like the Options window's, rows of a muted label column and their controls,
segmented buttons and wrapped hints. The sheet is an auto-sized window holding a scroll
area capped below the screen's height; a non-resizable egui window keeps last frame's size,
so a scroll area inside one never grows, and the window's id was renamed so the size saved
by older versions is dropped. Strokes: a stroke applies the brush when the button goes down, whenever the brush has
moved a quarter of its radius, and every 60 ms while it is held still, all in one undo group.
`editor/sculpt.rs` holds the Sculpt panel's settings and `Editor::sculpt_step`, one step of a
sculpt stroke from a point of a 3D view, which works out the direction (the normal under the
brush's middle, the camera, an axis or a picked face) and, for Adaptive, the offset from the
brush's size in the world at the depth under its middle; the window and `sculpt_displacement`
both use it.

## Cordon

`mallet_vmf::cordon` reads and writes Hammer's cordons in both layouts: the older top-level
`cordon` block (`mins`, `maxs`, `active`), which holds one cordon and the switch for all of
them, and the newer `cordons` block, whose own `active` switches cordoning on for the map and
whose `cordon` children each hold a `name`, an `active` and one or more `box` blocks.
`cordons(vmf)` gives a `Cordons { enabled, list }`, where each `Cordon { name, bounds, active,
extra }` takes its first box as `bounds` and the rest as `extra`. A cordon is known by its
place in `list`. An older-layout block whose box has no volume, as Hammer writes for a cordon
that was never set, reads as no cordon. `active_boxes(vmf)` gives every box of every cordon
that is switched on, while cordons are switched on for the map, and is empty when the whole
map compiles.

`change(vmf, &[Change])` applies `Change::{Enable, Add, Remove, Set}` in order and returns one
`Edit::SetCordons` holding the whole replacement block, so a change is one undo step like any
other edit. The block keeps the older layout only when the map already has it and that layout
can hold the result, which is one cordon with Hammer's default name that is switched on;
otherwise it is written in the newer layout. Unknown keys and the other cordons are left
exactly as they were when one cordon changes, and removing the last cordon switches cordons
off.

`cordoned(vmf, material)` is the map a compile reads: a copy without the world brushes that
miss every box in `active_boxes`, the brush entities none of whose brushes reach one, and the
point entities whose origin is outside them all. It adds the brushes of `sealing_boxes`, the
six slabs around each box from `wall_boxes` less the parts inside another box, so boxes that
overlap or touch stay open to each other, with fresh ids. The cordons are switched off in the
copy, so a compiler that knows cordons does not apply them twice. It borrows the map when no
cordon is in effect. Only compiles use it: `Document::compile_copy` encodes it, and
`Editor::compile_vmf_path` sends a map with a cordon in effect to the compile folder even when
it is a VMF, since the map's own file must keep the whole map. `start_leak_check` makes its
copy the same way.

VBSP opens a `func_instance` map relative to the VMF it compiles and takes no full
path, so a copy in a folder below the map's would lose every instance.
`document::with_instances_from` gives each instance whose map exists beside the open map
a `file` that climbs back out (`../instances/door.vmf`); other instances are left for
VBSP to find through the game's instance folder. This covers `.mallet` maps too.

In the editor (`editor/cordon.rs`) `Tool::Cordon` reuses the selection's handle machinery:
`handle_box` returns `Editor::cordon_box`, the box a drag is making or else the picked
cordon's, and the `NewCordon`, `MoveCordon` and `ResizeCordon` drags mirror the Block tool's,
filling `Editor::cordon_preview` while the mouse is down and applying one edit on release in
`commit_cordon_preview`. `Editor::cordon_picked` holds the place in the list of the cordon the
tool edits, which `Editor::picked_cordon()` reads and clamps to the list. `Editor::shown_cordons`
builds the outlines: while the Cordon tool is active every cordon is shown, the picked one in
yellow, those in effect in red and the switched-off ones in dull red; otherwise only the
cordons in effect are shown, in red. `display_overlay` puts them in `Overlay.cordons`, which
all four draw paths outline; being part of the overlay, it invalidates the cached view images
by itself.

While cordons are on for the map, the scene holds no mesh for what is outside every box that
`cordon::active_boxes` gives, the same way it holds none for hidden objects, so drawing,
picking and the lighting preview need no filter of their own. Those boxes are `Scene.cordon`.
`Scene::build_within` takes them and skips world brushes that miss them all, brush entities
none of whose brushes reach one, point entities, overlays and decals whose origin is outside
them all, and `Editor::build_scene` places only the instances inside one. `Scene::patch`
applies the same test, after widening `Touched` to the brush entity of every touched brush
(`with_brush_owners`), because a brush entity is shown or left out whole. An `Edit::SetCordons`
reports no `Touched`, which makes `update_scene` build the scene anew whenever the cordons
change, also by undo.

## Compiling

`compile` turns a `Preset` (a list of `Step`s with options from a per-tool catalog,
extra arguments and, for custom steps, a program, arguments and working folder) into
`PlannedStep`s: a program to run, a program to launch, or a file to copy. Variables such
as `{bsp}` are expanded here, so the plan is plain data that tests check without running
anything. Presets live in `%APPDATA%\Mallet\compile_presets.json`. Off Windows, a Run
game step whose program is a Windows `.exe` is planned as `steam -applaunch <appid>`
instead (`compile::steam_launch`): the app id comes from the `appmanifest_*.acf` whose
`installdir` holds the program, then `steam_appid.txt`, then a short list of known games,
and `-game` becomes the bare folder name, or a `Z:` path when the game folder lies
outside the install. With `-hijack` in the arguments and a process naming the exe in `/proc`, it is
planned instead as `env STEAM_COMPAT_DATA_PATH=… [<runtime>/_v2-entry-point --verb=run --]
<proton> run <exe> …`, using the Proton build named in the prefix's `config_info` and the
runtime its `toolmanifest.vdf` requires, so the new process can reach the running game's
Wine server. Flatpak Steam installs always go through Steam.

A step that continues on error and whose tool is not found is planned as `Action::Skip`
with the reason, which the runner logs as a warning and marks skipped. A VBSPInfo step
whose program is not found is planned as `Action::Report` instead, as the Linux Tools++
have no VBSPInfo: `compile::bsp_info` reads the BSP's header and prints the compilers'
own table (objects per lump from the lump's length and the size of its records, over
the limit of `Limits::GarrysMod` or `Limits::Sdk`, picked from the game folder), the
entity count from the entity lump and the static props from the `sprp` game lump, and
returns a warning for each row over 80% full. Lumps and game lumps that BSPZip compressed
are unpacked with `lzma-rs`, since the Full preset repacks before this step. Tools are found by
`ToolKind::candidates`: the game's `bin` folders, those of the other installs in
`Editor::tool_roots`, `PATH` for the `++` names off Windows, then the folders of the tools chosen by hand (`ToolPaths::folders`), so one chosen
program finds the rest of its set. `Build::of` reads both `vbspplusplus.exe` and `vbsp++`
as Hammer++ builds. Off Windows the runner marks a program without an executable bit as
executable before starting it, and the job passes the Steam folder as `STEAM_PATH`, which
the Tools++ read to resolve app id mounts.

`CompileJob` runs a plan on its own thread. Each program runs without a console window
(below normal priority when the option is on), its stdout and stderr are read on two more
threads, and lines go into a shared `JobState` that the window, the status bar and MCP
read. Progress comes from the compilers' `0...1...2` counters. Lines that read as errors
or warnings become `Problem`s with the brush id or position they name. After VBSP, a new
`.lin` pointfile (or "leaked" in the output) marks a leak: the compile stops and the
editor reads the line into a `leak::Leak`. Cancelling kills the running program and
skips the rest. Map > Check for Leaks exports the open map, saved or not, to
`<map>_leakcheck.vmf` beside the VMF the compilers read (so instances resolve the same),
hands that copy over the same way a compile does, and goes ahead of the waiting compiles.
It runs a one-step preset of VBSP alone on the copy, using the last preset's VBSP step when
it has one; Compile Again does not remember it. When it ends, the copy's pointfile is moved
to `<map>.lin` and the copy's VMF, BSP, portal file and log are deleted.

`compile::CompileQueue` (compile/queue.rs, held as `Editor::compiles`) keeps the current
`CompileJob`, the waiting `CompileRequest`s and the ended jobs, each with an id.
`Editor::start_compile` works out everything while the map is in front (`plan`, the notes,
the environment, and the VMF copy's bytes, which stay in memory) and queues the request.
`Editor::poll_compile` deals with an ended compile once and then starts the next, so the
queue moves on with the window closed and without the map's tab needing to be open.
`JobState::file` is the map's own file; it is compared with the open map to decide where
leak lines and problem buttons act.

Map > Load Portal File reads VBSP's `<map>.prt` with `portals::PortalFile` (a `PRT1`
line, the visleaf and portal counts, then one portal a line: its point count, the two
visleaves it joins and its points) and adds every polygon edge once, as an owner-less
`WireMesh`, to the scene, the way the leak line is added; `editor::portals` keeps it per
tab and re-adds it when the scene is rebuilt. `PortalFile::busiest_areas` counts portal
centres in 512-unit cubes for the status line and the MCP report.

A Pack content step is not one program but `Action::Pack(pack::PackJob)`, which the
runner hands to `compile::pack::run` with a `pack::Host` that writes to the log and runs
BSPZip. `pack::bsp` reads the entity lump, the material names and the static and detail
props of the BSP; `pack::entities` turns entities and their outputs into the materials,
models, sounds, scripts and files they name, using the key lists in `pack/keys`;
`pack::map` adds the files that go with a map by name; `pack::assets` reads what a model,
material, particle file, soundscape or script refers to; `pack::sources` finds a file
loose in the game's content folders or unpacks it from a mounted game's VPK, and knows
which files the game itself ships, leaving out a loose file that has the same bytes as
the game's own; `pack::held` reads the files already in the BSP from the ZIP archive in its
pakfile lump, so what they refer to is followed too; and `pack::pak` follows every file to
what it needs. All of that is `pack::search`, whose `Found` lists the files with which needs
which. `pack::run` writes them as BSPZip's list, two lines per file, and runs BSPZip with
`-addlist` from its own folder with `VPROJECT` set to the game folder. Work files go to
`mallet_pack/<map>` in the temporary folder. Planning does no file work, as the plan is made
again every frame for the preview.

A Workshop add-ons step is `Action::Addons(addons::AddonJob)`. `compile::addons::run` calls
`pack::search` with `Destination::Addons`, which leaves out what the BSP holds already, takes
compressed BSPs as well (`Bsp::read` unpacks their lumps, `pack::held` their LZMA entries) and
collects the files nobody could find. `addons::division` gives each file a group: the files
the map names by the patterns in the settings, and every other by which groups reach it
through what needs what, `shared` when several do. It then fills parts below the limit with
bundles, a file nothing else needs and all it needs, starting from where the state file says
each file was. `addons::gma` writes an archive file by file and fills in the checksums at the
end; its bytes are those of `gmad create` apart from the time, which is the newest file's, so
the same content always gives the same archive. `addons::state` keeps size, checksum, time
and place of every file, so an unchanged file is not read again, and a fingerprint of each
add-on beside the one last marked as uploaded. The settings and the state lie beside the
map's own file (`Context::map_file`), not beside the VMF copy of a `.mallet` map, and a compile
inside cordons never writes them. `app::addon_buttons` draws the step's buttons.

`leak::Leak` turns VBSP's line, which runs from the void to the entity, round so it runs
the way the leak goes, finds the entity at its start and estimates the hole without the
BSP. The world brushes that seal (not displacements, and not made only of tool materials
such as clip, trigger or hint) are kept as planes and boxes, and each point looked at
casts 26 rays (along the axes and the diagonals between them) and counts those that get
past every one. An entity from which more than half escape stands outside the map. The
search samples the line every 8 units (further apart past 400 samples) until a point is
clearly outside, takes the pair of samples with the biggest rise in escaping rays (the
one nearer the void on a tie, since a room missing a whole wall lets rays out well before
the wall), and samples that stretch every 2 units to place the hole. A rise is used rather
than a threshold because a pocket of void between two wings of a map lets fewer rays out
than open void does. Sealing brushes within 64 units are listed as around the hole, and brush
entities, displacements and tool brushes within 8 units are named as things in the hole
that do not seal. The leak remembers the undo history's change count when it was loaded
and whether its file is older than the map, which makes it stale. `app::leak_panel`
draws it over the 2D and 3D views with the egui painter, after the map, so walls never
hide it, and shows the Leak panel. The line is also an ownerless scene mesh, which
offscreen renders such as MCP screenshots show and nothing can select.

`Config` is one serde struct with defaults for every field, so older `config.json` files
load. Saves write `config.json.partial` and rename it over the file, so a save cut
short leaves the old settings whole; a file that still fails to parse is copied to
`config.unreadable.json` before the defaults replace it. Tool paths left empty are found next to the game (`bin/win64` first) or, for
SourceCubemap, on `PATH` and in the usual install folders.

## Drawing

Each of the four viewport slots shows a `ViewMode`: 3D Textured, 3D Shaded Textured, 3D
Wireframe, 3D Lighting Preview, or the 2D Top, Front or Side view, switched by clicking
the slot's label. A slot the layout has closed is not drawn, and it keeps its view type
for when it is shown again.

The layout is one for all map tabs, but each tab has its own 3D view types.
`Editor::show_tab_camera_modes` runs whenever another tab comes to the front
(`bring_to_front`, `new_tab`, `close_tab`): it files the layout's `modes` in `tab_modes`
under the id of the tab that was left (`modes_tab`), and gives every slot that shows the
camera now the 3D type the new tab was left with. Slots showing a 2D view are not
touched, so which slots show the camera stays the same in every tab, and a tab with
nothing on file, such as a new one, keeps the types of the tab before it. The layout is
saved afterwards, which keeps `config.interface.viewports` equal to `Editor::layout`, as
`set_settings` expects. Nothing happens while `in_agent_view` holds: an agent's own layout
is the same in every tab. `agent_add_tab` adds its tab with `add_tab`, which leaves this
step out, because the agent's layout stands in for the window's at that moment.

The map file keeps the same types (`mallet3DViewTypes`, see the map model above).
`Editor::layout.modes` belongs to the tab being edited only when `layout_shows_tab` holds:
no agent view is running and the tab is `modes_tab`. Saving and opening go through two
functions built on that rule. `store_view` writes `tab_camera_modes`: the layout's modes
when it shows the tab, and otherwise what the window would show for the tab, worked out
from `tab_modes`. So that this also holds for the window's own tab, `with_agent_view` and
`agent_add_tab` call `keep_tab_camera_modes` before the agent's layout comes in. A map an
agent saves therefore keeps the window's types, never the agent's, and a tab with nothing
on file, or a layout without a camera viewport, leaves the setting in the file as it is.
`show_document` reads the setting with `ViewMode::from_saved_names`, which gives every
slot a 3D type (its own, or the first the map names, for a map saved from another layout),
and hands it to `set_tab_camera_modes`: `show_camera_modes` applies it at once when the
layout shows the tab, and otherwise it is filed in `tab_modes` for when the window brings
the tab to the front. A map without the setting changes nothing.

`show_document` ends with `frame_map`, which fits the 2D views to the map and puts the 3D
camera at the map's active camera. Without one, `Camera3D::go_to_origin` places it at the
origin with level angles, the same view `Camera3D::new` gives a new map.

The two textured modes share their pipelines: the view uniform
carries how strongly `facing_shade` in `render3d.wgsl` darkens faces by their normal,
which is zero for 3D Textured and `view.shade_strength` for 3D Shaded Textured.
`MalletApp::pace_frame` holds each frame back to the frame rate limit (`view.fps_limit`)
before the editor is locked, so tool calls do not wait with it. 3D slots share the one
camera; 2D slots showing the same view share its pan and zoom. MCP tools name viewports
`camera`, `top`, `front` and `side` and act on the first slot showing that view, which
means the first one on show.

The viewports on show are drawn by `Renderer3D` with wgpu, using the device eframe already
created, into their own offscreen images. The window shows those images through egui, and
MCP screenshots read the same images back, so they match and work while the window is
minimized. egui only draws the light overlays on top: labels, handle squares, the marquee
and the net graph. The CPU drawing code behind the `Canvas` trait (egui painter or
tiny-skia image) remains as the fallback when no GPU renderer exists yet.

Geometry is cached on the GPU and rebuilt only when the scene's `geometry_generation`
changes, never for selection changes or camera moves:

- The camera's faces are fanned into triangles with Source's texture coordinates
  (`point · axis / scale + offset`, divided by the texture size) and their normal, shaded
  by direction in the shader like Hammer's textured mode, and grouped into chunks. Each frame, chunks whose
  bounds are outside the view frustum are skipped. Faces are one-sided, wound
  counter-clockwise from outside with back faces culled, so brushes look solid from
  outside and open from inside, as in Hammer.
- Props are drawn one-sided too, as the game draws them. The model files wind their
  triangles clockwise seen from the front and the parser turns them round, so a
  `ModelMesh` is wound counter-clockwise like a brush face; nothing places a model
  mirrored. Every way of drawing props has a pair of pipelines (`ModelPipelines`): one
  that culls back faces, and one that does not for materials with
  `Material::two_sided`. That is set by `$nocull`, also from a `patch`, and for the
  `Sprite`, `SpriteCard` and `EyeGlint` shaders, which switch culling off themselves in
  the Source SDK. A frame draws the one-sided meshes of every model first and then the
  two-sided ones, so it changes pipelines once. The lighting preview's depth pass splits
  them the same way; if it did not, the back of a one-sided face would hide what is
  behind it without being drawn. The sight lines of glow sprites go through such backs
  as well. `ViewOptions::one_sided_props` (Options > Viewports > One-sided props, on at
  first) turns this off. The selection's glow still marks the whole model, and shadow
  maps still draw both sides, because VRAD's rays stop at a triangle from either side.
- VMT keys with a condition, such as `srgb?$alpha` or `!hdr?$envmaptint`, are settled
  before a material is read (`settle_conditions`), as the material system settles them on
  a PC with a modern graphics card: sRGB blending, HDR and the highest GPU level hold,
  console and unknown conditions do not, and a key whose condition holds replaces the
  plain one. The keys of a fallback block named for DirectX levels, such as `>=dx90_20b`,
  replace the material's own when the highest level is among them, so a material that
  only names its `$basetexture` there still has one.
- Models multiply their texture by their material's `$color2` (and `$color`), read as a
  colour on screen, in the textured view and the lighting preview alike; with
  `$blendtintbybasealpha` only as far as the texture's alpha says. The colour is part of
  the material uniform, which the model shaders read. A `$selfillum` material with a
  `$selfillummask` glows where the mask is bright, unless it has a bump map and no
  `$phong`, whose engine shader never reads the mask; the mask is the
  seventh binding of the material's bind group. `$selfillumfresnel` packs
  `$selfillumfresnelminmaxexp` as the engine does and scales the glow by the angle the
  surface is seen at. `$selfillum_envmapmask_alpha` binds `$envmapmask` there instead and
  takes eight times its alpha (`GlowMask`). A material that names no mask glows only when
  the header of its base texture says that it has alpha (`MaterialLoader::look`), as the
  engine's shaders decide it.
  `self_illum.wgsl` holds the sums for both 3D shaders: the lighting preview puts the glow
  in place of the light, and the textured one puts it in place of the shading, on models.
- `$EmissiveBlendEnabled` is a pass of its own (`emissive.rs`), as the game's
  `emissive_scroll_blended_pass` is: `VertexLitGeneric` and `EyeRefract` materials have a
  second bind group with their three textures, and once a view's opaque props are drawn,
  or right after a see-through one, the meshes with such a material are drawn again at the
  same depth and their light is added. It takes no light, no fog and no `$color2`, and goes
  through the lighting preview's exposure and tone mapping. A strength of 0, which is what
  the shader takes when the key is left out, skips the pass. The scroll runs on
  `$time` when a proxy sets it and else on the renderer's clock, and keeps the view drawing
  only when `$EmissiveBlendTexture` is more than one colour. Materials without the pass
  carry none of it: neither shader nor bind group knows about it.
- `VolumeClouds` materials have pipelines of their own (`clouds.rs`), which draw a model's
  meshes in the place of its texture among the see-through props. `clouds.wgsl` follows
  `volume_clouds_ps2x.fxc`: ten layers of three pictures, moved along the line of sight and
  turning by `$time`. Models carry no tangents, so the shader works out the directions of the
  texture coordinates from their change across the screen. `cloud_color` in `model_render.rs`
  draws the same for the model browser. On brushes such a material shows its first texture.
- `mallet_vmf::scalable::SpawnScales` holds what `OnMapSpawn` and `OnNewGame` outputs of
  `logic_auto` entities do to each `prop_scalable` within the first second, along the world's
  axes as `C_PropScalable` applies it. The scene is built anew when an edit changes that.
  Instances are read each on their own, so a `logic_auto` outside one does not reach into it.
- `$detail` textures are the sixth binding of the material's bind group. Both fragment
  shaders run the engine's `TextureCombine` for `$detailblendmode` 0 to 9 in `detailed`,
  on coordinates scaled by `$detailscale`; mode 0's texture is uploaded as plain numbers
  and the others as colours, as the engine samples them. Modes 5 and 6 are added after
  lighting. `WorldTwoTextureBlend` is drawn as mode 2 at full strength.
- A blend's second texture is read at the first one's coordinates, `$basetexturetransform`
  and its proxies included, and has the same `$detail` pattern over it, as the engine lays
  that over the finished mix (`MaterialLoader::load_blend_maps`, `MaterialFacts::blend_layer`).
  It carries its `$blendmodulatetexture` in the seventh binding;
  `blend_edge` turns a displacement vertex's blend share into the engine's
  `smoothstep(g - r, g + r, share)`.
- `Lightmapped_4WayBlend` is mixed by `render3d/four_way.wgsl`, which is added to the end of
  both `render3d.wgsl` and `lit.wgsl`. `mallet_content::FourWayMix` holds the material's
  keys and explains the formula, which was read from the game's pixel shader
  `lightmapped_4wayblend_ps20b`; the values for keys left out come from the shader's
  `InitParams` in `stdshader_dx9.dll`. The four painted weights are a byte each in
  `FaceVertex::weights`, and zero on every other face, which shows the first texture alone.
  Textures 2 to 4 and `$bumpmap2` load with the material and take the fifth, seventh, eighth
  and ninth bindings of a bind group of its own (`GpuTexture::four_way`), so the lighting
  preview reads 16 textures for these faces, the most wgpu promises by default.
  `FacePipelines` holds two pipelines for each way faces are drawn, one of them with an
  entry point of its own for these materials, so that every other face runs a shader and
  sets a bind group without any of this. A texture that does not load gets a blend range no
  weight reaches. The first texture is always `$basetexture`, even with a `%tooltexture`, as
  the mix reads its brightness. All three camera views apply the mixed normal once,
  after the layer weights have flattened or combined the two maps.
  `FourWayMix::mixed` is the same formula on the processor, for Propper's atlas; a change to
  one belongs in the other.
- `$seamless_scale` is drawn by `render3d/seamless.wgsl`, also added to the end of both
  shaders, after `GetBaseTextureAndNormal` in the Source SDK's
  `common_lightmappedgeneric_fxc.h` (its PC branch) and `lightmappedgeneric_vs20.fxc`. Each
  texture is read three times, at the point's `zy`, `xz` and `xy` in the map times the
  scale, and weighted by the squares of the normal, which are worked out at the vertices.
  `Material::seamless` holds the scale for the three shaders that work this way:
  `LightmappedGeneric`, `WorldVertexTransition` and `Lightmapped_4WayBlend`, whose compiled
  shaders in Garry's Mod were checked to do the same. The base textures and `$bumpmap` are
  laid on so, the textures of a four-texture mix times their `$textureN_uvscale`. The normal
  map still tilts the surface along the texture axes of the face. `$blendmodulatetexture` and
  `$envmapmask` keep to those axes, `$bumpmap2` of a four-texture mix is read at one place
  alone, and `$basetexturetransform` and `$detail` have no effect. `WorldTwoTextureBlend`
  also takes the key, but its pixel shader only reads the texture from above. Its faces and
  models with `$seamless_base` or `$seamless_detail` are drawn as if they had no key.
  `FacePipelines` has pipelines of its own for these materials, with and without four
  textures. Shadows of alpha-tested faces, Propper's atlas and glTF export still read the
  texture along the axes of the face.
- Propper's atlas (`editor/propper/atlas.rs`) paints displacements from the textures
  themselves. Two-texture blends fade by the vertex alpha between the colours as they are
  stored. A material with a `FourWayMix` is mixed by `Surface::weights` instead, in linear
  light with the exact sRGB curve (`srgb.rs`), as graphics cards read it. Each of its textures
  is read at the coordinates its `$textureN_uvscale` gives and from a mip level picked for its
  own size and scale. Those levels come from the texture's file and are not made from the
  largest one, as averaging stored colours darkens them, and the mix goes by brightness.
  Without an atlas a model gets the material with its shader renamed, and
  `convert_material` drops the keys of the other textures, which a model's shader does not
  read. `gltf_export.rs` writes the first texture alone for every blend.
- Water has a pass of its own (`render3d/water.rs`, `water.wgsl`), ported from the Source
  SDK's `water.cpp`, `water_ps2x_helper.h` and `WaterCheap_ps2x.fxc`. `mallet_content::Water`
  (`water.rs`) holds what `SHADER_DRAW` decides for a material: whether it reflects and
  refracts, and whether the cheap shader draws alone or over the refraction. Only materials
  whose shader is `Water` count; the `LightmappedGeneric` stand-ins for old cards are drawn
  as what they are. `$fogcolor` and most tints are screen colours and become light as they are
  read; the cheap reflection's tint is not, as in the SDK. The drawn texture is the normal
  map, uploaded as numbers, and its numbers take the rows a four-texture mix would have.
  Every other pass leaves water out (`Renderer3D::is_water`). When some is in view,
  `render` draws what lies under the surface first, see-through faces too, and copies the
  colour and depth of the view. The copy stands in for the engine's refraction picture, and
  the depth gives `CalcWaterFogAlpha` what the engine keeps in that picture's alpha.
  See-through faces are split by their lowest point, as a terrain tile can straddle the shore.
  `MirroredView` mirrors the camera matrix at the nearest surface, flips the picture so the
  winding stays, and lays the near plane into the surface instead of using a clip plane.
  Water at another height, and cheap water, read that picture by direction as a cubemap is
  read. As in the engine the mirror shows the 2D skybox alone, and props only with
  `$reflectentities` or when
  `ViewOptions::water_reflections` asks for all. Water writes depth, so occlusion culling
  asks against the copied depth instead: what is under water must not count as hidden. Water
  keeps a view redrawing only while it is in sight. It casts no shadow and stops no bounced
  light. The 3D skybox's water mirrors the 2D sky alone.
- `Refract` materials without a base texture are given a flat picture of their
  `$refracttint` and blended faintly, and are no longer taken for water. `Modulate`
  materials become alpha blends as `DecalModulate` ones do, with white as the clear colour
  unless `$mod2x` is set.
- Material proxies play in both 3D views. `mallet_content::Motion` reads a VMT's
  `Proxies` into steps over variable slots and runs those that time alone drives:
  `Sine`, `LinearRamp`, `CurrentTime`, the arithmetic ones, `Equals`, `Clamp`, `Abs`,
  `Frac`, `TextureScroll` and `TextureTransform`. A variable that a skipped proxy would
  have written is unknown, and so is everything worked out from it; a material value
  that ends up unknown is left as the VMT set it. Each frame
  `Renderer3D::animate_materials` asks it for `$basetexturetransform`,
  `$texture2transform`, `$alpha`, `$color` and `$selfillumtint` and writes them into the
  material uniform (what drives an emissive blend goes into that pass's own): two 2 by 2 matrices and their offsets, which the vertex shaders apply
  to the texture coordinates, and a pulse the fragment shaders multiply by. A material
  whose proxies drive its base transform leaves the static one out of its faces'
  coordinates. `AnimatedTexture` on `$basetexture` becomes a frame rate;
  the loading threads read up to 64 frames of the texture, each gets a bind group that
  shares the material's uniform, and the same pass makes the current one the material's
  bind group. While such a material is loaded the 3D views redraw as they do for
  animated sprites.
- `UnlitTwoTexture` materials multiply their base texture by `$texture2`, which takes the
  place of the gloss mask in the material's bind group and is read at its own
  coordinates, moved by the uniform's second matrix. A material shown by a `%tooltexture`
  that stands in for its base texture keeps to that one texture and runs no proxies.
- Materials carry their alpha mode from the VMT: `$alphatest` faces are cut out in the
  shader at `$alphatestreference`, and `$translucent` faces (or `$alpha` below 1) are kept
  out of the chunks, sorted back to front each frame and blended without writing depth.
  The map's own translucent faces, blend layers included, are uploaded once into
  `StaticFaces::translucent_buffer` whenever the faces are built, each remembering its range
  (`TranslucentFace::uploaded`); a frame sorts them and draws those ranges
  (`TranslucentDraw::Uploaded`). Only faces made for the frame, the selection's tinted copy
  and sprites, are copied into a per-frame buffer. A city of blended displacements has
  hundreds of thousands of layer vertices, and copying them every frame cost over 20 ms.
  The faces are kept chunk by chunk (`StaticFaces::translucent_cells`), so a frame skips
  those of chunks that are out of view without looking at each face, and those of chunks
  that occlusion culling found hidden where they lie inside the box it asked about
  (`TranslucentCell::enclosed`); the chunks a drag is rebuilding are left alone. A street's cables, clip brushes and decals are thousands of
  small faces of a few textures: those of at most `LISTED_FACE_VERTICES` vertices are
  drawn through a list of vertex numbers written for the frame
  (`TranslucentDraw::Listed`), where faces that follow each other in the drawing order
  with one texture become one draw wherever they lie in the buffer. The order they are
  drawn in is unchanged; the number of draws about halves.
- The device is asked for the card's own largest buffer (`max_buffer_size`) instead of
  wgpu's 256 MB default, and the face uploads never exceed whatever the device allows:
  `upload_cells` gives each chunk that would overflow the shared buffer a buffer of its
  own (`Chunk::own`), and `upload_translucent` leaves the faces past the limit to the
  per-frame copy. A district of a hundred displacement tiles came to 309 MB of opaque
  faces and used to stop Mallet with a wgpu validation panic.
- A 2D view's image is kept while nothing it draws changes. Its signature hashes the
  overlay without `view_camera`, the 3D camera's pyramid, which is painted over the image
  afterwards, so flying the 3D camera does not redraw every 2D view and its prop wireframes.
- The 2D views' prop model wireframes (`ModelWires`) are instanced like the 3D props:
  each model's own edges are made and uploaded once, and every prop is one matrix in a
  placement buffer, drawn by `vs_model_line` with one draw per model. A city map's props
  come to some 15 million edges; copying them all into world space took over half a
  second, uploading them took four to nine seconds the first time a 2D view drew after
  opening the map, and both happened again on every click. The placements change only
  with the map and the loaded models, and with the selection only while a drag hides it,
  when the dragged props move to a list of their own placed where the drag puts them.
- Drawing those 15 million edges still takes the card a fifth of a second for three
  views, and a 2D view is drawn again on every edit and every change of selection. The
  props that stand still are therefore drawn into a see-through image per view
  (`render3d/wire_layer.rs`) that the view lays over its brushes with one full-screen
  triangle. The image is drawn in full only when the view's matrix or size changes or
  more than `FEW_CHANGES` props change at once. Otherwise `changes` works out which
  placements left and which joined: the ones that left are drawn again in transparent
  black, which wipes their pixels, every prop whose box on the view comes near a wiped
  one is drawn again over the gap, and the new ones are added. Lines are opaque and drawn
  without blending, so the result is the same image a full draw gives.
  `ModelWires::still_key` changes only when the standing placements themselves do, so an
  edit to a brush leaves the image alone. `ModelWires::edges_version` changes when a
  model's edges are made again, as after the model was loaded again, and the image is
  then drawn in full.
- `rebuild_cells` gathers and uploads the map's translucent faces again only when one of
  the rebuilt chunks has or had some.
- Props are instanced: each model is uploaded once, and every frame the props whose
  bounds pass frustum culling are written into one instance buffer of model matrices,
  grouped by model. Opaque meshes draw after the brushes, blended ones after the sorted
  translucent faces. What an instance places is tinted through the instance colour, and
  a move or resize drag multiplies its transform into the selected props' matrices. In
  the scene a prop is an entity whose box is its model's rotated bounds, so picking,
  selection and the 2D views treat it like any other entity.
- What a frame needs of every prop, its box, origin, fade distance, matrix and model,
  is kept side by side in `MeshLists::props` (`PropRow`). `MeshLists` also lists which
  meshes are editor icons, game sprites, text and selected, and keeps the faces picked
  with the texture tool. An edit that changes up to `MeshLists::FEW` meshes has only
  those looked at again (`MeshLists::refresh`); a larger one, or one the scene cannot
  name the meshes of, makes the lists anew, which took close to 3 ms of the frame after
  every edit on a city map. A city
  has close to twenty thousand meshes, and looking through all of them for each kind,
  several times a frame, took milliseconds. A prop's mesh is still read to ask whether
  a prop that occlusion culling hides is selected, and while a drag is under way every
  prop's mesh is read to see whether the drag moves it.
- Each lower level of detail of a model is uploaded as a model of its own, keyed
  `<model>#lod<n>`, with its own indices over a clone of the full model's vertex buffer.
  `init_buffer` gives a model, level or wireframe with nothing in it a small zeroed
  buffer, because wgpu panics when a draw slices a buffer of size zero.
  While the instance buffer is built, `PropDetail` drops props past their `fademaxdist`
  and swaps in the level the game would draw: its LOD metric is 100 over the pixel height
  of a one-unit sphere at the prop's origin, `200 * distance * tan(fov / 2) / width` with
  the horizontal field of view, and the last level whose switch point it has reached wins.
  The 3D skybox measures from where the camera stands in it. Every draw path finds the
  level by its key, so none of them needed changing; shadows and the selection glow keep
  the full model.
- The 2D views share one set of every brush edge in world space; each view only sets an
  orthographic matrix, so panning and zooming cost almost nothing. Lines (edges, prop
  wireframes, outlines) are kept in as many vertex buffers as it takes to stay under the
  device's largest buffer, so a map with many instances and props never asks for one
  buffer bigger than the graphics card allows.
- The map border is `mallet_vmf::geometry::MAP_LIMIT` (16384). `View2D::grid_lines` stops
  the grid there and `View2D::border_lines` outlines it, both for the GPU views and the
  CPU canvas; the 3D view outlines the border cube with `hidden_line_pipeline`, which
  tests depth without writing it, so brushes and props hide it. With
  `ViewOptions::map_border_through` it goes with the other helper lines, over everything.
  The view options reach the drawing code through `ViewStyle` (`border_2d`, `border_3d`,
  `border_through`, `grid_stops_at_border`). Check
  for Problems reports brushes whose box reaches it (`ProblemKind::OutsideMap`): VBSP
  refuses brushes past it, and VBSP++ also those that touch it.
- Each slot remembers a fingerprint of what its image was drawn from (camera or view,
  scene generations, overlay, size, texture uploads). When nothing changed, the image is
  shown again without drawing.
- Textures stream in: new materials load on background threads while faces show a grey
  stand-in, so opening a large map does not stall. Memory stays level however many
  materials a map has: the threads hand over one texture at a time and pause while a few
  wait to be uploaded, a frame uploads a bounded amount, and what has arrived is swapped
  into the picture a few times a second, rebuilding only the chunks that use it. A texture
  the graphics card refuses, as when its memory is full, shows as missing. MCP screenshots
  wait for textures and models to load, within the time limit described under the lighting preview.
- The camera has a draw distance (default 5000 units) that sets the projection's far
  plane, so frustum culling also drops everything beyond it. Chunks are 1024 units. The
  3D skybox is drawn with a far plane of its own, put behind the far corner of its room
  (`skybox_view` in `render3d/skybox3d.rs`), so the draw distance never cuts it. The depth
  buffer is cleared between the skybox and the map, so the two far planes never meet.
- Occlusion culling (`render3d/occlusion.rs`, `ViewFilter::occlusion`) leaves out chunks
  and props hidden behind what the view drew. After a frame's passes, the box around every
  chunk in view and around the props in view of every 256-unit cell is drawn against that
  frame's depth buffer, each inside a GPU occlusion query, grown by 4 units and with no
  colour or depth written. The counts are resolved and copied to a buffer that is mapped
  without waiting, so they arrive a frame or more later; `SlotOcclusion::poll` takes in
  the newest at the start of the slot's next `render` and keeps the boxes that showed no
  pixel as hidden. Hidden boxes are still asked about every frame, which is how they come
  back. The depth buffer holds everything that hides anything (displacements, props and
  alpha-tested faces included), so an answer is exact for the view it was measured in and
  only lags while the camera moves. A box with a corner nearer than the near plane is
  never asked about and always counts as showing, selected props are never left out, and
  when there are more boxes than the 4096 queries of one set, the nearest are asked about
  in an order that stays the same from frame to frame, and the rest count as showing. What is hidden has a version
  in the slot's reuse signature, so an answer that changes it draws the slot again, and
  `Renderer3D::occlusion_pending` has the window repaint until the answer for the latest
  view has come back the same as what its frame left out. Views drawn once never set the
  flag, as stale answers would stay in their picture: the instance browser turns it off,
  and screenshots draw until nothing is pending or their time is up. The query, resolve and readback buffers
  are kept and used again, as making them every frame cost more than the culling saved.
- The 3D grid (Map > Show 3D Grid, P) is drawn by the face shaders, not as lines.
  `Editor::show_grid_3d` is kept per map: in `MapState` for background tabs and in the
  map's `viewsettings` as Hammer's `bShow3DGrid`. `Editor::face_grid` turns it into a
  `FaceGrid`, the units between lines, between highlighted lines and between major lines
  in 64ths of a unit, which rides in `ViewFilter` so the render signature changes with it;
  the occlusion signature leaves it out. `view_uniform` puts the three spacings in the
  last three floats of the view uniform, and the lighting preview gets them in
  `GpuFrame::face_grid` through `set_face_grid`. `render3d/face_grid.wgsl` is concatenated
  into both shader modules: `gridded` picks the two world coordinates across the axis the
  face's normal points most along, the same rule as `main_axis` for pastes and
  `WorkPlane::on_surface` for the Block tool, and `grid_cover` measures the distance to
  the nearest line in pixels from the screen-space derivative of the world position, taken
  before any `discard`. Each kind of line fades with the size of its cells on screen.
  Models, the boxes of point entities, the 3D skybox pass and the 2D views get a zero
  spacing or are skipped.
- The 2D views can show only what the 3D camera sees (`ViewOptions::only_seen_2d`).
  Chunks are too coarse for that, so `ViewFilter::brush_cells` has the camera view also
  ask about the box around the brushes and point entities of every 256-unit cell in view
  (`Occludee::Brushes`), except in chunks already known to be hidden; those answers leave
  nothing out of the 3D view. Every real draw of a camera slot records what was hidden
  (`Seen3D`).
  `Editor::refresh_seen_2d`, run before the viewports are drawn, has
  `Renderer3D::seen_mask` give one answer per scene mesh for the first 3D view on
  show: in the camera's frustum and, while the record is of this scene and the slot is
  being shown, not in a hidden chunk or cell. Selected and ownerless meshes always count. The answers
  go in `Scene::only_2d` (`Seen2D`), which `Scene::meshes_2d` filters by, and everything
  2D reads meshes through that: the edge buffer (`update_seen_edges`, a buffer of its
  own, as the full one is shared with the 3D wireframe view), centre crosses, the CPU
  fallback, `ModelWires`, `pick_2d` and `owners_touching`. A scene that has changed since
  the answers were made shows everything until they are made again, and without a 3D
  view or the renderer everything shows. The 2D reuse signature hashes the answers, not
  the camera, so flying only redraws the 2D views when what is seen changes. Because the
  2D views can be drawn before the 3D view in a frame, `Editor::seen_2d_outdated`
  compares the record's stamp from before and after and asks for one more frame.
- Displacements can be hidden in the 2D views (`ViewOptions::displacements_2d`).
  `Editor::refresh_seen_2d` copies the setting to `Scene::hide_displacements_2d`, and
  `Scene::meshes_2d` then leaves out unselected meshes that `WireMesh::is_displaced`.
  `Scene::key_2d` is `Some` while either filter is on, so the 2D views take the filtered
  edge buffer and their reuse signature changes with the setting.
- Point entities whose class has `iconsprite()` show that icon facing the camera in
  place of their box. Classes with `sprite()`, such as env_sprite, show their own sprite
  as the game draws it, rebuilt every frame in `render3d::sprites`, which follows the
  Source SDK's `C_SpriteRenderer` and `Sprite_DX9`: the material's `$spriteorientation`
  and `$spriteorigin`, the render mode's blend and depth test, the client's glow fade,
  screen size and visibility test (a line to the `GlowProxySize` sphere through drawn
  brushes and props), render effects, and animation frames loaded from the VTF. A city
  has hundreds of glows in view, each asking every frame the camera moves, so the line
  test is kept cheap twice over: `Scene::blockers` sorts the meshes that can stand in a
  line's way into a tree of boxes (`Blockers`), which the renderer keeps, and a line
  only tries the meshes whose boxes it passes; and a model sorts its triangles into a
  tree the first time a ray asks (`mallet_content::RayCache`, behind `Model::ray_hit`
  and `Model::ray_blocked`), which clicks on props walk too. Before, every line tried
  every mesh of the map and every triangle of each prop it passed, which on a city
  street took over 50 ms a frame. Sorting the tree takes several milliseconds on such a
  map, so an edit does not sort it again: `Blockers::loosen` sets the meshes the edit
  changed loose, and a line tries those one by one beside the tree. It is sorted anew
  when more than `Blockers::LOOSE_MOST` meshes are loose, when a model arrives or when
  the scene does not say what changed. The brushes that instances place stand in a
  line's way like the map's own while `ViewOptions::instances_hide_glows` is set
  (Options > Viewports > Instances hide glows, on at first): their faces carry no side
  ids, so they count by having a material, as decals and the overlay tool count them.
  With the option off, only the props among what an instance places hide a glow, and a
  lamp inside an instance's building shines through its walls. `Sprite`
  materials read, tint and blend in gamma space by default (`$nosrgb`), so they are drawn
  in their own pass through a view of the image without the sRGB curve, where the
  graphics card has one; other shaders blend in linear light. Lines are drawn after them.
  As in Hammer, these game sprites also keep a plain white 4x4x4 cube at their origin
  (`sprite_marker` in `render3d`), drawn with the face chunks; editor icons get none.
- `func_smokevolume` entities are read into `Scene::smoke` (`mallet_vmf::smoke`), and
  `render3d::smoke` runs their smoke as the Source SDK's `C_FuncSmokeVolume` does: the box
  of the entity's brushes is filled with a grid of particles, those inside solid world
  brushes left out and those within their radius of a wall faded, found with the same
  six 100-unit brush traces; idle particles pair with a neighbour and glide into each
  other's place, and all of them turn. A volume is filled anew when its keys, its box or
  the brushes near it change, and only ramps when its density alone changes (or takes
  the new density at once with a ramp speed of 0); a drag
  moves the running smoke without refilling it. Where the volumes are and what stands
  near them is read from the map once and kept (`SmokeSetup`) while the volumes, the
  textures and which volumes are selected stay as they are, no drag is under way and
  edits change only meshes that belong to no volume and are and were out of every
  volume's reach (`SmokeSetup::holds`). Each particle becomes a camera-facing
  quad sorted and drawn among the game sprites. Its colour and opacity reach the
  texture as vertex colour and alpha, which `ParticleSphere` and `SpriteCard` materials
  always take and other shaders take with `$vertexcolor` and `$vertexalpha`. The game tints the particles with the
  light at their place, which the preview does not sample, so they are drawn fully lit.
- `info_particle_system` entities play their effect in the 3D views. What each part does:
  - `mallet_vmf::particles` reads the entities as the SDK's `CParticleSystem` reads its keys:
    `effect_name`, `start_active`, `cpoint1` to `cpoint63` and the parents of the first seven.
    An `Anchor` is where an entity rests plus the `func_rotating` brushes that turn it, found
    by following `parentname`; only ones with Start ON count, and they turn at `maxspeed` from
    the first moment, without the game's spin-up. `Scene::particles` holds the map's own and,
    after them, those of instances.
  - `particles.rs` in `mallet` reads every PCF file on a worker thread (`ParticleLibrary`) in
    the order the game loads them, so a later file replaces a system of the same name: files
    nothing loads first, then `particles/particles_manifest.txt`, then the map's
    `maps/<map>_particles.txt`. `Effect::loaded_by` says which of the three a system is from.
    The `<map>_pak` folder beside a map is searched before the game. Nothing is read until a
    map plays an effect or the browser, a tool or Check for Problems asks. The library keeps
    the systems of the last four maps and the game's files as they were parsed, because the
    window and connected programs can turn from one map to another in every frame.
  - `mallet-particles` runs them. `Program` is a definition made ready to run and shared,
    `System` one that runs, with its children inside it. A step runs the operators that set
    control points, then the emitters with the initializers for what they made, then the other
    operators; `Movement Basic` adds the forces and enforces the constraints. A call is split
    into at most ten steps of the system's `maximum time step`.
  - `render3d/particles.rs` runs the systems in view and draws them, once for the 3D skybox
    with the sky camera's view and once for the map, after see-through faces and before
    sprites. `render3d/particles/geometry.rs` makes one instance with four finished corners of
    every sprite, trail and piece of rope, and `particles.wgsl` shades them after
    `spritecard_ps2x.fxc` and `refract_ps2x.fxc`. The pass reads the depth buffer it tests
    against, bound read-only, to fade `$depthblend` materials near surfaces.
    `mallet_content::ParticleMaterial` and `Sheet` hold what a material and the sprite sheet in
    its VTF say; `Modulate` materials have a pipeline of their own that multiplies what is
    behind them. What runs in the last two maps is set aside and goes on when they come back.
  - `problems.rs` reports entities without an effect or with an unknown one, effects in files
    nothing loads, control points that name nothing and files the map's manifest lists in vain.
    `files_to_list` works out what the manifest lacks, for Fix and for the pack step's
    `-particlemanifest` (`compile/pack/particles.rs`).
  - A system out of view stands still and costs a box test. One that never ends is run on four
    seconds before it first shows (`RUN_IN`), so it does not start from nothing whenever the
    camera turns to it.

  The public Source SDK has the client and server code of particle systems, the shaders and
  `public/particles/particles.h`, but the particle library itself only as a compiled file. What
  its functions do was therefore measured: small systems with one setting changed at a time
  were run through that library and through Mallet with the same random numbers, and the
  particles compared, as were the vertices its renderers write. The library is the one of the
  2013 SDK; Garry's Mod's own may differ. Some of what was found is not what one expects, and
  is kept: an initializer whose fields another one has set already does not run, initializers
  that change values run after all that set them, new particles of one step share one noise
  time, a spline-less rope is as wide as its particles' radius, not twice that, and trails with
  a `SpriteCard` material are not drawn. Random numbers and noise are Mallet's own, with the
  same spread; the `reference` feature of the crate lets a test put the library's in their
  place. Of 376 shipped systems run for 1.2 seconds in both, 245 had every particle the same.
  Most others differ in when a fade starts or ends by one step, in the directions of
  `random force`, or because the measuring program has no sprite sheets and models. A function
  Mallet does not run is listed in `Program::unsupported`, one it runs in a simpler way than
  the game (`partly`) in `Program::partial`, and both are shown by the
  browser and the tools.
- A `move_rope` or `keyframe_rope` hangs its rope to the entity its `NextKey` names
  (`rope.rs`). The shape is the game's: `CRopeKeyframe`'s node count for the `Type`,
  springs of `(distance + Slack - 100) / (nodes - 1)` units that only pull, a gravity of
  1500 and `CSimplePhysics`'s integrator with its three loose spring passes a step, run
  until the nodes stop moving, then `C_RopeKeyframe::BuildRope`'s Catmull-Rom curve with
  `Subdiv` points between nodes, or the three overshooting points of a `Barbed` rope.
  The rope is a mesh of its own in the scene, owned by its entity like an overlay's
  picture: it is drawn and outlined with the entity but not clicked or measured, and
  its middle line is its edges, which the 2D views draw. Its faces are a six-sided tube
  `Width` across, or two crossed strips for a chain material, with the texture's whole
  width on each half of the tube and `4 / TextureScale` texels a unit along it; the
  texture's height comes with the decal sizes the editor looks up. The faces are marked
  as decal faces, so they are lit where they are, cast no shadows and take no luxels.
  `Scene::patch` hangs a rope again when its entity changes and when the entity at its
  far end moves, appears or goes, and hangs every rope with `Collide` again when a brush
  changes. Keys are read as the game reads and sends them: `atoi` and `atof`, `Slack`
  in 12 signed bits, the length in 15, `Subdiv` in 4 unsigned bits, `TextureScale`
  held between 0.1 and 10, and the spring length divided in whole units as
  `RecomputeSprings` divides it. `NextKey` is found as `FindEntityByName` finds it,
  with a closing `*` matching the start of a name. A colliding rope gathers the world
  and `func_detail` brushes within its reach, leaving out displacements, water and
  tool brushes ropes pass through, and each spring pass sweeps every node as a 4-unit
  box from where it was against those brushes grown by the box and by VBSP's axial
  bevels, then slows a node that hits by 0.3 and puts it 2.2 units outside the plane
  it hit, as `CPhysicsDelegate::ApplyConstraints` does. Wind, displacement collisions
  and breaking are not simulated.
- An `editor_text`, or an entity whose class has `worldtext()` such as point_worldtext,
  shows its `message` standing in the map (`world_text.rs`). The text is laid out as
  the game's `C_PointWorldText` lays it out: the first line's baseline starts at the
  origin and runs to the right of the entity's angles, lines are one `textsize` apart,
  and the text reads the right way round looking the way the angles point. Its mesh in
  the scene is the rectangle around the text, which is what the 2D views outline and
  what clicks, the selection box and culling use, so the entity needs no box. The
  letters are cells of one picture of egui's monospace typeface, drawn white with a
  black outline the first time a map shows text (about 10 MB on the graphics card), and
  are built as translucent faces tinted with the entity's `color`, from both sides,
  and kept until a text entity changes, another of them is selected or the typeface
  arrives (`MeshLists::texts_generation`). An edit that changes a few other meshes
  leaves them alone; one that makes the lists anew builds them again, and a drag of the
  selection builds them for every frame. An entity with no text to show keeps its box.
- The selection's outline (red in 2D; in 3D yellow, with blue boxes around props) and, in
  3D, its faces drawn again over the cached geometry at equal depth, tinted red, are kept
  until the selection, the map, a drag or a texture changes, so looking around a large
  selection builds nothing. Tool previews are small and rebuilt every frame.
- Selected props are not tinted but glow, as in Hammer++ (`render3d/glow.rs`): they are
  drawn into a one-channel mask the size of the viewport, with cut-out texels left out so
  foliage keeps its shape, and a full-screen pass paints a fading band within three pixels
  outside the mask. Selected editor icons, text and game sprites are drawn into the same
  mask, by their texture's alpha, or for a sprite that adds light by its brightness, so
  the band follows the icon's picture, each letter or the bright part of the sprite. They
  keep their red tint, and icons and text get no box in the textured views, where the band
  shows what is selected; a frame with nothing of the kind selected skips both passes.
  Smoke is tinted only, as its brush is outlined.
  Each kind can glow in its own colour (`glow_props`, `glow_icons`, `glow_sprites` and
  `glow_text` in the colour options): a shape is drawn into the mask with a value that
  names its kind, set through the pipelines' blend constant so the mask shaders stay
  shared, and the full-screen pass paints each pixel of the band in the colour of the
  nearest shape's kind. With `glow_by_kind` off, as it is at first, the view's style
  gives all four kinds the 3D selection colour, so the renderer needs no second path
  for one colour.

`get_status` reports per-frame timings and how many chunks and triangles the camera drew,
and View > Net Graph shows the same numbers in the camera view's bottom-right corner.

Brushes whose planes do not enclose a volume are skipped, as Hammer's Check Problems would
report them.

## Lighting

`mallet_vmf::light` is Source's lighting written down, with no GPU in it. `CATALOGUE` lists
every lighting entity class with its group, what it does, what the preview shows and the
keyvalues Source's FGDs give it, which the Entity tool's Lighting menu and new entities
without an FGD use. `MapLighting::read` turns a map's entities into `Light`s, plus the sky
light, fog, sky, glows and beams:

- Colours are read as VRAD's LightForString does: each 0 to 255 channel made linear with a
  2.2 gamma, times the brightness over 255, so `255 255 255 200` is 0.78 and 1 shows a
  texture at full brightness. `_lightHDR` replaces `_light` in HDR unless it is
  `-1 -1 -1 1`, and the HDR scales apply.
- Falloff follows SetLightFalloffParams: constant, linear and quadratic terms scaled so the
  light has its brightness at 100 units, or a quadratic fitted through fifty and zero
  percent distances with SolveInverseQuadraticMonotonic, capped and faded the way VRAD
  does, with `_hardfalloff` and `_distance`. Spotlights fade between their cones raised to
  the focus. Directions use SetupLightNormalFromProps (`pitch`, `angle`, `angles`, or the
  `target`), and projected textures and beams the engine's AngleVectors.
- Only the first light_environment makes a sun and sky light, as in VRAD's
  ParseLightEnvironment. Later ones are ignored but for `SunSpreadAngle`, where the last
  one that sets it wins. `MapLighting::add_placed` adds what instances place by the same
  rule: the map's own light_environment comes first, then the instances in the order of
  their entities, then instances inside instances, as VBSP merges them. The scene keeps
  each instance's lighting apart, so placing one again picks the same sun as a fresh
  load. A light_environment without an `_ambient` VRAD can read gets sky light half as
  bright as its sun. Every light_directional stays a light of its own. Valve's public VRAD does not
  know that class; other compilers do.
- light_dynamic is split the way C_DynamicLight splits it: its colour bytes times two to
  the `brightness`, without a gamma curve. Without a cone it is one light for brushes and
  models out to `distance`. With a cone, models get the cone and brushes get a round
  light of `spotlight_radius` where a trace along its middle meets a world brush,
  dimmed by `(1 - fraction)²`. `Receivers` says which surfaces a light reaches; brushes
  take dynamic lights at full strength whatever angle they face them at, as dlights
  do. Projected textures use the flashlight shader's `100 / d` with its fade near the
  far plane and its HDR and LDR scale, light only models when `lightworld` is off, and
  read `lightcolor` as UTIL_ColorStringToLinearFloatColor does. Appearances are the
  engine's light style patterns at ten letters a second.
- `parse_lights_rad` reads `lights.rad` with its `ldr:` and `hdr:` lines;
  `texture_light_scale` gives a face VRAD's brightness of one tile per texture repeat.

`Scene::build` reads the map's lighting, and the editor reads the game's `lights.rad` and
the map's own `.rad` when the game or map changes. Materials report what the compilers
make of them (`Surface`: sky, nodraw, or a tool face they remove) from their `%compile`
keys, and whether they are self-illuminated or unlit; the renderer keeps that with each
texture in its material uniform.

The 3D Lighting Preview is `CameraStyle::Lit`, drawn by `render3d::lit` from the same
cached chunks and props as the textured view with its own shaders (`lit.wgsl`):

- Lights are gathered from the scene with the settings applied (HDR, which kinds count,
  lights that start dark), and texture lights are made from faces whose material
  `lights.rad` lists, split into patches about 128 units apart. Suns and lights being
  dragged go first and light every pixel; the rest are sorted into a grid of up to 64
  cells a side, each listing the brightest lights that reach it, which pixels look up by
  where they are. Dragged lights move with the drag without sorting the grid again, and
  so does every edit that leaves the lights as they are: the grid is sorted from the
  lights' places, colours and reach, not from the geometry. Each cell lists the lights
  that are not baked into luxels first and keeps their number above the count of all its
  lights (`CELL_LIVE_SHIFT`), so a face that shows its luxels adds up only those, where
  it used to walk the whole list to skip the baked ones.
- The camera's pass starts with a depth pre-pass. Faces and props whose material is
  neither see-through nor alpha-tested (`fills_depth`) are drawn into the depth buffer
  alone by `vs_depth_face` and `vs_depth_model`, runs of them in one draw (`joined`),
  and the lit pipelines then test `LessEqual`, so the costly lighting runs once for the
  nearest surface of a pixel and not for what it hides. Both passes mark their
  positions `@invariant`, so they agree to the last bit.
- A prop has no luxels, so every pixel of it adds up lights live. `render3d::sight`
  keeps that to the lights that reach it. When the lights, the props or what blocks
  light have changed and then stayed as they are for `SIGHT_DELAY`, a worker thread
  (`Sight::find`) puts the opaque and sky faces of the shadow casters
  (`CasterCell::blockers`, a list for each cell of them) in a bounding volume tree, cuts each cell that holds props and
  lights into parts no longer than `PART` units (`SightGrid`), puts points in and
  around each prop's box in each part, and sends a ray from every light the cell lists
  to those points (`Tracer::blocked`). `cells_with_sight` gives each such cell a table
  after the light lists: for each part the list of the lights that reach a point
  there, or `NO_SIGHT` where nobody looked, where props add up the cell's own list.
  `gather` in the shader finds the part from where the pixel is. Lights are told apart
  by their keys, so an older answer stays in use while the next search runs; a light it
  did not look at for a cell, a new one or one the cell did not list then
  (`Sight::listed`), stays in the lists of that cell's parts. The search waits until
  edits pause, so a run of them is not slowed down by searches nobody sees the end of.
  Props block no ray, as their shadows come from
  the shadow maps, so a light is left out only where brushwork hides it, which also
  ends lights without shadow maps shining through walls onto props. On a street of a
  city map a cell lists about 59 lights and the props there add up 15, and the lit
  frame went from 41 to 18 ms; measured against rays from the props' own vertices, the
  search left out between 0.01 and 0.14 percent of the light that arrives.
  `LightingOptions::light_sight` (Mallet Options > Lighting preview > Props skip hidden
  lights, on at first) turns it off.
- Shadows are depth maps in texture arrays: one per sun covering the whole map, one per
  direction sky light is traced from (sky light is the share of those directions that see
  the sky, weighted by how much the surface faces them), and cube maps or single spot maps
  for the lights nearest and brightest around the camera, kept while they stay chosen.
  Many more lights past those get small shadow maps, tiles of a 16-bit depth atlas drawn
  at most 96 a frame; a light uses them once all its tiles are drawn. Every layer and tile remembers what it was drawn from
  (its light, the textures' version, the props' models), so only changed ones are drawn again.
- An edit draws again only the shadow maps that look at it. `CasterChanges` lists the
  boxes of the meshes each edit changed, as they are and where they were
  (`places_left`: a prop has no faces of its own, so the scene notes where every
  changed mesh was in `Retexture::places`, apart from `previous`, which the face cache
  rebuilds by), and every layer and tile remembers the count of edits it was drawn at.
  A cube or spot map is drawn again when one of the newer boxes is in its view
  (`seen_through`). The sun's and the sky light's maps look along one direction, so a
  box covers the same pixels wherever it is along it: they redraw only the rectangle
  the boxes cover (`region`), with a scissor, a clear of that rectangle and culling
  planes cropped to it (`region_crop`), or the whole map when that is half of it or
  more (`part_of_map`). A map that was drawn before stays in use while it waits its
  turn: a frame redraws cube and spot layers for `REDRAW_TIME`, `REDRAW_TILES` atlas
  tiles and `REDRAW_FLAT` sun and sky maps, so an edit never draws every shadow map at
  once, as it used to, nor leaves lights without shadows while their maps are redrawn.
  An edit of many meshes, such as moving an instance, is noted as the one box around
  them all. When the list no longer reaches back to a map's count (`reaches`), or the
  scene does not say what changed, as after another map tab came to the front, the map
  counts as never drawn: it is drawn again whole and at once, and a small one's light
  waits for it. With the casters and the bake below, the frame after moving a brush on
  a city map went from 305 to 54 ms of processor time, after moving a prop from 323 to
  47 and after moving an instance of 2000 meshes from 430 to 223, old against new in
  turns on a busy computer. The frames that follow, while the light settles, took 53 ms
  after a prop and 66 after a brush, and take about 13 and 25.
- Shadow maps draw from their own caster buffers, kept for each cell of the cached faces
  (`CasterCell`): an edit makes only the cells again that the face cache rebuilt
  (`StaticFaces::rebuilt`, stamped by `Renderer3D::next_face_stamp`), and all of them
  only when the textures or the 3D skybox change or the face cache was built anew.
  Opaque faces are bare positions in 512-unit chunks, one draw a chunk, alpha-tested
  faces keep their textures, and props are sorted by model so neighbours draw
  instanced; the props' buffer is made again only when a prop changed. A cell also
  holds what bounced light and the sight search read from its faces, so neither walks
  every face of the map after an edit. Tool faces, translucent faces and editor models let light
  through. Sky faces stop every light but the sun and sky light, as in VRAD. The sun and
  sky light come in through the side of a sky face the map sees, whatever lies behind it.
  Sky faces are wound the way they face, and their maps take three depth passes of sky
  faces first (`SkyCut`): the nearest sky facing away from the light (where light enters),
  the first sky facing the light past that (where it would leave), and the farthest
  entering sky before it. Every caster nearer the light than that last sky, such as the
  nodraw back of a sky brush, is then left out. Texels without sky keep every caster, and
  the far side of a sky box cuts nothing.
- The 3D skybox is the room the first sky_camera stands in: the world brushes touching the
  one under the camera, and those touching them. Its faces and props are kept apart from
  the map's, each sun gets a second shadow map fitted to the skybox, and sky light there
  only goes by which way surfaces face, so the map and the skybox never shadow each other.
  The map's own sun and sky light maps then fit just the map.
- Sky faces show the skybox's six faces, mapped as the engine's `st_to_vec` table does,
  or Garry's Mod's painted sky; projected textures sample their texture in a texture
  array. Both load on worker threads.
- Self-illuminated materials glow by their alpha, texture light materials glow in their
  light's colour, and the result is exposed, clamped or tone mapped and fogged.
- A static `$basetexturetransform` is worked into a face's texture coordinates when the
  face is triangulated. Models come with coordinates of their own that many materials
  share, so there the shaders apply it, from `model_matrix` and `model_offset` at the end
  of the material's uniform. Propper writes coordinates that have it worked in, so
  `settle_transforms` takes the key out of the material it writes, or the game would scale
  the texture twice; `$bumptransform` and `$envmapmasktransform` get it undone.
- Models shine as `VertexLitGeneric` materials do in the game, following the public SDK's
  `skin_ps20b.fxc`, `common_vertexlitgeneric_dx9.h` and
  `vertexlit_and_unlit_generic_ps2x.fxc`. `mallet_content` reads the `$phong`, `$rimlight`
  and `$envmap` keys into a material's `Gloss`, and loads `$bumpmap` and the gloss mask
  (`$phongexponenttexture` with `$phong`, otherwise `$envmapmask`) beside the base
  texture; every material's bind group has both, with a flat bump map and a white mask
  for materials without. Models carry no tangents, so the shader works a bump map's
  frame out from screen-space derivatives. The light loop returns, besides the scattered
  light, each light's highlight and rim term and the light arriving along the mirrored
  view direction, all from the one shadow lookup. Highlights take the engine's exponent
  (1 to 150 from the mask's red when `$phongexponent` is not set), Fresnel ranges, boost,
  tint and mask, and `$phong` materials scatter light by the squared half Lambert term.
  The editor has no cubemaps: a reflection is the light arriving along the mirrored
  direction, as bright as surroundings that reflect two fifths of it, then masked, tinted
  and given `$envmapcontrast` and `$envmapsaturation` as the shader does.
- Brushes reflect the same way when their `LightmappedGeneric` material has an `$envmap`,
  following `lightmappedgeneric_ps2_3_x.h`: the tint as written, the mask from the bump
  map's alpha, `$envmapmask` or the inverse of the base texture's alpha, and
  `$fresnelreflection` as the share that shows straight on. A face lit from baked luxels
  takes the luxels' light as its surroundings.
- `render3d/bump.wgsl` builds an orthonormal tangent frame from position and UV
  derivatives. Textured adds the difference between the flat and perturbed lighting
  to full brightness. Shaded applies that difference to the usual face shading.
  Lighting uses the mapped normal for direct light and keeps the geometric normal
  for shadow offsets. Ordinary `$ssbump` maps encode three directional weights.
  Their weighted basis gives the normal for live lighting and the outward component
  gives the visibility.
- Glows, spotlight beams and light helpers (reach spheres, cones, frusta and sun arrows)
  are built each frame around the camera. Sprites are drawn as in the textured view,
  fogged, exposed and scaled by `HDRColorScale`.
- With luxel detail, brush faces are lit from baked luxels. `mallet_vmf::lightmap` works
  out each face's luxel grid as VBSP does, along its texture axes at its lightmap scale,
  and the point each luxel lights, moved inside the face when it falls outside. A worker
  thread lays every lightmapped face's grid out in one atlas (coarser everywhere past four
  million luxels) with each luxel's point, and the shader finds a face's luxels from its
  face number, which every face vertex carries. Each `LuxelAtlas` holds the flat result
  and three directional lightmaps as layers of one texture. The bake shares a shadow
  lookup across all four outputs and scales the directional contributions so their
  average matches the flat result. Bumped surfaces mix the three directions by squared
  positive cosines, or linear weights for self-shadowing maps.
  Bakes render into a second light texture
  while the first is shown: sky light and sunlight over the whole atlas first, then the
  lights in groups of up to 48 (`group_end`: as many as have their small shadow maps
  fit in the tiles kept free in the atlas), each group added over the faces any of its
  lights reaches. Every light of a group lights all those faces, so what a bake comes
  to depends on which lights share a group: the groups are always those a bake at full
  speed makes, one a frame. Faces show the bake once it is done for what it was baked
  from. After an edit the bake on show stays on show: the faces of the changed meshes
  are struck from it (`Luxels::strike_changed`) and lit per pixel, and the new bake
  goes into the other texture a few lights of a group each frame (`bake_pace`, steered
  by how long the frame's shadow tiles took, so the frames stay short) before faces
  show it. `LuxelFaces` keeps the lightmapped faces mesh by mesh; only when some of
  them changed is a new layout made, once they have stayed as they are for
  `LAYOUT_DELAY`, and baked as `luxels_next` before it takes the old one's place, so
  moving a prop lays nothing out. A bake starts once the sun's and the sky light's
  shadow maps are up to date (`flat_seen`), as its first step reads them. What a bake
  is baked from (`bake_keys`) holds every baked light as the shader reads it, so
  changing a light's focus or falloff bakes again, as does the sky's light. Only when
  the scene cannot say what changed, or the textures did, are all faces lit per pixel
  until the new bake is done; `LightingOptions::keep_baked_light` (Mallet Options >
  Lighting preview > Keep baked light while editing, on at first) turned off does that
  after every edit, as it used to be, and bakes at full speed. Baked lights are
  marked so faces showing luxels skip them, while props and faces without luxels light
  them as before. Luxels are filtered between neighbours as the engine filters
  lightmaps; with Filter luxels off, faces read the nearest luxel, as
  `mat_filterlightmaps 0` shows them.
- Bounced light follows VRAD's radiosity (`render3d::bounce`). When the geometry or its
  textures have changed and then stayed as they are for `BOUNCE_DELAY`, a worker thread
  lays every lightmapped face out again in a patch atlas
  four luxels to a patch (VRAD's default chop, coarser past 65536 patches; as a face never
  takes less than its smallest grid, maps with more than about 7000 lightmapped faces get
  up to 262144, and the smallest faces past that are left out of the atlas), cuts
  displacements and other unlightmapped lit faces into 64-unit patches, puts every
  triangle that blocks light in a bounding volume tree, and traces 128 cosine-weighted
  rays from each patch, keeping the share of rays that land on each other patch. It
  does the same from a grid of ambient cubes over the map, 96 rays each, weighted onto
  each cube's six sides. Reflectivity is `$reflectivity`, else the VTF header's
  reflectivity, clamped to 0.99 as VRAD clamps it. When the lights change, the
  graphics card draws the direct light at every patch into a float texture that is read
  back: patches on faces showing luxels take the finished luxel bake there plus the
  lights not baked into it, as the face is lit, so the bounce does not depend on which
  lights have shadow maps around the camera; with luxel detail it waits for the bake.
  Other patches, and every patch with per-pixel detail, are lit per pixel. Another worker
  passes each patch's reflected light along its rays until it settles (at most 64
  bounces), and uploads the light arriving at the atlas patches and the ambient cubes.
  The bounced light on show stays until then: new patches wait as `BounceState::next`
  while their light is worked out, and the faces of the meshes that changed are struck
  from the patches on show (`BounceGpu::strike_changed`), taking the ambient cubes
  meanwhile.
  Faces sample the patch atlas as they sample luxels, filtered; models and displacements
  take the ambient cubes by their normal. The fake bounce share is zero while bounced
  light is on. The rays leave two cores free for the window and the game.
- Nothing waits for the worker threads or the graphics card with the editor locked for
  long. An MCP screenshot draws frame after frame for at most half a second
  (`SCREENSHOT_HOLD`) while textures load, shadow maps draw and luxels bake. When the
  picture is unfinished then (`Editor::picture_unfinished`), `call_tool` lets the window have
  the editor until the models are loaded and the workers and the card are done with what they have
  (`lighting_on_workers`, `SentWork`) and takes it again. After three seconds
  (`PICTURE_TIMEOUT`) it answers with what there is and a note saying so. Only views in
  the lighting preview wait for light.

## Sound preview

`mallet_vmf::sound` is Source's ambient sound written down, with no audio device in it,
following the public SDK's `soundscape.cpp`, `soundscape_system.cpp`, `c_soundscape.cpp`
and `sound.cpp`:

- `MapSounds::read` turns a map's entities into what the server makes of them when the map
  starts: soundscape entities in map order with their radius, soundscape name, whether
  they start disabled and where their `position0` to `position7` targets are (a proxy
  takes its main soundscape's name and positions); `trigger_soundscape` volumes as brush
  planes; and `ambient_generic`s with the volume, pitch, fade in, spin up and sound level
  their keys give (`40 + 20 log10(radius / 36)` dB, or none with Play Everywhere). It
  also lists the brush entities traces pass through and the `func_detail`s that count
  as world. `Scene::build` keeps it in `Scene::sounds`.
- `SoundscapeChooser` is the server's pick for one listener: the entity in charge is
  tested first, then every other enabled one takes over when the listener is inside its
  radius, nothing solid lies between, and it is nearer or the current one is out of
  range. Entering a trigger puts its soundscape on top of a stack; leaving the last one
  clears the entity but keeps the sounds, as the game does. As in the SDK, a triggerable
  soundscape also takes over by its radius.
- `SoundscapePlayer` is the client: `set_params` starts a soundscape when the entity or
  the soundscape changed, and an unknown name leaves the old sounds playing. Commands are
  read from the script's own keys in order, as the engine reads them, so quirks carry
  over: a looping sound with a place starts at 0.05 volume and one without from silence,
  a loop of the same file and pitch is taken over rather than started again, a
  `playlooping` whose `position` is not a number means position 0, and sub-soundscapes
  never set `dsp`. Sounds go to a `SoundSink`.
- `distance_gain` is `SND_GetGain` (inverse distance from 36 units at 60 dB, compressed
  above a gain of 0.5, faded out below 0.01), `pan` the two-speaker spread, and
  `obscured_gain` the five-trace test that takes 2.7 dB off for the middle of a hidden
  source and for each hidden point around it. These three come from the engine's
  behaviour rather than the SDK, which does not include the sound mixer.

`mallet_content::sound` decodes WAV (8 to 32 bit, float and Microsoft ADPCM) and MP3
(through `symphonia`) into 16 bit samples, with the loop point from the `cue ` or `smpl`
chunk. A file without one never repeats.

`crates/mallet/src/sound.rs` is the preview. Each frame `Editor::update_sound` hands it
the window's camera, the scene and the options; it runs at most 25 times a second, and
the window asks for a repaint every 40 ms while it is on. `Scene::sounds` holds the map's
sound entities followed by those its instances place: `MapSounds::adopt` takes them from
each placed part with an id from `instanced_id`, a hash of the instance, the part and the
id inside it at or above `FIRST_INSTANCED_ID`, so sounds of different instances never
share an id and keep theirs when an instance moves. Each notes its `func_instance` in
`instance`, which the status and the MCP tools report as its `entity`. It reads the soundscape scripts
(and, once a map needs them, the game sound scripts) on a thread, per game and map name,
and sound files on another, one at a time and only the ones a voice asks for. Traces go
through `Scene::brush_line_blocked`, with tool materials the compilers remove taken from
the VMTs. Voices are the engine's channels: each tick they get a volume, a pan and a
speed from where the camera is, and plain stereo files keep their channels.

`sound/mixer.rs` mixes the voices into stereo with linear resampling, glides gains over
30 ms and falls silent when the preview has not updated for 0.7 s, as when the window is
minimized. `sound/output.rs` owns the device on a thread of its own: `cpal` on Windows
and macOS, and on Linux a pipe to `pw-cat`, `paplay` or `aplay`, so the Linux build links
no sound library. `PLAYERS` lists `pw-cat` with `--raw` first and without it second: newer
versions of PipeWire read piped sound as a sound file with a header unless told `--raw`,
and older ones do not know the option. `start_player` sends each a little silence and moves
on to the next when it quits. An `OutputError` holds a short `message` for the 3D view and
the `help` that Options > Sound preview shows. Turning the preview off closes the device.

`SoundscapeLibrary::outline` says what a soundscape plays, line by line and through its
sub-soundscapes, with the sound positions it ends up using once `position`,
`positionoverride` and `ambientpositionoverride` are applied the way the player applies
them. `app/soundscape_browser.rs` shows it: a window laid out like the model browser,
sharing its `Pick` (a key of some entities, or the Entity tool's next entity) and its
`Search`, over a list sorted by name and rebuilt when `SoundPreview::library_generation`
changes. While it is open the preview reads the scripts even when it is switched off.
`SoundPreview::listen` plays one soundscape by name in place of the chooser's pick, with
eight sound positions in a ring around the camera and no ambient generics; closing the
browser stops it. `Editor::new_soundscape` is the soundscape `entity_tool_keys` gives new
`env_soundscape` and `env_soundscape_triggerable` entities.

`app/sound_browser.rs` is the same kind of window for single sounds, with two lists. The
files come from `GameFs::list_sourced("sound/", "")` on a `Catalog` thread, as the model
browser lists models, so the shared sidebar of sources and folders works on them. The game
sounds are `SoundPreview::game_sounds` and `lua_sounds`, rebuilt when `library_generation`
changes. While the browser is open (`SoundFrame::browsing_sounds`) the preview reads the
game sound scripts, including the files in `scripts/sounds/`, and starts a "lua sounds"
thread that reads every file under `lua/` and `gamemodes/` and hands the ones that mention
`sound.Add` to `mallet_vmf::sound_lua::lua_sounds`. That scanner never runs Lua: it skips
comments and strings, parses the table constructor and keeps a call only when its name and
files are literals. The rows passing the filters are cached under a hash of the filters and
listings, since a game has tens of thousands of sound files.

`SoundPreview::audition_file` and `audition_sound` play one sound through the mixer in
both speakers, outside the preview's voices, and silence the soundscape and the ambient
generics meanwhile; `listen` and an audition end each other. `audition` reports the
playhead from `Mixer::position`, and `seek_audition` moves it. `sound_file` hands the
browser the decoded file for the wave it draws. The file worker reads the file asked for
last first, so stepping through a list never waits behind the files passed over.
`mallet_content::decode_sound` reads OGG Vorbis through symphonia next to MP3.
`Editor::new_sound` is the `message` `entity_tool_keys` gives new `ambient_generic`
entities, and Object Properties shows a Browse button for every keyvalue of FGD type
`sound`.

## MCP server

The editor starts an MCP server at `http://127.0.0.1:7414/mcp` (Streamable HTTP transport,
JSON responses). Mallet Options > Automation chooses another port or turns it off;
`MALLET_MCP_PORT` overrides the port, and `0` or `off` disables it. Mallet Options > Automation and the About window show the address while it runs.

A copy started only to be driven through this server, such as a test copy with its own
`MALLET_PROFILE` and port, should also set `MALLET_OFFSCREEN=1` (`config::starts_offscreen`).
`main_window` in `main.rs` then puts the main window left of and above every monitor and
does not activate it, so it never opens over the user's work, takes no keyboard focus and
receives no stray clicks from the desktop. The window stays visible to the system, so it
keeps drawing: `screenshot` with `viewport: window` and `send_input` work as usual. In this
mode `persist_window` and `centered` are off, because eframe applies both after the
requested position and either would bring the window back onto a monitor. `input.focused`
stays false, so mouselook, which clips the real cursor, ends at once in such a copy.

Security:

- It listens on loopback only.
- Requests with a non-local `Origin` header are refused, which blocks DNS-rebinding
  attacks from web pages.
- There is no authentication, so any program on this machine can use it while Mallet runs.

The HTTP server returns a random `Mcp-Session-Id` on initialization. Clients echo it on
subsequent requests. Mallet keeps the 16 most recent transport sessions and returns HTTP
404 for expired IDs. Calls without this header share a legacy view per recognized client
family. The server selects the caller’s view once before dispatching a tool or batch.
`get_status` reports `agent_name`. The `set_agent_name` tool changes only this session’s
multiplayer nickname. Each active view publishes its camera under a separate guest token.

Agents' own view: while Mallet Options > Automation > "Connected programs work in their own view" is on
(the default), `tools::run` runs each call through `Editor::with_agent_view`
(`editor/agent.rs`). It swaps an `AgentView` into the editor for the call: the agent's
tab, camera, 2D views, viewport layout, grid, selection, face selection, overlay, tool,
clipper, vertex tool state and clipboard. Afterwards the user's state is swapped back,
selections are trimmed of objects the agent deleted, and the agent's status line and
system clipboard text are dropped. The maps and their undo history are shared, so the
agent's edits show in the window at once and Ctrl+Z can undo them. The agent's own view
starts with the four standard views (camera, top, front and side in slots 0 to 3),
whatever viewports the window shows. `AgentTools` in `editor/agent.rs` holds the agent's
own `layout` and `maximized`, and `swap_agent_tools` swaps both with the editor's and
calls `place_viewports`.

Tabs carry lasting ids, so the agent keeps its tab while the user opens, closes or
switches tabs. In this mode `new_map` and `open_map` open a tab behind the window's,
`switch_tab` moves only the agent, `close_tab` refuses the tab the window shows,
`set_settings` refuses the `agents` section, and the tools that drive the window
(`send_input` and the `show_` tools) are refused. `get_status` reports `own_view`, the
agent's `tab` and the window's `window_tab`; `list_tabs` reports `active` (the window's)
and `agent`. A map handed over by a second copy of Mallet (`open_map` with `focus`) always
opens in the window.

The agent can read the user's side without driving the window. `get_user_view`
(`tools/user_view.rs`) is answered before the swap, so it reports the window's tab and map,
the user's selection and face selection, tool, grid, camera and 2D views, the viewport
slots on show (`viewports_on_show`), and `same_tab`.
`select` with `user_selection` has its arguments rewritten before the swap to add the
user's selected ids, and is refused unless the agent's tab is the window's, since ids belong
to one map. `screenshot` with `view: "user"` also runs outside the swap and so renders the
user's view.

How a call runs: `tools::call` takes the editor for the length of most calls. The content
tools (`preview_materials`, `describe_material`, `preview_models`, `describe_model`,
`list_soundscapes` and `describe_soundscape`) only gather what they need while they hold
it, and hand back a `Job` that reads the game's files and draws without it, so the window
keeps drawing while a sheet of thumbnails is made. A job gives lists that were slow to
make, such as every material of the game, back to the editor to keep. The pictures are
contact sheets put together on the CPU by `sheet.rs`: thumbnails in a grid with a caption
under each, in egui's monospace typeface. Model thumbnails come from `model_render.rs`,
the painter the model browser uses.

`batch` (`tools/batch.rs`) runs several calls in one request, each through the same path
as a call that comes alone, so the editor is let go of between them. `tools::call` notes
where the undo history of the agent's map stood before and after every call (a
`HistoryMark`). When nothing else changed the map in between, the steps the batch added
are joined into one with `History::join_latest`, or undone when a call failed and the
batch asked for that.

Answers are JSON laid out by `mcp::json_text`: an array or object that fits on a line
stays on it, and only longer ones are broken up, which takes a fraction of the text of
pretty-printed JSON.

Which prop classes a model works as comes from `PropTraits::class_problem` in
`mallet-content`, which follows the Source SDK: VBSP's `IsStaticProp` (`$staticprop`, and
no `prop_data` unless it has `allowstatic`) and the game's `CBaseProp::Spawn` (a
`prop_physics` needs prop data, any other prop must not have it, and the `_override`
classes skip the check). The model browser uses the same rules for its warnings, its kind
filters and the class it gives a new prop (`PropTraits::default_class`). Check for Problems
(`problems.rs`) uses them for the props in the map: it reads the traits of each model once
with `mallet_content::prop_traits`, whatever the number of props that use it, and its Fix
gives a prop the class `PropTraits::replacement_class` names, with the edits a class change
in Object Properties makes. It also removes the keys that still hold a default of the old
class and that the new class lacks, so a fixed prop does not come back as one with unused
keyvalues.

Tools:

| Tool | What it does |
| --- | --- |
| `get_status` | Open map, counts, bounds, grid, camera, 2D views, undo/redo state, how many models are loaded, still loading or failed, what the lighting preview drew last, and under `on_disk` how the map's file stands to it: `same`, `newer`, `unreadable` or `missing` |
| `set_game_dir` | Mount a game's content for textures and remember it |
| `batch` | Several tool calls in one request, in order; their edits become one undo step, and a failing call stops the batch, is passed over or has the batch undone |
| `new_map`, `open_map`, `save_map` | Start an empty map or load a VMF or `.mallet` map in a new tab (`focus` also brings the window to the front); save in place or to a new path, the extension picking the format. A file another program changed is only replaced with `overwrite` |
| `export_map` | Write a copy of the map in either format without switching to it |
| `reload_map` | Read the open map's file again in place, after another program wrote it. Mallet does so by itself within about two seconds for a map without unsaved changes; unsaved changes need `discard` |
| `insert_map` | Paste every brush and entity of another map file into the open map as one undo step, with its VisGroups matched by name |
| `get_user_view` | What the user has in the window while the agent works in its own view: the tab and map, selected objects and faces, tool, grid, camera and 2D views, and the viewport slots on show |
| `list_tabs`, `switch_tab`, `close_tab` | Work with the open map tabs; closing unsaved work needs `discard`, and `list_tabs` names the autosaved copy of a tab with unsaved changes and says with `on_disk` whether another program changed a map's file |
| `list_entities`, `get_entity` | Browse entities, filtered by classname, targetname, key values (`*` stands for any text), a box and the selection, with extra keys on request, or counted by class |
| `list_solids` | Brushes with the box around each, their entity and their materials, filtered by entity, material, box and selection |
| `set_entity_key`, `remove_entity_key` | Undoable key edits. Line breaks in a value become spaces and quotation marks become apostrophes |
| `set_entity_keys` | Set or remove several keys on several entities as one undo step |
| `get_selection`, `select`, `clear_selection` | Read or change the selection: by ids, by class, material and box, the user's selection in the window (`user_selection`), or everything at once; a large selection comes back as ranges of ids |
| `trace_line` | The first brush face each of some lines meets, passing through tool brushes: for finding floors and walls and checking lines of sight |
| `move_selection`, `clone_selection`, `delete_selection` | Undoable selection edits; moves keep textures locked |
| `propper` | Turn the selection into compiled models as Hammer++'s Propper++ does: one per group or brush entity, with a QC, reference and collision SMDs and model versions of brush materials, compiled by StudioMDL and put in the map in place of the geometry, which goes to the hidden Propper VisGroup; `compile` false only writes the files, `skins` adds skins, `keep_lods` keeps the props' levels of detail `atlas` bakes the materials, displacement blends of two and four textures included, into one texture with its own texture coordinates `ao` bakes ambient occlusion onto it, `bake_decals` takes along the overlays and decals on the brushes `subdivide` splits edges longer than `subdivide_size` and `origin_point` puts the model's origin at a point of the map |
| `export_selection` | Write the selected brushes, displacements and prop models, with the overlays and decals on those brushes unless `decals` is false, as glTF (`.glb`, or `.gltf` with a `.bin` and PNG textures), one primitive per material, displacement blends with their first texture alone, Y up, in metres unless `metres` is false, with `origin` at the geometry's `center` (the default), its `base` or the `map` origin |
| `copy_selection`, `cut_selection`, `paste` | Hammer's clipboard, shared by every tab; `paste` takes Paste Special's copies, offset, rotation, naming and grouping options |
| `resize_selection` | Stretch the selection to a new bounding box, like dragging its handles |
| `transform_selection` | Scale, rotate and move the selection in one step around its centre, the pivot, the origin or a point |
| `flip_selection`, `snap_selection_to_grid`, `align_selection` | Hammer's Flip Objects, Snap Selected to Grid and Align Objects |
| `set_pivot` | Place or reset the pivot rotations turn around |
| `create_block`, `create_arch` | Box brush or one of Hammer's primitives (wedge, cylinder, spike, sphere) between two corners, like the Block tool, with a material for each way its faces point if wanted, or an arch as the Arch Properties dialog makes it |
| `tie_to_entity`, `move_to_world` | Hammer's Tie to Entity and Move to World: make the selected brushes a brush entity, or add them to one, and put brush entities' brushes back into the world |
| `group_selection`, `ungroup_selection` | Hammer's Group and Ungroup |
| `hide_selection`, `hide_unselected`, `show_all_hidden` | Hammer's QuickHide: hide the selection or everything else, and show what QuickHide hid again |
| `list_visgroups`, `create_visgroup`, `move_selection_to_visgroup`, `set_visgroup_visible`, `edit_visgroup`, `delete_visgroup`, `select_visgroup` | Hammer's VisGroups: list the user's and the automatic groups, make a group from the selection, move objects in and out, show and hide groups, rename, recolour and remove them, and select their members |
| `check_for_problems` | Hammer's Check for Problems, props whose class loses their model, wrong corners saved for Hammer++, and line breaks and quotation marks a map file cannot hold, optionally fixing what it can |
| `make_hollow`, `carve` | Hammer's Make Hollow and Carve: walls of a set width in place of the selected brushes, and their shape cut out of the brushes they overlap |
| `carve_with_props` | Carve with Props: a hole that fits each selected prop, cut into the brushes it reaches into from the box around its model or from its collision model, carried through thin brushes unless told otherwise |
| `merge_brushes` | Merge Brushes: with `mode` set to `exact` (the default), one brush when the selected brushes fill a convex shape, else a failure that says how much a hull would add; `hull` wraps them in their convex hull; `parts` merges only the groups that do form convex shapes. Returns the selection and a message |
| `clip_selection` | Cut the selected brushes along the plane through three points, keeping both halves, the front or the back, like the Clipping tool |
| `create_entity` | Point entity of any class at a position, with extra keyvalues, like the Entity tool |
| `create_overlay`, `create_decal` | Place an overlay or decal on a brush face, like the Overlay and Decal tools; overlays get their basis and the faces they reach filled in, and a decal may go on a face an instance places |
| `create_displacement`, `destroy_displacement`, `get_displacement` | Hammer's Create and Destroy on brush faces, and a displacement's power, corners, bounds, collapsed vertices and, on request, every vertex's position, alpha and blend weights |
| `paint_displacement` | Paint Geometry and Paint Alpha: a stroke of brush dabs at world points, one undo step |
| `sculpt_displacement` | Hammer's Sculpt tool: Push, Carve, Smooth or Blend along points of the camera viewport, one undo step |
| `edit_displacements` | Sew, Select Adjacent, Subdivide, Noise, Invert Alpha, the elevation, scale and power attributes, collision flags, Reset Shape, Reset Alpha, Smooth and Blend by slope or height |
| `undo`, `redo` | Step the shared history |
| `set_grid`, `center_views` | Grid size, Snap to Grid, Show Grid and the 3D grid (`show_3d`), and framing |
| `set_cordon` | Add, change or remove one of the map's cordons (its name, box and switch), or switch all of them on or off; `get_status` reports the list |
| `set_viewport_type` | Switch a viewport slot between 3D (textured, wireframe, lighting preview) and 2D types. In the agent's own view, the four slots 0 to 3 start as the standard views, whatever the window shows |
| `list_lights` | The map's lights as the lighting preview reads them, the sky light, fog, sky, texture lights in use, the latest frame's lighting numbers and, optionally, the lighting entity catalogue |
| `sound_preview` | What the sound preview plays: the soundscape entity in charge, every voice with its volume, distance and the gain of each speaker, the scripts read and the mix's peak level; optionally the map's sound entities, the game's soundscape names and what one soundscape plays; turns the preview on or off, listens to a soundscape by name and reloads the scripts |
| `show_soundscape_browser` | Open the soundscape browser with a search |
| `show_sound_browser` | Open the sound browser with a search |
| `list_sounds` | The game's sound files by path under `sound/`, or its game sounds from the sound scripts and Lua `sound.Add` calls with their channel, sound level, volume and pitch ranges and files |
| `show_instance_browser` | Open the instance browser with a search |
| `list_particle_systems`, `describe_particle_system`, `preview_particle_system` | The game's and the map's particle systems with the file each is in and whether the game loads it; what one is made of, its children, control points and the functions Mallet does not run; and a picture sheet of one at several moments, drawn with `particle_preview.rs` |
| `play_particles` | Pauses, resumes, restarts and speeds up the particle systems of the 3D views |
| `list_soundscapes`, `describe_soundscape` | The game's soundscapes, read straight from its scripts on every call, and what one plays line by line, with the sound files the game lacks and the positions the map's entities are missing |
| `soundscape_at` | Which soundscape a player hears at points of the map, with the nearest soundscape entities and whether each is in range and in sight |
| `set_camera`, `set_view_2d` | Aim the 3D camera, pan and zoom the 2D views |
| `screenshot` | PNG of one or all viewports, rendered offscreen at full size or scaled down, from the agent's view or the user's (`view: "user"`), or of the whole window (`window`). With `view: "user"` and `viewport: "all"`, the window's viewports are laid out as the user arranged them, without the ones they closed; asking for a view they closed fails. Says so when models, textures or light were not ready in time |
| `set_entity_outputs` | Replace an entity's outputs |
| `add_entity_outputs` | Add outputs to an entity and report what each reaches and anything wrong with it |
| `list_connections` | Every output in the map, or those of one entity, a filter or with issues only |
| `describe_entity_class`, `list_entity_classes` | Entity classes from the FGD files |
| `set_fgds` | Read entity classes from chosen FGD files |
| `show_properties` | Open or close Object Properties on a tab: keyvalues, outputs, inputs, flags, model or visgroups |
| `get_settings`, `set_settings` | Read and change Mallet Options, with the programs found for each tool. `interface.viewports`, `interface.docks` and `interface.panels` arrange the window |
| `list_compile_presets`, `set_compile_preset`, `delete_compile_preset` | Compile presets, with each step's command for the open map |
| `compile_map` | Save and compile, returning at once or waiting up to `wait_seconds`. Returns an `id`; while another compile runs, the map is queued (`state` "waiting" with its `place`) instead of failing, and `wait_seconds` waits for that compile. Like `save_map` it replaces a newer file only with `overwrite` |
| `compile_status` | Steps, progress, problems, leak and output of a compile: the one with `id`, or else the running or latest one. Also lists `queue` and `finished` |
| `cancel_compile` | Stops the running compile; with `id`, takes that compile out of the queue or stops it; with `all` true, stops the running compile and empties the queue |
| `show_compile`, `show_options`, `show_about` | Open the compile window or Mallet Options on a tab (Options can also open on a search of every setting), or Help > About |
| `list_recent_maps` | The maps opened or saved lately, latest first |
| `load_pointfile`, `clear_pointfile` | Show or hide a leak line; loading reports the entity that leaks, the hole, the brushes around it and what in the hole does not seal |
| `load_portal_file`, `clear_portal_file` | Show or hide VBSP's portals; loading reports the portal and visleaf counts and the 512-unit areas with the most portals |
| `check_for_leaks` | Run VBSP alone on a copy of the open map, as Map > Check for Leaks does |
| `list_materials` | The game's materials, filtered, or the ones the map uses with counts |
| `get_faces`, `select_faces`, `pick_face` | Brush faces: details, texture tool selection, and the face under a camera pixel, which `pick_face` can also put on an entity's side list |
| `set_faces` | Material, scale, shift, rotation, lightmap scale, alignment and justify, as one undo step |
| `replace_material` | Replace a material in the map or the selected faces |
| `preview_materials`, `describe_material` | A picture of material thumbnails to choose from, and everything about one material: its textures, the one the texture browser shows for a blend, size, alpha, sky, nodraw or tool, surface property, texture light, source and VMT |
| `show_texture_browser` | Open the texture browser with a search |
| `list_models` | The game's models, filtered, or the ones the map's entities use with counts |
| `preview_models`, `describe_model` | A picture of models to choose from, and everything about one model: its box around the origin, the prop classes it works as, skins, body groups, the sequence it is posed in (`sequence` picks another) and materials, with pictures from four sides |
| `show_model_browser` | Open the model browser with a search |
| `send_input` | Key presses, clicks and drags fed into the window as if a user made them, in a viewport or anywhere in the window (`window`, in screenshot pixels); refused while agents work in their own view; a `move` action rests the pointer somewhere without a press |

`send_input` queues synthetic egui events that `MalletApp::raw_input_hook` feeds into the
window one frame at a time, so they take the same path as real input. The tool returns
once the window has handled them. Unlike the other tools it needs the window to be drawing,
so it fails if the window stays minimized. Use it to test tools and shortcuts end to end.

The repository's `.mcp.json` registers the server for MCP clients such as Claude Code.
Mallet has to be running for the tools to connect.

Adding a tool: describe it in `tools::definitions`, or in the `definitions` of the module
under `tools/` it belongs to, handle it in `tools::run_checked`, and make any map change
through `Editor::apply_edit` so it stays undoable. A tool that reads or draws much of the
game's content is a content tool instead: name it in `CONTENT_TOOLS` and have it return a
`Job`.

## Updates

`update.rs` checks GitHub for a newer release, downloads and verifies it, and swaps it in for
the running program. `app/update_window.rs` draws the update notice in the menu bar and the
Update Mallet window.

## Roadmap

[ROADMAP.md](ROADMAP.md) lists the Hammer and Hammer++ features still to come, grouped
into milestones.
