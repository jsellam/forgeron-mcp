//! What a normal map cannot show right: relief finer than its texels, and nodes whose scale
//! changes how viewers read it. All of it is read from the paint and the mesh: nothing is baked.

use crate::decal::{self, Placed};
use crate::edges::FaceEdges;
use crate::relief::{bevel_width, has_relief, space};
use crate::{Evaluator, texel_size, uv_area};
use fm_core::{Face, Mesh};
use fm_scene::decal::{DecalGeom, ImageMode};
use fm_scene::paint::{Finish, Maps, PaintKind, PaintMode, PaintSpace, PatternKind};
use fm_scene::{MeshId, Object};
use glam::{DMat3, Mat3, Mat4, Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet};

/// Under this many texels, a line or a joint is too thin to show.
const MIN_LINE: f32 = 3.0;
/// The same for the slope of a bevel, or for a rounded edge.
const MIN_BEVEL: f32 = 2.0;
/// The same for a pixel of a height map: under one texel, the image has details that are lost.
const MIN_PIXEL: f32 = 1.0;
/// The largest texture there is.
const MAX_RESOLUTION: u32 = 4096;
/// Largest over smallest scale of a node from which its relief looks wrong.
const MAX_STRETCH: f64 = 1.05;
/// The largest weight that pack_uvs takes.
const MAX_WEIGHT: f32 = 20.0;
/// Share of the texture that a new packing fills for sure, or almost: two squares of different
/// sizes fill half of it.
const FILLED: f32 = 0.5;

/// What a drawing has too thin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawnPart {
    Line,
    Ellipse,
    /// A black and white image where it is the thickest, or the pixels of a height map.
    Image,
    Bevel,
}

/// Relief too small for the texture.
#[derive(Debug, Clone, PartialEq)]
pub struct FineRelief {
    /// The first node that uses the mesh: instances share their texels.
    pub node: String,
    /// What is too small, such as "joint of bricks" or "line in drawing 'logo'".
    pub what: String,
    /// Its width where texels are the largest.
    pub texels: f32,
    /// The smallest resolution that is enough, 0 when even the largest is not.
    pub resolution: u32,
    /// The weight in pack_uvs that is enough without a larger texture (at 4096 when
    /// `resolution` is 0). `None` when no weight is, as for the only mesh of an object.
    pub weight: Option<u32>,
    /// The drawing it belongs to, and which part of it.
    pub drawing: Option<(String, DrawnPart)>,
}

/// What the normal map of an object cannot show right. Empty when it has none.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReliefIssues {
    /// Once per node and thing, the finest first.
    pub fine: Vec<FineRelief>,
    /// Nodes with relief and a negative scale: viewers do not agree on what they show.
    pub mirrored: Vec<String>,
    /// Nodes with relief and a world scale that is not the same in every direction: viewers
    /// keep tangents at unit length, so slopes look too steep or too flat.
    pub stretched: Vec<String>,
}

/// Look for relief (rounded edges included) that the maps of `o` cannot show right.
pub fn relief_issues(o: &Object) -> ReliefIssues {
    let mut out = ReliefIssues::default();
    let paint = &o.state.paint;
    if paint.maps != Maps::Pbr || paint.mode != PaintMode::Texture {
        return out;
    }
    for (mid, mesh) in &o.state.meshes {
        let Some(thin) = scan(o, *mid, mesh, None) else {
            continue;
        };
        out.fine.extend(fine(o, *mid, thin));
        for n in o.mesh_users(*mid) {
            let m = Mat3::from_mat4(o.world_matrix(n));
            if m.determinant() < 0.0 {
                out.mirrored.push(o.node_name(n).to_string());
            }
            if is_uneven(m) {
                out.stretched.push(o.node_name(n).to_string());
            }
        }
    }
    // Stable, so equals stay in the order of the scene.
    out.fine.sort_by(|a, b| a.texels.total_cmp(&b.texels));
    out
}

