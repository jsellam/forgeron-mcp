//! Shading of faces that have a material (metal, roughness, occlusion, emitted light): the
//! key light of the plain shading, and a studio around the object for metal to reflect.

use fm_core::{FaceId, TriCorner};
use glam::{Mat3, Vec2, Vec3, Vec4};
use std::sync::LazyLock;

/// The material of one point, as the exported maps give it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialSample {
    /// Base color, sRGB.
    pub base: [u8; 4],
    /// 0-1.
    pub metallic: f32,
    /// 0-1.
    pub roughness: f32,
    /// How open the point is to its surroundings: 0 = shut in, 1 = open.
    pub occlusion: f32,
    /// Emitted light, linear, strength included.
    pub emissive: Vec3,
    /// Normal of the relief in world space, already transformed by the caller. It replaces
    /// the normal of the geometry; `None` where there is no relief.
    pub normal: Option<Vec3>,
}

/// Per-face material lookup: `(face, uv, tangent space) → material`. The last has the unit
/// tangent, bitangent and normal of the point in world space as its columns, for normal maps;
/// `None` when the item has no corners.
pub type MaterialFn<'a> = dyn Fn(FaceId, Option<Vec2>, Option<Mat3>) -> MaterialSample + Sync + 'a;

/// A triangle whose normals and tangents are in world space.
pub(crate) struct Tangents([(Vec3, Vec4); 3]);

impl Tangents {
    /// The corners `tri` as viewers place them: tangents follow the surface (`world`) and normals
    /// stay perpendicular to it (`normals`, its inverse transpose).
    pub fn new(tri: &[TriCorner], world: Mat3, normals: Mat3) -> Tangents {
        Tangents([0, 1, 2].map(|i| {
            let c = &tri[i];
            let t = (world * c.tangent.truncate()).normalize_or_zero();
            let n = (normals * c.normal).normalize_or_zero();
            (n, t.extend(c.tangent.w))
        }))
    }

    /// The tangent space where the corners have the weights `w`. The bitangent comes from the
    /// other two, as in viewers. In a mirrored node it therefore points the other way than the
    /// relief was baked for, which is what those viewers show.
    pub fn at(&self, w: [f32; 3]) -> Mat3 {
        let (mut n, mut t) = (Vec3::ZERO, Vec3::ZERO);
        for ((normal, tangent), w) in self.0.iter().zip(w) {
            n += normal * w;
            t += tangent.truncate() * w;
        }
        let (n, t) = (n.normalize_or(self.0[0].0), t.normalize_or_zero());
        let b = n.cross(t).normalize_or_zero() * self.0[0].1.w;
        Mat3::from_cols(t, b, n)
    }
}

/// Below this, the highlight of the key light would be smaller than a pixel.
const MIN_ROUGHNESS: f32 = 0.06;
/// What a surface that is not a metal reflects head on.
const DIELECTRIC: Vec3 = Vec3::splat(0.04);
/// The key light at its brightest, once a matte surface has spread it. Together with
/// [`AMBIENT`], a white surface that faces it is white.
const KEY: f32 = 1.0 - AMBIENT;
/// Light from the surroundings on a matte surface: the unlit side of the plain shading. It
/// is less than the studio would give, so that both shadings are as bright.
const AMBIENT: f32 = 0.119;

/// The color of a point with normal `n`, sRGB. `view` goes from the point to the eye and
/// `light` from the point to the key light, all in world space; Y is up. Vectors need not
/// be unit: a missing normal faces the eye, a missing light is dark.
pub fn shade(m: &MaterialSample, n: Vec3, view: Vec3, light: Vec3) -> [u8; 3] {
    radiance(m, n, view, light).to_array().map(srgb)
}

