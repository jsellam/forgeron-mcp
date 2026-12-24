//! Procedural generators: noise, color ramps and patterns.

use crate::color::{ramp, shift};
use fm_scene::paint::{PaintKind, PatternKind, Rgba};
use glam::{Vec2, Vec3};

pub(crate) fn hash3(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ (z as u32).wrapping_mul(0xcb1a_b31f)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0x00ff_ffff) as f32 / 0x00ff_ffff as f32
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Value noise in [0, 1] at `p` (unit feature size).
fn value_noise(p: Vec3, seed: u32) -> f32 {
    let i = p.floor();
    let f = p - i;
    let (x, y, z) = (i.x as i32, i.y as i32, i.z as i32);
    let (u, v, w) = (smooth(f.x), smooth(f.y), smooth(f.z));
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c = |dx, dy, dz| hash3(x + dx, y + dy, z + dz, seed);
    lerp(
        lerp(
            lerp(c(0, 0, 0), c(1, 0, 0), u),
            lerp(c(0, 1, 0), c(1, 1, 0), u),
            v,
        ),
        lerp(
            lerp(c(0, 0, 1), c(1, 0, 1), u),
            lerp(c(0, 1, 1), c(1, 1, 1), u),
            v,
        ),
        w,
    )
}

/// Three octaves of value noise, in [0, 1].
pub fn fbm(p: Vec3, seed: u32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut freq = 1.0;
    let mut norm = 0.0;
    for o in 0..3 {
        sum += amp * value_noise(p * freq, seed.wrapping_add(o * 1013));
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    sum / norm
}

/// Noise mapped through color stops at `q` (in the op's space): feature size `scale`
/// meters, multiplied per axis by `stretch`, domain-warped by `warp` (0-1).
pub fn ramp_color(
    colors: &[Rgba],
    scale: f32,
    stretch: Vec3,
    warp: f32,
    seed: u32,
    q: Vec3,
) -> Rgba {
    let t = ((ramp_noise(scale, stretch, warp, seed, q) - 0.5) * 2.2 + 0.5).clamp(0.0, 1.0);
    ramp(colors, t)
}

/// The noise that [`ramp_color`] maps through its colors, in [0, 1].
pub(crate) fn ramp_noise(scale: f32, stretch: Vec3, warp: f32, seed: u32, q: Vec3) -> f32 {
    let mut p = q / (stretch * scale).max(Vec3::splat(1e-4));
    if warp > 0.0 {
        let w = Vec3::new(
            fbm(p, seed.wrapping_add(101)),
            fbm(p, seed.wrapping_add(211)),
            fbm(p, seed.wrapping_add(307)),
        );
        p += (w * 2.0 - Vec3::ONE) * warp;
    }
    fbm(p, seed)
}

/// 2D pattern coordinates: the plane of `n`'s dominant axis, with u the plane axis
/// closest to `axis`.
fn project(q: Vec3, n: Vec3, axis: Vec3) -> Vec2 {
    let a = n.abs();
    let (mut u, mut v) = if a.x >= a.y && a.x >= a.z {
        (Vec3::Z, Vec3::Y)
    } else if a.y >= a.z {
        (Vec3::X, Vec3::Z)
    } else {
        (Vec3::X, Vec3::Y)
    };
    if axis.dot(u).abs() < axis.dot(v).abs() {
        std::mem::swap(&mut u, &mut v);
    }
    Vec2::new(q.dot(u), q.dot(v))
}

/// Noise inside the cells of a pattern of seed `seed` at [`Cell::grain_p`], in [-1, 1].
pub(crate) fn grain_noise(p: Vec3, seed: u32) -> f32 {
    fbm(p, seed.wrapping_add(5)) * 2.0 - 1.0
}

/// A joint covers the points closer than this to the border of their cell.
pub(crate) fn half_gap(gap: f32) -> f32 {
    gap.max(0.0) * 0.5
}

/// Where a point falls in a pattern. Color and relief share it, so they agree.
pub(crate) struct Cell {
    pub id: (i32, i32),
    /// Distance to the border of the cell, in meters.
    pub border: f32,
    /// Coordinates of the grain noise.
    pub grain_p: Vec3,
}

/// The cell of a [`PaintKind::Pattern`] at `q` on a face of normal `n` (both in the op's
/// space), `None` for any other kind.
pub(crate) fn pattern_cell(kind: &PaintKind, q: Vec3, n: Vec3) -> Option<Cell> {
    let PaintKind::Pattern {
        pattern,
        size,
        offset,
        axis,
        seed,
        ..
    } = kind
    else {
        return None;
    };
    let seed = *seed;
    let uv = project(q, n, *axis);
    let len = size.x.max(1e-4);
    let (id, border, grain_p) = match pattern {
        PatternKind::Cells => {
            let p = uv / len;
            let base = p.floor();
            let (mut f1, mut f2, mut id) = (f32::INFINITY, f32::INFINITY, (0, 0));
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let c = (base.x as i32 + dx, base.y as i32 + dy);
                    let site = Vec2::new(
                        c.0 as f32 + 0.1 + 0.8 * hash3(c.0, c.1, 1, seed),
                        c.1 as f32 + 0.1 + 0.8 * hash3(c.0, c.1, 2, seed),
                    );
                    let d = (p - site).length();
                    if d < f1 {
                        f2 = f1;
                        f1 = d;
                        id = c;
                    } else if d < f2 {
                        f2 = d;
                    }
                }
            }
            let g = Vec3::new(uv.x, uv.y, 0.0) / (len * 0.25);
            (id, (f2 - f1) * 0.5 * len, g)
        }
        _ => {
            let h = size.y.max(1e-4);
            let row = (uv.y / h).floor();
            let shift_u = match pattern {
                PatternKind::Bricks => {
                    if (row as i64).rem_euclid(2) == 1 {
                        offset.unwrap_or(0.5) * len
                    } else {
                        0.0
                    }
                }
                PatternKind::Tiles => offset.unwrap_or(0.0) * len * row,
                _ => hash3(row as i32, 0, 0, seed) * len,
            };
            let uu = uv.x - shift_u;
            let col = (uu / len).floor();
            let du = uu - col * len;
            let dv = uv.y - row * h;
            let border = du.min(len - du).min(dv).min(h - dv);
            let g = len.min(h) * 0.25;
            let stretch = if *pattern == PatternKind::Planks {
                6.0
            } else {
                1.0
            };
            let gp = Vec3::new(uu / (g * stretch), uv.y / g, col * 7.31);
            ((col as i32, row as i32), border, gp)
        }
    };
    Some(Cell {
        id,
        border,
        grain_p,
    })
}

