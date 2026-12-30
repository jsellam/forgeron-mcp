//! Modeling, selection and validation tools (§14.4, §14.5).

use super::common::*;
use super::decals::MAX_DECALS;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::math::{euler_xyz_deg, round_vec};
use fm_core::ops::{self, Direction};
use fm_core::{
    Axis, EdgeList, EdgeRef, ErrorCode, IdList, Mesh, OpReport, Selector, ToolError, ToolResult,
    format_ids,
};
use fm_paint::symmetry::{MirroredDrawing, mirror_drawings, reflection};
use fm_scene::{MeshId, Object};
use glam::{Mat3, Mat4, Vec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum faces returned by get_geometry.
pub const GEOMETRY_CAP: usize = 2000;

/// Result of a mesh operation run through [`mesh_op`].
pub struct MeshOpOut<R> {
    pub r: R,
    pub rep: OpReport,
    pub node: String,
    pub version: u64,
    pub node_created: bool,
    /// Other nodes sharing the edited mesh.
    pub instances: Vec<String>,
}

impl<R> MeshOpOut<R> {
    /// Add `affected_instances` / `node_created` to a response.
    pub fn extra(&self, m: &mut Map<String, Value>) {
        if !self.instances.is_empty() {
            m.insert("affected_instances".into(), json!(self.instances));
        }
        if self.node_created {
            m.insert("node_created".into(), json!(true));
        }
    }
}

/// Run an operation on a node's mesh inside an atomic object mutation.
/// The closure gets the mesh and the node's world matrix.
pub fn mesh_op<R>(
    ctx: &ToolContext,
    object: &str,
    node: Option<&str>,
    parent: Option<&str>,
    f: impl FnOnce(&mut Mesh, Mat4) -> ToolResult<R>,
) -> ToolResult<MeshOpOut<R>> {
    mesh_op_then(ctx, object, node, parent, f, |_, _, r| Ok(r))
}

/// The same, then `then` in the same mutation, for what goes with the mesh in the object.
fn mesh_op_then<R, S>(
    ctx: &ToolContext,
    object: &str,
    node: Option<&str>,
    parent: Option<&str>,
    f: impl FnOnce(&mut Mesh, Mat4) -> ToolResult<R>,
    then: impl FnOnce(&mut Object, MeshId, R) -> ToolResult<S>,
) -> ToolResult<MeshOpOut<S>> {
    let ((r, rep, name, created, instances), version) =
        ctx.engine.mutate(ctx, object, |o: &mut Object| {
            let (id, created) = node_or_create(o, node, parent)?;
            let world = o.world_matrix(id);
            let name = o.node_name(id).to_string();
            let mesh = o.mesh_mut(id);
            mesh.begin_op();
            let r = f(mesh, world).map_err(|e| ctx_err(e, object, &name))?;
            let rep = mesh.end_op();
            let mid = o.node(id).mesh.unwrap();
            let instances: Vec<String> = o
                .mesh_users(mid)
                .into_iter()
                .filter(|&n| n != id)
                .map(|n| o.node_name(n).to_string())
                .collect();
            let r = then(o, mid, r)?;
            Ok((r, rep, name, created, instances))
        })?;
    Ok(MeshOpOut {
        r,
        rep,
        node: name,
        version,
        node_created: created,
        instances,
    })
}

fn ctx_err(mut e: ToolError, object: &str, node: &str) -> ToolError {
    if e.code == ErrorCode::NotFound && !e.message.contains(" of object ") {
        e.message = format!("{} in node '{node}' of object '{object}'", e.message);
    }
    e
}

/// Run a read-only closure on a node's mesh.
fn read_mesh<R>(
    ctx: &ToolContext,
    object: &str,
    node: Option<&str>,
    f: impl FnOnce(&Object, fm_scene::NodeId, &Mesh) -> ToolResult<R>,
) -> ToolResult<(R, u64, String)> {
    ctx.engine.read(object, |o| {
        let id = o.resolve_node(node)?;
        let mesh = o.require_mesh(id)?;
        let name = o.node_name(id).to_string();
        let r = f(o, id, mesh).map_err(|e| ctx_err(e, object, &name))?;
        Ok((r, o.version, name))
    })
}

fn validate_group(g: &Option<String>) -> ToolResult<()> {
    if let Some(g) = g {
        fm_scene::validate_name("group", g)?;
    }
    Ok(())
}

fn finish<R>(object: &str, out: &MeshOpOut<R>, extra: Value) -> ToolOutput {
    let mut m = resp(object, Some(&out.node), out.version);
    if let Value::Object(e) = extra {
        m.extend(e);
    }
    report_json(&out.rep, &mut m);
    out.extra(&mut m);
    ToolOutput::json(Value::Object(m))
}

// ------------------------------------------------------------------ params

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RegionMode {
    /// Treat the selection as one connected region (default).
    #[default]
    Region,
    /// Process each face separately.
    Individual,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum DirectionParam {
    /// "normal": along the region's average normal.
    Normal(NormalWord),
    /// A vector in the node's local space (length ignored).
    Vector([f32; 3]),
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NormalWord {
    Normal,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtrudeParams {
    pub object: String,
    /// Node (default: root).
    #[serde(default)]
    pub node: Option<String>,
    /// Faces to extrude.
    pub selector: Selector,
    /// Distance in meters (negative pushes inward).
    pub distance: f32,
    #[serde(default)]
    pub mode: RegionMode,
    /// "normal" (default) or a local-space vector [x,y,z].
    #[serde(default)]
    pub direction: Option<DirectionParam>,
    /// Add the new side faces to this group.
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum StepScale {
    /// Same factor both ways.
    Uniform(f32),
    /// [right, up].
    PerAxis([f32; 2]),
}

/// One step, in the frame of the current end face: right and up as when looking at it. Fields apply in this order; omitted ones do nothing.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StepParam {
    /// Shrink into the face by this width first, leaving a flat rim (meters).
    #[serde(default)]
    pub inset: Option<f32>,
    /// Move out along the face's current normal, creating sides (meters, negative = inward). Without it the step only reshapes the end.
    #[serde(default)]
    pub extrude: Option<f32>,
    /// Flatten the section, 0-1: 1 makes a clean, planar end when the starting faces are curved (a rounded palm, a head, a shoulder).
    #[serde(default)]
    pub flat: Option<f32>,
    /// Round the section, 0-1: pulls it toward the ellipse that fits in it (needs more than 4 corners: select 2x2 faces or more).
    #[serde(default)]
    pub round: Option<f32>,
    /// Slide the end [right, up] (meters).
    #[serde(default)]
    pub offset: Option<[f32; 2]>,
    /// Scale the end: a factor or [right, up].
    #[serde(default)]
    pub scale: Option<StepScale>,
    /// Bend: turn the end toward its [right, up], in degrees. The next steps go that way.
    #[serde(default)]
    pub tilt: Option<[f32; 2]>,
    /// Turn the end around its normal, counter-clockwise, in degrees.
    #[serde(default)]
    pub twist: Option<f32>,
    /// Turn the end to face this direction (vector in the node's local space).
    #[serde(default)]
    pub aim: Option<[f32; 3]>,
    /// Do this step this many times (1-64, default 1): curves, segments.
    #[serde(default)]
    pub repeat: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtrudeStepsParams {
    pub object: String,
    /// Node (default: root).
    #[serde(default)]
    pub node: Option<String>,
    /// Starting face, or neighbouring faces moved as one section.
    pub selector: Selector,
    /// Steps in order (1-64).
    pub steps: Vec<StepParam>,
    /// Close the end on a single point: horns, claws, hair locks (default false).
    #[serde(default)]
    pub point: bool,
    /// Add the new side faces and the end to this group.
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InsetParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    /// Inset distance in the face plane (meters).
    pub thickness: f32,
    /// Then move the inner faces along their normal (negative = into the surface).
    #[serde(default)]
    pub depth: f32,
    #[serde(default)]
    pub mode: RegionMode,
    /// Add the rim faces to this group.
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BevelParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Edges to bevel.
    pub edges: EdgeList,
    /// Distance the new edges slide along adjacent edges (meters).
    pub width: f32,
    /// Number of segments of the rounded profile (default 1 = chamfer).
    #[serde(default = "one")]
    pub segments: u32,
    /// Add the new faces to this group.
    #[serde(default)]
    pub group: Option<String>,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LoopCutParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// An edge of the quad ring to cut across, as [a, b] (preferred) or an edge ID.
    pub edge: EdgeRef,
    /// Number of loops (default 1).
    #[serde(default = "one")]
    pub cuts: u32,
    /// With one cut: position along the edge from `a` (0-1, default 0.5).
    #[serde(default = "half")]
    pub position: f32,
}

fn half() -> f32 {
    0.5
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubdivideParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    /// Cuts per edge (default 1).
    #[serde(default = "one")]
    pub cuts: u32,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Faces whose vertices move (or use `vertices`).
    #[serde(default)]
    pub selector: Option<Selector>,
    /// Vertex IDs to move.
    #[serde(default)]
    pub vertices: Option<IdList>,
    /// Offset [x,y,z] in meters.
    #[serde(default)]
    pub offset: Option<[f32; 3]>,
    /// Or: move the selection's bounds center to this point.
    #[serde(default)]
    pub to: Option<[f32; 3]>,
    /// "local" (default, node space) or "world".
    #[serde(default)]
    pub space: ParamSpace,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RotateParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub selector: Option<Selector>,
    #[serde(default)]
    pub vertices: Option<IdList>,
    /// Euler degrees, XYZ order.
    pub rotation_deg: [f32; 3],
    /// "selection_center" (default), "node_origin" or a point [x,y,z].
    #[serde(default)]
    pub pivot: Option<PivotParam>,
    #[serde(default)]
    pub space: ParamSpace,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScaleParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub selector: Option<Selector>,
    #[serde(default)]
    pub vertices: Option<IdList>,
    /// Scale factor [x,y,z].
    pub factor: [f32; 3],
    /// "selection_center" (default), "node_origin" or a point [x,y,z].
    #[serde(default)]
    pub pivot: Option<PivotParam>,
    #[serde(default)]
    pub space: ParamSpace,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MirrorParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Mirror across the plane where this coordinate is 0.
    pub axis: Axis,
    /// Vertices closer than this to the plane are welded (default 0.0001).
    #[serde(default = "thr")]
    pub merge_threshold: f32,
    /// Plane through the node origin ("local", default) or the world origin ("world").
    #[serde(default)]
    pub space: ParamSpace,
}

fn thr() -> f32 {
    1e-4
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Faces to delete (vertices/edges left unused are removed too).
    #[serde(default)]
    pub faces: Option<Selector>,
    /// Edges to delete, with the faces using them.
    #[serde(default)]
    pub edges: Option<EdgeList>,
    /// Vertices to delete, with the faces using them.
    #[serde(default)]
    pub vertices: Option<IdList>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Vertices to consider (default: all).
    #[serde(default)]
    pub vertices: Option<IdList>,
    /// Merge vertices closer than this (default 0.0001). Ignored with collapse=true.
    #[serde(default = "thr")]
    pub distance: f32,
    /// Merge all given vertices into one at their center.
    #[serde(default)]
    pub collapse: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddVerticesParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// If `node` does not exist, create it under this parent.
    #[serde(default)]
    pub parent: Option<String>,
    /// Positions in node-local space.
    pub positions: Vec<[f32; 3]>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddFaceParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Vertex IDs, counter-clockwise seen from the front side.
    pub vertices: IdList,
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SelectorParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ShadingMode {
    Flat,
    Smooth,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShadingParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    pub mode: ShadingMode,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SmoothingParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Auto smooth: neighbouring faces share a smoothing group when the angle between them is at most this many degrees (0-180; 30-45 suits most models).
    #[serde(default)]
    pub angle: Option<f32>,
    /// With `angle`: only these faces (default: the whole node).
    #[serde(default)]
    pub selector: Option<Selector>,
    /// Or one face selector per smoothing group. A face may be in several: neighbours that share a group are smoothed together. Faces in none keep their shading.
    #[serde(default)]
    pub groups: Option<Vec<Selector>>,
    /// Or true: each named face group of the node is a smoothing group.
    #[serde(default)]
    pub from_face_groups: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BridgeEndParam {
    /// A connected face region, removed by the bridge.
    #[serde(default)]
    pub faces: Option<Selector>,
    /// Or the boundary edges of an opening, one loop or one chain.
    #[serde(default)]
    pub edges: Option<EdgeList>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BridgeParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// First end: {"faces":selector} or {"edges":[...]}.
    pub a: BridgeEndParam,
    /// Second end, with as many outline edges as the first.
    pub b: BridgeEndParam,
    /// Rows of faces between the two ends (1-64, default 1).
    #[serde(default = "one")]
    pub segments: u32,
    /// Turn the matching of closed loops by this many edges (default 0 = shortest connection).
    #[serde(default)]
    pub twist: i32,
    /// Add the new faces to this group.
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EdgesParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub edges: EdgeList,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    pub group: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupNameParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub group: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeOptParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GeometryPart {
    Positions,
    Faces,
    Uvs,
    Edges,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetGeometryParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Restrict to these faces (default: all faces, if under the size cap).
    #[serde(default)]
    pub selector: Option<Selector>,
    /// Parts to return (default ["positions","faces"]). "edges" lists edges with seam/sharp flags.
    #[serde(default)]
    pub include: Option<Vec<GeometryPart>>,
    /// Coordinates in "local" (default) or "world" space.
    #[serde(default)]
    pub space: ParamSpace,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RadialParam {
    /// Rotation axis in the node's local space (default [0,1,0]).
    #[serde(default)]
    pub axis: Option<[f32; 3]>,
    /// A point on the axis (default the node origin).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Total angle covered (default 360: copies evenly around the circle; otherwise the last copy lands on this angle).
    #[serde(default)]
    pub angle_deg: Option<f32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArrayParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Faces to copy (default: the whole mesh).
    #[serde(default)]
    pub selector: Option<Selector>,
    /// Total number of instances including the original (2-256).
    pub count: u32,
    /// Linear array: offset between consecutive copies, in the node's local space (meters).
    #[serde(default)]
    pub offset: Option<[f32; 3]>,
    /// Radial array around an axis.
    #[serde(default)]
    pub radial: Option<RadialParam>,
    /// Add the copies' faces to this group.
    #[serde(default)]
    pub group: Option<String>,
}

// ------------------------------------------------------------------ registry

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "extrude",
            "modeling",
            Mutate,
            Object,
            "Extrude faces: the selected faces move by `distance` and side faces are created. Region mode (default) keeps neighbours connected; \
individual extrudes each face. Returns top (moved faces) and sides. Example: extrude {\"object\":\"house\",\"selector\":{\"faces\":\"0\"},\"distance\":1.5,\"group\":\"roof\"}",
            extrude,
        ),
        ToolSpec::new(
            "extrude_steps",
            "modeling",
            Mutate,
            Object,
            "Grow a limb out of a face in one call: a list of steps, each one extruding, scaling, bending or rounding the end where the \
previous one left it. The result stays one skin with the part it starts from: fingers out of a palm, arms, necks, horns, branches, spouts, \
handles. `tilt` bends the way (right, up of the face), `aim` points it in a direction, `repeat` makes curves, `point` closes the tip. \
Neighbouring limbs start with an `inset` so that they do not share edges. Returns top (the end), sides and rings (side faces per step, to \
branch off again). Example: extrude_steps {\"object\":\"tree\",\"selector\":\"4\",\"steps\":[{\"inset\":0.02,\"extrude\":0.4,\"scale\":0.8},\
{\"extrude\":0.2,\"tilt\":[0,15],\"scale\":0.85,\"repeat\":3}],\"point\":true}",
            extrude_steps,
        ),
        ToolSpec::new(
            "inset",
            "modeling",
            Mutate,
            Object,
            "Inset faces: shrink them inside their outline by `thickness`, creating rim faces; `depth` then pushes them in/out (windows, panels). \
Returns inner and rim. Example: inset {\"object\":\"house\",\"selector\":{\"faces\":\"2\"},\"thickness\":0.3,\"depth\":-0.05}",
            inset,
        ),
        ToolSpec::new(
            "bevel",
            "modeling",
            Mutate,
            Object,
            "Bevel (chamfer or round) edges by `width`; segments > 1 rounds them. Edges are vertex pairs [[a,b],...], edge IDs, or an edge selector \
such as {\"sharper_than\":30} (every hard edge), {\"border_of\":{\"group\":\"lid\"}}, {\"parallel_to\":{\"axis\":[0,1,0]}} combined with all_of / any_of / not. \
Returns faces_created and caps. Example: bevel {\"object\":\"crate\",\"edges\":{\"sharper_than\":30},\"width\":0.03}",
            bevel,
        ),
        ToolSpec::new(
            "bridge",
            "modeling",
            Mutate,
            Object,
            "Connect two openings of the same node with new faces: join two parts into one skin (a neck between head and body, a pipe between \
two flanges), or cut a hole through a part by bridging two opposite inset faces. Each end is a face region (removed) or the boundary edges of an \
opening; both need the same number of outline edges. Parts in different nodes: join_nodes first. Returns faces_created. \
Example: bridge {\"object\":\"frame\",\"a\":{\"faces\":\"2\"},\"b\":{\"faces\":\"9\"},\"segments\":3}",
            bridge,
        ),
        ToolSpec::new(
            "loop_cut",
            "modeling",
            Mutate,
            Object,
            "Insert edge loops across the ring of quads that contains `edge`. Returns edge_loops (vertex pairs) and replaced (face lineage). \
Example: loop_cut {\"object\":\"house\",\"edge\":[0,4],\"cuts\":2}",
            loop_cut,
        ),
        ToolSpec::new(
            "subdivide",
            "modeling",
            Mutate,
            Object,
            "Subdivide faces (quads into grids, triangles into triangles, n-gons around a center with cuts=1). Neighbours get the new edge vertices. \
Example: subdivide {\"object\":\"ground\",\"selector\":{\"all\":true},\"cuts\":2}",
            subdivide,
        ),
        ToolSpec::new(
            "move",
            "modeling",
            Mutate,
            Object,
            concat!(
                "Move vertices (of selected faces, or listed) by `offset`, or move their bounds center `to` a point. Space local (default) or world. ",
                crate::overlap_hint!(),
                " Example: move {\"object\":\"house\",\"selector\":{\"group\":\"roof\"},\"offset\":[0,0.5,0]}"
            ),
            move_tool,
        ),
        ToolSpec::new(
            "rotate",
            "modeling",
            Mutate,
            Object,
            "Rotate vertices by Euler degrees (XYZ) around a pivot (selection_center default, node_origin, or a point). \
Example: rotate {\"object\":\"tree\",\"selector\":{\"all\":true},\"rotation_deg\":[0,45,0]}",
            rotate,
        ),
        ToolSpec::new(
            "scale",
            "modeling",
            Mutate,
            Object,
            "Scale vertices by factor [x,y,z] around a pivot (selection_center default). Example: scale {\"object\":\"house\",\"selector\":{\"group\":\"roof\"},\"factor\":[1.1,1,1.1]}",
            scale,
        ),
        ToolSpec::new(
            "array",
            "modeling",
            Mutate,
            Object,
            "Copy faces several times in the same mesh: linearly (`offset` per step) or around an axis (`radial`). \
`count` includes the original. Copies keep paint, UVs, groups and sharp/seam flags. Use it for fence posts, stairs, shelves, columns, \
windows along a facade, spokes or teeth around a hub. Returns copies (faces per copy). \
Example: array {\"object\":\"fence\",\"node\":\"posts\",\"count\":6,\"offset\":[0.8,0,0]}",
            array,
        ),
        ToolSpec::new(
            "mirror",
            "modeling",
            Mutate,
            Object,
            "Mirror the node's whole mesh across the plane axis=0 (through the node origin), welding vertices on the plane. \
Faces lying on the plane are deleted. Typical use: model the +X half, delete faces on x=0, mirror axis x. The new faces share the texels of the old ones: paint and pack the UVs of the half first, and its drawings get their mirror image too (`drawings_mirrored`). A drawing made afterwards needs `mirror` in paint_decal. Example: mirror {\"object\":\"car\",\"node\":\"body\",\"axis\":\"x\"}",
            mirror,
        ),
        ToolSpec::new(
            "delete",
            "modeling",
            Mutate,
            Object,
            "Delete faces (selector), edges or vertices (with the faces that use them). Unused vertices and edges left behind are removed. \
Example: delete {\"object\":\"house\",\"faces\":{\"faces\":\"3\"}}",
            delete,
        ),
        ToolSpec::new(
            "merge_vertices",
            "modeling",
            Mutate,
            Object,
            "Merge vertices closer than `distance` (default all vertices of the node), or collapse listed vertices into one. Returns merged (removed → kept). \
Example: merge_vertices {\"object\":\"car\",\"node\":\"body\",\"distance\":0.001}",
            merge_vertices,
        ),
        ToolSpec::new(
            "add_vertices",
            "modeling",
            Mutate,
            Object,
            concat!(
                "Add loose vertices (node-local positions); connect them with add_face. ",
                crate::overlap_hint!(),
                " Example: add_vertices {\"object\":\"sign\",\"positions\":[[0,0,0],[1,0,0],[1,1,0]]}"
            ),
            add_vertices,
        ),
        ToolSpec::new(
            "add_face",
            "modeling",
            Mutate,
            Object,
            "Create a face from existing vertices, counter-clockwise seen from its front. Example: add_face {\"object\":\"sign\",\"vertices\":[0,1,2]}",
            add_face,
        ),
        ToolSpec::new(
            "flip_normals",
            "modeling",
            Mutate,
            Object,
            "Reverse the winding (normal direction) of faces. Back faces render red-tinted. Example: flip_normals {\"object\":\"house\",\"selector\":{\"faces\":\"4\"}}",
            flip_normals,
        ),
        ToolSpec::new(
            "set_shading",
            "modeling",
            Mutate,
            Object,
            "Set faces to flat or smooth shading (smooth normals stop at sharp edges). Example: set_shading {\"object\":\"ball\",\"selector\":{\"all\":true},\"mode\":\"smooth\"}",
            set_shading,
        ),
        ToolSpec::new(
            "set_smoothing_groups",
            "modeling",
            Mutate,
            Object,
            "Smooth faces in groups, as smoothing groups do in other 3D tools: shading is round inside a group and breaks between groups. \
Give `angle` (auto smooth: the usual choice), `groups` (one selector per group) or `from_face_groups`. Faces become smooth and the edges \
between groups become sharp, so later edits keep the groups; mark_sharp / clear_sharp adjust single edges, set_shading mode=flat undoes it. \
Returns the groups. Check with render overlays {\"smoothing\":true}. Example: set_smoothing_groups {\"object\":\"bottle\",\"angle\":35}; \
set_smoothing_groups {\"object\":\"car\",\"node\":\"body\",\"groups\":[{\"group\":\"hood\"},{\"group\":\"roof\"}]}",
            set_smoothing_groups,
        ),
        ToolSpec::new(
            "list_smoothing_groups",
            "modeling",
            Read,
            Object,
            "List the smoothing groups of a node (connected smooth faces not separated by sharp edges, largest first) and its flat faces. \
Example: list_smoothing_groups {\"object\":\"bottle\"}",
            list_smoothing_groups,
        ),
        ToolSpec::new(
            "mark_sharp",
            "modeling",
            Mutate,
            Object,
            "Mark edges sharp (they split smooth shading). Edges are vertex pairs, edge IDs or an edge selector. \
Example: mark_sharp {\"object\":\"car\",\"node\":\"body\",\"edges\":{\"sharper_than\":40}}",
            mark_sharp,
        ),
        ToolSpec::new(
            "clear_sharp",
            "modeling",
            Mutate,
            Object,
            "Clear the sharp flag of edges. Example: clear_sharp {\"object\":\"car\",\"node\":\"body\",\"edges\":[[3,7]]}",
            clear_sharp,
        ),
        ToolSpec::new(
            "set_group",
            "modeling",
            Mutate,
            Object,
            "Add faces to a named group (created if needed). Faces may belong to several groups. Example: set_group {\"object\":\"house\",\"selector\":{\"faces\":\"5-9\"},\"group\":\"walls\"}",
            set_group,
        ),
        ToolSpec::new(
            "remove_from_group",
            "modeling",
            Mutate,
            Object,
            "Remove faces from a group. Example: remove_from_group {\"object\":\"house\",\"selector\":{\"faces\":\"5\"},\"group\":\"walls\"}",
            remove_from_group,
        ),
        ToolSpec::new(
            "delete_group",
            "modeling",
            Mutate,
            Object,
            "Delete a group (its faces are kept). Example: delete_group {\"object\":\"house\",\"group\":\"walls\"}",
            delete_group,
        ),
        ToolSpec::new(
            "list_groups",
            "modeling",
            Read,
            Object,
            "List the groups of a node's mesh with face counts and IDs. Example: list_groups {\"object\":\"house\"}",
            list_groups,
        ),
        ToolSpec::new(
            "get_geometry",
            "modeling",
            Read,
            Object,
            "Return raw geometry for selected faces: positions, faces (vertex IDs), uvs, edges (vertex pairs with flags). Capped at 2000 faces. \
Example: get_geometry {\"object\":\"house\",\"selector\":{\"group\":\"roof\"},\"include\":[\"positions\",\"faces\"]}",
            get_geometry,
        ),
        ToolSpec::new(
            "validate_mesh",
            "modeling",
            Read,
            Object,
            "Check a mesh: non-manifold edges, open boundaries, flipped neighbours, degenerate faces, non-planar n-gons, isolated vertices, inside-out, \
and z_fighting: coplanar faces facing the same way that overlap, inside the node or against the object's other visible nodes (they flicker in engines; \
move one part 1-2 mm). Also counts the disconnected pieces (shells) and warns about those planted into another one of the same color \
(sunk_shells): limbs that should be one skin with the body. With all_nodes=true, checks every visible mesh node in one call. \
Example: validate_mesh {\"object\":\"house\",\"node\":\"roof\"}",
            validate_mesh,
        ),
        ToolSpec::new(
            "select_faces",
            "selection",
            Read,
            Object,
            "Evaluate a selector and return the matching face IDs (nothing is stored). Use it to check a selector before an edit. \
Example: select_faces {\"object\":\"house\",\"selector\":{\"normal\":{\"direction\":[0,1,0],\"max_angle_deg\":30}}}",
            select_faces,
        ),
    ]
}

// ------------------------------------------------------------------ handlers

fn extrude(ctx: &ToolContext, p: ExtrudeParams) -> ToolResult<ToolOutput> {
    validate_group(&p.group)?;
    let dir = match p.direction {
        None | Some(DirectionParam::Normal(_)) => Direction::Normal,
        Some(DirectionParam::Vector(v)) => Direction::Vector(vec3(v, "direction")?),
    };
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let faces = p.selector.eval_nonempty(mesh, world)?;
        let r = ops::extrude(
            mesh,
            &faces,
            p.distance,
            p.mode == RegionMode::Individual,
            dir,
        )?;
        if let Some(g) = &p.group {
            mesh.add_to_group(g, r.sides.iter().copied());
        }
        Ok(r)
    })?;
    Ok(finish(
        &p.object,
        &out,
        json!({ "faces": { "top": ids(out.r.top.iter().copied()), "sides": ids(out.r.sides.iter().copied()) } }),
    ))
}

/// Most sections one `extrude_steps` call may create.
const MAX_SECTIONS: usize = 256;

fn build_steps(params: &[StepParam]) -> ToolResult<Vec<ops::Step>> {
    if !(1..=64).contains(&params.len()) {
        return Err(ToolError::invalid(format!(
            "give 1 to 64 steps, got {}",
            params.len()
        )));
    }
    let mut out = Vec::new();
    for (i, s) in params.iter().enumerate() {
        let bad = |what: &str| ToolError::invalid(format!("step {i}: {what}"));
        let pair = |v: Option<[f32; 2]>, name: &str| -> ToolResult<Vec2> {
            let v = Vec2::from(v.unwrap_or_default());
            if v.is_finite() {
                Ok(v)
            } else {
                Err(bad(&format!("{name} must be finite")))
            }
        };
        let inset = s.inset.unwrap_or(0.0);
        if !(inset >= 0.0 && inset.is_finite()) {
            return Err(bad("inset must be 0 or more"));
        }
        let extrude = s.extrude.unwrap_or(0.0);
        let twist = s.twist.unwrap_or(0.0);
        if !extrude.is_finite() || !twist.is_finite() {
            return Err(bad("extrude and twist must be finite"));
        }
        let scale = match s.scale {
            None => Vec2::ONE,
            Some(StepScale::Uniform(k)) => Vec2::splat(k),
            Some(StepScale::PerAxis(k)) => Vec2::from(k),
        };
        if !(scale.is_finite() && scale.min_element() > 0.0) {
            return Err(bad("scale must be positive").hint("use `point` to close the end"));
        }
        let (flat, round) = (s.flat.unwrap_or(0.0), s.round.unwrap_or(0.0));
        if ![flat, round].iter().all(|k| (0.0..=1.0).contains(k)) {
            return Err(bad("flat and round must be between 0 and 1"));
        }
        let aim = s.aim.map(|a| vec3(a, "aim")).transpose()?;
        if aim.is_some_and(|a| a.length_squared() < 1e-12) {
            return Err(bad("aim must not be zero"));
        }
        let repeat = s.repeat.unwrap_or(1);
        if !(1..=64).contains(&repeat) {
            return Err(bad("repeat must be between 1 and 64"));
        }
        let tilt = pair(s.tilt, "tilt")?;
        let step = ops::Step {
            inset,
            extrude,
            offset: pair(s.offset, "offset")?,
            scale,
            flat,
            round,
            tilt: Vec2::new(tilt.x.to_radians(), tilt.y.to_radians()),
            twist: twist.to_radians(),
            aim,
        };
        if step == ops::Step::default() {
            return Err(bad("nothing to do").hint(
                "give at least one of extrude, inset, scale, tilt, twist, aim, offset, flat or round",
            ));
        }
        out.extend(std::iter::repeat_n(step, repeat as usize));
    }
    if out.len() > MAX_SECTIONS {
        return Err(ToolError::invalid(format!(
            "{} sections with the repeats: at most {MAX_SECTIONS}",
            out.len()
        )));
    }
    Ok(out)
}

fn extrude_steps(ctx: &ToolContext, p: ExtrudeStepsParams) -> ToolResult<ToolOutput> {
    validate_group(&p.group)?;
    let steps = build_steps(&p.steps)?;
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let faces = p.selector.eval_nonempty(mesh, world)?;
        let r = ops::extrude_steps(mesh, &faces, &steps, p.point)?;
        if let Some(g) = &p.group {
            mesh.add_to_group(g, r.rings.iter().flatten().chain(&r.top).copied());
        }
        Ok(r)
    })?;
    let rings: Vec<Value> = out.r.rings.iter().map(|r| ids(r.iter().copied())).collect();
    let mut extra = json!({
        "faces": { "top": ids(out.r.top.iter().copied()), "sides": ids(out.r.rings.iter().flatten().copied()) },
        "rings": rings,
    });
    if !out.r.folded.is_empty() {
        extra["warnings"] = json!([format!(
            "the surface folds over itself at section(s) {} (counting repeats, from 0): bend less, extrude further or scale down first",
            format_ids(out.r.folded.iter().map(|&i| i as u32))
        )]);
    }
    Ok(finish(&p.object, &out, extra))
}

fn inset(ctx: &ToolContext, p: InsetParams) -> ToolResult<ToolOutput> {
    validate_group(&p.group)?;
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let faces = p.selector.eval_nonempty(mesh, world)?;
        let r = ops::inset(
            mesh,
            &faces,
            p.thickness,
            p.depth,
            p.mode == RegionMode::Individual,
        )?;
        if let Some(g) = &p.group {
            mesh.add_to_group(g, r.rim.iter().copied());
        }
        Ok(r)
    })?;
    Ok(finish(
        &p.object,
        &out,
        json!({ "faces": { "inner": ids(out.r.inner.iter().copied()), "rim": ids(out.r.rim.iter().copied()) } }),
    ))
}

