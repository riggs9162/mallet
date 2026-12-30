## Inspect a map

Save a copy before applying fixes across many objects. Check one warning at a time, locate it in the viewports and decide whether the proposed change fits the map.

{{Alt+P}}

## Find entities

{{Ctrl+Shift+F}}

For a broken door, search for its targetname. Follow the links to the button, then compare its output with the door’s inputs. Check [Map Logic](../logic/) for unresolved targets.

## Locate a brush or coordinate

{{Ctrl+Shift+G}}

If a compiler message names an entity outside the map, use [the leak tools](../leaks/) to check the path to the void. A red leak line can begin at a valid entity far from the hole.

## Isolate a rendering problem

Switch the affected viewport between wireframe, textured and lighting preview. If geometry exists in wireframe, check hidden faces, material choices and draw distance. Use [Debug mode](../debug/) for bounds, normals, texture axes and frame timings. For a reproducible report, include the editor version, game, exact steps and a small example you can share.
