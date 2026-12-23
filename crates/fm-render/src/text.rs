//! Text labels with the embedded font (Space Mono, SIL OFL 1.1).

use crate::canvas::{Canvas, Color};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

static FONT_BYTES: &[u8] = include_bytes!("../../../assets/fonts/SpaceMono-Regular.ttf");

fn font() -> &'static fontdue::Font {
    static F: OnceLock<fontdue::Font> = OnceLock::new();
    F.get_or_init(|| {
        fontdue::Font::from_bytes(FONT_BYTES, fontdue::FontSettings::default())
            .expect("embedded font")
    })
}

type Glyph = (fontdue::Metrics, Vec<u8>);

fn glyph(c: char, px: f32) -> Glyph {
    static CACHE: OnceLock<Mutex<HashMap<(char, u32), Glyph>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (c, px.to_bits());
    if let Some(g) = cache.lock().unwrap().get(&key) {
        return g.clone();
    }
    let g = font().rasterize(c, px);
    cache.lock().unwrap().insert(key, g.clone());
    g
}

/// Width and height (ascent + descent) of a single-line string.
pub fn measure(text: &str, px: f32) -> (i32, i32) {
    let w: f32 = text.chars().map(|c| glyph(c, px).0.advance_width).sum();
    let lm = font().horizontal_line_metrics(px).unwrap();
    (w.ceil() as i32, (lm.ascent - lm.descent).ceil() as i32)
}

/// Draw text with its top-left corner at (x, y).
pub fn draw(cv: &mut Canvas, x: i32, y: i32, text: &str, px: f32, color: Color) {
    let lm = font().horizontal_line_metrics(px).unwrap();
    let baseline = y as f32 + lm.ascent;
    let mut pen = x as f32;
    for c in text.chars() {
        let (m, bmp) = glyph(c, px);
        let gx = (pen + m.xmin as f32).round() as i32;
        let gy = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
        for row in 0..m.height {
            for col in 0..m.width {
                let a = bmp[row * m.width + col];
                if a > 0 {
                    cv.blend(gx + col as i32, gy + row as i32, color, a as f32 / 255.0);
                }
            }
        }
        pen += m.advance_width;
    }
}

/// Draw a label on a filled box, centered at (cx, cy).
pub fn label_centered(
    cv: &mut Canvas,
    cx: i32,
    cy: i32,
    text: &str,
    px: f32,
    fg: Color,
    bg: Color,
) {
    let (w, h) = measure(text, px);
    let (x0, y0) = (cx - w / 2 - 2, cy - h / 2 - 1);
    cv.fill_rect(x0, y0, x0 + w + 4, y0 + h + 2, bg);
    draw(cv, x0 + 2, y0 + 1, text, px, fg);
}

/// Draw a label on a filled box with its top-left at (x, y). Returns its size.
pub fn label_at(
    cv: &mut Canvas,
    x: i32,
    y: i32,
    text: &str,
    px: f32,
    fg: Color,
    bg: Color,
) -> (i32, i32) {
    let (w, h) = measure(text, px);
    cv.fill_rect(x, y, x + w + 4, y + h + 2, bg);
    draw(cv, x + 2, y + 1, text, px, fg);
    (w + 4, h + 2)
}