fn bevel(ctx: &ToolContext, p: BevelParams) -> ToolResult<ToolOutput> {
    validate_group(&p.group)?;
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let edges = p.edges.resolve(mesh, world)?;
        let r = ops::bevel(mesh, &edges, p.width, p.segments)?;
        if let Some(g) = &p.group {
            mesh.add_to_group(g, r.strips.iter().chain(&r.caps).copied());
        }
        Ok(r)
    })?;
    let created: Vec<u32> = out.r.strips.iter().chain(&out.r.caps).copied().collect();
    Ok(finish(
        &p.object,
        &out,
        json!({ "faces_created": ids(created), "faces": { "strips": ids(out.r.strips.iter().copied()), "caps": ids(out.r.caps.iter().copied()) } }),
    ))
}

fn loop_cut(ctx: &ToolContext, p: LoopCutParams) -> ToolResult<ToolOutput> {
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, _| {
        let (_, [a, b]) = mesh.resolve_edge(p.edge)?;
        let (a, b) = match p.edge {
            EdgeRef::Pair([x, y]) => (x, y),
            _ => (a, b),
        };
        ops::loop_cut(mesh, a, b, p.cuts, p.position)
    })?;
    Ok(finish(
        &p.object,
        &out,
        json!({ "edge_loops": out.r.edge_loops, "faces_created": ids(out.rep.faces_created.iter().copied()) }),
    ))
}

