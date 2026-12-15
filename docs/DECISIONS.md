# Design decisions

Decisions taken where the specification left a detail open (spec §0.3). Newest last.

## M0

- **D1. Toolchain.** Pinned to Rust 1.97.1 (`rust-toolchain.toml`), edition 2024, resolver 3.
- **D2. Error type lives in `mf-core`.** `ToolError`/`ErrorCode` are defined in `mf-core::error` (still I/O-free) and re-exported by `mf-tools`, so geometry operations can return the same structured errors as tools without a conversion layer.
- **D3. Common parameters are handled by the registry.** `agent_id` and `expected_version` are stripped from the arguments before the typed parameter struct is deserialized, and injected into every generated JSON Schema. Parameter structs use `deny_unknown_fields`, so a misspelled parameter fails with `INVALID_ARGUMENT` instead of being ignored.
- **D4. Inline JSON Schemas.** Schemas are generated with `schemars` (draft 2020-12) with `inline_subschemas = true`, so MCP clients that do not resolve `$ref` still see complete parameter descriptions.
- **D5. Serialization format.** `bincode` 3.0.0 is an unmaintained tombstone release, so persistence uses `postcard` 1.x.

## M1

- **D6. Mesh storage: polygon faces + edge table, derived half-edges.** The spec asks for a half-edge structure. Faces are stored as ordered vertex-ID lists, edges as a table keyed by vertex pair (carrying `seam`/`sharp`), all in `Vec<Option<_>>` tables indexed by ID. Next/prev/twin connectivity is derived on demand (`mf_core::Topology`) and used for fans, rings and validation. This keeps the "IDs never reused" rule trivial (a table's length is its counter), keeps lineage explicit, and represents non-manifold input, which the spec allows but a strict half-edge structure cannot. `validate_mesh` reports non-manifold edges, flipped neighbours, boundaries, etc.
- **D7. Atomic tool calls.** Every mutation runs on a cheap snapshot (meshes are `Arc` + copy-on-write). If the operation fails half-way, the snapshot is restored, so a failed call never leaves partial changes and never bumps the version. In debug builds the mesh invariants are checked after every mutation.
- **D8. ID watermarks by node name.** Besides per-mesh counters, the highest IDs ever handed out are remembered per node name, so undoing a node's first primitive (which drops its mesh) or re-creating a node with the same name never re-issues IDs an agent may still hold.
- **D9. `left` / `right`.** Box roles and views use the same words: `left` is the −X side (seen by the `left` view, camera at −X), `right` is +X. Stated in `server_info` and tool descriptions.
- **D10. Primitives can create their node.** `create_*` and `add_vertices` accept `parent`: if `node` does not exist and `parent` is given, the node is created there (response has `node_created: true`). Without `parent`, a missing node is `NOT_FOUND` (no silent creation of misspelled nodes).
- **D11. Extrude / inset semantics.** Region extrude moves along the area-weighted average normal of the region (per-vertex normals if that average is degenerate); side faces copy shading/paint but not groups. Inset rim faces copy groups (they are part of the original face's area). Inset fails with `GEOMETRY_ERROR` instead of folding faces over.
- **D12. Bevel.** "Absolute" width: new vertices slide `width` along adjacent edges. Profile: quadratic Bézier through the original corner. Vertices where ≥ 2 beveled edges meet in a way that leaves a hole get an n-gon cap. Requires a closed manifold neighbourhood; otherwise `GEOMETRY_ERROR`.
- **D13. Loop cut.** One cut uses `position` (from the first vertex of `edge`); several cuts are evenly spaced. The ring stops at non-quads, whose edges receive the new vertices (they become n-gons, no cracks).
- **D14. Delete removes orphans.** Deleting faces/edges/vertices also removes edges and vertices left unused by the deleted faces (there are no loose edges in the model). Loose vertices created with `add_vertices` survive until used or deleted.
- **D15. Smooth normals ignore seams.** Smooth faces share normals across edges unless the edge is `sharp` (or a neighbour is flat). UV seams split vertices on export but keep the same normal, so seams never create visible shading creases (the spec mentioned seams as smoothing boundaries; that would make every UV seam visible).
- **D16. Render conventions.** Light comes from the camera's upper right so all six views are readable; back faces (flipped normals) are tinted red so agents spot them. Each caption states the view, which world axes point right/up and the shared scale. In `render_ids`, colors come from a greedy coloring of *screen-space* adjacency (faces that touch in the image always differ), not 3D adjacency.
- **D17. Font.** Space Mono Regular (SIL OFL 1.1, 93 KB) embedded from `assets/fonts`, rasterized with `fontdue`.
- **D18. Output ID lists.** All ID lists in responses use the string form, including `replaced` values (`{"6": "6,14"}`), per §4.4.
- **D19. JSON key order.** `serde_json` with `preserve_order`, so responses start with `object`, `node`, `version`.
- **D20. `mcp` without `--standalone`.** Until the daemon exists (M6), `meshforge mcp` runs the engine in-process.
- **D21. Clippy.** `result_large_err`, `too_many_arguments` and `type_complexity` are allowed workspace-wide.

## M2

- **D22. What is persisted.** Each object is saved to `.meshforge/scene/<object>.mfo`: magic `MFOBJ\0\0\0`, little-endian u32 format version (1), then postcard. Saved: nodes, meshes (with ID counters), groups, edge flags, paint, version, ID watermarks and checkpoints. Not saved: the undo/redo stacks (a restart starts with empty undo; checkpoints are the durable history), ownership claims. A file with another format version is refused with an `IO_ERROR` naming both versions (no silent migration before 1.0). Unreadable files are reported at startup and skipped; the server still starts.
- **D23. Autosave.** Writes are debounced: an object is written 2 s after its last change (atomic temp + rename), deletions remove the file, and everything pending is flushed on shutdown.
- **D24. Undo/redo/rollback are versions.** They bump the object version (agents holding `expected_version` see the change) but are not themselves pushed on the undo stack, except `rollback`, which is undoable. `checkpoint` and `delete_checkpoint` change no geometry and do not bump the version.
- **D25. Pivot presets use the node's own axes.** The spec's `center`, `base` (bottom center), `bounds_min`, `bounds_max`, plus `top`, `left` (−X), `right` (+X), `front` (+Z), `back` (−Z) and `world_origin`, come from the bounding box of the node's mesh in its local frame (or of its subtree if it has no mesh).
- **D26. Pivots on instances.** A mesh shared by several nodes has a single local frame, so moving one node's pivot moves the mesh data; every other node sharing it is compensated so nothing moves in the world, and its pivot moves to the same place relative to its geometry. These nodes are listed in `affected_instances`. Call `make_unique` first to change one instance only.
- **D27. Re-orienting a pivot.** `align_to` aims the node's local Y axis (or `axis`/`node_axis` if given) along `{edge: [a, b]}` (from a to b), `{face_normal: id}` or `{axis: [x, y, z], space}`; `"world"` / `"parent"` reset the axes. The remaining axes are chosen deterministically by the smallest rotation that takes the current Y axis to the target, so they stay as close as possible to where they were. It requires a uniform scale on the node; a result that TRS cannot represent (shear from non-uniform parent scale) is refused with `GEOMETRY_ERROR`.
- **D28. preview_pose semantics.** `poses` maps node names to `{rotation, position, scale}` applied on top of the current transform: rotation (Euler XYZ degrees) and scale about the node's pivot in its own axes, position as an offset in the parent's axes. Nothing is modified; the response gives the posed bounds.
- **D29. Primitive defaults.** `create_box` size defaults to 1 m; cylinders, cones and spheres default to 16 segments (spheres 8 rings). Radii and heights stay required.
- **D30. Numbers in responses.** Coordinates are rounded to 4 decimals and written as f64, so `0.1` appears as `0.1` and not as a widened f32.

## M3

- **D31. ID colors.** `render_ids` colors faces with a greedy coloring of screen-space adjacency over 8 colors (often only 2–3 are needed), modulated by lighting so shape stays readable. Edges are always drawn.
- **D32. Labels.** Face labels sit on the face pixel nearest to its visible centroid; faces smaller than `min_label_area` pixels (default 150) get none, and labels that would overlap a placed one are skipped. The response lists every visible face per view and node, plus `too_small_to_label`, so nothing depends on reading the image alone. With several meshes in the image, face and vertex labels read `node:id`.
- **D33. Vertex visibility.** A vertex is labeled if a covered neighbouring pixel is not in front of it; empty neighbours do not count, so vertices behind a silhouette stay hidden. Vertices exactly on a silhouette edge may be labeled for both the near and far side.
- **D34a. Parameter names follow §14** (`position` for set_pivot, `min_label_area_px`, `cell`/`cells`/`region`/`point_norm` for pick_faces). Earlier names (`pivot`, `rect`, `point`, `rotation_deg`, `offset`) are accepted as aliases.
- **D34. pick_faces resolution.** Picking uses its own 512 px ID buffer of the full view (the same framing as `render` for the same `node`), so results do not depend on the cell size of the image the agent looked at. Regions are normalized view coordinates; grid cells use the grid overlay's lettering (columns A.., rows 1..). `inside` is the fraction of the face's visible pixels inside the region; `min_inside` filters partial faces.
- **D35. Golden images.** Renderer goldens live in `crates/mf-render/tests/golden/`. The comparison allows 0.5 % of pixels to differ by more than 24 per channel, to absorb float differences across platforms. Regenerate with `MESHFORGE_BLESS=1` and review the images.
- **D36. Captions.** When a caption is wider than its cell, the font shrinks (down to 9 px) and spaces are compacted instead of truncating the scale.
