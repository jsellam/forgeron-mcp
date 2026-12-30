//! Painting (§10): evaluation of paint operations, texture baking, PNG encoding.

use fm_core::{FaceId, Mesh};
use fm_scene::paint::{Maps, PaintData, PaintKind, PaintMode, PaintOp, PaintSpace, Rgba, Texture};
use fm_scene::{MeshId, NodeId, Object};
use glam::{Mat4, Vec2, Vec3};
use std::collections::BTreeMap;
use std::sync::Arc;

pub mod ao;
pub mod color;
pub mod decal;
pub mod detail;
pub mod edges;
pub mod finish;
pub mod generators;
pub mod hidden;
pub mod image;
pub mod issues;
pub mod maps;
pub mod material;
pub mod normal;
pub mod overlap;
pub mod relief;
pub mod symmetry;
#[cfg(test)]
mod testing;

use edges::{Creases, FaceEdges};
use fm_scene::paint::Finish;
use relief::HeightField;

pub use generators::fbm;
pub use issues::{DrawnPart, FineRelief, ReliefIssues, fine_relief_on, is_uneven, relief_issues};
pub use maps::{bake_with_stats, baked, baked_maps, channel_texture, height_texture};
pub use material::Surface;
pub use overlap::{accidental_sum, swallowed};

/// Encode an RGBA texture as PNG.
pub fn encode_png(t: &Texture) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, t.width, t.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().expect("png header");
        let bytes: Vec<u8> = t.rgba.iter().flat_map(|p| *p).collect();
        w.write_image_data(&bytes).expect("png data");
    }
    out
}

// ---------------------------------------------------------------- evaluation

/// Node whose world transform an op uses for `mesh`: the op's node if it uses that
/// mesh, else the mesh's first user.
fn op_node(o: &Object, node: Option<NodeId>, mesh: MeshId) -> Option<NodeId> {
    if let Some(n) = node
        && o.state.nodes.get(&n).is_some_and(|x| x.mesh == Some(mesh))
    {
        return Some(n);
    }
    o.mesh_users(mesh).first().copied()
}

/// Evaluates texture-mode paint on one mesh.
pub struct Evaluator<'a> {
    ops: &'a [PaintOp],
    /// local -> world, per op (the mesh's transform as seen by that op).
    world: Vec<Mat4>,
    /// local -> world of the mesh's first user.
    fallback: Mat4,
    /// Normal matrices (inverse transpose) of `world`.
    normal: Vec<Mat4>,
}

/// A local normal in world space through `world` (inverse transpose, so non-uniform
/// scale keeps it perpendicular to the surface).
pub(crate) fn normal_to_world(world: Mat4, n: Vec3) -> Vec3 {
    world
        .inverse()
        .transpose()
        .transform_vector3(n)
        .normalize_or_zero()
}

impl<'a> Evaluator<'a> {
    /// Local → world transform used by op `slot` (the mesh's first user for unpainted
    /// faces).
    pub fn world(&self, slot: Option<u16>) -> Mat4 {
        slot.and_then(|i| self.world.get(i as usize).copied())
            .unwrap_or(self.fallback)
    }

    /// A local point and normal expressed in op `i`'s space.
    fn in_space(&self, i: usize, space: PaintSpace, p: Vec3, n: Vec3) -> (Vec3, Vec3) {
        let n = match space {
            PaintSpace::Local => n,
            PaintSpace::World => self.normal[i].transform_vector3(n).normalize_or_zero(),
        };
        (self.point_in_space(i, space, p), n)
    }

    /// The point of [`Self::in_space`] alone.
    fn point_in_space(&self, i: usize, space: PaintSpace, p: Vec3) -> Vec3 {
        match space {
            PaintSpace::Local => p,
            PaintSpace::World => self.world[i].transform_point3(p),
        }
    }

    pub fn new(o: &'a Object, mesh: MeshId) -> Self {
        let ops = &o.state.paint.ops;
        let world: Vec<Mat4> = ops
            .iter()
            .map(|op| {
                op_node(o, op.node, mesh)
                    .map(|n| o.world_matrix(n))
                    .unwrap_or(Mat4::IDENTITY)
            })
            .collect();
        let fallback = op_node(o, None, mesh)
            .map(|n| o.world_matrix(n))
            .unwrap_or(Mat4::IDENTITY);
        let normal = world
            .iter()
            .map(|w: &Mat4| w.inverse().transpose())
            .collect();
        Evaluator {
            ops,
            world,
            fallback,
            normal,
        }
    }

    /// Color of a face (by its paint slot) at local point `p` on a face of local
    /// normal `n`.
    pub fn color(&self, slot: Option<u16>, p: Vec3, n: Vec3) -> Rgba {
        self.color_and_joint(slot, p, n).0
    }

