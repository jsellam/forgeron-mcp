//! Packing UV islands of several meshes into one [0, 1] atlas.
//!
//! Every island is first rescaled so that its UV area equals its surface area (in world
//! meters, using each mesh's world scale), so the whole atlas has one texel density, times
//! the weight of each mesh.
//! Islands are rotated to their minimal bounding rectangle (if allowed), then shelf-packed;
//! the largest scale that fits is found by bisection, or `texel_density` fixes it.

use crate::project::signed_area;
use glam::{Mat2, Vec2};
use mf_core::selector::uv_islands;
use mf_core::{ErrorCode, FaceId, Mesh, ToolError, ToolResult};

#[derive(Debug, Clone, Copy)]
pub struct PackOptions {
    /// Gap between islands, in pixels at `resolution`.
    pub margin_px: u32,
    pub resolution: u32,
    /// Fixed texel density in pixels per meter (at `resolution`); otherwise the largest that fits.
    pub texel_density: Option<f32>,
    pub allow_rotation: bool,
}

impl Default for PackOptions {
    fn default() -> Self {
        PackOptions {
            margin_px: 4,
            resolution: 512,
            texel_density: None,
            allow_rotation: true,
        }
    }
}

pub struct PackInput<'a> {
    pub mesh: &'a mut Mesh,
    /// World size factor of the mesh (cube root of the determinant of its node's world matrix).
    pub scale: f32,
    /// Texel density of this mesh relative to the others (1 = same).
    pub weight: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct PackResult {
    pub islands: usize,
    /// Texel density obtained (at weight 1), in pixels per meter at the given resolution.
    pub px_per_m: f32,
}

struct Island {
    mesh: usize,
    faces: Vec<FaceId>,
    /// Metric normalization factor.
    k: f32,
    rot: Mat2,
    min: Vec2,
    size: Vec2,
}

