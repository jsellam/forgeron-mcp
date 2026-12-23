//! Polygon mesh with stable, never-reused IDs (§4.2, §4.3).
//!
//! Storage: vertices, faces and edges live in `Vec<Option<_>>` tables indexed by
//! their ID. A table's length is its ID counter: IDs are allocated by pushing and
//! are never reused. Faces are ordered vertex-ID lists (counter-clockwise seen from
//! the front side). Edges are kept in sync with face boundaries and carry the
//! `seam` / `sharp` flags. Half-edge connectivity (next / prev / twin) is derived
//! on demand by [`crate::topology::Topology`].

use crate::error::{ToolError, ToolResult};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub type VertId = u32;
pub type FaceId = u32;
pub type EdgeId = u32;

/// A polygon face.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Face {
    /// Corner vertices, counter-clockwise seen from the front side.
    pub verts: Vec<VertId>,
    /// Per-corner UVs (same length as `verts`), if the face is unwrapped.
    pub uvs: Option<Vec<Vec2>>,
    /// Smooth (true) or flat (false) shading.
    pub smooth: bool,
    /// Palette index in palette paint mode.
    pub paint: Option<u16>,
}

impl Face {
    pub fn new(verts: Vec<VertId>) -> Self {
        Face {
            verts,
            uvs: None,
            smooth: false,
            paint: None,
        }
    }

    /// A copy of this face's attributes (not geometry, not UVs) for `verts`.
    pub fn derive(&self, verts: Vec<VertId>) -> Face {
        Face {
            verts,
            uvs: None,
            smooth: self.smooth,
            paint: self.paint,
        }
    }

    pub fn len(&self) -> usize {
        self.verts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.verts.is_empty()
    }

    /// Index of a vertex among the corners.
    pub fn corner_of(&self, v: VertId) -> Option<usize> {
        self.verts.iter().position(|&x| x == v)
    }

    /// Directed boundary edges `(v[i], v[i+1])`.
    pub fn half_edges(&self) -> impl Iterator<Item = (VertId, VertId)> + '_ {
        let n = self.verts.len();
        (0..n).map(move |i| (self.verts[i], self.verts[(i + 1) % n]))
    }
}

/// An edge between two vertices (`v[0] < v[1]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
    pub v: [VertId; 2],
    pub seam: bool,
    pub sharp: bool,
}

/// Canonical (sorted) key of an undirected edge.
#[inline]
pub fn edge_key(a: VertId, b: VertId) -> (VertId, VertId) {
    if a < b { (a, b) } else { (b, a) }
}

/// ID counters of a mesh (one past the highest ID ever allocated).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IdCounters {
    pub vertices: u32,
    pub edges: u32,
    pub faces: u32,
}

impl IdCounters {
    pub fn max(self, o: IdCounters) -> IdCounters {
        IdCounters {
            vertices: self.vertices.max(o.vertices),
            edges: self.edges.max(o.edges),
            faces: self.faces.max(o.faces),
        }
    }
}

/// What an operation changed, gathered between [`Mesh::begin_op`] and [`Mesh::end_op`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpReport {
    pub vertices_created: Vec<VertId>,
    pub faces_created: Vec<FaceId>,
    pub edges_created: Vec<EdgeId>,
    pub vertices_deleted: Vec<VertId>,
    pub faces_deleted: Vec<FaceId>,
    pub edges_deleted: Vec<EdgeId>,
    /// Original face → all faces it became (itself first if it kept its ID).
    pub replaced: BTreeMap<FaceId, Vec<FaceId>>,
}

#[derive(Debug, Clone, Default)]
struct OpLog {
    start: IdCounters,
    deleted_v: Vec<VertId>,
    deleted_f: Vec<FaceId>,
    deleted_e: Vec<EdgeId>,
    /// derived face → its root original face
    root: HashMap<FaceId, FaceId>,
    replaced: BTreeMap<FaceId, Vec<FaceId>>,
}

