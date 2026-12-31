//! Relief: the height of the surface at a point, in meters, from what is painted on it.
//! The shape of the mesh does not change; the maps only show the heights.

use crate::Evaluator;
use crate::decal::{self, Placed};
use crate::generators::{fbm, grain_noise, half_gap, pattern_cell, ramp_noise};
use crate::image::Heights;
use fm_core::FaceId;
use fm_scene::decal::{Decal, DecalGeom, DecalShape, ImageMode};
use fm_scene::paint::{BevelCurve, PaintKind, PaintSpace, ReliefFinish};
use fm_scene::{MeshId, Object};
use glam::{Mat4, Vec2, Vec3};

/// Seed of the grain of fills and gradients, which have no noise of their own.
const GRAIN_SEED: u32 = 59;

/// How far a bevel has risen, 0-1, at `t` of its width from the outline inward (clamped to
/// 0-1).
pub fn curve(c: BevelCurve, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let u = 1.0 - t;
    match c {
        BevelCurve::Linear => t,
        BevelCurve::CubicIn => t * t * t,
        BevelCurve::CubicOut => 1.0 - u * u * u,
        BevelCurve::CubicInOut if t < 0.5 => 4.0 * t * t * t,
        BevelCurve::CubicInOut => 1.0 - 4.0 * u * u * u,
        BevelCurve::Smoothstep => t * t * (3.0 - 2.0 * t),
        BevelCurve::CircOut => (1.0 - u * u).sqrt(),
    }
}

/// The part (0-1) of its full height that a shape reaches at the distance `inside` its outline
/// (negative outside). Without a bevel it is a step. One that goes down follows the same curve.
pub(crate) fn rise(inside: f32, bevel: f32, c: BevelCurve) -> f32 {
    if bevel > 0.0 {
        curve(c, inside / bevel)
    } else if inside >= 0.0 {
        1.0
    } else {
        0.0
    }
}

/// The width of a bevel stored as `bevel`: 0 means as wide as its shape is high or deep.
pub(crate) fn bevel_width(bevel: f32, height: f32) -> f32 {
    if bevel > 0.0 { bevel } else { height.abs() }
}

/// Signed distance from `p` to an ellipse centered on the origin, negative inside. Exact,
/// so that a bevel has the same width all around a long ellipse.
pub fn ellipse_distance(p: Vec2, radii: Vec2) -> f32 {
    if radii.x == radii.y {
        return p.length() - radii.x;
    }
    // By symmetry in the first quadrant, `a` along the long axis.
    let (p, r) = (p.abs(), radii.max(Vec2::splat(f32::MIN_POSITIVE)));
    let (long, short) = if r.x > r.y { (0, 1) } else { (1, 0) };
    let (pa, pb) = (p[long] as f64, p[short] as f64);
    let (a, b) = (r[long] as f64, r[short] as f64);
    // The closest point of the ellipse.
    let (x, y) = if pb == 0.0 {
        let k = a * pa / (a * a - b * b);
        if k < 1.0 {
            (a * k, b * (1.0 - k * k).sqrt())
        } else {
            (a, 0.0)
        }
    } else if pa == 0.0 {
        (0.0, b)
    } else {
        // The line from it to `p` is along the normal of the ellipse, so it is
        // (ratio pa / (u + ratio - 1), pb / u) for the u that puts it on the ellipse:
        // the largest root of f(u) = (n / (u + ratio - 1))² + (z / u)² - 1. Newton's
        // method climbs to it without passing it, since f is convex and starts positive.
        let ratio = (a / b).powi(2);
        let (n, z) = (ratio * pa / a, pb / b);
        let mut u = z.max(n - (ratio - 1.0));
        for _ in 0..64 {
            let (s, t) = (n / (u + ratio - 1.0), z / u);
            let slope = 2.0 * (s * s / (u + ratio - 1.0) + t * t / u);
            let step = (s * s + t * t - 1.0) / slope;
            u += step.max(0.0);
            if step <= u * 1e-10 {
                break;
            }
        }
        (ratio * pa / (u + ratio - 1.0), pb / u)
    };
    let d = (pa - x).hypot(pb - y) as f32;
    let inside = (pa / a).powi(2) + (pb / b).powi(2) < 1.0;
    if inside { -d } else { d }
}

/// Signed distance to the outline of a shape, like [`decal::distance`] but exact for
/// ellipses too. Tapered strokes keep the first order: where the width changes fast, their
/// bevel is slightly uneven.
pub(crate) fn distance(g: &DecalGeom, p: Vec2) -> f32 {
    match g {
        DecalGeom::Ellipse {
            center,
            radii,
            rotation,
        } => ellipse_distance(Vec2::from_angle(-rotation).rotate(p - *center), *radii),
        _ => decal::distance(g, p),
    }
}

/// A height drawn in the space that `m` leads to is this many times as high in the space `m`
/// starts from, on a face of unit normal `n` there: 1 / s when `m` scales by s.
pub(crate) fn normal_stretch(m: Mat4, n: Vec3) -> f32 {
    m.inverse().transpose().transform_vector3(n).length()
}

/// Height of a surface point over the flat face.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Height {
    /// Meters in the space of the mesh, along the normal of the face.
    pub local: f32,
    /// 0-1: how deep the point is in a joint or an engraved shape, for cavities. 1 on the
    /// floor of either; where several overlap, the deepest in its own depth counts.
    pub sunk: f32,
}

impl Height {
    /// Add a height. One that would not give a finite sum comes from a degenerate transform:
    /// it is left out.
    fn add(&mut self, local: f32, sunk: f32) {
        let sum = self.local + local;
        if sum.is_finite() {
            self.local = sum;
            self.sunk = self.sunk.max(sunk);
        }
    }
}

/// What the height at a point of a face depends on, besides the point.
struct FaceRelief {
    normal: Vec3,
    /// Operation, when it has relief.
    op: Option<usize>,
    /// The normal in the operation's space, and [`normal_stretch`] to that space.
    op_normal: Vec3,
    stretch: f32,
}

