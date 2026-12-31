# Modeling with Forgeron MCP

How to build an asset that matches its reference and works in a game. This guide is for the
agents that drive Forgeron MCP, and for the people who review their work. It applies to any kind
of asset: props, furniture, buildings, vehicles, characters, creatures, terrain pieces.

Read it from an agent with the `guide` tool (`guide {}` lists the topics, `guide {"topic":"blockout"}`
returns one), or from a terminal with `forgeron-mcp guide` and `forgeron-mcp guide <topic>`. The
parameters of each tool are in `docs/TOOLS.md` (`forgeron-mcp tools <tool>`).

## Principles: what a good model needs

1. **Silhouette first.** A model is judged first by its outline from the viewer's point of view.
   Build every major part from its outline (traced, revolved or swept), not by stacking boxes
   until the volume looks roughly right.
2. **One material, one skin.** What is continuous in reality is one connected mesh: a body with its
   neck, arms and fingers, a tree with its branches, a pot with its spout. Start from one box with
   segments and grow the limbs out of its faces, as low-poly artists do (topic `skin`). A separate
   piece is a decision, for one of these reasons: another material or object (a button, a strap, a
   lantern), a rigid part that moves on its own (a wheel, a door), or loose layers (hair locks, planks).
3. **Big, medium, small.** Primary forms (silhouette and proportions), then secondary forms
   (plates, panels, bevels, layering, folds), then tertiary details (fasteners, vents, lights,
   markings). Finish one level on the whole model before starting the next: details on wrong
   proportions are wasted work.
4. **Primitives only for primitive parts.** A box is right for a brick, a crate or a screen; a
   cylinder is right for a pipe or a bolt. A torso, a shoe, a car hood, a wing, a cliff or a
   sofa cushion is not a box: if the real part tapers, curves, has notches or angled sides, shape
   the mesh (outline extrusion, extrude and scale, loop cuts, moving vertices).
5. **Look after every step.** Render from the reference's point of view, list what differs, fix
   it, render again. Never chain many edits without looking.
6. **One moving part, one node.** A part gets its own node because it moves, is repeated or is
   another object, not because it has a name: a nose is not a node. Name it for what it is (`door_left`, `wheel_front_right`,
   `forearm_l`), put its pivot where it moves, keep symmetric parts symmetric.
7. **Spend polygons where they show.** On the silhouette and on curved surfaces the camera sees;
   not on flat faces, hidden faces or interiors.

## Workflow: the steps, in order

0. `server_info` once: conventions are meters, +Y up, the asset's front faces +Z, Euler degrees
   in XYZ order, left = -X side, right = +X side.
1. **Settle the brief** (topic `brief`): the polygon budget, and flat face colors, a hand-painted texture or PBR materials.
   If the request, the reference or the project does not say, ask the person both in one short message, each with your
   recommendation. If no one can answer, choose and say so.
2. **Study the reference** (topic `reference`): the camera, a parts list, proportions in one unit,
   the color zones. Write them down before modeling.
3. **Set up the hierarchy:** `create_object`, then one node per moving part with `add_node`
   (or `parent` on the first create call), positioned at its joint. When `create_object` answers
   with `live_preview` and a person is working with you, call `preview` now: they follow every
   edit from the first box on, and can correct the course early.
4. **Block out the primary forms** (topics `skin` and `blockout`), skin by skin, roughly but with
   the right outline. `checkpoint {"name":"blockout"}`.
5. **Match the silhouette** (topic `checking`): `compare_reference` with the reference's camera
   until the outline and proportions agree. Fix proportions now, while parts are simple.
6. **Shape** (topic `shaping`): refine each part's outline in two views, add edge loops where
   the outline bends, chamfer the edges. `checkpoint {"name":"shaped"}`.
7. **Secondary and tertiary forms** (topic `detail`), part by part, densest where the reference
   is densest. `checkpoint {"name":"detailed"}`.
8. **Paint** (topic `paint` for flat colors, `texture` for materials, relief and wear): materials first, then finishes,
   then drawings from large to small. Look up close, from afar and from behind.
9. **Verify and export** (topic `export`): `validate_mesh {"all_nodes":true}`, pivots with
   `preview_pose`, then `export_glb`.

When the next steps are known, send them together with `batch`: they count as one edit, all or
nothing, and later calls can use the faces created by earlier ones (`"$0.faces.top"`). Put a
`render` last, and keep batches short enough to look between them.

Use `checkpoint` before any risky edit and `rollback` instead of repairing a bad result by hand.

## Brief: polygon budget and kind of paint

Two choices are costly to change later. Look first in the request, the reference and the other objects of the project
(`list_objects`, `describe`); ask only what is still open, in one message, with a recommendation.

| Question | Choices | Without an answer |
|---|---|---|
| How many polygons? | the ranges of the topic `topology`, or the use: mobile, many copies, hero asset, close-up | the middle of the range for this kind of asset |
| Which paint? | **Face colors**: stylized low poly, lightest, no UVs; plain metal and lamps are possible. **Hand-painted texture**: patterns, drawings, light painted in. **PBR**: realistic metal, glass, wear, relief; needs an engine with physically based lighting | "low poly" or "stylized": face colors. "realistic", "PBR", metal or glass that matters: PBR |

