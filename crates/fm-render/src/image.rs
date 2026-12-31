//! Reading images (PNG, JPEG): reference pictures, which can be resized, and gray levels.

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

/// The gray levels of an image file, with all its precision.
#[derive(Debug, Clone, PartialEq)]
pub struct Gray16 {
    pub w: u32,
    pub h: u32,
    /// Luminance of each pixel, row by row from the top. 8-bit levels are times 257.
    pub v: Vec<u16>,
    /// Opacity of each pixel, when the file has any.
    pub alpha: Option<Vec<u16>>,
    /// Whether the file has 16 bits per value.
    pub sixteen: bool,
}

/// Decode a PNG (up to 16 bits per value) or JPEG file as gray levels. Colors give their
/// luminance (Rec. 709 weights, on the values as they are stored). Damaged and truncated
/// files are refused.
pub fn decode_gray16(bytes: &[u8]) -> Result<Gray16, String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        gray_png(bytes)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        gray_jpeg(bytes)
    } else {
        Err("not a PNG or JPEG file".into())
    }
}

/// Check the size that a file announces, before anything of that size is allocated. `packed`
/// is the least number of bytes that such an image takes in a file.
fn check_size(kind: &str, w: u32, h: u32, packed: usize, bytes: &[u8]) -> Result<(), String> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!(
            "image is {w}x{h} px; sides must be between 1 and {MAX_SIDE}"
        ));
    }
    if packed > bytes.len() {
        return Err(format!(
            "{kind}: the file is damaged or cut: {} bytes cannot hold {w}x{h} px",
            bytes.len()
        ));
    }
    Ok(())
}

fn luminance(c: &[u16]) -> u16 {
    let sum = c[0] as u32 * 2126 + c[1] as u32 * 7152 + c[2] as u32 * 722;
    ((sum + 5000) / 10000) as u16
}

fn gray_png(bytes: &[u8]) -> Result<Gray16, String> {
    let error = |e: png::DecodingError| format!("PNG: {e}");
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    // Palettes, levels of less than 8 bits and transparent colors become plain channels.
    dec.set_transformations(png::Transformations::EXPAND);
    let mut reader = dec.read_info().map_err(error)?;
    let (w, h) = reader.info().size();
    // Deflate shrinks at most 1032 times.
    check_size("PNG", w, h, reader.info().raw_bytes() / 1032, bytes)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG: image too large".to_string())?;
    let mut buf = vec![0; size];
    let info = reader.next_frame(&mut buf).map_err(error)?;
    reader.finish().map_err(error)?;
    let data = &buf[..info.buffer_size()];
    let sixteen = info.bit_depth == png::BitDepth::Sixteen;
    let channels = info.color_type.samples();
    let width = if sixteen { 2 } else { 1 };
    let pixel = |p: &[u8]| -> [u16; 4] {
        std::array::from_fn(|k| match p.chunks_exact(width).nth(k) {
            Some([v]) => *v as u16 * 257,
            Some([a, b]) => u16::from_be_bytes([*a, *b]),
            _ => 0,
        })
    };
    let pixels = data.chunks_exact(channels * width).map(pixel);
    let has_alpha = channels == 2 || channels == 4;
    let v: Vec<u16> = match channels {
        1 | 2 => pixels.clone().map(|p| p[0]).collect(),
        _ => pixels.clone().map(|p| luminance(&p)).collect(),
    };
    if v.len() != (w as usize) * (h as usize) {
        return Err("PNG: unexpected pixel count".into());
    }
    Ok(Gray16 {
        w,
        h,
        v,
        alpha: has_alpha.then(|| pixels.map(|p| p[channels - 1]).collect()),
        sixteen,
    })
}

