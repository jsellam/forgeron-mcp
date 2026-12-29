//! Node and transform tools (§14.2).

use super::common::*;
use super::modeling::flip_warning;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::math::{euler_xyz_deg, rotation_out, round_vec};
use fm_core::{ToolError, ToolResult};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

/// A local transform. Omitted fields keep their current value (identity for new nodes).
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransformParam {
    /// Translation [x, y, z] in meters, in the parent's space.
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    /// Euler angles [x, y, z] in degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    /// Scale [x, y, z].
    #[serde(default)]
    pub scale: Option<[f32; 3]>,
}

impl TransformParam {
    fn apply(&self, n: &mut fm_scene::Node) -> ToolResult<()> {
        if let Some(p) = self.position {
            n.translation = vec3(p, "position")?;
        }
        if let Some(r) = self.rotation_deg {
            vec3(r, "rotation_deg")?;
            n.rotation = euler_xyz_deg(r);
        }
        if let Some(s) = self.scale {
            let s = vec3(s, "scale")?;
            if s.x == 0.0 || s.y == 0.0 || s.z == 0.0 {
                return Err(ToolError::invalid("scale components must be non-zero"));
            }
            n.scale = s;
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddNodeParams {
    pub object: String,
    /// New node name (unique within the object).
    pub node: String,
    /// Parent node (default: root).
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub transform: Option<TransformParam>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceParams {
    pub object: String,
    /// Node whose mesh is shared.
    pub source: String,
    /// New node name.
    pub node: String,
    /// Parent node (default: the source's parent).
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub transform: Option<TransformParam>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeParam {
    pub object: String,
    pub node: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveNodeParams {
    pub object: String,
    pub node: String,
    /// Remove the whole subtree (default false: children move to the parent, keeping their world transforms).
    #[serde(default)]
    pub recursive: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameNodeParams {
    pub object: String,
    pub node: String,
    pub new_name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReparentParams {
    pub object: String,
    pub node: String,
    /// New parent node.
    pub parent: String,
    /// Keep the node where it is in the world (default true).
    #[serde(default = "yes")]
    pub keep_world_transform: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetTransformParams {
    pub object: String,
    /// Node (default: root).
    #[serde(default)]
    pub node: Option<String>,
    /// Translation [x, y, z] in the parent's space.
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    /// Euler angles in degrees, XYZ order.
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    #[serde(default)]
    pub scale: Option<[f32; 3]>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JoinNodesParams {
    pub object: String,
    /// Node that receives the geometry; it keeps its name, transform and pivot.
    pub target: String,
    /// Nodes to join into the target (default: the target's descendants).
    #[serde(default)]
    pub nodes: Option<Vec<String>>,
    /// Also join the descendants of the listed nodes (default true).
    #[serde(default = "yes")]
    pub descendants: bool,
    /// Nodes to leave out, with their subtrees: they stay separate nodes (moved under the target if their parent is joined).
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Also join hidden nodes (default false: hidden nodes stay separate).
    #[serde(default)]
    pub include_hidden: bool,
    /// Put the faces of each joined node in a group named after it, so they stay selectable (default true).
    #[serde(default = "yes")]
    pub name_groups: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VisibilityParams {
    pub object: String,
    pub node: String,
    pub visible: bool,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "add_node",
            "nodes",
            Mutate,
            Object,
            "Add an empty node (a part with its own transform and pivot). Geometry is added with create_* tools on that node. \
Example: add_node {\"object\":\"car\",\"node\":\"door_left\",\"parent\":\"body\",\"transform\":{\"position\":[0.9,0.5,0]}}",
            add_node,
        ),
        ToolSpec::new(
            "instance_node",
            "nodes",
            Mutate,
            Object,
            "Create a node that shares the mesh of `source` (instancing: editing one edits all; use make_unique to detach). \
Example: instance_node {\"object\":\"cart\",\"source\":\"wheel_fl\",\"node\":\"wheel_fr\",\"transform\":{\"position\":[-0.8,0.3,1]}}",
            instance_node,
        ),
        ToolSpec::new(
            "make_unique",
            "nodes",
            Mutate,
            Object,
            "Give a node its own copy of a shared mesh, so later edits affect only this node. Face/vertex IDs are kept. \
Example: make_unique {\"object\":\"cart\",\"node\":\"wheel_rr\"}",
            make_unique,
        ),
        ToolSpec::new(
            "remove_node",
            "nodes",
            Mutate,
            Object,
            "Remove a node. Children are kept (moved to the parent) unless recursive=true. Example: remove_node {\"object\":\"car\",\"node\":\"spoiler\"}",
            remove_node,
        ),
        ToolSpec::new(
            "rename_node",
            "nodes",
            Mutate,
            Object,
            "Rename a node. Example: rename_node {\"object\":\"car\",\"node\":\"door\",\"new_name\":\"door_left\"}",
            rename_node,
        ),
        ToolSpec::new(
            "reparent_node",
            "nodes",
            Mutate,
            Object,
            "Move a node under another parent, keeping its world placement by default. Example: reparent_node {\"object\":\"car\",\"node\":\"handle\",\"parent\":\"door_left\"}",
            reparent_node,
        ),
        ToolSpec::new(
            "set_transform",
            "nodes",
            Mutate,
            Object,
            concat!(
                "Set a node's local transform (relative to its parent); omitted fields are unchanged. Rotation: Euler degrees, XYZ order. ",
                crate::overlap_hint!(),
                " Example: set_transform {\"object\":\"car\",\"node\":\"door_left\",\"rotation_deg\":[0,-30,0]}"
            ),
            set_transform,
        ),
        ToolSpec::new(
            "join_nodes",
            "nodes",
            Mutate,
            Object,
            "Join nodes into one: their geometry moves into `target`'s mesh at the same place in the world (UVs, paint, \
smooth shading, groups, sharp edges and seams kept; mirrored instances are rewound to face outward), then the joined nodes \
are removed. Each mesh is one draw call once exported, so join the parts that never move on their own (a plate, its \
bolts and lights) into the node of the joint that carries them. Children that are not joined move under the target. \
Each joined node's faces form a group named after it. Procedural paint in local space (patterns, ramps) follows the \
target's axes afterwards. Example: join_nodes {\"object\":\"robot\",\"target\":\"forearm\",\"exclude\":[\"hand\"]}",
            join_nodes,
        ),
        ToolSpec::new(
            "set_visibility",
            "nodes",
            Mutate,
            Object,
            "Show or hide a node (and its children) in renders and exports. Example: set_visibility {\"object\":\"car\",\"node\":\"roof\",\"visible\":false}",
            set_visibility,
        ),
    ]
}

fn transform_json(n: &fm_scene::Node) -> Value {
    json!({ "position": round_vec(n.translation), "rotation_deg": rotation_out(n.rotation), "scale": round_vec(n.scale) })
}

fn add_node(ctx: &ToolContext, p: AddNodeParams) -> ToolResult<ToolOutput> {
    let (t, v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let parent = o.resolve_node(p.parent.as_deref())?;
        let id = o.add_node(&p.node, parent)?;
        if let Some(t) = &p.transform {
            t.apply(o.node_mut(id))?;
        }
        Ok((transform_json(o.node(id)), o.node_name(parent).to_string()))
    })?;
    let mut m = resp(&p.object, Some(&p.node), v);
    m.insert("parent".into(), json!(t.1));
    m.insert("transform".into(), t.0);
    Ok(ToolOutput::json(Value::Object(m)))
}

fn instance_node(ctx: &ToolContext, p: InstanceParams) -> ToolResult<ToolOutput> {
    let (shared, v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let src = o.resolve_node(Some(&p.source))?;
        let mesh = o.node(src).mesh.ok_or_else(|| {
            ToolError::invalid(format!("node '{}' has no mesh to instance", p.source))
                .hint("add geometry to the source node first")
        })?;
        let parent = match &p.parent {
            Some(name) => o.resolve_node(Some(name))?,
            None => o.node(src).parent.unwrap_or(o.root()),
        };
        let id = o.add_node(&p.node, parent)?;
        o.node_mut(id).mesh = Some(mesh);
        if let Some(t) = &p.transform {
            t.apply(o.node_mut(id))?;
        }
        Ok(o.mesh_users(mesh)
            .iter()
            .map(|&n| o.node_name(n).to_string())
            .collect::<Vec<_>>())
    })?;
    let mut m = resp(&p.object, Some(&p.node), v);
    m.insert("shares_mesh_with".into(), json!(shared));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn make_unique(ctx: &ToolContext, p: NodeParam) -> ToolResult<ToolOutput> {
    let (changed, v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(Some(&p.node))?;
        o.make_unique(id)
    })?;
    let mut m = resp(&p.object, Some(&p.node), v);
    m.insert("detached".into(), json!(changed));
    if !changed {
        m.insert(
            "note".into(),
            json!("the mesh was not shared; nothing changed"),
        );
    }
    Ok(ToolOutput::json(Value::Object(m)))
}

fn remove_node(ctx: &ToolContext, p: RemoveNodeParams) -> ToolResult<ToolOutput> {
    let (removed, v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(Some(&p.node))?;
        let names: Vec<String> = if p.recursive {
            o.subtree(id)
                .iter()
                .map(|&n| o.node_name(n).to_string())
                .collect()
        } else {
            vec![p.node.clone()]
        };
        o.remove_node(id, p.recursive)?;
        Ok(names)
    })?;
    let mut m = resp(&p.object, None, v);
    m.insert("removed".into(), json!(removed));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn rename_node(ctx: &ToolContext, p: RenameNodeParams) -> ToolResult<ToolOutput> {
    let (_, v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(Some(&p.node))?;
        o.rename_node(id, &p.new_name)
    })?;
    let mut m = resp(&p.object, Some(&p.new_name), v);
    m.insert("previous_name".into(), json!(p.node));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn reparent_node(ctx: &ToolContext, p: ReparentParams) -> ToolResult<ToolOutput> {
    let (t, v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(Some(&p.node))?;
        let parent = o.resolve_node(Some(&p.parent))?;
        o.reparent(id, parent, p.keep_world_transform)?;
        Ok(transform_json(o.node(id)))
    })?;
    let mut m = resp(&p.object, Some(&p.node), v);
    m.insert("parent".into(), json!(p.parent));
    m.insert("transform".into(), t);
    Ok(ToolOutput::json(Value::Object(m)))
}

fn set_transform(ctx: &ToolContext, p: SetTransformParams) -> ToolResult<ToolOutput> {
    if p.position.is_none() && p.rotation_deg.is_none() && p.scale.is_none() {
        return Err(ToolError::invalid(
            "give at least one of position, rotation_deg, scale",
        ));
    }
    let tp = TransformParam {
        position: p.position,
        rotation_deg: p.rotation_deg,
        scale: p.scale,
    };
    let ((name, t), v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        tp.apply(o.node_mut(id))?;
        Ok((o.node_name(id).to_string(), transform_json(o.node(id))))
    })?;
    let mut m = resp(&p.object, Some(&name), v);
    m.insert("transform".into(), t);
    Ok(ToolOutput::json(Value::Object(m)))
}

fn join_nodes(ctx: &ToolContext, p: JoinNodesParams) -> ToolResult<ToolOutput> {
    let ((rep, target_faces, paired), v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let target = o.resolve_node(Some(&p.target))?;
        let mut excluded = std::collections::BTreeSet::new();
        for name in &p.exclude {
            let id = o.resolve_node(Some(name))?;
            excluded.extend(o.subtree(id));
        }
        let mut cands: Vec<fm_scene::NodeId> = Vec::new();
        match &p.nodes {
            Some(names) => {
                if names.is_empty() {
                    return Err(ToolError::invalid("nodes is empty").hint(
                        "list the nodes to join, or omit nodes to join the target's descendants",
                    ));
                }
                for name in names {
                    let id = o.resolve_node(Some(name))?;
                    if p.descendants {
                        cands.extend(o.subtree(id));
                    } else {
                        cands.push(id);
                    }
                }
            }
            None => {
                if !p.descendants {
                    return Err(ToolError::invalid("nothing to join").hint(
                        "list nodes, or leave descendants=true to join the target's descendants",
                    ));
                }
                cands.extend(o.subtree(target).into_iter().skip(1));
            }
        }
        let mut sources = Vec::new();
        for id in cands {
            if id == target || excluded.contains(&id) || sources.contains(&id) {
                continue;
            }
            if !p.include_hidden && !o.effective_visible(id) {
                continue;
            }
            sources.push(id);
        }
        if sources.is_empty() {
            return Err(ToolError::invalid("no node left to join")
                .hint("check nodes / exclude, or set include_hidden=true for hidden nodes"));
        }
        let mesh = o.node(target).mesh;
        let decals = o.state.paint.decals.iter();
        let old = decals.filter(|d| Some(d.mesh) == mesh);
        let old = old.map(|d| d.name.clone()).collect();
        let rep = o.join_nodes(target, &sources, p.name_groups)?;
        let faces = o.node_mesh(target).map(|m| m.face_count()).unwrap_or(0);
        let mesh = o.node(target).mesh;
        let paired = mesh.map(|m| fm_paint::symmetry::pair_drawings(o, m, &old));
        Ok((rep, faces, paired.unwrap_or_default()))
    })?;
    let mut m = resp(&p.object, Some(&p.target), v);
    let per_node: serde_json::Map<String, Value> = rep
        .faces
        .iter()
        .map(|(n, f)| (n.clone(), ids(f.iter().copied())))
        .collect();
    let added: usize = rep.faces.iter().map(|(_, f)| f.len()).sum();
    m.insert("joined".into(), json!(rep.removed));
    m.insert("faces_by_node".into(), Value::Object(per_node));
    m.insert("faces_added".into(), json!(added));
    m.insert("target_faces".into(), json!(target_faces));
    m.insert("reparented".into(), json!(rep.reparented));
    if !paired.mirrored.is_empty() {
        let names = paired.mirrored.iter();
        let list: Vec<Value> = names.map(|n| json!({ "name": n })).collect();
        m.insert("drawings_mirrored".into(), json!(list));
    }
    let mut warnings = Vec::new();
    if !paired.removed.is_empty() {
        warnings.push(format!(
            "removed drawings that a symmetric one shows already: {}",
            paired.removed.join(", ")
        ));
    }
    if !paired.flipped.is_empty() {
        warnings.push(flip_warning(&paired.flipped));
    }
    if !warnings.is_empty() {
        m.insert("warnings".into(), json!(warnings));
    }
    Ok(ToolOutput::json(Value::Object(m)))
}

fn set_visibility(ctx: &ToolContext, p: VisibilityParams) -> ToolResult<ToolOutput> {
    let (_, v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(Some(&p.node))?;
        o.node_mut(id).visible = p.visible;
        Ok(())
    })?;
    let mut m = resp(&p.object, Some(&p.node), v);
    m.insert("visible".into(), json!(p.visible));
    Ok(ToolOutput::json(Value::Object(m)))
}
