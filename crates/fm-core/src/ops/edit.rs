//! Vertex transforms, deletion, merging and attribute edits (§14.4).

use crate::error::{ErrorCode, ToolError, ToolResult};
use crate::idlist::EdgeRef;
use crate::mesh::{Face, FaceId, Mesh, VertId, edge_key};
use glam::{Mat4, Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet};

/// Vertices used by a set of faces.
pub fn verts_of_faces(mesh: &Mesh, faces: &BTreeSet<FaceId>) -> BTreeSet<VertId> {
    faces
        .iter()
        .filter_map(|&f| mesh.face(f))
        .flat_map(|f| f.verts.iter().copied())
        .collect()
}

pub fn check_verts(mesh: &Mesh, verts: &BTreeSet<VertId>) -> ToolResult<()> {
    if verts.is_empty() {
        return Err(ToolError::invalid("no vertices selected"));
    }
    for &v in verts {
        mesh.pos(v)?;
    }
    Ok(())
}

/// Center of the bounds of a vertex set.
pub fn bounds_center(mesh: &Mesh, verts: &BTreeSet<VertId>) -> Vec3 {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for &v in verts {
        if let Some(p) = mesh.vertex(v) {
            lo = lo.min(p);
            hi = hi.max(p);
        }
    }
    if lo.x.is_finite() {
        (lo + hi) * 0.5
    } else {
        Vec3::ZERO
    }
}

/// Apply an affine transform (local space) to vertices.
pub fn transform_verts(mesh: &mut Mesh, verts: &BTreeSet<VertId>, m: Mat4) -> ToolResult<usize> {
    check_verts(mesh, verts)?;
    for &v in verts {
        let p = mesh.pos(v)?;
        mesh.set_pos(v, m.transform_point3(p));
    }
    Ok(verts.len())
}

pub fn translate(mesh: &mut Mesh, verts: &BTreeSet<VertId>, offset: Vec3) -> ToolResult<usize> {
    transform_verts(mesh, verts, Mat4::from_translation(offset))
}

pub fn rotate(
    mesh: &mut Mesh,
    verts: &BTreeSet<VertId>,
    q: Quat,
    pivot: Vec3,
) -> ToolResult<usize> {
    let m = Mat4::from_translation(pivot) * Mat4::from_quat(q) * Mat4::from_translation(-pivot);
    transform_verts(mesh, verts, m)
}

pub fn scale(
    mesh: &mut Mesh,
    verts: &BTreeSet<VertId>,
    factor: Vec3,
    pivot: Vec3,
) -> ToolResult<usize> {
    if !factor.is_finite() {
        return Err(ToolError::invalid("scale factor must be finite"));
    }
    let m =
        Mat4::from_translation(pivot) * Mat4::from_scale(factor) * Mat4::from_translation(-pivot);
    let n = transform_verts(mesh, verts, m)?;
    // A negative scale on an odd number of axes mirrors: keep normals outward.
    if factor.x * factor.y * factor.z < 0.0 {
        let faces: Vec<FaceId> = mesh
            .faces()
            .filter(|(_, f)| f.verts.iter().all(|v| verts.contains(v)))
            .map(|(i, _)| i)
            .collect();
        for f in faces {
            flip_face(mesh, f);
        }
    }
    Ok(n)
}

fn flip_face(mesh: &mut Mesh, f: FaceId) {
    if let Some(face) = mesh.face_mut(f) {
        face.verts.reverse();
        if let Some(uv) = face.uvs.as_mut() {
            uv.reverse();
        }
    }
}

/// Reverse the winding of faces.
pub fn flip_normals(mesh: &mut Mesh, faces: &BTreeSet<FaceId>) -> ToolResult<usize> {
    for &f in faces {
        mesh.get_face(f)?;
    }
    for &f in faces {
        flip_face(mesh, f);
    }
    Ok(faces.len())
}

/// Delete faces; then edges and vertices left without faces (only those the
/// deleted faces used).
pub fn delete_faces(mesh: &mut Mesh, faces: &BTreeSet<FaceId>) -> ToolResult<()> {
    for &f in faces {
        mesh.get_face(f)?;
    }
    let touched = verts_of_faces(mesh, faces);
    for &f in faces {
        mesh.remove_face(f);
    }
    mesh.sync_edges();
    remove_orphans(mesh, &touched);
    Ok(())
}

fn remove_orphans(mesh: &mut Mesh, candidates: &BTreeSet<VertId>) {
    let used: BTreeSet<VertId> = mesh.faces().flat_map(|(_, f)| f.verts.clone()).collect();
    for &v in candidates {
        if !used.contains(&v) {
            mesh.remove_vertex(v);
        }
    }
}

