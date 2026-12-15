//! Primitive tools (§14.3).

use super::common::*;
use super::modeling::mesh_op;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use mf_core::math::placement;
use mf_core::primitives::{self, Roles};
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

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "create_box",
            "primitives",
            Mutate,
            Object,
            "Add a box to a node's mesh, centered on `center`. Returns face roles: top (+Y), bottom (-Y), front (+Z), back (-Z), right (+X), left (-X). \
Example: create_box {\"object\":\"house\",\"size\":[4,3,4]}",
            create_box,
        ),
        ToolSpec::new(
            "create_plane",
            "primitives",
            Mutate,
            Object,
            "Add a flat grid in the XZ plane facing +Y. Returns role `faces`. Example: create_plane {\"object\":\"ground\",\"size\":[10,10],\"subdivisions\":[4,4]}",
            create_plane,
        ),
        ToolSpec::new(
            "create_cylinder",
            "primitives",
            Mutate,
            Object,
            "Add a cylinder along local Y (rotate with rotation_deg, e.g. [0,0,90] for a wheel axle along X). Returns roles top_cap, bottom_cap, sides. \
Example: create_cylinder {\"object\":\"cart\",\"node\":\"wheel_fl\",\"parent\":\"cart\",\"radius\":0.3,\"height\":0.15,\"segments\":16,\"rotation_deg\":[0,0,90]}",
            create_cylinder,
        ),
        ToolSpec::new(
            "create_cone",
            "primitives",
            Mutate,
            Object,
            "Add a cone (radius_top=0) or frustum along local Y. Returns roles bottom_cap, top_cap (frustum only), sides. \
Example: create_cone {\"object\":\"tree\",\"radius_bottom\":1,\"height\":2,\"segments\":8,\"center\":[0,2,0]}",
            create_cone,
        ),
        ToolSpec::new(
            "create_sphere",
            "primitives",
            Mutate,
            Object,
            "Add a UV sphere. Returns roles faces, top_pole_faces, bottom_pole_faces. Example: create_sphere {\"object\":\"ball\",\"radius\":0.5,\"segments\":16,\"rings\":8}",
            create_sphere,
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

fn create_box(ctx: &ToolContext, p: BoxParams) -> ToolResult<ToolOutput> {
    let seg = p.segments.unwrap_or([1, 1, 1]);
    finish(ctx, &p.object, p.node.as_deref(), &place!(p), |m, xf| {
        primitives::create_box(m, xf, p.size, seg)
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
        primitives::create_cylinder(m, xf, p.radius, p.height, p.segments, p.caps)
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

fn unit3() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn sixteen() -> u32 {
    16
}

fn eight() -> u32 {
    8
}
