# Hand-painted textures Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Texture-mode paint gains noise color ramps, procedural patterns, geometry-driven finishes (edge highlights, creases, AO, color variation), presets, and mask previews, for a stylized hand-painted look.

**Architecture:** New `PaintKind`s and a sparse `FinishOverride` per `PaintOp` live in `fm-scene::paint`; object-wide `Finish` defaults live in `PaintData`. `fm-paint` splits into focused modules (color, generators, edges, ao). Its bake first collects one surface sample per covered texel, then computes colors in parallel with `rayon`, applying the op color, then variation, AO, crease and highlight. New tools in `fm-tools::tools::paint` drive it.

**Tech Stack:** Rust (edition and toolchain from the workspace), glam, rayon (already a workspace dependency), serde/postcard, schemars.

**Spec:** `docs/superpowers/specs/2026-12-15-hand-painted-textures-design.md`

## Global Constraints

- CPU only, pure Rust, no new system dependencies; `rayon` may be added to `fm-paint` from the workspace.
- Deterministic: same scene + parameters give the same bytes on every platform (fixed sample patterns, integer hashing, no FMA-dependent intrinsics).
- Units: meters for sizes, 0-1 for strengths, degrees for angles, `"#RRGGBB"`/`"#RRGGBBAA"` for colors.
- Every new tool requires texture mode: `MODE_UNSUPPORTED` with the existing `TEXTURE_HINT` otherwise.
- Finish defaults have every strength at 0: scenes that never call the new tools bake exactly as before.
- `.mfo` `FORMAT_VERSION` becomes 3; v2 files are refused (as D53), not migrated.
- `docs/TOOLS.md` is generated (D69): regenerate with `FORGERON_MCP_BLESS=1`.
- Cargo needs `source ~/.cargo/env` first in this environment.
- **No commits.** The working tree holds the owner's uncommitted, unrelated changes (overlap rule). Leave everything uncommitted and stage nothing; the "checkpoint" steps below only run the tests.

## Review Focus

1. A scaled node (`scale` 2): the edge band and `width` stay in world meters, so the band covers the same world distance → test in Task 3.
2. Open meshes (a plane): boundary edges count as convex and get the highlight; a hidden back side does not crash AO → tests in Task 3 and Task 4.
3. Bad parameters: an empty or 9-color list, `width <= 0`, NaN or negative `scale`, an unknown preset or pattern → `INVALID_PARAMS`, nothing mutated → test in Task 5.
4. Undo after `set_finish` or `paint_material` restores the previous bake → test in Task 6.
5. Instances (two nodes sharing a mesh): an override on one node affects both and is reported as `affected_instances`; AO uses the mesh's first user (D46) → test in Task 6.

---

### Task 1: Data model and format v3

**Files:**
- Modify: `crates/fm-scene/src/paint.rs`
- Modify: `crates/fm-tools/src/store.rs:18` (`FORMAT_VERSION = 3`)
- Modify: every `PaintOp { .. }` literal (`crates/fm-tools/src/tools/paint.rs`, `crates/fm-paint/src/lib.rs` tests) to add `finish: FinishOverride::default()`

**Interfaces:**
- Produces (all `Debug, Clone, PartialEq, Serialize, Deserialize`; enums also `Copy, Eq, JsonSchema` with `rename_all = "snake_case"`):
  - `PaintKind::Ramp { colors: Vec<Rgba>, scale: f32, stretch: Vec3, warp: f32, seed: u32, space: PaintSpace }`
  - `PaintKind::Pattern { pattern: PatternKind, size: Vec2, gap: f32, gap_color: Rgba, colors: Vec<Rgba>, grain: f32, offset: Option<f32>, axis: Vec3, space: PaintSpace, seed: u32 }`
  - `enum PatternKind { Bricks, Tiles, Planks, Cells }`
  - `enum Falloff { Hard, Soft }` (default `Hard`)
  - `struct EdgeFinish { highlight: f32, highlight_tint: Rgba, width: f32, crease: f32, crease_tint: Rgba, angle: f32, irregularity: f32, falloff: Falloff }`
  - `struct AoFinish { strength: f32, radius: f32, tint: Rgba }`
  - `struct VariationFinish { hue: f32, value: f32, scale: f32 }`
  - `struct Finish { edges: EdgeFinish, ao: AoFinish, variation: VariationFinish }` with `Default` = highlight 0, highlight_tint `#FFF4E0`, width 0.03, crease 0, crease_tint `#4A4058`, angle 30, irregularity 0.3, falloff Hard; ao strength 0, radius 0.5, tint `#5A5A78`; variation hue 0, value 0, scale 1.0
  - `EdgeOverride`, `AoOverride`, `VariationOverride`: same fields as their finish, each `Option<T>`, `Default` = all `None`
  - `struct FinishOverride { edges: EdgeOverride, ao: AoOverride, variation: VariationOverride }` (`Default`)
  - `impl Finish { pub fn resolve(&self, o: &FinishOverride) -> Finish }` (set fields win)
  - `impl FinishOverride { pub fn merge(&mut self, newer: &FinishOverride); pub fn is_empty(&self) -> bool }`
  - `PaintOp` gains `pub finish: FinishOverride`; `PaintData` gains `pub finish: Finish`
  - `impl Rgba { pub fn mix(self, other: Rgba, t: f32) -> Rgba }` is NOT here; color math goes to Task 2

