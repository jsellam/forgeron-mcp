//! `symmetric` of paint_decal: shapes given for one half of a drawing are made whole across a
//! plane of symmetry. A half that ends on the plane becomes one shape with its mirror image, so
//! no slope and no seam is left in the middle.

use fm_core::{ToolError, ToolResult};
use fm_paint::symmetry::{Line, turned_round};
use fm_scene::decal::{DecalFill, DecalGeom, DecalShape};
use glam::{Vec2, Vec3};

/// The plane of symmetry in a drawing given for one half.
pub(super) struct Half {
    pub line: Line,
    /// Points closer to the line than this are on it, in meters.
    pub near: f32,
}

/// What becomes of the points of a line or an outline, (x, y, half width) each.
pub(super) struct Whole {
    pub points: Vec<Vec3>,
    /// A line whose end joins its beginning.
    pub closed: bool,
    /// Off the plane: the mirror image is another shape.
    pub twice: bool,
}

impl Whole {
    fn once(points: Vec<Vec3>, closed: bool) -> Whole {
        Whole {
            points,
            closed,
            twice: false,
        }
    }
}

impl Half {
    /// 0 for a point on the plane, else 1 or -1 for its side.
    fn side(&self, p: Vec3) -> i8 {
        let d = self.line.side(p.truncate());
        if d.abs() <= self.near {
            0
        } else {
            d.signum() as i8
        }
    }

    /// The points, those near the plane put on it, and the side of each.
    fn sides(&self, points: &[Vec3]) -> (Vec<Vec3>, Vec<i8>) {
        let sides: Vec<i8> = points.iter().map(|p| self.side(*p)).collect();
        let points = points.iter().zip(&sides).map(|(p, s)| match s {
            0 => self.line.snap(p.truncate()).extend(p.z),
            _ => *p,
        });
        (points.collect(), sides)
    }

    fn crosses(sides: &[i8]) -> bool {
        sides.contains(&1) && sides.contains(&-1)
    }

    /// `points` followed by the mirror images of `back`, in the other direction.
    fn there_and_back(&self, points: &[Vec3], back: &[Vec3]) -> Vec<Vec3> {
        let back = back.iter().rev().map(|p| self.line.mirror_point(*p));
        points.iter().copied().chain(back).collect()
    }

    /// Points on both sides of the plane: they are kept when they are symmetric already.
    fn whole(&self, points: &[Vec3], cyclic: bool, what: &str) -> ToolResult<Vec<Vec3>> {
        let n = points.len();
        let image = |i: usize| self.line.mirror_point(points[i]);
        let same = |i: usize, j: usize| (image(i) - points[j]).abs().max_element() <= self.near;
        let turn = if cyclic {
            turned_round(n, same)
        } else {
            (0..n).all(|i| same(i, n - 1 - i)).then_some(n - 1)
        };
        let Some(k) = turn else {
            return Err(ToolError::invalid(format!(
                "{what}: it has points on both sides of the plane of symmetry and is not symmetric"
            ))
            .hint(format!(
                "give one half only: the points of one side, and those on the plane, which is the line through [0, 0] and [{:.3}, {:.3}] in this drawing",
                self.line.across.y.abs(),
                -self.line.across.x * self.line.across.y.signum()
            )));
        };
        // Exactly symmetric.
        Ok((0..n)
            .map(|i| (points[i] + image((k + n - i) % n)) * 0.5)
            .collect())
    }

    /// An outline that has points on the plane is half a shape: it is joined with its mirror
    /// image, without the edge along the plane.
    pub fn outline(&self, points: &[Vec3], what: &str) -> ToolResult<Whole> {
        let (points, sides) = self.sides(points);
        let n = points.len();
        if Half::crosses(&sides) {
            return Ok(Whole::once(self.whole(&points, true, what)?, false));
        }
        // Where the outline arrives on the plane.
        let mut arrivals = (0..n).filter(|&i| sides[i] == 0 && sides[(i + n - 1) % n] != 0);
        let first = arrivals.next();
        if arrivals.next().is_some() {
            return Err(ToolError::invalid(format!(
                "{what}: it comes to the plane of symmetry in several places, so it does not make one outline with its mirror image (it would have a hole, or parts that only touch in a point)"
            ))
            .hint("draw a ring as a stroke with both ends on the plane, cut the polygon into pieces that touch the plane once, or move a lone point off the plane"));
        }
        match first {
            Some(first) => {
                // From the last point on the plane, around, to the first.
                let on = (0..n).take_while(|i| sides[(first + i) % n] == 0).count();
                let around: Vec<Vec3> = (on - 1..=n).map(|i| points[(first + i) % n]).collect();
                let between = &around[1..around.len() - 1];
                Ok(Whole::once(self.there_and_back(&around, between), false))
            }
            None if sides[0] == 0 => Err(ToolError::invalid(format!(
                "{what}: all its points are on the plane of symmetry"
            ))
            .hint("give the points of one half; the anchor is on the plane")),
            None => Ok(Whole {
                points,
                closed: false,
                twice: true,
            }),
        }
    }

