//! Mesh validation report (§14.4 validate_mesh).

use crate::mesh::{FaceId, Mesh, VertId};
use crate::topology::Topology;
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ValidationReport {
    pub valid: bool,
    pub closed: bool,
    /// Edges used by more than two faces.
    pub non_manifold_edges: Vec<[VertId; 2]>,
    /// Edges used by one face only (holes / open borders).
    pub boundary_edges: Vec<[VertId; 2]>,
    /// Edges whose two faces disagree on orientation (flipped neighbours).
    pub flipped_edges: Vec<[VertId; 2]>,
    /// Faces with (near) zero area.
    pub degenerate_faces: Vec<FaceId>,
    /// N-gons whose corners deviate from their plane by more than 1% of their size.
    pub non_planar_faces: Vec<FaceId>,
    /// Vertices no face uses.
    pub isolated_vertices: Vec<VertId>,
    /// For closed meshes: true if normals point inward overall (negative volume).
    pub inside_out: bool,
    pub issues: Vec<String>,
}

const LIST_CAP: usize = 64;

pub fn validate(mesh: &Mesh) -> ValidationReport {
    let topo = Topology::new(mesh);
    let mut r = ValidationReport::default();
    let mut keys: Vec<_> = topo.edge_use.iter().collect();
    keys.sort();
    for (&(a, b), &n) in keys {
        if n > 2 {
            r.non_manifold_edges.push([a, b]);
        } else if n == 1 {
            r.boundary_edges.push([a, b]);
        } else if topo.half_faces(a, b).len() == 2 || topo.half_faces(b, a).len() == 2 {
            r.flipped_edges.push([a, b]);
        }
    }
    let used: BTreeSet<VertId> = mesh.faces().flat_map(|(_, f)| f.verts.clone()).collect();
    r.isolated_vertices = mesh
        .vertices()
        .map(|(v, _)| v)
        .filter(|v| !used.contains(v))
        .collect();
    let mut volume = 0.0f32;
    for (fid, f) in mesh.faces() {
        let pts = mesh.face_points(f);
        let (lo, hi) = pts
            .iter()
            .fold((pts[0], pts[0]), |(l, h), p| (l.min(*p), h.max(*p)));
        let size = (hi - lo).length().max(1e-9);
        let area = mesh.face_area(f);
        if area < size * size * 1e-6 {
            r.degenerate_faces.push(fid);
            continue;
        }
        if f.len() > 3 {
            let n = mesh.face_normal(f);
            let c = mesh.face_centroid(f);
            let dev = pts
                .iter()
                .map(|p| (*p - c).dot(n).abs())
                .fold(0.0, f32::max);
            if dev > size * 0.01 {
                r.non_planar_faces.push(fid);
            }
        }
        for t in crate::triangulate::triangulate(&pts) {
            volume += pts[t[0]].dot(pts[t[1]].cross(pts[t[2]])) / 6.0;
        }
    }
    r.closed =
        r.boundary_edges.is_empty() && r.non_manifold_edges.is_empty() && mesh.face_count() > 0;
    r.inside_out = r.closed && r.flipped_edges.is_empty() && volume < 0.0;
    let mut issues = Vec::new();
    let mut note = |n: usize, what: &str| {
        if n > 0 {
            issues.push(format!("{n} {what}"));
        }
    };
    note(r.non_manifold_edges.len(), "non-manifold edge(s)");
    note(
        r.flipped_edges.len(),
        "edge(s) between faces with inconsistent winding (use flip_normals)",
    );
    note(r.degenerate_faces.len(), "degenerate face(s)");
    note(r.non_planar_faces.len(), "non-planar n-gon(s)");
    note(r.isolated_vertices.len(), "isolated vertex/vertices");
    if r.inside_out {
        issues.push("normals point inward (use flip_normals with {\"all\":true})".into());
    }
    if !r.boundary_edges.is_empty() {
        issues.push(format!(
            "{} boundary edge(s): the mesh is open (fine for planes and cut-outs)",
            r.boundary_edges.len()
        ));
    }
    r.issues = issues;
    r.valid = r.non_manifold_edges.is_empty()
        && r.flipped_edges.is_empty()
        && r.degenerate_faces.is_empty()
        && r.isolated_vertices.is_empty()
        && !r.inside_out;
    for l in [
        &mut r.non_manifold_edges,
        &mut r.boundary_edges,
        &mut r.flipped_edges,
    ] {
        l.truncate(LIST_CAP);
    }
    r.degenerate_faces.truncate(LIST_CAP);
    r.non_planar_faces.truncate(LIST_CAP);
    r.isolated_vertices.truncate(LIST_CAP);
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::create_box;
    use glam::Mat4;

    #[test]
    fn box_is_valid_and_flipped_is_not() {
        let mut m = Mesh::new();
        let r = create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        let rep = validate(&m);
        assert!(rep.valid && rep.closed && !rep.inside_out, "{rep:?}");
        crate::ops::edit::flip_normals(&mut m, &BTreeSet::from([r["top"][0]])).unwrap();
        let rep = validate(&m);
        assert!(!rep.valid);
        assert_eq!(rep.flipped_edges.len(), 4);
        let all: BTreeSet<_> = m.face_ids().into_iter().collect();
        crate::ops::edit::flip_normals(&mut m, &all).unwrap();
        crate::ops::edit::flip_normals(&mut m, &BTreeSet::from([r["top"][0]])).unwrap();
        assert!(validate(&m).inside_out);
    }
}