- [ ] **Step 1: Write the failing tests** in `crates/fm-scene/src/paint.rs` `mod tests`

```rust
#[test]
fn finish_resolve_and_merge() {
    let base = Finish::default();
    let mut o = FinishOverride::default();
    assert!(o.is_empty());
    assert_eq!(base.resolve(&o), base);
    o.edges.highlight = Some(0.6);
    let r = base.resolve(&o);
    assert_eq!(r.edges.highlight, 0.6);
    assert_eq!(r.edges.width, 0.03); // unset field follows defaults
    let mut newer = FinishOverride::default();
    newer.edges.width = Some(0.05);
    o.merge(&newer);
    assert_eq!(o.edges.highlight, Some(0.6));
    assert_eq!(o.edges.width, Some(0.05));
    assert!(!o.is_empty());
}
```

- [ ] **Step 2: Run** `cargo test -p fm-scene finish_resolve_and_merge` → FAIL (types missing).
- [ ] **Step 3: Implement** the types above. Write the three `*Override` structs and their resolve/merge with a small `macro_rules!` that, given the field list, emits both the override struct and the field-by-field resolve/merge. Then fix every `PaintOp` literal and bump `FORMAT_VERSION` to 3.
- [ ] **Step 4: Run** `cargo test --workspace` → all pass (including `texture_paint_persists`).

---

### Task 2: Color math and generators

**Files:**
- Create: `crates/fm-paint/src/color.rs`, `crates/fm-paint/src/generators.rs`
- Modify: `crates/fm-paint/src/lib.rs` (`Evaluator::color` signature, `face_colors`)

**Interfaces:**
- Consumes: Task 1 kinds.
- Produces:
  - `color::mix(a: Rgba, b: Rgba, t: f32) -> Rgba` (sRGB byte lerp, alpha too; replaces `lerp_color`)
  - `color::multiply(a: Rgba, b: Rgba) -> Rgba` (channel × channel / 255, alpha from `a`)
  - `color::shift(c: Rgba, hue_deg: f32, value: f32) -> Rgba` (HSV: hue rotated by `hue_deg`, V multiplied by `value`, clamped)
  - `color::ramp(stops: &[Rgba], t: f32) -> Rgba` (evenly spaced stops, `t` clamped)
  - `generators::ramp_color(colors, scale, stretch, warp, seed, q: Vec3) -> Rgba`; `q` is the point in the op's space
  - `generators::pattern_color(kind: &PaintKind /* Pattern */, q: Vec3, n: Vec3) -> Rgba`; `n` is the face normal in the same space
  - `Evaluator::color(&self, slot: Option<u16>, p: Vec3, n: Vec3) -> Rgba` (`p`, `n` local; new kinds transform them by `space`: `Local` = as is, `World` = through `self.world[i]`)
  - `fbm` moves to `generators.rs` and is re-exported from `lib.rs` (its existing test stays valid)

