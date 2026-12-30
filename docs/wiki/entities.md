## Place a point entity

Use a point entity for a light, player start or prop. Choose a class supported by your game. Missing choices often mean the game’s [FGD files](../setup/) need attention.

{{Entity tool: move and click in 3D}}

{{Entity tool: click in 2D views, then Enter}}

{{End}}

## Edit properties

{{Alt+Enter or double-click}}

## Make a brush entity

{{Ctrl+T}}

{{Ctrl+Shift+W}}

Keep the outside shell of a room as world geometry. Use detail brushes for decorative features such as skirting or inset trim. Use [Check for Leaks](../leaks/) after changing structural brushes.

## Connect a button to a door

In a game with these classes, make two separate brush entities. Give a **func_door** the targetname **hall_door**. Open the **func_button** properties and add an output with these values.

| Field | Value |
| --- | --- |
| Output | OnPressed |
| Target | hall_door |
| Input | Open |
| Delay | 0 |

Apply the change and inspect the door’s Inputs tab. If the connection is missing, check the targetname and class in [Entity Report](../checks/). Use [Map Logic](../logic/) to follow the connection and test the button in game.
