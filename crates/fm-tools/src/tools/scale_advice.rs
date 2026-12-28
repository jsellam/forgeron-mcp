//! The warning for nodes with relief whose scale changes how viewers show it, and the calls that
//! apply the scale to the mesh. They are for one node at a time: each has its own place.

use super::finish::digits4;
use fm_core::math::{rotation_out, round_vec};
use fm_paint::is_uneven;
use fm_scene::{MeshId, NodeId, Object};
use glam::{Mat3, Mat4, Quat, Vec3};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// At most this many names in a list.
const NAMES: usize = 5;

/// What is wrong on the nodes `mirrored` and `stretched`, and the calls for the first of them.
pub(super) fn scale_warning(
    o: &Object,
    mirrored: &[String],
    stretched: &[String],
) -> Option<String> {
    let mut nodes: Vec<&str> = mirrored.iter().map(String::as_str).collect();
    let more = stretched.iter().filter(|n| !mirrored.contains(n));
    nodes.extend(more.map(String::as_str));
    let first = o.resolve_node(Some(nodes.first()?)).ok()?;
    let mut wrong = Vec::new();
    if !mirrored.is_empty() {
        wrong.push(format!(
            "relief on nodes mirrored by a negative scale: {}; viewers do not agree on it and some show it inverted",
            mirrored.join(", ")
        ));
    }
    if !stretched.is_empty() {
        wrong.push(format!(
            "relief on nodes with an uneven scale: {}; viewers show it too steep or too flat",
            stretched.join(", ")
        ));
    }

    let root = o.node_name(o.root());
    let a = if nodes.contains(&root) {
        for_root(o)
    } else {
        for_child(o, first)
    };
    let about = o.node_name(a.node);
    let mut out = format!("{}. ", wrong.join("; "));
    let hidden = hidden(o, &a.joined);
    if !hidden.is_empty() {
        out.push_str(&format!(
            "First show {} (set_visibility): join_nodes leaves hidden nodes out. ",
            listed(&hidden)
        ));
    }
    out.push_str("To apply the scale to the mesh");
    if !nodes.contains(&about) {
        out.push_str(&format!(
            " of '{}', start with '{about}', which passes its scale on",
            nodes[0]
        ));
    }
    let calls: Vec<String> = a.calls.iter().map(|(t, a)| format!("{t} {a}")).collect();
    out.push_str(&format!(": {}", calls.join(", then ")));
    let mut notes = a.notes;
    let with = listed(&sharing(o, &a.joined));
    let shared = match (with.is_empty(), joins_copies(o, &a.joined)) {
        (true, false) => None,
        (false, false) => Some(format!("'{}' still shares its texels with {with}", a.into)),
        (true, true) => Some(format!(
            "The parts of '{}' still share their texels",
            a.into
        )),
        (false, true) => Some(format!(
            "The parts of '{}' still share their texels, with each other and with {with}",
            a.into
        )),
    };
    notes.extend(shared.map(|s| format!("{s}: pack_uvs separates them")));
    let done: Vec<&str> = a.joined.iter().map(|n| o.node_name(*n)).collect();
    nodes.retain(|n| !done.contains(n));
    if !nodes.is_empty() {
        notes.push(format!(
            "Same for: {}; bake_texture then gives their calls",
            listed(&nodes)
        ));
    }
    for n in notes {
        out.push_str(". ");
        out.push_str(&n);
    }
    Some(out)
}

