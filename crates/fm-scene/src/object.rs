//! Objects and nodes (§4.1).

use crate::decal::{DecalGeom, DecalImage, free_image_name, is_image_name};
use crate::history::History;
use crate::paint::PaintData;
use fm_core::{ErrorCode, IdCounters, Mesh, ToolError, ToolResult};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub type NodeId = u32;
pub type MeshId = u32;

/// Check a name against `[a-zA-Z0-9_-]{1,64}`.
pub fn validate_name(kind: &str, name: &str) -> ToolResult<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(ToolError::invalid(format!("invalid {kind} name '{name}'"))
            .hint("names use 1-64 characters from [a-zA-Z0-9_-]"))
    }
}

/// A node: transform + optional mesh. Its origin is its pivot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    pub mesh: Option<MeshId>,
    pub visible: bool,
}

impl Node {
    pub fn new(name: &str, parent: Option<NodeId>) -> Self {
        Node {
            name: name.to_string(),
            parent,
            children: Vec::new(),
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            mesh: None,
            visible: true,
        }
    }

    pub fn local_matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    pub fn set_from_matrix(&mut self, m: Mat4) {
        let (s, r, t) = m.to_scale_rotation_translation();
        self.scale = s;
        self.rotation = r.normalize();
        self.translation = t;
    }
}

/// Set a node's local matrix, refusing results that TRS cannot represent (shear).
fn set_checked(n: &mut Node, m: Mat4) -> ToolResult<()> {
    n.set_from_matrix(m);
    let back = n.local_matrix();
    let err = (back - m)
        .to_cols_array()
        .iter()
        .fold(0.0f32, |a, x| a.max(x.abs()));
    let scale = m.to_cols_array().iter().fold(1.0f32, |a, x| a.max(x.abs()));
    if err > 1e-3 * scale {
        return Err(ToolError::new(
            ErrorCode::GeometryError,
            format!("node '{}' would need a sheared transform", n.name),
        )
        .hint("avoid non-uniform scales on parents of re-oriented pivots"));
    }
    Ok(())
}

/// What the mesh of a joined node became on the target.
#[derive(Debug, Clone)]
pub struct JoinedMesh {
    /// From the space of the target to that of the node.
    pub to_node: Mat4,
    pub faces: Vec<fm_core::FaceId>,
    /// The names of its decals there.
    pub decals: Vec<String>,
}

/// What [`Object::join_nodes`] did.
#[derive(Debug, Clone, Default)]
pub struct JoinReport {
    /// Each joined node (in order) and the target faces its geometry became.
    pub faces: Vec<(String, Vec<fm_core::FaceId>)>,
    /// The joined nodes that have a mesh.
    pub meshes: Vec<JoinedMesh>,
    /// Children of joined nodes that were not joined, now children of the target.
    pub reparented: Vec<String>,
    /// Nodes removed by the join.
    pub removed: Vec<String>,
}

/// Everything history snapshots: nodes, meshes, paint. Cloning is cheap
/// (meshes are shared behind `Arc` and copied on write).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObjectState {
    pub nodes: BTreeMap<NodeId, Node>,
    pub root: NodeId,
    pub meshes: BTreeMap<MeshId, Arc<Mesh>>,
    pub paint: PaintData,
}

impl ObjectState {
    /// Whether the nodes form a tree and use meshes that exist. Walking them ends only then, so
    /// a state read from a file has to be checked first.
    pub fn is_tree(&self) -> bool {
        let root = self.nodes.get(&self.root);
        if root.is_none_or(|r| r.parent.is_some()) {
            return false;
        }
        let mut seen = BTreeSet::from([self.root]);
        let mut next = vec![self.root];
        while let Some(id) = next.pop() {
            for c in &self.nodes[&id].children {
                let ours = self.nodes.get(c).is_some_and(|n| n.parent == Some(id));
                if !ours || !seen.insert(*c) {
                    return false;
                }
                next.push(*c);
            }
        }
        let meshes = |n: &Node| n.mesh.is_none_or(|m| self.meshes.contains_key(&m));
        seen.len() == self.nodes.len() && self.nodes.values().all(meshes)
    }
}

/// Counters that are never rolled back (§4.3).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Counters {
    pub next_node: NodeId,
    pub next_mesh: MeshId,
    /// Highest ID counters ever reached per mesh.
    pub mesh_ids: BTreeMap<MeshId, IdCounters>,
    /// Highest ID counters ever reached by the mesh of a node, by node name, so
    /// that IDs a node exposed are never handed out again, even if the node's
    /// mesh is replaced (undo of its first primitive, make_unique, re-creation).
    pub name_ids: BTreeMap<String, IdCounters>,
}

