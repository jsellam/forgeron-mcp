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