    /// [`Self::color`], and whether it is that of a pattern's joint.
    pub(crate) fn color_and_joint(&self, slot: Option<u16>, p: Vec3, n: Vec3) -> (Rgba, bool) {
        let Some(i) = slot.map(|s| s as usize).filter(|&i| i < self.ops.len()) else {
            return (Rgba::UNPAINTED, false);
        };
        let color = match &self.ops[i].kind {
            PaintKind::Fill { color } => *color,
            PaintKind::Gradient {
                from,
                to,
                axis,
                space,
                range,
            } => {
                let q = match space {
                    PaintSpace::World => self.world[i].transform_point3(p),
                    PaintSpace::Local => p,
                };
                let span = range[1] - range[0];
                let t = if span.abs() > 1e-9 {
                    (q.dot(*axis) - range[0]) / span
                } else {
                    0.0
                };
                color::mix(*from, *to, t)
            }
            PaintKind::Noise {
                base,
                variation,
                scale,
                seed,
            } => {
                let q = self.world[i].transform_point3(p) / scale.max(1e-4);
                let f = 1.0 + variation.clamp(0.0, 1.0) * (fbm(q, *seed) * 2.0 - 1.0);
                let mut c = base.0;
                for v in c.iter_mut().take(3) {
                    *v = (*v as f32 * f).round().clamp(0.0, 255.0) as u8;
                }
                Rgba(c)
            }
            PaintKind::Ramp {
                colors,
                scale,
                stretch,
                warp,
                seed,
                space,
            } => {
                let (q, _) = self.in_space(i, *space, p, n);
                generators::ramp_color(colors, *scale, *stretch, *warp, *seed, q)
            }
            kind @ PaintKind::Pattern { space, .. } => {
                let (q, m) = self.in_space(i, *space, p, n);
                return generators::pattern_color(kind, q, m);
            }
        };
        (color, false)
    }
}

/// Color of each face at its centroid (texture mode), for conversion to palette mode.
pub fn face_colors(o: &Object, mesh: MeshId) -> BTreeMap<FaceId, Rgba> {
    let Some(m) = o.state.meshes.get(&mesh) else {
        return BTreeMap::new();
    };
    let ev = Evaluator::new(o, mesh);
    m.faces()
        .map(|(f, face)| {
            (
                f,
                ev.color(face.paint, m.face_centroid(face), m.face_normal(face)),
            )
        })
        .collect()
}

/// Statistics of a bake.
#[derive(Debug, Clone, Default)]
pub struct BakeStats {
    pub texels_painted: usize,
    pub faces_baked: usize,
    pub faces_without_uvs: usize,
    /// Nodes with a face whose edge band is under 1.5 texels wide.
    pub thin_edge_nodes: Vec<String>,
}

/// What a bake writes: the paint, or a preview of a finish mask.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// The paint as exported.
    #[default]
    Color,
    /// Edge masks: grey 128, lighter on highlighted edges (worn ones with PBR maps), darker
    /// in creases.
    Edges,
    /// Ambient occlusion: white open, dark occluded (white where AO is off).
    Ao,
    /// Roughness of the PBR maps: white matte, black glossy.
    Roughness,
    /// Metallic of the PBR maps: white metal.
    Metallic,
    /// Occlusion of the PBR maps: dark in recesses, creases included.
    Occlusion,
    /// Emitted light of the PBR maps, scaled so that the strongest is full.
    Emissive,
    /// Normal map of the PBR maps, green up: relief and rounded edges.
    Normal,
    /// Relief of the PBR maps: grey 128 is the surface, lighter stands out, darker is
    /// engraved, scaled so that the largest height or depth is full.
    Height,
}

/// One covered texel: the surface point it shows.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    pub index: u32,
    pub mesh: MeshId,
    pub face: FaceId,
    /// Its triangle, as [`fm_core::triangle_corners`] counts those of the mesh.
    pub triangle: u32,
    pub local: Vec3,
}

/// Per-face data the shading needs.
struct FaceCtx {
    slot: Option<u16>,
    normal: Vec3,
    /// Resolved finish, when the face is painted and a finish is active (see [`face_finish`]).
    finish: Option<Finish>,
    world: Mat4,
    /// Size of a texel in meters (0 when the mesh has no decals).
    texel: f32,
    /// The same in the space of the mesh (0 when the mesh has no relief).
    local_texel: f32,
}

/// Per-mesh data the shading needs.
struct MeshCtx<'a> {
    ev: Evaluator<'a>,
    decals: decal::Decals<'a>,
    edges: Option<FaceEdges>,
    faces: BTreeMap<FaceId, FaceCtx>,
    /// Heights of the surface, where the maps show any.
    relief: Option<HeightField<'a>>,
    /// The edges that the maps show rounded.
    creases: Creases,
}

impl MeshCtx<'_> {
    /// (highlight, crease) masks of the edges at sample `s` of face `fc`.
    fn masks(&self, fc: &FaceCtx, s: &Sample) -> (f32, f32) {
        match (&fc.finish, &self.edges) {
            (Some(f), Some(e)) if finish::edges_active(f) => {
                edges::masks(e.of(s.face), &f.edges, fc.world, s.local)
            }
            _ => (0.0, 0.0),
        }
    }
}

/// Resolved finish of a face painted with op `slot`, if any finish is active.
fn face_finish(o: &Object, slot: Option<u16>) -> Option<Finish> {
    let op = o.state.paint.ops.get(slot? as usize)?;
    let mut f = o.state.paint.finish.resolve(&op.finish);
    match o.state.paint.maps {
        Maps::Color => finish::active(&f).then_some(f),
        Maps::Pbr => {
            // A highlight is painted light, which these maps leave out. Its band shows the
            // wear: everything that looks for bands then finds the ones on display.
            f.edges.highlight = f.edges.wear;
            Some(f)
        }
    }
}

/// Size in meters of a texel of a face, at its local → world transform `w`.
pub fn texel_size(mesh: &Mesh, face: &fm_core::Face, w: Mat4, res: u32) -> Option<f32> {
    let uv = uv_area(face.uvs.as_ref()?);
    let pts: Vec<Vec3> = mesh
        .face_points(face)
        .iter()
        .map(|p| w.transform_point3(*p))
        .collect();
    let area = fm_core::mesh::newell(&pts).length() * 0.5;
    (area > 1e-12 && uv > 1e-12).then(|| (area / uv).sqrt() / res as f32)
}

