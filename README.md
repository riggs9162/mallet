<p align="center">
  <img src="branding/mallet.svg" width="128" alt="Mallet's icon: a white mallet on a black circle">
</p>

<h1 align="center">Mallet</h1>

<p align="center">A Hammer-style level editor for Source engine VMF maps, written in Rust.</p>

Mallet opens and saves VMF files without losing anything, has its own faster `.mallet`
map format, and shows maps in Hammer's four-viewport layout, which you can rearrange, with textured brushes and prop models in 3D. It has Hammer's
Selection, Block and Entity tools with scale, rotate and skew handles and a Hammer++-style
3D transform gizmo, Overlay and Decal tools that show posters, stains and graffiti where the
game will, Object Properties driven by the game's FGD, map tabs,
a CompilePal-style compile window with presets, content packing, Workshop add-ons, SourceCubemap
and leak lines,
Hammer's texture tool with a texture browser that loads every mounted game's materials,
Hammer's displacements with painting, sewing and blended textures, a
model browser with thumbnails and a preview you can turn, and
a Hammer++-style 3D Lighting Preview that lights the map with every Source light entity, and a
sound preview that plays the map's soundscapes and ambient sounds as the game would.
Mallet also checks for newer releases and can install one in place.
It is a work in progress: see the [roadmap](docs/ROADMAP.md) for what comes next.
The [Mallet Wiki](https://riggs9162.github.io/mallet/wiki/) includes a first map walkthrough,
tool guides, shortcuts and a searchable automation reference.

## Running

```bash
cargo run --release -p mallet -- path/to/map.vmf
```

While working on Mallet itself on Windows, `tools\watch.ps1` rebuilds it whenever a
source file changes and restarts it on the new build. A failed build leaves the running
window alone. Mallet still asks about unsaved maps before it restarts:

```powershell
.\tools\watch.ps1 path\to\map.vmf
```

On Linux you need the usual wgpu system libraries first:
`libxkbcommon`, `libx11`-and-friends (X11 development packages), `libwayland`,
and the Vulkan loader — on Debian/Ubuntu:
`sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libvulkan-dev`.
Both X11 and Wayland are supported.

The 3D view shows textures from a Source game. On first start Mallet looks for Garry's
Mod, Half-Life 2, the Source SDK Base 2013 games, Counter-Strike: Source, Alien Swarm or
Lambda Wars in your Steam libraries; choose another with Tools > Game Folder... (the folder that contains
`gameinfo.txt`). Steam itself is found at `C:\Program Files (x86)\Steam` on Windows, or
`~/.steam/steam` (then `~/.local/share/Steam`, then the Flatpak and Snap folders) on Linux, together with every library in
its `libraryfolders.vdf`. For Half-Life 2 it picks
`hl2_complete` when it is there, which adds Episode One and Episode Two to the content
of `hl2`. A mod that lives outside its base game, such as a Mapbase mod
in `steamapps/sourcemods`, works too: Mallet reads the `SteamAppId` in its `gameinfo.txt`,
finds that game (Source SDK Base 2013, say) in your Steam libraries and mounts the
Half-Life 2 content the mod lists from there. If that game is
missing, the status bar names it; install it or set the Steam folder in Mallet Options. Games of the Alien
Swarm engine branch, such as Lambda Wars, work as well: the `pak01_dir.vpk` in each folder
they search is mounted as the engine does, the FGD their `gameinfo.txt` names with
`GameData` is read from the game folder, and because they ship neither `base.fgd` nor
compilers, both are borrowed from an installed Alien Swarm (a free download on Steam).
Their models, whose mesh files are laid out differently from Half-Life 2's, load too.
The choice is saved in `%APPDATA%\Mallet\config.json` on
Windows and `~/.config/Mallet/config.json` on Linux.

Compiling uses the game's own tools: on Windows the usual `bin/win64` exes (and the
Hammer++ builds). On Linux, Source games ship few or none of these (GMod and the
Source SDK bases have none; CSS only `bspzip`), so install the Tools++ compilers that
accompany Hammer++: their Linux builds are native binaries, and Mallet finds
`vbsp++`, `vvis++`, `vrad++` and `bspzip++` on PATH (typically `~/.local/bin`) or in the game's
`bin` folders automatically. They can also stay in any folder: choose one of them in
Edit > Mallet Options > Compile tools (Browse lists every file on Linux) and the others
are found beside it. A tool unpacked without its executable bit is marked executable
when it first runs, the compile window offers the Hammer++ options for the `++` names,
and the tools are given your Steam folder as `STEAM_PATH` unless you set that yourself.
Tools++ has no VBSPInfo for Linux, so when the VBSPInfo program is not found (on any
system) the VBSPInfo step writes Mallet's own report instead: the compilers' table of
what the BSP holds against the engine's limits, Garry's Mod's raised ones for a Garry's
Mod map and the Source SDK 2013's otherwise, with a warning for anything over 80% full.
It reads maps that BSPZip compressed too, and takes `-size` and `-liststaticprops`; the
other options need the program. Any other
step set to continue on error whose program is missing is skipped with a warning
instead of stopping the compile. To test a map, the Run game step starts the game's
Linux start script (`hl2.sh`) when the game has one. When the game is the Windows build
that Steam runs through Proton (such as `gmod.exe`), Mallet asks Steam to start it with
`steam -applaunch` (or the Flatpak Steam), so the Proton version picked in Steam is used.
Steam will not start a game that is already running, so when `-hijack` is among the Run
game step's extra arguments and the game is open, Mallet instead runs `gmod.exe` straight
through the Proton build, Steam Linux Runtime and prefix the running game uses (read from
its `compatdata/<appid>/config_info`), so the running copy can load the new map. This route
is new and not yet confirmed on every setup, and it is skipped for the Flatpak build of
Steam; if the open game does not change map, close it and compile again. GMod's entity definitions (`*.fgd`) are not loose on
disk; fetch `base.fgd`, `halflife2.fgd` and `garrysmod.fgd` from the Facepunch/garrysmod
repository into the `garrysmod` folder, or list them in Mallet Options.

Prop entities with a `model` key show their model in the 3D view, with the skin and
body groups their `skin` and `body` keys pick, placed by `origin`, `angles` and
`modelscale`. A `prop_scalable` has the size that `SetScaleX`, `SetScaleY` and `SetScaleZ`
from a `logic_auto` give it as the map starts. A `prop_door_rotating` shows the handle its `hardware` key picks.
An animated model is drawn in the pose the game starts it in: the sequence a dynamic prop's `DefaultAnim` names, or
else the one its `sequence` key numbers, or its first, at the point of it its `cycle` key
gives, so a gate modelled open but idling closed stands closed and a ragdoll shows the pose
it falls from. The Model tab of Object Properties sets all three.
Models the game does not have stay as entity boxes; `get_status` lists why they failed.

A map opens without waiting for its models. Those that take longer than a moment to read, as
on a slow or busy disk, load in the background: you can look around and edit meanwhile, their
props show as empty boxes in the 2D views and turn into the models as they arrive, and the
status bar counts how many are left. Aligning, flipping, snapping or exporting props that
still wait loads their models first, so it works with their real size.

As in the game, a prop past its fade distance (`fademaxdist`) is not drawn, and a distant
prop is drawn with the simpler level of detail its model carries for that size on screen,
switching at the model's own `$lod` distances. Both keep big maps quick; turn either off in
Options > Viewports to see every prop at full detail. A prop's faces show from their front
only, as in the game, so a model with faces turned inside out has the same holes in Mallet,
and one without a back shows nothing from behind. Materials with `$nocull`, such as foliage
and curtains, show both sides. The model browser's pictures follow the same rule, and
Options > Viewports > One-sided props turns it off, so that every face shows from both
sides. Blended displacement ground is uploaded to the
graphics card once rather than every frame, and flying the 3D camera no longer redraws the
2D views, so a large outdoor map stays smooth to fly through. Maps with more geometry than
one graphics buffer holds are spread over several, so a whole district of displacements
opens instead of stopping Mallet.

Without a path it starts with a new, empty map, like Hammer. You can also open a map with
File > Open or by dropping a `.vmf` or `.mallet` file onto the window.

## Multiplayer

