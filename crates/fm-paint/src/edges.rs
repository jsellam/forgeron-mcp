//! Edge classification and edge-band masks (highlights on convex edges, creases in
//! concave ones).

use crate::generators::fbm;
use fm_core::normals::corner_normals;
use fm_core::topology::Fan;
use fm_core::{FaceId, Mesh, Topology};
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

    /// Whether its two faces are different surfaces at angle `angle`. A sharp edge between
    /// aligned faces qualifies too, but one surface goes on across it.
    fn parts(&self, angle: f32) -> bool {
        self.qualifies(angle) && self.dihedral_deg > angle
    }
}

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

/// A face met when turning around a vertex of another one.
#[derive(Debug, Clone)]
struct Met {
    id: FaceId,
    /// The edge shared with the face met before, `None` across the gap of an open mesh.
    edge: Option<FaceEdge>,
    /// Its shading normal at the vertex, and at the far ends of its two edges there: the one
    /// shared with the face before, then the one shared with the next.
    normal: Vec3,
    far: [(Vec3, Vec3); 2],
}

/// A neighbor that bends the normals of a face, from an edge or from a vertex (then both ends
/// are the same).
#[derive(Debug, Clone, Copy)]
struct Side {
    /// The surface it belongs to.
    surface: usize,
    /// Whether that surface has rounded edges itself.
    bends: bool,
    /// Position and shading normal of the neighbor at both ends.
    ends: [(Vec3, Vec3); 2],
}

/// The surface of the face itself.
const OWN: usize = 0;

/// What [`rounded`] needs to know of the faces around one.
///
/// Neighbors with no corner between them are one surface, however far apart their normals are:
/// the smooth sides around the cap of a cylinder, a side cut in pieces, or the pieces of the
/// face's own side. A surface weighs as one neighbor, or the normal would turn too far where
/// its faces meet.
#[derive(Debug, Clone, Default)]
pub struct Around {
    /// In the order of their surfaces.
    sides: Vec<Side>,
}

impl Around {
    /// For the face `own` with these `edges`, and the faces met around each of its vertices
    /// (nothing where they do not form one ring), in the same order.
    fn new(own: FaceId, edges: &[FaceEdge], rings: &[Vec<Met>], angle: f32) -> Around {
        // Every edge that is known around the face, with its two faces.
        let mut known: Vec<(FaceId, FaceId, FaceEdge)> = Vec::new();
        for e in edges {
            known.extend(e.neighbor.map(|g| (own, g, *e)));
        }
        for pair in rings.iter().flat_map(|ring| ring.windows(2)) {
            known.extend(pair[1].edge.map(|e| (pair[0].id, pair[1].id, e)));
        }
        let mut surfaces: BTreeMap<FaceId, usize> = BTreeMap::from([(own, OWN)]);
        for id in rings.iter().flatten().map(|m| m.id) {
            let next = surfaces.len();
            surfaces.entry(id).or_insert(next);
        }
        for (_, g, _) in &known {
            let next = surfaces.len();
            surfaces.entry(*g).or_insert(next);
        }
        for (f, g, _) in known.iter().filter(|(.., e)| !e.parts(angle)) {
            let (a, b) = (surfaces[f], surfaces[g]);
            if a != b {
                let merged = surfaces.values_mut().filter(|s| **s == a.max(b));
                merged.for_each(|s| *s = a.min(b));
            }
        }
        let mut bends = vec![false; surfaces.len()];
        for (f, g, _) in known.iter().filter(|(.., e)| e.qualifies(angle)) {
            bends[surfaces[f]] |= surfaces[f] == surfaces[g];
        }

        let mut sides = Vec::new();
        let mut add = |id: FaceId, ends| {
            let surface = surfaces[&id];
            sides.push(Side {
                surface,
                bends: bends[surface],
                ends,
            });
        };
        let n = edges.len();
        let rounds = |i: usize| edges[i].neighbor.filter(|_| edges[i].qualifies(angle));
        for (i, e) in edges.iter().enumerate() {
            let (Some(g), Some(flat)) = (rounds(i), e.other) else {
                continue;
            };
            let normal = |m: Option<&Met>| m.filter(|m| m.id == g).map_or(flat, |m| m.normal);
            let start = normal(rings.get(i).and_then(|r| r.first()));
            let end = normal(rings.get((i + 1) % n).and_then(|r| r.last()));
            add(g, [(e.a, start), (e.b, end)]);
        }
        // The other faces around the vertices, or the normal would change from one face to the
        // next there.
        for (i, ring) in rings.iter().enumerate() {
            let by_edge = [rounds(i), rounds((i + n - 1) % n)];
            for (k, m) in ring.iter().enumerate() {
                let continues = |m: Option<&Met>| m.is_some_and(|m| surfaces[&m.id] == OWN);
                if by_edge.contains(&Some(m.id)) || (continues(Some(m)) && !bends[OWN]) {
                    continue;
                }
                // Beyond a face that continues this one, it starts at its edge with that one.
                let at = (edges[i].a, m.normal);
                let far = if continues(Some(m)) {
                    at
                } else if k > 0 && m.edge.is_some() && continues(ring.get(k - 1)) {
                    m.far[0]
                } else if ring.get(k + 1).is_some_and(|m| m.edge.is_some())
                    && continues(ring.get(k + 1))
                {
                    m.far[1]
                } else {
                    at
                };
                add(m.id, [at, far]);
            }
        }
        sides.sort_by_key(|s| s.surface);
        Around { sides }
    }
}