/// The shapes of a drawing that form one relief: those of one height and one clip shape, as
/// they form one patch of color, whatever is drawn between them.
struct Group {
    height: f32,
    clip: Option<u16>,
    outlines: Vec<Outline>,
    /// One height map, never joined with other shapes: its relief is its own.
    map: bool,
    /// The heights of that map, when its image can be read.
    heights: Option<Heights>,
}

/// The shapes of a group whose bevels are the same: together they have one outline.
struct Outline {
    shapes: Vec<usize>,
    bevel: f32,
    curve: BevelCurve,
}

/// A drawing with relief: its groups of shapes, and its places, in one decal or more.
struct DecalRelief<'a> {
    placements: Vec<Placed<'a>>,
    groups: Vec<Group>,
    /// Bounds of each shape.
    bounds: Vec<(Vec2, Vec2)>,
}

impl<'a> DecalRelief<'a> {
    /// `None` when the drawing is flat. All its decals have the same shapes.
    fn new(o: &Object, decals: Vec<&'a Decal>) -> Option<DecalRelief<'a>> {
        let d = *decals.first()?;
        let mut groups: Vec<Group> = Vec::new();
        let raised = d.shapes.iter().enumerate();
        for (i, s) in raised.filter(|(_, s)| s.height != 0.0) {
            let map = matches!(s.geom, DecalGeom::Image { mode, .. } if mode == ImageMode::Height);
            let same = |g: &Group| !(g.map || map) && (g.height, g.clip) == (s.height, s.clip);
            let at = groups.iter().position(same).unwrap_or_else(|| {
                groups.push(Group {
                    height: s.height,
                    clip: s.clip,
                    outlines: Vec::new(),
                    map,
                    heights: None,
                });
                groups.len() - 1
            });
            let (bevel, curve) = (bevel_width(s.bevel, s.height), s.bevel_curve);
            let outlines = &mut groups[at].outlines;
            match outlines
                .iter_mut()
                .find(|o| (o.bevel, o.curve) == (bevel, curve))
            {
                Some(o) => o.shapes.push(i),
                None => outlines.push(Outline {
                    shapes: vec![i],
                    bevel,
                    curve,
                }),
            }
        }
        if groups.is_empty() {
            return None;
        }
        let placements = decals.into_iter().flat_map(|d| decal::placements(o, d));
        let placements: Vec<Placed> = placements.collect();
        for g in groups.iter_mut().filter(|g| g.map) {
            // All the places show the same image.
            g.heights = placements[0]
                .image(g.outlines[0].shapes[0])
                .and_then(|i| i.heights());
        }
        Some(DecalRelief {
            placements,
            groups,
            bounds: d.shapes.iter().map(|s| s.geom.bounds()).collect(),
        })
    }

    fn add(&self, h: &mut Height, p: Vec3, n: Vec3) {
        // With the point in the drawing and the stretch.
        let reach = |d: &Placed| d.reach(p, n, 0.0).map(|(xy, n)| (xy, n.length()));
        let Some(reached) = decal::reached(&self.placements, reach) else {
            return;
        };
        for g in &self.groups {
            // The highest of its outlines, the mirror images too: a drawing that crosses the
            // plane of symmetry is not twice as high there.
            let (mut high, mut stretch, mut shown) = (0.0, 0.0, None);
            for (_, d, (xy, s)) in reached.iter().flatten() {
                for o in &g.outlines {
                    let inside = self.inside(o, g.clip, d, *xy);
                    if inside > 0.0 {
                        let rise = rise(inside, o.bevel, o.curve);
                        if shown.is_none() || rise * s > high * stretch {
                            (high, stretch, shown) = (rise, *s, Some((d, *xy)));
                        }
                    }
                }
            }
            if let Some((d, xy)) = shown {
                let (part, sunk) = match &g.heights {
                    // The bevel only fades the border of the image.
                    Some(heights) => {
                        let v = heights.at(d.at(g.outlines[0].shapes[0], xy));
                        (high * v, high * heights.sunk(v, g.height > 0.0))
                    }
                    None => (high, if g.height < 0.0 { high } else { 0.0 }),
                };
                h.add(g.height * part * stretch, sunk);
            }
        }
    }

    /// Distance from `p` to an outline in one placement, positive inside it and its clip.
    fn inside(&self, o: &Outline, clip: Option<u16>, d: &Placed, p: Vec2) -> f32 {
        let mut inside = f32::NEG_INFINITY;
        for i in &o.shapes {
            inside = inside.max(self.shape(*i, d, p));
        }
        let mut clip = clip.map(usize::from);
        let mut limit = o.shapes[0];
        while let Some(k) = clip.filter(|k| inside > 0.0 && *k < limit) {
            inside = inside.min(self.shape(k, d, p));
            // Clip shapes come first, so this ends.
            limit = k;
            clip = d.decal.shapes[k].clip.map(usize::from);
        }
        inside
    }

    /// The same for one shape, without its clip. How far outside does not matter: anywhere
    /// out of its bounds is as good as infinitely far.
    fn shape(&self, i: usize, d: &Placed, p: Vec2) -> f32 {
        let s: &DecalShape = &d.decal.shapes[i];
        let p = d.at(i, p);
        let (lo, hi) = self.bounds[i];
        if p.cmplt(lo).any() || p.cmpgt(hi).any() {
            return f32::NEG_INFINITY;
        }
        match d.image(i) {
            Some(image) => -image.distance(p),
            None => -distance(&s.geom, p),
        }
    }
}

/// The space an operation draws its relief in. Plain colors have none: their grain keeps
/// its size in the world, like the noise of [`PaintKind::Noise`].
pub(crate) fn space(kind: &PaintKind) -> PaintSpace {
    match kind {
        PaintKind::Fill { .. } | PaintKind::Noise { .. } => PaintSpace::World,
        PaintKind::Gradient { space, .. }
        | PaintKind::Ramp { space, .. }
        | PaintKind::Pattern { space, .. } => *space,
    }
}

/// Whether an operation of this kind shows any of the relief `r`.
pub(crate) fn has_relief(kind: &PaintKind, r: &ReliefFinish) -> bool {
    r.grain != 0.0 || r.joint != 0.0 && matches!(kind, PaintKind::Pattern { .. })
}

/// The relief of the operations and decals of one mesh (texture mode), whatever the
/// object's `maps`.
pub struct HeightField<'a> {
    ev: Evaluator<'a>,
    /// Resolved relief of each operation.
    ops: Vec<ReliefFinish>,
    /// By face ID.
    faces: Vec<Option<FaceRelief>>,
    decals: Vec<DecalRelief<'a>>,
}

