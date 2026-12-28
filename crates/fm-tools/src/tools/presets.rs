//! Material presets for `paint_material`: a pattern or ramp operation plus a finish override,
//! with colors derived from a base color. Color maps show the hand-painted part, maps "pbr" the
//! material: metal, roughness, relief, wear.

use super::finish::MATERIAL_LENGTH_MAX;
use fm_core::{ToolError, ToolResult};
use fm_paint::color::shift;
use fm_scene::paint::{
    AoOverride, EdgeOverride, Falloff, FinishOverride, PaintKind, PaintSpace, PatternKind,
    ReliefOverride, Rgba, SurfaceOverride, VariationOverride,
};
use glam::{Vec2, Vec3};

/// Preset names, in documentation order.
pub const NAMES: &[&str] = &[
    "wood_planks",
    "stone_bricks",
    "rough_stone",
    "roof_tiles",
    "painted_metal",
    "fabric",
    "bare_metal",
    "worn_metal",
    "varnished_wood",
    "plastic",
];

/// Whether a preset has little to show without its material: with color maps, it is a plain
/// color. The others are hand-painted looks first.
pub fn needs_pbr(name: &str) -> bool {
    matches!(
        name,
        "bare_metal" | "worn_metal" | "varnished_wood" | "plastic"
    )
}

fn hex(s: &str) -> Rgba {
    Rgba::parse(s).expect("preset color")
}

/// Cell colors of a pattern: a cooler darker shade, the base, a warmer lighter one.
fn pattern_colors(base: Rgba) -> Vec<Rgba> {
    vec![shift(base, -4.0, 0.85), base, shift(base, 5.0, 1.12)]
}

/// Ramp stops: cool shadow, base, warm light (the hand-painted hue shift).
fn ramp_colors(base: Rgba) -> Vec<Rgba> {
    vec![shift(base, -10.0, 0.7), base, shift(base, 8.0, 1.2)]
}

/// Ramp stops of a surface that is one color, but not perfectly even.
fn even_colors(base: Rgba) -> Vec<Rgba> {
    vec![shift(base, 0.0, 0.95), base, shift(base, 0.0, 1.05)]
}

/// Closer ramp stops, for materials that light says more about: with those of [`ramp_colors`]
/// worn metal looks like marble, and the end grain of wood is blotched.
fn close_colors(base: Rgba) -> Vec<Rgba> {
    vec![shift(base, -5.0, 0.78), base, shift(base, 4.0, 1.12)]
}

struct Edges {
    highlight: f32,
    width: f32,
    crease: Option<f32>,
    irregularity: Option<f32>,
    tint: Option<&'static str>,
    falloff: Option<Falloff>,
}

