//! Shapes of one drawing whose heights add up by accident: they overlap only in part, like two
//! strokes that cross. A logo inside a plate adds up on purpose. And shapes whose heights do not
//! add up, since they are the same, and that are lost in one another.

use crate::decal::{self, Placed};
use crate::relief;
use fm_scene::Object;
use fm_scene::decal::{Decal, DecalGeom, DecalShape, ImageMode};
use glam::Vec2;

/// Overlaps, or parts that stick out, thinner than this share of the smaller shape do not
/// count: shapes drawn side by side touch, and a shape may end on the outline of another.
const HAIR: f32 = 0.02;
/// Outline segments measured for one pair of shapes, then for a whole drawing.
const PAIR_BUDGET: usize = 200_000;
const BUDGET: usize = 4_000_000;
/// Reliefs that differ by less than this share of their height are the same to the eye.
const SAME: f32 = 0.02;

/// The first two shapes of the drawing `d` of `o` with heights that are different but both up
/// or both down, and that overlap without one being inside the other, or inside the relief that
/// the other makes with those of its height: a shape over the joint of two tiles stands on both.
/// The search is bounded: a drawing of many long outlines may hide such a pair.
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
                if partly
                    && !a.stands_on(b, &shapes, &mut budget)
                    && !b.stands_on(a, &shapes, &mut budget)
                {
                    return Some((a.index, j));
                }
            }
        }
    }
    None
}

/// The shapes of the drawing `d` of `o` that add nothing to its relief, each with one that
/// covers it: others of the same height and clip shape rise as high wherever it does. Of equal
/// shapes, the first one counts. The search is bounded, and what it cannot tell is left out.
pub fn swallowed(o: &Object, d: &Decal) -> Vec<(usize, usize)> {
    let alike = |a: usize, b: usize| {
        let (a, b) = (&d.shapes[a], &d.shapes[b]);
        (a.height, a.clip) == (b.height, b.clip)
    };
    let raised = |i: &usize| d.shapes[*i].height != 0.0 && !is_map(&d.shapes[*i].geom);
    let raised: Vec<usize> = (0..d.shapes.len()).filter(raised).collect();
    if !raised
        .iter()
        .any(|a| raised.iter().any(|b| a < b && alike(*a, *b)))
    {
        return Vec::new();
    }
    let placed: Vec<Placed> = decal::placements(o, d).collect();
    let places: Vec<Vec<Shape>> = placed
        .iter()
        .map(|p| (0..d.shapes.len()).map(|i| Shape::new(p, i)).collect())
        .collect();
    let mut left = raised.clone();
    let mut out = Vec::new();
    let mut budget = BUDGET;
    for &i in raised.iter().rev() {
        let others: Vec<usize> = left
            .iter()
            .copied()
            .filter(|k| *k != i && alike(i, *k))
            .collect();
        // The mirrored copy is the same drawing, unless some shapes keep their side.
        let same = others.iter().chain([&i]).all(|k| places[0][*k].flips());
        let places = &places[..if same { 1 } else { places.len() }];
        let mut over = None;
        let lost = places.iter().all(|shapes| {
            let others = others.iter().map(|k| &shapes[*k]).collect();
            let found = shapes[i].lost_in(others, &mut budget);
            over = over.or(found);
            found.is_some()
        });
        if let Some(over) = over.filter(|_| lost) {
            left.retain(|k| *k != i);
            out.push((i, over));
        }
    }
    out.reverse();
    out
}

