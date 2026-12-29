//! Shapes of one drawing whose heights add up by accident: they overlap only in part, like two
//! strokes that cross. A logo inside a plate adds up on purpose.

use crate::decal::{self, Placed};
use crate::relief;
use fm_scene::Object;
use fm_scene::decal::{Decal, DecalGeom, ImageMode};
use glam::Vec2;

/// Overlaps, or parts that stick out, thinner than this share of the smaller shape do not
/// count: shapes drawn side by side touch, and a shape may end on the outline of another.
const HAIR: f32 = 0.02;
/// Outline segments measured for one pair of shapes, then for a whole drawing.
const PAIR_BUDGET: usize = 200_000;
const BUDGET: usize = 4_000_000;

/// The first two shapes of the drawing `d` of `o` with heights that are different but both up
/// or both down, and that overlap without one being inside the other. The search is bounded:
/// a drawing of many long outlines may hide such a pair.
pub fn accidental_sum(o: &Object, d: &Decal) -> Option<(usize, usize)> {
    let placed = decal::placements(o, d).next()?;
    let shapes: Vec<Shape> = (0..d.shapes.len())
        .map(|i| Shape::new(&placed, i))
        .collect();
    let mut budget = BUDGET;
    for (j, b) in shapes.iter().enumerate() {
        for a in &shapes[..j] {
            if a.adds_up_with(b) && budget > 0 {
                let mut left = PAIR_BUDGET.min(budget);
                let before = left;
                let partly = a.partly_over(b, &mut left);
                budget -= before - left;
                if partly {
                    return Some((a.index, j));
                }
            }
        }
    }
    None
}

/// A shape inside its clip shapes, in the plane of the drawing.
struct Shape<'a> {
    placed: &'a Placed<'a>,
    index: usize,
    /// It and the shapes that clip it.
    chain: Vec<usize>,
    lo: Vec2,
    hi: Vec2,
    /// What to neglect.
    hair: f32,
    /// What one distance costs, in outline segments.
    cost: usize,
}

impl<'a> Shape<'a> {
    fn new(placed: &'a Placed<'a>, index: usize) -> Shape<'a> {
        let shapes = &placed.decal.shapes;
        let mut chain = vec![index];
        // Clip shapes come first, so this ends.
        while let Some(k) = shapes[chain[chain.len() - 1]].clip.map(usize::from)
            && k < chain[chain.len() - 1]
        {
            chain.push(k);
        }
        let (lo, hi) = placed.shape_bounds(index);
        let width = match &shapes[index].geom {
            DecalGeom::Stroke { points } => points.iter().map(|p| p.z).fold(0.0, f32::max) * 2.0,
            _ => (hi - lo).min_element(),
        };
        let cost = chain.iter().map(|k| match &shapes[*k].geom {
            DecalGeom::Polygon { points } => points.len(),
            DecalGeom::Stroke { points } => points.len(),
            DecalGeom::Ellipse { .. } | DecalGeom::Image { .. } => 8,
        });
        Shape {
            placed,
            index,
            cost: cost.sum(),
            chain,
            lo,
            hi,
            hair: width * HAIR,
        }
    }

    fn adds_up_with(&self, other: &Shape) -> bool {
        let shape = |s: &Shape| &self.placed.decal.shapes[s.index];
        let (a, b) = (shape(self), shape(other));
        let map = |g: &DecalGeom| matches!(g, DecalGeom::Image { mode, .. } if *mode == ImageMode::Height);
        a.height != b.height
            && a.height * b.height > 0.0
            && !map(&a.geom)
            && !map(&b.geom)
            && !self.chain.contains(&other.index)
            && !other.chain.contains(&self.index)
    }

    /// Signed distance to the outline, negative inside.
    fn distance(&self, p: Vec2) -> f32 {
        let d = self.chain.iter().map(|&k| match self.placed.image(k) {
            Some(image) => image.distance(p),
            None => relief::distance(&self.placed.decal.shapes[k].geom, p),
        });
        d.fold(f32::NEG_INFINITY, f32::max)
    }

    /// Whether the two overlap, and each has a part out of the other.
    fn partly_over(&self, other: &Shape, budget: &mut usize) -> bool {
        let hair = self.hair.min(other.hair);
        let cost = self.cost + other.cost;
        let (lo, hi) = (self.lo.max(other.lo), self.hi.min(other.hi));
        let mut find = |lo, hi, f: &dyn Fn(Vec2) -> f32| below(lo, hi, -hair, cost, budget, f);
        find(lo, hi, &|p| self.distance(p).max(other.distance(p)))
            && find(self.lo, self.hi, &|p| {
                self.distance(p).max(-other.distance(p))
            })
            && find(other.lo, other.hi, &|p| {
                other.distance(p).max(-self.distance(p))
            })
    }
}

