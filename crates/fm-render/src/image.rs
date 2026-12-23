//! Reading reference images (PNG, JPEG) and resizing them.

use crate::canvas::{Canvas, Color};

/// An RGBA image.
#[derive(Debug, Clone, PartialEq)]
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub px: Vec<Color>,
}

/// Largest side accepted (pixels).
pub const MAX_SIDE: u32 = 8192;

impl Rgba {
    pub fn get(&self, x: u32, y: u32) -> Color {
        self.px[(y * self.w + x) as usize]
    }

    /// Resize with area averaging (downscale) or bilinear sampling (upscale).
    pub fn resize(&self, w: u32, h: u32) -> Rgba {
        let (w, h) = (w.max(1), h.max(1));
        let (sx, sy) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                if sx > 1.0 || sy > 1.0 {
                    // average the source box
                    let (x0, x1) = (
                        (x as f32 * sx) as u32,
                        (((x + 1) as f32 * sx).ceil() as u32).min(self.w),
                    );
                    let (y0, y1) = (
                        (y as f32 * sy) as u32,
                        (((y + 1) as f32 * sy).ceil() as u32).min(self.h),
                    );
                    let mut acc = [0u32; 4];
                    let mut n = 0;
                    for yy in y0..y1.max(y0 + 1).min(self.h) {
                        for xx in x0..x1.max(x0 + 1).min(self.w) {
                            let c = self.get(xx, yy);
                            for k in 0..4 {
                                acc[k] += c[k] as u32;
                            }
                            n += 1;
                        }
                    }
                    px.push(acc.map(|a| (a / n.max(1)) as u8));
                } else {
                    let fx = ((x as f32 + 0.5) * sx - 0.5).clamp(0.0, (self.w - 1) as f32);
                    let fy = ((y as f32 + 0.5) * sy - 0.5).clamp(0.0, (self.h - 1) as f32);
                    let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
                    let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
                    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
                    let (a, b, c, d) = (
                        self.get(x0, y0),
                        self.get(x1, y0),
                        self.get(x0, y1),
                        self.get(x1, y1),
                    );
                    let mut o = [0u8; 4];
                    for k in 0..4 {
                        let top = a[k] as f32 * (1.0 - tx) + b[k] as f32 * tx;
                        let bot = c[k] as f32 * (1.0 - tx) + d[k] as f32 * tx;
                        o[k] = (top * (1.0 - ty) + bot * ty).round() as u8;
                    }
                    px.push(o);
                }
            }
        }
        Rgba { w, h, px }
    }

    /// As a canvas (alpha composited over white).
    pub fn to_canvas(&self) -> Canvas {
        let mut cv = Canvas::new(self.w, self.h, [255, 255, 255, 255]);
        for (i, c) in self.px.iter().enumerate() {
            let a = c[3] as f32 / 255.0;
            let m = |k: usize| (c[k] as f32 * a + 255.0 * (1.0 - a)).round() as u8;
            cv.color[i] = [m(0), m(1), m(2), 255];
        }
        cv
    }
}

/// Decode a PNG or JPEG file's bytes.
pub fn decode(bytes: &[u8]) -> Result<Rgba, String> {
    let img = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        decode_png(bytes)?
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        decode_jpeg(bytes)?
    } else {
        return Err("not a PNG or JPEG file".into());
    };
    if img.w == 0 || img.h == 0 || img.w > MAX_SIDE || img.h > MAX_SIDE {
        return Err(format!(
            "image is {}x{} px; sides must be between 1 and {MAX_SIDE}",
            img.w, img.h
        ));
    }
    Ok(img)
}

fn decode_png(bytes: &[u8]) -> Result<Rgba, String> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().map_err(|e| format!("PNG: {e}"))?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!(
            "image is {w}x{h} px; sides must be at most {MAX_SIDE}"
        ));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG: image too large".to_string())?;
    let mut buf = vec![0; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("PNG: {e}"))?;
    let data = &buf[..info.buffer_size()];
    let px: Vec<Color> = match info.color_type {
        png::ColorType::Rgba => data
            .chunks_exact(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect(),
        png::ColorType::Rgb => data
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .chunks_exact(2)
            .map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => data.iter().map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("PNG: unexpanded palette".into()),
    };
    if px.len() != (info.width * info.height) as usize {
        return Err("PNG: unexpected pixel count".into());
    }
    Ok(Rgba {
        w: info.width,
        h: info.height,
        px,
    })
}

fn decode_jpeg(bytes: &[u8]) -> Result<Rgba, String> {
    use zune_core::colorspace::ColorSpace;
    use zune_core::options::DecoderOptions;
    let opts = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(MAX_SIDE as usize)
        .set_max_height(MAX_SIDE as usize);
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(std::io::Cursor::new(bytes), opts);
    let data = dec.decode().map_err(|e| format!("JPEG: {e:?}"))?;
    let info = dec.info().ok_or_else(|| "JPEG: no header".to_string())?;
    let (w, h) = (info.width as u32, info.height as u32);
    let px: Vec<Color> = data
        .chunks_exact(4)
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect();
    if px.len() != (w * h) as usize {
        return Err("JPEG: unexpected pixel count".into());
    }
    Ok(Rgba { w, h, px })
}

/// A plain background: the median border color, if at least 90% of border
/// pixels are within `tol` (per channel) of it.
pub fn plain_background(img: &Rgba, tol: u8) -> Option<Color> {
    let mut border = Vec::new();
    for x in 0..img.w {
        border.push(img.get(x, 0));
        border.push(img.get(x, img.h - 1));
    }
    for y in 0..img.h {
        border.push(img.get(0, y));
        border.push(img.get(img.w - 1, y));
    }
    let med = |k: usize| {
        let mut v: Vec<u8> = border.iter().map(|c| c[k]).collect();
        v.sort_unstable();
        v[v.len() / 2]
    };
    let bg = [med(0), med(1), med(2), 255];
    let close = border.iter().filter(|c| color_close(**c, bg, tol)).count();
    (close * 10 >= border.len() * 9).then_some(bg)
}

pub fn color_close(a: Color, b: Color, tol: u8) -> bool {
    (0..3).all(|k| a[k].abs_diff(b[k]) <= tol)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_roundtrip_and_resize() {
        let mut cv = Canvas::new(8, 4, [10, 20, 30, 255]);
        cv.put(1, 1, [200, 100, 50, 255]);
        let img = decode(&cv.to_png()).unwrap();
        assert_eq!((img.w, img.h), (8, 4));
        assert_eq!(img.get(1, 1), [200, 100, 50, 255]);
        let small = img.resize(4, 2);
        assert_eq!((small.w, small.h), (4, 2));
        let big = img.resize(16, 8);
        assert_eq!(big.get(15, 7), [10, 20, 30, 255]);
        assert_eq!(plain_background(&img, 8), Some([10, 20, 30, 255]));
        assert!(decode(b"GIF89a").is_err());
    }
}