fn subdivide(ctx: &ToolContext, p: SubdivideParams) -> ToolResult<ToolOutput> {
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let faces = p.selector.eval_nonempty(mesh, world)?;
        ops::subdivide(mesh, &faces, p.cuts)
    })?;
    Ok(finish(
        &p.object,
        &out,
        json!({ "faces_created": ids(out.r.iter().copied()) }),
    ))
}

/// Vertices from `selector` or `vertices` (exactly one).
fn pick_verts(
    mesh: &Mesh,
    world: Mat4,
    selector: &Option<Selector>,
    vertices: &Option<IdList>,
) -> ToolResult<BTreeSet<u32>> {
    match (selector, vertices) {
        (Some(s), None) => Ok(ops::verts_of_faces(mesh, &s.eval_nonempty(mesh, world)?)),
        (None, Some(v)) => {
            let set: BTreeSet<u32> = v.0.iter().copied().collect();
            ops::check_verts(mesh, &set)?;
            Ok(set)
        }
        _ => Err(ToolError::invalid(
            "give exactly one of `selector` or `vertices`",
        )),
    }
}

fn pivot_point(
    mesh: &Mesh,
    verts: &BTreeSet<u32>,
    pivot: &Option<PivotParam>,
    world: Mat4,
    space: ParamSpace,
) -> Vec3 {
    match pivot {
        None | Some(PivotParam::Named(PivotName::SelectionCenter)) => {
            let c = ops::bounds_center(mesh, verts);
            if space == ParamSpace::World {
                world.transform_point3(c)
            } else {
                c
            }
        }
        Some(PivotParam::Named(PivotName::NodeOrigin)) => {
            if space == ParamSpace::World {
                world.transform_point3(Vec3::ZERO)
            } else {
                Vec3::ZERO
            }
        }
        Some(PivotParam::Point(p)) => Vec3::from(*p),
    }
}

