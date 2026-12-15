# MeshForge

MeshForge is a headless, CPU-only 3D modeling engine for low-poly game assets, built to be driven by LLM agents. It is a single native binary that serves the [Model Context Protocol](https://modelcontextprotocol.io) and a CLI. No GPU, display or system libraries are needed.

Agents create objects, place primitives, extrude / inset / bevel / loop-cut them, organise parts into node hierarchies with pivots, look at their work through six-view orthographic renders, and export glTF binary (`.glb`).

> Status: milestone M5 (modeling, rendering, GLB export, MCP server, history, persistence, pivots, picking, UVs, painting).

## Build

Needs Rust (see `rust-toolchain.toml`) and a C++ compiler (for the vendored xatlas).

```sh
cargo build --release
./target/release/meshforge tools              # list the tools
./target/release/meshforge tools extrude      # describe one tool (JSON Schema)
```

## Use from an MCP client

MeshForge speaks MCP over stdio:

```sh
meshforge mcp --standalone --project /path/to/project
```

Claude Code:

```sh
claude mcp add meshforge -- meshforge mcp --standalone --project /path/to/project
```

Claude Desktop / Cursor (`claude_desktop_config.json`, `.cursor/mcp.json`):

```json
{ "mcpServers": { "meshforge": { "command": "meshforge", "args": ["mcp", "--standalone", "--project", "/path/to/project"] } } }
```

Relative export paths are resolved against the project directory. The scene is saved automatically to `<project>/.meshforge/scene/` (one file per object) and reloaded at the next start; checkpoints are kept, the undo stack is not.

## A first asset

```text
create_object {"object":"house"}
create_box    {"object":"house","size":[4,3,4],"center":[0,1.5,0]}        → faces.top = "0"
extrude       {"object":"house","selector":"0","distance":1.6,"group":"roof"}
scale         {"object":"house","selector":"0","factor":[1,1,0.02]}         (ridge roof)
inset         {"object":"house","selector":{"faces":"2"},"thickness":0.6,"depth":-0.1}   (door)
render        {"object":"house","overlays":{"pivots":true}}
export_glb    {"object":"house","path":"house.glb"}
```

## Finding faces

Agents rarely know face IDs. Three ways to get them:

1. Roles and lineage in responses: `create_box` returns `faces.top`, `extrude` returns `faces.top` and `faces.sides`.
2. Selectors: `{"normal":{"direction":[0,1,0]}}`, `{"group":"roof"}`, `{"connected_to":12,"stop_at":"sharp_edges"}`, `{"position":{"axis":"y","min":2.5}}`, combinable with `all_of` / `any_of` / `not`.
3. Looking: `render_ids` shows each face's ID on it; `render {"overlays":{"grid":true}}` then `pick_faces {"view":"front","cells":"C5:F8"}` returns what is visible there.

## UVs

```text
unwrap     {"object":"house","method":"box"}            boxy shapes; packs the whole object into [0,1]
auto_seams {"object":"barrel"} then unwrap {"object":"barrel","method":"seams"}
unwrap     {"object":"rock","method":"auto"}             automatic charts (xatlas)
render     {"object":"house","overlays":{"checker":true}}   square, same-size cells = low distortion
render_uvs {"object":"house","face_ids":true}
```

Every UV tool returns statistics: islands, area/angle distortion (1 = none), packing efficiency, overlapping islands, out-of-bounds corners.

## Painting

Objects start in **palette mode**: each face has one flat color from a palette of up to 256, and no UVs are needed.

```text
paint_faces    {"object":"house","selector":{"all":true},"color":"#D8C8A8"}
paint_group    {"object":"house","group":"roof","color":"#8B3A3A"}
```

**Texture mode** paints through the UVs and adds gradients and noise. Unwrap first:

```text
unwrap         {"object":"house","method":"box"}
set_paint_mode {"object":"house","mode":"texture","resolution":512}
paint_gradient {"object":"house","selector":{"normal":{"direction":[1,0,0]}},"from":"#6E5A44","to":"#E8DCC4","axis":"y"}
paint_noise    {"object":"house","selector":{"group":"roof"},"base":"#8B3A3A","variation":0.3,"scale":0.3}
render_texture {"object":"house"}
```

Paint belongs to faces, not to texels. It survives a re-unwrap, and faces split by modeling keep their paint. Renders and exports bake the texture automatically. The GLB carries one material per object, with the palette or baked texture embedded as PNG.

## Conventions

- Meters, right-handed, **+Y up**, assets face **+Z** (glTF conventions). `left` is −X, `right` is +X.
- Rotations: Euler angles in degrees, XYZ order.
- IDs (vertices, edges, faces) are per node mesh and never reused. ID lists are written `"6-9,12"`; inputs also accept arrays.
- Edges are vertex pairs `[a, b]` (or edge IDs).
- Every response carries the object `version`; mutating tools accept `expected_version`.
- Errors are `{ "error": { "code", "message", "hint" } }`.

## Tool overview

| Category | Tools |
|---|---|
| Scene | `server_info`, `list_objects`, `create_object`, `delete_object`, `rename_object`, `claim_object`, `release_object`, `describe` |
| Nodes | `add_node`, `instance_node`, `make_unique`, `remove_node`, `rename_node`, `reparent_node`, `set_transform`, `set_visibility` |
| Primitives | `create_box`, `create_plane`, `create_cylinder`, `create_cone`, `create_sphere` |
| Modeling | `extrude`, `inset`, `bevel`, `loop_cut`, `subdivide`, `move`, `rotate`, `scale`, `mirror`, `delete`, `merge_vertices`, `add_vertices`, `add_face`, `flip_normals`, `set_shading`, `mark_sharp`, `clear_sharp`, groups, `get_geometry`, `validate_mesh`, `select_faces` |
| History | `undo`, `redo`, `checkpoint`, `rollback`, `list_checkpoints`, `delete_checkpoint` |
| Pivots | `set_pivot` (presets, face/edge/vertex/point, `align_to`), `preview_pose` |
| UV | `mark_seams`, `clear_seams`, `auto_seams`, `unwrap` (auto, seams, box, planar, cylinder), `pack_uvs`, `uv_stats`, `render_uvs` |
| Paint | `set_paint_mode` (palette, texture), `get_palette`, `set_palette_color`, `paint_faces`, `paint_group`, `paint_gradient`, `paint_noise`, `clear_paint`, `bake_texture`, `render_texture` |
| Render | `render` (six views, overlays: edges, seams, pivots, vertex/face IDs, grid; `region` zoom), `render_ids` (faces in distinct colors with ID labels), `pick_faces` (faces visible in grid cells, a rectangle or a point) |
| Export | `export_glb`, `export_scene_glb` |

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

See `docs/DECISIONS.md` for design decisions taken during implementation.

## License

Code: MIT. Embedded font Space Mono: SIL Open Font License 1.1 (`assets/fonts/OFL.txt`). Vendored xatlas: MIT (`crates/mf-uv/vendor/xatlas/LICENSE`).
