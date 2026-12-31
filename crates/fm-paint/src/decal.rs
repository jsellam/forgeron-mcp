//! Evaluation of decals: signed distances of their shapes, antialiased over the paint.

use crate::color;
use crate::image::ImageField;
use crate::material::Surface;
use crate::symmetry;
use fm_core::FaceId;
use fm_scene::decal::{Decal, DecalFill, DecalGeom, DecalShape, is_image_name};
use fm_scene::paint::Rgba;
use fm_scene::{MeshId, Object};
use glam::{Mat4, Vec2, Vec3};
use std::collections::HashSet;
use std::sync::Arc;

/// Distance from `p` to the segment `a`-`b`, and where along it (0-1).
fn segment(p: Vec2, a: Vec2, b: Vec2) -> (f32, f32) {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-18)).clamp(0.0, 1.0);
    (p.distance(a + ab * t), t)
}

/// Signed distance from `p` to the outline of `g`: negative inside. Exact for polygons,
/// first order (exact on the outline) for ellipses and tapered strokes. Colors use it as it
/// is; relief needs [`crate::relief::ellipse_distance`]. Images have theirs in their pixels,
/// see [`Placed::image`].
pub fn distance(g: &DecalGeom, p: Vec2) -> f32 {
    match g {
        DecalGeom::Ellipse {
            center,
            radii,
            rotation,
        } => {
            let q = Vec2::from_angle(-rotation).rotate(p - *center);
            let k = (q / *radii).length();
            let grad = (q / (*radii * *radii)).length();
            if grad < 1e-9 {
                return -radii.min_element();
            }
            k * (k - 1.0) / grad
        }
        DecalGeom::Polygon { points } => {
            let mut d = f32::INFINITY;
            let mut inside = false;
            for i in 0..points.len() {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                d = d.min(segment(p, a, b).0);
                if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x
                {
                    inside = !inside;
                }
            }
            if inside { -d } else { d }
        }
        DecalGeom::Stroke { points } => points
            .windows(2)
            .map(|w| {
                let (d, t) = segment(p, w[0].truncate(), w[1].truncate());
                d - (w[0].z + (w[1].z - w[0].z) * t)
            })
            .fold(f32::INFINITY, f32::min),
        // Without its pixels, it draws nothing.
        DecalGeom::Image { .. } => f32::INFINITY,
    }
}

fn fill(f: &DecalFill, p: Vec2) -> Rgba {
    match f {
        DecalFill::Flat(c) => *c,
        DecalFill::Linear { colors, from, to } => {
            let d = *to - *from;
            color::ramp(colors, (p - *from).dot(d) / d.length_squared().max(1e-18))
        }
        DecalFill::Radial {
            colors,
            center,
            radii,
        } => color::ramp(colors, ((p - *center) / *radii).length()),
    }
}

/// `src` over `dst` with coverage `a`.
fn over(dst: Rgba, src: Rgba, a: f32) -> Rgba {
    let a = a * src.0[3] as f32 / 255.0;
    let mut out = color::mix(dst, src, a);
    let da = dst.0[3] as f32 / 255.0;
    out.0[3] = ((da + (1.0 - da) * a) * 255.0).round() as u8;
    out
}

/// One placement of a decal (the drawing or its mirrored copy).
pub(crate) struct Placed<'a> {
    pub decal: &'a Decal,
    pub to_decal: Mat4,
    /// Normals: local → drawing space.
    normal: Mat4,
    lo: Vec2,
    hi: Vec2,
    min_facing: f32,
    mirrored: bool,
    /// The pixels of each shape that is an image, the same for both placements.
    images: Arc<Vec<Option<ImageField>>>,
}

/// The placements of a decal of `o`: the drawing, then its mirrored copy if it has one.
pub(crate) fn placements<'a>(o: &Object, d: &'a Decal) -> impl Iterator<Item = Placed<'a>> {
    let (mut lo, mut hi) = d.bounds();
    if d.shapes.iter().any(|s| !s.flip) {
        // Shapes that keep their side may leave the bounds of the copy.
        let m = Vec2::new(hi.x - lo.x, 0.0);
        (lo, hi) = (lo - m, hi + m);
    }
    let images = d.shapes.iter().map(|s| ImageField::of(o, &s.geom));
    let images = Arc::new(images.collect::<Vec<_>>());
    let place = move |to_decal: Mat4, mirrored| Placed {
        decal: d,
        to_decal,
        normal: to_decal.inverse().transpose(),
        lo,
        hi,
        min_facing: d.max_angle.to_radians().cos(),
        mirrored,
        images: images.clone(),
    };
    std::iter::once(place(d.to_decal, false)).chain(d.mirrored.map(|m| place(m, true)))
}