Use **File → Multiplayer** to edit a shared map over a trusted LAN or through
a standalone HTTPS server. See [hosting and joining a room](https://riggs9162.github.io/mallet/wiki/multiplayer/)
for Pelican setup, map limits and overlapping edits.

Guests can delete, move and edit different objects at the same time. Mallet merges
independent changes automatically, including edits inside shared instances. When
two changes conflict, the shared tab keeps the server’s version of that change.
A separate **Recovered** tab holds your local copy so you can review it while
multiplayer stays connected.

## Debug mode

Every Mallet has a debug mode built in; there is no separate program to download. It turns on
by itself when you start Mallet from a terminal, and then logs there what it does:

```powershell
mallet.exe --overlays chunks path\to\map.vmf
```

You can also turn it on with Help > Debug Mode while Mallet runs. It adds a Debug menu with
overlays for the 3D and 2D views, windows with measurements, and a console to type commands
into; type `help` there for all of them. On Windows a terminal does not wait for a program with
a window, so commands go into that console and not into the terminal.

| Option | What it does |
| --- | --- |
| `--debug` | Turns debug mode on, and opens the map in a Mallet of its own even when one is running |
| `--no-debug` | Leaves debug mode off, also in a terminal |
| `--overlays <a,b>` | Starts with these overlays on |
| `--windows <a,b>` | Starts with these debug windows open |
| `--verbose` | Also logs details meant for developers |
| `--help`, `--version` | Shows the options or the version |

`MALLET_DEBUG=0` or `MALLET_DEBUG=1` decides it for every start. The log can go to a file, as in
`mallet.exe --debug 2> mallet.log`, which is useful to attach when you report a problem. It names the maps you
opened and their folders, so look through it first.

The overlays, by the names the options and the console use:

| Overlay | What it shows |
| --- | --- |
| `chunks`, `props` | The boxes brush faces are drawn in, and the props, coloured by what became of them: drawn, hidden behind something, out of view or too far away |
| `cost-triangles`, `cost-calls` | The same boxes from cheap to expensive, by triangles or draw calls |
| `frustum` | What the 3D camera takes in, in the 2D views |
| `lights`, `light-count` | How far each light of the lighting preview reaches and which have shadow maps, and how many lights share a place |
| `bounds`, `ids`, `normals`, `vertices`, `axes`, `displacements` | Boxes, ids, face directions, numbered corners, texture directions and displacement triangles, of the selection or of what is near |
| `suspects` | Tiny faces, very short edges, plane points off their face and brushes that are not convex |
| `events` | The latest log entries in a corner of the 3D view |

The windows are `timings` and `frames` (where frame time goes, with slow frames kept to look at
later), `memory`, `system`, `renderer`, `inspector` (everything Mallet holds about the selected
object), `suspects`, `state` and `console`. System has a Copy report button for bug reports; the
report names no maps, folders or people.

Some commands: `freeze` keeps the culling results of one moment, so you can fly around and see what
was left out; `select` and `goto` find a brush, entity or side by its id; `camera` shows or sets
the camera's place; `slow 30` counts frames of 30 ms and more as slow; `savelog` writes the log to
a new file. Which light has a shadow map and how much memory textures take are estimates.

On Windows, closing the terminal closes the Mallet started from it. Maps with unsaved changes are
copied to the autosave folder first, and the next start offers them back. Ctrl+C in that terminal
does nothing to Mallet.

## Updates

Mallet checks the releases at github.com/riggs9162/mallet when it starts and every two
minutes while it is open, so a new release shows up soon after it is published. Restarting
does not check sooner than that. A debug build made for development never checks by itself.
To turn the check off, go to Edit > Mallet Options > Interface and switch off "Check for
updates automatically" in the Updates card.

When a newer release exists, the menu bar shows an "Update available" button with its
version. It opens the Update Mallet window, with the installed and new versions, the release
notes and the buttons Install and Restart, Release Page, Skip This Version and Later.

On Windows, Install and Restart uses a compressed copy of the program when available.
It unpacks the program as it downloads and checks the same SHA-256 as the regular `.exe`.

Install and Restart downloads the Windows program (or the Linux `.tar.gz`) into the
folder Mallet runs from, checks it against the release's published SHA-256 checksum and swaps
it in for the running program. On Windows the old program is renamed to `mallet.exe.old` and
deleted the next time Mallet starts. Mallet then closes the normal way, so it still asks about
maps with unsaved changes. Cancel keeps it open, and the new version starts next time instead.
When it does close, the new version starts with the map that was in front reopened.

If Mallet's folder cannot be written to, or the checksum does not match, nothing is replaced,
and the window offers the release page to download it by hand. If a release's Linux download
is not uploaded yet (it is added shortly after the release is published), the window says so and
asks you to try again shortly.

Help > Check for Updates... checks at once and opens the same window, even for a skipped
version. Help > About Mallet shows whether this is the newest version.

## The .mallet format

Maps can be saved as VMF, which every Source tool reads, or as `.mallet`, Mallet's own
binary format. A `.mallet` file holds the same map, so nothing is lost either way, but
stores face planes and texture axes as numbers rather than text and every repeated string
once. On a 28.5 MB VMF it is 2.8 MB, opens in about a third of the time and saves about
four times faster. Save As picks the format by the extension, File > Export a Copy writes
the map in either format without switching to the copy, and Mallet tells the formats
apart by their contents, so a renamed file still opens. The compilers only read VMF, so
compiling a `.mallet` map first writes a VMF copy to a `mallet_compile` folder beside it
(Mallet Options > Compiling can name another); the BSP and logs end up there too. The layout is described in
[crates/mallet-format](crates/mallet-format/src/lib.rs).

Edit > Mallet Options > Files chooses the format Save As offers first for new maps, and
sets up Windows for your account: `.mallet` files open in Mallet with its icon, and VMF
files can list Mallet under "Open with" while Hammer stays their default. (This file-type
setup is Windows-only; the section hides itself elsewhere.) Opening a map from Explorer
while Mallet runs adds it as a tab in that window instead of starting a second Mallet, as
Hammer does.

## Autosave and crash recovery

Every five minutes Mallet copies each map that has unsaved changes to an autosave folder,
as Hammer does, so a power cut or a frozen computer costs a few minutes of work at most.
The copies are named like `rp_city_autosave_0007.vmf`, in the map's own format, with the
highest number the newest. Five are kept of each map, and the oldest of any map go once
the folder passes 500 MB. The map's own file is only ever written when you save. An
autosave waits until you let go of the mouse and writes in the background, so it does not
get in the way, and the status bar says when one was made.

If an error stops Mallet, it first copies every map with unsaved changes to the autosave
folder, then says what went wrong and where the copies are, as Hammer++ does. The next
time Mallet starts after it did not shut down correctly, whether it crashed, was ended
from the Task Manager or the computer lost power, it lists the maps that had unsaved
changes and offers to restore them from their copies. A restored map opens under its own
name with unsaved changes, and nothing is overwritten until you save it. Choosing not to
restore leaves the copies in the folder.

Edit > Mallet Options > Files turns autosave off, sets the time between autosaves, the
number of copies and the space they may take, and picks the folder: `%APPDATA%\Mallet\autosave`
on Windows and `~/.config/Mallet/autosave` on Linux unless you choose another.

## Maps another program writes

Mallet watches the file of every open map, whether its tab is in front or not. When another
program writes a `.vmf` or `.mallet` file that is open, such as a script that generates part of
your map, what happens depends on the tab:

- **Without unsaved changes**, Mallet reads the file again by itself, within about two seconds.
  The tab, the camera, the 2D views, the grid and what the VisGroups and QuickHide hide stay as
  they are, and so does the selection where its objects are still in the map. The undo history
  starts over. The status bar says that the map was reloaded.
- **With unsaved changes**, nothing is replaced. Mallet asks what to do: keep your changes, save
  them to another file and then load the version on disk, or load it and lose them. When you
  keep them, the tab shows a warning sign, and you are asked again only when the file changes
  once more.

A save never replaces a version of the file you have not seen without asking first, and neither
does a compile that saves the map. The questions about closing a tab or Mallet say so as well.

Mallet waits until a file has been left alone for a second and the other program is done with it,
so several quick writes end in one reload. A file that is empty, cut off or broken does not
replace the open map; the status bar says why it could not be read. When a file is deleted or
moved away, its map stays open, and saving writes it again.

## Layout

The window follows Hammer++ at first: menus with an icon toolbar underneath, browser-style map
tabs, the tool palette on the left, the four viewports, and an object panel on the right.
Tools that are not built yet are shown greyed out. Each tab is its own map with its own
views, camera, selection and undo history; a dot marks unsaved changes, and a warning sign a
map whose file [another program changed](#maps-another-program-writes) meanwhile.

Drag a line between two viewports to resize them. Two lines that continue each other across a
third line move together, and dragging the point where they cross that line moves all three.
Hold Shift to move only the line under the pointer. A line dragged on its own to within a few
pixels of the line it could continue joins that line again. Double-click a line or a crossing
point to put it back in the middle. Autosize Views (Ctrl+A, View > Viewport Layout > Autosize
Views) puts every line back in the middle at once.

The object panel is made of five separate parts: Selection (the selection mode and the size and
centre of what is selected), Texture, Transform, New objects (the Block and Entity tools) and
VisGroups. They start stacked in the right dock. Each one folds away with the arrow beside its
name, or a click on the name. A dock scrolls when its parts are taller than the window. When a
part is narrow, its rows wrap and long labels end in an ellipsis, with the whole text shown when
you point at them.

Drag a part's name to move it. Dropped onto another part's name, the two share one place as
tabs: click a tab to show its part, and drag a tab along the row to change the order. Dropped
onto the upper or lower half of a docked part, it stands on its own above or below it. Dropped
onto the empty space of a dock, it goes to the bottom of that dock. Dropped onto the left or
right edge of the viewports, it starts the dock on that side, or joins the bottom of it. Dropped
onto the bottom edge of the viewports, it goes into the bottom dock. Dropped anywhere else, it
floats over the window in a window of its own, placed where it was let go. While the name is
dragged, the place it would take is marked: a line where a tab or part would go, a band at the
edge of the viewports, or the outline of a floating window.

A floating window can hold several parts as tabs too: drop another part's name on it. Drag its
empty space to move it, and its corner to resize it. It scrolls when it is short. The cross in
its corner hides the part on show. Right-click a part's name for a menu of Left, Right, Bottom,
Floating and Hidden. View > Panels lists the same for every part, and is where a hidden part is
brought back. Mallet Options > Interface > Panels has the same choices. Each side dock has a
width of its own, set by dragging the edge that faces the viewports. Double-click that edge for
the starting width. A side dock is made wide enough for the dialog in front of it, and widens
itself when a form's contents would be cut off. One side dock can take up to 0.6 of the window's
width. With both side docks on show, each can take up to 0.3, so the viewports always keep room.

Every dialog of Mallet can be docked, thirty-nine in all. Eighteen tool dialogs are Object
Properties, Face Edit, Entity Report, Check for Problems, Map Logic, Cordons, Leak, Edit
VisGroups, Propper, Compile, Multiplayer and the seven browsers (Textures, Models, Sounds,
Soundscapes, Skies, Instances and Particles). Eight other dialogs, which inform you or take a
few settings, are Mallet Options, Transform Dialog, Paste Special, Replace Textures, Map Information, Atlas preview, Update Mallet
and About Mallet. Thirteen questions are Run Map, Go to Brush Number, Go to Coordinates, Make
Hollow, Arch Properties, Merge Brushes, Merge vertices, Move Selection to VisGroup, Tie to
Entity, Unsaved changes on close, Unsaved changes on exit, Map changed on disk and Restore
unsaved maps. File pickers belong to the system and are not part of this.

Until a dialog is docked it is its own window, as before, in the place and at the size it was
left. To dock one, drag its window by the title bar and let go on the names of a group (parts or
dialogs that share one place as tabs), where it becomes a tab, or on an edge of the viewports,
where it starts or joins the dock on that side. Let go anywhere else and the window has only
moved. View > Panels > Dialogs has three submenus, Tool dialogs, Other dialogs and Questions,
which list every dialog with the places it can take (Left, Right, Bottom or Own window; wide
dialogs such as Compile have only Bottom and Own window), and the same menu opens on a
right-click of a docked dialog's name.

A docked dialog takes room only while it is open. Opening it, from its menu entry, shortcut or
button as before, shows it in its dock and brings its tab to the front, unfolding a folded group.
Closing it, with the cross on its tab or the way it always closed, frees the room again, and it
stays docked for the next time it is opened. A tab has a cross only when the dialog's own window
has one, so the questions and Leak have none. The names of a group go on to a second row when
they do not fit its width, and a name longer than the group is cut short. Its name can be dragged
like a part's name: onto another group's names it becomes a tab there, between groups it stands
on its own, onto an edge of the viewports it starts or joins the dock on that side, and anywhere
else it gets its own window again, at that spot. Dialogs and parts mix freely in a group: Object
Properties can be a tab beside Selection, for example. In a side dock, Object Properties, Entity
Report and Map Logic get a box of their own height; drag the edge under the box to make it taller
or shorter. The other dialogs take the room their contents need.

The questions, Update Mallet and About Mallet still open in the middle of the window every time,
but their window can be dragged by its title bar, to move it aside or to dock it. A docked
question shows in its dock when it is asked, and its room is freed when it is answered; it stays
docked for the next time. It is answered with its own buttons (OK, Cancel, Save and so on) as
before, and Enter and Escape work as they did. While it waits for an answer it stays in front of
its group: another tab of the group cannot be shown instead, and the group cannot be folded, so a
question is never lost behind another tab. If another window lies over the place of a docked
question, the question is asked in its own window instead, so it is never asked out of sight. If
a group holds several open questions, the most pressing one is in front: Unsaved changes on exit
first, then Unsaved changes on close, then Map changed on disk, then Restore unsaved maps, then
the others. Of the others, the one whose tab was clicked is in front.

The window has a third dock, along its bottom, between the viewports and the bars at the bottom
of the window. It spans the whole width, with the side docks standing on it, and is shown only
while it holds something open. Its groups sit side by side, each with its names on top and its
pane below. To put a part or a dialog there, drag its name or title bar to the bottom edge of the
viewports. A name dropped on the left or right half of a group already there stands beside that
group. Drag the top edge of the bottom dock to change its height, up to 0.6 of the window's
height, or double-click the edge for the starting height. Compile and the browsers lay out their
contents in columns and need the width, and Mallet Options is wide too, so they dock only along
the bottom, or as a tab of a floating group.

The label in each viewport's corner opens its menu of view types, which also has Split Right,
Split Down, Maximize (Restore Views while one is maximized) and Close Viewport. Split Right and
Split Down cut the viewport in two and open a closed viewport in the new half; when its view type
is on show already, it shows one that is not. There are four viewports at most, so with all four
on show there is nothing left to split. Close Viewport gives the viewport's room to its
neighbour, and the last viewport cannot be closed. In a 3D view the camera and sun buttons beside it open the camera and lighting preview
settings. Their drop-downs can be changed without the settings closing, and clicks on these
buttons and menus never select what is behind them.

Drag a viewport's label onto another viewport to move it. Dropped in the middle, the two
viewports change places. Dropped near an edge, in its outer quarter, the dragged viewport docks
against that edge and the other viewport keeps the rest of its room. The place it would take is
tinted while the label is dragged.

View > Viewport Layout lists ready-made layouts: Four Views; Three Views, Large Left; Three
Views, Large Top; Two Views Side by Side; Two Views Stacked; and One View. The active viewport,
the one the mouse was over last, takes the first and largest place. The same submenu has Split
Active View Right, Split Active View Down, Close Active View, Autosize Views and Reset Viewport
Layout, which brings Hammer's four views back. Mallet remembers the layout and each viewport's
view type the next time it starts.

Each map tab keeps its own 3D view types. A viewport that shows the camera can be 3D Textured
in one tab and 3D Lighting Preview in another, and switching tabs brings back what that tab
had: textured, shaded textured, wireframe or lighting preview. A new tab starts with the
types of the tab it was opened from. The layout itself is the same in every tab: where the
viewports lie, which of them show the camera and which 2D view the others show.

Saving a map keeps its 3D view types in the map file, beside the camera and the grid, in VMF
and in Mallet's own format. Opening the map brings them back, so a map you saved in the
lighting preview opens in the lighting preview, also after a restart and on another computer.
Like the camera, a view type is not an edit: changing it does not mark the map as unsaved, and
it reaches the file the next time you save. A map without view types, such as one Hammer
saved, opens with the types on show. If the map was saved from another layout, a camera
viewport that the map names no type for takes the first one it names.

The 3D camera opens where the map was saved from. A new map, or one that holds no camera, starts
it at the origin (0 0 0) with level angles (0 0 0), looking along +X, as Hammer does. View >
Center 3D Views on Selection with nothing selected moves it back until the whole map is in view.

The toolbar and the tool palette can sit against a side, float over the window or be hidden.
The toolbar can sit against the top or the bottom, and the tool palette against the left or the
right. To move one, drag its grip, the six dots at the start of the toolbar or the top of the
tool palette, into the middle of the window and let go: the bar floats where it was let go. Drag the grip to within a quarter of the
window from a side to dock it there. The edge of the viewport area lights up where it will go.
A floating bar moves the same way, by its grip. A floating toolbar can be made wider or narrower
by its corner, and its buttons wrap to fit. The map tabs do not float: they sit along the top or
the bottom, or are hidden, and their grip moves them between the two. The menu bar and the status
bar always stay where they are.

Right-click a bar's grip, or an empty part of the bar, for a menu of its places. View > Panels
has Toolbar, Map Tabs, Tool Palette and each part of the object panel, and Mallet Options >
Interface > Panels has the same choices. Floating is listed beside the other places for the
toolbar and the tool palette. A hidden bar or part comes back from either one. View > Panels >
Reset Panels puts every part back in the right dock, unfolded, at the starting width, and the bars
back where they started. It also gives every dialog its own window again. When the tool palette
and a dock are on the same side, the palette sits next to the viewports and the dock at the
window's edge. With the map tabs hidden, Ctrl+Tab still switches maps. With the tool palette
hidden, its tools keep their keys and their entries in the Tools menu.

Mallet remembers which part is where, which tab is on show wherever parts share a place, the dock
widths, the bottom dock's height, the heights of the boxes in a side dock, and where each
floating window was left, with its size. It also remembers which dialogs are docked and where.
Settings from an earlier version that had the whole object panel on one side, or hidden, or a
custom width, keep that: all five parts start on that side, or hidden, at that width.

The Discord button at the right end of the menu bar, or Help > Join the Discord, opens the
invite to Mallet's Discord server in your browser, where you can ask questions, share maps
and report problems. Help > About Mallet shows the same link.

The toolbar has the buttons of Hammer's Map Operations and Map View toolbars: new, open
and save, undo and redo, cut, copy and paste, Carve, Group, Ungroup and Toggle Group
Ignore (which cycles the selection mode), the three QuickHide buttons, toEntity, toWorld,
Make Hollow and Merge Brushes, centring the views on the selection and maximising the active view, the
grid size with Snap to Grid, Show Grid and Show 3D Grid, the texture and rotation locks, the gizmo,
Check for Problems, Entity Report, Map Logic, Map Properties and Run Map. It wraps onto a second row
when the window is too narrow for one.

As in Hammer++, toolbar toggles (also under View) choose what the 3D views draw besides
the map as the game shows it, in the textured view and the lighting preview alike: Tool
Textures (Ctrl+Shift+F2) shows clip, trigger, hint, skip and the other tool faces the
compilers remove, Nodraw shows nodraw faces, Sky Textures shows sky faces, and Editor
Helpers (Alt+O) shows point entity boxes, editor sprites and the editor models some classes
show, such as AI nodes.

What is selected stands out in the 3D views by what it is. Brushes, displacements,
overlays and ropes turn red with a yellow outline. Props keep their colours and glow
around their shape inside a blue box, as in Hammer++. Entity icons, text and game
sprites turn red with a glow around their own shape: an icon's picture and name, each
letter, or the bright part of a sprite. The glow has the outline's colour, as in
Hammer++, and shows through walls, so a selected light or prop behind one can still be
found. The wireframe view shows the outlines and boxes alone. Mallet Options > Colours
sets the outline colour and the prop box colour; with A colour for each kind switched
on there, each kind glows in a colour of its own instead, yellow for props, orange for
icons, pink for sprites and green for text at first, so a mixed selection can be told
apart at a glance.

Behind everything, where no face covers the view, the 3D views show the 2D skybox
worldspawn's sky name picks (or Garry's Mod's painted sky), as the void past the map
looks in Hammer++. Hide the sky textures to see it through the map's sky faces.

The 3D skybox shows there too, as the game draws it: the room around the `sky_camera`,
seen from where the camera would stand in it and scaled up by the sky camera's `scale`
(16 unless it says otherwise), with the 2D skybox behind it. The map's sky faces open onto
it, so it shows wherever the game would show it, in the textured view and the lighting
preview alike. The draw distance never cuts it short: all of it shows however little of
the map is drawn. Fly into the skybox room to edit it as it is built. View > 3D Skybox, or
the mountains button on the toolbar, turns it off.

Tools > Sky Browser lists every 2D skybox among the game's materials, with the same
search as the other browsers, and shows the clicked one around you in a live 3D preview:
drag to look around, scroll to zoom, double-click to look ahead again, and tick Turn
slowly to let it turn by itself. The sun shows where the map's `env_sun` (or the painted
sky) puts it. Skies with sides missing are marked, and so are those with an HDR version.
A skybox added to or removed from a loose folder joins or leaves the list by itself, and
saving one of its sides again redraws the preview.
Double-click a sky, or press Use as the map's sky, to make it worldspawn's sky name; the
3D views show it behind the map at once, and the browser stays open to try others. The
`skyname` key in Map Properties has a Browse button that opens it too.

The 2D views show the 3D view's camera: a circle where it stands and its view pyramid,
as wide as the field of view and as tall as the 3D view's picture, so you can see what the
camera sees from above and the sides. The camera button beside a 3D viewport's label
holds the field of view, the draw distance, whether the 2D views show the camera, how far
its pyramid reaches and its colour.

## Controls

These follow Hammer++'s default keybindings.

| Keys | Action |
| --- | --- |
| Ctrl+N / Ctrl+O / Ctrl+S | New map tab / open in a tab / save (a new map asks where to save, and a map whose file another program changed asks before replacing it) |
| File > Recent Maps | The maps opened or saved last, the latest first (20 unless Mallet Options > Files says otherwise) |
| Ctrl+F4 / Ctrl+Tab / Ctrl+Shift+Tab | Close tab (asks about unsaved changes) / next tab / previous tab |
| Alt+F4, File > Exit or the window's close button | Close Mallet. Each map with unsaved changes is asked about first, as in Hammer: save it, close without saving it, or cancel and keep working. Nothing is thrown away until Mallet really closes |
| Ctrl+Z / Ctrl+Y | Undo / redo. They step through selection changes as well as edits, in the order they happened: after selecting something, Ctrl+Z goes back to what was selected before and Ctrl+Y selects it again. Faces selected with the texture tool are stepped through the same way. A box drag is one step, going back to a selection never marks the map as changed, and each tab keeps its own steps |
| Ctrl+X / Ctrl+C / Ctrl+V | Cut / copy / paste the selection; Shift+Delete, Ctrl+Insert and Shift+Insert work too. Paste centres the objects under the cursor in a 2D view, snapped to the grid. In a 3D view it sets them down on whatever is under the cursor, as a click there would pick it: a brush face, a prop, what an instance places or another entity's box, so they land on a floor, against a wall, under a ceiling, on a table or on a road tile. A prop rests there by its model's box, not its origin, so it sits on top instead of sinking in, while its origin stays on the grid; an instance rests by its origin. They then follow the mouse over all of these until a click drops them; Escape takes the paste back. With the cursor over neither, they go to the middle of the 2D view used last |
| Ctrl+Shift+V | Paste Special: several copies, each moved and turned from the one before, renamed or grouped |
| Shift+S / Shift+B / Shift+E / Shift+A | Selection tool / Block tool / Entity tool / Texture application |
| Shift+C | Camera tool: drag with the left button in a 3D view to turn the camera where you look, and with the right button to slide it across the view. In a 2D view every camera of the map shows as a blue circle with a line to where it looks: drag from empty space to put the camera there, aimed where the drag ends (hold Shift to add another camera instead), drag a circle or a line's end to move or re-aim that camera (Ctrl moves both), Page Up and Page Down switch cameras and Delete removes the one shown. Cameras are saved in the map, as Hammer saves them |
| Shift+K / Ctrl+Shift+K | Cordon tool: draw, move and resize the picked cordon in the 2D views / switch all the cordons on or off. These two keys are Mallet's own. See [Cordon](#cordon) |
| Shift+G | Magnify tool: left-click a 2D view to zoom in and right-click to zoom out, around the cursor |
| Alt+Enter or double-click | Object Properties for the selection: keyvalues, outputs, inputs and flags from the game's FGD. The Flags tab lists every flag a class has, with its bit number as in Hammer, those it inherits included, such as all of `trigger_teleport`'s. The Model tab, for an entity with its own model, picks the skin, the sequence it is posed in and the frame, as Hammer's does: the 3D view shows the pose, a ragdoll falls from it and a dynamic prop starts playing from it. It writes `skin`, `sequence` and `cycle`, and `DefaultAnim` for classes that have it; a static prop has only skins. Angles get Hammer's compass with Up and Down, models a Browse... button, and colours a colour picker; fields apply when you leave them, and Apply applies what is still being typed. Text you paste goes in as one line: line breaks become spaces, or go at either end, spaces at the end go, and quotation marks become apostrophes, as a map file cannot hold them. A `\n` typed as two characters, as in an `editor_text` message, stays. Turn SmartEdit off to see every key as plain text. Fields that name something suggest it as you type: classes, the map's targetnames, the class's keys, a key's choices, and output and input names with their help. The Outputs and Inputs tabs are described under [Map logic](#map-logic). Up and Down pick a suggestion, Enter, Tab or a click takes it, and without one picked the field keeps what you typed. Choosing a class with world brushes selected ties just those brushes to a new entity of that class, as Ctrl+T does; the world itself always stays `worldspawn` |
| F9 / Shift+F9 | Run Map: Hammer's normal compile dialog, or the compile window after Expert... / compile again with the preset used last. While a compile runs, the new one waits in the [compile queue](#compile-queue) |
| Ctrl+F9 | Check for Leaks: run VBSP alone and show the leak line if the map leaks |
| Ctrl+Shift+L | Go to Leak: point the camera at the hole the leak line gets out through |
| Alt+Page Down / Alt+Page Up | Walk the leak line one point out towards the void / back towards the entity |
| X | Show or hide the 3D transform gizmo |
| Ctrl+J | Switch the 3D gizmo between the world's axes and the selection's own (local) axes |
| Drag the centre of the move gizmo (3D) | Carries the selection over whatever the mouse points at in the 3D view (floors, walls, ceilings, props, instances and other entities' boxes) and sets it down there, resting on the surface and kept to the grid along it (Alt moves freely). Over empty space it stays where it is, and the selection never turns to match the surface. The move applies as you drag and is one undo step; hold Shift as the drag starts to drag a copy, and Escape takes the move back |
| Drag the centre of the rotate gizmo (3D) | In rotate mode the centre is the pivot the rings turn around, and dragging it puts the pivot on whatever the mouse points at, including the selected object's own faces, kept to the grid along the surface (Alt moves freely). Over empty space it stays where it is, Escape puts it back, and a plain click on the centre still switches the mode |
| Rest the mouse (3D) | With the Selection and Vertex tools a light blue outline shows the object a click would select: a brush by its edges, a prop by the box of its model, and in Groups select mode the whole group. Of something very large, such as an instance of a whole building, only the piece under the mouse is outlined, and an outline that would box the camera in, such as that of a tree you stand under, is left out. With the texture tool it shows the face a click would pick or a right-click would texture. Objects that are already selected get no outline, and none shows while a button is held, something is dragged, the mouse is over the gizmo, in mouselook or while the camera flies; View > Outline Under the Mouse in 3D switches it off |
| Click | In 2D, click a brush's centre × or its outline to select it; in 3D, click it (or aim the crosshair at it in mouselook). Props are hit where their model is, so clicks through gaps reach what is behind; only when nothing else is hit does a prop's box count. In the textured and lighting views a click only hits what the view draws: tool, nodraw and sky faces hidden from the toolbar, hidden helpers, props past their fade distance and prop faces seen from behind let the click through to what shows behind them. The wireframe view still hits everything. Entities are selected whole; Ctrl+click adds or removes and Shift+click adds |
| Hold the left button on an object (3D) | Every half second the selection steps to the next object behind it, under the cursor, so stacked objects can be reached without clicking again |
| Click a selected object (3D) | Select only that object when others are selected too; otherwise, while the gizmo is shown, switch it between moving and scaling |
| Drag on empty space | Draw a rubber band; letting go selects everything whose centre cross lies inside it, so a band that only crosses the edge of a large floor or wall leaves it alone. In the 3D view that is everything whose centre lies in the part of the view the band covers. Ctrl toggles what it selects and Shift adds it |
| Ctrl+drag | Paint select with the Selection tool: while Ctrl and the left button are held, everything the cursor passes over joins the selection, in the 2D and 3D views (in mouselook, everything the crosshair passes over). A stroke that starts on something already selected takes things off the selection instead. In a 2D view a stroke starts on an object; a Ctrl drag from empty space draws a box that adds, and one on the gizmo in 3D still drags the gizmo |
| Drag the selection | Each 2D view labels the selection's width above and below it and its height on both sides, and the labels follow a move or resize; the 3D view labels the box's edges that face the camera with their lengths. The selection's body moves in the 2D views only. Drag it there, with texture lock, in whole grid steps from where the drag started (Alt moves freely). The objects move as you drag and the move undoes in one step. In the 3D view a drag that starts on an object never moves it: use the gizmo there (X shows it). The one exception needs Shift: a Shift drag on a face of a selected brush pushes or pulls that face. A press only becomes a drag after the mouse moves 2 pixels. Hold Shift as the drag starts to clone: the original stays and the copy moves. Shift also clones when resizing, rotating and skewing with the handles, and with the 3D gizmo; the clone and its change undo together. Escape cancels a drag |
| Drag a white handle | Resize the selection or the pending block from that edge or corner. It also works in the 3D view, on the handles the gizmo puts on the selection's box and on those of the Block tool's pending box |
| Shift+drag a face of a selected brush (3D) | Push or pull the face. With the Selection tool, hold Shift over a face of a brush that is already selected: the face lights up, washed pale with a white outline and an arrow along the way it goes. Drag, and the face moves along its normal while the brush's other faces stay in their planes, so a box gets longer or shorter and a sloping face slides along its neighbours. A face square to the grid's axes lands on grid lines, so one that was off the grid ends on it; a sloping face moves in steps that carry it one grid step along the axis it faces most, which keeps corners that were on the grid on it, and Alt moves freely. Faces of other selected brushes in the same plane move with it, so a wall built from several brushes stays flush. The face stops before the brush would close up, before one of its faces would vanish, and at the map border. Textures stay where they are, overlays that lie only on the moved faces go with them while texture lock is on, and the whole drag is one undo step; Escape cancels it. While the gizmo is shown, its white handle in the middle of each face takes the drag instead, so grab the face beside it. Brushes with displacements are left alone, and a face you look straight at has to be seen from the side first |
| Click inside the selection's box (2D) | Switch its handles between scale, rotate (round corner handles) and skew (edge handles). Anywhere inside the box works; the outline or centre cross of an object that is not selected still selects that object |
| Rotate handles | Drag a corner to turn the selection around the yellow pivot, which you can drag elsewhere (in the 3D view, by the centre of the rotate gizmo); hold Shift to snap to 15°. The pivot starts at the centre of the selection, or at the origin of an entity selected on its own |
| Skew handles | Drag an edge along itself to shear the selection; the opposite edge stays put |
| Arrow keys over a 2D view | Nudge the selection one grid step along the view's axes (Ctrl, or with Snap to Grid off: one unit). Shift nudges a copy and leaves the original. A selection that was wholly in view stays in view |
| Arrow keys over the 3D view | By default they turn the camera left and right and look up and down. Turn on "Nudge with the arrow keys in the 3D view" in Mallet Options > Editing (it is off by default, and does not depend on the option for the 2D views) and, while there is something to move (the Selection tool with a selection, or the Vertex tool with corners or edges selected), they nudge it instead. The arrows move it the way they point on screen, along the two world axes most square to the view: when the camera looks down, right moves it sideways across the floor and up moves it away from the camera; when the camera looks level, up moves it up and right moves it sideways. The pair switches past 45 degrees, and the hint line names the two axes in use. One press is one grid step with Snap to Grid on, or one unit with Ctrl or snapping off. Shift nudges a copy. Holding an arrow repeats, and each press is one undo step. Alt+arrow does not nudge. With nothing selected the arrows turn the camera, and they never nudge in mouselook, during a drag, or while a paste follows the mouse |
| Page Down / Page Up | With the Selection tool, step forward / back through the objects under the last click, wrapping at either end. In 2D, centre crosses come before outlines, smallest first within each. In 3D, the nearest hit comes first |
| Ctrl+M | Transform dialog: rotate, scale or move by typed amounts around the selection's centre, the pivot or the world origin |
| Ctrl+B / Ctrl+Shift+B | Snap the selection to the grid / snap each selected object on its own |
| Ctrl+L / Ctrl+I | Flip the selection horizontally / vertically in the 2D view used last |
| Shift+L | Toggle texture lock |
| Shift+T | Apply Current Texture: put the current texture on every face of the selected brushes, or on the faces the texture tool selected (also the paint roller in the tool palette and Edit > Apply Current Texture) |
| Entity tool class field | Type a class and the side panel suggests the game's point classes that match; Up and Down pick one and Enter, Tab or a click takes it |
| Ctrl+T | Tie to Entity: make the selected brushes a `func_detail` and open Object Properties to choose another class, such as `func_door`; changing the class adds its default keyvalues. With a brush entity in the selection, asks whether to add the other brushes to it instead (also toEntity in the side panel). In Solids select mode, a brush picked out of a brush entity leaves that entity and becomes a new one of its own. A `func_breakable_surf` needs one glass face with four corners and nodraw on every other face; saving writes the corners the game shatters it by, as Hammer does |
| H / Ctrl+H / U | QuickHide, as in Hammer: hide the selection / hide everything else / show every object QuickHide hid again (View menu). Hidden objects stay in the map, saved the way Hammer saves them, and each change is one undo step |
| VisGroups in the side panel | Hammer's VisGroups: named sets of objects that show and hide together. Tick a group to show it and untick it to hide it; a dash means only part of it shows. New moves the selection to a new group, Mark selects a group's members (so does a double-click), Edit renames, recolours, adds and removes groups, and Show All shows every group. Right-click a group to add or remove the selection. The Auto tab sorts the map by itself: world geometry, displacements, tool brushes, entities, lights, props and more. View > Move Selection to VisGroup and Convert QuickHide Objects to VisGroup do what they say, and Object Properties has a VisGroups tab for the selection. Groups are saved the way Hammer saves them |
| Ctrl+W | Switch the selection mode in the side panel's Selection section: Groups (a click picks a whole group or entity), Objects (one brush, or one whole entity, even inside a group) and Solids (one brush, even inside a brush entity) |
| Shift+X | Clipping tool: drag a line in a 2D view, click away from it or press Shift+X again to switch between keeping one half, the other or both, Enter to clip, Esc to drop the line and then to go back to the selection tool; C switches to three-point clipping, where a click in the 3D view puts a point on whatever is under it, a brush, a prop or what an instance places, Ctrl+drag a point moves the whole line and O shows the size of each piece. The line can also be drawn in the 3D view by dragging on a brush face. The cut then runs straight into the brush along the face's normal, as the same line in a 2D view would, and the line can run past the face's edge. On a wall that was turned the cut is square to the wall; on a sloping face it is square to the slope, not upright, so its new corners can fall off the grid. The line starts on a face the view shows: with tool textures hidden it goes through a trigger or hint brush to the wall behind. Enter still clips, and a click still switches the kept side. |
| Ctrl+G / Ctrl+U | Group the selected objects / break up the groups the selection is in, as in Hammer (also on the Tools and right-click menus) |
| Ctrl+Shift+C | Carve: cut the shape of the selected brushes out of the brushes they overlap, leaving one clean wedge per carving face around the hole instead of Hammer's slivers; the new faces take the carving brush's textures. A carving box turned off the grid leaves pieces that follow it. With props selected and no brushes, the props carve instead, as Carve with Prop below |
| Right-click > Carve with Prop | Cut a hole that fits the selected props into the brushes they reach into: place a door or a window where it belongs and carve its opening around it. The props stay. With Bounding Box cuts the box around the model, a clean, square hole; With Collision Model cuts the prop's collision model instead, as for a pipe through a wall. Cut all the way through carries the cut on through each brush, up to 64 units either way, so a door a few units deep opens a doorway in a thicker wall; off leaves a pocket the size of the prop. A flat prop such as a door or a window cuts straight through along its own thin direction, the wall and any trim above it alike; any other prop cuts through each brush where the brush is thinnest, and one that already passes through, as a pipe does, is cut as it stands. Snap box to grid moves the sides of the box onto grid lines within 2 units of them while Snap to Grid is on, trying finer grids down to whole units, so a door 48.5 units wide gets a doorway of 48; a prop turned off the grid's axes is cut where it stands. Padding grows the box on every side, as for a frame wider than its door. A brush the prop reaches less than a unit into, such as the floor a door stands on, is left whole, and with brushes selected as well only those are cut. The cut faces keep the brush's own material, overlays on cut faces stay, and it is one undo step. The settings stay as you set them |
| Tools > Make Hollow... | Turn the selected brushes into walls of the width asked for (32 at first; negative builds the walls outside), one per face, grouped, as in Hammer; also on the right-click menu |
| Ctrl+Shift+M | Merge Brushes (Tools > Merge Brushes..., also on the right-click menu and the toolbar): join two or more brushes, or the brushes of one brush entity, into one brush when they fill a convex shape together, keeping their materials, texture alignment and overlays. Brushes of different entities, world brushes mixed with an entity's, and brushes with displacements are refused. When they do not form a convex shape, a window says how much space the convex hull would add and offers the hull (the faces on the outside keep their textures, and new faces across the gaps take the material most of the brushes use), merging only the groups that do form convex shapes, or cancel. One undo step; the result is selected |
| Right-click > Export Selection | Write the selected brushes, displacements and props as a glTF model for Blender or another engine, textured as the 3D view shows them: glTF Binary (.glb) is one file, glTF (.gltf) is text with a `.bin` and a folder of PNG textures beside it. Displacements that blend two or four textures come with their first texture alone. Y is up in the file. The overlays and decals lying on the exported brushes come along without being selected, drawn just above their faces, unless Include overlays and decals is off. Origin picks where the model's origin is: Center, the middle of the selection, Bottom center, so the model stands on the ground, or Map origin, which keeps its place in the map. Include textures and Scale to metres (sixteen units to the foot) are on and the origin is Center at first, and they stay as you set them |
| Ctrl+Shift+P | Propper (Tools > Propper..., also on the right-click menu): turn the selected brushes, displacements and props into a compiled model, with the settings of Hammer++'s Propper++. Each group or brush entity becomes one model, and so does each object in neither, named with _1, _2 and so on; group the selection first to get a single model. Build + Compile writes a QC and SMD files into the source file directory and model versions of the brush materials into the material path, runs StudioMDL, then puts an entity with the model where the selection was and keeps the selection in the hidden Propper VisGroup, all as one undo step. Build Only and Compile Only let you edit the QC in between, for skins say, and Explore opens the folder. Every model gets collision, one convex piece per brush and each prop's own pieces, or the brushes of the entity named in Entity name as physics mesh; displacements get collision only when asked, a few pieces each. Props keep their skin, body groups, angles and scale. Origin picks where the model's origin is: an entity's own or the center as in Hammer++, the center, the bottom center, the map origin, or a point you pick: Pick in a view lets you click a surface in the 3D view, a prop or an instance as well as a brush, to put the origin there, or click and drag in the 2D views to move it along their axes, snapped to the grid, with a yellow cross marking it in every view and X, Y and Z fields to fine-tune it. The cross can be dragged in the 2D views at any time, whatever tool is in use. Nodraw, sky and tool faces are left out of what the model draws. A brush entity's own angles and model scale go into its model: it is built square to the angles, which the new entity then gets, and scaled by the model scale. With a prop_physics class the model gets the prop data the game asks of a physics prop: the one named in Prop data, or one picked by its surface property. With Relocate materials off the model versions are written over the materials' own places, and a file that was there is kept beside it as .vmt.before_propper. Combining props: the window says how many draw calls the selected props take now and as built, and the build warns when props that share no materials, far-apart collision, bump mapped or reflective materials will make a combined model disappoint. Keep levels of detail gives the model the simpler far-away versions of the props that went into it, each at the distance its prop switched at. Skins adds skins to the model: each shows other materials in place of some of its own, picked in the window instead of written into the QC by hand. A model with more vertices than the compiler takes in one mesh is split over several by itself. Lightmap Atlas: Generate atlas bakes every material of the model into one texture with texture coordinates of its own, in which no two faces overlap, so the model takes a single draw call and VRAD can light a static prop with a lightmap where the game supports it. Displacements that blend textures need it too: a model's shader cannot blend, so without an atlas they show their first texture alone. Width, Height and Format set the texture (DXT1 and DXT5 are compressed, DXT5 and RGBA8888 keep alpha for fences and glass), Padding is the pixels left between pieces, Bilinear filtering blends the materials' texels as they are painted, and Old algorithm lays pieces out as their textures are rather than at an even texel size. Displacement blends, tints and alpha are baked in, `Lightmapped_4WayBlend` ground with all four of its textures, mixed by the painted weights and by brightness as the 3D view shows it; bump maps, Phong and `$detail` patterns are left out; a model with an atlas keeps no levels of detail and gets no skins. The atlas is written beside the model's materials as its name with _atlas. Bake AO darkens the atlas in the model's creases and corners, where it shuts out the sky around itself, which VRAD does not do for props: Samples is the rays cast from each texel, Radius how far the model shades itself, Margin how many texels the shading is carried past the pieces' edges to hide seams, and Opacity how much of it shows. The bake runs in the background on every processor with a progress bar and a Cancel button, and the shading can be saved as a texture of its own as well, with _ao. Preview atlas bakes the atlas of the selection's first model, AO included when it is on, and shows it with how many pieces it holds, its texels a unit and how full it is, without writing a file. Pieces are packed tightly and may lie on their side to fit. Bake overlays and decals takes the overlays and decals that lie on the model's brushes into the model without selecting them: painted into the atlas when there is one, and otherwise drawn just above the faces with a model version of their material; those that lie only on brushes being converted go to the Propper VisGroup with them. Stains, cracks and scorch marks, which darken what is under them rather than cover it, are baked that way into an atlas and as a close match without one. Overlays on displacements are not baked. Subdivide splits triangles until no edge is longer than the length beside it, so a large wall gets the vertices that per-vertex prop lighting needs while small faces stay as they are, and neighbouring triangles always split alike, leaving no gaps. When a game's 64-bit StudioMDL fails, the 32-bit one beside it is tried. StudioMDL is found beside the game's compilers, or set in Mallet Options > Compile tools |
| Ctrl+Shift+W | Move to World: put the brushes of the selected brush entities back into the world and remove those entities (also toWorld in the side panel) |
| Entity tool: pick a class | The drop-down beside Entity tool in the side panel lists every point entity of the game's FGD; type in the box under it to narrow the list |
| Entity tool: move and click in 3D | Before you click, the entity that a click would make shows under the cursor as a ghost: a prop as its model, a little cooler in colour, any other class as its box, each outlined in the tool colour with a cross on its origin. It stands on whatever is under the cursor, a brush face, a prop, what an instance places or another entity's box, set down the way a paste is: its origin keeps to the grid along the surface and its box rests on the surface, so a prop stands on a floor, hangs on a wall or under a ceiling by its model instead of sinking in to its origin. On a slope or on sculpted ground the box rests on the surface straight under the origin. A class without a model rests by its box too, so a light sits 8 units off the surface, and an instance, a decal and an overlay rest by their origin. The click creates the entity exactly where the ghost stood. A model that is not loaded yet loads in the background and the ghost shows the class's box until it arrives. After a click the ghost stays away until the mouse or the camera moves, and in mouselook it follows the crosshair |
| End | Drop to Floor (also on the Tools menu and the right-click menu; the key works while the mouse is over the views, not over a window): set each selected object down on what lies below it, a brush face, a prop, what an instance places or another entity's box, as long as that is not selected too. Each object drops by itself and the selected members of a group as one, by their box, so a prop stands on the floor by its model; one that is sunk into the floor rises onto it. An instance drops by its origin, decals and overlays stay, and an object with nothing below it stays where it is. Textures and overlays follow as in a move, and it is one undo step |
| Entity tool: click in 2D views, then Enter | Place the new entity's marker (each view sets its two axes, snapped to the grid), then create it |
| Drag with the Block tool, then Enter | Create a box brush; while you draw, each 2D view labels the box's width above and below it and its height on both sides, and the 3D view labels its edges that face the camera with their lengths. Drag inside it to move it, drag handles in any view to resize it. As in Hammer, its depth along the view you draw in comes from the selected brush, or, with nothing selected, from the last brush selected or block created. Beside Block tool in the side panel, pick Hammer's other shapes: a wedge, or a cylinder, spike or sphere with as many sides as Faces says, or an arch, which Enter sets up in the Arch Properties dialog (wall width, number of sides, arc, start angle and added height, with a preview) |
| Drag with the Block tool in the 3D view | Draw the box on the brush face under the press: on a floor, against a wall or under a ceiling, and on faces that instances place too. A face the view hides, such as a trigger while tool textures are off, lets the press through to the face that shows behind it. Over no face it is drawn on the ground, the level plane through the map's origin, so an empty map can be started in the 3D view. Its corners snap to the grid along the face and the box stands flush on the face, as deep as the selected brush is in that direction, or with nothing selected, the last brush selected or block created. Before you press, a cross under the mouse marks where a box would start. The pending box has white handles in the 3D view, one in the middle of each face and one on each corner, which resize it on the grid whether the gizmo is shown or not. Enter creates it, Escape drops it, also in the middle of a drag, and a right-click offers both |
| Shift+V | Vertex tool for the selected brushes: drag a white corner or yellow edge midpoint in any view to move it on the grid (in 3D across the floor, or up and down when Shift is held as the drag starts). Click or drag a rectangle to select corners, Ctrl to add; every selected corner moves together. The arrow keys over a 2D view nudge the selected corners one grid step (Ctrl: one unit). The brush changes as you drag and each drag or nudge is one undo step. Brushes with displacements are edited too: the displacement keeps its shape and stretches with the corners of its face, which has to stay flat and keep its four corners |
| Ctrl+F | With the Vertex tool, split a face between two selected corners; the halves bend apart once a corner on the split moves |
| Shift+O | Overlay tool: the current texture shows faded on the brush face under the cursor in the 3D view. Click to place an overlay there at the texture's own shape, also on top of other overlays, or drag across the face to draw the overlay as large as you want it on the grid (hold Shift to keep the texture's proportions, press Escape to give up). Click an overlay's node to select it, or Shift+click its picture, then drag one of its four corner handles to resize it on the grid (hold Shift as the drag starts to move just that corner). Ctrl+click a face to add it to the selected overlay, or take it off |
| Shift+D | Decal tool: the current texture shows faded on the brush face under the cursor in the 3D view, also on a wall an instance places. Click to place a decal there, also on top of other decals. Click a decal's node to select it, or Shift+click its picture |
| Delete / Shift+Q or Escape / Ctrl+Shift+A | Delete selection / deselect or cancel the block / select all |
| `[` / `]`, Alt+A / Alt+S, Numpad `-` / Numpad `+` | Smaller / larger grid; on keyboards that type brackets with AltGr, AltGr+`[` and AltGr+`]` work too |
| Shift+W | Snap to Grid on or off (Map > Snap to Grid). Hold Alt while dragging to move freely of the grid for one drag |
| Shift+R | Show or hide the grid in the 2D views (Map > Show Grid). As in Hammer, the grid stops at the map border at ±16384 units, which every view outlines in its own colour, so you can see where the compilers stop accepting brushes. In the 3D view, brushes and props in front of the border hide it. Options > Viewports can hide it in either kind of view, draw it over everything in 3D, or let the grid run past it |
| P | Show or hide the 3D grid (Map > Show 3D Grid, or the toolbar button beside Show Grid). It draws the grid on brush faces in the 3D views at the current grid size, with the highlighted and major lines of the 2D grid, in the textured, shaded and lighting views. Each map keeps its own choice |
| Ctrl+E / Ctrl+R (or Ctrl+Shift+E) | Centre the 2D views / the 3D view on the selection, or on the whole map with nothing selected |
| Shift+Z | Maximize the viewport under the mouse, or bring the other views back (View > Maximize Active View) |
| Ctrl+A | Autosize Views: put every line between the viewports back in the middle (View > Viewport Layout) |
| F2 / F3 / F4 / F5 / Shift+F5 / Ctrl+F5 | Show the top, side or front 2D view, the 3D textured view, the 3D shaded textured view or the lighting preview in the viewport under the mouse; Tab switches a 2D viewport to the next 2D view |
| 1 to 9 and 0 over a 2D view | Preset zooms: 5 is one pixel per unit, each key below halves it and each above doubles it |
| 1 / 2 over the 3D view | Draw less / more of the map, like Hammer's far clipping plane |
| Ctrl+Shift+F | Find Entities: the Entity Report with its name filter ready. Map > Entity Report lists the map's entities by class, name or keyvalue (a trailing `*` matches the start), each suggesting the classes, names, keys and values the map uses as you type, with Go to, Select All, Properties and Delete. Ctrl and Shift pick several rows, which follow the editor's selection. With one picked, it lists the entity's outputs and the outputs that fire into it, each a link to the other end. Rows with problems carry a warning, and Only with problems lists just those |
| Alt+P | Check for Problems: a missing player start, entities with no class or a class the game data does not know, brush entities with no brushes, invalid brushes, outputs, keys and parents naming entities that do not exist, outputs the class does not fire, inputs the target does not take and parameters of the wrong type (see [Map logic](#map-logic)), particle effects that do not exist or that the game would not load for the map (see [Particles](#particles)), unused keyvalues, line breaks and quotation marks in keyvalues and outputs, which can stop Hammer and the compilers reading the map and which Fix takes out, lightmap scales of 0, displacements whose lightmaps are more than 125 luxels a side, brushes saved with corners for Hammer++ that are not where the brush is, which Mallet up to 0.166.0 left behind and Fix takes out, duplicate ids, brushes that touch or cross the map border at ±16384, props whose class loses their model and the leak a loaded leak line shows, with Go to Error, Fix and Fix All (Map menu) |
| Ctrl+Shift+G | Go to Brush Number: select a brush by its number and centre the views on it; View > Go to Coordinates centres them on a point |
| Ctrl+Shift+S | Sound Browser: list, play and pick the game's sound files and game sounds |
| Ctrl+Shift+J | Particle Browser: list the game's particle effects, watch one and place it |
| Mouse wheel | Zoom a 2D view around the cursor (with Ctrl, every 2D view zooms to match), or move the 3D camera along its view, 60 units a notch |
| Arrow keys over a 2D view with nothing to nudge | Pan the view |
| Middle-drag or Space+drag | Pan a 2D view |
| Hold the right button in the 3D view | Mouselook while held: once the mouse moves, the cursor hides and stays in the view, a crosshair shows in the middle, and letting go puts the cursor back. A right-click that does not move still opens the menu or applies a texture |
| Space + right drag in the 3D view | Slide the camera across its view, with the drag |
| Z | Toggle mouselook in the 3D view (Escape leaves it); the cursor stays in the view and returns afterwards. Switching to another window, such as with Alt+Tab, ends mouselook and frees the cursor there. Clicks and right-clicks act on what the crosshair points at, so you can select objects and faces and apply textures while flying |
| Click a viewport's label | Open its menu: switch that viewport between 3D Textured, 3D Shaded Textured, 3D Wireframe, 3D Lighting Preview and the 2D Top, Front and Side views, or split, maximize or close it |
| Drag a viewport's label onto another viewport | Swap places with it when dropped in the middle, or dock against the edge it is near when dropped near one |
| Drag the name of a part of the object panel | Onto another part's name: share its place as a tab. Between parts or onto a dock: stand on its own there. Anywhere else: float in a window of its own |
| Drag a dialog by its title bar | Onto the names of a dock group: become a tab there. Onto an edge of the viewports: start or join the dock on that side. Anywhere else: the window only moves |
| W A S D, R / F | Fly the 3D camera forward, back and sideways along its view, and R / F straight up and down. It speeds up to the camera speed and stops the moment the keys are let go. A key pressed with Ctrl or Alt, such as the S of Ctrl+S, does not move it until released |
| Arrow keys over the 3D view | Turn the camera left and right and look up and down, unless Mallet Options lets them nudge the selection there |
| Alt (in mouselook) | Crouch: fly at a third of the camera speed. Alt with W A S D moves instead of starting a shortcut |

As in Hammer, 3D Textured shows every texture at full brightness, and 3D Shaded Textured
darkens faces by which way they point, so the shape of a blockout reads at a glance: faces
that point up are brightest. The camera starts in the shaded view. Options > Viewports >
Shading strength sets how dark the faces pointing away get, from none to nearly black.

View > Net Graph toggles a frame timing overlay in the 3D view's bottom-right corner:
frame rate, CPU time per frame, how many chunks and props culling left to draw, how many of
them were left out for being hidden behind something, how many viewports
reused their last image, and how many textures are still loading. The textured and lighting
views skip brushes and props that sit wholly behind what is in front of them, which keeps
large maps lighter to look around in. What comes out from behind a wall can show
a frame or two late while the camera moves; a view at rest always shows everything it
should. Options > Viewports > Occlusion culling turns it off. A street full of lamp
glows, cables, clip brushes and labels stays smooth to fly along as well: glows find out
what hides them without trying every object of the map, and see-through faces behind a
wall are left out like everything else there. Walls that instances place hide the glows
behind them as the map's own walls do; Options > Viewports > Instances hide glows turns
that off, and a lamp inside an instance's building then shines through its walls.

Water looks as it does in the game, in the textured views and the lighting preview. Mallet
draws `Water` materials with the formulas of the Source SDK's own water shaders: the moving
waves of the normal map bend what lies under the surface and what it mirrors, the murk
(`$fogcolor`, `$fogstart` and `$fogend`) thickens with depth, and shallow water clears
towards the shore. Water with `$forcecheap` is opaque and mirrors its surroundings softly, as
the game's cubemaps do. Under the surface the murk closes in around the camera and
the world above shows through the `$bottommaterial`. Options > Viewports > Water reflections
works as the game's Water Detail setting: World mirrors brushes and terrain, and props only
where the material sets `$reflectentities`; World and props mirrors everything; Sky only
is the quickest.

### Particles

`info_particle_system` entities play their effects in the 3D views: fire, smoke, sparks,
lightning, rain, heat haze. Mallet reads the game's own particle files (`.pcf`) and runs the
systems in them step by step as the game does, with their children, control points, sprite
sheets, trails and ropes. Effects in the map's 3D skybox show at the sky camera's scale. When
an effect or one of its control points is parented to `func_rotating` brushes that turn
from the start, it turns with them.

Options > Viewports > Particles chooses which play. All, as it is at first, plays the ones with
Start Active and every selected one; Selected only plays just the selected ones; Off plays
none. A selected effect that ends plays again after a moment. Most particles and Particle
distance keep crowded maps fast. An effect out of view stands still and costs next to nothing.

Tools > Particle Browser (Ctrl+Shift+J) lists every effect with a search and the files on the
left, and plays the one you click on the right: drag to turn it, use the wheel to zoom, pause
it, start it over, or run it slower or faster. It names the effect's material, the systems it
starts, the control points it uses and anything in it Mallet does not play or plays only in
part. Double-click an effect, or press Use, to put it on the selected `info_particle_system`
entities or to place new ones with the Entity tool. Browse on `effect_name` in Object
Properties opens it too. View > Particles also pauses and restarts all effects in the views.
Click the thick of an effect in the 3D view to select its entity; while it is selected, lines
lead to its control points (View > Show Connections).

The game only knows the effects in files that `particles/particles_manifest.txt` or the map's
own `maps/<map>_particles.txt` lists. Mallet shows the others too and says so, because the
effect would be missing in the game: Map > Check for Problems lists such entities, and Fix
writes the map's list. A `<map>_pak` folder next to the map file is searched for particle files
and that list before the game's folders.

What an effect does was measured against the particle library of Valve's public Source SDK
2013, so it can differ where Garry's Mod's own library does. Not played yet: particles that
follow the bones or hitboxes of a model (they stay at the control point), collisions with
displacements, blobs (`render_blobs`), light on particles from the map, and the time a
`func_rotating` brush takes to reach its speed. Trails with a `SpriteCard` material do not
show, as in Valve's library. Particles are drawn after glass and other see-through faces, so
one behind a window shows in front of it.

Options > Viewports > Frame rate limit caps how many frames Mallet draws each second, from
10 to 1000, which keeps the graphics card cool and quiet while flying around with vertical
sync off. It starts at 0, which is no limit.

On a large map the 2D views are a wall of lines. Map > Only What the Camera Sees in 2D, or
the binoculars button on the toolbar, makes them show only what the 3D view sees: what is
in its view and not hidden behind something else, so standing in a room leaves that room
in the 2D views. What is not shown cannot be clicked or box-selected there either, and the
selection always stays shown. The views follow the camera as it moves. What counts as seen
is worked out in blocks 256 units across, so a few things just behind a wall can show too.
With occlusion culling off, or a wireframe 3D view, everything in the camera's view shows,
hidden or not. Screenshots taken by connected programs follow the setting too. View > 3D draw distance
sets how far the 3D view draws the map, like Hammer's back clipping plane; the 3D skybox
shows whatever it is. Terrain can bury
the brushwork in the 2D views too: Map > Displacements in 2D, or the waves button on the
toolbar, hides every brush with displacements there, so they are neither drawn nor
clicked or box-selected in 2D. Selected displacements still show, and the 3D views are
unchanged. For the best
speed on large maps, run the release build (`cargo build --release -p mallet`).

Moving, rotating or changing a prop, brush or entity only redoes what the edit touched,
however large the map is: the rest of the map's brushes, lights, sounds and the prop
wireframes in the 2D views are left as they are, so dragging something through a city map
keeps up with the mouse. The vertex tool works the same way: dragging the corners of a
brush redoes that brush alone.

## Map logic

Entities talk through outputs and inputs: when a button's `OnPressed` output fires, it
sends `Open` to a door. Mallet shows that logic the same way everywhere, so a mistake is
seen where it is made.

**Outputs tab** (Object Properties). Each output is one row: the output in orange, its
target, the input in blue, the parameter, the delay and how often it fires. A green tick
means the output is sound, a yellow triangle that it works but looks unintended, and a
red cross that it does nothing; hover the row to read why. A target that reaches several
entities is bold with their number, one that reaches nothing is red, and names only the
game knows (`!activator`, `!self`) or names inside an instance are slanted. Unlike
Hammer, classnames and `name*` wildcards are matched as the game matches them (names
first, then classes), so they are not flagged by mistake.

Click a row to edit it under the list. The editor says the output in words ("When
OnPressed fires, send Open to lobby_door after 2 s, once only") and offers only what
fits: the outputs the class fires, the names and classes in the map, the inputs the
target takes, and a parameter field for the type the input reads, with a colour button
for colours, a tick box for on and off, and entity names where the input wants one. An
empty parameter passes the value the output carries, when it carries one. The eyedropper
takes the target from a click on a named entity in any view, and the arrow beside it
goes to the target. Double-click a row to go to its target, as Hammer's Mark does.

Ctrl and Shift pick several rows. Duplicate, Delete, Copy and Paste work on all of them,
and Paste adds the copied outputs to whatever is selected, so one entity's logic can be
given to another. The arrows move an output up or down, and Filter narrows a long list.
With several entities selected the tab shows the outputs they all share, and a change
goes to every one of them.

**Inputs tab.** Every output in the map that reaches the entity, by its name, a wildcard
or its class, with the entity it comes from. Double-click one to go to that entity's
Outputs tab with the output picked. Under the list, Inputs this entity takes lists what
the class accepts, with the type of value each reads.

**What is checked.** A target nothing in the map is called, an output the class does not
fire, an input the target's class does not take, a parameter of the wrong type (text
where a number belongs), a missing parameter the output cannot supply, an output with no
target or no input, and a quotation mark or line break in any field, which can stop Hammer
and the compilers reading the map. The checks need the game's FGD; without it only targets are
checked. Check for Problems (Alt+P) lists the same findings.

**Map > Map Logic** lists every output in the map in one window, with the same colours
and marks. Filter by entity, output, target, input or value, show only the outputs with
problems, or only those the selection fires or receives. Click a row to select the
entity that fires it, and double-click to edit the output.

Graph, beside List at the top of the window, draws the same outputs as a picture. Every
entity that takes part is a card with its name, its class and how many outputs it fires
and receives, and every output is an arrow from the entity that fires it to the entities
it reaches. Cards stand in columns so a chain reads from left to right, from what starts
it to what it ends in, and chains that have nothing to do with each other sit one under
the other. A card with a problem has a yellow or red edge, a target nothing is called is
a red card, and a target only the game knows (`!activator`) is a grey one. Hover a card
to light up its arrows and dim the rest, or an arrow to read its outputs in words. Click
a card to select the entity and double-click to edit its outputs; drag to pan, scroll to
zoom, and double-click empty space to fit everything. The filters above apply to the
graph too, so Selection only draws just what the selected entities fire and receive.

**View > Show Connections** draws a line from each selected entity to every entity its
outputs reach, in orange, and from every entity whose outputs reach it, in blue, in the
2D and 3D views. Arrows point the way the input travels, a line with a problem is red,
and with only a few lines each is labelled with its output and input. It is on by
default and draws nothing while no entity with logic is selected.

## Instances

**Turn a selection into a linked VMF**

1. Save the parent map. Select the brushes and entities that should move together, including overlays and the faces they use.
2. Choose **Tools > Instances > Create Instance from Selection...** or right-click the selection and open **Instances**.
3. Pick a **new** file, for example `instances/stairwell.vmf`. Mallet puts the selection pivot at the child map's origin, using the rounded selection center if there is no pivot. A single `func_instance` replaces the selection in place. Undo restores the original objects and leaves the new file on disk.
4. Copy the instance to reuse it. New instances made from a selection preserve existing names. For independent copies of logic, give each wrapper a unique targetname and choose Prefix or Postfix for name fix-up.
5. Select one copy and choose **Instances > Edit Instance**. On a local map, save the child tab to update every linked copy. In multiplayer, open it from the **shared** parent. Edits sync to every placement automatically, including nested instances. Keep the parent tab open. [Editing shared instances](https://riggs9162.github.io/mallet/wiki/multiplayer/#instances) explains how to restore missing files and keep offline copies.

Select one or more instances and choose **Instances > Collapse Selected Instances**. The placed brushes and entities become editable and selected, including the contents of nested instances. Other copies stay linked. Undo restores all selected links in one step.

Save open child tabs first. Missing files, cycles, hidden objects in source VMFs and unsupported instance I/O proxies or wrapper outputs stop the whole operation. Ordinary entity outputs inside a child follow name fix-up and parameter replacements.

A `func_instance` shows the map its `file` key names where the compiler will put it: its
brushes and displacements, overlays, props and point entities, moved to the instance's
`origin` and turned by its `angles`, in the 2D views and both 3D views. Mallet looks for the
file exactly where VBSP does, and nowhere else, so an instance that shows in Mallet also
compiles: beside the map that holds the instance, then below the first `maps` folder in
that map's path, then in the game's instance folder, the `InstancePath` its `gameinfo.txt`
names (`maps/instances/` for Garry's Mod) in each of its search folders. An instance inside
another instance looks beside its own file instead of the map's, down to eight deep.
`replaceNN` variables and the instance's name fix-up are applied as VBSP applies them.
The name fix-up reaches the names ropes and sounds point at as well, so the ropes of an
instance with a name hang, and several copies of one instance keep their ropes apart.

What an instance places is drawn a little cooler and darker in the 3D views, and in a
colour leaning towards the instance's in the 2D views. It cannot be edited from the map:
clicking it selects the `func_instance`, which moves, turns and copies with all of it, and
saving the map writes only the instance entity. Its lights shine in the lighting preview
(its `light_environment` only when the map has none of its own),
its soundscapes and ambient sounds play in the sound preview, and its brushes and props
cast and catch shadows like the map's own and hide the glows behind them. Moving or
turning an instance rebuilds only what that instance places, so it stays quick on maps
built from many instances.

Tools > Instance Browser lists every map an instance in this map can place: the maps in its
folder and the folders below it, and those in the game's instance folder, grouped by folder
and named the way VBSP finds them, so a map in `mapsrc/instances/kit` is placed as
`instances/kit/tile.vmf` from a map in `mapsrc`. Picking one shows it in 3D the way the camera view draws a map,
with its textures, its props' real models and the instances inside it, to turn and zoom:
Textured, Lit (lit by its own lights, with shadows, as the lighting preview lights it) or
Wireframe, with the 3D, Top, Front and Side buttons to look at it squarely and axes where
the instance's origin goes. Its `$variables` are filled with their defaults, or with the
selected instance's own `replace` keys when it already places that map. Beside the preview
are its size, its brushes and entities by class, the instances inside it
and the `$variables` its `func_instance_parms` declares with their types and defaults.
Use (or a double-click) sets it as the `file` of the selected instances, or, with none
selected, gives it to the entity tool, which then places `func_instance`s of it. Open in a
tab edits the instance map itself, Show in folder finds it on disk, and Other map... takes a
map from anywhere VBSP can reach from this map, naming it with `../` when it sits beside the
map's folder, and says so when the compiler could not find it at all. The VMF Filename row of an instance's Object Properties, and the entity
tool when it places `func_instance`, have a button that opens the browser. The VMF Filename
row also has an Open button, which edits the map the instance places in a tab of its own, or
brings that tab to the front when the map is open already. The map has to be saved first,
since instance names are relative to its folder.

Mallet notices a saved instance map within about a second and shows it anew; Map > Reload
Instances reads them all again at once. An instance map that is open in a tab of its own is
[updated there too](#maps-another-program-writes). An instance whose map is missing or cannot be read
shows only its marker, and Check for Problems says why: a map VBSP would not find is reported
before you compile, rather than failing the compile with "Could not open instance file".

## Overlays and decals

Overlays (`info_overlay`) and decals (`infodecal`) are drawn in the 3D views the way the
game shows them. An overlay's picture lies on the brush faces it lists and is cut to their
shape; a decal's lies on the wall, floor or ceiling it sits against, at the size its
texture gives it. On a displacement both follow the sculpted ground: the picture is laid
out on the flat face underneath and carried up or down with it, so it stretches where the
ground is steep, and it moves along while you sculpt. That wall may be one an instance places, such as a building's: in the
compiled map an instance is part of the world, so a decal in your map lands on it there,
and the views show it so. Both blend by the texture's alpha, show as an outline in the 2D
and wireframe views, and can be clicked like any other object, while the texture tool
looks through them to the face behind. An overlay cannot go on an instance's wall, as it
lists its faces by id and those faces are not in your map.

The Overlay tool (Shift+O) places an overlay on the face you click, upright on walls and
with its top to the north on floors, and lists that face and the faces beside it in the
same wall that the picture reaches. Pick the picture first as the current texture, from
the texture browser. While the tool is on, the 3D view shows that picture faded on the
face under the cursor, at the size and place a click would give it and cut to the faces
it would lie on, so you see the overlay before you make it. A click places it at the
texture's own size. A drag across the face draws it instead: a rectangle from where you
pressed to the cursor, snapped to the grid, with the picture stretched into it and its
width and height written on its sides, placed when you let go. Hold Shift while dragging
to keep the texture's proportions; Escape or the right mouse button gives the drag up.

A click places a new overlay on top of the ones already there too, so stains and posters
can be stacked without leaving the tool. To select an overlay with the Overlay tool,
click its node (the OVERLAY sign), or Shift+click anywhere on its picture. The selected
overlay has a handle on each corner and its side lengths written on it. With any tool,
the brush faces a single selected overlay lists are outlined, with a line to each from
the overlay, so you can tell at a glance which faces carry the picture.

Moving, rotating, flipping, resizing, cloning and pasting an overlay all carry its picture
along. An overlay only shows on the faces it lists, as in Hammer, so after moving one onto
another brush, Ctrl+click that face with the Overlay tool to add it. Dragging a corner so
the overlay grows onto a neighbouring face of the same wall adds that face by itself;
faces it no longer reaches stay listed until you take them off.
Copying an overlay together with its wall keeps it on the copied wall.
As in Hammer++, the Selection tool picks an overlay or decal only by its node (the
OVERLAY sign or the decal's box), not by its picture, so clicking a wall selects the
wall.

Any keyvalue that lists brush faces, such as an overlay's Brush faces, the faces an
`env_cubemap` applies to, or both sides of an `info_overlay_transition`, has a Pick button
(the eyedropper) in Object Properties, as in Hammer. While it is on, the listed faces are
outlined in the views, a click on a face in the 3D view makes it the only one listed, and
Ctrl+click adds a face or takes it off. Clicks see through entities, props and overlays to
the brush behind, and each one is a step you can undo. With several entities selected, a
click changes all of their lists. Click the button again or press Escape to stop.

Texture lock covers overlays too. While it is on, an overlay rides along with the brushes
it lies on when you move, rotate, flip, resize or snap them, without being selected
itself. With texture scale lock it stretches with a resized brush; without, it keeps its
size and only moves with the spot it was on. With texture lock off it stays where it is,
like the textures. An overlay that also lies on a brush you leave behind stays put.

The Decal tool (Shift+D) places a decal on the face you click, whether the map's own or
one an instance places. Like the Overlay tool it shows the current texture faded under
the cursor first, as large as the game will draw it, and a click places a new decal on
top of the ones already there too; click a decal's node to select it, or Shift+click its
picture. The game decides a decal's size from its texture and always draws it upright, so
a decal has no handles; use an overlay when you need a set size or angle. A decal inside
an instance still shows only on that instance's own brushes.

## Transforming

Besides moving and resizing, the selection can be rotated, skewed and mirrored, with one
undo step per change. Rotating or mirroring an entity turns its `angles` with it;
displacements turn with their brushes.

The 3D-first editing switch is in the View menu as 3D-First Editing, and in Mallet Options >
Editing, in a card called Way of working. Switching it on turns on the 3D gizmo, arrow-key nudging
in the 3D view and the 3D grid on brush faces together, in every open map and in new maps from
then on; switching it off turns all three off again, in the open maps too. The switch is off by
default, which is classic Hammer, and it is not a mode of its own: it shows as on only while the
gizmo, arrow-key nudging in the 3D view and the option Show the 3D grid in new maps (Mallet
Options > Viewports > Grid), are all on. Each of the three keeps its own setting and can be
changed by itself afterwards: X for the gizmo, and the arrow-nudge and new-map rows in Mallet
Options. Turning one of them off makes the switch show off, and one click on it then turns all
three on again, so going back to classic Hammer from there takes a second click. P shows and
hides the 3D grid of the map in front without changing the switch. A map that you open keeps the
3D grid it was saved with, whatever the switch says, so an older map needs one press of P.

A hint line at the bottom left of every 3D view says what the mouse and keys do right now, and
it follows what is going on, not only the tool. While something is dragged it says what the
drag does, for example "Point at a surface to set the selection down on it", with "Alt off the
grid" and "Escape cancel"; over the gizmo it names the part under the mouse, for example "Drag
move along this axis" or "Shift+drag a copy". Keys that can be rebound are named as the key map
has them, so a rebound key shows its new name, and the most useful hint comes first, with the hints that
do not fit in a narrow view left off the end. View > Tool Hints in 3D switches the line off.

Map > Show 3D Grid (P) draws the grid on brush faces in the 3D views at the grid size you are
working at, so `[` and `]` change it too. A face shows the lines of the two world axes that
run most along it, the same plane the Block tool and a paste snap in, so the lines show where
things land; sloped faces and displacements get the grid projected onto them along the axis
they face most, and a turned brush still shows the world's grid. Each kind of line fades out
when its cells get too small on screen; props, the boxes of point entities and the 3D skybox
get no lines, the wireframe view shows none, and the setting is saved in the map file as
Hammer saves it, so each map keeps its own choice. Sky brushes are brush faces like any
other and show the lines too. In the lighting view the brushes inside the 3D skybox's own
room show none.

In the 3D view the selection tool can show a transform gizmo at the centre of the selection,
as in Hammer++. The gizmo starts hidden: press X, or use View > 3D Transform Gizmo or the
toolbar button, to show it, and X hides it again. View > 3D-First Editing shows it together
with the 3D grid and the arrow nudge in the 3D view. In its move mode the arrows move along one
axis and the squares across a plane, in whole grid steps. The purple centre carries the selection
over the surfaces under the mouse and sets it down on them. In rotate mode the rings turn the
selection around the pivot (Shift snaps to 15°), and dragging the centre moves the pivot onto
whatever the mouse points at. In scale mode the cubes stretch one axis by whole grid steps
while the opposite face stays put, and the centre cube scales evenly. In move and scale modes the gizmo also puts white handles on the selection's box in the 3D view, one in the middle of each of the six faces and one on each of the eight corners. Dragging a face handle moves that face along its axis while the opposite face stays put, and dragging a corner resizes the two axes that face the view; moved faces snap to the grid and stop one grid step short of the opposite face, as the 2D handles do. The resize shows live in every view and is one undo step when the mouse button comes up, and holding Shift as the drag starts clones the selection first; handles turn yellow under the mouse, and the gizmo's own parts win where they overlap one. Parts can be grabbed a
few pixels outside where they are drawn. Click the gizmo's centre, or use the buttons under
Transform in the side panel, to switch modes. Ctrl+J, View > Local Gizmo Axes, the Space buttons (World and Local) under Transform in the side panel, and Mallet Options > Editing > Gizmo axes switch the gizmo between the world's axes and the selection's own axes. In local space the arrows, squares, rings, scale cubes and white handles follow the selection's own axes, and the edge lengths shown in the 3D view are those of its own box, so a wall turned 30 degrees can be moved and stretched along its own length without skewing. Moves along a local axis still go in whole grid steps from where the drag started, and a white handle on a turned box moves its face in whole grid steps too. A point entity's axes come from its angles. A brush has no stored direction, so its axes come from its faces. They are the three directions square to each other that most of its surface faces, which for a turned box are the box's own sides. Several selected objects use local axes only when they all agree, and otherwise the gizmo uses the world's axes. World is the default, and the setting is saved with the other Editing options. While the gizmo is shown, clicking the only
selected object switches between moving and scaling, and clicking one of several selected
objects selects just that one. Hold Shift as a drag starts to clone. Dragging an object in the
3D view never moves it, so a stray click-and-drag cannot shove geometry across the map. With
the gizmo hidden, all moving is done in the 2D views, apart from pushing and pulling a face of
a selected brush with a Shift drag. Map > Snap to Half Grid snaps to half
the grid size for finer moves.

Tools > Align Objects lines selected objects up with an edge of the selection in the 2D
view used last. The toolbar's padlock is Hammer's texture lock: textures move and turn
with their brushes. Texture scale lock, beside it, also stretches them when brushes are
scaled; without it they keep their scale and stay pinned to the brush's corner. Mallet
Options > Editing holds both locks, the rotation snap step, arrow-key nudging, the gizmo and its axes.

## Copying and pasting

The clipboard belongs to no tab, so objects copied in one map paste into any other, with
fresh ids. Copying also puts them on the system clipboard as VMF text, which another
Mallet window can paste. Each paste is one undo step and selects what it pasted.

In a 3D view a paste lands on whatever the view shows under the cursor and then follows
the mouse until a click drops it. Brush faces count, and so do props, by the shape of
their models, everything an instance places, and the boxes of other point entities, so
a city built from instances and props can be furnished by pasting straight onto it.
What the view hides, such as tool textures, helpers or props past their fade distance, is
looked through, as are overlays and decals. On a prop the objects rest at the exact
height the cursor points at and keep to the grid along it; on a sloped brush face they
keep to the grid in height too. A pasted instance is set down by its origin, the point
its map is built around.

Edit > Paste Special works as Hammer's: it pastes a number of copies, each moved by the
offset and turned by the rotation more than the one before it, starting from the cursor or
from where the objects were copied. Copies turn around their centre or, as in Hammer++,
around the pivot placed before copying, which makes spiral stairs a single paste. Entity
names can get a prefix or suffix, or be numbered so no other entity in the map has them;
outputs between the pasted entities follow the new names. Group each copy puts every copy
in a group of its own in the saved map.

Copies of grouped objects, from Paste, Paste Special or a Shift+drag clone, go into new
groups of their own instead of joining the groups they were copied from, so a click in
Groups mode picks the copy apart from the original. Objects that shared a group share a
new one, a fresh group for each copy; an object copied without the rest of its group is
left in no group.

## Lighting

Click the camera viewport's label and pick 3D Lighting Preview to see the map lit the
way the game lights it, as in Hammer++. The preview reads every light entity with VRAD's
own rules: `_light` colours and brightness (`_lightHDR` and the HDR scales when compiling
with HDR), constant, linear and quadratic falloff, fifty and zero percent distances with
hard falloff, `_distance`, spotlight cones and focus, `pitch`, `angles` and aim targets.

| Light | In the preview |
| --- | --- |
| `light`, `light_spot` | Point and spot lights with VRAD's falloff; they cast shadows |
| `light_environment` | Sunlight that shines in through sky faces, with shadows, and sky light that reaches what can see the sky. As in VRAD, only the first one in a map counts, which matters for decompiled maps that hold several. Without an `_ambient` value the sky light is half as bright as the sun |
| `light_directional` | Light from one direction with shadows, like the sun without sky light |
| `light_dynamic` | Without a cone, lights everything out to its maximum distance. With one, lights models in the cone and brushes in a round spot where its middle lands, as the game does. No shadows, as in the game |
| `env_projectedtexture` | Projects its texture through its field of view out to its far distance, with shadows |
| Texture lights | Faces whose material `lights.rad` lists give off light, split into patches like VRAD's, and glow; the map's own `.rad` file beside it counts too |
| `$selfillum` materials | Glow where their texture's alpha says, or where a `$selfillummask` is bright, on materials with `$phong` or without a bump map, or on models by the alpha of `$envmapmask` with `$selfillum_envmapmask_alpha`. With `$selfillumfresnel` a model's glow changes with the angle it is seen at. As in the game, a base texture without alpha does not glow by it. On props the glow shows in the shaded view and the model browser too, which leave it undarkened |
| `$EmissiveBlendEnabled` materials | Models add the light of `$EmissiveBlendBaseTexture` times `$EmissiveBlendTexture`, `$EmissiveBlendTint` and `$EmissiveBlendStrength` on top of themselves, moved by `$EmissiveBlendFlowTexture` and `$EmissiveBlendScrollVector`, in both 3D views and the model browser, as Half-Life: Alyx models converted for Garry's Mod glow. A strength left out counts as 0, as in the game |
| `VolumeClouds` materials | Models show the shader's three pictures turning over one another in depth, in both 3D views and the 3D skybox, such as the glowing middle of Episode 2's portal storm (`combine_citadelcloudcenter.mdl`). The model browser shows them standing still |
| Bump maps | Textured shows relief at full face brightness. Shaded follows the preview light. Lighting uses the map's lights, including three directional lightmaps for baked brush faces. Brushes, displacements and props can use `$bumpmap` without reflections or Phong highlights. Blended ground also reads `$bumpmap2` |
| `$detail` textures | The fine pattern repeated over a base texture shows in both 3D views, on brushes and props, with the material's `$detailscale`, `$detailblendfactor`, `$detailtint` and `$detailblendmode` (modes 0 to 9; the two that read the pattern as a bump map are left out). `WorldTwoTextureBlend` lays its detail over the base by the detail's alpha, and `WorldVertexTransition` ground has it over both of its textures |
| `$blendmodulatetexture` | A displacement blend's second texture takes over along the ragged edge the modulate texture draws, in both 3D views |
| `Lightmapped_4WayBlend` materials | The four textures mix with the game's own formula in both 3D views, with the material's `$textureN_uvscale`, `$textureN_lumstart` and `_lumend`, `$textureN_blendstart` and `_blendend`, `$lumblendfactorN`, `$texture3_blendmode`, `$texture4_blendmode` and a `$detailblendfactor` for each texture; keys left out count as they do in the game. All three camera views shade `$bumpmap` and `$bumpmap2`, flattened by `$textureN_bumpblendfactor`. `$envmap` and `$ssbump` are left out |
| `$seamless_scale` materials | The rock of caves, such as `nature/blendrockdirt_tunnel03a`, runs on around every edge between floor, wall and roof in both 3D views: the textures are laid on from the three axes of the map and blended by the way the surface faces, as the game does, on brush faces and displacements with `LightmappedGeneric`, `WorldVertexTransition` and `Lightmapped_4WayBlend`. The texture axes of the face, `$basetexturetransform` and `$detail` do not count then, and only `$blendmodulatetexture` keeps to the axes. Models, whose shader has `$seamless_base` and `$seamless_detail` for this, are left out |
| `Water` materials | Drawn after the Source SDK's water shaders in both 3D views: `$normalmap` with its animation and `$bumptransform` scroll, `$scroll1` and `$scroll2`, `$reflecttexture`, `$refracttexture`, `$reflectamount`, `$refractamount`, `$reflecttint`, `$fogcolor`, `$fogstart`, `$fogend`, `$blurrefract` with `$refracttint`, `$forcecheap`, `$nofresnel`, `$reflectentities`, `$bottommaterial` and the distances of `water_lod_control`. The mirrored view stands in for the cubemap of cheap water, and only the nearest water height mirrors exactly, as in the game. `$basetexture` and `$underwateroverlay` are left out |
| `$halflambert` on models | Light wraps around the model in the lighting preview |
| `Refract` materials | Glass and haze without a picture of their own show as faint glass in their `$refracttint`; the bending of what is behind is not drawn |
| `Modulate` materials | Darken what is behind them, with white left clear, or mid grey with `$mod2x` |
| `$basetexturetransform` on models | Scales, turns and moves the texture in both 3D views, as the game does |
| `$color2` on models | Tints the prop in both 3D views, through the texture's alpha with `$blendtintbybasealpha` |
| Material proxies | Proxies that time alone drives play in both 3D views, on brushes and props: `TextureScroll` (with its `texturescale`), `TextureTransform`, `Sine`, `LinearRamp`, `CurrentTime`, `Add`, `Subtract`, `Multiply`, `Divide`, `Equals`, `Clamp`, `Abs`, `Frac` and `AnimatedTexture`. They move, turn and scale the base texture and `$texture2`, and pulse `$alpha`, `$color`, `$selfillumtint` and the tint, strength and scroll of an `$EmissiveBlendEnabled` material. Proxies that ask the game for something, such as noise, a player or an entity, are skipped |
| `UnlitTwoTexture` materials | Combine screens, energy fields and the like show both their textures multiplied together, and the second one scrolls as its proxy says |
| `$phong` and `$envmap` materials on models | Highlights from every light and reflections, worked out as the game's shaders do: exponent, boost, tint, Fresnel ranges, rim light, the bump map's normals and the masks in the bump map, the base texture, `$phongexponenttexture` and `$envmapmask`. Materials with `$phong` are also lit with the game's softer half Lambert shading. The editor has no cubemaps, so a reflection shows the light arriving from the way it looks, not a picture of the room |
| `$envmap` materials on brushes | Reflections as `LightmappedGeneric` draws them: `$envmaptint`, contrast, saturation, `$fresnelreflection`, the bump map's normals and the masks in the bump map's alpha, `$envmapmask` and the base texture's alpha. On faces lit from luxels the reflection takes its light from the luxels |
| `point_spotlight`, `beam_spotlight`, `env_lightglow`, `env_sun` | Beams, halos and glows, and the sun's glow in the sky |
| `env_sprite`, `env_sprite_oriented` | Their sprite, drawn as the game draws it in both 3D views: render mode, colour, scale, orientation and animation; Glow sprites keep their size on screen, fade past 1200 units and hide behind walls, those that instances place included (Options > Viewports > Instances hide glows). The preview also fogs them, scales them by the exposure and `HDRColorScale`, and hides named sprites that start off. As in Hammer, a plain white 4x4 cube marks the centre |
| `info_particle_system` | Its effect in every 3D view, as the game plays it, in the map and in the 3D skybox, with its control points, which also follow the `func_rotating` brushes they hang on. See [Particles](#particles) |
| `func_smokevolume` | Its smoke in both 3D views, as the game's client fills the volume: a grid of particles `ParticleSpacingDistance` apart and `ParticleDrawWidth` wide, coloured between `Color1` and `Color2`, turning at `RotationSpeed` and drifting between places at `MovementSpeed`. Particles inside solid world brushes are left out and those near walls fade, and a change of `Density` ramps at `DensityRampSpeed`, or shows at once when that is 0. The game also tints the smoke with the light around it; the preview shows it fully lit |
| `move_rope`, `keyframe_rope` | The rope or cable each one hangs to the entity its `NextKey` names, in every 3D view and as a line in the 2D views. It hangs as it does in the game, whose rope simulation is run until the rope is at rest: `Slack`, `Type`, `Subdiv`, `Barbed` and `Dangling` shape it, and `Width`, `RopeMaterial` and `TextureScale` set its look. A rope with `Collide` set drapes over the world brushes and `func_detail` it falls against, as in the game, and hangs again when they move. Keys are read the way the game sends them, so a value too large for the game wraps round here too. Wind and collisions with displacements are left out |
| `env_fog_controller`, `env_skypaint` | Fog, and Garry's Mod's painted sky |

The preview draws everything the textured view does and only adds light: sky, nodraw
and the other tool textures stay full bright, as in Hammer++, and follow the toolbar's
toggles, as do editor helpers. Lights that start dark are
left off, and flickering or pulsing appearances can play. Shadows come from the sun,
from sky light and from the lights nearest and brightest around the camera, and many
more lights past those get small shadow maps, drawn a few each frame; only lights past
those shine through walls. An edit draws only the shadow maps again that look at what
changed, a few each frame, and of the sun's and the sky's only the part that looks at
it; the others stay as they are, and a map that waits its turn keeps its old shadows
until then, so editing in the preview stays smooth. Props add up only the lights that reach them: rays find, in
the background, which lights walls hide from the props in each part of the map, and those
are left out. That keeps the preview quick on a street with dozens of lamps and stops
lights without shadow maps shining through walls onto props; Mallet Options > Lighting
preview > Props skip hidden lights turns it off. Lights stop at sky faces, as VRAD stops
them, while sunlight
and sky light come in through them, whatever is behind the sky: a ceiling textured with
the 2D or 3D sky lights the room below even when the rest of its brush is nodraw. Props and brush entities with Disable Shadows set
(`disableshadows`) cast none, and neither do brush entities whose `vrad_brush_cast_shadows`
is 0. A 3D skybox gets its own sun shadows, so it and the map never
shadow each other.

Light bounces between surfaces as VRAD's radiosity bounces it. Faces are cut into
patches four luxels across, as VRAD chops them, and each patch traces rays to the
patches it sees; every surface reflects the share of light its material's
`$reflectivity` or its texture's reflectivity gives, so a lit orange floor throws warm
light onto the walls and ceiling around it. The bounces are worked out on worker
threads, a few seconds on a big map and ten or more on a city full of detailed buildings,
and again whenever the map or its lights change, once edits pause; the bounced light shown
stays until the new one is ready, with only the edited faces taking theirs the way props
do meanwhile, and the editor keeps running. On maps with a very large number
of faces the smallest ones take their bounced light the way props do. Props and displacements take
bounced light from a grid of ambient cubes, as the game lights props from VRAD's
ambient cubes. With Bounced light off, a "fake bounce" adds a little light around each
light instead.

Brush faces are lit per luxel by default, the way the game's lightmaps light them: once
for every luxel of the face's lightmap scale, so a face at scale 16 gets one light value
every 16 units, blended between neighbours as the engine blends them. Every light casts
shadows into the luxels, which are baked in the background a batch of lights at a time
and kept while the camera moves. After an edit the last bake stays on show while the new
one is baked a few lights each frame, which takes a few seconds on a big map: only the
faces that were edited are lit per pixel until it is ready, and shadows on the faces
around them follow when it is. To see new shadows at once instead, turn off Mallet
Options > Lighting preview > Keep baked light while editing: every face is then lit per
pixel from the edit until the bake is done, which looks different for those seconds and
makes the frames after an edit slower. Projected textures, lights being
dragged and, while appearances play, flickering lights stay live, and props are always
lit per pixel. Set Detail to Every pixel to light faces live and sharper instead. Turn
Filter luxels off to see every luxel as a square, as `mat_filterlightmaps 0` shows them
in the game.

The sun button beside the viewport's label holds the settings used most: detail,
exposure, tone mapping, fill light, bounced light, fake bounce, fog, glows, light
helpers and which kinds of light count. Mallet Options > Lighting preview has all of them. Selected lights show how
far they reach, their cones or the sun's direction, and a light being dragged lights the
map from where it is.

The side panel's Lighting menu, beside Common classes, lists every Source lighting entity
for the Entity tool, grouped into baked lights, dynamic lights, glows, beams and sky, fog,
tone mapping and shadow controls, and lighting helpers, each with what it does. New
lighting entities get Source's default settings even without the game's FGD.

## Sound

The speaker button on the toolbar, or View > Sound Preview, plays what a player standing
at the 3D camera would hear. Fly the camera through the map to walk through its sound.

Soundscapes follow the game's rules. The nearest `env_soundscape` whose radius the camera
is in, and whose origin it can see past solid brushes, takes over; a radius of -1 reaches
anywhere it can be seen from. Once the camera leaves it, its soundscape keeps playing
until another takes over. `env_soundscape_proxy` plays its main soundscape from its own
place, `trigger_soundscape` turns its `env_soundscape_triggerable` on while the camera is
inside, and entities that start disabled stay out. The scripts are read as the game reads
them: every file `scripts/soundscapes_manifest.txt` lists, then the map's own
`scripts/soundscapes_<map>.txt`. Looping sounds cross-fade over three seconds, random
sounds play on their timers at their positions (`position0` to `position7`, or around
the listener), and sub-soundscapes bring their volume and position overrides.

To give a soundscape entity a sound position, press the crosshair button next to
`position0` to `position7` in Object Properties and click in the 3D view. Mallet puts an
`info_target` on whatever is under the click, a brush face, a prop or what an instance
places, names it after the entity and the position, and writes that name into the key,
all as one step you can undo. Picking a position that has an
`info_target` of its own already moves that one. Press the button again or Escape to stop.

Every `ambient_generic` that is looped and does not start silent plays too, from its
`SourceEntityName` when it has one, at its volume and pitch, with its fade in and spin
up. A sound file fades with distance by its `radius`; a name from the game's sound scripts
uses the script's own sound level, as in the game.

Soundscape entities, `trigger_soundscape`s and `ambient_generic`s that instances place
take part as well, where the instance puts them. The status and the automation tools name
such a sound by its `func_instance`, since that is what you can select.

Sounds fade with distance on the engine's curve for their sound level, spread between
the speakers by direction, and lose 2.7 dB for each part of them a world brush hides. A
file without a loop point plays once however it is started, so a "looping" sound that
falls silent here falls silent in the game as well. The 3D view names the soundscape
playing and warns about soundscapes no script defines and sound files that are missing.

If nothing can be heard because the system's sound does not work, the 3D view says so in a
few words and Options > Sound preview says what to try. On Linux, Mallet plays through the
first of `pw-cat` (PipeWire), `paplay` (PulseAudio) and `aplay` (ALSA) that works, so one of
them has to be installed.

Room effects (`dsp`), sound mixers, sentences and `ambient_generic` presets and LFOs are
left out. Saving a soundscape or sound script in a loose folder reads the scripts again
by itself, and the Soundscape Browser's list follows; View > Reload Sound Scripts does
the same by hand.

Tools > Soundscape Browser lists every soundscape the game's scripts define, laid out
like the texture and model browsers: script files on the left, names in the middle with
the same search (`canals !util`, `*` and `?`), and on the right what the clicked
soundscape plays: its looping sounds, its sets of random sounds with their timing, the
soundscapes it plays inside itself, and the sound positions it needs. Sound files the
game lacks are marked, and so are positions the selected entity does not have. Listen
plays the soundscape around the 3D camera in place of the map's, whether or not the sound
preview is on, the way the game's `playsoundscape` command does. Tick Listen
automatically to hear each soundscape as soon as you pick it, with a click or by
stepping through the list with the arrow keys (Page Up, Page Down, Home and End work
too) while the mouse is over the browser. Double-click a soundscape, or press Use, to put it
on the selected `env_soundscape` entities, or to make it the soundscape the Entity tool
gives new ones. The `soundscape` key in Object Properties has a Browse button that opens
it too.

Tools > Sound Browser (Ctrl+Shift+S) is the same kind of window for single sounds. Its
Files side lists every WAV, MP3 and OGG file under the game's `sound` folders, from the
game, the games it mounts and its addons, with the sources and folder tree of the texture
and model browsers. Its Game sounds side lists the named sounds the game's sound scripts
define (`scripts/game_sounds_manifest.txt`, the scripts in `scripts/sounds/` and the map's
own `maps/<map>_level_sounds.txt`), script by script, and under Lua files the ones the
game's Lua registers with `sound.Add`. Mallet reads those Lua files as text and never
runs them, so it finds the calls that are written out with plain values; such a sound
exists in the game only once that Lua has run.

Click a sound to see its wave on the right, with its length, sample rate and channels.
The part a WAV repeats from its loop point is tinted, and the browser says when a file
has none, since the game then plays it once even on an entity set to loop. A game sound
shows its channel, sound level, volume and pitch ranges and every file it picks from,
each with its own play button, and files the game lacks are marked. Play plays the sound
by itself in place of what the map plays at the camera, whether or not the sound preview
is on; a game sound plays as the game would start it, with a file, volume and pitch
picked from its script. Click the wave to play the sound, and click or drag on it while
it plays to jump to that point. Play on click
plays each sound as you pick it, with a click or with the arrow keys while the mouse is
over the browser; Space plays and stops, and Enter uses the sound.

Star the sounds you keep coming back to and show only those with Starred, find the ones
you used last under Recent, and tick Only used for the sounds the map's entities name.
Double-click a sound, or press Use, to put it on the selected `ambient_generic` entities,
or to make it the sound the Entity tool gives new ones. Every keyvalue the FGD types as a
sound has a Browse button in Object Properties that opens the browser for that key. The
reload button lists the files and reads the scripts and Lua files again.

## Texturing

Shift+A opens the Face Edit Sheet. It has Hammer++'s controls, grouped into cards like
the Options window's: Texture (the current texture with Browse, Mark, Replace, Apply and
Apply nodraw), Scale and shift (with rotation and luxel scale), and Justify and align. The
UV vectors, click mode and smoothing groups are folded away in a card of their own; click
its title to open it. When the sheet is taller than the window, it scrolls. In the 3D view,
click a face to select it and pick up its texture (Lift+Select, as in Hammer; Click mode
has Lift, Select, Apply and Align to View too), Ctrl+click to add or remove faces; a double-click is two
plain clicks and never takes the whole brush. Alt+click always picks a face's texture up
and selects the face, whatever the mode, and works in mouselook too. Switching to the texture tool with brushes selected lets go of the brushes and
selects all of their faces instead. Selecting brushes while the sheet is open, by clicking in
a 2D view, dragging a box or Select All, selects all of their faces, and Ctrl adds or removes a
brush's faces. With brushes
selected in any tool, picking a texture in the texture browser puts it on all their faces. Right-click puts the current texture on a face together with the values of the face you
lifted: its scale, shift, rotation, luxel scale and smoothing groups. The face keeps its own
texture axes, so the lifted face's orientation never carries over, and the lifted rotation
turns those axes. Alt+right-click wraps the texture on from the lifted face, as
in Hammer: the same values, with the axes turned about the edge where the two faces meet so
they lie on the clicked face's normal, and the shift moved so the texture runs on around the
corner without a seam. Shift+right-click puts only the texture on, keeping the face's
alignment, and holding Shift and the right button in a 3D view paints the current texture,
keeping each face's alignment, onto every face the cursor passes over, without selecting
them; letting go ends the stroke, and the whole stroke is one undo step. In mouselook the
crosshair paints: with mouselook toggled on, Shift+right button paints while the button is
held, and while the right button holds mouselook, holding Shift paints. Scale, shift, luxel scale, rotation and the UV vectors apply as you drag,
type, scroll or click their arrows; a short press steps once, and holding an arrow past a
short delay keeps stepping, faster the longer it is held (Options > Interface > Spin arrow
hold delay and Spin arrow repeat speed set both). A drag or a held arrow is one undo step. The ½ and ×2 buttons halve
or double the scale of one axis while keeping the texture pinned at the face's corner, and
the dice buttons shift each face randomly, for stairs. Justify (Fit, L, R, T, B, C, and
Fit width and Fit height, which keep the texture's proportions, with Treat as one), World and Face alignment, Apply nodraw, smoothing groups, Hide tint (Hammer's Hide mask)
and Replace Textures work as in Hammer.

Hotspot textures work as in Hammer++. A hotspot texture is a trim sheet whose VMT names a
`.rect` file of rectangles with `%rectanglemap`; the sheet says so under the current texture.
Apply it, select the faces and press Fit: each face gets the rectangle closest to its
proportions, and among those the one closest to its size, turned a quarter turn where the
rectangle allows it (`rotate`), and flipped at random
where it allows that (`reflect`). Among equally good rectangles one is picked at random, so
pressing Fit again gives another look. Hold Alt while pressing Fit to use only the rectangles
marked `alt`. Sizes are compared at the default texture scale, 0.25 units per pixel, so a
128 x 128 pixel rectangle suits a 32 x 32 unit face whatever texture transform the material
sets.

The texture browser lists every material the game mounts, including the Counter-Strike:
Source and Half-Life 2 content Garry's Mod ships built in (no `cfg/mount.cfg` entry or
installed game needed), the games in Garry's Mod's `cfg/mount.cfg` and every addon. The sidebar narrows it to particular games, addons
or folders, each with a count; the bar below has Hammer's filter, keywords, "only used
textures", Mark, Replace, Open Source and the Opaque, Translucent, Selfillum, EnvMask and
error filters. The "per row" slider sets how many textures fit across, and they resize with
the window. Thumbnails load in the background while you scroll. Mounted games can be
turned off one by one in Edit > Mallet Options > Game. An addon installed into the game's
`addons` folder while Mallet runs is mounted within a few seconds, so a freshly ported or
downloaded addon's models and materials show without a restart.

Both browsers and the camera view keep up with the game's loose folders while Mallet runs.
A material or model you add, rename or delete appears in or leaves the browser within a
second or two, without pressing the refresh button, and the grid keeps its place. Saving a
VMT, VTF or model file again draws its thumbnail, its preview and the props and faces that
use it again. A VMT saved before its VTF fixes itself once the VTF lands. Copying a whole
folder in counts as one change.

## Displacements

Displacements turn a four-sided brush face into a grid of vertices you can sculpt into
terrain, as in Hammer. They show in every view: textured, lit and in wireframe in 3D, and as
their triangles in the 2D views. The rest of a displacement's brush is hidden, as the game
leaves it out. Materials that blend two textures, such as `nature/blenddirtgrass001a`, fade
from `$basetexture` into `$basetexture2` where the displacement's alpha is painted, as in the
game, and a plain brush face shows `$basetexture` alone. Their `%tooltexture`, a picture of
both already mixed, is only for the texture browser, and textures are fitted and aligned by
the size of `$basetexture`, as the game draws them. `Lightmapped_4WayBlend`
materials mix their four textures as the game does, by the weights the Sculpt tool's Blend
paints and by how bright each texture is, so soil and moss fill the joints of a pavement
before they cover its stones. `MultiBlend` materials mix theirs by the weights alone.
Materials with `$seamless_scale`, as Episode Two's caves use them, run on from floor to wall
to roof without a break, so their texture axes need no aligning. As in
Hammer, a displacement's brush is selected, moved and snapped to the grid by the brush's own
box, so a raised or sculpted surface can reach outside the selection box while the brush's
corner still lands on the grid.

Open the Face Edit Sheet (Shift+A), select faces in the 3D view and switch to its
Displacement tab. Across the top, Select, Paint geometry, Paint alpha and Sculpt pick what
clicks in the 3D view do. In Select, the tools sit in four cards: Create, Attributes, Shape
(Subdivide, Sew, Reset shape, Noise and Smooth) and Blend (Invert alpha, Reset alpha and
Blend by rule); the paint and sculpt tools show their settings in a card of their own.
Under the cards, **Select adjacent** adds every displacement that meets a selected one,
along any of its four edges or at a corner, neighbours of other sizes included. Each click
grows the selection by one more ring, so a few clicks pick up a whole stretch of terrain.
Hidden displacements are left out.

- **Create** makes each selected four-sided face a flat displacement of the chosen power: 2,
  3 or 4, for 5, 9 or 17 vertices a side. **Destroy** turns displacements back into plain
  faces. Elevation lifts a whole displacement off its face, and Scale multiplies how far
  every vertex is moved.
- **Power** under Attributes changes the power of displacements you have already made:
  click 2, 3 or 4. Each keeps its shape, alpha and blend. Going up loses nothing; going down
  keeps what the coarser grid can hold. Below it, **No physics**, **No hull** and **No ray**
  set Hammer's collision flags: physics objects, players and NPCs, or bullets pass through
  the displacement.
- **Reset shape** flattens the selected displacements onto their faces and keeps their
  alpha; **Reset alpha** shows the first texture all over them again and keeps their shape.
- **Smooth** evens out the selected displacements as one surface, across the edges they
  share, so a sculpted hillside loses its lumps without its overall shape. Strength sets
  how far each vertex moves towards its neighbours each pass, and Passes how many passes
  run. The outer edge of the selection stays where it is, so terrain keeps meeting the
  walls around it, and the selection is sewn afterwards.
- **Blend by** paints a texture where the surface is steep (Slope, in degrees from level
  ground) or high (Height, in world units): nothing below From, full strength from To on,
  fading in between, times Strength. Paint picks the texture: First or Second of a
  two-texture blend, or Texture 1 to 4 of a four-texture blend such as
  Lightmapped_4WayBlend. Each Apply mixes into what is painted already, so rules layer:
  Reset alpha, rock on slopes from 30° to 45°, then snow above a height. Set To below From
  to paint low or level ground instead.
- **Paint Geometry** sculpts the selected displacements: drag over them in the 3D view, the
  left button raising and the right lowering, with the yellow circle showing the brush.
  Raise To moves vertices to the distance from their face, and Smooth evens them out. The
  axis is the face normal or the X, Y or Z axis, and the brush has a soft or hard edge, a
  distance and a radius. Autosew keeps the edges of neighbouring selected displacements
  joined while you paint. Each stroke is one undo step.
- **Paint Alpha** paints the blend of a two-texture material in the same way: the left
  button brings in the second texture, the right takes it away, and Raise To sets an exact
  value from 0 to 255. **Invert Alpha** swaps the two textures.
- **Sculpt** works as Hammer's Sculpt panel, with a brush that is a circle on the screen
  rather than a sphere in the world. **Push** moves the vertices under it along the normal
  direction (the surface under the middle of the brush, towards the camera, an axis, or a
  face picked with Alt+right-click), fully out to the falloff position and fading to the
  final falloff at the edge. **Carve** moves them by a profile across the stroke, which you
  draw in a small graph or pick from Trench, V, Round and Ledge, for roads and ditches.
  **Blend** paints one of the four textures of a four-texture material. The offset is a
  distance (Absolute) or a share of the brush's size in the world (Adaptive); Smoothing
  evens out what moves; Attenuated moves each vertex once a stroke instead of every pass
  (Additive). Ctrl pulls instead of pushing or takes the texture away, Shift smooths, and
  right-dragging sideways resizes the brush. Each stroke is one undo step.
- **Sew** joins the edges and corners that the selected displacements share, so no gaps
  open between them; an edge next to a displacement of lower power follows its vertices.
  Displacements of different power join by themselves in the views, as described below; Sew
  is for edges whose vertices are at different heights.
- **Subdivide** smooths the selected displacements as one surface: Create on all six
  faces of a box, then Subdivide, and it becomes a rounded boulder. Painted heights stay on
  top. **Noise** raises every vertex by a smooth random amount between Min and Max, rougher
  as Rockiness goes up.

Displacements of different power that share an edge are drawn joined, as in Hammer++ and in
the game: the finer one leaves out the vertices its neighbour does not have, so no gap opens
between them. This also works where one long edge meets two displacements half as long, but
not where edges only partly overlap in another way, which the game leaves open too. Only the
picture changes. The map file keeps every vertex as you made it, because the compiler
works out the join again by itself, and the vertices come back once the neighbour is gone or
has the same power. Where both sides have a vertex at the same spot but at different
heights, the game shows a gap, and so does Mallet: Sew closes it.

View > Displacement Edge Collapse marks in pink the vertices that are left out this way, as
Hammer's toolbar button of that name does. View > Walkable Displacement Triangles tints
the triangles of displacements near the camera red where they are too steep to walk on and
yellow where they are too steep to build on, as Hammer tags them. Like the pink squares,
the tint is drawn over the view, so it shows through walls.

Displacements move, rotate, copy and paste with their brushes and keep their painted
shape and alpha. The Clipping tool cuts displacement brushes too: a displaced face the cut
runs through keeps its power and is fitted to each half, keeping the shape, alpha and blend
it had there, and the two halves meet without a seam. A displacement keeps four corners
only when the cut runs straight across it from one edge to the opposite one; a cut that
would leave it with three or five is refused, and the status bar says so. Where a cut
displacement meets a neighbour that was not cut, the vertices along their shared edge no
longer line up, so Sew them again. The vertex tool moves the corners of displacement brushes
as it does those of any brush: the displacement keeps its painted shape and alpha and
stretches with its face, so two displacements can be lined up corner to corner. Its face
has to stay flat and keep four corners, so a move that would bend it, a corner dragged onto
another and Split Face on it are refused, and the status bar says why. Move both corners of
an edge together to tilt the face. Carve, Make Hollow and Merge Brushes refuse displacement
brushes.

A displacement's lightmap has at most 125 luxels a side. VBSP squeezes a bigger one down to
fit, which stretches its luxels and blurs its shadows. As in Hammer, Create and a luxel
scale set in Face Edit never go finer than the finest scale at which the lightmap fits: a
2048-unit displacement gets at least 17, and the status bar says when a face was raised.
Under the luxel scale, Face Edit shows how many luxels the selected displacement's lightmap
has each way and turns it into a warning when it is too big, for instance after the brush
was stretched. Check for Problems lists those displacements, and Fix gives each the finest
scale that fits.

## Models

The model browser lists every model the game mounts, each with a thumbnail drawn in the
background while you scroll. Open it with the cube button beside a model key in Object
Properties, with the cube button under New entity in the side panel, or with Tools > Model
Browser. What a picked model is for shows in the window's title:

- Opened from Object Properties, or from the menu with props selected, double-clicking a
  model puts it on those entities as one undo step.
- Otherwise it becomes the model of new props: the Entity tool is chosen and every prop it
  places gets that model. When the current class takes no model, the class changes to the
  first of `prop_static`, `prop_physics` and `prop_dynamic` that keeps the model in game,
  or to `prop_dynamic_override` when none of them does.

Which classes keep a model follows the rules of the map compiler and the game. A
`prop_static` needs a model compiled as a static prop that has no prop data, or VBSP leaves
it out of the map. A `prop_physics` needs prop data and a collision model, and a
`prop_dynamic` must not have prop data, or the game removes the prop.
`prop_dynamic_override` takes any model, and `prop_physics_override` any model with a
collision model.

Check for Problems (Alt+P) lists the props already in the map whose class loses their
model, each with the reason. Its Fix gives such a prop a class that keeps the model and
leaves the prop doing what it did: a `prop_static` becomes a `prop_dynamic`, or a
`prop_dynamic_override` when the model has prop data, a `prop_dynamic` becomes a
`prop_dynamic_override` and a `prop_physics` a `prop_physics_override`. Keys that still
hold a default of the old class and mean nothing to the new one are removed with it; keys
you gave a value of your own stay. A physics prop whose model has no collision model has
to be changed by hand.

The sidebar narrows the list to particular games and addons, and to a folder in the folder
tree; click a folder's name to choose it and its arrow to open it. The filter takes several
words that must all be in a model's path. A word starting with `!` leaves out the models
that have it, `*` stands for any text and `?` for one character, so `props_* crate !gib`
finds crates in the prop folders that are not gibs. "Static props" shows only the models a
`prop_static` keeps and "Physics props" only those a `prop_physics` keeps. "Only used
models" shows what the map's entities use. Right-click a model to copy its path or show
its folder.

Clicking a model shows it in the preview on the right: drag to turn it, scroll to zoom and
double-click to reset. Under it are its skins and body groups to try, its size, triangle
count, the prop classes it works as, materials (missing ones in orange) and animation
sequences. A warning names each class of the entities it is for that would lose the model,
and says why, such as an oil drum with prop data on a `prop_static`. A skin or body group
chosen there is written to the entity's `skin` and `body` keys along with the model, and
the handle chosen for a `prop_door_rotating` to its `hardware` key. The 3D views draw the
prop that way.

Thumbnails use the loading threads and the memory limit set for the texture browser in
Mallet Options.

## Editor text

`editor_text` is Hammer++'s entity for notes and labels: text that stands in the map and
that only the editor shows, since no game has such an entity. Every game's class list has
it, so pick it for the Entity tool like any other class and click where the text goes.

| Key | What it sets |
| --- | --- |
| Entity Message (`message`) | The text. `
` starts a new line |
| Text Size (`textsize`) | How tall a line is in units, 10 unless set |
| Color (`color`) | The colour of the letters; their outline stays black |
| Pitch Yaw Roll (`angles`) | How the text is turned |

The first line starts at the entity's origin and runs to the right of its angles, the way
the game lays out `point_worldtext`. It reads the right way round when you look the way
the angles point, and mirrored from the other side. The textured view and the lighting
preview draw the letters; the 2D views and the wireframe view show the rectangle around
them. Click the letters to select the entity. An entity without a message shows as a box.

Latin and Cyrillic letters are drawn, and `?` stands in for anything else. Entities whose
class has the FGD's `worldtext()` helper, such as `point_worldtext`, show their message
the same way, always in this one typeface.

The entity is saved with the map like any other, and the compilers treat it as one: the
game leaves it out, as it has no such class, but text placed outside the sealed map leaks
it like any point entity there.

## Compiling

F9, File > Run Map or the hammer icon on the toolbar opens Hammer's Run Map dialog: Run
BSP, Run VIS and Run RAD, each No, Normal or Fast (BSP can update only the entities), HDR,
whether to start the game afterwards and the game's additional parameters. OK compiles,
copies the map into the game and starts it there, with the choices saved as the "Run Map"
preset. Expert... opens the compile window, and F9 keeps opening it until its Normal...
button goes back, as Hammer remembers its expert mode.

The compile window works like CompilePal. A preset is a list of steps: VBSP, VVIS, VRAD, Pack content, SourceCubemap, BSPZip repack,
VBSPInfo, Workshop add-ons, copying the BSP to the game, starting the game, or any program you add. Tick
each tool's options, add extra arguments, reorder steps, and keep as many presets as
you like; Fast, Normal, Final, Entities only and Cubemaps come built in. Custom steps
can use `{map}`, `{vmf}`, `{bsp}`, `{mapdir}`, `{gamedir}`, `{gamemaps}` and `{bindir}`.

Every option the game's own compile tools and the Hammer++ builds (`vbspplusplus`,
`vvisplusplus`, `vradplusplus`, `bspzipplusplus`) accept is listed, with a search box.
Mallet sees which build a step runs and hides the options that build does not
understand; tick "Show Hammer++ options" (or "Show game tools options") to see them all.

While it runs, the window shows each step's progress and time and the live output. A line
in the compile window names the map being compiled, its preset, progress and time, with a
Cancel button. That line stays on the compiling map whichever tab is in front. "This tab"
above it names the map the Compile button takes, and the status bar and the toolbar tooltip
name the compiling map too. Errors and warnings are collected on
the Problems tab, with buttons that select the brush or show the place a message names;
those buttons bring the compiled map's tab to the front first. Logs are kept in
`%APPDATA%\Mallet\logs`, and Shift+F9 compiles again with the last preset.

### Compile queue

Only one compile runs at a time. A compile started while another is running waits in a
queue and starts by itself when the ones before it end. The Compile button, OK in the Run
Map dialog, Shift+F9, the toolbar button and the MCP `compile_map` tool all queue the map
the same way. While a compile runs, the Compile button reads "Add to Queue". A failed or
cancelled compile does not stop the rest of the queue, and Cancel stops only the running
compile.

The compile window has a Queue tab. It lists the running compile, the waiting ones and
the ones that ended. A waiting compile can be moved up or down or taken out, and Clear
Queue takes out every waiting compile. The ended ones are listed latest first, up to 20
besides the current one, with their outcome, errors and warnings. Show on a row brings
that compile's output and problems back. When one fails while others wait, its Problems
are shown, with a "Now compiling" button that returns to the running one.

What gets compiled depends on the map. A `.mallet` map, or a map with a cordon switched
on, is compiled as it was when it was queued. A VMF is saved when it is queued, if "Save
the map first" is on, and the compilers read its file when its turn comes, so a later save
is included. The map's tab can be closed while it waits. Queueing the same map with the
same preset again while it waits updates the waiting compile instead of adding a second
one. Map > Check for Leaks goes ahead of the waiting compiles. A preset's Run game step
starts the game when that compile ends, so leave it off for all but the last compile in a
queue. The queue lasts until Mallet closes.

### Finding leaks

When VBSP finds a leak it writes a pointfile (`<map>.lin`), a line from the void to an
entity inside the map. Mallet reads it after the compile and shows where the map leaks:

- The line is drawn in red over every view, on top of the walls, with arrows that run
  the way the leak goes: from the entity that leaks (green dot), out through the hole
  (white ring), to the void.
- The Leak panel names the entity, with Select, and the hole, with Go to, which points
  the 3D camera at it from inside the map and frames it in the 2D views. Select the
  brushes around it picks the world brushes beside the gap, which is usually where a
  brush needs closing. Mallet also says when something in the hole does not seal the
  map: a `func_detail` or other brush entity, a displacement or a brush made only of
  tool textures such as clip or trigger. When the entity itself is not walled in, the
  panel says it most likely stands outside the map.
- Alt+Page Down and Alt+Page Up (or the arrows in the panel) walk the camera along the
  line one point at a time.
- Map > Check for Leaks (Ctrl+F9) goes ahead of any compiles waiting in the
  [queue](#compile-queue), runs VBSP alone, which takes seconds, and loads the new line.
  It compiles a copy of the map as it is now, unsaved changes included, beside
  the VMF the compilers read, then deletes the copy, so your own BSP is left alone. A map
  that does not leak gets "sealed" in the status bar.
- Map > Load Pointfile... and Unload Pointfile do what Hammer's do, and a map opened
  with a pointfile beside it that is not older than the map shows its line straight
  away. Once the map changes the line turns orange, as it may be out of date; check
  again to trace it afresh.
- Check for Problems lists the leak too.

### Portal file

A map that does not leak gets a portal file from VBSP (`<map>.prt`): the openings between
the visleaves the map's open space is cut into, which VVIS looks through. Map > Load
Portal File... outlines every portal in the views, as Hammer does, and says how many
portals and visleaves there are and where the most portals crowd together. A tangle of
small portals around detailed world brushes is where `func_detail` makes vis cheaper.
Unload Portal File hides them. The outlines are the file's, so compile again after
changing the map.

Mallet estimates the hole without the BSP: walking out from the entity, it is where the
number of rays that get past the map's sealing world brushes jumps most, which happens
where the line crosses a wall through a gap. Treat it as a pointer and follow the line
to confirm. It looks at the map itself, not the brushes that instances place.

### Cordon

A cordon is Hammer's box for compiling one part of a map: with cordons switched on, a compile
takes only the brushes and entities that reach inside one of the boxes, so a room can be
compiled and tested in seconds while the rest of the map waits. A map can hold several
cordons, each with a name and its own switch.

- Map > Cordon (Ctrl+Shift+K, or the box button on the toolbar) switches all the cordons on
  and off. Switching them on in a map with no cordon adds Hammer's first one, a 2048 unit
  cube around the origin. If every cordon is off, switching them on switches the picked one
  on.
- Tools > Cordon Tool (Shift+K, or the crop button on the toolbar) edits the picked cordon in
  the 2D views. Drag in empty space to redraw its box, or to make the map's first cordon when
  it has none, which also switches cordons on for the map. Drag a handle to resize the
  picked cordon, or drag inside it to move it. Clicking inside another cordon's box picks
  that one. Its depth along the view you draw in comes from the picked cordon, then from the
  selection. Escape goes back to the Selection tool.
- While the Cordon tool is active, every cordon is drawn: the picked one in yellow, those in
  effect in red and those that are switched off in dull red. Outside the tool, only the
  cordons in effect are drawn, in red. Every change to them can be undone.
- The Cordons window (Map > Cordons...) lists the cordons. Each row has a radio button to pick
  the cordon the Cordon tool edits, a checkbox for its own switch, a name field, its size and
  a remove button. The checkbox at the top of the window switches all of them on or off, as
  Map > Cordon does. Add, below the list, makes a new cordon around the selection, or a 2048
  unit cube around the origin when nothing is selected. The first is named `cordon`, the later
  ones `cordon 2`, `cordon 3` and so on. Add also switches to the Cordon tool, and Edit box
  switches to it for the picked cordon.
- A compile keeps every brush and entity that reaches inside any cordon that is switched on,
  while cordons are on for the map. A brush is kept whole when any part of it is inside a
  box, a brush entity when any of its brushes is, and a point entity when its origin is.
  Skybox brushes seal each box so the cut does not leak. Where boxes overlap or touch, the
  walls between them are left out, so that they form one space. Entities the whole map
  needs, such as `light_environment`, a fog controller or the player start, have to stand
  inside one of the boxes to be compiled. If cordons are on for the map but every cordon is
  off, the whole map compiles.
- Your map file always holds the whole map. The compilers read a cut-down copy in the
  `mallet_compile` folder beside it (or the folder Mallet Options names), and the BSP and
  logs land there too. Instances whose maps sit beside yours are still found from
  there. Check for Leaks follows the cordons as well.
- The status bar says "inside the cordons only" when a compile starts cordoned. Finish a
  map with the cordons off: a cordoned compile cannot see leaks outside the boxes.
- The cordons are saved in the map the way Hammer saves them, so the map opens in Hammer
  too. A map with the older single-cordon layout keeps it for as long as it has one cordon,
  with Hammer's default name, that is switched on. Adding a second cordon, renaming that one
  or switching it off moves the map to the newer `cordons` layout in the same undo step. So
  does a map that has neither layout. Cordons are known by their place in the list. A cordon
  with several boxes counts in compiles and in the views with all of them, and the Cordon
  tool edits the first. The other cordons, and any keys Mallet does not know, are left
  exactly as they were when one cordon changes.

While cordons are on for the map, the views show only what a cordoned compile would take, as
in Hammer: brushes and entities outside every cordon that is switched on are neither drawn
nor picked, and the contents of instances outside them are left out too. Move something
across a box's edge and it appears or disappears at once. Switch the cordons off to see the
whole map again. The counts in the status bar are always those of the whole map.

### Packing content

The Pack content step puts the custom content a map uses into the BSP itself, so the map
can be released alone, without the addons its materials, models and sounds came from. It
does what CompilePal's PACK step does:

- It reads the compiled BSP and collects what the map names: the materials of brushes,
  overlays, decals and the sky, the models of props and entities, sounds, particle
  systems, VScripts, and what entity inputs and outputs name.
- It follows each file to what that file needs: a model's materials, physics gibs and
  included models, a material's textures and the materials it includes, the particle
  files of the map's particle manifest, the sounds of its soundscapes and sound scripts.
- It warns when the map plays a particle effect whose file the game would not load, and with
  Write particle manifest it lists those files in `maps/<map>_particles.txt` inside the BSP
  and packs them.
- It adds the files that go with a map by name: the nav mesh, `maps/<map>.txt` and the
  loading image, the soundscapes, the level sounds, the particle manifest, overviews and
  radar images, and `resource/roundinfo/<map>.res`.
- Files are looked for loose in the game's content folders, in the order the game mounts
  them: the search paths of `gameinfo.txt`, where a path such as `addons/*` gives every folder
  in it, and the
  folders `cfg/mount.cfg` names. Content that is only in a mounted game's VPK archive is
  taken from there. What the game itself ships is never packed, and neither is a loose
  file that is a byte-for-byte copy of it, such as game content unpacked into a mounted
  folder. A loose file that differs from the game's own is packed, as it replaces it.
- BSPZip then adds the list to the BSP. BSPZip's path comes from Mallet Options > Compile
  tools; both the game's `bspzip` and `bspzipplusplus` work.

The step's options leave out `.sw.vtx` files, add or leave out files, folders, file lists
and whole VPK archives, name more content folders (`*` stands for any folder name), list
every packed file, or do a dry run that only writes the list. The log says how many
files of each kind were packed and warns about each file the map names that was not
found. The Final preset has the step, switched off: tick it when the map is ready to
release. Put it after VRAD and before SourceCubemap and the BSPZip repack, so the
cubemaps and the compression come last.

When the content is too much for one file, tick "Only what add-ons cannot hold" and let
the Workshop add-ons step ship the rest.

### Shipping content as Workshop add-ons

The Workshop add-ons step is for Garry's Mod maps with more content than belongs into the
BSP. It finds the same files as the Pack content step, but writes them as several add-ons
(`.gma` files) and leaves the BSP as it is. It uploads nothing: that stays your own step,
with the game's `gmpublish`.

Put the step last, after cubemaps and repack, as one of the add-ons holds the finished
BSP. A preset for it looks like this: VBSP, VVIS, VRAD, Pack content with "Only what
add-ons cannot hold", SourceCubemap, Repack, Workshop add-ons. The Final preset of a new
install has the step, switched off.

What ends up where:

- **In the BSP**: cubemaps and what VBSP++'s `-embed` put there, files Garry's Mod allows in no
  add-on (soundscapes, level sounds, particle manifests, detail files), and files that
  replace one of the game's own, which from an add-on they would do on every map. The Pack
  content option puts the last two kinds there; the step warns when some are missing. It
  follows the same settings and packs no file of another game unless they include it. The
  report lists what lies in the BSP with where it comes from.
- **In the add-ons**: everything else, each file in exactly one add-on. A file the map
  names goes to the first group whose pattern matches it, and what it needs goes with it:
  a model with its materials and textures. A file that several groups need goes to the
  `shared` add-on.
- **Files of other games** mounted by `mount.cfg` (Counter-Strike: Global Offensive or Black
  Mesa, for example) go to an add-on of their own, `<map>_other_games`, and the report lists
  them by game. The Workshop rules forbid files of paid games, so decide about that add-on
  before you upload it. Mounted folders with no game in them count as your own content.
- What the game ships is left out, as in the Pack content step.

The first run writes `<map>.addons.json` beside the map, with a group for the map, the
sounds and the brush materials, one for each large folder of models, and one for the
rest. The step's Add-on settings button opens it:

```json
{
  "title": "rp_example",
  "size_limit_mb": 500,
  "tags": ["roleplay", "realism"],
  "groups": [
    { "name": "map", "match": ["maps/*"] },
    { "name": "sounds", "match": ["sound/*"] },
    { "name": "models_city", "match": ["models/me/city/*"] },
    { "name": "models", "match": ["models/*"] },
    { "name": "materials", "match": ["materials/*"], "always": ["materials/me/walls/*"] },
    { "name": "shared", "match": ["*"] }
  ],
  "other_games": "separate",
  "sources": { "csgo": "leave_out", "some_addon": "leave_out" },
  "workshop_ids": { "rp_example_map": "1234567890" }
}
```

- `match` is about the files the map names itself, `always` pins files to a group whatever
  needs them, even those that replace one of the game's own. In patterns `*` stands for
  anything, folders included.
- `size_limit_mb` is the largest an add-on may get. A group that needs more is divided into
  `<map>_<group>`, `<map>_<group>_2` and so on, and a model's own files stay together. The
  wiki of Garry's Mod gives around 4 GB as the Workshop's limit and about 2 GB as what a
  player downloads at once; its page on creating add-ons names no number. Mallet takes up to
  4000 MB and warns above 2000. The wiki also advises against add-ons in several parts: that
  is no reason for a ban, it says, but such add-ons may get marked as incompatible.
- `other_games` and `sources` say what happens with the files of a source, by the name the
  report gives it: `include`, `separate` (into the add-on for other games) or `leave_out`.
- `tags` are up to two of the Workshop's: fun, roleplay, scenic, movie, realism, cartoon,
  water, comic and build.

A file stays in the add-on it was in before, and an add-on is only written again when
something in it changed, so an update touches as few add-ons as possible. Mallet keeps
that in `<map>.addons.state.json` beside the map: keep it together with the map. After a
change of the groups, only files that now belong to another group move. "Divide afresh"
forgets it all. When the only change to an uploaded add-on is that the map no longer uses
some of its files, they stay in it until it has to be uploaded again anyway.

The output folder, `<map>_addons` beside the map unless you choose another with Choose
folder..., gets the add-ons and two more files:

- `<map>_report.md`: each add-on with its size, its largest files and whether it is new,
  changed or to be uploaded, the `gmpublish` commands for those, every source with its size,
  files that were not found, and files that have to go into the BSP.
- `<map>_workshop.lua` for the server's `lua/autorun/server` folder, with a
  `resource.AddWorkshop` line for each add-on. `WORKSHOP_ID` stands where `workshop_ids` has no
  id yet.

After an upload, choose Mark as uploaded in the step's settings in the compile window.
Later runs then only name the add-ons that changed since. A dry run writes the report
alone. A compile inside cordons is always a dry run, as most of the content would seem to
be gone.

[SourceCubemap](https://github.com/riggs9162/SourceCubemap) builds cubemaps without
starting the game; Mallet runs it in place on the compiled BSP so the cubemaps keep the
map's name.

## Mallet Options

Edit > Mallet Options... (or the gear on the toolbar) holds every setting, each applied
and saved as you change it. Pages are grouped by topic on the left; each page shows its
settings in cards, with a short explanation under every setting's name, switches for
anything that is on or off, and a Reset button that asks before putting the page back
to its defaults. The search box above the pages finds any setting on any page by a word
from its name or explanation, such as `fov`, `autosave` or `shadow`, and the list of
pages shows how many settings matched on each. A red dot beside Game means no game
folder is set yet, and Keyboard lists every shortcut as key caps, which the search finds
by action or by key.

- **Game**: the game folder, the Steam folder searched for an installed game, mounted
  games and FGD files. Choosing another game clears the search text and folder of the
  texture, model and soundscape browsers, as they were picked among the last game's
  content. Add FGD files... reads your own FGDs after the game's, so their
  classes join the game's ones and a class of the same name replaces the game's, as in
  Hammer's Game Data files list. Each added file has a remove button, and Use only the
  game's own FGD goes back to the default. An `@include` is looked for beside the FGD,
  then in the game folder and the `bin` folders of the game and of the installs its tools
  come from, so a custom FGD kept anywhere can include `base.fgd`. An included file found
  nowhere is left out with a warning, and the rest of the classes still load. When a file
  cannot be read, the card says why.
- **Compile tools**: VBSP, VVIS, VRAD, VBSPInfo, BSPZip, SourceCubemap and the game, each
  found automatically, with a menu of every copy found, including 64-bit and Hammer++
  builds, and for a game that ships no compilers those of the game it builds on.
- **Compiling**: how compiles run, the folder `.mallet` maps compile in and how much
  compiler output the compile window keeps.
- **Viewports**: draw distance (5000 units at first), field of view, how strongly the
  shaded textured view shades faces, the frame rate limit, hiding props past their
  fade distance, lower levels of detail for distant props, occlusion culling, whether walls that instances place hide
  glows (which they do at first), whether prop faces are left out when seen from behind
  (which they are at first), the 3D camera's preview in the 2D views
  and how far it reaches, where the map border shows (the 2D views, the 3D views, and
  whether brushes and props in front of it hide it in 3D, which they do at first) and
  whether the 2D grid ends at it, camera speed, crouch speed and acceleration,
  how far the mouse wheel moves the camera, mouselook sensitivity, drawing the plane a
  move drag slides along (for debugging),
  how far the wheel zooms the 2D views, how close a click must be to select a brush, the
  grid of new maps, whether new maps start with the 3D grid, how dense the grid may get and
  how often grid lines are highlighted, and
  whether the 3D view outlines what the mouse is over and shows tool hints.
- **Lighting preview**: HDR or LDR light values; the sun, sky light, dynamic lights, texture
  lights, self-illumination, lights that start dark and appearances; sun and light
  shadows with their sizes, softness, how many lights cast them, how many more get small
  shadow maps and their size, and how many directions sky light is traced from; whether
  faces are lit per luxel or every pixel, and whether luxels are filtered; exposure, tone mapping, fill light, bounced
  light, fake bounce,
  fog, glows and light helpers; and how far lights
  reach, how many may light one spot, whether props skip the lights that walls hide
  from them and whether faces keep their baked light while you edit.
- **Sound preview**: the preview's volume, whether soundscapes and ambient generics play,
  whether walls make sounds quieter, whether it falls silent while another window is
  active, and whether the 3D view names the soundscape.
- **Colours**: the background, grid, axis, selection, tool, handle and texture-face
  colours of the views, Hammer's by default, the colour of the selection's outline in
  the 3D view and of the boxes around selected props, whether selected props, entity
  icons, sprites and text each glow in a colour of their own and which, the colour of
  the 3D camera in the 2D views and the colour of the map border.
- **Editing**: the texture new brushes get, the Entity tool's class, how many recent
  textures are listed, texture lock and texture scale lock, the rotation snap step,
  arrow-key nudging in the 2D views and, if you want it, in the 3D view, the 3D gizmo
  and whether it follows the world's axes or the selection's own, and the 3D-first editing
  preset, which switches the gizmo, the 3D grid and the 3D arrow nudge together.
- **Files**: the format new maps are saved in, how many recent maps are kept, autosave
  (how often, how many copies of each map, how much space and which folder), and the
  Windows file types.
- **Texture browser**: scrolling, thumbnail size, loading threads and how many
  thumbnails stay in memory.
- **Interface**: the size of menus, panels and text, vertical sync, the Christmas
  decorations, where the toolbar, map tabs, tool palette and the parts of the object panel sit,
  float or whether they are hidden, whether your Discord profile shows the map you are editing
  (Rich Presence, on by default), and whether Mallet checks for newer releases by itself (see
  [Updates](#updates)). Christmas decorations are snow falling over the window and a
  garland of lights along the top of the viewports. They show from 1 December to
  6 January unless you set them to Always or Off, never get in the way of a click, and
  are left out of the screenshots agents take.
- **Keyboard** and **Automation**: the key bindings, and whether the MCP server runs and on
  which port.

Settings are saved in `%APPDATA%\Mallet\config.json` on Windows and
`~/.config/Mallet/config.json` on Linux (`$XDG_CONFIG_HOME` is honoured). If that file
ever cannot be read, Mallet starts with default settings and keeps the old file as
`config.unreadable.json` beside it, so nothing is lost.

When a file cannot be read or written, Mallet says why in plain words and what to do, such as
closing the program that uses the file or freeing space on the drive. The system's own
message follows in square brackets; include it when you report a problem.

If an error ever closes Mallet, a message says what happened to your maps and what may help,
with the technical details last. Mallet also writes what went wrong to `%APPDATA%\Mallet\crash.log`
on Windows or `~/.config/Mallet/crash.log` on Linux. Attach that file when you report the
problem. Your unsaved maps are copied to the autosave folder first; see
[Autosave and crash recovery](#autosave-and-crash-recovery).

On Windows this also covers faults outside Mallet's own error handling, such as an access
violation in a graphics driver or a stack overflow, which would otherwise close Mallet
without a word. `crash.log` then names the fault and the module it happened in, and a
dump of the process goes to the `crashes` folder beside it (the newest five are kept).
Attach both when you report the problem. The maps cannot be copied after such a fault,
but Mallet offers its latest autosave copies when it starts again.

Where you leave the main window and every panel (Face Edit, the texture browser, Compile,
Options and the rest), and their sizes, are remembered between runs in
`%APPDATA%\Mallet\data` on Windows or `~/.local/share/mallet` on Linux. Set
`MALLET_PROFILE` to keep a separate layout, as test copies do. Set `MALLET_OFFSCREEN=1` as
well to start a copy with its window off the screen and without taking the keyboard: a
program can still drive it and take screenshots of it, and it never opens over your work.
Such a copy does not remember where its main window was.
The viewport layout, each viewport's view type, the places of the toolbar, map tabs and tool
palette, the places of the object panel's parts and the docked dialogs, their tabs, and the dock
widths and heights are remembered in the settings (`config.json`). A floating window's position
and size are kept with the other window positions.

## Automation

While Mallet runs, a local automation interface (an MCP server) on
`http://127.0.0.1:7414/mcp` lets other programs on your computer inspect and edit the open
map, compile it and take screenshots. Mallet Options > Automation changes the port or turns
it off. The included `.mcp.json` registers it for MCP clients, and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) lists its tools. `set_settings` can arrange the
window: the viewports with `{"interface": {"viewports": {...}}}`, the parts of the object panel
and the dialogs with `{"interface": {"docks": {...}}}`, where the docks include `bottom` and
dialogs are named in a group's `tabs`, and the bars with `{"interface": {"panels": {...}}}`,
where `"toolbar_floating": true` or `"tool_palette_floating": true` lets one float.

Each MCP session gets its own multiplayer guest. Mallet recognizes Codex and Claude from
their client names. Check `agent_name` in `get_status` or call `set_agent_name` with
`{"name":"Claude"}` to change only the current session’s label. Reconnect both clients
after upgrading Mallet so each receives its own session ID.

A connected program works in its own view by default: its own tab, camera, 2D views, grid,
selection and tools. Its changes show in your viewports straight away and undo with Ctrl+Z,
while your camera, selection and tab stay where you left them. When a map's file changes on disk,
the question about unsaved changes is yours to answer in the window; a connected program is told
that the file is newer and is refused a save that would replace it. In its own view a connected
program always has the four standard views (camera, top, front and side), whatever viewports the
window shows. Turn off "Connected programs work in their own view" in the same panel to let it
drive the window itself, for example to test tools with `send_input`.

A program in its own view can still see your side: what you have selected and where your
camera and 2D views look (`get_user_view`), take your selection over to work on it (`select`
with `user_selection`), and take a picture of your view (`screenshot` with `view: "user"`),
so you can select something and ask it to change "this". With `viewport: "all"`, that
picture is laid out as you arranged the viewports, without any you closed.

A picture of a large map never holds the window up for long. When its models
or textures are still loading or the lighting preview is still working out its light after about
three seconds, the program gets the picture as far as it is, with a note to take it again shortly.

[skills/mallet-mapping](skills/mallet-mapping/SKILL.md) holds staged mapping guidelines for
clients that read skill files.
[docs/MAPPING_FOR_AI_AGENTS.md](docs/MAPPING_FOR_AI_AGENTS.md) is a shorter guide in one file that
you can hand to any AI agent: setup, sizes, interiors, light, limits and common mistakes.