fn mesh_ctx<'a>(o: &'a Object, mid: MeshId, mesh: &Mesh, res: u32) -> MeshCtx<'a> {
    let ev = Evaluator::new(o, mid);
    let decals = decal::Decals::new(o, mid);
    let pbr = o.state.paint.maps == Maps::Pbr;
    let relief = pbr
        .then(|| HeightField::new(o, mid))
        .filter(|h| !h.is_flat());
    let mut need_edges = false;
    let faces: BTreeMap<FaceId, FaceCtx> = mesh
        .faces()
        .map(|(fid, face)| {
            let finish = face_finish(o, face.paint);
            need_edges |= finish.as_ref().is_some_and(finish::edges_active);
            let texel = |w| texel_size(mesh, face, w, res).unwrap_or(0.0);
            let ctx = FaceCtx {
                slot: face.paint,
                normal: mesh.face_normal(face),
                finish,
                world: ev.world(face.paint),
                texel: if decals.is_empty() {
                    0.0
                } else {
                    texel(ev.world(None))
                },
                local_texel: if relief.is_some() {
                    texel(Mat4::IDENTITY)
                } else {
                    0.0
                },
            };
            (fid, ctx)
        })
        .collect();
    let rounded = |f: FaceId| {
        let e = &faces.get(&f)?.finish.as_ref()?.edges;
        (pbr && e.round > 0.0).then_some(e.angle)
    };
    let round = faces.keys().any(|f| rounded(*f).is_some());
    let edges = (need_edges || round).then(|| FaceEdges::new(mesh));
    let creases = match &edges {
        Some(e) if round => Creases::new(mesh, e, rounded),
        _ => Creases::default(),
    };
    MeshCtx {
        ev,
        decals,
        edges,
        faces,
        relief,
        creases,
    }
}

/// The surface point under the center of every covered texel, in write order (later ones
/// win), and the number of faces without UVs.
pub(crate) fn surface_samples(o: &Object, res: u32) -> (Vec<Sample>, usize) {
    let mut samples = Vec::new();
    let mut without = 0;
    for_uv_triangles(o, res as f32, |t| match t {
        Some((mesh, face, triangle, q, p)) => raster(&q, res, |x, y, b| {
            samples.push(Sample {
                index: y * res + x,
                mesh,
                face,
                triangle,
                local: p[0] * b[0] + p[1] * b[1] + p[2] * b[2],
            });
        }),
        None => without += 1,
    });
    (samples, without)
}

/// Every triangle with its index in the mesh, its UVs times `scale` and its corners; `None`
/// for a face without UVs, whose triangles count all the same.
fn for_uv_triangles(
    o: &Object,
    scale: f32,
    mut f: impl FnMut(Option<(MeshId, FaceId, u32, [Vec2; 3], [Vec3; 3])>),
) {
    for (mid, mesh) in &o.state.meshes {
        let mut next = 0;
        for (fid, face) in mesh.faces() {
            let pts = mesh.face_points(face);
            let triangles = fm_core::triangulate::triangulate(&pts);
            let first = next;
            next += triangles.len() as u32;
            let Some(uv) = face.uvs.as_ref() else {
                f(None);
                continue;
            };
            for (index, t) in (first..).zip(triangles) {
                f(Some((
                    *mid,
                    fid,
                    index,
                    t.map(|i| uv[i] * scale),
                    t.map(|i| pts[i]),
                )));
            }
        }
    }
}

/// Texels shared by several faces, or cut by an island's border, are averaged over n×n
/// points: one point would draw staircases along the edges between colors.
fn border_grid(res: u32) -> u32 {
    match res {
        0..=1024 => 4,
        1025..=2048 => 2,
        _ => 1,
    }
}

/// The points of each border texel (`u32::MAX`: outside every face).
struct Border {
    /// Texel → place in `points`, times n².
    slot: std::collections::HashMap<u32, u32>,
    points: Vec<u32>,
    samples: Vec<Sample>,
    per_texel: usize,
}

fn border(o: &Object, res: u32, centers: &[Sample]) -> Border {
    let n = border_grid(res);
    let per_texel = (n * n) as usize;
    let mut b = Border {
        slot: Default::default(),
        points: Vec::new(),
        samples: Vec::new(),
        per_texel,
    };
    if n < 2 {
        return b;
    }
    let mut owner: Vec<Option<(MeshId, FaceId)>> = vec![None; (res * res) as usize];
    for s in centers {
        owner[s.index as usize] = Some((s.mesh, s.face));
    }
    for y in 0..res {
        for x in 0..res {
            let own = owner[(y * res + x) as usize];
            let mixed = (y.saturating_sub(1)..=(y + 1).min(res - 1)).any(|v| {
                (x.saturating_sub(1)..=(x + 1).min(res - 1))
                    .any(|u| owner[(v * res + u) as usize] != own)
            });
            if mixed {
                b.slot.insert(y * res + x, b.points.len() as u32);
                b.points.resize(b.points.len() + per_texel, u32::MAX);
            }
        }
    }
    for_uv_triangles(o, (res * n) as f32, |t| {
        let Some((mesh, face, triangle, q, p)) = t else {
            return;
        };
        raster(&q, res * n, |x, y, w| {
            let index = y / n * res + x / n;
            if let Some(slot) = b.slot.get(&index) {
                let k = (slot + y % n * n + x % n) as usize;
                b.points[k] = b.samples.len() as u32;
                b.samples.push(Sample {
                    index,
                    mesh,
                    face,
                    triangle,
                    local: p[0] * w[0] + p[1] * w[1] + p[2] * w[2],
                });
            }
        });
    });
    b
}