/// The light a point sends to the eye, linear, not limited to 1.
fn radiance(m: &MaterialSample, n: Vec3, view: Vec3, light: Vec3) -> Vec3 {
    let view = view.normalize_or(n.normalize_or(Vec3::Z));
    let n = m.normal.unwrap_or(n).normalize_or(view);
    let light = light.normalize_or_zero();
    // Smooth normals can point a little away from the eye near a silhouette.
    let nv = n.dot(view).clamp(1e-3, 1.0);
    let nl = n.dot(light).clamp(0.0, 1.0);
    let metallic = m.metallic.clamp(0.0, 1.0);
    let roughness = m.roughness.clamp(MIN_ROUGHNESS, 1.0);
    let base = Vec3::from_array([m.base[0], m.base[1], m.base[2]].map(linear));

    let f0 = DIELECTRIC.lerp(base, metallic);
    let (scale, bias) = reflected(roughness, nv);
    // A matte surface that is not a metal has no sheen here: the plain shading shows none
    // either, and dark colors would look washed out next to it.
    let sheen = 1.0 - (1.0 - metallic) * roughness.powi(4);
    let mirror = (f0 * scale + bias) * sheen;
    // Light that bounces several times in a rough surface: without it rough metal is dark.
    let bounces = Vec3::ONE + f0 * (1.0 / (scale + bias) - 1.0);
    let diffuse = base * (1.0 - metallic) * (Vec3::ONE - mirror);

    let around =
        diffuse * AMBIENT + mirror * bounces * environment(2.0 * n.dot(view) * n - view, roughness);
    let mut direct = diffuse * matte(nl);
    if nl > 0.0 {
        let h = (light + view).normalize_or(n);
        let fresnel = f0 + (Vec3::ONE - f0) * (1.0 - view.dot(h).clamp(0.0, 1.0)).powi(5);
        let lobe = ggx(n.dot(h).clamp(0.0, 1.0), nv, nl, roughness * roughness);
        direct += fresnel * sheen * bounces * lobe * nl * KEY * std::f32::consts::PI;
    }
    around * m.occlusion.clamp(0.0, 1.0) + direct + m.emissive
}

/// The key light on a matte surface, for the cosine `nl` of its angle: the plain shading,
/// which scales sRGB values by 0.38 to 1, in linear light and without its ambient part.
fn matte(nl: f32) -> f32 {
    (0.38 + 0.62 * nl).powf(2.2) - AMBIENT
}

/// GGX distribution times the Smith visibility (height correlated), for `alpha` =
/// roughness².
fn ggx(nh: f32, nv: f32, nl: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    let smith = |a: f32, b: f32| a * (b * b * (1.0 - a2) + a2).sqrt();
    a2 / (std::f32::consts::PI * d * d) * 0.5 / (smith(nl, nv) + smith(nv, nl))
}

/// Share of an even environment that a surface reflects: `f0 * .0 + .1`. Karis' fit for GGX
/// ("Physically based shading on mobile", 2014).
fn reflected(roughness: f32, nv: f32) -> (f32, f32) {
    let r =
        Vec4::new(-1.0, -0.0275, -0.572, 0.022) * roughness + Vec4::new(1.0, 0.0425, 1.04, -0.04);
    let a = (r.x * r.x).min((-9.28 * nv).exp2()) * r.x + r.y;
    (-1.04 * a + r.z, (1.04 * a + r.w).max(0.0))
}

const HORIZON: Vec3 = Vec3::new(1.40, 1.37, 1.30);
const ZENITH: Vec3 = Vec3::new(0.42, 0.45, 0.50);
/// The ground is darkest under the horizon, which draws the line that chrome is known by.
const GROUND_FAR: Vec3 = Vec3::new(0.05, 0.047, 0.043);
const GROUND_NEAR: Vec3 = Vec3::new(0.50, 0.46, 0.42);
/// Mean of the environment over all directions.
const AVERAGE: Vec3 = Vec3::new(0.630, 0.616, 0.597);
/// How much the lamps of the studio stand out from the space between them.
const LAMPS: f32 = 0.9;

/// The studio seen in the direction `d`: sky, bright horizon and ground, crossed by the
/// glow of eight lamps standing in a circle. A flat face reflects a small part of it, and
/// the lamps make sure that something changes across that part. A rough surface sees softer
/// limits, then only the average.
fn environment(d: Vec3, roughness: f32) -> Vec3 {
    let d = d.normalize_or(Vec3::Y);
    let sky = HORIZON.lerp(ZENITH, d.y.max(0.0));
    let ground = GROUND_FAR.lerp(GROUND_NEAR, (-d.y).max(0.0).sqrt());
    let soft = 0.02 + 0.5 * roughness;
    let t = ((d.y / soft + 1.0) * 0.5).clamp(0.0, 1.0);
    let sharp = ground.lerp(sky, t * t * (3.0 - 2.0 * t));
    // Squared three times, a unit vector turns eight times as fast; no lamp at the poles.
    let square = |v: Vec2| Vec2::new(v.x * v.x - v.y * v.y, 2.0 * v.x * v.y);
    let flat = Vec2::new(d.z, d.x);
    let lamps = square(square(square(flat.normalize_or_zero()))).x * flat.length_squared();
    (sharp * (1.0 + LAMPS * (1.0 - roughness) * lamps)).lerp(AVERAGE, roughness * roughness)
}