/// Whether it is a height map, whose relief is its own.
fn is_map(g: &DecalGeom) -> bool {
    matches!(g, DecalGeom::Image { mode, .. } if *mode == ImageMode::Height)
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
        a.height != b.height
            && a.height * b.height > 0.0
            && !is_map(&a.geom)
            && !is_map(&b.geom)
            && !self.chain.contains(&other.index)
            && !other.chain.contains(&self.index)
    }

    /// Signed distance to the outline, negative inside.
    fn distance(&self, p: Vec2) -> f32 {
        let d = self.chain.iter().map(|&k| {
            // In the mirrored copy, some shapes keep their side.
            let p = self.placed.at(k, p);
            match self.placed.image(k) {
                Some(image) => image.distance(p),
                None => relief::distance(&self.placed.decal.shapes[k].geom, p),
            }
        });
        d.fold(f32::NEG_INFINITY, f32::max)
    }

    fn shape(&self) -> &DecalShape {
        &self.placed.decal.shapes[self.index]
    }

    /// Whether it is flipped in the mirrored copy of the drawing, with its clip shapes.
    fn flips(&self) -> bool {
        let shapes = &self.placed.decal.shapes;
        self.chain.iter().all(|k| shapes[*k].flip)
    }

    /// The part (0-1) of its height that it reaches this far inside its outline.
    fn rise(&self, inside: f32) -> f32 {
        let s = self.shape();
        relief::rise(
            inside,
            relief::bevel_width(s.bevel, s.height),
            s.bevel_curve,
        )
    }

    /// Whether it rises as fast as `other`, from the outline inward.
    fn is_as_steep_as(&self, other: &Shape) -> bool {
        let (a, b) = (self.shape(), other.shape());
        let end = relief::bevel_width(b.bevel, b.height);
        // Close to one another near the outline, where some curves are vertical.
        let steps = (0..=64).map(|k| (k as f32 / 64.0).powi(2) * end);
        (a.bevel, a.bevel_curve) == (b.bevel, b.bevel_curve)
            || steps
                .into_iter()
                .all(|x| other.rise(x) <= self.rise(x) + SAME)
    }

    /// The one of `others`, of the same height and clip shapes, that covers the most of this
    /// shape, if together they rise as high as it does everywhere. `None` when they do not, or
    /// when the search ends before that is known.
    fn lost_in(&self, mut others: Vec<&Shape>, budget: &mut usize) -> Option<usize> {
        let (lo, hi) = (self.lo, self.hi);
        if !lo.cmplt(hi).all() || !(hi - lo).is_finite() {
            return None;
        }
        others.retain(|s| s.lo.cmplt(hi).all() && s.hi.cmpgt(lo).all());
        // The largest are the most likely to cover it at once.
        others.sort_by(|a, b| {
            (b.hi - b.lo)
                .element_product()
                .total_cmp(&(a.hi - a.lo).element_product())
        });
        let mut others: Vec<(&Shape, bool, f32)> = others
            .into_iter()
            .map(|s| (s, s.is_as_steep_as(self), 0.0))
            .collect();
        let same = |s: &Shape| {
            (&s.shape().geom, s.shape().flip) == (&self.shape().geom, self.shape().flip)
        };
        if let Some((s, ..)) = others.iter().find(|(s, steep, _)| *steep && same(s)) {
            return Some(s.index);
        }
        let mut left = PAIR_BUDGET.min(*budget);
        let mut spend = |cost: usize| {
            left = left.checked_sub(cost)?;
            *budget -= cost;
            Some(())
        };
        let mut cells = std::collections::VecDeque::from([((lo + hi) * 0.5, (hi - lo) * 0.5)]);
        while let Some((center, half)) = cells.pop_front() {
            spend(self.cost)?;
            // Distances: none changes by more than `far` in the cell.
            let (inside, far) = (-self.distance(center), half.length());
            let most = self.rise(inside + far);
            if most <= SAME {
                continue;
            }
            let (mut high, mut within, mut covered) = (0.0f32, false, false);
            for (s, steep, area) in &mut others {
                spend(s.cost)?;
                let other = -s.distance(center);
                if s.rise(other - far) >= most - SAME {
                    *area += half.element_product();
                    covered = true;
                    break;
                }
                high = high.max(s.rise(other));
                within |= *steep && other >= inside - self.hair * 0.01;
            }
            if covered {
                continue;
            }
            if self.rise(inside) > high + SAME {
                return None;
            }
            if far > self.hair * 0.5 {
                cells.extend(quarters(center, half));
            } else if !within {
                // Next to an outline that both share, a cell never tells. There the distances
                // do: what is inside another shape is nowhere farther from its outline.
                return None;
            }
        }
        let most = others.iter().max_by(|a, b| a.2.total_cmp(&b.2));
        most.filter(|(.., area)| *area > 0.0).map(|(s, ..)| s.index)
    }

    /// Whether it is inside the union of `other` and the shapes that merge with it, when there
    /// are any. When the search ends before that is known, it says so.
    fn stands_on(&self, other: &Shape, all: &[Shape], budget: &mut usize) -> bool {
        let of = |s: &Shape| (s.shape().height, s.shape().clip);
        let (lo, hi) = (self.lo, self.hi);
        let near = |s: &&Shape| {
            of(s) == of(other)
                && !is_map(&s.shape().geom)
                && s.lo.cmplt(hi).all()
                && s.hi.cmpgt(lo).all()
        };
        let plate: Vec<&Shape> = all.iter().filter(near).collect();
        if plate.len() < 2 {
            return false;
        }
        let hair = self.hair.min(other.hair);
        let cost = self.cost + plate.iter().map(|s| s.cost).sum::<usize>();
        let out = |p| {
            let plate = plate.iter().map(|s| s.distance(p));
            self.distance(p).max(-plate.fold(f32::INFINITY, f32::min))
        };
        let mut left = PAIR_BUDGET.min(*budget);
        let before = left;
        let comes_out = below(lo, hi, -hair, cost, &mut left, &out);
        *budget -= before - left;
        !comes_out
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
            cells.extend(quarters(center, half));
        }
    }
    false
}