Decisions the implementer cannot infer:
- Ramp: `q' = q / (scale * stretch)`; warp adds `warp * (fbm3(q') * 2 - 1)` with three seeds offset by 101, 211 and 307; `t = clamp((fbm(q', seed) - 0.5) * 2.2 + 0.5, 0, 1)`; color is `ramp(colors, t)`.
- Pattern projection: the dominant axis of `n` picks the plane (X → (z, y), Y → (x, z), Z → (x, y)). The plane axis closer to `axis` becomes u, so cells are long along `axis`.
- Bricks: rows of height `size.y`, cells `size.x` wide, odd rows shifted by `offset.unwrap_or(0.5) * size.x`. Tiles: the same with offset 0. Planks: each row shifted by `hash01(row, seed) * size.x` (offset ignored). Cells: 2D Voronoi with spacing `size.x`. The gap is where the distance to the cell border is under `gap / 2`, or `(F2 - F1) / 2 < gap / 2` for Voronoi; there the color is `gap_color`.
- Cell color: `ramp(colors, hash01(cell_id, seed))`. Then grain: `shift(c, 0, 1 + grain * (fbm(q / g) * 2 - 1))` with `g = min(size) / 4`. For planks the grain is stretched 6× along u.
- `hash01` uses integer hashing only (reuse the `value_noise` hash).

- [ ] **Step 1: Write failing tests** in `generators.rs`

```rust
#[test] fn ramp_reaches_both_ends_and_is_deterministic() {
    let c = vec![Rgba([0,0,0,255]), Rgba([255,255,255,255])];
    let mut lo = 255u8; let mut hi = 0u8;
    for i in 0..2000 { let q = Vec3::new(i as f32 * 0.173, i as f32 * 0.071, 0.3);
        let a = ramp_color(&c, 0.5, Vec3::ONE, 0.3, 9, q);
        assert_eq!(a, ramp_color(&c, 0.5, Vec3::ONE, 0.3, 9, q));
        lo = lo.min(a.0[0]); hi = hi.max(a.0[0]); }
    assert!(lo < 40 && hi > 215, "{lo} {hi}");
}
#[test] fn bricks_have_gaps_and_distinct_cells() {
    // size [0.4, 0.2], gap 0.02, gap_color red, colors [grey, white], grain 0; face normal +Z
    // a point at y = 0.2 (row border) is red; points at the centers of (0,0) and (1,0)
    // are never red, and across 20 cells at least 2 distinct colors appear
}
#[test] fn planks_run_along_axis() {
    // axis X, size [1.2, 0.15]: moving 0.5 m along x inside a plank keeps the same cell
    // color with grain 0; moving 0.15 m along y changes the cell
}
#[test] fn color_shift_rotates_hue() { assert_eq!(shift(Rgba([255,0,0,255]), 120.0, 1.0), Rgba([0,255,0,255])); }
```

- [ ] **Step 2: Run** `cargo test -p fm-paint` → FAIL.
- [ ] **Step 3: Implement** the modules; update `Evaluator::color` callers (`bake`, `face_colors`) to pass the face normal (`mesh.face_normal(face)`).
- [ ] **Step 4: Run** `cargo test -p fm-paint && cargo test --workspace` → PASS.

---

### Task 3: Bake pipeline, variation and edges

**Files:**
- Create: `crates/fm-paint/src/edges.rs`, `crates/fm-paint/src/finish.rs`
- Modify: `crates/fm-paint/src/lib.rs` (bake), `crates/fm-paint/Cargo.toml` (`rayon.workspace = true`)

**Interfaces:**
- Consumes: Tasks 1-2.
- Produces:
  - `pub enum Channel { Color, Edges, Ao }`
  - `pub fn bake_channel(o: &Object, res: u32, padding: u32, channel: Channel) -> (Texture, BakeStats)`; `bake(o, res, padding)` becomes `bake_channel(.., Channel::Color)`
  - `BakeStats` gains `thin_edge_nodes: Vec<String>` (nodes with a face whose band is under 1.5 texels)
  - `edges::FaceEdges::new(mesh: &Mesh) -> FaceEdges`; `FaceEdges::of(face: FaceId) -> &[FaceEdge]` where `FaceEdge { a: Vec3, b: Vec3, dihedral_deg: f32, convex: bool, forced: bool, both_smooth: bool }`. `forced` means sharp or boundary.
  - `FaceEdge::qualifies(&self, angle: f32) -> bool` = `forced || (dihedral_deg > angle && !both_smooth)`
  - `edges::masks(edges: &[FaceEdge], fin: &EdgeFinish, world: Mat4, p_local: Vec3) -> (f32 /*highlight*/, f32 /*crease*/)`
  - `finish::apply(c: Rgba, fin: &Finish, p_world: Vec3, highlight: f32, crease: f32, occlusion: f32) -> Rgba`
  - `pub fn thin_edge_nodes(o: &Object) -> Vec<String>` (also used by tools)