/// A polygon mesh.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Mesh {
    pub(crate) verts: Vec<Option<Vec3>>,
    pub(crate) faces: Vec<Option<Face>>,
    pub(crate) edges: Vec<Option<Edge>>,
    /// Named face sets.
    pub groups: BTreeMap<String, BTreeSet<FaceId>>,
    #[serde(skip)]
    edge_map: HashMap<(VertId, VertId), EdgeId>,
    #[serde(skip)]
    log: OpLog,
}

impl PartialEq for Mesh {
    fn eq(&self, o: &Self) -> bool {
        self.verts == o.verts
            && self.faces == o.faces
            && self.edges == o.edges
            && self.groups == o.groups
    }
}

impl Mesh {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild derived lookup tables (call after deserialization).
    pub fn rebuild_index(&mut self) {
        self.edge_map.clear();
        for (i, e) in self.edges.iter().enumerate() {
            if let Some(e) = e {
                self.edge_map.insert((e.v[0], e.v[1]), i as EdgeId);
            }
        }
    }

    // ---------------------------------------------------------------- counters

    pub fn counters(&self) -> IdCounters {
        IdCounters {
            vertices: self.verts.len() as u32,
            edges: self.edges.len() as u32,
            faces: self.faces.len() as u32,
        }
    }

    /// Make sure future IDs start at or above `c` (used after rollback so IDs are never reused).
    pub fn reserve_ids(&mut self, c: IdCounters) {
        if self.verts.len() < c.vertices as usize {
            self.verts.resize(c.vertices as usize, None);
        }
        if self.edges.len() < c.edges as usize {
            self.edges.resize(c.edges as usize, None);
        }
        if self.faces.len() < c.faces as usize {
            self.faces.resize(c.faces as usize, None);
        }
    }

    // ---------------------------------------------------------------- op log

    /// Start recording an operation's changes.
    pub fn begin_op(&mut self) {
        self.log = OpLog {
            start: self.counters(),
            ..Default::default()
        };
    }

    /// Finish recording and return what changed since [`Mesh::begin_op`].
    pub fn end_op(&mut self) -> OpReport {
        let log = std::mem::take(&mut self.log);
        let s = log.start;
        let alive_v = |m: &Mesh, i: u32| m.verts.get(i as usize).is_some_and(|x| x.is_some());
        let alive_f = |m: &Mesh, i: u32| m.faces.get(i as usize).is_some_and(|x| x.is_some());
        let alive_e = |m: &Mesh, i: u32| m.edges.get(i as usize).is_some_and(|x| x.is_some());
        let c = self.counters();
        let mut replaced = log.replaced;
        // Drop deleted faces from lineage lists; drop entries that became trivial.
        for list in replaced.values_mut() {
            list.retain(|&f| alive_f(self, f));
        }
        replaced.retain(|k, v| !(v.len() == 1 && v[0] == *k));
        let mut deleted_f: Vec<_> = log
            .deleted_f
            .into_iter()
            .filter(|&f| f < s.faces && !alive_f(self, f))
            .collect();
        deleted_f.sort_unstable();
        deleted_f.dedup();
        // A replaced face that kept no live piece counts as deleted (already handled);
        // a replaced face whose ID is reused by a piece is not deleted.
        let mut deleted_v: Vec<_> = log
            .deleted_v
            .into_iter()
            .filter(|&v| v < s.vertices && !alive_v(self, v))
            .collect();
        deleted_v.sort_unstable();
        deleted_v.dedup();
        let mut deleted_e: Vec<_> = log
            .deleted_e
            .into_iter()
            .filter(|&e| e < s.edges && !alive_e(self, e))
            .collect();
        deleted_e.sort_unstable();
        deleted_e.dedup();
        OpReport {
            vertices_created: (s.vertices..c.vertices)
                .filter(|&i| alive_v(self, i))
                .collect(),
            faces_created: (s.faces..c.faces).filter(|&i| alive_f(self, i)).collect(),
            edges_created: (s.edges..c.edges).filter(|&i| alive_e(self, i)).collect(),
            vertices_deleted: deleted_v,
            faces_deleted: deleted_f,
            edges_deleted: deleted_e,
            replaced,
        }
    }