fn finish(e: Edges, ao: (f32, f32), variation: Option<(f32, f32, f32)>, s: f32) -> FinishOverride {
    FinishOverride {
        edges: EdgeOverride {
            highlight: Some(e.highlight),
            highlight_tint: e.tint.map(hex),
            width: Some(e.width * s),
            crease: e.crease,
            irregularity: e.irregularity,
            falloff: e.falloff,
            ..Default::default()
        },
        ao: AoOverride {
            strength: Some(ao.0),
            radius: Some(ao.1 * s),
            tint: None,
        },
        variation: match variation {
            Some((hue, value, scale)) => VariationOverride {
                hue: Some(hue),
                value: Some(value),
                scale: Some(scale * s),
            },
            None => VariationOverride::default(),
        },
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn pattern(
    kind: PatternKind,
    size: [f32; 2],
    gap: f32,
    grain: f32,
    base: Rgba,
    s: f32,
    seed: u32,
) -> PaintKind {
    PaintKind::Pattern {
        pattern: kind,
        size: Vec2::from_array(size) * s,
        gap: gap * s,
        gap_color: shift(base, 0.0, 0.45),
        colors: pattern_colors(base),
        grain,
        offset: None,
        axis: Vec3::X,
        space: PaintSpace::Local,
        seed,
    }
}

fn ramp(colors: Vec<Rgba>, scale: f32, stretch: Vec3, warp: f32, s: f32, seed: u32) -> PaintKind {
    PaintKind::Ramp {
        colors,
        scale: scale * s,
        stretch,
        warp,
        seed,
        space: PaintSpace::Local,
    }
}

/// What only maps "pbr" show of a preset. Lengths are in meters.
#[derive(Default)]
struct Material {
    metallic: f32,
    roughness: f32,
    /// Drift of the roughness, over the scale of the preset's variation.
    roughness_variation: Option<f32>,
    joints: Option<Joints>,
    grain: Option<f32>,
    round: f32,
    wear: Option<Wear>,
}

/// Relief of the joints of a pattern.
struct Joints {
    depth: f32,
    bevel: f32,
    /// How much they darken the ambient light, whatever their depth.
    cavity: f32,
}

/// Bare metal that shows along the edges.
struct Wear {
    amount: f32,
    tint: &'static str,
    roughness: f32,
}

/// The material of preset `name`.
fn material(name: &str) -> Material {
    match name {
        "wood_planks" => Material {
            roughness: 0.75,
            joints: Some(Joints {
                depth: 0.004,
                bevel: 0.008,
                cavity: 0.3,
            }),
            grain: Some(0.0008),
            round: 0.008,
            ..Default::default()
        },
        "stone_bricks" => Material {
            roughness: 0.9,
            joints: Some(Joints {
                depth: 0.008,
                bevel: 0.01,
                cavity: 0.25,
            }),
            grain: Some(0.003),
            round: 0.01,
            ..Default::default()
        },
        "rough_stone" => Material {
            roughness: 0.95,
            grain: Some(0.02),
            round: 0.015,
            ..Default::default()
        },
        "roof_tiles" => Material {
            roughness: 0.8,
            joints: Some(Joints {
                depth: 0.006,
                bevel: 0.008,
                cavity: 0.25,
            }),
            grain: Some(0.0015),
            round: 0.008,
            ..Default::default()
        },
        "painted_metal" => Material {
            roughness: 0.45,
            grain: Some(0.001),
            round: 0.008,
            wear: Some(Wear {
                amount: 0.8,
                tint: "#C8CCD0",
                roughness: 0.35,
            }),
            ..Default::default()
        },
        "fabric" => Material {
            roughness: 1.0,
            grain: Some(0.001),
            round: 0.01,
            ..Default::default()
        },
        "bare_metal" => Material {
            metallic: 1.0,
            roughness: 0.3,
            roughness_variation: Some(0.1),
            round: 0.008,
            ..Default::default()
        },
        "worn_metal" => Material {
            metallic: 1.0,
            roughness: 0.55,
            roughness_variation: Some(0.2),
            grain: Some(0.001),
            round: 0.008,
            wear: Some(Wear {
                amount: 0.8,
                tint: "#C8CCD0",
                roughness: 0.25,
            }),
            ..Default::default()
        },
        "varnished_wood" => Material {
            roughness: 0.25,
            grain: Some(0.0001),
            round: 0.008,
            ..Default::default()
        },
        "plastic" => Material {
            roughness: 0.35,
            round: 0.01,
            ..Default::default()
        },
        _ => unreachable!("a preset without a material: {name}"),
    }
}

impl Material {
    /// Set it on `f`, with every length multiplied by `s`, up to what `set_finish` accepts.
    fn put(self, f: &mut FinishOverride, s: f32) {
        let scaled = |v: f32| (v * s).min(MATERIAL_LENGTH_MAX);
        f.surface = SurfaceOverride {
            metallic: Some(self.metallic),
            roughness: Some(self.roughness),
            roughness_variation: self.roughness_variation,
            ..Default::default()
        };
        f.relief.grain = self.grain.map(scaled);
        if let Some(j) = self.joints {
            f.relief = ReliefOverride {
                joint: Some(scaled(j.depth)),
                bevel: Some(scaled(j.bevel)),
                cavity: Some(j.cavity),
                ..f.relief
            };
        }
        f.edges.round = Some(scaled(self.round));
        if let Some(w) = self.wear {
            f.edges.wear = Some(w.amount);
            f.edges.wear_tint = Some(hex(w.tint));
            f.edges.wear_metallic = Some(1.0);
            f.edges.wear_roughness = Some(w.roughness);
        }
    }
}

/// The operation and finish override of preset `name`. `scale` multiplies every size.
pub fn expand(
    name: &str,
    base: Option<Rgba>,
    scale: f32,
    seed: u32,
) -> ToolResult<(PaintKind, FinishOverride)> {
    let (kind, mut finish) = painted(name, base, scale, seed)?;
    material(name).put(&mut finish, scale);
    Ok((kind, finish))
}

/// The part of a preset that color maps show too.
fn painted(
    name: &str,
    base: Option<Rgba>,
    scale: f32,
    seed: u32,
) -> ToolResult<(PaintKind, FinishOverride)> {
    let s = scale;
    let b = |d: &str| base.unwrap_or_else(|| hex(d));
    let edges = |highlight, width| Edges {
        highlight,
        width,
        crease: None,
        irregularity: None,
        tint: None,
        falloff: None,
    };
    Ok(match name {
        "wood_planks" => (
            pattern(
                PatternKind::Planks,
                [1.2, 0.15],
                0.008,
                0.35,
                b("#8B5A2B"),
                s,
                seed,
            ),
            finish(
                Edges {
                    crease: Some(0.5),
                    irregularity: Some(0.35),
                    ..edges(0.8, 0.03)
                },
                (0.5, 0.4),
                Some((6.0, 0.08, 1.5)),
                s,
            ),
        ),
        "stone_bricks" => (
            pattern(
                PatternKind::Bricks,
                [0.4, 0.2],
                0.02,
                0.2,
                b("#8A8478"),
                s,
                seed,
            ),
            finish(
                Edges {
                    crease: Some(0.6),
                    irregularity: Some(0.5),
                    ..edges(0.7, 0.03)
                },
                (0.6, 0.5),
                None,
                s,
            ),
        ),
        "rough_stone" => (
            ramp(ramp_colors(b("#7A7268")), 0.4, Vec3::ONE, 0.4, s, seed),
            finish(
                Edges {
                    irregularity: Some(0.6),
                    ..edges(0.75, 0.05)
                },
                (0.6, 0.5),
                Some((8.0, 0.1, 1.0)),
                s,
            ),
        ),
        "roof_tiles" => (
            pattern(
                PatternKind::Bricks,
                [0.3, 0.2],
                0.015,
                0.2,
                b("#9C4A32"),
                s,
                seed,
            ),
            finish(
                Edges {
                    crease: Some(0.6),
                    ..edges(0.65, 0.025)
                },
                (0.5, 0.3),
                None,
                s,
            ),
        ),
        "painted_metal" => (
            ramp(ramp_colors(b("#5B6E7A")), 0.8, Vec3::ONE, 0.1, s, seed),
            finish(
                Edges {
                    irregularity: Some(0.7),
                    tint: Some("#D8DDE0"),
                    ..edges(0.85, 0.02)
                },
                (0.4, 0.3),
                None,
                s,
            ),
        ),
        "fabric" => (
            ramp(
                ramp_colors(b("#6B4C7A")),
                0.05,
                Vec3::new(1.0, 4.0, 1.0),
                0.0,
                s,
                seed,
            ),
            finish(
                Edges {
                    falloff: Some(Falloff::Soft),
                    ..edges(0.15, 0.03)
                },
                (0.5, 0.3),
                None,
                s,
            ),
        ),
        "bare_metal" => (
            ramp(even_colors(b("#C2C5C8")), 0.4, Vec3::ONE, 0.3, s, seed),
            finish(edges(0.6, 0.015), (0.5, 0.3), Some((0.0, 0.0, 0.25)), s),
        ),
        "worn_metal" => (
            ramp(close_colors(b("#787A7D")), 0.25, Vec3::ONE, 0.4, s, seed),
            finish(
                Edges {
                    irregularity: Some(0.7),
                    tint: Some("#D8DDE0"),
                    ..edges(0.8, 0.02)
                },
                (0.6, 0.3),
                Some((0.0, 0.0, 0.2)),
                s,
            ),
        ),
        "varnished_wood" => (
            ramp(
                close_colors(b("#74421F")),
                0.04,
                Vec3::new(12.0, 1.0, 1.0),
                0.4,
                s,
                seed,
            ),
            finish(
                Edges {
                    crease: Some(0.4),
                    ..edges(0.5, 0.015)
                },
                (0.5, 0.3),
                Some((4.0, 0.06, 0.8)),
                s,
            ),
        ),
        "plastic" => (
            ramp(even_colors(b("#B5392E")), 0.5, Vec3::ONE, 0.0, s, seed),
            finish(edges(0.4, 0.015), (0.5, 0.3), None, s),
        ),
        _ => {
            return Err(ToolError::invalid(format!(
                "unknown preset '{name}': use one of {}",
                NAMES.join(", ")
            )));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_expands_with_derived_colors() {
        let base = Rgba([0x20, 0x60, 0xA0, 255]);
        for name in NAMES {
            let (kind, fin) = expand(name, Some(base), 1.0, 0).unwrap();
            let colors = match &kind {
                PaintKind::Ramp { colors, .. } | PaintKind::Pattern { colors, .. } => {
                    colors.clone()
                }
                k => panic!("{name}: unexpected kind {k:?}"),
            };
            assert!(colors.contains(&base), "{name}: {colors:?}");
            assert!(colors.len() >= 3, "{name}");
            assert!(!fin.is_empty(), "{name}");
            assert!(fin.edges.highlight.is_some(), "{name}");
        }
    }

    /// The six presets made for color maps, and those that are nothing without their material.
    const HAND_PAINTED: usize = 6;

    #[test]
    fn every_preset_has_a_material() {
        for (i, name) in NAMES.iter().enumerate() {
            let (kind, f) = expand(name, None, 1.0, 0).unwrap();
            let metal = matches!(*name, "bare_metal" | "worn_metal");
            assert_eq!(f.surface.metallic, Some(metal as u8 as f32), "{name}");
            assert!(f.surface.roughness.is_some(), "{name}");
            assert!(f.edges.round.is_some_and(|r| r >= 0.006), "{name}");
            // Patterns have the joints that their color shows, with a slope to see.
            let joints = matches!(kind, PaintKind::Pattern { .. });
            assert_eq!(f.relief.joint.is_some(), joints, "{name}");
            assert_eq!(f.relief.cavity.is_some(), joints, "{name}");
            assert!(!joints || f.relief.bevel.unwrap() >= 0.006, "{name}");
            // Plates and coats that are smooth say so by having no grain.
            let smooth = matches!(*name, "bare_metal" | "plastic");
            assert_eq!(f.relief.grain.is_none(), smooth, "{name}");
            let worn = matches!(*name, "painted_metal" | "worn_metal");
            assert_eq!(f.edges.wear.is_some(), worn, "{name}");
            assert_eq!(needs_pbr(name), i >= HAND_PAINTED, "{name}");
        }
    }

    #[test]
    fn scale_multiplies_sizes() {
        /// Every length of a preset, multiplied by `s`.
        fn scaled((mut kind, mut f): (PaintKind, FinishOverride), s: f32) -> (PaintKind, String) {
            match &mut kind {
                PaintKind::Pattern { size, gap, .. } => {
                    *size *= s;
                    *gap *= s;
                }
                PaintKind::Ramp { scale, .. } => *scale *= s,
                k => panic!("{k:?}"),
            }
            for length in [
                &mut f.edges.width,
                &mut f.edges.round,
                &mut f.ao.radius,
                &mut f.variation.scale,
                &mut f.relief.joint,
                &mut f.relief.bevel,
                &mut f.relief.grain,
                &mut f.relief.grain_scale,
            ] {
                *length = length.map(|v| v * s);
            }
            (kind, format!("{f:?}"))
        }
        // Everything else, such as strengths and ratios, is the same. (A power of two: exact.)
        for name in NAMES {
            let of = |scale| expand(name, None, scale, 0).unwrap();
            assert_eq!(scaled(of(4.0), 1.0), scaled(of(1.0), 4.0), "{name}");
        }
        let (_, f) = expand("wood_planks", None, 2.0, 0).unwrap();
        assert_eq!(f.edges.width, Some(0.06));
    }

    #[test]
    fn unknown_preset_lists_names() {
        let e = expand("lava", None, 1.0, 0).unwrap_err();
        assert!(NAMES.iter().all(|n| e.message.contains(n)), "{}", e.message);
    }
}
