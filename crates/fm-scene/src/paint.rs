//! Per-object paint data (§4.5, §10).

use crate::decal::Decal;
use crate::object::NodeId;
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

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

// Stored in files of every version: append variants only.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PaintMode {
    #[default]
    Palette,
    Texture,
}

/// The textures an object is made of.
// Stored in files of every version: append variants only.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Maps {
    /// One color texture on a matte material. Occlusion and edges are painted into it.
    #[default]
    Color,
    /// Every map a glTF material can use.
    Pbr,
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
// Stored in files of every version: append variants only.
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
// Stored in files of every version: append variants only.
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
    /// Noise (optionally domain-warped) mapped through color stops. `scale` is the
    /// feature size in meters, `stretch` multiplies it per axis (in `space`).
    Ramp {
        colors: Vec<Rgba>,
        scale: f32,
        stretch: Vec3,
        warp: f32,
        seed: u32,
        space: PaintSpace,
    },
    /// A procedural pattern projected on each face's dominant plane (in `space`):
    /// cells of `size` meters separated by `gap` meters of `gap_color`, each cell
    /// picking its color from the `colors` ramp, with `grain` (0-1) inner variation.
    Pattern {
        pattern: PatternKind,
        size: Vec2,
        gap: f32,
        gap_color: Rgba,
        colors: Vec<Rgba>,
        grain: f32,
        /// Row offset as a fraction of the cell length (bricks; default 0.5).
        offset: Option<f32>,
        /// Direction the cells are long along (unit).
        axis: Vec3,
        space: PaintSpace,
        seed: u32,
    },
}

/// Procedural patterns of [`PaintKind::Pattern`].
// Stored in files of every version: append variants only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PatternKind {
    Bricks,
    Tiles,
    Planks,
    Cells,
}

/// Edge band profile.
// Stored in files of every version: append variants only.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Falloff {
    /// A painted stroke: full strength across the band, short fade at its border.
    #[default]
    Hard,
    /// A gradient from the edge to the band's border.
    Soft,
}

/// How a bevel rises, from the outline (0) inward to the plateau (1).
// Stored in files of every version: append variants only.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum BevelCurve {
    /// Flat chamfer with two crisp edges.
    Linear,
    /// Smooth start, crisp top edge.
    CubicIn,
    /// Steep start, rounded top.
    CubicOut,
    /// Soft at both ends, steep in the middle.
    CubicInOut,
    /// Soft at both ends, gentler than `cubic_in_out`.
    #[default]
    Smoothstep,
    /// Quarter circle.
    CircOut,
}