/// A root asset: unit of ownership, locking, history and export.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Object {
    pub name: String,
    pub state: ObjectState,
    pub version: u64,
    pub counters: Counters,
    pub history: History,
    /// Current owner (claim_object). Not persisted.
    #[serde(skip)]
    pub owner: Option<String>,
    /// Last time the owner touched the object (for expiry).
    #[serde(skip)]
    pub owner_seen: Option<std::time::Instant>,
    /// Baked maps of the current version (texture mode), computed lazily.
    /// Locked while they are baked, like `ao_cache`: never bake from inside a parallel loop,
    /// where a thread that waits may take a job that wants the same lock.
    #[serde(skip)]
    pub bake_cache: Arc<std::sync::Mutex<Option<(u64, Arc<crate::paint::MapSet>)>>>,
    /// Ambient occlusion per texel, keyed by a hash of what it depends on (geometry,
    /// UVs, transforms, resolution, AO radii), so repainting does not recompute it.
    #[serde(skip)]
    pub ao_cache: Arc<std::sync::Mutex<Option<(u64, Arc<Vec<f32>>)>>>,
    /// Images of the decals, by the key their shapes hold. They are outside the state, so
    /// snapshots stay small. None is dropped while the object is in memory, since undo may
    /// bring its shape back; those nothing uses are left out of the saved file.
    pub images: BTreeMap<u64, Arc<DecalImage>>,
}

/// 64-bit FNV-1a. Its result is stored, so it must be the same in every build, which the
/// standard library's hasher does not promise.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

impl Object {
    pub fn new(name: &str) -> ToolResult<Object> {
        validate_name("object", name)?;
        let mut nodes = BTreeMap::new();
        nodes.insert(0, Node::new(name, None));
        Ok(Object {
            name: name.to_string(),
            state: ObjectState {
                nodes,
                root: 0,
                meshes: BTreeMap::new(),
                paint: PaintData::default(),
            },
            version: 0,
            counters: Counters {
                next_node: 1,
                ..Default::default()
            },
            history: History::new(crate::history::DEFAULT_UNDO_LIMIT),
            owner: None,
            owner_seen: None,
            bake_cache: Default::default(),
            ao_cache: Default::default(),
            images: BTreeMap::new(),
        })
    }

    /// A private copy to try edits on: same content and version, no owner and no undo stack.
    /// The baked maps are not shared, since the copy's versions mean something else.
    pub fn scratch(&self) -> Object {
        let mut o = self.clone();
        o.owner = None;
        o.owner_seen = None;
        o.history.undo.clear();
        o.history.redo.clear();
        o.bake_cache = Default::default();
        o
    }

    // ------------------------------------------------------------ images

    /// Keep an image and return its key. Equal images are stored once.
    pub fn add_image(&mut self, png: Vec<u8>) -> u64 {
        let mut key = fnv1a(&png);
        // Another image may have the same hash: take the next free key.
        while let Some(i) = self.images.get(&key) {
            if i.png == png {
                return key;
            }
            key = key.wrapping_add(1);
        }
        self.images.insert(key, Arc::new(DecalImage::new(png)));
        key
    }

    /// Keys of the images that the decals of the object or of its checkpoints show.
    pub fn used_images(&self) -> BTreeSet<u64> {
        let checkpoints = self.history.checkpoints.values().map(|c| &c.state);
        std::iter::once(&self.state)
            .chain(checkpoints)
            .flat_map(|s| &s.paint.decals)
            .flat_map(|d| &d.shapes)
            .filter_map(|s| match s.geom {
                DecalGeom::Image { image, .. } => Some(image),
                _ => None,
            })
            .collect()
    }

    // ------------------------------------------------------------ nodes

    pub fn root(&self) -> NodeId {
        self.state.root
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.state.nodes[&id]
    }

    pub fn node_mut(&mut self, id: NodeId) -> &mut Node {
        self.state.nodes.get_mut(&id).expect("node exists")
    }

    pub fn find_node(&self, name: &str) -> Option<NodeId> {
        self.state
            .nodes
            .iter()
            .find(|(_, n)| n.name == name)
            .map(|(&id, _)| id)
    }