Decisions:
- Bake is two passes. First, rasterize as today into `Vec<Sample { index: u32, mesh: MeshId, face: FaceId, local: Vec3 }>`, with the last write per texel winning, as now. Then compute colors with `par_iter`, write them, and dilate. Coverage stats are unchanged.
- Convex: the neighbor's centroid lies behind the face's plane. Dihedral: the angle between face normals, in degrees. Edge distances are computed in world space through the op's world matrix (`Evaluator.world`), so `width` is in meters on scaled nodes.
- Mask per edge: `w = width * (1 - irregularity * fbm(p_world / (width * 3), 17))`, `d` = distance to the segment. Hard falloff: `1 - smoothstep(0.85w, w, d)`. Soft falloff: `1 - smoothstep(0, w, d)`. Take the max over convex edges (highlight) and over concave edges (crease).
- `finish::apply` order and formulas: variation `n = fbm(p_world / scale, 23)`, `c = shift(c, hue * (2n - 1), 1 + value * (2n - 1))`. Then `c = mix(c, multiply(c, ao.tint), ao.strength * occlusion)`. Then `c = mix(c, multiply(c, crease_tint), crease * crease_mask)`. Then `c = mix(c, highlight_tint, 0.7 * highlight * highlight_mask)`. Alpha is kept.
- Skip the edge and variation math entirely when the resolved strengths are 0 (defaults stay byte-identical and fast).
- Channel `Edges`: grey 128, mixed toward white by the highlight mask and toward black by the crease mask, ignoring strengths except that an edge counts only if its face's highlight or crease is above 0. Channel `Ao`: `255 * (1 - occlusion)`, with 255 where AO is off.
- Thin band: texel density of a face = `res * sqrt(uv_area / world_area)` texels per meter. A face with highlight or crease above 0 and `width * density < 1.5` lists its node.

- [ ] **Step 1: Write failing tests** in `crates/fm-paint/src/lib.rs` `mod tests` (helper: a unit cube with simple per-face UVs from the existing `object_with_plane` pattern, extended to a box with xatlas-free planar UVs per face)

```rust
#[test] fn defaults_bake_like_before() { /* finish = Finish::default() vs one with every strength 0 but other fields changed: identical bytes */ }
#[test] fn cube_edges_highlight_band_only() {
    // fill #808080, edges.highlight 1, width 0.1, falloff hard
    // texel at 0.02 m from an edge: brighter than #808080; face center: exactly #808080
    // texel at 0.15 m from every edge: exactly #808080
}
#[test] fn concave_edge_gets_crease() { /* L-shape (two boxes joined): inner edge texel darker, outer convex edge brighter */ }
#[test] fn smooth_pair_edges_ignored_unless_sharp() { /* 8-segment cylinder, all faces smooth: no texel changes; mark one edge sharp: its band appears */ }
#[test] fn band_width_is_world_meters_on_scaled_node() { /* node scale 2: band ends at 0.1 m world, i.e. 0.05 local */ }
#[test] fn plane_boundary_counts_as_convex() { /* single plane: border texels brightened */ }
#[test] fn thin_band_is_reported() { /* res 64, width 0.005 on a 2 m cube: thin_edge_nodes == [root name] */ }
```

- [ ] **Step 2: Run** `cargo test -p fm-paint` → FAIL.
- [ ] **Step 3: Implement** `edges.rs`, `finish.rs`, the two-pass `bake_channel` (the occlusion input is 0 until Task 4), and `thin_edge_nodes`.
- [ ] **Step 4: Run** `cargo test --workspace` → PASS (m5 GLB/render equality included).

---

### Task 4: Ambient occlusion

**Files:**
- Create: `crates/fm-paint/src/ao.rs`
- Modify: `crates/fm-scene/src/object.rs` (`ao_cache` field next to `bake_cache`), `crates/fm-paint/src/lib.rs` (feed occlusion)

