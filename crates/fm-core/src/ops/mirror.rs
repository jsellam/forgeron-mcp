//! Mirror (§14.4).

use crate::error::{ToolError, ToolResult};
use crate::mesh::{FaceId, Mesh, VertId};
use crate::selector::Axis;
use glam::Vec3;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MirrorResult {
    pub faces_created: Vec<FaceId>,
    /// The original of each created face.
    pub originals: Vec<FaceId>,
    /// Original faces lying on the mirror plane (internal after mirroring), deleted.
    pub faces_deleted: Vec<FaceId>,
    /// Vertices on the mirror plane, shared by both halves.
    pub welded_vertices: Vec<VertId>,
}

/// Mirror the whole mesh across the local plane `axis = 0`, welding vertices
/// within `threshold` of the plane.
pub fn mirror(mesh: &mut Mesh, axis: Axis, threshold: f32) -> ToolResult<MirrorResult> {
    mirror_plane(mesh, Vec3::ZERO, axis.unit(), threshold)
}

/// Mirror the whole mesh across the plane through `origin` with `normal`
/// (local space), welding vertices within `threshold` of the plane.
pub fn mirror_plane(
    mesh: &mut Mesh,
    origin: Vec3,
    normal: Vec3,
    threshold: f32,
) -> ToolResult<MirrorResult> {
    let normal = normal.normalize_or_zero();
    if normal == Vec3::ZERO {
        return Err(ToolError::invalid("mirror plane normal must be non-zero"));
    }
    if !(threshold.is_finite() && threshold >= 0.0) {
        return Err(ToolError::invalid(
            "merge_threshold must be a non-negative number",
        ));
    }
    if mesh.face_count() == 0 {
        return Err(ToolError::invalid("the mesh has no faces to mirror"));
    }
    let verts: Vec<(VertId, Vec3)> = mesh.vertices().collect();
    let mut map: BTreeMap<VertId, VertId> = BTreeMap::new();
    let mut welded = Vec::new();
    for (v, p) in verts {
        let d = (p - origin).dot(normal);
        if d.abs() <= threshold {
            mesh.set_pos(v, p - normal * d);
            map.insert(v, v);
            welded.push(v);
        } else {
            map.insert(v, mesh.add_vertex(p - normal * (2.0 * d)));
        }
    }
    let faces: Vec<FaceId> = mesh.face_ids();
    let existing: BTreeSet<Vec<VertId>> = mesh
        .faces()
        .map(|(_, f)| {
            let mut s = f.verts.clone();
            s.sort_unstable();
            s
        })
        .collect();
    let mut res = MirrorResult {
        welded_vertices: welded,
        ..Default::default()
    };
    let mut on_plane = Vec::new();
    for f in faces {
        let face = mesh.face(f).unwrap().clone();
        if face.verts.iter().all(|v| map[v] == *v) {
            on_plane.push(f);
            continue;
        }
        let mut nv: Vec<VertId> = face.verts.iter().map(|v| map[v]).collect();
        nv.reverse();
        let mut key = nv.clone();
        key.sort_unstable();
        if existing.contains(&key) {
            continue;
        }
        let mut nf = face.derive(nv);
        nf.uvs = face.uvs.as_ref().map(|u| u.iter().rev().copied().collect());
        res.faces_created.push(mesh.add_face_like(f, nf)?);
        res.originals.push(f);
    }
    for f in on_plane {
        mesh.remove_face(f);
        res.faces_deleted.push(f);
    }
    // Mirror edge flags.
    let flags: Vec<([VertId; 2], bool, bool)> =
        mesh.edges().map(|(_, e)| (e.v, e.seam, e.sharp)).collect();
    for (v, seam, sharp) in flags {
        if !(seam || sharp) {
            continue;
        }
        let (a, b) = (map.get(&v[0]).copied(), map.get(&v[1]).copied());
        if let (Some(a), Some(b)) = (a, b)
            && let Some(id) = mesh.edge_id(a, b)
        {
            let e = mesh.edge_mut(id).unwrap();
            e.seam |= seam;
            e.sharp |= sharp;
        }
    }
    mesh.sync_edges();
    mesh.remove_unused_vertices();
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::create_box;
    use crate::topology::Topology;
    use glam::Mat4;

    #[test]
    fn mirror_half_box() {
        let mut m = Mesh::new();
        let r = create_box(
            &mut m,
            Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)),
            [1.0; 3],
            [1, 1, 1],
        )
        .unwrap();
        // remove the face on the mirror plane first (as a modeler would)
        crate::ops::edit::delete_faces(&mut m, &BTreeSet::from([r["left"][0]])).unwrap();
        let res = mirror(&mut m, Axis::X, 1e-4).unwrap();
        m.check_invariants().unwrap();
        assert_eq!(res.faces_created.len(), 5);
        assert_eq!(res.welded_vertices.len(), 4);
        assert!(Topology::new(&m).edge_use.values().all(|&c| c == 2));
        assert_eq!(m.vertex_count(), 12);
    }

    #[test]
    fn mirror_drops_plane_faces() {
        let mut m = Mesh::new();
        create_box(
            &mut m,
            Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)),
            [1.0; 3],
            [1, 1, 1],
        )
        .unwrap();
        let res = mirror(&mut m, Axis::X, 1e-4).unwrap();
        assert_eq!(res.faces_deleted.len(), 1);
        m.check_invariants().unwrap();
        assert!(Topology::new(&m).edge_use.values().all(|&c| c == 2));
    }
}
