# Reference fidelity: design

Status: implemented (M9). Approved by the owner (items 1, 2, 3, 4 and 6 of the analysis). Date: 2026-12-15.

Forgeron MCP stays a general-purpose modeler: the tank and the chest below are test cases, not targets. Names, defaults and examples stay domain-neutral; anything stylistic belongs in optional presets.

## Intent

Assets built by agents from a reference picture (the Roblox tank, the treasure chest) miss
details, mostly on faces seen at an angle. Reading the agents' build scripts shows why:

- they spent most of their code re-implementing geometry helpers that Forgeron MCP lacks
  (chamfered and tapered boxes, face frames to place parts on a surface, sweeps along a
  path, edge queries for bevel, a z-fighting checker);
- they could not compare their work with the reference: `render` only gives orthographic
  views with flat light, while references are perspective three-quarter views.

The goal is to make the faithful path the cheap path: a few calls per detail, and a
feedback loop that shows the model next to the reference under the same camera.

## Scope

1. **Perspective camera and reference comparison.** `render` takes a `camera`
   (yaw, pitch, field of view, optional target / distance / zoom, aspect). A new
   `compare_reference` tool loads a PNG or JPEG, renders the object with the same camera
   and aspect, and returns them side by side; when the reference has a plain background,
   it also returns a silhouette comparison (IoU and a difference panel: red where the
   reference has matter the model lacks, blue where the model has extra matter).
2. **Parts on faces.** `place_on_face` adds a primitive (box, cylinder with N sides and an
   optional bevel, cone, sphere) on one or more faces, in the face's own frame (u along the face, v across,
   n out), at a position or in a pattern (center, corners, perimeter, grid, row).
   `face_frame` reports the frame and size of faces so an agent can reason in face
   coordinates.
3. **Edge selectors and richer boxes.** Everywhere edges are accepted (`bevel`,
   `mark_sharp`, `clear_sharp`, `mark_seams`, `clear_seams`, `delete`), an edge selector
   object is accepted too: `{"sharper_than": 30}`, `{"boundary": true}`,
   `{"of_faces": <face selector>}`, `{"border_of": <face selector>}`,
   `{"parallel_to": {"axis": [0,1,0], "max_angle_deg": 10}}`, `{"flag": "sharp"|"seam"}`,
   `{"position": ...}` and `all_of` / `any_of` / `not`. `create_box` gains `taper`
   (top size factors), `shear` (top offset) and `bevel` / `bevel_segments`;
   `create_cylinder` gains `bevel` / `bevel_segments` on its cap edges.
4. **New shapes and duplication.** `create_torus`, `create_tube` (hollow cylinder),
   `lathe` (revolve a profile around local Y), `sweep` (a profile along a 3D path, open or
   closed, mitered corners), `array` (copy faces linearly or around an axis).
6. **Overlap check.** `validate_mesh` reports `z_fighting`: pairs of coplanar faces that
   face the same way and overlap, inside the node and against the other visible nodes of
   the object (world space).

Item 5 (deformers) is out of scope.

## Decisions

- **Camera convention.** The camera orbits `target` (default: bounds center). Yaw 0 looks
  from +Z (the front view), yaw 90 from +X (the right view), yaw -90 from -X; pitch > 0
  looks from above. Distance defaults to the one that fits the bounding sphere in the
  field of view; `zoom` divides it. The light follows the camera like in the
  orthographic views, so a camera render and a view render shade alike.
- **Perspective-correct raster.** Screen vertices carry `w` (view depth; 1 in
  orthographic views). Barycentrics are corrected by `1/w` before depth and attribute
  interpolation, so textures do not swim. Triangles crossing the near plane are dropped
  (the default framing keeps the object in front of the camera).
- **Reference images.** Paths resolve like export paths (relative to the project).
  Formats: PNG (8/16-bit, gray/RGB/RGBA, palette) through `png`, baseline and progressive
  JPEG through `zune-jpeg` (pure Rust). The render uses the reference's aspect ratio.
- **Silhouette.** Background color = median of the border pixels; the background is
  "plain" when 90% of border pixels are within a tolerance of it. Soft shadows (the
  background uniformly darkened) count as background unless `ignore_shadows` is false. Foreground masks of the
  reference and of the render are cropped to their bounding boxes, scaled to a common
  box, and compared (IoU). Without a plain background the comparison is skipped and the
  response says why.
- **Face frame.** n = face normal; v = world +Y projected on the face (−Z on faces looking
  up, +Z on faces looking down); u = v × n. This matches the orthographic views and is
  stable across faces (an edge-based axis flips with the face's aspect ratio). Origin =
  center of the face's bounds in (u, v). Positions are in meters from the origin, or
  `anchor` + `margin`.
- **Parts sink slightly.** A placed part is lowered into the surface by `sink`
  (default 1 mm, at most 25% of its depth) so its bottom never shares the face's plane.
- **Edge selectors resolve on the node's mesh in the tool's space**, then are passed as
  vertex pairs to the existing operations; an empty result is an error with a hint.
- **Box taper and shear** move the top ring of vertices before any bevel; bevel then runs
  on all 12 edges with the existing operation (so the face roles survive: bevel keeps
  face IDs).
- **Sweep frames.** Side = normalize(up × tangent) (up defaults to +Y, or to the
  plane normal of a planar path); when the tangent is parallel to `up`, the side is
  carried from the nearest usable point (backward for leading points), so the profile
  does not twist. Interior corners use the bisector tangent and a miter scale
  1/cos(θ/2), capped at 4.
- **Z-fighting.** Faces are bucketed by quantized plane; two faces are reported when
  their normals agree within 0.5°, their planes are within 0.1 mm + 1e-5 × object size,
  and their triangulated polygons overlap by more than 1e-6 m². Lists are capped at 64.

## Non-goals

- Automatic camera estimation from the reference.
- Booleans.
- Deformers (item 5).