impl<'a> HeightField<'a> {
    pub fn new(o: &'a Object, mesh: MeshId) -> Self {
        let paint = &o.state.paint;
        let ev = Evaluator::new(o, mesh);
        let ops: Vec<ReliefFinish> = paint
            .ops
            .iter()
            .map(|op| paint.finish.resolve(&op.finish).relief)
            .collect();
        let mut faces = Vec::new();
        let mesh_faces = o.state.meshes.get(&mesh).into_iter();
        for (id, normal, face) in
            mesh_faces.flat_map(|m| m.faces().map(|(id, f)| (id, m.face_normal(f), f)))
        {
            let op = face.paint.map(usize::from);
            let op = op.filter(|&i| ops.get(i).is_some_and(|r| has_relief(&ev.ops[i].kind, r)));
            let (mut op_normal, mut stretch) = (normal, 1.0);
            if let Some(i) = op {
                let space = space(&ev.ops[i].kind);
                op_normal = ev.in_space(i, space, Vec3::ZERO, normal).1;
                if space == PaintSpace::World {
                    stretch = normal_stretch(ev.world[i], normal);
                }
            }
            faces.resize_with(id as usize, || None);
            faces.push(Some(FaceRelief {
                normal,
                op,
                op_normal,
                stretch,
            }));
        }
        let drawings = decal::drawings(o, mesh).into_iter();
        HeightField {
            ev,
            ops,
            faces,
            decals: drawings.filter_map(|d| DecalRelief::new(o, d)).collect(),
        }
    }

    /// Whether the height is 0 everywhere.
    pub(crate) fn is_flat(&self) -> bool {
        self.decals.is_empty() && self.faces.iter().flatten().all(|f| f.op.is_none())
    }

    /// The height at local point `p` of a face: the relief of its operation plus that of the
    /// decals that reach it. It is the raw height, exact at that point: it is neither
    /// averaged over a texel nor limited in slope, and it is vertical on some outlines.
    pub fn at(&self, face: FaceId, p: Vec3) -> Height {
        let mut h = Height::default();
        if let Some(Some(f)) = self.faces.get(face as usize) {
            if let Some(i) = f.op {
                self.add_op(&mut h, i, f, p);
            }
            for d in &self.decals {
                d.add(&mut h, p, f.normal);
            }
        }
        h
    }

    /// Add the relief of operation `i` at local point `p` of the face `f`.
    fn add_op(&self, h: &mut Height, i: usize, f: &FaceRelief, p: Vec3) {
        let (kind, r) = (&self.ev.ops[i].kind, &self.ops[i]);
        let q = self.ev.point_in_space(i, space(kind), p);
        // Outside patterns, the top of a cell is everywhere.
        let mut top = 1.0;
        let noise = match kind {
            PaintKind::Pattern { gap, seed, .. } => {
                let Some(cell) = pattern_cell(kind, q, f.op_normal) else {
                    return;
                };
                // The border is the one of the color. In `cells` it is not a true distance
                // (half the difference between the two nearest sites), so the slope is
                // wider in some places than in others.
                // Without a joint the grain still needs a slope, or it would jump from one
                // cell to the next.
                let bevel = bevel_width(r.bevel, if r.joint != 0.0 { r.joint } else { r.grain });
                top = rise(cell.border - half_gap(*gap), bevel, r.bevel_curve);
                if r.joint != 0.0 {
                    h.add(-r.joint * (1.0 - top) * f.stretch, 1.0 - top);
                }
                if r.grain == 0.0 || top == 0.0 {
                    return;
                }
                grain_noise(cell.grain_p, *seed)
            }
            PaintKind::Noise { scale, seed, .. } => fbm(q / scale.max(1e-4), *seed) * 2.0 - 1.0,
            PaintKind::Ramp {
                scale,
                stretch,
                warp,
                seed,
                ..
            } => ramp_noise(*scale, *stretch, *warp, *seed, q) * 2.0 - 1.0,
            PaintKind::Fill { .. } | PaintKind::Gradient { .. } => {
                fbm(q / r.grain_scale.max(1e-4), GRAIN_SEED) * 2.0 - 1.0
            }
        };
        // Faded in the joints, which hides its jump from one cell to the next.
        h.add(r.grain * noise * top * f.stretch, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generators::pattern_color;
    use crate::testing::*;
    use fm_scene::decal::{DecalFill, DecalGeom, DecalShape};
    use fm_scene::paint::{PatternKind, Rgba};
    use glam::Vec2Swizzles;
    use std::sync::Arc;

    const CURVES: [(BevelCurve, f32); 6] = [
        (BevelCurve::Linear, 0.5),
        (BevelCurve::CubicIn, 0.125),
        (BevelCurve::CubicOut, 0.875),
        (BevelCurve::CubicInOut, 0.5),
        (BevelCurve::Smoothstep, 0.5),
        (BevelCurve::CircOut, 0.8660),
    ];

    /// A shape of this height, with a linear bevel.
    fn shape(geom: DecalGeom, height: f32, bevel: f32) -> DecalShape {
        DecalShape {
            id: None,
            geom,
            fill: None,
            opacity: 1.0,
            softness: 0.0,
            clip: None,
            flip: true,
            height,
            bevel,
            bevel_curve: BevelCurve::Linear,
            surface: Default::default(),
        }
    }

    fn rect(lo: [f32; 2], hi: [f32; 2]) -> DecalGeom {
        DecalGeom::Polygon {
            points: vec![
                Vec2::from(lo),
                Vec2::new(hi[0], lo[1]),
                Vec2::from(hi),
                Vec2::new(lo[0], hi[1]),
            ],
        }
    }

    fn line(a: [f32; 2], b: [f32; 2], width: f32) -> DecalGeom {
        let point = |p: [f32; 2]| Vec2::from(p).extend(width * 0.5);
        DecalGeom::Stroke {
            points: vec![point(a), point(b)],
        }
    }

    fn disc(r: f32) -> DecalGeom {
        DecalGeom::Ellipse {
            center: Vec2::ZERO,
            radii: Vec2::splat(r),
            rotation: 0.0,
        }
    }

    /// The 2 m cube with these shapes drawn in the middle of its top: x right, y towards -Z.
    fn drawn(shapes: Vec<DecalShape>) -> Object {
        let mut o = cube();
        o.state.paint.decals.push(Decal {
            name: "d".into(),
            mesh: o.node(o.root()).mesh.unwrap(),
            to_decal: Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
                * Mat4::from_translation(-Vec3::Y),
            mirrored: None,
            depth: 0.1,
            max_angle: 80.0,
            shapes,
        });
        o
    }

    /// The same with its mirror image across x = 0.
    fn mirrored(shapes: Vec<DecalShape>) -> Object {
        let mut o = drawn(shapes);
        let d = &mut o.state.paint.decals[0];
        d.mirrored = Some(d.to_decal * Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)));
        o
    }

