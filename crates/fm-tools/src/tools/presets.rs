//! Hand-painted material presets for `paint_material`: a pattern or ramp operation
//! plus a finish override, with colors derived from a base color.

use fm_core::{ToolError, ToolResult};
use fm_paint::color::shift;
use fm_scene::paint::{
    AoOverride, EdgeOverride, Falloff, FinishOverride, PaintKind, PaintSpace, PatternKind, Rgba,
    VariationOverride,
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
];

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

fn ramp(scale: f32, stretch: Vec3, warp: f32, base: Rgba, s: f32, seed: u32) -> PaintKind {
    PaintKind::Ramp {
        colors: ramp_colors(base),
        scale: scale * s,
        stretch,
        warp,
        seed,
        space: PaintSpace::Local,
    }
}

/// The operation and finish override of preset `name`. `scale` multiplies every size.
pub fn expand(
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
            ramp(0.4, Vec3::ONE, 0.4, b("#7A7268"), s, seed),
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
            ramp(0.8, Vec3::ONE, 0.1, b("#5B6E7A"), s, seed),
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
            ramp(0.05, Vec3::new(1.0, 4.0, 1.0), 0.0, b("#6B4C7A"), s, seed),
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

    #[test]
    fn scale_multiplies_sizes() {
        let (a, _) = expand("wood_planks", None, 1.0, 0).unwrap();
        let (b, fb) = expand("wood_planks", None, 2.0, 0).unwrap();
        match (a, b) {
            (PaintKind::Pattern { size: sa, .. }, PaintKind::Pattern { size: sb, .. }) => {
                assert_eq!(sb, sa * 2.0)
            }
            _ => panic!(),
        }
        assert_eq!(fb.edges.width, Some(0.06));
    }

    #[test]
    fn unknown_preset_lists_names() {
        let e = expand("lava", None, 1.0, 0).unwrap_err();
        assert!(
            e.message.contains("wood_planks") && e.message.contains("fabric"),
            "{}",
            e.message
        );
    }
}