impl Placed<'_> {
    /// The pixels of shape `i`, when it is an image.
    pub fn image(&self, i: usize) -> Option<&ImageField> {
        self.images[i].as_ref()
    }

    /// Local point `p` of a face of local normal `n`, in the drawing, and that normal there
    /// (not of unit length). `None` where the drawing does not reach: too far along its
    /// direction, more than `margin` out of its bounds, or on a face turned away.
    pub fn reach(&self, p: Vec3, n: Vec3, margin: f32) -> Option<(Vec2, Vec3)> {
        let q = self.to_decal.transform_point3(p);
        let xy = q.truncate();
        let margin = Vec2::splat(margin);
        if q.z.abs() > self.decal.depth
            || xy.cmplt(self.lo - margin).any()
            || xy.cmpgt(self.hi + margin).any()
        {
            return None;
        }
        self.facing(n).map(|n| (xy, n))
    }

    /// Whether its bounds touch these ones, in the drawing.
    pub fn is_near(&self, lo: Vec2, hi: Vec2) -> bool {
        lo.cmple(self.hi).all() && hi.cmpge(self.lo).all()
    }

    /// The longer side of its bounds, in the drawing.
    pub fn size(&self) -> f32 {
        (self.hi - self.lo).max_element()
    }

    /// The local normal `n` in the drawing (not of unit length), `None` when its face is
    /// turned away.
    pub fn facing(&self, n: Vec3) -> Option<Vec3> {
        let n = self.normal.transform_vector3(n);
        (n.normalize_or_zero().z >= self.min_facing).then_some(n)
    }

    /// Bounds in the drawing of what the clip shapes of shape `i` leave of it. The first is
    /// not under the second when nothing is left.
    pub fn shape_bounds(&self, i: usize) -> (Vec2, Vec2) {
        let (mut lo, mut hi) = (Vec2::NEG_INFINITY, Vec2::INFINITY);
        let mut next = Some(i);
        while let Some(k) = next {
            let s = &self.decal.shapes[k];
            // Its place in the copy: `at` undoes itself.
            let (a, b) = s.geom.bounds();
            let (a, b) = (self.at(k, a), self.at(k, b));
            (lo, hi) = (lo.max(a.min(b)), hi.min(a.max(b)));
            // Clip shapes come first, so this ends.
            next = s.clip.map(usize::from).filter(|c| *c < k);
        }
        (lo, hi)
    }

    /// Coverage (0-1) of shape `i` at `p`, its clip shapes included.
    pub fn coverage(&self, i: usize, p: Vec2, texel: f32) -> f32 {
        let s: &DecalShape = &self.decal.shapes[i];
        let w = s.softness.max(texel).max(1e-7);
        let q = self.at(i, p);
        let d = match self.image(i) {
            Some(image) => image.distance(q),
            None => distance(&s.geom, q),
        };
        let t = (0.5 - d / w).clamp(0.0, 1.0);
        let c = if s.softness > texel {
            t * t * (3.0 - 2.0 * t)
        } else {
            t
        };
        match s.clip {
            // Clip shapes come first, so this ends.
            Some(k) if c > 0.0 && (k as usize) < i => c * self.coverage(k as usize, p, texel),
            _ => c,
        }
    }

    /// `p` as seen by shape `i`: shapes that do not flip are undone in the mirrored copy.
    /// Their place is mirrored, not their drawing, so they turn around the clip shape's
    /// center (or the drawing's origin).
    pub fn at(&self, i: usize, p: Vec2) -> Vec2 {
        let s = &self.decal.shapes[i];
        if self.mirrored && !s.flip {
            let clip = s.clip.map(usize::from).filter(|k| *k < i);
            let c = clip.map_or(0.0, |k| {
                let (lo, hi) = self.decal.shapes[k].geom.bounds();
                (lo.x + hi.x) * 0.5
            });
            Vec2::new(2.0 * c - p.x, p.y)
        } else {
            p
        }
    }
}

