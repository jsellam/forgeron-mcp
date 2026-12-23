//! Pixel buffers, triangle and line rasterization, PNG encoding.

/// RGBA8 color.
pub type Color = [u8; 4];

/// ID buffer entry: 0 = background, otherwise `(item + 1) << 32 | face`.
pub type PixelId = u64;

pub fn pack_id(item: usize, face: u32) -> PixelId {
    ((item as u64 + 1) << 32) | face as u64
}

pub fn unpack_id(id: PixelId) -> Option<(usize, u32)> {
    if id == 0 {
        None
    } else {
        Some(((id >> 32) as usize - 1, id as u32))
    }
}

/// A render target with color, depth and face-ID planes.
#[derive(Clone)]
pub struct Canvas {
    pub w: u32,
    pub h: u32,
    pub color: Vec<Color>,
    pub depth: Vec<f32>,
    pub ids: Vec<PixelId>,
}

impl Canvas {
    pub fn new(w: u32, h: u32, bg: Color) -> Self {
        let n = (w * h) as usize;
        Canvas {
            w,
            h,
            color: vec![bg; n],
            depth: vec![f32::INFINITY; n],
            ids: vec![0; n],
        }
    }

    #[inline]
    pub fn idx(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            None
        } else {
            Some((y as u32 * self.w + x as u32) as usize)
        }
    }

    #[inline]
    pub fn put(&mut self, x: i32, y: i32, c: Color) {
        if let Some(i) = self.idx(x, y) {
            self.color[i] = c;
        }
    }

    /// Alpha-blend a color.
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, c: Color, a: f32) {
        if let Some(i) = self.idx(x, y) {
            let d = self.color[i];
            let mut o = d;
            for k in 0..3 {
                o[k] = (d[k] as f32 * (1.0 - a) + c[k] as f32 * a).round() as u8;
            }
            self.color[i] = o;
        }
    }

    pub fn fill_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: Color) {
        for y in y0.max(0)..y1.min(self.h as i32) {
            for x in x0.max(0)..x1.min(self.w as i32) {
                self.put(x, y, c);
            }
        }
    }

    /// Copy `src` into this canvas at (`ox`, `oy`) (color only).
    pub fn blit(&mut self, src: &Canvas, ox: i32, oy: i32) {
        for y in 0..src.h as i32 {
            for x in 0..src.w as i32 {
                let c = src.color[(y as u32 * src.w + x as u32) as usize];
                self.put(ox + x, oy + y, c);
            }
        }
    }

    pub fn to_png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, self.w, self.h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(png::Compression::Balanced);
            let mut wr = enc.write_header().expect("png header");
            let data: Vec<u8> = self.color.iter().flat_map(|c| [c[0], c[1], c[2]]).collect();
            wr.write_image_data(&data).expect("png data");
        }
        out
    }
}

/// A projected vertex: screen x, y (pixels), depth (smaller = nearer) and `w`,
/// the view depth used for perspective-correct interpolation (1 in orthographic
/// views).
#[derive(Debug, Clone, Copy)]
pub struct SVert {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

#[inline]
fn edge(a: SVert, b: SVert, px: f32, py: f32) -> f32 {
    (b.x - a.x) * (py - a.y) - (b.y - a.y) * (px - a.x)
}

/// Rasterize a triangle with the top-left fill rule. `frag(x, y, w0, w1, w2)`
/// is called for covered pixels that pass the depth test and returns the color
/// (or None to discard). Depth and ID are written on success.
pub fn triangle<F>(cv: &mut Canvas, v: [SVert; 3], id: PixelId, mut frag: F)
where
    F: FnMut(i32, i32, [f32; 3]) -> Option<Color>,
{
    let area = edge(v[0], v[1], v[2].x, v[2].y);
    if area.abs() < 1e-9 {
        return;
    }
    // Normalize to positive orientation so the fill rule works on both windings.
    // `swapped` restores the caller's vertex order for the barycentrics.
    let swapped = area < 0.0;
    let (v, area) = if swapped {
        ([v[0], v[2], v[1]], -area)
    } else {
        (v, area)
    };
    let min_x = v
        .iter()
        .map(|p| p.x)
        .fold(f32::INFINITY, f32::min)
        .floor()
        .max(0.0) as i32;
    let max_x = v
        .iter()
        .map(|p| p.x)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil()
        .min(cv.w as f32 - 1.0) as i32;
    let min_y = v
        .iter()
        .map(|p| p.y)
        .fold(f32::INFINITY, f32::min)
        .floor()
        .max(0.0) as i32;
    let max_y = v
        .iter()
        .map(|p| p.y)
        .fold(f32::NEG_INFINITY, f32::max)
        .ceil()
        .min(cv.h as f32 - 1.0) as i32;
    if min_x > max_x || min_y > max_y {
        return;
    }
    // Top-left rule. With y down and positive area the triangle is clockwise on
    // screen: a top edge runs right (dy = 0, dx > 0), a left edge runs up (dy < 0).
    let is_top_left = |a: SVert, b: SVert| -> bool {
        let dy = b.y - a.y;
        let dx = b.x - a.x;
        (dy == 0.0 && dx > 0.0) || dy < 0.0
    };
    let bias = [
        if is_top_left(v[1], v[2]) { 0.0 } else { -1e-7 },
        if is_top_left(v[2], v[0]) { 0.0 } else { -1e-7 },
        if is_top_left(v[0], v[1]) { 0.0 } else { -1e-7 },
    ];
    let persp = v.iter().any(|p| (p.w - 1.0).abs() > 1e-6);
    for y in min_y..=max_y {
        let py = y as f32 + 0.5;
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let w0 = edge(v[1], v[2], px, py);
            let w1 = edge(v[2], v[0], px, py);
            let w2 = edge(v[0], v[1], px, py);
            let inside = |w: f32, b: f32| if b == 0.0 { w >= 0.0 } else { w > 0.0 };
            if !(inside(w0, bias[0]) && inside(w1, bias[1]) && inside(w2, bias[2])) {
                continue;
            }
            let (mut b0, mut b1, mut b2) = (w0 / area, w1 / area, w2 / area);
            if persp {
                // Perspective-correct weights: interpolate attribute/w and 1/w.
                let (q0, q1, q2) = (b0 / v[0].w, b1 / v[1].w, b2 / v[2].w);
                let sum = q0 + q1 + q2;
                (b0, b1, b2) = (q0 / sum, q1 / sum, q2 / sum);
            }
            let z = b0 * v[0].z + b1 * v[1].z + b2 * v[2].z;
            let i = (y as u32 * cv.w + x as u32) as usize;
            if z >= cv.depth[i] {
                continue;
            }
            let bary = if swapped { [b0, b2, b1] } else { [b0, b1, b2] };
            if let Some(c) = frag(x, y, bary) {
                cv.depth[i] = z;
                cv.color[i] = c;
                cv.ids[i] = id;
            }
        }
    }
}

