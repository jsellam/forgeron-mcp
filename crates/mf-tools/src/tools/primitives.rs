//! Primitive tools (§14.3).

use super::common::*;
use super::modeling::mesh_op;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use mf_core::math::placement;
use mf_core::primitives::{self, Roles};
use mf_core::shapes::{self, BoxShape};
use mf_core::{ToolResult, format_ids};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Placement fields shared by all primitives.
#[derive(Debug, Clone, Default)]
pub struct Place {
    pub center: Option<[f32; 3]>,
    pub rotation_deg: Option<[f32; 3]>,
    pub group: Option<String>,
    pub parent: Option<String>,
}

macro_rules! place {
    ($p:expr) => {
        Place {
            center: $p.center,
            rotation_deg: $p.rotation_deg,
            group: $p.group.clone(),
            parent: $p.parent.clone(),
        }
    };
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoxParams {
    pub object: String,
    /// Node to add the geometry to (default: root).
    #[serde(default)]
    pub node: Option<String>,
    /// Size [x, y, z] in meters (default [1,1,1]).
    #[serde(default = "unit3")]
    pub size: [f32; 3],
    /// Segments per axis [x, y, z] (default [1,1,1]).
    #[serde(default)]
    pub segments: Option<[u32; 3]>,
    /// Size factors of the top face relative to the bottom along X and Z (default [1,1]; [0.7,0.9] narrows the top).
    #[serde(default)]
    pub taper: Option<[f32; 2]>,
    /// Offset of the top face relative to the bottom along X and Z in meters (slanted box, e.g. a sloped hull front).
    #[serde(default)]
    pub shear: Option<[f32; 2]>,
    /// Chamfer (or round, with bevel_segments > 1) the 12 outline edges by this width in meters. Adds role `bevel`.
    #[serde(default)]
    pub bevel: Option<f32>,
    /// Segments of the bevel profile (default 1 = flat chamfer).
    #[serde(default)]
    pub bevel_segments: Option<u32>,
    /// Center in the node's local space (default [0,0,0]).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Rotation of the primitive, Euler degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutlinePlaneParam {
    /// Front view: points [x, y], front faces +Z.
    #[default]
    Xy,
    /// Side view: points [z, y], front faces +X.
    Zy,
    /// Top view: points [x, z], front faces +Y.
    Xz,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutlineParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// The part's outline: 3-256 points [a, b] in order, either direction, concave allowed.
    pub outline: Vec<[f32; 2]>,
    /// View the outline is drawn in: "xy" front view (default), "zy" side view with points [z, y], "xz" top view with points [x, z].
    #[serde(default)]
    pub plane: OutlinePlaneParam,
    /// Thickness in meters, centered on the plane.
    pub depth: f32,
    /// Size of the front outline (+Z, +X or +Y side) relative to the back (default 1).
    #[serde(default)]
    pub taper: Option<f32>,
    /// Chamfer (or round, with bevel_segments > 1) the front and back outlines by this width in meters. Adds role `bevel`.
    #[serde(default)]
    pub bevel: Option<f32>,
    /// Segments of the bevel profile (default 1 = flat chamfer).
    #[serde(default)]
    pub bevel_segments: Option<u32>,
    /// Offset of the outline's origin in the node's local space (default [0,0,0]).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Rotation of the primitive, Euler degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlaneParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Size [x, z] in meters. The plane faces +Y.
    pub size: [f32; 2],
    /// Subdivisions [x, z] (default [1,1]).
    #[serde(default)]
    pub subdivisions: Option<[u32; 2]>,
    /// Center in the node's local space (default [0,0,0]).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Rotation of the primitive, Euler degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CylinderParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub radius: f32,
    /// Height along local Y.
    pub height: f32,
    /// Number of sides (3-256, default 16).
    #[serde(default = "sixteen")]
    pub segments: u32,
    /// Close the ends with n-gon caps (default true).
    #[serde(default = "yes")]
    pub caps: bool,
    /// Chamfer (or round, with bevel_segments > 1) the cap edges by this width in meters. Adds role `bevel`.
    #[serde(default)]
    pub bevel: Option<f32>,
    /// Segments of the bevel profile (default 1 = flat chamfer).
    #[serde(default)]
    pub bevel_segments: Option<u32>,
    /// Center in the node's local space (default [0,0,0]).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Rotation of the primitive, Euler degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConeParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub radius_bottom: f32,
    /// Top radius (default 0: pointed cone; > 0 makes a frustum).
    #[serde(default)]
    pub radius_top: f32,
    pub height: f32,
    /// Number of sides (3-256, default 16).
    #[serde(default = "sixteen")]
    pub segments: u32,
    /// Center in the node's local space (default [0,0,0]).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Rotation of the primitive, Euler degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SphereParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub radius: f32,
    /// Divisions around Y (3-256, default 16).
    #[serde(default = "sixteen")]
    pub segments: u32,
    /// Divisions from pole to pole (2-256, default 8).
    #[serde(default = "eight")]
    pub rings: u32,
    /// Center in the node's local space (default [0,0,0]).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Rotation of the primitive, Euler degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TorusParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Distance from the center to the middle of the ring (meters).
    pub major_radius: f32,
    /// Radius of the ring's cross-section (meters, smaller than major_radius).
    pub minor_radius: f32,
    /// Divisions around local Y (3-256, default 16).
    #[serde(default = "sixteen")]
    pub segments: u32,
    /// Divisions around the cross-section (3-128, default 8).
    #[serde(default = "eight")]
    pub sides: u32,
    /// Center in the node's local space (default [0,0,0]).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Rotation of the primitive, Euler degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TubeParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub outer_radius: f32,
    /// Radius of the hole (smaller than outer_radius).
    pub inner_radius: f32,
    /// Height along local Y.
    pub height: f32,
    /// Number of sides (3-256, default 16).
    #[serde(default = "sixteen")]
    pub segments: u32,
    /// Center in the node's local space (default [0,0,0]).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Rotation of the primitive, Euler degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LatheParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Profile points [radius, y] (radius >= 0; a point with radius 0 closes the shape on the axis), drawn in order.
    pub profile: Vec<[f32; 2]>,
    /// Divisions around local Y (3-256, default 16).
    #[serde(default = "sixteen")]
    pub segments: u32,
    /// Revolution angle in degrees (default 360; less leaves the shape open).
    #[serde(default = "full_turn")]
    pub angle_deg: f32,
    /// Connect the last profile point back to the first (rings, hollow shapes).
    #[serde(default)]
    pub closed: bool,
    /// Close open ends that are off the axis with n-gon caps (default true).
    #[serde(default = "yes")]
    pub caps: bool,
    /// Center in the node's local space (default [0,0,0]).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Rotation of the primitive, Euler degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

fn full_turn() -> f32 {
    360.0
}

/// A sweep cross-section.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ProfileParam {
    /// Polygon points [x, y]: x runs along the path's side, y along its normal (`up`).
    Points(Vec<[f32; 2]>),
    /// {"rect": [width, height]}: a rectangle centered on the path (width along the side, height along `up`).
    Rect { rect: [f32; 2] },
    /// {"circle": {"radius": r, "segments": n}}: a regular polygon (segments default 8).
    Circle { circle: CircleProfile },
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CircleProfile {
    pub radius: f32,
    #[serde(default = "eight")]
    pub segments: u32,
}

/// A sweep path.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PathParam {
    /// Points [x, y, z] in the node's local space.
    Points(Vec<[f32; 3]>),
    /// {"arc": {...}}: points on a circular arc.
    Arc { arc: ArcPath },
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ArcPlane {
    /// angle 0 → +X, 90 → +Y.
    Xy,
    /// angle 0 → +Z, 90 → +Y.
    Zy,
    /// angle 0 → +X, 90 → +Z.
    Xz,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArcPath {
    /// Center of the arc (node local space).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    pub radius: f32,
    /// Plane of the arc: "xy" (0° = +X, 90° = +Y), "zy" (0° = +Z, 90° = +Y) or "xz" (0° = +X, 90° = +Z).
    pub plane: ArcPlane,
    /// Start angle in degrees (default 0).
    #[serde(default)]
    pub start_deg: f32,
    /// End angle in degrees (default 180). 360 apart with closed=true makes a ring.
    #[serde(default = "half_turn")]
    pub end_deg: f32,
    /// Number of straight pieces (1-512, default 12).
    #[serde(default = "twelve")]
    pub segments: u32,
}

fn half_turn() -> f32 {
    180.0
}

fn twelve() -> u32 {
    12
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SweepParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Cross-section: [[x,y],...] points, {"rect":[w,h]} or {"circle":{"radius":r,"segments":n}}.
    pub profile: ProfileParam,
    /// Path: [[x,y,z],...] points, or {"arc":{"center":[0,1,0],"radius":0.5,"plane":"xy","start_deg":0,"end_deg":180,"segments":12}}.
    pub path: PathParam,
    /// Join the end of the path to its start (loops such as rims, belts or frames). No caps then.
    #[serde(default)]
    pub closed: bool,
    /// Direction the profile's y axis leans toward (default: the plane normal of a planar path, else +Y).
    #[serde(default)]
    pub up: Option<[f32; 3]>,
    /// Profile scale at each path point (same count as the path), for tapering.
    #[serde(default)]
    pub scales: Option<Vec<f32>>,
    /// Cap the ends of an open path (default true).
    #[serde(default = "yes")]
    pub caps: bool,
    /// Add the created faces to this group.
    #[serde(default)]
    pub group: Option<String>,
    /// If `node` does not exist yet, create it under this parent node.
    #[serde(default)]
    pub parent: Option<String>,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "create_box",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Add a box to a node's mesh, centered on `center`. Returns face roles: top (+Y), bottom (-Y), front (+Z), back (-Z), right (+X), left (-X). \
`taper` narrows the top (pyramids, plinths, hoppers, lamp shades), `shear` slants it (sloped faces), `bevel` chamfers or rounds the outline edges. ",
                crate::overlap_hint!(),
                " Example: create_box {\"object\":\"house\",\"size\":[4,3,4]}; create_box {\"object\":\"table\",\"node\":\"top\",\"size\":[1.2,0.04,0.8],\"bevel\":0.01,\"bevel_segments\":2}"
            ),
            create_box,
        ),
        ToolSpec::new(
            "create_plane",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Add a flat grid in the XZ plane facing +Y. Returns role `faces`. ",
                crate::overlap_hint!(),
                " Example: create_plane {\"object\":\"ground\",\"size\":[10,10],\"subdivisions\":[4,4]}"
            ),
            create_plane,
        ),
        ToolSpec::new(
            "create_cylinder",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Add a cylinder along local Y (rotate with rotation_deg, e.g. [0,0,90] for a wheel axle along X). Returns roles top_cap, bottom_cap, sides (and bevel when `bevel` chamfers the cap edges). ",
                crate::overlap_hint!(),
                " Example: create_cylinder {\"object\":\"cart\",\"node\":\"wheel_fl\",\"parent\":\"cart\",\"radius\":0.3,\"height\":0.15,\"segments\":16,\"rotation_deg\":[0,0,90]}"
            ),
            create_cylinder,
        ),
        ToolSpec::new(
            "create_cone",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Add a cone (radius_top=0) or frustum along local Y. Returns roles bottom_cap, top_cap (frustum only), sides. ",
                crate::overlap_hint!(),
                " Example: create_cone {\"object\":\"tree\",\"radius_bottom\":1,\"height\":2,\"segments\":8,\"center\":[0,2,0]}"
            ),
            create_cone,
        ),
        ToolSpec::new(
            "create_sphere",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Add a UV sphere. Returns roles faces, top_pole_faces, bottom_pole_faces. ",
                crate::overlap_hint!(),
                " Example: create_sphere {\"object\":\"ball\",\"radius\":0.5,\"segments\":16,\"rings\":8}"
            ),
            create_sphere,
        ),
        ToolSpec::new(
            "create_torus",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Add a torus (ring) around local Y: tires, rims, handles, pipe bends. Returns role faces. ",
                crate::overlap_hint!(),
                " Example: create_torus {\"object\":\"cart\",\"node\":\"tire\",\"parent\":\"cart\",\"major_radius\":0.3,\"minor_radius\":0.08,\"rotation_deg\":[0,0,90]}"
            ),
            create_torus,
        ),
        ToolSpec::new(
            "create_tube",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Add a hollow cylinder along local Y: pipes, rings, collars, flower pots, wheel rims. Returns roles outer, inner, top, bottom. ",
                crate::overlap_hint!(),
                " Example: create_tube {\"object\":\"plumbing\",\"node\":\"pipe\",\"outer_radius\":0.05,\"inner_radius\":0.04,\"height\":1.2,\"segments\":12,\"rotation_deg\":[0,0,90]}"
            ),
            create_tube,
        ),
        ToolSpec::new(
            "extrude_outline",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Build a closed solid from its silhouette: draw the outline in one view, give it a thickness. The first choice for any part \
with a characteristic profile (car body, shoe, wing, gable, blade, armor plate, bracket). Returns roles front, back, sides \
(one face per outline edge, in order). Then shape the third dimension with scale, loop_cut and move. ",
                crate::overlap_hint!(),
                " Example: extrude_outline {\"object\":\"car\",\"node\":\"body\",\"parent\":\"car\",\"plane\":\"zy\",\
\"outline\":[[2,0.3],[2,0.8],[0.9,0.95],[0.4,1.4],[-1,1.4],[-1.9,0.9],[-1.9,0.3]],\"depth\":1.7,\"bevel\":0.04}"
            ),
            extrude_outline,
        ),
        ToolSpec::new(
            "lathe",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Revolve a profile of [radius, y] points around local Y (surface of revolution): barrels, wheels with hubs, bottles, domes, knobs, vases. \
Normals face outward whatever the profile's direction. Returns roles sides, start_cap, end_cap. ",
                crate::overlap_hint!(),
                " Example: lathe {\"object\":\"barrel\",\"profile\":[[0.30,0],[0.36,0.4],[0.30,0.8]],\"segments\":12}"
            ),
            lathe,
        ),
        ToolSpec::new(
            "sweep",
            "primitives",
            Mutate,
            Object,
            concat!(
                "Sweep a cross-section along a path: moldings and trims, handrails, arches and frames, straps and bands, cables, pipes, belts and rims (closed path). \
Profile x runs along the path's side and y along `up`; corners are mitered so the thickness stays even. \
For a planar path, `up` defaults to the plane normal: an arch in the XY plane with {\"rect\":[thickness, width]} gets its width along Z. \
Returns roles sides, start_cap, end_cap, plus `up` and the first frame. ",
                crate::overlap_hint!(),
                " Example: sweep {\"object\":\"doorway\",\"node\":\"arch\",\"profile\":{\"rect\":[0.15,0.3]},\"path\":{\"arc\":{\"center\":[0,2,0],\"radius\":0.6,\"plane\":\"xy\",\"start_deg\":0,\"end_deg\":180}}}"
            ),
            sweep,
        ),
    ]
}