/// The most places of one drawing: those that 4 planes of symmetry make.
pub(crate) const MAX_PLACES: usize = 16;

/// The decals of a mesh, those that hold the images of one drawing together. A decal has two
/// places at most: `mirror` and `join_nodes` put the images that a second plane makes in
/// another one, right after it, and name it after the first (see [`is_image_name`]). The place
/// alone does not tell: two drawings that a person made can be mirror images of one another,
/// and separate drawings add up. The name alone does not either: a person can have given it, or
/// drawn the first again.
pub(crate) fn drawings(o: &Object, mesh: MeshId) -> Vec<Vec<&Decal>> {
    let mut out: Vec<Vec<&Decal>> = Vec::new();
    for d in o.state.paint.decals.iter().filter(|d| d.mesh == mesh) {
        match out.last_mut() {
            Some(of)
                if of.len() < MAX_PLACES / 2
                    && of
                        .iter()
                        .any(|b| is_image_name(&b.name, &d.name) && symmetry::is_image(b, d)) =>
            {
                of.push(d)
            }
            _ => out.push(vec![d]),
        }
    }
    out
}

/// A place of a drawing that reaches a point: its index, the place and what `reach` says of it.
type Reached<'p, 'a, R> = Option<(usize, &'p Placed<'a>, R)>;

/// The places of a drawing that reach a point.
pub(crate) fn reached<'p, 'a, R: Copy>(
    placements: &'p [Placed<'a>],
    reach: impl Fn(&Placed) -> Option<R>,
) -> Option<[Reached<'p, 'a, R>; MAX_PLACES]> {
    let places = placements.iter().enumerate();
    let mut found = places.filter_map(|(k, d)| Some((k, d, reach(d)?)));
    // Most points are in no drawing.
    let first = found.next()?;
    let mut out = [None; MAX_PLACES];
    for (slot, r) in out.iter_mut().zip(std::iter::once(first).chain(found)) {
        *slot = Some(r);
    }
    Some(out)
}

/// A drawing: its places, in one decal or more.
struct Drawn<'a> {
    placements: Vec<Placed<'a>>,
    /// Faces that share their texels with their image by what leads from one place to another,
    /// with these two places.
    shared: Vec<(usize, usize, HashSet<FaceId>)>,
}

impl Drawn<'_> {
    /// Whether the texels of `face` show what is at the places `a` and `b`.
    fn meet(&self, face: FaceId, a: usize, b: usize) -> bool {
        let pair = (a.min(b), a.max(b));
        let mut shared = self.shared.iter();
        shared.any(|(a, b, faces)| (*a, *b) == pair && faces.contains(&face))
    }
}

/// The decals of one mesh, ready to evaluate.
pub struct Decals<'a>(Vec<Drawn<'a>>);

