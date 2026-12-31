//! Finishes applied over a paint operation's color when baking.

use crate::color::{mix, multiply, shift};
use crate::generators::fbm;
use fm_scene::paint::{Finish, Rgba, VariationFinish};
use glam::Vec3;

/// Whether any finish of `f` changes colors.
pub fn active(f: &Finish) -> bool {
    edges_active(f) || f.ao.strength > 0.0 || f.variation.hue != 0.0 || f.variation.value != 0.0
}

/// Whether edge masks are needed.
pub fn edges_active(f: &Finish) -> bool {
    f.edges.highlight > 0.0 || f.edges.crease > 0.0
}

/// `c` with its slow drift at `p_world`.
pub(crate) fn vary(c: Rgba, v: &VariationFinish, p_world: Vec3) -> Rgba {
    if v.hue == 0.0 && v.value == 0.0 {
        return c;
    }
    let n = fbm(p_world / v.scale.max(1e-4), 23) * 2.0 - 1.0;
    shift(c, v.hue * n, 1.0 + v.value * n)
}

/// Apply variation, then AO, then crease, then highlight to `c`. Alpha is kept.
pub fn apply(
    c: Rgba,
    fin: &Finish,
    p_world: Vec3,
    highlight: f32,
    crease: f32,
    occlusion: f32,
) -> Rgba {
    let mut c = vary(c, &fin.variation, p_world);
    if fin.ao.strength > 0.0 && occlusion > 0.0 {
        c = mix(c, multiply(c, fin.ao.tint), fin.ao.strength * occlusion);
    }
    if fin.edges.crease > 0.0 && crease > 0.0 {
        c = mix(
            c,
            multiply(c, fin.edges.crease_tint),
            fin.edges.crease * crease,
        );
    }
    if fin.edges.highlight > 0.0 && highlight > 0.0 {
        let a = c.0[3];
        c = mix(
            c,
            fin.edges.highlight_tint,
            0.7 * fin.edges.highlight * highlight,
        );
        c.0[3] = a;
    }
    c
}
