//! Face frames and placement patterns: coordinates on a face, for putting parts
//! on surfaces.
//!
//! The frame is like an orthographic view of the face: `n` points out of the
//! face, `v` is "up" on the face (world +Y projected on it; for horizontal faces
//! −Z on top faces and +Z on bottom faces, as in the top and bottom views) and
//! `u = v × n` points to the right.

use crate::error::{ToolError, ToolResult};
use crate::mesh::{FaceId, Mesh};
use glam::{Mat3, Mat4, Vec2, Vec3};

/// A face's frame, in the space of the matrix given to [`face_frame`].
#[derive(Debug, Clone, PartialEq)]
pub struct FaceFrame {
    pub face: FaceId,
    /// Center of the face's bounds in (u, v), on the face plane.
    pub origin: Vec3,
    pub u: Vec3,
    pub v: Vec3,
    pub n: Vec3,
    /// Extent along u and v.
    pub size: Vec2,
    /// The face's corners in (u, v), relative to `origin`.
    pub corners: Vec<Vec2>,
}

impl FaceFrame {
    pub fn point(&self, uv: Vec2) -> Vec3 {
        self.origin + self.u * uv.x + self.v * uv.y
    }

    /// Rotation-translation placing local X→u, Y→v, Z→n at `uv`, lifted by `h` along n.
    pub fn placement(&self, uv: Vec2, h: f32, spin_deg: f32) -> Mat4 {
        let (s, c) = spin_deg.to_radians().sin_cos();
        let u = self.u * c + self.v * s;
        let v = self.v * c - self.u * s;
        Mat4::from_cols(
            u.extend(0.0),
            v.extend(0.0),
            self.n.extend(0.0),
            (self.point(uv) + self.n * h).extend(1.0),
        )
    }
}