    /// Resolve an optional node name (None → root).
    pub fn resolve_node(&self, name: Option<&str>) -> ToolResult<NodeId> {
        match name {
            None => Ok(self.root()),
            Some(n) => self.find_node(n).ok_or_else(|| {
                ToolError::not_found(format!(
                    "node '{n}' does not exist in object '{}'",
                    self.name
                ))
                .hint("call describe to list the nodes of this object")
            }),
        }
    }

    pub fn node_name(&self, id: NodeId) -> &str {
        &self.node(id).name
    }

    /// Add an empty node under `parent`.
    pub fn add_node(&mut self, name: &str, parent: NodeId) -> ToolResult<NodeId> {
        validate_name("node", name)?;
        if self.find_node(name).is_some() {
            return Err(ToolError::new(
                ErrorCode::AlreadyExists,
                format!("node '{name}' already exists in object '{}'", self.name),
            )
            .hint("pick another name, or call describe to list the nodes"));
        }
        let id = self.counters.next_node;
        self.counters.next_node += 1;
        self.state.nodes.insert(id, Node::new(name, Some(parent)));
        self.node_mut(parent).children.push(id);
        Ok(id)
    }

    /// Node and all its descendants (depth-first, parent before children).
    pub fn subtree(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = vec![id];
        let mut i = 0;
        while i < out.len() {
            out.extend(self.node(out[i]).children.iter().copied());
            i += 1;
        }
        out
    }

    pub fn is_ancestor(&self, ancestor: NodeId, mut node: NodeId) -> bool {
        while let Some(p) = self.node(node).parent {
            if p == ancestor {
                return true;
            }
            node = p;
        }
        false
    }

    /// Remove a node. Without `recursive`, its children move to its parent
    /// (keeping their world transforms).
    pub fn remove_node(&mut self, id: NodeId, recursive: bool) -> ToolResult<Vec<NodeId>> {
        if id == self.root() {
            return Err(ToolError::invalid("the root node cannot be removed")
                .hint("call delete_object to remove the whole object"));
        }
        let parent = self.node(id).parent.unwrap();
        let removed = if recursive {
            self.subtree(id)
        } else {
            for c in self.node(id).children.clone() {
                self.reparent(c, parent, true)?;
            }
            vec![id]
        };
        self.node_mut(parent).children.retain(|&c| c != id);
        for n in &removed {
            self.state.nodes.remove(n);
        }
        self.gc_meshes();
        Ok(removed)
    }

    pub fn reparent(&mut self, id: NodeId, new_parent: NodeId, keep_world: bool) -> ToolResult<()> {
        if id == self.root() {
            return Err(ToolError::invalid("the root node cannot be reparented"));
        }
        if id == new_parent || self.is_ancestor(id, new_parent) {
            return Err(ToolError::invalid(
                "a node cannot be parented to itself or one of its descendants",
            ));
        }
        let world = self.world_matrix(id);
        let old = self.node(id).parent.unwrap();
        self.node_mut(old).children.retain(|&c| c != id);
        self.node_mut(new_parent).children.push(id);
        self.node_mut(id).parent = Some(new_parent);
        if keep_world {
            let pw = self.world_matrix(new_parent);
            let local = pw.inverse() * world;
            self.node_mut(id).set_from_matrix(local);
        }
        Ok(())
    }

    /// Local-to-world matrix of a node.
    pub fn world_matrix(&self, id: NodeId) -> Mat4 {
        let n = self.node(id);
        let local = n.local_matrix();
        match n.parent {
            Some(p) => self.world_matrix(p) * local,
            None => local,
        }
    }

    /// World matrix with temporary local overrides (preview_pose).
    pub fn world_matrix_with(&self, id: NodeId, overrides: &BTreeMap<NodeId, Mat4>) -> Mat4 {
        let n = self.node(id);
        let local = overrides
            .get(&id)
            .copied()
            .unwrap_or_else(|| n.local_matrix());
        match n.parent {
            Some(p) => self.world_matrix_with(p, overrides) * local,
            None => local,
        }
    }

    /// Whether the node and all its ancestors are visible.
    pub fn effective_visible(&self, mut id: NodeId) -> bool {
        loop {
            let n = self.node(id);
            if !n.visible {
                return false;
            }
            match n.parent {
                Some(p) => id = p,
                None => return true,
            }
        }
    }

    // ------------------------------------------------------------ meshes

    pub fn mesh(&self, id: MeshId) -> &Mesh {
        &self.state.meshes[&id]
    }