/// The `fine` part of [`relief_issues`] for these faces of a mesh, with the drawings that reach
/// them: what an edit of these faces has to answer for.
pub fn fine_relief_on(o: &Object, mid: MeshId, faces: &BTreeSet<u32>) -> Vec<FineRelief> {
    let paint = &o.state.paint;
    if paint.maps != Maps::Pbr || paint.mode != PaintMode::Texture {
        return Vec::new();
    }
    let thin = scan(o, mid, &o.state.meshes[&mid], Some(faces));
    let mut out: Vec<_> = fine(o, mid, thin.unwrap_or_default()).collect();
    out.sort_by(|a, b| a.texels.total_cmp(&b.texels));
    out
}

/// What was found on the mesh `mid`, with what makes it visible.
fn fine(
    o: &Object,
    mid: MeshId,
    thin: BTreeMap<String, Worst>,
) -> impl Iterator<Item = FineRelief> + '_ {
    let now = o.state.paint.resolution;
    let first = o.mesh_users(mid).first().copied();
    let found = first.map(|n| thin.into_iter().map(move |t| (n, t)));
    found.into_iter().flatten().map(move |(node, (what, t))| {
        let resolution = resolution(now, t.texels, t.enough);
        let at = match resolution {
            0 => MAX_RESOLUTION / now.max(1),
            _ => 1,
        };
        FineRelief {
            node: o.node_name(node).to_string(),
            what,
            texels: t.texels,
            resolution,
            weight: weight(o, mid, t.density, t.enough / (t.texels * at as f32)),
            drawing: t.drawing,
        }
    })
}

/// The resolution where something of `texels` texels at `res` has `enough` of them, or 0.
fn resolution(mut res: u32, mut texels: f32, enough: f32) -> u32 {
    while texels < enough {
        if res >= MAX_RESOLUTION {
            return 0;
        }
        (res, texels) = (res * 2, texels * 2.0);
    }
    res
}

/// The weight in pack_uvs that gives `mid` `missing` times the texels per meter of a face with
/// now `density` (UV area over local area). `None` when it would leave nothing to the other meshes, or when there are none.
fn weight(o: &Object, mid: MeshId, density: f32, missing: f32) -> Option<u32> {
    // Area of the faces with UVs, at the scale that pack_uvs gives each mesh, and that scale.
    let areas = |id: MeshId| {
        let mesh = &o.state.meshes[&id];
        let faces = mesh.faces().filter(|(_, f)| f.uvs.is_some());
        let surface: f32 = faces.map(|(_, f)| mesh.face_area(f)).sum();
        let scale = o.mesh_users(id).first().map_or(1.0, |n| {
            Mat3::from_mat4(o.world_matrix(*n)).determinant().abs()
        });
        let scale = scale.powf(2.0 / 3.0);
        (surface * scale, scale)
    };
    let (ours, scale) = areas(mid);
    let others = o.state.meshes.keys().filter(|id| **id != mid);
    let others: f32 = others.map(|id| areas(*id).0).sum();
    if others <= 0.0 {
        return None;
    }
    // Weight w gives a density of w^2 * FILLED / (w^2 * ours + others).
    let wanted = density / scale * missing.powi(2);
    let left = FILLED - wanted * ours;
    let w = (wanted * others / left).sqrt().ceil();
    (left > 0.0 && w <= MAX_WEIGHT).then_some(w as u32)
}

/// Whether `m` scales by more in one direction than in another, along any axis: a shear does.
pub fn is_uneven(m: Mat3) -> bool {
    // The squared scales are the eigenvalues of m^T m, a symmetric matrix: here by the
    // trigonometric solution of its characteristic polynomial.
    let a = m.as_dmat3().transpose() * m.as_dmat3();
    let mean = (a.x_axis.x + a.y_axis.y + a.z_axis.z) / 3.0;
    let b = a - DMat3::from_diagonal(glam::DVec3::splat(mean));
    let spread =
        (b.x_axis.length_squared() + b.y_axis.length_squared() + b.z_axis.length_squared()) / 6.0;
    let spread = spread.sqrt();
    if spread <= mean * 1e-9 {
        return false;
    }
    let turn = ((b * (1.0 / spread)).determinant() / 2.0).clamp(-1.0, 1.0);
    let third = turn.acos() / 3.0;
    let largest = mean + 2.0 * spread * third.cos();
    let smallest = mean + 2.0 * spread * (third + std::f64::consts::TAU / 3.0).cos();
    largest > MAX_STRETCH * MAX_STRETCH * smallest
}

