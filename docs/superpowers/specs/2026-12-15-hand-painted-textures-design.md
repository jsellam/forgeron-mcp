# Hand-painted textures: design

Status: draft, awaiting the owner's approval. Date: 2026-12-15.

## Intent

Forgeron MCP paint today yields flat-looking assets. Palette mode is one flat color per face; texture mode adds a linear gradient and a brightness-only noise, and a face shows exactly one of them (D45). The owner wants **more detailed textures in a stylized, hand-painted look**, the kind seen on low-poly game assets: hue-shifted color variation, simple painted patterns (planks, bricks, stones), darkened recesses and **strongly marked edges**.

The assets end up in engines that **light the scene themselves** (owner's decision). The texture therefore carries color, pattern and occlusion-like shading, never a directional light.

The users are LLM agents. They cannot paint strokes by hand, but they handle parametric calls well. Success means: an agent turns an untextured, unwrapped crate, house or rock into a convincing hand-painted asset in **3-4 tool calls**, and can check the result with the existing renders.

## Goals

1. Richer **generators** (new texture-mode paint operations): color ramps driven by noise, and procedural patterns (bricks/tiles, planks, Voronoi stones/cells) with per-cell color variation.
2. **Finishes** applied over every operation at bake time, computed from geometry: edge highlights on convex edges, crease darkening on concave edges, ambient occlusion, and low-frequency color variation.
3. Edges that read clearly in the hand-painted way: a lighter, warm-tinted band along convex edges, with an optional irregular (chipped, brushed) border, and a darker line in creases.
4. **Presets**: one call that applies a named material (e.g. wood planks, stone bricks) as a pattern operation plus suitable finishes.
5. Renders and exports keep matching (D51): everything goes through the existing bake.

## Non-goals

- PBR channels (normal, roughness, metallic maps) and unlit export. The export stays one base color texture on a lit material.
- A general layer stack with arbitrary masks and blend modes (approach A below). The design must not prevent it later.
- Image import, decals, hand-drawn strokes.
- Palette mode features. Everything here needs texture mode, like gradients and noise do today.
- Light baked into the texture (top light, directional shading).

## Anti-goals

- Painted lighting that fights the engine's lighting: finishes stay occlusion-like (they darken recesses and lighten exposed edges) and are subtle by default.
- Non-deterministic output: same scene and parameters give the same texture on every platform (as D50).
- A bake so slow that agents stop iterating: see the performance budget.
- Parameters an agent cannot reason about: units are meters and 0-1 strengths, as in the existing tools.

## Constraints

- CPU only, pure Rust, no new system dependencies. `rayon` is already a workspace dependency and may be used.
- Paint lives on faces (D45): modeling operations already carry `Face::paint` to split and derived faces, and that must keep working.
- Texture resolution 64-4096, default 512; textures are baked through the UVs with dilation padding (D48) and cached by object version.
- The `.mfo` format gains fields, so its version goes from 2 to 3.
- `docs/TOOLS.md` is generated and checked (D69); new tools need descriptions and examples.

## Approaches

- **A. Full layer stack** (texturing-software model). Each face points to a material made of layers, each with a generator, a mask, a blend mode and an opacity. It is the most general, but it is the largest change (D45 replaced, new format), and agents compose 5-6 blind layers poorly, so presets would be needed on top anyway.
- **B. Richer operations + finishes** (chosen by the owner). D45 stays: a face still shows one operation, but operations gain new kinds (ramps, patterns), and geometry-driven finishes are applied over the result at bake time. It covers most of the hand-painted look at medium cost and is natural for agents (two calls for a convincing wall). Masks limited to a region (moss only on top faces) are out of reach; if they become necessary, B's operations become A's generators and its finishes become A's masks.
- **C. One parametric "stylized material" per face.** It is the simplest to call, but it is rigid: every new effect is one more parameter and one more format change.

## Design

### Data model (`fm-scene::paint`)

- `PaintKind` gains:
  - **`Ramp`**: noise (the existing `fbm`, optionally with domain warp) mapped through a list of 2-8 color stops. Parameters: `colors`, `scale` (m), `stretch` ([x, y, z] multipliers, so grain can be elongated along an axis), `warp` (0-1), `seed`.
  - **`Pattern`**: `pattern` (bricks, tiles, planks, cells), dimensions in meters (brick/tile/plank size, row offset, gap width), `gap_color`, `colors` (a ramp each cell picks from by hashing its cell id, so cells differ), `inner` (optional per-cell ramp noise for grain or speckle), `seed`.
  - `Noise` stays as it is, for compatibility.
- **Space** *(designer's call)*: `Ramp` and `Pattern` take a `space` (`PaintSpace`), **default `local`**: the node's own axes, so planks and bricks stick to the part when it is moved or rotated, and `stretch` and `axis` are read in those axes. `world` (through the op's node, as D46) is there for patterns that must line up across several nodes, such as a wall built from several parts. The existing `Noise` and `Gradient` keep their current behavior.
- Pattern projection: each face is projected on the plane of its dominant normal axis, in the chosen space. With flat low-poly faces this keeps the pattern continuous across a face and coherent between faces that share an orientation. The builder may switch to blended triplanar if the seams between orientations look wrong.
- **Finishes**: `PaintData.finish: Finish` holds the object defaults (every field set); `PaintOp.finish: FinishOverride` overrides them for the faces using that operation. *(Designer's call)* An override is **sparse**: every field is optional, and an unset field follows the object defaults. So "turn edge highlights down everywhere" still reaches faces painted by a preset, unless that preset set the very field. Since finishes ride on operations, they follow faces through modeling the same way paint does (D45), with no group bookkeeping. `Finish` contains:
  - `edges`: `highlight` (0-1), `highlight_tint` (color, default a warm off-white), `width` (m), `crease` (0-1, dark line in concave edges), `crease_tint`, `angle` (degrees: the minimum dihedral angle for an edge to count, default 30), `irregularity` (0-1: noise-modulated band width for a chipped, brushed look), `falloff` (`hard` for a painted stroke, `soft` for a gradient).
  - `ao`: `strength` (0-1), `radius` (m), `tint` (default a cool dark tint, as hand-painted shadows are usually bluish rather than grey).
  - `variation`: `hue` (degrees), `value` (0-1), `scale` (m): low-frequency world-space color drift.
  - Defaults are all strengths 0, so existing scenes bake exactly as before.
- **Repainting keeps finishes** *(designer's call)*: when any paint tool assigns a new operation to faces, each face keeps the finish override of the operation it had. If the selected faces had different overrides, the new operation is split into one copy per override. Agents expect "repaint the roof red" to keep the roof's edges. `clear_paint` drops the override with the paint. `paint_material` replaces only the fields its preset sets.

### Edges (the owner's emphasis)

- **Which edges** *(designer's call)*: an edge counts when it is flagged `sharp`, or when its dihedral angle is above `angle` **and at least one of its two faces is flat-shaded**. An edge between two smooth faces that is not sharp never counts, whatever its angle, so an 8-segment smooth cylinder gets no stripe on every facet, while a flat-shaded (faceted) one does, which suits that look. Convex edges get the highlight; concave edges get the crease. Boundary edges of open meshes count as convex. No new edge flag: `sharp` already means "this is a hard edge" for shading, and a hard edge is what gets a highlight; to keep an edge unmarked, an agent shades both faces smooth or lowers the strengths on those faces with an override.
- **Band**: for a texel on face F, the distance (in meters, in the face plane) to each of F's own qualifying edges gives a mask: 1 at the edge and 0 at `width`, shaped by `falloff`. `irregularity` perturbs `width` with noise along the edge, so the band reads as a brush stroke or chipped paint instead of a ruler line. Only F's own edges are considered: at the band widths that make sense on low-poly faces, a band never needs to cross into a neighbor face it does not border.
- **Color**: the highlight mixes the base color toward `highlight_tint` (and lightens it) by `highlight × mask`; the crease mixes toward `crease_tint`. Both are computed in 3D, so they are continuous across UV seams.
- **Texel density warning**: when `width` is under about 1.5 texels at the face's texel density, the paint and bake responses include a warning naming the faces or nodes, so the agent can raise the resolution or widen the band.

### Ambient occlusion

- Per texel: rays over the hemisphere of the face normal from the texel's surface point, against every triangle of the object in world space (all nodes, so contact shadows between parts appear), limited to `radius`. Sample directions come from a fixed pattern, so the result is deterministic.
- AO depends only on geometry, so it is **cached separately, keyed by geometry and not by paint**: repainting does not recompute it. A bounding volume hierarchy (BVH) and `rayon` keep it within budget.
- AO is per object: other objects in the scene are not taken into account.

### Bake order

Per texel: evaluate the face's operation (existing or new kind), then color variation, then AO (multiply toward `ao.tint`), then crease, then edge highlight (last, so highlights stay readable over AO). Then dilation as today.

### Tools (`fm-tools::tools::paint`)

- `paint_ramp {object, node, selector, colors, scale, stretch?, warp?, seed?}`.
- `paint_pattern {object, node, selector, pattern, size, gap, gap_color, colors, inner?, offset?, axis?, seed?}`; `axis` orients planks.
- `set_finish {object, node?, selector?, edges?, ao?, variation?}`. With neither `node` nor `selector` it sets the object defaults; with `node` alone it overrides every face of that node *(designer's call: an agent naming a node expects only that node to change)*. With a selector, it gives the selected faces an override: their operation is duplicated with the override attached and the faces are reassigned (unused operations are already garbage-collected). Partial updates: omitted fields keep their current values.
- `paint_material {object, node, selector, preset, base?, scale?, seed?}`. The first presets are `wood_planks`, `stone_bricks`, `rough_stone`, `roof_tiles`, `painted_metal` and `fabric`. Each preset is a pattern or ramp operation plus a finish override, with colors derived from `base`. The tool description lists the presets, and the response echoes the expanded parameters so the agent can fine-tune them with the lower-level tools.
- `render_texture` gains `channel: "color" | "edges" | "ao"`, so an agent can check the masks on their own.
- All of them require texture mode (`MODE_UNSUPPORTED` in palette mode, with the existing hint about UVs).

### Persistence and history

- `.mfo` format version 3. The project has not been published yet (D68), so as with D53, version 2 files are reported and skipped rather than migrated. *(Builder's call, to confirm with the owner if any v2 scenes matter.)*
- Finishes and new operations are part of `ObjectState`, so undo, redo and checkpoints cover them with no extra work.

### Performance budget

- 1024² bake with edges and variation: under 1 s on a recent laptop.
- AO at 1024² with 32 rays per texel: under 3 s the first time, and free afterwards until the geometry changes.
- If the budget cannot be met, compute AO at half resolution and upsample (builder's choice).

## Testing

- Unit: determinism of ramps, patterns and AO (same input gives the same bytes); edge mask on a cube (texel on an edge brightened, face center untouched, band width as specified); crease on an L-shape inner edge; AO darker in an inner corner than on an open face; a v2 bake is byte-identical when finishes are at their defaults.
- Tools: scenario tests in the style of `m5_paint.rs`: presets on a crate, `set_finish` override on a selection that survives an extrude, warnings for thin bands.
- Golden render of a reference asset (crate with planks and edges) next to the existing goldens.
- The existing renderer-vs-GLB test (D51) keeps passing.

## Left to the builder

- Exact noise and pattern math, the color-space for hue shifts and mixing (e.g. a perceptual space versus HSV), default tints, preset parameter values.
- BVH construction, AO sampling pattern and ray count, and parallelization.
- Whether patterns use dominant-axis or blended triplanar projection (see above).
- Wording of tool descriptions; new entries in `docs/DECISIONS.md` (D70 onward) for the choices made.
