//! Images drawn by decals: a black and white shape, or a height map. They are kept in the
//! object as a grayscale PNG, written and read here.

use fm_scene::Object;
use fm_scene::decal::{DecalGeom, DecalImage, ImageMode, ImageSamples};
use glam::Vec2;
use rayon::prelude::*;
use std::sync::{Arc, OnceLock};

/// Longest side of the images kept in an object, in pixels. Larger ones are reduced.
pub const MAX_IMAGE_SIDE: u32 = 1024;
/// Largest blur of a height map, in pixels.
pub const MAX_SMOOTH: f32 = 32.0;
/// Mid-grey, where a height map does not move the surface, in 8 and 16 bits.
const MIDDLE: (u16, u16) = (128, 32768);
/// Heights this close to mid-grey count as neutral: one level of 8 bits.
const NEUTRAL: f32 = 0.01;
/// Pixels whose sides differ by less than this part are taken as square. Their distances are
/// then wrong by half of it at most (0.25 %).
const SQUARE: f32 = 0.005;

// ---------------------------------------------------------------- the stored PNG

/// The pixels of an image file: 16-bit values, or 8-bit ones times 257.
pub struct SourcePixels<'a> {
    pub w: u32,
    pub h: u32,
    pub v: &'a [u16],
    pub alpha: Option<&'a [u16]>,
    /// Whether the file has 16 bits per value: the stored image then has as many.
    pub sixteen: bool,
}

/// The PNG to keep for an image used as `mode`: grayscale, at most [`MAX_IMAGE_SIDE`] on a
/// side. The transparency goes into the values: it is the shape of a mask that has any, and
/// leads to mid-grey in a height map.
pub fn stored_png(s: &SourcePixels, mode: ImageMode) -> Vec<u8> {
    let alpha = s.alpha.filter(|a| a.iter().any(|a| *a < u16::MAX));
    let middle = match s.sixteen {
        true => MIDDLE.1 as f64,
        false => MIDDLE.0 as f64 * 257.0,
    };
    let value = |i: usize| match (alpha, mode) {
        (None, _) => s.v[i] as f64,
        (Some(a), ImageMode::Mask) => a[i] as f64,
        (Some(a), ImageMode::Height) => {
            middle + (s.v[i] as f64 - middle) * (a[i] as f64 / u16::MAX as f64)
        }
    };
    let longest = s.w.max(s.h);
    let (w, h, v) = if longest > MAX_IMAGE_SIDE {
        let side = |n: u32| {
            let n = n as f64 * MAX_IMAGE_SIDE as f64 / longest as f64;
            (n.round() as u32).max(1)
        };
        let (w, h) = (side(s.w), side(s.h));
        (w, h, reduce((s.w, s.h), (w, h), value))
    } else {
        (s.w, s.h, (0..s.v.len()).map(value).collect())
    };
    let bytes: Vec<u8> = match s.sixteen {
        true => v
            .iter()
            .flat_map(|v| (v.round() as u16).to_be_bytes())
            .collect(),
        false => v.iter().map(|v| (v / 257.0).round() as u8).collect(),
    };
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(match s.sixteen {
        true => png::BitDepth::Sixteen,
        false => png::BitDepth::Eight,
    });
    let mut writer = enc.write_header().expect("png header");
    writer.write_image_data(&bytes).expect("png data");
    writer.finish().expect("png end");
    out
}

/// Average an image of size `from` over the pixels of one of size `to`, not larger. Pixels
/// that fall in two count in each for the part that lies there.
fn reduce(from: (u32, u32), to: (u32, u32), value: impl Fn(usize) -> f64) -> Vec<f64> {
    // For each pixel of a line: the first it falls in, and its parts in it and in the next.
    let split = |from: u32, to: u32| -> Vec<(usize, [f64; 2])> {
        let k = to as f64 / from as f64;
        (0..from)
            .map(|i| {
                let (a, b) = (i as f64 * k, (i + 1) as f64 * k);
                let first = (a as u32).min(to - 1);
                let next = ((first + 1) as f64).min(b);
                let rest = if first + 1 < to { b - next } else { 0.0 };
                (first as usize, [next - a, rest])
            })
            .collect()
    };
    let (columns, rows) = (split(from.0, to.0), split(from.1, to.1));
    let w = to.0 as usize;
    let mut out = vec![0.0; w * to.1 as usize];
    for (y, (oy, parts)) in rows.iter().enumerate() {
        for (j, down) in parts.iter().enumerate().filter(|(_, p)| **p > 0.0) {
            for (x, (ox, across)) in columns.iter().enumerate() {
                let v = value(y * columns.len() + x) * down;
                let at = (oy + j) * w + ox;
                out[at] += v * across[0];
                if across[1] > 0.0 {
                    out[at + 1] += v * across[1];
                }
            }
        }
    }
    // The parts of a pixel add up to 1, but for rounding errors.
    out.iter_mut()
        .for_each(|v| *v = v.clamp(0.0, u16::MAX as f64));
    out
}

