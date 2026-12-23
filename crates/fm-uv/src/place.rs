//! Placing islands by their real shape: each one is drawn on a grid of cells and slides
//! into the first free place, so small islands fill the hollows of the large ones.
//!
//! The drawing is conservative: two islands placed without conflict are at least `margin`
//! apart, whatever the size of the cells.

use glam::{Mat2, Vec2};
use rayon::prelude::*;

/// Half the diagonal of a cell: a point of a cell is never farther from its center.
const HALF_CELL: f32 = 0.7072;

/// One island: its faces' UV polygons, in units where the scale is common to all islands.
pub struct Shape {
    pub polys: Vec<Vec<Vec2>>,
    /// Rotation the angles tried start from.
    pub rot: Mat2,
}

/// `uv = rot * p * scale + offset`.
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub rot: Mat2,
    pub offset: Vec2,
}

/// Cells `from..to` of row `y`.
#[derive(Debug, Clone, Copy)]
struct Run {
    y: usize,
    from: usize,
    to: usize,
}

/// An island drawn at one scale and angle.
struct Mask {
    /// Cells that must be free (island grown by the margin).
    test: Vec<Run>,
    /// Cells it takes.
    fill: Vec<Run>,
    /// Lower corner of the island in the cell space before drawing.
    min: Vec2,
    size: Vec2,
}

/// Free / taken cells, one bit each.
struct Grid {
    words: usize,
    bits: Vec<u64>,
}

impl Grid {
    fn new(side: usize) -> Self {
        let words = side.div_ceil(64);
        Grid {
            words,
            bits: vec![0; words * side],
        }
    }

    /// First cell in `from..to` of row `y` that is taken (or free, with `taken: false`).
    fn next(&self, y: usize, from: usize, to: usize, taken: bool) -> Option<usize> {
        let row = &self.bits[y * self.words..(y + 1) * self.words];
        let mut w = from / 64;
        let mut keep = !0u64 << (from % 64);
        while w * 64 < to {
            let v = (if taken { row[w] } else { !row[w] }) & keep;
            if v != 0 {
                let x = w * 64 + v.trailing_zeros() as usize;
                return (x < to).then_some(x);
            }
            keep = !0;
            w += 1;
        }
        None
    }

    fn take(&mut self, r: Run, x: usize, y: usize) {
        let row = (y + r.y) * self.words;
        for c in x + r.from..x + r.to {
            self.bits[row + c / 64] |= 1 << (c % 64);
        }
    }
}

fn segment_distance_sq(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let d = b - a;
    let t = ((p - a).dot(d) / d.length_squared().max(1e-20)).clamp(0.0, 1.0);
    p.distance_squared(a + d * t)
}

/// Mark the cells whose center is within `grow` of the polygon: 1 for `test`, 2 for `fill`.
fn draw(poly: &[Vec2], w: usize, h: usize, test: f32, fill: f32, cells: &mut [u8]) {
    let (mut lo, mut hi) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
    for &p in poly {
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let from = (lo - test - 0.5).floor().max(Vec2::ZERO);
    let to = (hi + test + 0.5).ceil();
    let n = poly.len();
    for y in from.y as usize..(to.y as usize).min(h) {
        for x in from.x as usize..(to.x as usize).min(w) {
            let cell = &mut cells[y * w + x];
            if *cell == 3 {
                continue;
            }
            let c = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let mut inside = false;
            let mut d = f32::INFINITY;
            for i in 0..n {
                let (a, b) = (poly[i], poly[(i + 1) % n]);
                if (a.y > c.y) != (b.y > c.y) && c.x < (b.x - a.x) * (c.y - a.y) / (b.y - a.y) + a.x
                {
                    inside = !inside;
                }
                d = d.min(segment_distance_sq(c, a, b));
            }
            if inside || d <= fill * fill {
                *cell = 3;
            } else if d <= test * test {
                *cell |= 1;
            }
        }
    }
}

fn runs(cells: &[u8], w: usize, bit: u8) -> Vec<Run> {
    let mut out = Vec::new();
    for (y, row) in cells.chunks(w).enumerate() {
        let on = |x: usize| x < w && row[x] & bit != 0;
        let mut x = 0;
        while x < w {
            let from = x;
            while on(x) {
                x += 1;
            }
            if x > from {
                out.push(Run { y, from, to: x });
            }
            x += 1;
        }
    }
    out
}

/// Draw a shape at `scale` cells per unit; the island starts `pad` cells into the mask.
fn mask(s: &Shape, rot: Mat2, scale: f32, margin: f32, pad: usize) -> Mask {
    let (mut lo, mut hi) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
    let polys: Vec<Vec<Vec2>> = s
        .polys
        .iter()
        .map(|p| {
            p.iter()
                .map(|q| {
                    let q = rot * *q * scale;
                    lo = lo.min(q);
                    hi = hi.max(q);
                    q
                })
                .collect()
        })
        .collect();
    let size = hi - lo;
    let w = size.x.ceil() as usize + 2 * pad;
    let h = size.y.ceil() as usize + 2 * pad;
    let mut cells = vec![0u8; w * h];
    let shift = Vec2::splat(pad as f32) - lo;
    for p in polys {
        let p: Vec<Vec2> = p.into_iter().map(|q| q + shift).collect();
        draw(&p, w, h, margin + HALF_CELL, HALF_CELL, &mut cells);
    }
    Mask {
        test: runs(&cells, w, 1),
        fill: runs(&cells, w, 2),
        min: lo,
        size,
    }
}

/// Lowest (then leftmost) free place.
fn search(grid: &Grid, m: &Mask, first: usize, last: Vec2) -> Option<(usize, usize)> {
    if last.x < first as f32 || last.y < first as f32 {
        return None;
    }
    let (last_x, last_y) = (last.x as usize, last.y as usize);
    // the run that refused the previous place most likely refuses the next one
    let mut suspect = 0;
    for y in first..=last_y {
        let mut x = first;
        'place: while x <= last_x {
            for k in 0..m.test.len() {
                let i = (suspect + k) % m.test.len();
                let r = m.test[i];
                if let Some(q) = grid.next(y + r.y, x + r.from, x + r.to, true) {
                    let end = grid
                        .next(y + r.y, q, grid.words * 64, false)
                        .unwrap_or(grid.words * 64);
                    suspect = i;
                    x = end - r.from;
                    continue 'place;
                }
            }
            return Some((x, y));
        }
    }
    None
}