fn move_tool(ctx: &ToolContext, p: MoveParams) -> ToolResult<ToolOutput> {
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let verts = pick_verts(mesh, world, &p.selector, &p.vertices)?;
        let offset_space = match (p.offset, p.to) {
            (Some(o), None) => vec3(o, "offset")?,
            (None, Some(t)) => {
                let c = ops::bounds_center(mesh, &verts);
                let c = if p.space == ParamSpace::World {
                    world.transform_point3(c)
                } else {
                    c
                };
                vec3(t, "to")? - c
            }
            _ => return Err(ToolError::invalid("give exactly one of `offset` or `to`")),
        };
        let m = Mat4::from_translation(offset_space);
        let m = if p.space == ParamSpace::World {
            world_to_local_xf(world, m)
        } else {
            m
        };
        ops::transform_verts(mesh, &verts, m)
    })?;
    Ok(finish(&p.object, &out, json!({ "moved_vertices": out.r })))
}

fn rotate(ctx: &ToolContext, p: RotateParams) -> ToolResult<ToolOutput> {
    let q = euler_xyz_deg(p.rotation_deg);
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let verts = pick_verts(mesh, world, &p.selector, &p.vertices)?;
        let pv = pivot_point(mesh, &verts, &p.pivot, world, p.space);
        let m = Mat4::from_translation(pv) * Mat4::from_quat(q) * Mat4::from_translation(-pv);
        let m = if p.space == ParamSpace::World {
            world_to_local_xf(world, m)
        } else {
            m
        };
        ops::transform_verts(mesh, &verts, m)
    })?;
    Ok(finish(
        &p.object,
        &out,
        json!({ "rotated_vertices": out.r }),
    ))
}

