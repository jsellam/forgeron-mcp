//! Per-object paint data (§4.5, §10).

use crate::object::NodeId;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

/// An RGBA8 color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    pub const UNPAINTED: Rgba = Rgba([180, 180, 180, 255]);

    /// Parse `#RRGGBB` or `#RRGGBBAA`.
    pub fn parse(s: &str) -> Option<Rgba> {
        let h = s.strip_prefix('#')?;
        if !(h.len() == 6 || h.len() == 8) || !h.is_ascii() {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
        Some(Rgba([
            byte(0)?,
            byte(2)?,
            byte(4)?,
            if h.len() == 8 { byte(6)? } else { 255 },
        ]))
    }

    pub fn hex(self) -> String {
        let [r, g, b, a] = self.0;
        if a == 255 {
            format!("#{r:02X}{g:02X}{b:02X}")
        } else {
            format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PaintMode {
    #[default]
    Palette,
    Texture,
}

/// Maximum palette entries.
pub const PALETTE_MAX: usize = 256;
/// Palette texture layout: 32 columns of 4×4 px cells, 128×64 px. Cells 0-255 hold the
/// palette; cell 256 holds the unpainted color. Every pixel of a cell has its color, so
/// sampling the cell center is exact with nearest or bilinear filtering.
pub const PALETTE_COLS: u32 = 32;
/// Rows used by palette entries (the unpainted cell starts the next row).
pub const PALETTE_ROWS: u32 = 8;
pub const PALETTE_CELL: u32 = 4;
pub const UNPAINTED_CELL: u32 = 256;

/// Coordinate space of a gradient.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PaintSpace {
    #[default]
    World,
    Local,
}

/// What a paint operation does to its faces. Every kind fully determines the color, so
/// a face shows the last operation applied to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PaintKind {
    Fill {
        color: Rgba,
    },
    /// Linear gradient along `axis` (unit) in `space`, `from` at `range[0]`, `to` at
    /// `range[1]` (ranges are resolved when painting, so later edits do not move them).
    Gradient {
        from: Rgba,
        to: Rgba,
        axis: Vec3,
        space: PaintSpace,
        range: [f32; 2],
    },
    /// `base` modulated by 3D value noise in world space: variation in 0-1, feature
    /// size `scale` in meters.
    Noise {
        base: Rgba,
        variation: f32,
        scale: f32,
        seed: u32,
    },
}

/// A texture-mode paint operation. Faces refer to it by index through `Face::paint`
/// (in texture mode `Face::paint` is an op index, in palette mode a palette index), so
/// faces split or derived by modeling operations keep their paint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaintOp {
    /// Node whose world transform defines world space (gradient, noise).
    pub node: Option<NodeId>,
    pub kind: PaintKind,
}

/// Paint data of one object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaintData {
    pub mode: PaintMode,
    /// Palette entries (index = face paint slot).
    pub palette: Vec<Rgba>,
    /// Texture-mode operations, applied in order.
    pub ops: Vec<PaintOp>,
    /// Texture resolution (power of two, 64-4096).
    pub resolution: u32,
    /// Dilation of island borders when baking, in pixels.
    pub padding: u32,
}

impl Default for PaintData {
    fn default() -> Self {
        PaintData {
            mode: PaintMode::Palette,
            palette: Vec::new(),
            ops: Vec::new(),
            resolution: 512,
            padding: 4,
        }
    }
}

impl PaintData {
    /// Color of a face given its palette slot.
    pub fn face_color(&self, slot: Option<u16>) -> Rgba {
        slot.and_then(|i| self.palette.get(i as usize).copied())
            .unwrap_or(Rgba::UNPAINTED)
    }

    /// Index of `color` in the palette, adding it if needed. `None` when the palette is full.
    pub fn find_or_add(&mut self, color: Rgba) -> Option<u16> {
        if let Some(i) = self.palette.iter().position(|&c| c == color) {
            return Some(i as u16);
        }
        if self.palette.len() >= PALETTE_MAX {
            return None;
        }
        self.palette.push(color);
        Some((self.palette.len() - 1) as u16)
    }

