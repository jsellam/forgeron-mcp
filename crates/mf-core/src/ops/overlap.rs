//! Coplanar overlaps (z-fighting): faces lying in the same plane, facing the
//! same way, whose areas overlap. Renderers cannot decide which one is in front,
//! so they flicker.

use crate::mesh::{FaceId, Mesh};
use glam::{Mat3, Mat4, Vec2, Vec3};
use std::collections::{HashMap, HashSet};

/// One overlapping pair. Items index the meshes given to [`coplanar_overlaps`].
#[derive(Debug, Clone, PartialEq)]
pub struct Overlap {
    pub a: (usize, FaceId),
    pub b: (usize, FaceId),
    /// Overlapping area in square meters (world space).
    pub area: f32,
}

struct Poly {
    item: usize,
    face: FaceId,
    pts: Vec<Vec3>,
    n: Vec3,
    d: f32,
    lo: Vec3,
    hi: Vec3,
    area: f32,
}

const NORMAL_STEP: f32 = 0.01;

/// Pairs of faces (across all `items`, in world space) whose normals agree
/// within 0.5°, whose planes are closer than the tolerance (0.1 mm + 1e-5 × the
/// scene's size) and whose overlap exceeds 1e-6 m² and 0.1% of the smaller face.
/// Faces that share an edge are not compared. Sorted by decreasing area.
pub fn coplanar_overlaps(items: &[(&Mesh, Mat4)]) -> Vec<Overlap> {
    let mut polys = Vec::new();
    let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
    for (i, (mesh, xf)) in items.iter().enumerate() {
        let mirrored = Mat3::from_mat4(*xf).determinant() < 0.0;
        for (fid, f) in mesh.faces() {
            let pts: Vec<Vec3> = mesh
                .face_points(f)
                .iter()
                .map(|&p| xf.transform_point3(p))
                .collect();
            let raw = crate::mesh::newell(&pts);
            let area = raw.length() * 0.5;
            if area < 1e-12 {
                continue;
            }
            let n = if mirrored { -raw } else { raw }.normalize();
            let c = pts.iter().copied().sum::<Vec3>() / pts.len() as f32;
            let (plo, phi) = pts
                .iter()
                .fold((Vec3::MAX, Vec3::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
            lo = lo.min(plo);
            hi = hi.max(phi);
            polys.push(Poly {
                item: i,
                face: fid,
                pts,
                n,
                d: n.dot(c),
                lo: plo,
                hi: phi,
                area,
            });
        }
    }
    if polys.len() < 2 {
        return Vec::new();
    }
    let eps = 1e-4 + 1e-5 * (hi - lo).max_element();
    let key = |p: &Poly| -> [i64; 4] {
        [
            (p.n.x / NORMAL_STEP).round() as i64,
            (p.n.y / NORMAL_STEP).round() as i64,
            (p.n.z / NORMAL_STEP).round() as i64,
            (p.d / eps).round() as i64,
        ]
    };
    let mut buckets: HashMap<[i64; 4], Vec<usize>> = HashMap::new();
    for (i, p) in polys.iter().enumerate() {
        buckets.entry(key(p)).or_default().push(i);
    }
    let shares_edge = |a: &Poly, b: &Poly| -> bool {
        if a.item != b.item {
            return false;
        }
        let fa = items[a.item].0.face(a.face).unwrap();
        let fb = items[b.item].0.face(b.face).unwrap();
        fa.half_edges().any(|(x, y)| {
            fb.half_edges()
                .any(|(p, q)| (p == y && q == x) || (p == x && q == y))
        })
    };
    let cos = 0.5f32.to_radians().cos();
    let mut out = Vec::new();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    for (i, a) in polys.iter().enumerate() {
        let k = key(a);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for dd in -1..=1 {
                        let kk = [k[0] + dx, k[1] + dy, k[2] + dz, k[3] + dd];
                        let Some(list) = buckets.get(&kk) else {
                            continue;
                        };
                        for &j in list {
                            if j <= i || !seen.insert((i, j)) {
                                continue;
                            }
                            let b = &polys[j];
                            if a.n.dot(b.n) < cos
                                || (a.d - b.d).abs() > eps
                                || a.lo.cmpgt(b.hi + eps).any()
                                || b.lo.cmpgt(a.hi + eps).any()
                                || shares_edge(a, b)
                            {
                                continue;
                            }
                            let area = overlap_area(a, b);
                            if area > 1e-6 && area > 1e-3 * a.area.min(b.area) {
                                out.push(Overlap {
                                    a: (a.item, a.face),
                                    b: (b.item, b.face),
                                    area,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    out.sort_by(|x, y| {
        y.area
            .total_cmp(&x.area)
            .then(x.a.cmp(&y.a))
            .then(x.b.cmp(&y.b))
    });
    out
}

/// Overlap area of two (nearly) coplanar polygons, through their triangulations.
fn overlap_area(a: &Poly, b: &Poly) -> f32 {
    let u = a.n.any_orthogonal_vector().normalize();
    let v = a.n.cross(u);
    let flat =
        |p: &[Vec3]| -> Vec<Vec2> { p.iter().map(|q| Vec2::new(q.dot(u), q.dot(v))).collect() };
    let (fa, fb) = (flat(&a.pts), flat(&b.pts));
    let ta = crate::triangulate::triangulate(&a.pts);
    let tb = crate::triangulate::triangulate(&b.pts);
    let mut area = 0.0;
    for x in &ta {
        let t1 = ccw([fa[x[0]], fa[x[1]], fa[x[2]]]);
        for y in &tb {
            let t2 = ccw([fb[y[0]], fb[y[1]], fb[y[2]]]);
            area += polygon_area(&clip(&t1, &t2));
        }
    }
    area
}

fn ccw(t: [Vec2; 3]) -> Vec<Vec2> {
    if (t[1] - t[0]).perp_dot(t[2] - t[0]) < 0.0 {
        vec![t[0], t[2], t[1]]
    } else {
        t.to_vec()
    }
}

fn polygon_area(p: &[Vec2]) -> f32 {
    if p.len() < 3 {
        return 0.0;
    }
    (0..p.len())
        .map(|i| p[i].perp_dot(p[(i + 1) % p.len()]))
        .sum::<f32>()
        .abs()
        * 0.5
}

/// Sutherland–Hodgman: `subject` clipped by the convex counter-clockwise `clip`.
fn clip(subject: &[Vec2], clip: &[Vec2]) -> Vec<Vec2> {
    let mut out = subject.to_vec();
    for i in 0..clip.len() {
        if out.is_empty() {
            break;
        }
        let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
        let inside = |p: Vec2| (b - a).perp_dot(p - a) >= 0.0;
        let input = std::mem::take(&mut out);
        for k in 0..input.len() {
            let (p, q) = (input[k], input[(k + 1) % input.len()]);
            let (ip, iq) = (inside(p), inside(q));
            if ip {
                out.push(p);
            }
            if ip != iq {
                let (dp, dq) = ((b - a).perp_dot(p - a), (b - a).perp_dot(q - a));
                let t = dp / (dp - dq);
                out.push(p + (q - p) * t);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::{create_box, create_plane};

    #[test]
    fn finds_flush_boxes_and_ignores_back_to_back() {
        let mut a = Mesh::new();
        create_box(&mut a, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        // b's top is flush with a's top (same plane, same facing) and overlaps it by half
        let mut b = Mesh::new();
        create_box(
            &mut b,
            Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0)),
            [1.0; 3],
            [1, 1, 1],
        )
        .unwrap();
        let r = coplanar_overlaps(&[(&a, Mat4::IDENTITY), (&b, Mat4::IDENTITY)]);
        // top, bottom, front and back overlap by half; left/right do not touch
        assert_eq!(r.len(), 4, "{r:?}");
        for o in &r {
            assert!((o.area - 0.5).abs() < 1e-4, "{o:?}");
        }
        // a box sitting on top of a: its bottom faces down onto a's top (back to back): fine
        let lifted = Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0));
        let r = coplanar_overlaps(&[(&a, Mat4::IDENTITY), (&a, lifted)]);
        assert!(r.is_empty(), "{r:?}");
        // offsetting by 2 mm fixes z-fighting
        let r = coplanar_overlaps(&[
            (&a, Mat4::IDENTITY),
            (&b, Mat4::from_translation(Vec3::Y * 0.002)),
        ]);
        assert_eq!(r.len(), 2, "front and back still overlap: {r:?}");
    }

    #[test]
    fn adjacent_faces_of_one_mesh_are_fine() {
        let mut p = Mesh::new();
        create_plane(&mut p, Mat4::IDENTITY, [2.0, 2.0], [4, 4]).unwrap();
        assert!(coplanar_overlaps(&[(&p, Mat4::IDENTITY)]).is_empty());
    }
}