/// A level of a gray scale from 0 to 1, where the middle one is exactly 0.5.
fn level(v: u16, middle: u16, white: u16) -> f32 {
    let below = v.min(middle) as f32 / middle as f32;
    let above = v.saturating_sub(middle) as f32 / (white - middle) as f32;
    (below + above) * 0.5
}

/// Read a stored PNG. `None` when it is not one of those.
fn decode(bytes: &[u8]) -> Option<ImageSamples> {
    let dec = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = dec.read_info().ok()?;
    let (w, h) = reader.info().size();
    if w.max(h) > MAX_IMAGE_SIDE || reader.info().color_type != png::ColorType::Grayscale {
        return None;
    }
    let mut buf = vec![0; reader.output_buffer_size()?];
    reader.next_frame(&mut buf).ok()?;
    let v: Vec<f32> = match reader.info().bit_depth {
        png::BitDepth::Eight => buf
            .iter()
            .map(|v| level(*v as u16, MIDDLE.0, 255))
            .collect(),
        png::BitDepth::Sixteen => buf
            .chunks_exact(2)
            .map(|v| level(u16::from_be_bytes([v[0], v[1]]), MIDDLE.1, u16::MAX))
            .collect(),
        _ => return None,
    };
    Some(ImageSamples {
        w,
        h,
        v,
        distance: OnceLock::new(),
    })
}

/// The pixels of an image, decoded at the first call. `None` when they cannot be.
///
/// Nothing runs in parallel while the cell is being filled. The thread that fills it would
/// take other work while it waits for its own, and that work may ask for the same cell.
fn samples(image: &DecalImage) -> Option<Arc<ImageSamples>> {
    let s = image.samples.get_or_init(|| {
        Arc::new(decode(&image.png).unwrap_or(ImageSamples {
            w: 0,
            h: 0,
            v: Vec::new(),
            distance: OnceLock::new(),
        }))
    });
    (!s.v.is_empty()).then(|| s.clone())
}

/// [`outline_distance`] of an image, in pixels, kept with it. It is computed in parallel, so
/// before the cell is touched (see [`samples`]): two threads that both come first each
/// compute it, and one result is kept.
fn distances(s: &ImageSamples) -> Arc<Vec<f32>> {
    if let Some(d) = s.distance.get() {
        return d.clone();
    }
    let d = outline_distance(&s.v, (s.w as usize, s.h as usize), Vec2::ONE);
    s.distance.get_or_init(|| Arc::new(d)).clone()
}

// ---------------------------------------------------------------- distances

fn inside(v: f32) -> bool {
    v >= 0.5
}

/// Where the outline crosses the line from a pixel of value `a` to one of value `b`, 0-1.
fn crossing(a: f32, b: f32) -> f32 {
    let (high, low) = (a.max(b), a.min(b));
    // From the inside. An antialiased pixel holds the part of it that is covered, so what
    // two of them cover together tells where a straight border passes: exactly, which a line
    // between the values does not (0.09 px off). A soft slope is just a slope. Both give the
    // same place at the limit between the two.
    let t = if high - low >= 0.5 {
        high + low - 0.5
    } else {
        (high - 0.5) / (high - low)
    };
    let t = t.clamp(0.0, 1.0);
    if a > b { t } else { 1.0 - t }
}

/// Signed distance from the center of each pixel (of size `pixel`) to the line where the
/// value is 0.5, negative where it is higher. The line is found between the pixels from
/// their values, so an antialiased border is not a staircase. Without any line, every pixel
/// is farther than the size of the image.
fn outline_distance(v: &[f32], (w, h): (usize, usize), pixel: Vec2) -> Vec<f32> {
    let turned: Vec<f32> = (0..w * h).map(|i| v[i % h * w + i / h]).collect();
    // By columns, so the second one is by rows of the image that is not turned.
    let across = to_crossings_in_rows(v, (w, h), pixel);
    let down = to_crossings_in_rows(&turned, (h, w), Vec2::new(pixel.y, pixel.x));
    let far = w as f32 * pixel.x + h as f32 * pixel.y;
    let distance = |i: usize| {
        let d = across[i % w * h + i / w].min(down[i]).min(far);
        if inside(v[i]) { -d } else { d }
    };
    (0..w * h).into_par_iter().map(distance).collect()
}