/// Bake the object's texture-mode paint into a `res`×`res` texture with `padding` px of
/// border dilation. Texel (0,0) is kept unpainted when no island covers it: faces
/// without UVs are exported pointing there.
pub fn bake(o: &Object, res: u32, padding: u32) -> (Texture, BakeStats) {
    bake_channel(o, res, padding, Channel::Color)
}

/// [`bake`], writing `channel`.
pub fn bake_channel(o: &Object, res: u32, padding: u32, channel: Channel) -> (Texture, BakeStats) {
    let b = Baker::new(o, res);
    let tex = match channel {
        Channel::Color => b.color(padding),
        Channel::Edges => b.colors(padding, |mc, fc, s| {
            let (hi, cr) = mc.masks(fc, s);
            let g = 128.0 + 127.0 * hi - 128.0 * cr;
            let g = g.round().clamp(0.0, 255.0) as u8;
            [g, g, g, 255]
        }),
        Channel::Ao => {
            let ao = b.ao();
            b.colors(padding, |_, _, s| {
                let g = (255.0 * (1.0 - ao.at(s))).round() as u8;
                [g, g, g, 255]
            })
        }
        Channel::Height => b.heights(padding).0,
        _ => Arc::unwrap_or_clone(maps::part(&b.maps(padding), channel)),
    };
    (tex, b.stats)
}

/// Ambient occlusion per texel, `None` when no face has any.
struct Ao(Option<Arc<Vec<f32>>>);

impl Ao {
    /// 0 where it is off.
    fn at(&self, s: &Sample) -> f32 {
        let v = self.0.as_ref().map(|v| v[s.index as usize]);
        v.filter(|x| !x.is_nan()).unwrap_or(0.0)
    }
}

/// The texels of an object's atlas and the surface points they show, ready to be shaded.
struct Baker<'a> {
    o: &'a Object,
    res: u32,
    /// The point of each covered texel, in write order (later ones win).
    samples: Vec<Sample>,
    border: Border,
    /// Texels that show a face, if only in part.
    covered: Vec<bool>,
    /// Texel (0,0) is reserved for faces without UVs: no face covers its center.
    corner_free: bool,
    meshes: BTreeMap<MeshId, MeshCtx<'a>>,
    stats: BakeStats,
}

