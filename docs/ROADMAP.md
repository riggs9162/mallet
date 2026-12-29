# Mallet roadmap

What Mallet still needs to match Valve's Hammer 4.x and Hammer++, grouped into milestones
in the order they are planned. Each item says where the feature comes from:

- **Hammer**: stock Hammer, as documented on the
  [Valve Developer Community](https://developer.valvesoftware.com/wiki/Category:Hammer)
  (menus, dialogs, toolbars, tools and the hotkey reference).
- **H++**: added or changed by [Hammer++](https://ficool2.github.io/HammerPlusPlus-Website/features.html).

Tick an item off when it ships, and move it to [Already in Mallet](#already-in-mallet) once
its milestone is done. Last compared against both sources on 2026-11-09.

## Milestone 0: Hammer muscle memory

Small differences in how Mallet answers the mouse and keyboard, which a mapper coming from
Hammer trips over on every edit. Keys and behaviour follow the
[Hammer Hotkey Reference](https://developer.valvesoftware.com/wiki/Hammer_Hotkey_Reference)
and the [Selection Tool](https://developer.valvesoftware.com/wiki/Hammer_Selection_Tool) page.

- [x] A box dragged with the Selection tool stays on screen with handles to resize or move it; Enter selects what it covers, by each object's centre cross, and Escape drops it. Automatic infinite selection, in Mallet Options, selects as soon as the mouse is let go. Hammer
- [x] Shift+arrow keys clone and nudge the selection. Hammer
- [x] Undo and Redo step through selection changes as well as edits, so Ctrl+Z after a click goes back to what was selected before. Face selections in the texture tool count too. Mallet
- [x] Texture painting: Shift and the right mouse button held in a 3D view put the current texture on every face the cursor passes over, without selecting them, as one undo step, with the crosshair painting in mouselook. Mallet
- [ ] Alt held while rotating turns freely, whatever the rotation snapping. Hammer
- [ ] Page Up and Page Down step through the objects under the last click, outside the Camera tool. Hammer
- [ ] Escape leaves the current tool for the Selection tool, as Hammer's does for every tool except Magnify, Texture Application and Overlay. Clip and Cordon already return to Selection once their pending work is cleared. Hammer


## Milestone 1: everyday brush editing

The tools a mapper reaches for every few minutes.

### Clipboard

- [x] Cut, Copy and Paste (Ctrl+X, Ctrl+C, Ctrl+V, plus Ctrl+Insert, Shift+Insert and Shift+Del), pasting at the cursor: centred on it in a 2D view, resting on the brush face, prop, instance or entity under it in a 3D view, where the paste follows the mouse until a click drops it. Hammer
- [x] Copying between map tabs, with new ids and entity names kept or made unique. Hammer
- [x] Paste Special (Ctrl+Shift+V): copies, offset, rotation, name prefix or suffix, group the copies. Hammer
- [x] Paste Special that rotates around the pivot. H++

### Clipping tool (Shift+X)

- [x] Two-point clipping in the 2D views, keeping the front, the back or both halves (Shift+X cycles). Hammer
- [x] Click away from the clip points to switch the kept side, drag there for a new line, Esc to drop it. Hammer
- [x] Ctrl+drag a clip point to move the whole line, and O to show the size of the kept pieces. Hammer
- [x] Three-point clipping, switched with C. H++
- [x] Clip plane, handles and red highlight of the brushes it cuts in the 3D view. H++
- [x] Clipping brushes that belong to entities. H++
- [x] Overlays on clipped faces keep their faces. H++

### Vertex tool (Shift+V)

- [x] Drag vertices and edge midpoints in the 2D and 3D views, with grid snapping. Hammer
- [x] Arrow keys nudge the selected vertices in the 2D views. Hammer
- [x] Splitting a face by selecting two vertices (Ctrl+F). Hammer
- [x] Merging vertices that are dragged onto each other, with a prompt. Hammer
- [x] Live update of the brush and undo inside the tool. H++
- [x] Red highlight on faces of invalid shapes. H++
- [x] Vertex editing of brushes with displacements, which follow the corners of their faces. Hammer

### Brush operations

- [x] Carve (Ctrl+Shift+C). Hammer
- [x] Carve with props: cut a doorway or window opening that fits a placed prop. Mallet
- [x] Make Hollow, with a wall thickness. Hammer
- [x] Merge brushes that form a convex shape (Ctrl+Shift+M), with a convex hull fallback when they do not. H++
- [ ] Polygon tool: draw a convex brush point by point in a 2D view. H++
- [x] Primitives for the Block tool: block, wedge, cylinder, spike, sphere and arch, with the Arch Properties dialog. Hammer
- [x] Block tool in the 3D view: drag on a brush face, or on the ground where there is none, to draw the box there, and drag the handles on it to resize it. Mallet
- [x] Push and pull: Shift+drag a face of a selected brush in the 3D view to move it along its normal, snapped to the grid, with the faces of other selected brushes in the same plane moving along. Mallet
- [ ] Torus primitive with its properties dialog. Hammer
- [ ] Center Origins. Hammer
- [x] Drop to Floor (End): set each selected object down on what lies below it. H++
- [ ] Move objects to the nearest ceiling, and align dropped objects to the surface normal. H++
- [x] Entity tool ghost: the entity or prop a click would make follows the cursor over surfaces in the 3D view, set down by its box, and the click creates it there. Mallet

### Entities and groups

- [x] Tie to Entity (Ctrl+T), adding brushes to an existing brush entity when asked, and
      splitting a brush picked in Solids mode off its brush entity. Hammer
- [x] Move to World (Ctrl+Shift+W). Hammer
- [x] Group and Ungroup (Ctrl+G, Ctrl+U). Hammer
- [x] Copied, pasted and cloned groups become new groups of their own. Hammer
- [x] Ignore Groups (Ctrl+W), and the Objects and Solids selection modes in the side panel. Hammer

### Grid, views and navigation

- [x] Show Grid (Shift+R) and Snap to Grid (Shift+W) toggles; Alt held while dragging skips snapping. Hammer
- [x] `[` and `]` (and Alt+A, Alt+S) for the grid size. Hammer
- [ ] Microgrid sizes 0.125, 0.25 and 0.5, and a custom grid size (View > Set Grid Size). H++
- [x] 3D grid on brush faces (P), at the grid size with the 2D grid's highlighted and major lines, in the textured, shaded and lighting views. Hammer, overhauled in H++
- [x] Outline what the mouse is over in the 3D view: what a click would select, or the face the texture tool would pick.
- [x] A tool hint line in the 3D view that follows the tool, the gizmo, drags and what the mouse is on, with keys named as they are bound.
- [x] Two-point clip line drawn on a brush face in the 3D view; the cut runs straight into the face.
- [x] Arrow keys nudge the selection in the 3D view, behind an option: across the floor or up and sideways, the way they point on screen. Camera turning stays the default.
- [x] A 3D-first editing switch that turns on the gizmo, the 3D grid and the 3D arrow nudge together; classic Hammer stays the default.
- [ ] Drag the ends of a clip line in the 3D view, and grab a face line's points in a 2D view.
- [x] Maximise and restore a viewport (Shift+Z). Hammer
- [x] Resizable viewports: drag any line between them, or the point where they cross; double-click a line to centre it. The layout is remembered. Hammer
- [x] Autosize Views (Ctrl+A) puts every line between the viewports back in the middle. Hammer
- [x] Split, close, swap and dock viewports from their labels, and pick a layout of one to four views from View > Viewport Layout. Each viewport's view type is remembered. Mallet
- [x] Each map tab keeps its own 3D view type for every camera viewport: textured, shaded textured, wireframe or lighting preview. Mallet
- [x] A map file keeps its 3D view types, so a map saved in the lighting preview opens in the lighting preview. Mallet
- [x] Move the toolbar, map tabs and tool palette to another side of the window or hide them, and let the toolbar and tool palette float over it. Mallet
- [x] An object panel made of parts that tab together, stack in a dock on the left, on the right or along the bottom of the window, float in windows of their own or hide. Mallet
- [x] Dockable dialogs: every dialog, from Object Properties, Compile and the browsers to Mallet Options and questions such as Make Hollow, joins the docks as a tab or on its own and goes back to its own window; a question that waits for an answer stays in front of its group. Mallet
- [x] An object panel with folding sections that scrolls, wraps and shortens long labels when narrow, and keeps the width it is dragged to. H++
- [x] F2 to F5 switch the active viewport's type; Tab cycles 2D views. Hammer
- [x] Preset zoom levels 1 to 9 in 2D, and Ctrl with the mouse wheel zooming every 2D view. Hammer
- [x] Center Views on Selection (Ctrl+E) and Center 3D View on Selection (Ctrl+Shift+E). Hammer
- [x] 3D view clipping plane on 1 and 2. Hammer
- [x] Go to Coordinates and Go to Brush Number (Ctrl+Shift+G). Hammer
- [x] Camera tool (Shift+C): several cameras, switched with Page Up and Page Down. Hammer
- [x] The 3D camera starts at the origin with level angles in a new map or one without a saved camera. Hammer
- [x] Magnify tool (Shift+G). Hammer
- [x] Drag select: with the Selection tool, holding Shift and the left button selects everything the cursor or crosshair passes over, in 2D and 3D (Hammer++ holds Ctrl). H++
- [ ] Show selected brush numbers alongside the count and dimensions already in the status bar. Hammer
- [x] Local or global gizmo space (Ctrl+J): the gizmo's arrows, rings, scale cubes and resize handles follow an entity's angles or the faces of a turned brush. H++
- [ ] Gizmo axis locks, and a box mode for X to cycle to. H++
- [x] Drag the move gizmo's centre to set the selection down on the surface under the mouse, on the grid.
- [x] Drag the rotate gizmo's centre to put the pivot on a surface in the 3D view.
- [x] X shows and hides the 3D gizmo, which starts hidden; dragging an object in the 3D view never moves it. H++
- [x] Resize handles on the selection's box in the 3D view: drag a face or a corner, as in the 2D views.

## Milestone 2: displacements

Mallet draws displacements and has Hammer's main displacement tools; these items are left.

- [x] Draw displacement surfaces in the 3D and 2D views, with alpha blending of two-texture materials. Hammer
- [x] Create and Destroy with power 2, 3 or 4 from the Face Edit sheet. Hammer
- [x] Select displacement faces in the texture tool, with the Displacement tab. Hammer
- [x] Paint Geometry: raise, lower, smooth and set, along the face normal or an axis, soft or hard edges, distance, radius, autosew. Hammer
- [x] Paint Alpha for blended materials, with Invert Alpha. Hammer
- [x] Sculpt mode (push and pull, carve, blend). Hammer
- [x] Sew, Subdivide and Noise. Hammer
- [x] Select Adjacent: add the displacements that meet the selection on any of their four sides. Hammer
- [x] Displacement Edge Collapse. Hammer
- [x] Draw displacements of different power joined along their shared edge, one long edge against two shorter ones included. H++
- [x] Elevation and Scale attributes. Hammer
- [x] Clip displacement brushes, fitting each cut displacement to its half. H++
- [x] Keep displacement luxel scales coarse enough for their lightmaps to fit, show the lightmap size in Face Edit and report displacements whose lightmaps are too big. Hammer
- [x] Collision masks: no physics, no hull, no ray collision, and showing walkable surfaces. Hammer
- [x] Change the power of existing displacements, keeping their shape. Hammer
- [x] Reset shape and reset alpha. Mallet
- [x] Smooth the whole selection as one surface, keeping its outer edge. Mallet
- [x] Blend textures by slope or height, for two- and four-texture blends. Mallet
- [x] Two-texture blends drawn from their own two textures in the 3D views, not from the texture browser's picture of the mix. Hammer
- [x] Four-texture blends drawn with the game's own formula, so soil and moss gather in joints and cracks in the 3D views as they do in the game. Mallet
- [ ] Toggle displacements on and off and a displacement selection mask on the toolbar. The toolbar already hides displacements in 2D. Hammer
- [ ] Discard power 0 and 1 displacements on load, with a warning. H++

## Milestone 3: map organisation

- [x] QuickHide: H, Ctrl+H and U. Hammer
- [x] Convert QuickHide Objects to VisGroup. Hammer
- [x] VisGroups panel in the side panel, with show, hide and auto VisGroups (world, entities, displacements, tool brushes). Hammer
- [x] Edit VisGroups and New VisGroup dialogs, and Move Selection to VisGroup. Hammer
- [x] VisGroup tab of Object Properties, for brushes and entities. Hammer
- [ ] Nesting VisGroups by dragging one onto another, and reordering them. Nested groups from Hammer already load, show and hide. Hammer
- [ ] Auto VisGroups from the FGD's `@AutoVisGroup` lists, and hiding new objects that fall into a hidden auto VisGroup. Hammer
- [ ] Enable "Hidden objects too" in Replace Textures. The checkbox is still disabled. Hammer
- [x] Cordon tool: toggle cordon, edit cordon bounds, compile only inside the cordon. Hammer
- [x] Hide the objects outside an active cordon in the views. Hammer
- [x] Several named cordons at once that stock VBSP can compile, each with its own switch, in a Cordons window. H++
- [ ] Add normal colours and a hide-all switch for instances. Mallet already draws and picks tinted `func_instance` contents in place. Hammer
- [ ] Collapse an instance into the map. Hammer
- [x] Edit Instance: open the map an instance places in a tab, from the Open button in its Object Properties. Hammer
- [x] Instance browser: every map an instance can place, with a turnable textured, lit or wireframe 3D preview with real models, its contents and `$parameters`, set on the selected instances or given to the entity tool. Mallet
- [ ] Create New Instance from Selection, placed in the right spot. Hammer, improved in H++
- [ ] Edit Instance with Preview: the parent map shown around the instance, also by middle-clicking it in 3D. H++
- [ ] Prefabs: create from selection (Ctrl+R), a prefab library and inserting prefabs with the Block tool. Hammer
- [ ] Manifests: create manifest, sub-maps and their visibility. Hammer (low priority)

## Milestone 4: entities, models and content browsers

### Object Properties

- [x] Model tab: skin, sequence and frame for prop entities, shown in the 3D view. Hammer
- [ ] Model tab: body groups and attachments. The model browser already previews body groups. Hammer
- [ ] Browse buttons for sprite and material keyvalues; model, sound and particle keyvalues have theirs. Hammer
- [x] Go to target (Hammer's Mark) and the eyedropper on an output's target.
- [ ] Mark, Mark + Add and the eyedropper on target name keyvalues. Hammer
- [ ] Copy and Paste of keyvalues between entities. Hammer
- [x] Angles compass with Up and Down. Hammer
- [x] Suggestions while typing classes, targetnames, keys, choice values and output and input names, also in the Entity tool and the Entity Report.
- [ ] Help button showing the class's description, keyvalues, inputs and outputs. Object Properties already shows contextual help for the class and individual fields. Hammer
- [ ] Comments field. Hammer
- [ ] Right-click a keyvalue to reset it to its default. H++
- [ ] Redesigned colour picker with RGB and HSV, a palette saved per map, opened with C on a light or prop. H++

### Browsers

- [x] Model browser: thumbnails, folder tree, search with wildcards and `!` negation, model preview with skins and bodygroups. Hammer, improved in H++
- [ ] Model browser: several panels, and attachments in the preview. H++
- [x] Draw props in the 3D views with their `skin` and `body` keys (or `SetBodyGroup`), showing only the first choice of each body group by default, as the game does.
- [x] Draw the handle a `prop_door_rotating` picks with its `hardware` key.
- [x] Draw animated props in the pose the game shows: the `DefaultAnim` sequence, else the one `sequence` numbers, at the frame `cycle` gives, skinned through the model's bones.
- [x] Soundscape browser: the game's soundscapes by script file, what each plays, a listen button and a way to give one to the selected `env_soundscape`.
- [ ] Room effects (`dsp`) in the sound preview. The browser lists the requested effect, but the preview does not apply it.
- [x] Sound browser (Ctrl+Shift+S) with playback of WAV, MP3 and OGG, a volume slider and Reload Sounds, plus the wave with its loop point, game sounds from the sound scripts and from Lua `sound.Add`, stars and recent sounds. Hammer, improved in H++
- [x] Particle browser with a live preview of each system that turns, pauses and changes speed. Hammer (from Alien Swarm), improved in H++
- [ ] Alpha channel display in the texture browser. The Alpha button shows transparency over a checkerboard. It does not show the channel by itself. H++
- [ ] Entity Gallery. Hammer (low priority)

### Entity tools and reports

- [x] Find Entities (Ctrl+Shift+F). Hammer
- [ ] Replace (Ctrl+Shift+R) for keyvalues. Hammer
- [x] Entity Report: filter by class, name or keyvalue; go to, select, properties and delete. Hammer
- [x] Entity Report: pick several rows, follow the editor's selection, list an entity's outputs and inputs, and flag entities with problems
- [x] Show Connections: lines between the selected entities and the entities their outputs reach, in the 2D and 3D views. Hammer
- [x] Outputs checked as the game reads them: targets by name, class and wildcard, outputs and inputs the class has, and parameter types
- [x] Outputs tab as a list with marks, an editor that says the output in words, typed parameters, copy and paste between entities, and outputs shared by several entities
- [x] Map Logic: every output in the map in one window, with filters
- [ ] Show Connections for every entity at once, and for keyvalues that name entities
- [x] Graph view in Map Logic: entities as cards in columns, outputs as arrows, with pan, zoom and the list's filters
- [ ] Move cards by hand in the logic graph and keep where they were put
- [x] Overlays on displacements following the displaced surface. Hammer
- [ ] Overlay handles in the 2D views, and rotating an overlay from a handle. The Overlay tool already has corner handles in 3D. Hammer
- [x] Overlay tool: the picture shown faded under the cursor before the click, a drag across a face to draw the overlay at any size, clicks that stack overlays, and the selected overlay's faces outlined
- [x] Decals shown on the walls instances place, and a Decal tool that places them there, shows the picture under the cursor first and stacks decals
- [ ] Decals inside an instance shown on the map's own brushes and on other instances
- [ ] Path tool: place and chain path entities such as `path_track` and `path_corner`. Hammer
- [ ] Sprinkle tool with presets. Hammer (CS:GO), H++
- [ ] Physics tool: drag, explode and shoot props, ragdolls and brushes, keeping their poses. H++
- [x] Propper: turn selected brushes, displacements and props into a model compiled by StudioMDL with its collision model, and put it in the map as a prop in their place, with Propper++'s settings, Build Only and Compile Only, collision for every model of a mass conversion and a choice of origin. H++
- [x] Propper prop combine: meshes split at the vertex limit, levels of detail kept when combining props, skins set up in the window, and draw calls shown before building. H++
- [x] Propper lightmap atlas: one texture for the whole model with its own UVs, baked from the materials with alpha, tints and displacement blends, four-texture ground included, in DXT1, DXT5, RGB888 or RGBA8888. H++
- [x] Overlays and decals baked into exported and Propper models from the brushes they lie on, without selecting them
- [x] Propper origin picked by clicking in the 3D or 2D views, with a marker and typed coordinates
- [x] Propper subdivision by edge length, so large faces get vertices for per-vertex lighting and small ones are left alone
- [x] Propper ambient occlusion baked onto the atlas, in the background with progress and cancel, and saved as its own texture on request. H++
- [x] `editor_text`: 3D text placed in the map, which only the editor shows. H++
- [x] Apply Current Texture to selected brushes (Shift+T). Hammer

## Milestone 5: what the viewports show

The lighting preview already shows the skybox, fog, glows and tool texture hiding; these
items bring the same to the other modes and add Hammer's and Hammer++'s other previews.

- [x] Ropes and cables hanging between `move_rope` and `keyframe_rope` entities as the game hangs them, in the 3D and 2D views. Hammer
- [x] Editor sprites for point entities (`iconsprite()`), such as logic and ambient entity icons. Hammer
- [ ] Show Helpers: spheres, cones, lines and angles the FGD's helpers describe, in every view. The Helpers switch covers point entity boxes, sprites and editor models in 3D. Hammer
- [ ] Toggle entity names in 2D. Model Wireframes in 2D is already available from View and the toolbar. Hammer
- [x] 3D Shaded Textured, with the shading's strength in the options. Hammer
- [x] A frame rate limit in the options.
- [ ] 3D Filled Polygons and Draw Materials Opaque modes. Hammer
- [x] Toggle editor objects: tool textures (Ctrl+Shift+F2) and editor models and sprites (Alt+O) in the textured view. H++
- [ ] Add collision model wireframe and detail sprite toggles. Nodraw already has its own toolbar switch. Hammer
- [x] Props past their fade distance hidden, and distant props drawn with their models' lower levels of detail, as the game does. Mallet
- [x] Prop faces seen from behind are not drawn, as in the game, unless their material has `$nocull`, with a switch in the options to show both sides. Mallet
- [x] Occlusion culling in the textured and lighting views: brushes and props wholly behind what is in front of them are not drawn. Mallet
- [x] Glow sprites hide behind the walls that instances place, as in the game, with a switch in the options to see them through. Mallet
- [x] A much quicker lighting preview where there are many lights: props add up only the lights that reach them past walls, found in the background, which also stops lights shining through walls onto props, with a switch in the options; hidden surfaces are no longer lit, and faces showing their luxels skip the lights baked into them. Mallet
- [x] Editing in the lighting preview stays smooth: an edit draws only the shadow maps again that look at what changed, and the light already baked and bounced stays on show while the new light is worked out a little each frame, with only the edited faces lit live until then. Mallet
- [x] The 2D views can show, and let be clicked, only what the 3D camera sees, so large maps stay workable in 2D. Mallet
- [x] A toolbar toggle hides displacements in the 2D views, so terrain does not bury the brushwork of large outdoor maps. Mallet
- [x] Prop models load in the background, so a large map opens at once however slow the disk is. Mallet
- [ ] Model fade preview with start and end fade distances. The preview already hides props beyond `fademaxdist`. Hammer
- [ ] Toggle the 2D skybox itself in the textured view. Both skies render, and the toolbar already toggles the 3D skybox and sky faces. H++
- [ ] Fog preview in the textured view, with View > Set Fog Preview choosing the controller. H++
- [x] Water as the game draws it, after the Source SDK's shaders: moving waves, reflections of the world, bent and murky depths, clear shores and the view from below, in the textured views and the lighting preview, with the reflections' detail in the options. H++
- [x] Material proxies: animated, scrolling, turning and pulsing textures, for every proxy that time alone drives. H++
- [x] Detail textures, blend modulate textures, self-illum masks, refracting glass and modulate materials in the 3D views.
- [x] Seamless materials (`$seamless_scale`): cave rock runs on from floor to wall to roof in the 3D views, as in the game.
- [x] Models that glow through `$EmissiveBlendEnabled`, as converted Half-Life: Alyx models do, and `$selfillum` on models in the shaded view and the model browser as well as the lighting preview. Mallet
- [x] Volume clouds, as the glowing middle of Episode 2's portal storm is made of, on models. Mallet
- [x] `prop_scalable` at the size the map gives it as it starts. Mallet
- [ ] Render effects: `rendercolor`, `renderamt`, render modes and bodygroups. Game sprites already use the colour, amount and render mode. Props already respect body groups. H++
- [x] Particle systems played for `info_particle_system`, all or only selected ones, in the map and its 3D skybox, with control points that follow turning brushes. H++
- [ ] Particle systems sorted among glass and other see-through faces; they are drawn after those.
- [ ] Particles that bounce off displacements, follow bones and hitboxes, or are drawn as blobs.
- [x] Smoke drawn for `func_smokevolume`, moving and fading near walls as in the game.
- [x] Rope preview with simulated sag for `move_rope` and `keyframe_rope`, draped over the brushes a `Collide` rope falls against. H++
- [x] Selection glow around selected models. H++
- [x] Selection glow around the shape of selected entity icons, sprites and text, in place of a box. Mallet
- [x] A glow colour of its own for selected props, entity icons, sprites and text, switched on and set in Mallet Options > Colours; one colour for them all at first. Mallet
- [ ] Lightmap grid view with luxels tinted by brightness, including static prop luxels. The lighting preview can show unfiltered brush luxels. Hammer, improved in H++
- [x] Model hotloading: models and materials reload when they change on disk. H++
- [x] Load and show a portal file (`.prt`). Hammer

## Milestone 6: files, checks and safety

- [x] Check for Problems (Alt+P) with Go To and Fix, and Fix All. Hammer
- [x] The map border at ±16384 units drawn in every view, with the grid stopping there, and brushes that touch or cross it flagged by Check for Problems. Brushes and props hide it in the 3D view, and Options > Viewports can hide it per kind of view, draw it over everything or let the grid run past it.
- [x] Line breaks and quotation marks kept out of saved keyvalues and outputs, and found and fixed in maps that have them by Check for Problems. Mallet
- [x] Brushes saved with wrong corners for Hammer++ found and fixed by Check for Problems. Mallet
- [x] Map Information dialog: counts of solids, faces, entities and textures. Hammer
- [x] Map Properties shortcut for worldspawn (skybox, detail material, map version). Hammer
- [x] Autosave every few minutes into a backup folder, with a number of copies kept and a limit on the space they take. Hammer
- [x] An offer to restore the autosaved copies when Mallet starts after it did not shut down correctly. Hammer
- [x] Crash recovery: an error message and autosaved maps when Mallet crashes, and on Windows a report and a dump of faults in native code. H++
- [x] Ask to save each map with unsaved changes when Mallet closes. Hammer
- [x] Maps that another program writes are read again by themselves while they have no unsaved changes, with a question when they do and before a save replaces a newer file. Mallet
- [ ] Precise vertex data saved alongside planes so brushes never drift, with an option to turn it off. Existing `vertices_plus` data round-trips and follows brushes that are moved, resized or turned; edits that reshape a brush discard it. H++
- [ ] Diff Map File against another VMF. Hammer
- [x] Export Selection: write the selected brushes, displacements and props as a glTF model (.glb or .gltf) with their textures
- [ ] Export to DXF and OBJ, and Export Again (Alt+B). Hammer
- [ ] Open RMF and MAP files from older Hammers. Hammer (low priority)
- [ ] Undo levels setting. Hammer
- [ ] Load and save window state presets. Hammer
- [x] Discord Rich Presence, with the map name optional. H++ (low priority)
- [x] Christmas decorations over the holidays: falling snow and a garland of lights, with Off and Always in Mallet Options. Mallet

## Milestone 7: lighting and compiling

- [x] Hammer's normal Run Map dialog (F9), with Expert... for the compile window and remembering which was used. Hammer
- [x] Leak finding: Load and Unload Pointfile, Go to Leak, a walk along the line, Check for Leaks (VBSP alone), the entity that leaks and the hole it gets out through, with what in the hole does not seal. Hammer, extended
- [x] A compile queue: one compile runs at a time, and the maps queued behind it start by themselves, with a Queue tab to reorder and take out the waiting compiles and to show the ones that ended. Mallet
- [ ] Find every leak at once without compiling, by flood-filling the map from its entities. Mallet
- [x] Show VBSP's portal file (`.prt`) to check how VVIS sees the map, with where the most portals crowd. Hammer
- [x] Bounced light in the lighting preview, worked out as VRAD's radiosity does it, with ambient cubes for props. Mallet
- [ ] Bake through VRAD and read the lightmaps back into the lighting preview. Builds on the existing preview
- [ ] Static prop lighting in the preview, per vertex or per texel as VRAD does it. The preview already lights props with ambient cubes and draws their shadows. H++
- [ ] Raytraced preview mode. Hammer (Orange Box "3D raytrace preview", low priority)

## Not planned

- Radius culling (C): Hammer++ removed it because it slowed Hammer down and broke compiles.
- Convert WAD to VMT: only useful for GoldSrc content.
- Hammer's freezing process window: Mallet's compile window already runs the compilers on their own threads.

## Already in Mallet

Hammer and Hammer++ features Mallet has today, so the lists above stay focused on what is
left. See the [README](../README.md) for how each one works.

- Lossless VMF loading and saving, the `.mallet` format, map tabs, recent maps and Windows file types.
- Games of the Alien Swarm engine branch, such as Lambda Wars: their packed content, their models, the FGD their `gameinfo.txt` names, and compilers borrowed from Alien Swarm.
- Hammer's four-viewport layout as the starting layout, with 3D Textured, 3D Shaded Textured, 3D Wireframe, 3D Lighting Preview and 2D Top, Front and Side views.
- Selection, Block, Entity and Texture Application tools; scale, rotate and skew handles; the Hammer++ 3D gizmo and pivot.
- Overlay (Shift+O) and Decal (Shift+D) tools, with overlays and decals drawn on their faces in 3D and outlined in 2D.
- Transform dialog, Snap Selected to Grid (and individually), Flip Objects, Align Objects, texture lock and texture scale lock, arrow-key nudging.
- Object Properties from the FGD: keyvalues with typed editors, SmartEdit, Apply, outputs, inputs and flags, for several entities at once, with suggestions as you type classes, names, keys and outputs.
- Map logic: outputs listed with marks for what is wrong, edited with typed parameters, copied between entities, drawn as connection lines in the views and listed for the whole map in Map Logic.
- Picking brush faces for side list keyvalues, such as overlay and cubemap faces, by clicking them in the 3D view.
- Face Edit sheet with Hammer++'s UV vector editing and hotspot texturing, Apply Nodraw, random shift, justify, smoothing groups and Replace Textures.
- Texture browser over every mounted game and addon, with Hammer's filters, keywords, Mark and Replace.
- Prop models in 3D and 2D, placed by `origin`, `angles` and `modelscale`.
- Hammer++'s 3D Lighting Preview, with per-luxel lighting, shadows, the 2D and 3D skybox, fog, glows, light helpers and the highlights and reflections of `$phong` and `$envmap` materials.
- A sound preview at the 3D camera: soundscapes chosen and played by the game's rules, and the ambient generics that play from the start, including those that instances place.
- Error messages in plain words that say what to try, with the system's own message after them.
- CompilePal-style compile window with presets, a separate thread, a Problems tab, a queue that runs compiles one at a time, SourceCubemap and leak lines (Load and Unload Pointfile).
- A Pack content compile step that finds the custom materials, models, sounds, particles and scripts a map uses and puts them into the BSP with BSPZip, as CompilePal's PACK step does.
- A Workshop add-ons compile step that writes a Garry's Mod map's content as several `.gma` files instead: divided into groups below a size limit, stable from compile to compile, with a report of what changed and a Lua file for the server.
- Editable key bindings, Mallet Options for every setting (grouped pages of explained settings with switches, per-page reset and a search across every page), and a local automation interface (MCP).
- A debug mode in every build, on by itself in a terminal: a log, overlays for rendering and geometry, performance windows and a console.
- Update checks against GitHub releases when Mallet starts and every five minutes while it is open, and an Update Mallet window that installs a newer version in place.
