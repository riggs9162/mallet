## Set up the game

Install a Source game and start it once. [Download Mallet](../../#download) for Windows or Linux and open the editor. In **Tools → Game Folder**, select the directory containing *gameinfo.txt*. For Garry’s Mod this is the inner *garrysmod* folder. If the texture browser is empty, check [game content and mounts](../setup/) before drawing.

Start a new tab with **Ctrl+N**. For this exercise, use a 16-unit grid. **[** and **]** change its size. Check that the status bar shows snapping enabled. **Shift+W** toggles it. Pick an opaque wall or development material with **Browse** in the Texture panel.

## Build a sealed room

A brush is a solid piece of the world. Build six rectangular brushes around an empty space. The example below leaves 512 × 512 units of floor space and 192 units of clear height. Each range gives the two edges along an axis.

| Brush | X | Y | Z |
| --- | --- | --- | --- |
| Floor | 0 to 544 | 0 to 544 | 0 to 16 |
| Ceiling | 0 to 544 | 0 to 544 | 208 to 224 |
| West wall | 0 to 16 | 0 to 544 | 16 to 208 |
| East wall | 528 to 544 | 0 to 544 | 16 to 208 |
| South wall | 16 to 528 | 0 to 16 | 16 to 208 |
| North wall | 16 to 528 | 528 to 544 | 16 to 208 |

1. Press **Shift+B** and choose **Block**. Drag the floor footprint in the top view. Use the handles in a side view to set its height. Press **Enter**.
2. Draw the four walls the same way. You can also switch to **Shift+S** and Shift-drag a wall in 2D to clone it across the room.
3. Check both vertical views. Each wall should rest on the top of the floor. Keep the six pieces as ordinary world brushes so they seal the map.
4. Save as *first_room.vmf* in a writable map source folder. Leave the ceiling until you have placed the player and light.

## Place a player and a light

For a Half-Life 2 test map, press **Shift+E** and choose **info_player_start**. Click in two orthographic views to position its marker near (272, 272, 32). Press **Enter**. Keep the player box clear of the walls and floor. Other games can require different spawn entities.

Choose **light** and repeat near (272, 272, 160). Open **Object Properties** with **Alt+Enter** to adjust brightness. Finish the ceiling using the last missing brush in the table. Check for gaps at all four corners.

## Look inside

Point at the 3D view, press **Z** and fly inside with **W A S D**. **R** rises and **F** descends. Press **Z** again to release the mouse. **Ctrl+F5** shows the lighting preview. If the room is dark, check the light’s height in a side view before increasing its brightness.

Try [applying a different material](../tools/#texture) to one wall. Look at it from inside to make sure you changed the intended face.

## Check and run

1. Save, then press **Alt+P**. Review each reported problem and use **Go to Error** to inspect it.
2. Press **Ctrl+F9** to check for leaks. If the compiler finds a path out of the room, [follow the leak line](../leaks/) and close the gap.
3. Press **F9**. For this small test, choose Normal for BSP, VIS and RAD. Enable starting the game and confirm. If you see the expert window, choose **Normal** to return to Run Map.
4. In game, walk around the room, look for missing materials and check that the player starts on the floor. Keep this working version before trying a doorway or a second room.

If the compilers are missing, check **Edit → Mallet Options → Compile tools** and the [compile guide](../compile/). If the editor shows your latest change but the game does not, check the build log and the destination of the copied BSP.