impl<'a> Baker<'a> {
    fn new(o: &'a Object, res: u32) -> Baker<'a> {
        let (mut samples, without) = surface_samples(o, res);
        let mut covered = vec![false; (res * res) as usize];
        for s in &samples {
            covered[s.index as usize] = true;
        }
        let faces: usize = o.state.meshes.values().map(|m| m.faces().count()).sum();
        let stats = BakeStats {
            texels_painted: covered.iter().filter(|c| **c).count(),
            faces_baked: faces - without,
            faces_without_uvs: without,
            thin_edge_nodes: thin_edge_nodes_at(o, res),
        };
        let corner_free = !covered[0];
        let border = border(o, res, &samples);
        // A texel only touched by a face has no center on it: it takes one of its points.
        for s in &border.samples {
            if !covered[s.index as usize] {
                covered[s.index as usize] = true;
                samples.push(*s);
            }
        }
        let meshes = o.state.meshes.iter();
        let meshes = meshes.map(|(mid, m)| (*mid, mesh_ctx(o, *mid, m, res)));
        Baker {
            o,
            res,
            samples,
            border,
            covered,
            corner_free,
            meshes: meshes.collect(),
            stats,
        }
    }

    fn ao(&self) -> Ao {
        Ao(ao::occlusion(self.o, &self.samples, self.res))
    }

    /// The value of every texel, computed in parallel: `f` at its point, or the `mean` of
    /// its points where faces meet. `blank` where there is no face.
    fn shade<T: Copy + Send + Sync>(
        &self,
        blank: T,
        f: impl Fn(&MeshCtx, &FaceCtx, &Sample) -> T + Sync,
        mean: impl Fn(&[T]) -> Option<T> + Sync,
    ) -> Vec<T> {
        let mut out = self.centers(blank, &f);
        self.where_faces_meet(&mut out, |_, points| {
            let v: Vec<T> = points.map(|s| self.at(s, &f)).collect();
            mean(&v)
        });
        out
    }

    /// `f` at sample `s`, with what it needs to know of the surface there.
    fn at<T>(&self, s: &Sample, f: impl Fn(&MeshCtx, &FaceCtx, &Sample) -> T) -> T {
        let mc = &self.meshes[&s.mesh];
        f(mc, &mc.faces[&s.face], s)
    }

    /// `f` at the point of every texel, and `blank` where there is no face.
    fn centers<T: Copy + Send + Sync>(
        &self,
        blank: T,
        f: impl Fn(&MeshCtx, &FaceCtx, &Sample) -> T + Sync,
    ) -> Vec<T> {
        use rayon::prelude::*;
        let mut out = vec![blank; self.covered.len()];
        // By parts, to hold the values of the largest textures once only.
        let mut values = Vec::new();
        for part in self.samples.chunks(1 << 18) {
            part.par_iter()
                .map(|s| self.at(s, &f))
                .collect_into_vec(&mut values);
            for (s, v) in part.iter().zip(&values) {
                out[s.index as usize] = *v;
            }
        }
        out
    }

    /// Replace the value of each texel where faces meet with that of `f`, which gets the
    /// texel's index and its points, unless it gives none.
    fn where_faces_meet<T: Send>(
        &self,
        out: &mut [T],
        f: impl Fn(u32, &mut dyn Iterator<Item = &Sample>) -> Option<T> + Sync,
    ) {
        use rayon::prelude::*;
        let border = &self.border;
        let values: Vec<(u32, T)> = border
            .slot
            .par_iter()
            .filter_map(|(&index, &at)| {
                let points = &border.points[at as usize..at as usize + border.per_texel];
                let points = points.iter().filter(|p| **p != u32::MAX);
                let mut samples = points.map(|p| &border.samples[*p as usize]);
                Some((index, f(index, &mut samples)?))
            })
            .collect();
        for (i, v) in values {
            out[i as usize] = v;
        }
    }

    /// A texture of `rgba`, with the islands grown by `padding` and `blank` in texel (0,0)
    /// when it is reserved.
    fn texture(&self, rgba: Vec<[u8; 4]>, blank: [u8; 4], padding: u32) -> Texture {
        let mut tex = Texture {
            width: self.res,
            height: self.res,
            rgba,
        };
        dilate(&mut tex, &mut self.covered.clone(), padding);
        if self.corner_free {
            tex.rgba[0] = blank;
        }
        tex
    }

    /// [`Self::shade`] and [`Self::texture`] for a function that gives colors.
    fn colors(
        &self,
        padding: u32,
        f: impl Fn(&MeshCtx, &FaceCtx, &Sample) -> [u8; 4] + Sync,
    ) -> Texture {
        let blank = Rgba::UNPAINTED.0;
        self.texture(self.shade(blank, f, color::average), blank, padding)
    }

    /// The color texture alone.
    fn color(&self, padding: u32) -> Texture {
        if self.o.state.paint.maps == Maps::Pbr {
            // Occlusion is not in this color.
            return self.colors(padding, |mc, fc, s| material::lit(mc, fc, s, 0.0).color);
        }
        let ao = self.ao();
        self.colors(padding, |mc, fc, s| {
            let c = mc.ev.color(fc.slot, s.local, fc.normal);
            let c = mc.decals.apply(c, s.face, s.local, fc.normal, fc.texel);
            let Some(f) = &fc.finish else { return c.0 };
            let (hi, cr) = mc.masks(fc, s);
            let p = fc.world.transform_point3(s.local);
            finish::apply(c, f, p, hi, cr, ao.at(s)).0
        })
    }
}

/// Twice the signed area of a 2D polygon.
fn uv_area(uv: &[Vec2]) -> f32 {
    let n = uv.len();
    (0..n)
        .map(|i| uv[i].perp_dot(uv[(i + 1) % n]))
        .sum::<f32>()
        .abs()
        * 0.5
}

/// Nodes with a face whose edge band would be under 1.5 texels at the object's
/// resolution (texture mode, faces with a highlight or crease; with PBR maps, wear or crease).
pub fn thin_edge_nodes(o: &Object) -> Vec<String> {
    thin_edge_nodes_at(o, o.state.paint.resolution)
}

fn thin_edge_nodes_at(o: &Object, res: u32) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for (mid, mesh) in &o.state.meshes {
        let ev = Evaluator::new(o, *mid);
        for (_, face) in mesh.faces() {
            let (Some(uv), Some(f)) = (face.uvs.as_ref(), face_finish(o, face.paint)) else {
                continue;
            };
            if !finish::edges_active(&f) {
                continue;
            }
            let w = ev.world(face.paint);
            let pts: Vec<Vec3> = mesh
                .face_points(face)
                .iter()
                .map(|p| w.transform_point3(*p))
                .collect();
            let area = fm_core::mesh::newell(&pts).length() * 0.5;
            let uva = uv_area(uv);
            if area <= 1e-12 || uva <= 1e-12 {
                continue;
            }
            let density = res as f32 * (uva / area).sqrt();
            if f.edges.width * density < 1.5 {
                for n in o.mesh_users(*mid) {
                    out.insert(o.node_name(n).to_string());
                }
            }
        }
    }
    out.into_iter().collect()
}

/// Rasterize a triangle given in pixel coordinates; calls `f(x, y, barycentrics)` for
/// each pixel whose center is inside (conservatively including edges).
fn raster(q: &[Vec2; 3], res: u32, mut f: impl FnMut(u32, u32, [f32; 3])) {
    let area = (q[1] - q[0]).perp_dot(q[2] - q[0]);
    if area.abs() < 1e-12 {
        return;
    }
    let lo = q[0].min(q[1]).min(q[2]).floor().max(Vec2::ZERO);
    let hi = q[0].max(q[1]).max(q[2]).ceil().min(Vec2::splat(res as f32));
    for y in lo.y as u32..hi.y as u32 {
        for x in lo.x as u32..hi.x as u32 {
            let c = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let w0 = (q[1] - c).perp_dot(q[2] - c) / area;
            let w1 = (q[2] - c).perp_dot(q[0] - c) / area;
            let w2 = 1.0 - w0 - w1;
            let e = -1e-4;
            if w0 >= e && w1 >= e && w2 >= e {
                f(x, y, [w0, w1, w2]);
            }
        }
    }
}

