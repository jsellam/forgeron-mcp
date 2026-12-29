//! Server and scene tools (§14.1).

use super::common::*;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::math::{rotation_out, round_vec};
use fm_core::{ToolError, ToolResult};
use fm_scene::paint::Maps;
use fm_scene::{NodeId, Object};
use glam::Vec3;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ObjectParam {
    /// Object name.
    pub object: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameObjectParams {
    /// Current object name.
    pub object: String,
    /// New name ([a-zA-Z0-9_-]{1,64}).
    pub new_name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaimParams {
    /// Object name.
    pub object: String,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    #[default]
    Summary,
    Full,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DescribeParams {
    /// Object name.
    pub object: String,
    /// Describe only this node's subtree (default: the whole object).
    #[serde(default)]
    pub node: Option<String>,
    /// "summary" (default) or "full" (adds per-mesh counts and local transforms).
    #[serde(default)]
    pub detail: Detail,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "server_info",
            "server",
            Read,
            Server,
            "Return the server version, project directory, limits, coordinate conventions and the list of tools. \
Call this first. Conventions: meters, right-handed, +Y up, asset front faces +Z; rotations are Euler angles in degrees applied in XYZ order. \
Example: server_info {}",
            server_info,
        ),
        ToolSpec::new(
            "list_objects",
            "scene",
            Read,
            Server,
            "List all objects with owner, version, node and face counts and paint mode. `unreadable_files` lists saved objects that could not be loaded, if any. Example: list_objects {}",
            list_objects,
        ),
        ToolSpec::new(
            "create_object",
            "scene",
            Mutate,
            Server,
            "Create an empty object (a root asset) with a root node of the same name. Add geometry with create_* tools. \
Returns {object, version, advice}: how to start the model. Example: create_object {\"object\":\"house\"}",
            create_object,
        ),
        ToolSpec::new(
            "delete_object",
            "scene",
            Mutate,
            Object,
            "Delete an object and its history. Example: delete_object {\"object\":\"house\"}",
            delete_object,
        ),
        ToolSpec::new(
            "rename_object",
            "scene",
            Mutate,
            Object,
            "Rename an object (its root node is renamed too when it had the same name). Example: rename_object {\"object\":\"house\",\"new_name\":\"cottage\"}",
            rename_object,
        ),
        ToolSpec::new(
            "claim_object",
            "scene",
            Mutate,
            Object,
            "Claim exclusive write access to an object for agent_id (required). Others can still read. Expires after 30 min idle. \
Example: claim_object {\"object\":\"car\",\"agent_id\":\"agent-a\"}",
            claim_object,
        ),
        ToolSpec::new(
            "release_object",
            "scene",
            Mutate,
            Object,
            "Release a claim made with claim_object (agent_id must match). Example: release_object {\"object\":\"car\",\"agent_id\":\"agent-a\"}",
            release_object,
        ),
        ToolSpec::new(
            "describe",
            "scene",
            Read,
            Object,
            "Describe an object: node tree with transforms, world pivots and bounds, mesh sharing (instances), groups with face counts, \
seam/sharp counts, UV status, paint mode, checkpoints. A mesh in several disconnected pieces shows `shells`, and `sunk_shells` for \
those planted into another piece of the same color (validate_mesh lists them). Use detail=\"full\" for per-mesh counts. \
Example: describe {\"object\":\"car\",\"node\":\"door_left\"}",
            describe,
        ),
    ]
}

fn server_info(ctx: &ToolContext, _p: NoParams) -> ToolResult<ToolOutput> {
    let tools: Vec<&str> = crate::tools::all_tools()
        .iter()
        .map(|t| t.name)
        .collect::<Vec<_>>()
        .into_iter()
        .collect();
    Ok(ToolOutput::json(json!({
        "name": "forgeron-mcp",
        "version": env!("CARGO_PKG_VERSION"),
        "project_dir": ctx.engine.project_dir().display().to_string(),
        "conventions": {
            "units": "meters",
            "handedness": "right-handed",
            "up": "+Y",
            "front": "+Z (the front view camera looks toward -Z)",
            "left_right": "role/view 'left' is the -X side, 'right' is the +X side",
            "rotations": "Euler angles in degrees, applied in XYZ order around the parent axes",
            "id_lists": "\"6-9,12\" strings or arrays of integers; outputs use the string form",
            "edges": "vertex pairs [a,b] (order-independent), edge IDs, or edge selectors such as {\"sharper_than\":30}",
            "camera": "yaw 0 looks from +Z (front), 90 from +X (right), -90 from -X; pitch > 0 looks from above",
            "face_frame": "on a face, n points out, v is up (world +Y projected; -Z on top faces, +Z on bottom faces) and u = v x n points right, as in the orthographic views"
        },
        "modeling_rules": [
            "Read the modeling guide before modeling (guide {}; one topic per stage, e.g. guide {\"topic\":\"blockout\"}). \
    Build each part from its silhouette (outline extrusion, extrude and scale, lathe, sweep); use primitives only for \
    parts that are primitive, never stack boxes to approximate a shape.",
            crate::one_skin_rule!(),
            crate::overlap_rule!(),
            "When working from a reference picture, check the model with compare_reference from the picture's point of view, \
    and fix every visible difference: proportions, missing parts, and the details on each face the picture shows, \
    including faces seen at an angle. validate_mesh lists z-fighting pairs."
        ],
        "limits": {
            "name": "[a-zA-Z0-9_-]{1,64}",
            "undo_depth": ctx.engine.config().undo_limit,
            "palette_size": 256,
            "cell_size": [128, 1024],
            "get_geometry_max_faces": super::modeling::GEOMETRY_CAP
        },
        "tools": tools,
    })))
}

fn list_objects(ctx: &ToolContext, _p: NoParams) -> ToolResult<ToolOutput> {
    let mut out = Vec::new();
    for name in ctx.engine.object_names() {
        if let Ok(v) = ctx.engine.read(&name, |o| {
            let mut v = json!({
                "object": o.name,
                "owner": o.owner,
                "version": o.version,
                "nodes": o.state.nodes.len(),
                "faces": o.face_count(),
                "paint_mode": o.state.paint.mode,
            });
            if o.state.paint.maps == Maps::Pbr {
                v["maps"] = json!(Maps::Pbr);
            }
            Ok(v)
        }) {
            out.push(v);
        }
    }
    let mut res = json!({ "objects": out });
    let unreadable: Vec<Value> = ctx
        .engine
        .unreadable_files()
        .into_iter()
        .map(
            |(n, f)| json!({ "object": n, "file": f.path.display().to_string(), "error": f.error }),
        )
        .collect();
    if !unreadable.is_empty() {
        res["unreadable_files"] = Value::Array(unreadable);
    }
    Ok(ToolOutput::json(res))
}

fn create_object(ctx: &ToolContext, p: ObjectParam) -> ToolResult<ToolOutput> {
    ctx.engine.create_object(ctx, &p.object)?;
    let v = ctx.engine.read(&p.object, |o| Ok(o.version))?;
    let mut out = json!({
        "object": p.object,
        "root_node": p.object,
        "version": v,
        "advice": concat!(
            crate::one_skin_rule!(),
            " List the parts first, each with the skin it belongs to. Worked example: guide {\"topic\":\"skin\"}."
        ),
    });
    // Only when it is useful: a preview can be opened, and nobody is looking at one yet.
    if ctx.engine.preview_host().is_some_and(|h| !h.watched())
        && std::env::var_os("FORGERON_MCP_NO_BROWSER").is_none()
    {
        out["live_preview"] = json!(format!(
            "No live preview is open. If a person is working with you, call preview {{\"object\":\"{}\"}} now, \
before modeling: the page follows every edit, so they can watch and correct you early.",
            p.object
        ));
    }
    Ok(ToolOutput::json(out))
}

fn delete_object(ctx: &ToolContext, p: ObjectParam) -> ToolResult<ToolOutput> {
    ctx.engine.delete_object(ctx, &p.object)?;
    Ok(ToolOutput::json(
        json!({ "object": p.object, "deleted": true }),
    ))
}

fn rename_object(ctx: &ToolContext, p: RenameObjectParams) -> ToolResult<ToolOutput> {
    let v = ctx.engine.rename_object(ctx, &p.object, &p.new_name)?;
    Ok(ToolOutput::json(
        json!({ "object": p.new_name, "previous_name": p.object, "version": v }),
    ))
}

fn claim_object(ctx: &ToolContext, p: ClaimParams) -> ToolResult<ToolOutput> {
    let agent = ctx
        .agent_id()
        .ok_or_else(|| ToolError::invalid("claim_object needs agent_id"))?
        .to_string();
    let timeout = ctx.engine.owner_timeout();
    let (owner, version) = ctx.engine.with_object_mut(&p.object, |o| {
        if let (Some(cur), Some(seen)) = (&o.owner, o.owner_seen)
            && cur != &agent
            && seen.elapsed() < timeout
        {
            return Err(ToolError::new(
                fm_core::ErrorCode::NotOwner,
                format!("object '{}' is already claimed by agent '{cur}'", o.name),
            )
            .hint("wait for release_object or work on another object"));
        }
        o.owner = Some(agent.clone());
        o.owner_seen = Some(std::time::Instant::now());
        Ok((agent.clone(), o.version))
    })?;
    Ok(ToolOutput::json(
        json!({ "object": p.object, "owner": owner, "version": version, "expires_after_idle_s": timeout.as_secs() }),
    ))
}

fn release_object(ctx: &ToolContext, p: ClaimParams) -> ToolResult<ToolOutput> {
    let agent = ctx.agent_id().map(String::from);
    let version = ctx.engine.with_object_mut(&p.object, |o| {
        match &o.owner {
            None => {}
            Some(cur) if Some(cur) == agent.as_ref() => {
                o.owner = None;
                o.owner_seen = None;
            }
            Some(cur) => {
                return Err(ToolError::new(
                    fm_core::ErrorCode::NotOwner,
                    format!("object '{}' is claimed by agent '{cur}'", o.name),
                ));
            }
        }
        Ok(o.version)
    })?;
    Ok(ToolOutput::json(
        json!({ "object": p.object, "owner": null, "version": version }),
    ))
}

pub fn node_json(o: &Object, id: NodeId, detail: Detail) -> Value {
    let n = o.node(id);
    let world = o.world_matrix(id);
    let pivot = world.transform_point3(Vec3::ZERO);
    let mut v = json!({
        "name": n.name,
        "position": round_vec(n.translation),
        "rotation_deg": rotation_out(n.rotation),
        "scale": round_vec(n.scale),
        "pivot_world": round_vec(pivot),
    });
    if !n.visible {
        v["visible"] = json!(false);
    }
    if let Some(mid) = n.mesh {
        let mesh = o.mesh(mid);
        let mut mv = json!({
            "faces": mesh.face_count(),
            "uv": mesh.uv_status(),
        });
        let pieces = super::modeling::pieces(o, mid);
        if pieces.count > 1 {
            mv["shells"] = json!(pieces.count);
        }
        if !pieces.sunk.is_empty() {
            mv["sunk_shells"] = json!(pieces.sunk.len());
        }
        let users = o.mesh_users(mid);
        if users.len() > 1 {
            let others: Vec<&str> = users
                .iter()
                .filter(|&&u| u != id)
                .map(|&u| o.node_name(u))
                .collect();
            mv["shared_with"] = json!(others);
        }
        if !mesh.groups.is_empty() {
            let g: BTreeMap<&str, usize> = mesh
                .groups
                .iter()
                .map(|(k, s)| (k.as_str(), s.len()))
                .collect();
            mv["groups"] = json!(g);
        }
        let seams = mesh.edges().filter(|(_, e)| e.seam).count();
        let sharp = mesh.edges().filter(|(_, e)| e.sharp).count();
        if seams > 0 {
            mv["seams"] = json!(seams);
        }
        if sharp > 0 {
            mv["sharp_edges"] = json!(sharp);
        }
        if detail == Detail::Full {
            mv["vertices"] = json!(mesh.vertex_count());
            mv["edges"] = json!(mesh.edge_count());
            mv["smooth_faces"] = json!(mesh.faces().filter(|(_, f)| f.smooth).count());
            mv["painted_faces"] = json!(mesh.faces().filter(|(_, f)| f.paint.is_some()).count());
            if let Some((lo, hi)) = mesh.bounds() {
                mv["local_bounds"] = json!({ "min": round_vec(lo), "max": round_vec(hi) });
            }
            let c = mesh.counters();
            mv["next_ids"] = json!({ "vertex": c.vertices, "face": c.faces, "edge": c.edges });
        }
        if let Some((lo, hi)) = o
            .world_bounds(id, true)
            .filter(|_| n.children.is_empty() || detail == Detail::Full)
        {
            mv["world_bounds"] = json!({ "min": round_vec(lo), "max": round_vec(hi) });
        }
        v["mesh"] = mv;
    }
    if !n.children.is_empty() {
        v["children"] = json!(
            n.children
                .iter()
                .map(|&c| node_json(o, c, detail))
                .collect::<Vec<_>>()
        );
    }
    v
}

fn describe(ctx: &ToolContext, p: DescribeParams) -> ToolResult<ToolOutput> {
    ctx.engine.read(&p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        let mut m = resp(&o.name, None, o.version);
        if let Some((lo, hi)) = o.world_bounds(id, false) {
            m.insert(
                "bounds".into(),
                json!({ "min": round_vec(lo), "max": round_vec(hi), "size": round_vec(hi - lo) }),
            );
        }
        let sub = o.subtree(id);
        m.insert("nodes".into(), json!(sub.len()));
        m.insert(
            "faces".into(),
            json!(
                sub.iter()
                    .filter_map(|&n| o.node_mesh(n))
                    .map(|m| m.face_count())
                    .sum::<usize>()
            ),
        );
        m.insert("tree".into(), node_json(o, id, p.detail));
        m.insert("paint_mode".into(), json!(o.state.paint.mode));
        if o.state.paint.maps == Maps::Pbr {
            m.insert("maps".into(), json!(Maps::Pbr));
        }
        m.insert("palette_colors".into(), json!(o.state.paint.palette.len()));
        m.insert(
            "checkpoints".into(),
            json!(o.history.checkpoints.keys().collect::<Vec<_>>()),
        );
        m.insert("undo_available".into(), json!(o.history.undo.len()));
        m.insert("redo_available".into(), json!(o.history.redo.len()));
        m.insert("owner".into(), json!(o.owner));
        Ok(ToolOutput::json(Value::Object(m)))
    })
}