/// Color of a [`PaintKind::Pattern`] at `q` on a face of normal `n` (both in the op's
/// space), and whether it is a joint's. Any other kind yields the unpainted color.
pub fn pattern_color(kind: &PaintKind, q: Vec3, n: Vec3) -> (Rgba, bool) {
    let (
        PaintKind::Pattern {
            gap,
            gap_color,
            colors,
            grain,
            seed,
            ..
        },
        Some(cell),
    ) = (kind, pattern_cell(kind, q, n))
    else {
        return (Rgba::UNPAINTED, false);
    };
    if cell.border < half_gap(*gap) {
        return (*gap_color, true);
    }
    let c = ramp(colors, hash3(cell.id.0, cell.id.1, 0, *seed));
    let c = if *grain > 0.0 {
        let noise = grain_noise(cell.grain_p, *seed);
        shift(c, 0.0, 1.0 + grain.clamp(0.0, 1.0) * noise)
    } else {
        c
    };
    (c, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_scene::paint::PaintSpace;

    const RED: Rgba = Rgba([255, 0, 0, 255]);

    fn pattern(kind: PatternKind, size: [f32; 2], colors: Vec<Rgba>) -> PaintKind {
        PaintKind::Pattern {
            pattern: kind,
            size: Vec2::from_array(size),
            gap: 0.02,
            gap_color: RED,
            colors,
            grain: 0.0,
            offset: None,
            axis: Vec3::X,
            space: PaintSpace::Local,
            seed: 3,
        }
    }

    fn pattern_color(kind: &PaintKind, q: Vec3, n: Vec3) -> Rgba {
        let (c, joint) = super::pattern_color(kind, q, n);
        assert_eq!(joint, c == RED);
        c
    }

    fn shades() -> Vec<Rgba> {
        vec![Rgba([60, 60, 60, 255]), Rgba([230, 230, 230, 255])]
    }

    #[test]
    fn ramp_reaches_both_ends_and_is_deterministic() {
        let c = vec![Rgba([0, 0, 0, 255]), Rgba([255, 255, 255, 255])];
        let (mut lo, mut hi) = (255u8, 0u8);
        for i in 0..2000 {
            let q = Vec3::new(i as f32 * 0.173, i as f32 * 0.071, 0.3);
            let a = ramp_color(&c, 0.5, Vec3::ONE, 0.3, 9, q);
            assert_eq!(a, ramp_color(&c, 0.5, Vec3::ONE, 0.3, 9, q));
            lo = lo.min(a.0[0]);
            hi = hi.max(a.0[0]);
        }
        assert!(lo < 40 && hi > 215, "{lo} {hi}");
    }

    #[test]
    fn bricks_have_gaps_and_distinct_cells() {
        let k = pattern(PatternKind::Bricks, [0.4, 0.2], shades());
        let n = Vec3::Z;
        // row border at y = 0.2
        assert_eq!(pattern_color(&k, Vec3::new(0.13, 0.2, 0.0), n), RED);
        // vertical joint of row 0 at x = 0.4
        assert_eq!(pattern_color(&k, Vec3::new(0.4, 0.1, 0.0), n), RED);
        let mut seen = std::collections::BTreeSet::new();
        for col in 0..20 {
            let c = pattern_color(&k, Vec3::new(0.2 + 0.4 * col as f32, 0.1, 0.0), n);
            assert_ne!(c, RED);
            seen.insert(c.0);
        }
        assert!(seen.len() >= 2);
        // row 1 is offset by half a brick: x = 0.4 is a brick center there
        assert_ne!(pattern_color(&k, Vec3::new(0.4, 0.3, 0.0), n), RED);
    }

    #[test]
    fn planks_run_along_axis() {
        let k = pattern(PatternKind::Planks, [1.2, 0.15], shades());
        let n = Vec3::Y; // a floor: plane (x, z)
        let mut changes_along = 0;
        let mut changes_across = 0;
        for i in 0..40 {
            let p = Vec3::new(i as f32 * 0.31, 0.0, 0.075 + (i % 7) as f32 * 0.15);
            let here = pattern_color(&k, p, n);
            if here == RED {
                continue;
            }
            let along = pattern_color(&k, p + Vec3::new(0.05, 0.0, 0.0), n);
            let across = pattern_color(&k, p + Vec3::new(0.0, 0.0, 0.15), n);
            changes_along += (along != here && along != RED) as i32;
            changes_across += (across != here && across != RED) as i32;
        }
        assert!(changes_along <= 3, "{changes_along}");
        assert!(changes_across >= 15, "{changes_across}");
    }

    #[test]
    fn cells_have_gaps() {
        let k = pattern(PatternKind::Cells, [0.3, 0.3], shades());
        let n = Vec3::Z;
        let (mut gaps, mut cells) = (0, 0);
        for i in 0..400 {
            let p = Vec3::new((i % 20) as f32 * 0.037, (i / 20) as f32 * 0.041, 0.0);
            if pattern_color(&k, p, n) == RED {
                gaps += 1
            } else {
                cells += 1
            }
        }
        assert!(gaps > 10 && cells > 200, "{gaps} {cells}");
    }

    #[test]
    fn noise_is_deterministic_and_bounded() {
        for i in 0..100 {
            let p = Vec3::new(i as f32 * 0.37, i as f32 * 0.11, -(i as f32) * 0.23);
            let a = fbm(p, 7);
            assert_eq!(a, fbm(p, 7));
            assert!((0.0..=1.0).contains(&a));
        }
        assert_ne!(fbm(Vec3::splat(0.5), 1), fbm(Vec3::splat(0.5), 2));
    }
}
