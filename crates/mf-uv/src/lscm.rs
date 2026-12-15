//! Least Squares Conformal Maps (Lévy et al. 2002), one chart at a time.
//!
//! The least-squares system is solved through its normal equations with a Jacobi-
//! preconditioned conjugate gradient in f64 (deterministic, no dependency); charts of
//! low-poly assets have at most a few thousand vertices.

use crate::charts::chart_vertices;
use glam::{DVec2, DVec3, Vec2};
use mf_core::{ErrorCode, FaceId, Mesh, ToolError, ToolResult, Topology};
use std::collections::BTreeMap;

/// Sparse symmetric matrix in CSR form.
struct Csr {
    n: usize,
    row_ptr: Vec<usize>,
    cols: Vec<usize>,
    vals: Vec<f64>,
}

impl Csr {
    fn from_map(n: usize, m: &BTreeMap<(usize, usize), f64>) -> Csr {
        let mut row_ptr = vec![0; n + 1];
        let mut cols = Vec::with_capacity(m.len());
        let mut vals = Vec::with_capacity(m.len());
        for (&(r, c), &v) in m {
            row_ptr[r + 1] += 1;
            cols.push(c);
            vals.push(v);
        }
        for i in 0..n {
            row_ptr[i + 1] += row_ptr[i];
        }
        Csr {
            n,
            row_ptr,
            cols,
            vals,
        }
    }

    fn mul(&self, x: &[f64], y: &mut [f64]) {
        for (r, out) in y.iter_mut().enumerate().take(self.n) {
            let mut s = 0.0;
            for k in self.row_ptr[r]..self.row_ptr[r + 1] {
                s += self.vals[k] * x[self.cols[k]];
            }
            *out = s;
        }
    }

    fn diag(&self) -> Vec<f64> {
        (0..self.n)
            .map(|r| {
                (self.row_ptr[r]..self.row_ptr[r + 1])
                    .find(|&k| self.cols[k] == r)
                    .map(|k| self.vals[k])
                    .unwrap_or(1.0)
            })
            .collect()
    }
}

/// Preconditioned conjugate gradient for SPD `a x = b`. Returns (x, relative residual).
fn pcg(a: &Csr, b: &[f64], max_iter: usize, tol: f64) -> (Vec<f64>, f64) {
    let n = a.n;
    let inv_d: Vec<f64> = a
        .diag()
        .iter()
        .map(|&d| if d.abs() > 1e-300 { 1.0 / d } else { 1.0 })
        .collect();
    let mut x = vec![0.0; n];
    let mut r = b.to_vec();
    let bnorm = b.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-300);
    let mut z: Vec<f64> = r.iter().zip(&inv_d).map(|(r, d)| r * d).collect();
    let mut p = z.clone();
    let mut rz: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
    let mut ap = vec![0.0; n];
    let mut res = 1.0;
    for _ in 0..max_iter {
        res = r.iter().map(|v| v * v).sum::<f64>().sqrt() / bnorm;
        if res < tol {
            break;
        }
        a.mul(&p, &mut ap);
        let pap: f64 = p.iter().zip(&ap).map(|(a, b)| a * b).sum();
        if pap.abs() < 1e-300 {
            break;
        }
        let alpha = rz / pap;
        for i in 0..n {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
        }
        for i in 0..n {
            z[i] = r[i] * inv_d[i];
        }
        let rz2: f64 = r.iter().zip(&z).map(|(a, b)| a * b).sum();
        let beta = rz2 / rz;
        rz = rz2;
        for i in 0..n {
            p[i] = z[i] + beta * p[i];
        }
    }
    (x, res)
}

