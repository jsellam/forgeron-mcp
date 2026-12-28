//! Edge classification and edge-band masks (highlights on convex edges, creases in
//! concave ones).

use crate::generators::fbm;
use fm_core::mesh::Face;
use fm_core::normals::corner_normals;
use fm_core::{FaceId, Mesh, Topology, VertId};
use fm_scene::paint::{EdgeFinish, Falloff};
use glam::{Mat4, Vec3};
use std::collections::{BTreeMap, HashMap};

/// One boundary edge of a face, in the mesh's local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceEdge {
    pub a: Vec3,
    pub b: Vec3,
    /// Angle between the two faces' normals, in degrees (180 for boundary edges).
    pub dihedral_deg: f32,
    /// The neighbor lies behind this face's plane (boundary edges count as convex).
    pub convex: bool,
    /// Sharp or boundary: counts whatever the angle.
    pub forced: bool,
    /// Both faces are smooth-shaded.
    pub both_smooth: bool,
    /// The neighbor's normal, `None` on a border.
    pub other: Option<Vec3>,
    /// The neighbor, `None` on a border.
    pub neighbor: Option<FaceId>,
}

impl FaceEdge {
    /// Whether the edge gets a highlight or crease at minimum angle `angle`.
    pub fn qualifies(&self, angle: f32) -> bool {
        self.forced || (self.dihedral_deg > angle && !self.both_smooth)
    }

    /// Whether there is anything to round at minimum angle `angle`: not on a border, nor on a
    /// sharp mark between two faces that lie flat.
    pub fn rounds(&self, angle: f32) -> bool {
        self.qualifies(angle) && self.neighbor.is_some() && self.dihedral_deg > FLAT
    }
}

/// Two faces less than this many degrees apart are one flat surface.
const FLAT: f32 = 1.0;

/// The boundary edges of every face of a mesh.
#[derive(Debug, Default)]
pub struct FaceEdges {
    map: BTreeMap<FaceId, Vec<FaceEdge>>,
}

impl FaceEdges {
    pub fn new(mesh: &Mesh) -> FaceEdges {
        let topo = Topology::new(mesh);
        let mut map = BTreeMap::new();
        for (fid, face) in mesh.faces() {
            let n = mesh.face_normal(face);
            let mut list = Vec::with_capacity(face.len());
            for (va, vb) in face.half_edges() {
                let (Some(a), Some(b)) = (mesh.vertex(va), mesh.vertex(vb)) else {
                    continue;
                };
                let sharp = mesh.edge_between(va, vb).is_some_and(|e| e.sharp);
                let other = topo
                    .edge_faces(va, vb)
                    .into_iter()
                    .find(|&g| g != fid)
                    .and_then(|g| Some((g, mesh.face(g)?)));
                let e = match other {
                    None => FaceEdge {
                        a,
                        b,
                        dihedral_deg: 180.0,
                        convex: true,
                        forced: true,
                        both_smooth: false,
                        other: None,
                        neighbor: None,
                    },
                    Some((id, g)) => {
                        let ng = mesh.face_normal(g);
                        FaceEdge {
                            a,
                            b,
                            dihedral_deg: n.dot(ng).clamp(-1.0, 1.0).acos().to_degrees(),
                            convex: (mesh.face_centroid(g) - a).dot(n) <= 1e-6,
                            forced: sharp,
                            both_smooth: face.smooth && g.smooth,
                            other: Some(ng),
                            neighbor: Some(id),
                        }
                    }
                };
                list.push(e);
            }
            map.insert(fid, list);
        }
        FaceEdges { map }
    }

