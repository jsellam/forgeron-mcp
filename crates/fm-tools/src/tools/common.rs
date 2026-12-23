//! Helpers shared by tool handlers.

use fm_core::{OpReport, Selector, ToolError, ToolResult, format_ids};
use fm_scene::{NodeId, Object};
use glam::{Mat4, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// Base response for object-scoped tools.
pub fn resp(object: &str, node: Option<&str>, version: u64) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("object".into(), json!(object));
    if let Some(n) = node {
        m.insert("node".into(), json!(n));
    }
    m.insert("version".into(), json!(version));
    m
}

/// Lineage / created / deleted IDs of an operation.
pub fn report_json(rep: &OpReport, m: &mut Map<String, Value>) {
    m.insert(
        "vertices_created".into(),
        json!(format_ids(rep.vertices_created.iter().copied())),
    );
    let replaced: Map<String, Value> = rep
        .replaced
        .iter()
        .map(|(k, v)| (k.to_string(), json!(format_ids(v.iter().copied()))))
        .collect();
    m.insert("replaced".into(), Value::Object(replaced));
    m.insert(
        "deleted".into(),
        json!({
            "faces": format_ids(rep.faces_deleted.iter().copied()),
            "vertices": format_ids(rep.vertices_deleted.iter().copied()),
        }),
    );
}

pub fn ids<I: IntoIterator<Item = u32>>(i: I) -> Value {
    json!(format_ids(i))
}

/// Evaluate a selector on a node's mesh.
pub fn select(obj: &Object, node: NodeId, sel: &Selector) -> ToolResult<BTreeSet<u32>> {
    let mesh = obj.require_mesh(node)?;
    sel.eval_nonempty(mesh, obj.world_matrix(node))
        .map_err(|e| with_node_context(e, obj, node))
}

/// Add "in node 'x' of object 'y'" to NOT_FOUND messages from the core.
pub fn with_node_context(mut e: ToolError, obj: &Object, node: NodeId) -> ToolError {
    if e.code == fm_core::ErrorCode::NotFound && !e.message.contains(" of object ") {
        e.message = format!(
            "{} in node '{}' of object '{}'",
            e.message,
            obj.node_name(node),
            obj.name
        );
    }
    e
}

/// Coordinate space of a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ParamSpace {
    #[default]
    Local,
    World,
}

/// Pivot for rotate / scale.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PivotParam {
    /// "selection_center" (bounds center of the selection) or "node_origin".
    Named(PivotName),
    /// A point.
    Point([f32; 3]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PivotName {
    SelectionCenter,
    NodeOrigin,
}

/// Convert a transform expressed in world space into the node's local space.
pub fn world_to_local_xf(world: Mat4, m_world: Mat4) -> Mat4 {
    world.inverse() * m_world * world
}

pub fn vec3(v: [f32; 3], name: &str) -> ToolResult<Vec3> {
    let v = Vec3::from(v);
    if !v.is_finite() {
        return Err(ToolError::invalid(format!(
            "{name} must contain finite numbers"
        )));
    }
    Ok(v)
}

/// Resolve a node for geometry tools: existing node, or create it under `parent`.
pub fn node_or_create(
    obj: &mut Object,
    node: Option<&str>,
    parent: Option<&str>,
) -> ToolResult<(NodeId, bool)> {
    match node {
        None => Ok((obj.root(), false)),
        Some(n) => match obj.find_node(n) {
            Some(id) => Ok((id, false)),
            None => match parent {
                Some(p) => {
                    let pid = obj.resolve_node(Some(p))?;
                    Ok((obj.add_node(n, pid)?, true))
                }
                None => Err(ToolError::not_found(format!(
                    "node '{n}' does not exist in object '{}'",
                    obj.name
                ))
                .hint("pass `parent` to create the node in the same call, or call add_node first")),
            },
        },
    }
}
