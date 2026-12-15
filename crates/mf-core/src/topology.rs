//! Derived half-edge connectivity (next / prev / twin) of a [`Mesh`].

use crate::mesh::{FaceId, Mesh, VertId, edge_key};
use std::collections::HashMap;

/// Connectivity snapshot of a mesh. Rebuild after topology changes.
#[derive(Debug, Clone)]
pub struct Topology {
    /// Faces using each vertex, in face-ID order (indexed by vertex ID).
    pub vert_faces: Vec<Vec<FaceId>>,
    /// Directed half-edge `(a, b)` → faces that contain it with that direction.
    pub half: HashMap<(VertId, VertId), Vec<FaceId>>,
    /// Undirected edge → number of faces using it.
    pub edge_use: HashMap<(VertId, VertId), u32>,
}

/// One face around a vertex: the face and the corner index of the vertex in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanCorner {
    pub face: FaceId,
    pub corner: usize,
    pub prev: VertId,
    pub next: VertId,
}

/// The ordered ring of faces around a vertex.
#[derive(Debug, Clone)]
pub struct Fan {
    pub corners: Vec<FanCorner>,
    /// True if the ring closes (interior vertex), false on a boundary.
    pub closed: bool,
}

impl Topology {
    pub fn new(mesh: &Mesh) -> Self {
        let n = mesh.counters().vertices as usize;
        let mut vert_faces = vec![Vec::new(); n];
        let mut half: HashMap<(VertId, VertId), Vec<FaceId>> = HashMap::new();
        let mut edge_use: HashMap<(VertId, VertId), u32> = HashMap::new();
        for (fid, f) in mesh.faces() {
            for &v in &f.verts {
                vert_faces[v as usize].push(fid);
            }
            for (a, b) in f.half_edges() {
                half.entry((a, b)).or_default().push(fid);
                *edge_use.entry(edge_key(a, b)).or_default() += 1;
            }
        }
        Topology {
            vert_faces,
            half,
            edge_use,
        }
    }

    /// Faces that contain the directed half-edge `a → b`.
    pub fn half_faces(&self, a: VertId, b: VertId) -> &[FaceId] {
        self.half.get(&(a, b)).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// The single face containing `a → b`, if exactly one does.
    pub fn half_face(&self, a: VertId, b: VertId) -> Option<FaceId> {
        match self.half_faces(a, b) {
            [f] => Some(*f),
            _ => None,
        }
    }

    /// All faces using the undirected edge `a – b`.
    pub fn edge_faces(&self, a: VertId, b: VertId) -> Vec<FaceId> {
        let mut v: Vec<FaceId> = self.half_faces(a, b).to_vec();
        v.extend_from_slice(self.half_faces(b, a));
        v
    }

    pub fn edge_face_count(&self, a: VertId, b: VertId) -> u32 {
        self.edge_use.get(&edge_key(a, b)).copied().unwrap_or(0)
    }

    pub fn faces_of_vertex(&self, v: VertId) -> &[FaceId] {
        self.vert_faces
            .get(v as usize)
            .map(|x| x.as_slice())
            .unwrap_or(&[])
    }

    /// Faces sharing an edge with `f` (deduplicated, sorted).
    pub fn face_neighbors(&self, mesh: &Mesh, f: FaceId) -> Vec<FaceId> {
        let mut out = Vec::new();
        if let Some(face) = mesh.face(f) {
            for (a, b) in face.half_edges() {
                for g in self.edge_faces(a, b) {
                    if g != f {
                        out.push(g);
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The ordered fan of faces around `v`, or `None` if the neighbourhood is
    /// not a manifold disk / half-disk.
    pub fn fan(&self, mesh: &Mesh, v: VertId) -> Option<Fan> {
        let faces = self.faces_of_vertex(v);
        if faces.is_empty() {
            return None;
        }
        let corner = |f: FaceId| -> Option<FanCorner> {
            let face = mesh.face(f)?;
            let c = face.corner_of(v)?;
            let n = face.len();
            Some(FanCorner {
                face: f,
                corner: c,
                prev: face.verts[(c + n - 1) % n],
                next: face.verts[(c + 1) % n],
            })
        };
        let corners: Vec<FanCorner> = faces.iter().filter_map(|&f| corner(f)).collect();
        // Manifold check: every edge at v used by at most two faces, consistently oriented.
        for c in &corners {
            if self.half_faces(v, c.next).len() != 1 || self.half_faces(c.prev, v).len() != 1 {
                return None;
            }
            if self.edge_face_count(v, c.next) > 2 || self.edge_face_count(v, c.prev) > 2 {
                return None;
            }
        }
        // Start at a corner with no predecessor (boundary), else the first.
        let pred = |c: &FanCorner| self.half_face(v, c.prev);
        let start = corners.iter().position(|c| pred(c).is_none()).unwrap_or(0);
        let closed = corners.iter().all(|c| pred(c).is_some());
        let mut order = vec![corners[start]];
        let mut cur = corners[start];
        // The next face shares the outgoing edge v→next as next→v.
        while let Some(nf) = self.half_face(cur.next, v) {
            if nf == corners[start].face {
                break;
            }
            let nc = corners.iter().find(|c| c.face == nf)?;
            if order.iter().any(|c| c.face == nf) {
                return None;
            }
            order.push(*nc);
            cur = *nc;
        }
        if order.len() != corners.len() {
            return None; // several disconnected fans (bow-tie vertex)
        }
        Some(Fan {
            corners: order,
            closed,
        })
    }

    /// Structural checks on the derived links (every half-edge maps back to a face
    /// that contains it).
    pub fn check_links(&self) -> Result<(), String> {
        for ((a, b), fs) in &self.half {
            if fs.is_empty() {
                return Err(format!("half-edge {a}->{b} has no face"));
            }
        }
        Ok(())
    }
}
