//! Smoothing groups, expressed with the mesh's own shading data: a smoothing group is a set
//! of smooth faces connected through edges that are not sharp. Two smooth faces in different
//! groups have a sharp edge between them, so the groups follow later edits and need no
//! storage of their own.

use crate::error::{ToolError, ToolResult};
use crate::mesh::{FaceId, Mesh};
use crate::topology::Topology;
use std::collections::{BTreeMap, BTreeSet};

/// The smoothing groups of a mesh (largest first), and its flat faces.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SmoothingGroups {
    pub groups: Vec<Vec<FaceId>>,
    pub flat: Vec<FaceId>,
}

pub fn smoothing_groups(mesh: &Mesh) -> SmoothingGroups {
    let topo = Topology::new(mesh);
    let mut out = SmoothingGroups::default();
    let mut seen: BTreeSet<FaceId> = BTreeSet::new();
    for (start, f) in mesh.faces() {
        if !f.smooth {
            out.flat.push(start);
            continue;
        }
        if !seen.insert(start) {
            continue;
        }
        let mut group = vec![start];
        let mut i = 0;
        while i < group.len() {
            for (a, b) in mesh.face(group[i]).unwrap().half_edges() {
                if mesh.edge_between(a, b).is_some_and(|e| e.sharp) {
                    continue;
                }
                for g in topo.edge_faces(a, b) {
                    if mesh.face(g).is_some_and(|f| f.smooth) && seen.insert(g) {
                        group.push(g);
                    }
                }
            }
            i += 1;
        }
        group.sort_unstable();
        out.groups.push(group);
    }
    out.groups
        .sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
    out
}

/// Smooth `faces` and set the sharp flag of every edge between two faces, at least one of
/// them in `faces`, from `sharp(face, face)`. Edges shared by more than two faces, or by
/// two faces wound in opposite directions, are always sharp. Returns the edges changed.
fn split_by(
    mesh: &mut Mesh,
    faces: &BTreeSet<FaceId>,
    sharp: impl Fn(&Mesh, FaceId, FaceId) -> bool,
) -> ToolResult<usize> {
    for &f in faces {
        mesh.get_face(f)?;
    }
    let topo = Topology::new(mesh);
    let mut set = Vec::new();
    for (id, e) in mesh.edges() {
        let around = topo.edge_faces(e.v[0], e.v[1]);
        if around.len() < 2 || !around.iter().any(|f| faces.contains(f)) {
            continue;
        }
        let paired = around.len() == 2 && topo.half_faces(e.v[0], e.v[1]).len() == 1;
        let want = !paired || sharp(mesh, around[0], around[1]);
        if want != e.sharp {
            set.push((id, want));
        }
    }
    for &f in faces {
        mesh.face_mut(f).unwrap().smooth = true;
    }
    for &(id, want) in &set {
        mesh.edge_mut(id).unwrap().sharp = want;
    }
    Ok(set.len())
}

/// Smooth `faces`, splitting them where the angle between two faces exceeds `angle_deg`
/// ("auto smooth").
pub fn smooth_by_angle(
    mesh: &mut Mesh,
    faces: &BTreeSet<FaceId>,
    angle_deg: f32,
) -> ToolResult<usize> {
    if !(0.0..=180.0).contains(&angle_deg) {
        return Err(ToolError::invalid(
            "angle must be between 0 and 180 degrees",
        ));
    }
    // A hair of tolerance: a 16-sided cylinder has exactly 22.5 degrees between sides.
    let limit = angle_deg + 0.01;
    split_by(mesh, faces, |m, a, b| {
        let (na, nb) = (
            m.face_normal(m.face(a).unwrap()),
            m.face_normal(m.face(b).unwrap()),
        );
        na.dot(nb).clamp(-1.0, 1.0).acos().to_degrees() > limit
    })
}

/// Make each set a smoothing group. A face may be in several: two neighbours are smoothed
/// together when they share at least one group, and split otherwise.
pub fn smooth_by_groups(mesh: &mut Mesh, groups: &[BTreeSet<FaceId>]) -> ToolResult<usize> {
    let mut of: BTreeMap<FaceId, Vec<usize>> = BTreeMap::new();
    for (i, g) in groups.iter().enumerate() {
        for &f in g {
            of.entry(f).or_default().push(i);
        }
    }
    let faces: BTreeSet<FaceId> = of.keys().copied().collect();
    split_by(mesh, &faces, |_, a, b| match (of.get(&a), of.get(&b)) {
        (Some(x), Some(y)) => !x.iter().any(|g| y.contains(g)),
        _ => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normals::corner_normals;
    use crate::primitives::create_cylinder;
    use glam::Mat4;

    fn cylinder() -> (Mesh, BTreeSet<FaceId>) {
        let mut m = Mesh::new();
        create_cylinder(&mut m, Mat4::IDENTITY, 0.5, 1.0, 16, true).unwrap();
        let all = m.face_ids().into_iter().collect();
        (m, all)
    }

    #[test]
    fn angle_separates_caps_from_sides() {
        let (mut m, all) = cylinder();
        assert_eq!(smoothing_groups(&m).flat.len(), 18);
        assert_eq!(smooth_by_angle(&mut m, &all, 22.5).unwrap(), 32);
        let g = smoothing_groups(&m);
        assert_eq!(
            g.groups.iter().map(Vec::len).collect::<Vec<_>>(),
            [16, 1, 1]
        );
        // caps stay perfectly flat, sides are round
        let n = corner_normals(&m);
        for (id, f) in m.faces() {
            let fnrm = m.face_normal(f);
            let flat = n[&id].iter().all(|c| c.dot(fnrm) > 0.9999);
            assert_eq!(flat, f.len() == 16, "face {id}");
        }
        // a wide angle merges everything again, a narrow one splits every edge
        smooth_by_angle(&mut m, &all, 100.0).unwrap();
        assert_eq!(smoothing_groups(&m).groups.len(), 1);
        smooth_by_angle(&mut m, &all, 5.0).unwrap();
        assert_eq!(smoothing_groups(&m).groups.len(), 18);
        assert!(smooth_by_angle(&mut m, &all, f32::NAN).is_err());
    }

    #[test]
    fn explicit_groups_split_and_overlap() {
        let (mut m, all) = cylinder();
        let sides: Vec<FaceId> = all
            .iter()
            .copied()
            .filter(|&f| m.face(f).unwrap().len() == 4)
            .collect();
        let (a, b) = (
            sides[..8].iter().copied().collect::<BTreeSet<_>>(),
            sides[8..].iter().copied().collect::<BTreeSet<_>>(),
        );
        smooth_by_groups(&mut m, &[a.clone(), b.clone()]).unwrap();
        let g = smoothing_groups(&m);
        assert_eq!((g.groups.len(), g.flat.len()), (2, 2));
        // the two halves share faces: one group again
        let mut b2 = b.clone();
        b2.insert(sides[7]);
        b2.insert(sides[0]);
        smooth_by_groups(&mut m, &[a, b2]).unwrap();
        assert_eq!(smoothing_groups(&m).groups.len(), 1);
    }
}
