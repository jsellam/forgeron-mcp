# PBR maps and relief: design

Status: approved by the owner on 2026-12-24.

Choices marked *(designer's call)* were not discussed with the owner; the rest was.

## Intent

Forgeron MCP exports one base color texture on a fixed material (`metallicFactor` 0, `roughnessFactor` 1). Everything therefore looks matte and flat: no metal, no varnish, no glow, no engraved line that catches the light. The owner wants the tool to generate **every texture a GLB material can use** (normal map included), **a good rendering of them in the preview**, and relief that can be **drawn**: a decal in black and white that becomes a normal map on the faces under it, with soft, controllable bevels.

The hand-painted design of 2026-12-15 listed PBR channels as a non-goal. This document changes that decision, as an option: the hand-painted look stays the default.

Success: from a modeled, unwrapped object, an agent gets a convincing metal, varnished wood or engraved plate in 3-4 tool calls, and what the preview shows is what an engine shows.

## Goals

1. Metallic, roughness, emissive and occlusion, set per paint operation, per palette color and per decal shape, exported as standard glTF textures.
2. A normal map computed from one height function: patterns (joints, grain) plus decals (vector shapes, then PNG images), and rounded edges on low-poly geometry.
3. Bevels defined by a width in meters and a named easing curve.
4. A preview that shows these materials properly and can show each map alone.
5. The agent's own `render` shows relief and reflections too, so it does not tune materials blind.

## Non-goals

- Real displacement: silhouettes do not change and relief casts no shadow. Large volumes stay geometry.
- Baking a detailed mesh onto a low-poly one. Possible later: the ray casting structure of the AO bake is a starting point.
- Transparency, clear coat, transmission and other glTF material extensions, except emissive strength.
- Color images as decals. An image gives a shape or a height, not colors.
- Free-form bevel curves given as points. The named curves must not prevent them later.
- Writing the maps as separate files next to the GLB.
- Bloom around emissive surfaces in the preview.

## Anti-goals

- Changing anything for objects that do not ask for PBR: same textures, same GLB, same renders, byte for byte, and the same look in the web preview.
- Shading counted twice: painted highlights and shadows under real ones.
- Seams in the relief where UV islands meet on a flat surface.
- A normal map that looks right in our preview and inverted in an engine.
- Settings that silently do nothing. A parameter without effect in the current mode is reported.

## Constraints

- Those of the previous design still hold: CPU only, pure Rust, deterministic, no new system dependency; a face shows one paint operation (D45); textures of 64-4096 px baked through the UVs with padding (D48).
- `.mfo` files are postcard, which is not self-describing: any change to a stored struct needs a new format version and a frozen copy of the old layout (D114).
- `docs/TOOLS.md` is generated and checked (D69).

## Approaches

**Where the normal map comes from**

- **A. A height function evaluated on the surface** (chosen). Patterns and decals are already functions of a 3D surface point, so their height can be evaluated anywhere, and the slope measured on the surface itself around each texel. UV seams do not matter and sizes are exact in meters. It costs several evaluations per texel.
- **B. Bake a height texture, then filter it (Sobel).** Simple, but slopes are wrong at every island border, depend on each island's scale and rotation, and 8-bit heights leave steps.
- **C. Bake from a detailed mesh.** The most general, but someone must model the detail first. Left for later; it can feed the same normal map.

**How an object opts in**

- **A. A switch per object** (chosen): `maps: "color"` (default, today's look) or `"pbr"`.
- **B. PBR for everyone.** Breaks the hand-painted look the owner asked for on 2026-12-15.
- **C. Turn it on as soon as a PBR setting is used.** One stray parameter would change the whole object's look without the agent asking.

**Bevels**

- **A. A curve of the distance to the outline** (chosen). The decal code already computes that distance. The bevel has an exact width, whatever the resolution, and keeps corners and thin details.
- **B. Blur the black and white drawing.** Rounds corners, spills over the outline and erases thin lines. Kept only to smooth the steps of 8-bit height images.

## Design

### The switch

`PaintData.maps: Maps { Color, Pbr }`, default `Color`, set by a new optional `maps` parameter of `set_paint_mode`. It works in both paint modes.

| Setting | `color` | `pbr` |
|---|---|---|
| Paint operations, decal fills, `variation` | in the color | in the color |
| `ao` (strength, radius) | multiplied into the color with `tint` | written to the occlusion map; `tint` unused |
| `edges.crease` | darkens the color | darkens the occlusion map |
| `edges.highlight` | lightens the color | unused: it is painted light |
| `edges.wear`, `edges.round`, `surface`, `relief`, decal relief and materials | unused | used |

Settings are stored whatever the switch, so changing it loses nothing. A tool that receives a setting unused in the current mode applies it and adds a `warnings` entry that says which `maps` value would show it *(designer's call)*.

### Surface settings

*(Designer's call)* Material settings are new sections of the existing `Finish`, not a new system. They get for free what finishes do: object defaults, sparse overrides carried by operations, following faces through modeling (D71).

- **`surface`**: `metallic` (0-1, default 0), `roughness` (0-1, default 1), `roughness_variation` (0-1, default 0: noise at `variation.scale`), `emissive` (color, default black), `emissive_strength` (0-100, default 1). The defaults are today's exported material.
- **`edges`** gains:
  - `wear` (0-1, default 0), `wear_tint`, `wear_metallic`, `wear_roughness`: along convex edges, the material mixes toward another one, such as bare metal under chipped paint. It uses the band of the highlight (`width`, `angle`, `irregularity`, `falloff`).
  - `round` (meters, default 0): see Rounded edges.
- **`relief`**: see Height.

As today (D70), unpainted faces get no finish: they export as metallic 0, roughness 1.

**Repainting** *(designer's call)*:

- The color tools (`paint_faces` with a color, gradient, noise, ramp, pattern) change the color and **keep the material**, as they already keep the edges: "make the metal red" gives red metal. When the faces keep a `surface`, `relief` or wear setting, the response says so, so brown paint on metal is not a surprise.
- `paint_material` **replaces the material**: `surface`, `relief`, `round` and the wear settings start from their defaults, then take the preset's values. Nothing of the previous material survives. Highlight, crease, `ao` and `variation` merge as today.
- `clear_paint` drops everything, as today.

**Palette mode.** `set_palette_color` accepts `metallic`, `roughness`, `emissive` and `emissive_strength`, stored per palette entry. With `maps: "pbr"`, the metallic-roughness and emissive textures use the layout of the palette texture (4×4 px cells). There is no normal map or occlusion: all corners of a face share one UV point. *(Designer's call, for the rest of this paragraph)* An entry is a color and its material, so faces take both. `paint_faces` with a color uses the first entry of that color; two materials of the same color need `palette_index`. In texture mode, `palette_index` applies the entry's material as well as its color. Switching palette → texture turns an entry's settings into the `surface` override of its operation; texture → palette looks entries up by color **and** material, so no face picks up another one's metal.

### Height

One function gives the height, in meters, of the surface at a point: **the operation's relief plus the decals' relief**. A logo engraved on planks keeps the grain.

**Units** *(designer's call)*. Relief is measured in the space of what draws it: the space of the operation (`local` or `world`) for patterns, like `size` and `gap`; the drawing's own meters for decals. At scale 1 these are plain meters. If the node is scaled later, relief scales with its pattern or drawing, exactly as if it had been modeled in the mesh. Heights are converted to the mesh's local space before being added.

**Relief of an operation** (`relief` finish section; no relief by default):

- `joint`: depth of the joints of a pattern, in meters. The top of the cells is the reference level and joints go down.
- `bevel`, `bevel_curve`: slope from the joint to the top of the cell, measured inward from the cell's border.
- `grain`: height of the fine relief, in meters, from the same noise as the color's grain (patterns) or as the operation's noise (`Ramp`, `Noise`), so relief and color agree. Fills and gradients use a noise of size `grain_scale` (meters). Grain fades to zero in the joints, which also hides its jump from one cell to the next.
- `cavity` (0-1, default 0.5): how much joints and engraved shapes darken the occlusion map, in proportion to their depth.

Joints are filled, not bare: where the pattern shows `gap_color`, the material is metallic 0, roughness 1 *(designer's call)*.

**Relief of a decal shape.** `DecalShape` gains:

- `height` in meters: positive stands out, negative is engraved, absent or 0 is flat.
- `bevel` in meters (default: the absolute height) and `bevel_curve` (default `smoothstep`).
- `metallic`, `roughness`, `emissive`, `emissive_strength`: optional, mixed over what is under the shape with the same coverage as its color.
- `fill` becomes optional: a shape can engrave without repainting. A shape needs at least one of fill, height or material.

`opacity` and `softness` act on color and material, not on height.

**Bevel.** With `d` the distance inside the outline:

```
t      = clamp(d / bevel, 0, 1)      0 on the outline, 1 on the plateau
height = shape height × curve(t)
```

| `bevel_curve` | Curve | Look |
|---|---|---|
| `linear` | t | Flat chamfer, two crisp edges |
| `cubic_in` | t³ | Smooth start, crisp top edge |
| `cubic_out` | 1 − (1 − t)³ | Steep start, rounded top |
| `cubic_in_out` | 4t³, then 1 − (2 − 2t)³ / 2 | Soft at both ends, steep in the middle |
| `smoothstep` (default) | 3t² − 2t³ | Same, gentler |
| `circ_out` | √(1 − (1 − t)²) | Quarter circle |

- The tool descriptions must say that the curve runs **from the outline inward**. A negative height uses the same curve, going down.
- On a disc, `circ_out` with a bevel equal to the radius is an exact dome (half an ellipsoid, a half-sphere when the height is the radius too): rivets, buttons.
- A line narrower than two bevels never reaches full height and becomes a V-shaped groove. This is wanted.
- The final slope is capped at 75°, since `circ_out` is vertical on the outline *(designer's call)*.
- **Bevels are never widened** *(designer's call)*. Widening them to a minimum number of texels would wipe out thin lines, whose bevels would no longer fit, and would give a groove two widths where it crosses islands of different density. The slope is averaged over the texel instead (see Normal map): a bevel thinner than a texel still shows as a softer line, and a whole groove thinner than a texel fades.
- Coarse textures are therefore **reported**: at 512 px, a 1 m cube has texels of roughly 5 mm. When a bevel is under 2 texels or a line or joint under 3, `paint_decal`, `set_finish` and `bake_texture` warn, with the size in texels and the resolution that would be enough (or `pack_uvs` weights).

**Several shapes** *(designer's call)*. Heights add up, so letters engraved in a raised plate work. Consecutive shapes with the same `height`, `bevel`, `bevel_curve` and `clip` form a single outline (the union of the shapes), so the crossing strokes of a T do not make a bump. A `clip` intersects outlines, so the bevel follows the clip's border too.

**Exact ellipses.** The current distance to an ellipse is a first-order estimate: exact on the outline and for circles, but not inside a long ellipse, where the bevel would have an uneven width. Relief needs the true distance. Colors keep the current formula, so existing textures do not change.

### Normal map

For each texel:

1. Take the shading normal of the surface there: the face normal, or the interpolated one on smooth faces, bent by `edges.round` if set.
2. Measure the slope of the height along two directions of the tangent plane, in the mesh's local space, as the height difference across one texel: that is the average slope over the texel, so fine relief softens instead of flickering.
3. Tilt the normal by that slope.
4. Express it in the tangent space of the exported mesh, encode it as RGB.

Working in local space, like the exported normals and tangents, makes the map right for every instance of the mesh, whatever its scale.

Requirements:

- **Same tangents on both sides.** The bake must use the very MikkTSpace tangents the GLB exports, interpolated as a shader does. They are computed in `fm-export` today, so the computation moves to a place both crates can use.
- **Orientation.** glTF normal maps are "green up", and texture V goes down in glTF. `fm-export` writes the sign returned by `tangent_encoded` as is, which makes the bitangent point down the image: it must be negated, in the export and in the bake. Nothing showed it, since no normal map was exported. A test must guard it: a raised disc must look raised with the exported tangents **and** when the viewer computes its own.
- **Averaging at borders** (D123) mixes texels of several faces, which is wrong for tangent-space normals: a texel only averages points of its own face, then normalizes. Padding also normalizes.
- Texels outside every island, and texel (0,0) for faces without UVs, hold the neutral normal.
- **Mirrored nodes.** Engines disagree on tangent space under a negative scale. The bake targets the unmirrored case; export and `bake_texture` warn when a node with relief has a negative determinant *(designer's call)*.
- **Limit to document:** two flat faces that meet at a hard edge inside one UV island can show a hairline, as with any normal map. A seam on hard edges avoids it.

### Rounded edges

`edges.round` makes a hard edge catch the light as if it were beveled, without geometry. Within that distance of a qualifying edge (same `angle` rule as the highlight), the normal turns gradually toward the average of the two faces' normals, reached on the edge itself. Convex and concave edges are both rounded. Borders of open meshes are not: they have no second face. Near a corner, the contributions of its edges combine *(formula left to the builder)*.

### Other maps

- **Occlusion** (red), **roughness** (green) and **metallic** (blue) share one PNG, as glTF allows. Occlusion combines ray-cast AO × `ao.strength`, creases and cavities. The AO cache (D74) is unchanged.
- **Emissive** holds color × strength, divided by the object's highest strength when it exceeds 1; that maximum is written with `KHR_materials_emissive_strength`.
- Base color is sRGB; the other maps except emissive are linear.
- **Only what is used is exported.** Uniform metallic and roughness with no occlusion become plain factors, with no texture. No relief and no rounded edge means no normal map. No emissive means no emissive map.

### Baking

`fm_paint` returns a set of maps (color, and optionally normal, occlusion-roughness-metallic, emissive) from one pass over the surface samples, cached together by object version. With `maps: "color"`, only the color is computed, by the current code path.

`pack_uvs {"detail": 1}` (D122) measures detail on the baked color. With `maps: "pbr"` it also counts the normal map, otherwise an engraved but plain-colored plate would lose its texels.

### Images as decals (stage 3)

A shape can be an `image` instead of an ellipse, polygon or stroke:

```json
{"image": {"path": "refs/logo.png", "size": [0.2, 0.1], "mode": "mask"},
 "height": -0.002, "bevel": 0.001}
```

- **`mode: "mask"`** (default): a black and white shape. The image's transparency is the shape if it has any, otherwise white is the shape; `invert` swaps them. The distance to the outline is computed from the pixels, with sub-pixel accuracy on antialiased borders, then everything works as for a vector shape: bevels, fill, material, `clip`.
- **`mode: "height"`**: a real height map. Mid-grey is the surface, white is `+height`, black is `−height`, transparent is neutral. Slopes come from the image, so `bevel` only fades the image's border, where a height that is not neutral would make a cliff. `smooth` (in pixels) blurs away 8-bit steps: 1 by default for 8-bit images, 0 for 16-bit ones.
- PNG and JPEG are read, 16-bit PNG at full precision (the current decoder reduces everything to 8 bits). Images larger than 1024 px on a side are reduced *(designer's call)*.
- The pixels are stored in the `.mfo` (see File format), so a scene does not depend on the source file.
- The response gives the share of the image inside the shape, so an agent notices a missing `invert`.

### Tools

| Tool | Change |
|---|---|
| `set_paint_mode` | `maps: "color" \| "pbr"` |
| `set_finish` | sections `surface` and `relief`; `edges.wear*`, `edges.round` |
| `set_palette_color` | `metallic`, `roughness`, `emissive`, `emissive_strength` |
| `paint_decal` | per shape: `height`, `bevel`, `bevel_curve`, material fields, optional `fill`; `image` in stage 3 |
| `render_texture` | channels `normal`, `height`, `roughness`, `metallic`, `occlusion`, `emissive` |
| `bake_texture` | lists the maps produced; warnings on relief too fine for the texture and on mirrored nodes |
| `export_glb`, `export_scene_glb` | list the textures written with their size; `tangents` defaults to automatic: written for meshes that have a normal map |
| `paint_material` | richer presets (stage 3) |

`get_palette`, `list_decals` and the tools that echo finishes report the new fields. The guide, `docs/MODELING.md`, `docs/TECHNICAL.md` and the README explain when to use relief and when to model.

**Presets (stage 3).** The six existing presets gain surface, relief, wear and rounding values. These have no effect with `maps: "color"`, so current results do not change. New presets: `bare_metal`, `worn_metal`, `varnished_wood` and `plastic` *(exact list: designer's call)*.

### Web preview

- It loads the same GLB as `export_glb`, tangents included, so it shows the real maps.
- **Environment.** Metals only look like metal if there is something to reflect. The panel offers a choice of environments for `pbr` objects (a studio and an outdoor sky, both generated in the page, no image to download), their rotation and their intensity. They are set on the materials of `pbr` objects only: `color` objects keep today's lighting, even when shown next to them *(designer's call)*. Defaults are tuned so that bare metal, varnished wood and matte stone all read well.
- **Map view.** New view modes show base color, normal, roughness, metallic, occlusion or emissive alone, unlit.
- **Occlusion.** Baked occlusion has an intensity setting. The screen-space AO covers the whole image and stays as it is; while it is on, baked occlusion is shown weaker by default so the two do not add up visibly.
- **Speed.** Several textures replace one. The preview may use maps reduced to 1024 px, with a panel option for full size. The builder measures first and only adds this if reloading is slower than the budget below.

### The agent's `render`

Objects with `maps: "pbr"` are shaded with their maps: relief from the normal map, specular highlights, and a simple procedural environment (sky, horizon, ground) blurred by roughness, so metal is recognizable. Orthographic views, perspective cameras and overlays work as before. It follows the maps as they arrive: materials in stage 1, relief in stage 2. Objects with `maps: "color"` go through the current shading unchanged. D51 becomes: the renderer samples the very maps that are exported.

### File format

Version 5. Versions 3 and 4 are converted when loaded, checkpoints included, with `maps: "color"`. `Finish`, `FinishOverride`, `PaintOp`, `Decal` and `DecalShape` all change, and the version 3 reader uses today's types for them, so it must also move to the frozen version 4 types.

*(Designer's call)* **The format changes once.** Stage 1 defines the whole version 5 layout, including what stages 2 and 3 store, so any stage can be released without another version. Image pixels are stored as grayscale PNG (8 or 16 bits) in a table of the object, outside undo snapshots and checkpoints; shapes refer to them by content hash, and images that neither the object, its checkpoints nor its undo history use are dropped when saving.

### Performance budget

On a recent laptop, release build, 1024², AO already cached: all maps under 2 s; `color` objects no slower than today. Preview reload after an edit, for one object at 1024²: under 3 s. These are targets, not measurements.

## Stages

Each stage is usable alone and ends with its tests and documentation.

1. **Materials.** The switch, `surface`, `wear`, palette and decal materials, occlusion, emissive, export, preview (environment, map view), materials in `render`, file format.
2. **Relief.** Height function, bevel curves, vector decals, pattern joints and grain, rounded edges, normal map, tangents, relief in `render`.
3. **Images and presets.** PNG decals, enriched and new presets.

## Testing

- **Unchanged by default:** with `maps: "color"`, baked textures, GLB and golden renders are byte-identical, tangents requested explicitly aside if their sign is corrected.
- **Bevels:** each curve at t = 0, 0.5 and 1; the slope of a linear bevel of 3 mm over 4 mm is about 37°; a `circ_out` disc with height and bevel equal to the radius matches a half-sphere's normals, up to the slope cap; an ellipse's bevel has the same width all around; two crossing strokes make no bump.
- **Normals:** flat surface → neutral map; a groove crossing a UV seam on a flat surface gives the same world-space normals on both sides, for islands of equal density and a bevel of at least 3 texels; a raised disc is lit on the side facing the light, whatever the rotation of its island; relief on a smooth cylinder; on a node scaled unevenly, the same normals as grooves modeled in the mesh.
- **Orientation:** the check described under Normal map, in the preview, plus one import in another engine or viewer before release.
- **Rounded edges:** on a cube, the two faces' world-space normals agree along their shared edge, and are untouched beyond the width.
- **Repainting:** a color keeps the metal and says so; a preset leaves nothing of the previous one; palette ↔ texture keeps each face's material.
- **Export:** maps appear only when used; uniform values become factors; metallic, roughness and occlusion are in the right channels; the glTF validator reports no error.
- **Images:** a drawn disc and the same disc as a PNG mask give close normals; an 8-bit gradient shows no steps; a 16-bit PNG keeps its precision.
- **Files:** version 3 and 4 scenes, with checkpoints, load and bake as before.
- **Golden images:** a crate with metal corners, rivets and an engraved plate, in `render` and as maps.

## Left to the builder

- Noise attenuation under a texel, mixing formulas for wear and occlusion, combining rounded edges at corners.
- Specular model and environment of `render`; preview environment details and default values.
- Preset values, tuned by eye on the reference assets.
- Exact voronoi distances for `cells` joints (today's border distance is approximate), provided joints and `gap_color` still coincide.
- Module layout, parallelization, PNG compression level, wording of tool descriptions, and entries in `docs/DECISIONS.md` from D129.

## Follow-ups (29 December)

Found while modeling a helmet, and approved by the owner. Where they differ from the text above, they win. No stored type changes.

- **Relief merges like color.** Within one drawing, shapes with the same `height` and the same `clip` form one relief, whatever their bevel, their curve and what is drawn between them; the largest rise wins. This replaces the rule on consecutive shapes under "Several shapes". Different heights, separate drawings and height maps still add up, and `paint_decal` warns when two heights of the same sign overlap only in part.
- **One symmetric drawing.** `paint_decal` takes `symmetric: "x" | "y" | "z"`, instead of `mirror`: the shapes describe one half, and those that end on the node's local plane are joined with their mirror image into one shape, so no ridge and no seam is left in the middle.
- **`mirror` keeps the drawings.** Each drawing gets its mirror image across the same plane, in color objects too, so painting and packing one half before mirroring it works as the guide says.
- **The border of the islands follows the resolution**, for `maps: "pbr"`: max(4, resolution / 256) when the resolution changes or pbr is turned on, unless another `padding_px` was given.