    /// Record that `child` was split off `parent` (lineage, §4.3).
    fn record_split(&mut self, parent: FaceId, child: FaceId) {
        let root = *self.log.root.get(&parent).unwrap_or(&parent);
        self.log.root.insert(child, root);
        let list = self.log.replaced.entry(root).or_insert_with(|| vec![root]);
        list.push(child);
    }

    // ---------------------------------------------------------------- vertices

    pub fn vertex(&self, v: VertId) -> Option<Vec3> {
        self.verts.get(v as usize).copied().flatten()
    }

    pub fn has_vertex(&self, v: VertId) -> bool {
        self.vertex(v).is_some()
    }

    /// Position of a vertex, or NOT_FOUND.
    pub fn pos(&self, v: VertId) -> ToolResult<Vec3> {
        self.vertex(v).ok_or_else(|| {
            ToolError::not_found(format!("vertex {v} does not exist")).hint(
                "call describe, get_geometry or render with vertex_ids to get current vertex IDs",
            )
        })
    }

    pub fn set_pos(&mut self, v: VertId, p: Vec3) {
        if let Some(Some(x)) = self.verts.get_mut(v as usize) {
            *x = p;
        }
    }

    pub fn add_vertex(&mut self, p: Vec3) -> VertId {
        self.verts.push(Some(p));
        (self.verts.len() - 1) as VertId
    }

    /// Remove a vertex. The caller must make sure no face uses it.
    pub fn remove_vertex(&mut self, v: VertId) {
        if let Some(slot) = self.verts.get_mut(v as usize)
            && slot.take().is_some()
        {
            self.log.deleted_v.push(v);
        }
    }