fn scale(ctx: &ToolContext, p: ScaleParams) -> ToolResult<ToolOutput> {
    let f = vec3(p.factor, "factor")?;
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let verts = pick_verts(mesh, world, &p.selector, &p.vertices)?;
        let pv = pivot_point(mesh, &verts, &p.pivot, world, p.space);
        if p.space == ParamSpace::World {
            let m = Mat4::from_translation(pv) * Mat4::from_scale(f) * Mat4::from_translation(-pv);
            ops::transform_verts(mesh, &verts, world_to_local_xf(world, m))
        } else {
            ops::scale(mesh, &verts, f, pv)
        }
    })?;
    Ok(finish(&p.object, &out, json!({ "scaled_vertices": out.r })))
}

fn mirror(ctx: &ToolContext, p: MirrorParams) -> ToolResult<ToolOutput> {
    let out = mesh_op_then(
        ctx,
        &p.object,
        p.node.as_deref(),
        None,
        |mesh, world| {
            let (origin, n) = if p.space == ParamSpace::World {
                let n = Mat3::from_mat4(world).transpose() * p.axis.unit();
                (
                    world.inverse().transform_point3(Vec3::ZERO),
                    n.normalize_or_zero(),
                )
            } else {
                (Vec3::ZERO, p.axis.unit())
            };
            let r = ops::mirror_plane(mesh, origin, n, p.merge_threshold)?;
            Ok((r, reflection(origin, n)))
        },
        |o, mesh, (r, across)| {
            let originals = r.originals.iter().copied().collect();
            let drawings = mirror_drawings(o, mesh, across, &originals, MAX_DECALS)?;
            Ok((r, drawings))
        },
    )?;
    let (r, drawings) = &out.r;
    let mut extra = json!({
        "faces_created": ids(r.faces_created.iter().copied()),
        "welded_vertices": ids(r.welded_vertices.iter().copied()),
        "plane_faces_deleted": ids(r.faces_deleted.iter().copied()),
    });
    describe_mirrored(drawings, extra.as_object_mut().unwrap());
    Ok(finish(&p.object, &out, extra))
}

/// Say that `flip: false` was turned off in these drawings.
pub(super) fn flip_warning(names: &[String]) -> String {
    format!(
        "the mirrored copy of these drawings is on the texels of the drawing, or needs an image of its own, so every shape is flipped in it now (`flip`: false does not hold): '{}'",
        names.join("', '")
    )
}