/// Something too thin, where it is the worst.
struct Worst {
    texels: f32,
    enough: f32,
    /// UV area over local area of the face there.
    density: f32,
    drawing: Option<(String, DrawnPart)>,
}

/// What is too thin, by name.
#[derive(Default)]
struct Thin {
    found: BTreeMap<String, Worst>,
    /// Of the face being checked, as in [`Worst`].
    density: f32,
}

impl Thin {
    fn check(&mut self, what: &str, width: f32, texel: f32, enough: f32) {
        self.check_part(what, width, texel, enough, None);
    }

    /// The same for a part of the drawing `of`.
    fn check_part(
        &mut self,
        what: &str,
        width: f32,
        texel: f32,
        enough: f32,
        of: Option<(&str, DrawnPart)>,
    ) {
        let texels = width / texel;
        // Sizes that overflow are not thin.
        if texels.is_nan() || texels >= enough {
            return;
        }
        let density = self.density;
        match self.found.get_mut(what) {
            Some(w) if w.texels <= texels => {}
            Some(w) => (w.texels, w.density) = (texels, density),
            None => {
                let drawing = of.map(|(name, part)| (name.to_string(), part));
                let worst = Worst {
                    texels,
                    enough,
                    density,
                    drawing,
                };
                self.found.insert(what.to_string(), worst);
            }
        }
    }
}

/// A shape with relief, where one placement of its drawing puts it.
struct Mark {
    lo: Vec2,
    hi: Vec2,
    /// Its name, its width and the texels it needs, for shapes that can be thin all along.
    line: Option<(String, DrawnPart, f32, f32)>,
    /// Infinite when there is none to see.
    bevel: f32,
}

/// One placement of a drawing with relief.
struct Drawing<'a> {
    placed: Placed<'a>,
    marks: Vec<Mark>,
    /// Name of its bevels.
    bevel: String,
}

impl<'a> Drawing<'a> {
    fn new(placed: Placed<'a>) -> Option<Drawing<'a>> {
        let name = &placed.decal.name;
        let shapes = placed.decal.shapes.iter().enumerate();
        let marks = shapes.filter(|(_, s)| s.height != 0.0).map(|(i, s)| {
            let (lo, hi) = placed.shape_bounds(i);
            let image = placed.image(i);
            let line = match &s.geom {
                DecalGeom::Stroke { points } => {
                    let half = points.iter().map(|p| p.z).fold(0.0, f32::max);
                    let what = format!("line in drawing '{name}'");
                    Some((what, DrawnPart::Line, half * 2.0, MIN_LINE))
                }
                DecalGeom::Ellipse { radii, .. } => Some((
                    format!("ellipse in drawing '{name}'"),
                    DrawnPart::Ellipse,
                    radii.min_element() * 2.0,
                    MIN_LINE,
                )),
                DecalGeom::Image { mode, .. } => image.and_then(|image| {
                    let (what, width, enough) = match mode {
                        ImageMode::Mask => ("image", image.thickness(), MIN_LINE),
                        ImageMode::Height => ("pixels of image", image.detail(), MIN_PIXEL),
                    };
                    // An empty mask is not a thin one.
                    let what = format!("{what} in drawing '{name}'");
                    (width > 0.0).then_some((what, DrawnPart::Image, width, enough))
                }),
                DecalGeom::Polygon { .. } => None,
            };
            // The bevel of a height map only shows where its border is not at mid-grey.
            let fades = image.is_none_or(|i| i.heights().is_none_or(|h| h.has_edge()));
            Mark {
                lo,
                hi,
                line,
                bevel: if fades {
                    bevel_width(s.bevel, s.height)
                } else {
                    f32::INFINITY
                },
            }
        });
        let marks: Vec<Mark> = marks.collect();
        (!marks.is_empty()).then(|| Drawing {
            bevel: format!("bevel in drawing '{name}'"),
            marks,
            placed,
        })
    }

    /// Check the shapes that reach a face. Returns whether there is any.
    fn check(&self, thin: &mut Thin, mesh: &Mesh, face: &Face, normal: Vec3, res: u32) -> bool {
        let d = &self.placed;
        if d.facing(normal).is_none() {
            return false;
        }
        let local = mesh.face_points(face);
        let points: Vec<Vec3> = local
            .iter()
            .map(|p| d.to_decal.transform_point3(*p))
            .collect();
        let depth = d.decal.depth;
        if points.iter().all(|p| p.z > depth) || points.iter().all(|p| p.z < -depth) {
            return false;
        }
        let Some(texel) = texel_size(mesh, face, d.to_decal, res) else {
            return false;
        };
        let triangles = fm_core::triangulate::triangulate(&local);
        let mut any = false;
        for m in &self.marks {
            let mut triangles = triangles.iter().map(|t| t.map(|i| points[i].truncate()));
            if triangles.any(|t| overlap(t, m.lo, m.hi)) {
                any = true;
                let name = d.decal.name.as_str();
                if let Some((what, part, width, enough)) = &m.line {
                    thin.check_part(what, *width, texel, *enough, Some((name, *part)));
                }
                let bevel = Some((name, DrawnPart::Bevel));
                thin.check_part(&self.bevel, m.bevel, texel, MIN_BEVEL, bevel);
            }
        }
        any
    }
}

/// Whether a triangle and the box from `lo` to `hi` have a part in common.
pub(crate) fn overlap(t: [Vec2; 3], lo: Vec2, hi: Vec2) -> bool {
    if lo.cmpge(hi).any() {
        return false;
    }
    // Two convex shapes are apart when a line along a side of one of them separates them.
    let corners = [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)];
    let apart = |across: Vec2| {
        let range = |points: &[Vec2]| {
            let along = points.iter().map(|p| p.dot(across));
            along.fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| {
                (a.min(v), b.max(v))
            })
        };
        let ((a, b), (c, d)) = (range(&t), range(&corners));
        b <= c || d <= a
    };
    let sides = [t[1] - t[0], t[2] - t[1], t[0] - t[2]];
    !apart(Vec2::X) && !apart(Vec2::Y) && !sides.iter().any(|s| apart(s.perp()))
}