    pub fn vertices(&self) -> impl Iterator<Item = (VertId, Vec3)> + '_ {
        self.verts
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.map(|p| (i as VertId, p)))
    }

    pub fn vertex_count(&self) -> usize {
        self.verts.iter().filter(|v| v.is_some()).count()
    }

    // ---------------------------------------------------------------- faces

    pub fn face(&self, f: FaceId) -> Option<&Face> {
        self.faces.get(f as usize).and_then(|x| x.as_ref())
    }

    pub fn face_mut(&mut self, f: FaceId) -> Option<&mut Face> {
        self.faces.get_mut(f as usize).and_then(|x| x.as_mut())
    }

    pub fn has_face(&self, f: FaceId) -> bool {
        self.face(f).is_some()
    }

    /// A face, or NOT_FOUND.
    pub fn get_face(&self, f: FaceId) -> ToolResult<&Face> {
        self.face(f).ok_or_else(|| {
            ToolError::not_found(format!("face {f} does not exist"))
                .hint("call describe or render_ids to get current face IDs")
        })
    }

    pub fn faces(&self) -> impl Iterator<Item = (FaceId, &Face)> + '_ {
        self.faces
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.as_ref().map(|f| (i as FaceId, f)))
    }

    pub fn face_ids(&self) -> Vec<FaceId> {
        self.faces().map(|(i, _)| i).collect()
    }

    pub fn face_count(&self) -> usize {
        self.faces.iter().filter(|f| f.is_some()).count()
    }

    fn check_face_verts(&self, verts: &[VertId]) -> ToolResult<()> {
        if verts.len() < 3 {
            return Err(ToolError::new(
                crate::ErrorCode::GeometryError,
                "a face needs at least 3 vertices",
            ));
        }
        for (i, &v) in verts.iter().enumerate() {
            self.pos(v)?;
            if verts[..i].contains(&v) {
                return Err(ToolError::new(
                    crate::ErrorCode::GeometryError,
                    format!("vertex {v} appears twice in the same face"),
                ));
            }
        }
        Ok(())
    }

    /// Add a face with fresh attributes. Edges are created as needed.
    pub fn add_face(&mut self, face: Face) -> ToolResult<FaceId> {
        self.check_face_verts(&face.verts)?;
        if let Some(uv) = &face.uvs {
            debug_assert_eq!(uv.len(), face.verts.len());
        }
        let id = self.faces.len() as FaceId;
        for (a, b) in face.half_edges() {
            self.ensure_edge(a, b);
        }
        self.faces.push(Some(face));
        Ok(id)
    }

    /// Add a face that inherits attributes and groups from `parent` and is
    /// recorded as a piece of it (lineage).
    pub fn add_derived_face(&mut self, parent: FaceId, face: Face) -> ToolResult<FaceId> {
        let id = self.add_face(face)?;
        self.copy_groups(parent, id);
        self.record_split(parent, id);
        Ok(id)
    }

    /// Add a face that inherits attributes and groups from `template` without lineage.
    pub fn add_face_like(&mut self, template: FaceId, face: Face) -> ToolResult<FaceId> {
        let id = self.add_face(face)?;
        self.copy_groups(template, id);
        Ok(id)
    }

    /// Replace a face's corners (and UVs) in place, keeping its ID and attributes.
    pub fn set_face_verts(
        &mut self,
        f: FaceId,
        verts: Vec<VertId>,
        uvs: Option<Vec<Vec2>>,
    ) -> ToolResult<()> {
        self.check_face_verts(&verts)?;
        for i in 0..verts.len() {
            self.ensure_edge(verts[i], verts[(i + 1) % verts.len()]);
        }
        let face = self
            .face_mut(f)
            .ok_or_else(|| ToolError::not_found(format!("face {f} does not exist")))?;
        face.verts = verts;
        face.uvs = uvs;
        Ok(())
    }

    /// Remove a face (and its group memberships). Edges/vertices are left for
    /// [`Mesh::sync_edges`] / [`Mesh::remove_unused_vertices`].
    pub fn remove_face(&mut self, f: FaceId) -> Option<Face> {
        let face = self.faces.get_mut(f as usize).and_then(|x| x.take())?;
        for g in self.groups.values_mut() {
            g.remove(&f);
        }
        self.log.deleted_f.push(f);
        Some(face)
    }

    pub fn copy_groups(&mut self, from: FaceId, to: FaceId) {
        for g in self.groups.values_mut() {
            if g.contains(&from) {
                g.insert(to);
            }
        }
    }

    pub fn add_to_group(&mut self, group: &str, faces: impl IntoIterator<Item = FaceId>) {
        let g = self.groups.entry(group.to_string()).or_default();
        g.extend(faces);
    }

    pub fn groups_of(&self, f: FaceId) -> Vec<&str> {
        self.groups
            .iter()
            .filter(|(_, s)| s.contains(&f))
            .map(|(n, _)| n.as_str())
            .collect()
    }

    // ---------------------------------------------------------------- edges

    pub fn edge(&self, e: EdgeId) -> Option<&Edge> {
        self.edges.get(e as usize).and_then(|x| x.as_ref())
    }

    pub fn edge_mut(&mut self, e: EdgeId) -> Option<&mut Edge> {
        self.edges.get_mut(e as usize).and_then(|x| x.as_mut())
    }

    pub fn edges(&self) -> impl Iterator<Item = (EdgeId, &Edge)> + '_ {
        self.edges
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.as_ref().map(|e| (i as EdgeId, e)))
    }

    pub fn edge_count(&self) -> usize {
        self.edges.iter().filter(|e| e.is_some()).count()
    }

    pub fn edge_id(&self, a: VertId, b: VertId) -> Option<EdgeId> {
        self.edge_map.get(&edge_key(a, b)).copied()
    }

    pub fn edge_between(&self, a: VertId, b: VertId) -> Option<&Edge> {
        self.edge_id(a, b).and_then(|e| self.edge(e))
    }

    /// Return the edge between `a` and `b`, creating it if needed.
    pub fn ensure_edge(&mut self, a: VertId, b: VertId) -> EdgeId {
        let k = edge_key(a, b);
        if let Some(&e) = self.edge_map.get(&k) {
            return e;
        }
        let id = self.edges.len() as EdgeId;
        self.edges.push(Some(Edge {
            v: [k.0, k.1],
            seam: false,
            sharp: false,
        }));
        self.edge_map.insert(k, id);
        id
    }

    /// Move an existing edge record to a new vertex pair, keeping its ID and flags.
    pub fn rekey_edge(&mut self, old: (VertId, VertId), new: (VertId, VertId)) {
        let ok = edge_key(old.0, old.1);
        let nk = edge_key(new.0, new.1);
        if let Some(id) = self.edge_map.remove(&ok) {
            if self.edge_map.contains_key(&nk) {
                // The target already exists: the old record is dropped.
                self.edges[id as usize] = None;
                self.log.deleted_e.push(id);
                return;
            }
            if let Some(e) = self.edges[id as usize].as_mut() {
                e.v = [nk.0, nk.1];
            }
            self.edge_map.insert(nk, id);
        }
    }

    /// Resolve an edge reference to `(edge id, [a, b])`.
    pub fn resolve_edge(&self, r: crate::idlist::EdgeRef) -> ToolResult<(EdgeId, [VertId; 2])> {
        match r {
            crate::idlist::EdgeRef::Id(id) => self.edge(id).map(|e| (id, e.v)).ok_or_else(|| {
                ToolError::not_found(format!("edge {id} does not exist")).hint(EDGE_HINT)
            }),
            crate::idlist::EdgeRef::Pair([a, b]) => {
                self.edge_id(a, b).map(|id| (id, [a, b])).ok_or_else(|| {
                    ToolError::not_found(format!("there is no edge between vertices {a} and {b}"))
                        .hint(EDGE_HINT)
                })
            }
        }
    }

    /// Delete edges no face uses and create edges for face sides that lack one
    /// (in face-ID order, so the result is deterministic).
    pub fn sync_edges(&mut self) {
        let mut used: std::collections::HashSet<(VertId, VertId)> =
            std::collections::HashSet::new();
        let mut missing = Vec::new();
        for f in self.faces.iter().flatten() {
            for (a, b) in f.half_edges() {
                let k = edge_key(a, b);
                if used.insert(k) && !self.edge_map.contains_key(&k) {
                    missing.push(k);
                }
            }
        }
        for i in 0..self.edges.len() {
            if let Some(e) = self.edges[i]
                && !used.contains(&(e.v[0], e.v[1]))
            {
                self.edges[i] = None;
                self.edge_map.remove(&(e.v[0], e.v[1]));
                self.log.deleted_e.push(i as EdgeId);
            }
        }
        for (a, b) in missing {
            self.ensure_edge(a, b);
        }
    }

    /// Remove vertices that no face uses. Returns them.
    pub fn remove_unused_vertices(&mut self) -> Vec<VertId> {
        let mut used = vec![false; self.verts.len()];
        for f in self.faces.iter().flatten() {
            for &v in &f.verts {
                used[v as usize] = true;
            }
        }
        let mut out = Vec::new();
        for (i, u) in used.into_iter().enumerate() {
            if !u && self.verts[i].is_some() {
                self.remove_vertex(i as VertId);
                out.push(i as VertId);
            }
        }
        out
    }

    // ---------------------------------------------------------------- geometry

    /// Corner positions of a face.
    pub fn face_points(&self, f: &Face) -> Vec<Vec3> {
        f.verts
            .iter()
            .map(|&v| self.vertex(v).unwrap_or(Vec3::ZERO))
            .collect()
    }

    /// Newell normal (unnormalized length = 2 × area).
    pub fn face_normal_raw(&self, f: &Face) -> Vec3 {
        newell(&self.face_points(f))
    }

    /// Unit normal (zero for degenerate faces).
    pub fn face_normal(&self, f: &Face) -> Vec3 {
        self.face_normal_raw(f).normalize_or_zero()
    }

    pub fn face_area(&self, f: &Face) -> f32 {
        self.face_normal_raw(f).length() * 0.5
    }

    pub fn face_centroid(&self, f: &Face) -> Vec3 {
        let pts = self.face_points(f);
        pts.iter().copied().sum::<Vec3>() / pts.len().max(1) as f32
    }

    /// Axis-aligned bounds of all vertices used by faces (or all vertices if no faces).
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut it = self.vertices().map(|(_, p)| p);
        let first = it.next()?;
        Some(it.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p))))
    }

    /// Whether every face has UVs.
    pub fn uv_status(&self) -> UvStatus {
        let total = self.face_count();
        let with = self.faces().filter(|(_, f)| f.uvs.is_some()).count();
        match (with, total) {
            (_, 0) => UvStatus::None,
            (0, _) => UvStatus::None,
            (w, t) if w == t => UvStatus::Complete,
            _ => UvStatus::Partial,
        }
    }

    /// Insert vertices into every face that uses edge `a–b`, between `a` and `b`
    /// (`mids` ordered from `a` to `b`, with parameters `ts` along the edge for UV
    /// interpolation). The edge record keeps its ID for the `a–mids[0]` piece; new
    /// pieces inherit its flags.
    pub fn split_edge(&mut self, a: VertId, b: VertId, mids: &[VertId], ts: &[f32]) {
        debug_assert_eq!(mids.len(), ts.len());
        if mids.is_empty() {
            return;
        }
        let flags = self.edge_between(a, b).map(|e| (e.seam, e.sharp));
        for fi in 0..self.faces.len() {
            let Some(face) = self.faces[fi].as_mut() else {
                continue;
            };
            let n = face.verts.len();
            for i in 0..n {
                let j = (i + 1) % n;
                let (p, q) = (face.verts[i], face.verts[j]);
                let forward = p == a && q == b;
                let backward = p == b && q == a;
                if !forward && !backward {
                    continue;
                }
                let mut ins: Vec<VertId> = mids.to_vec();
                let mut tt: Vec<f32> = ts.to_vec();
                if backward {
                    ins.reverse();
                    tt.reverse();
                    tt.iter_mut().for_each(|t| *t = 1.0 - *t);
                }
                if let Some(uvs) = face.uvs.as_mut() {
                    let (ua, ub) = (uvs[i], uvs[j]);
                    let new: Vec<Vec2> = tt.iter().map(|&t| ua.lerp(ub, t)).collect();
                    for (k, uv) in new.into_iter().enumerate() {
                        uvs.insert(i + 1 + k, uv);
                    }
                }
                for (k, &m) in ins.iter().enumerate() {
                    face.verts.insert(i + 1 + k, m);
                }
                break;
            }
        }
        // Edge records: a–m0 keeps the ID, the rest are new with the same flags.
        let mut chain = vec![a];
        chain.extend_from_slice(mids);
        chain.push(b);
        self.rekey_edge((a, b), (a, mids[0]));
        for w in chain.windows(2).skip(1) {
            let e = self.ensure_edge(w[0], w[1]);
            if let Some((seam, sharp)) = flags
                && let Some(edge) = self.edge_mut(e)
            {
                edge.seam = seam;
                edge.sharp = sharp;
            }
        }
        if self.edge_id(a, mids[0]).is_none() {
            self.ensure_edge(a, mids[0]);
        }
    }

    /// Split face `f` along the chord between corners `i` and `j`. The face keeps
    /// the part `i..=j` (going forward) and its ID; the other part gets a new ID.
    pub fn split_face(&mut self, f: FaceId, i: usize, j: usize) -> ToolResult<FaceId> {
        let face = self.get_face(f)?.clone();
        let n = face.len();
        if i == j || (i + 1) % n == j || (j + 1) % n == i {
            return Err(ToolError::new(
                crate::ErrorCode::GeometryError,
                "cannot split a face between adjacent corners",
            ));
        }
        let walk = |from: usize, to: usize| -> Vec<usize> {
            let mut v = vec![from];
            let mut k = from;
            while k != to {
                k = (k + 1) % n;
                v.push(k);
            }
            v
        };
        let a = walk(i, j);
        let b = walk(j, i);
        let pick = |idx: &[usize]| -> (Vec<VertId>, Option<Vec<Vec2>>) {
            (
                idx.iter().map(|&k| face.verts[k]).collect(),
                face.uvs
                    .as_ref()
                    .map(|uv| idx.iter().map(|&k| uv[k]).collect()),
            )
        };
        let (va, ua) = pick(&a);
        let (vb, ub) = pick(&b);
        self.set_face_verts(f, va, ua)?;
        let mut nf = face.derive(vb);
        nf.uvs = ub;
        self.add_derived_face(f, nf)
    }

    /// UV at a point inside face `f` (barycentric on its triangulation), if the face has UVs.
    pub fn uv_at(&self, f: &Face, p: Vec3) -> Option<Vec2> {
        let uvs = f.uvs.as_ref()?;
        let pts = self.face_points(f);
        let tris = crate::triangulate::triangulate(&pts);
        let mut best: Option<(f32, Vec2)> = None;
        for t in tris {
            let (a, b, c) = (pts[t[0]], pts[t[1]], pts[t[2]]);
            let w = barycentric(p, a, b, c);
            // distance outside the triangle (0 when inside)
            let out = (-w.x).max(0.0) + (-w.y).max(0.0) + (-w.z).max(0.0);
            let uv = uvs[t[0]] * w.x + uvs[t[1]] * w.y + uvs[t[2]] * w.z;
            if best.is_none_or(|(d, _)| out < d) {
                best = Some((out, uv));
            }
        }
        best.map(|(_, uv)| uv)
    }

    /// Check the internal invariants. Used by tests and debug builds.
    pub fn check_invariants(&self) -> Result<(), String> {
        for (fid, f) in self.faces() {
            if f.verts.len() < 3 {
                return Err(format!("face {fid} has fewer than 3 vertices"));
            }
            if let Some(uv) = &f.uvs
                && uv.len() != f.verts.len()
            {
                return Err(format!(
                    "face {fid} has {} UVs for {} corners",
                    uv.len(),
                    f.verts.len()
                ));
            }
            let mut seen = BTreeSet::new();
            for &v in &f.verts {
                if !self.has_vertex(v) {
                    return Err(format!("face {fid} references missing vertex {v}"));
                }
                if !seen.insert(v) {
                    return Err(format!("face {fid} repeats vertex {v}"));
                }
            }
            for (a, b) in f.half_edges() {
                if self.edge_id(a, b).is_none() {
                    return Err(format!("face {fid} side {a}-{b} has no edge record"));
                }
            }
        }
        let mut used = std::collections::HashSet::new();
        for f in self.faces.iter().flatten() {
            for (a, b) in f.half_edges() {
                used.insert(edge_key(a, b));
            }
        }
        for (eid, e) in self.edges() {
            if e.v[0] >= e.v[1] {
                return Err(format!("edge {eid} is not canonical"));
            }
            if self.edge_map.get(&(e.v[0], e.v[1])) != Some(&eid) {
                return Err(format!("edge {eid} missing from index"));
            }
            if !used.contains(&(e.v[0], e.v[1])) {
                return Err(format!(
                    "edge {eid} ({}-{}) is not used by any face",
                    e.v[0], e.v[1]
                ));
            }
        }
        if self.edge_map.len() != self.edge_count() {
            return Err("edge index size mismatch".into());
        }
        for (g, set) in &self.groups {
            for &f in set {
                if !self.has_face(f) {
                    return Err(format!("group {g} references missing face {f}"));
                }
            }
        }
        crate::topology::Topology::new(self).check_links()
    }
}

