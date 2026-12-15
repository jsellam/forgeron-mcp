//! Per-object paint data (§4.5). Painting operations are added in M5.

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaintMode {
    #[default]
    Palette,
    Texture,
}

/// Paint data of one object.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PaintData {
    pub mode: PaintMode,
    /// Palette entries (index = face paint slot).
    pub palette: Vec<Rgba>,
}

impl PaintData {
    /// Color of a face given its palette slot.
    pub fn face_color(&self, slot: Option<u16>) -> Rgba {
        slot.and_then(|i| self.palette.get(i as usize).copied())
            .unwrap_or(Rgba::UNPAINTED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_colors() {
        assert_eq!(Rgba::parse("#FF8000"), Some(Rgba([255, 128, 0, 255])));
        assert_eq!(Rgba::parse("#ff800080"), Some(Rgba([255, 128, 0, 128])));
        assert_eq!(Rgba::parse("FF8000"), None);
        assert_eq!(Rgba([1, 2, 3, 255]).hex(), "#010203");
    }
}
