//! Drawings and planes of symmetry: the mirror image of a shape, and whether a drawing is its
//! own mirror image. Also what the drawings of a mesh become when the mesh is mirrored: the new
//! half shares the texels of the first one, so it has to show the same drawings.

use crate::decal::{self, Placed};
use crate::image::ImageField;
use crate::issues::overlap;
use fm_core::{FaceId, Mesh, ToolError, ToolResult};
use fm_scene::decal::{Decal, DecalFill, DecalGeom, DecalShape};
use fm_scene::{MeshId, Object};
use glam::{Mat4, Vec2, Vec3};
use std::collections::{BTreeSet, HashMap, HashSet};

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

/// How far apart two points of a drawing are the same, in meters.
fn same_within(d: &Decal) -> f32 {
    let (lo, hi) = d.bounds();
    (hi - lo).max_element() * SAME
}

/// What a shape sets, besides its fill.
fn sets(s: &DecalShape) -> impl PartialEq + use<> {
    let relief = (s.height, s.bevel, s.bevel_curve);
    (s.opacity, s.softness, relief, s.surface)
}

/// Whether a drawing is its own mirror image for the reflection `m` of its mesh: each shape,
/// with what it sets and what clips it, has its image among the shapes.
pub fn is_symmetric(o: &Object, d: &Decal, m: Mat4) -> bool {
    is_symmetric_at(o, d, d.to_decal, m)
}

