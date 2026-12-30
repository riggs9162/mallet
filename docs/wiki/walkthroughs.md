## first-map#build-a-sealed-room

### Read the room in four views

![A blue floor, gold end walls and grey side walls form a room around a player start and a light.](../media/room.webp "Watch the shell close. The final frame adds the ceiling after both point entities are inside.")

Use the lower panes to catch a common mistake. A wall from Z = 0 to 192 has the intended height but starts inside the floor. Its top will sit 16 units below the ceiling. Move the entire wall up one grid step and inspect both ends.

## first-map#look-inside

![The shaded view from inside the room faces the spawn marker between a gold wall and a grey wall.](../media/inside.webp "The view from the blue floor. The spawn marker stands clear of both walls.")

If you see only sky, return to the top view and find the rectangle enclosing the player. Frame the selection with **Ctrl+E** and fly back through the nearest wall. Use [the lighting comparison](../lighting/#preview-behaviour) to check the lamp from the same position.

## tools#block

### Read a pending block

![A pending cube has white handles and matching footprints in three grid views.](../media/block.webp "The white handles are still editable. Check the lower views before pressing Enter.")

Try drawing a 128 × 128 square from −64 to 64 on each axis in the top view. Set the height in a vertical view. Press **Escape** once to discard the preview, then draw it again and commit it with **Enter**. Switch to Selection and click the new brush to verify it exists.

## brushes#draw-a-block-or-arch

### Choose the segment count

![A full circular arch changes from four straight pieces to a smooth ring in the top and perspective views.](../media/sides.webp "The same 480-unit outline with 4, 6, 8, 12, 16, 24 and 32 sides. Wall width stays at 32 units.")

Start with a square footprint, **360°** of arc and zero added height. Compare the inner edge at the distance a player will see it. Use the lowest side count that gives you the outline you need. A higher count creates more separate pieces to select, texture and join.

For a half ring, set the arc to 180°. Change the start angle to turn the opening. If the ends face the wrong way, check the top view before committing the shape. A ring built in plan lies flat. Rotate the finished selection by 90° about a horizontal axis for an upright arch.

## transform#transforming

### Check the pivot before turning a brush

![A selected rectangular brush rotates on a square base while its 2D outline follows the turn.](../media/rotate.webp "The base stays fixed while the brush turns through a quarter circle. Follow the centre in the top view.")

Try **Ctrl+M** on a rectangular brush. Rotate 90° around Z using the selection centre. The width and depth should exchange places while the centre stays put. Undo and repeat around the world origin with a brush off-centre. The brush will travel around the origin. Use this second behaviour to arrange posts around a circular platform.

## transform#copying-and-pasting

### Check a repeated offset

![A seven-step flight is assembled one blue tread at a time.](../media/stairs.webp "A copy advances 32 units and rises 16. The selected outline identifies the newest tread.")

An offset is applied for every copy. With a 16-unit rise and six copies, the last piece starts 96 units above the original. For the complete dimensions and a way to make the flight reusable, follow [Build seven stair treads](../workshop/#build-seven-stair-treads).

## visibility#organise-visgroups

### Separate a finish from its support

![Seven blue treads are selected above a separate base, with Stair treads listed in the VisGroups panel.](../media/group.webp "Watch the selection outline. The base is deliberately outside the Stair treads VisGroup.")

Select a run of trim or stairs, then choose **New** in User VisGroups. Give it a name that tells another mapper what will disappear. Hide it, inspect the underlying support and show it again. If the support vanished too, use **Mark** to inspect the group’s members before adding more objects.

## entities#edit-properties

### Check a light before adjusting brightness

![Object Properties shows the light class, brightness field and other keyvalues for a point light.](../media/lamp.webp "Select the light itself. The class at the top tells you which set of properties you are editing.")

For the first room, enter **255 230 190 400** in the light’s brightness field. The first three components give the light a warm colour. The last controls its intensity. Keep the colour fixed and try 200, then 400. Compare the floor below the light with the far corners. If only a small patch of ceiling changes, check the entity’s height.

## instances#instances

![Repeated flights of blue stairs share a source file and the selected copy is outlined.](../media/copies.webp "Each flight is one func_instance in the parent. Open the source once to edit them all.")

### Choose where an edit belongs

| Desired result | Where to work | Quick check |
| --- | --- | --- |
| Move one flight | Parent map | Only its position changes. |
| Replace every tread material | Child VMF | Saving refreshes every linked flight. |
| Remove one tread in a single flight | Flatten that copy in the parent | Its siblings still follow the child. |

Try the [three-copy hall](../workshop/#reuse-the-stairs-in-a-hall) before committing to a large modular layout.

## instances#make-one-copy-independent

**Object Properties** also has **Flatten Instance**. Apply any pending property changes before using it. After flattening, click a brush and check the selection count. If the entire flight still selects, check whether you are picking a group or a remaining instance.

## cordons#cordon

### Test the centre module

![A red cordon encloses one stair module and outlines its limits in each grid view.](../media/cordon.webp "Compare the centre flight with the full hall below. Check all three axes of the cordon before compiling.")

![Three matching stair flights sit in a row with the cordon switched off.](../media/linked.webp "The same camera with the full hall visible.")

In the [workshop hall](../workshop/#reuse-the-stairs-in-a-hall), try a box from (−48, −48, −32) to (304, 240, 144). It clears the middle base by 16 units at both ends. Include the spawn and any entities your test needs. Disable the cordon and run a complete build before distributing the map.

## displacements#edit-terrain

### Diagnose a brush that seems to do nothing

![The centre of a displacement rises over several short strokes.](../media/sculpt.webp "A soft 200-unit radius reaches several rows of vertices on this power 4 patch.")

On a 512-unit face at power 4, vertices are 32 units apart. A tiny brush between vertices can miss them. Choose **Paint Geometry**, increase the radius and make a short stroke directly over a vertex. Check the silhouette from the side. If only the colour changed, return from Paint Alpha to Paint Geometry. [Recreate the patch](../workshop/#shape-a-terrain-patch).

## texturing#texturing

### Read the Face Edit Sheet

![The Material tab shows scale, shift, rotation, luxel scale and alignment controls.](../media/face.webp "Scale changes the size of the pattern. Shift moves it across the face. Luxel scale belongs to lighting.")

Use a material with a visible grid. Try doubling just the X scale on one face and compare the width of a square with its height. Restore the original scale, then change X shift. The grid should slide without stretching. When the scale looks right, line up one course across the join before adjusting the next wall.

## texturing#texture-browser

![The texture browser filters for brick and displays matching material thumbnails.](../media/texture.webp "Search for a material family, then compare the course spacing on the actual wall.")

Try **brick** first. Clear any folder restriction if a known material is missing. After applying a candidate, inspect a doorway and an outside corner. A texture that looks right in the browser may need a different scale or a small vertical shift to carry the courses through both.

## lighting#preview-behaviour

### Compare the same camera twice

![The same room switches between shaded textures and the light cast by one warm ceiling lamp.](../media/lit.webp "Watch the blue floor and the ceiling above the lamp as the lighting preview switches on.")

Hold the viewpoint still and press **Ctrl+F5**. Wait for the preview to settle before comparing corners. In this example the wall colour stays recognisable, the ceiling gains a bright patch and the floor darkens. If the room stays black, verify the light is below the ceiling and inside the walls. Check the [light properties](../entities/#edit-properties) before adding another lamp.

## lighting#preview-controls

![Mallet Options is open at Lighting preview with the controls for the rendered view.](../media/lighting.webp "Use a saved camera and adjust one preview setting at a time.")

Keep a view facing a dark corner and a second one facing a strong light. After changing a preview setting, check both. For the final comparison, compile with RAD enabled and visit the same locations in game.

## environment#skyboxes-and-saved-views

![The Skies browser lists sky names beside a preview of the selected sky.](../media/sky.webp "Check the horizon from the height of the player as well as from the editor’s aerial view.")

Choose a viewpoint at the end of a long street. Compare two skies from that position. Check the brightest side against the direction of your outdoor shadows. If the sky looks right but the shadows fall the wrong way, inspect the map’s light_environment.

## checks#inspect-a-map

![The Check for Problems dialog reports that no problems were found.](../media/problems.webp "Check again after each repair. A clean list is a separate check from the compiler’s leak test.")

After clearing the list, save and run **Ctrl+F9**. A map can contain valid brushes and still have a gap between them. If a pointfile appears, follow the [leak line](../leaks/) to where it leaves the playable space.

## compile#expert-presets

![The Compile window shows a Fast preset, its checked steps and the selected VBSP settings.](../media/compile.webp "Read down the left column. In this example the BSP is copied to the game and Run game is unchecked.")

For a first diagnostic build, verify the tab name at the top. Then check **VBSP**, **VVIS**, **VRAD** and **Copy to game** in order. Select each step to inspect its executable. If a game launches with yesterday’s map, compare the destination in Output with the game’s maps folder before changing lighting or geometry.

## files#autosave-and-crash-recovery

![Files settings show the default map format, recent maps and autosave limits.](../media/files.webp "The example keeps five copies per map, with a five-minute interval and a 500 MB space budget.")

Before a long session, check all three limits. Five copies do not guarantee five full intervals of history if the space budget fills first. When recovering a file, save the recovered map under another name and compare the most recent room with the original before overwriting anything.

## shortcuts#gestures-and-context-shortcuts

![The Keyboard section in Mallet Options lists actions and their current bindings.](../media/keyboard.webp "The wiki lists default bindings. The Keyboard page shows the bindings in your profile.")

If a shortcut behaves differently, release mouse look, leave any text field and try it over the intended viewport. Then look up the action in **Edit → Mallet Options → Keyboard**. A custom binding can explain why a teammate gets a different result.

## options#mallet-options

### Tune the workspace for a second monitor

![Interface options show window scale and panel settings.](../media/interface.webp "Check the window scale after moving the editor between monitors.")

Start with the interface scale. Make sure a long dialog still fits vertically. Dock the panels you need throughout the session, then open a temporary browser and check that its controls remain reachable.

### Make the selection visible

![Colours settings compare grid lines, background and selection colours.](../media/colors.webp "Test selection colours against both the grid and the materials you use most often.")

Select a brush that crosses a major grid line. Adjust the selection colour until you can distinguish it in both orthographic views. Clear the selection and check that the major line is still easy to follow.

## workspace#viewport-layouts

![Viewport options list controls for the editor views.](../media/viewports.webp "Compare a nearby doorway and a long sightline before settling on a camera setup.")

If a small interior feels distorted, check the field of view before widening the room. Save one view at player height and return to it after changing the setting. Use the 2D grid to confirm the actual width.

## tools#selection

![Editing settings show the defaults used for new objects and movement.](../media/editing.webp "Check the editing defaults when a new brush or entity behaves differently on another machine.")

For a quick selection check, click a single tread in a grouped stair. Compare the object count in Groups and Objects mode. If an operation will affect more objects than you intended, change the selection mode before dragging.

## tools#vertex

### Turn a box into a ramp

![A blue block changes to a ramp as the two upper corners on one end move down together.](../media/vertex.webp "Compare the lower right view before and after the edit. The lower edge stays horizontal.")

Start with a block 192 units long and 112 units tall. In Side (X/Z), box-select the upper left point so both corners at that end move together. Drag straight down five 16-unit grid steps. The low end should now be 32 units tall. Look down the ramp in 3D. A twisted top means you moved just one corner. Undo and select both.

## tools#clipping

### Compare the three keep modes

![A diagonal cut crosses the ramp, previews each retained side and leaves two pieces.](../media/clip.webp "The line stays put while Shift+X changes the result. The last frame shows both pieces after Enter.")

Use the ramp from the [vertex exercise](#vertex). In the top view, draw a diagonal across the footprint, with both endpoints outside the brush. Press **Shift+X** twice and watch which outlines remain. Cycle to both halves and press **Enter**. Switch to Selection and move one half a grid step. If the other stays put, the cut worked. Undo the move to put it back.

## tools#overlay

![A selected arrow overlay has a 144 by 90 unit rectangle on a grid wall.](../media/arrows.webp "The rectangle includes the transparent margin around the arrow. Use the visible arrowhead to judge alignment.")

Try placing a direction arrow on a light wall at eye level. Move the node to position the whole image. To follow the slope of a ramp, adjust the corners and inspect the result from the bottom of the ramp. If it disappears at a brush seam, check [face attachment](../overlays/#edit-and-attach).

## tools#decal

![An arrow overlay and a poster decal share the same wall.](../media/decal.webp "The poster has a single placement point. The arrow has an adjustable footprint.")

Place the poster near the arrow and inspect both from the intended player path. Move the poster away from a corner if it spills onto a second surface. For an exact sign width or a graphic spanning several wall panels, use an overlay instead.

## editor-text#editor-text

### Leave a review note

![Yellow editor text reading CHECK SIGN appears above an arrow and posters.](../media/text.webp "The letters are for the mapper. The graphics on the wall are separate map entities.")

Place an **editor_text** a few units in front of the surface. Set **Entity Message** to CHECK SIGN, **Text Size** to 16 and **Color** to 255 220 70. For a wall you face while looking along positive Y, try **0 90 0** for angles. If you see a thin line, turn the note a quarter turn. If the letters read backwards, turn it another 180°.

Keep notes actionable. A message such as “Check sign from stair landing” tells the next mapper where to stand. Remove resolved notes before release.

## entities#connect-a-button-to-a-door

![The example uses a large blue door brush and a smaller yellow button brush.](../media/door.webp "Two separate brush entities make it possible to give each a different class. The demonstration isolates them from the room.")

For an isolated test, draw a 96 × 24 × 128 door and a 32 × 12 × 32 button. Select and tie each separately with **Ctrl+T**. Name the button **hall_button**. A name on the source makes it easier to find in the door’s Inputs list.

## logic#connect-an-output

### Read the connection from the button

![The func_button Outputs tab shows OnPressed, hall_door and Open with a green check.](../media/outputs.webp "Read across from the event in orange to the action in blue. A blank delay here means immediate activation.")

In the [door exercise](../entities/#connect-a-button-to-a-door), use the button’s Outputs tab. Check that the input reads **Open**. **Toggle** would allow a second press to reverse the door. If the target field is red, verify that the door has a targetname and that the name is spelled exactly as entered.

## logic#trace-inputs

### Follow the same wire backwards

![The door’s Inputs tab lists hall_button, OnPressed and Open.](../media/inputs.webp "The same connection viewed from the door. Go to source takes you back to the button.")

If a door opens twice, start at the door. Look for an unexpected second button, relay or trigger in the list. Select the suspicious line and use **Go to source** to inspect its delay and fire count. Edit the existing output there. Adding another connection on the door can make the duplicate harder to diagnose.

## models#prop-classes

### Check a prop in a doorway

Place a prop close to a doorway you can already walk through. Check the collision preview against the opening and look at the prop from both sides. A detailed mesh can have a much simpler collision shape.

1. Choose a class supported by the model. For a fixed decorative object, check whether it supports a static prop.
2. Choose the skin and body groups, then revisit the collision view. Make sure a hidden visual part has not left an obstruction.
3. Compile a small test area with the doorway and a spawn. Walk through in both directions. If you snag, move the prop away and test again before widening the doorway.

## particles#particle-browser

### Check the first second of an effect

Choose a short effect you can recognise in the browser. Place it in front of a plain wall to see its direction and scale. Restart the preview from **View → Particles** while watching the emitter. If the effect appears once and vanishes, compare a second restart with the first before moving it. Some effects finish too quickly to inspect from a distant camera.

Verify the result in game after compiling. An effect available to the editor may still require the appropriate game content or manifest.

## sound#soundscapes

### Walk a transition twice

Pick two contrasting spaces, such as a street and an enclosed stairwell. Save one view just outside the doorway and one on the first landing. Enable sound preview and move slowly between the two positions.

- If the change happens too early, inspect the exterior and interior radii in plan.
- If the wrong sound continues upstairs, look for another soundscape through an opening above the stairs.
- If the correct soundscape activates but one component is missing, audition that component separately in the Sound Browser.

Repeat the route in reverse. Listen long enough at each end for a quiet loop or a random sound to become audible.

## export#build-a-model-with-propper

### Keep a reversible source assembly

Try the [stair workshop](../workshop/#build-seven-stair-treads) on a copy. Group the treads and base before opening Propper. Choose an origin you can reproduce, such as the lower corner of the first tread. Compare the preview against the original eight brushes.

After building, inspect the model at the same origin. Check the first step, the top landing and both sides of the collision shape. If you need a change, return to the original brush assembly in the Propper VisGroup. Avoid moving the model and its source independently before rebuilding.
