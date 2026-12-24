//! Edge classification and edge-band masks (highlights on convex edges, creases in
//! concave ones).

use crate::generators::fbm;
use fm_core::{FaceId, Mesh, Topology};
use fm_scene::paint::{EdgeFinish, Falloff};
use glam::{Mat4, Vec3};
use std::collections::BTreeMap;

/// One boundary edge of a face, in the mesh's local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceEdge {
    pub a: Vec3,
    pub b: Vec3,
    /// Angle between the two faces' normals, in degrees (180 for boundary edges).
    pub dihedral_deg: f32,
    /// The neighbor lies behind this face's plane (boundary edges count as convex).
    pub convex: bool,
    /// Sharp or boundary: counts whatever the angle.
    pub forced: bool,
    /// Both faces are smooth-shaded.
    pub both_smooth: bool,
    /// The neighbor's normal, `None` on a border.
    pub other: Option<Vec3>,
}

impl FaceEdge {
    /// Whether the edge gets a highlight or crease at minimum angle `angle`.
    pub fn qualifies(&self, angle: f32) -> bool {
        self.forced || (self.dihedral_deg > angle && !self.both_smooth)
    }
}

/// The boundary edges of every face of a mesh.
#[derive(Debug, Default)]
pub struct FaceEdges {
    map: BTreeMap<FaceId, Vec<FaceEdge>>,
}

impl FaceEdges {
    pub fn new(mesh: &Mesh) -> FaceEdges {
        let topo = Topology::new(mesh);
        let mut map = BTreeMap::new();
        for (fid, face) in mesh.faces() {
            let n = mesh.face_normal(face);
            let mut list = Vec::with_capacity(face.len());
            for (va, vb) in face.half_edges() {
                let (Some(a), Some(b)) = (mesh.vertex(va), mesh.vertex(vb)) else {
                    continue;
                };
                let sharp = mesh.edge_between(va, vb).is_some_and(|e| e.sharp);
                let other = topo
                    .edge_faces(va, vb)
                    .into_iter()
                    .find(|&g| g != fid)
                    .and_then(|g| mesh.face(g));
                let e = match other {
                    None => FaceEdge {
                        a,
                        b,
                        dihedral_deg: 180.0,
                        convex: true,
                        forced: true,
                        both_smooth: false,
                        other: None,
                    },
                    Some(g) => {
                        let ng = mesh.face_normal(g);
                        FaceEdge {
                            a,
                            b,
                            dihedral_deg: n.dot(ng).clamp(-1.0, 1.0).acos().to_degrees(),
                            convex: (mesh.face_centroid(g) - a).dot(n) <= 1e-6,
                            forced: sharp,
                            both_smooth: face.smooth && g.smooth,
                            other: Some(ng),
                        }
                    }
                };
                list.push(e);
            }
            map.insert(fid, list);
        }
        FaceEdges { map }
    }