/// The same where `to_decal` places the drawing.
fn is_symmetric_at(o: &Object, d: &Decal, to_decal: Mat4, m: Mat4) -> bool {
    let by = same_within(d);
    let Some(line) = Line::of(to_decal, m, by) else {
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

// ---------------------------------------------------------------- mirrored meshes

/// The faces of a mesh that have the UVs of other ones, so share all their texels.
#[derive(Default)]
pub(crate) struct SameUvs {
    /// The centers of the faces of each set.
    sets: Vec<Vec<(FaceId, Vec3)>>,
    /// How far apart two centers are the same.
    by: f32,
}

impl SameUvs {
    pub fn of(mesh: &Mesh) -> SameUvs {
        let mut by_uvs: HashMap<Vec<[u32; 2]>, Vec<FaceId>> = HashMap::new();
        for (id, f) in mesh.faces() {
            if let Some(uvs) = &f.uvs {
                let mut key: Vec<_> = uvs.iter().map(|p| p.to_array().map(f32::to_bits)).collect();
                key.sort_unstable();
                by_uvs.entry(key).or_default().push(id);
            }
        }
        let (lo, hi) = mesh.bounds().unwrap_or_default();
        let center = |f: FaceId| mesh.face(f).map_or(Vec3::NAN, |f| mesh.face_centroid(f));
        let sets = by_uvs.into_values().filter(|f| f.len() > 1);
        let sets = sets.map(|s| s.into_iter().map(|f| (f, center(f))).collect());
        SameUvs {
            sets: sets.collect(),
            by: (hi - lo).max_element() * 1e-4,
        }
    }

    /// The faces whose image by `m` is another face with the same texels.
    pub fn shared(&self, m: Mat4) -> HashSet<FaceId> {
        let mut out = HashSet::new();
        for faces in &self.sets {
            for (f, center) in faces {
                let image = m.transform_point3(*center);
                let mut others = faces.iter().filter(|(g, _)| g != f);
                if others.any(|(_, c)| c.distance(image) <= self.by) {
                    out.insert(*f);
                }
            }
        }
        out
    }
}

/// Whether a drawing placed there reaches one of these faces, by more than `by` meters.
fn reaches(d: &Placed, mesh: &Mesh, faces: &BTreeSet<FaceId>, by: f32) -> bool {
    let marks: Vec<(Vec2, Vec2)> = (0..d.decal.shapes.len())
        .map(|i| d.shape_bounds(i))
        .map(|(lo, hi)| (lo + by, hi - by))
        .collect();
    faces.iter().filter_map(|f| mesh.face(*f)).any(|f| {
        if d.facing(mesh.face_normal(f)).is_none() {
            return false;
        }
        let local = mesh.face_points(f);
        let to_decal = |p: &Vec3| d.to_decal.transform_point3(*p);
        let points: Vec<Vec3> = local.iter().map(to_decal).collect();
        let depth = d.decal.depth;
        if points.iter().all(|p| p.z > depth) || points.iter().all(|p| p.z < -depth) {
            return false;
        }
        let triangles = fm_core::triangulate::triangulate(&local);
        let mut triangles = triangles.iter().map(|t| t.map(|i| points[i].truncate()));
        triangles.any(|t| marks.iter().any(|(lo, hi)| overlap(t, *lo, *hi)))
    })
}

/// Whether `a` and `b` place the drawing at the same place.
fn same_place(d: &Decal, a: Mat4, b: Mat4) -> bool {
    let (lo, hi) = d.bounds();
    let there = b * a.inverse();
    let corners = [lo, hi, Vec2::new(lo.x, hi.y)].map(|p| p.extend(0.0));
    let mut points = corners.iter().chain([&Vec3::Z]);
    points.all(|p| there.transform_point3(*p).distance(*p) <= same_within(d).max(1e-6))
}

/// Whether two decals show one drawing, the second where a reflection puts the first.
pub(crate) fn is_image(a: &Decal, b: &Decal) -> bool {
    if (a.depth, a.max_angle, &a.shapes) != (b.depth, b.max_angle, &b.shapes) {
        return false;
    }
    let m = a.to_decal.inverse() * b.to_decal;
    m.determinant() < 0.0 && same_place(a, a.to_decal * m * m, a.to_decal)
}

/// A drawing that [`mirror_drawings`] changed.
#[derive(Debug, Clone, PartialEq)]
pub struct MirroredDrawing {
    pub name: String,
    /// It has a mirror image that it did not have.
    pub image: bool,
    /// The drawing that holds this image, when its own mirrored copy is across another plane.
    pub added: Option<String>,
    /// It crosses the plane, so its image shows on the first half too.
    pub crosses: bool,
    /// Its mirrored copy had shapes that were not flipped, and now are.
    pub flipped: bool,
}

/// Give the drawings of `mesh` that reach the faces `originals` their image by the reflection
/// `m`, which made the copies of these faces. An object holds at most `limit` drawings.
pub fn mirror_drawings(
    o: &mut Object,
    mesh: MeshId,
    m: Mat4,
    originals: &BTreeSet<FaceId>,
    limit: usize,
) -> ToolResult<Vec<MirroredDrawing>> {
    let Some(faces) = o.state.meshes.get(&mesh).cloned() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut next = 0;
    while let Some(d) = o.state.paint.decals.get(next) {
        let k = next;
        next += 1;
        if d.mesh != mesh {
            continue;
        }
        let placed: Vec<Placed> = decal::placements(o, d).collect();
        let is_there = |a: &Placed| {
            let image = a.to_decal * m;
            is_symmetric_at(o, d, a.to_decal, m)
                || placed.iter().any(|b| same_place(d, b.to_decal, image))
        };
        let shown = |p: &&Placed| reaches(p, &faces, originals, 0.0);
        if !placed.iter().any(|p| shown(&p)) {
            continue;
        }
        // The drawing and its copy are not at the same angle to this plane: one can have its
        // image and not the other.
        let missing = || placed.iter().filter(|p| !is_there(p));
        let image = missing().any(|p| shown(&p));
        // The image of the first half: next to the plane it only touches that half.
        let mut there = d.clone();
        let mut images = missing().map(|p| p.to_decal * m);
        there.to_decal = images.next().unwrap_or(d.to_decal);
        there.mirrored = images.next();
        let by = same_within(d);
        let crosses =
            image && decal::placements(o, &there).any(|p| reaches(&p, &faces, originals, by));
        // Across another plane: the image is that of the drawing and of its copy.
        let second = image && d.mirrored.is_some();
        // A shape that keeps its side in the copy cannot do so on the texels of the first half,
        // nor in the image of that copy alone.
        let must_flip = d.mirrored.is_some_and(|n| {
            same_place(d, n, d.to_decal * m)
                || second && there.mirrored.is_none() && same_place(d, there.to_decal, n * m)
        });
        let flipped = must_flip && d.shapes.iter().any(|s| !s.flip);
        let name = d.name.clone();
        let mut added = None;
        if second {
            if o.state.paint.decals.len() >= limit {
                return Err(ToolError::invalid(format!(
                    "drawing '{name}' needs a second one for its mirror image, and an object holds at most {limit}"
                ))
                .hint("draw several shapes in one decal, or remove some with remove_decal"));
            }
            there.name = free_name(o, mesh, &name);
            added = Some(there.name.clone());
            // Under what is over the drawing. It has all its images.
            o.state.paint.decals.insert(next, there);
            next += 1;
        } else if image {
            o.state.paint.decals[k].mirrored = Some(there.to_decal);
        }
        if flipped || image && !second {
            let alone = usize::from(second);
            for s in o.state.paint.decals[k..=k + alone]
                .iter_mut()
                .flat_map(|d| &mut d.shapes)
            {
                s.flip = true;
            }
        }
        if image || flipped {
            out.push(MirroredDrawing {
                name,
                image,
                added,
                crosses,
                flipped,
            });
        }
    }
    Ok(out)
}

/// What [`pair_drawings`] did, by names of drawings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PairedDrawings {
    /// They hold the image of another now.
    pub mirrored: Vec<String>,
    /// New ones that a symmetric drawing did not need.
    pub removed: Vec<String>,
    /// Their mirrored copy had shapes that were not flipped, and now are.
    pub flipped: Vec<String>,
}

/// After a mesh got a mirrored copy of its own half, drawings included (the `old` ones are those
/// it had): a new drawing that is the mirror image of another one becomes its mirrored copy, or
/// goes when it is there already. Apart, their heights and their opacity would add up where
/// they meet. One that needs two decals for its four images gets the new one right after it,
/// under what is over it.
pub fn pair_drawings(o: &mut Object, mesh: MeshId, old: &BTreeSet<String>) -> PairedDrawings {
    let mut out = PairedDrawings::default();
    let mut k = 0;
    while k < o.state.paint.decals.len() {
        let new = &o.state.paint.decals[k];
        let is_new = new.mesh == mesh && !old.contains(&new.name);
        let of = o.state.paint.decals[..k].iter().position(|d| {
            is_new
                && d.mesh == mesh
                && d.mirrored.is_some() == new.mirrored.is_some()
                && is_image(d, new)
        });
        let Some(i) = of else {
            k += 1;
            continue;
        };
        let d = &o.state.paint.decals[i];
        let m = d.to_decal.inverse() * new.to_decal;
        // Two drawings are needed for four images, but not for the same two.
        let is_there = |n: Mat4| {
            let places = [Some(d.to_decal), d.mirrored];
            let mut places = places.into_iter().flatten();
            places.any(|p| same_place(d, p, n)) || is_symmetric_at(o, d, n, m)
        };
        if let Some(b) = new.mirrored
            && !(is_there(new.to_decal) && is_there(b))
        {
            let new = o.state.paint.decals.remove(k);
            o.state.paint.decals.insert(i + 1, new);
            k += 1;
            continue;
        }
        let new = new.clone();
        let whole = is_symmetric(o, d, m);
        let d = &mut o.state.paint.decals[i];
        if whole {
            out.removed.push(new.name);
        } else {
            // The two halves show the same texels.
            if d.mirrored.is_some() && d.shapes.iter().any(|s| !s.flip) {
                out.flipped.push(d.name.clone());
            }
            d.shapes.iter_mut().for_each(|s| s.flip = true);
            d.mirrored = d.mirrored.or(Some(new.to_decal));
            out.mirrored.push(d.name.clone());
        }
        o.state.paint.decals.remove(k);
    }
    out
}

/// `<name>_mirror`, or the next name that is free on the mesh. Names have at most 64 characters.
fn free_name(o: &Object, mesh: MeshId, name: &str) -> String {
    let names = |n: usize| {
        let end = if n < 2 {
            "_mirror".to_string()
        } else {
            format!("_mirror_{n}")
        };
        // Names are ASCII.
        format!("{}{end}", &name[..name.len().min(64 - end.len())])
    };
    let taken = |n: &String| {
        let mut decals = o.state.paint.decals.iter();
        decals.any(|d| d.mesh == mesh && d.name == *n)
    };
    (1..)
        .map(names)
        .find(|n| !taken(n))
        .expect("names without end")
}