/// Say which drawings follow the new half, and what may surprise.
pub(super) fn describe_mirrored(drawings: &[MirroredDrawing], m: &mut Map<String, Value>) {
    let mirrored = drawings.iter().filter(|d| d.image);
    let list: Vec<Value> = mirrored
        .map(|d| match &d.added {
            Some(added) => json!({ "name": d.name, "added": added }),
            None => json!({ "name": d.name }),
        })
        .collect();
    if !list.is_empty() {
        m.insert("drawings_mirrored".into(), json!(list));
    }
    let named = |f: fn(&MirroredDrawing) -> bool| -> Option<Vec<String>> {
        let names = drawings.iter().filter(|d| f(d));
        let names: Vec<String> = names.map(|d| d.name.clone()).collect();
        (!names.is_empty()).then_some(names)
    };
    let warnings: Vec<String> = [
        named(|d| d.crosses).map(|n| format!(
            "drawings that cross the plane and are not symmetric now show their mirror image over the half that was there: '{}'. Draw them with `symmetric` in paint_decal",
            n.join("', '")
        )),
        named(|d| d.flipped).map(|n| flip_warning(&n)),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !warnings.is_empty() {
        m.insert("warnings".into(), json!(warnings));
    }
}

fn array(ctx: &ToolContext, p: ArrayParams) -> ToolResult<ToolOutput> {
    validate_group(&p.group)?;
    if !(2..=256).contains(&p.count) {
        return Err(ToolError::invalid(
            "count must be between 2 and 256 (it includes the original)",
        ));
    }
    let xfs: Vec<Mat4> = match (&p.offset, &p.radial) {
        (Some(o), None) => {
            let o = vec3(*o, "offset")?;
            (1..p.count)
                .map(|i| Mat4::from_translation(o * i as f32))
                .collect()
        }
        (None, Some(r)) => {
            let axis = vec3(r.axis.unwrap_or([0.0, 1.0, 0.0]), "radial.axis")?.normalize_or_zero();
            if axis == Vec3::ZERO {
                return Err(ToolError::invalid("radial.axis must be a non-zero vector"));
            }
            let c = vec3(r.center.unwrap_or([0.0; 3]), "radial.center")?;
            let total = r.angle_deg.unwrap_or(360.0);
            if !total.is_finite() || total == 0.0 || total.abs() > 360.0 {
                return Err(ToolError::invalid(
                    "radial.angle_deg must be in [-360, 360] and not 0",
                ));
            }
            let step = if (total.abs() - 360.0).abs() < 1e-4 {
                total / p.count as f32
            } else {
                total / (p.count - 1) as f32
            };
            (1..p.count)
                .map(|i| {
                    Mat4::from_translation(c)
                        * Mat4::from_axis_angle(axis, (step * i as f32).to_radians())
                        * Mat4::from_translation(-c)
                })
                .collect()
        }
        _ => {
            return Err(ToolError::invalid(
                "give exactly one of `offset` or `radial`",
            ));
        }
    };
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let faces = match &p.selector {
            Some(s) => s.eval_nonempty(mesh, world)?,
            None => mesh.face_ids().into_iter().collect(),
        };
        let copies = ops::duplicate_faces(mesh, &faces, &xfs)?;
        if let Some(g) = &p.group {
            mesh.add_to_group(g, copies.iter().flatten().copied());
        }
        Ok(copies)
    })?;
    let copies: Vec<Value> = out.r.iter().map(|c| ids(c.iter().copied())).collect();
    Ok(finish(
        &p.object,
        &out,
        json!({ "copies": copies, "faces_created": ids(out.r.iter().flatten().copied()) }),
    ))
}

fn delete(ctx: &ToolContext, p: DeleteParams) -> ToolResult<ToolOutput> {
    let n = p.faces.is_some() as u8 + p.edges.is_some() as u8 + p.vertices.is_some() as u8;
    if n != 1 {
        return Err(ToolError::invalid(
            "give exactly one of `faces`, `edges` or `vertices`",
        ));
    }
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        if let Some(s) = &p.faces {
            let f = s.eval_nonempty(mesh, world)?;
            ops::delete_faces(mesh, &f)
        } else if let Some(e) = &p.edges {
            let edges = e.resolve(mesh, world)?;
            ops::delete_edges(mesh, &edges)
        } else {
            let v: BTreeSet<u32> = p.vertices.as_ref().unwrap().0.iter().copied().collect();
            ops::delete_vertices(mesh, &v)
        }
    })?;
    Ok(finish(&p.object, &out, json!({})))
}

fn merge_vertices(ctx: &ToolContext, p: MergeParams) -> ToolResult<ToolOutput> {
    if p.collapse && p.vertices.as_ref().is_none_or(|v| v.0.len() < 2) {
        return Err(ToolError::invalid("collapse needs at least two `vertices`"));
    }
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, _| {
        let set = p
            .vertices
            .as_ref()
            .map(|v| v.0.iter().copied().collect::<BTreeSet<u32>>());
        ops::merge_vertices(mesh, set.as_ref(), p.distance, p.collapse)
    })?;
    let merged: BTreeMap<String, u32> = out.r.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    Ok(finish(
        &p.object,
        &out,
        json!({ "merged": merged, "merged_count": out.r.len() }),
    ))
}

fn add_vertices(ctx: &ToolContext, p: AddVerticesParams) -> ToolResult<ToolOutput> {
    let out = mesh_op(
        ctx,
        &p.object,
        p.node.as_deref(),
        p.parent.as_deref(),
        |mesh, _| ops::add_vertices(mesh, &p.positions),
    )?;
    Ok(finish(&p.object, &out, json!({})))
}

fn add_face(ctx: &ToolContext, p: AddFaceParams) -> ToolResult<ToolOutput> {
    validate_group(&p.group)?;
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, _| {
        let f = ops::add_face(mesh, &p.vertices.0)?;
        if let Some(g) = &p.group {
            mesh.add_to_group(g, [f]);
        }
        Ok(f)
    })?;
    Ok(finish(&p.object, &out, json!({ "face": out.r })))
}

fn flip_normals(ctx: &ToolContext, p: SelectorParams) -> ToolResult<ToolOutput> {
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let f = p.selector.eval_nonempty(mesh, world)?;
        ops::flip_normals(mesh, &f)
    })?;
    Ok(finish(&p.object, &out, json!({ "flipped": out.r })))
}

fn set_shading(ctx: &ToolContext, p: ShadingParams) -> ToolResult<ToolOutput> {
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let f = p.selector.eval_nonempty(mesh, world)?;
        ops::set_shading(mesh, &f, p.mode == ShadingMode::Smooth)
    })?;
    Ok(finish(&p.object, &out, json!({ "faces_changed": out.r })))
}

/// Groups listed in a response; the rest is only counted.
const GROUPS_LISTED: usize = 32;

fn smoothing_json(g: &ops::SmoothingGroups) -> Value {
    json!({
        "group_count": g.groups.len(),
        "groups": g.groups.iter().take(GROUPS_LISTED)
            .map(|f| json!({ "faces": ids(f.iter().copied()), "count": f.len() }))
            .collect::<Vec<_>>(),
        "flat_faces": ids(g.flat.iter().copied()),
    })
}

fn set_smoothing_groups(ctx: &ToolContext, p: SmoothingParams) -> ToolResult<ToolOutput> {
    let modes = p.angle.is_some() as u8 + p.groups.is_some() as u8 + p.from_face_groups as u8;
    if modes != 1 {
        return Err(ToolError::invalid(
            "give exactly one of `angle`, `groups` or `from_face_groups`",
        ));
    }
    if p.selector.is_some() && p.angle.is_none() {
        return Err(ToolError::invalid("`selector` goes with `angle`"));
    }
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let changed = if let Some(angle) = p.angle {
            let faces = match &p.selector {
                Some(s) => s.eval_nonempty(mesh, world)?,
                None => mesh.face_ids().into_iter().collect(),
            };
            ops::smooth_by_angle(mesh, &faces, angle)?
        } else {
            let sets: Vec<BTreeSet<u32>> = match &p.groups {
                Some(g) => g
                    .iter()
                    .map(|s| s.eval_nonempty(mesh, world))
                    .collect::<ToolResult<_>>()?,
                None => mesh
                    .groups
                    .values()
                    .filter(|g| !g.is_empty())
                    .cloned()
                    .collect(),
            };
            if sets.is_empty() {
                return Err(ToolError::invalid("there are no groups to smooth")
                    .hint("make face groups with set_group, or use `angle`"));
            }
            ops::smooth_by_groups(mesh, &sets)?
        };
        Ok((changed, ops::smoothing_groups(mesh)))
    })?;
    let (changed, groups) = &out.r;
    let mut m = resp(&p.object, Some(&out.node), out.version);
    m.insert("edges_changed".into(), json!(changed));
    if let Value::Object(g) = smoothing_json(groups) {
        m.extend(g);
    }
    out.extra(&mut m);
    Ok(ToolOutput::json(Value::Object(m)))
}

