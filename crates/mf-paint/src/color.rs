//! Color math for paint evaluation and finishes (sRGB bytes, HSV hue shifts).

use mf_scene::paint::Rgba;

fn byte(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

/// Linear interpolation of every channel (alpha too), `t` clamped to 0-1.
pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba(std::array::from_fn(|k| {
        byte(a.0[k] as f32 + (b.0[k] as f32 - a.0[k] as f32) * t)
    }))
}

/// Channel-wise product (`b` as a 0-1 multiplier); alpha from `a`.
pub fn multiply(a: Rgba, b: Rgba) -> Rgba {
    Rgba(std::array::from_fn(|k| {
        if k == 3 {
            a.0[3]
        } else {
            byte(a.0[k] as f32 * b.0[k] as f32 / 255.0)
        }
    }))
}

/// Rotate the hue by `hue_deg` and multiply the HSV value by `value`; alpha kept.
pub fn shift(c: Rgba, hue_deg: f32, value: f32) -> Rgba {
    let [r, g, b, a] = c.0.map(|x| x as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let mut h = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= 0.0 { 0.0 } else { d / max };
    let v = (max * value).clamp(0.0, 1.0);
    h = (h + hue_deg).rem_euclid(360.0);
    let cc = v * s;
    let x = cc * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - cc;
    let (r1, g1, b1) = match (h / 60.0) as u32 {
        0 => (cc, x, 0.0),
        1 => (x, cc, 0.0),
        2 => (0.0, cc, x),
        3 => (0.0, x, cc),
        4 => (x, 0.0, cc),
        _ => (cc, 0.0, x),
    };
    Rgba([
        byte((r1 + m) * 255.0),
        byte((g1 + m) * 255.0),
        byte((b1 + m) * 255.0),
        byte(a * 255.0),
    ])
}

/// Color at `t` (clamped) along evenly spaced stops.
pub fn ramp(stops: &[Rgba], t: f32) -> Rgba {
    match stops.len() {
        0 => Rgba::UNPAINTED,
        1 => stops[0],
        n => {
            let x = t.clamp(0.0, 1.0) * (n - 1) as f32;
            let i = (x.floor() as usize).min(n - 2);
            mix(stops[i], stops[i + 1], x - i as f32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_shift_rotates_hue() {
        assert_eq!(
            shift(Rgba([255, 0, 0, 255]), 120.0, 1.0),
            Rgba([0, 255, 0, 255])
        );
        assert_eq!(
            shift(Rgba([200, 100, 50, 9]), 0.0, 0.5),
            Rgba([100, 50, 25, 9])
        );
    }

    #[test]
    fn ramp_mix_and_multiply() {
        let (k, w) = (Rgba([0, 0, 0, 255]), Rgba([255, 255, 255, 255]));
        assert_eq!(ramp(&[k, w], 0.0), k);
        assert_eq!(ramp(&[k, w], 1.0), w);
        assert_eq!(
            ramp(&[k, Rgba([255, 0, 0, 255]), w], 0.5),
            Rgba([255, 0, 0, 255])
        );
        assert_eq!(ramp(&[k], 0.7), k);
        assert_eq!(mix(k, w, 0.5), Rgba([128, 128, 128, 255]));
        assert_eq!(
            multiply(Rgba([200, 100, 0, 7]), Rgba([128, 255, 0, 255])),
            Rgba([100, 100, 0, 7])
        );
    }
}
