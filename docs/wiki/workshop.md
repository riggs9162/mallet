## Build seven stair treads

Start a blank VMF and choose a **16-unit grid**. Use **Shift+B** to draw a tread 256 units wide along X, 32 deep along Y and 16 high along Z. Give it a contrasting material so you can see the outline against the floor. Set its lower corner at (0, 0, 0).

1. Switch to **Shift+S** and select just the tread. Check the dimensions in the vertical views. A step that looks right from above can still be a full wall in profile.
2. Press **Ctrl+C**, then **Ctrl+Shift+V** for Paste Special. Start at the original position and request **6 copies**. Set X to 0, Y to 32 and Z to 16. Leave every rotation at zero.
3. Check the result in Front (Y/Z). Each new tread should touch the previous tread along one edge. The seventh tread ends at Y = 224 and its upper face sits at Z = 112.
4. Draw a base from (−32, −32, −16) to (288, 224, 0). Give it a second material. Select the seven treads and create a VisGroup called **Stair treads**. Toggle it to check that the base stays visible.

![Seven blue treads rise across a grey base with their profile visible in the lower left.](../media/stairs.webp "Follow the red selection from one step to the next. The top view shows the run and the front view shows the rise.")

**Check the count.** The original stays in the map. Seven copies would give you eight steps. If the run goes sideways, undo the paste and swap the X and Y offsets. If every tread intersects its neighbour, check the Y offset against the depth of the original.

This exercise produces open steps. For a solid staircase, extend the underside of each tread down to the base. Keep the top edges where they are. Add a separate sealed world shell around the playable space before testing in game.

## Reuse the stairs in a hall

Save the eight brushes together as **stair_module.vmf**. Keep the lower corner of the first tread at the origin. A predictable origin makes it easy to place copies against a wall or landing.

1. Save a second map called **module_hall.vmf** in the same folder. Clear the selection and open **Tools → Instance Browser**. Select the stair map and choose **Use**.
2. Place the first instance at (0, 0, 0). Use the two vertical views to check the base. It runs from Z = −16 to Z = 0.
3. Make one copy 352 units to the left along X and another 352 units to the right of the original. Each base is 320 units across, leaving 32 units of clearance.
4. Select the middle set and choose **Instances → Edit Instance**. Change one tread’s material and save the child tab. Return to the hall and check all three sets.

![Stair modules appear side by side, with the newest instance highlighted.](../media/copies.webp "Each placement adds one link. Selecting a tread in the hall selects its entire module.")

**Make one set different.** Select the right copy and choose **Instances → Collapse Selected Instances**. Change one tread in the child file again. Only the two remaining linked sets should update. See [instance troubleshooting](../instances/#refresh-saved-maps) if the preview stays unchanged.

## Shape a terrain patch

Start with a separate 512 × 512 brush, 16 units thick. Position its top at Z = 0. Put a contrasting grid material on the top face. Save a copy before experimenting with terrain.

1. Open **Shift+A** and select only the top face. In **Displacement**, create a power 4 displacement. This gives you 16 intervals along each edge, or 32 units between vertices.
2. Open **Paint Geometry**, choose **Z** and a soft edge. Set a radius of 200 and a distance of 16. Click near the centre, release and examine the silhouette from a low angle.
3. Build up the mound with short strokes. Use the right mouse button to lower an overshoot. Switch to **Smooth** for a sharp crest.
4. Inspect the perimeter in profile. The edge should stay level. Undo the last stroke if it lifted the border, then paint closer to the centre with a smaller radius.

![A flat square displacement gradually rises into a smooth mound with a level border.](../media/sculpt.webp "Watch the silhouette. The brush reaches the centre of the patch while leaving the outer corners alone.")

**Check the seal.** Keep ordinary world brushes under terrain that borders the void. Run a [leak check](../leaks/) after changing the shell. For a larger hillside, [sew neighbouring patches](../displacements/#shared-edges) before detailing the join.

## Take the exercises into a map

- **Indoor route** — build the [six-brush room](../first-map/#build-a-sealed-room), then add a stair and a landing inside it. Check the headroom above the last tread from the player’s height.
- **Exterior route** — use the [arch comparison](../brushes/#draw-a-block-or-arch) to build a low circular retaining wall. Shape a terrain patch inside it and inspect the join at ground level.
- **Shared review** — keep the original map on disk and publish a copy under a new [multiplayer tab](../multiplayer/#join). Ask another editor to inspect the stair profile while you check the lighting. Save both VMFs before sharing. From the shared parent, select the stairs and choose **Instances > Edit Instance**. Move a step and ask the other editor to check both placements. [Shared instance edits](../multiplayer/#instances) sync automatically.