fn finish(
    ctx: &ToolContext,
    object: &str,
    node: Option<&str>,
    place: &Place,
    build: impl FnOnce(&mut mf_core::Mesh, glam::Mat4) -> ToolResult<Roles>,
) -> ToolResult<ToolOutput> {
    let xf = placement(place.center, place.rotation_deg);
    let group = place.group.clone();
    if let Some(g) = &group {
        mf_scene::validate_name("group", g)?;
    }
    let out = mesh_op(ctx, object, node, place.parent.as_deref(), |mesh, _| {
        let roles = build(mesh, xf)?;
        if let Some(g) = &group {
            mesh.add_to_group(g, roles.values().flatten().copied());
        }
        Ok(roles)
    })?;
    let mut m = resp(object, Some(&out.node), out.version);
    let faces: Map<String, Value> = out
        .r
        .iter()
        .map(|(k, v)| (k.to_string(), json!(format_ids(v.iter().copied()))))
        .collect();
    m.insert("faces".into(), Value::Object(faces));
    m.insert(
        "vertices_created".into(),
        ids(out.rep.vertices_created.iter().copied()),
    );
    out.extra(&mut m);
    Ok(ToolOutput::json(Value::Object(m)))
}

fn extrude_outline(ctx: &ToolContext, p: OutlineParams) -> ToolResult<ToolOutput> {
    let plane = match p.plane {
        OutlinePlaneParam::Xy => shapes::OutlinePlane::Xy,
        OutlinePlaneParam::Zy => shapes::OutlinePlane::Zy,
        OutlinePlaneParam::Xz => shapes::OutlinePlane::Xz,
    };
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        shapes::extrude_outline(
            m,
            xf,
            &p.outline,
            plane,
            p.depth,
            p.taper.unwrap_or(1.0),
            p.bevel.unwrap_or(0.0),
            p.bevel_segments.unwrap_or(1),
        )
    })
}