/// The names of the joints of a pattern, and of their bevels.
fn joint_names(p: PatternKind) -> (&'static str, &'static str) {
    match p {
        PatternKind::Bricks => ("joint of bricks", "bevel of bricks"),
        PatternKind::Tiles => ("joint of tiles", "bevel of tiles"),
        PatternKind::Planks => ("joint of planks", "bevel of planks"),
        PatternKind::Cells => ("joint of cells", "bevel of cells"),
    }
}

/// What is too thin on a mesh, or only on some of its faces. `None` when the normal map shows
/// nothing there.
fn scan(
    o: &Object,
    mid: MeshId,
    mesh: &Mesh,
    only: Option<&BTreeSet<u32>>,
) -> Option<BTreeMap<String, Worst>> {
    let paint = &o.state.paint;
    let res = paint.resolution;
    let ev = Evaluator::new(o, mid);
    let ops = paint.ops.iter();
    let ops: Vec<(&PaintKind, Finish)> = ops
        .map(|op| (&op.kind, paint.finish.resolve(&op.finish)))
        .collect();
    let decals = paint.decals.iter().filter(|d| d.mesh == mid);
    let drawings: Vec<Drawing> = decals
        .flat_map(|d| decal::placements(o, d))
        .filter_map(Drawing::new)
        .collect();
    let mut edges = None;
    let (mut any, mut thin) = (false, Thin::default());
    let asked = |id: &u32| only.is_none_or(|only| only.contains(id));
    for (id, face) in mesh.faces().filter(|(id, f)| f.uvs.is_some() && asked(id)) {
        let texel = |m| texel_size(mesh, face, m, res);
        thin.density = face.uvs.as_deref().map_or(0.0, uv_area) / mesh.face_area(face);
        if let Some((kind, f)) = face.paint.and_then(|i| ops.get(i as usize)) {
            if has_relief(kind, &f.relief) {
                any |= texel(Mat4::IDENTITY).is_some();
            }
            let joint = f.relief.joint;
            // Without a joint, a bevel only fades the grain: there is no line to see.
            if let PaintKind::Pattern { pattern, gap, .. } = kind
                && joint != 0.0
                && let Some(texel) = texel(match space(kind) {
                    PaintSpace::Local => Mat4::IDENTITY,
                    PaintSpace::World => ev.world(face.paint),
                })
            {
                let (line, bevel) = joint_names(*pattern);
                // Without a gap, the joint is as wide as its two bevels.
                if *gap > 0.0 {
                    thin.check(line, *gap, texel, MIN_LINE);
                }
                thin.check(bevel, bevel_width(f.relief.bevel, joint), texel, MIN_BEVEL);
            }
            let round = f.edges.round;
            if round > 0.0 {
                let edges = edges.get_or_insert_with(|| FaceEdges::new(mesh));
                if edges.of(id).iter().any(|e| e.rounds(f.edges.angle))
                    && let Some(texel) = texel(ev.world(face.paint))
                {
                    any = true;
                    thin.check("rounded edges", round, texel, MIN_BEVEL);
                }
            }
        }
        if !drawings.is_empty() {
            let normal = mesh.face_normal(face);
            for d in &drawings {
                any |= d.check(&mut thin, mesh, face, normal, res);
            }
        }
    }
    any.then_some(thin.found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use fm_core::primitives::create_plane;
    use fm_scene::decal::{Decal, DecalShape};
    use fm_scene::paint::Rgba;
    use glam::Quat;
    use std::sync::Arc;

    /// The 2 m cube with PBR maps, and the size of its texels.
    fn pbr_cube() -> (Object, f32) {
        let mut o = cube();
        o.state.paint.maps = Maps::Pbr;
        o.state.paint.resolution = 256;
        let (_, face) = root_mesh(&o).faces().next().unwrap();
        let texel = texel_size(root_mesh(&o), face, Mat4::IDENTITY, 256).unwrap();
        (o, texel)
    }

    fn line(width: f32) -> DecalGeom {
        let half = width * 0.5;
        // It gets thinner to one end, but its bevels have room at the other.
        DecalGeom::Stroke {
            points: vec![Vec3::new(-0.3, 0.0, half * 0.1), Vec3::new(0.3, 0.0, half)],
        }
    }

    fn ellipse(radii: [f32; 2]) -> DecalGeom {
        DecalGeom::Ellipse {
            center: Vec2::ZERO,
            radii: radii.into(),
            rotation: 0.4,
        }
    }

    fn square(side: f32) -> DecalGeom {
        DecalGeom::Polygon {
            points: vec![
                Vec2::ZERO,
                Vec2::X * side,
                Vec2::splat(side),
                Vec2::Y * side,
            ],
        }
    }

    /// Draw "logo" on the top of the cube, moved by `at`: x right, y towards -Z.
    fn draw(o: &mut Object, at: Vec2, geom: DecalGeom, bevel: f32) {
        let turn = Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2);
        o.state.paint.decals = vec![Decal {
            name: "logo".into(),
            mesh: o.node(o.root()).mesh.unwrap(),
            to_decal: Mat4::from_translation(-at.extend(0.0))
                * turn
                * Mat4::from_translation(-Vec3::Y),
            mirrored: None,
            depth: 0.1,
            max_angle: 80.0,
            shapes: vec![DecalShape {
                id: None,
                geom,
                fill: None,
                opacity: 1.0,
                softness: 0.0,
                clip: None,
                flip: true,
                height: -0.01,
                bevel,
                bevel_curve: Default::default(),
                surface: Default::default(),
            }],
        }];
    }

    /// The things too fine, with their size and the resolution they need.
    fn fine(o: &Object) -> Vec<(String, f32, u32)> {
        let list = relief_issues(o).fine.into_iter();
        list.map(|f| (f.what, f.texels, f.resolution)).collect()
    }

    #[track_caller]
    fn only(o: &Object, what: &str, texels: f32, resolution: u32) {
        let got = fine(o);
        assert_eq!(got.len(), 1, "{got:?}");
        let (w, t, r) = &got[0];
        assert_eq!((w.as_str(), *r), (what, resolution));
        assert!((t - texels).abs() < 0.01, "{t}, not {texels}");
    }

    #[test]
    fn the_width_of_each_thing_is_measured() {
        let (mut o, t) = pbr_cube();
        let wide = 20.0 * t;
        for (geom, bevel, found) in [
            (line(2.9 * t), wide, Some(("line in drawing 'logo'", 2.9))),
            (line(3.1 * t), wide, None),
            (
                ellipse([wide, 1.4 * t]),
                wide,
                Some(("ellipse in drawing 'logo'", 2.8)),
            ),
            (ellipse([wide, 1.6 * t]), wide, None),
            // A polygon has no width of its own.
            (square(t), wide, None),
            (
                square(wide),
                1.9 * t,
                Some(("bevel in drawing 'logo'", 1.9)),
            ),
            (square(wide), 2.1 * t, None),
            // Left at 0, as wide as the shape is deep: 1 cm.
            (
                square(wide),
                0.0,
                Some(("bevel in drawing 'logo'", 0.01 / t)),
            ),
        ] {
            draw(&mut o, Vec2::ZERO, geom, bevel);
            match found {
                Some((what, texels)) if texels < 1.0 => only(&o, what, texels, 2048),
                Some((what, texels)) => only(&o, what, texels, 512),
                None => assert_eq!(fine(&o), [], "{bevel}"),
            }
        }
        // A flat shape is not relief.
        draw(&mut o, Vec2::ZERO, line(t), t);
        o.state.paint.decals[0].shapes[0].height = 0.0;
        assert_eq!(relief_issues(&o), ReliefIssues::default());
    }

    fn bricks(o: &mut Object, gap: f32, space: PaintSpace) {
        o.state.paint.ops[0].kind = PaintKind::Pattern {
            pattern: PatternKind::Bricks,
            size: Vec2::new(0.4, 0.2),
            gap,
            gap_color: Rgba(GREY),
            colors: vec![Rgba(GREY)],
            grain: 0.0,
            offset: None,
            axis: Vec3::X,
            space,
            seed: 0,
        };
    }

    #[test]
    fn joints_and_rounded_edges_are_measured() {
        let (mut o, t) = pbr_cube();
        bricks(&mut o, 2.5 * t, PaintSpace::Local);
        assert_eq!(fine(&o), []);
        // Grain alone has no joint, however thin its fade.
        o.state.paint.finish.relief.grain = 0.001;
        assert_eq!(fine(&o), []);
        o.state.paint.finish.relief.joint = 0.01;
        o.state.paint.finish.relief.bevel = 5.0 * t;
        only(&o, "joint of bricks", 2.5, 512);
        o.state.paint.finish.relief.bevel = 0.6 * t;
        let names: Vec<String> = fine(&o).into_iter().map(|f| f.0).collect();
        assert_eq!(names, ["bevel of bricks", "joint of bricks"]);
        // Without a gap there are only the bevels.
        bricks(&mut o, 0.0, PaintSpace::Local);
        only(&o, "bevel of bricks", 0.6, 1024);

        // In the world, a pattern keeps its size when the node grows.
        o.state.paint.finish.relief.bevel = 5.0 * t;
        let root = o.root();
        o.node_mut(root).scale = Vec3::splat(2.0);
        bricks(&mut o, 5.0 * t, PaintSpace::Local);
        assert_eq!(fine(&o), []);
        bricks(&mut o, 5.0 * t, PaintSpace::World);
        only(&o, "joint of bricks", 2.5, 512);

        let (mut o, t) = pbr_cube();
        o.state.paint.finish.edges.round = 1.5 * t;
        only(&o, "rounded edges", 1.5, 512);
        o.state.paint.finish.edges.round = 2.5 * t;
        assert_eq!(fine(&o), []);
    }

    #[test]
    fn the_worst_of_many_faces_is_reported_once() {
        let mut o = object_from(|m| {
            _ = create_plane(m, Mat4::IDENTITY, [2.0, 1.0], [20, 10]).unwrap();
        });
        fill_all(&mut o, GREY);
        o.state.paint.maps = Maps::Pbr;
        o.state.paint.finish.relief.joint = 0.01;
        o.state.paint.finish.relief.bevel = 1.0;
        let mesh = root_mesh(&o);
        assert_eq!(mesh.face_count(), 200);
        let ids = mesh.face_ids();
        let t = texel_size(mesh, mesh.face(ids[0]).unwrap(), Mat4::IDENTITY, 512).unwrap();
        bricks(&mut o, 2.8 * t, PaintSpace::Local);
        only(&o, "joint of bricks", 2.8, 1024);
        // One face with half the texels, in each direction.
        let mid = o.node(o.root()).mesh.unwrap();
        let mesh = Arc::make_mut(o.state.meshes.get_mut(&mid).unwrap());
        for uv in mesh.face_mut(ids[77]).unwrap().uvs.as_mut().unwrap() {
            *uv *= 0.5;
        }
        only(&o, "joint of bricks", 1.4, 2048);
    }

    #[test]
    fn the_resolution_found_is_enough() {
        let (mut o, t) = pbr_cube();
        for (texels, want) in [(2.0, 512), (1.5, 512), (1.4, 1024), (0.2, 4096), (0.18, 0)] {
            o.state.paint.resolution = 256;
            draw(&mut o, Vec2::ZERO, line(texels * t), 1.0);
            only(&o, "line in drawing 'logo'", texels, want);
            if want > 0 {
                o.state.paint.resolution = want;
                assert_eq!(fine(&o), []);
                o.state.paint.resolution = want / 2;
                assert_eq!(fine(&o)[0].2, want);
            }
        }
    }

    #[test]
    fn a_weight_is_only_suggested_when_other_nodes_can_give_texels() {
        let (mut o, t) = pbr_cube();
        draw(&mut o, Vec2::ZERO, line(1.5 * t), t);
        let of = |o: &Object| relief_issues(o).fine;
        // The thinnest first, each with the drawing it belongs to.
        let parts: Vec<_> = of(&o).into_iter().map(|f| f.drawing.unwrap()).collect();
        let logo = |part| ("logo".to_string(), part);
        assert_eq!(parts, [logo(DrawnPart::Bevel), logo(DrawnPart::Line)]);
        assert!(of(&o).iter().all(|f| f.weight.is_none()));
        // An instance has the same texels: there is still one mesh.
        let (root, mesh) = (o.root(), o.node(o.root()).mesh);
        let twin = o.add_node("twin", root).unwrap();
        o.node_mut(twin).mesh = mesh;
        assert!(of(&o).iter().all(|f| f.weight.is_none()));
        // Another mesh gives a part of its own. A line that lacks too much would need all of
        // the texture. Here each face had the whole texture: give it a fifth, on each side.
        let mesh = Arc::make_mut(o.state.meshes.get_mut(&mesh.unwrap()).unwrap());
        for f in mesh.face_ids() {
            let uvs = mesh.face_mut(f).unwrap().uvs.as_mut().unwrap();
            uvs.iter_mut().for_each(|uv| *uv *= 0.2);
        }
        let t = t * 5.0;
        o.make_unique(twin).unwrap();
        o.node_mut(twin).scale = Vec3::splat(3.0);
        let weight = |o: &mut Object, width: f32| {
            draw(o, Vec2::ZERO, line(width * t), 1.0);
            of(o)[0].weight
        };
        let (near, far) = (weight(&mut o, 2.9), weight(&mut o, 0.01));
        assert!(near.is_some_and(|w| (1..=20).contains(&w)), "{near:?}");
        assert_eq!(far, None);
        assert!(weight(&mut o, 2.0) >= near);
    }

    #[test]
    fn only_relief_that_reaches_a_face_counts() {
        let (mut o, t) = pbr_cube();
        let root = o.root();
        o.node_mut(root).scale = Vec3::new(-1.0, 2.0, 1.0);
        let found = |o: &Object| {
            let i = relief_issues(o);
            assert_eq!(i.mirrored, i.stretched);
            assert_eq!(i.fine.is_empty(), i.mirrored.is_empty(), "{i:?}");
            !i.mirrored.is_empty()
        };
        assert!(!found(&o));
        for (at, reached) in [([0.0, 0.0], true), ([0.95, 0.0], true), ([1.5, 0.0], false)] {
            draw(&mut o, at.into(), line(t), 1.0);
            assert_eq!(found(&o), reached, "{at:?}");
        }
        // Too far above, and drawn from below.
        draw(&mut o, Vec2::ZERO, line(t), 1.0);
        let good = o.state.paint.decals[0].to_decal;
        o.state.paint.decals[0].to_decal = Mat4::from_translation(Vec3::Z) * good;
        assert!(!found(&o));
        o.state.paint.decals[0].to_decal = Mat4::from_rotation_x(std::f32::consts::PI) * good;
        assert!(!found(&o));
        // The copy of a drawing that misses.
        draw(&mut o, Vec2::X * 1.5, line(t), 1.0);
        let d = &mut o.state.paint.decals[0];
        d.mirrored = Some(Mat4::from_translation(Vec3::X * 1.5) * d.to_decal);
        assert!(found(&o));
        // Clipped away.
        let mut o = pbr_cube().0;
        draw(&mut o, Vec2::ZERO, line(t), 1.0);
        let shapes = &mut o.state.paint.decals[0].shapes;
        let mut clip = shapes[0].clone();
        clip.height = 0.0;
        clip.geom = DecalGeom::Ellipse {
            center: Vec2::Y,
            radii: Vec2::splat(0.1),
            rotation: 0.0,
        };
        shapes[0].clip = Some(0);
        shapes.insert(0, clip);
        assert_eq!(relief_issues(&o), ReliefIssues::default());
    }

    #[test]
    fn a_box_beside_a_triangle_does_not_touch_it() {
        let t = [Vec2::ZERO, Vec2::X, Vec2::Y];
        let at = |x: f32, y: f32| overlap(t, Vec2::new(x, y), Vec2::new(x + 0.2, y + 0.2));
        assert!(at(0.1, 0.1) && at(0.4, 0.4) && at(-0.1, 0.5));
        // In its bounds, but beyond its long side.
        assert!(!at(0.7, 0.7) && !at(-0.3, 0.5));
        assert!(overlap(t, Vec2::splat(-9.0), Vec2::splat(9.0)));
    }

    #[test]
    fn objects_without_uvs_or_pbr_maps_have_nothing_to_report() {
        let (mut o, t) = pbr_cube();
        let root = o.root();
        o.node_mut(root).scale = Vec3::new(-1.0, 2.0, 1.0);
        draw(&mut o, Vec2::ZERO, line(t), t);
        o.state.paint.finish.edges.round = t;
        assert_eq!(relief_issues(&o).fine.len(), 3);
        let mut color = o.clone();
        color.state.paint.maps = Maps::Color;
        let mut palette = o.clone();
        palette.state.paint.mode = PaintMode::Palette;
        let mid = o.node(o.root()).mesh.unwrap();
        let mesh = Arc::make_mut(o.state.meshes.get_mut(&mid).unwrap());
        for f in mesh.face_ids() {
            mesh.face_mut(f).unwrap().uvs = None;
        }
        for o in [&color, &palette, &o] {
            assert_eq!(relief_issues(o), ReliefIssues::default());
        }
        // A sheet has no edge to round.
        let mut sheet = object_from(|m| {
            _ = create_plane(m, Mat4::IDENTITY, [2.0, 1.0], [2, 1]).unwrap();
        });
        fill_all(&mut sheet, GREY);
        sheet.state.paint.maps = Maps::Pbr;
        sheet.state.paint.finish.edges.round = 0.001;
        let root = sheet.root();
        sheet.node_mut(root).scale.x = -1.0;
        assert_eq!(relief_issues(&sheet), ReliefIssues::default());
    }

    #[test]
    fn uneven_scales_are_found_along_any_axis() {
        let turn = |a: f32| Mat3::from_quat(Quat::from_euler(glam::EulerRot::XYZ, a, 1.0, -a));
        let scale = |x, y, z| Mat3::from_diagonal(Vec3::new(x, y, z));
        for a in [0.0, 0.3, 1.2, 2.9] {
            for size in [1e-3, 1.0, 300.0] {
                let place = |m: Mat3| is_uneven(turn(a) * m * turn(2.0 * a) * size);
                for even in [
                    scale(1.0, 1.0, 1.0),
                    scale(-1.0, 1.0, 1.0),
                    scale(1.0, 1.04, 1.0),
                ] {
                    assert!(!place(even), "{even} {a} {size}");
                }
                for uneven in [
                    scale(1.06, 1.0, 1.0),
                    scale(1.0, 1.0, 0.94),
                    scale(1.0, -4.0, 2.0),
                    // A shear keeps the volume and the length of two axes.
                    Mat3::from_cols(Vec3::X, Vec3::new(0.1, 1.0, 0.0), Vec3::Z),
                    scale(1.0, 1.0, 0.0),
                ] {
                    assert!(place(uneven), "{uneven} {a} {size}");
                }
            }
        }
        assert!(!is_uneven(Mat3::ZERO));
    }
}