/// Whether `f` goes under `limit` in the box from `lo` to `hi`. It is a distance, so it cannot
/// change by more than one moves: a cell whose center is too far above holds no such point, and
/// the others are cut in four. Each call takes `cost` from `budget`, and none left is a no.
fn below(
    lo: Vec2,
    hi: Vec2,
    limit: f32,
    cost: usize,
    budget: &mut usize,
    f: &dyn Fn(Vec2) -> f32,
) -> bool {
    if !lo.cmplt(hi).all() || !(hi - lo).is_finite() {
        return false;
    }
    let mut cells = std::collections::VecDeque::from([((lo + hi) * 0.5, (hi - lo) * 0.5)]);
    while let Some((center, half)) = cells.pop_front() {
        let Some(left) = budget.checked_sub(cost) else {
            return false;
        };
        *budget = left;
        let v = f(center);
        if v < limit {
            return true;
        }
        // Cells far smaller than the limit would only follow an outline without end.
        if v - half.length() < limit && half.length() > limit.abs() * 0.25 {
            let half = half * 0.5;
            for at in [
                half,
                -half,
                Vec2::new(half.x, -half.y),
                Vec2::new(-half.x, half.y),
            ] {
                cells.push_back((center + at, half));
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::cube;
    use fm_scene::decal::DecalShape;
    use glam::{Mat4, Vec3};

    fn shape(geom: DecalGeom, height: f32) -> DecalShape {
        DecalShape {
            id: None,
            geom,
            fill: None,
            opacity: 1.0,
            softness: 0.0,
            clip: None,
            flip: true,
            height,
            bevel: 0.001,
            bevel_curve: Default::default(),
            surface: Default::default(),
        }
    }

    fn line(a: [f32; 2], b: [f32; 2], width: f32, height: f32) -> DecalShape {
        let point = |p: [f32; 2]| Vec2::from(p).extend(width * 0.5);
        let points = vec![point(a), point(b)];
        shape(DecalGeom::Stroke { points }, height)
    }

    fn disc(x: f32, r: f32, height: f32) -> DecalShape {
        let geom = DecalGeom::Ellipse {
            center: Vec2::new(x, 0.0),
            radii: Vec2::splat(r),
            rotation: 0.0,
        };
        shape(geom, height)
    }

    fn found(shapes: Vec<DecalShape>) -> Option<(usize, usize)> {
        let o = cube();
        let d = Decal {
            name: "d".into(),
            mesh: 0,
            to_decal: Mat4::from_translation(-Vec3::Z),
            mirrored: None,
            depth: 0.1,
            max_angle: 80.0,
            shapes,
        };
        accidental_sum(&o, &d)
    }

    #[test]
    fn crossing_shapes_are_found() {
        // Thin and oblique: the crossing is 1/40000 of their bounds.
        let thin = [
            line([-0.1, -0.1], [0.1, 0.1], 0.001, 0.002),
            line([-0.1, 0.09], [0.1, -0.1], 0.001, 0.003),
        ];
        assert_eq!(found(thin.to_vec()), Some((0, 1)));
        let discs = |h| {
            vec![
                disc(5.0, 0.1, 0.002),
                disc(0.0, 0.1, 0.002),
                disc(0.1, 0.1, h),
            ]
        };
        assert_eq!(found(discs(0.001)), Some((1, 2)));
        // One relief, a raised and an engraved one, and a flat one.
        for h in [0.002, -0.001, 0.0] {
            assert_eq!(found(discs(h)), None);
        }
    }

    #[test]
    fn shapes_inside_or_beside_others_are_fine() {
        let plate = |points: &[[f32; 2]], h| {
            let points = points.iter().map(|p| Vec2::from(*p)).collect();
            shape(DecalGeom::Polygon { points }, h)
        };
        let square = [[-0.1, -0.1], [0.1, -0.1], [0.1, 0.1], [-0.1, 0.1]];
        // On it, as large as it, half as large and on its border, and beside it.
        let half = [[0.0, -0.1], [0.1, -0.1], [0.1, 0.1], [0.0, 0.1]];
        let beside = [[0.1, -0.1], [0.3, -0.1], [0.3, 0.1], [0.1, 0.1]];
        for other in [
            disc(0.0, 0.05, 0.001),
            plate(&square, 0.001),
            plate(&half, 0.001),
            plate(&beside, 0.001),
        ] {
            let shapes = vec![plate(&square, 0.002), other];
            assert_eq!(found(shapes.clone()), None);
            assert_eq!(found(shapes.into_iter().rev().collect()), None);
        }
        // Cut to the plate, or by a third shape to what is in it.
        let mut wide = line([-0.3, 0.0], [0.3, 0.0], 0.02, 0.001);
        assert_eq!(
            found(vec![plate(&square, 0.002), wide.clone()]),
            Some((0, 1))
        );
        wide.clip = Some(0);
        assert_eq!(found(vec![plate(&square, 0.002), wide.clone()]), None);
        assert_eq!(
            found(vec![disc(0.0, 0.05, 0.0), wide, plate(&square, 0.002)]),
            None
        );
    }

    #[test]
    fn the_search_is_bounded() {
        // The most a drawing holds, each shape within a hair of the others.
        let ring = |k: usize| {
            let r = 0.1 + k as f32 * 1e-6;
            let turn = |i: usize| Vec2::from_angle(i as f32 / 1024.0 * std::f32::consts::TAU) * r;
            let points = (0..1024).map(turn).collect();
            shape(DecalGeom::Polygon { points }, 0.001 + k as f32 * 1e-5)
        };
        let shapes: Vec<_> = (0..64).map(ring).collect();
        let start = std::time::Instant::now();
        assert_eq!(found(shapes), None);
        assert!(start.elapsed().as_secs_f32() < 3.0, "{:?}", start.elapsed());
    }
}