fn create_box(ctx: &ToolContext, p: BoxParams) -> ToolResult<ToolOutput> {
    let seg = p.segments.unwrap_or([1, 1, 1]);
    let shape = BoxShape {
        taper: p.taper.unwrap_or([1.0, 1.0]),
        shear: p.shear.unwrap_or([0.0, 0.0]),
        bevel: p.bevel.unwrap_or(0.0),
        bevel_segments: p.bevel_segments.unwrap_or(1),
    };
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        shapes::create_box_shaped(m, xf, p.size, seg, shape)
    })
}

fn create_plane(ctx: &ToolContext, p: PlaneParams) -> ToolResult<ToolOutput> {
    let sub = p.subdivisions.unwrap_or([1, 1]);
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        primitives::create_plane(m, xf, p.size, sub)
    })
}

fn create_cylinder(ctx: &ToolContext, p: CylinderParams) -> ToolResult<ToolOutput> {
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        shapes::create_cylinder_beveled(
            m,
            xf,
            p.radius,
            p.height,
            p.segments,
            p.caps,
            p.bevel.unwrap_or(0.0),
            p.bevel_segments.unwrap_or(1),
        )
    })
}

fn create_cone(ctx: &ToolContext, p: ConeParams) -> ToolResult<ToolOutput> {
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        primitives::create_cone(m, xf, p.radius_bottom, p.radius_top, p.height, p.segments)
    })
}