    /// The mesh of a node, if it has one.
    pub fn node_mesh(&self, node: NodeId) -> Option<&Mesh> {
        self.node(node).mesh.map(|m| self.mesh(m))
    }

    /// The node's mesh or an error explaining how to add geometry.
    pub fn require_mesh(&self, node: NodeId) -> ToolResult<&Mesh> {
        self.node_mesh(node).ok_or_else(|| {
            ToolError::not_found(format!(
                "node '{}' of object '{}' has no mesh",
                self.node_name(node),
                self.name
            ))
            .hint("add geometry with a create_* primitive tool first")
        })
    }

    /// Mutable access to a node's mesh (copy-on-write), creating an empty mesh if needed.
    pub fn mesh_mut(&mut self, node: NodeId) -> &mut Mesh {
        let id = match self.node(node).mesh {
            Some(id) => id,
            None => {
                let id = self.counters.next_mesh;
                self.counters.next_mesh += 1;
                self.state.meshes.insert(id, Arc::new(Mesh::new()));
                self.node_mut(node).mesh = Some(id);
                id
            }
        };
        let floor = self.id_floor(node);
        let m = Arc::make_mut(self.state.meshes.get_mut(&id).unwrap());
        m.reserve_ids(floor);
        m
    }

    /// Lowest allowed ID counters for a node's mesh.
    fn id_floor(&self, node: NodeId) -> IdCounters {
        let n = self.node(node);
        let by_name = self
            .counters
            .name_ids
            .get(&n.name)
            .copied()
            .unwrap_or_default();
        let by_mesh = n
            .mesh
            .and_then(|m| self.counters.mesh_ids.get(&m).copied())
            .unwrap_or_default();
        by_name.max(by_mesh)
    }

    /// Rename a node, carrying its ID watermark.
    pub fn rename_node(&mut self, node: NodeId, new_name: &str) -> ToolResult<()> {
        validate_name("node", new_name)?;
        if self.find_node(new_name).is_some_and(|n| n != node) {
            return Err(ToolError::new(
                ErrorCode::AlreadyExists,
                format!("node '{new_name}' already exists in object '{}'", self.name),
            ));
        }
        let old = self.node(node).name.clone();
        if let Some(c) = self.counters.name_ids.get(&old).copied() {
            let e = self
                .counters
                .name_ids
                .entry(new_name.to_string())
                .or_default();
            *e = e.max(c);
        }
        self.node_mut(node).name = new_name.to_string();
        Ok(())
    }

    /// Nodes sharing a mesh.
    pub fn mesh_users(&self, mesh: MeshId) -> Vec<NodeId> {
        self.state
            .nodes
            .iter()
            .filter(|(_, n)| n.mesh == Some(mesh))
            .map(|(&id, _)| id)
            .collect()
    }

    /// Give a node its own copy of its mesh.
    pub fn make_unique(&mut self, node: NodeId) -> ToolResult<bool> {
        let Some(mid) = self.node(node).mesh else {
            return Err(ToolError::invalid(format!(
                "node '{}' has no mesh",
                self.node_name(node)
            )));
        };
        if self.mesh_users(mid).len() < 2 {
            return Ok(false);
        }
        let copy = (*self.state.meshes[&mid]).clone();
        let id = self.counters.next_mesh;
        self.counters.next_mesh += 1;
        if let Some(c) = self.counters.mesh_ids.get(&mid).copied() {
            self.counters.mesh_ids.insert(id, c);
        }
        self.state.meshes.insert(id, Arc::new(copy));
        self.node_mut(node).mesh = Some(id);
        self.copy_decals(mid, id, Mat4::IDENTITY);
        Ok(true)
    }

    /// Copy the decals of a mesh to another one, whose local space maps to the first
    /// one's through `inv`. Names already used there get a numeric suffix, and the images of a
    /// drawing follow its name. Returns the names of the copies.
    fn copy_decals(&mut self, from: MeshId, to: MeshId, inv: Mat4) -> Vec<String> {
        let decals = &mut self.state.paint.decals;
        let copies: Vec<_> = decals.iter().filter(|d| d.mesh == from).cloned().collect();
        // By their name before.
        let mut names: Vec<(String, String)> = Vec::new();
        for mut d in copies {
            let taken = |n: &str| decals.iter().any(|x| x.mesh == to && x.name == n);
            let mut before = names.iter().rev();
            let of = before.find(|(old, _)| is_image_name(old, &d.name));
            let old = d.name.clone();
            match of {
                Some((old, new)) if old != new || taken(&d.name) => {
                    d.name = free_image_name(new, taken);
                }
                _ if taken(&d.name) => {
                    let free = (2..).map(|i| format!("{}_{i}", d.name));
                    d.name = free.into_iter().find(|n| !taken(n)).unwrap();
                }
                _ => {}
            }
            names.push((old, d.name.clone()));
            d.mesh = to;
            d.rebase(inv);
            decals.push(d);
        }
        names.into_iter().map(|(_, new)| new).collect()
    }