/// Place every shape in the unit square at `scale`, in the given order, `margin` apart and
/// half of it from the border. The grid has `side` cells per unit.
pub fn place(
    shapes: &[Shape],
    order: &[usize],
    scale: f32,
    margin: f32,
    side: usize,
    turns: &[Mat2],
) -> Option<Vec<Placement>> {
    let g = side as f32;
    let m = margin * g;
    let pad = (m + HALF_CELL).ceil() as usize + 1;
    // free cells around the square, so that masks never leave the grid
    let mut grid = Grid::new(side + 4 * pad);
    let first = (pad as f32 + m * 0.5).ceil() as usize;
    let mut out = vec![
        Placement {
            rot: Mat2::IDENTITY,
            offset: Vec2::ZERO
        };
        shapes.len()
    ];
    for &i in order {
        // each turn on its own thread; ties go to the first one, so the layout is always the same
        let (_, (x, y), k, rot) = turns
            .par_iter()
            .filter_map(|t| {
                let rot = *t * shapes[i].rot;
                let k = mask(&shapes[i], rot, scale * g, m, pad);
                // the island starts `pad` cells into its mask, as the square does in the grid
                let last = Vec2::splat(pad as f32 + g - m * 0.5) - k.size;
                let at = search(&grid, &k, first, last)?;
                Some((at.1 as f32 + k.size.y, at, k, rot))
            })
            .collect::<Vec<_>>()
            .into_iter()
            .reduce(|a, b| if b.0 < a.0 { b } else { a })?;
        for r in &k.fill {
            grid.take(*r, x, y);
        }
        out[i] = Placement {
            rot,
            offset: (Vec2::new(x as f32, y as f32) - pad as f32 - k.min) / g,
        };
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn poly(p: &[[f32; 2]]) -> Shape {
        Shape {
            polys: vec![p.iter().map(|q| Vec2::from(*q)).collect()],
            rot: Mat2::IDENTITY,
        }
    }

    #[test]
    fn a_small_island_goes_into_the_hollow_of_a_large_one() {
        let u = poly(&[
            [0.0, 0.0],
            [0.9, 0.0],
            [0.9, 0.9],
            [0.6, 0.9],
            [0.6, 0.3],
            [0.3, 0.3],
            [0.3, 0.9],
            [0.0, 0.9],
        ]);
        let bar = poly(&[[0.0, 0.0], [0.2, 0.0], [0.2, 0.5], [0.0, 0.5]]);
        let r = place(&[u, bar], &[0, 1], 1.0, 0.01, 256, &[Mat2::IDENTITY]).expect("fits");
        let at = r[1].offset - r[0].offset;
        assert!(at.x >= 0.31 && at.x + 0.2 <= 0.59, "{at}");
        assert!(at.y >= 0.31 - 1e-4, "{at}");
    }

    #[test]
    fn islands_keep_the_margin_and_the_border() {
        let tri = || poly(&[[0.0, 0.0], [0.21, 0.03], [0.05, 0.17]]);
        let shapes: Vec<Shape> = (0..14).map(|_| tri()).collect();
        let order: Vec<usize> = (0..14).collect();
        let turns = [0.0, 1.0, 2.0, 3.0].map(|q| Mat2::from_angle(q * std::f32::consts::FRAC_PI_2));
        let (margin, scale) = (0.02, 1.0);
        let r = place(&shapes, &order, scale, margin, 200, &turns).expect("fits");
        let pts: Vec<Vec<Vec2>> = r
            .iter()
            .zip(&shapes)
            .map(|(p, s)| {
                s.polys[0]
                    .iter()
                    .map(|q| p.rot * *q * scale + p.offset)
                    .collect()
            })
            .collect();
        for (i, a) in pts.iter().enumerate() {
            for p in a {
                assert!(
                    p.min_element() >= margin * 0.5 - 1e-5
                        && p.max_element() <= 1.0 - margin * 0.5 + 1e-5,
                    "{p}"
                );
            }
            for b in pts.iter().skip(i + 1) {
                for (p, q) in [(a, b), (b, a)] {
                    for v in p {
                        for k in 0..3 {
                            let d = segment_distance_sq(*v, q[k], q[(k + 1) % 3]).sqrt();
                            assert!(d >= margin - 1e-5, "{d}");
                        }
                    }
                }
            }
        }
    }
}