/// Grow covered regions by `padding` pixels, averaging covered neighbours.
fn dilate(tex: &mut Texture, covered: &mut [bool], padding: u32) {
    let (w, h) = (tex.width as i32, tex.height as i32);
    for _ in 0..padding {
        let snapshot = covered.to_vec();
        let mut changed = false;
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if snapshot[i] {
                    continue;
                }
                let mut acc = [0u32; 4];
                let mut k = 0;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (nx, ny) = (x + dx, y + dy);
                        if (dx, dy) == (0, 0) || nx < 0 || ny < 0 || nx >= w || ny >= h {
                            continue;
                        }
                        let j = (ny * w + nx) as usize;
                        if snapshot[j] {
                            for (a, v) in acc.iter_mut().zip(tex.rgba[j]) {
                                *a += v as u32;
                            }
                            k += 1;
                        }
                    }
                }
                if k > 0 {
                    tex.rgba[i] = std::array::from_fn(|c| (acc[c] / k) as u8);
                    covered[i] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
}

/// Where the corners of the faces of `mesh` sample the textures of `paint`, which have this
/// size, as a [`fm_core::UvFn`]. Palette mode: the swatch of the face. Texture mode: its UVs,
/// or without any the texel (0,0), kept unpainted by the bake. The export and the bake of the
/// normal map both follow it, since the tangents depend on it.
pub fn corner_uvs<'a>(
    paint: &PaintData,
    mesh: &'a Mesh,
    width: u32,
    height: u32,
) -> impl Fn(FaceId, usize, Option<Vec2>) -> Option<Vec2> + use<'a> {
    let palette = paint.mode == PaintMode::Palette;
    let corner = Vec2::new(0.5 / width as f32, 0.5 / height as f32);
    move |f, _, uv| {
        Some(if palette {
            PaintData::palette_uv(mesh.face(f).and_then(|x| x.paint))
        } else {
            uv.unwrap_or(corner)
        })
    }
}

/// Faces (per node name) that have no UVs among `meshes`.
pub fn missing_uvs(o: &Object, meshes: &[MeshId]) -> Vec<String> {
    let mut out = Vec::new();
    for &m in meshes {
        let Some(mesh) = o.state.meshes.get(&m) else {
            continue;
        };
        if mesh.faces().any(|(_, f)| f.uvs.is_none())
            && let Some(&n) = o.mesh_users(m).first()
        {
            out.push(o.node_name(n).to_string());
        }
    }
    out
}