/// Delete edges and the faces that use them.
pub fn delete_edges(mesh: &mut Mesh, edges: &[EdgeRef]) -> ToolResult<()> {
    let mut keys = BTreeSet::new();
    for &e in edges {
        let (_, [a, b]) = mesh.resolve_edge(e)?;
        keys.insert(edge_key(a, b));
    }
    let faces: BTreeSet<FaceId> = mesh
        .faces()
        .filter(|(_, f)| f.half_edges().any(|(a, b)| keys.contains(&edge_key(a, b))))
        .map(|(i, _)| i)
        .collect();
    delete_faces(mesh, &faces)
}

/// Delete vertices and every face that uses them.
pub fn delete_vertices(mesh: &mut Mesh, verts: &BTreeSet<VertId>) -> ToolResult<()> {
    check_verts(mesh, verts)?;
    let faces: BTreeSet<FaceId> = mesh
        .faces()
        .filter(|(_, f)| f.verts.iter().any(|v| verts.contains(v)))
        .map(|(i, _)| i)
        .collect();
    delete_faces(mesh, &faces)?;
    for &v in verts {
        mesh.remove_vertex(v);
    }
    Ok(())
}

/// Merge vertices closer than `distance` (among `verts`, or all vertices).
/// Each cluster keeps its smallest ID, moved to the cluster centroid. Returns
/// removed vertex → kept vertex.
pub fn merge_vertices(
    mesh: &mut Mesh,
    verts: Option<&BTreeSet<VertId>>,
    distance: f32,
    collapse_all: bool,
) -> ToolResult<BTreeMap<VertId, VertId>> {
    let cands: Vec<VertId> = match verts {
        Some(s) => {
            check_verts(mesh, s)?;
            s.iter().copied().collect()
        }
        None => mesh.vertices().map(|(v, _)| v).collect(),
    };
    if !(distance.is_finite() && distance >= 0.0) {
        return Err(ToolError::invalid("distance must be a non-negative number"));
    }
    // Union-find over candidate pairs (spatial hash for speed).
    let mut parent: BTreeMap<VertId, VertId> = cands.iter().map(|&v| (v, v)).collect();
    fn find(p: &mut BTreeMap<VertId, VertId>, v: VertId) -> VertId {
        let mut r = v;
        while p[&r] != r {
            r = p[&r];
        }
        let mut c = v;
        while p[&c] != r {
            let n = p[&c];
            p.insert(c, r);
            c = n;
        }
        r
    }
    if collapse_all {
        let root = cands[0];
        for &v in &cands {
            parent.insert(v, root);
        }
    } else {
        let cell = distance.max(1e-6);
        let mut grid: BTreeMap<[i64; 3], Vec<VertId>> = BTreeMap::new();
        let key = |p: Vec3| {
            [
                (p.x / cell).floor() as i64,
                (p.y / cell).floor() as i64,
                (p.z / cell).floor() as i64,
            ]
        };
        for &v in &cands {
            grid.entry(key(mesh.pos(v)?)).or_default().push(v);
        }
        for &v in &cands {
            let p = mesh.pos(v)?;
            let k = key(p);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(list) = grid.get(&[k[0] + dx, k[1] + dy, k[2] + dz]) {
                            for &w in list {
                                if w > v && mesh.pos(w)?.distance(p) <= distance {
                                    let (a, b) = (find(&mut parent, v), find(&mut parent, w));
                                    if a != b {
                                        let (lo, hi) = (a.min(b), a.max(b));
                                        parent.insert(hi, lo);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let mut clusters: BTreeMap<VertId, Vec<VertId>> = BTreeMap::new();
    for &v in &cands {
        let r = find(&mut parent, v);
        clusters.entry(r).or_default().push(v);
    }
    let mut remap: BTreeMap<VertId, VertId> = BTreeMap::new();
    for (_, members) in clusters.iter().filter(|(_, m)| m.len() > 1) {
        let keep = *members.iter().min().unwrap();
        let c = members.iter().map(|&v| mesh.pos(v).unwrap()).sum::<Vec3>() / members.len() as f32;
        mesh.set_pos(keep, c);
        for &v in members {
            if v != keep {
                remap.insert(v, keep);
            }
        }
    }
    if remap.is_empty() {
        return Ok(remap);
    }
    apply_vertex_remap(mesh, &remap)?;
    Ok(remap)
}

/// Re-point faces through `remap`, dropping collapsed corners and faces.
pub(crate) fn apply_vertex_remap(
    mesh: &mut Mesh,
    remap: &BTreeMap<VertId, VertId>,
) -> ToolResult<()> {
    let ids = mesh.face_ids();
    for f in ids {
        let face = mesh.face(f).unwrap().clone();
        if !face.verts.iter().any(|v| remap.contains_key(v)) {
            continue;
        }
        let mut verts = Vec::new();
        let mut uvs = face.uvs.as_ref().map(|_| Vec::new());
        for (i, v) in face.verts.iter().enumerate() {
            let m = *remap.get(v).unwrap_or(v);
            if verts.last() == Some(&m) {
                continue;
            }
            verts.push(m);
            if let (Some(out), Some(src)) = (uvs.as_mut(), face.uvs.as_ref()) {
                out.push(src[i]);
            }
        }
        while verts.len() > 1 && verts.first() == verts.last() {
            verts.pop();
            if let Some(u) = uvs.as_mut() {
                u.pop();
            }
        }
        let unique: BTreeSet<_> = verts.iter().collect();
        if verts.len() < 3 || unique.len() != verts.len() {
            mesh.remove_face(f);
        } else {
            mesh.set_face_verts(f, verts, uvs)?;
        }
    }
    // Edge records: move flags onto the surviving edge.
    let edges: Vec<_> = mesh.edges().map(|(i, e)| (i, *e)).collect();
    for (_, e) in edges {
        let a = *remap.get(&e.v[0]).unwrap_or(&e.v[0]);
        let b = *remap.get(&e.v[1]).unwrap_or(&e.v[1]);
        if (a, b) != (e.v[0], e.v[1]) && a != b {
            let id = mesh.ensure_edge(a, b);
            if let Some(t) = mesh.edge_mut(id) {
                t.seam |= e.seam;
                t.sharp |= e.sharp;
            }
        }
    }
    mesh.sync_edges();
    for v in remap.keys() {
        mesh.remove_vertex(*v);
    }
    Ok(())
}

/// Add loose vertices (local space).
pub fn add_vertices(mesh: &mut Mesh, positions: &[[f32; 3]]) -> ToolResult<Vec<VertId>> {
    if positions.is_empty() {
        return Err(ToolError::invalid("positions is empty"));
    }
    let mut out = Vec::new();
    for p in positions {
        let p = Vec3::from(*p);
        if !p.is_finite() {
            return Err(ToolError::invalid("positions must be finite"));
        }
        out.push(mesh.add_vertex(p));
    }
    Ok(out)
}

/// Add a face from existing vertices (counter-clockwise seen from the front).
pub fn add_face(mesh: &mut Mesh, verts: &[VertId]) -> ToolResult<FaceId> {
    // Refuse a duplicate of an existing face.
    let set: BTreeSet<_> = verts.iter().collect();
    if let Some((f, _)) = mesh.faces().find(|(_, f)| {
        f.verts.len() == verts.len() && f.verts.iter().collect::<BTreeSet<_>>() == set
    }) {
        return Err(ToolError::new(
            ErrorCode::AlreadyExists,
            format!("face {f} already uses these vertices"),
        ));
    }
    mesh.add_face(Face::new(verts.to_vec()))
}

/// Set or clear an edge flag. Returns the number of edges changed.
pub fn set_edge_flag(
    mesh: &mut Mesh,
    edges: &[EdgeRef],
    seam: bool,
    value: bool,
) -> ToolResult<usize> {
    let mut ids = Vec::new();
    for &e in edges {
        ids.push(mesh.resolve_edge(e)?.0);
    }
    let mut n = 0;
    for id in ids {
        let e = mesh.edge_mut(id).unwrap();
        let flag = if seam { &mut e.seam } else { &mut e.sharp };
        if *flag != value {
            *flag = value;
            n += 1;
        }
    }
    Ok(n)
}

pub fn set_shading(mesh: &mut Mesh, faces: &BTreeSet<FaceId>, smooth: bool) -> ToolResult<usize> {
    for &f in faces {
        mesh.get_face(f)?;
    }
    for &f in faces {
        mesh.face_mut(f).unwrap().smooth = smooth;
    }
    Ok(faces.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::create_box;

    #[test]
    fn delete_face_keeps_shared_verts() {
        let mut m = Mesh::new();
        let r = create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        m.begin_op();
        delete_faces(&mut m, &BTreeSet::from([r["top"][0]])).unwrap();
        let rep = m.end_op();
        assert_eq!(rep.faces_deleted, vec![r["top"][0]]);
        assert!(rep.vertices_deleted.is_empty());
        assert_eq!(m.edge_count(), 12);
        m.check_invariants().unwrap();
        delete_vertices(&mut m, &BTreeSet::from([0])).unwrap();
        m.check_invariants().unwrap();
    }

    #[test]
    fn merge_collapses_duplicates() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        let extra = m.add_vertex(Vec3::new(0.5, 0.5, 0.5));
        let _ = extra;
        let remap = merge_vertices(&mut m, None, 1e-4, false).unwrap();
        assert_eq!(remap.len(), 1);
        m.check_invariants().unwrap();
        assert_eq!(m.vertex_count(), 8);
    }

    #[test]
    fn negative_scale_keeps_outward_normals() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        let all: BTreeSet<_> = m.vertices().map(|(v, _)| v).collect();
        scale(&mut m, &all, Vec3::new(-1.0, 1.0, 1.0), Vec3::ZERO).unwrap();
        for (_, f) in m.faces() {
            assert!(m.face_normal(f).dot(m.face_centroid(f)) > 0.0);
        }
    }
}