    fn field(o: &Object) -> HeightField<'_> {
        HeightField::new(o, o.node(o.root()).mesh.unwrap())
    }

    /// The height at (x, y) of the drawing on the top.
    fn top(o: &Object, x: f32, y: f32) -> Height {
        field(o).at(face_near(o, Vec3::Y, Vec3::Y), Vec3::new(x, 1.0, -y))
    }

    #[track_caller]
    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-6, "{a} is not {b}");
    }

    fn pattern(kind: PatternKind, gap: f32, space: PaintSpace) -> PaintKind {
        PaintKind::Pattern {
            pattern: kind,
            size: Vec2::new(0.4, 0.25),
            gap,
            gap_color: Rgba([255, 0, 0, 255]),
            colors: vec![Rgba(GREY)],
            grain: 0.0,
            offset: None,
            axis: Vec3::X,
            space,
            seed: 3,
        }
    }

    /// The cube painted with `kind`, of this relief.
    fn painted(kind: PaintKind, relief: ReliefFinish) -> Object {
        let mut o = cube();
        o.state.paint.ops[0].kind = kind;
        o.state.paint.finish.relief = relief;
        o
    }

    fn place(o: &mut Object, m: Mat4) {
        let root = o.root();
        o.node_mut(root).set_from_matrix(m);
    }

    /// Points spread over the top of the cube.
    fn spread() -> impl Iterator<Item = (f32, f32)> {
        (0..900).map(|i| {
            (
                (i % 30) as f32 * 0.0637 - 0.93,
                (i / 30) as f32 * 0.0611 - 0.9,
            )
        })
    }

    #[test]
    fn curves_hit_their_values() {
        for (c, half) in CURVES {
            assert_eq!((curve(c, 0.0), curve(c, 1.0)), (0.0, 1.0), "{c:?}");
            assert_eq!((curve(c, -3.0), curve(c, 9.0)), (0.0, 1.0), "{c:?}");
            assert!((curve(c, 0.5) - half).abs() < 1e-4, "{c:?}");
            let mut last = 0.0;
            for i in 0..=100 {
                let v = curve(c, i as f32 / 100.0);
                assert!(v >= last, "{c:?} goes down at {i}");
                last = v;
            }
        }
    }

    #[test]
    fn shapes_rise_from_the_outline_inward() {
        for (inside, part) in [
            (-1.0, 0.0),
            (0.0, 0.0),
            (0.01, 0.25),
            (0.04, 1.0),
            (9.0, 1.0),
        ] {
            near(rise(inside, 0.04, BevelCurve::Linear), part);
        }
        // No bevel: a step.
        let step = |inside| rise(inside, 0.0, BevelCurve::Linear);
        assert_eq!((step(-1e-9), step(0.0), step(1e-9)), (0.0, 1.0, 1.0));
    }

    #[test]
    fn ellipse_distance_is_exact() {
        let radii = Vec2::new(0.4, 0.1);
        near(ellipse_distance(Vec2::ZERO, radii), -0.1);
        near(ellipse_distance(Vec2::ZERO, radii.yx()), -0.1);
        near(ellipse_distance(Vec2::new(0.3, 0.4), Vec2::splat(0.2)), 0.3);
        for radii in [
            radii,
            radii.yx(),
            Vec2::new(1.0, 0.004),
            Vec2::new(0.3, 0.299),
        ] {
            let n = 100_000;
            let outline: Vec<Vec2> = (0..n)
                .map(|i| Vec2::from_angle(i as f32 / n as f32 * std::f32::consts::TAU) * radii)
                .collect();
            let check = |p: Vec2| {
                let near = outline.iter().map(|q| q.distance_squared(p));
                let want = near.fold(f32::INFINITY, f32::min).sqrt();
                let inside = (p / radii).length() < 1.0;
                let d = ellipse_distance(p, radii);
                let want = if inside { -want } else { want };
                assert!((d - want).abs() < 1e-4, "{p} in {radii}: {d}, not {want}");
            };
            check(Vec2::new(0.35, 0.0));
            // Inside and outside, on both sides of each axis, near them and on them.
            for k in [-1.4, -0.9, -0.3, -1e-5, 0.0, 0.05, 0.6, 0.97, 1.2] {
                for l in [-1.1, -0.5, 0.0, 1e-6, 0.02, 0.3, 0.99] {
                    check(Vec2::new(k, l) * radii);
                }
            }
        }
    }

    #[test]
    fn crossing_strokes_make_no_bump() {
        let bar = shape(line([-0.2, 0.2], [0.2, 0.2], 0.05), 0.002, 0.002);
        let stem = shape(line([0.0, 0.2], [0.0, -0.2], 0.05), 0.002, 0.002);
        let o = drawn(vec![bar.clone(), stem.clone()]);
        near(top(&o, 0.0, 0.2).local, 0.002);
        near(top(&o, 0.0, -0.1).local, 0.002);
        assert_eq!(top(&o, 0.3, -0.1), Height::default());
        // Nor with another bevel, or with a flat shape drawn between them.
        let mut other = stem.clone();
        other.bevel = 0.003;
        let flat = shape(disc(0.1), 0.0, 0.0);
        for shapes in [vec![bar.clone(), other], vec![bar, flat, stem]] {
            let o = drawn(shapes);
            near(top(&o, 0.0, 0.2).local, 0.002);
            near(top(&o, 0.0, -0.1).local, 0.002);
        }
    }

    #[test]
    fn the_largest_rise_wins_between_bevels() {
        // Two squares that share the band 0 < x < 0.1, with bevels of 1 and 4 cm.
        let mut a = shape(rect([-0.3, -0.2], [0.1, 0.2]), -0.01, 0.01);
        let mut b = shape(rect([0.0, -0.2], [0.4, 0.2]), -0.01, 0.04);
        b.bevel_curve = BevelCurve::Smoothstep;
        let alone = |s: &DecalShape, x| top(&drawn(vec![s.clone()]), x, 0.03);
        let o = drawn(vec![a.clone(), b.clone()]);
        let mut last = top(&o, -0.35, 0.03).local;
        for i in 0..800 {
            let x = -0.35 + i as f32 * 0.001;
            let h = top(&o, x, 0.03);
            let (p, q) = (alone(&a, x), alone(&b, x));
            near(h.local, p.local.min(q.local));
            near(h.sunk, p.sunk.max(q.sunk));
            assert!(h.local >= -0.01 - 1e-7);
            // 1 mm along a 1 cm bevel: no step.
            assert!((h.local - last).abs() < 0.0011, "{x}: {last} {h:?}");
            last = h.local;
        }
        // Another clip shape is another relief, and so is another height.
        let clips = |s: &DecalShape, k| DecalShape {
            clip: k,
            ..s.clone()
        };
        let frame = shape(rect([-0.5, -0.5], [0.5, 0.5]), 0.0, 0.0);
        let both = |a, b| top(&drawn(vec![frame.clone(), a, b]), 0.05, 0.0).local;
        near(both(clips(&a, Some(0)), clips(&b, Some(0))), -0.01);
        near(both(clips(&a, Some(0)), b.clone()), -0.02);
        a.height = 0.004;
        near(both(a, b), -0.006);
    }

    #[test]
    fn a_bevel_left_at_zero_is_as_wide_as_the_height() {
        let square = |bevel| shape(rect([-0.2, -0.2], [0.2, 0.2]), -0.01, bevel);
        let o = drawn(vec![square(0.0), square(0.01)]);
        // The same width, so the same outline.
        near(top(&o, 0.0, 0.0).local, -0.01);
        near(top(&o, 0.195, 0.0).local, -0.005);
    }

    #[test]
    fn engraving_on_a_raised_plate_adds_up() {
        let plate = shape(rect([-0.4, -0.3], [0.4, 0.3]), 0.003, 0.003);
        let letter = shape(line([0.0, -0.1], [0.0, 0.1], 0.05), -0.001, 0.001);
        let o = drawn(vec![plate, letter]);
        near(top(&o, 0.0, 0.0).local, 0.002);
        assert_eq!(top(&o, 0.0, 0.0).sunk, 1.0);
        near(top(&o, 0.2, 0.0).local, 0.003);
        assert_eq!(top(&o, 0.2, 0.0).sunk, 0.0, "standing out is not a cavity");
    }

    #[test]
    fn thin_lines_become_grooves() {
        let o = drawn(vec![shape(
            line([-0.1, 0.0], [0.1, 0.0], 0.002),
            -0.002,
            0.002,
        )]);
        let axis = top(&o, 0.0, 0.0);
        near(axis.local, -0.001);
        assert!((axis.sunk - 0.5).abs() < 1e-3, "{}", axis.sunk);
        near(top(&o, 0.0, 0.0005).local, -0.0005);
    }

    #[test]
    fn a_huge_bevel_is_finite() {
        let mut s = shape(disc(0.1), 1.0, 100.0);
        s.bevel_curve = BevelCurve::Smoothstep;
        let h = top(&drawn(vec![s]), 0.0, 0.0).local;
        assert!(h.is_finite() && h > 0.0 && h < 0.001, "{h}");
    }

    #[test]
    fn a_clip_bevels_its_border_too() {
        let frame = shape(rect([-0.2, -0.2], [0.2, 0.2]), 0.0, 0.0);
        let mut band = shape(rect([-0.5, -0.1], [0.5, 0.1]), 0.01, 0.01);
        band.clip = Some(0);
        let o = drawn(vec![frame, band]);
        near(top(&o, 0.0, 0.0).local, 0.01);
        near(top(&o, 0.195, 0.0).local, 0.005);
        near(top(&o, 0.0, 0.095).local, 0.005);
        assert_eq!(top(&o, 0.25, 0.0).local, 0.0);
        assert_eq!(top(&o, 0.0, 0.15).local, 0.0, "the clip shape is flat");
    }

    #[test]
    fn a_copy_that_overlaps_the_drawing_adds_nothing() {
        // Both cross x = 0, where the bevel of one lies on the plateau of the other.
        let bar = |h| shape(rect([-0.005, -0.1], [0.3, 0.1]), h, 0.01);
        let o = mirrored(vec![bar(0.002)]);
        for x in [-0.2f32, -0.002, 0.0, 0.002, 0.2] {
            let want = (0.005 + x.abs()).min(0.01) * 0.2;
            near(top(&o, x, 0.0).local, want);
        }
        // Several outlines still add up, each with its own copy.
        let o = mirrored(vec![bar(0.002), bar(-0.001)]);
        near(top(&o, 0.2, 0.0).local, 0.001);
        near(top(&o, -0.2, 0.0).local, 0.001);
    }

    #[test]
    fn relief_goes_where_the_color_goes() {
        let mut mark = shape(rect([0.15, -0.3], [0.35, 0.3]), 0.01, 0.001);
        mark.fill = Some(DecalFill::Flat(Rgba([0, 0, 0, 255])));
        let flips = mirrored(vec![mark.clone()]);
        // Kept on its side of the clip shape in the copy.
        let frame = shape(rect([0.1, -0.4], [0.7, 0.4]), 0.0, 0.0);
        let mut kept = mark.clone();
        (kept.clip, kept.flip) = (Some(0), false);
        let kept = mirrored(vec![frame, kept]);
        // Tilted: the top is 45 degrees away from its direction, and part of it is too far.
        let mut tilted = drawn(vec![mark]);
        let d = &mut tilted.state.paint.decals[0];
        d.to_decal = Mat4::from_rotation_y(45f32.to_radians()) * d.to_decal;
        d.depth = 0.2;
        let mut turned_away = tilted.clone();
        turned_away.state.paint.decals[0].max_angle = 40.0;

        let marked = |o: &Object| {
            let decals = decal::Decals::new(o, o.node(o.root()).mesh.unwrap());
            let white = Rgba([255; 4]);
            let mut marked = Vec::new();
            for (x, y) in spread() {
                let p = Vec3::new(x, 1.0, -y);
                let c = decals.apply(white, face_near(o, Vec3::Y, Vec3::Y), p, Vec3::Y, 0.0);
                assert_eq!(top(o, x, y).local > 0.0, c != white, "{x} {y}");
                if c != white {
                    marked.push(x);
                }
            }
            marked
        };
        let sides = |o: &Object| {
            let (l, r): (Vec<f32>, Vec<f32>) = marked(o).into_iter().partition(|x| *x < 0.0);
            assert!(l.len() > 20 && r.len() > 20);
            l.into_iter().fold(0.0, f32::min)
        };
        assert!(sides(&flips) > -0.35);
        assert!(sides(&kept) < -0.6);
        let n = marked(&tilted).len();
        assert!((5..60).contains(&n), "{n}");
        assert!(marked(&turned_away).is_empty());
    }

    #[test]
    fn opacity_and_softness_leave_the_height() {
        let mut s = shape(rect([-0.2, -0.2], [0.2, 0.2]), -0.01, 0.01);
        (s.opacity, s.softness) = (0.1, 0.1);
        let o = drawn(vec![s]);
        near(top(&o, 0.0, 0.0).local, -0.01);
        near(top(&o, 0.195, 0.0).local, -0.005);
        assert_eq!(top(&o, 0.21, 0.0).local, 0.0);
    }

    #[test]
    fn an_image_without_pixels_draws_nothing() {
        let image = DecalGeom::Image {
            image: 1,
            size: Vec2::ONE,
            mode: Default::default(),
            invert: false,
            smooth: 0.0,
        };
        let o = drawn(vec![shape(image, 0.01, 0.0)]);
        assert_eq!(top(&o, 0.0, 0.0), Height::default());
    }

    #[test]
    fn heights_scale_with_the_node() {
        let relief = ReliefFinish {
            joint: 0.004,
            bevel: 0.01,
            grain: 0.001,
            ..Default::default()
        };
        let mut o = drawn(vec![shape(disc(0.3), 0.01, 0.01)]);
        o.state.paint.finish.relief = relief;
        o.state.paint.ops[0].kind = pattern(PatternKind::Bricks, 0.05, PaintSpace::Local);
        let before: Vec<Height> = spread().map(|(x, y)| top(&o, x, y)).collect();
        place(&mut o, Mat4::from_scale(Vec3::splat(2.0)));
        let after: Vec<Height> = spread().map(|(x, y)| top(&o, x, y)).collect();
        assert_eq!(before, after);
        assert!(before.iter().any(|h| h.local > 0.009) && before.iter().any(|h| h.sunk == 1.0));
        // One local meter is now two in the world.
        let up = o.world_matrix(o.root());
        near(0.01 / normal_stretch(up, Vec3::Y), 0.02);
    }

    #[test]
    fn world_relief_keeps_its_size_in_the_world() {
        let relief = ReliefFinish {
            joint: 0.004,
            ..Default::default()
        };
        let mut o = painted(pattern(PatternKind::Bricks, 0.1, PaintSpace::World), relief);
        // Turned too: only the scale across the face counts, here 5 on the top.
        place(
            &mut o,
            Mat4::from_rotation_x(0.4) * Mat4::from_scale(Vec3::new(2.0, 5.0, 0.5)),
        );
        let deepest = spread().map(|(x, y)| top(&o, x, y).local);
        near(deepest.fold(0.0, f32::min), -0.004 / 5.0);
        // The same drawing on a scaled node: its meters are those of the drawing.
        let mut o = drawn(vec![shape(disc(0.3), 0.01, 0.01)]);
        o.state.paint.decals[0].to_decal *= Mat4::from_scale(Vec3::new(1.0, 5.0, 1.0));
        o.state.paint.decals[0].depth = 9.0;
        near(top(&o, 0.0, 0.0).local, 0.002);
    }

    #[test]
    fn heights_follow_a_scale_oblique_to_the_face() {
        // A box turned by 45 degrees, stretched twice along x: a face of normal (1, 1, 0).
        let mut o = object_from(|m| {
            let turn = Mat4::from_rotation_z(45f32.to_radians());
            fm_core::primitives::create_box(m, turn, [2.0, 2.0, 2.0], [1, 1, 1]).unwrap();
        });
        fill_all(&mut o, GREY);
        let stretched = Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0));
        place(&mut o, stretched);
        o.state.paint.ops[0].kind = pattern(PatternKind::Bricks, 0.1, PaintSpace::World);
        o.state.paint.finish.relief.joint = 0.004;
        // Two directions of the face, stretched, give its normal in the world. A step out
        // of the face along the local normal gets this much away from it there.
        let n = Vec3::new(1.0, 1.0, 0.0).normalize();
        let along = Vec3::new(1.0, -1.0, 0.0);
        let world = |v: Vec3| Vec3::new(2.0 * v.x, v.y, v.z);
        let world_n = world(along).cross(world(Vec3::Z)).normalize();
        let away = world(n).dot(world_n).abs();
        near(away, 4.0 / 10f32.sqrt());

        let f = face_near(&o, n, n);
        let lowest = |o: &Object| {
            let field = field(o);
            let points = spread().map(|(x, y)| n + along * x * 0.7 + Vec3::Z * y);
            let heights = points.map(|p| field.at(f, p).local);
            heights.fold(0.0, f32::min)
        };
        near(lowest(&o), -0.004 / away);
        // The same for a drawing whose space is the stretched one.
        o.state.paint.finish.relief.joint = 0.0;
        let mut drawing = drawn(vec![shape(disc(0.3), -0.01, 0.01)]);
        let mut d = drawing.state.paint.decals.remove(0);
        d.mesh = o.node(o.root()).mesh.unwrap();
        // Its z axis is the normal in the world, its origin the middle of the face.
        let facing = glam::Quat::from_rotation_arc(world_n * world_n.x.signum(), Vec3::Z);
        d.to_decal = Mat4::from_quat(facing) * Mat4::from_translation(-world(n)) * stretched;
        o.state.paint.decals = vec![d];
        near(lowest(&o), -0.01 / away);
    }

    #[test]
    fn relief_and_color_share_joints() {
        let relief = ReliefFinish {
            joint: 0.003,
            bevel: 0.02,
            ..Default::default()
        };
        for kind in [
            PatternKind::Bricks,
            PatternKind::Tiles,
            PatternKind::Planks,
            PatternKind::Cells,
        ] {
            let paint = pattern(kind, 0.05, PaintSpace::Local);
            let mut o = painted(paint.clone(), relief);
            let (mut joints, mut slopes, mut tops) = (0, 0, 0);
            for bevel in [0.02, 0.0] {
                o.state.paint.finish.relief.bevel = bevel;
                for (x, y) in spread() {
                    let h = top(&o, x, y);
                    let q = Vec3::new(x, 1.0, -y);
                    if pattern_color(&paint, q, Vec3::Y).1 {
                        assert_eq!((h.local, h.sunk), (-0.003, 1.0), "{kind:?} {x} {y}");
                        joints += 1;
                    } else if h.local == 0.0 {
                        assert_eq!(h.sunk, 0.0);
                        tops += 1;
                    } else {
                        assert!(h.local > -0.003 && h.local < 0.0, "{h:?}");
                        near(h.sunk, -h.local / 0.003);
                        slopes += 1;
                    }
                }
            }
            assert!(joints > 50 && slopes > 50 && tops > 50, "{kind:?}");
        }
    }

    #[test]
    fn a_joint_alone_slopes_as_wide_as_it_is_deep() {
        let joint = |bevel| ReliefFinish {
            joint: 0.02,
            bevel,
            bevel_curve: BevelCurve::Linear,
            ..Default::default()
        };
        // A joint runs along y = 0, from -0.025 to 0.025; the cells are 0.25 high.
        let tiles = pattern(PatternKind::Tiles, 0.05, PaintSpace::Local);
        let at = |bevel, y| top(&painted(tiles.clone(), joint(bevel)), 0.2, y);
        for (y, h) in [(0.0, -0.02), (0.024, -0.02), (0.035, -0.01), (0.046, 0.0)] {
            near(at(0.0, y).local, h);
            assert_eq!(at(0.0, y), at(0.02, y));
        }
        // Far wider than the cell: the top is never reached.
        let h = at(100.0, 0.125);
        assert!(h.local > -0.02 && h.local < -0.0199, "{h:?}");
        // Without a joint, the gap is flat and the grain starts past it.
        let mut o = painted(tiles, joint(0.0));
        let r = &mut o.state.paint.finish.relief;
        (r.joint, r.grain) = (0.0, 0.01);
        assert_eq!(top(&o, 0.2, 0.024), Height::default());
        let h = top(&o, 0.2, 0.026);
        assert!(h.local.is_finite() && h.local != 0.0, "{h:?}");
    }

    #[test]
    fn grain_alone_does_not_jump_between_cells() {
        let relief = ReliefFinish {
            grain: 0.01,
            ..Default::default()
        };
        for gap in [0.0, 0.05] {
            let kind = pattern(PatternKind::Bricks, gap, PaintSpace::Local);
            let o = painted(kind, relief);
            // Drawing coordinates turn over the pattern's second axis, z.
            let at = |u: f32, v: f32| top(&o, u, -v).local;
            let mut highest = 0.0f32;
            for k in 0..20 {
                let along = 0.03 + k as f32 * 0.017;
                for side in [-1.0, 1.0] {
                    for d in [-1e-5, 1e-5] {
                        let d = side * gap * 0.5 + d;
                        // Between two rows, then between two bricks of a row.
                        near(at(along, 0.25 + d), 0.0);
                        near(at(0.4, 0.05 + along * 0.4), 0.0);
                        near(at(0.4 + d, 0.05 + along * 0.4), 0.0);
                    }
                }
                highest = highest.max(at(along, 0.125).abs());
            }
            assert!(highest > 0.002, "{highest}");
            // The slope is as wide as the grain is high.
            let mut wide = painted(pattern(PatternKind::Bricks, gap, PaintSpace::Local), relief);
            wide.state.paint.finish.relief.bevel = 0.01;
            for (x, y) in spread() {
                assert_eq!(top(&o, x, y), top(&wide, x, y));
            }
        }
    }

    #[test]
    fn grain_follows_the_noise_of_the_color() {
        let grain = ReliefFinish {
            grain: 0.002,
            grain_scale: 0.1,
            // Practically a step: next to the joints too, the noise alone gives the height.
            bevel: 1e-9,
            ..Default::default()
        };
        let black_to_white = vec![Rgba([0, 0, 0, 255]), Rgba([255; 4])];
        let noise = PaintKind::Noise {
            base: Rgba(GREY),
            variation: 0.9,
            scale: 0.2,
            seed: 5,
        };
        let ramp = PaintKind::Ramp {
            colors: black_to_white,
            scale: 0.2,
            stretch: Vec3::new(1.0, 1.0, 3.0),
            warp: 0.5,
            seed: 5,
            space: PaintSpace::World,
        };
        let mut boards = pattern(PatternKind::Planks, 0.02, PaintSpace::World);
        if let PaintKind::Pattern { grain, .. } = &mut boards {
            *grain = 0.9;
        }
        for kind in [noise, ramp, boards] {
            let mut o = painted(kind, grain);
            place(&mut o, Mat4::from_rotation_y(0.3));
            let f = face_near(&o, Vec3::Y, Vec3::Y);
            let (field, ev) = (field(&o), Evaluator::new(&o, 0));
            assert_eq!(ev.ops.len(), 1);
            let mut points: Vec<(f32, u8)> = Vec::new();
            for (x, y) in spread() {
                let p = Vec3::new(x, 1.0, -y);
                let (c, joint) = ev.color_and_joint(Some(0), p, Vec3::Y);
                let h = field.at(f, p);
                assert!(h.local.abs() <= 0.002 && h.sunk == 0.0);
                if joint {
                    assert_eq!(h.local, 0.0, "no grain in the joints");
                } else {
                    points.push((h.local, c.0[0]));
                }
            }
            // The higher, the lighter.
            points.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(points.windows(2).all(|w| w[0].1 <= w[1].1));
            assert!(points[0].0 < -0.0005 && points[points.len() - 1].0 > 0.0005);
        }
        // A plain color takes a noise of size `grain_scale`.
        let o = painted(PaintKind::Fill { color: Rgba(GREY) }, grain);
        let heights: Vec<f32> = spread().map(|(x, y)| top(&o, x, y).local).collect();
        assert!(heights.iter().any(|h| *h > 0.0005) && heights.iter().any(|h| *h < -0.0005));
        let (a, b) = (top(&o, 0.0, 0.0).local, top(&o, 0.0001, 0.0).local);
        assert!(a != b && (a - b).abs() < 0.0001, "{a} {b}");
    }

    #[test]
    fn unpainted_faces_only_have_decals() {
        let mut o = drawn(vec![shape(disc(0.3), 0.01, 0.01)]);
        o.state.paint.finish.relief.grain = 0.01;
        let mesh = o.node(o.root()).mesh.unwrap();
        let m = Arc::make_mut(o.state.meshes.get_mut(&mesh).unwrap());
        for f in m.face_ids() {
            m.face_mut(f).unwrap().paint = None;
        }
        near(top(&o, 0.0, 0.0).local, 0.01);
        assert_eq!(top(&o, 0.8, 0.0), Height::default());
        assert!(!field(&o).is_flat());
        o.state.paint.decals.clear();
        assert!(field(&o).is_flat());
        // Nor does the relief of a joint show on a plain color.
        let mut o = cube();
        o.state.paint.finish.relief.joint = 0.01;
        assert!(field(&o).is_flat());
    }

    #[test]
    fn a_sum_that_is_not_finite_is_left_out() {
        let mut h = Height::default();
        h.add(f32::MAX, 0.0);
        for bad in [f32::MAX, f32::INFINITY, f32::NAN] {
            h.add(bad, 1.0);
            assert_eq!((h.local, h.sunk), (f32::MAX, 0.0));
        }
        h.add(-f32::MAX, 0.5);
        assert_eq!((h.local, h.sunk), (0.0, 0.5));
    }

    #[test]
    fn heights_are_always_finite() {
        let geoms = [
            disc(0.3),
            disc(0.0),
            line([0.0, 0.0], [0.0, 0.0], 0.1),
            rect([0.0, 0.0], [0.0, 0.0]),
            DecalGeom::Ellipse {
                center: Vec2::ZERO,
                radii: Vec2::new(0.5, 1e-40),
                rotation: 1.0,
            },
        ];
        let sizes = [0.0, 1e-45, 1e-30, 1e-3, 1.0, 1e30, f32::MAX];
        let mut shapes = Vec::new();
        for g in &geoms {
            for height in [-1.0, 1e-45, 1.0] {
                shapes.extend(sizes.map(|bevel| shape(g.clone(), height, bevel)));
            }
        }
        let mut o = drawn(shapes);
        let kinds = [
            PaintKind::Fill { color: Rgba(GREY) },
            pattern(PatternKind::Bricks, 0.0, PaintSpace::World),
            pattern(PatternKind::Cells, 0.05, PaintSpace::World),
        ];
        let world = [
            Mat4::IDENTITY,
            // Flattened: no normal matrix.
            Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0)),
        ];
        for kind in kinds {
            o.state.paint.ops[0].kind = kind;
            for (size, joint) in sizes
                .iter()
                .flat_map(|s| [(*s, 1.0), (*s, 0.0), (*s, 1e-45)])
            {
                o.state.paint.finish.relief = ReliefFinish {
                    joint,
                    bevel: size,
                    grain: 1.0,
                    grain_scale: size,
                    ..Default::default()
                };
                for m in world {
                    place(&mut o, m);
                    let field = field(&o);
                    let f = face_near(&o, Vec3::Y, Vec3::Y);
                    for (x, y) in spread().step_by(7).chain([(0.0, 0.0)]) {
                        let h = field.at(f, Vec3::new(x, 1.0, -y));
                        assert!(h.local.is_finite(), "{h:?} at {x} {y}, {size}");
                        assert!((0.0..=1.0).contains(&h.sunk), "{h:?}");
                    }
                }
            }
        }
    }
}
