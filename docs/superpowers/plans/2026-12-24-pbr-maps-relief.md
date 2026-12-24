# PBR maps and relief Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Objects can opt in to full glTF materials (normal, occlusion, roughness, metallic, emissive), with relief drawn by patterns, decals and PNG images, shown correctly in the preview and in `render`.

**Architecture:** Material and relief settings are new sections of the existing `Finish`; a per-object `maps` switch selects the current color-only bake or a new `MapSet` bake. Relief is one height function over the surface, evaluated in mesh-local space; its slope tilts the normal, which is encoded with the same tangents the GLB exports. Export, `render` and the preview all read the same `MapSet`.

**Tech Stack:** Rust 2024, glam, rayon, postcard, png, bevy_mikktspace 1.0, three.js 0.187 (CDN). No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-24-pbr-maps-relief-design.md`

## Global Constraints

- With `maps: "color"` (the default) nothing changes: textures, GLB, renders and preview look as today.
- CPU only, pure Rust, deterministic, no new system dependency. Textures 64-4096 px.
- Units are meters, 0-1 strengths, degrees, `"#RRGGBB"` colors. Every length and strength from a tool is checked for range and finiteness before anything is mutated.
- `.mfo` version 5 is defined completely in Task 2; no later task changes a stored type. Versions 3 and 4 load, checkpoints included.
- Bevel curves run from the outline inward: `linear`, `cubic_in`, `cubic_out`, `cubic_in_out`, `smoothstep` (default), `circ_out`. Slopes are capped at 75°. Bevels are never widened.
- glTF: normal maps are green-up; occlusion R, roughness G, metallic B in one PNG; base color and emissive are sRGB, the rest linear. Only maps that are used are written.
- A setting without effect under the current `maps` value is stored and reported in `warnings`.
- `docs/TOOLS.md` is generated: `FORGERON_MCP_BLESS=1 cargo test -p fm-tools --test tools_doc` in every task that touches a tool.
- Cargo needs `source ~/.cargo/env` first. **Full check** = `scripts/check.sh` (Task 1; about 30 s instead of 2 min) + `cargo fmt --all --check` + `cargo clippy --workspace --all-targets -- -D warnings`.
- Work on branch `pbr-maps`, one commit per task, ending with `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>`. No push.

## Review Focus

1. A mesh shared by instances of different scales, or a node scaled after painting: relief scales with the part and the map is right for each instance → Task 11.
2. Faces without UVs after more modeling, on an object whose metal is otherwise uniform: they show unpainted and matte, not metallic → Task 4.
3. Image decals through batch, undo, checkpoint, save and reload: the pixels are always there → Task 13.
4. Texture → palette with more than 256 color and material pairs: `PALETTE_FULL`, object untouched → Task 3.
5. Hostile values: NaN or negative bevel, a bevel far larger than its shape, a text file named `.png`, a 1×1 or fully black mask → Tasks 8 and 13.

## File Structure

| File | Role |
|---|---|
| `scripts/check.sh` (new) | Runs every test binary, four at a time |
| `fm-scene/src/paint.rs` | `Maps`, `BevelCurve`, new finish sections, `MapSet` |
| `fm-scene/src/decal.rs` | Shape height and material, `Image` geometry, `DecalImage` |
| `fm-scene/src/v4.rs` (new), `v3.rs` | Frozen layouts and conversions |
| `fm-core/src/tangents.rs` (new) | Triangle corners with MikkTSpace tangents, for export, bake and render |
| `fm-paint/src/material.rs` (new) | Metallic, roughness, emissive, wear and occlusion at a point |
| `fm-paint/src/relief.rs` (new) | Bevel curves, pattern and decal heights, combined local height |
| `fm-paint/src/normal.rs` (new) | Slope, rounded edges, tangent-space encoding |
| `fm-paint/src/image.rs` (new) | PNG mask distance field and height sampling |
| `fm-paint/src/maps.rs` (new) | `MapSet` bake and palette maps |
| `fm-render/src/pbr.rs` (new) | Specular and procedural environment shading |
| `fm-tools/src/tools/finish.rs` (new) | `set_finish` parameters, JSON and warnings, moved out of `paint.rs` (1628 lines) |

---

# Stage 1: Materials

### Task 1: Safety net

**Files:** Create `scripts/check.sh`, `crates/fm-tools/tests/m16_materials.rs`, `crates/fm-tools/tests/fixtures/{v3,v4}.mfo`, `crates/fm-tools/tests/golden/m16_*.png`

**Interfaces:** Produces `fn old_scene(env: &Env)` in `tests/common/mod.rs`: object `old`, an unwrapped 1 m crate at 256 px with `wood_planks`, `stone_bricks` on one face, one two-shape decal, checkpoint `"before"`, then one added and unwrapped box.

- [ ] **Step 1:** Create branch `pbr-maps`. Write `scripts/check.sh`: `cargo test --workspace --no-run --message-format=json`, collect each test executable with its manifest folder, run them with `xargs -P 4` from that folder, print the tail of each failing log, a total of passed and failed tests, and exit non-zero on any failure.
- [ ] **Step 2:** Run it. Expected: `31 binaries, 218 passed, 0 failed`.
- [ ] **Step 3:** With the code still unchanged, generate the fixtures from `old_scene`: `v4.mfo` with `store::encode`, `v3.mfo` with `fm_scene::v3::downgrade`. Write the baked textures of both (`m16_v4.png`, `m16_v3.png`; v3 has no decal) and the GLB's `materials` JSON (`fixtures/v4_materials.json`).
- [ ] **Step 4:** Write the tests:

```rust
#[test] fn color_maps_are_unchanged()
// v4.mfo decoded and baked: every channel of every texel within 1 of m16_v4.png (libm differs per OS);
// exported GLB: `materials` equals v4_materials.json, attributes are POSITION, NORMAL, TEXCOORD_0
#[test] fn version_3_and_4_files_load_with_their_checkpoints()
// both fixtures: decode ok, face count, rollback to "before" gives 6 faces less, bake matches its PNG
```

- [ ] **Step 5:** Run `cargo test -p fm-tools --test m16_materials`. Expected: PASS (this is the reference; it must stay green to the end). Commit.

### Task 2: Data model and format version 5

**Files:** Modify `fm-scene/src/{paint,decal,object,lib,v3}.rs`, `fm-tools/src/store.rs`, `fm-tools/tests/persistence.rs`; create `fm-scene/src/v4.rs`; adapt struct literals in `fm-paint` and `fm-tools`

**Interfaces — Produces:**

```rust
// paint.rs; enums are Copy + JsonSchema + snake_case
pub enum Maps { #[default] Color, Pbr }
pub enum BevelCurve { Linear, CubicIn, CubicOut, CubicInOut, #[default] Smoothstep, CircOut }
// finish_section!(SurfaceFinish / SurfaceOverride)
//   metallic 0.0, roughness 1.0, roughness_variation 0.0, emissive Rgba([0,0,0,255]), emissive_strength 1.0
// EdgeFinish / EdgeOverride, appended: wear 0.0, wear_tint #C8CCD0, wear_metallic 1.0, wear_roughness 0.35, round 0.0
// finish_section!(ReliefFinish / ReliefOverride)
//   joint 0.0, bevel 0.0 (0 = the joint depth), bevel_curve, grain 0.0, grain_scale 0.01, cavity 0.5
pub struct Finish { edges, ao, variation, pub surface: SurfaceFinish, pub relief: ReliefFinish }  // same for FinishOverride
impl FinishOverride {
    pub fn has_material(&self) -> bool;      // any of surface, relief, edges.wear*, edges.round set
    pub fn clear_material(&mut self);        // unsets exactly those
}
pub struct PaintData { /* + */ pub maps: Maps, pub palette_surface: BTreeMap<u16, SurfaceOverride> }
impl PaintData {
    /// First entry with this color and exactly this material, added if needed.
    pub fn find_or_add_material(&mut self, c: Rgba, s: &SurfaceOverride) -> Option<u16>;
}
// decal.rs
pub enum ImageMode { #[default] Mask, Height }
DecalGeom::Image { image: u64, size: Vec2, mode: ImageMode, invert: bool, smooth: f32 }   // last variant, centered on the origin
pub struct DecalShape { /* fill becomes Option<DecalFill>; + */ pub height: f32, pub bevel: f32, pub bevel_curve: BevelCurve, pub surface: SurfaceOverride }
pub struct DecalImage { pub png: Vec<u8>, /* #[serde(skip)] decoded cache */ }
// object.rs
pub struct Object { /* + */ pub images: BTreeMap<u64, Arc<DecalImage>> }
impl Object { pub fn add_image(&mut self, png: Vec<u8>) -> u64; pub fn used_images(&self) -> BTreeSet<u64>; } // state + checkpoints
```

- [ ] **Step 1: Failing tests.** `paint.rs`: `material_sections_resolve_and_clear` (setting `surface.metallic`, `edges.wear` and `edges.highlight`, then `clear_material` leaves only the highlight); `palette_entries_differ_by_material` (same red with metallic 1 and without → two indices, same call → same index). `object.rs`: `equal_images_are_stored_once`. `m16_materials.rs`: `version_5_round_trips` (every new field set, one image, encode → decode → equal state; an image nobody uses is absent after decoding).
- [ ] **Step 2:** Run them. Expected: compile errors.
- [ ] **Step 3: Implement.** Freeze in `v4.rs` today's `EdgeFinish`, `EdgeOverride`, `Finish`, `FinishOverride`, `PaintOp`, `PaintData`, `DecalShape`, `Decal`, `ObjectState`, `Checkpoint`, `History` and `Object`, with `From` conversions (`maps: Color`, `fill: Some`, no relief). `v3.rs` reuses the frozen `v4` types. Enums still shared (`PaintKind`, `DecalGeom`, ...) get a comment: append variants only. Remove `v3::downgrade` and rewrite the persistence test that uses it on the fixture. `FORMAT_VERSION = 5`; `encode` leaves out images not in `used_images()` (memory keeps them for undo); `add_image` keys by FNV-1a of the bytes, taking the next free key on a collision.
- [ ] **Step 4:** Full check. Expected: Task 1 tests still pass. Commit.

### Task 3: Switch, settings and repainting

**Files:** Create `fm-tools/src/tools/finish.rs`; modify `fm-tools/src/tools/{paint,mod}.rs`; test `m16_materials.rs`

**Interfaces — Produces:**

```rust
// finish.rs
pub(super) struct SurfaceParam { metallic, roughness, roughness_variation, emissive: Option<String>, emissive_strength }
pub(super) struct ReliefParam { joint, bevel, bevel_curve, grain, grain_scale, cavity }
pub(super) fn unused_warning(maps: Maps, ov: &FinishOverride) -> Option<String>; // names the fields and the `maps` value that shows them
```

Tool parameters: `set_paint_mode.maps`; `set_finish.surface`, `.relief`, `.edges.{wear, wear_tint, wear_metallic, wear_roughness, round}`; `set_palette_color.{metallic, roughness, emissive, emissive_strength}`. Ranges: strengths 0-1, `emissive_strength` 0-100, `joint`, `bevel`, `grain`, `round` 0-1 m, `grain_scale` above 0 and up to 1000.

- [ ] **Step 1: Failing tests**

```rust
#[test] fn settings_without_effect_are_reported()
// color: set_finish surface.metallic 1 → stored, warnings[0] contains "surface.metallic" and "maps=\"pbr\""
// pbr: edges.highlight → warning; surface.metallic → none
#[test] fn a_new_color_keeps_the_metal_and_a_preset_replaces_it()
// metallic 1 + highlight 0.8, then paint_faces red → override keeps both, response "kept_material" true
// then paint_material fabric → surface.metallic unset, edges.highlight from the preset
#[test] fn palette_entries_carry_their_material()
// set_palette_color {color, metallic: 1}; palette → texture: op.finish.surface.metallic == Some(1.0)
// paint_faces palette_index in texture mode applies it; back to palette: same metallic, and a plain face
// of the same color gets its own entry
#[test] fn too_many_materials_for_a_palette_change_nothing()  // 257 pairs → PALETTE_FULL, version unchanged
#[test] fn material_values_are_checked()  // metallic 1.5, NaN roughness, joint -1, grain_scale 0 → INVALID_ARGUMENT
```

- [ ] **Step 2:** Run. Expected: FAIL (unknown fields).
- [ ] **Step 3: Implement.** Move the `set_finish` params, `to_override`, `finish_json` and `override_json` to `finish.rs`, extended. `assign_op` keeps the whole override as today and reports `kept_material`; with `palette_index` it replaces `finish.surface` by the entry's. `paint_material` calls `clear_material` on the old override before merging. Conversions use `palette_surface` and `find_or_add_material`. `get_palette` shows each entry's material. The unused-settings warning is not emitted for presets.
- [ ] **Step 4:** Full check, regenerate `TOOLS.md`, commit.

### Task 4: Baking materials

**Files:** Create `fm-paint/src/{material,maps}.rs`; modify `fm-paint/src/{lib,decal,edges}.rs`, `fm-scene/src/{paint,object}.rs`, `fm-tools/src/tools/paint.rs`

**Interfaces — Produces:**

```rust
// fm-scene paint.rs; Object::bake_cache becomes Option<(u64, Arc<MapSet>)>
pub struct MapSet {
    pub color: Arc<Texture>,
    pub normal: Option<Arc<Texture>>,
    pub orm: Option<Arc<Texture>>,        // R occlusion, G roughness, B metallic
    pub emissive: Option<Arc<Texture>>,   // sRGB
    pub occlusion: bool,                  // R is meaningful
    pub metallic: f32, pub roughness: f32, // glTF factors: 1.0 when `orm` is set
    pub emissive_strength: f32,           // >= 1
}
// fm-paint
pub fn baked_maps(o: &Object) -> Arc<MapSet>;   // both paint modes, cached in texture mode
pub fn baked(o: &Object) -> Arc<Texture>;       // baked_maps(o).color, signature unchanged
pub struct Surface { pub metallic: f32, pub roughness: f32, pub emissive: Vec3 /* linear, × strength */ }
Decals::apply_surface(&self, base: Surface, p: Vec3, n: Vec3, texel: f32) -> Surface;
enum Channel { /* + */ Normal, Height, Roughness, Metallic, Occlusion, Emissive }
```

Formulas (`maps: Pbr`): color = operation, decals, `variation`, then wear `mix(c, wear_tint, wear × mask)`; no AO, crease or highlight in it. The wear mask is `edges::masks` with `highlight` replaced by `wear`. Surface = finish values; metallic 0 and roughness 1 where a pattern shows its gap; then decals by coverage × opacity; then wear. `roughness += roughness_variation × (2·fbm(p_world / variation.scale, 41) − 1)`, clamped. Occlusion = `1 − (1 − ao.strength·ao)(1 − crease·mask)(1 − cavity·sunk)`, with `sunk = 0` until Task 9.

- [ ] **Step 1: Failing tests** (in `maps.rs`, with the cube helpers of `lib.rs`, moved to a shared test module)

```rust
#[test] fn uniform_material_needs_no_texture()     // metallic 1, roughness 0.3 everywhere → orm None, factors 1.0 / 0.3
#[test] fn faces_without_uvs_stay_matte()          // same, one face without UVs → orm Some, texel (0,0) = [255,255,0]
#[test] fn occlusion_leaves_the_color()            // ao.strength 1 on an L shape: color equals the plain fill, R < 200 in the corner
#[test] fn wear_shows_metal_on_edges()             // wear 1, irregularity 0: B 255 on an edge, 0 at the face center
#[test] fn joints_are_not_metal()                  // metallic bricks: B 0 in a gap, 255 in a cell
#[test] fn emissive_is_scaled_by_the_strongest()   // strengths 1 and 4 → emissive_strength 4, linear ratio 1:4 within 1/255
#[test] fn palette_maps_follow_entries()           // entry with metallic 1: its cell has B 255, the unpainted cell [255,255,0]
```

- [ ] **Step 2:** Run `cargo test -p fm-paint`. Expected: compile errors.
- [ ] **Step 3: Implement.** `maps.rs` reuses `surface_samples`, `border` and `dilate`; with `Maps::Color` it calls the current `bake` untouched. Uncovered texels and texel (0,0): ORM `[255, 255, 0]`, emissive black. `render_texture` accepts the new channels: ORM components as grey; `MODE_UNSUPPORTED` with a hint when `maps` is `color`, or for `normal`, `height` and `occlusion` in palette mode. `bake_texture` lists `maps`.
- [ ] **Step 4:** Full check, `TOOLS.md`, commit.

### Task 5: Decal materials

**Files:** Modify `fm-tools/src/tools/decals.rs`; test `m16_materials.rs`

**Interfaces:** `ShapeParam`: `fill: Option<FillParam>`, `metallic`, `roughness`, `emissive`, `emissive_strength`. Consumes `Decals::apply_surface`.

- [ ] **Step 1: Failing tests:** `a_shape_can_change_only_the_material` (no fill, metallic 1: color unchanged under it, B 255 inside, 0 outside); `an_empty_shape_is_refused` (neither fill nor material → `INVALID_ARGUMENT` naming the possible fields); `a_glowing_shape_exports_emissive`; a material shape with `maps: "color"` warns.
- [ ] **Step 2:** Run, see them fail, implement (a shape without fill skips the color pass), run again.
- [ ] **Step 3:** `list_decals` reports which of `color`, `material`, `relief` each drawing has. Full check, `TOOLS.md`, commit.

### Task 6: Export

**Files:** Modify `fm-export/src/lib.rs`, `fm-tools/src/tools/export.rs`

**Interfaces — Produces:** `ExportMaterial` gains `pbr: Option<ExportPbr>` with `struct ExportPbr { normal_png, orm_png, emissive_png: Option<Vec<u8>>, occlusion: bool, metallic: f32, roughness: f32, emissive_strength: f32 }`. `ExportStats` gains `textures: Vec<TextureStat { name: String, width: u32, height: u32, bytes: usize }>`; names are `<object>`, `<object>_normal`, `<object>_orm`, `<object>_emissive`.

- [ ] **Step 1: Failing tests** (read back with the `gltf` crate): a metal crate with AO and a glowing face has `metallicRoughnessTexture` and `occlusionTexture` on the **same** texture index, `emissiveTexture`, `emissiveFactor` `[1,1,1]`, and `KHR_materials_emissive_strength` in `extensionsUsed` only when the strength is above 1; a uniform metal has factors and one image; pixels read back equal the `MapSet`; `color_maps_are_unchanged` still passes.
- [ ] **Step 2:** Run, see them fail. Implement. Materials with `pbr` also carry `"extras": {"maps": "pbr"}`, which the viewer uses to tell them apart. `export_glb` and `export_scene_glb` return `textures`.
- [ ] **Step 3:** Run the glTF validator on an exported file if one is installed; expected: no error. Otherwise note it for Task 15. Full check, `TOOLS.md`, commit.

### Task 7: Materials in `render`

**Files:** Create `fm-render/src/pbr.rs`; modify `fm-render/src/lib.rs`, `fm-tools/src/tools/render.rs`, and every `RenderItem` literal (`picking.rs`, `demo.rs`, tests)

**Interfaces — Produces:**

```rust
pub struct MaterialSample { pub base: [u8; 4], pub metallic: f32, pub roughness: f32, pub occlusion: f32, pub emissive: Vec3, pub normal: Option<Vec3> }
pub type MaterialFn<'a> = dyn Fn(FaceId, Option<Vec2>) -> MaterialSample + Sync + 'a;
RenderItem { /* + */ pub material: Option<&'a MaterialFn<'a>> }   // None → today's shading
pub fn shade(m: &MaterialSample, n: Vec3, view: Vec3, light: Vec3) -> [u8; 3];   // pbr.rs, linear math, sRGB out
```

- [ ] **Step 1: Failing tests** in `pbr.rs`: a metal sphere's brightest-to-darkest ratio is at least twice that of a matte sphere of the same color; roughness 0.1 gives a smaller highlight than 0.6; emissive is visible with the light behind; occlusion 0 darkens the environment, not the direct light. In `m16_materials.rs`: `render_samples_the_exported_maps` (as in `m5_paint.rs`, at triangle centroids).
- [ ] **Step 2:** Implement: GGX with Smith and Schlick for the key light; environment = a function of direction (sky, bright horizon band, ground), blended toward its average as roughness grows. Back faces keep their red tint; the ID style ignores materials.
- [ ] **Step 3:** Render a crate with `metallic` 1 beside a matte one, look at the image, then bless golden `m16_metal_crate`. Existing goldens unchanged. Full check, commit.

### Task 8: Preview

**Files:** Modify `fm-server/web/viewer.js`, `fm-server/src/preview.rs` (tests)

- [ ] **Step 1:** Environments: `studio` (the existing `RoomEnvironment`) and `outdoor` (generated sky, horizon and ground scene), both through `PMREMGenerator`. Set `envMap`, `envMapIntensity` and `envMapRotation` **only** on materials whose `userData.maps` is `"pbr"`; `scene.environment` stays as is for the others. Settings `pbrEnvironment`, `pbrEnvIntensity`, `pbrEnvRotation`, `bakedAO` (→ `aoMapIntensity`, default 0.5 while SSAO is on, 1 otherwise, unless the person set it).
- [ ] **Step 2:** View modes `Base color`, `Normal`, `Roughness`, `Metallic`, `Occlusion`, `Emissive`: an unlit material per mesh showing the map, one component as grey for the packed ones, or the factor when there is no map. In these modes tone mapping, fog on the model and SSAO are off. Dispose these materials and textures in `disposeModel`.
- [ ] **Step 3:** Set `anisotropy` to the renderer's maximum on model textures.
- [ ] **Step 4:** Verify in a real browser with a scene holding a `color` crate, bare metal, varnished wood and rough stone: no console error; the `color` crate looks the same as before the change (screenshots of both versions at the same camera); each view mode shows its map; metal shows reflections; three reloads in a row do not grow `renderer.info.memory.textures`. Tune the defaults there.
- [ ] **Step 5:** Update `docs/TECHNICAL.md` (painting, preview) and the `Paint` topic of `docs/MODELING.md`. Full check, commit.

---

# Stage 2: Relief

### Task 9: Heights

**Files:** Create `fm-paint/src/relief.rs`; modify `fm-paint/src/{generators,decal,maps}.rs`, `fm-tools/src/tools/decals.rs`

**Interfaces — Produces:**

```rust
pub fn curve(c: BevelCurve, t: f32) -> f32;                                   // t clamped to 0-1
pub fn profile(inside: f32, height: f32, bevel: f32, c: BevelCurve) -> f32;    // inside = distance from the outline, > 0 inside
pub fn ellipse_distance(p: Vec2, radii: Vec2) -> f32;                          // exact, signed, negative inside
pub struct Height { pub local: f32, pub sunk: f32 }                            // sunk 0-1, for cavities
pub struct HeightField<'a>;                                                    // operation + decals of one mesh
impl<'a> HeightField<'a> { pub fn new(o: &'a Object, mesh: MeshId) -> Self; pub fn at(&self, face: FaceId, p: Vec3) -> Height; }
// generators.rs: pattern_color is split so color and relief share the same cell
pub(crate) struct Cell { pub id: (i32, i32), pub border: f32, pub grain_p: Vec3 }
pub(crate) fn pattern_cell(kind: &PaintKind, q: Vec3, n: Vec3) -> Option<Cell>;
```

Decisions:

- A height `h` drawn in a space reached by `M` (mesh-local → operation space, or `to_decal`) becomes `h × |M⁻ᵀ n|` in local meters, with `n` the unit local face normal: `h / s` for a uniform scale `s`.
- Pattern: `−joint` up to half the gap, then `−joint × (1 − curve((border − gap/2) / bevel))`. Grain: `grain × (2·fbm − 1)`, multiplied by that same curve value in patterns, with the seed and coordinates of the color's noise.
- Decal: consecutive shapes with equal `height`, `bevel`, `bevel_curve` and `clip` take the **minimum** signed distance; a `clip` takes the **maximum** with the clip shape's distance; groups add up.
- `sunk` = depth below the reference level over the deepest possible, for joints and negative decals; `cavity` comes from the face's finish.
- `paint_decal` shape fields `height` (−1 to 1 m), `bevel` (above 0; default `|height|`; required to be finite), `bevel_curve`.

- [ ] **Step 1: Failing tests**

```rust
#[test] fn curves_hit_their_values()  // t=0 → 0, t=1 → 1; t=0.5 → 0.5, 0.125, 0.875, 0.5, 0.5, 0.8660
#[test] fn ellipse_distance_is_exact() // radii (0.4, 0.1): center → -0.1; (0.35, 0) against a 1e5-point sampled outline, within 1e-4
#[test] fn crossing_strokes_make_no_bump()      // T of two strokes, height 0.002: center of the crossing = 0.002
#[test] fn engraving_on_a_raised_plate_adds_up() // plate +0.003, letter -0.001 → 0.002 inside the letter
#[test] fn thin_lines_become_grooves()           // width 0.002, bevel 0.002, linear, height -0.002 → -0.001 on the axis
#[test] fn a_huge_bevel_is_finite()              // smoothstep bevel of 100 on a 0.1 disc: finite, below 0.001 × height
#[test] fn heights_scale_with_the_node()         // node scaled ×2 after painting: local height unchanged, world height doubled
#[test] fn relief_and_color_share_joints()       // every point where the color is gap_color has height == -joint
```

- [ ] **Step 2:** Run, see them fail. Implement. `distance()` keeps its first-order ellipse for colors; relief uses `ellipse_distance`. Feed `sunk` to the occlusion of Task 4 and channel `height` of `render_texture` (mid-grey = 0, scaled to the largest absolute height, which the response gives in meters).
- [ ] **Step 3:** Tool test: NaN, negative and zero `bevel` → `INVALID_ARGUMENT`, version unchanged. Full check, `TOOLS.md`, commit.

### Task 10: Shared tangents, right way up

**Files:** Create `fm-core/src/tangents.rs`; modify `fm-core/{Cargo.toml,src/lib.rs}`, `fm-export/{Cargo.toml,src/lib.rs}`, `fm-tools/src/tools/export.rs`

**Interfaces — Produces:**

```rust
pub struct TriCorner { pub face: FaceId, pub corner: usize, pub vert: u32, pub pos: Vec3, pub normal: Vec3, pub uv: Vec2, pub tangent: Vec4 }
/// Three corners per triangle, in `mesh.faces()` then `triangulate` order. Bitangent = cross(normal, tangent.xyz) * tangent.w,
/// pointing toward the top of the image (-V).
pub fn triangle_corners(mesh: &Mesh, uv: &UvFn, tangents: bool) -> Vec<TriCorner>;
// fm-export: ExportScene.tangents: bool → enum Tangents { Auto, Always, Never }; Auto = meshes whose material has a normal map
```

- [ ] **Step 1: Failing tests:** a quad in XY facing +Z, U along +X and V down, has tangent `(1, 0, 0, 1)`; its mirrored-UV copy has `(-1, 0, 0, -1)`; `build_geometry` returns the same vertices and indices as before (only `w` changes sign).
- [ ] **Step 2:** Move the `bevy_mikktspace` dependency and code to `fm-core`, negating `w`. Tool parameter `tangents: Option<bool>`, default automatic, also for `preview_glb`. Full check, `TOOLS.md`, commit.

### Task 11: Normal map and rounded edges

**Files:** Create `fm-paint/src/normal.rs`; modify `fm-paint/src/{lib,maps,edges,detail}.rs`

**Interfaces — Produces:**

```rust
pub fn tilt(n: Vec3, slope: Vec3) -> Vec3;                 // normalize(n - slope), |slope| capped at tan 75°
pub struct Frame { pub t: Vec3, pub b: Vec3, pub n: Vec3 } // interpolated then normalized, as viewers do
pub fn frame(tri: &[TriCorner], w: [f32; 3]) -> Frame;
pub fn encode(f: &Frame, n: Vec3) -> [u8; 4];  pub fn decode(f: &Frame, c: [u8; 4]) -> Vec3;
pub fn rounded(edges: &[FaceEdge], base: Vec3, round: f32, angle: f32, world: Mat4, p_local: Vec3) -> Vec3; // edges.rs
FaceEdge { /* + */ pub other: Option<Vec3> }               // the neighbor's local normal, None on a border
```

Decisions:

- Slope: central difference across one texel (local size from `texel_size` with the identity matrix) along two directions of the face plane.
- Rounding: `normalize(base + Σ max(0, 1 − d / round) × other)` over qualifying edges. It gives the average normal on an edge, and the same normal from each side near corners.
- `Sample` gains the triangle's index in `triangle_corners`, counted over all faces, those without UVs included; barycentrics are recomputed from `local`. The bake calls `triangle_corners` with the UVs the export uses (texel (0,0) for faces without UVs).
- Border texels average only the points of the face owning the texel, then normalize. After dilation, normalize again. Uncovered texels: `[128, 128, 255]`.
- `normal` is `None` when no face has relief or rounding.
- `face_detail` adds the squared deviation of the normal map's channels to the color's when `maps` is `Pbr`.

- [ ] **Step 1: Failing tests**

```rust
#[test] fn flat_paint_has_no_normal_map()
#[test] fn a_linear_bevel_has_its_angle()         // 3 mm over 4 mm at 0.25 mm per texel → 36.87° ± 1° in the bevel's middle
#[test] fn a_dome_matches_a_sphere()              // circ_out, height = bevel = radius: within 3° where the slope is under 60°
#[test] fn relief_ignores_seams_and_island_turns() // same groove across two islands, one turned 90°: decoded normals within 2°
#[test] fn raised_discs_look_raised()             // texel right of the center, near the rim: decoded normal leans to +X; green > 128 near the top
#[test] fn rounded_cube_edges_agree()             // on a shared edge both faces decode to the average ± 2°; beyond `round`, the face normal
#[test] fn relief_on_scaled_nodes_and_instances() // node scaled [2,1,1]: normals taken to world equal those of the same groove
                                                  // modeled in the mesh ± 2°; instances of different scales share one map
#[test] fn smooth_cylinders_keep_their_shading()  // no relief but `round`: smooth faces decode to the interpolated normal ± 1°
```

- [ ] **Step 2:** Run, see them fail, implement, run again.
- [ ] **Step 3:** `m16_materials.rs`: `an_engraved_plate_keeps_its_texels` (`pack_uvs detail 1`: a plain-colored engraved face keeps a higher density than a bare one). Export test: relief gives `normalTexture` and `TANGENT`, `tangents: false` leaves tangents out, and other meshes have none. Full check, commit.
- [ ] **Step 4: Orientation check in the preview.** Export a raised disc with and without tangents, load both, light from the left: the left rim is bright in both. Record the screenshots' result in `docs/DECISIONS.md`.

### Task 12: Relief for the agent

**Files:** Modify `fm-render/src/lib.rs`, `fm-tools/src/tools/{render,paint,finish,decals,export}.rs`, `docs/MODELING.md`, `docs/TECHNICAL.md`

**Interfaces — Produces:** `RenderItem.corners: Option<&'a [TriCorner]>` (tangent frames, in the draw loop's triangle order); `fm_paint::relief_issues(o: &Object) -> ReliefIssues { fine: Vec<FineRelief { node: String, what: String, texels: f32, resolution: u32 }>, mirrored: Vec<String> }`.

- [ ] **Step 1: Failing tests:** `render_shows_relief` (engraved plate: pixels on the two sides of a groove differ by more than 30 levels, and the plain plate's do not); `too_fine_relief_is_reported` (2 mm line on a 1 m face at 512 px → warning with the size in texels and a sufficient power-of-two resolution; none at that resolution); `mirrored_nodes_are_reported` (negative scale and relief → warning in `bake_texture` and `export_glb`).
- [ ] **Step 2:** Implement. Thresholds: bevel under 2 texels, line or joint under 3. Warnings appear in `set_finish`, `paint_material`, `paint_decal` and `bake_texture`, only with `maps: "pbr"`. If no resolution up to 4096 is enough, the warning suggests `pack_uvs` weights.
- [ ] **Step 3:** Guide: when to use relief and when to model; curves from the outline inward; `circ_out` rivets; seams on hard edges. Golden `m16_engraved_plate` after looking at it. Full check, `TOOLS.md`, commit.

---

# Stage 3: Images and presets

### Task 13: Image decals

**Files:** Create `fm-paint/src/image.rs`; modify `fm-paint/src/{decal,relief}.rs`, `fm-render/src/image.rs`, `fm-tools/src/tools/{decals,reference,batch}.rs`

**Interfaces — Produces:**

```rust
// fm-render image.rs
pub struct Gray16 { pub w: u32, pub h: u32, pub v: Vec<u16>, pub alpha: Option<Vec<u16>>, pub sixteen: bool }
pub fn decode_gray16(bytes: &[u8]) -> Result<Gray16, String>;   // PNG at full depth, JPEG; luminance of colors
// fm-paint image.rs
pub struct ImageField;                                          // decoded once per DecalImage, then cached
impl ImageField { pub fn distance(&self, p: Vec2) -> f32; pub fn height(&self, p: Vec2) -> f32 /* -1..1 */; }
```

Parameter: `image: { path, size: [w, h], mode: "mask" | "height", invert, smooth }`, a fourth kind of shape. The path is resolved as in `reference.rs` (`resolve_input`, made shared).

Decisions: stored as grayscale PNG, 16 bits when the source is, with transparency merged at import: into the mask in `mask` mode, toward mid-grey in `height` mode. Sides over 1024 px are reduced by averaging. The signed distance comes from an exact Euclidean transform with sub-pixel borders, in meters through `size`, sampled bilinearly. In `height` mode, mid-grey 128 (or 32768) is exactly 0, the outline is the rectangle, `bevel` fades it, and `smooth` is a Gaussian in pixels (default 1 for 8 bits, 0 for 16).

- [ ] **Step 1: Failing tests:** `a_mask_matches_a_drawn_disc` (256 px antialiased disc vs `ellipse`: normals within 5°); `transparency_is_the_shape`; `invert_swaps_the_shape`; `mid_grey_is_flat` (no slope, exactly 0); `eight_bit_ramps_have_no_steps` (a gentle ramp's slope varies by less than 20%); `sixteen_bits_are_kept`; `images_survive_batch_undo_checkpoint_and_reload` (source file deleted, bake identical after each); `bad_images_are_refused` (text named `.png`, missing file, side over the limit → error, version unchanged); `odd_masks_do_not_crash` (1×1, fully black, fully white: finite heights, response `covered_pct` 0 or 100 with a warning).
- [ ] **Step 2:** Run, see them fail, implement. `batch.rs` must carry `images` added on the scratch object back to the real one. The response gives `covered_pct`.
- [ ] **Step 3:** Full check, `TOOLS.md`, guide example, commit.

### Task 14: Presets

**Files:** Modify `fm-tools/src/tools/presets.rs`; golden `m16_showcase.png`

Starting values, to tune by eye on the renders:

| Preset | metallic / roughness | relief | edges |
|---|---|---|---|
| `wood_planks` | 0 / 0.75 | joint 4 mm, bevel 3 mm, grain 0.4 mm | round 6 mm |
| `stone_bricks` | 0 / 0.9 | joint 8 mm, bevel 6 mm, grain 1 mm | round 8 mm |
| `rough_stone` | 0 / 0.95 | grain 6 mm | round 15 mm |
| `roof_tiles` | 0 / 0.8 | joint 6 mm, bevel 5 mm, grain 0.5 mm | round 5 mm |
| `painted_metal` | 0 / 0.45 | grain 0.1 mm | wear 0.8, round 4 mm |
| `fabric` | 0 / 1 | grain 0.5 mm | round 5 mm |
| `bare_metal` (new) | 1 / 0.35, variation 0.1 | none | round 3 mm |
| `worn_metal` (new) | 1 / 0.6, variation 0.25 | grain 0.2 mm | wear 0.6 to roughness 0.25, round 4 mm |
| `varnished_wood` (new) | 0 / 0.25 | grain 0.1 mm | round 6 mm |
| `plastic` (new) | 0 / 0.4 | none | round 3 mm |

- [ ] **Step 1: Failing tests:** extend `every_preset_expands_with_derived_colors` and `scale_multiplies_sizes` to the relief lengths and `round`; `new_presets_ask_for_pbr` (`bare_metal` with `maps: "color"` → warning; `wood_planks` → none).
- [ ] **Step 2:** Implement; `color_maps_are_unchanged` and `hand_painted_crate_golden` still pass. Update the preset list in the tool description.
- [ ] **Step 3:** Golden scene: a wooden crate with metal corners, `circ_out` rivets and an engraved plate, rendered and as maps. Look at it in `render` and in the preview, tune, then bless. Full check, `TOOLS.md`, commit.

### Task 15: Measures and wrap-up

**Files:** Modify `docs/DECISIONS.md`, `docs/TECHNICAL.md`, `README.md`; possibly `fm-tools/src/tools/export.rs`, `viewer.js`

- [ ] **Step 1: Measure**, release build, showcase object at 1024², AO cached: bake of all maps (target 2 s), `color` bake against the commit before Task 1 (no slower), preview reload after an edit (target 3 s). Use an `#[ignore]` test that prints the timings.
- [ ] **Step 2:** Only if the reload misses its target: in `preview_glb`, reduce maps over 1024 px by averaging (normals normalized again), with a `Full resolution` switch in the panel. Otherwise record that it was not needed.
- [ ] **Step 3:** glTF validator on the showcase: no error. Open it in a second viewer or engine and check that rivets stand out and engravings sink. If none is installed, ask the owner to do it before release.
- [ ] **Step 4:** Decisions from D129: opt-in switch, finish sections, repainting rules, units and local space, curves without widening, exact ellipse, tangent sign, rounded-edge formula, one format change, image storage, and the measured timings. README: one feature row and an image of the showcase. Full check, commit.
