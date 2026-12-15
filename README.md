# MeshForge

MeshForge is a headless, CPU-only 3D modeling engine for low-poly game assets, built to be driven by LLM agents. It is a single native binary that serves the [Model Context Protocol](https://modelcontextprotocol.io) and a CLI. No GPU, display or system libraries are needed.

Agents create objects, place primitives, extrude / inset / bevel / loop-cut them, organise parts into node hierarchies with pivots, look at their work through six-view orthographic renders, and export glTF binary (`.glb`).

> Status: milestone M3 (adds face picking to M1-M2: modeling, rendering, GLB export, MCP server, history, persistence, pivots).

## Build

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
2. Selectors: `{"normal":{"direction":[0,1,0]}}`, `{"group":"roof"}`, `{"connected_to":"12","stop_at":"sharp"}`, `{"position":{"min":[..],"max":[..]}}`, combinable with `all_of` / `any_of` / `not`.
3. Looking: `render_ids` shows each face's ID on it; `render {"overlays":{"grid":true}}` then `pick_faces {"view":"front","cells":"C5:F8"}` returns what is visible there.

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

Code: MIT. Embedded font Space Mono: SIL Open Font License 1.1 (`assets/fonts/OFL.txt`).