/// Distance from each pixel to the parts of the outline next to its nearest crossing with a
/// row of the image, column by column. The nearest crossings are exact (the lower envelope
/// of Felzenszwalb and Huttenlocher). The nearest part of the outline may start at another
/// crossing: on pure noise, the result is up to 0.1 pixel too far.
fn to_crossings_in_rows(v: &[f32], (w, h): (usize, usize), pixel: Vec2) -> Vec<f32> {
    // The crossing of its row nearest to each pixel: the pixel just before it.
    const NONE: u32 = u32::MAX;
    let at = |x: usize, y: usize| x as f32 + crossing(v[y * w + x], v[y * w + x + 1]);
    let mut nearest = vec![NONE; w * h];
    nearest.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let found: Vec<usize> = (1..w)
            .filter(|x| inside(v[y * w + x - 1]) != inside(v[y * w + x]))
            .map(|x| x - 1)
            .collect();
        let mut k = 0;
        for (x, n) in row.iter_mut().enumerate() {
            let away = |k: usize| (at(found[k], y) - x as f32).abs();
            while k + 1 < found.len() && away(k + 1) <= away(k) {
                k += 1;
            }
            *n = found.get(k).map_or(NONE, |x| *x as u32);
        }
    });
    let mut out = vec![f32::INFINITY; w * h];
    out.par_chunks_mut(h).enumerate().for_each(|(x, column)| {
        // Rows whose crossing is the nearest for some pixel of the column, and from where on.
        let mut rows: Vec<(usize, f64, f64)> = Vec::new();
        let place = |y: usize| y as f64 * pixel.y as f64;
        for y in 0..h {
            let n = nearest[y * w + x];
            if n == NONE {
                continue;
            }
            let d = ((at(n as usize, y) - x as f32) * pixel.x) as f64;
            let cost = d * d + place(y).powi(2);
            let from = loop {
                let Some((last, c, from)) = rows.last() else {
                    break f64::NEG_INFINITY;
                };
                let meet = (cost - c) / (2.0 * (place(y) - place(*last)));
                if meet > *from {
                    break meet;
                }
                rows.pop();
            };
            rows.push((y, cost, from));
        }
        let mut k = 0;
        for (y, d) in column.iter_mut().enumerate() {
            if rows.is_empty() {
                break;
            }
            while k + 1 < rows.len() && rows[k + 1].2 < place(y) {
                k += 1;
            }
            let row = rows[k].0;
            let edge = nearest[row * w + x] as usize;
            let p = Vec2::new(x as f32, y as f32);
            *d = to_outline_at(v, (w, h), pixel, (edge, row), p);
        }
    });
    out
}

/// Distance from `p` to the outline in the two squares of four pixels on each side of the
/// line from the pixel `(x, y)` to the next one, which it crosses.
fn to_outline_at(
    v: &[f32],
    (w, h): (usize, usize),
    pixel: Vec2,
    (x, y): (usize, usize),
    p: Vec2,
) -> f32 {
    let (a, b) = (v[y * w + x], v[y * w + x + 1]);
    let start = Vec2::new(x as f32 + crossing(a, b), y as f32);
    let mut best = ((p - start) * pixel).length();
    for (next, exists) in [(y.wrapping_sub(1), y > 0), (y + 1, y + 1 < h)] {
        if !exists {
            continue;
        }
        let (c, d) = (v[next * w + x], v[next * w + x + 1]);
        let side = next as f32 - y as f32;
        let along_a = || Vec2::new(x as f32, y as f32 + side * crossing(a, c));
        let along_b = || Vec2::new(x as f32 + 1.0, y as f32 + side * crossing(b, d));
        let end = match (inside(c) == inside(a), inside(d) == inside(b)) {
            (true, true) => Vec2::new(x as f32 + crossing(c, d), next as f32),
            (false, true) => along_a(),
            (true, false) => along_b(),
            // It crosses the four sides: the middle tells which corners are joined.
            (false, false) if inside(a) != inside((a + b + c + d) * 0.25) => along_a(),
            (false, false) => along_b(),
        };
        let (q, along) = ((p - start) * pixel, (end - start) * pixel);
        let t = (q.dot(along) / along.length_squared().max(1e-18)).clamp(0.0, 1.0);
        best = best.min((q - along * t).length());
    }
    best
}

// ---------------------------------------------------------------- a shape

/// An image as a shape shows it. What the settings of the shape change is here, never in the
/// pixels, which other shapes share. All of it is computed when it is made: the parallel loops
/// over the texels only read it.
pub struct ImageField {
    samples: Arc<ImageSamples>,
    size: Vec2,
    mode: ImageMode,
    invert: bool,
    smooth: f32,
    /// Signed distance of each pixel of a mask to its outline, and the meters in one unit of
    /// it. Empty for a height map.
    distances: (Arc<Vec<f32>>, f32),
}

/// The heights of a height map, ready to read at any point.
pub struct Heights {
    /// Of each pixel, -1 to 1.
    v: Vec<f32>,
    low: f32,
    high: f32,
    grid: Grid,
}

