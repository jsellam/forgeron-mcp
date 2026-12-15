//! Projection unwraps: planar, box and cylinder. Results are in meters, with
//! v pointing down (image convention, as in glTF), so a face seen from the front keeps
//! its orientation in the texture.

use glam::{Vec2, Vec3};
use mf_core::{FaceId, Mesh};
use std::collections::{BTreeMap, BTreeSet};

/// Image-plane basis (right, up) when looking along -`d` (from +d toward the origin),
/// matching the render views: +Z -> (+X, +Y), +Y -> (+X, -Z), +X -> (-Z, +Y), ...
pub fn view_basis(d: Vec3) -> (Vec3, Vec3) {
    let d = d.normalize();
    let up_ref = if d.y > 0.99 {
        Vec3::NEG_Z
    } else if d.y < -0.99 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let right = up_ref.cross(d).normalize();
    let up = d.cross(right);
    (right, up)
}

fn project_point(p: Vec3, right: Vec3, up: Vec3) -> Vec2 {
    Vec2::new(p.dot(right), -p.dot(up))
}

/// Project every face along `dir`.
pub fn planar(mesh: &Mesh, faces: &BTreeSet<FaceId>, dir: Vec3) -> BTreeMap<FaceId, Vec<Vec2>> {
    let (r, u) = view_basis(dir);
    faces
        .iter()
        .map(|&f| {
            let face = mesh.face(f).unwrap();
            (
                f,
                face.verts
                    .iter()
                    .map(|&v| project_point(mesh.vertex(v).unwrap(), r, u))
                    .collect(),
            )
        })
        .collect()
}

/// The axis direction (±X, ±Y, ±Z) closest to `n`. Ties go to Y, then Z, then X.
pub fn dominant_axis(n: Vec3) -> Vec3 {
    let a = n.abs();
    if a.y >= a.x && a.y >= a.z {
        Vec3::Y * n.y.signum()
    } else if a.z >= a.x {
        Vec3::Z * n.z.signum()
    } else {
        Vec3::X * n.x.signum()
    }
}

/// Box projection: each face is projected along the axis closest to its normal.
pub fn box_project(mesh: &Mesh, faces: &BTreeSet<FaceId>) -> BTreeMap<FaceId, Vec<Vec2>> {
    faces
        .iter()
        .map(|&f| {
            let face = mesh.face(f).unwrap();
            let (r, u) = view_basis(dominant_axis(mesh.face_normal(face)));
            (
                f,
                face.verts
                    .iter()
                    .map(|&v| project_point(mesh.vertex(v).unwrap(), r, u))
                    .collect(),
            )
        })
        .collect()
}

/// Cylinder projection around `axis` through `center`: u = arc length around the axis,
/// v = height (down). Faces nearly perpendicular to the axis (caps) are projected along it.
pub fn cylinder(
    mesh: &Mesh,
    faces: &BTreeSet<FaceId>,
    axis: Vec3,
    center: Vec3,
) -> BTreeMap<FaceId, Vec<Vec2>> {
    let a = axis.normalize();
    let (e1, _) = view_basis(a);
    let e2 = a.cross(e1);
    // Mean radius of the side vertices.
    let mut rsum = 0.0;
    let mut rn = 0;
    for &f in faces {
        for &v in &mesh.face(f).unwrap().verts {
            let q = mesh.vertex(v).unwrap() - center;
            rsum += (q - a * q.dot(a)).length();
            rn += 1;
        }
    }
    let radius = if rn > 0 {
        (rsum / rn as f32).max(1e-6)
    } else {
        1.0
    };
    let angle = |q: Vec3| q.dot(e2).atan2(q.dot(e1));
    let mut out = BTreeMap::new();
    for &f in faces {
        let face = mesh.face(f).unwrap();
        let n = mesh.face_normal(face);
        if n.dot(a).abs() > 0.7 {
            let (r, u) = view_basis(a * n.dot(a).signum());
            out.insert(
                f,
                face.verts
                    .iter()
                    .map(|&v| project_point(mesh.vertex(v).unwrap() - center, r, u))
                    .collect(),
            );
            continue;
        }
        let qs: Vec<Vec3> = face
            .verts
            .iter()
            .map(|&v| mesh.vertex(v).unwrap() - center)
            .collect();
        let c = qs.iter().copied().sum::<Vec3>() / qs.len() as f32;
        let tc = angle(c);
        let uv = qs
            .iter()
            .map(|&q| {
                let mut t = angle(q);
                // Keep the face continuous across the wrap at ±π.
                while t - tc > std::f32::consts::PI {
                    t -= std::f32::consts::TAU;
                }
                while tc - t > std::f32::consts::PI {
                    t += std::f32::consts::TAU;
                }
                Vec2::new(t * radius, -q.dot(a))
            })
            .collect();
        out.insert(f, uv);
    }
    out
}

/// Signed area of a UV polygon (positive = counter-clockwise with v up).
pub fn signed_area(uv: &[Vec2]) -> f32 {
    let n = uv.len();
    (0..n).map(|i| uv[i].perp_dot(uv[(i + 1) % n])).sum::<f32>() * 0.5
}

/// Mirror v of a set of faces if needed so that front faces have negative signed area
/// (counter-clockwise on screen with v down, the convention of every unwrap here).
pub fn orient_down(uvs: &mut BTreeMap<FaceId, Vec<Vec2>>, faces: &[FaceId]) {
    let total: f32 = faces
        .iter()
        .filter_map(|f| uvs.get(f))
        .map(|c| signed_area(c))
        .sum();
    if total > 0.0 {
        for f in faces {
            if let Some(c) = uvs.get_mut(f) {
                for p in c.iter_mut() {
                    p.y = -p.y;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;
    use mf_core::primitives::{create_box, create_cylinder};

    #[test]
    fn box_projection_keeps_metric_size_and_orientation() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0, 2.0, 3.0], [1, 1, 1]).unwrap();
        let faces: BTreeSet<FaceId> = m.face_ids().into_iter().collect();
        let uv = box_project(&m, &faces);
        for (f, c) in &uv {
            let a3 = m.face_area(m.face(*f).unwrap());
            assert!((signed_area(c) + a3).abs() < 1e-5, "face {f}");
        }
    }

    #[test]
    fn cylinder_projection_unrolls_the_side() {
        let mut m = Mesh::new();
        create_cylinder(&mut m, Mat4::IDENTITY, 1.0, 2.0, 16, true).unwrap();
        let faces: BTreeSet<FaceId> = m.face_ids().into_iter().collect();
        let uv = cylinder(&m, &faces, Vec3::Y, Vec3::ZERO);
        for (f, c) in &uv {
            let face = m.face(*f).unwrap();
            let a3 = m.face_area(face);
            let a2 = -signed_area(c);
            // side quads: arc vs chord gives a small excess; caps exact
            assert!(
                a2 > 0.0 && (a2 / a3 - 1.0).abs() < 0.03,
                "face {f}: {a2} vs {a3}"
            );
        }
    }
}