- Do not ask what is already said: "a low-poly tree with flat colors" settles the paint.
- PBR relief replaces small geometry: with PBR, spend fewer polygons on rivets, grooves and panel lines.
- Say the budget in triangles when the person speaks of a game engine: a quad is two triangles.
- Never ask again during the work; going from face colors to a texture later is possible (`set_paint_mode`), but
  details already modeled for one kind of paint are lost effort.

## Reference: reading a picture before modeling

**Find the camera.** Most references are perspective pictures, often from a low angle for heroic
subjects or a three-quarter view for products. With `compare_reference`:

- yaw: 0 looks at the front (+Z), 90 at the right side (+X), -90 at the left side; a
  three-quarter view showing the asset's front and its right side is about 30-45;
- pitch: positive looks from above, **negative looks from below** (a heroic low angle is about
  -10 to -25); the `low` preset is only slightly above (8 degrees);
- fov: 30-40 for a normal picture; 45-60 when near parts look much bigger than far ones (strong
  perspective, close camera).

When the reference has a plain background, let the tool find the camera: once a rough block-out
exists, `compare_reference {"fit_camera":true}` searches yaw, pitch and fov from the silhouettes
and returns the `camera` to reuse. A symmetric subject has the same outline from several sides:
if `alternatives` are listed, pick the one showing the side visible in the picture and pass it as
`camera`. Fit again after large proportion changes, not after every edit.

Otherwise, start from the closest preset, then change one value at a time (yaw by 10, pitch by 5, fov by
10) until the block-out lines up with the picture. Write down the camera and reuse it for every
comparison.

**Correct for perspective.** In a strong-perspective picture the parts nearest to the camera look
too big (the feet in a low angle, the near wing in a three-quarter view). Measure sizes on the
parts at mid-depth, and use symmetry: the far side has the same size as the near side.

**Measure in one unit.** Pick a module visible in the picture (head height, wheel diameter, door
height, seat height) and express every part in it, then convert to meters with the asset's real
size. Example for a character 2.4 m tall with a head 0.3 m high: "torso 2 heads high, 2.6 wide;
upper arm 1.6 heads; shoulder pads 1.4 heads wide". Write the table; model to the table.

**Make a parts list.** For each part: name, parent, outline from the front and from the side in a
few words ("trapezoid, wider at the top, top edge slanted back"), symmetric or not, whether it
moves (pivot), color zones, and **which skin it belongs to** (the body, or its own and why). Ten to forty parts is usual; a part shown in the picture and missing
from the list will be missing from the model. Many parts do not mean many pieces: head, neck, torso,
arms and hands are five parts of one skin.

**Note the style.** Proportions (chunky, slender, exaggerated hands and feet), how big the
chamfers are, how dense the panels and details are, whether shapes are hard-edged or soft.
These define the style more than any texture.

**Hidden sides.** Infer them from symmetry and function (a back pack has straps, a vehicle has
a rear). Keep them plausible and simpler than the visible sides.

## Skin: growing an asset from one box

For bodies, creatures, plants, hands, shoes, handles: anything made of one continuous material.

1. **One box for the largest mass**, with `segments` so that every limb has its own patch of 2x2
   faces to start from (a limb with a round section needs more than four corners).
2. **Fit that mass** to the silhouette: `scale` or `move` rows of faces with a `position` selector.
3. **Grow the limbs** with `extrude_steps`, the biggest first, one step per joint or change of width. Start with
   `inset` between neighbours; `flat`, `round` and `aim` in the first step give a clean start.
   Put each limb in a `group`, to find its faces again for the next limb or for painting.
4. **Work on one half** of a symmetric body: grow the +X side, then delete the other side and `mirror`.
5. **Check:** `validate_mesh` counts the `shells`; a body is 1.

A small figure, whole, from one box. Head, arm, leg and foot are one call each:

```
create_object {"object":"figure"}
create_box {"object":"figure","size":[0.34,0.42,0.2],"center":[0,0.62,0],"segments":[4,3,2]}
scale {"object":"figure","selector":{"all_of":[{"position":{"axis":"y","min":0.54,"max":0.7}},{"not":{"normal":{"direction":[0,1,0]}}}]},"factor":[0.86,1,0.9]}
extrude_steps {"object":"figure","selector":{"all_of":[{"normal":{"direction":[0,1,0]}},{"position":{"axis":"x","min":-0.09,"max":0.09}}]},"group":"head","steps":[{"inset":0.02,"extrude":0.02,"round":1,"scale":0.75},{"extrude":0.03},{"extrude":0.03,"scale":1.9},{"extrude":0.07,"scale":1.25},{"extrude":0.09},{"extrude":0.06,"scale":0.8},{"extrude":0.025,"scale":0.6}]}
extrude_steps {"object":"figure","selector":{"all_of":[{"normal":{"direction":[1,0,0]}},{"position":{"axis":"y","min":0.7,"max":0.83}}]},"group":"arm","steps":[{"extrude":0.05,"flat":1,"round":1,"scale":[0.65,0.8],"aim":[0.75,-0.65,0]},{"extrude":0.12,"scale":0.85,"aim":[0.5,-0.85,0]},{"extrude":0.11,"scale":0.75},{"extrude":0.03,"scale":[1.5,1.2]},{"extrude":0.05},{"extrude":0.02,"scale":0.6}]}
extrude_steps {"object":"figure","selector":{"all_of":[{"normal":{"direction":[0,-1,0]}},{"position":{"axis":"y","max":0.42}},{"position":{"axis":"x","min":0}}]},"group":"leg","steps":[{"inset":0.008,"extrude":0.05,"round":1},{"extrude":0.14,"scale":0.8},{"extrude":0.13,"scale":0.85},{"extrude":0.03},{"extrude":0.06,"scale":1.1}]}
extrude_steps {"object":"figure","selector":{"all_of":[{"group":"leg"},{"normal":{"direction":[0,0,1],"max_angle_deg":50}},{"position":{"axis":"y","max":0.05}}]},"group":"leg","steps":[{"extrude":0.06,"flat":1,"aim":[0,0,1]},{"extrude":0.03,"scale":[0.8,0.6]}]}
delete {"object":"figure","faces":{"position":{"axis":"x","max":0}}}
mirror {"object":"figure","axis":"x"}
set_smoothing_groups {"object":"figure","angle":50}
validate_mesh {"object":"figure"}
```

Then refine: `loop_cut` where a joint bends, fingers from the end of the arm (give the palm 2x2 faces per
finger), nose and ears from faces of the head. Clothes that hug the body are the same skin in
another color; a cape, a belt or a hat is its own piece.

## Blockout: building primary forms from silhouettes

Choose the technique by the part's shape. In order of preference:

**1. Outline extrusion: for any part with a characteristic profile** (a shoe or a car body
seen from the side, a wing or a leaf from above, a gable wall, a sword blade, an armor plate, a
chair side, a bracket). Trace the outline in the view where it is most recognizable, extrude it
by the part's thickness, then close the open side.

`extrude_outline` does it in one call: the points of the outline (6 to 20; one per corner, more
along curves), the `plane` they are drawn in (`xy` front view, `zy` side view with points
`[z, y]`, `xz` top view with points `[x, z]`) and the thickness (`depth`). Concave outlines
(L shapes, notches) and either drawing direction are fine, and the solid is closed. `bevel`
chamfers the front and back outlines, `taper` makes the front smaller or larger than the back.

```
extrude_outline {"object":"glider","node":"wing_l","parent":"glider","plane":"xz","outline":[[0.1,0.6],[1.8,0.2],[1.8,-0.15],[0.1,-0.5]],"depth":0.06}
  -> faces front (here the top, +Y), back, sides (one per outline edge, in order)
```

Then shape the third dimension: `scale` the far end to taper the part, `loop_cut` across the
sides and `move` vertices to curve it (topic `shaping`).

**2. Extrude and scale: for limbs, branches, necks, tails, legs of furniture, horns.** Start
from a face and give `extrude_steps` one step per joint or bend of the silhouette: `extrude` a
length, `scale` the end, `tilt` it toward the next direction, `round` the section. This is classic
box modeling in one call: the part stays one connected mesh with edge loops where the shape changes.

```
extrude_steps {"object":"plant","selector":{"group":"bud"},"steps":[{"inset":0.004,"extrude":0.05,"round":0.8},{"extrude":0.04,"tilt":[0,20],"scale":0.9,"repeat":4}],"point":true}
```

Topic `skin` builds a whole figure this way. Give the starting part enough `segments` to have 2x2 faces where each limb starts; begin with an
`inset` when limbs are neighbours; on a curved surface, give the first step `"flat":1` and an `aim`; branch off from the side faces (`rings`) for a thumb or a twig.
Separate shells are for separate things: buttons, straps, rivets, a lantern on its hook.

**3. Box with segments, then move vertex rows: for chunky masses** (a torso, a hull, a
rock, a building mass). `create_box` with `segments` placed where the outline changes, then fit
the outline in the front view and the side view by moving rows of vertices:
`get_geometry` (positions) or `render_ids` to find them, `move` / `scale` with `vertices` or with
a `position` selector (faces whose center lies in a range along an axis, e.g.
`{"position":{"axis":"y","min":1.2}}` for everything above 1.2 m). `taper`, `shear` and `bevel`
on `create_box` cover simple wedges and plinths in one call.

**4. lathe: anything round in cross-section** (bottles, barrels, vases, domes, turrets, wheels
with hubs, lamp bases, columns). Draw the profile as `[radius, y]` points from bottom to top;
a point with radius 0 closes the shape on the axis. Use 8-16 `segments` for low poly.

**5. sweep: anything long with a constant or tapering section** (handles, rails, frames, pipes,
cables, arches, trims, belts, straps). Profile `{"rect":[w,h]}` or `{"circle":{...}}`, a path of
points or an `arc`, `scales` to taper along the path, `closed` for loops.