/// Where the pixels of an image are, on a drawing.
#[derive(Clone, Copy)]
struct Grid {
    sides: (usize, usize),
    /// In meters.
    size: Vec2,
}

impl Grid {
    /// `values` (one per pixel) at `p`, or at the nearest point of the image.
    fn sample(&self, values: &[f32], p: Vec2) -> f32 {
        let (w, h) = self.sides;
        // Between the centers of the pixels, from the top of the image.
        let place = |v: f32, n: usize| {
            let v = (v * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            (v as usize, (v as usize + 1).min(n - 1), v.fract())
        };
        let (x0, x1, tx) = place(p.x / self.size.x + 0.5, w);
        let (y0, y1, ty) = place(0.5 - p.y / self.size.y, h);
        let row = |y: usize| {
            let (a, b) = (values[y * w + x0], values[y * w + x1]);
            a + (b - a) * tx
        };
        let (a, b) = (row(y0), row(y1));
        a + (b - a) * ty
    }
}

impl Heights {
    /// The height at `p`, from -1 (black) to 1 (white), exactly 0 on mid-grey.
    pub fn at(&self, p: Vec2) -> f32 {
        self.grid.sample(&self.v, p)
    }

    /// How deep the value `v` of [`Self::at`] is, 0-1, over the deepest of the image, for a
    /// shape that stands out (`up`) or that is engraved: white then goes down.
    pub fn sunk(&self, v: f32, up: bool) -> f32 {
        let (depth, deepest) = if up { (-v, -self.low) } else { (v, self.high) };
        if depth > 0.0 {
            (depth / deepest).min(1.0)
        } else {
            0.0
        }
    }

    /// Whether a bevel has something to fade: a border not at mid-grey.
    pub(crate) fn has_edge(&self) -> bool {
        let (w, h) = self.grid.sides;
        let v = self.v.iter().enumerate();
        let mut rim =
            v.filter(|(i, _)| i % w == 0 || i % w == w - 1 || i / w == 0 || i / w == h - 1);
        rim.any(|(_, v)| v.abs() > NEUTRAL)
    }
}

impl ImageField {
    /// The image that a shape of `o` shows. `None` when it is not an image, or when its
    /// pixels or its size, which may come from a damaged file, make no sense: it then draws
    /// nothing.
    pub fn of(o: &Object, g: &DecalGeom) -> Option<ImageField> {
        let DecalGeom::Image {
            image,
            size,
            mode,
            invert,
            smooth,
        } = *g
        else {
            return None;
        };
        if !(size.is_finite() && size.min_element() > 0.0) {
            return None;
        }
        let samples = samples(o.images.get(&image)?)?;
        let sides = (samples.w as usize, samples.h as usize);
        let pixel = size / Vec2::new(samples.w as f32, samples.h as f32);
        let uneven = (pixel.x / pixel.y - 1.0).abs() > SQUARE;
        let distances = match mode {
            ImageMode::Height => Default::default(),
            ImageMode::Mask if uneven => {
                (Arc::new(outline_distance(&samples.v, sides, pixel)), 1.0)
            }
            // Square, or almost.
            ImageMode::Mask => (distances(&samples), pixel.element_sum() * 0.5),
        };
        Some(ImageField {
            samples,
            size,
            mode,
            invert,
            smooth,
            distances,
        })
    }

    pub fn mode(&self) -> ImageMode {
        self.mode
    }

    /// Whether the pixels are the same on both sides of the line through the center that is
    /// square to `across`. Not known for an oblique line: no.
    pub(crate) fn is_symmetric(&self, across: Vec2) -> bool {
        let (w, h) = (self.samples.w as usize, self.samples.h as usize);
        let v = &self.samples.v;
        let same = |other: &dyn Fn(usize, usize) -> usize| {
            (0..v.len()).all(|i| (v[i] - v[other(i % w, i / w)]).abs() < 0.02)
        };
        match across.abs() {
            Vec2::X => same(&|x, y| y * w + w - 1 - x),
            Vec2::Y => same(&|x, y| (h - 1 - y) * w + x),
            _ => false,
        }
    }

    /// Size of a pixel in meters.
    fn pixel(&self) -> Vec2 {
        self.size / Vec2::new(self.samples.w as f32, self.samples.h as f32)
    }

    fn grid(&self) -> Grid {
        Grid {
            sides: (self.samples.w as usize, self.samples.h as usize),
            size: self.size,
        }
    }

    /// Signed distance to the border of the image, in meters, negative inside.
    fn border(&self, p: Vec2) -> f32 {
        let q = p.abs() - self.size * 0.5;
        q.max(Vec2::ZERO).length() + q.max_element().min(0.0)
    }