/// Defines a finish section and its sparse override: same fields, each optional.
macro_rules! finish_section {
    ($(#[$m:meta])* $name:ident / $over:ident { $($(#[$fm:meta])* $f:ident : $t:ty = $d:expr),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
        pub struct $name { $($(#[$fm])* pub $f: $t),* }

        impl Default for $name {
            fn default() -> Self { $name { $($f: $d),* } }
        }

        #[doc = concat!("Sparse override of [`", stringify!($name), "`]: unset fields follow the object defaults.")]
        #[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
        pub struct $over { $(pub $f: Option<$t>),* }

        impl $over {
            pub fn is_empty(&self) -> bool { true $(&& self.$f.is_none())* }
            fn merge(&mut self, newer: &$over) { $(if newer.$f.is_some() { self.$f = newer.$f; })* }
        }

        impl $name {
            fn resolve(&self, o: &$over) -> $name { $name { $($f: o.$f.unwrap_or(self.$f)),* } }
        }
    };
}

finish_section!(
    /// Highlights on convex edges and dark lines in concave ones.
    EdgeFinish / EdgeOverride {
        /// 0-1.
        highlight: f32 = 0.0,
        highlight_tint: Rgba = Rgba([0xFF, 0xF4, 0xE0, 255]),
        /// Band width in meters.
        width: f32 = 0.03,
        /// 0-1.
        crease: f32 = 0.0,
        crease_tint: Rgba = Rgba([0x4A, 0x40, 0x58, 255]),
        /// Minimum dihedral angle (degrees) for an edge to count.
        angle: f32 = 30.0,
        /// 0-1: noise-modulated band width.
        irregularity: f32 = 0.3,
        falloff: Falloff = Falloff::Hard,
        /// 0-1: how much another material, such as bare metal, shows along convex edges.
        /// It uses the band of the highlight.
        wear: f32 = 0.0,
        wear_tint: Rgba = Rgba([0xC8, 0xCC, 0xD0, 255]),
        /// 0-1.
        wear_metallic: f32 = 1.0,
        /// 0-1.
        wear_roughness: f32 = 0.35,
        /// Distance in meters over which hard edges are shaded as if rounded. Keep it under the
        /// width of the faces beside the edge: over narrower ones it breaks off where they end.
        round: f32 = 0.0,
    }
);

finish_section!(
    /// Ambient occlusion.
    AoFinish / AoOverride {
        strength: f32 = 0.0,
        /// Occlusion distance in meters.
        radius: f32 = 0.5,
        tint: Rgba = Rgba([0x5A, 0x5A, 0x78, 255]),
    }
);

finish_section!(
    /// Low-frequency world-space color drift.
    VariationFinish / VariationOverride {
        /// Hue drift amplitude in degrees.
        hue: f32 = 0.0,
        /// Value drift amplitude, 0-1.
        value: f32 = 0.0,
        /// Feature size in meters.
        scale: f32 = 1.0,
    }
);

finish_section!(
    /// The material under the light. The defaults are a matte, non-metallic surface.
    SurfaceFinish / SurfaceOverride {
        /// 0-1.
        metallic: f32 = 0.0,
        /// 0-1.
        roughness: f32 = 1.0,
        /// 0-1: noise added to the roughness, at `variation.scale`.
        roughness_variation: f32 = 0.0,
        emissive: Rgba = Rgba([0, 0, 0, 255]),
        /// 0-100, multiplies `emissive`.
        emissive_strength: f32 = 1.0,
    }
);

finish_section!(
    /// Relief of a paint operation, shown by the normal map.
    ReliefFinish / ReliefOverride {
        /// Depth of a pattern's joints in meters.
        joint: f32 = 0.0,
        /// Width in meters of the slope from the joint to the top of the cell
        /// (0 = the joint depth, or the grain height without a joint).
        bevel: f32 = 0.0,
        bevel_curve: BevelCurve = BevelCurve::Smoothstep,
        /// Height of the fine relief in meters.
        grain: f32 = 0.0,
        /// Feature size in meters of the grain of fills and gradients. Other operations
        /// use their own noise.
        grain_scale: f32 = 0.01,
        /// 0-1: how much joints and engraved shapes darken the occlusion map.
        cavity: f32 = 0.5,
    }
);

/// Geometry-driven effects applied over paint operations when baking.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Finish {
    pub edges: EdgeFinish,
    pub ao: AoFinish,
    pub variation: VariationFinish,
    pub surface: SurfaceFinish,
    pub relief: ReliefFinish,
}

/// Sparse override of [`Finish`], carried by a paint operation.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct FinishOverride {
    pub edges: EdgeOverride,
    pub ao: AoOverride,
    pub variation: VariationOverride,
    pub surface: SurfaceOverride,
    pub relief: ReliefOverride,
}

impl Finish {
    /// These defaults with the override's set fields applied.
    pub fn resolve(&self, o: &FinishOverride) -> Finish {
        Finish {
            edges: self.edges.resolve(&o.edges),
            ao: self.ao.resolve(&o.ao),
            variation: self.variation.resolve(&o.variation),
            surface: self.surface.resolve(&o.surface),
            relief: self.relief.resolve(&o.relief),
        }
    }
}

impl FinishOverride {
    /// Apply `newer`'s set fields over these.
    pub fn merge(&mut self, newer: &FinishOverride) {
        self.edges.merge(&newer.edges);
        self.ao.merge(&newer.ao);
        self.variation.merge(&newer.variation);
        self.surface.merge(&newer.surface);
        self.relief.merge(&newer.relief);
    }

    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
            && self.ao.is_empty()
            && self.variation.is_empty()
            && self.surface.is_empty()
            && self.relief.is_empty()
    }

    /// Unset the material settings: `surface`, `relief`, and the wear and rounding of the
    /// edges. The other fields change how the paint looks, not what it is made of: they stay.
    pub fn clear_material(&mut self) {
        self.surface = SurfaceOverride::default();
        self.relief = ReliefOverride::default();
        self.edges = EdgeOverride {
            wear: None,
            wear_tint: None,
            wear_metallic: None,
            wear_roughness: None,
            round: None,
            ..self.edges
        };
    }
}

/// A texture-mode paint operation. Faces refer to it by index through `Face::paint`
/// (in texture mode `Face::paint` is an op index, in palette mode a palette index), so
/// faces split or derived by modeling operations keep their paint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaintOp {
    /// Node whose world transform defines world space (gradient, noise).
    pub node: Option<NodeId>,
    pub kind: PaintKind,
    /// Finish fields that differ from the object defaults for the faces using this op.
    pub finish: FinishOverride,
}