impl<'a> Decals<'a> {
    pub fn new(o: &'a Object, mesh: MeshId) -> Decals<'a> {
        let faces = o.state.meshes.get(&mesh);
        let mut same_uvs = None;
        let drawn = drawings(o, mesh).into_iter().map(|decals| {
            let placements = decals.into_iter().flat_map(|d| placements(o, d));
            let placements: Vec<Placed> = placements.collect();
            let mut shared = Vec::new();
            for (b, to) in placements.iter().enumerate() {
                for (a, from) in placements[..b].iter().enumerate() {
                    let m = from.to_decal.inverse() * to.to_decal;
                    let faces = {
                        let of =
                            || faces.map_or_else(Default::default, |f| symmetry::SameUvs::of(f));
                        same_uvs.get_or_insert_with(of).shared(m)
                    };
                    if !faces.is_empty() {
                        shared.push((a, b, faces));
                    }
                }
            }
            Drawn { placements, shared }
        });
        Decals(drawn.collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `base` with the drawings over it, at local point `p` of `face`, of local normal `n`.
    /// `texel` is the size of a texel in meters.
    pub fn apply(&self, base: Rgba, face: FaceId, p: Vec3, n: Vec3, texel: f32) -> Rgba {
        let mut c = base;
        let filled = |s: &DecalShape| s.fill.is_some();
        self.each_shape(filled, face, (p, n), texel, |d, i, xy, a| {
            let s = &d.decal.shapes[i];
            if let Some(f) = &s.fill {
                c = over(c, fill(f, d.at(i, xy)), a * s.opacity);
            }
        });
        c
    }

    /// Same for the material: `base` with the material of the drawings over it.
    pub fn apply_surface(
        &self,
        base: Surface,
        face: FaceId,
        p: Vec3,
        n: Vec3,
        texel: f32,
    ) -> Surface {
        let mut c = base;
        let sets = |s: &DecalShape| !s.surface.is_empty();
        self.each_shape(sets, face, (p, n), texel, |d, i, _, a| {
            let s = &d.decal.shapes[i];
            c = c.cover(&s.surface, a * s.opacity);
        });
        c
    }

    /// Call `f` for each shape that is `wanted` and shows at this point (and normal), in order:
    /// the placement, the shape's index, the point in the drawing and the coverage there.
    fn each_shape(
        &self,
        wanted: impl Fn(&DecalShape) -> bool,
        face: FaceId,
        (p, n): (Vec3, Vec3),
        texel: f32,
        mut f: impl FnMut(&Placed, usize, Vec2, f32),
    ) {
        let mut show = |d: &Placed, i: usize, xy, a| {
            if a * d.decal.shapes[i].opacity > 0.0 {
                f(d, i, xy, a);
            }
        };
        for drawn in &self.0 {
            let shapes = &drawn.placements[0].decal.shapes;
            let shapes = || (0..shapes.len()).filter(|i| wanted(&shapes[*i]));
            let reach = |d: &Placed| d.reach(p, n, texel).map(|(xy, _)| xy);
            let Some(mut left) = reached(&drawn.placements, reach) else {
                continue;
            };
            for first in 0..left.len() {
                let Some((a, ..)) = left[first] else {
                    continue;
                };
                // Faces on both sides of a plane can show the same texel. Each shape is there
                // once, or its border would be painted twice next to the plane, where it meets
                // its mirror image.
                let mut here = [None; MAX_PLACES];
                for (slot, place) in here.iter_mut().zip(&mut left[first..]) {
                    *slot = place.take_if(|(b, ..)| a == *b || drawn.meet(face, a, *b));
                }
                for i in shapes() {
                    let covers = here.iter().flatten();
                    let covers = covers.map(|(_, d, xy)| (d, xy, d.coverage(i, *xy, texel)));
                    // The first of equals.
                    let most = covers.reduce(|a, b| if b.2 > a.2 { b } else { a });
                    if let Some((d, xy, a)) = most {
                        show(d, i, *xy, a);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_are_signed_and_exact_on_axes() {
        let e = DecalGeom::Ellipse {
            center: Vec2::new(1.0, 0.0),
            radii: Vec2::new(0.2, 0.1),
            rotation: std::f32::consts::FRAC_PI_2,
        };
        // Turned by 90 degrees: 0.2 tall, 0.1 wide.
        assert!(distance(&e, Vec2::new(1.0, 0.2)).abs() < 1e-6);
        assert!(distance(&e, Vec2::new(1.1, 0.0)).abs() < 1e-6);
        assert!(distance(&e, Vec2::new(1.0, 0.0)) < 0.0);
        assert!(distance(&e, Vec2::new(1.3, 0.0)) > 0.0);

        // Concave: the notch is outside.
        let l = DecalGeom::Polygon {
            points: [[0., 0.], [2., 0.], [2., 1.], [1., 1.], [1., 2.], [0., 2.]]
                .map(Vec2::from)
                .to_vec(),
        };
        assert!((distance(&l, Vec2::new(0.5, 0.5)) + 0.5).abs() < 1e-6);
        assert!((distance(&l, Vec2::new(1.5, 1.5)) - 0.5).abs() < 1e-6);

        let s = DecalGeom::Stroke {
            points: vec![Vec3::new(0.0, 0.0, 0.1), Vec3::new(1.0, 0.0, 0.3)],
        };
        assert!((distance(&s, Vec2::new(0.5, 0.2))).abs() < 1e-6);
        assert!((distance(&s, Vec2::new(1.4, 0.0)) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn over_blends_and_keeps_opaque() {
        let (k, w) = (Rgba([0, 0, 0, 255]), Rgba([255, 255, 255, 128]));
        assert_eq!(over(k, w, 1.0), Rgba([128, 128, 128, 255]));
        assert_eq!(over(k, w, 0.0), k);
    }
}
