//! Drawings that do not show, because another face is baked over the one they are on.

use crate::decal::{self, Placed};
use crate::symmetry::SameUvs;
use fm_core::triangulate::triangulate;
use fm_core::{Face, FaceId, Mesh};
use fm_scene::decal::{Decal, DecalGeom, is_image_name};
use fm_scene::{MeshId, Object};
use glam::{Vec2, Vec3};
use std::cell::OnceCell;

/// Points along each side of the grid that is laid over a shape.
const GRID: usize = 9;
/// About how many points are taken along a line, or triangles in a polygon.
const SOME: usize = 32;

/// The faces of a mesh that are baked under another one: the two have the same UVs, and the
/// last face written keeps the texels.
pub struct Covered<'a> {
    o: &'a Object,
    mesh: MeshId,
    faces: &'a Mesh,
    /// Each face and the one over it.
    pairs: Vec<(FaceId, FaceId)>,
}

impl<'a> Covered<'a> {
    /// `None` when each face has its own texels, as after an unwrap.
    pub fn of(o: &'a Object, mesh: MeshId) -> Option<Covered<'a>> {
        let faces = o.state.meshes.get(&mesh)?;
        let mut pairs = Vec::new();
        for set in SameUvs::of(faces).sets() {
            let over = set.iter().copied().max()?;
            pairs.extend(set.iter().filter(|f| **f != over).map(|f| (*f, over)));
        }
        (!pairs.is_empty()).then_some(Covered {
            o,
            mesh,
            faces,
            pairs,
        })
    }

    /// Whether some part of these drawings is on a covered face, and not at the same place of
    /// the face over it. The other images of a drawing count there, but not the `stale` ones,
    /// which are left from a former drawing.
    pub fn hides(&self, drawn: &[&Decal], stale: &[String]) -> bool {
        let mut there = drawn.to_vec();
        let decals = || self.o.state.paint.decals.iter();
        // Images of images too.
        let mut k = 0;
        while let Some(&d) = there.get(k) {
            let linked =
                |x: &Decal| is_image_name(&d.name, &x.name) || is_image_name(&x.name, &d.name);
            let same = |x: &Decal| {
                x.mesh == self.mesh && x.shapes == d.shapes && linked(x) && !stale.contains(&x.name)
            };
            let new: Vec<&Decal> = decals()
                .filter(|x| same(x) && !there.iter().any(|t| t.name == x.name))
                .collect();
            there.extend(new);
            k += 1;
        }
        let there: Vec<Placed> = there
            .iter()
            .flat_map(|d| decal::placements(self.o, d))
            .collect();
        let mut from = drawn.iter().flat_map(|d| decal::placements(self.o, d));
        from.any(|d| {
            let points = OnceCell::new();
            self.pairs.iter().any(|&(f, over)| {
                let (Some(f), Some(over)) = (self.faces.face(f), self.faces.face(over)) else {
                    return false;
                };
                self.is_lost(&d, &points, f, over, &there)
            })
        })
    }

    /// Whether one of the `points` of `d` on the face `f` shows nothing of `there` on `over`.
    fn is_lost(
        &self,
        d: &Placed,
        points: &OnceCell<Vec<(Vec2, usize)>>,
        f: &Face,
        over: &Face,
        there: &[Placed],
    ) -> bool {
        if d.facing(self.faces.face_normal(f)).is_none() {
            return false;
        }
        let local = self.faces.face_points(f);
        let to_decal = |p: &Vec3| d.to_decal.transform_point3(*p);
        let flat: Vec<Vec3> = local.iter().map(to_decal).collect();
        let (lo, hi) = bounds(flat.iter().map(|p| p.truncate()));
        // Most faces are elsewhere: nothing is computed for them.
        if !d.is_near(lo, hi) {
            return false;
        }
        let points = points.get_or_init(|| shown_points(d));
        let from = points.partition_point(|(p, _)| p.x < lo.x);
        let near = points[from..].iter().take_while(|(p, _)| p.x <= hi.x);
        let mut near = near.filter(|(p, _)| p.y >= lo.y && p.y <= hi.y);
        let normal = self.faces.face_normal(over);
        // The same shape first: all these drawings have the same ones.
        let shows = |p: Vec3, i: usize| {
            there.iter().any(|d| {
                let at = d.reach(p, normal, 0.0).map(|(xy, _)| xy);
                let on = |xy| {
                    std::iter::once(i)
                        .chain(drawn(d))
                        .any(|i| shown(d, i, xy) > 0.1)
                };
                at.is_some_and(on)
            })
        };
        // The corners of the two faces, by their UVs.
        let Some(corners) = same_corners(self.faces, f, over) else {
            return false;
        };
        let triangles = triangulate(&local);
        near.any(|(p, i)| {
            triangles.iter().any(|t| {
                let Some(w) = weights(*p, t.map(|i| flat[i].truncate())) else {
                    return false;
                };
                let mix = |of: [Vec3; 3]| of[0] * w.x + of[1] * w.y + of[2] * w.z;
                mix(t.map(|i| flat[i])).z.abs() <= d.decal.depth
                    && !shows(mix(t.map(|i| corners[i])), *i)
            })
        })
    }
}

/// The shapes of a drawing that show something. The others only cut shapes.
fn drawn(d: &Placed) -> impl Iterator<Item = usize> {
    let shapes = d.decal.shapes.iter().enumerate();
    let drawn = shapes.filter(|(_, s)| {
        s.opacity > 0.0 && (s.fill.is_some() || s.height != 0.0 || !s.surface.is_empty())
    });
    drawn.map(|(i, _)| i)
}

/// How much of shape `i` shows at `p`. Its outline is a little soft: a point next to it is not
/// lost because of rounding.
fn shown(d: &Placed, i: usize, p: Vec2) -> f32 {
    d.coverage(i, p, d.size() * 1e-3)
}

/// Points where a drawing shows, from left to right, each with its shape: along a line, and
/// elsewhere on a grid and in the triangles of a polygon, which can be thinner than its cells.
fn shown_points(d: &Placed) -> Vec<(Vec2, usize)> {
    let mut out = Vec::new();
    for i in drawn(d) {
        let mut own = Vec::new();
        // `at` undoes itself.
        let at = |p: Vec2| d.at(i, p);
        // Smooth outlines have many points.
        let some = |n: usize| (0..n).step_by(n.div_ceil(SOME).max(1));
        match &d.decal.shapes[i].geom {
            DecalGeom::Stroke { points } => {
                own.extend(some(points.len()).map(|k| at(points[k].truncate())));
                let middle = |k: usize| at((points[k] + points[k + 1]).truncate() * 0.5);
                own.extend(some(points.len().saturating_sub(1)).map(middle));
            }
            geom => {
                let (lo, hi) = d.shape_bounds(i);
                let step = |k: usize| (k as f32 + 0.5) / GRID as f32;
                let cells = (0..GRID * GRID).map(|k| Vec2::new(step(k % GRID), step(k / GRID)));
                own.extend(cells.map(|c| lo + (hi - lo) * c));
                if let DecalGeom::Polygon { points } = geom {
                    let flat: Vec<Vec3> = points.iter().map(|p| p.extend(0.0)).collect();
                    let triangles = triangulate(&flat);
                    let center = |t: [usize; 3]| t.map(|k| points[k]).iter().sum::<Vec2>() / 3.0;
                    own.extend(some(triangles.len()).map(|k| at(center(triangles[k]))));
                }
            }
        }
        let own = own.into_iter().filter(|p| shown(d, i, *p) > 0.9);
        out.extend(own.map(|p| (p, i)));
    }
    out.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
    out
}

fn bounds(points: impl Iterator<Item = Vec2>) -> (Vec2, Vec2) {
    let none = (Vec2::INFINITY, Vec2::NEG_INFINITY);
    points.fold(none, |(lo, hi), p| (lo.min(p), hi.max(p)))
}

/// For each corner of `f`, the point of `g` that has its UVs.
fn same_corners(mesh: &Mesh, f: &Face, g: &Face) -> Option<Vec<Vec3>> {
    let (from, to) = (f.uvs.as_ref()?, g.uvs.as_ref()?);
    let points = mesh.face_points(g);
    let at = |uv: &Vec2| to.iter().position(|q| q == uv).map(|k| points[k]);
    from.iter().map(at).collect()
}

/// The barycentric weights of `p` in a triangle, `None` outside.
fn weights(p: Vec2, [a, b, c]: [Vec2; 3]) -> Option<Vec3> {
    let area = (b - a).perp_dot(c - a);
    let (v, w) = (
        (p - a).perp_dot(c - a) / area,
        (b - a).perp_dot(p - a) / area,
    );
    let out = Vec3::new(1.0 - v - w, v, w);
    // Not on a degenerate one, whose weights are not numbers.
    out.cmpge(Vec3::ZERO).all().then_some(out)
}
