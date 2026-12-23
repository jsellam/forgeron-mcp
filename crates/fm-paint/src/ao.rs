//! Ambient occlusion of baked texels: rays over the hemisphere of each texel's face
//! against every triangle of the object, through a bounding volume hierarchy.

use crate::{Sample, normal_to_world};
use fm_scene::{MeshId, Object};
use glam::{Mat4, Vec3};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// Rays per texel.
const RAYS: usize = 32;
/// Triangles per leaf at most.
const LEAF: usize = 4;

#[derive(Debug, Clone, Copy)]
struct Aabb {
    min: Vec3,
    max: Vec3,
}

impl Aabb {
    fn empty() -> Aabb {
        Aabb {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        }
    }

    fn grow(&mut self, p: Vec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }

    /// Whether the ray enters the box before `max_t`.
    fn hit(&self, o: Vec3, inv: Vec3, max_t: f32) -> bool {
        let t0 = (self.min - o) * inv;
        let t1 = (self.max - o) * inv;
        let near = t0.min(t1).max_element().max(0.0);
        let far = t0.max(t1).min_element().min(max_t);
        near <= far
    }
}

#[derive(Debug, Clone, Copy)]
struct Node {
    bounds: Aabb,
    /// Leaf: first triangle and count; inner: left child index (right is `start + 1`
    /// of the pair allocated together) and count 0.
    start: u32,
    count: u32,
}

/// A bounding volume hierarchy over world-space triangles.
pub struct Bvh {
    tris: Vec<[Vec3; 3]>,
    nodes: Vec<Node>,
}

impl Bvh {
    pub fn new(mut tris: Vec<[Vec3; 3]>) -> Bvh {
        let mut nodes = Vec::with_capacity(tris.len() * 2 / LEAF + 1);
        nodes.push(Node {
            bounds: Aabb::empty(),
            start: 0,
            count: tris.len() as u32,
        });
        if !tris.is_empty() {
            build(&mut tris, &mut nodes, 0);
        }
        Bvh { tris, nodes }
    }

    /// Distance to the nearest triangle hit along `dir` (unit) within `max_t`.
    pub fn occluded(&self, origin: Vec3, dir: Vec3, max_t: f32) -> Option<f32> {
        if self.tris.is_empty() {
            return None;
        }
        let inv = Vec3::ONE / dir;
        let mut best = max_t;
        let mut hit = false;
        let mut stack = vec![0u32];
        while let Some(i) = stack.pop() {
            let n = self.nodes[i as usize];
            if !n.bounds.hit(origin, inv, best) {
                continue;
            }
            if n.count > 0 {
                for t in &self.tris[n.start as usize..(n.start + n.count) as usize] {
                    if let Some(d) = intersect(origin, dir, t)
                        && d < best
                    {
                        best = d;
                        hit = true;
                    }
                }
            } else {
                stack.push(n.start);
                stack.push(n.start + 1);
            }
        }
        hit.then_some(best)
    }
}

fn build(tris: &mut [[Vec3; 3]], nodes: &mut Vec<Node>, i: usize) {
    let (start, count) = (nodes[i].start as usize, nodes[i].count as usize);
    let slice = &mut tris[start..start + count];
    let mut b = Aabb::empty();
    let mut cb = Aabb::empty();
    for t in slice.iter() {
        for p in t {
            b.grow(*p);
        }
        cb.grow((t[0] + t[1] + t[2]) / 3.0);
    }
    nodes[i].bounds = b;
    if count <= LEAF {
        return;
    }
    let ext = cb.max - cb.min;
    let axis = if ext.x >= ext.y && ext.x >= ext.z {
        0
    } else if ext.y >= ext.z {
        1
    } else {
        2
    };
    let key = |t: &[Vec3; 3]| (t[0][axis] + t[1][axis] + t[2][axis]) / 3.0;
    slice.sort_by(|a, b| key(a).total_cmp(&key(b)));
    let half = count / 2;
    let left = nodes.len();
    nodes.push(Node {
        bounds: Aabb::empty(),
        start: start as u32,
        count: half as u32,
    });
    nodes.push(Node {
        bounds: Aabb::empty(),
        start: (start + half) as u32,
        count: (count - half) as u32,
    });
    nodes[i].start = left as u32;
    nodes[i].count = 0;
    build(tris, nodes, left);
    build(tris, nodes, left + 1);
}