/// What to do for one node.
struct Advice {
    node: NodeId,
    calls: Vec<(&'static str, Value)>,
    /// The nodes whose geometry goes into the new node.
    joined: Vec<NodeId>,
    /// The name that the new node ends up with.
    into: String,
    notes: Vec<String>,
}

fn listed(names: &[&str]) -> String {
    let shown = names[..names.len().min(NAMES)].join(", ");
    match names.len().saturating_sub(NAMES) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// The nodes to show for all of `joined` to be visible: themselves, or those above them.
fn hidden<'a>(o: &'a Object, joined: &[NodeId]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for n in joined {
        for n in std::iter::successors(Some(*n), |n| o.node(*n).parent) {
            let name = o.node_name(n);
            if !o.node(n).visible && !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// The nodes that keep the meshes of `joined`: their copy in the new node has the same UVs.
fn sharing<'a>(o: &'a Object, joined: &[NodeId]) -> Vec<&'a str> {
    let meshes: BTreeSet<MeshId> = joined.iter().filter_map(|n| o.node(*n).mesh).collect();
    let users = meshes.into_iter().flat_map(|m| o.mesh_users(m));
    let others = users.filter(|n| !joined.contains(n));
    others.map(|n| o.node_name(n)).collect()
}

/// Whether several of `joined` use one mesh: its copies in the new node have the same UVs.
fn joins_copies(o: &Object, joined: &[NodeId]) -> bool {
    let mut seen = BTreeSet::new();
    let mut meshes = joined.iter().filter_map(|n| o.node(*n).mesh);
    meshes.any(|m| !seen.insert(m))
}

/// Whether a node at `m` shows relief wrong.
fn is_bad(m: Mat4) -> bool {
    m.determinant() < 0.0 || is_uneven(Mat3::from_mat4(m))
}

/// A name that no node has yet.
fn free(o: &Object, name: &str) -> String {
    let more = (2..).map(|i| format!("{name}_{i}"));
    let mut names = std::iter::once(name.to_string()).chain(more);
    let is_free = |n: &String| o.resolve_node(Some(n)).is_err();
    names.find(is_free).unwrap_or_default()
}

/// The node under the root that undoes the scale of the root: its name, and the call that makes
/// it when there is none. Also its world transform.
fn even_node(o: &Object) -> (String, Option<(&'static str, Value)>, Mat4) {
    let root = o.node(o.root());
    let there = root.children.iter().find(|c| {
        let n = o.node(**c);
        n.translation == Vec3::ZERO && n.rotation.is_near_identity() && !is_bad(o.world_matrix(**c))
    });
    if let Some(c) = there {
        return (o.node_name(*c).to_string(), None, o.world_matrix(*c));
    }
    let name = free(o, "even");
    let undo = root.scale.to_array().map(|v| digits4(1.0 / v));
    let args = json!({"object": o.name, "node": name, "transform": {"scale": undo}});
    let world = Mat4::from_rotation_translation(root.rotation, root.translation);
    (name, Some(("add_node", args)), world)
}

fn root_stays(o: &Object, even: &str) -> String {
    let root = o.node_name(o.root());
    format!("The root '{root}' stays scaled: add later nodes under '{even}'")
}

/// The root cannot be joined: a node that shares its mesh is, and the root is emptied.
fn for_root(o: &Object) -> Advice {
    let (id, root) = (o.root(), o.node(o.root()));
    let (even, copy) = (free(o, "even"), free(o, "copy"));
    let undo = root.scale.to_array().map(|v| digits4(1.0 / v));
    let on_root = json!({"object": o.name, "node": root.name});
    let mut calls = vec![
        (
            "add_node",
            json!({"object": o.name, "node": even, "transform": {"scale": undo}}),
        ),
        (
            "instance_node",
            json!({"object": o.name, "source": root.name, "node": copy}),
        ),
        (
            "join_nodes",
            json!({"object": o.name, "target": even, "nodes": [copy]}),
        ),
    ];
    let mut notes = vec![root_stays(o, &even)];
    if let Some(mesh) = root.mesh {
        if o.mesh_users(mesh).len() > 1 {
            calls.push(("make_unique", on_root.clone()));
        }
        if o.state.paint.decals.iter().any(|d| d.mesh == mesh) {
            notes.push(format!(
                "The drawings moved too: remove_decal those left on the empty '{}'",
                root.name
            ));
        }
    }
    let mut delete = on_root;
    delete["faces"] = json!({"all": true});
    calls.push(("delete", delete));
    Advice {
        node: id,
        calls,
        joined: vec![id],
        into: even,
        notes,
    }
}

/// For `n`, or for the topmost node above it (the root aside) that already has a bad scale: a
/// new node takes its place, its geometry and its name.
fn for_child(o: &Object, n: NodeId) -> Advice {
    let parent = |n: NodeId| o.node(n).parent.filter(|p| *p != o.root());
    let above = std::iter::successors(Some(n), |n| parent(*n));
    let top = above.filter(|n| is_bad(o.world_matrix(*n))).last();
    let id = top.unwrap_or(n);
    let (node, world) = (o.node(id), o.world_matrix(id));
    let (mut calls, mut notes) = (Vec::new(), Vec::new());

    // Its place, without the scale. Under a root with a bad scale, that of a node which undoes it.
    let under = node.parent.unwrap_or(o.root());
    let (under, at, turn) = if is_bad(o.world_matrix(under)) {
        let (even, call, base) = even_node(o);
        calls.extend(call);
        notes.push(root_stays(o, &even));
        let m = base.inverse() * world;
        (even, m.w_axis.truncate(), rotation(Mat3::from_mat4(m)))
    } else {
        let name = o.node_name(under).to_string();
        (name, node.translation, node.rotation)
    };
    let uneven = is_uneven(Mat3::from_mat4(world));
    let mut place = json!({"position": round_vec(at), "rotation_deg": rotation_out(turn)});
    if !uneven && node.scale.x.abs() != 1.0 {
        place["scale"] = json!([0; 3].map(|_| digits4(node.scale.x.abs())));
    }
    let new = free(o, "new");
    calls.push((
        "add_node",
        json!({"object": o.name, "node": new, "parent": under, "transform": place}),
    ));

    let mut join = json!({"object": o.name, "target": new, "nodes": [node.name]});
    let mut joined = vec![id];
    if uneven {
        // A child that is turned under an uneven scale has a shape that no node can give it.
        joined = o.subtree(id);
        let names: Vec<&str> = joined[1..].iter().map(|n| o.node_name(*n)).collect();
        if !names.is_empty() {
            notes.push(format!(
                "This merges into '{}', for good, the nodes under it: {}",
                node.name,
                listed(&names)
            ));
        }
    } else if !node.children.is_empty() {
        join["descendants"] = json!(false);
    }
    calls.push(("join_nodes", join));
    calls.push((
        "rename_node",
        json!({"object": o.name, "node": new, "new_name": node.name}),
    ));
    Advice {
        node: id,
        calls,
        joined,
        into: node.name.clone(),
        notes,
    }
}

/// The turn of `m` without its scale, nor its mirroring if it has one.
fn rotation(m: Mat3) -> Quat {
    let side = m.determinant().signum();
    let x = (m.x_axis * side).normalize_or(Vec3::X);
    let y = (m.y_axis - x * x.dot(m.y_axis)).normalize_or(x.any_orthonormal_vector());
    Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y)))
}