/// Conformal parameterization of one chart. Returns per-face corner UVs in surface
/// units (the two pinned vertices are placed at their 3D distance), with the
/// orientation of the 3D faces (counter-clockwise, positive signed area).
pub fn lscm(
    mesh: &Mesh,
    topo: &Topology,
    chart: &[FaceId],
) -> ToolResult<BTreeMap<FaceId, Vec<Vec2>>> {
    let cv = chart_vertices(mesh, topo, chart);
    let n = cv.vert.len();
    if n < 3 {
        return Err(ToolError::new(
            ErrorCode::GeometryError,
            "chart has fewer than 3 vertices",
        ));
    }
    let pos: Vec<DVec3> = cv
        .vert
        .iter()
        .map(|&v| mesh.vertex(v).unwrap().as_dvec3())
        .collect();
    // Triangles in chart-vertex indices.
    let mut tris: Vec<[usize; 3]> = Vec::new();
    for &f in chart {
        let face = mesh.face(f).unwrap();
        let pts = mesh.face_points(face);
        for t in mf_core::triangulate::triangulate(&pts) {
            tris.push([
                cv.index[&(f, t[0])],
                cv.index[&(f, t[1])],
                cv.index[&(f, t[2])],
            ]);
        }
    }
    // Pins: two far-apart vertices.
    let far = |from: usize| {
        (0..n)
            .max_by(|&a, &b| {
                pos[a]
                    .distance(pos[from])
                    .total_cmp(&pos[b].distance(pos[from]))
                    .then(b.cmp(&a))
            })
            .unwrap()
    };
    let p0 = far(0);
    let p1 = far(p0);
    let d = pos[p0].distance(pos[p1]);
    if p0 == p1 || d < 1e-9 {
        return Err(ToolError::new(
            ErrorCode::GeometryError,
            "chart is degenerate (all vertices coincide)",
        ));
    }
    let pinned: BTreeMap<usize, DVec2> =
        BTreeMap::from([(p0, DVec2::ZERO), (p1, DVec2::new(d, 0.0))]);
    // Unknown index: vertex k -> (2i, 2i+1) for free vertices.
    let mut col = vec![usize::MAX; n];
    let mut nfree = 0;
    for (k, c) in col.iter_mut().enumerate() {
        if !pinned.contains_key(&k) {
            *c = nfree;
            nfree += 1;
        }
    }
    let nu = nfree * 2;
    let mut ata: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    let mut atb = vec![0.0; nu];
    for t in &tris {
        let (a, b, c) = (pos[t[0]], pos[t[1]], pos[t[2]]);
        let e1 = b - a;
        let e2 = c - a;
        let nrm = e1.cross(e2);
        let area2 = nrm.length();
        if area2 < 1e-14 {
            continue;
        }
        let ex = e1.normalize();
        let ey = nrm.normalize().cross(ex);
        let loc = [
            DVec2::ZERO,
            DVec2::new(e1.length(), 0.0),
            DVec2::new(e2.dot(ex), e2.dot(ey)),
        ];
        // W_k = (x_{k+2} - x_{k+1}) + i (y_{k+2} - y_{k+1})
        let w: [DVec2; 3] = std::array::from_fn(|k| loc[(k + 2) % 3] - loc[(k + 1) % 3]);
        let s = 1.0 / area2.sqrt();
        // Two real rows: Re and Im of sum_k W_k (u_k + i v_k).
        for row in 0..2 {
            let mut entries: Vec<(usize, f64)> = Vec::with_capacity(6);
            let mut rhs = 0.0;
            for k in 0..3 {
                let (wr, wi) = (w[k].x * s, w[k].y * s);
                let (cu, cv_) = if row == 0 { (wr, -wi) } else { (wi, wr) };
                let v = t[k];
                if let Some(p) = pinned.get(&v) {
                    rhs -= cu * p.x + cv_ * p.y;
                } else {
                    entries.push((2 * col[v], cu));
                    entries.push((2 * col[v] + 1, cv_));
                }
            }
            for &(i, ci) in &entries {
                atb[i] += ci * rhs;
                for &(j, cj) in &entries {
                    *ata.entry((i, j)).or_default() += ci * cj;
                }
            }
        }
    }
    let uv: Vec<DVec2> = if nu == 0 {
        pinned.values().copied().collect()
    } else {
        let a = Csr::from_map(nu, &ata);
        let (x, res) = pcg(&a, &atb, 40 * nu + 500, 1e-12);
        if !x.iter().all(|v| v.is_finite()) || res > 1e-4 {
            return Err(ToolError::new(
                ErrorCode::GeometryError,
                format!(
                    "LSCM did not converge on a chart of {} faces (residual {res:.1e})",
                    chart.len()
                ),
            )
            .hint("the chart may be closed or badly shaped; run auto_seams or mark more seams"));
        }
        (0..n)
            .map(|k| match pinned.get(&k) {
                Some(p) => *p,
                None => DVec2::new(x[2 * col[k]], x[2 * col[k] + 1]),
            })
            .collect()
    };
    // Orientation: make the summed signed area positive.
    let signed: f64 = tris
        .iter()
        .map(|t| (uv[t[1]] - uv[t[0]]).perp_dot(uv[t[2]] - uv[t[0]]))
        .sum();
    let flip = signed < 0.0;
    let mut out = BTreeMap::new();
    for &f in chart {
        let nc = mesh.face(f).unwrap().verts.len();
        let c: Vec<Vec2> = (0..nc)
            .map(|i| {
                let p = uv[cv.index[&(f, i)]];
                Vec2::new(p.x as f32, if flip { -p.y } else { p.y } as f32)
            })
            .collect();
        out.insert(f, c);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::charts::{auto_seams, seam_charts};
    use glam::Mat4;
    use mf_core::primitives::{create_cylinder, create_plane, create_sphere};
    use std::collections::BTreeSet;

    fn signed_area(uv: &[Vec2]) -> f32 {
        let n = uv.len();
        (0..n).map(|i| uv[i].perp_dot(uv[(i + 1) % n])).sum::<f32>() * 0.5
    }

    #[test]
    fn flat_grid_is_reproduced_isometrically() {
        let mut m = Mesh::new();
        create_plane(&mut m, Mat4::IDENTITY, [2.0, 1.0], [4, 2]).unwrap();
        let topo = Topology::new(&m);
        let chart = m.face_ids();
        let uv = lscm(&m, &topo, &chart).unwrap();
        for (&f, c) in &uv {
            let a3 = m.face_area(m.face(f).unwrap());
            let a2 = signed_area(c);
            assert!(a2 > 0.0);
            assert!((a2 - a3).abs() < 1e-4, "{a2} vs {a3}");
        }
    }

    #[test]
    fn curved_charts_have_no_flips() {
        for kind in 0..2 {
            let mut m = Mesh::new();
            if kind == 0 {
                create_cylinder(&mut m, Mat4::IDENTITY, 0.5, 2.0, 16, true).unwrap();
            } else {
                create_sphere(&mut m, Mat4::IDENTITY, 1.0, 16, 8).unwrap();
            }
            let faces: BTreeSet<FaceId> = m.face_ids().into_iter().collect();
            for [a, b] in auto_seams(&m, &faces, 60.0) {
                let id = m.edge_id(a, b).unwrap();
                m.edge_mut(id).unwrap().seam = true;
            }
            let topo = Topology::new(&m);
            for chart in seam_charts(&m, &topo, &faces) {
                let uv = lscm(&m, &topo, &chart).unwrap();
                for c in uv.values() {
                    assert!(signed_area(c) > -1e-6, "kind {kind}: flipped face");
                }
            }
        }
    }
}
