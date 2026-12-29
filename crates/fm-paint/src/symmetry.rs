//! Drawings and planes of symmetry: the mirror image of a shape, and whether a drawing is its
//! own mirror image.

use crate::image::ImageField;
use fm_scene::Object;
use fm_scene::decal::{Decal, DecalFill, DecalGeom, DecalShape};
use glam::{Mat4, Vec2, Vec3};

/// Points closer than this share of a drawing's size are the same.
const SAME: f32 = 1e-3;

/// The reflection across the plane through `origin` of unit normal `n`.
pub fn reflection(origin: Vec3, n: Vec3) -> Mat4 {
    let turn = |v: Vec3| v - n * (2.0 * n.dot(v));
    Mat4::from_cols(
        turn(Vec3::X).extend(0.0),
        turn(Vec3::Y).extend(0.0),
        turn(Vec3::Z).extend(0.0),
        (n * (2.0 * n.dot(origin))).extend(1.0),
    )
}

/// Where a plane of symmetry crosses the plane of a drawing: the line through its origin that
/// is square to `across`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    /// Of unit length.
    pub across: Vec2,
}

impl Line {
    /// The line of the reflection `m` of the mesh in a drawing placed by `to_decal`. `None`
    /// when its plane is not square to the drawing, when it passes further than `by` meters
    /// from the origin, or when a skewed node makes the mirror image of a shape another shape.
    pub fn of(to_decal: Mat4, m: Mat4, by: f32) -> Option<Line> {
        let r = to_decal * m * to_decal.inverse();
        // r = 1 - 2 a aᵀ: the longest column of a aᵀ gives a.
        let x = Vec2::new(1.0 - r.x_axis.x, -r.x_axis.y);
        let y = Vec2::new(-r.y_axis.x, 1.0 - r.y_axis.y);
        let a = if x.length_squared() > y.length_squared() {
            x
        } else {
            y
        };
        let mut a = a.try_normalize()?;
        // Without the rounding errors of the transforms, in the usual case.
        for axis in [Vec2::X, Vec2::Y] {
            if a.perp_dot(axis).abs() < 1e-5 {
                a = axis;
            }
        }
        let want = reflection(Vec3::ZERO, a.extend(0.0));
        let same = |a: glam::Vec4, b: glam::Vec4| (a - b).truncate().abs().max_element() < 1e-3;
        let square = same(r.x_axis, want.x_axis)
            && same(r.y_axis, want.y_axis)
            && same(r.z_axis, want.z_axis);
        // The origin goes twice as far as it is from the plane.
        (square && r.w_axis.truncate().length() <= by * 2.0).then_some(Line { across: a })
    }

    /// Signed distance from `p` to the line.
    pub fn side(&self, p: Vec2) -> f32 {
        self.across.dot(p)
    }

    pub fn mirror(&self, p: Vec2) -> Vec2 {
        p - self.across * (2.0 * self.side(p))
    }

    /// The point of the line that is the closest to `p`.
    pub fn snap(&self, p: Vec2) -> Vec2 {
        p - self.across * self.side(p)
    }

    /// The mirror image of a stroke's point, which has its half width.
    pub fn mirror_point(&self, p: Vec3) -> Vec3 {
        self.mirror(p.truncate()).extend(p.z)
    }

    /// The mirror image of a shape. An image is taken as symmetric.
    pub fn mirror_geom(&self, g: &DecalGeom) -> DecalGeom {
        match g {
            DecalGeom::Ellipse {
                center,
                radii,
                rotation,
            } => DecalGeom::Ellipse {
                center: self.mirror(*center),
                radii: *radii,
                // An axis at the angle r goes to 2 a + 180° - r, and it has no direction.
                rotation: 2.0 * self.across.to_angle() - rotation,
            },
            DecalGeom::Polygon { points } => DecalGeom::Polygon {
                points: points.iter().map(|p| self.mirror(*p)).collect(),
            },
            DecalGeom::Stroke { points } => DecalGeom::Stroke {
                points: points.iter().map(|p| self.mirror_point(*p)).collect(),
            },
            DecalGeom::Image { .. } => g.clone(),
        }
    }