fn list_smoothing_groups(ctx: &ToolContext, p: NodeOptParams) -> ToolResult<ToolOutput> {
    let (g, version, node) = read_mesh(ctx, &p.object, p.node.as_deref(), |_, _, mesh| {
        Ok(ops::smoothing_groups(mesh))
    })?;
    let mut m = resp(&p.object, Some(&node), version);
    if let Value::Object(g) = smoothing_json(&g) {
        m.extend(g);
    }
    Ok(ToolOutput::json(Value::Object(m)))
}

fn bridge(ctx: &ToolContext, p: BridgeParams) -> ToolResult<ToolOutput> {
    validate_group(&p.group)?;
    let end = |e: &BridgeEndParam, name: &str, mesh: &Mesh, world: Mat4| match (&e.faces, &e.edges)
    {
        (Some(f), None) => Ok(ops::BridgeEnd::Faces(f.eval_nonempty(mesh, world)?)),
        (None, Some(e)) => Ok(ops::BridgeEnd::Edges(e.resolve(mesh, world)?)),
        _ => Err(ToolError::invalid(format!(
            "`{name}` needs exactly one of `faces` or `edges`"
        ))),
    };
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let (a, b) = (end(&p.a, "a", mesh, world)?, end(&p.b, "b", mesh, world)?);
        let faces = ops::bridge(mesh, &a, &b, p.segments, p.twist)?;
        if let Some(g) = &p.group {
            mesh.add_to_group(g, faces.iter().copied());
        }
        Ok(faces)
    })?;
    Ok(finish(
        &p.object,
        &out,
        json!({ "faces_created": ids(out.r.iter().copied()) }),
    ))
}

fn edge_flag(ctx: &ToolContext, p: EdgesParams, seam: bool, value: bool) -> ToolResult<ToolOutput> {
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let edges = p.edges.resolve(mesh, world)?;
        ops::set_edge_flag(mesh, &edges, seam, value)
    })?;
    Ok(finish(&p.object, &out, json!({ "edges_changed": out.r })))
}

fn mark_sharp(ctx: &ToolContext, p: EdgesParams) -> ToolResult<ToolOutput> {
    edge_flag(ctx, p, false, true)
}

fn clear_sharp(ctx: &ToolContext, p: EdgesParams) -> ToolResult<ToolOutput> {
    edge_flag(ctx, p, false, false)
}

pub fn mark_seams_impl(ctx: &ToolContext, p: EdgesParams, value: bool) -> ToolResult<ToolOutput> {
    edge_flag(ctx, p, true, value)
}

fn set_group(ctx: &ToolContext, p: GroupParams) -> ToolResult<ToolOutput> {
    fm_scene::validate_name("group", &p.group)?;
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let f = p.selector.eval_nonempty(mesh, world)?;
        mesh.add_to_group(&p.group, f.iter().copied());
        Ok(mesh.groups[&p.group].len())
    })?;
    Ok(finish(
        &p.object,
        &out,
        json!({ "group": p.group, "face_count": out.r }),
    ))
}

fn remove_from_group(ctx: &ToolContext, p: GroupParams) -> ToolResult<ToolOutput> {
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, world| {
        let f = p.selector.eval_nonempty(mesh, world)?;
        let g = mesh
            .groups
            .get_mut(&p.group)
            .ok_or_else(|| ToolError::not_found(format!("group '{}' does not exist", p.group)))?;
        for x in f {
            g.remove(&x);
        }
        Ok(g.len())
    })?;
    Ok(finish(
        &p.object,
        &out,
        json!({ "group": p.group, "face_count": out.r }),
    ))
}

fn delete_group(ctx: &ToolContext, p: GroupNameParams) -> ToolResult<ToolOutput> {
    let out = mesh_op(ctx, &p.object, p.node.as_deref(), None, |mesh, _| {
        mesh.groups
            .remove(&p.group)
            .ok_or_else(|| ToolError::not_found(format!("group '{}' does not exist", p.group)))?;
        Ok(())
    })?;
    Ok(finish(
        &p.object,
        &out,
        json!({ "group": p.group, "deleted": true }),
    ))
}