**Interfaces:**
- Consumes: Task 3 `Sample`, `bake_channel`.
- Produces:
  - `Object.ao_cache: Arc<Mutex<Option<(u64, Arc<Vec<f32>>)>>>` (`#[serde(skip)]`, `Default`)
  - `ao::Bvh::new(tris: Vec<[Vec3; 3]>) -> Bvh`; `Bvh::occluded(&self, origin: Vec3, dir: Vec3, max_t: f32) -> Option<f32>`
  - `ao::occlusion(o: &Object, samples: &[Sample], res: u32) -> Arc<Vec<f32>>`: per texel index, NaN where not computed. It reads and writes the cache.

Decisions:
- Triangles are those of every node with a mesh, in world space. A sample on mesh M uses M's first user's world matrix (D46).
- 32 directions: a fixed cosine-weighted Fibonacci hemisphere, rotated into a frame from the world face normal (build the frame deterministically from the normal alone). The origin is offset by `normal * 1e-4 * object_diagonal`. Each hit at distance `t ≤ radius` adds `1 - t / radius`; occlusion is that sum divided by 32.
- Only samples whose resolved `ao.strength > 0` are computed.
- Cache key: a `std::hash::DefaultHasher` over resolution, every mesh's vertex positions (as bits), face vertex lists and UVs, each node's world matrix and mesh, and the resolved AO radius of each face that has AO. Paint colors are not part of the key.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn inner_corner_darker_than_open_face() { /* L-shape, ao strength 1 radius 0.5: texel 0.05 m from the inner corner darker than the face center far from it */ }
#[test] fn ao_is_deterministic_and_cached() { /* two bakes give identical bytes; after a repaint (new op, same geometry) the cache key is unchanged (assert the same Arc via Arc::ptr_eq) */ }
#[test] fn open_plane_ao_does_not_panic() { /* single plane, ao on: fully unoccluded (= fill color) */ }
#[test] #[ignore] fn bake_budget() { /* 1024² crate, edges + variation < 1 s; with AO first bake < 3 s (release build); prints times */ }
```

- [ ] **Step 2: Run** `cargo test -p fm-paint` → FAIL.
- [ ] **Step 3: Implement** a BVH (median split on the longest axis, leaves of at most 4 triangles), Möller-Trumbore intersection, `occlusion`, and the cache.
- [ ] **Step 4: Run** `cargo test --workspace` and `cargo test -p fm-paint --release -- --ignored bake_budget --nocapture` → PASS within budget. If AO misses 3 s, compute it at half resolution and upsample bilinearly (spec allows), and record that in D-notes (Task 8).

---

### Task 5: Tools `paint_ramp`, `paint_pattern`, finish inheritance

**Files:**
- Modify: `crates/fm-tools/src/tools/paint.rs`
- Create: `crates/fm-tools/tests/m8_hand_painted.rs`

**Interfaces:**
- Consumes: Tasks 1-2.
- Produces:
  - `fn assign_op(o: &mut Object, node: NodeId, faces: &BTreeSet<u32>, op: PaintOp) -> ToolResult<Vec<String>>`: groups faces by the finish override of their current op, pushes one copy of `op` per distinct override, assigns the faces, and returns `affected_instances`. All texture-mode paint paths use it (`paint_flat` texture branch, gradient, noise, ramp, pattern); `clear_paint` keeps `assign(.., None)`.
  - `fn parse_colors(v: &[String], field: &str) -> ToolResult<Vec<Rgba>>` (1-8 entries for patterns, 2-8 for ramps)
  - `PaintRampParams { object, node?, selector, colors: Vec<String>, scale: f32, stretch?: [f32; 3], warp?: f32, seed?: u32, space?: PaintSpace /* default Local */ }`
  - `PaintPatternParams { object, node?, selector, pattern: PatternKind, size: [f32; 2], gap?: f32 /* 0.02 */, gap_color?: String /* default: first color with value × 0.45 */, colors: Vec<String>, grain?: f32 /* 0.15 */, offset?: f32, axis?: AxisParam /* "x" */, space?: PaintSpace /* Local */, seed?: u32 }`
  - Tool specs `paint_ramp`, `paint_pattern` in the "paint" category, `Mutate`, with one example each in the description (style of `paint_noise`).

Note: `PaintSpace`'s serde default is `World` (the gradient's). The new params need `#[serde(default = "local_space")]`.

- [ ] **Step 1: Write failing tests** in `m8_hand_painted.rs` (reuse `common::build_house`, unwrap via `unwrap_uvs` as m5 does, then `set_paint_mode` texture)