    /// The mirror image of a fill. `None` for a radial gradient on an ellipse that this turns:
    /// it only has a width and a height.
    pub fn mirror_fill(&self, f: &DecalFill) -> Option<DecalFill> {
        Some(match f {
            DecalFill::Flat(c) => DecalFill::Flat(*c),
            DecalFill::Linear { colors, from, to } => DecalFill::Linear {
                colors: colors.clone(),
                from: self.mirror(*from),
                to: self.mirror(*to),
            },
            DecalFill::Radial {
                colors,
                center,
                radii,
            } => {
                let round = (radii.x - radii.y).abs() <= SAME * radii.max_element();
                let straight = self.across.abs().min_element() == 0.0;
                (round || straight).then(|| DecalFill::Radial {
                    colors: colors.clone(),
                    center: self.mirror(*center),
                    radii: *radii,
                })?
            }
        })
    }

    /// Whether a fill is its own mirror image, points `by` meters apart being the same.
    pub fn is_symmetric_fill(&self, f: &DecalFill, by: f32) -> bool {
        self.mirror_fill(f).is_some_and(|m| same_fill(&m, f, by))
    }

    /// How far a shape goes on each side of the line, as signed distances.
    pub fn extent(&self, g: &DecalGeom) -> (f32, f32) {
        let empty = (f32::INFINITY, f32::NEG_INFINITY);
        match g {
            DecalGeom::Ellipse {
                center,
                radii,
                rotation,
            } => {
                let q = Vec2::from_angle(-rotation).rotate(self.across) * *radii;
                let at = self.side(*center);
                (at - q.length(), at + q.length())
            }
            DecalGeom::Polygon { points } => points.iter().fold(empty, |(lo, hi), p| {
                (lo.min(self.side(*p)), hi.max(self.side(*p)))
            }),
            DecalGeom::Stroke { points } => points.iter().fold(empty, |(lo, hi), p| {
                let at = self.side(p.truncate());
                (lo.min(at - p.z), hi.max(at + p.z))
            }),
            DecalGeom::Image { size, .. } => {
                let half = self.across.abs().dot(*size * 0.5);
                (-half, half)
            }
        }
    }
}

fn near(a: Vec2, b: Vec2, by: f32) -> bool {
    (a - b).abs().max_element() <= by
}

/// Whether two fills give the same color everywhere.
fn same_fill(a: &DecalFill, b: &DecalFill, by: f32) -> bool {
    use DecalFill::*;
    match (a, b) {
        (Flat(a), Flat(b)) => a == b,
        (
            Linear { colors, from, to },
            Linear {
                colors: colors_b,
                from: from_b,
                to: to_b,
            },
        ) => {
            // Only the place along the gradient counts, and which end is the first does not.
            let same = |from_b: Vec2, to_b: Vec2| {
                let d = *to - *from;
                near(d, to_b - from_b, by) && d.normalize_or_zero().dot(*from - from_b).abs() <= by
            };
            let turned = colors.iter().eq(colors_b.iter().rev());
            colors == colors_b && same(*from_b, *to_b) || turned && same(*to_b, *from_b)
        }
        (
            Radial {
                colors,
                center,
                radii,
            },
            Radial {
                colors: colors_b,
                center: center_b,
                radii: radii_b,
            },
        ) => colors == colors_b && near(*center, *center_b, by) && near(*radii, *radii_b, by),
        _ => false,
    }
}

/// The offset `k` for which `same(i, (k - i) mod n)` holds for each point `i` of a closed
/// outline of `n`: it is the same one gone through the other way.
pub fn turned_round(n: usize, same: impl Fn(usize, usize) -> bool) -> Option<usize> {
    (0..n).find(|k| (0..n).all(|i| same(i, (k + n - i) % n)))
}