fn list_groups(ctx: &ToolContext, p: NodeOptParams) -> ToolResult<ToolOutput> {
    let (g, v, node) = read_mesh(ctx, &p.object, p.node.as_deref(), |_, _, mesh| {
        Ok(mesh.groups.iter().map(|(k, s)| json!({ "group": k, "face_count": s.len(), "faces": format_ids(s.iter().copied()) })).collect::<Vec<_>>())
    })?;
    let mut m = resp(&p.object, Some(&node), v);
    m.insert("groups".into(), json!(g));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn get_geometry(ctx: &ToolContext, p: GetGeometryParams) -> ToolResult<ToolOutput> {
    let include = p
        .include
        .clone()
        .unwrap_or(vec![GeometryPart::Positions, GeometryPart::Faces]);
    let (body, v, node) = read_mesh(ctx, &p.object, p.node.as_deref(), |o, id, mesh| {
        let world = o.world_matrix(id);
        let faces: BTreeSet<u32> = match &p.selector {
            Some(s) => s.eval(mesh, world)?,
            None => mesh.face_ids().into_iter().collect(),
        };
        if faces.len() > GEOMETRY_CAP {
            return Err(ToolError::new(
                ErrorCode::TooLarge,
                format!(
                    "{} faces selected; get_geometry returns at most {GEOMETRY_CAP}",
                    faces.len()
                ),
            )
            .hint("narrow the selection with a selector (group, normal, position, faces)"));
        }
        let xf = |q: Vec3| {
            if p.space == ParamSpace::World {
                world.transform_point3(q)
            } else {
                q
            }
        };
        let mut m = Map::new();
        let verts = ops::verts_of_faces(mesh, &faces);
        if include.contains(&GeometryPart::Positions) {
            let pos: BTreeMap<String, [f64; 3]> = verts
                .iter()
                .map(|&v| (v.to_string(), round_vec(xf(mesh.vertex(v).unwrap()))))
                .collect();
            m.insert("positions".into(), json!(pos));
        }
        if include.contains(&GeometryPart::Faces) {
            let fs: BTreeMap<String, &Vec<u32>> = faces
                .iter()
                .map(|&f| (f.to_string(), &mesh.face(f).unwrap().verts))
                .collect();
            m.insert("faces".into(), json!(fs));
        }
        if include.contains(&GeometryPart::Uvs) {
            let uv: BTreeMap<String, Value> = faces
                .iter()
                .map(|&f| {
                    let face = mesh.face(f).unwrap();
                    (
                        f.to_string(),
                        face.uvs
                            .as_ref()
                            .map(|u| {
                                json!(
                                    u.iter()
                                        .map(|x| [
                                            fm_core::math::round4(x.x),
                                            fm_core::math::round4(x.y)
                                        ])
                                        .collect::<Vec<_>>()
                                )
                            })
                            .unwrap_or(Value::Null),
                    )
                })
                .collect();
            m.insert("uvs".into(), json!(uv));
        }
        if include.contains(&GeometryPart::Edges) {
            let mut keys = BTreeSet::new();
            for &f in &faces {
                for (a, b) in mesh.face(f).unwrap().half_edges() {
                    keys.insert(fm_core::mesh::edge_key(a, b));
                }
            }
            let es: Vec<Value> = keys
                .iter()
                .map(|&(a, b)| {
                    let e = mesh.edge_between(a, b).unwrap();
                    let mut v = json!({ "id": mesh.edge_id(a, b), "v": [a, b] });
                    if e.seam {
                        v["seam"] = json!(true);
                    }
                    if e.sharp {
                        v["sharp"] = json!(true);
                    }
                    v
                })
                .collect();
            m.insert("edges".into(), json!(es));
        }
        m.insert("space".into(), json!(p.space));
        m.insert("face_count".into(), json!(faces.len()));
        Ok(m)
    })?;
    let mut m = resp(&p.object, Some(&node), v);
    m.extend(body);
    Ok(ToolOutput::json(Value::Object(m)))
}

/// Maximum z-fighting pairs listed.
const Z_FIGHTING_CAP: usize = 64;

/// Visible mesh nodes of an object with their world matrices.
fn visible_meshes(o: &Object) -> Vec<(fm_scene::NodeId, &Mesh, Mat4)> {
    o.subtree(o.root())
        .into_iter()
        .filter(|&id| o.effective_visible(id))
        .filter_map(|id| o.node_mesh(id).map(|m| (id, m, o.world_matrix(id))))
        .collect()
}

/// Z-fighting pairs involving `only` (or all pairs), as JSON, plus the total count.
fn z_fighting_json(o: &Object, only: Option<fm_scene::NodeId>) -> (Vec<Value>, usize) {
    let mut nodes = visible_meshes(o);
    if let Some(id) = only
        && !nodes.iter().any(|n| n.0 == id)
        && let Some(m) = o.node_mesh(id)
    {
        nodes.push((id, m, o.world_matrix(id))); // a hidden node checked on request
    }
    let items: Vec<(&Mesh, Mat4)> = nodes.iter().map(|n| (n.1, n.2)).collect();
    let pairs: Vec<ops::Overlap> = ops::coplanar_overlaps(&items)
        .into_iter()
        .filter(|ov| only.is_none_or(|id| nodes[ov.a.0].0 == id || nodes[ov.b.0].0 == id))
        .collect();
    let total = pairs.len();
    let list = pairs
        .into_iter()
        .take(Z_FIGHTING_CAP)
        .map(|ov| {
            // the checked node first
            let (a, b) = if only.is_some_and(|id| nodes[ov.b.0].0 == id && nodes[ov.a.0].0 != id) {
                (ov.b, ov.a)
            } else {
                (ov.a, ov.b)
            };
            json!({
                "node": o.node_name(nodes[a.0].0),
                "face": a.1,
                "other_node": o.node_name(nodes[b.0].0),
                "other_face": b.1,
                "area": fm_core::math::round4(ov.area * 1e4) / 1e4,
            })
        })
        .collect();
    (list, total)
}

/// Maximum planted pieces listed.
const SUNK_CAP: usize = 32;

/// The disconnected pieces of a mesh.
pub(super) struct Pieces {
    pub count: usize,
    /// Pieces planted into another one of the same material: `(faces, into, buried)`.
    pub sunk: Vec<(Vec<u32>, Vec<u32>, f32)>,
}

/// Pieces of a mesh; the same paint stands for the same material, so that a button on a
/// coat is not reported.
pub(super) fn pieces(o: &Object, mesh: fm_scene::MeshId) -> Pieces {
    let m = o.mesh(mesh);
    let shells = ops::shells(m);
    let paint = &o.state.paint;
    let main_paint: Vec<Option<u16>> = shells
        .iter()
        .map(|s| {
            let mut n: BTreeMap<Option<u16>, usize> = BTreeMap::new();
            for &f in s {
                *n.entry(m.face(f).unwrap().paint).or_default() += 1;
            }
            n.into_iter().max_by_key(|x| x.1).and_then(|x| x.0)
        })
        .collect();
    let kind = |slot: Option<u16>| paint.ops.get(usize::from(slot?)).map(|op| &op.kind);
    let same = |a: usize, b: usize| {
        let (a, b) = (main_paint[a], main_paint[b]);
        a == b || (paint.mode == fm_scene::PaintMode::Texture && kind(a) == kind(b))
    };
    let sunk = ops::sunk_shells(m, &shells, same)
        .into_iter()
        .map(|s| (shells[s.shell].clone(), shells[s.into].clone(), s.buried))
        .collect();
    Pieces {
        count: shells.len(),
        sunk,
    }
}

impl Pieces {
    fn json(&self) -> Value {
        let list: Vec<Value> = self
            .sunk
            .iter()
            .take(SUNK_CAP)
            .map(|(f, into, buried)| {
                json!({
                    "faces": ids(f.iter().copied()),
                    "into": ids(into.iter().copied()),
                    "buried": fm_core::math::round4(*buried),
                })
            })
            .collect();
        json!(list)
    }

    fn warning(&self) -> Option<String> {
        (!self.sunk.is_empty()).then(|| {
            format!(
                "{} of {} separate pieces are planted into another one of the same color. If they are one material (fingers in a \
palm, a neck in a head), make them one skin: delete the piece and grow it from the other's faces with extrude_steps, or join \
the two with bridge. Fine as they are for distinct things (planks, hair locks, bolts)",
                self.sunk.len(),
                self.count
            )
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ValidateParams {
    pub object: String,
    /// Node to check (default: root).
    #[serde(default)]
    pub node: Option<String>,
    /// Check every visible mesh node of the object (node is then ignored).
    #[serde(default)]
    pub all_nodes: bool,
    /// Look for z-fighting (default true).
    #[serde(default = "yes")]
    pub z_fighting: bool,
}

fn yes() -> bool {
    true
}

fn validate_mesh(ctx: &ToolContext, p: ValidateParams) -> ToolResult<ToolOutput> {
    if p.all_nodes {
        let (body, v) = ctx.engine.read(&p.object, |o| {
            let mut nodes = Map::new();
            let mut valid = true;
            let mut issues = Vec::new();
            let mut warnings = Vec::new();
            for (id, mesh, _) in visible_meshes(o) {
                let pieces = pieces(o, o.node(id).mesh.unwrap());
                if let Some(w) = pieces.warning() {
                    warnings.push(format!("{}: {w}", o.node_name(id)));
                }
                let r = ops::validate(mesh);
                valid &= r.valid;
                for i in &r.issues {
                    if !i.contains("boundary edge") {
                        issues.push(format!("{}: {i}", o.node_name(id)));
                    }
                }
                nodes.insert(
                    o.node_name(id).to_string(),
                    json!({
                        "valid": r.valid,
                        "closed": r.closed,
                        "issues": r.issues,
                        "shells": pieces.count,
                        "sunk_shells": pieces.sunk.len(),
                    }),
                );
            }
            let mut body = Map::new();
            body.insert("valid".into(), json!(valid));
            if p.z_fighting {
                let (list, total) = z_fighting_json(o, None);
                if total > 0 {
                    issues.push(format!(
                        "{total} z-fighting pair(s): offset one of the parts by 1-2 mm"
                    ));
                }
                body.insert("z_fighting".into(), json!(list));
                body.insert("z_fighting_count".into(), json!(total));
            }
            body.insert("issues".into(), json!(issues));
            if !warnings.is_empty() {
                body.insert("warnings".into(), json!(warnings));
            }
            body.insert("nodes".into(), Value::Object(nodes));
            Ok((body, o.version))
        })?;
        let mut m = resp(&p.object, None, v);
        m.extend(body);
        return Ok(ToolOutput::json(Value::Object(m)));
    }
    let ((r, zf, pieces), v, node) =
        read_mesh(ctx, &p.object, p.node.as_deref(), |o, id, mesh| {
            let r = ops::validate(mesh);
            let zf = p.z_fighting.then(|| z_fighting_json(o, Some(id)));
            Ok((r, zf, pieces(o, o.node(id).mesh.unwrap())))
        })?;
    let mut m = resp(&p.object, Some(&node), v);
    if let Value::Object(body) = serde_json::to_value(&r).unwrap() {
        m.extend(body);
    }
    m.insert("shells".into(), json!(pieces.count));
    m.insert("sunk_shells".into(), pieces.json());
    if let Some(w) = pieces.warning() {
        m.insert("warnings".into(), json!([w]));
    }
    if let Some((list, total)) = zf {
        if total > 0
            && let Some(Value::Array(issues)) = m.get_mut("issues")
        {
            issues.push(json!(format!(
                "{total} z-fighting pair(s) (coplanar overlapping faces): offset one of the parts by 1-2 mm"
            )));
        }
        m.insert("z_fighting".into(), json!(list));
        m.insert("z_fighting_count".into(), json!(total));
    }
    Ok(ToolOutput::json(Value::Object(m)))
}

fn select_faces(ctx: &ToolContext, p: SelectorParams) -> ToolResult<ToolOutput> {
    let (f, v, node) = read_mesh(ctx, &p.object, p.node.as_deref(), |o, id, mesh| {
        p.selector.eval(mesh, o.world_matrix(id))
    })?;
    let mut m = resp(&p.object, Some(&node), v);
    m.insert("faces".into(), ids(f.iter().copied()));
    m.insert("count".into(), json!(f.len()));
    Ok(ToolOutput::json(Value::Object(m)))
}
