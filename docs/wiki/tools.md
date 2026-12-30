## Selection

**Shift+S** selects objects. Click a centre cross or edge in 2D, or the visible surface in 3D. Ctrl-click toggles membership. Shift-click adds. Drag a box from empty space to capture object centres. Hold the left mouse button on a stack in 3D to cycle through it.

Try selecting one wall of a group. **Ctrl+W** cycles Groups, Objects and Solids. Switch back to Groups before moving the whole assembly. In 2D, click inside the selection to cycle scale, rotate and skew handles. In 3D, **X** shows the gizmo and **Q** changes its mode.

For trim, hold Shift and drag a selected brush face in 3D to extend it. Shift-dragging the entire selection in 2D creates a copy. [See transforms and pivots](../transform/).

## Magnify

**Shift+G** changes zoom around a point in a 2D view. Left-click to inspect a corner and right-click to pull back. The wheel also zooms. Hold Ctrl while scrolling to match all 2D views.

After inspecting a small join, press **Ctrl+E** to frame the selection. With nothing selected this frames the map. [Arrange the viewports](../workspace/).

## Camera

**Shift+C** edits saved cameras. Drag in a 2D view from the eye to the target. Shift-drag from empty space to add another shot. Drag an endpoint to change the view, or hold Ctrl to move both ends together. Page Up and Page Down switch cameras. Delete removes the current one.

Save a view of the entrance before changing the lighting. Return to it for a repeatable comparison. For free flight, use **Z** over the 3D view. Saved cameras are distinct from [live guest cameras](../multiplayer/#verify).

## Block

**Shift+B** draws brushes. Pick a block, wedge, cylinder, spike, sphere or arch. Drag in a 2D view, check depth from another axis, then press **Enter**. In 3D, start on a face to draw flush with it. White handles resize the pending brush. Escape discards it.

To build a curved opening, select Arch and set the bounding box first. Press Enter to preview wall width, sides, arc, start angle and added height. Check both ends of the arch against the neighbouring walls. [More brush operations](../brushes/).

## Entity

**Shift+E** places a point entity. Type a class in the Entity field, choose a suggestion and click a surface in 3D. The ghost shows where the new object will rest. For a precise floating position, set the marker in two 2D views and press Enter.

Use **Alt+Enter** to edit the entity. For a brush entity, select an existing brush and use **Ctrl+T** instead. [Set up properties and outputs](../entities/).

## Texture

**Shift+A** opens Texture Application and the Face Edit Sheet. With Lift+Select active, click the source face and right-click a destination. Ctrl-click to build a face selection. Alt-click always picks up a texture. **Shift+T** applies the current texture to selected brushes or selected faces.

If you only meant to texture one side, clear any brush selection before opening the sheet. Selecting brushes first selects all their faces. [Align materials](../texturing/) or [sculpt a displacement](../displacements/).

## Clipping

**Shift+X** cuts the selected brushes. Draw a line across a 2D view or drag directly on a visible brush face in 3D. Press Shift+X again to cycle the side to keep, including both halves. **O** shows piece sizes. Enter cuts. Escape drops the pending line.

For a sloped cut, use **C** for three points and place them in 3D. Check another view before committing. A cut drawn on a sloped face runs perpendicular to that face. [Compare carving and merging](../brushes/).

## Vertex

**Shift+V** edits the selected brush. Drag white corners or yellow edge midpoints. Box-select several points to move them together. In 3D, start the drag with Shift to change height. Arrow keys over a 2D view nudge by one grid step.

To make a ramp, select both upper corners at one end of a block in a side view and lower them together. Keep some thickness at the low end. **Ctrl+F** splits a face between two selected corners. A displacement base must remain a flat quadrilateral. [Check brush problems](../checks/).

## Overlay

**Shift+O** projects an adjustable image across faces. Choose a material, then click to place it at its original proportions or drag to size it. Hold Shift while drawing to keep its proportions.

For a stripe across two panels, select the overlay node and Ctrl-click the neighbouring face to include it. Drag the corner handles to fit, or start with Shift to move just one corner. [See face attachment and texture lock](../overlays/).

## Decal

**Shift+D** places a material at a point on a surface. Choose a decal material and check the faded preview before clicking. Select the node or Shift-click the picture to pick it again.

Use a decal for a small stain or impact mark. Choose Overlay when you need explicit corners or control over which faces receive the image. [Compare the two tools](../overlays/).

## Cordon

**Shift+K** edits a compile region. Draw a box in 2D around the room you want to test, then check its depth in another view. Drag inside the box to move it. **Ctrl+Shift+K** toggles cordons for the map.

Include the spawn and relevant lights before running the test. Turn cordons off before the final build and check the full map for leaks. [Manage named cordons](../cordons/).