    /// UV of the center of a palette cell (`None` = the unpainted cell).
    pub fn palette_uv(slot: Option<u16>) -> Vec2 {
        let cell = slot.map(|s| s as u32).unwrap_or(UNPAINTED_CELL);
        let (cx, cy) = (cell % PALETTE_COLS, cell / PALETTE_COLS);
        let (w, h) = (
            (PALETTE_COLS * PALETTE_CELL) as f32,
            ((PALETTE_ROWS + 1) * PALETTE_CELL).next_power_of_two() as f32,
        );
        Vec2::new(
            (cx * PALETTE_CELL) as f32 + PALETTE_CELL as f32 * 0.5,
            (cy * PALETTE_CELL) as f32 + PALETTE_CELL as f32 * 0.5,
        ) / Vec2::new(w, h)
    }

    /// The palette as an RGBA texture (see [`PALETTE_COLS`]).
    pub fn palette_texture(&self) -> Texture {
        let w = PALETTE_COLS * PALETTE_CELL;
        let h = ((PALETTE_ROWS + 1) * PALETTE_CELL).next_power_of_two();
        let mut t = Texture {
            width: w,
            height: h,
            rgba: vec![Rgba::UNPAINTED.0; (w * h) as usize],
        };
        for cell in 0..=UNPAINTED_CELL {
            let c = if cell == UNPAINTED_CELL {
                Rgba::UNPAINTED
            } else {
                match self.palette.get(cell as usize) {
                    Some(c) => *c,
                    None => continue,
                }
            };
            let (cx, cy) = (cell % PALETTE_COLS, cell / PALETTE_COLS);
            for y in 0..PALETTE_CELL {
                for x in 0..PALETTE_CELL {
                    let i = ((cy * PALETTE_CELL + y) * w + cx * PALETTE_CELL + x) as usize;
                    t.rgba[i] = c.0;
                }
            }
        }
        t
    }
}

/// An RGBA8 image (row-major, top row first).
#[derive(Debug, Clone, PartialEq)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<[u8; 4]>,
}

impl Texture {
    /// Sample at a UV (v down), nearest texel, clamped.
    pub fn sample_nearest(&self, uv: Vec2) -> [u8; 4] {
        let x = ((uv.x * self.width as f32).floor() as i64).clamp(0, self.width as i64 - 1) as u32;
        let y =
            ((uv.y * self.height as f32).floor() as i64).clamp(0, self.height as i64 - 1) as u32;
        self.rgba[(y * self.width + x) as usize]
    }

    /// Bilinear sample at a UV (v down), clamped to the edge like the glTF export sampler.
    pub fn sample_bilinear(&self, uv: Vec2) -> [u8; 4] {
        let (w, h) = (self.width as i64, self.height as i64);
        let x = uv.x * self.width as f32 - 0.5;
        let y = uv.y * self.height as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let px = |xi: i64, yi: i64| {
            let (xi, yi) = (xi.clamp(0, w - 1), yi.clamp(0, h - 1));
            self.rgba[(yi * w + xi) as usize]
        };
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (a, b, c, d) = (
            px(x0, y0),
            px(x0 + 1, y0),
            px(x0, y0 + 1),
            px(x0 + 1, y0 + 1),
        );
        std::array::from_fn(|k| {
            let top = a[k] as f32 * (1.0 - fx) + b[k] as f32 * fx;
            let bot = c[k] as f32 * (1.0 - fx) + d[k] as f32 * fx;
            (top * (1.0 - fy) + bot * fy).round() as u8
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_uvs_sample_their_own_cell() {
        let mut p = PaintData::default();
        for i in 0..PALETTE_MAX {
            assert!(
                p.find_or_add(Rgba([i as u8, 255 - i as u8, 7, 255]))
                    .is_some()
            );
        }
        assert_eq!(p.find_or_add(Rgba([1, 2, 3, 255])), None);
        let t = p.palette_texture();
        assert_eq!((t.width, t.height), (128, 64));
        for i in 0..PALETTE_MAX as u16 {
            let uv = PaintData::palette_uv(Some(i));
            assert_eq!(t.sample_nearest(uv), p.palette[i as usize].0);
            assert_eq!(t.sample_bilinear(uv), p.palette[i as usize].0);
        }
        assert_eq!(
            t.sample_bilinear(PaintData::palette_uv(None)),
            Rgba::UNPAINTED.0
        );
    }

    #[test]
    fn parse_colors() {
        assert_eq!(Rgba::parse("#FF8000"), Some(Rgba([255, 128, 0, 255])));
        assert_eq!(Rgba::parse("#ff800080"), Some(Rgba([255, 128, 0, 128])));
        assert_eq!(Rgba::parse("FF8000"), None);
        assert_eq!(Rgba([1, 2, 3, 255]).hex(), "#010203");
    }
}