/// Depth-tested line (DDA). Pixels nearer than `depth + bias` are drawn.
pub fn line_depth(cv: &mut Canvas, a: SVert, b: SVert, bias: f32, c: Color, width: u32) {
    let steps = (b.x - a.x).abs().max((b.y - a.y).abs()).ceil().max(1.0) as i32;
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = a.x + (b.x - a.x) * t;
        let y = a.y + (b.y - a.y) * t;
        let z = a.z + (b.z - a.z) * t;
        let (xi, yi) = (x.floor() as i32, y.floor() as i32);
        let r = width as i32 / 2;
        for dy in -r..=(width as i32 - 1 - r) {
            for dx in -r..=(width as i32 - 1 - r) {
                if let Some(i) = cv.idx(xi + dx, yi + dy) {
                    // Compare against the nearest depth in a 3x3 neighbourhood so
                    // silhouette edges are not lost to sampling.
                    let mut d = cv.depth[i];
                    for (ox, oy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                        if let Some(j) = cv.idx(xi + dx + ox, yi + dy + oy) {
                            d = d.max(if cv.depth[j].is_finite() {
                                cv.depth[j]
                            } else {
                                d
                            });
                        }
                    }
                    if z <= d + bias || !cv.depth[i].is_finite() {
                        cv.color[i] = c;
                    }
                }
            }
        }
    }
}

/// Line without depth test.
pub fn line(cv: &mut Canvas, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, width: u32) {
    let steps = (x1 - x0).abs().max((y1 - y0).abs()).ceil().max(1.0) as i32;
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let x = (x0 + (x1 - x0) * t).floor() as i32;
        let y = (y0 + (y1 - y0) * t).floor() as i32;
        let r = width as i32 / 2;
        for dy in -r..=(width as i32 - 1 - r) {
            for dx in -r..=(width as i32 - 1 - r) {
                cv.put(x + dx, y + dy, c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn barycentrics_follow_the_callers_vertex_order() {
        // Same triangle in both windings: the barycentric weight of each input vertex
        // must peak near that vertex.
        for flip in [false, true] {
            let mut cv = Canvas::new(32, 32, [0, 0, 0, 255]);
            let a = SVert {
                x: 2.0,
                y: 2.0,
                z: 0.5,
                w: 1.0,
            };
            let b = SVert {
                x: 30.0,
                y: 2.0,
                z: 0.5,
                w: 1.0,
            };
            let c = SVert {
                x: 2.0,
                y: 30.0,
                z: 0.5,
                w: 1.0,
            };
            let tri = if flip { [a, c, b] } else { [a, b, c] };
            let mut near = [0.0f32; 3];
            triangle(&mut cv, tri, 1, |x, y, w| {
                if x == 26 && y == 3 {
                    near = w;
                }
                Some([255, 255, 255, 255])
            });
            let bi = if flip { 2 } else { 1 }; // index of vertex `b` in the input
            assert!(near[bi] > 0.8, "flip={flip}: {near:?}");
        }
    }
}
