//! The material of a surface point under PBR maps: its color without painted light, and
//! what the other maps say of it.

use crate::color::{self, linear};
use crate::generators::fbm;
use crate::{FaceCtx, MeshCtx, Sample, finish};
use fm_scene::paint::{Finish, Rgba, SurfaceFinish, SurfaceOverride};
use glam::Vec3;

/// The largest `emissive_strength`.
const MAX_STRENGTH: f32 = 100.0;

/// How a point reflects and emits light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface {
    pub metallic: f32,
    pub roughness: f32,
    /// Linear, times its strength.
    pub emissive: Vec3,
}

impl Surface {
    /// Unpainted faces, joints of patterns, and texels that show no face.
    pub const MATTE: Surface = Surface {
        metallic: 0.0,
        roughness: 1.0,
        emissive: Vec3::ZERO,
    };

    /// Without `roughness_variation`, which depends on the place.
    pub fn new(s: &SurfaceFinish) -> Surface {
        Surface {
            metallic: s.metallic,
            roughness: s.roughness,
            emissive: light(s.emissive, s.emissive_strength),
        }
    }

    /// This surface within what tools accept, for the values of a damaged file: they would end
    /// up in the GLB, which has no way to write some of them. Values in range do not change.
    pub(crate) fn bounded(self) -> Surface {
        let within = |v: f32, max: f32, other: f32| match v.is_nan() {
            true => other,
            false => v.clamp(0.0, max),
        };
        Surface {
            metallic: within(self.metallic, 1.0, Surface::MATTE.metallic),
            roughness: within(self.roughness, 1.0, Surface::MATTE.roughness),
            emissive: self.emissive.map(|v| within(v, MAX_STRENGTH, 0.0)),
        }
    }

    /// This surface with coverage `a` of `other` over it.
    fn mix(self, other: Surface, a: f32) -> Surface {
        Surface {
            metallic: mix(self.metallic, other.metallic, a),
            roughness: mix(self.roughness, other.roughness, a),
            emissive: Vec3::from_array(std::array::from_fn(|k| {
                mix(self.emissive[k], other.emissive[k], a)
            })),
        }
    }

    /// This surface with coverage `a` of the set fields of `o` over it. `emissive_strength`
    /// goes with `emissive` (default 1) and does nothing alone.
    pub(crate) fn cover(self, o: &SurfaceOverride, a: f32) -> Surface {
        let over = Surface {
            metallic: o.metallic.unwrap_or(self.metallic),
            roughness: o.roughness.unwrap_or(self.roughness),
            emissive: o.emissive.map_or(self.emissive, |c| {
                light(c, o.emissive_strength.unwrap_or(1.0))
            }),
        };
        self.mix(over, a)
    }
}

/// Exact at both ends and between equal values, so that a uniform material stays uniform.
fn mix(a: f32, b: f32, t: f32) -> f32 {
    if t >= 1.0 { b } else { a + (b - a) * t }
}

fn light(c: Rgba, strength: f32) -> Vec3 {
    Vec3::new(linear(c.0[0]), linear(c.0[1]), linear(c.0[2])) * strength
}

/// What the maps show at one point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Lit {
    pub color: [u8; 4],
    /// Ambient light that reaches the point: 1 in the open.
    pub open: f32,
    pub surface: Surface,
}

impl Lit {
    /// Occlusion, roughness and metallic as the texture holds them.
    pub fn orm(&self) -> [u8; 4] {
        [
            color::unit(self.open),
            color::unit(self.surface.roughness),
            color::unit(self.surface.metallic),
            255,
        ]
    }

    /// Mean of the points of a texel: linear, except the color, which has its own rule.
    pub fn average(points: &[Lit]) -> Option<Lit> {
        let first = points.first()?;
        if points.iter().all(|p| p == first) {
            return Some(*first);
        }
        // Around the first value, so that equal values give that very value.
        let mean = |get: &dyn Fn(&Lit) -> f32| {
            let a = get(first);
            a + points.iter().map(|p| get(p) - a).sum::<f32>() / points.len() as f32
        };
        let colors: Vec<[u8; 4]> = points.iter().map(|p| p.color).collect();
        Some(Lit {
            color: color::average(&colors)?,
            open: mean(&|p| p.open),
            surface: Surface {
                metallic: mean(&|p| p.surface.metallic),
                roughness: mean(&|p| p.surface.roughness),
                emissive: Vec3::from_array(std::array::from_fn(|k| {
                    mean(&|p| p.surface.emissive[k])
                })),
            },
        })
    }
}

/// The material at sample `s` of the face `fc`, given its ambient occlusion `ao`.
pub(crate) fn lit(mc: &MeshCtx, fc: &FaceCtx, s: &Sample, ao: f32) -> Lit {
    let (c, joint) = mc.ev.color_and_joint(fc.slot, s.local, fc.normal);
    let c = mc.decals.apply(c, s.face, s.local, fc.normal, fc.texel);
    let decals = |base| {
        mc.decals
            .apply_surface(base, s.face, s.local, fc.normal, fc.texel)
    };
    let Some(f) = &fc.finish else {
        return Lit {
            color: c.0,
            open: 1.0,
            surface: decals(Surface::MATTE).bounded(),
        };
    };
    let p = fc.world.transform_point3(s.local);
    // The finish of these maps has the wear in place of the highlight (see `face_finish`).
    let (band, crease) = mc.masks(fc, s);
    let wear = f.edges.wear * band;
    let worn = Surface {
        metallic: f.edges.wear_metallic,
        roughness: f.edges.wear_roughness,
        emissive: Vec3::ZERO,
    };
    let mut color = color::mix(finish::vary(c, &f.variation, p), f.edges.wear_tint, wear);
    color.0[3] = c.0[3];
    let cavity = match &mc.relief {
        Some(r) if f.relief.cavity > 0.0 => f.relief.cavity * r.at(s.face, s.local).sunk,
        _ => 0.0,
    };
    Lit {
        color: color.0,
        open: (1.0 - f.ao.strength * ao) * (1.0 - f.edges.crease * crease) * (1.0 - cavity),
        surface: decals(base(f, joint, p)).mix(worn, wear).bounded(),
    }
}

/// The surface the finish gives at world point `p`, before decals and wear. A `joint` is
/// filled with another material: no metal, gloss or light, whatever the finish.
fn base(f: &Finish, joint: bool, p: Vec3) -> Surface {
    if joint {
        return Surface::MATTE;
    }
    let mut s = Surface::new(&f.surface);
    let v = f.surface.roughness_variation;
    if v > 0.0 {
        let n = fbm(p / f.variation.scale.max(1e-4), 41) * 2.0 - 1.0;
        s.roughness = (s.roughness + v * n).clamp(0.0, 1.0);
    }
    s
}