    /// Drop meshes no node references, and their decals.
    pub fn gc_meshes(&mut self) {
        let used: std::collections::BTreeSet<MeshId> =
            self.state.nodes.values().filter_map(|n| n.mesh).collect();
        self.state.meshes.retain(|id, _| used.contains(id));
        let decals = &mut self.state.paint.decals;
        decals.retain(|d| used.contains(&d.mesh));
    }

    /// Record the ID high-water marks of all meshes (call after every mutation).
    pub fn update_watermarks(&mut self) {
        for (&id, m) in &self.state.meshes {
            let c = m.counters();
            let e = self.counters.mesh_ids.entry(id).or_default();
            *e = e.max(c);
        }
        for n in self.state.nodes.values() {
            if let Some(m) = n.mesh {
                let c = self.state.meshes[&m].counters();
                let e = self.counters.name_ids.entry(n.name.clone()).or_default();
                *e = e.max(c);
            }
        }
    }

    /// Restore a state snapshot, keeping ID counters monotonic.
    pub fn restore(&mut self, state: ObjectState) {
        self.state = state;
        let floors: Vec<(MeshId, IdCounters)> = self
            .state
            .nodes
            .iter()
            .filter_map(|(&nid, n)| n.mesh.map(|m| (m, self.id_floor(nid))))
            .collect();
        for (mid, c) in floors {
            let m = self.state.meshes.get_mut(&mid).unwrap();
            if m.counters() != c.max(m.counters()) {
                Arc::make_mut(m).reserve_ids(c);
            }
        }
    }

    /// Bounds of a node's geometry in its own local space: its mesh if it has
    /// one, otherwise all meshes of its subtree.
    pub fn local_bounds(&self, node: NodeId) -> Option<(Vec3, Vec3)> {
        if let Some(m) = self.node_mesh(node) {
            return m.bounds();
        }
        let inv = self.world_matrix(node).inverse();
        let mut acc: Option<(Vec3, Vec3)> = None;
        for id in self.subtree(node) {
            let Some(mesh) = self.node_mesh(id) else {
                continue;
            };
            let m = inv * self.world_matrix(id);
            for (_, p) in mesh.vertices() {
                let q = m.transform_point3(p);
                acc = Some(match acc {
                    None => (q, q),
                    Some((lo, hi)) => (lo.min(q), hi.max(q)),
                });
            }
        }
        acc
    }