/// A cell, given by its center and half its size, cut in four.
fn quarters(center: Vec2, half: Vec2) -> [(Vec2, Vec2); 4] {
    let half = half * 0.5;
    let turned = Vec2::new(half.x, -half.y);
    [half, -half, turned, -turned].map(|at| (center + at, half))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::cube;
    use fm_scene::paint::BevelCurve;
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
        accidental_sum(&cube(), &drawing(shapes))
    }

    fn lost(shapes: Vec<DecalShape>) -> Vec<(usize, usize)> {
        swallowed(&cube(), &drawing(shapes))
    }

    fn square(x: f32, y: f32, side: f32, height: f32) -> DecalShape {
        let points = [[x, y], [x + side, y], [x + side, y + side], [x, y + side]];
        let points = points.map(Vec2::from).to_vec();
        shape(DecalGeom::Polygon { points }, height)
    }

    fn drawing(shapes: Vec<DecalShape>) -> Decal {
        Decal {
            name: "d".into(),
            mesh: 0,
            to_decal: Mat4::from_translation(-Vec3::Z),
            mirrored: None,
            depth: 0.1,
            max_angle: 80.0,
            shapes,
        }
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
    fn a_shape_without_effect_is_found() {
        let plate = || square(0.0, 0.0, 0.2, 0.002);
        let inside = || square(0.05, 0.05, 0.1, 0.002);
        assert_eq!(lost(vec![plate(), inside()]), [(1, 0)]);
        assert_eq!(lost(vec![inside(), plate()]), [(0, 1)]);
        // Of equal shapes, one counts.
        assert_eq!(lost(vec![plate(), plate(), plate()]), [(1, 0), (2, 0)]);
        // On the border of the plate, and in two blocks that meet.
        assert_eq!(lost(vec![plate(), square(0.0, 0.05, 0.1, 0.002)]), [(1, 0)]);
        let blocks = vec![
            plate(),
            square(0.18, 0.0, 0.2, 0.002),
            square(0.1, 0.05, 0.1, 0.002),
        ];
        assert_eq!(lost(blocks).iter().map(|l| l.0).collect::<Vec<_>>(), [2]);
        // The same outline with nearly the same bevel, and with another one.
        let with = |bevel: f32, bevel_curve| DecalShape {
            bevel,
            bevel_curve,
            ..plate()
        };
        assert_eq!(
            lost(vec![plate(), with(0.00101, BevelCurve::Smoothstep)]),
            [(1, 0)]
        );
        assert_eq!(
            lost(vec![plate(), with(0.005, BevelCurve::Smoothstep)]),
            [(1, 0)]
        );
        assert_eq!(
            lost(vec![with(0.005, BevelCurve::Smoothstep), plate()]),
            [(0, 1)]
        );
        assert_eq!(lost(vec![plate(), with(0.003, BevelCurve::CircOut)]), []);
    }

    #[test]
    fn a_shape_that_comes_out_is_not_lost() {
        let plate = || square(0.0, 0.0, 0.2, 0.002);
        // Another height, down, flat, or beside it.
        for h in [0.0021, -0.002, 0.0] {
            assert_eq!(lost(vec![plate(), square(0.05, 0.05, 0.1, h)]), []);
        }
        assert_eq!(lost(vec![plate(), square(0.2, 0.0, 0.2, 0.002)]), []);
        // By a little, by a thin line, and by a thin part of a large polygon.
        assert_eq!(lost(vec![plate(), square(0.105, 0.05, 0.1, 0.002)]), []);
        let hair = line([0.1, 0.1], [0.23, 0.1], 0.001, 0.002);
        assert_eq!(lost(vec![plate(), hair]), []);
        let points = [
            [0.05, 0.05],
            [0.15, 0.05],
            [0.15, 0.099],
            [0.3, 0.1],
            [0.15, 0.101],
            [0.15, 0.15],
        ];
        let points = points.map(Vec2::from).to_vec();
        assert_eq!(
            lost(vec![plate(), shape(DecalGeom::Polygon { points }, 0.002)]),
            []
        );
        // Where the plate still rises, it is higher.
        let mut slow = plate();
        slow.bevel = 0.1;
        assert_eq!(lost(vec![slow, square(0.05, 0.05, 0.1, 0.002)]), []);
        // Cut by another shape, and cut to nothing.
        let mut cut = square(0.05, 0.05, 0.1, 0.002);
        cut.clip = Some(0);
        assert_eq!(lost(vec![disc(0.1, 0.05, 0.0), plate(), cut.clone()]), []);
        assert_eq!(lost(vec![disc(5.0, 0.05, 0.0), plate(), cut]), []);
    }

    /// The drawing half a meter to the right on the front of the cube, and its mirrored copy.
    fn on_both_sides(shapes: Vec<DecalShape>) -> Decal {
        let to_decal = Mat4::from_translation(-Vec3::new(0.5, 0.0, 1.0));
        Decal {
            to_decal,
            mirrored: Some(to_decal * Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0))),
            ..drawing(shapes)
        }
    }

    #[test]
    fn a_shape_that_keeps_its_side_can_come_out_in_the_copy() {
        let on = |plate: &DecalShape, mark: &DecalShape, flip| {
            let mut mark = mark.clone();
            mark.flip = flip;
            swallowed(&cube(), &on_both_sides(vec![plate.clone(), mark]))
        };
        // From -0.03 to 0.1: in the copy the plate goes from -0.1 to 0.03, but not the mark.
        let mut plate = square(0.0, 0.0, 0.13, 0.002);
        let DecalGeom::Polygon { points } = &mut plate.geom else {
            unreachable!()
        };
        points.iter_mut().for_each(|p| *p -= Vec2::new(0.03, 0.065));
        let mark = disc(0.06, 0.02, 0.002);
        assert_eq!(on(&plate, &mark, true), [(1, 0)]);
        assert_eq!(on(&plate, &mark, false), []);
        // Near the middle it is on the plate in both, and on a plate that is the same in both.
        assert_eq!(on(&plate, &disc(0.0, 0.02, 0.002), false), [(1, 0)]);
        assert_eq!(on(&disc(0.0, 0.1, 0.002), &mark, false), [(1, 0)]);
    }

    #[test]
    fn lost_shapes_do_not_change_what_is_baked() {
        use crate::relief::HeightField;
        use crate::testing::face_near;
        let mut seed = 7u32;
        let mut next = |lo: f32, hi: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            lo + (hi - lo) * ((seed >> 8) as f32 / (1u32 << 24) as f32)
        };
        let mut named = 0;
        for k in 0..300 {
            // A clip shape, a plate, and small shapes that may keep their side.
            let mut shapes = vec![disc(next(-0.05, 0.05), next(0.08, 0.2), 0.0)];
            for n in 0..4 {
                let side = if n == 0 {
                    next(0.1, 0.25)
                } else {
                    next(0.02, 0.08)
                };
                let (x, y) = (next(-0.12, 0.1), next(-0.12, 0.05));
                let mut s = if next(0.0, 1.0) < 0.5 {
                    square(x, y, side, 0.002)
                } else {
                    line([x, y], [x + side, y + side * 0.5], side * 0.4, 0.002)
                };
                s.bevel = next(0.001, 0.02);
                s.flip = next(0.0, 1.0) < 0.5;
                s.clip = (k % 3 == 0).then_some(0);
                shapes.push(s);
            }
            let height = |d: &Decal| {
                let mut o = cube();
                o.state.paint.decals.push(d.clone());
                let (field, face) = (
                    HeightField::new(&o, d.mesh),
                    face_near(&o, Vec3::Z, Vec3::Z),
                );
                let at = |i: i32| {
                    let (x, y) = (
                        (i % 160) as f32 / 80.0 - 1.0,
                        (i / 160) as f32 / 80.0 - 0.25,
                    );
                    field.at(face, Vec3::new(x, y, 1.0)).local
                };
                (0..160 * 40).map(at).collect::<Vec<f32>>()
            };
            let mut d = on_both_sides(shapes);
            d.mesh = cube().node(cube().root()).mesh.unwrap();
            let lost = swallowed(&cube(), &d);
            named += lost.len();
            let before = height(&d);
            assert!(before.iter().any(|h| *h > 0.0));
            for (i, _) in &lost {
                d.shapes[*i].height = 0.0;
            }
            let most = before.iter().zip(height(&d)).map(|(a, b)| (a - b).abs());
            let most = most.fold(0.0, f32::max);
            assert!(
                most < 0.002 * SAME * 2.5,
                "drawing {k}: {most}, {lost:?}, {d:?}"
            );
        }
        // Or nothing was checked.
        assert!(named > 30, "{named}");
    }

    #[test]
    fn a_shape_on_several_others_adds_up_on_purpose() {
        let tile = |x: f32| square(x, -0.05, 0.1, 0.002);
        // Three tiles side by side, and two that overlap, with a disc over the joints.
        let three = |other: DecalShape| vec![tile(-0.15), tile(-0.05), tile(0.05), other];
        assert_eq!(found(three(disc(0.0, 0.049, 0.003))), None);
        assert_eq!(found(three(disc(0.05, 0.03, 0.003))), None);
        let two = |other: DecalShape| vec![other, tile(-0.09), tile(-0.01)];
        assert_eq!(found(two(disc(0.0, 0.03, 0.003))), None);
        // Out of them, by their border or between them.
        let stroke = |to: f32| line([0.0, 0.0], [to, 0.0], 0.02, 0.003);
        assert_eq!(found(three(stroke(0.1))), None);
        assert_eq!(found(three(stroke(0.2))), Some((1, 3)));
        let apart = vec![tile(-0.12), tile(0.02), disc(0.0, 0.03, 0.003)];
        assert_eq!(found(apart), Some((0, 2)));
        // Two strokes that cross on a plate do not stand on one another.
        let up = line([0.0, -0.03], [0.0, 0.03], 0.02, 0.004);
        let mut crossed = three(stroke(0.1));
        crossed.push(up);
        assert_eq!(found(crossed), Some((3, 4)));
        // Tiles of another height are another plate.
        let mut other = three(disc(0.05, 0.03, 0.003));
        other[2].height = 0.0025;
        assert!(found(other).is_some());
    }

    #[test]
    fn the_search_for_lost_shapes_is_bounded() {
        // As below, of one height: each is in the next one, on nearly the same outline.
        let ring = |k: usize| {
            let r = 0.1 + k as f32 * 1e-6;
            let turn = |i: usize| Vec2::from_angle(i as f32 / 1024.0 * std::f32::consts::TAU) * r;
            let points = (0..1024).map(turn).collect();
            shape(DecalGeom::Polygon { points }, 0.001)
        };
        let shapes: Vec<_> = (0..64).map(ring).collect();
        let start = std::time::Instant::now();
        lost(shapes);
        assert!(start.elapsed().as_secs_f32() < 3.0, "{:?}", start.elapsed());
        let start = std::time::Instant::now();
        let discs = (0..64).map(|k| disc(0.0, 0.1 - k as f32 * 1e-3, 0.002));
        assert_eq!(lost(discs.collect()).len(), 63);
        assert!(start.elapsed().as_secs_f32() < 0.5, "{:?}", start.elapsed());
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
