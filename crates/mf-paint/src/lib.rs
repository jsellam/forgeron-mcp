//! Painting (§10): evaluation of paint operations, texture baking, PNG encoding.

use glam::{Mat4, Vec2, Vec3};
use mf_core::{FaceId, Mesh};
use mf_scene::paint::{PaintKind, PaintOp, PaintSpace, Rgba, Texture};
use mf_scene::{MeshId, NodeId, Object};
use std::collections::BTreeMap;
use std::sync::Arc;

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

// ---------------------------------------------------------------- noise

fn hash3(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ (z as u32).wrapping_mul(0xcb1a_b31f)
        ^ seed.wrapping_mul(0x9e37_79b9);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0x00ff_ffff) as f32 / 0x00ff_ffff as f32
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Value noise in [0, 1] at `p` (unit feature size).
fn value_noise(p: Vec3, seed: u32) -> f32 {
    let i = p.floor();
    let f = p - i;
    let (x, y, z) = (i.x as i32, i.y as i32, i.z as i32);
    let (u, v, w) = (smooth(f.x), smooth(f.y), smooth(f.z));
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c = |dx, dy, dz| hash3(x + dx, y + dy, z + dz, seed);
    lerp(
        lerp(
            lerp(c(0, 0, 0), c(1, 0, 0), u),
            lerp(c(0, 1, 0), c(1, 1, 0), u),
            v,
        ),
        lerp(
            lerp(c(0, 0, 1), c(1, 0, 1), u),
            lerp(c(0, 1, 1), c(1, 1, 1), u),
            v,
        ),
        w,
    )
}

/// Three octaves of value noise, in [0, 1].
pub fn fbm(p: Vec3, seed: u32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut freq = 1.0;
    let mut norm = 0.0;
    for o in 0..3 {
        sum += amp * value_noise(p * freq, seed.wrapping_add(o * 1013));
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    sum / norm
}

// ---------------------------------------------------------------- evaluation

fn lerp_color(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba(std::array::from_fn(|k| {
        (a.0[k] as f32 + (b.0[k] as f32 - a.0[k] as f32) * t).round() as u8
    }))
}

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
}

impl<'a> Evaluator<'a> {
    pub fn new(o: &'a Object, mesh: MeshId) -> Self {
        let ops = &o.state.paint.ops;
        let world = ops
            .iter()
            .map(|op| {
                op_node(o, op.node, mesh)
                    .map(|n| o.world_matrix(n))
                    .unwrap_or(Mat4::IDENTITY)
            })
            .collect();
        Evaluator { ops, world }
    }

    /// Color of a face (by its paint slot) at local point `p`.
    pub fn color(&self, slot: Option<u16>, p: Vec3) -> Rgba {
        let Some(i) = slot.map(|s| s as usize).filter(|&i| i < self.ops.len()) else {
            return Rgba::UNPAINTED;
        };
        match &self.ops[i].kind {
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
                lerp_color(*from, *to, t)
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
        }
    }
}

/// Color of each face at its centroid (texture mode), for conversion to palette mode.
pub fn face_colors(o: &Object, mesh: MeshId) -> BTreeMap<FaceId, Rgba> {
    let Some(m) = o.state.meshes.get(&mesh) else {
        return BTreeMap::new();
    };
    let ev = Evaluator::new(o, mesh);
    m.faces()
        .map(|(f, face)| (f, ev.color(face.paint, m.face_centroid(face))))
        .collect()
}

/// Statistics of a bake.
#[derive(Debug, Clone, Copy, Default)]
pub struct BakeStats {
    pub texels_painted: usize,
    pub faces_baked: usize,
    pub faces_without_uvs: usize,
}

/// Bake the object's texture-mode paint into a `res`×`res` texture with `padding` px of
/// border dilation. Texel (0,0) is kept unpainted when no island covers it: faces
/// without UVs are exported pointing there.
pub fn bake(o: &Object, res: u32, padding: u32) -> (Texture, BakeStats) {
    let n = (res * res) as usize;
    let mut tex = Texture {
        width: res,
        height: res,
        rgba: vec![Rgba::UNPAINTED.0; n],
    };
    let mut covered = vec![false; n];
    let mut stats = BakeStats::default();
    let rf = res as f32;
    for (mid, mesh) in &o.state.meshes {
        let ev = Evaluator::new(o, *mid);
        for (_, face) in mesh.faces() {
            let Some(uv) = face.uvs.as_ref() else {
                stats.faces_without_uvs += 1;
                continue;
            };
            stats.faces_baked += 1;
            let pts = mesh.face_points(face);
            for t in mf_core::triangulate::triangulate(&pts) {
                let q = [uv[t[0]] * rf, uv[t[1]] * rf, uv[t[2]] * rf];
                let p = [pts[t[0]], pts[t[1]], pts[t[2]]];
                raster(&q, res, |x, y, b| {
                    let i = (y * res + x) as usize;
                    let point = p[0] * b[0] + p[1] * b[1] + p[2] * b[2];
                    tex.rgba[i] = ev.color(face.paint, point).0;
                    if !covered[i] {
                        covered[i] = true;
                        stats.texels_painted += 1;
                    }
                });
            }
        }
    }
    let corner_free = !covered[0];
    dilate(&mut tex, &mut covered, padding);
    if corner_free {
        tex.rgba[0] = Rgba::UNPAINTED.0;
    }
    (tex, stats)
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

/// The baked texture of the object's current version (cached on the object).
pub fn baked(o: &Object) -> Arc<Texture> {
    let mut cache = o.bake_cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((v, t)) = cache.as_ref()
        && *v == o.version
    {
        return t.clone();
    }
    let (t, _) = bake(o, o.state.paint.resolution, o.state.paint.padding);
    let t = Arc::new(t);
    *cache = Some((o.version, t.clone()));
    t
}

/// Bake now (refreshing the cache) and return the statistics too.
pub fn bake_with_stats(o: &Object) -> (Arc<Texture>, BakeStats) {
    let (t, s) = bake(o, o.state.paint.resolution, o.state.paint.padding);
    let t = Arc::new(t);
    *o.bake_cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((o.version, t.clone()));
    (t, s)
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
    use mf_scene::paint::PaintMode;

    fn object_with_plane() -> Object {
        let mut o = Object::new("t").unwrap();
        let root = o.root();
        let m = o.mesh_mut(root);
        mf_core::primitives::create_plane(m, Mat4::IDENTITY, [2.0, 2.0], [2, 2]).unwrap();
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
        o.state.paint.ops.push(PaintOp {
            node: None,
            kind: PaintKind::Fill {
                color: Rgba([255, 0, 0, 255]),
            },
        });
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

    #[test]
    fn noise_is_deterministic_and_bounded() {
        for i in 0..100 {
            let p = Vec3::new(i as f32 * 0.37, i as f32 * 0.11, -(i as f32) * 0.23);
            let a = fbm(p, 7);
            assert_eq!(a, fbm(p, 7));
            assert!((0.0..=1.0).contains(&a));
        }
        assert_ne!(fbm(Vec3::splat(0.5), 1), fbm(Vec3::splat(0.5), 2));
    }
}