    /// Move a node's origin (pivot) to `world_point` and optionally re-orient it
    /// to `world_rotation`, without moving any geometry: the mesh, the children
    /// and every other node sharing the mesh are compensated. Returns the other
    /// nodes sharing the mesh (their pivots move the same way, in their own frame).
    pub fn set_pivot(
        &mut self,
        node: NodeId,
        world_point: Vec3,
        world_rotation: Option<Quat>,
    ) -> ToolResult<Vec<NodeId>> {
        let parent_w = self
            .node(node)
            .parent
            .map(|p| self.world_matrix(p))
            .unwrap_or(Mat4::IDENTITY);
        let old_local = self.node(node).local_matrix();
        let n = self.node(node).clone();
        let new_rot_local = match world_rotation {
            None => n.rotation,
            Some(rw) => {
                let s = n.scale;
                let uniform = (s.x - s.y).abs() < 1e-5 * s.x.abs().max(1.0)
                    && (s.y - s.z).abs() < 1e-5 * s.y.abs().max(1.0);
                if !uniform {
                    return Err(ToolError::new(ErrorCode::GeometryError, format!("node '{}' has a non-uniform scale; cannot re-orient its pivot", n.name))
                        .hint("set its scale to uniform (e.g. scale the vertices instead), or omit align_to"));
                }
                let (_, pr, _) = parent_w.to_scale_rotation_translation();
                (pr.inverse() * rw).normalize()
            }
        };
        let t_local = parent_w.inverse().transform_point3(world_point);
        let new_local = Mat4::from_scale_rotation_translation(n.scale, new_rot_local, t_local);
        let m = new_local.inverse() * old_local; // old local frame -> new local frame
        let m_inv = m.inverse();
        if !m.is_finite() || !m_inv.is_finite() {
            return Err(ToolError::new(
                ErrorCode::GeometryError,
                "the pivot transform is degenerate",
            ));
        }
        let users: Vec<NodeId> = match n.mesh {
            Some(mid) => self.mesh_users(mid),
            None => vec![node],
        };
        // Geometry.
        if n.mesh.is_some() {
            let mesh = self.mesh_mut(node);
            let ids: Vec<_> = mesh.vertices().map(|(v, _)| v).collect();
            for v in ids {
                let p = mesh.vertex(v).unwrap();
                mesh.set_pos(v, m.transform_point3(p));
            }
            if m.determinant() < 0.0 {
                for f in mesh.face_ids() {
                    let face = mesh.face_mut(f).unwrap();
                    face.verts.reverse();
                    if let Some(uv) = face.uvs.as_mut() {
                        uv.reverse();
                    }
                }
            }
        }
        // Drawings stay where they are on the surface.
        if let Some(mid) = n.mesh {
            let decals = &mut self.state.paint.decals;
            for d in decals.iter_mut().filter(|d| d.mesh == mid) {
                d.rebase(m_inv);
            }
        }
        // Nodes: each user gets L * M^-1; their children get M * C.
        for &u in &users {
            let lu = self.node(u).local_matrix() * m_inv;
            set_checked(self.node_mut(u), lu)?;
            for c in self.node(u).children.clone() {
                let lc = m * self.node(c).local_matrix();
                set_checked(self.node_mut(c), lc)?;
            }
        }
        Ok(users.into_iter().filter(|&u| u != node).collect())
    }