    pub fn of(&self, f: FaceId) -> &[FaceEdge] {
        self.map.get(&f).map(Vec::as_slice).unwrap_or(&[])
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn segment_distance(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
    (p - (a + ab * t)).length()
}

/// (highlight, crease) masks in 0-1 at local point `p_local` of a face with `edges`,
/// distances measured in world space through `world`.
pub fn masks(edges: &[FaceEdge], fin: &EdgeFinish, world: Mat4, p_local: Vec3) -> (f32, f32) {
    let p = world.transform_point3(p_local);
    let width = fin.width.max(1e-5);
    let w = width * (1.0 - fin.irregularity.clamp(0.0, 1.0) * fbm(p / (width * 3.0), 17));
    let (mut hi, mut cr) = (0.0f32, 0.0f32);
    for e in edges.iter().filter(|e| e.qualifies(fin.angle)) {
        let (wanted, current) = if e.convex {
            (fin.highlight > 0.0, hi)
        } else {
            (fin.crease > 0.0, cr)
        };
        if !wanted {
            continue;
        }
        let d = segment_distance(p, world.transform_point3(e.a), world.transform_point3(e.b));
        if d >= w {
            continue;
        }
        let m = match fin.falloff {
            Falloff::Hard => 1.0 - smoothstep(0.85 * w, w, d),
            Falloff::Soft => 1.0 - smoothstep(0.0, w, d),
        };
        if m > current {
            if e.convex {
                hi = m;
            } else {
                cr = m;
            }
        }
    }
    (hi, cr)
}

/// The normal at local point `p_local` of a face with `edges`, where its own is `base`, bent
/// toward the neighbors along the edges that qualify at `angle`, as if they were rounded over
/// `round` meters (measured in world space through `world`). On an edge it is the average of
/// the two normals, and near a corner that of all its faces, so it is the same seen from each
/// of them.
pub fn rounded(
    edges: &[FaceEdge],
    base: Vec3,
    round: f32,
    angle: f32,
    world: Mat4,
    p_local: Vec3,
) -> Vec3 {
    if round <= 0.0 {
        return base;
    }
    let p = world.transform_point3(p_local);
    // How near each edge is, 1 on it, and the normal beyond.
    let mut near: Vec<(f32, Vec3)> = Vec::new();
    for e in edges.iter().filter(|e| e.qualifies(angle)) {
        let Some(other) = e.other else { continue };
        let d = segment_distance(p, world.transform_point3(e.a), world.transform_point3(e.b));
        if d < round {
            near.push((1.0 - d / round, other));
        }
    }
    // Neighbors too close in direction to have a rounded edge between them continue each
    // other: a side cut in pieces, the facets of a cylinder around its cap. Such neighbors
    // share the weight of the nearest one, or the normal would turn too far where they meet.
    let alike = angle.to_radians().cos();
    let mut n = base;
    for (w, other) in &near {
        let (mut sum, mut most) = (0.0, 0.0f32);
        for (v, o) in &near {
            if other.dot(*o) >= alike {
                sum += v;
                most = most.max(*v);
            }
        }
        // Without such neighbors, `sum` and `most` are both `w`.
        n += *other * (if sum > *w { w * most / sum } else { *w });
    }
    n.normalize_or(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An edge along x at z = 0, whose neighbor has this normal.
    fn edge(x: [f32; 2], other: Vec3) -> FaceEdge {
        FaceEdge {
            a: Vec3::X * x[0],
            b: Vec3::X * x[1],
            dihedral_deg: 90.0,
            convex: true,
            forced: false,
            both_smooth: false,
            other: Some(other),
        }
    }

    #[test]
    fn an_edge_cut_in_two_rounds_like_a_whole_one() {
        let whole = [edge([-1.0, 1.0], Vec3::NEG_Z)];
        let cut = [
            edge([-1.0, 0.1], Vec3::NEG_Z),
            edge([0.1, 1.0], Vec3::NEG_Z),
        ];
        for x in [-0.5, 0.0, 0.09, 0.1, 0.13, 0.4] {
            for z in [0.0, 0.05, 0.15, 0.25] {
                let at = |edges: &[FaceEdge]| {
                    let p = Vec3::new(x, 0.0, z);
                    rounded(edges, Vec3::Y, 0.2, 30.0, Mat4::IDENTITY, p)
                };
                assert!(at(&whole).distance(at(&cut)) < 1e-5, "{x} {z}");
            }
        }
    }

    #[test]
    fn borders_are_not_rounded() {
        let border = FaceEdge {
            forced: true,
            other: None,
            ..edge([-1.0, 1.0], Vec3::ZERO)
        };
        let n = rounded(&[border], Vec3::Y, 0.2, 30.0, Mat4::IDENTITY, Vec3::ZERO);
        assert_eq!(n, Vec3::Y);
        // Nor does a face folded onto its neighbor lose its normal.
        let folded = [edge([-1.0, 1.0], Vec3::NEG_Y)];
        let n = rounded(&folded, Vec3::Y, 0.2, 30.0, Mat4::IDENTITY, Vec3::ZERO);
        assert_eq!(n, Vec3::Y);
    }
}