impl PaintOp {
    /// An operation with no finish override.
    pub fn new(node: Option<NodeId>, kind: PaintKind) -> PaintOp {
        PaintOp {
            node,
            kind,
            finish: FinishOverride::default(),
        }
    }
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
    /// Finish defaults of the object (texture mode).
    pub finish: Finish,
    /// Drawings baked over the paint, in order (texture mode).
    pub decals: Vec<Decal>,
    /// The textures to make. Settings the current value does not use are kept.
    pub maps: Maps,
    /// Material of the palette entries that have one, by index.
    pub palette_surface: BTreeMap<u16, SurfaceOverride>,
}

impl Default for PaintData {
    fn default() -> Self {
        PaintData {
            mode: PaintMode::Palette,
            palette: Vec::new(),
            ops: Vec::new(),
            resolution: 512,
            padding: PaintData::PADDING,
            finish: Finish::default(),
            decals: Vec::new(),
            maps: Maps::Color,
            palette_surface: BTreeMap::new(),
        }
    }
}

impl PaintData {
    /// The `padding` of a new object.
    pub const PADDING: u32 = 4;
    /// The largest `padding`.
    pub const MAX_PADDING: u32 = 64;

    /// The default `padding` of PBR maps. Viewers shrink a large texture until it fits the
    /// screen: a border that is thin for its size lets the background show along the seams.
    pub fn pbr_padding(resolution: u32) -> u32 {
        (resolution / 256).max(PaintData::PADDING)
    }