**6. Primitives, only when the part is that primitive:** `create_box`, `create_cylinder`,
`create_cone`, `create_sphere`, `create_torus`, `create_tube`.

**Symmetry.** For one symmetric part (a torso, a car body, a face), model the +X half, delete
the faces lying on x = 0 and `mirror {"axis":"x"}`. For a left/right pair of separate parts (arms,
wheels, wings), build the +X one, then `instance_node` with `transform.scale` `[-1,1,1]` and the
mirrored position; it shares the mesh, renders and exports correctly. Call `make_unique` only if
the two sides must differ.

**Block-out is done when** every part of the parts list exists with its outline (not just its
bounding box), the proportions match the table, and `compare_reference` shows no large red or
blue region (see `checking`).

## Shaping: refining forms at vertex level

- **Add edges where the outline bends.** `loop_cut` across a ring of quads (`edge` as a vertex
  pair from `get_geometry` or `render_ids`); `cuts` > 1 for curves. Then move the new loop.
- **Taper and bulge with slices.** `scale` the faces of one slice (a `position` selector, pivot
  `selection_center`) to narrow a waist, widen shoulders, swell a barrel or pinch an end.
- **Angle the planes.** Real objects rarely have all faces axis-aligned: `rotate` an end face,
  `move` the top vertices back so a front face leans, `shear` a box. Slanted planes catch light
  differently and make the form read.
- **Fit two views.** Fit the outline in the front view, then in the side view, then check the
  three-quarter camera. An outline matched in one view only is not matched.
- **Chamfer the hard edges.** `bevel` with an edge selector, e.g. `{"sharper_than":30}`, width
  about 2-5 % of the part's size (more for a chunky stylized look). Unchamfered 90-degree edges
  look like placeholders; chamfers catch highlights.
- **Smooth round parts with smoothing groups.** `set_smoothing_groups {"angle":35}` rounds the
  shading of curved surfaces and keeps the hard edges, rather than many more polygons. Where the
  angle is not enough, give one selector per group (`groups`), or `mark_sharp` / `clear_sharp`
  single edges. Check with the `smoothing` overlay of `render`: one color per group. On chamfered
  hard-surface parts, an angle just above the chamfer's (50 for a 45-degree one) gives soft,
  machined-looking edges.
- **Join parts into one skin.** `bridge` connects two openings or two faces of a node (a neck
  between head and torso, a handle on a mug) and cuts holes through a part (inset both sides,
  then bridge the two inner faces).
- **Weld and clean.** `merge_vertices` after building pieces that should be one; `delete`
  faces that end up inside the mesh.

Look at the part after each few edits: `render` with `node`, `overlays` `{"edges":true}`, and
`region` to zoom in.

## Detail: secondary and tertiary forms

Secondary forms make the difference between a block-out and a finished asset. Copy the
reference's rhythm: where it has panels, plates and breaks, the model needs them too, and a
large flat face with nothing on it reads as unfinished.

- **Panel lines and recesses:** `inset` a face with a small `thickness` and a negative `depth`.
- **Raised plates and steps:** `inset` then `extrude` the inner faces outward (or `inset` with a
  positive `depth`).
- **Layered shells** (armor plates, roof edges, cushions on a frame, bumpers): a separate node
  slightly bigger than the part under it, sitting 1-3 mm out from it, never in the same plane.
- **Vents, grilles, slats, teeth, windows in a row:** one, then `array` (linear `offset` or
  `radial`), or `place_on_face` with `{"row":n}` or `{"grid":[nu,nv]}`.
- **Fasteners, studs, knobs, feet:** `place_on_face` with `pattern` `corners` or
  `{"perimeter":spacing}` and a `margin`; `segments: 6` gives a hexagonal head.
- **Trims, piping, edging, cables:** `sweep` along the edge or the route.
- **Lights, screens, glass:** inset the face, put the inner faces in a group (`group` on
  `inset`) and paint it later.
- **Markings, insignias, eyes, dials:** draw them with `paint_decal` (topic `paint`); thin parts 1-2 mm
  proud of the surface only when they must show in profile.

Keep detail proportionate: a fastener or vent should be readable at the camera's distance.
Use `render` with a `camera` and `zoom` to check the detail at the size the player will see it.

## Parts: hierarchy, pivots and overlaps

- **Hierarchy follows the joints:** a character's `hand_l` under `forearm_l` under
  `upper_arm_l` under `torso`; a car's `wheel_*` under `body`; a cabinet's `door_*` under
  `carcass`. Name nodes `<part>_<side>` with `l` / `r` or `left` / `right`, consistently.
- **Pivots** go where the part rotates: `set_pivot` with `{"edge":[a,b]}` and `align_to` for a
  hinge, `{"face":id}` with `{"face_normal":id}` for an axle, a point for a ball joint. Check with
  `preview_pose` (a door at 70 degrees, an arm raised).