    pub fn of(&self, f: FaceId) -> &[FaceEdge] {
        self.map.get(&f).map(Vec::as_slice).unwrap_or(&[])
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Distance from `p` to the segment `a`-`b`, and how far along it the nearest point is (0-1).
fn segment_distance(p: Vec3, a: Vec3, b: Vec3) -> (f32, f32) {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
    ((p - (a + ab * t)).length(), t)
}

/// (highlight, crease) masks in 0-1 at local point `p_local` of a face with `edges`,
/// distances measured in world space through `world`.
pub fn masks(edges: &[FaceEdge], fin: &EdgeFinish, world: Mat4, p_local: Vec3) -> (f32, f32) {
    let p = world.transform_point3(p_local);
    let width = fin.width.max(1e-5);
    let w = width * (1.0 - fin.irregularity.clamp(0.0, 1.0) * fbm(p / (width * 3.0), 17));
    let (mut hi, mut cr) = (0.0f32, 0.0f32);
    for e in edges.iter().filter(|e| e.qualifies(fin.angle)) {
        let (wanted, current) = if e.convex {
            (fin.highlight > 0.0, hi)
        } else {
            (fin.crease > 0.0, cr)
        };
        if !wanted {
            continue;
        }
        let (d, _) = segment_distance(p, world.transform_point3(e.a), world.transform_point3(e.b));
        if d >= w {
            continue;
        }
        let m = match fin.falloff {
            Falloff::Hard => 1.0 - smoothstep(0.85 * w, w, d),
            Falloff::Soft => 1.0 - smoothstep(0.0, w, d),
        };
        if m > current {
            if e.convex {
                hi = m;
            } else {
                cr = m;
            }
        }
    }
    (hi, cr)
}

/// A weighted sum of normals to bend another one toward.
#[derive(Debug, Clone, Copy, Default)]
struct Pull {
    sum: Vec3,
    shares: f32,
    /// The largest weight.
    most: f32,
}

impl Pull {
    /// Adds the normal `n` of something at distance `d`, which weighs 1 there and 0 from
    /// `round` on. Its share has no limit near it: at distance 0, only that one counts.
    fn add(&mut self, n: Vec3, d: f32, round: f32) {
        let w = 1.0 - d / round;
        if w > 0.0 {
            let share = w / (d / round).max(1e-6);
            self.sum += n * share;
            self.shares += share;
            self.most = self.most.max(w);
        }
    }

    fn bend(&self, base: Vec3) -> Vec3 {
        if self.shares > 0.0 {
            base.lerp(self.sum / self.shares, self.most)
        } else {
            base
        }
    }
}

/// An edge to round, with what both its faces show on it.
#[derive(Debug, Clone)]
struct Crease {
    ends: [Vec3; 2],
    /// Shading normals of its two faces, each at both ends.
    normals: [[Vec3; 2]; 2],
    /// The normals to show at both ends.
    corners: [Vec3; 2],
}

impl Crease {
    /// The distance to the world point `p`, and the normal to show at the nearest point.
    fn nearest(&self, round: f32, world: Mat4, p: Vec3) -> Option<(f32, Vec3)> {
        let [a, b] = self.ends.map(|e| world.transform_point3(e));
        let (d, t) = segment_distance(p, a, b);
        if d >= round {
            return None;
        }
        let mut n = Vec3::ZERO;
        for [start, end] in self.normals {
            n += start.lerp(end, t).normalize_or_zero();
        }
        let length = a.distance(b);
        let mut pull = Pull::default();
        pull.add(self.corners[0], length * t, round);
        pull.add(self.corners[1], length * (1.0 - t), round);
        Some((d, pull.bend(n)))
    }
}

/// The edges to round of a mesh.
///
/// What an edge or a vertex shows is found here once, for all the faces around it. Faces that
/// each added up their neighbors would not agree: around a cap, all the sides are neighbors,
/// while a side only sees the next ones.
#[derive(Debug, Default)]
pub struct Creases {
    creases: Vec<Crease>,
    /// The creases near each face that has rounded edges.
    near: BTreeMap<FaceId, Vec<usize>>,
}

impl Creases {
    /// For the faces that have an `angle` for rounded edges.
    pub fn new(mesh: &Mesh, edges: &FaceEdges, angle: impl Fn(FaceId) -> Option<f32>) -> Creases {
        let normals = corner_normals(mesh);
        let mut out = Creases::default();
        let mut angles: BTreeMap<u32, Vec<FaceId>> = BTreeMap::new();
        for (f, _) in mesh.faces() {
            if let Some(a) = angle(f) {
                angles.entry(a.to_bits()).or_default().push(f);
            }
        }
        for (angle, faces) in angles {
            let mut near = out.add(mesh, edges, &normals, f32::from_bits(angle));
            for f in faces {
                out.near.extend(near.remove(&f).map(|list| (f, list)));
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.near.is_empty()
    }

    /// Adds the edges that qualify at `angle`, and returns those near each face.
    fn add(
        &mut self,
        mesh: &Mesh,
        edges: &FaceEdges,
        normals: &HashMap<FaceId, Vec<Vec3>>,
        angle: f32,
    ) -> BTreeMap<FaceId, Vec<usize>> {
        // Each edge once, by its vertices and its faces.
        let mut known: HashMap<[u32; 4], usize> = HashMap::new();
        let mut at: BTreeMap<VertId, Vec<(FaceId, usize)>> = BTreeMap::new();
        for (f, face) in mesh.faces() {
            for (i, e) in edges.of(f).iter().enumerate() {
                at.entry(face.verts[i]).or_default().push((f, i));
                let (Some(g), true) = (e.neighbor, e.qualifies(angle)) else {
                    continue;
                };
                let key = crease_key(&face.verts, i, f, g);
                if known.contains_key(&key) {
                    continue;
                }
                let verts = [key[0], key[1]];
                let shown = |f: FaceId| {
                    let corner = |v| mesh.face(f)?.corner_of(v);
                    verts.map(|v| corner(v).map_or(Vec3::ZERO, |c| normals[&f][c]))
                };
                let sides = [shown(f), shown(g)];
                // A mark on a flat surface is no crease: it would pull the rounding of the
                // edges it runs into back to the flat normal. Smooth faces can lie flat and
                // still be shaded apart.
                let same = |k: usize| sides[0][k].angle_between(sides[1][k]).to_degrees() <= FLAT;
                if !e.rounds(angle) && same(0) && same(1) {
                    continue;
                }
                known.insert(key, self.creases.len());
                self.creases.push(Crease {
                    ends: verts.map(|v| mesh.vertex(v).unwrap_or_default()),
                    normals: sides,
                    corners: [Vec3::ZERO; 2],
                });
            }
        }

        let mut near: BTreeMap<FaceId, Vec<usize>> = BTreeMap::new();
        for (v, around) in &at {
            // Each edge between two faces around the vertex, seen from both.
            let place: HashMap<FaceId, usize> =
                around.iter().enumerate().map(|(k, a)| (a.0, k)).collect();
            let mut links: Vec<Link> = Vec::new();
            for (k, (f, c)) in around.iter().enumerate() {
                let Some(face) = mesh.face(*f) else { continue };
                for i in [*c, (*c + face.len() - 1) % face.len()] {
                    let e = &edges.of(*f)[i];
                    if let Some(g) = e.neighbor
                        && let Some(j) = place.get(&g)
                    {
                        links.push((k, *j, e, crease_key(&face.verts, i, *f, g)));
                    }
                }
            }
            let crease = |l: &Link| known.contains_key(&l.3);
            if !links.iter().any(crease) {
                continue;
            }
            let joined = |by: &dyn Fn(&Link) -> bool| {
                let links = links.iter().filter(|l| by(l));
                groups(around.len(), links.map(|l| (l.0, l.1)))
            };

            // The vertex shows the sum of its surfaces, cut where the faces around it make a
            // corner: one surface goes on across a sharp mark between aligned faces. In a
            // surface each face counts for its angle there, so it does not matter how it is cut.
            // Parts of the mesh that only touch at the vertex stay apart.
            let part = joined(&|_| true);
            let surface = joined(&|l| !(crease(l) && l.2.dihedral_deg > angle));
            let mut sums = vec![Vec3::ZERO; around.len()];
            for (k, (f, c)) in around.iter().enumerate() {
                let turn = mesh
                    .face(*f)
                    .map_or(0.0, |face| corner_angle(mesh, face, *c));
                sums[surface[k]] += normals[f][*c] * turn;
            }
            let mut shown = vec![Vec3::ZERO; around.len()];
            for (k, sum) in sums.iter().enumerate() {
                shown[part[k]] += sum.normalize_or_zero();
            }

            // Faces with no rounded edge between them see the same edges, or the normal would
            // change from one to the next.
            let side = joined(&|l| !crease(l));
            let mut seen: Vec<Vec<usize>> = vec![Vec::new(); around.len()];
            for (k, _, _, key) in &links {
                let Some(id) = known.get(key) else { continue };
                self.creases[*id].corners[usize::from(key[0] != *v)] = shown[part[*k]];
                seen[side[*k]].push(*id);
            }
            for (k, (f, _)) in around.iter().enumerate() {
                if !seen[side[k]].is_empty() {
                    near.entry(*f).or_default().extend(&seen[side[k]]);
                }
            }
        }
        for list in near.values_mut() {
            list.sort_unstable();
            list.dedup();
        }
        near
    }

    /// The normal at local point `p_local` of the face `f`, where its own is `base`, bent as if
    /// the edges that qualify were rounded over `round` meters (measured in world space through
    /// `world`).
    ///
    /// Each edge pulls it toward the sum of the normals of its two faces, and toward the sum of
    /// all the surfaces that meet at its ends, with a weight of 1 on it and 0 from `round` on.
    /// On the edge only that sum is left, so both faces show the same normal there.
    pub fn rounded(&self, f: FaceId, base: Vec3, round: f32, world: Mat4, p_local: Vec3) -> Vec3 {
        let Some(near) = self.near.get(&f).filter(|_| round > 0.0) else {
            return base;
        };
        let p = world.transform_point3(p_local);
        let mut pull = Pull::default();
        for id in near {
            if let Some((d, n)) = self.creases[*id].nearest(round, world, p) {
                pull.add(n, d, round);
            }
        }
        pull.bend(base).normalize_or(base)
    }
}

/// An edge between two of the faces around a vertex, by their places in the list of these, with
/// its [`crease_key`].
type Link<'a> = (usize, usize, &'a FaceEdge, [u32; 4]);

/// What identifies the edge `i` of a face `f` with these `verts`, next to the face `g`: the same
/// from both.
fn crease_key(verts: &[VertId], i: usize, f: FaceId, g: FaceId) -> [u32; 4] {
    let (a, b) = (verts[i], verts[(i + 1) % verts.len()]);
    [a.min(b), a.max(b), f.min(g), f.max(g)]
}

fn corner_angle(mesh: &Mesh, face: &Face, c: usize) -> f32 {
    let n = face.len();
    let [before, at, after] =
        [c + n - 1, c, c + 1].map(|i| mesh.vertex(face.verts[i % n]).unwrap_or_default());
    let (u, v) = (before - at, after - at);
    u.cross(v).length().atan2(u.dot(v))
}

/// The group of each of `n` items, as the index of one of them, where linked ones are together.
fn groups(n: usize, links: impl Iterator<Item = (usize, usize)>) -> Vec<usize> {
    let mut up: Vec<usize> = (0..n).collect();
    fn root(up: &mut [usize], mut i: usize) -> usize {
        while up[i] != i {
            up[i] = up[up[i]];
            i = up[i];
        }
        i
    }
    for (a, b) in links {
        let (a, b) = (root(&mut up, a), root(&mut up, b));
        up[a.max(b)] = a.min(b);
    }
    (0..n).map(|i| root(&mut up, i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_core::primitives::{create_box, create_cone, create_cylinder};
    use glam::{Vec2, Vec3Swizzles};

    /// Flat faces with these corners.
    fn flat(points: &[Vec3], faces: &[[u32; 4]]) -> Mesh {
        let mut m = Mesh::new();
        points.iter().for_each(|p| _ = m.add_vertex(*p));
        for verts in faces {
            m.add_face(Face {
                verts: verts.to_vec(),
                uvs: None,
                smooth: false,
                paint: None,
            })
            .unwrap();
        }
        m
    }

    #[test]
    fn an_edge_cut_in_two_rounds_like_a_whole_one() {
        let (whole, cut) = (cube([1, 1, 1]), cube([2, 1, 1]));
        for x in [-0.5, -0.4, -0.05, 0.0, 0.01, 0.09, 0.4] {
            for z in [0.0, 0.05, 0.09, 0.15] {
                let at = |m: &Mesh| {
                    let mut tops = m.faces().filter(|(_, face)| {
                        m.face_normal(face).y > 0.9 && (m.face_centroid(face).x - x).abs() <= 0.5
                    });
                    let top = tops.next().unwrap().0;
                    Bent::new(m, ROUND).at(top, Vec3::Y, Vec3::new(x, 0.5, 0.5 - z))
                };
                assert!(at(&whole).distance(at(&cut)) < 1e-5, "{x} {z}");
            }
        }
    }

    #[test]
    fn a_sharp_mark_on_a_flat_face_does_not_dent_the_band() {
        // The top of a box, whole, then cut in two with the cut marked sharp. The sides too are
        // cut there.
        let whole = cube([1, 1, 1]);
        let mut cut = cube([2, 1, 1]);
        let ids: Vec<u32> = cut.edges().map(|(e, _)| e).collect();
        for e in ids {
            let ends = cut.edge(e).unwrap().v.map(|v| cut.vertex(v).unwrap());
            if ends.iter().all(|p| p.x.abs() < 1e-6) {
                cut.edge_mut(e).unwrap().sharp = true;
            }
        }
        let bent = [Bent::new(&whole, ROUND), Bent::new(&cut, ROUND)];
        for n in [Vec3::Y, Vec3::Z] {
            // Across the edge between the top and the front, on either face.
            let down = Vec3::Y + Vec3::Z - n;
            for x in [-0.3, -0.05, -0.001, 0.001, 0.02, 0.09] {
                for d in [0.0, 0.01, 0.05, 0.09, 0.2] {
                    let p = Vec3::new(x, 0.5, 0.5) - down * d;
                    let [a, b] = bent.each_ref().map(|bent| {
                        let mut faces = bent.mesh.faces().filter(|(_, f)| {
                            bent.mesh.face_normal(f).dot(n) > 0.9
                                && (bent.mesh.face_centroid(f).x - x).abs() <= 0.5
                        });
                        bent.at(faces.next().unwrap().0, n, p)
                    });
                    let apart = a.angle_between(b).to_degrees();
                    assert!(apart < 0.1, "{apart} degrees apart at {p}");
                }
            }
        }
    }

    #[test]
    fn borders_are_not_rounded() {
        let points = [Vec3::ZERO, Vec3::Z, Vec3::Z + Vec3::X, Vec3::X];
        let alone = flat(&points, &[[0, 1, 2, 3]]);
        let n = Bent::new(&alone, 0.2).at(0, Vec3::Y, Vec3::ZERO);
        assert_eq!(n, Vec3::Y);
        // Nor does a face folded onto its neighbor lose its normal.
        let folded = flat(&points, &[[0, 1, 2, 3], [3, 2, 1, 0]]);
        let n = Bent::new(&folded, 0.2).at(0, Vec3::Y, Vec3::X * 0.5);
        assert_eq!(n, Vec3::Y);
    }

    const ROUND: f32 = 0.1;

    /// The rounded normals of a mesh, as the bake asks for them.
    struct Bent<'a> {
        mesh: &'a Mesh,
        creases: Creases,
        normals: HashMap<FaceId, Vec<Vec3>>,
        round: f32,
    }

    impl<'a> Bent<'a> {
        fn new(mesh: &'a Mesh, round: f32) -> Self {
            Bent {
                mesh,
                creases: Creases::new(mesh, &FaceEdges::new(mesh), |_| Some(30.0)),
                normals: corner_normals(mesh),
                round,
            }
        }

        /// At `p` on the face `f`, where its shading normal is `base`.
        fn at(&self, f: FaceId, base: Vec3, p: Vec3) -> Vec3 {
            self.creases.rounded(f, base, self.round, Mat4::IDENTITY, p)
        }

        /// At `t` of the way from vertex `a` to vertex `b` of the face `f`, on their edge.
        fn along(&self, f: FaceId, [a, b]: [u32; 2], t: f32) -> Vec3 {
            let verts = &self.mesh.face(f).unwrap().verts;
            let corner = |v| verts.iter().position(|w| *w == v).unwrap();
            let base = self.normals[&f][corner(a)].lerp(self.normals[&f][corner(b)], t);
            let at = |v| self.mesh.vertex(v).unwrap();
            self.at(f, base.normalize(), at(a).lerp(at(b), t))
        }

        /// The largest angle, in degrees, between what the two faces of an edge show on it, at
        /// `ts` of its length from either end. Edges that are not rounded do not count.
        fn worst(&self, ts: &[f32]) -> f32 {
            let topo = Topology::new(self.mesh);
            let mut worst = 0f32;
            for (f, face) in self.mesh.faces() {
                for (a, b) in face.half_edges() {
                    for g in topo.edge_faces(a, b).into_iter().filter(|g| *g != f) {
                        let sharp = self.mesh.edge_between(a, b).is_some_and(|e| e.sharp);
                        if !sharp && self.keeps_its_break(f, g) {
                            continue;
                        }
                        // From both ends, as `f` and `g` go along the edge in opposite ways.
                        for t in ts {
                            let (m, n) = (self.along(f, [a, b], *t), self.along(g, [a, b], *t));
                            let gap = m.angle_between(n).to_degrees();
                            assert!(gap.is_finite(), "{m} and {n}");
                            worst = worst.max(gap);
                        }
                    }
                }
            }
            worst
        }

        /// Two flat faces less than 30 degrees apart meet at an edge that is not rounded.
        fn keeps_its_break(&self, f: FaceId, g: FaceId) -> bool {
            let of = |f| self.mesh.face(f).unwrap();
            let angle = self
                .mesh
                .face_normal(of(f))
                .angle_between(self.mesh.face_normal(of(g)));
            let flat = !of(f).smooth && !of(g).smooth;
            flat && (0.001..30f32.to_radians()).contains(&angle)
        }
    }

    fn cylinder(sides: u32, smooth: bool) -> Mesh {
        let mut m = Mesh::new();
        create_cylinder(&mut m, Mat4::IDENTITY, 0.5, 1.0, sides, true).unwrap();
        for f in m.face_ids() {
            let side = m.face_normal(m.face(f).unwrap()).y.abs() < 0.5;
            m.face_mut(f).unwrap().smooth = side && smooth;
        }
        m
    }

    fn cube(segments: [u32; 3]) -> Mesh {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0; 3], segments).unwrap();
        m
    }

    /// Smooth sides around this outline (x and z, at y = 0 and 1), between two flat caps.
    fn extruded(outline: &[Vec2]) -> Mesh {
        let mut m = Mesh::new();
        let [low, high] = [0.0, 1.0].map(|y| {
            let verts = outline.iter().map(|p| m.add_vertex(Vec3::new(p.x, y, p.y)));
            verts.collect::<Vec<u32>>()
        });
        let n = outline.len();
        let sides = (0..n).map(|i| {
            let j = (i + 1) % n;
            (vec![low[i], low[j], high[j], high[i]], true)
        });
        let caps = [
            (low.iter().rev().copied().collect(), false),
            (high.clone(), false),
        ];
        for (verts, smooth) in sides.chain(caps).collect::<Vec<_>>() {
            let (uvs, paint) = (None, None);
            m.add_face(Face {
                verts,
                uvs,
                smooth,
                paint,
            })
            .unwrap();
        }
        assert!(m.faces().all(|(_, f)| {
            // Outward: away from the middle, which is in the shape.
            m.face_normal(f)
                .dot(m.face_points(f)[0] - Vec3::new(0.0, 0.5, 0.0))
                > 0.0
        }));
        m
    }

    /// Marks the upright edge at the vertex `v` of the outline of an [`extruded`] shape.
    fn sharp_at(mut m: Mesh, v: u32) -> Mesh {
        let top = v + (m.vertex_count() / 2) as u32;
        let e = m.edge_id(v, top).unwrap();
        m.edge_mut(e).unwrap().sharp = true;
        m
    }

    /// A circle of radius 0.5 in x and z, `points` of its points from `from` to `to` degrees.
    fn arc(points: u32, from: f32, to: f32) -> Vec<Vec2> {
        let at = |i: u32| (from + (to - from) * i as f32 / (points - 1) as f32).to_radians();
        (0..points).map(|i| Vec2::from_angle(at(i)) * 0.5).collect()
    }

    /// A smooth outline with one sharp edge, at a tip of `tip` degrees.
    fn drop_shape(tip: f32, points: u32) -> Mesh {
        let open = 90.0 - tip / 2.0;
        // Turning this way, the sides face outward.
        let mut outline = arc(points, -open, open - 360.0);
        outline.push(Vec2::X * 0.5 / (tip / 2.0).to_radians().sin());
        sharp_at(extruded(&outline), points)
    }

    fn cone(sides: u32, top: f32, smooth: bool) -> Mesh {
        let mut m = Mesh::new();
        create_cone(&mut m, Mat4::IDENTITY, 0.5, top, 0.7, sides).unwrap();
        for f in m.face_ids() {
            let cap = m.face_normal(m.face(f).unwrap()).y.abs() > 0.99;
            m.face_mut(f).unwrap().smooth = smooth && !cap;
        }
        m
    }

    /// Every face cut in two triangles.
    fn triangles(mut m: Mesh) -> Mesh {
        for f in m.face_ids() {
            m.split_face(f, 0, 2).unwrap();
        }
        m
    }

    #[test]
    fn both_faces_of_an_edge_show_the_same_normal() {
        let mut shapes: Vec<(String, Mesh)> = Vec::new();
        for tip in [60.0, 90.0, 120.0] {
            for points in [12, 24, 40] {
                shapes.push((format!("{tip} drop, {points}"), drop_shape(tip, points)));
            }
        }
        for n in [6, 8, 12, 16] {
            let turn = 360.0 / n as f32;
            let round = extruded(&arc(n, 0.0, turn - 360.0));
            shapes.push((format!("{n} smooth sides, one sharp"), sharp_at(round, 0)));
        }
        for n in [3, 4, 6, 8, 10, 12, 16, 24] {
            shapes.push((format!("cylinder, {n}"), cylinder(n, true)));
            shapes.push((format!("cone, {n}"), cone(n, 0.0, true)));
            shapes.push((format!("cut cone, {n}"), cone(n, 0.3, true)));
        }
        for n in 3..=8 {
            shapes.push((format!("pyramid, {n}"), cone(n, 0.0, false)));
        }
        let wedge = [
            Vec2::new(-1.0, 0.1),
            Vec2::new(1.0, 0.0),
            Vec2::new(-1.0, -0.1),
        ];
        let mut wedge = extruded(&wedge);
        for f in wedge.face_ids() {
            wedge.face_mut(f).unwrap().smooth = false;
        }
        shapes.push(("wedge".into(), wedge));
        shapes.push(("cube".into(), cube([1, 1, 1])));
        shapes.push(("cube in triangles".into(), triangles(cube([1, 1, 1]))));
        shapes.push(("cut edge".into(), cube([3, 1, 1])));

        let mut wrong = Vec::new();
        for (what, m) in &shapes {
            for round in [0.05, ROUND] {
                let bent = Bent::new(m, round);
                let gaps = [0.0, 0.002, 0.02, 0.05, 0.1, 0.5].map(|t| bent.worst(&[t]));
                if gaps.iter().any(|g| *g >= 1.0) {
                    wrong.push(format!("{what}, round {round}: {gaps:.1?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "degrees apart:\n{}", wrong.join("\n"));
    }

    #[test]
    fn a_fan_of_many_faces_is_fast() {
        // A disc cut in 2048 triangles around its center. A first version took 11.6 s on it. This
        // one takes a fraction of a second; the limit is far above it because a loaded machine once
        // took more than 1 s.
        let n = 2048;
        let mut m = extruded(&arc(n, 0.0, 360.0 / n as f32 - 360.0));
        let top = m.faces().find(|(_, f)| m.face_normal(f).y > 0.9).unwrap();
        let (top, rim) = (top.0, top.1.verts.clone());
        m.remove_face(top);
        let center = m.add_vertex(Vec3::Y);
        for i in 0..rim.len() {
            m.add_face(Face {
                verts: vec![center, rim[i], rim[(i + 1) % rim.len()]],
                uvs: None,
                smooth: false,
                paint: None,
            })
            .unwrap();
        }
        let edges = FaceEdges::new(&m);
        let start = std::time::Instant::now();
        Creases::new(&m, &edges, |_| Some(30.0));
        let took = start.elapsed();
        assert!(took.as_secs_f32() < 5.0, "{took:?}");
    }

    #[test]
    fn caps_and_smooth_sides_agree_along_the_rim() {
        for sides in [3, 4, 6, 8, 10, 12, 16, 24] {
            let m = cylinder(sides, true);
            let gap = Bent::new(&m, ROUND).worst(&[0.02, 0.1, 0.3, 0.5]);
            assert!(gap < 3.0, "{sides} sides: {gap} degrees apart");
            // Half way between the two all along, not further where the facets meet.
            let bent = Bent::new(&m, ROUND);
            for (f, face) in m.faces().filter(|(_, f)| f.smooth) {
                for (a, b) in face.half_edges() {
                    let up = |v| m.vertex(v).unwrap().y > 0.0;
                    if up(a) && up(b) {
                        for t in [0.02, 0.1, 0.5] {
                            let n = bent.along(f, [a, b], t);
                            let lean = n.angle_between(Vec3::Y).to_degrees();
                            assert!((lean - 45.0).abs() < 0.5, "{sides} sides: {lean} at {t}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn caps_and_flat_sides_agree_along_the_rim() {
        // Under 30 degrees the sides are not rounded between each other.
        for sides in [4, 6, 8, 10, 13, 16, 24] {
            let gap = Bent::new(&cylinder(sides, false), ROUND).worst(&[0.02, 0.1, 0.5]);
            assert!(gap < 3.0, "{sides} sides: {gap} degrees apart");
        }
    }

    #[test]
    fn a_sharp_edge_between_aligned_faces_adds_no_weight() {
        // A box cut in two halves, where the cut of the top is marked sharp, or that of every
        // side. Lifting it folds the top, a little and then past 30 degrees.
        for (all, lift) in [true, false]
            .into_iter()
            .flat_map(|all| [0.0, 0.02, 0.1, 0.5].map(|lift| (all, lift)))
        {
            let mut m = cube([2, 1, 1]);
            let cut = |m: &Mesh, v| m.vertex(v).unwrap().x.abs() < 1e-6;
            let up = |m: &Mesh, v| m.vertex(v).unwrap().y > 0.0;
            let ids: Vec<u32> = m.edges().map(|(e, _)| e).collect();
            for e in ids {
                let v = m.edge(e).unwrap().v;
                if v.iter().all(|v| cut(&m, *v) && (all || up(&m, *v))) {
                    m.edge_mut(e).unwrap().sharp = true;
                }
            }
            let vertices = m.vertices().map(|(v, _)| v);
            let fold: Vec<u32> = vertices.filter(|v| cut(&m, *v) && up(&m, *v)).collect();
            for v in fold {
                let p = m.vertex(v).unwrap();
                m.set_pos(v, p + Vec3::Y * lift);
            }
            let bent = Bent::new(&m, ROUND);
            let gap = bent.worst(&[0.002, 0.02, 0.5]);
            assert!(gap < 3.0, "lifted by {lift}: {gap} degrees apart");
            if lift > 0.0 {
                continue;
            }
            // The front and the top meet half way, up to the cut.
            for (f, face) in m.faces().filter(|(_, f)| m.face_normal(f).z.abs() > 0.9) {
                for (a, b) in face.half_edges().filter(|(a, b)| up(&m, *a) && up(&m, *b)) {
                    let half = Vec3::Y + m.face_normal(face);
                    // At 0.2, out of reach of the corner of the box.
                    for t in [0.001, 0.05, 0.2] {
                        let t = if cut(&m, a) { t } else { 1.0 - t };
                        let n = bent.along(f, [a, b], t);
                        assert!(n.angle_between(half).to_degrees() < 0.5, "{n} at {t}");
                    }
                }
            }
        }
    }

    #[test]
    fn every_face_of_a_corner_shows_the_same_normal() {
        // A cube, one whose top is two triangles, and a pyramid, whose apex has four faces of
        // which each only touches two others along an edge.
        let whole = cube([1, 1, 1]);
        let mut cut = whole.clone();
        let top = cut
            .faces()
            .find(|(_, f)| cut.face_normal(f).y > 0.9)
            .unwrap()
            .0;
        cut.split_face(top, 0, 2).unwrap();
        let mut pyramid = Mesh::new();
        create_cone(&mut pyramid, Mat4::IDENTITY, 0.5, 0.0, 0.7, 4).unwrap();
        let ends = [0.0, 0.002, 0.5, 0.998, 1.0];
        let along = [0.0, 0.02, 0.05, 0.08, 0.5];
        for (what, m, ts) in [
            ("cube", &whole, along),
            ("cut cube", &cut, along),
            ("pyramid", &pyramid, ends),
        ] {
            let gap = Bent::new(m, ROUND).worst(&ts);
            assert!(gap < 3.0, "{what}: {gap} degrees apart");
        }
        let bent = Bent::new(&whole, ROUND);
        for (f, face) in whole
            .faces()
            .filter(|(_, f)| whole.face_centroid(f).max_element() > 0.4)
        {
            let n = whole.face_normal(face);
            let at = |p| bent.at(f, n, p);
            // Three faces weigh the same at the corner, and less with the distance.
            assert!(at(Vec3::splat(0.5)).distance(Vec3::ONE.normalize()) < 1e-3);
            let (u, v) = (n.yzx(), n.zxy());
            let p = Vec3::splat(0.5) - u * 0.02 - v * 0.05;
            assert!(at(p).distance((n + u * 0.8 + v * 0.5).normalize()) < 0.03);
        }
    }

    #[test]
    fn cutting_a_face_in_triangles_does_not_change_its_corners() {
        // The top of this box has a fold too flat to be rounded, which ends at `peak`.
        let peak = Vec3::new(0.0, 0.6, 0.5);
        let mut whole = cube([2, 1, 1]);
        let fold = whole
            .vertices()
            .filter(|(_, p)| p.x.abs() < 1e-6 && p.y > 0.0);
        for (v, p) in fold.collect::<Vec<_>>() {
            whole.set_pos(v, Vec3::new(p.x, peak.y, p.z));
        }
        let mut cut = whole.clone();
        let right = whole.faces().find(|(_, f)| {
            let n = whole.face_normal(f);
            n.y > 0.5 && n.x > 0.1
        });
        let (right, face) = right.unwrap();
        let near = |v: &u32| whole.vertex(*v).unwrap().distance(peak) < 1e-5;
        let i = face.verts.iter().position(near).unwrap();
        cut.split_face(right, i, (i + 2) % 4).unwrap();
        let front = whole.faces().find(|(_, f)| whole.face_normal(f).z > 0.9);
        let [a, b] = [&whole, &cut].map(|m| {
            let front = front.unwrap().0;
            Bent::new(m, ROUND).at(front, Vec3::Z, peak)
        });
        assert!(a.distance(b) < 1e-4, "{a} and {b}");
        assert!(a.x.abs() < 1e-4, "{a}");
    }

    #[test]
    fn rounding_has_no_step_within_a_face() {
        for m in [
            cylinder(6, true),
            cylinder(8, false),
            cylinder(16, true),
            drop_shape(60.0, 12),
            drop_shape(120.0, 24),
        ] {
            let bent = Bent::new(&m, ROUND);
            let (cap, face) = m.faces().find(|(_, f)| m.face_normal(f).y > 0.9).unwrap();
            let rim = m.face_points(face);
            let step = 0.0005;
            for i in 0..200 {
                for j in 0..200 {
                    let p = Vec3::new(i as f32, 0.0, j as f32) * 0.0025;
                    let p = Vec3::new(p.x, rim[0].y, p.z);
                    let inside = (0..rim.len()).all(|k| {
                        let (a, b) = (rim[k], rim[(k + 1) % rim.len()]);
                        (b - a).cross(p - a).y > 0.002
                    });
                    // The facets of the sides meet at the vertices of the rim.
                    if !inside || rim.iter().any(|v| v.distance(p) < 0.02) {
                        continue;
                    }
                    let n = bent.at(cap, Vec3::Y, p);
                    for q in [p + Vec3::X * step, p + Vec3::Z * step] {
                        let d = n.angle_between(bent.at(cap, Vec3::Y, q)).to_degrees();
                        assert!(d < 1.5, "{d} degrees in half a millimeter at {p}");
                    }
                }
            }
        }
    }
}