/// Möller-Trumbore, both sides; distance along the ray if hit in front.
fn intersect(o: Vec3, d: Vec3, t: &[Vec3; 3]) -> Option<f32> {
    let e1 = t[1] - t[0];
    let e2 = t[2] - t[0];
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - t[0];
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let dist = e2.dot(q) * inv;
    (dist > 1e-6).then_some(dist)
}

/// Fixed cosine-weighted directions around +Z (Fibonacci spiral).
fn hemisphere() -> [Vec3; RAYS] {
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    std::array::from_fn(|k| {
        let u = (k as f32 + 0.5) / RAYS as f32;
        let r = u.sqrt();
        let phi = k as f32 * golden;
        Vec3::new(r * phi.cos(), r * phi.sin(), (1.0 - u).sqrt())
    })
}

/// Occlusion in 0-1 at `p` on a face of unit normal `n`.
fn occlusion_at(bvh: &Bvh, dirs: &[Vec3; RAYS], p: Vec3, n: Vec3, radius: f32, eps: f32) -> f32 {
    let (a, b) = n.any_orthonormal_pair();
    let origin = p + n * eps;
    let sum: f32 = dirs
        .iter()
        .map(|d| {
            let dir = a * d.x + b * d.y + n * d.z;
            bvh.occluded(origin, dir, radius)
                .map_or(0.0, |t| 1.0 - t / radius)
        })
        .sum();
    sum / RAYS as f32
}

/// AO radius of each face that has AO (`strength > 0`), by mesh.
fn ao_faces(o: &Object) -> BTreeMap<MeshId, BTreeMap<u32, f32>> {
    let mut out: BTreeMap<MeshId, BTreeMap<u32, f32>> = BTreeMap::new();
    for (mid, mesh) in &o.state.meshes {
        for (fid, face) in mesh.faces() {
            let Some(op) = face.paint.and_then(|s| o.state.paint.ops.get(s as usize)) else {
                continue;
            };
            let f = o.state.paint.finish.resolve(&op.finish);
            if f.ao.strength > 0.0 {
                out.entry(*mid)
                    .or_default()
                    .insert(fid, f.ao.radius.max(1e-4));
            }
        }
    }
    out
}

/// World matrix of each mesh's first user (D46).
fn mesh_worlds(o: &Object) -> BTreeMap<MeshId, Mat4> {
    o.state
        .meshes
        .keys()
        .filter_map(|m| o.mesh_users(*m).first().map(|&n| (*m, o.world_matrix(n))))
        .collect()
}

fn hash_mat(m: &Mat4, h: &mut impl Hasher) {
    for v in m.to_cols_array() {
        v.to_bits().hash(h);
    }
}

