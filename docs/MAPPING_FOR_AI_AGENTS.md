---
name: mallet-mapping-guide
description: Build, furnish, light, polish and check good-looking Source engine maps with the Mallet editor's MCP tools. Use for any work on a .vmf map, building, room, street, terrain or prop in Mallet.
---

# Mapping with Mallet: a guide for AI agents

This file teaches an AI agent to build good-looking, working Source engine maps in
[Mallet](https://github.com/riggs9162/mallet), a Hammer-style editor with a built-in MCP server. Most of it
was learned on large Garry's Mod maps, by making the mistakes listed here and having a mapper point them out.

**Humans:** do the setup in section 1, then give your agent this file as a skill, as project instructions
(`AGENTS.md`, `CLAUDE.md`) or as an attachment. Section 12 has prompts that work well.

**Agents:** read sections 2 to 5 before the first edit. Read the others when you reach that kind of work.
Where this file and a tool's own schema disagree, the schema is right. Where this file and the compile log or
the game disagree, the log and the game are right.

## Contents

1. Setup
2. Who does what
3. The working loop
4. Rules that always hold
5. Sizes
6. Architecture and texturing
7. Interiors
8. Outdoors, ground and plants
9. Decals, stains and posters
10. Light, fog and sound
11. Performance, limits and compiling
12. Prompts for the human
13. Mistakes already made
14. Style profile: City 17 and the Combine
15. Style profile: laboratories and offices, Black Mesa style

## 1. Setup

1. Download Mallet from its [releases page](https://github.com/riggs9162/mallet/releases) and start it. It finds
   Garry's Mod, Half-Life 2 and other Source games in your Steam libraries. Choose another under
   Tools > Game Folder.
2. The MCP server runs while Mallet runs, at `http://127.0.0.1:7414/mcp`. Mallet Options > Automation changes
   the port or turns it off.
3. Register it with your agent. For clients that read `.mcp.json`:

```json
{
  "mcpServers": {
    "mallet": { "type": "http", "url": "http://127.0.0.1:7414/mcp" }
  }
}
```

4. Recommended: also install the staged mapping skill from the
   [Mallet repository](https://github.com/riggs9162/mallet/tree/main/skills/mallet-mapping). Copy the folder
   `skills/mallet-mapping` into your agent's skills folder. It goes deeper on every stage, on hint brushes, on
   entity logic and on release. This file works without it.

The agent must run on the same computer as Mallet. It also needs to be able to see pictures: an agent that
cannot look at screenshots cannot judge a map.

Tools are named here without their prefix. Your client may show `screenshot` as `mcp__mallet__screenshot`.

## 2. Who does what

**The human designs the layout. The agent builds what stands in it.** This is the most important lesson in
this file. Street plans and whole-map layouts made by an agent were rejected again and again: they came out as grids,
or too open, and missed why a street bends or an alley exists. Detailed pieces made for a layout drawn by a human
were accepted.

Agents are good at:

- buildings on a given plot, and rooms inside a given shell
- kits: road tiles, walls, fences, doors, pipes, street furniture
- terrain shaping and blending, planting, ground around buildings
- polish passes: trims, stains, cables, posters, lights, sound zones
- checks: scale, leaks, floating props, entity logic, visibility, limits

If the human asks for a layout anyway, start with a labelled plan and a grey blockout. Get both approved before
any art.

The map belongs to the human:

- Work on the map open in their Mallet, in portions that one undo takes back.
- Their hand edits win. If a script generated a part, read their edits back into the script before you run it
  again, or stop regenerating that part.
- Never discard unsaved work, never overwrite a released version, never start a compile preset that launches the
  game without asking, and never publish.
- Ask once whether you may save and compile without asking each time.
- An approval covers what was shown. A yes to bare rooms is not a yes to furniture.

## 3. The working loop

### Order of work

Work at the earliest unfinished stage. A later stage cannot repair an earlier one.

| Stage | Done when |
| --- | --- |
| 1. Brief | One sentence for the place, three things it must be known for, reference pictures |
| 2. Layout plan | Areas, routes, landmarks and sizes approved |
| 3. Blockout in dev textures | True scale, sealed, walked by a player, layout locked |
| 4. Gameplay | Spawns, doors, triggers and logic work while everything is still grey |
| 5. Architecture | Real materials, wall thickness, frames, trims, structure, terrain |
| 6. Light | Sky, sun, fog, then lamps; judged on a full compile |
| 7. Detail | Props, stains, plants, cables, sound, motion |
| 8. Optimisation and release | Measured in the game at the worst view; clipped, packed, tested |

Inside one building the same order holds: plan, bare shell, **review the geometry**, then wall and floor finish, main
lights, and furniture last. Placing props in rooms whose stairs or textures are still wrong means doing the work twice.

### Every session

1. `get_status`: which map is open, the grid, the game folder, `own_view`. Check the map name again before every
   save, because the human or another agent may have changed tabs.
2. `list_entities` with `summary: true` and `list_materials` with `used_only: true`: what the map is made of.
3. `screenshot`, then `set_camera` to eye height and look again.
4. `get_user_view` when the human says "this" or "here": it returns their selection and camera.

### Every change

1. **Measure.** `trace_line` for floors, walls and heights. `describe_model` and `describe_material` before you
   use an asset for the first time.
2. **Build in one `batch`** with `on_error: "undo"`. It becomes one undo step and is never half made.
3. **Check by numbers.** `check_for_problems`, and tests of your own: does anything float, overlap, block a door?
4. **Look.** Put the camera 64 units above the floor where a player stands, in every doorway, in every corner,
   and from the street. High editor angles flatter a map and hide faults.
5. **Fix, then look again.** List what is wrong before you say what is right.
6. **Save**, and report what you checked and what only the game can show.

Lessons about checking:

- When the human reports a fault, first make a check find it, then fix it, then run that check everywhere. The
  same fault is usually in five other places.
- **A check that reports nothing proves nothing.** Try it once on a version that has the fault.
- Some things only a picture shows: a sofa facing a wall, a sign turned backwards, a row of identical objects.
- Show pictures during long visual work, not only at the end. An early correction is cheap.

### Tool notes

- In your own view the viewports are slot 0 camera, 1 top, 2 front and 3 side. `set_viewport_type` with slot 0
  and `lighting` previews light, `shaded` shows shapes, `textured` shows materials.
- A picture of a large map can come with a note that it is unfinished. Wait, then take it again. If the
  note never goes away in the lighting preview, turning off "Connected programs work in their own view" has helped.
  The agent then moves the human's camera, so ask first.
- After `open_map`, wait until `models.loading` in `get_status` is 0 before you measure props.
- `trace_line` hits brushes, also those inside instances, and passes through props and point entities. To stand something on a table, take the height of the
  table's surface from its model, not from a trace.
- A prop missing from one screenshot is not proof of a broken model. Check with `describe_model` first.
- `insert_map` pastes a generated `.vmf` as one undo step. For large or repeated work, write a script that makes
  a fragment, insert it, and keep the script.
- `set_entity_outputs` replaces the whole list of outputs. `add_entity_outputs` adds to it.
- Agents that share one Mallet share one view. Start each batch with `switch_tab`, and let only one agent write
  to a map at a time.
- Compiles, Blender and map checks are heavy. Run them one after another.

## 4. Rules that always hold

**Brushes**

- Stay on the grid, in powers of two. World brushes turn by 90 or 45 degrees only.
- Never carve with brushes and never keep a hollowed box. Build walls as separate brushes that touch without
  overlapping, and build around openings. The exception is `carve_with_props`, which cuts a clean hole for a door
  or window model.
- Start structural brushes as `tools/toolsnodraw` and give a material only to the faces that show:

```json
{"tool": "create_block", "arguments": {
  "min": [0, 0, -16], "max": [512, 512, 0],
  "material": "tools/toolsnodraw",
  "side_materials": {"top": "dev/dev_measuregeneric01b"}}}
```

- Nodraw only what is provably hidden. Then look from the player's places for nodraw that shows: beam ends,
  undersides of eaves, tops of parapets, the back of anything standing in an opening.
- World brushes seal and block sight. Tie everything small, angled or decorative to `func_detail`. Displacements,
  props, `func_detail` and brush entities never seal.
- Never put a skybox shell around the whole map to stop a leak. Run `check_for_leaks`, read
  `compile_status` with the id it returns until it ends, then `load_pointfile`, and close the gap.

**Props**

- Read the model with `describe_model`: `use_as` gives the prop classes it survives as. A physics model placed as
  `prop_static` is deleted by the compiler or the game.
- **The front differs from model to model.** Look at it from two sides before you decide on a yaw. Desks, shelves,
  monitors and windows were all placed backwards because the front was guessed.
- **Take heights from the mesh, not from the box.** Old Half-Life 2 furniture has boxes up to 2 units larger than
  what is drawn, so it floats when placed by its bounds.
- On uneven ground trace several points under the prop, not only its origin.
- Every prop has a reason: who put it there, and what for? If there is no answer, leave it out.

**Entities**

- Use the ordinary class for a job, such as `info_target` for a position. Clever substitutes confuse the mapper.
- Name things `area_thing_role`, for example `lobby_door_main`. Run `list_connections` with `problems_only: true`
  after wiring.

**Instances**

- Mallet finds instance files exactly as VBSP does: beside the map, below its `maps` folder, then in the game's
  instance path. If it shows in Mallet, it compiles.
- VBSP moves only those instance entities whose class is in the FGD that the game's `gameinfo.txt` names. Others
  stay near the origin and can leak the map. Test an instance far from the origin.

## 5. Sizes

16 units are one foot in architecture. In Garry's Mod, Half-Life 2 and Counter-Strike:
Source the player is 32 x 32 x 72, with eyes at 64 and a step height of 18. Team Fortress 2 players are larger, 49 x 49 x 83.
When a real measurement and the player disagree, the player wins.

| Element | Units |
| --- | --- |
| Stock Half-Life 2 door | 48 x 108. Other sets differ (Half-Life: Alyx leaves are 40 x 92), so measure the model |
| Wall beside a door | At least the width of the frame, so the casing fits before the corner |
| Corridor | 64 least, 96 to 128 comfortable |
| Main route, street lane | 192 to 256 |
| Ceiling | 112 to 128 in rooms, 144 to 192 in halls |
| Floor to floor | 128 to 160 |
| Stair step | rise 8, run 12 |
| Stair width | 64 least, 96 or more comfortable |
| Landing | 48 least, 64 where a door opens onto it |
| Window sill | 32 to 40 above the floor |
| Table, counter | 30 to 32, 36 to 40 |
| Inner wall | 8 to 16 thick |
| Outer wall | 16 to 32 thick |
| **Depth of a doorway or window** | **16** |

**Openings are 16 deep, even in a thick wall.** Step a 32 or 64 wall back to a 16 panel around the opening, or it
looks like a bunker.

Rooms need space to move. The free circle is the widest circle, by diameter, that still fits on the open floor
**after** furnishing. Room sizes are starting points that leave space for furniture along the walls:

| Room | Start with | Free circle, at least |
| --- | --- | --- |
| Living room, shop | 200 x 180 | 140 |
| Bedroom | 150 x 130 | 100 |
| Kitchen | 120 x 110, or part of the living room | 80 |
| Bathroom | 96 x 96 | 64 |
| Office or lobby where people meet | 220 x 180 | 150 |

Keep 56 free between any two doors of a room, 40 between pieces of furniture, 46 behind a desk or bar, and about
two thirds of the floor open in main rooms. If a room fails, **make the room larger before you remove furniture**.
A reception of 184 x 80 and an office of 152 x 260 were both rejected as cramped.

## 6. Architecture and texturing

Judge every view in this order and fix the first that fails: shape, structure, light, palette, detail, life.
When a place looks unfinished the instinct is to add props. The cause is usually one of the first four.

**Architecture**

- Work from big to small: building volumes, then structure and trims, then small detail. A screenshot at quarter
  size should still read.
- Show what holds things up: beams under ceilings, brackets under balconies, lintels over openings.
- Trim every joint: skirting, cornice, door and window frames. A material changes only at a corner, a trim or a
  pipe, never in the middle of a flat wall.
- Break the box: a recess, a step in the facade, a chamfered corner, a change of level. Vary height, roof and
  colour from the neighbours, and give the skyline chimneys, aerials and dormers.
- Do not cover a loose end with paint or a stain. Build the post, frame or bracket that would hold it.
- Stairs need real platforms at the top and bottom. Nothing stands on a stair, or at its head or foot. Check
  the headroom along the whole flight.
- Start a real place from photographs or from the original map. Read its materials, prop list and heights
  instead of working from memory.

**Fit the building to its street.** Before drawing windows, list everything around the plot, including props inside
road and street instances: gates, bus stops, lamp posts, trees, neighbours. Move the building's openings, not the
street. Rooms with a blocked view get a blind wall.

**Windows**

- Use a finished window model: see-through, visible from both sides, with its own frame, lining and sill. In the map you
  only cut a plain hole for it, and add an areaportal where one is useful. Search with `list_models` and
  `preview_models`; if the game has nothing that fits, build one from brushes and convert it with `propper`.
- See-through glass only where there is a room behind it. Other windows get painted or dark panes.
- Set the frame back into the wall. A window stuck on the surface looks wrong at once.

**Brush or model?** Walls, floors and ceilings stay brushes: they seal and take lightmaps. Moulding, railings, roof
detail, pipes, cables and stairs that players see from close up look better as models. Use brushes to fix the place
and size, then either convert them with `propper` or model them in Blender. Propper keeps hard edges, so anything
that should be round needs Blender, exported as SMD and compiled with the game's StudioMDL, with materials as VMT and
VTF files. That is a skill of its own: without it, use stock models and Propper. In both cases:

- faces turned inside out are invisible in the game, although Blender may show them
- compile the map with `-StaticPropLighting -StaticPropPolys`, or props look flat and shadows come out as blocks
- a game that is already running may keep the old version of a model; restart it before judging

**Textures**

- Keep one texel density. A scale of 0.25 suits 512 pixel textures; 1024 and 2048 sheets need a smaller scale.
  Read the size with `describe_material`.
- **Hotspot sheets** hold many panels in one picture. Never tile them. Use `set_faces` with `justify: "fit"`, which
  picks the best rectangle if the material names a `.rect` file. Never fit an ordinary tiling texture.
- Treads, risers and narrow trims get their own material and alignment, not a slice of a wall texture.
- Painted bands and panels must start at the floor of each storey. Set the vertical shift per floor.
- Masonry shares one course height across walls, piers and arches.
- Use about two wall materials, one or two floors, one ceiling, two or three trims and one accent per area.
- Check what a floor sounds like. A material that shows wood can have the surface property of plastic.

## 7. Interiors

The first question is who uses the room. Most homes are ordinary: living room, kitchen, bedroom, bathroom. Flats
with a theme each, such as a surgery, a studio or a dealer, were rejected. What makes them different is wear and
damage with a cause.

**Order:** measure the empty plan, build bare rooms with doors, stairs, finish and main lights, show them, furnish **one** room or flat as
the pattern, show that, then do the rest the same way.

**Do not type in hundreds of coordinates.** An interior made that way came back with floating beds, blocked rooms
and senseless rotations. Write small placing functions that:

- stand a piece with its back against a wall
- keep door swings and the ways between doors free
- turn each seat to its table
- put things down on the real surface below them
- report when a piece finds no place, instead of leaving it out in silence

What a person would do:

- A bed has its head at an inner wall, never at a window, and free floor along one long side.
- A sofa has its back to a wall and looks at something: a table, a television, a stove.
- A table stands beside the way, not in it. Chairs stand at it and face it.
- Cooker, sink and fridge form one line, with 40 free in front. A bathroom always has a toilet and a basin.
- Nothing tall stands in front of a window. Nothing hangs over a door.
- Things on shelves lie in piles and groups with uneven gaps, never at equal steps. Some boards are nearly empty.
- Runners and rugs have both end pieces. Plants stand in pots and have no collision.
- Skirting boards end where the door frame covers them.
- Rubble, boxes and fallen chairs lie in corners, not between two doors.

Never build furniture from brush blocks. If a room is not to be furnished yet, leave it empty. Leave clear floor
for things that players or the gamemode place, such as shop shelves, terminals and dispensers.

**Damage has a cause**, mostly water from above: put the hole over the stain in the room below. One heavy damage per
room is enough.

## 8. Outdoors, ground and plants

- Ground is displacements over a nodraw world brush that seals. Power 3 in general, power 2 for nearly flat
  ground. Use one power on both sides of a seam, and `edit_displacements` with `action: "sew"` at the end.
- Do not bend displacements into curved shapes: the texture smears.
- Blend by logic: `edit_displacements` with `action: "blend"` puts rock on slopes and dirt or snow by height. Then
  paint dirt where people walk, and grass and moss where they do not.
- Where new ground meets old pavement, both the height and the visible texture must match along the edge. A hard
  line between two surfaces was the most common complaint about streets.

**Plants**

- One overgrown heart in the least used corner: a large bush, two medium ones, ferns and tall grass. Thin out from
  there. An even spread looks like wallpaper.
- Cluster, then leave a gap. Never one plant every 40 units.
- Keep a clear walking line, and about 30 units clear beside doors, boxes, pipes and low windows. Ivy never crosses
  a door frame.
- A front door gets little: a bush, a few grasses, some leaves.

**Cables and pipes** start and end at something: a box, bracket, mast or hole. Engine ropes always sag, so test the
curve against walls and lamps, not the straight line. Pipes need elbows and connectors.

**The edge of the map** should look like part of a larger place. Use a 3D skybox at 1/16 scale, closed streets,
lit windows opposite. Look at tunnel mouths and road ends with the props hidden, because props hide bare faces.

**Height is gameplay.** If one side should hold the high ground, keep the ways up few and hard. A person can test
this by trying to climb out from every place.

## 9. Decals, stains and posters

- Check the real size first. A decal is its texture size times the material's `$decalscale`, which is not always
  0.25. `describe_material` reports it as `decal_scale`; if the field is missing, the scale is 1.
- **Seat every stain on an edge.** Many stain textures have one hard edge. A drip hangs from a sill, ledge or
  pipe. A stain that rises stands on the floor. Run the hard edge a few units behind the piece above it.
- On open floor use only stains that are soft on every side. A wall stain laid on a floor shows a straight cut.
- Use `create_overlay` with varied sizes, often two to three times the natural size for large wear. One size
  everywhere looks stamped.
- Hang posters at their natural size. On a narrow wall take a single sheet, not a shrunken strip.
- Decals do not land on models.
- Put wear where use or water would put it: under windows and pipes, in corners, at doors, in front of stoves.

## 10. Light, fog and sound

**Rules for any map**

- Fix sky, sun, ambient and fog first, with no lamps. Take the sun's direction from the sky texture. In
  `light_environment` a negative `pitch` points down.
- Fog has the colour of the sky at the horizon. The 3D skybox has fog of its own and needs the same colour.
- Every light has a visible source, and a lamp model that looks switched on has a light.
- Leave darkness between pools of light. Even light everywhere is the look of an unlit map.
- Pair warm with cool. Never use pure white.
- Light a room from a fixture near its centre, not one pushed against a wall, then add accents. Keep a list of
  every room and its light, so that none is forgotten.
- Keep omni lights 8 to 16 units off surfaces. Use `light_spot` below ceiling lamps. Set
  `_fifty_percent_distance` and `_zero_percent_distance` for a reach you can predict.
- Lightmap scale: fine (4 to 8) on floors and walls near players, 16 in general, 32 to 64 far away or high up.
- At most one hard flicker in a building. Others get a pattern that dips rarely.
- Place an `env_cubemap` at eye height in each distinct space, and build cubemaps after the final compile.
- Judge light on a full compile. `-fast` and LDR-only compiles have made correct maps look broken.

**A good gloomy interior:** few hard cold pools (cones of about 45 to 55 degrees), dark between them, and one warm
beam from a doorway or a lamp. Dim lamps that fill a room evenly do not feel gloomy. A useful level is about
90 of 255 as the average brightness of an eye-height picture of the compiled room: moody, but a player still sees
where to go.

**A good overcast city:** a soft, weak sun, cool ambient light, little colour, deep shadows that are never
pure black, haze from close by, and warm lamps as the only accents. Tone down strong cubemap reflections.

**Sound**

- Every space and every spawn has a soundscape. Test places with `soundscape_at`.
- On a small map, `ambient_generic` on visible sources is fine. A large map runs out of sound channels, so put
  the sources into soundscapes as positions and switch zones with `trigger_soundscape`.
- Do not mix `env_soundscape` with a radius and `trigger_soundscape` in one place: the first can override the second.

## 11. Performance, limits and compiling

**Plan it from the start**

- The engine draws everything in every leaf that your leaf can see, and only **world brushes** block that. Keep a
  nodraw world core in each building made of detail and props.
- **Give every enterable building areaportals from the first version.** Without them its furniture is
  drawn from the street. Every opening needs one: a single forgotten window undoes the whole building. The edges of a
  portal must sink into solid world brushes.
- Outdoors, a horizontal hint at the roofline stops streets seeing each other over the roofs. Bring the sky brushes
  down to the roofs.
- Give small props fade distances as you place them, with a **short** band between `fademindist` and
  `fademaxdist`. A prop inside the band is drawn as see-through.
- On one large city map the number of static props set the frame rate, see-through props were the dearest,
  and triangles and the 3D skybox cost nothing measurable. Three guesses made before measuring were wrong. Measure
  in the game before you optimise. If you cannot reach the game, give the human the positions to stand at and the
  console commands to run (`mat_wireframe 1`, `mat_leafvis 3`, `+showbudget`), and say what is unverified.

**Limits in Garry's Mod.** Many older guides give lower numbers. Other Source games have the lower stock limits.

| Limit | Value | Note |
| --- | --- | --- |
| Vertices | 65,536 | A real limit; watch this one first |
| Joint indices (`primindices`) | 65,536 | Above it VBSP warns and leaves small cracks |
| Brushes | 65,535 | Rarely a problem |
| Overlays | 8,192 | Raised in 2024 |
| Texture data | 8,192 | Raised in 2024; each cubemap near a building adds some |
| Networked entities | 8,192 | Shared with everything players spawn |
| Areaportals | 191 | Observed: the game quit while loading a map with 192 |

Turning brush trim, stairs and counters into models saved about a quarter of all vertices on a large map without a
visible change. Leaving half-unit gaps between walls to save indices does not work: the slits show.

**Compiling**

- `check_for_problems`, then `check_for_leaks`, then `compile_map`. Read `compile_status` to the end. An exit code
  of 0 is not enough: VBSP can delete a prop and only print a line about it.
- Never judge visibility or light from a `-fast` compile, and never release one.
- If the human switches presets, test with the options of each one. An areaportal can work with one set of VBSP
  options and fail with another.
- After a compile, do not change level straight to the same map in a running Garry's Mod. Its packed materials can
  turn into garbage. Load another map first.
- `-final -StaticPropLighting -StaticPropPolys -TextureShadows -both` is a sound VRAD line for a release.
- Players do not own your mounted games. Pack the content or ship it as add-ons, credit it, and leave the decision
  about other games' files to the human.

## 12. Prompts for the human

Say where, what, how it should feel, and what must not change. Pictures help more than adjectives.

> I selected a plot. Look at what stands around it, then propose a three-storey corner house with a shop on the ground
> floor. Show me the room plan with sizes before you build anything.

> Furnish only this flat as a pattern. An ordinary, run-down home. Check for floating things and blocked doors, then
> show me a picture from every door.

> Review this street from eye height. List the ten worst faults in order. Do not change anything yet.

> Polish the ground around the selected building. Do not move walls or buildings. The corner behind the bins should be
> overgrown, the front door nearly clean.

> This lamp hangs in the air. Find every other place with the same fault, then fix them all.

Give short, blunt corrections and say why. Ask the agent to write them down: rules like "openings are 16 deep"
came from one remark each.

## 13. Mistakes already made

Go through this list before you call anything finished.

| Fault | What to do instead |
| --- | --- |
| Beds, tables and cups float | Heights from the mesh; put things down on the real surface |
| Shelves, desks, monitors or windows face backwards | Look at the model from two sides first |
| A board or picture hangs over a door or into the next wall | Measure the free wall between frame and corner |
| Furniture blocks a door swing or the foot of a stair | Test door swings and walk every route with a 32 x 32 x 72 box |
| Things on the walls stay behind after a wall moves | Run all checks again after every change of plan |
| Windows behind a gate, a bus stop or a tree | Survey the street before drawing the facade |
| A column or inner wall stands in front of a window | List window positions before placing partitions |
| Only one leaf of a double door opens, or they open opposite ways | Name them as a pair and fix one side for both |
| Props vanish in the game | Wrong prop class for the model; `check_for_problems` |
| Nodraw shows on beam ends, undersides or behind glass | Look from the player's places; give it a finish |
| Slits of light along walls | Let walls touch |
| Two surfaces flicker | Two faces lie in one plane; move one by a unit |
| Cloth or a plate is invisible from behind | One-sided faces; use a two-sided material or give it a back |
| Cable ends in the air or runs through a wall | A box or bracket at each end; test the sagging curve |
| Stain with a straight cut | Seat its hard edge under a ledge or on the floor |
| Rows of equal things at equal steps | Groups, uneven gaps, varied rotation |
| The same kit piece everywhere | It reads as empty; use several different kinds |
| Lamp without light, or light without lamp | Go through your list of rooms |
| A room too bright, the next one black | Measure brightness on a compiled test |
| A bath on the roof, a ladder that leads nowhere | Ask who put it there and what for |
| The important machine stands in a side room | One open room, the main thing opposite the door |
| Your edit landed in the wrong map | `get_status` before saving; `switch_tab` first in every batch |

## 14. Style profile: City 17 and the Combine

This section is one mapper's taste for Half-Life 2 and Half-Life: Alyx city maps. Skip it for other themes.

**The old city**

- Eastern European town houses, Sofia above all: plaster facades, stone ground floors, mouldings, tiled or metal
  roofs, courtyards. Worn, but once built with care.
- Hall floors of stone or tile, rooms with parquet or lino. Wallpaper, plaster or panels on walls. Counter panelling
  belongs on counters, not on room walls.
- Plenty of cables, pipes, stains and weeds, each with a start and a cause.

**Combine architecture**

- **It grips the old building and never replaces it.** What the building once was must stay readable. Decide first what
  each piece clamps, pierces, blocks or overhangs.
- Few large masses, tall rather than wide, leaning and asymmetrical. Never mirrored. Repeat a module, then break
  the rhythm.
- Plates over a dark inner body, with ribs in the gaps. No gap may let you see through the whole thing.
- One blackish-blue metal, with little light in cold white or blue. Other colours only as small accents. Avoid
  mirror-like materials on narrow parts: they shine white.
- Combine frames get Combine doors, not wooden ones: a door model of the set, or metal plates on a `func_door`. Use several kinds of piece, no two alike.
- Machines only where they do something. No tanks or consoles as decoration.
- The occupier holds the high ground and the open space. Citizens get alleys, tunnels and back doors.

**Moving doors**

- A `func_door` with an invisible brush and a parented model reverses halfway without a jump. An animated
  `prop_dynamic` starts again from its first frame.
- Move all leaves from one controller. Leaves that tell each other to close can loop for ever.
- A sliding `func_door` in an instance turned by 90 or 270 degrees can travel too short, because the engine reads the
  size of the unturned brush. Test turned copies.
- Moving parts need closed backs.

## 15. Style profile: laboratories and offices, Black Mesa style

- Welcoming and lived in, not a dungeon: concrete columns and only a few, tile or lino floors, thin flights of stairs in
  their own room, furnished offices with glass fronts.
- Avoid green painted steel, metal floors, solid block stairs and long corridors of identical empty rooms.