    /// Join `sources` into `target`: their geometry is copied into the target's mesh
    /// at the same place in the world (UVs, paint, smooth flags, groups, sharp edges and
    /// seams kept; mirrored copies are rewound so they still face outward), then the
    /// source nodes are removed. Children of a source that are not joined move under the
    /// target, keeping their world placement. Paint operations tied to a source node now
    /// use the target's frame. With `name_groups`, each source's faces also form a group
    /// named after the source node.
    pub fn join_nodes(
        &mut self,
        target: NodeId,
        sources: &[NodeId],
        name_groups: bool,
    ) -> ToolResult<JoinReport> {
        let mut order: Vec<NodeId> = Vec::new();
        for &s in sources {
            if !order.contains(&s) {
                order.push(s);
            }
        }
        for &s in &order {
            if s == target {
                return Err(ToolError::invalid(format!(
                    "node '{}' cannot be joined into itself",
                    self.node_name(s)
                ))
                .hint("leave the target out of the nodes to join"));
            }
            if s == self.root() {
                return Err(
                    ToolError::invalid("the root node cannot be joined into another node")
                        .hint("make the root the target instead"),
                );
            }
            if self.is_ancestor(s, target) {
                return Err(ToolError::invalid(format!(
                    "node '{}' is an ancestor of the target '{}'",
                    self.node_name(s),
                    self.node_name(target)
                ))
                .hint("join into the ancestor instead (target = the ancestor), or exclude it"));
            }
        }
        let joined: std::collections::BTreeSet<NodeId> = order.iter().copied().collect();
        if self.node(target).mesh.is_some() {
            self.make_unique(target)?;
        }
        let to_target = self.world_matrix(target).inverse();
        if !to_target.is_finite() {
            return Err(ToolError::new(
                ErrorCode::GeometryError,
                format!(
                    "node '{}' has a degenerate transform",
                    self.node_name(target)
                ),
            )
            .hint("give the target a non-zero scale"));
        }
        let mut report = JoinReport::default();
        for &s in &order {
            let name = self.node_name(s).to_string();
            let Some(mid) = self.node(s).mesh else {
                report.faces.push((name, Vec::new()));
                continue;
            };
            let src: Arc<Mesh> = self.state.meshes[&mid].clone();
            let m = to_target * self.world_matrix(s);
            if !m.is_finite() {
                return Err(ToolError::new(
                    ErrorCode::GeometryError,
                    format!("node '{name}' has a degenerate transform"),
                ));
            }
            let flip = m.determinant() < 0.0;
            let dst = self.mesh_mut(target);
            let mut vmap: std::collections::HashMap<fm_core::VertId, fm_core::VertId> =
                std::collections::HashMap::new();
            let mut fmap: BTreeMap<fm_core::FaceId, fm_core::FaceId> = BTreeMap::new();
            for (f, face) in src.faces() {
                let mut verts = Vec::with_capacity(face.verts.len());
                for v in &face.verts {
                    let nv = match vmap.get(v) {
                        Some(&nv) => nv,
                        None => {
                            let p = src.pos(*v)?;
                            let nv = dst.add_vertex(m.transform_point3(p));
                            vmap.insert(*v, nv);
                            nv
                        }
                    };
                    verts.push(nv);
                }
                let mut uvs = face.uvs.clone();
                if flip {
                    verts.reverse();
                    if let Some(u) = uvs.as_mut() {
                        u.reverse();
                    }
                }
                let nf = dst.add_face(fm_core::Face {
                    verts,
                    uvs,
                    smooth: face.smooth,
                    paint: face.paint,
                })?;
                fmap.insert(f, nf);
            }
            for (_, e) in src.edges() {
                if !(e.seam || e.sharp) {
                    continue;
                }
                let (Some(&a), Some(&b)) = (vmap.get(&e.v[0]), vmap.get(&e.v[1])) else {
                    continue;
                };
                if let Some(id) = dst.edge_id(a, b)
                    && let Some(de) = dst.edge_mut(id)
                {
                    de.seam |= e.seam;
                    de.sharp |= e.sharp;
                }
            }
            for (g, set) in &src.groups {
                let mapped: Vec<_> = set.iter().filter_map(|f| fmap.get(f).copied()).collect();
                if !mapped.is_empty() {
                    dst.add_to_group(g, mapped);
                }
            }
            let new_faces: Vec<_> = fmap.values().copied().collect();
            if name_groups && !new_faces.is_empty() {
                dst.add_to_group(&name, new_faces.iter().copied());
            }
            report.faces.push((name, new_faces.clone()));
            let target_mesh = self.node(target).mesh.expect("mesh_mut created it");
            let to_node = m.inverse();
            let decals = self.copy_decals(mid, target_mesh, to_node);
            report.meshes.push(JoinedMesh {
                to_node,
                faces: new_faces,
                decals,
            });
        }
        for &s in &order {
            for c in self.node(s).children.clone() {
                if !joined.contains(&c) {
                    self.reparent(c, target, true)?;
                    report.reparented.push(self.node_name(c).to_string());
                }
            }
        }
        for &s in &order {
            if self.state.nodes.contains_key(&s) {
                report.removed.push(self.node_name(s).to_string());
                self.remove_node(s, false)?;
            }
        }
        for op in &mut self.state.paint.ops {
            if op.node.is_some_and(|n| joined.contains(&n)) {
                op.node = Some(target);
            }
        }
        self.gc_meshes();
        Ok(report)
    }

    /// World-space bounds of a node subtree (visible nodes with meshes).
    pub fn world_bounds(&self, root: NodeId, include_hidden: bool) -> Option<(Vec3, Vec3)> {
        let mut acc: Option<(Vec3, Vec3)> = None;
        for id in self.subtree(root) {
            if !include_hidden && !self.effective_visible(id) {
                continue;
            }
            let Some(mesh) = self.node_mesh(id) else {
                continue;
            };
            let m = self.world_matrix(id);
            for (_, p) in mesh.vertices() {
                let w = m.transform_point3(p);
                acc = Some(match acc {
                    None => (w, w),
                    Some((lo, hi)) => (lo.min(w), hi.max(w)),
                });
            }
        }
        acc
    }

    /// Total face count over all nodes (instances counted once per node).
    pub fn face_count(&self) -> usize {
        self.state
            .nodes
            .values()
            .filter_map(|n| n.mesh)
            .map(|m| self.mesh(m).face_count())
            .sum()
    }

