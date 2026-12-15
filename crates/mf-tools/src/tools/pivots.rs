//! Pivot tools: set_pivot and preview_pose (§9, §14.7).

use super::common::*;
use super::render::{
    OverlaysParam, RegionParam, cell_size, overlays_of, region_window, render_snapshot, snapshot,
};
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use glam::{Mat4, Quat, Vec3};
use mf_core::idlist::EdgeRef;
use mf_core::math::{euler_xyz_deg, rotation_out, round_vec};
use mf_core::{ErrorCode, ToolError, ToolResult};
use mf_render::{RenderOptions, Style, View};
use mf_scene::{NodeId, Object};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Where to put the pivot, from the bounding box of the node's geometry in its own axes.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PivotPreset {
    /// Center of the bounding box.
    Center,
    /// Bottom center (min Y): typical for things standing on the ground.
    #[serde(alias = "bottom")]
    Base,
    /// Minimum corner of the bounding box.
    BoundsMin,
    /// Maximum corner of the bounding box.
    BoundsMax,
    /// Top center (max Y).
    Top,
    /// Center of the -X side.
    Left,
    /// Center of the +X side.
    Right,
    /// Center of the +Z side.
    Front,
    /// Center of the -Z side.
    Back,
    /// The world origin.
    WorldOrigin,
}

/// Pivot target: a preset or a geometric element of the node's mesh.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PivotTarget {
    Preset(PivotPreset),
    Face {
        /// Center of this face.
        face: u32,
    },
    Edge {
        /// Midpoint of this edge (edge ID or [a, b]).
        edge: EdgeRef,
    },
    Vertex {
        /// This vertex.
        vertex: u32,
    },
    Point {
        point: [f32; 3],
        /// Space of `point` (default world).
        #[serde(default = "world_space")]
        space: ParamSpace,
    },
}

fn world_space() -> ParamSpace {
    ParamSpace::World
}

/// Axis of the node.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum NodeAxis {
    X,
    #[default]
    Y,
    Z,
}