    /// Whether a texture can have this resolution.
    pub fn is_resolution(r: u32) -> bool {
        (64..=4096).contains(&r) && r.is_power_of_two()
    }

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
        self.push_color(color)
    }

    /// First entry with this color and exactly this material, added if needed. `None` when
    /// the palette is full.
    pub fn find_or_add_material(&mut self, c: Rgba, s: &SurfaceOverride) -> Option<u16> {
        let same = |(i, &color): (usize, &Rgba)| {
            let material = self.palette_surface.get(&(i as u16));
            color == c && material.copied().unwrap_or_default() == *s
        };
        if let Some(i) = self.palette.iter().enumerate().position(same) {
            return Some(i as u16);
        }
        let i = self.push_color(c)?;
        if !s.is_empty() {
            self.palette_surface.insert(i, *s);
        }
        Some(i)
    }

    /// Append an entry with no material. `None` when the palette is full.
    fn push_color(&mut self, color: Rgba) -> Option<u16> {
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
        self.swatches(Rgba::UNPAINTED.0, |i| self.palette[i as usize].0)
    }

    /// A texture with the palette's layout: `entry` gives the pixel of each entry, and the
    /// rest, unpainted cell included, is `unpainted`.
    pub fn swatches(&self, unpainted: [u8; 4], entry: impl Fn(u16) -> [u8; 4]) -> Texture {
        let w = PALETTE_COLS * PALETTE_CELL;
        let h = ((PALETTE_ROWS + 1) * PALETTE_CELL).next_power_of_two();
        let mut t = Texture {
            width: w,
            height: h,
            rgba: vec![unpainted; (w * h) as usize],
        };
        for cell in 0..self.palette.len().min(PALETTE_MAX) as u32 {
            let c = entry(cell as u16);
            let (cx, cy) = (cell % PALETTE_COLS, cell / PALETTE_COLS);
            for y in 0..PALETTE_CELL {
                for x in 0..PALETTE_CELL {
                    let i = ((cy * PALETTE_CELL + y) * w + cx * PALETTE_CELL + x) as usize;
                    t.rgba[i] = c;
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
        self.sample_decoded(uv, |t| t.map(f32::from))
            .map(|v| v.round() as u8)
    }

    /// As [`Self::sample_bilinear`], but `decode` turns each texel into the values to blend.
    pub fn sample_decoded(&self, uv: Vec2, decode: impl Fn([u8; 4]) -> [f32; 4]) -> [f32; 4] {
        let (w, h) = (self.width as i64, self.height as i64);
        let x = uv.x * self.width as f32 - 0.5;
        let y = uv.y * self.height as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let px = |xi: i64, yi: i64| {
            let (xi, yi) = (xi.clamp(0, w - 1), yi.clamp(0, h - 1));
            decode(self.rgba[(yi * w + xi) as usize])
        };
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (a, b, c, d) = (
            px(x0, y0),
            px(x0 + 1, y0),
            px(x0, y0 + 1),
            px(x0 + 1, y0 + 1),
        );
        std::array::from_fn(|k| {
            let top = a[k] * (1.0 - fx) + b[k] * fx;
            let bot = c[k] * (1.0 - fx) + d[k] * fx;
            top * (1.0 - fy) + bot * fy
        })
    }
}

/// The textures and factors of an object's material, as glTF defines them.
#[derive(Debug, Clone, PartialEq)]
pub struct MapSet {
    /// Base color, sRGB.
    pub color: Arc<Texture>,
    /// Tangent-space normals, green up.
    pub normal: Option<Arc<Texture>>,
    /// Occlusion in red, roughness in green, metallic in blue, linear. `None` when the
    /// factors below say it all.
    pub orm: Option<Arc<Texture>>,
    /// Emitted light divided by `emissive_strength`, sRGB. `None` when nothing glows.
    pub emissive: Option<Arc<Texture>>,
    /// Whether the red of `orm` holds occlusion (it is white otherwise).
    pub occlusion: bool,
    /// Multiplies the blue of `orm`: 1 when there is an `orm`, else the value everywhere.
    pub metallic: f32,
    /// Multiplies the green of `orm`, as `metallic` does the blue.
    pub roughness: f32,
    /// At least 1.
    pub emissive_strength: f32,
}

impl MapSet {
    /// A color texture on the plain material: matte, no metal, no light.
    pub fn plain(color: Arc<Texture>) -> MapSet {
        MapSet {
            color,
            normal: None,
            orm: None,
            emissive: None,
            occlusion: false,
            metallic: 0.0,
            roughness: 1.0,
            emissive_strength: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_resolve_and_merge() {
        let base = Finish::default();
        let mut o = FinishOverride::default();
        assert!(o.is_empty());
        assert_eq!(base.resolve(&o), base);
        o.edges.highlight = Some(0.6);
        let r = base.resolve(&o);
        assert_eq!(r.edges.highlight, 0.6);
        assert_eq!(r.edges.width, 0.03); // unset field follows defaults
        let mut newer = FinishOverride::default();
        newer.edges.width = Some(0.05);
        o.merge(&newer);
        assert_eq!(o.edges.highlight, Some(0.6));
        assert_eq!(o.edges.width, Some(0.05));
        assert!(!o.is_empty());
    }

    #[test]
    fn material_sections_resolve_and_clear() {
        // A highlight is not a material.
        let mut o = FinishOverride::default();
        o.edges.highlight = Some(0.6);
        let only_highlight = o;
        for set in [
            |o: &mut FinishOverride| o.surface.metallic = Some(1.0),
            |o: &mut FinishOverride| o.relief.joint = Some(0.004),
            |o: &mut FinishOverride| o.edges.wear = Some(0.5),
            |o: &mut FinishOverride| o.edges.wear_tint = Some(Rgba([1, 2, 3, 255])),
            |o: &mut FinishOverride| o.edges.wear_metallic = Some(0.0),
            |o: &mut FinishOverride| o.edges.wear_roughness = Some(0.0),
            |o: &mut FinishOverride| o.edges.round = Some(0.01),
        ] {
            let mut one = FinishOverride::default();
            set(&mut one);
            assert!(!one.is_empty(), "{one:?}");
            o.merge(&one);
            one.clear_material();
            assert!(one.is_empty(), "{one:?}");
        }

        let r = Finish::default().resolve(&o);
        assert_eq!((r.surface.metallic, r.surface.roughness), (1.0, 1.0));
        assert_eq!((r.relief.joint, r.relief.cavity), (0.004, 0.5));
        assert_eq!((r.edges.wear, r.edges.highlight), (0.5, 0.6));

        o.clear_material();
        assert_eq!(o, only_highlight);
    }

    #[test]
    fn palette_entries_differ_by_material() {
        let red = Rgba([255, 0, 0, 255]);
        let metal = SurfaceOverride {
            metallic: Some(1.0),
            ..Default::default()
        };
        let mut p = PaintData::default();
        let a = p.find_or_add_material(red, &metal).unwrap();
        let b = p.find_or_add_material(red, &Default::default()).unwrap();
        assert_ne!(a, b);
        assert_eq!(p.find_or_add_material(red, &metal), Some(a));
        assert_eq!(p.find_or_add_material(red, &Default::default()), Some(b));
        assert_eq!(p.palette, [red, red]);
        // By color only: the first entry, whatever its material.
        assert_eq!(p.find_or_add(red), Some(a));
        while p.palette.len() < PALETTE_MAX {
            p.palette.push(Rgba::UNPAINTED);
        }
        let varnish = SurfaceOverride {
            roughness: Some(0.2),
            ..Default::default()
        };
        assert_eq!(p.find_or_add_material(red, &varnish), None);
        assert_eq!(p.palette_surface.len(), 1);
    }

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