```rust
#[test] fn ramp_and_pattern_paint_faces() { /* paint_pattern bricks on walls: response faces_painted > 0; baked_face_colors differ between two wall faces' cells (sample several texels) */ }
#[test] fn repaint_keeps_finish_override() { /* set_finish on roof (Task 6 tool not yet there: set the override through engine.mutate directly), then paint_faces roof red: roof op still has the override; an extrude of a roof face keeps it */ }
#[test] fn bad_params_are_rejected_without_mutation() {
    // colors [] / 9 colors, scale 0, scale NaN via -1, size [0,1], unknown pattern "hexes"
    // each → ErrorCode::InvalidParams; object version unchanged
}
#[test] fn new_tools_need_texture_mode() { /* palette-mode object → ModeUnsupported */ }
```

- [ ] **Step 2: Run** `cargo test -p fm-tools --test m8_hand_painted` → FAIL.
- [ ] **Step 3: Implement** `assign_op`, the two tools, and their registration in `tools()`.
- [ ] **Step 4: Run** `cargo test --workspace` → PASS except `docs` (TOOLS.md out of date, fixed in Task 8). Run `FORGERON_MCP_BLESS=1 cargo test -p fm-tools docs` now if that test blocks the run.

---

### Task 6: `set_finish`, warnings, mask previews

**Files:**
- Modify: `crates/fm-tools/src/tools/paint.rs`, `crates/fm-tools/tests/m8_hand_painted.rs`