/// What is around the faces that have an angle for rounded edges.
pub fn around(
    mesh: &Mesh,
    edges: &FaceEdges,
    angle: impl Fn(FaceId) -> Option<f32>,
) -> BTreeMap<FaceId, Around> {
    let topo = Topology::new(mesh);
    let normals = corner_normals(mesh);
    let mut fans: HashMap<u32, Option<Fan>> = HashMap::new();
    let mut out = BTreeMap::new();
    for (f, face) in mesh.faces() {
        let Some(angle) = angle(f) else { continue };
        let rings: Vec<Vec<Met>> = face
            .verts
            .iter()
            .map(|v| {
                let fan = fans.entry(*v).or_insert_with(|| topo.fan(mesh, *v));
                fan.as_ref()
                    .and_then(|fan| ring(mesh, edges, &normals, f, fan))
                    .unwrap_or_default()
            })
            .collect();
        out.insert(f, Around::new(f, edges.of(f), &rings, angle));
    }
    out
}

/// The faces of a fan around a vertex of `f`, from the neighbor along the edge of `f` that
/// leaves the vertex to the one along the edge that comes to it.
fn ring(
    mesh: &Mesh,
    edges: &FaceEdges,
    normals: &HashMap<FaceId, Vec<Vec3>>,
    f: FaceId,
    fan: &Fan,
) -> Option<Vec<Met>> {
    let n = fan.corners.len();
    let own = fan.corners.iter().position(|c| c.face == f)?;
    let met = |k: usize| {
        let c = &fan.corners[(own + k) % n];
        let of = normals.get(&c.face)?;
        let before = (c.corner + of.len() - 1) % of.len();
        let after = (c.corner + 1) % of.len();
        // The edge that comes to the vertex is shared with the face before.
        let edge = edges
            .of(c.face)
            .get(before)
            .filter(|e| e.neighbor.is_some());
        Some(Met {
            id: c.face,
            edge: edge.copied(),
            normal: of[c.corner],
            far: [
                (mesh.vertex(c.prev)?, of[before]),
                (mesh.vertex(c.next)?, of[after]),
            ],
        })
    };
    (1..n).map(met).collect()
}