impl NodeAxis {
    fn unit(self) -> Vec3 {
        match self {
            NodeAxis::X => Vec3::X,
            NodeAxis::Y => Vec3::Y,
            NodeAxis::Z => Vec3::Z,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlignFrame {
    /// Node axes = world axes.
    World,
    /// Node axes = parent axes (local rotation reset to 0).
    Parent,
}

/// How to re-orient the node's axes (geometry does not move). By default the node's
/// local Y axis is aimed; the other axes follow by the smallest rotation from the
/// node's current orientation, so they stay as close as possible to where they were.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum AlignTo {
    Frame(AlignFrame),
    Edge {
        /// Aim the axis along this edge, from its first to its second vertex (a door hinge).
        edge: EdgeRef,
        /// Node axis to aim (default "y").
        #[serde(default)]
        axis: NodeAxis,
    },
    FaceNormal {
        /// Aim the axis along this face's normal (a wheel axle).
        #[serde(alias = "face")]
        face_normal: u32,
        #[serde(default)]
        axis: NodeAxis,
    },
    Direction {
        /// Aim the axis along this direction.
        #[serde(rename = "axis")]
        direction: [f32; 3],
        /// Space of the direction (default world).
        #[serde(default = "world_space")]
        space: ParamSpace,
        /// Node axis to aim (default "y").
        #[serde(default)]
        node_axis: NodeAxis,
    },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPivotParams {
    pub object: String,
    pub node: String,
    /// New pivot position: a preset ("center", "base", "bounds_min", "bounds_max", "top", "left", "right", "front", "back",
    /// "world_origin"), {"face": id}, {"edge": [a, b]}, {"vertex": id} or {"point": [x, y, z], "space": "world"|"local"}.
    #[serde(alias = "pivot")]
    pub position: PivotTarget,
    /// Optional re-orientation of the node's axes.
    #[serde(default)]
    pub align_to: Option<AlignTo>,
}

/// A temporary change applied on top of a node's current transform.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PoseParam {
    /// Extra rotation (Euler XYZ degrees) about the node's pivot, in the node's own axes.
    #[serde(default, alias = "rotation_deg")]
    pub rotation: Option<[f32; 3]>,
    /// Extra translation, in the parent's axes.
    #[serde(default, alias = "offset")]
    pub position: Option<[f32; 3]>,
    /// Extra scale factor per axis.
    #[serde(default)]
    pub scale: Option<[f32; 3]>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewPoseParams {
    pub object: String,
    /// Node name -> temporary change, e.g. {"door_l": {"rotation": [0, 70, 0]}}. Nothing is modified.
    pub poses: BTreeMap<String, PoseParam>,
    /// Render only this node's subtree (default: whole object).
    #[serde(default)]
    pub node: Option<String>,
    /// Views (default all six).
    #[serde(default)]
    pub views: Option<Vec<View>>,
    #[serde(default)]
    pub cell_size: Option<u32>,
    /// Overlays (default: edges and pivots).
    #[serde(default)]
    pub overlays: Option<OverlaysParam>,
    /// Zoom into part of one view.
    #[serde(default)]
    pub region: Option<RegionParam>,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "set_pivot",
            "pivots",
            Mutate,
            Object,
            "Move a node's pivot (its origin) without moving its geometry: the mesh and the children are compensated, so only future \
rotations and scales change. position: a preset (center, base = bottom center, bounds_min, bounds_max, top, left = -X, right = +X, \
front = +Z, back = -Z, world_origin; from the node's bounds in its own axes), {\"face\":ID}, {\"edge\":[a,b]}, {\"vertex\":ID} or \
{\"point\":[x,y,z],\"space\":\"world\"|\"local\"}. align_to aims the node's Y axis: {\"edge\":[a,b]} (hinge), {\"face_normal\":ID} \
(axle), {\"axis\":[x,y,z],\"space\":\"world\"}, or resets the axes with \"world\" / \"parent\"; the other axes follow by the smallest \
rotation from the current orientation. Other nodes sharing the mesh get the same pivot relative to their geometry and are listed in \
affected_instances (call make_unique first to change only one). \
Example (door hinge): set_pivot {\"object\":\"car\",\"node\":\"door_l\",\"position\":{\"edge\":[4,7]},\"align_to\":{\"edge\":[4,7]}}",
            set_pivot,
        ),
        ToolSpec::new(
            "preview_pose",
            "pivots",
            Read,
            Object,
            "Render the object with temporary transforms on top of the current ones (a door opened 70 degrees, a wheel turned) to check \
pivots. Nothing is modified: no version change, no history. rotation (Euler XYZ degrees) and scale apply about each node's pivot in its own \
axes; position is an offset in the parent's axes. \
Example: preview_pose {\"object\":\"car\",\"poses\":{\"door_l\":{\"rotation\":[0,70,0]}},\"views\":[\"top\",\"left\"]}",
            preview_pose,
        ),
    ]
}

/// World-space pivot point for a target.
fn target_point(o: &Object, node: NodeId, t: &PivotTarget) -> ToolResult<Vec3> {
    let w = o.world_matrix(node);
    let local = |p: Vec3| Ok(w.transform_point3(p));
    match t {
        PivotTarget::Preset(PivotPreset::WorldOrigin) => Ok(Vec3::ZERO),
        PivotTarget::Preset(pr) => {
            let (lo, hi) = o.local_bounds(node).ok_or_else(|| {
                ToolError::new(
                    ErrorCode::GeometryError,
                    format!(
                        "node '{}' has no geometry to compute bounds from",
                        o.node_name(node)
                    ),
                )
                .hint("use {\"point\":[x,y,z]} instead")
            })?;
            let c = (lo + hi) * 0.5;
            let p = match pr {
                PivotPreset::Center => c,
                PivotPreset::Base => Vec3::new(c.x, lo.y, c.z),
                PivotPreset::BoundsMin => lo,
                PivotPreset::BoundsMax => hi,
                PivotPreset::Top => Vec3::new(c.x, hi.y, c.z),
                PivotPreset::Left => Vec3::new(lo.x, c.y, c.z),
                PivotPreset::Right => Vec3::new(hi.x, c.y, c.z),
                PivotPreset::Front => Vec3::new(c.x, c.y, hi.z),
                PivotPreset::Back => Vec3::new(c.x, c.y, lo.z),
                PivotPreset::WorldOrigin => unreachable!(),
            };
            local(p)
        }
        PivotTarget::Face { face } => {
            let m = o.require_mesh(node)?;
            let f = m
                .get_face(*face)
                .map_err(|e| with_node_context(e, o, node))?;
            local(m.face_centroid(f))
        }
        PivotTarget::Edge { edge } => {
            let m = o.require_mesh(node)?;
            let (_, [a, b]) = m
                .resolve_edge(*edge)
                .map_err(|e| with_node_context(e, o, node))?;
            local((m.pos(a)? + m.pos(b)?) * 0.5)
        }
        PivotTarget::Vertex { vertex } => {
            let m = o.require_mesh(node)?;
            local(m.pos(*vertex).map_err(|e| with_node_context(e, o, node))?)
        }
        PivotTarget::Point { point, space } => {
            let p = vec3(*point, "point")?;
            match space {
                ParamSpace::World => Ok(p),
                ParamSpace::Local => local(p),
            }
        }
    }
}

/// World-space rotation for the node's new axes.
fn target_rotation(o: &Object, node: NodeId, a: &AlignTo) -> ToolResult<Quat> {
    let w = o.world_matrix(node);
    let (_, cur, _) = w.to_scale_rotation_translation();
    // Rotate the current frame minimally so that `axis` points along `dir`.
    let aim = |axis: NodeAxis, dir_local: Vec3| -> ToolResult<Quat> {
        let dir = w.transform_vector3(dir_local).normalize_or_zero();
        if dir == Vec3::ZERO {
            return Err(ToolError::new(
                ErrorCode::GeometryError,
                "cannot align to a degenerate direction",
            ));
        }
        let from = cur * axis.unit();
        Ok((Quat::from_rotation_arc(from, dir) * cur).normalize())
    };
    match a {
        AlignTo::Frame(AlignFrame::World) => Ok(Quat::IDENTITY),
        AlignTo::Frame(AlignFrame::Parent) => {
            let pw = o
                .node(node)
                .parent
                .map(|p| o.world_matrix(p))
                .unwrap_or(Mat4::IDENTITY);
            Ok(pw.to_scale_rotation_translation().1)
        }
        AlignTo::FaceNormal { face_normal, axis } => {
            let m = o.require_mesh(node)?;
            let f = m
                .get_face(*face_normal)
                .map_err(|e| with_node_context(e, o, node))?;
            aim(*axis, m.face_normal(f))
        }
        AlignTo::Direction {
            direction,
            space,
            node_axis,
        } => {
            let d = vec3(*direction, "axis")?;
            let local = match space {
                ParamSpace::Local => d,
                ParamSpace::World => w.inverse().transform_vector3(d),
            };
            aim(*node_axis, local)
        }
        AlignTo::Edge { edge, axis } => {
            let m = o.require_mesh(node)?;
            let (_, [a, b]) = m
                .resolve_edge(*edge)
                .map_err(|e| with_node_context(e, o, node))?;
            // resolve_edge returns the sorted pair; keep the caller's order when given as a pair.
            let (a, b) = match edge {
                EdgeRef::Pair([x, y]) => (*x, *y),
                EdgeRef::Id(_) => (a, b),
            };
            aim(*axis, m.pos(b)? - m.pos(a)?)
        }
    }
}

fn set_pivot(ctx: &ToolContext, p: SetPivotParams) -> ToolResult<ToolOutput> {
    let ((others, t, r), v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let node = o.resolve_node(Some(&p.node))?;
        let point = target_point(o, node, &p.position)?;
        let rot = p
            .align_to
            .as_ref()
            .map(|a| target_rotation(o, node, a))
            .transpose()?;
        let others = o.set_pivot(node, point, rot)?;
        let n = o.node(node);
        let names: Vec<String> = others
            .iter()
            .map(|&id| o.node_name(id).to_string())
            .collect();
        Ok((names, n.translation, n.rotation))
    })?;
    let mut m = resp(&p.object, Some(&p.node), v);
    m.insert("translation".into(), json!(round_vec(t)));
    m.insert("rotation_deg".into(), json!(rotation_out(r)));
    m.insert("affected_instances".into(), json!(others));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn preview_pose(ctx: &ToolContext, p: PreviewPoseParams) -> ToolResult<ToolOutput> {
    if p.poses.is_empty() {
        return Err(ToolError::invalid("poses must contain at least one entry"));
    }
    let mut overlays = overlays_of(&p.overlays);
    if p.overlays.is_none() {
        overlays.pivots = true;
    }
    let opts = RenderOptions {
        views: p.views.clone().unwrap_or_else(|| View::ALL.to_vec()),
        cell: cell_size(p.cell_size)?,
        style: Style::Shaded,
        overlays,
        min_label_area: 150,
        window: p.region.as_ref().map(region_window).transpose()?,
    };
    let snap = ctx.engine.read(&p.object, |o| {
        let mut over: BTreeMap<NodeId, Mat4> = BTreeMap::new();
        for (name, pose) in &p.poses {
            let id = o.resolve_node(Some(name))?;
            let base = over
                .get(&id)
                .copied()
                .unwrap_or_else(|| o.node(id).local_matrix());
            let r = pose.rotation.map(euler_xyz_deg).unwrap_or(Quat::IDENTITY);
            let s = pose
                .scale
                .map(|s| vec3(s, "scale"))
                .transpose()?
                .unwrap_or(Vec3::ONE);
            let off = pose
                .position
                .map(|o| vec3(o, "offset"))
                .transpose()?
                .unwrap_or(Vec3::ZERO);
            over.insert(
                id,
                Mat4::from_translation(off)
                    * base
                    * Mat4::from_scale_rotation_translation(s, r, Vec3::ZERO),
            );
        }
        let root = o.resolve_node(p.node.as_deref())?;
        Ok(snapshot(o, root, false, &over))
    })?;
    let out = render_snapshot(&snap, &opts, p.overlays.as_ref().is_some_and(|o| o.checker))?;
    let mut m = resp(&p.object, None, snap.version);
    m.insert(
        "views".into(),
        json!(out.views.iter().map(|v| v.view.name()).collect::<Vec<_>>()),
    );
    m.insert(
        "posed_nodes".into(),
        json!(p.poses.keys().collect::<Vec<_>>()),
    );
    if let Some((lo, hi)) = snap.bounds {
        m.insert(
            "posed_bounds".into(),
            json!({ "min": round_vec(lo), "max": round_vec(hi) }),
        );
    }
    m.insert(
        "note".into(),
        json!("preview only: no transform was changed"),
    );
    Ok(ToolOutput::json(Value::Object(m)).with_image(format!("{}-pose", p.object), out.png))
}
