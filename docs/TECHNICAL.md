# Forgeron MCP: technical documentation

Forgeron MCP is a headless, CPU-only 3D modeling engine for low-poly game assets, built to be driven by LLM agents. It is a single native binary that serves the [Model Context Protocol](https://modelcontextprotocol.io) and a CLI. No GPU, display or system libraries are needed.

Agents create objects, place primitives, extrude / inset / bevel / loop-cut them, organise parts into node hierarchies with pivots, look at their work through six-view orthographic renders or perspective cameras, compare it with a reference picture, and export glTF binary (`.glb`).

> Status: milestone M16: modeling (including extruded outlines, limbs grown step by step, tapered / beveled boxes, tubes, tori, lathe, sweep, arrays, bridges, smoothing groups, edge selectors, parts placed on faces), atomic batches, rendering (orthographic views and perspective cameras, reference comparison with silhouettes and camera fitting), z-fighting and planted-piece checks, GLB export, history, persistence, pivots, picking, UVs, painting (including hand-painted textures: patterns, color ramps, edge highlights, ambient occlusion, material presets, drawings projected on surfaces), PBR materials (metal, roughness, emitted light, occlusion, normal maps from drawn relief and rounded edges, images as decals), daemon, CLI, multiple agents.

## Quick start (Claude Code, about 2 minutes)

1. Install (pick one):

   ```sh
   # macOS / Linux
   curl --proto '=https' --tlsv1.2 -LsSf https://github.com/jsellam/forgeron-mcp/releases/latest/download/forgeron-mcp-installer.sh | sh
   # Windows (PowerShell)
   powershell -ExecutionPolicy Bypass -c "irm https://github.com/jsellam/forgeron-mcp/releases/latest/download/forgeron-mcp-installer.ps1 | iex"
   ```

   The installers put `forgeron-mcp` in `~/.cargo/bin` and add it to your PATH. Open a new terminal afterwards, then check with `forgeron-mcp --version`.

2. Connect Claude Code to a project folder (assets, renders and the saved scene live there):

   ```sh
   claude mcp add forgeron-mcp -- forgeron-mcp mcp --project ~/my-assets
   ```

3. Ask Claude: *"Use Forgeron MCP to model a low-poly wooden crate, render it, and export crate.glb."* The GLB ends up in `~/my-assets`.

Prebuilt binaries: macOS (Apple Silicon, Intel), Linux (x86_64, arm64, glibc 2.35 or newer), Windows (x86_64). Every release on GitHub also has archives with SHA-256 checksums.

## Build from source

Needs Rust (see `rust-toolchain.toml`) and a C and C++ compiler (for the vendored xatlas, and for libdeflate, which compresses exported textures).

```sh
cargo build --release
./target/release/forgeron-mcp tools              # list the tools
./target/release/forgeron-mcp tools extrude      # one tool's options
```

The full tool reference is [TOOLS.md](TOOLS.md), generated from the code.

## Use from an MCP client

```sh
forgeron-mcp mcp --project /path/to/project
```

This is a stdio MCP server that relays to the project's **daemon**, starting it if needed. Every client of a project (MCP agents, the CLI, several agents at once) works on the same live scene.

Claude Code:

```sh
claude mcp add forgeron-mcp -- forgeron-mcp mcp --project /path/to/project
```

Claude Desktop (`claude_desktop_config.json`), Cursor (`.cursor/mcp.json`), Windsurf and other clients that use the same format:

```json
{ "mcpServers": { "forgeron-mcp": { "command": "forgeron-mcp", "args": ["mcp", "--project", "/path/to/project"] } } }
```

On Windows, use the full path to the binary if the client does not see your PATH (`%USERPROFILE%\\.cargo\\bin\\forgeron-mcp.exe`).

VS Code (`.vscode/mcp.json`):

```json
{ "servers": { "forgeron-mcp": { "type": "stdio", "command": "forgeron-mcp", "args": ["mcp", "--project", "${workspaceFolder}"] } } }
```

`forgeron-mcp mcp --standalone` runs the engine inside the MCP process instead, with no daemon. Use it for sandboxes and tests where only one client works on the project: it refuses to start on a project that a daemon or another standalone server has open.

The full catalog is long. Clients that load every tool description into the context can list only what they need, by category or tool name (server, scene and render tools are always listed, and `batch` can still run the others):

```sh
forgeron-mcp mcp --project ~/my-assets --tools nodes,primitives,modeling,placement,history,export
```

Relative export paths are resolved against the project directory. The scene is saved automatically to `<project>/.forgeron-mcp/scene/` (one file per object) and reloaded at the next start. Checkpoints are kept; the undo stack is not.

## Use from the command line

Every tool is a subcommand. The project defaults to the current directory, or use `--project DIR`. The first argument is the object, and options follow the tool's parameters:

```sh
forgeron-mcp create_object house
forgeron-mcp create_box house --size 4,3,4 --center 0,1.5,0
forgeron-mcp extrude house --faces 5 --distance 1.5 --group roof
forgeron-mcp paint_faces house --selector '{"group":"roof"}' --color '#8B3A3A'
forgeron-mcp render house -o house.png        # images default to .forgeron-mcp/renders/
forgeron-mcp describe house --json            # exact JSON instead of a summary
forgeron-mcp call extrude --json '{"object":"house","selector":"5","distance":1}'
forgeron-mcp tools extrude                    # a tool's options
```

- Vectors are written `4,3,4`. Selectors and other objects are JSON, with the shortcuts `--faces 12-16` and `--group roof`.
- `--agent-id` and `--expected-version` pass the common parameters.
- Exit codes: 0 ok, 1 tool error (code and hint on stderr), 2 usage error, 3 daemon unavailable.

`forgeron-mcp run build.fm` runs a script with one command per line, without the `forgeron-mcp` prefix. `#` starts a comment, but a `#` directly followed by text is kept, so `--color #A0522D` works without quotes. The script stops at the first failing line unless you pass `--continue-on-error`.

### Modeling guide

[`MODELING.md`](MODELING.md) explains how to build an asset that matches its reference: silhouette-first block-out, shaping at vertex level, secondary details, checking against the reference, paint and export. It is built into the binary: agents read it with the `guide` tool, people with `forgeron-mcp guide` (overview and topics) or `forgeron-mcp guide blockout` (one topic).

### Live preview in the browser

```sh
forgeron-mcp preview house                    # opens a three.js viewer in your browser
forgeron-mcp preview --open false             # only print the URL
```

The page shows the model as `export_glb` would write it and follows every edit as it is made, so you can watch an agent work. The parts an edit changed light up for a moment, and a list at the bottom left names the latest edits (tool, object, parts, version; click one to show its object); both can be turned off in the panel. The camera follows the model as it grows until you move it, then stays where you put it, even when the object is deleted and built again; `F` hands it back. Drag to orbit, right-drag to pan, scroll to zoom, `F` frames the model, `W` cycles the view modes (shaded, shaded with wireframe or polygon edges, wireframe, edges). The list of modes in the panel also shows one map at a time, unlit and with its stored values: base color, normal, roughness, metallic, occlusion, emissive; an object without that map shows the value it has instead. The side panel sets the sun, sky and environment light, exposure and tone mapping, the cast shadow, the ground (solid, shadow only, none), SSAO (GTAO) and the grid; settings are remembered by the browser. Objects with `maps: "pbr"` have their own environment to reflect (a studio or an outdoor sky, both drawn by the page, or a photographed studio with two softboxes, an HDR image: [Studio Kontrast 04](https://polyhaven.com/a/studio_kontrast_04) by Grzegorz Wronkowski, Poly Haven, CC0), with its rotation and intensity, and a strength for their baked occlusion, which is 0.5 while SSAO is on and 1 otherwise until you set it. Turning off "Environment light" (Lighting) turns off this environment too. Other objects keep the same light whatever these settings. The corner shows faces, triangles, vertices, and draw calls for the model and for the whole frame. Agents open the same page with the `preview` MCP tool.

The viewer is served by the daemon on `127.0.0.1` under a random path, read-only, and only answers requests addressed to the loopback host. Its address is kept in `.forgeron-mcp/preview.json`, so a page left open reconnects by itself when the daemon restarts. three.js is loaded from the jsDelivr CDN (pinned to 0.187.0), so the page needs internet access. Set `FORGERON_MCP_NO_BROWSER=1` to never launch a browser.

### The daemon

The first CLI or MCP call starts the daemon in the background. It serves MCP over Streamable HTTP on `127.0.0.1` and exits after 30 idle minutes (`--idle-timeout`), saving the scene first.

```sh
forgeron-mcp daemon status | start | stop | logs
forgeron-mcp daemon --idle-timeout 2h         # run in the foreground
```

There is one daemon per project, enforced by a lock on `.forgeron-mcp/daemon.lock`. Its port and access token are in `.forgeron-mcp/daemon.json`, readable by you only. Requests need `Authorization: Bearer <token>`, and requests from web browsers (any `Origin` header) are refused. Other HTTP MCP clients can connect to `http://127.0.0.1:<port>/mcp` with that header.

**Several agents** can work at once. Locks are per object, so agents building different objects never wait for each other. Every response carries the object's `version`. Mutating calls accept `expected_version` (CONFLICT if the object changed meanwhile), and `claim_object` reserves an object for one agent (NOT_OWNER for the others; reads stay open). Without an explicit `agent_id`, each MCP session is its own agent.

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

Islands are packed by their real shape. Once the object is painted, `pack_uvs {"object":"house","detail":1}` gives the texels of plain islands to the drawn ones.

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

Paint belongs to faces, not to texels. It survives a re-unwrap, and faces split by modeling keep their paint. Renders and exports bake the textures automatically. The GLB carries one material per object, with the palette or baked texture embedded as PNG, and the other maps below when the object asks for them. `export_glb` and `export_scene_glb` optimize these PNG files without loss: the same pixels in about a quarter fewer bytes, 8-bit RGB when a texture is opaque. Other agents can edit the object meanwhile, and the file holds the version of the response. When two exports write the same path, the one that started later stays on disk, whichever ends first; the other says so in its `warnings`. An object that shows nothing brings no material or texture into the file. The live preview does not optimize.

**Materials.** By default an object has one color texture, with edges and shadows painted into it, on a matte material. `maps: "pbr"` makes it out of metal, varnish, stone or light instead, in either paint mode:

```text
set_paint_mode {"object":"house","mode":"texture","maps":"pbr"}
set_finish     {"object":"house","selector":{"group":"gutter"},"surface":{"metallic":1,"roughness":0.35}}
set_finish     {"object":"house","edges":{"wear":0.4,"wear_metallic":1},"ao":{"strength":0.6}}
```

**Maps.** With `maps: "color"` (the default) the material is the color texture alone, `metallicFactor` 0 and `roughnessFactor` 1. With `"pbr"`, only the maps that are used are written:

| glTF | Holds | Written when |
|---|---|---|
| `baseColorTexture` | the paint, without painted light or shadows (sRGB) | always |
| `normalTexture` | relief and rounded edges, tangent space, green up | it is not neutral everywhere |
| `metallicRoughnessTexture` | roughness in green, metallic in blue (linear) | metallic or roughness vary, or something is occluded; otherwise they are factors |
| `occlusionTexture` | occlusion, in the red of the same image | something is occluded |
| `emissiveTexture` | color × strength, scaled to at most 1 (sRGB), with `KHR_materials_emissive_strength` when the scale is over 1 (not required to open the file) | something glows |

Occlusion gathers ray-cast AO times `ao.strength`, creases, and the cavities of joints and engravings (`relief.cavity`). `edges.highlight` is painted light and is left out; `edges.wear` mixes another material in along convex edges. A pattern's joints are always matte non-metal. In palette mode each entry has its own material (`set_palette_color`), the metallic-roughness and emissive maps use the palette's layout, and there is no normal or occlusion map. `tangents` on the export tools is automatic when left out: written for the meshes that have a normal map. `export_glb` and `export_scene_glb` list the images they wrote with their sizes. `render_texture` shows one channel at a time: `color`, `edges`, `ao`, `roughness`, `metallic`, `occlusion`, `emissive`, `normal` or `height`. Switching `maps` alone loses no setting; converting to palette mode with maps `"color"` drops materials.

**Height.** One function gives the height, in meters, of the surface at a point: the relief of the paint operation (`set_finish` `relief`: joints of a pattern, fine `grain`) plus the relief of the decals that reach it (`height` and `bevel` of their shapes). Within a decal, shapes with the same height and clip shape form one relief, where the highest rise wins; different heights, and separate decals, add up. The shape of the mesh does not change. The normal map is the slope of that function, measured across one texel in the mesh's local space, so UV seams and island rotation do not matter; slopes are capped at 75°. A bevel follows a named curve of the distance to the outline, from the outline inward: `smoothstep` (default), `linear`, `cubic_in`, `cubic_out`, `cubic_in_out` or `circ_out`. `edges.round` adds to the normal map a rounding of hard edges; keep it under the width of the faces beside the edge.

**Border of the islands.** The color of each UV island is spread over `padding_px` texels around it, for the smaller copies of the texture that viewers show from afar. With `maps: "pbr"` the default is max(4, resolution / 256): 4 up to 1024, 8 at 2048, 16 at 4096.

**Mirrored meshes.** `mirror` gives the new faces the UVs of the old ones, so both halves show the same texels. The drawings that reach the mirrored faces get their mirror image, unless they have it or are symmetric. Where a face shares its texels with its mirror image, each shape of a drawing is painted once, with the largest coverage of its images, so that nothing is painted twice at the plane. The images that a second plane makes are in another drawing, `<name>_mirror`, right after the first: both are baked as one, as long as the first is not drawn again with other shapes or removed.

**Relief.** `render` lights an object with its normal map as glTF viewers do, so an engraving or a rivet can be checked without opening the file. It also shows what those viewers get wrong. The tools say so in `warnings`, with `maps: "pbr"` only:

| Warning | When | Tools |
|---|---|---|
| Relief too fine | a line or joint under 3 texels, a bevel or rounded edge under 2, a pixel of a height map under 1; names the resolution that is enough, and the `pack_uvs` weight when other nodes can give up texels | `set_finish`, `paint_material`, `paint_decal`, `bake_texture` |
| Mirrored nodes | relief on a node with a negative scale: some viewers show it inverted | `bake_texture`, `export_glb`, `export_scene_glb` |
| Uneven scale | relief on a node whose largest world scale is over 1.05 times its smallest: it looks too steep or too flat | `bake_texture`, `export_glb`, `export_scene_glb` |

The last two give the calls that apply the scale of one node to its mesh and keep its place, its pivot and its drawings; bake again for the next node.

**Images.** `paint_decal` draws a PNG or JPEG file as a shape or as a height map:

```text
paint_decal {"object":"house","name":"sign","at":{"point":[0,1.5,2],"normal":[0,0,1]},
             "shapes":[{"image":{"path":"refs/logo.png","size":[0.4,0.2]},"fill":"#202028","height":-0.02,"bevel":0.08}]}
paint_decal {"object":"house","name":"carving","at":{"point":[1,1.5,2],"normal":[0,0,1]},
             "shapes":[{"image":{"path":"refs/carving.png","size":[0.5,0.5],"mode":"height"},"height":0.01}]}
```

With `mode: "mask"` (default) the image is a black and white shape: its opaque part if it has transparency, else its white part, and `invert` swaps them. With `mode: "height"` it is a height map: mid-grey is the surface, white `+height`, black `-height`. Files over 64 MB or 8192 px on a side are refused. The pixels are copied into the object and saved in its `.mfo` as a grayscale PNG of at most 1024 px on a side, 16 bits when the file has 16: about 30 KB for a logo, 2 MB at most. The file is not read again.

**Scene files.** A `.mfo` file is the magic `MFOBJ`, a format version and the object encoded with postcard, images and checkpoints included. This build writes version 5 and also reads versions 3 and 4, checkpoints included: their objects get `maps: "color"` and bake as before. A file is rewritten in version 5 at its next change, and older builds then refuse it. Images that neither the object nor its checkpoints use are left out when saving. A damaged file whose nodes are not a tree, or whose texture resolution or padding is out of range, is refused as unreadable. Other damage can load; an object with infinite or missing numbers in its geometry is not exported, and a material out of range is brought back in it.

## Conventions

- Meters, right-handed, **+Y up**, assets face **+Z** (glTF conventions). `left` is −X, `right` is +X.
- Rotations: Euler angles in degrees, XYZ order.
- IDs (vertices, edges, faces) are per node mesh and never reused. ID lists are written `"6-9,12"`; inputs also accept arrays.
- Edges are vertex pairs `[a, b]` (or edge IDs).
- Every response carries the object `version`; mutating tools accept `expected_version`.
- Errors are `{ "error": { "code", "message", "hint" } }`.
- Overlapping parts never share a plane: when a part sits on or into another (trim on a body, a rail ending inside a post), its faces stick out or sit back by at least 1-2 mm. Coplanar overlapping faces flicker in game engines (z-fighting). Agents get this rule in the MCP instructions, `server_info` (`modeling_rules`) and the descriptions of the tools that place geometry.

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
| Paint | `set_paint_mode` (palette, texture; maps color, pbr), `get_palette`, `set_palette_color`, `paint_faces`, `paint_group`, `paint_gradient`, `paint_noise`, `paint_ramp`, `paint_pattern`, `paint_material`, `set_finish`, `paint_decal`, `list_decals`, `remove_decal`, `clear_paint`, `bake_texture`, `render_texture` |
| Render | `render` (six views, overlays: edges, seams, pivots, vertex/face IDs, grid; `region` zoom), `render_ids` (faces in distinct colors with ID labels), `pick_faces` (faces visible in grid cells, a rectangle or a point), `preview` (live three.js viewer in the browser) |
| Export | `export_glb`, `export_scene_glb` |

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

See `docs/DECISIONS.md` for design decisions taken during implementation and `docs/RELEASING.md` for cutting a release. `docs/TOOLS.md` is regenerated with `FORGERON_MCP_BLESS=1 cargo test -p fm-tools --test tools_doc` (a test fails when it is stale).

## License

Code: MIT. Embedded font Space Mono: SIL Open Font License 1.1 (`assets/fonts/OFL.txt`). Vendored xatlas: MIT (`crates/fm-uv/vendor/xatlas/LICENSE`). Exported textures are compressed with oxipng (MIT) and libdeflate (MIT, C code built from source by the Apache-2.0 crates `libdeflater` and `libdeflate-sys`).