fn gray_jpeg(bytes: &[u8]) -> Result<Gray16, String> {
    use zune_core::colorspace::ColorSpace;
    use zune_core::options::DecoderOptions;
    // Strict: otherwise what is missing from a file that is cut comes out grey.
    let opts = DecoderOptions::default()
        .set_strict_mode(true)
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_max_width(u16::MAX as usize)
        .set_max_height(u16::MAX as usize);
    let error = |e| format!("JPEG: {e:?}");
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(std::io::Cursor::new(bytes), opts);
    dec.decode_headers().map_err(error)?;
    let info = dec.info().ok_or_else(|| "JPEG: no header".to_string())?;
    let (w, h) = (info.width as u32, info.height as u32);
    // At least a bit for each block of 8x8 pixels.
    let blocks = w as usize * h as usize / 64;
    check_size("JPEG", w, h, blocks / 8, bytes)?;
    let data = dec.decode().map_err(error)?;
    let rgb = data.chunks_exact(3);
    let v: Vec<u16> = rgb
        .map(|c| luminance(&[c[0], c[1], c[2]].map(|v| v as u16 * 257)))
        .collect();
    if v.len() != (w as usize) * (h as usize) {
        return Err("JPEG: unexpected pixel count".into());
    }
    // Nothing else tells that the end is missing when a file is cut in its last block. A
    // thumbnail in the headers has an end mark too, but before the pixels of the image.
    let last = |mark: u8| bytes.windows(2).rposition(|w| w == [0xFF, mark]);
    if last(0xD9) < last(0xDA) {
        return Err("JPEG: the file is damaged or cut: its end is missing".into());
    }
    Ok(Gray16 {
        w,
        h,
        v,
        alpha: None,
        sixteen: false,
    })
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

    /// A PNG of these bytes, 5 pixels wide unless said otherwise, 1 high.
    fn png_of(
        w: u32,
        color: png::ColorType,
        depth: png::BitDepth,
        data: &[u8],
        extra: impl FnOnce(&mut png::Encoder<&mut Vec<u8>>),
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, 1);
        enc.set_color(color);
        enc.set_depth(depth);
        extra(&mut enc);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        out
    }

    #[test]
    fn unusual_pngs_are_read_as_gray() {
        use png::{BitDepth::*, ColorType::*};
        let read = |bytes: Vec<u8>| {
            let g = decode_gray16(&bytes).unwrap();
            assert_eq!((g.w * g.h) as usize, g.v.len());
            (g.v, g.alpha, g.sixteen)
        };
        let k = |v: &[u16]| v.iter().map(|v| v * 257).collect::<Vec<u16>>();
        let plain = |w, color, depth, data: &[u8]| read(png_of(w, color, depth, data, |_| {}));
        let trns = |w, color, depth, data: &[u8], t: &[u8]| {
            let t = t.to_vec();
            read(png_of(w, color, depth, data, move |e| e.set_trns(t)))
        };

        // Gray of 1, 2 and 4 bits: the levels are spread from black to white.
        assert_eq!(
            plain(5, Grayscale, One, &[0b1010_1000]),
            (k(&[255, 0, 255, 0, 255]), None, false)
        );
        assert_eq!(
            plain(5, Grayscale, Two, &[0b0001_1011, 0b0100_0000]),
            (k(&[0, 85, 170, 255, 85]), None, false)
        );
        assert_eq!(
            plain(3, Grayscale, Four, &[0x07, 0xF0]),
            (k(&[0, 119, 255]), None, false)
        );
        // One of the levels is transparent.
        assert_eq!(
            trns(5, Grayscale, Two, &[0b0001_1011, 0b0100_0000], &[0, 1]),
            (
                k(&[0, 85, 170, 255, 85]),
                Some(k(&[255, 0, 255, 255, 0])),
                false
            )
        );
        assert_eq!(
            trns(3, Grayscale, Eight, &[0, 128, 255], &[0, 128]),
            (k(&[0, 128, 255]), Some(k(&[255, 0, 255])), false)
        );
        assert_eq!(
            trns(
                2,
                Grayscale,
                Sixteen,
                &[0x12, 0x34, 0x12, 0x35],
                &[0x12, 0x34]
            ),
            (vec![0x1234, 0x1235], Some(vec![0, 0xFFFF]), true)
        );
        // 16 bits, with and without transparency, gray and colors.
        assert_eq!(
            plain(2, Grayscale, Sixteen, &[0x80, 0x00, 0x80, 0x01]),
            (vec![0x8000, 0x8001], None, true)
        );
        assert_eq!(
            plain(1, GrayscaleAlpha, Sixteen, &[0x12, 0x34, 0x56, 0x78]),
            (vec![0x1234], Some(vec![0x5678]), true)
        );
        assert_eq!(
            plain(1, Rgba, Sixteen, &[1, 2, 1, 2, 1, 2, 0xAB, 0xCD]),
            (vec![0x0102], Some(vec![0xABCD]), true)
        );
        assert_eq!(
            trns(
                2,
                Rgb,
                Sixteen,
                &[1, 2, 1, 2, 1, 2, 1, 2, 1, 2, 1, 3],
                &[1, 2, 1, 2, 1, 2]
            )
            .1,
            Some(vec![0, 0xFFFF])
        );
        assert_eq!(
            plain(1, GrayscaleAlpha, Eight, &[7, 9]),
            (k(&[7]), Some(k(&[9])), false)
        );
        // Colors: green looks lighter than red, and red than blue.
        assert_eq!(
            plain(3, Rgb, Eight, &[255, 0, 0, 0, 255, 0, 0, 0, 255]).0,
            [13933, 46871, 4732]
        );
        // A palette, whose second color is half transparent.
        let bytes = png_of(3, Indexed, Two, &[0b0001_1000], |e| {
            e.set_palette(vec![0, 0, 0, 200, 200, 200, 255, 255, 255]);
            e.set_trns(vec![255, 100]);
        });
        assert_eq!(
            read(bytes),
            (k(&[0, 200, 255]), Some(k(&[255, 100, 255])), false)
        );
    }

    #[test]
    fn jpegs_are_read_as_gray() {
        let colors = include_bytes!("../tests/fixtures/colors.jpg");
        let g = decode_gray16(colors).unwrap();
        assert_eq!((g.w, g.h, g.sixteen), (32, 32, false));
        assert_eq!(g.alpha, None);
        // Red, green, blue and white quarters.
        for (x, y, want) in [(8, 8, 54), (24, 8, 182), (8, 24, 18), (24, 24, 255)] {
            let v = g.v[y * 32 + x] / 257;
            assert!(v.abs_diff(want) <= 3, "{v}, not {want}");
        }
        let gray = include_bytes!("../tests/fixtures/gray.jpg");
        let g = decode_gray16(gray).unwrap();
        assert_eq!((g.w, g.h), (32, 16));
        for x in 0..32 {
            assert!((g.v[8 * 32 + x] / 257).abs_diff(x as u16 * 8) <= 4);
        }
    }

    #[test]
    fn broken_files_give_errors() {
        let mut cv = Canvas::new(40, 30, [0, 0, 0, 255]);
        for i in 0..1200 {
            let v = (i * 7919 % 251) as u8;
            cv.put(i % 40, i / 40, [v, v / 2, 255 - v, 255]);
        }
        let png = cv.to_png();
        for file in [
            &png[..],
            include_bytes!("../tests/fixtures/colors.jpg"),
            include_bytes!("../tests/fixtures/gray.jpg"),
        ] {
            assert!(decode_gray16(file).is_ok());
            for n in 0..file.len() {
                assert!(decode_gray16(&file[..n]).is_err(), "cut at {n}");
            }
            // Damaged anywhere: an error, or an image of a size that is accepted.
            for i in 0..file.len() {
                let mut bad = file.to_vec();
                bad[i] ^= 0xFF;
                if let Ok(g) = decode_gray16(&bad) {
                    assert!(g.w.max(g.h) <= MAX_SIDE);
                    assert_eq!(g.v.len(), (g.w * g.h) as usize);
                }
            }
        }
        for bytes in [&b""[..], b"GIF89a", b"\x89PNG\r\n\x1a\n", b"\xFF\xD8"] {
            assert!(decode_gray16(bytes).is_err());
        }
    }

    #[test]
    fn huge_sizes_are_refused_before_reading_pixels() {
        let header = |w: u32, h: u32| {
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Sixteen);
            // The header, and some of the pixels it announces.
            let writer = enc.write_header().unwrap();
            drop(writer);
            let mut end = out.split_off(33);
            out.extend([0, 0, 0, 4]);
            out.extend(b"IDAT\x78\x9c\x01\x00\x00\x00\x00\x00");
            out.append(&mut end);
            out
        };
        let e = decode_gray16(&header(MAX_SIDE + 1, 1)).unwrap_err();
        assert!(e.contains("8193x1") && e.contains("8192"), "{e}");
        let e = decode_gray16(&header(MAX_SIDE, MAX_SIDE)).unwrap_err();
        assert!(e.contains("damaged or cut"), "{e}");
        // The same for a JPEG: its height and width are in the frame header.
        let mut jpeg = include_bytes!("../tests/fixtures/colors.jpg").to_vec();
        let sof = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        jpeg[sof + 5..sof + 9].copy_from_slice(&[0x20, 0x00, 0x20, 0x00]);
        let e = decode_gray16(&jpeg).unwrap_err();
        assert!(e.contains("damaged or cut"), "{e}");
        jpeg[sof + 5..sof + 9].copy_from_slice(&[0x20, 0x01, 0x20, 0x00]);
        let e = decode_gray16(&jpeg).unwrap_err();
        assert!(e.contains("8192x8193"), "{e}");
    }
}