/// Linear value (0-1) of an sRGB byte.
pub fn linear(v: u8) -> f32 {
    static TABLE: LazyLock<[f32; 256]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let v = i as f32 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    TABLE[v as usize]
}

/// sRGB byte of a linear value, limited to 0-1.
fn srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let v = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Vec3 = Vec3::Z;

    /// Where the renderer puts its light in the front view.
    fn light() -> Vec3 {
        Vec3::new(0.3, 0.8, 0.55).normalize()
    }

    fn grey(metallic: f32, roughness: f32) -> MaterialSample {
        MaterialSample {
            base: [128, 128, 128, 255],
            metallic,
            roughness,
            occlusion: 1.0,
            emissive: Vec3::ZERO,
            normal: None,
        }
    }

    /// The green of every pixel of a sphere seen from the front.
    fn sphere(m: &MaterialSample) -> Vec<u8> {
        const R: i32 = 60;
        let mut out = Vec::new();
        for y in -R..=R {
            for x in -R..=R {
                let p = Vec2::new(x as f32, y as f32) / (R as f32 + 0.5);
                if p.length_squared() < 1.0 {
                    let n = p.extend((1.0 - p.length_squared()).sqrt());
                    out.push(shade(m, n, VIEW, light())[1]);
                }
            }
        }
        out
    }

    #[test]
    fn metal_has_more_contrast_than_matte() {
        let ratio = |m| {
            let s = sphere(&m);
            *s.iter().max().unwrap() as f32 / (*s.iter().min().unwrap()).max(1) as f32
        };
        let (metal, matte) = (ratio(grey(1.0, 0.2)), ratio(grey(0.0, 1.0)));
        assert!(matte > 1.5, "a black sphere? {matte}");
        assert!(metal >= 2.0 * matte, "metal {metal}, matte {matte}");
    }

    #[test]
    fn a_smooth_surface_has_a_smaller_highlight() {
        // Pixels at least half as bright as the brightest, without the environment.
        let size = |roughness| {
            let s = sphere(&MaterialSample {
                occlusion: 0.0,
                ..grey(1.0, roughness)
            });
            let peak = *s.iter().max().unwrap();
            assert!(peak > 60, "no highlight at roughness {roughness}: {peak}");
            s.iter().filter(|v| **v >= peak / 2).count()
        };
        let (smooth, rough) = (size(0.1), size(0.6));
        assert!(smooth * 2 < rough, "{smooth} and {rough} pixels");
    }

    #[test]
    fn emitted_light_shows_away_from_the_key_light() {
        let glowing = MaterialSample {
            emissive: Vec3::new(0.0, 0.5, 0.0),
            ..grey(0.0, 1.0)
        };
        let dark = shade(&grey(0.0, 1.0), VIEW, VIEW, -VIEW);
        let lit = shade(&glowing, VIEW, VIEW, -VIEW);
        assert_eq!((lit[0], lit[2]), (dark[0], dark[2]));
        assert!(lit[1] > 180 && lit[1] > dark[1] + 80, "{dark:?} {lit:?}");
        // No tone mapping: too much light is white, not another color.
        let bright = MaterialSample {
            emissive: Vec3::splat(100.0),
            ..glowing
        };
        assert_eq!(shade(&bright, VIEW, VIEW, -VIEW), [255; 3]);
    }

    #[test]
    fn occlusion_darkens_the_environment_only() {
        let shut = |m| MaterialSample {
            occlusion: 0.0,
            ..m
        };
        for m in [grey(0.0, 1.0), grey(1.0, 0.3)] {
            let env = shade(&m, VIEW, VIEW, -VIEW)[1];
            assert!(env > 30, "{env}");
            assert_eq!(shade(&shut(m), VIEW, VIEW, -VIEW), [0; 3]);
        }
        // Facing the light, most of what a matte surface shows is direct.
        let m = grey(0.0, 1.0);
        let (open, dim) = (
            shade(&m, light(), VIEW, light())[1],
            shade(&shut(m), light(), VIEW, light())[1],
        );
        assert!(dim < open && dim as f32 > 0.9 * open as f32, "{open} {dim}");
    }

    #[test]
    fn a_matte_surface_looks_like_plain_shading() {
        for base in [20u8, 128, 240] {
            let m = MaterialSample {
                base: [base, base, base, 255],
                ..grey(0.0, 1.0)
            };
            for n in [Vec3::X, Vec3::Y, Vec3::Z, -Vec3::Y, light()] {
                let plain = base as f32 * (0.38 + 0.62 * n.dot(light()).max(0.0));
                let got = shade(&m, n, VIEW, light())[1] as f32;
                assert!((got - plain).abs() <= 5.0, "{base} {n}: {got}, not {plain}");
            }
        }
    }

    #[test]
    fn the_normal_of_the_relief_replaces_the_one_of_the_geometry() {
        let m = MaterialSample {
            normal: Some(Vec3::Y),
            ..grey(1.0, 0.4)
        };
        let flat = grey(1.0, 0.4);
        let shown = shade(&m, Vec3::Z, VIEW, light());
        assert_eq!(shown, shade(&flat, Vec3::Y, VIEW, light()));
        assert_ne!(shown, shade(&flat, Vec3::Z, VIEW, light()));
    }

    #[test]
    fn the_average_is_the_mean_of_the_environment() {
        // Slices of a sphere of equal height have equal areas.
        const N: i32 = 500;
        let mut mean = Vec3::ZERO;
        for i in 0..N {
            let y = (i as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            for k in 0..100 {
                let (sin, cos) = (k as f32 / 100.0 * std::f32::consts::TAU).sin_cos();
                let r = (1.0 - y * y).sqrt();
                mean += environment(Vec3::new(r * sin, y, r * cos), 0.0) / (N * 100) as f32;
            }
        }
        assert!((mean - AVERAGE).abs().max_element() < 0.01, "{mean}");
        assert_eq!(environment(Vec3::Y, 1.0), AVERAGE);
    }

    #[test]
    fn degenerate_input_gives_a_sound_color() {
        let grazing = Vec3::new(1.0, 0.0, 1e-7);
        let vectors = [
            Vec3::ZERO,
            Vec3::splat(1e-30),
            Vec3::splat(f32::NAN),
            Vec3::X,
            -Vec3::X,
            grazing,
            VIEW,
            -VIEW,
            light(),
        ];
        for metallic in [0.0, 1.0] {
            for roughness in [0.0, 1e-20, 0.5, 1.0] {
                let m = grey(metallic, roughness);
                for n in vectors {
                    for view in vectors {
                        for l in vectors {
                            for normal in [None, Some(n)] {
                                let c = radiance(&MaterialSample { normal, ..m }, VIEW, view, l);
                                let d = radiance(&m, n, view, l);
                                for c in [c, d] {
                                    let ok = c.is_finite() && c.min_element() > 0.0;
                                    assert!(ok, "{m:?} {normal:?} {n} {view} {l}: {c}");
                                }
                            }
                        }
                    }
                }
            }
        }
        // Without a normal the point faces the eye; without a light it is as if behind.
        let m = grey(1.0, 0.4);
        let facing = shade(&m, VIEW, VIEW, light());
        assert_eq!(shade(&m, Vec3::ZERO, VIEW, light()), facing);
        let unlit = shade(&m, VIEW, VIEW, -VIEW);
        assert_eq!(shade(&m, VIEW, VIEW, Vec3::ZERO), unlit);
        // Lengths do not matter.
        assert_eq!(shade(&m, VIEW * 7.0, VIEW * 0.1, light() * 3.0), facing);
        // Roughness 0 is the smoothest surface there is, not a missing highlight.
        let mirror = shade(&grey(1.0, 0.0), light(), light(), light());
        assert_eq!(mirror, [255; 3]);
    }
}
