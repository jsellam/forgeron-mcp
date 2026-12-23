//! Finding the camera of a reference picture: the yaw, pitch and field of view whose
//! silhouette of the model overlaps the picture's best. Silhouettes are compared as in the
//! reference comparison (bounding boxes aligned on their centers and heights), so the
//! position and size of the subject in the picture do not matter.

use crate::{Camera, camera_setup};
use glam::{Vec2, Vec3};
use rayon::prelude::*;

/// Triangles of the scene in world space.
#[derive(Debug, Clone, Default)]
pub struct Solid {
    pub points: Vec<Vec3>,
    pub tris: Vec<[u32; 3]>,
}

/// A camera found by [`fit_camera`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub camera: Camera,
    /// Overlap of the two silhouettes (intersection over union, 0-1).
    pub iou: f32,
}

/// The reference silhouette, cropped and resampled: `rows` pixels high, with room on both
/// sides for a model wider than the reference.
struct Target {
    w: usize,
    rows: usize,
    mask: Vec<bool>,
    area: u32,
    /// Size of the picture (the default camera distance depends on its aspect).
    image: (u32, u32),
}

impl Target {
    fn new(mask: &[bool], w: u32, h: u32, rows: usize) -> Option<Target> {
        let on = |x: u32, y: u32| mask[(y * w + x) as usize];
        let ys: Vec<u32> = (0..h).filter(|&y| (0..w).any(|x| on(x, y))).collect();
        let xs: Vec<u32> = (0..w).filter(|&x| (0..h).any(|y| on(x, y))).collect();
        let (y0, y1) = (*ys.first()?, ys.last()? + 1);
        let (x0, x1) = (*xs.first()?, xs.last()? + 1);
        let step = (y1 - y0) as f32 / rows as f32;
        let width = (((x1 - x0) as f32 / step).ceil() as usize * 2).max(rows);
        let cx = (x0 + x1) as f32 * 0.5;
        let mut out = vec![false; width * rows];
        for r in 0..rows {
            let y = y0 as f32 + (r as f32 + 0.5) * step;
            for c in 0..width {
                let x = cx + (c as f32 + 0.5 - width as f32 * 0.5) * step;
                out[r * width + c] = x >= 0.0 && x < w as f32 && on(x as u32, y as u32);
            }
        }
        Some(Target {
            w: width,
            rows,
            area: out.iter().filter(|&&b| b).count() as u32,
            mask: out,
            image: (w, h),
        })
    }

