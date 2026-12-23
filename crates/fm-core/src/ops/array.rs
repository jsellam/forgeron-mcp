//! Array: copies of faces under repeated transforms.

use crate::error::{ToolError, ToolResult};
use crate::mesh::{FaceId, Mesh, VertId, edge_key};
use glam::Mat4;
use std::collections::{BTreeMap, BTreeSet};

/// Copy `faces` once per transform in `xfs` (each applied to the original
/// positions). Copies keep the faces' attributes, UVs, groups and edge flags.
/// Returns the created faces per copy.
pub fn duplicate_faces(
    mesh: &mut Mesh,
    faces: &BTreeSet<FaceId>,
    xfs: &[Mat4],
) -> ToolResult<Vec<Vec<FaceId>>> {
    if faces.is_empty() {
        return Err(ToolError::invalid("no faces to copy"));
    }
    let verts: BTreeSet<VertId> = faces
        .iter()
        .map(|&f| mesh.get_face(f).map(|x| x.verts.clone()))
        .collect::<ToolResult<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    // Edge flags among the copied faces.
    let mut flags: BTreeMap<(VertId, VertId), (bool, bool)> = BTreeMap::new();
    for &f in faces {
        for (a, b) in mesh.face(f).unwrap().half_edges() {
            if let Some(e) = mesh.edge_between(a, b)
                && (e.seam || e.sharp)
            {
                flags.insert(edge_key(a, b), (e.seam, e.sharp));
            }
        }
    }
    let mut out = Vec::with_capacity(xfs.len());
    for xf in xfs {
        let map: BTreeMap<VertId, VertId> = verts
            .iter()
            .map(|&v| {
                (
                    v,
                    mesh.add_vertex(xf.transform_point3(mesh.vertex(v).unwrap())),
                )
            })
            .collect();
        let mirrored = xf.determinant() < 0.0;
        let mut created = Vec::with_capacity(faces.len());
        for &f in faces {
            let src = mesh.face(f).unwrap().clone();
            let mut nv: Vec<VertId> = src.verts.iter().map(|v| map[v]).collect();
            let mut uvs = src.uvs.clone();
            if mirrored {
                nv.reverse();
                if let Some(u) = uvs.as_mut() {
                    u.reverse();
                }
            }
            let mut face = src.derive(nv);
            face.uvs = uvs;
            created.push(mesh.add_face_like(f, face)?);
        }
        for (&(a, b), &(seam, sharp)) in &flags {
            if let Some(id) = mesh.edge_id(map[&a], map[&b])
                && let Some(e) = mesh.edge_mut(id)
            {
                e.seam = seam;
                e.sharp = sharp;
            }
        }
        out.push(created);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::create_box;
    use glam::Vec3;

    #[test]
    fn copies_keep_groups_and_flags() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        let all: BTreeSet<FaceId> = m.face_ids().into_iter().collect();
        m.add_to_group("crate", all.iter().copied());
        let e = m.edges().next().unwrap().0;
        m.edge_mut(e).unwrap().sharp = true;
        let xfs: Vec<Mat4> = (1..=3)
            .map(|i| Mat4::from_translation(Vec3::X * 2.0 * i as f32))
            .collect();
        let out = duplicate_faces(&mut m, &all, &xfs).unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(m.face_count(), 24);
        assert_eq!(m.groups["crate"].len(), 24);
        assert_eq!(m.edges().filter(|(_, e)| e.sharp).count(), 4);
        m.check_invariants().unwrap();
        assert!(crate::ops::validate(&m).valid);
        // a mirrored copy keeps outward normals
        let mirror =
            Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)) * Mat4::from_translation(Vec3::X * 2.0);
        duplicate_faces(&mut m, &all, &[mirror]).unwrap();
        assert!(crate::ops::validate(&m).valid);
    }
}