    /// Rebuild derived indices after deserialization.
    pub fn after_load(&mut self) {
        for m in self.state.meshes.values_mut() {
            Arc::make_mut(m).rebuild_index();
        }
        for c in self.history.checkpoints.values_mut() {
            for m in c.state.meshes.values_mut() {
                Arc::make_mut(m).rebuild_index();
            }
        }
        if self.history.limit == 0 {
            self.history.limit = crate::history::DEFAULT_UNDO_LIMIT;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hierarchy_and_world_matrix() {
        let mut o = Object::new("car").unwrap();
        let body = o.add_node("body", o.root()).unwrap();
        let door = o.add_node("door", body).unwrap();
        o.node_mut(body).translation = Vec3::new(1.0, 0.0, 0.0);
        o.node_mut(door).translation = Vec3::new(0.0, 2.0, 0.0);
        let w = o.world_matrix(door).transform_point3(Vec3::ZERO);
        assert!((w - Vec3::new(1.0, 2.0, 0.0)).length() < 1e-6);
        assert!(o.add_node("door", body).is_err());
        assert!(o.add_node("bad name", body).is_err());
        o.reparent(door, o.root(), true).unwrap();
        let w2 = o.world_matrix(door).transform_point3(Vec3::ZERO);
        assert!((w2 - w).length() < 1e-6);
        assert!(o.reparent(body, door, true).is_ok());
        assert!(o.reparent(door, body, true).is_err());
    }

    #[test]
    fn instancing_and_make_unique() {
        let mut o = Object::new("cart").unwrap();
        let a = o.add_node("a", o.root()).unwrap();
        o.mesh_mut(a).add_vertex(Vec3::ZERO);
        let b = o.add_node("b", o.root()).unwrap();
        o.node_mut(b).mesh = o.node(a).mesh;
        assert_eq!(o.mesh_users(o.node(a).mesh.unwrap()).len(), 2);
        assert!(o.make_unique(b).unwrap());
        assert_ne!(o.node(a).mesh, o.node(b).mesh);
        o.remove_node(b, false).unwrap();
        assert_eq!(o.state.meshes.len(), 1);
    }

    #[test]
    fn set_pivot_keeps_geometry_in_place() {
        let mut o = Object::new("car").unwrap();
        let door = o.add_node("door", o.root()).unwrap();
        o.node_mut(door).translation = Vec3::new(1.0, 0.0, 0.0);
        let handle = o.add_node("handle", door).unwrap();
        o.node_mut(handle).translation = Vec3::new(0.2, 0.5, 0.1);
        {
            let m = o.mesh_mut(door);
            fm_core::primitives::create_box(m, Mat4::IDENTITY, [0.1, 1.0, 1.0], [1, 1, 1]).unwrap();
        }
        let world_pts = |o: &Object| -> Vec<Vec3> {
            let w = o.world_matrix(door);
            o.node_mesh(door)
                .unwrap()
                .vertices()
                .map(|(_, p)| w.transform_point3(p))
                .collect()
        };
        let before = world_pts(&o);
        let handle_before = o.world_matrix(handle).transform_point3(Vec3::ZERO);
        let hinge = Vec3::new(1.0, 0.0, -0.5);
        let rot = Quat::from_rotation_x(0.3);
        o.set_pivot(door, hinge, Some(rot)).unwrap();
        let after = world_pts(&o);
        for (a, b) in before.iter().zip(&after) {
            assert!((*a - *b).length() < 1e-5, "{a} vs {b}");
        }
        assert!((o.world_matrix(door).transform_point3(Vec3::ZERO) - hinge).length() < 1e-5);
        let handle_after = o.world_matrix(handle).transform_point3(Vec3::ZERO);
        assert!((handle_after - handle_before).length() < 1e-5);
    }

    #[test]
    fn restore_keeps_ids_monotonic() {
        let mut o = Object::new("x").unwrap();
        let before = o.state.clone();
        let r = o.root();
        let v = o.mesh_mut(r).add_vertex(Vec3::ZERO);
        o.update_watermarks();
        o.restore(before);
        let v2 = o.mesh_mut(r).add_vertex(Vec3::ONE);
        assert!(v2 > v);
    }

    #[test]
    fn equal_images_are_stored_once() {
        let mut o = Object::new("x").unwrap();
        let a = o.add_image(b"one".to_vec());
        let b = o.add_image(b"two".to_vec());
        assert_ne!(a, b);
        assert_eq!(o.add_image(b"one".to_vec()), a);
        assert_eq!(o.images.len(), 2);

        // Another image already has the key: the next free one is taken, and found again.
        let taken = Arc::new(DecalImage::new(b"other".to_vec()));
        o.images.insert(a, taken.clone());
        let c = o.add_image(b"one".to_vec());
        assert_ne!(c, a);
        assert_eq!(o.add_image(b"one".to_vec()), c);
        assert_eq!(o.images[&a], taken);
        assert_eq!(o.images[&c].png, b"one");
    }
}
