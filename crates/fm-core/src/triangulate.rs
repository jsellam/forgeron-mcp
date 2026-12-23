//! Deterministic ear-clipping triangulation of planar-ish polygons (§4.2).

use glam::{Vec2, Vec3};

/// Triangulate a polygon given by its corner positions. Returns corner-index
/// triangles with the polygon's winding. Falls back to a fan for degenerate input.
pub fn triangulate(pts: &[Vec3]) -> Vec<[usize; 3]> {
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    if n == 3 {
        return vec![[0, 1, 2]];
    }
    let normal = crate::mesh::newell(pts);
    if normal.length_squared() < 1e-24 {
        return fan(n);
    }
    let normal = normal.normalize();
    // Orthonormal basis of the face plane, with (u, v, normal) right-handed so a
    // counter-clockwise polygon stays counter-clockwise in 2D.
    let u = normal.any_orthonormal_vector();
    let v = normal.cross(u);
    let p2: Vec<Vec2> = pts.iter().map(|p| Vec2::new(p.dot(u), p.dot(v))).collect();
    if n == 4 {
        return quad(&p2);
    }
    ear_clip(&p2).unwrap_or_else(|| fan(n))
}

fn fan(n: usize) -> Vec<[usize; 3]> {
    (1..n - 1).map(|i| [0, i, i + 1]).collect()
}

fn cross(o: Vec2, a: Vec2, b: Vec2) -> f32 {
    (a - o).perp_dot(b - o)
}

/// Quads: split along the diagonal that keeps both triangles convex (the
/// shorter one if both do), deterministically.
fn quad(p: &[Vec2]) -> Vec<[usize; 3]> {
    let ok02 = cross(p[0], p[1], p[2]) > 0.0 && cross(p[0], p[2], p[3]) > 0.0;
    let ok13 = cross(p[1], p[2], p[3]) > 0.0 && cross(p[1], p[3], p[0]) > 0.0;
    let use13 = match (ok02, ok13) {
        (true, true) => p[1].distance_squared(p[3]) + 1e-9 < p[0].distance_squared(p[2]),
        (false, true) => true,
        _ => false,
    };
    if use13 {
        vec![[1, 2, 3], [1, 3, 0]]
    } else {
        vec![[0, 1, 2], [0, 2, 3]]
    }
}

fn ear_clip(p: &[Vec2]) -> Option<Vec<[usize; 3]>> {
    let n = p.len();
    let mut idx: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    let mut guard = 0;
    while idx.len() > 3 {
        guard += 1;
        if guard > n * n {
            return None;
        }
        let m = idx.len();
        let mut clipped = false;
        for k in 0..m {
            let (ia, ib, ic) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
            let (a, b, c) = (p[ia], p[ib], p[ic]);
            if cross(a, b, c) <= 1e-12 {
                continue; // reflex or degenerate corner
            }
            let inside = idx.iter().any(|&j| {
                if j == ia || j == ib || j == ic {
                    return false;
                }
                let q = p[j];
                cross(a, b, q) >= 0.0 && cross(b, c, q) >= 0.0 && cross(c, a, q) >= 0.0
            });
            if inside {
                continue;
            }
            out.push([ia, ib, ic]);
            idx.remove(k);
            clipped = true;
            break;
        }
        if !clipped {
            return None;
        }
    }
    out.push([idx[0], idx[1], idx[2]]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concave_l_shape() {
        let pts: Vec<Vec3> = [(0., 0.), (2., 0.), (2., 1.), (1., 1.), (1., 2.), (0., 2.)]
            .iter()
            .map(|&(x, y)| Vec3::new(x, y, 0.0))
            .collect();
        let tris = triangulate(&pts);
        assert_eq!(tris.len(), 4);
        let area: f32 = tris
            .iter()
            .map(|t| (pts[t[1]] - pts[t[0]]).cross(pts[t[2]] - pts[t[0]]).z * 0.5)
            .sum();
        assert!((area - 3.0).abs() < 1e-5, "area {area}");
    }

    #[test]
    fn deterministic() {
        let pts: Vec<Vec3> = (0..7)
            .map(|i| {
                let a = i as f32 / 7.0 * std::f32::consts::TAU;
                Vec3::new(a.cos(), 0.0, -a.sin())
            })
            .collect();
        assert_eq!(triangulate(&pts), triangulate(&pts));
    }
}