    /// IoU with the model seen by a camera.
    fn iou(&self, solid: &Solid, bounds: (Vec3, Vec3), cam: &Camera) -> f32 {
        let s = camera_setup(cam, &solid.points, bounds, self.image.0, self.image.1);
        let near = s.distance * 0.01;
        let proj: Vec<Option<Vec2>> = solid
            .points
            .iter()
            .map(|p| {
                let d = *p - s.eye;
                let z = d.dot(s.fwd);
                (z > near).then(|| Vec2::new(d.dot(s.right), -d.dot(s.up)) / z)
            })
            .collect();
        let (mut lo, mut hi) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        for p in proj.iter().flatten() {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        let k = self.rows as f32 / (hi.y - lo.y);
        if !k.is_finite() {
            return 0.0;
        }
        let c = (lo + hi) * 0.5;
        let half = Vec2::new(self.w as f32, self.rows as f32) * 0.5;
        let mut model = vec![false; self.w * self.rows];
        for t in &solid.tris {
            let [Some(a), Some(b), Some(d)] = t.map(|i| proj[i as usize]) else {
                continue;
            };
            fill(
                &mut model,
                self.w,
                self.rows,
                [a, b, d].map(|p| (p - c) * k + half),
            );
        }
        let (mut inter, mut area) = (0u32, 0u32);
        for (m, r) in model.iter().zip(&self.mask) {
            area += *m as u32;
            inter += (*m && *r) as u32;
        }
        // The part of the model outside the grid still counts as extra.
        let outside = ((hi.x - lo.x) * k - self.w as f32).max(0.0) * self.rows as f32 * 0.5;
        inter as f32 / ((area + self.area - inter) as f32 + outside).max(1.0)
    }
}

/// Mark the pixels whose center is inside a triangle.
fn fill(out: &mut [bool], w: usize, h: usize, t: [Vec2; 3]) {
    let (lo, hi) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
    let y0 = (lo.y - 0.5).ceil().max(0.0) as usize;
    let y1 = ((hi.y - 0.5).floor() + 1.0).clamp(0.0, h as f32) as usize;
    for y in y0..y1 {
        let yc = y as f32 + 0.5;
        // Span of the scanline inside the triangle.
        let (mut xa, mut xb) = (f32::INFINITY, f32::NEG_INFINITY);
        for i in 0..3 {
            let (p, q) = (t[i], t[(i + 1) % 3]);
            if (p.y <= yc) != (q.y <= yc) {
                let x = p.x + (yc - p.y) / (q.y - p.y) * (q.x - p.x);
                xa = xa.min(x);
                xb = xb.max(x);
            }
        }
        if xa > xb {
            continue;
        }
        let x0 = (xa - 0.5).ceil().max(0.0) as usize;
        let x1 = ((xb - 0.5).floor() + 1.0).clamp(0.0, w as f32) as usize;
        if x0 < x1 {
            out[y * w + x0..y * w + x1].fill(true);
        }
    }
}

fn wrap(yaw: f32) -> f32 {
    let y = (yaw + 180.0).rem_euclid(360.0) - 180.0;
    if y == -180.0 { 180.0 } else { y }
}

/// Degrees between two yaws.
pub fn yaw_distance(a: f32, b: f32) -> f32 {
    wrap(a - b).abs()
}

/// Ranges searched around a camera given as a starting point.
const NEAR_YAW: f32 = 40.0;
const NEAR_PITCH: f32 = 25.0;

/// Find the cameras that explain a reference silhouette, best first: clearly different
/// points of view (a symmetric object looks the same from several sides). `base` gives the
/// target, distance and zoom. With `around_base`, only cameras close to `base` are searched.
/// `mask` is the picture's foreground, `w × h`. Empty when there is nothing to compare.
pub fn fit_camera(
    solid: &Solid,
    bounds: (Vec3, Vec3),
    mask: &[bool],
    (w, h): (u32, u32),
    base: Camera,
    around_base: bool,
) -> Vec<Fit> {
    let (Some(coarse), Some(fine)) = (Target::new(mask, w, h, 72), Target::new(mask, w, h, 200))
    else {
        return Vec::new();
    };
    if solid.tris.is_empty() {
        return Vec::new();
    }
    let at = |yaw: f32, pitch: f32, fov: f32| Camera {
        yaw_deg: wrap(yaw),
        pitch_deg: pitch,
        fov_deg: fov,
        ..base
    };
    let allowed = |c: &Camera| {
        (8.0..=90.0).contains(&c.fov_deg)
            && if around_base {
                yaw_distance(c.yaw_deg, base.yaw_deg) <= NEAR_YAW
                    && (c.pitch_deg - base.pitch_deg).abs() <= NEAR_PITCH
                    && c.pitch_deg.abs() <= 89.0
            } else {
                (-60.0..=85.0).contains(&c.pitch_deg)
            }
    };
    // Barely visible effects (the lens, mostly) are settled by what is usual in pictures:
    // a normal lens, the front of the subject, seen from above.
    let score = |t: &Target, c: &Camera| {
        t.iou(solid, bounds, c)
            - 0.0002 * (c.fov_deg - 35.0).abs()
            - if yaw_distance(c.yaw_deg, 0.0) > 91.0 {
                0.004
            } else {
                0.0
            }
            - if c.pitch_deg < 0.0 { 0.002 } else { 0.0 }
    };
    let mut grid = Vec::new();
    if around_base {
        for y in -2..=2 {
            for p in -2..=2 {
                grid.push(at(
                    base.yaw_deg + y as f32 * 15.0,
                    base.pitch_deg + p as f32 * 10.0,
                    base.fov_deg,
                ));
            }
        }
        grid.retain(allowed);
        grid.push(base);
    } else {
        for y in 0..24 {
            for p in [-25.0, -10.0, 5.0, 20.0, 40.0, 65.0] {
                grid.push(at(y as f32 * 15.0, p, 35.0));
            }
        }
    }
    let mut found: Vec<(f32, Camera)> = grid.par_iter().map(|c| (score(&coarse, c), *c)).collect();
    let apart = |a: &Camera, b: &Camera, yaw: f32, pitch: f32| {
        yaw_distance(a.yaw_deg, b.yaw_deg) >= yaw || (a.pitch_deg - b.pitch_deg).abs() >= pitch
    };
    let distinct = |mut v: Vec<(f32, Camera)>, yaw: f32, pitch: f32, max: usize| {
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out: Vec<(f32, Camera)> = Vec::new();
        for x in v {
            if out.len() < max && out.iter().all(|o| apart(&o.1, &x.1, yaw, pitch)) {
                out.push(x);
            }
        }
        out
    };
    // Pattern search: step along each angle, halving the steps when nothing improves.
    let refine = |t: &Target, start: Camera, mut step: [f32; 3], end: f32| {
        let mut best = (score(t, &start), start);
        while step[0] >= end {
            let mut moved = false;
            for k in 0..3 {
                for sign in [1.0, -1.0] {
                    let mut d = [0.0; 3];
                    d[k] = step[k] * sign;
                    let b = best.1;
                    let c = at(b.yaw_deg + d[0], b.pitch_deg + d[1], b.fov_deg + d[2]);
                    if !allowed(&c) {
                        continue;
                    }
                    let s = score(t, &c);
                    if s > best.0 + 1e-6 {
                        best = (s, c);
                        moved = true;
                        break;
                    }
                }
            }
            if !moved {
                step = step.map(|s| s * 0.5);
            }
        }
        best
    };
    found = distinct(found, 25.0, 18.0, 10)
        .par_iter()
        .map(|(_, c)| refine(&coarse, *c, [8.0, 8.0, 8.0], 1.0))
        .collect();
    found = distinct(found, 10.0, 10.0, 4)
        .par_iter()
        .map(|(_, c)| refine(&fine, *c, [2.0, 2.0, 4.0], 0.25))
        .collect();
    distinct(found, 10.0, 10.0, 4)
        .into_iter()
        .map(|(_, c)| Fit {
            camera: c,
            iou: fine.iou(solid, bounds, &c),
        })
        .collect()
}