fn hull(mut pts: Vec<Vec2>) -> Vec<Vec2> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup_by(|a, b| a.distance(*b) < 1e-9);
    if pts.len() < 3 {
        return pts;
    }
    let mut lower: Vec<Vec2> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2
            && (lower[lower.len() - 1] - lower[lower.len() - 2])
                .perp_dot(p - lower[lower.len() - 2])
                <= 0.0
        {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Vec2> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2
            && (upper[upper.len() - 1] - upper[upper.len() - 2])
                .perp_dot(p - upper[upper.len() - 2])
                <= 0.0
        {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn bounds(pts: &[Vec2], rot: Mat2) -> (Vec2, Vec2) {
    let mut lo = Vec2::splat(f32::INFINITY);
    let mut hi = Vec2::splat(f32::NEG_INFINITY);
    for &p in pts {
        let q = rot * p;
        lo = lo.min(q);
        hi = hi.max(q);
    }
    (lo, hi)
}

/// Shelf placement of rectangles (already scaled) in the unit square. Returns offsets or None.
fn shelf(sizes: &[Vec2], order: &[usize], m: f32) -> Option<Vec<Vec2>> {
    let mut out = vec![Vec2::ZERO; sizes.len()];
    let (lo, hi) = (m * 0.5, 1.0 - m * 0.5);
    let (mut x, mut y, mut shelf_h) = (lo, lo, 0.0f32);
    for &i in order {
        let s = sizes[i];
        if x + s.x > hi && x > lo {
            y += shelf_h + m;
            x = lo;
            shelf_h = 0.0;
        }
        if x + s.x > hi {
            return None;
        }
        out[i] = Vec2::new(x, y);
        x += s.x + m;
        shelf_h = shelf_h.max(s.y);
    }
    (y + shelf_h <= hi).then_some(out)
}

/// Pack all UV islands of the inputs into [0, 1]. Faces without UVs are left alone.
pub fn pack(inputs: &mut [PackInput], opts: &PackOptions) -> ToolResult<PackResult> {
    if !(16..=8192).contains(&opts.resolution) {
        return Err(ToolError::invalid("resolution must be between 16 and 8192"));
    }
    let mut islands: Vec<Island> = Vec::new();
    for (mi, inp) in inputs.iter().enumerate() {
        let mesh = &*inp.mesh;
        for set in uv_islands(mesh) {
            let faces: Vec<FaceId> = set.into_iter().collect();
            let mut pts = Vec::new();
            let (mut a2, mut a3) = (0.0f32, 0.0f32);
            for &f in &faces {
                let face = mesh.face(f).unwrap();
                let uv = face.uvs.as_ref().unwrap();
                pts.extend_from_slice(uv);
                a2 += signed_area(uv).abs();
                a3 += mesh.face_area(face) * inp.scale * inp.scale;
            }
            let k = inp.weight
                * if a2 > 1e-14 && a3 > 1e-14 {
                    (a3 / a2).sqrt()
                } else {
                    1.0
                };
            let pts: Vec<Vec2> = pts.iter().map(|p| *p * k).collect();
            let mut rot = Mat2::IDENTITY;
            if opts.allow_rotation {
                let h = hull(pts.clone());
                let mut best = f32::INFINITY;
                for i in 0..h.len() {
                    let e = h[(i + 1) % h.len()] - h[i];
                    if e.length() < 1e-9 {
                        continue;
                    }
                    let ang = -e.y.atan2(e.x);
                    let r = Mat2::from_angle(ang);
                    let (lo, hi) = bounds(&h, r);
                    let area = (hi - lo).x * (hi - lo).y;
                    if area < best - 1e-9 {
                        best = area;
                        rot = r;
                    }
                }
                let (lo, hi) = bounds(&pts, rot);
                if (hi - lo).y > (hi - lo).x {
                    rot = Mat2::from_angle(std::f32::consts::FRAC_PI_2) * rot;
                }
            }
            let (lo, hi) = bounds(&pts, rot);
            islands.push(Island {
                mesh: mi,
                faces,
                k,
                rot,
                min: lo,
                size: (hi - lo).max(Vec2::splat(1e-6)),
            });
        }
    }
    if islands.is_empty() {
        return Err(
            ToolError::new(ErrorCode::MissingUvs, "nothing to pack: no face has UVs")
                .hint("call unwrap first"),
        );
    }
    let m = opts.margin_px as f32 / opts.resolution as f32;
    let mut order: Vec<usize> = (0..islands.len()).collect();
    order.sort_by(|&a, &b| {
        let (ia, ib) = (&islands[a], &islands[b]);
        ib.size
            .y
            .total_cmp(&ia.size.y)
            .then(ib.size.x.total_cmp(&ia.size.x))
            .then((ia.mesh, ia.faces[0]).cmp(&(ib.mesh, ib.faces[0])))
    });
    let try_scale = |s: f32| {
        let sizes: Vec<Vec2> = islands.iter().map(|i| i.size * s).collect();
        shelf(&sizes, &order, m)
    };
    let max_side = islands
        .iter()
        .map(|i| i.size.max_element())
        .fold(0.0f32, f32::max);
    let (scale, offsets) = match opts.texel_density {
        Some(td) => {
            if !(td.is_finite() && td > 0.0) {
                return Err(ToolError::invalid(
                    "texel_density must be a positive number of pixels per meter",
                ));
            }
            let s = td / opts.resolution as f32;
            match try_scale(s) {
                Some(o) => (s, o),
                None => {
                    let fit = bisect(&try_scale, max_side, m);
                    return Err(ToolError::new(
                        ErrorCode::TooLarge,
                        format!(
                            "islands at {td} px/m do not fit in a {r}x{r} atlas",
                            r = opts.resolution
                        ),
                    )
                    .hint(format!(
                        "use texel_density <= {:.0}, or a larger resolution",
                        fit.map(|f| f.0 * opts.resolution as f32)
                            .unwrap_or(0.0)
                            .floor()
                    )));
                }
            }
        }
        None => bisect(&try_scale, max_side, m).ok_or_else(|| {
            ToolError::new(
                ErrorCode::TooLarge,
                format!(
                    "{} islands do not fit with a {}-pixel margin",
                    islands.len(),
                    opts.margin_px
                ),
            )
            .hint("lower margin_px or raise resolution")
        })?,
    };
    for (i, isl) in islands.iter().enumerate() {
        let mesh = &mut *inputs[isl.mesh].mesh;
        for &f in &isl.faces {
            let face = mesh.face_mut(f).unwrap();
            if let Some(uv) = face.uvs.as_mut() {
                for p in uv.iter_mut() {
                    *p = offsets[i] + (isl.rot * (*p * isl.k) - isl.min) * scale;
                }
            }
        }
    }
    Ok(PackResult {
        islands: islands.len(),
        px_per_m: scale * opts.resolution as f32,
    })
}

/// Largest scale for which `try_scale` succeeds.
fn bisect(
    try_scale: &dyn Fn(f32) -> Option<Vec<Vec2>>,
    max_side: f32,
    m: f32,
) -> Option<(f32, Vec<Vec2>)> {
    let mut hi = (1.0 - m).max(0.0) / max_side.max(1e-9);
    let mut lo = 0.0f32;
    let mut best = None;
    if let Some(o) = try_scale(hi) {
        return Some((hi, o));
    }
    for _ in 0..48 {
        let mid = 0.5 * (lo + hi);
        match try_scale(mid) {
            Some(o) => {
                lo = mid;
                best = Some((mid, o));
            }
            None => hi = mid,
        }
    }
    best
}