/// Whether `m`, the mirror image of `g`, is the shape `h`.
fn same_geom(m: &DecalGeom, h: &DecalGeom, by: f32) -> bool {
    use DecalGeom::*;
    let near3 = |a: Vec3, b: Vec3| (a - b).abs().max_element() <= by;
    match (m, h) {
        (
            Ellipse {
                center,
                radii,
                rotation,
            },
            Ellipse {
                center: center_b,
                radii: radii_b,
                rotation: rotation_b,
            },
        ) => {
            // The widths in three directions tell an ellipse.
            let width = |radii: Vec2, rotation: f32, at: f32| {
                (Vec2::from_angle(at - rotation) * radii).length()
            };
            near(*center, *center_b, by)
                && [0.0, 1.0, 2.0].iter().all(|at| {
                    (width(*radii, *rotation, *at) - width(*radii_b, *rotation_b, *at)).abs() <= by
                })
        }
        (Polygon { points: a }, Polygon { points: b }) => {
            let n = a.len();
            n == b.len()
                && ((0..n).any(|k| (0..n).all(|i| near(a[i], b[(i + k) % n], by)))
                    || turned_round(n, |i, j| near(a[i], b[j], by)).is_some())
        }
        (Stroke { points: a }, Stroke { points: b }) => {
            let n = a.len();
            if n != b.len() || n == 0 {
                return false;
            }
            let forward = a.iter().zip(b).all(|(p, q)| near3(*p, *q));
            let back = a.iter().zip(b.iter().rev()).all(|(p, q)| near3(*p, *q));
            // Closed: the point that is there twice counts once, and any can be the first.
            let closed = near3(a[0], a[n - 1]) && near3(b[0], b[n - 1]);
            forward || back || closed && turned_round(n - 1, |i, j| near3(a[i], b[j])).is_some()
        }
        (Image { .. }, Image { .. }) => m == h,
        _ => false,
    }
}

/// What a shape sets, besides its fill.
fn sets(s: &DecalShape) -> impl PartialEq + use<> {
    let relief = (s.height, s.bevel, s.bevel_curve);
    (s.opacity, s.softness, relief, s.surface)
}

/// Whether a drawing is its own mirror image for the reflection `m` of its mesh: each shape,
/// with what it sets and what clips it, has its image among the shapes.
pub fn is_symmetric(o: &Object, d: &Decal, m: Mat4) -> bool {
    let (lo, hi) = d.bounds();
    let by = (hi - lo).max_element() * SAME;
    let Some(line) = Line::of(d.to_decal, m, by) else {
        return false;
    };
    // The image of each shape. Clip shapes come first, so theirs is known.
    let mut images: Vec<usize> = Vec::new();
    for s in &d.shapes {
        if ImageField::of(o, &s.geom).is_some_and(|i| !i.is_symmetric(line.across)) {
            return false;
        }
        let geom = line.mirror_geom(&s.geom);
        let clip = s.clip.and_then(|k| images.get(k as usize)).copied();
        let is_image = |(j, t): (usize, &DecalShape)| {
            let fill = match (&s.fill, &t.fill) {
                (None, None) => true,
                (Some(a), Some(b)) => line.mirror_fill(a).is_some_and(|a| same_fill(&a, b, by)),
                _ => false,
            };
            !images.contains(&j)
                && sets(s) == sets(t)
                && t.clip.map(usize::from) == clip
                && fill
                && same_geom(&geom, &t.geom, by)
        };
        // Itself first: a shape on the plane may be there twice.
        let i = images.len();
        let all = std::iter::once(i).chain((0..d.shapes.len()).filter(|j| *j != i));
        match all.map(|j| (j, &d.shapes[j])).find(|t| is_image(*t)) {
            Some((j, _)) => images.push(j),
            None => return false,
        }
    }
    true
}