/// The normal at local point `p_local` of a face with this `around` it, where its own is
/// `base`, bent toward the neighbors along the edges that qualify, as if they were rounded
/// over `round` meters (measured in world space through `world`).
///
/// It is the sum of `base` and of the normal of each surface around, which weighs 1 on its
/// edge and 0 from `round` on. On an edge it is then the average of the two normals, and near
/// a corner that of all its surfaces, so it is the same seen from each face.
pub fn rounded(around: &Around, base: Vec3, round: f32, world: Mat4, p_local: Vec3) -> Vec3 {
    if round <= 0.0 {
        return base;
    }
    let p = world.transform_point3(p_local);
    let mut n = base;
    for sides in around.sides.chunk_by(|a, b| a.surface == b.surface) {
        let own = sides[0].surface == OWN;
        // The sum of the normals of the surface, that of their shares, and its weight.
        let (mut sum, mut shares, mut most) = if own {
            (base, 1.0, 1.0)
        } else {
            (Vec3::ZERO, 0.0, 0.0f32)
        };
        for s in sides {
            let [(a, na), (b, nb)] = s.ends;
            let (d, t) = segment_distance(p, world.transform_point3(a), world.transform_point3(b));
            let w = 1.0 - d / round;
            if w <= 0.0 {
                continue;
            }
            // On its edge a face shows only its own normal, so only that one counts there,
            // unless the surface has rounded edges, which mix its normals over `round` too.
            let share = if own || s.bends {
                w
            } else {
                w / (d / round + 1e-4)
            };
            sum += na.lerp(nb, t).normalize_or(na) * share;
            shares += share;
            most = most.max(w);
        }
        if own {
            n = sum / shares;
        } else if shares > 0.0 {
            n += sum / shares * most;
        }
    }
    n.normalize_or(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_core::primitives::{create_box, create_cone, create_cylinder};
    use glam::Vec3Swizzles;

    /// An edge along x at z = 0, whose neighbor has this normal.
    fn edge(x: [f32; 2], other: Vec3) -> FaceEdge {
        FaceEdge {
            a: Vec3::X * x[0],
            b: Vec3::X * x[1],
            dihedral_deg: 90.0,
            convex: true,
            forced: false,
            both_smooth: false,
            other: Some(other),
            neighbor: Some(1),
        }
    }

    /// The rounded normal at `p` of a face up with these edges.
    fn up(edges: &[FaceEdge], p: Vec3) -> Vec3 {
        let around = Around::new(0, edges, &[], 30.0);
        rounded(&around, Vec3::Y, 0.2, Mat4::IDENTITY, p)
    }

    #[test]
    fn an_edge_cut_in_two_rounds_like_a_whole_one() {
        let whole = [edge([-1.0, 1.0], Vec3::NEG_Z)];
        let cut = [
            edge([-1.0, 0.1], Vec3::NEG_Z),
            edge([0.1, 1.0], Vec3::NEG_Z),
        ];
        for x in [-0.5, 0.0, 0.09, 0.1, 0.13, 0.4] {
            for z in [0.0, 0.05, 0.15, 0.25] {
                let at = |edges: &[FaceEdge]| up(edges, Vec3::new(x, 0.0, z));
                assert!(at(&whole).distance(at(&cut)) < 1e-5, "{x} {z}");
            }
        }
    }

    #[test]
    fn borders_are_not_rounded() {
        let border = FaceEdge {
            forced: true,
            other: None,
            neighbor: None,
            ..edge([-1.0, 1.0], Vec3::ZERO)
        };
        let n = up(&[border], Vec3::ZERO);
        assert_eq!(n, Vec3::Y);
        // Nor does a face folded onto its neighbor lose its normal.
        let folded = [edge([-1.0, 1.0], Vec3::NEG_Y)];
        let n = up(&folded, Vec3::ZERO);
        assert_eq!(n, Vec3::Y);
    }

    const ROUND: f32 = 0.1;

    /// The rounded normals of a mesh, as the bake asks for them.
    struct Bent<'a> {
        mesh: &'a Mesh,
        around: BTreeMap<FaceId, Around>,
        normals: HashMap<FaceId, Vec<Vec3>>,
        round: f32,
    }

    impl<'a> Bent<'a> {
        fn new(mesh: &'a Mesh, round: f32) -> Self {
            Bent {
                mesh,
                around: around(mesh, &FaceEdges::new(mesh), |_| Some(30.0)),
                normals: corner_normals(mesh),
                round,
            }
        }

        /// At `p` on the face `f`, where its shading normal is `base`.
        fn at(&self, f: FaceId, base: Vec3, p: Vec3) -> Vec3 {
            rounded(&self.around[&f], base, self.round, Mat4::IDENTITY, p)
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
                            worst = worst.max(m.angle_between(n).to_degrees());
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
            assert!(at(p).distance((n + u * 0.8 + v * 0.5).normalize()) < 1e-3);
        }
    }

    #[test]
    fn rounding_has_no_step_within_a_face() {
        for m in [cylinder(6, true), cylinder(8, false), cylinder(16, true)] {
            let bent = Bent::new(&m, ROUND);
            let (cap, face) = m.faces().find(|(_, f)| m.face_normal(f).y > 0.9).unwrap();
            let rim = m.face_points(face);
            let step = 0.0005;
            for i in 0..200 {
                for j in 0..200 {
                    let p = Vec3::new(i as f32, 0.0, j as f32) * 0.0025;
                    let p = Vec3::new(p.x, 0.5, p.z);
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