    /// Signed distance of a mask to its outline alone, whatever the border of the image.
    fn outline(&self, p: Vec2) -> f32 {
        let (distances, unit) = &self.distances;
        let d = self.grid().sample(distances, p) * unit;
        if self.invert { -d } else { d }
    }

    /// Signed distance from `p` (meters, from the center, y up) to the outline of the shape,
    /// negative inside: that of the drawing for a mask, which ends at the border of the
    /// image, and that border for a height map. Always finite. Out of the image, it is at
    /// most the true distance.
    pub fn distance(&self, p: Vec2) -> f32 {
        let border = self.border(p);
        if self.mode == ImageMode::Height {
            return border;
        }
        let outline = self.outline(p);
        if border > 0.0 {
            border.hypot(outline.max(0.0))
        } else {
            outline.max(border)
        }
    }

    /// The heights of a height map. Not kept, since colors do not need them: what samples them
    /// asks once, before its parallel loop. `None` for a mask.
    pub fn heights(&self) -> Option<Heights> {
        if self.mode == ImageMode::Mask {
            return None;
        }
        let sign = if self.invert { -1.0 } else { 1.0 };
        let v = self.samples.v.iter();
        let v = v.map(|v| (v * 2.0 - 1.0) * sign).collect();
        let v = blur(v, self.samples.w as usize, self.smooth);
        Some(Heights {
            low: v.iter().copied().fold(0.0, f32::min),
            high: v.iter().copied().fold(0.0, f32::max),
            v,
            grid: self.grid(),
        })
    }

    /// Share (0-1) of the pixels inside a mask, or not neutral in a height map.
    pub fn covered(&self) -> f32 {
        let v = self.samples.v.iter();
        let n = match self.mode {
            ImageMode::Mask => v.filter(|v| inside(**v) != self.invert).count(),
            ImageMode::Height => v.filter(|v| (**v * 2.0 - 1.0).abs() > NEUTRAL).count(),
        };
        n as f32 / self.samples.v.len() as f32
    }

    /// The centers of the pixels, in meters.
    fn centers(&self) -> impl Iterator<Item = Vec2> {
        let (w, pixel) = (self.samples.w as usize, self.pixel());
        (0..self.samples.v.len()).map(move |i| {
            let at = Vec2::new((i % w) as f32 + 0.5, (i / w) as f32 + 0.5) * pixel;
            Vec2::new(at.x - self.size.x * 0.5, self.size.y * 0.5 - at.y)
        })
    }

    /// Width in meters of the thickest part of a mask, or of the whole height map. 0 when
    /// nothing is inside.
    pub fn thickness(&self) -> f32 {
        if self.mode == ImageMode::Height {
            return self.size.min_element();
        }
        let d: Vec<f32> = self.centers().map(|p| -self.distance(p)).collect();
        let (w, h) = (self.samples.w as usize, self.samples.h as usize);
        let mut deepest = d.iter().copied().fold(0.0, f32::max);
        // The middle of a line may be between two pixels, where it is deeper than in both.
        let pixel = self.pixel();
        for (step, side, n) in [(1, pixel.x, w), (w, pixel.y, h)] {
            for i in 0..d.len() {
                let k = i / step % n;
                if k + 1 >= n || d[i] <= 0.0 || d[i + step] <= 0.0 {
                    continue;
                }
                let rises = k == 0 || d[i - step] < d[i];
                let falls = k + 2 >= n || d[i + 2 * step] < d[i + step];
                if rises && falls {
                    deepest = deepest.max((d[i] + d[i + step] + side) * 0.5);
                }
            }
        }
        deepest * 2.0
    }