/// Whether a mesh has faces with UVs.
pub fn has_uvs(mesh: &Mesh) -> bool {
    mesh.faces().any(|(_, f)| f.uvs.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn inner_corner_darker_than_open_face() {
        let mut o = l_shape();
        o.state.paint.finish.ao.strength = 1.0;
        o.state.paint.finish.ao.radius = 0.5;
        let (t, _) = bake(&o, 256, 2);
        let low_top = face_near(&o, Vec3::Y, Vec3::new(-0.5, 0.5, 0.0));
        let inner = texel(&o, &t, low_top, Vec3::new(-0.05, 0.5, 0.0));
        let open = texel(&o, &t, low_top, Vec3::new(-0.9, 0.5, 0.0));
        assert!(inner[0] + 20 < open[0], "{inner:?} {open:?}");
        assert_eq!(open, GREY);
        let (a, _) = bake_channel(&o, 256, 2, Channel::Ao);
        assert!(texel(&o, &a, low_top, Vec3::new(-0.05, 0.5, 0.0))[0] < 200);
        assert_eq!(texel(&o, &a, low_top, Vec3::new(-0.9, 0.5, 0.0))[0], 255);
    }

    #[test]
    fn ao_is_deterministic_and_cached() {
        let mut o = l_shape();
        o.state.paint.finish.ao.strength = 1.0;
        let (a, _) = bake(&o, 128, 2);
        let first = o.ao_cache.lock().unwrap().as_ref().unwrap().1.clone();
        // repaint: same geometry, new color → the AO is reused
        fill_all(&mut o, [200, 50, 50, 255]);
        let (b, _) = bake(&o, 128, 2);
        let second = o.ao_cache.lock().unwrap().as_ref().unwrap().1.clone();
        assert!(Arc::ptr_eq(&first, &second));
        assert_ne!(a, b);
        fill_all(&mut o, GREY);
        let (c, _) = bake(&o, 128, 2);
        assert_eq!(a, c);
        // geometry change → recomputed
        let root = o.root();
        o.node_mut(root).scale = Vec3::splat(2.0);
        bake(&o, 128, 2);
        let third = o.ao_cache.lock().unwrap().as_ref().unwrap().1.clone();
        assert!(!Arc::ptr_eq(&first, &third));
    }

    #[test]
    fn convex_box_under_non_uniform_scale_is_unoccluded() {
        let mut o = object_from(|m| {
            let rot = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_4);
            fm_core::primitives::create_box(m, rot, [1.0, 1.0, 1.0], [1, 1, 1]).unwrap();
        });
        fill_all(&mut o, GREY);
        let root = o.root();
        o.node_mut(root).scale = Vec3::new(2.0, 1.0, 1.0);
        o.state.paint.finish.ao.strength = 1.0;
        let (t, _) = bake_channel(&o, 128, 2, Channel::Ao);
        let m = root_mesh(&o);
        for (f, face) in m.faces() {
            let c = m.face_centroid(face);
            assert_eq!(texel(&o, &t, f, c)[0], 255, "face {f}");
        }
    }

    #[test]
    fn hidden_nodes_cast_no_occlusion() {
        let mut o = object_from(|m| {
            fm_core::primitives::create_plane(m, Mat4::IDENTITY, [2.0, 2.0], [1, 1]).unwrap();
        });
        fill_all(&mut o, GREY);
        let root = o.root();
        let lid = o.add_node("lid", root).unwrap();
        let lm = o.mesh_mut(lid);
        let xf = Mat4::from_translation(Vec3::new(0.0, 0.15, 0.0));
        fm_core::primitives::create_box(lm, xf, [1.0, 0.1, 1.0], [1, 1, 1]).unwrap();
        o.state.paint.finish.ao.strength = 1.0;
        let f = face_near(&o, Vec3::Y, Vec3::ZERO);
        let (t, _) = bake_channel(&o, 128, 2, Channel::Ao);
        assert!(texel(&o, &t, f, Vec3::ZERO)[0] < 200);
        o.node_mut(lid).visible = false;
        let (t, _) = bake_channel(&o, 128, 2, Channel::Ao);
        assert_eq!(texel(&o, &t, f, Vec3::ZERO)[0], 255);
    }

    #[test]
    fn open_plane_ao_does_not_panic() {
        let mut o = object_from(|m| {
            fm_core::primitives::create_plane(m, Mat4::IDENTITY, [2.0, 2.0], [2, 2]).unwrap();
        });
        fill_all(&mut o, GREY);
        o.state.paint.finish.ao.strength = 1.0;
        let (t, _) = bake(&o, 64, 2);
        let f = face_near(&o, Vec3::Y, Vec3::new(0.5, 0.0, 0.5));
        assert_eq!(texel(&o, &t, f, Vec3::new(0.5, 0.0, 0.5)), GREY);
    }

    /// Run with `cargo test -p fm-paint --release -- --ignored bake_budget --nocapture`.
    #[test]
    #[ignore]
    fn bake_budget() {
        let mut o = l_shape();
        let f = &mut o.state.paint.finish;
        f.edges.highlight = 0.5;
        f.edges.crease = 0.5;
        f.variation.hue = 6.0;
        f.variation.value = 0.1;
        let t0 = std::time::Instant::now();
        bake(&o, 1024, 4);
        let edges = t0.elapsed();
        o.state.paint.finish.ao.strength = 0.6;
        let t1 = std::time::Instant::now();
        bake(&o, 1024, 4);
        let ao_first = t1.elapsed();
        let t2 = std::time::Instant::now();
        bake(&o, 1024, 4);
        let ao_cached = t2.elapsed();
        println!("edges+variation {edges:?}, AO first {ao_first:?}, AO cached {ao_cached:?}");
        assert!(edges.as_secs_f32() < 1.0);
        assert!(ao_first.as_secs_f32() < 3.0);
    }

    #[test]
    fn defaults_bake_like_before() {
        let mut o = cube();
        let (a, _) = bake(&o, 128, 2);
        let f = &mut o.state.paint.finish;
        f.edges.width = 0.2;
        f.edges.angle = 5.0;
        f.edges.irregularity = 0.9;
        f.edges.highlight_tint = Rgba([1, 2, 3, 255]);
        f.ao.radius = 2.0;
        f.variation.scale = 3.0;
        let (b, _) = bake(&o, 128, 2);
        assert_eq!(a, b);
    }

    #[test]
    fn cube_edges_highlight_band_only() {
        let mut o = cube();
        hard_edges(&mut o, 0.1);
        let (t, _) = bake(&o, 256, 2);
        let top = face_near(&o, Vec3::Y, Vec3::new(0.0, 1.0, 0.0));
        let near = texel(&o, &t, top, Vec3::new(0.0, 1.0, 0.98));
        assert!(near[0] > 160, "{near:?}");
        assert_eq!(texel(&o, &t, top, Vec3::new(0.0, 1.0, 0.0)), GREY);
        assert_eq!(texel(&o, &t, top, Vec3::new(0.0, 1.0, 0.8)), GREY);
    }

    #[test]
    fn edges_channel_shows_the_band() {
        let mut o = cube();
        hard_edges(&mut o, 0.1);
        let (t, _) = bake_channel(&o, 256, 2, Channel::Edges);
        let top = face_near(&o, Vec3::Y, Vec3::new(0.0, 1.0, 0.0));
        assert!(texel(&o, &t, top, Vec3::new(0.0, 1.0, 0.98))[0] > 200);
        assert_eq!(texel(&o, &t, top, Vec3::new(0.0, 1.0, 0.0))[0], 128);
    }

    #[test]
    fn concave_edge_gets_crease() {
        let mut o = l_shape();
        let e = &mut o.state.paint.finish.edges;
        e.crease = 1.0;
        e.highlight = 1.0;
        e.width = 0.1;
        e.irregularity = 0.0;
        let (t, _) = bake(&o, 256, 2);
        let low_top = face_near(&o, Vec3::Y, Vec3::new(-0.5, 0.5, 0.0));
        let inner = texel(&o, &t, low_top, Vec3::new(-0.03, 0.5, 0.0));
        let outer = texel(&o, &t, low_top, Vec3::new(-0.97, 0.5, 0.0));
        assert!(inner[0] < 110, "{inner:?}");
        assert!(outer[0] > 160, "{outer:?}");
    }

    #[test]
    fn smooth_pair_edges_ignored_unless_sharp() {
        let mut o = object_from(|m| {
            fm_core::primitives::create_cylinder(m, Mat4::IDENTITY, 1.0, 2.0, 8, true).unwrap();
            for f in m.face_ids() {
                m.face_mut(f).unwrap().smooth = true;
            }
        });
        fill_all(&mut o, GREY);
        let (plain, _) = bake(&o, 128, 2);
        hard_edges(&mut o, 0.05);
        let (t, _) = bake(&o, 128, 2);
        assert_eq!(plain, t);
        let mid = o.node(o.root()).mesh.unwrap();
        let m = Arc::make_mut(o.state.meshes.get_mut(&mid).unwrap());
        let vertical = m
            .edges()
            .find(|(_, e)| (m.vertex(e.v[0]).unwrap().y - m.vertex(e.v[1]).unwrap().y).abs() > 1.0)
            .unwrap()
            .0;
        m.edge_mut(vertical).unwrap().sharp = true;
        let (t, _) = bake(&o, 128, 2);
        assert_ne!(plain, t);
    }

    #[test]
    fn band_width_is_world_meters_on_scaled_node() {
        let mut o = cube();
        let root = o.root();
        o.node_mut(root).scale = Vec3::splat(2.0);
        hard_edges(&mut o, 0.1);
        let (t, _) = bake(&o, 256, 2);
        let top = face_near(&o, Vec3::Y, Vec3::new(0.0, 1.0, 0.0));
        // local 0.03 from the edge = 0.06 m in the world: inside the band
        assert!(texel(&o, &t, top, Vec3::new(0.0, 1.0, 0.97))[0] > 160);
        // local 0.08 = 0.16 m: outside
        assert_eq!(texel(&o, &t, top, Vec3::new(0.0, 1.0, 0.92)), GREY);
    }

    #[test]
    fn plane_boundary_counts_as_convex() {
        let mut o = object_from(|m| {
            fm_core::primitives::create_plane(m, Mat4::IDENTITY, [2.0, 2.0], [1, 1]).unwrap();
        });
        fill_all(&mut o, GREY);
        hard_edges(&mut o, 0.1);
        let (t, _) = bake(&o, 256, 2);
        let f = face_near(&o, Vec3::Y, Vec3::ZERO);
        assert!(texel(&o, &t, f, Vec3::new(0.0, 0.0, 0.97))[0] > 160);
        assert_eq!(texel(&o, &t, f, Vec3::ZERO), GREY);
    }

    #[test]
    fn thin_band_is_reported() {
        let mut o = cube();
        hard_edges(&mut o, 0.005);
        o.state.paint.resolution = 64;
        assert_eq!(thin_edge_nodes(&o), vec!["t".to_string()]);
        o.state.paint.resolution = 1024;
        o.state.paint.finish.edges.width = 0.1;
        assert!(thin_edge_nodes(&o).is_empty());
        o.state.paint.finish.edges.highlight = 0.0;
        o.state.paint.finish.edges.width = 0.005;
        assert!(thin_edge_nodes(&o).is_empty());
    }

    #[test]
    fn variation_changes_colors_deterministically() {
        let mut o = cube();
        o.state.paint.finish.variation.hue = 30.0;
        o.state.paint.finish.variation.value = 0.3;
        o.state.paint.finish.variation.scale = 0.5;
        let (a, _) = bake(&o, 64, 2);
        let (b, _) = bake(&o, 64, 2);
        assert_eq!(a, b);
        let distinct: std::collections::BTreeSet<[u8; 4]> = a.rgba.iter().copied().collect();
        assert!(distinct.len() > 10, "{}", distinct.len());
    }

    fn object_with_plane() -> Object {
        let mut o = Object::new("t").unwrap();
        let root = o.root();
        let m = o.mesh_mut(root);
        fm_core::primitives::create_plane(m, Mat4::IDENTITY, [2.0, 2.0], [2, 2]).unwrap();
        // simple planar UVs: u = (x+1)/2, v = (1-z)/2... any mapping in [0,1]
        for f in m.face_ids() {
            let face = m.face(f).unwrap().clone();
            let uv: Vec<Vec2> = face
                .verts
                .iter()
                .map(|&v| {
                    let p = m.vertex(v).unwrap();
                    Vec2::new((p.x + 1.0) * 0.45 + 0.05, (p.z + 1.0) * 0.45 + 0.05)
                })
                .collect();
            m.face_mut(f).unwrap().uvs = Some(uv);
        }
        o.state.paint.mode = PaintMode::Texture;
        o
    }

    #[test]
    fn bake_fill_gradient_and_padding() {
        let mut o = object_with_plane();
        let mid = o.node(o.root()).mesh.unwrap();
        o.state.paint.ops.push(PaintOp::new(
            None,
            PaintKind::Fill {
                color: Rgba([255, 0, 0, 255]),
            },
        ));
        let m = Arc::make_mut(o.state.meshes.get_mut(&mid).unwrap());
        for f in m.face_ids() {
            m.face_mut(f).unwrap().paint = Some(0);
        }
        let (t, s) = bake(&o, 64, 4);
        assert_eq!(s.faces_baked, 4);
        // center of the island is red, the reserved texel unpainted
        assert_eq!(t.sample_nearest(Vec2::new(0.5, 0.5)), [255, 0, 0, 255]);
        assert_eq!(t.rgba[0], Rgba::UNPAINTED.0);
        // padding: 2 px outside the island (island starts at 0.05*64 = 3.2 px)
        assert_eq!(t.rgba[30 * 64 + 2], [255, 0, 0, 255]);
        // gradient along X from black to white over the plane's extent
        o.state.paint.ops[0].kind = PaintKind::Gradient {
            from: Rgba([0, 0, 0, 255]),
            to: Rgba([255, 255, 255, 255]),
            axis: Vec3::X,
            space: PaintSpace::World,
            range: [-1.0, 1.0],
        };
        let (t, _) = bake(&o, 64, 0);
        let left = t.sample_nearest(Vec2::new(0.1, 0.5))[0];
        let right = t.sample_nearest(Vec2::new(0.9, 0.5))[0];
        assert!(left < 40 && right > 215, "{left} {right}");
    }
}