**Interfaces:**
- Consumes: Tasks 1, 3, 4, 5 (`assign_op` grouping logic reused to split ops when attaching overrides).
- Produces:
  - `SetFinishParams { object, node?, selector?, edges?: EdgesParam, ao?: AoParam, variation?: VariationParam, reset?: bool }`; `EdgesParam`/`AoParam`/`VariationParam` mirror the override structs with colors as `Option<String>` and `deny_unknown_fields`
  - Behavior: with neither `node` nor `selector`, merge into `PaintData.finish` (the object defaults); `reset` restores `Finish::default()`. With `node` and/or `selector` (selector default `All`), every selected face's op is duplicated with `override.merge(new)` and the faces reassigned. `reset` clears their overrides.
  - Validation: strengths in 0-1, `width` > 0 and ≤ 1, `radius` > 0 and ≤ 10, `angle` in 0-180, `hue` in 0-180, `scale` > 0; otherwise `INVALID_PARAMS`.
  - Response: `faces` (count, when scoped), `finish` (the resolved finish of the object defaults, or of the first selected face), `affected_instances`, and `warnings` (`["edge band under 1.5 texels on nodes: ..."]` from `thin_edge_nodes`).
  - `RenderTextureParams` gains `channel?: Channel` (`"color"` default, `"edges"`, `"ao"`; `Channel` derives `Deserialize, JsonSchema`). A channel other than color in palette mode → `MODE_UNSUPPORTED`.
  - `bake_texture` adds `warnings` when `thin_edge_nodes` is non-empty.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn set_finish_defaults_and_overrides() {
    // object defaults edges.highlight 0.5 → every face edge brighter in render_texture channel color
    // node "house" + selector roof: override crease 0.8; then object-level highlight 0.2 still reaches roof (sparse)
    // reset on roof → roof back to object defaults
}
#[test] fn undo_restores_previous_bake() { /* bake bytes before set_finish == bytes after undo */ }
#[test] fn instances_share_overrides() { /* duplicate as instance (instance tool from M2), set_finish on one node: affected_instances lists the other */ }
#[test] fn mask_channels_render() { /* render_texture channel "edges" and "ao" return an image; palette mode + channel edges → ModeUnsupported */ }
#[test] fn thin_band_warning() { /* resolution 64, width 0.005 → warnings non-empty in set_finish and bake_texture */ }
```

- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** `cargo test --workspace` → PASS (docs aside).

---

### Task 7: `paint_material` presets

**Files:**
- Create: `crates/fm-tools/src/tools/presets.rs` (preset table, pure functions; `mod presets;` in `tools/mod.rs`)
- Modify: `crates/fm-tools/src/tools/paint.rs` (tool), `crates/fm-tools/tests/m8_hand_painted.rs`

**Interfaces:**
- Consumes: Tasks 5-6 (`assign_op`, override merge).
- Produces:
  - `presets::expand(preset: &str, base: Option<Rgba>, scale: f32, seed: u32) -> ToolResult<(PaintKind, FinishOverride)>`
  - `presets::NAMES: &[&str] = &["wood_planks", "stone_bricks", "rough_stone", "roof_tiles", "painted_metal", "fabric"]`
  - `PaintMaterialParams { object, node?, selector, preset: String, base?: String, scale?: f32 /* 1, a multiplier of the preset sizes */, seed?: u32 }`
  - The tool assigns the op, merges its override into the faces' existing override (preset fields win), and echoes `{"operation": {...the kind as tool-style JSON...}, "finish": {...the override's set fields...}}` plus `warnings`.

Starting values. These are tuning, so the implementer may adjust them after looking at renders:

| preset | kind | default base | key params (× scale) | finish override |
|---|---|---|---|---|
| wood_planks | Pattern planks | #8B5A2B | size [1.2, 0.15], gap 0.008, grain 0.35, axis x | edges highlight 0.5 width 0.02 crease 0.4 irregularity 0.4; ao 0.5 r 0.4; variation hue 6 value 0.08 scale 1.5 |
| stone_bricks | Pattern bricks | #8A8478 | size [0.4, 0.2], gap 0.02, grain 0.2 | edges 0.45 w 0.025 crease 0.5 irr 0.5; ao 0.6 r 0.5 |
| rough_stone | Ramp | #7A7268 | scale 0.4, warp 0.4 | edges 0.6 w 0.04 irr 0.6; ao 0.6 r 0.5; variation hue 8 value 0.1 |
| roof_tiles | Pattern bricks | #9C4A32 | size [0.3, 0.2], gap 0.015, grain 0.2 | edges 0.4 w 0.02 crease 0.5; ao 0.5 r 0.3 |
| painted_metal | Ramp | #5B6E7A | scale 0.8, warp 0.1 | edges 0.7 w 0.015 irr 0.7 tint #D8DDE0; ao 0.4 r 0.3 |
| fabric | Ramp | #6B4C7A | scale 0.05, stretch [1, 4, 1] | edges 0.15 w 0.03 falloff soft; ao 0.5 r 0.3 |

Colors derive from `base`: patterns `[shift(base, -4, 0.85), base, shift(base, 5, 1.12)]`, gap `shift(base, 0, 0.45)`; ramps `[shift(base, -10, 0.7), base, shift(base, 8, 1.2)]`. The cool-to-warm hue shift is what makes it read as hand-painted.

- [ ] **Step 1: Write failing tests**: each name in `NAMES` expands without error and its colors are derived from a custom base. `paint_material` on the house's walls echoes its operation and finish. An unknown preset → `INVALID_PARAMS` whose message lists `NAMES`. After `paint_material`, an object-level `set_finish` on a field the preset left unset (e.g. `variation.value` for stone_bricks) still applies.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** `cargo test --workspace` → PASS (docs aside).

---

### Task 8: Golden, docs, final checks

**Files:**
- Modify: `crates/fm-tools/tests/m8_hand_painted.rs` (golden), `crates/fm-tools/tests/common/mod.rs` (`check_golden` helper copied from `crates/fm-render/tests/golden.rs::check`, same tolerance)
- Create: `crates/fm-tools/tests/golden/hand_painted_crate.png` (blessed)
- Modify: `docs/DECISIONS.md` (new `## M8` section, D70+), `docs/TOOLS.md` (regenerated), `README.md` status line (mention hand-painted finishes and presets), and the `set_paint_mode` description, which should list the new texture-mode tools

- [ ] **Step 1:** Golden test `hand_painted_crate_golden`: a box crate, unwrapped, `paint_material wood_planks` on all faces and `stone_bricks` on the bottom; `render` of the six views (`render` tool image) compared with `check_golden`. Run once with `FORGERON_MCP_BLESS=1`, then **look at the PNG** (Read it). It must read as hand-painted: visible planks, light edges, darker creases and corners. Tune the preset values if it does not, then re-bless.
- [ ] **Step 2:** Add D70+ to DECISIONS.md: data model (sparse overrides on ops, repaint inheritance), edge qualification, bake order and formulas, AO (BVH, 32 directions, cache key), patterns (projection), presets, format v3, and any budget fallback.
- [ ] **Step 3:** `FORGERON_MCP_BLESS=1 cargo test -p fm-tools docs`, then `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` → all clean and green.
