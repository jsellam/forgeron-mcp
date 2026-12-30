//! Drawings and planes of symmetry: the mirror image of a shape, and whether a drawing is its
//! own mirror image. Also what the drawings of a mesh become when the mesh is mirrored: the new
//! half shares the texels of the first one, so it has to show the same drawings.

use crate::decal::{self, Placed};
use crate::image::ImageField;
use crate::issues::overlap;
use fm_core::{FaceId, Mesh, ToolError, ToolResult};
use fm_scene::decal::{Decal, DecalFill, DecalGeom, DecalShape, free_image_name, is_image_name};
use fm_scene::{JoinedMesh, MeshId, Object};
use glam::{Mat4, Vec2, Vec3};
use std::cell::OnceCell;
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

    /// The faces that have the same UVs, set by set.
    pub fn sets(&self) -> impl Iterator<Item = Vec<FaceId>> {
        self.sets
            .iter()
            .map(|s| s.iter().map(|(f, _)| *f).collect())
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

    /// The faces of `a` whose image by `m` is one of `b` with the same texels.
    fn between(&self, m: Mat4, a: &HashSet<FaceId>, b: &HashSet<FaceId>) -> BTreeSet<FaceId> {
        let mut out = BTreeSet::new();
        for faces in &self.sets {
            for (f, center) in faces.iter().filter(|(f, _)| a.contains(f)) {
                let image = m.transform_point3(*center);
                let mut others = faces.iter().filter(|(g, _)| b.contains(g));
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
        // Those of the drawing, in this decal or in the others that hold its images.
        let groups = decal::drawings(o, mesh);
        let mut group = groups.iter().filter(|g| g.iter().any(|x| x.name == d.name));
        let places: Vec<Mat4> = group
            .next()
            .into_iter()
            .flatten()
            .flat_map(|x| [Some(x.to_decal), x.mirrored])
            .flatten()
            .collect();
        let is_there = |a: &Placed| {
            let image = a.to_decal * m;
            is_symmetric_at(o, d, a.to_decal, m) || places.iter().any(|b| same_place(d, *b, image))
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
    /// They have an image that they did not have: as their mirrored copy, or in the decal of
    /// this name.
    pub mirrored: Vec<(String, Option<String>)>,
    /// New ones that a symmetric drawing did not need.
    pub removed: Vec<String>,
    /// Their mirrored copy had shapes that were not flipped, and now are.
    pub flipped: Vec<String>,
}

/// A decal while [`pair_drawings`] works.
struct Joined {
    d: Decal,
    /// Where it comes from: 0 for the mesh itself, then the joined nodes. `None` when it is on
    /// another mesh.
    from: Option<usize>,
    /// The joined nodes that gave it a partner.
    partners: Vec<usize>,
}

/// What puts a joined node on another one that it is the mirror image of.
struct Reflection {
    m: Mat4,
    /// The faces of the other one that share their texels with their image. `None` when the
    /// transforms of the nodes give `m`: then it holds for all the drawings.
    faces: Option<BTreeSet<FaceId>>,
}

impl Reflection {
    /// Whether it puts the drawing `a` on `b`.
    fn pairs(&self, o: &Object, mesh: &Mesh, a: &Decal, b: &Decal) -> bool {
        let reach = |faces| decal::placements(o, a).any(|p| reaches(&p, mesh, faces, 0.0));
        is_image(a, b)
            && same_place(a, a.to_decal * self.m, b.to_decal)
            && self.faces.as_ref().is_none_or(reach)
    }

    /// The reflection between the parts `a` and `b` of a mesh, with their drawings. `m` is what
    /// their transforms say. It is something else once a scale or a pivot went into a mesh:
    /// then it is what puts the most faces of `a` on faces of `b` with the same texels, among
    /// the reflections between two equal drawings. Drawings alone do not tell: those of two
    /// different parts can be mirror images of one another.
    fn between<'a>(
        uvs: impl Fn() -> &'a SameUvs,
        m: Mat4,
        [a, b]: [&HashSet<FaceId>; 2],
        drawings: &[(&Decal, &Decal)],
    ) -> Option<Reflection> {
        let images = drawings.iter().filter(|(d, e)| is_image(d, e));
        let images: Vec<_> = images.collect();
        let first = images.first()?;
        if images
            .iter()
            .any(|(d, e)| same_place(d, d.to_decal * m, e.to_decal))
        {
            return Some(Reflection { m, faces: None });
        }
        let uvs = uvs();
        let mut best = (
            first.0.to_decal.inverse() * first.1.to_decal,
            BTreeSet::new(),
        );
        for (d, e) in images {
            let m = d.to_decal.inverse() * e.to_decal;
            let faces = uvs.between(m, a, b);
            if faces.len() > best.1.len() {
                best = (m, faces);
            }
            if best.1.len() == a.len() {
                break;
            }
        }
        let (m, faces) = best;
        (!faces.is_empty()).then_some(Reflection {
            m,
            faces: Some(faces),
        })
    }
}

/// After nodes were joined into `mesh`, with their drawings: when one node is the mirror image
/// of another, its drawings are the images of the drawings of the other. Such a
/// one becomes the mirrored copy of its original, or goes when it is there already. Apart,
/// their heights and their opacity would add up where they meet. When the original has a copy
/// across another plane, the new one goes right after it, under what is over it, with the name
/// that says so.
pub fn pair_drawings(o: &mut Object, mesh: MeshId, joined: &[JoinedMesh]) -> PairedDrawings {
    let mut out = PairedDrawings::default();
    let Some(faces) = o.state.meshes.get(&mesh) else {
        return out;
    };
    let source = |d: &Decal| {
        let k = joined.iter().position(|n| n.decals.contains(&d.name));
        (d.mesh == mesh).then_some(k.map_or(0, |k| k + 1))
    };
    let to_source = |k: usize| {
        k.checked_sub(1)
            .map_or(Mat4::IDENTITY, |k| joined[k].to_node)
    };
    let decals = o.state.paint.decals.iter();
    let mut all: Vec<Joined> = decals
        .map(|d| Joined {
            d: d.clone(),
            from: source(d),
            partners: Vec::new(),
        })
        .collect();
    // The faces of the mesh before, then those of each node.
    let nodes = joined.iter().map(|n| n.faces.iter().copied().collect());
    let mut parts: Vec<HashSet<FaceId>> = nodes.collect();
    let mut before = faces.face_ids();
    before.retain(|f| !parts.iter().any(|p| p.contains(f)));
    parts.insert(0, before.into_iter().collect());
    let uvs = OnceCell::new();
    let mut reflections = HashMap::new();
    for n in 1..parts.len() {
        for from in 0..n {
            let of = |k: usize| all.iter().filter(move |x| x.from == Some(k)).map(|x| &x.d);
            let drawings: Vec<_> = of(from).flat_map(|d| of(n).map(move |e| (d, e))).collect();
            let m = to_source(from).inverse() * to_source(n);
            if let Some(r) = Reflection::between(
                || uvs.get_or_init(|| SameUvs::of(faces)),
                m,
                [&parts[from], &parts[n]],
                &drawings,
            ) {
                reflections.insert((from, n), r);
            }
        }
    }
    let mut k = 0;
    while k < all.len() {
        let new = &all[k];
        // Its original, and the reflection between their nodes. Not any drawing that looks the
        // same, nor one that has its partner in this node.
        let of = new.from.filter(|n| *n > 0).and_then(|n| {
            all[..k].iter().enumerate().find_map(|(i, x)| {
                let from = x.from.filter(|f| *f != n && !x.partners.contains(&n))?;
                let r: &Reflection = reflections.get(&(from, n))?;
                r.pairs(o, faces, &x.d, &new.d).then_some((i, n, r.m))
            })
        });
        let Some((i, n, m)) = of else {
            k += 1;
            continue;
        };
        let mut new = all.remove(k);
        all[i].partners.push(n);
        let d = &all[i].d;
        let is_there = |p: Mat4| {
            let mut places = [Some(d.to_decal), d.mirrored].into_iter().flatten();
            places.any(|q| same_place(d, q, p)) || is_symmetric_at(o, d, p, m)
        };
        let mut places = [Some(new.d.to_decal), new.d.mirrored].into_iter().flatten();
        let whole = is_symmetric(o, d, m);
        if !places.all(is_there) && (d.mirrored.is_some() || new.d.mirrored.is_some()) {
            // Two decals for four images.
            let taken = |n: &str| {
                let mut names = all.iter().filter(|x| x.d.mesh == mesh);
                names.any(|x| x.d.name == n)
            };
            new.d.name = free_image_name(&d.name, taken);
            out.mirrored
                .push((d.name.clone(), Some(new.d.name.clone())));
            all.insert(i + 1, new);
            k += 1;
        } else if whole {
            out.removed.push(new.d.name);
        } else {
            let d = &mut all[i].d;
            // The two halves show the same texels.
            if d.mirrored.is_some() && d.shapes.iter().any(|s| !s.flip) {
                out.flipped.push(d.name.clone());
            }
            d.shapes.iter_mut().for_each(|s| s.flip = true);
            d.mirrored = d.mirrored.or(Some(new.d.to_decal));
            out.mirrored.push((d.name.clone(), None));
        }
    }
    o.state.paint.decals = all.into_iter().map(|x| x.d).collect();
    out
}

/// The decals that hold images of the drawing `name` of `mesh`, and will no longer be right once
/// `new` takes its place (`None`: once it is removed).
pub fn stale_images(o: &Object, mesh: MeshId, name: &str, new: Option<&Decal>) -> Vec<String> {
    let groups = decal::drawings(o, mesh);
    let Some((group, at)) = groups.iter().find_map(|g| {
        let at = g.iter().position(|d| d.name == name)?;
        Some((g, at))
    }) else {
        return Vec::new();
    };
    let old = group[at];
    let same = |new: &Decal| {
        (new.depth, new.max_angle, &new.shapes) == (old.depth, old.max_angle, &old.shapes)
            && same_place(old, old.to_decal, new.to_decal)
            && match (old.mirrored, new.mirrored) {
                (Some(a), Some(b)) => same_place(old, a, b),
                (a, b) => a.is_none() && b.is_none(),
            }
    };
    if new.is_some_and(same) {
        return Vec::new();
    }
    // Images of images too.
    let mut of = vec![old];
    for d in &group[at + 1..] {
        let mut firsts = of.iter();
        if firsts.any(|a| is_image_name(&a.name, &d.name) && is_image(a, d)) {
            of.push(d);
        }
    }
    of[1..].iter().map(|d| d.name.clone()).collect()
}

/// A name for the decal that holds more images of the drawing `name`, free on the mesh.
fn free_name(o: &Object, mesh: MeshId, name: &str) -> String {
    let decals = &o.state.paint.decals;
    free_image_name(name, |n| {
        decals.iter().any(|d| d.mesh == mesh && d.name == n)
    })
}
