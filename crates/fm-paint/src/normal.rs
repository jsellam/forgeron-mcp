//! The normal map: relief and rounded edges as normals in the tangent space of the exported
//! mesh.

use crate::{Baker, FaceCtx, MeshCtx, Sample, corner_uvs, edges};
use fm_core::{TriCorner, triangle_corners};
use fm_scene::MeshId;
use fm_scene::paint::Texture;
use glam::{Mat3, Vec3};
use std::collections::BTreeMap;

/// The normal of the surface itself.
pub(crate) const NEUTRAL: [u8; 4] = [128, 128, 255, 255];

/// Tangent of 75°, the steepest slope shown: a bevel can be vertical.
const MAX_SLOPE: f32 = 3.732_051;

/// The unit normal `n` of a surface whose height rises by `slope` (meters per meter, in the
/// direction of the steepest rise).
pub fn tilt(n: Vec3, slope: Vec3) -> Vec3 {
    if !slope.is_finite() {
        return n;
    }
    (n - slope.clamp_length_max(MAX_SLOPE)).normalize_or(n)
}

/// The tangent space at a point of an exported triangle: unit vectors in the space of the
/// mesh, not always at right angles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// To the right of the image.
    pub t: Vec3,
    /// To the top of the image.
    pub b: Vec3,
    /// Shading normal.
    pub n: Vec3,
}

/// The tangent space where the corners `tri` have the weights `w`: each vector interpolated
/// then normalized, as viewers do.
pub fn frame(tri: &[TriCorner], w: [f32; 3]) -> Frame {
    let blend = |f: fn(&TriCorner) -> Vec3| {
        let sum: Vec3 = tri.iter().zip(w).map(|(c, w)| f(c) * w).sum();
        sum.normalize_or(f(&tri[0]))
    };
    Frame {
        t: blend(|c| c.tangent.truncate()),
        b: blend(|c| c.normal.cross(c.tangent.truncate()) * c.tangent.w),
        n: blend(|c| c.normal),
    }
}

impl Frame {
    /// The unit vector that a viewer turns back into `n`. It never points under the surface,
    /// which a normal map cannot hold.
    fn tangent_space(&self, n: Vec3) -> Vec3 {
        let m = Mat3::from_cols(self.t, self.b, self.n);
        let v = if m.determinant().abs() > 1e-3 {
            m.inverse() * n
        } else {
            m.transpose() * n
        };
        v.with_z(v.z.max(0.0)).normalize_or(Vec3::Z)
    }
}

/// A unit vector in tangent space as a color.
fn color(v: Vec3) -> [u8; 4] {
    // The middle falls between two values. The nudge keeps the rounding errors of a neutral
    // normal on the upper one.
    let [r, g, b] = (v * 127.5 + 127.51).round().to_array().map(|c| c as u8);
    [r, g, b, 255]
}

fn vector(c: [u8; 4]) -> Vec3 {
    let v = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 127.5 - 1.0;
    v.normalize_or(Vec3::Z)
}

/// The color of the unit normal `n` (in the space of the mesh) in a normal map, green up.
pub fn encode(f: &Frame, n: Vec3) -> [u8; 4] {
    color(f.tangent_space(n))
}

/// The unit normal that a texel of a normal map shows, in the space of the mesh.
pub fn decode(f: &Frame, c: [u8; 4]) -> Vec3 {
    let v = vector(c);
    (f.t * v.x + f.b * v.y + f.n * v.z).normalize_or(f.n)
}

/// Weights of the corners of a triangle at the point `p` in it.
pub(crate) fn weights(tri: &[TriCorner], p: Vec3) -> [f32; 3] {
    let (a, b, c) = (tri[0].pos, tri[1].pos, tri[2].pos);
    let n = (b - a).cross(c - a);
    let area = n.length_squared();
    if area <= 0.0 {
        return [1.0 / 3.0; 3];
    }
    let u = (b - p).cross(c - p).dot(n) / area;
    let v = (c - p).cross(a - p).dot(n) / area;
    [u, v, 1.0 - u - v]
}

