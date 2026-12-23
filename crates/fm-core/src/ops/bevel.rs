//! Edge bevel (§14.4).
//!
//! Algorithm ("absolute" width): every vertex touched by a selected edge is
//! replaced by new vertices that slide `width` along each of its unselected
//! edges, plus one interior point per face corner lying between two selected
//! edges, at `width` from both. Each selected edge becomes a strip of `segments` faces whose profile is
//! a quadratic Bézier curve through the original corner. Holes left around
//! vertices where several selected edges meet are closed with a cap polygon.

use crate::error::{ErrorCode, ToolError, ToolResult};
use crate::idlist::EdgeRef;
use crate::mesh::{FaceId, Mesh, VertId, edge_key};
use crate::topology::Topology;
use glam::{Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BevelResult {
    /// Strip faces (one per segment per edge).
    pub strips: Vec<FaceId>,
    /// Cap polygons at vertices where three or more beveled edges meet.
    pub caps: Vec<FaceId>,
}

fn geo(msg: impl Into<String>) -> ToolError {
    ToolError::new(ErrorCode::GeometryError, msg)
}

/// Where the corner of a face goes when both of its edges are beveled: the point `width`
/// away from both edges, inside the face (at convex and reflex corners alike), so that the
/// chamfer is as wide all along the outline whatever its angles. `up` and `un` point from
/// the corner to its neighbours, `n` is the face normal. Sharp corners are limited to twice
/// the width along the edges.
fn corner_offset(up: Vec3, un: Vec3, n: Vec3, width: f32) -> Vec3 {
    // Directions from each edge into the face.
    let (ip, inn) = (
        up.cross(n).normalize_or_zero(),
        n.cross(un).normalize_or_zero(),
    );
    let c = ip.dot(inn);
    if ip == Vec3::ZERO || inn == Vec3::ZERO || c < -0.999 {
        return (up + un) * width;
    }
    let o = (ip + inn) * (width / (1.0 + c));
    let along = o.dot(un).abs();
    if along > 2.0 * width {
        o * (2.0 * width / along)
    } else {
        o
    }
}

pub fn bevel(
    mesh: &mut Mesh,
    edges: &[EdgeRef],
    width: f32,
    segments: u32,
) -> ToolResult<BevelResult> {
    if !(width.is_finite() && width > 0.0) {
        return Err(ToolError::invalid("width must be a positive number"));
    }
    if !(1..=16).contains(&segments) {
        return Err(ToolError::invalid("segments must be between 1 and 16"));
    }
    if edges.is_empty() {
        return Err(ToolError::invalid("no edges given"));
    }
    let mut sel: BTreeSet<(VertId, VertId)> = BTreeSet::new();
    for &e in edges {
        let (_, [a, b]) = mesh.resolve_edge(e)?;
        sel.insert(edge_key(a, b));
    }
    let topo = Topology::new(mesh);
    for &(a, b) in &sel {
        if topo.half_faces(a, b).len() != 1 || topo.half_faces(b, a).len() != 1 {
            return Err(geo(format!(
                "edge [{a}, {b}] is not shared by exactly two consistently oriented faces"
            ))
            .hint("bevel works on interior manifold edges; check the mesh with validate_mesh"));
        }
    }
    let is_sel = |a: VertId, b: VertId| sel.contains(&edge_key(a, b));
    let verts: BTreeSet<VertId> = sel.iter().flat_map(|&(a, b)| [a, b]).collect();

    // Fans and width checks.
    let mut fans = BTreeMap::new();
    for &v in &verts {
        let fan = topo.fan(mesh, v).ok_or_else(|| {
            geo(format!("vertex {v} does not have a manifold neighbourhood"))
                .hint("check the mesh with validate_mesh")
        })?;
        if !fan.closed {
            return Err(geo(format!(
                "vertex {v} is on an open boundary; bevel needs closed surroundings"
            )));
        }
        fans.insert(v, fan);
    }
    for &(a, b) in &sel {
        let len = mesh.pos(a)?.distance(mesh.pos(b)?);
        if 2.0 * width >= len {
            return Err(geo(format!(
                "width {width} is too large: beveled edge [{a}, {b}] is only {len:.4} long"
            ))
            .hint("use a width smaller than half the shortest beveled edge"));
        }
    }
    for (&v, fan) in &fans {
        for c in &fan.corners {
            let x = c.next;
            if is_sel(v, x) {
                continue;
            }
            let len = mesh.pos(v)?.distance(mesh.pos(x)?);
            let need = if verts.contains(&x) {
                2.0 * width
            } else {
                width
            };
            if need >= len {
                return Err(geo(format!(
                    "width {width} is too large: edge [{v}, {x}] is only {len:.4} long"
                ))
                .hint("use a smaller width"));
            }
        }
    }

    // Points along unselected edges: (v, x) → new vertex near v.
    let mut slide: BTreeMap<(VertId, VertId), VertId> = BTreeMap::new();
    for (&v, fan) in &fans {
        let pv = mesh.pos(v)?;
        for c in &fan.corners {
            let x = c.next;
            if !is_sel(v, x) {
                let dir = (mesh.pos(x)? - pv).normalize();
                slide.insert((v, x), mesh.add_vertex(pv + dir * width));
            }
        }
    }
    // Corner replacements: (face, v) → new corner vertices (in face order).
    let mut repl: BTreeMap<(FaceId, VertId), Vec<VertId>> = BTreeMap::new();
    for (&v, fan) in &fans {
        let pv = mesh.pos(v)?;
        for c in &fan.corners {
            let (sp, sn) = (is_sel(c.prev, v), is_sel(v, c.next));
            let r = match (sp, sn) {
                (true, true) => {
                    let up = (mesh.pos(c.prev)? - pv).normalize();
                    let un = (mesh.pos(c.next)? - pv).normalize();
                    let n = mesh.face_normal(mesh.face(c.face).unwrap());
                    vec![mesh.add_vertex(pv + corner_offset(up, un, n, width))]
                }
                (true, false) => vec![slide[&(v, c.next)]],
                (false, true) => vec![slide[&(v, c.prev)]],
                (false, false) => vec![slide[&(v, c.prev)], slide[&(v, c.next)]],
            };
            repl.insert((c.face, v), r);
        }
    }

    // Profiles: (corner vertex, from, to) → points from..=to (cached, shared).
    let mut profiles: HashMap<(VertId, VertId, VertId), Vec<VertId>> = HashMap::new();
    let mut profile = |mesh: &mut Mesh, v: VertId, from: VertId, to: VertId| -> Vec<VertId> {
        if let Some(p) = profiles.get(&(v, from, to)) {
            return p.clone();
        }
        if let Some(p) = profiles.get(&(v, to, from)) {
            return p.iter().rev().copied().collect();
        }
        let (a, c, b) = (
            mesh.pos(from).unwrap(),
            mesh.pos(v).unwrap(),
            mesh.pos(to).unwrap(),
        );
        let mut pts = vec![from];
        for i in 1..segments {
            let t = i as f32 / segments as f32;
            let p = a * (1.0 - t) * (1.0 - t) + c * 2.0 * t * (1.0 - t) + b * t * t;
            pts.push(mesh.add_vertex(p));
        }
        pts.push(to);
        profiles.insert((v, from, to), pts.clone());
        pts
    };

    // Strips (computed before faces are rebuilt, so profiles can be inserted into faces).
    let mut strip_polys: Vec<(FaceId, Vec<VertId>)> = Vec::new();
    for &(x, y) in &sel {
        // f1 contains u→v, f2 contains v→u
        let (u, v) = (x, y);
        let f1 = topo.half_face(u, v).unwrap();
        let f2 = topo.half_face(v, u).unwrap();
        let a = *repl[&(f1, u)].last().unwrap();
        let b = repl[&(f1, v)][0];
        let c = *repl[&(f2, v)].last().unwrap();
        let d = repl[&(f2, u)][0];
        let pv = profile(mesh, v, b, c);
        let pu = profile(mesh, u, a, d);
        for i in 0..segments as usize {
            strip_polys.push((f1, vec![pv[i], pu[i], pu[i + 1], pv[i + 1]]));
        }
    }

    // Rebuild the faces around beveled vertices.
    let affected: BTreeSet<FaceId> = repl.keys().map(|&(f, _)| f).collect();
    for &f in &affected {
        let face = mesh.face(f).unwrap().clone();
        let mut nv = Vec::new();
        let mut pts = Vec::new();
        for &v in &face.verts {
            match repl.get(&(f, v)) {
                Some(r) if r.len() == 2 => {
                    // Insert the profile between the two slide points if a strip uses it.
                    let full = profiles.get(&(v, r[0], r[1])).cloned().or_else(|| {
                        profiles
                            .get(&(v, r[1], r[0]))
                            .map(|p| p.iter().rev().copied().collect())
                    });
                    let list = full.unwrap_or_else(|| r.clone());
                    for &w in &list {
                        nv.push(w);
                        pts.push(mesh.pos(w)?);
                    }
                }
                Some(r) => {
                    for &w in r {
                        nv.push(w);
                        pts.push(mesh.pos(w)?);
                    }
                }
                None => {
                    nv.push(v);
                    pts.push(mesh.pos(v)?);
                }
            }
        }
        let uvs: Option<Vec<Vec2>> = face.uvs.as_ref().map(|_| {
            pts.iter()
                .map(|&p| mesh.uv_at(&face, p).unwrap_or(Vec2::ZERO))
                .collect()
        });
        mesh.set_face_verts(f, nv, uvs)?;
    }
    let mut res = BevelResult::default();
    for (tmpl, poly) in strip_polys {
        let face = mesh.face(tmpl).unwrap().derive(poly);
        res.strips.push(mesh.add_face(face)?);
    }

    // Caps: close boundary loops made only of the vertices created for one corner.
    let mut owner: HashMap<VertId, VertId> = HashMap::new();
    for (&(_, v), r) in &repl {
        for &w in r {
            owner.insert(w, v);
        }
    }
    for (&(v, _, _), p) in &profiles {
        for &w in p {
            owner.entry(w).or_insert(v);
        }
    }
    let topo2 = Topology::new(mesh);
    let mut next_of: BTreeMap<VertId, VertId> = BTreeMap::new();
    let mut cap_vertex: BTreeMap<VertId, VertId> = BTreeMap::new();
    for (&(a, b), fs) in &topo2.half {
        if fs.len() == 1
            && topo2.half_faces(b, a).is_empty()
            && let (Some(&oa), Some(&ob)) = (owner.get(&a), owner.get(&b))
            && oa == ob
        {
            next_of.insert(a, b);
            cap_vertex.insert(a, oa);
        }
    }
    let mut used = BTreeSet::new();
    for (&start, &corner) in &cap_vertex {
        if used.contains(&start) {
            continue;
        }
        let mut cyc = vec![start];
        used.insert(start);
        let mut cur = start;
        let mut ok = false;
        while let Some(&n) = next_of.get(&cur) {
            if n == start {
                ok = true;
                break;
            }
            if !used.insert(n) {
                break;
            }
            cyc.push(n);
            cur = n;
        }
        if ok && cyc.len() >= 3 {
            cyc.reverse();
            // Attributes from any face around the corner.
            let tmpl = fans[&corner].corners[0].face;
            let face = mesh.face(tmpl).unwrap().derive(cyc);
            res.caps.push(mesh.add_face(face)?);
        }
    }

    for &v in &verts {
        mesh.remove_vertex(v);
    }
    mesh.sync_edges();
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::create_box;
    use glam::{Mat4, Vec3};

    fn closed(m: &Mesh) -> bool {
        Topology::new(m).edge_use.values().all(|&c| c == 2)
    }

    fn cube() -> Mesh {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        m
    }

    fn edges_at_corner(m: &Mesh, corner: Vec3) -> Vec<EdgeRef> {
        let v = m
            .vertices()
            .find(|(_, p)| p.distance(corner) < 1e-5)
            .unwrap()
            .0;
        m.edges()
            .filter(|(_, e)| e.v.contains(&v))
            .map(|(_, e)| EdgeRef::Pair(e.v))
            .collect()
    }

    #[test]
    fn bevel_one_edge() {
        for seg in [1, 3] {
            let mut m = cube();
            let e = m
                .edges()
                .find(|(_, e)| {
                    let (a, b) = (m.pos(e.v[0]).unwrap(), m.pos(e.v[1]).unwrap());
                    a.y > 0.4 && b.y > 0.4 && a.z > 0.4 && b.z > 0.4
                })
                .map(|(_, e)| EdgeRef::Pair(e.v))
                .unwrap();
            let r = bevel(&mut m, &[e], 0.1, seg).unwrap();
            m.check_invariants().unwrap();
            assert!(closed(&m), "segments {seg}");
            assert_eq!(r.strips.len(), seg as usize);
            assert!(r.caps.is_empty());
            assert_eq!(m.face_count(), 6 + seg as usize);
        }
    }

    #[test]
    fn bevel_three_edges_at_corner_makes_cap() {
        for seg in [1, 2] {
            let mut m = cube();
            let es = edges_at_corner(&m, Vec3::splat(0.5));
            assert_eq!(es.len(), 3);
            let r = bevel(&mut m, &es, 0.1, seg).unwrap();
            m.check_invariants().unwrap();
            assert!(closed(&m), "segments {seg}");
            assert_eq!(r.caps.len(), 1);
        }
    }

    #[test]
    fn bevel_two_edges_and_all_edges() {
        let mut m = cube();
        let es = edges_at_corner(&m, Vec3::splat(0.5));
        bevel(&mut m, &es[..2], 0.1, 1).unwrap();
        m.check_invariants().unwrap();
        assert!(closed(&m));
        let mut m = cube();
        let all: Vec<EdgeRef> = m.edges().map(|(_, e)| EdgeRef::Pair(e.v)).collect();
        let r = bevel(&mut m, &all, 0.1, 2).unwrap();
        m.check_invariants().unwrap();
        assert!(closed(&m));
        assert_eq!(r.caps.len(), 8);
        assert!(bevel(&mut cube(), &all, 0.6, 1).is_err());
    }
}