fn create_sphere(ctx: &ToolContext, p: SphereParams) -> ToolResult<ToolOutput> {
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        primitives::create_sphere(m, xf, p.radius, p.segments, p.rings)
    })
}

fn create_torus(ctx: &ToolContext, p: TorusParams) -> ToolResult<ToolOutput> {
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        shapes::create_torus(m, xf, p.major_radius, p.minor_radius, p.segments, p.sides)
    })
}

fn create_tube(ctx: &ToolContext, p: TubeParams) -> ToolResult<ToolOutput> {
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        shapes::create_tube(m, xf, p.outer_radius, p.inner_radius, p.height, p.segments)
    })
}

fn lathe(ctx: &ToolContext, p: LatheParams) -> ToolResult<ToolOutput> {
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        shapes::lathe(m, xf, &p.profile, p.segments, p.angle_deg, p.closed, p.caps)
    })
}

fn profile_points(p: &ProfileParam) -> ToolResult<Vec<[f32; 2]>> {
    Ok(match p {
        ProfileParam::Points(v) => v.clone(),
        ProfileParam::Rect { rect } => {
            if !(rect[0] > 0.0 && rect[1] > 0.0) {
                return Err(mf_core::ToolError::invalid("rect sizes must be positive"));
            }
            shapes::rect_profile(rect[0], rect[1])
        }
        ProfileParam::Circle { circle } => {
            if circle.radius.is_nan()
                || circle.radius <= 0.0
                || !(3..=64).contains(&circle.segments)
            {
                return Err(mf_core::ToolError::invalid(
                    "circle needs a positive radius and 3-64 segments",
                ));
            }
            shapes::circle_profile(circle.radius, circle.segments)
        }
    })
}

