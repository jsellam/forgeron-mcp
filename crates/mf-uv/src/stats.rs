//! UV statistics (§9): islands, distortion, packing efficiency, overlaps, bounds.

use crate::project::signed_area;
use glam::{Vec2, Vec3};
use mf_core::selector::uv_islands;
use mf_core::{FaceId, Mesh};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UvStats {
    pub islands: usize,
    pub faces_with_uvs: usize,
    pub faces_without_uvs: usize,
    /// Area distortion of a face: max(r, 1/r) with r = (uv area share) / (surface area share). 1 is perfect.
    pub max_area_distortion: f32,
    pub avg_area_distortion: f32,
    /// Angle distortion of a triangle: ratio of the singular values of the 3D -> UV map. 1 is conformal.
    pub max_angle_distortion: f32,
    pub avg_angle_distortion: f32,
    /// Percentage of the [0,1] square covered by UVs.
    pub packing_efficiency: f32,
    /// Islands overlapping another island.
    pub overlapping_islands: usize,
    /// Face corners with a UV coordinate outside [0, 1].
    pub out_of_bounds: usize,
    /// Faces mirrored relative to the rest of their island.
    pub flipped_faces: usize,
}

/// Triangles of a face as corner indices (same triangulation as render and export).
fn tris(mesh: &Mesh, f: FaceId) -> Vec<[usize; 3]> {
    let face = mesh.face(f).unwrap();
    mf_core::triangulate::triangulate(&mesh.face_points(face))
}

fn angle_distortion(p: [Vec3; 3], q: [Vec2; 3]) -> Option<(f32, f32)> {
    let e1 = p[1] - p[0];
    let e2 = p[2] - p[0];
    let n = e1.cross(e2);
    let area = n.length() * 0.5;
    if area < 1e-12 {
        return None;
    }
    let ex = e1.normalize();
    let ey = n.normalize().cross(ex);
    let (x1, x2, y2) = (e1.length(), e2.dot(ex), e2.dot(ey));
    // J * [x1 x2; 0 y2] = [du1 du2; dv1 dv2]
    let (d1, d2) = (q[1] - q[0], q[2] - q[0]);
    let inv = glam::Mat2::from_cols(Vec2::new(x1, 0.0), Vec2::new(x2, y2)).inverse();
    let j = glam::Mat2::from_cols(d1, d2) * inv;
    // singular values of a 2x2 matrix
    let (a, b, c, d) = (j.x_axis.x, j.y_axis.x, j.x_axis.y, j.y_axis.y);
    let s1 = a * a + b * b + c * c + d * d;
    let det = (a * d - b * c).abs();
    let disc = (s1 * s1 - 4.0 * det * det).max(0.0).sqrt();
    let smax = ((s1 + disc) * 0.5).sqrt();
    let smin = ((s1 - disc) * 0.5).max(0.0).sqrt();
    let ratio = if smin > 1e-9 {
        (smax / smin).min(1000.0)
    } else {
        1000.0
    };
    Some((ratio, area))
}

/// Statistics over meshes (each with its world size factor).
pub fn compute(meshes: &[(&Mesh, f32)]) -> UvStats {
    const R: usize = 512;
    let mut s = UvStats::default();
    let mut cover = vec![0u32; R * R];
    let mut overlapping: BTreeSet<u32> = BTreeSet::new();
    let mut island_id = 0u32;
    let (mut tot2, mut tot3) = (0.0f64, 0.0f64);
    let mut per_face: Vec<(f64, f64)> = Vec::new();
    let (mut ang_sum, mut ang_w) = (0.0f64, 0.0f64);
    for &(mesh, scale) in meshes {
        for (_, f) in mesh.faces() {
            match &f.uvs {
                Some(uv) => {
                    s.faces_with_uvs += 1;
                    s.out_of_bounds += uv
                        .iter()
                        .filter(|p| {
                            p.x < -1e-6 || p.y < -1e-6 || p.x > 1.0 + 1e-6 || p.y > 1.0 + 1e-6
                        })
                        .count();
                    let a2 = signed_area(uv).abs() as f64;
                    let a3 = (mesh.face_area(f) * scale * scale) as f64;
                    tot2 += a2;
                    tot3 += a3;
                    per_face.push((a2, a3));
                }
                None => s.faces_without_uvs += 1,
            }
        }
        for island in uv_islands(mesh) {
            island_id += 1;
            s.islands += 1;
            let total: f32 = island
                .iter()
                .map(|&f| signed_area(mesh.face(f).unwrap().uvs.as_ref().unwrap()))
                .sum();
            for &f in &island {
                let face = mesh.face(f).unwrap();
                let uv = face.uvs.as_ref().unwrap();
                let sa = signed_area(uv);
                if sa.abs() > 1e-12 && sa.signum() != total.signum() {
                    s.flipped_faces += 1;
                }
                let pts = mesh.face_points(face);
                for t in tris(mesh, f) {
                    let q = [uv[t[0]], uv[t[1]], uv[t[2]]];
                    if let Some((r, a)) = angle_distortion([pts[t[0]], pts[t[1]], pts[t[2]]], q) {
                        s.max_angle_distortion = s.max_angle_distortion.max(r);
                        ang_sum += r as f64 * a as f64;
                        ang_w += a as f64;
                    }
                    raster(&mut cover, R, q, island_id, &mut overlapping);
                }
            }
        }
    }
    s.overlapping_islands = overlapping.len();
    s.avg_angle_distortion = if ang_w > 0.0 {
        (ang_sum / ang_w) as f32
    } else {
        0.0
    };
    if tot2 > 0.0 && tot3 > 0.0 {
        let (mut sum, mut w) = (0.0f64, 0.0f64);
        for (a2, a3) in per_face {
            if a3 <= 0.0 {
                continue;
            }
            let r = (a2 / tot2) / (a3 / tot3);
            let d = if r > 1e-9 { r.max(1.0 / r) } else { 1000.0 }.min(1000.0);
            s.max_area_distortion = s.max_area_distortion.max(d as f32);
            sum += d * a3;
            w += a3;
        }
        s.avg_area_distortion = (sum / w.max(1e-30)) as f32;
    }
    let covered = cover.iter().filter(|&&c| c != 0).count();
    s.packing_efficiency = (covered as f32 / (R * R) as f32 * 1000.0).round() / 10.0;
    s
}

/// Rasterize a UV triangle into the coverage buffer (pixel centers), recording overlaps.
fn raster(cover: &mut [u32], r: usize, q: [Vec2; 3], id: u32, overlapping: &mut BTreeSet<u32>) {
    let p: Vec<Vec2> = q.iter().map(|v| *v * r as f32).collect();
    let area = (p[1] - p[0]).perp_dot(p[2] - p[0]);
    if area.abs() < 1e-12 {
        return;
    }
    let lo = p[0].min(p[1]).min(p[2]).floor().max(Vec2::ZERO);
    let hi = p[0].max(p[1]).max(p[2]).ceil().min(Vec2::splat(r as f32));
    for y in lo.y as usize..hi.y as usize {
        for x in lo.x as usize..hi.x as usize {
            let c = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let w0 = (p[1] - c).perp_dot(p[2] - c) / area;
            let w1 = (p[2] - c).perp_dot(p[0] - c) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let cell = &mut cover[y * r + x];
            if *cell == 0 {
                *cell = id;
            } else if *cell != id {
                overlapping.insert(*cell);
                overlapping.insert(id);
            }
        }
    }
}