const EDGE_HINT: &str =
    "call get_geometry or render with vertex_ids to get current edges as vertex pairs";

/// UV coverage of a mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UvStatus {
    None,
    Partial,
    Complete,
}

/// Newell's method: robust polygon normal, length = 2 × area.
pub fn newell(pts: &[Vec3]) -> Vec3 {
    let n = pts.len();
    let mut acc = Vec3::ZERO;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        acc.x += (a.y - b.y) * (a.z + b.z);
        acc.y += (a.z - b.z) * (a.x + b.x);
        acc.z += (a.x - b.x) * (a.y + b.y);
    }
    acc
}

/// Barycentric coordinates of `p` projected onto triangle `abc`.
pub fn barycentric(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let v0 = b - a;
    let v1 = c - a;
    let v2 = p - a;
    let d00 = v0.dot(v0);
    let d01 = v0.dot(v1);
    let d11 = v1.dot(v1);
    let d20 = v2.dot(v0);
    let d21 = v2.dot(v1);
    let denom = d00 * d11 - d01 * d01;
    if denom.abs() < 1e-20 {
        return Vec3::new(1.0, 0.0, 0.0);
    }
    let v = (d11 * d20 - d01 * d21) / denom;
    let w = (d00 * d21 - d01 * d20) / denom;
    Vec3::new(1.0 - v - w, v, w)
}