    /// A line goes on as its mirror image from an end on the plane.
    pub fn stroke(&self, points: &[Vec3], what: &str) -> ToolResult<Whole> {
        let (mut points, sides) = self.sides(points);
        let n = points.len();
        if Half::crosses(&sides) {
            let closed = points[0] == points[n - 1];
            return Ok(if closed {
                Whole::once(self.whole(&points[1..], true, what)?, true)
            } else {
                Whole::once(self.whole(&points, false, what)?, false)
            });
        }
        if sides.iter().all(|s| *s == 0) {
            return Ok(Whole::once(points, false));
        }
        Ok(match (sides[0], sides[n - 1]) {
            (0, 0) => Whole::once(self.there_and_back(&points, &points[1..n - 1]), true),
            (0, _) | (_, 0) => {
                if sides[0] == 0 {
                    points.reverse();
                }
                Whole::once(self.there_and_back(&points, &points[..n - 1]), false)
            }
            _ => Whole {
                points,
                closed: false,
                twice: true,
            },
        })
    }

    /// An ellipse centered on the plane, with an axis along it, is whole. Returns it with
    /// whether it is there twice.
    pub fn ellipse(&self, center: Vec2, radii: Vec2, rotation: f32) -> (DecalGeom, bool) {
        let across = self.line.across.to_angle();
        // Quarter turns from the plane to an axis.
        let turns = (rotation - across) / std::f32::consts::FRAC_PI_2;
        let round = radii.x == radii.y;
        let straight = round || (turns - turns.round()).abs() < 1e-3;
        let whole = straight && self.side(center.extend(0.0)) == 0;
        let geom = DecalGeom::Ellipse {
            center: if whole {
                self.line.snap(center)
            } else {
                center
            },
            radii,
            rotation: if whole && !round {
                across + turns.round() * std::f32::consts::FRAC_PI_2
            } else {
                rotation
            },
        };
        (geom, !whole)
    }

    /// Check that the fill of a shape that is drawn once is the same on both sides.
    pub fn check_fill(&self, s: &DecalShape, what: &str) -> ToolResult<()> {
        let same = |f: &DecalFill| self.line.is_symmetric_fill(f, self.near);
        if s.fill.as_ref().is_none_or(same) {
            return Ok(());
        }
        Err(ToolError::invalid(format!(
            "{what}: its gradient is not the same on both sides of the plane of symmetry"
        ))
        .hint("turn the gradient along the plane with `angle_deg`, give it symmetric colors, or use a flat color"))
    }

    /// The mirror image of `s`, which is its clip shape's mirror image `clip` too. `drawn` are
    /// the shapes before it.
    pub fn image(
        &self,
        s: &DecalShape,
        clip: Option<u16>,
        drawn: &[DecalShape],
        what: &str,
    ) -> ToolResult<DecalShape> {
        let fill = s.fill.as_ref().map(|f| {
            self.line.mirror_fill(f).ok_or_else(|| {
                ToolError::invalid(format!(
                    "{what}: a radial gradient that is wider than high has no mirror image across an oblique plane"
                ))
                .hint("choose `up` along the plane of symmetry or square to it, or use a flat color")
            })
        });
        let fill = fill.transpose()?;
        if let Some(why) = self.doubled(s, clip, drawn) {
            return Err(ToolError::invalid(format!(
                "{what}: it overlaps its mirror image across the plane of symmetry, and {why}"
            ))
            .hint("make it one shape: center an ellipse on the plane, or end a stroke or a polygon with points on it; or keep it on its side of the plane"));
        }
        Ok(DecalShape {
            id: None,
            geom: self.line.mirror_geom(&s.geom),
            fill,
            clip,
            ..s.clone()
        })
    }

    /// What would show twice, or on one side only, where `s` and its mirror image overlap.
    fn doubled(
        &self,
        s: &DecalShape,
        clip: Option<u16>,
        drawn: &[DecalShape],
    ) -> Option<&'static str> {
        let (mut lo, mut hi) = (f32::NEG_INFINITY, f32::INFINITY);
        let mut next = Some(s);
        while let Some(t) = next {
            let (a, b) = self.line.extent(&t.geom);
            let soft = t.softness * 0.5;
            (lo, hi) = (lo.max(a - soft), hi.min(b + soft));
            next = t.clip.map(|k| &drawn[k as usize]);
        }
        let hair = self.near * 0.01;
        if lo >= -hair || hi <= hair {
            return None;
        }
        let clear = |f: &DecalFill| match f {
            DecalFill::Flat(c) => c.0[3] < 255,
            DecalFill::Linear { colors, .. } | DecalFill::Radial { colors, .. } => {
                colors.iter().any(|c| c.0[3] < 255)
            }
        };
        let fill = s.fill.as_ref();
        if s.opacity < 1.0 || s.softness > 0.0 || fill.is_some_and(clear) {
            Some("what is not opaque would be painted twice there")
        } else if fill.is_some_and(|f| !self.line.is_symmetric_fill(f, self.near)) {
            Some("their gradients differ there")
        } else if s.height != 0.0 && clip != s.clip {
            Some("their heights would add up there, since each has its own clip shape")
        } else {
            None
        }
    }
}