fn path_points(p: &PathParam) -> ToolResult<Vec<[f32; 3]>> {
    Ok(match p {
        PathParam::Points(v) => v.clone(),
        PathParam::Arc { arc } => {
            if !(arc.radius > 0.0 && arc.radius.is_finite()) {
                return Err(mf_core::ToolError::invalid("arc radius must be positive"));
            }
            if !(1..=512).contains(&arc.segments) {
                return Err(mf_core::ToolError::invalid(
                    "arc segments must be between 1 and 512",
                ));
            }
            let c = glam::Vec3::from(arc.center.unwrap_or([0.0; 3]));
            let (a, b) = match arc.plane {
                ArcPlane::Xy => (glam::Vec3::X, glam::Vec3::Y),
                ArcPlane::Zy => (glam::Vec3::Z, glam::Vec3::Y),
                ArcPlane::Xz => (glam::Vec3::X, glam::Vec3::Z),
            };
            let span = arc.end_deg - arc.start_deg;
            let full = (span.abs() - 360.0).abs() < 1e-3;
            // A full circle would repeat its first point: drop the last one.
            let n = if full { arc.segments } else { arc.segments + 1 };
            (0..n)
                .map(|i| {
                    let t = (arc.start_deg + span * i as f32 / arc.segments as f32).to_radians();
                    (c + (a * t.cos() + b * t.sin()) * arc.radius).to_array()
                })
                .collect()
        }
    })
}

fn sweep(ctx: &ToolContext, p: SweepParams) -> ToolResult<ToolOutput> {
    let profile = profile_points(&p.profile)?;
    let path = path_points(&p.path)?;
    let up = p.up.map(|u| vec3(u, "up")).transpose()?;
    let place = Place {
        center: None,
        rotation_deg: None,
        group: p.group.clone(),
        parent: p.parent.clone(),
    };
    let used = std::cell::Cell::new(glam::Vec3::Y);
    let mut out = finish(ctx, &p.object, p.node.as_deref(), &place, |m, xf| {
        let r = shapes::sweep(
            m,
            xf,
            &profile,
            &path,
            p.closed,
            up,
            p.scales.as_deref(),
            p.caps,
        )?;
        used.set(r.up);
        Ok(r.roles)
    })?;
    if let Value::Object(m) = &mut out.json {
        let up = used.get();
        m.insert("up".into(), json!(mf_core::math::round_vec(up)));
        m.insert("path_points".into(), json!(path.len()));
    }
    Ok(out)
}

fn unit3() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn sixteen() -> u32 {
    16
}

fn eight() -> u32 {
    8
}