- **Overlaps:** parts may interpenetrate (a shoulder into a torso, a post into the ground) but
  must never share a plane. This is for separate nodes and objects; inside one material, use one skin. Offset faces that sit on or into another part by at least 1-2 mm
  (about 1 % of the part's size); `validate_mesh` lists `z_fighting` pairs.
- **Instances** (`instance_node`) for repeated identical parts: wheels, chair legs, windows,
  bolts. Editing one edits all.

## Checking: the feedback loop

Run it after every stage of the workflow, and whenever a part is finished.

1. `compare_reference {"reference":"...","camera":{...}}` with the camera found in `reference`.
   Read the third panel and the `silhouette` report: `iou` (overlap of the two outlines after
   aligning their bounding boxes), `missing_in_model` (red: parts too small or absent) and
   `extra_in_model` (blue: parts too big or not in the picture). Aim for an IoU above 0.8 with
   no large region before adding details. A uniform band all around usually means a camera
   mismatch (fov or pitch), not a modeling error.
2. **Write the differences as a numbered list**, in this order: silhouette and proportions,
   missing parts, part shapes, secondary forms, colors. Fix them in that order, then compare
   again.
3. `render` the orthographic views (`views` front, left, top) to check proportions and symmetry
   without perspective, and a `camera` from the back to check the hidden sides.
4. `validate_mesh {"all_nodes":true}`: no non-manifold edges, no inside-out parts, no
   z-fighting; open boundaries only where intended (and never visible).
5. `describe` for the face counts per node against the budget.

A model is finished when a person comparing it with the reference recognizes every part, the
outline matches from the reference's camera, and the remaining differences are deliberate.

## Topology: polygons and budget

- **Budget** (unless the person gives one, topic `brief`): small prop 50-500 faces, furniture or medium prop
  300-2 000, building or vehicle 1 000-8 000, hero character or mech 3 000-15 000. Spend it on
  the silhouette and the curved surfaces the camera sees.
- **Quads and planar polygons.** Keep faces planar (`validate_mesh` lists `non_planar_faces`);
  n-gons are fine on flat caps. Engines triangulate at export.
- **No hidden geometry.** Delete faces fully inside other parts or against the ground when
  the budget matters.
- **Segments:** 6-8 sides for small cylinders, 12-16 for large visible ones, 24+ only for hero
  round shapes. Do not `subdivide` whole meshes to add detail; add edges where they change the
  shape.
- **Flat shading** for hard-surface low poly, **smooth shading with sharp edges** for organic
  shapes.

## Paint: color zones and finishes

- **Palette mode** (default): one flat color per face, no UVs. A color boundary needs an edge:
  model the boundary with `inset`, `loop_cut` or a separate part, then `paint_faces` /
  `paint_group`. Put faces in groups while modeling (`group` on create, extrude and inset
  calls) so painting is one call per zone.
- **Texture mode** for gradients, patterns, markings, wear: `unwrap` (`auto`, or `box` for boxy
  assets), `set_paint_mode {"mode":"texture"}`, then `paint_ramp`, `paint_pattern`,
  `paint_gradient`, `paint_material` (presets such as `painted_metal`, `wood_planks`,
  `stone_bricks`, `fabric`).
- **Drawings:** `paint_decal` projects ellipses, polygons and tapered strokes on a surface, whatever its
  edges: eyes, mouths, logos, numbers, dials, stripes. Order the shapes from back to front, keep a
  shape inside another with `clip`, draw a symmetric pair with `mirror` (`flip: false` on light
  reflections). A drawing that touches or crosses the plane of symmetry is one shape: give one half and pass
  `symmetric`, with points on the plane where the halves join. Two halves put side by side with `mirror` leave a seam in
  the color and a ridge in the relief:
  `paint_decal {"object":"helmet","name":"slit","symmetric":"x","at":{"point":[0,0.2,0.15],"normal":[0,0,1]},"shapes":[{"polygon":{"points":[[0,-0.01],[0.06,0],[0.05,0.01],[0,0.01]]},"fill":"#101010","height":-0.002}]}`.
  A shape can also be a black and white picture, such as a logo drawn elsewhere:
  `{"image":{"path":"refs/logo.png","size":[0.2,0.1]},"fill":"#202028"}`. White is the shape, or the opaque part of a
  picture with transparency; the result says how much of it is inside, so set `invert` if it is the wrong part. Give the node more pixels first: `pack_uvs {"weights":{"head":3}}`, after the last
  `unwrap`. Calling it again with the same `name` replaces the drawing (another expression, another number).
- **Share the texels out, last:** once painted, `pack_uvs {"detail":1}` shrinks the plain islands in favor of the
  drawn ones; add `weights` for the parts seen up close. For a symmetric asset, model, unwrap, paint and pack one
  half, then `mirror` it (or `join_nodes` a mirrored instance): both halves keep the same texels, twice as many, and
  the drawings go with them. Drawings made with `symmetric` can be there before or after. Any other drawing made or
  changed after `mirror` needs `mirror` with the same axis: without its image on the other half, it is hidden on both.
  Packing again afterwards would separate the halves. After `make_unique` on a painted instance, call `pack_uvs`
  before drawing on one of the two: until then they share their texels, and one hides the other. `array` does not
  carry drawings to its copies: draw after unwrapping them, or use `instance_node`.
- **Finishes make forms readable:** `set_finish` with `edges` (light band on convex edges, dark
  line in creases) and `ao` (darker recesses). Check them with `render_texture` channels
  `edges` and `ao`.
- **Real materials, relief and wear** (metal, varnish, glass, lamps, engraving, normal maps): topic `texture`.
- **Match the reference's value pattern** (where it is light, mid and dark) before matching
  exact hues. Paint the color of the material, never the reflections, shadows or chips seen in a photo (topic `texture`). Lights and screens: saturated, bright colors on their own group.

## Texture: materials, relief and wear

For an asset that must look real or be seen up close. Read the topic `paint` too: it covers flat colors, patterns, the order
and the `clip` of drawings, and mirrored halves. Work in this order, and look at a render after each step: a mistake in an
early step spoils every later one.

1. **Choose the kind of paint.**
   - Flat colors for a very low-poly style: palette mode, topic `paint`. Metal and lamps are possible there too, without UVs:
     `set_paint_mode {"mode":"palette","maps":"pbr"}`, then `metallic`, `roughness` and `emissive` of `set_palette_color`.
   - A hand-painted look: `set_paint_mode {"mode":"texture"}`. Leave out `surface`, `relief`, `edges.wear` and `edges.round`
     below, which need pbr; use `edges.highlight`, `edges.crease`, `ao` and `variation` of `set_finish`.
   - Metal, glass, varnish, wear, engraved details, or a person who says "PBR", "realistic" or "normal map":
     `set_paint_mode {"mode":"texture","maps":"pbr"}`. The rest of this topic is for this one.
2. **List the materials** before painting: each part, what it is made of, new or worn. One group per material
   (`group` on create calls, or `set_group`). If two neighbors have the same color and roughness, they read as one part.
3. **UVs:** `unwrap` (`auto`, or `box` for boxy parts), then `pack_uvs {"resolution":1024}`. Seams on hard edges.
4. **Base materials**, one call per group: `paint_material` for a preset (each one also sets metal, roughness and rounded
   edges, most of them relief; `bare_metal`, `worn_metal`, `varnished_wood` and `plastic` are made for these maps), or
   `paint_faces` / `paint_noise` and `set_finish {"surface":{...}}` with the table below. Faces painted with `paint_material`
   have a finish of their own: pass a `selector` to change it. Render now: the parts must differ by their reflections, not
   only by their color.
5. **Finishes:** `set_finish` with `ao`, `edges.wear` where hands and shocks reach, `edges.round`, `relief.grain`. Wear
   follows hard edges only: smooth shading over a rounded edge hides it from `edges`. Give such parts one chamfer with hard
   edges (`bevel` without extra segments, smoothing angle under 45) and let `edges.round` soften it. Round parts are the
   reverse: smooth them first (`set_smoothing_groups` with an angle above 360 / sides) and set `edges.round` to 0 on them
   (presets set it): on their narrow faces it draws jagged lines.
6. **Large drawings** (panels, stripes, badges), **then small ones** (rivets, screws, vents, marks) with `paint_decal`.
7. **Share the texels:** `pack_uvs` with the `resolution` of the texture (its default is 512), `weights` for the parts seen up
   close, and `detail`, after the last `unwrap`. For mirrored halves that share their texels, pack before `mirror`, not after.
8. **Check** as below, then set the final resolution.

**Materials** (`metallic`, `roughness`). Metallic is 0 or 1, never in between, except under dust or worn paint.

| Material | Metallic | Roughness | Color and extras |
|---|---|---|---|
| Chrome, mirror polish | 1 | 0.02-0.08 | `#E4E6E9`; no grain, no variation: they blur the mirror |
| Clean steel, aluminium | 1 | 0.25-0.4 | `#8E8B85` to `#C8C8C4` |
| Cast or old metal | 1 | 0.5-0.7 | darker, grain 0.05 mm, `roughness_variation` 0.1-0.2 |
| Gold, brass, copper | 1 | 0.15-0.4 | the color is in the metal: `#E0B45A`, `#C9A24B`, `#C97B4A` |
| Paint, satin to matte | 0 | 0.35-0.6 | `edges.wear` with `wear_metallic` 1 shows the metal under it |
| Varnish, lacquer, glazed ceramic | 0 | 0.08-0.25 | |
| Dark glass, screen, visor | 0 | 0.03-0.08 | almost black; the reflections make the glass. Not transparent |
| Plastic | 0 | 0.3-0.5 | |
| Rubber | 0 | 0.75-0.9 | `#18181A`, not pure black |
| Leather | 0 | 0.45-0.65 | grain 0.1-0.2 mm, stitches as short raised strokes |
| Fabric, paper, raw wood, stone | 0 | 0.8-1 | |
| Carbon fiber | 0 | 0.15-0.3 | two dark greys woven with `image` shapes, relief about 0.1 mm |
| Lamp | 0 | 0.3 | `emissive` in a saturated color, `emissive_strength` 1-2 (more turns it white), in a dark seat |

Real materials are rarely pure black or pure white: stay between about `#101010` and `#EBEBEB`.

**What fits in the texture.** `pack_uvs` returns `px_per_m`, for the `resolution` that you give it. The thinnest line or joint is `3 / px_per_m` meters, the
narrowest bevel or worn edge `2 / px_per_m`. At 1024 a compact object is about 350-600 texels across, so nothing thinner
than about 1/150 of its size shows; twice as fine at 2048, four times at 4096. Draw details larger rather than thinner.
Work at 1024, finish at 2048, and use 4096 for an asset that fills the screen. For the web, stay at
1024 or 2048: four maps at 4096 weigh 10 MB or more, and each takes about 85 MB on the graphics card. When a warning
says that relief is too fine, change what
it names or drop it; do not let warnings pile up.

**Color and relief go together.** Whatever is engraved or raised needs an outline in the color, the roughness or the
metal at the same place, and the reverse: a black slot without `height` looks printed.
- One shape carries its `fill`, `height`, `metallic` and `roughness` at once.
- A rivet: a dark flat disc a little wider, then a disc with a `height` above 0, `bevel` half its width and
  `bevel_curve` `circ_out`.
- A lamp: a dark engraved seat, then the light inside it, smaller and without `height`.
- A drawing that crosses the middle of a symmetric part is one drawing with `symmetric`; a pair on both sides uses `mirror`.

**Relief without geometry** (`"maps":"pbr"` only). A normal map shows height on a flat face. It is enough for
engraving, rivets, joints, panel lines and other details under 1-2 % of the object's size, seen from the front.
Model anything that changes the silhouette or casts a visible shadow.

- Joints and grain of patterns: `set_finish` with `relief` (`joint`, `grain`). Soft edges: `edges.round`, under the
  width of the faces beside the edge.
- Drawings: `height` on the shapes of `paint_decal`, above 0 to raise and below to engrave. `bevel` is the width of
  the slope and runs from the outline inward, along `bevel_curve`: `circ_out` with a `bevel` of half the diameter
  makes a domed rivet.
- Pictures: an `image` shape with a `height` engraves or raises a logo like any other shape:
  `paint_decal {"object":"plate","node":"plate","name":"logo","at":{"face":2},"shapes":[{"image":{"path":"refs/logo.png","size":[0.2,0.1]},"height":-0.002,"bevel":0.001}]}`.
  With `"mode":"height"` it is a height map (coins, carvings, worn stone): mid-grey stays flat, white goes up by
  `height` and black down. Prefer a 16-bit PNG; with 8 bits, raise `smooth` if gentle slopes show terraces.
- Heights add up: a plate drawn over planks still shows their joints. Give the plate its own faces or geometry, or
  paint those faces with a plain color first. Within one drawing, shapes with the same `height` (and the same `clip`)
  merge like their colors, whatever their bevels: give one height to all the strokes and blocks of a groove, and never
  split it over two drawings. Different heights add up, which is what a logo on a raised plate needs: stack a dome on a
  plate with a different `height`, if only slightly, or it is lost in the plate.
- Put UV seams on hard edges (`mark_seams`), never across a smooth surface with relief.
- Follow the `warnings`: a line or joint needs 3 texels, a bevel 2.
- Before painting relief, give parts their size with the dimensions of `create_box` and the like or with `scale` on
  the vertices, and mirror them with `mirror` or a negative `factor` of `scale`, not with the scale of a node:
  viewers show relief wrong on a node whose scale is negative or uneven. If it is too late, `bake_texture` gives the
  calls that apply the scale to the mesh, one node at a time, and names the nodes that they merge.
- Check with `render`, then with `render_texture` channel `normal` or the Normal view of the preview.

**Wear and dirt that look real.**
- `wear` is how much the other material covers: at 0.5 it is a pale outline. Prefer 0.9-1 with `irregularity` 1 and a
  `width` of 1-2 % of the size, so that its border is uneven.
- Chips drawn by hand: a few, of different sizes, grouped at corners and where hands or the ground touch. Bare metal in them,
  without a dark outline.
- Leave out large blurry patches: they read as camouflage or as a stain of the light, not as dirt.
- Text and marks need room: check that no knob, lamp or screw covers them. A line of stitches goes around bends in one stroke.

**On curved parts.** A drawing is projected straight along the normal of its anchor. Keep each one under about 60
degrees of the
curve: split a long band into several drawings, each with its own anchor in its middle. Put the anchor on the part itself,
or leave `normal` out to use the nearest point. Set `depth` so that the drawing does not reach another layer.

**Paint the material, never the light.** With PBR maps, do not copy into the color the reflections, highlights, shadows, dust or
chips of one spot of a photo: the engine adds the light, and a painted reflection stays there from every side. A hand-painted texture may
have its own light, but not that of one photo.

**Check**, at least once before the export:
- Up close: `render` with a `camera` whose `target` is a point of the area (it is the center of the object by default) and
  whose `distance` is about a third of the object's size, on each area with drawings, on both sides.
- From afar, and from behind.
- `render_texture` channels `normal`, `roughness`, `metallic`, `occlusion` and `emissive`: each edge of the relief has its
  edge in another map, and each material its own grey. The person has the same views in the `preview`.
- `bake_texture`: read the warnings. `render` from two sides: the reflections of metal must move, painted light would not.

**Example: a painted metal case with a chrome badge and a lamp.**

```
create_object {"object":"case"}
create_box {"object":"case","node":"case","size":[0.3,0.2,0.1],"center":[0,0.1,0],"bevel":0.01,"group":"shell"}
unwrap {"object":"case","method":"box"}
set_paint_mode {"object":"case","mode":"texture","maps":"pbr","resolution":1024}
paint_noise {"object":"case","selector":{"group":"shell"},"base":"#6B2A22","variation":0.06,"scale":0.02}
set_finish {"object":"case","node":"case","selector":{"group":"shell"},"surface":{"metallic":0,"roughness":0.45},"edges":{"wear":1,"wear_metallic":1,"wear_roughness":0.35,"wear_tint":"#A9ACAA","width":0.004,"irregularity":1,"round":0.002},"ao":{"strength":0.6}}
paint_decal {"object":"case","node":"case","name":"badge","at":{"point":[0,0.13,0.05],"normal":[0,0,1]},"shapes":[{"ellipse":{"size":[0.064,0.028]},"fill":"#141414","roughness":0.7,"height":-0.001,"bevel":0.003},{"ellipse":{"size":[0.054,0.02]},"fill":"#E4E6E9","metallic":1,"roughness":0.05,"height":0.003,"bevel":0.008,"bevel_curve":"circ_out"}]}
paint_decal {"object":"case","node":"case","name":"lamp","at":{"point":[0.1,0.05,0.05],"normal":[0,0,1]},"shapes":[{"ellipse":{"size":[0.018,0.018]},"fill":"#141414","roughness":0.6,"height":-0.0015,"bevel":0.003},{"ellipse":{"size":[0.011,0.011]},"fill":"#FF9A30","roughness":0.3,"emissive":"#FF6A10","emissive_strength":1.5}]}
```

## Export: final checks

1. `validate_mesh {"all_nodes":true}` is clean, and each of its `warnings` about planted pieces is either
   fixed or a deliberate choice.
2. `preview_pose` on every moving part.
3. `describe` for counts; `uv_stats` in texture mode (no overlaps, low distortion).
4. `export_glb {"path":"exports/<name>.glb"}`. For the web, bake at 1024 or 2048 px: exported textures are
   optimized without loss, but 4096 px still weighs megabytes.
5. `preview` opens the live viewer for the person reviewing the asset, if it is not open yet.

## CLI: using Forgeron MCP from a terminal

- Each tool is a subcommand: `forgeron-mcp <tool> <object> --param value`. Arrays are
  comma-separated (`--size 4,3,4`), selectors and other objects are JSON
  (`--selector '{"group":"roof"}'`), `--faces 12-16` and `--group roof` are shortcuts.
  `forgeron-mcp call <tool> --json '{...}'` takes the exact JSON of the MCP tool.
- Images go to `.forgeron-mcp/renders/` or to `-o file.png`; `--json` prints the exact result.
- `forgeron-mcp run build.fm` runs one command per line (no `forgeron-mcp` prefix, `#` comments):
  use it to replay a sequence of calls.
- `forgeron-mcp tools <tool>` shows a tool's options; `forgeron-mcp guide <topic>` shows this guide.
- **Do not compute geometry in external scripts.** If you are writing math to place vertices,
  the shape most likely fits outline extrusion, `lathe`, `sweep`, `array`, `mirror`,
  `instance_node` or `place_on_face`. If a needed operation truly does not exist, say so to
  the user instead of working around it.

## Mistakes: what to avoid

- **Stacking primitives** to approximate a shape that has its own outline. The result reads as
  a pile of blocks, not as the object.
- **Stopping at the primary forms.** No panels, no chamfers, no layering: the asset looks like a
  block-out even when its proportions are right.
- **Detailing before the silhouette matches.** Fix outline and proportions first.
- **Matching a single view.** An outline right from the front and wrong from the side.
- **Copying perspective as proportions.** The nearest parts of a low or close picture look
  larger than they are.
- **Uniform detail.** The same density everywhere; follow the reference's rhythm instead.
- **Coplanar overlaps** (z-fighting), **inside-out parts** (extrude with a negative distance,
  faces wound clockwise), **open sides** left by `extrude` on a lone face.
- **Planting tubes.** Limbs pushed into a body as separate shells, instead of `extrude_steps` from its
  faces: seams in the shading, hidden faces, and joints that open when the part bends.
- **Not looking.** Long sequences of edits without `render` or `compare_reference`.
- **Guessing the brief.** Starting without the polygon budget or the kind of paint, or asking for them when the request
  already says it.
- **Painting the light.** Reflections, shadows or chips of a photo copied into the color.
- **Color and relief apart.** A dark slot without `height`, a groove beside its color, or two halves drawn side by side in
  the middle.
- **One roughness for everything.** Metal, rubber and leather then all look like plastic.
- **Details thinner than 3 texels,** and warnings left unread.
- **Textures judged from one distance** or one side.