/// Everything the occlusion depends on.
fn cache_key(o: &Object, res: u32, faces: &BTreeMap<MeshId, BTreeMap<u32, f32>>) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    res.hash(&mut h);
    for (mid, mesh) in &o.state.meshes {
        mid.hash(&mut h);
        for (vid, p) in mesh.vertices() {
            vid.hash(&mut h);
            p.to_array().map(f32::to_bits).hash(&mut h);
        }
        for (fid, f) in mesh.faces() {
            fid.hash(&mut h);
            f.verts.hash(&mut h);
            if let Some(uv) = &f.uvs {
                for c in uv {
                    c.to_array().map(f32::to_bits).hash(&mut h);
                }
            }
        }
    }
    for id in o.state.nodes.keys() {
        id.hash(&mut h);
        o.node(*id).mesh.hash(&mut h);
        o.effective_visible(*id).hash(&mut h);
        hash_mat(&o.world_matrix(*id), &mut h);
    }
    for (mid, fs) in faces {
        mid.hash(&mut h);
        for (f, r) in fs {
            f.hash(&mut h);
            r.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

/// Occlusion (0-1) per texel index, NaN where not computed; `None` when no face has
/// AO. Cached on the object by [`cache_key`].
pub(crate) fn occlusion(o: &Object, samples: &[Sample], res: u32) -> Option<Arc<Vec<f32>>> {
    use rayon::prelude::*;
    let faces = ao_faces(o);
    if faces.is_empty() {
        return None;
    }
    let key = cache_key(o, res, &faces);
    let mut cache = o.ao_cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, v)) = cache.as_ref()
        && *k == key
    {
        return Some(v.clone());
    }
    let worlds = mesh_worlds(o);
    let mut tris = Vec::new();
    let mut bounds = Aabb::empty();
    for id in o.state.nodes.keys() {
        // hidden nodes are not exported, so they cast nothing
        if !o.effective_visible(*id) {
            continue;
        }
        let Some(m) = o.node(*id).mesh.and_then(|m| o.state.meshes.get(&m)) else {
            continue;
        };
        let w = o.world_matrix(*id);
        for (_, face) in m.faces() {
            let pts: Vec<Vec3> = m
                .face_points(face)
                .iter()
                .map(|p| w.transform_point3(*p))
                .collect();
            for p in &pts {
                bounds.grow(*p);
            }
            for t in fm_core::triangulate::triangulate(&pts) {
                tris.push([pts[t[0]], pts[t[1]], pts[t[2]]]);
            }
        }
    }
    let eps = 1e-4 * (bounds.max - bounds.min).length().max(1e-3);
    let bvh = Bvh::new(tris);
    let dirs = hemisphere();
    let normals: BTreeMap<(MeshId, u32), Vec3> = faces
        .iter()
        .flat_map(|(mid, fs)| {
            let mesh = &o.state.meshes[mid];
            let w = worlds.get(mid).copied().unwrap_or(Mat4::IDENTITY);
            fs.keys().map(move |&f| {
                let n = mesh.face(f).map(|x| mesh.face_normal(x)).unwrap_or(Vec3::Y);
                ((*mid, f), normal_to_world(w, n))
            })
        })
        .collect();
    let values: Vec<Option<f32>> = samples
        .par_iter()
        .map(|s| {
            let r = *faces.get(&s.mesh)?.get(&s.face)?;
            let w = worlds.get(&s.mesh).copied().unwrap_or(Mat4::IDENTITY);
            let n = normals[&(s.mesh, s.face)];
            Some(occlusion_at(
                &bvh,
                &dirs,
                w.transform_point3(s.local),
                n,
                r,
                eps,
            ))
        })
        .collect();
    let mut out = vec![f32::NAN; (res * res) as usize];
    for (s, v) in samples.iter().zip(values) {
        out[s.index as usize] = v.unwrap_or(f32::NAN);
    }
    let out = Arc::new(out);
    *cache = Some((key, out.clone()));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bvh_finds_nearest_hit() {
        let quad = |z: f32| {
            [
                [
                    Vec3::new(-1.0, -1.0, z),
                    Vec3::new(1.0, -1.0, z),
                    Vec3::new(1.0, 1.0, z),
                ],
                [
                    Vec3::new(-1.0, -1.0, z),
                    Vec3::new(1.0, 1.0, z),
                    Vec3::new(-1.0, 1.0, z),
                ],
            ]
        };
        let mut tris: Vec<[Vec3; 3]> = (1..20).flat_map(|i| quad(i as f32)).collect();
        tris.reverse();
        let bvh = Bvh::new(tris);
        assert_eq!(bvh.occluded(Vec3::ZERO, Vec3::Z, 100.0), Some(1.0));
        assert_eq!(bvh.occluded(Vec3::ZERO, Vec3::Z, 0.5), None);
        assert_eq!(bvh.occluded(Vec3::ZERO, -Vec3::Z, 100.0), None);
        assert_eq!(bvh.occluded(Vec3::new(5.0, 0.0, 0.0), Vec3::Z, 100.0), None);
    }
}
