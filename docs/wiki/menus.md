## File

**New** and **Open** create tabs. **Recent Maps** lists the maps you worked on recently. **Save As** changes the working file. **Export a Copy** writes a separate VMF or Mallet file and keeps the original tab where it is. See [file formats and recovery](../files/).

* **Multiplayer** hosts or joins a [shared editing session](../multiplayer/).
* **Run Map** starts the [compile workflow](../compile/). **Compile Again** reuses the last preset.
* **Close Tab** affects one map. **Exit** asks about unsaved maps before closing the editor.

## Edit

**Undo** and **Redo** include selection changes. If undo restored a selection, the geometry edit may be one step further back. Each tab keeps its own history.

* **Cut**, **Copy** and **Paste** transfer objects across tabs. **Paste Special** repeats a selection with offsets and rotations. To make five evenly spaced columns, create one and paste four copies at a fixed offset. See [Transforms and copies](../transform/).
* **Select All**, **Select None** and **Cycle Select Mode** determine what moves together. Use **Delete** only after checking whether you picked a group or a single solid.
* **Find Entities** opens the [Entity Report](../checks/#find-entities) with the name filter ready. **Properties** edits the selection. **Apply Current Texture** uses the material in the Texture panel.
* **Mallet Options** searches [all settings pages](../options/). Search by part of a name, such as *autosave*, or by a key combination.

## Map

**Map Properties** edits the map’s worldspawn entity. To change the sky, find **skyname** and use **Browse**. **Show Information** gives brush, face, entity and texture counts and lists used textures.

* **Grid Settings** changes spacing. **Snap to Grid** constrains movement. **Snap to Half Grid** allows half steps. **Show Grid** and **Show 3D Grid** control the drawn grids separately.
* **Model Wireframes in 2D**, **Only What the Camera Sees in 2D** and **Displacements in 2D** reduce clutter. The camera filter also changes what you can select in those views.
* **Cordon** switches the compile regions on or off. **Cordons** manages the [individual boxes](../cordons/).
* **Entity Report** finds objects. **Map Logic** shows [connections](../logic/). **Reload Instances** reads [referenced maps](../instances/) again.
* **Check for Problems** examines map data. **Check for Leaks** runs VBSP. Load or unload a pointfile to trace a leak, use **Go to Leak**, or walk the line with **Next Leak Point** and **Previous Leak Point**. A [portal file](../leaks/#portal-file) shows the boundaries between visibility regions.

## View

Use **Active View** for one viewport and **Viewport Layout** for the arrangement of all views. **Panels** manages docks and dialogs. If the editor looks unfamiliar, check [Workspace and viewports](../workspace/) before resetting the layout.

* Centre the views on a selection or go to a brush number or coordinates. Use [QuickHide or VisGroups](../visibility/) when surrounding geometry gets in the way.
* Toggle tool textures, editor helpers, nodraw, sky textures and the 3D skybox separately. Use **Show Connections** to follow entity outputs in the map.
* **Particles** controls which effects play. Pause for inspection or restart to watch an effect from the beginning. **Net Graph** shows frame timings and draw counts.
* **3D Transform Gizmo** shows the handles. **Local Gizmo Axes** switches between the world axes and the selection’s own axes.

## Tools

Choose a [palette tool](../tools/) to change what the mouse does. **Game Folder** and **Add Game Data Files (FGD)** configure assets and entity definitions for the current game.

| Task | Where to go |
| --- | --- |
| Build a ramp or split a face | [Vertex tool](../tools/#vertex) |
| Create a block, carve a shape, make a hollow or merge solids | [Brush operations](../brushes/) |
| Group or ungroup an assembly | [Groups and visibility](../visibility/) |
| Tie to Entity, Move to World or Drop to Floor | [Entities and properties](../entities/) |
| Compile a prop from brushwork | [Propper](../export/) |
| Place a prop or reuse a room | [Model Browser](../models/) or [Instance Browser](../instances/) |
| Choose an environment | [Sky Browser](../environment/), [Particle Browser](../particles/), [Sound Browser or Soundscape Browser](../sound/) |
| Apply a material | [Texture Application and the Texture Browser](../texturing/) |
| Transform, snap, flip or align objects | [Transforms](../transform/) |

**Texture Lock** carries textures with transformed geometry. **Texture Scale Lock** also stretches them with a resize. **Rotation Snap** constrains turns to the configured step. Check these settings before repeating a transform across a facade.

## Help and Debug

**Check for Updates** checks the available [release](../updates/). **About Mallet** identifies the editor build. **Join the Discord** opens the community invite. Enable **Debug Mode** to add the [Debug menu](../debug/) for the current run. When reporting an issue, include the version, game, affected viewport and the steps that reproduce it.