/// Frame of face `f` with its points mapped by `xf` (e.g. the node's world matrix).
pub fn face_frame(mesh: &Mesh, f: FaceId, xf: Mat4) -> ToolResult<FaceFrame> {
    let face = mesh.get_face(f)?;
    let pts: Vec<Vec3> = mesh
        .face_points(face)
        .iter()
        .map(|&p| xf.transform_point3(p))
        .collect();
    let mut n = crate::mesh::newell(&pts).normalize_or_zero();
    if Mat3::from_mat4(xf).determinant() < 0.0 {
        n = -n;
    }
    if n == Vec3::ZERO {
        return Err(ToolError::new(
            crate::ErrorCode::GeometryError,
            format!("face {f} is degenerate (no area)"),
        ));
    }
    let v = if n.y.abs() > 0.999 {
        let w = if n.y > 0.0 { -Vec3::Z } else { Vec3::Z };
        (w - n * n.dot(w)).normalize()
    } else {
        (Vec3::Y - n * n.y).normalize()
    };
    let u = v.cross(n);
    let c = pts.iter().copied().sum::<Vec3>() / pts.len() as f32;
    let flat: Vec<Vec2> = pts
        .iter()
        .map(|p| Vec2::new((*p - c).dot(u), (*p - c).dot(v)))
        .collect();
    let (lo, hi) = flat
        .iter()
        .fold((Vec2::MAX, Vec2::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
    let mid = (lo + hi) * 0.5;
    Ok(FaceFrame {
        face: f,
        origin: c + u * mid.x + v * mid.y,
        u,
        v,
        n,
        size: hi - lo,
        corners: flat.iter().map(|p| *p - mid).collect(),
    })
}

/// Where on a face a placement goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Anchor {
    #[default]
    Center,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Anchor {
    /// (-1, 0, 1) along u and v.
    fn signs(self) -> (f32, f32) {
        match self {
            Anchor::Center => (0.0, 0.0),
            Anchor::Top => (0.0, 1.0),
            Anchor::Bottom => (0.0, -1.0),
            Anchor::Left => (-1.0, 0.0),
            Anchor::Right => (1.0, 0.0),
            Anchor::TopLeft => (-1.0, 1.0),
            Anchor::TopRight => (1.0, 1.0),
            Anchor::BottomLeft => (-1.0, -1.0),
            Anchor::BottomRight => (1.0, -1.0),
        }
    }
}

/// Several placements on one face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pattern {
    Single,
    /// One per (convex) corner of the face.
    Corners,
    /// `nu × nv` evenly spaced.
    Grid(u32, u32),
    /// `n` along u, at the anchor's height.
    Row(u32),
    /// `n` along v, at the anchor's horizontal position.
    Column(u32),
    /// Along the face's outline, about `spacing` apart (corners included).
    Perimeter(f32),
}

/// Placement points in (u, v). `half` is the part's half extent along u and v;
/// `margin` is the free space kept between the part and the face's border.
pub fn pattern_points(
    fr: &FaceFrame,
    pattern: Pattern,
    anchor: Anchor,
    at: Vec2,
    margin: f32,
    half: Vec2,
) -> ToolResult<Vec<Vec2>> {
    let d = Vec2::splat(margin) + half;
    let lo = -fr.size * 0.5 + d;
    let hi = fr.size * 0.5 - d;
    let too_small = || {
        ToolError::invalid(format!(
            "face {} ({:.3} x {:.3} m) is too small for this part with margin {margin}",
            fr.face, fr.size.x, fr.size.y
        ))
        .hint("use a smaller part, a smaller margin, or another face (see face_frame for sizes)")
    };
    let span = |lo: f32, hi: f32, n: u32| -> ToolResult<Vec<f32>> {
        if n == 0 || n > 256 {
            return Err(ToolError::invalid(
                "pattern counts must be between 1 and 256",
            ));
        }
        if n == 1 {
            return Ok(vec![(lo + hi) * 0.5]);
        }
        if hi < lo - 1e-6 {
            return Err(too_small());
        }
        Ok((0..n)
            .map(|i| lo + (hi - lo) * i as f32 / (n - 1) as f32)
            .collect())
    };
    let (su, sv) = anchor.signs();
    let pick = |s: f32, lo: f32, hi: f32| match s {
        x if x < 0.0 => lo,
        x if x > 0.0 => hi,
        _ => 0.0,
    };
    let base = Vec2::new(pick(su, lo.x, hi.x), pick(sv, lo.y, hi.y));
    if (su != 0.0 && hi.x < lo.x - 1e-6) || (sv != 0.0 && hi.y < lo.y - 1e-6) {
        return Err(too_small());
    }
    let pts = match pattern {
        Pattern::Single => vec![base],
        Pattern::Row(n) => span(lo.x, hi.x, n)?
            .into_iter()
            .map(|x| Vec2::new(x, base.y))
            .collect(),
        Pattern::Column(n) => span(lo.y, hi.y, n)?
            .into_iter()
            .map(|y| Vec2::new(base.x, y))
            .collect(),
        Pattern::Grid(nu, nv) => {
            let (us, vs) = (span(lo.x, hi.x, nu)?, span(lo.y, hi.y, nv)?);
            vs.iter()
                .rev()
                .flat_map(|&y| us.iter().map(move |&x| Vec2::new(x, y)))
                .collect()
        }
        Pattern::Corners => inset_corners(fr, margin + half.max_element()).ok_or_else(too_small)?,
        Pattern::Perimeter(spacing) => {
            if !(spacing.is_finite() && spacing > 0.0) {
                return Err(ToolError::invalid("perimeter spacing must be positive"));
            }
            let c = inset_corners(fr, margin + half.max_element()).ok_or_else(too_small)?;
            let mut out = Vec::new();
            for i in 0..c.len() {
                let (a, b) = (c[i], c[(i + 1) % c.len()]);
                let k = ((a.distance(b) / spacing).round() as usize).max(1);
                for j in 0..k {
                    out.push(a.lerp(b, j as f32 / k as f32));
                }
            }
            if out.len() > 4096 {
                return Err(ToolError::invalid(
                    "perimeter spacing is too small (over 4096 parts)",
                ));
            }
            out
        }
    };
    Ok(pts.into_iter().map(|p| p + at).collect())
}

/// Convex corners of the face moved inward so they are `dist` from both
/// adjacent sides. Nearly straight corners are skipped. None if the inset
/// polygon folds over (face too small).
fn inset_corners(fr: &FaceFrame, dist: f32) -> Option<Vec<Vec2>> {
    let c = &fr.corners;
    let n = c.len();
    // counter-clockwise in (u, v) since u = v × n
    let mut out = Vec::new();
    for i in 0..n {
        let (p, a, b) = (c[i], c[(i + n - 1) % n], c[(i + 1) % n]);
        let (d1, d2) = ((a - p).normalize_or_zero(), (b - p).normalize_or_zero());
        let cross = d2.perp_dot(d1);
        let sin = cross.abs();
        if sin < 0.05 || cross < 0.0 {
            continue; // straight or concave corner
        }
        out.push(p + (d1 + d2) * (dist / sin));
    }
    if out.len() < 3 {
        return None;
    }
    // Folded when the inset polygon's orientation flips or its corners leave the face.
    let area: f32 = (0..out.len())
        .map(|i| out[i].perp_dot(out[(i + 1) % out.len()]))
        .sum();
    let orig: f32 = (0..n).map(|i| c[i].perp_dot(c[(i + 1) % n])).sum();
    if area <= 0.0 || area.signum() != orig.signum() || !out.iter().all(|p| point_in_polygon(*p, c))
    {
        return None;
    }
    Some(out)
}

/// Even-odd point-in-polygon test (2D).
pub fn point_in_polygon(p: Vec2, poly: &[Vec2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::create_box;

    fn boxy() -> (Mesh, crate::primitives::Roles) {
        let mut m = Mesh::new();
        let r = create_box(&mut m, Mat4::IDENTITY, [2.0, 1.0, 4.0], [1, 1, 1]).unwrap();
        (m, r)
    }

    #[test]
    fn frames_match_the_views() {
        let (m, r) = boxy();
        let f = face_frame(&m, r["front"][0], Mat4::IDENTITY).unwrap();
        assert!((f.u - Vec3::X).length() < 1e-5 && (f.v - Vec3::Y).length() < 1e-5);
        assert!((f.size - Vec2::new(2.0, 1.0)).length() < 1e-5);
        assert!((f.origin - Vec3::new(0.0, 0.0, 2.0)).length() < 1e-5);
        let t = face_frame(&m, r["top"][0], Mat4::IDENTITY).unwrap();
        assert!((t.u - Vec3::X).length() < 1e-5 && (t.v + Vec3::Z).length() < 1e-5);
        let rt = face_frame(&m, r["right"][0], Mat4::IDENTITY).unwrap();
        assert!(
            (rt.u + Vec3::Z).length() < 1e-5,
            "right view: -Z to the right"
        );
        assert!((rt.size - Vec2::new(4.0, 1.0)).length() < 1e-5);
        // the placement matrix is a proper rotation (right-handed)
        assert!(Mat3::from_mat4(rt.placement(Vec2::ZERO, 0.0, 30.0)).determinant() > 0.99);
    }

    #[test]
    fn patterns() {
        let (m, r) = boxy();
        let f = face_frame(&m, r["front"][0], Mat4::IDENTITY).unwrap();
        let h = Vec2::splat(0.05);
        let c = pattern_points(&f, Pattern::Corners, Anchor::Center, Vec2::ZERO, 0.05, h).unwrap();
        assert_eq!(c.len(), 4);
        for p in &c {
            assert!(
                (p.x.abs() - 0.9).abs() < 1e-5 && (p.y.abs() - 0.4).abs() < 1e-5,
                "{p}"
            );
        }
        let tl = pattern_points(&f, Pattern::Single, Anchor::TopLeft, Vec2::ZERO, 0.0, h).unwrap();
        assert!((tl[0] - Vec2::new(-0.95, 0.45)).length() < 1e-5);
        let row = pattern_points(&f, Pattern::Row(3), Anchor::Bottom, Vec2::ZERO, 0.0, h).unwrap();
        assert_eq!(
            row,
            vec![
                Vec2::new(-0.95, -0.45),
                Vec2::new(0.0, -0.45),
                Vec2::new(0.95, -0.45)
            ]
        );
        let g =
            pattern_points(&f, Pattern::Grid(2, 2), Anchor::Center, Vec2::ZERO, 0.0, h).unwrap();
        assert_eq!(g.len(), 4);
        let per = pattern_points(
            &f,
            Pattern::Perimeter(0.3),
            Anchor::Center,
            Vec2::ZERO,
            0.0,
            h,
        )
        .unwrap();
        assert!(per.len() > 12);
        assert!(pattern_points(&f, Pattern::Corners, Anchor::Center, Vec2::ZERO, 0.6, h).is_err());
    }
}