    /// Width in meters of the finest detail that the image can hold: a pixel.
    pub(crate) fn detail(&self) -> f32 {
        self.pixel().min_element()
    }
}

/// Gaussian blur of an image `w` pixels wide, of standard deviation `radius` in pixels. Out
/// of the image, its border goes on. The radius may come from a damaged file, and memory is
/// allocated for it: it is at most [`MAX_SMOOTH`], and 0 when it is negative or not finite.
fn blur(v: Vec<f32>, w: usize, radius: f32) -> Vec<f32> {
    if !(radius.is_finite() && radius > 0.0) {
        return v;
    }
    let radius = radius.min(MAX_SMOOTH);
    let reach = (radius * 3.0).ceil() as usize;
    let weights: Vec<f32> = (0..=reach)
        .map(|i| (-0.5 * (i as f32 / radius).powi(2)).exp())
        .collect();
    let total = weights[0] + 2.0 * weights[1..].iter().sum::<f32>();
    // Along the rows, giving the turned image: twice is both directions, the right way up.
    let pass = |v: Vec<f32>, w: usize| -> Vec<f32> {
        let h = v.len() / w;
        let mut out = vec![0.0; v.len()];
        out.par_chunks_mut(h).enumerate().for_each(|(x, column)| {
            for (y, o) in column.iter_mut().enumerate() {
                let row = &v[y * w..][..w];
                let sides = weights[1..]
                    .iter()
                    .zip(1..)
                    .map(|(k, i)| k * (row[x.saturating_sub(i)] + row[(x + i).min(w - 1)]));
                *o = (row[x] * weights[0] + sides.sum::<f32>()) / total;
            }
        });
        out
    };
    let h = v.len() / w;
    pass(pass(v, w), h)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much of the pixel at (x, y) lies on the side of a line where `n`·p < `d`.
    fn covered(x: usize, y: usize, inside: impl Fn(Vec2) -> bool) -> f32 {
        let sub = |i: usize| Vec2::new((i % 16) as f32 + 0.5, (i / 16) as f32 + 0.5) / 16.0;
        let at = Vec2::new(x as f32, y as f32);
        (0..256).filter(|i| inside(at + sub(*i))).count() as f32 / 256.0
    }

    fn image(w: usize, h: usize, f: impl Fn(usize, usize) -> f32) -> Vec<f32> {
        (0..w * h).map(|i| f(i % w, i / w)).collect()
    }

    fn object(png: Vec<u8>, mode: ImageMode, size: Vec2, smooth: f32) -> (Object, DecalGeom) {
        let mut o = Object::new("o").unwrap();
        let image = o.add_image(png);
        let g = DecalGeom::Image {
            image,
            size,
            mode,
            invert: false,
            smooth,
        };
        (o, g)
    }

    fn png_of(w: u32, h: u32, v: &[f32]) -> Vec<u8> {
        let v: Vec<u16> = v.iter().map(|v| (v * 65535.0).round() as u16).collect();
        let pixels = SourcePixels {
            w,
            h,
            v: &v,
            alpha: None,
            sixteen: true,
        };
        stored_png(&pixels, ImageMode::Mask)
    }

    #[test]
    fn distances_to_antialiased_borders_are_exact() {
        const N: usize = 48;
        let center = |i: usize| Vec2::new((i % N) as f32 + 0.5, (i / N) as f32 + 0.5);
        for k in 0..20 {
            let n = Vec2::from_angle(k as f32 * 0.37);
            let d = n.dot(Vec2::splat(N as f32 / 2.0)) + k as f32 * 0.137 - 2.0;
            let v = image(N, N, |x, y| covered(x, y, |p| p.dot(n) < d));
            let got = outline_distance(&v, (N, N), Vec2::ONE);
            for (i, got) in got.iter().enumerate() {
                // The closest point of the line must be in the image.
                let (p, want) = (center(i), center(i).dot(n) - d);
                let foot = p - n * want;
                if foot.min_element() > 1.0 && foot.max_element() < N as f32 - 1.0 {
                    assert!(
                        (got - want).abs() < 0.04,
                        "{got}, not {want}, at {p}, turn {k}"
                    );
                }
            }
        }
        // Around a disc, pixels twice as wide as they are high.
        let (r, pixel) = (30.0, Vec2::new(2.0, 1.0));
        let disc = |p: Vec2| ((p - N as f32 / 2.0) * pixel).length() < r;
        let v = image(N, 2 * N, |x, y| {
            covered(x, y, |p| disc(p - Vec2::Y * N as f32 / 2.0))
        });
        let got = outline_distance(&v, (N, 2 * N), pixel);
        for (i, got) in got.iter().enumerate() {
            let p = (center(i) - Vec2::new(N as f32 / 2.0, N as f32)) * pixel;
            assert!((got - (p.length() - r)).abs() < 0.12, "{got} at {p}");
        }
    }

    #[test]
    fn any_outline_has_its_nearest_point() {
        // Random pixels: compare with the distance to every part of the outline.
        let (w, h) = (23, 17);
        let mut seed = 7u32;
        let v = image(w, h, |_, _| 0.0);
        let v: Vec<f32> = v
            .iter()
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                ((seed >> 16) % 256) as f32 / 255.0
            })
            .collect();
        for pixel in [Vec2::ONE, Vec2::new(0.3, 1.0), Vec2::new(1.0, 0.25)] {
            let got = outline_distance(&v, (w, h), pixel);
            let turned = image(h, w, |y, x| v[y * w + x]);
            for (i, d) in got.iter().enumerate() {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let mut want = f32::INFINITY;
                for row in 0..h {
                    for e in
                        (0..w - 1).filter(|e| inside(v[row * w + e]) != inside(v[row * w + e + 1]))
                    {
                        let p = Vec2::new(x, y);
                        want = want.min(to_outline_at(&v, (w, h), pixel, (e, row), p));
                    }
                }
                for row in 0..w {
                    for e in (0..h - 1)
                        .filter(|e| inside(turned[row * h + e]) != inside(turned[row * h + e + 1]))
                    {
                        let (p, pixel) = (Vec2::new(y, x), Vec2::new(pixel.y, pixel.x));
                        want = want.min(to_outline_at(&turned, (h, w), pixel, (e, row), p));
                    }
                }
                assert_eq!(*d <= 0.0, inside(v[i]) || want == 0.0);
                assert!((d.abs() - want).abs() < 0.1, "{d}, not {want}, at {x} {y}");
            }
        }
    }

    #[test]
    fn distances_are_finite_everywhere() {
        let size = Vec2::new(0.4, 0.2);
        for (white, h) in [(0.0, 9), (1.0, 9), (1.0, 1)] {
            let v = image(18, h, |_, _| white);
            for mode in [ImageMode::Mask, ImageMode::Height] {
                let (o, g) = object(png_of(18, h as u32, &v), mode, size, 0.0);
                let field = ImageField::of(&o, &g).unwrap();
                for (x, y) in [
                    (0.0, 0.0),
                    (0.19, 0.0),
                    (0.0, -0.1),
                    (0.3, 0.0),
                    (0.3, 0.3),
                    (-50.0, 9.0),
                ] {
                    let p = Vec2::new(x, y);
                    let d = field.distance(p);
                    let q = p.abs() - size * 0.5;
                    let border = q.max(Vec2::ZERO).length() + q.max_element().min(0.0);
                    assert!(d.is_finite());
                    if white == 1.0 || mode == ImageMode::Height {
                        // The rectangle.
                        assert!((d - border).abs() < 1e-6, "{d}, not {border}");
                    } else {
                        assert!(d > 0.3, "{d}");
                    }
                }
            }
        }
    }

    #[test]
    fn unreadable_images_draw_nothing() {
        let good = png_of(8, 8, &[1.0; 64]);
        let rgb = crate::encode_png(&fm_scene::paint::Texture {
            width: 1,
            height: 1,
            rgba: vec![[255; 4]],
        });
        for bytes in [
            vec![],
            b"png".to_vec(),
            good[..good.len() / 2].to_vec(),
            rgb,
        ] {
            let (o, g) = object(bytes, ImageMode::Mask, Vec2::ONE, 0.0);
            assert!(ImageField::of(&o, &g).is_none());
            assert_eq!(crate::decal::distance(&g, Vec2::ZERO), f32::INFINITY);
        }
        let (o, g) = object(good, ImageMode::Mask, Vec2::ONE, 0.0);
        assert!(ImageField::of(&o, &g).is_some());
        assert!(ImageField::of(&Object::new("other").unwrap(), &g).is_none());
    }

    /// A height map with a step in the middle, 8 px wide.
    fn step(size: Vec2, smooth: f32) -> (Object, DecalGeom) {
        let v = image(8, 8, |x, _| (x >= 4) as u8 as f32);
        object(png_of(8, 8, &v), ImageMode::Height, size, smooth)
    }

    #[test]
    fn a_blur_from_a_file_is_bounded() {
        let heights = |smooth: f32| {
            let (o, g) = step(Vec2::ONE, smooth);
            let field = ImageField::of(&o, &g).unwrap();
            let heights = field.heights().unwrap();
            [-0.45, -0.1, 0.1, 0.45].map(|x| heights.at(Vec2::new(x, 0.0)))
        };
        // What is not a radius does not blur.
        for bad in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, -1.0] {
            assert_eq!(heights(bad), heights(0.0), "{bad}");
        }
        assert_ne!(heights(0.0), heights(MAX_SMOOTH));
        // Too large: the largest that the tool takes.
        for large in [33.0, 1e9, 1e13, f32::MAX] {
            assert_eq!(heights(large), heights(MAX_SMOOTH), "{large}");
        }
    }

    #[test]
    fn an_image_without_a_size_draws_nothing() {
        for bad in [0.0, -0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for size in [Vec2::new(bad, 1.0), Vec2::new(1.0, bad), Vec2::splat(bad)] {
                let (o, g) = step(size, 1.0);
                assert!(ImageField::of(&o, &g).is_none(), "{size}");
            }
        }
        for side in [f32::MIN_POSITIVE, 1.0, f32::MAX] {
            let (o, g) = step(Vec2::new(side, 1.0), 1.0);
            let field = ImageField::of(&o, &g).unwrap();
            let heights = field.heights().unwrap();
            for x in [-1.0, 0.0, 0.1] {
                let p = Vec2::new(x, 0.2);
                assert!(heights.at(p).is_finite() && field.distance(p).is_finite());
            }
        }
    }

    /// Run `f` in a pool of `threads` and fail if it is not over in 30 s: a deadlock then
    /// fails the test instead of hanging the suite. Its threads are left behind.
    fn ends(threads: usize, f: impl FnOnce() + Send + 'static) {
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
            pool.build().unwrap().install(f);
            let _ = done.send(());
        });
        let end = wait.recv_timeout(std::time::Duration::from_secs(30));
        end.unwrap_or_else(|e| panic!("with {threads} threads: {e}"));
    }

    /// A 64 px image that no object has decoded.
    fn waves(k: usize) -> Vec<u8> {
        let v = image(64, 64, |x, y| ((x * 7 + y * 3 + k) % 64) as f32 / 63.0);
        png_of(64, 64, &v)
    }

    /// The heights of an image used to be blurred, in parallel, by the first texel that asked
    /// for them. The thread that did it took other texels while it waited, and these waited for
    /// the heights: the bake never ended.
    #[test]
    fn baking_images_always_ends() {
        for threads in [2, 4, 8] {
            ends(threads, move || {
                for k in 0..20 {
                    let mut o = crate::testing::cube();
                    o.state.paint.maps = fm_scene::paint::Maps::Pbr;
                    o.state.paint.resolution = 64;
                    let image = o.add_image(waves(k));
                    // Two shapes show the same image, each with its own heights.
                    let shape = |mode, smooth, x: f32| fm_scene::DecalShape {
                        id: None,
                        geom: DecalGeom::Image {
                            image,
                            size: Vec2::splat(0.9),
                            mode,
                            invert: x > 0.0,
                            smooth,
                        },
                        fill: None,
                        opacity: 1.0,
                        softness: 0.0,
                        clip: None,
                        flip: true,
                        height: 0.02,
                        bevel: 0.05,
                        bevel_curve: Default::default(),
                        surface: Default::default(),
                    };
                    let front = |z: f32, shapes| fm_scene::Decal {
                        name: format!("{z}"),
                        mesh: o.node(o.root()).mesh.unwrap(),
                        to_decal: glam::Mat4::from_translation(glam::Vec3::Z * -z),
                        mirrored: None,
                        depth: 0.1,
                        max_angle: 80.0,
                        shapes,
                    };
                    let decals = vec![
                        front(1.0, vec![shape(ImageMode::Height, 4.0, 1.0)]),
                        front(-1.0, vec![shape(ImageMode::Mask, 0.0, 0.0)]),
                        front(1.0, vec![shape(ImageMode::Height, 2.0, 0.0)]),
                    ];
                    o.state.paint.decals = decals;
                    assert!(crate::baked_maps(&o).normal.is_some());
                }
            });
        }
    }

    /// The same with the pixels: whoever asks first decodes them, wherever it is.
    #[test]
    fn images_can_be_decoded_in_a_parallel_loop() {
        for threads in [4, 16] {
            ends(threads, || {
                for k in 0..100 {
                    let (o, g) = object(waves(k), ImageMode::Mask, Vec2::ONE, 0.0);
                    let fields = (0..64).into_par_iter().map(|_| ImageField::of(&o, &g));
                    assert!(fields.all(|f| f.is_some()));
                }
            });
        }
    }

    #[test]
    fn the_thickest_part_is_measured_between_pixels_too() {
        for (width, at) in [(1, 7), (2, 7), (4, 6), (5, 3), (3, 0)] {
            for upright in [false, true] {
                let v = image(16, 16, |x, y| {
                    let k = if upright { x } else { y };
                    (at..at + width).contains(&k) as u8 as f32
                });
                let (o, g) = object(png_of(16, 16, &v), ImageMode::Mask, Vec2::splat(1.6), 0.0);
                let t = ImageField::of(&o, &g).unwrap().thickness();
                assert!((t - width as f32 * 0.1).abs() < 1e-4, "{t}, not {width}");
            }
        }
    }

    #[test]
    fn reducing_averages() {
        let v: Vec<u16> = (0..2100 * 3)
            .map(|i| if i % 2100 < 1050 { 0 } else { 65535 })
            .collect();
        let pixels = SourcePixels {
            w: 2100,
            h: 3,
            v: &v,
            alpha: None,
            sixteen: true,
        };
        let s = decode(&stored_png(&pixels, ImageMode::Mask)).unwrap();
        assert_eq!((s.w, s.h), (1024, 1));
        assert!(s.v[..512].iter().all(|v| *v == 0.0) && s.v[512..].iter().all(|v| *v == 1.0));
    }

    #[test]
    fn the_middle_level_is_exact() {
        for (v, middle, white, want) in [
            (0, 128, 255, 0.0),
            (128, 128, 255, 0.5),
            (255, 128, 255, 1.0),
            (32768, 32768, 65535, 0.5),
            (65535, 32768, 65535, 1.0),
        ] {
            assert_eq!(level(v, middle, white), want);
        }
        assert!(!inside(level(127, 128, 255)) && inside(level(128, 128, 255)));
    }
}