/// The normal that the maps show at sample `s` of the face `fc`, in the tangent space of its
/// triangle `tri`.
fn shown(mc: &MeshCtx, fc: &FaceCtx, s: &Sample, tri: &[TriCorner]) -> Vec3 {
    let f = frame(tri, weights(tri, s.local));
    let mut n = f.n;
    if let (Some(fin), Some(e)) = (&fc.finish, &mc.edges) {
        let (edges, e) = (e.of(s.face), &fin.edges);
        n = edges::rounded(edges, n, e.round, e.angle, fc.world, s.local);
    }
    if let Some(r) = &mc.relief
        && fc.local_texel > 0.0
    {
        // Across one texel: the average slope over it, so fine relief softens instead of
        // flickering. The points may be out of the face, on its plane.
        let rise = |along: Vec3| {
            let half = along * (fc.local_texel * 0.5);
            let height = |p| r.at(s.face, p).local;
            along * ((height(s.local + half) - height(s.local - half)) / fc.local_texel)
        };
        let (u, v) = fc.normal.any_orthonormal_pair();
        n = tilt(n, rise(u) + rise(v));
    }
    f.tangent_space(n)
}

impl Baker<'_> {
    /// The normal map, `None` when it would be neutral everywhere.
    pub(crate) fn normals(&self, padding: u32) -> Option<Texture> {
        let corners: BTreeMap<MeshId, Vec<TriCorner>> = self
            .meshes
            .iter()
            .filter(|(_, mc)| mc.relief.is_some() || mc.rounded)
            .map(|(mid, _)| {
                let mesh = &self.o.state.meshes[mid];
                let uv = corner_uvs(&self.o.state.paint, mesh, self.res, self.res);
                (*mid, triangle_corners(mesh, &uv, true))
            })
            .collect();
        if corners.is_empty() {
            return None;
        }
        let at = |mc: &MeshCtx, fc: &FaceCtx, s: &Sample| match corners.get(&s.mesh) {
            Some(c) => shown(mc, fc, s, &c[s.triangle as usize * 3..][..3]),
            None => Vec3::Z,
        };
        let mut out = self.centers(NEUTRAL, |mc, fc, s| color(at(mc, fc, s)));
        if !self.border.slot.is_empty() {
            // Colors of two faces mix, but their normals are not in the same space: a texel
            // only averages the points of the face it shows.
            let mut own = vec![0u32; out.len()];
            for (i, s) in self.samples.iter().enumerate() {
                own[s.index as usize] = i as u32;
            }
            self.where_faces_meet(&mut out, |index, points| {
                let own = &self.samples[own[index as usize] as usize];
                let points = points.filter(|s| (s.mesh, s.face) == (own.mesh, own.face));
                let sum: Vec3 = points.map(|s| self.at(s, at)).sum();
                sum.try_normalize().map(color)
            });
        }
        if self.corner_free {
            out[0] = NEUTRAL;
        }
        if out.iter().all(|c| *c == NEUTRAL) {
            return None;
        }
        let mut t = self.texture(out, NEUTRAL, padding);
        // The margins are averages: back to unit length.
        for (c, covered) in t.rgba.iter_mut().zip(&self.covered) {
            if !covered {
                *c = color(vector(*c));
            }
        }
        Some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use crate::{baked_maps, normal_to_world};
    use fm_core::primitives::create_cylinder;
    use fm_core::{Face, FaceId, Mesh};
    use fm_scene::Object;
    use fm_scene::decal::{Decal, DecalGeom, DecalShape};
    use fm_scene::paint::{BevelCurve, Maps, PaintKind, PaintSpace, PatternKind, Rgba};
    use glam::{Mat4, Vec2};
    use std::f32::consts::FRAC_PI_2;
    use std::sync::Arc;

    /// A quad lying in y = 0, facing +Y, with these corners (x, z) and UVs.
    fn quad(m: &mut Mesh, at: [Vec2; 4], uvs: [Vec2; 4]) {
        let verts = at.map(|p| {
            let p = Vec3::new(p.x, 0.0, p.y);
            let known = m.vertices().find(|(_, q)| q.distance(p) < 1e-9);
            known.map(|(v, _)| v).unwrap_or_else(|| m.add_vertex(p))
        });
        m.add_face(Face {
            verts: verts.to_vec(),
            uvs: Some(uvs.to_vec()),
            smooth: false,
            paint: None,
        })
        .unwrap();
    }

    fn square(lo: Vec2, side: f32) -> [Vec2; 4] {
        // Counter-clockwise seen from above.
        [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]].map(|c| lo + Vec2::from(c) * side)
    }

    fn pbr(mut o: Object, resolution: u32) -> Object {
        fill_all(&mut o, GREY);
        o.state.paint.maps = Maps::Pbr;
        o.state.paint.resolution = resolution;
        o
    }

    /// Side of the plate in meters: 0.25 mm per texel at 256 px.
    const PLATE: f32 = 0.064;

    /// A plate that fills the texture: +X to the right of the image, -Z to its top.
    fn plate(resolution: u32) -> Object {
        let mut o = object_from(|m| {
            quad(
                m,
                square(Vec2::splat(-PLATE / 2.0), PLATE),
                square(Vec2::ZERO, 1.0),
            )
        });
        let f = root_mesh(&o).face_ids()[0];
        edit(&mut o, |m| {
            m.face_mut(f).unwrap().uvs = Some(square(Vec2::ZERO, 1.0).to_vec())
        });
        pbr(o, resolution)
    }

    fn edit(o: &mut Object, f: impl FnOnce(&mut Mesh)) {
        let mid = o.node(o.root()).mesh.unwrap();
        f(Arc::make_mut(o.state.meshes.get_mut(&mid).unwrap()));
        o.version += 1;
    }

    fn shape(geom: DecalGeom, height: f32, bevel: f32, bevel_curve: BevelCurve) -> DecalShape {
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
            bevel_curve,
            surface: Default::default(),
        }
    }

    /// Draw on the plane y = 0 of the space that `m` leads to: x right, y towards -Z.
    fn draw(o: &mut Object, m: Mat4, s: DecalShape) {
        o.state.paint.decals.push(Decal {
            name: "d".into(),
            mesh: o.node(o.root()).mesh.unwrap(),
            to_decal: Mat4::from_rotation_x(FRAC_PI_2) * m,
            mirrored: None,
            depth: 0.1,
            max_angle: 80.0,
            shapes: vec![s],
        });
        o.version += 1;
    }

    fn disc(r: f32) -> DecalGeom {
        DecalGeom::Ellipse {
            center: Vec2::ZERO,
            radii: Vec2::splat(r),
            rotation: 0.0,
        }
    }

    fn line(a: Vec2, b: Vec2, width: f32) -> DecalGeom {
        DecalGeom::Stroke {
            points: vec![a.extend(width * 0.5), b.extend(width * 0.5)],
        }
    }

    fn map(o: &Object) -> Arc<Texture> {
        baked_maps(o).normal.clone().expect("a normal map")
    }

    /// The normal that a viewer finds in the texel under local point `p` of the face `f`,
    /// with the tangents it reads in the file: the formulas of glTF, not those of the bake.
    fn seen(o: &Object, f: FaceId, p: Vec3) -> Vec3 {
        let stored = |_: FaceId, _: usize, uv: Option<Vec2>| uv.or(Some(Vec2::ZERO));
        let corners = triangle_corners(root_mesh(o), &stored, true);
        let inside = |t: &&[TriCorner]| {
            t[0].face == f && weights(t, p).iter().all(|w| (-1e-3..1.001).contains(w))
        };
        let tri = corners.chunks(3).find(inside).expect("a point of the face");
        let (mut n, mut t) = (Vec3::ZERO, Vec3::ZERO);
        for (c, w) in tri.iter().zip(weights(tri, p)) {
            n += c.normal * w;
            t += c.tangent.truncate() * w;
        }
        let (n, t) = (n.normalize(), t.normalize());
        let b = n.cross(t) * tri[0].tangent.w;
        let c = texel(o, &map(o), f, p).map(|v| v as f32 / 255.0 * 2.0 - 1.0);
        (t * c[0] + b * c[1] + n * c[2]).normalize()
    }

    #[track_caller]
    fn close(a: Vec3, b: Vec3, degrees: f32) {
        let d = a.angle_between(b).to_degrees();
        assert!(d <= degrees, "{a} and {b} are {d} degrees apart");
    }

    #[test]
    fn slopes_are_capped_at_75_degrees() {
        let lean = |slope| tilt(Vec3::Y, slope).angle_between(Vec3::Y).to_degrees();
        assert!((lean(Vec3::X) - 45.0).abs() < 1e-3);
        assert!((lean(Vec3::X * 3.0) - 71.565).abs() < 1e-2);
        assert!((lean(Vec3::X * 1e6) - 75.0).abs() < 1e-2);
        // Rising toward +X, the surface looks back to -X.
        assert!(tilt(Vec3::Y, Vec3::X).x < 0.0);
        assert_eq!(tilt(Vec3::Y, Vec3::X * f32::NAN), Vec3::Y);
        // Only the relief is capped: on a rounded normal it adds up.
        let rounded = Vec3::new(-1.0, 1.0, 0.0).normalize();
        assert!(tilt(rounded, Vec3::X * 1e6).angle_between(Vec3::Y) > 75f32.to_radians());
    }

    #[test]
    fn colors_decode_to_the_normal() {
        let f = Frame {
            t: Vec3::X,
            b: Vec3::NEG_Z,
            n: Vec3::Y,
        };
        assert_eq!(encode(&f, Vec3::Y), NEUTRAL);
        assert_eq!(encode(&f, Vec3::new(1e-6, 1.0, -1e-6).normalize()), NEUTRAL);
        assert_eq!(encode(&f, Vec3::X), [255, 128, 128, 255]);
        assert_eq!(encode(&f, Vec3::NEG_Z), [128, 255, 128, 255], "green is up");
        // Blue never goes under the surface.
        assert_eq!(
            encode(&f, Vec3::new(1.0, -0.5, 0.0).normalize()),
            [255, 128, 128, 255]
        );
        // Neither turned nor skewed frames change the normal.
        let skewed = Frame {
            t: Vec3::new(0.8, 0.0, 0.6),
            b: Vec3::new(0.3, 0.2, -0.9).normalize(),
            n: Vec3::new(0.1, 1.0, 0.0).normalize(),
        };
        for n in [Vec3::Y, Vec3::new(0.5, 0.7, 0.2), Vec3::new(-0.4, 0.6, 0.5)] {
            close(decode(&skewed, encode(&skewed, n.normalize())), n, 0.6);
        }
    }

    #[test]
    fn flat_paint_has_no_normal_map() {
        let none = |o: &Object| assert_eq!(baked_maps(o).normal, None);
        let mut o = pbr(cube(), 64);
        none(&o);
        // Neither has a drawing without height, nor a rounding with no edge to round.
        draw(
            &mut o,
            Mat4::IDENTITY,
            shape(disc(0.3), 0.0, 0.01, BevelCurve::Linear),
        );
        none(&o);
        let mut sheet = plate(64);
        sheet.state.paint.finish.edges.round = 0.01;
        none(&sheet);
        // Relief that no texel shows.
        draw(
            &mut sheet,
            Mat4::from_translation(Vec3::X),
            shape(disc(0.01), 0.01, 0.01, BevelCurve::Linear),
        );
        none(&sheet);
        // With color maps, whatever the relief.
        o.state.paint.finish.edges.round = 0.1;
        o.state.paint.maps = Maps::Color;
        o.version += 1;
        none(&o);
        o.state.paint.maps = Maps::Pbr;
        o.version += 1;
        map(&o);
    }

    #[test]
    fn a_linear_bevel_has_its_angle() {
        let mut o = plate(256);
        draw(
            &mut o,
            Mat4::IDENTITY,
            shape(disc(0.016), 0.003, 0.004, BevelCurve::Linear),
        );
        let f = root_mesh(&o).face_ids()[0];
        for a in 0..24 {
            let out = Vec3::new((a as f32 * 0.26).cos(), 0.0, (a as f32 * 0.26).sin());
            let n = seen(&o, f, out * 0.014);
            let lean = n.angle_between(Vec3::Y).to_degrees();
            assert!((lean - 36.87).abs() <= 1.0, "{lean} at {a}");
            close(n, out * 0.6 + Vec3::Y * 0.8, 1.5);
            close(seen(&o, f, out * 0.008), Vec3::Y, 0.5);
            close(seen(&o, f, out * 0.02), Vec3::Y, 0.5);
        }
        // Drawn in the space of the mesh, it does not depend on the size of the node.
        let before = map(&o);
        let root = o.root();
        o.node_mut(root).scale = Vec3::splat(10.0);
        o.version += 1;
        assert!(map(&o) == before);
    }

    #[test]
    fn a_dome_matches_a_sphere() {
        let r = 0.02;
        let mut o = plate(256);
        draw(
            &mut o,
            Mat4::IDENTITY,
            shape(disc(r), r, r, BevelCurve::CircOut),
        );
        let f = root_mesh(&o).face_ids()[0];
        let mut checked = 0;
        for i in 0..40 {
            for j in 0..40 {
                // Middles of texels.
                let p = (Vec2::new(i as f32, j as f32) * 4.0 + 48.5) * PLATE / 256.0 - PLATE / 2.0;
                if p.length() < r * 60f32.to_radians().sin() {
                    let up = (r * r - p.length_squared()).sqrt();
                    close(
                        seen(&o, f, Vec3::new(p.x, 0.0, p.y)),
                        Vec3::new(p.x, up, p.y),
                        3.0,
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 800, "{checked}");
    }

    #[test]
    fn relief_ignores_seams_and_island_turns() {
        // Two squares that share the edge x = 0, each on its own island of 100 px.
        let side = 0.025;
        let px = |p: Vec2| p / 256.0;
        for turn in 0..4 {
            for mirrored in [false, true] {
                let mut o = object_from(|m| {
                    quad(m, square(Vec2::new(-side, 0.0), side), [Vec2::ZERO; 4]);
                    quad(m, square(Vec2::ZERO, side), [Vec2::ZERO; 4]);
                });
                let ids = root_mesh(&o).face_ids();
                edit(&mut o, |m| {
                    let uvs = square(px(Vec2::splat(10.0)), 100.0 / 256.0);
                    m.face_mut(ids[0]).unwrap().uvs = Some(uvs.to_vec());
                    let mut uvs = square(px(Vec2::new(130.0, 20.0)), 100.0 / 256.0);
                    uvs.rotate_left(turn);
                    if mirrored {
                        uvs.swap(0, 2);
                    }
                    m.face_mut(ids[1]).unwrap().uvs = Some(uvs.to_vec());
                });
                let mut o = pbr(o, 256);
                // Oblique, across the seam at z = 12.5 mm; the bevel is 24 texels wide.
                let (at, along) = (Vec2::new(0.0, -side / 2.0), Vec2::new(0.5, 1.0));
                let groove = line(at - along, at + along, 0.016);
                draw(
                    &mut o,
                    Mat4::IDENTITY,
                    shape(groove, -0.002, 0.006, BevelCurve::Smoothstep),
                );
                let mut steepest = 0f32;
                for k in 2..100 {
                    // The middles of two texels on either side of the seam, which the groove
                    // goes through in the same way: one texel right is two up.
                    let px = side / 100.0;
                    let p = Vec3::new(-0.5, 0.0, k as f32 + 0.5) * px;
                    let q = p + Vec3::new(1.0, 0.0, -2.0) * px;
                    let (a, b) = (seen(&o, ids[0], p), seen(&o, ids[1], q));
                    close(a, b, 1.0);
                    steepest = steepest.max(a.angle_between(Vec3::Y).to_degrees());
                }
                assert!(steepest > 24.0, "{steepest}: no groove there");
            }
        }
    }

    #[test]
    fn raised_discs_look_raised() {
        let f = |o: &Object| root_mesh(o).face_ids()[0];
        for (height, side) in [(0.002, 1.0), (-0.002, -1.0)] {
            let mut o = plate(256);
            draw(
                &mut o,
                Mat4::IDENTITY,
                shape(disc(0.02), height, 0.004, BevelCurve::Smoothstep),
            );
            let (right, top) = (Vec3::X * 0.018, Vec3::NEG_Z * 0.018);
            assert!(seen(&o, f(&o), right).x * side > 0.3);
            assert!(seen(&o, f(&o), top).z * side < -0.3);
            // Red to the right and green to the top of the image.
            let t = map(&o);
            let c = texel(&o, &t, f(&o), right);
            assert!((c[0] as f32 - 128.0) * side > 30.0, "{c:?}");
            let c = texel(&o, &t, f(&o), top);
            assert!((c[1] as f32 - 128.0) * side > 30.0, "{c:?}");
        }
    }

    #[test]
    fn rounded_cube_edges_agree() {
        let mut o = pbr(cube(), 512);
        o.state.paint.finish.edges.round = 0.5;
        let faces = [Vec3::X, Vec3::Y, Vec3::Z].map(|n| (face_near(&o, n, n), n));
        for (f, n) in faces {
            for (g, m) in faces {
                if f == g {
                    continue;
                }
                let along = n.cross(m);
                for t in [-0.4, 0.0, 0.3] {
                    let edge = n + m + along * t;
                    close(seen(&o, f, edge), n + m, 2.0);
                    // Half way, the neighbor weighs half as much.
                    close(seen(&o, f, edge - m * 0.25), n + m * 0.5, 1.0);
                    close(seen(&o, f, edge - m * 0.52), n, 0.5);
                }
            }
            // All three at the corner.
            close(seen(&o, f, Vec3::ONE), Vec3::ONE, 2.0);
        }
        // The rounding follows the angle of the edge settings, not the strength of the wear.
        o.state.paint.finish.edges.angle = 91.0;
        o.version += 1;
        assert_eq!(baked_maps(&o).normal, None);
    }

    #[test]
    fn a_fold_inside_an_island_is_rounded_from_both_sides() {
        // A floor and a wall that rises from its edge z = 0, in one island. The fold is in the
        // middle of the row of texels 256.
        let row = |y: f32| 0.1 + (y * 0.4 * 512.0).round() / 512.0 + 0.5 / 512.0;
        let point = |p: [f32; 3]| {
            let uv = Vec2::new(0.1 + p[0] * 0.4, row(1.0 - p[1] + p[2]));
            (Vec3::from(p), uv)
        };
        let [far, near] = [[0., 0., 0.], [0., 0., 1.]].map(|p| [p, [1., p[1], p[2]]]);
        let up = [[0., 1., 0.], [1., 1., 0.]];
        let faces = [
            [far[0], near[0], near[1], far[1]],
            [up[0], far[0], far[1], up[1]],
        ];
        let mut o = object_from(|m| {
            let mut known: Vec<(Vec3, u32)> = Vec::new();
            for f in faces {
                let verts = f.map(|p| {
                    let p = Vec3::from(p);
                    let old = known.iter().find(|k| k.0 == p).map(|k| k.1);
                    old.unwrap_or_else(|| {
                        known.push((p, m.add_vertex(p)));
                        known.last().unwrap().1
                    })
                });
                m.add_face(Face {
                    verts: verts.to_vec(),
                    uvs: None,
                    smooth: false,
                    paint: None,
                })
                .unwrap();
            }
        });
        let ids = root_mesh(&o).face_ids();
        edit(&mut o, |m| {
            for (f, at) in ids.iter().zip(faces) {
                m.face_mut(*f).unwrap().uvs = Some(at.map(|p| point(p).1).to_vec());
            }
        });
        let mut o = pbr(o, 512);
        o.state.paint.finish.edges.round = 0.3;
        let half_way = Vec3::new(0.0, 1.0, 1.0);
        for x in [0.4, 0.5, 0.6] {
            // One texel is 5 mm: these are in the first rows that show one face only.
            let floor = |z| seen(&o, ids[0], Vec3::new(x, 0.0, z));
            let wall = |y| seen(&o, ids[1], Vec3::new(x, y, 0.0));
            close(floor(0.005), half_way, 2.0);
            close(wall(0.005), half_way, 2.0);
            close(floor(0.5), Vec3::Y, 0.5);
            // The row of the fold is right for one of them, not a mix of both.
            let off = |n: Vec3| n.angle_between(half_way).to_degrees();
            let (a, b) = (off(floor(0.001)), off(wall(0.001)));
            assert!(a.min(b) < 2.0, "{a} and {b}");
        }
    }

    #[test]
    fn relief_on_scaled_nodes_and_instances() {
        let stretched = Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0));
        let turned = Mat4::from_rotation_z(0.4) * Mat4::from_scale(Vec3::new(1.0, 0.7, 3.0));
        // A groove 3 mm deep whose walls are 4 mm wide, in world meters, across the plate.
        let along = Vec2::new(3f32.sqrt() * 0.5, 0.5);
        let out = Vec2::new(-along.y, along.x);
        let mut o = plate(512);
        let root = o.root();
        o.node_mut(root).set_from_matrix(stretched);
        let other = o.add_node("other", root).unwrap();
        o.node_mut(other).mesh = o.node(root).mesh;
        o.node_mut(other)
            .set_from_matrix(stretched.inverse() * turned);
        draw(
            &mut o,
            stretched,
            shape(
                line(along * -0.2, along * 0.2, 0.02),
                -0.003,
                0.004,
                BevelCurve::Linear,
            ),
        );
        let maps = baked_maps(&o);
        let f = root_mesh(&o).face_ids()[0];
        for side in [1.0, -1.0] {
            let out = out * side;
            // The same wall modeled in the mesh: a quad from its outline to its floor.
            let mut modeled = Mesh::new();
            let wall = [
                (-0.01, 0.01, 0.0),
                (0.01, 0.01, 0.0),
                (0.01, 0.006, 0.003),
                (-0.01, 0.006, 0.003),
            ];
            let verts = wall.map(|(t, d, down)| {
                let p = along * t + out * d;
                let world = Vec3::new(p.x, -down, -p.y);
                modeled.add_vertex(stretched.inverse().transform_point3(world))
            });
            let mut verts = verts.to_vec();
            if side > 0.0 {
                verts.reverse();
            }
            let id = modeled
                .add_face(Face {
                    verts,
                    uvs: None,
                    smooth: false,
                    paint: None,
                })
                .unwrap();
            let want = modeled.face_normal(modeled.face(id).unwrap());
            assert!(want.y > 0.0);
            for t in [-0.02, 0.0, 0.013] {
                let p = along * t + out * 0.008;
                let p = stretched
                    .inverse()
                    .transform_point3(Vec3::new(p.x, 0.0, -p.y));
                let n = seen(&o, f, p);
                // One map shows the groove right on both nodes.
                for world in [o.world_matrix(root), o.world_matrix(other)] {
                    close(normal_to_world(world, n), normal_to_world(world, want), 2.0);
                }
                let lean = normal_to_world(stretched, n).angle_between(Vec3::Y);
                assert!(
                    (lean.to_degrees() - 36.87).abs() < 2.0,
                    "as drawn, in meters"
                );
            }
        }
        assert_eq!(maps.normal.as_deref(), Some(&*map(&o)));
    }

    #[test]
    fn pattern_joints_keep_their_angle_on_scaled_nodes() {
        for space in [PaintSpace::World, PaintSpace::Local] {
            let mut o = plate(512);
            let root = o.root();
            o.node_mut(root).scale = Vec3::new(2.0, 1.0, 1.0);
            o.state.paint.ops[0].kind = PaintKind::Pattern {
                pattern: PatternKind::Tiles,
                size: Vec2::splat(0.03),
                gap: 0.002,
                gap_color: Rgba(GREY),
                colors: vec![Rgba(GREY)],
                grain: 0.0,
                offset: None,
                axis: Vec3::X,
                space,
                seed: 1,
            };
            let r = &mut o.state.paint.finish.relief;
            (r.joint, r.bevel, r.bevel_curve) = (0.003, 0.004, BevelCurve::Linear);
            let f = root_mesh(&o).face_ids()[0];
            let world = o.world_matrix(root);
            // Steepest along each axis, in the space of the pattern, where it is 3/4.
            let mut steepest = Vec2::ZERO;
            for k in 0..400 {
                let t = (k as f32 / 400.0 - 0.5) * 0.7 * PLATE;
                for (p, axis) in [(Vec3::X * t, 0), (Vec3::Z * t, 1)] {
                    let mut n = seen(&o, f, p + Vec3::new(0.0071, 0.0, 0.0083));
                    if space == PaintSpace::World {
                        n = normal_to_world(world, n);
                    }
                    let slope = [n.x / n.y, n.z / n.y][axis].abs();
                    steepest[axis] = steepest[axis].max(slope.atan().to_degrees());
                }
            }
            assert!(
                (steepest - 36.87).abs().max_element() < 1.5,
                "{space:?}: {steepest}"
            );
        }
    }

    #[test]
    fn smooth_cylinders_keep_their_shading() {
        let sides = 16;
        let mut o = object_from(|m| {
            create_cylinder(m, Mat4::IDENTITY, 0.5, 1.0, sides, true).unwrap();
            for f in m.face_ids() {
                let side = m.face_normal(m.face(f).unwrap()).y.abs() < 0.5;
                m.face_mut(f).unwrap().smooth = side;
            }
        });
        o = pbr(o, 1024);
        o.state.paint.finish.edges.round = 0.2;
        let m = root_mesh(&o);
        for (f, face) in m.faces().filter(|(_, f)| f.smooth) {
            let pts = m.face_points(face);
            let low: Vec<Vec3> = pts.iter().filter(|p| p.y < 0.0).copied().collect();
            for t in [0.1, 0.5, 0.8] {
                let foot = low[0].lerp(low[1], t).with_y(0.0);
                let radial = |p: Vec3| p.with_y(0.0).normalize();
                let shading = radial(low[0]).lerp(radial(low[1]), t);
                for y in [-0.29, 0.0, 0.25] {
                    close(seen(&o, f, foot + Vec3::Y * y), shading, 1.0);
                }
                // Around the rim, half way to the cap.
                close(
                    seen(&o, f, foot + Vec3::Y * 0.499),
                    shading.normalize() + Vec3::Y,
                    2.0,
                );
            }
            // The cap agrees, where two of its edges meet too.
            let cap = face_near(&o, Vec3::Y, Vec3::Y);
            let corner = low[0].with_y(0.0);
            let want = corner.normalize() + Vec3::Y;
            close(seen(&o, f, corner * 0.999 + Vec3::Y * 0.499), want, 2.0);
            close(seen(&o, cap, corner * 0.995 + Vec3::Y * 0.5), want, 2.0);
        }
    }

    #[test]
    fn faces_without_uvs_stay_neutral_and_shift_nothing() {
        let mut o = pbr(cube(), 512);
        o.state.paint.finish.edges.round = 0.5;
        let bare = root_mesh(&o).face_ids()[0];
        edit(&mut o, |m| m.face_mut(bare).unwrap().uvs = None);
        assert_eq!(map(&o).rgba[0], NEUTRAL);
        let m = root_mesh(&o);
        for (f, face) in m.faces().filter(|(f, _)| *f != bare) {
            let n = m.face_normal(face);
            close(seen(&o, f, n), n, 0.5);
            let side = n.any_orthonormal_vector();
            close(seen(&o, f, n + side), n + side, 2.0);
        }
    }

    #[test]
    fn margins_hold_unit_normals() {
        let mut o = pbr(cube(), 256);
        o.state.paint.finish.edges.round = 0.6;
        o.state.paint.padding = 6;
        let t = map(&o);
        for (i, c) in t.rgba.iter().enumerate() {
            let v = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 127.5 - 1.0;
            assert!((v.length() - 1.0).abs() < 0.02, "{c:?} at {i}");
        }
    }

    #[test]
    fn relief_goes_across_the_facets_of_a_smooth_cylinder() {
        // A band that stands 2 cm out of a cylinder of 24 facets, drawn on its front.
        let mut o = object_from(|m| {
            create_cylinder(m, Mat4::IDENTITY, 0.5, 1.0, 24, false).unwrap();
            for f in m.face_ids() {
                m.face_mut(f).unwrap().smooth = true;
            }
        });
        o = pbr(o, 1024);
        let to_front = Mat4::from_rotation_x(-FRAC_PI_2) * Mat4::from_translation(-Vec3::Z * 0.5);
        draw(
            &mut o,
            to_front,
            shape(
                line(Vec2::new(-0.4, 0.0), Vec2::new(0.4, 0.0), 0.2),
                0.02,
                0.04,
                BevelCurve::Linear,
            ),
        );
        let m = root_mesh(&o);
        let mut checked = 0;
        for (f, face) in m.faces() {
            let (c, n) = (m.face_centroid(face), m.face_normal(face));
            if n.z < 0.97 {
                continue;
            }
            let side = n.cross(Vec3::Y);
            for t in [-0.06, 0.0, 0.05] {
                // On the upper bevel, 26.6 degrees away from the round shading.
                let p = c + side * t + Vec3::Y * 0.08;
                let shading = p.with_y(0.0).normalize();
                close(seen(&o, f, p), shading * 2.0 + Vec3::Y, 1.5);
                close(seen(&o, f, c + side * t), shading, 1.0);
                checked += 1;
            }
        }
        assert!(checked >= 6, "{checked}");
    }
}
