//! Loop cut and subdivide (§14.4).

use crate::error::{ErrorCode, ToolError, ToolResult};
use crate::mesh::{FaceId, Mesh, VertId, edge_key};
use crate::topology::Topology;
use glam::{Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoopCutResult {
    /// One list of vertex pairs per cut, following the ring.
    pub edge_loops: Vec<Vec<[VertId; 2]>>,
    /// Ring edges that were cut, as (A-side, B-side) vertex pairs.
    pub ring: Vec<[VertId; 2]>,
}

/// Walk the quad edge ring through edge `a–b`. Returns ring edges (oriented
/// A→B), the quads between consecutive edges, and whether the ring is closed.
fn edge_ring(
    mesh: &Mesh,
    topo: &Topology,
    a: VertId,
    b: VertId,
) -> (Vec<(VertId, VertId)>, Vec<FaceId>, bool) {
    // Opposite edge across quad `f` from edge (p=A, q=B).
    let across = |f: FaceId, p: VertId, q: VertId| -> Option<(VertId, VertId)> {
        let face = mesh.face(f)?;
        if face.len() != 4 {
            return None;
        }
        let i = face.corner_of(p)?;
        let v = &face.verts;
        let at = |k: usize| v[(i + k) % 4];
        if at(1) == q {
            Some((at(3), at(2)))
        } else if at(3) == q {
            Some((at(1), at(2)))
        } else {
            None
        }
    };
    let walk = |first_face: FaceId| -> (Vec<(VertId, VertId)>, Vec<FaceId>, bool) {
        let mut edges = Vec::new();
        let mut quads = Vec::new();
        let mut seen: HashSet<(VertId, VertId)> = HashSet::from([edge_key(a, b)]);
        let (mut p, mut q, mut f) = (a, b, first_face);
        while let Some((np, nq)) = across(f, p, q) {
            quads.push(f);
            if !seen.insert(edge_key(np, nq)) {
                // back at the start: closed ring
                let closed = edge_key(np, nq) == edge_key(a, b);
                if !closed {
                    quads.pop();
                }
                return (edges, quads, closed);
            }
            edges.push((np, nq));
            let next: Vec<FaceId> = topo
                .edge_faces(np, nq)
                .into_iter()
                .filter(|&g| g != f)
                .collect();
            if next.len() != 1 {
                break;
            }
            (p, q, f) = (np, nq, next[0]);
        }
        (edges, quads, false)
    };
    let faces = topo.edge_faces(a, b);
    let mut ring = vec![(a, b)];
    let mut quads = Vec::new();
    if let Some(&f1) = faces.first() {
        let (e1, q1, closed) = walk(f1);
        if closed {
            ring.extend(e1);
            return (ring, q1, true);
        }
        let mut back = (Vec::new(), Vec::new());
        if let Some(&f2) = faces.get(1) {
            let (e2, q2, _) = walk(f2);
            back = (e2, q2);
        }
        // Order: reversed backward walk, start edge, forward walk.
        let mut r: Vec<_> = back.0.into_iter().rev().collect();
        let mut qs: Vec<_> = back.1.into_iter().rev().collect();
        r.push((a, b));
        r.extend(e1);
        qs.extend(q1);
        ring = r;
        quads = qs;
    }
    (ring, quads, false)
}

/// Insert `cuts` edge loops across the quad ring through edge `a–b`.
/// With one cut, `position` (0–1, from `a`) places it; more cuts are spaced evenly.
pub fn loop_cut(
    mesh: &mut Mesh,
    a: VertId,
    b: VertId,
    cuts: u32,
    position: f32,
) -> ToolResult<LoopCutResult> {
    if !(1..=64).contains(&cuts) {
        return Err(ToolError::invalid("cuts must be between 1 and 64"));
    }
    if !(position > 0.0 && position < 1.0) {
        return Err(ToolError::invalid(
            "position must be strictly between 0 and 1",
        ));
    }
    if mesh.edge_id(a, b).is_none() {
        return Err(ToolError::not_found(format!(
            "there is no edge between vertices {a} and {b}"
        )));
    }
    let topo = Topology::new(mesh);
    let (ring, quads, closed) = edge_ring(mesh, &topo, a, b);
    if quads.is_empty() {
        return Err(ToolError::new(
            ErrorCode::GeometryError,
            format!("edge [{a}, {b}] is not part of any quad ring"),
        )
        .hint("loop_cut walks across quads; pick an edge of a quad face"));
    }
    let ts: Vec<f32> = if cuts == 1 {
        vec![position]
    } else {
        (1..=cuts).map(|i| i as f32 / (cuts + 1) as f32).collect()
    };
    // Split every ring edge.
    let mut mids: Vec<Vec<VertId>> = Vec::new();
    for &(p, q) in &ring {
        let (pp, pq) = (mesh.pos(p)?, mesh.pos(q)?);
        let new: Vec<VertId> = ts
            .iter()
            .map(|&t| mesh.add_vertex(pp.lerp(pq, t)))
            .collect();
        mesh.split_edge(p, q, &new, &ts);
        mids.push(new);
    }
    // Quad k lies between ring edge k and k+1 (wrapping when closed).
    let mut loops = vec![Vec::new(); cuts as usize];
    for (k, &f) in quads.iter().enumerate() {
        let k2 = if closed { (k + 1) % ring.len() } else { k + 1 };
        if k2 >= mids.len() {
            break;
        }
        let mut pieces = vec![f];
        for c in 0..cuts as usize {
            let (u, v) = (mids[k][c], mids[k2][c]);
            let target = pieces.iter().copied().find(|&g| {
                mesh.face(g)
                    .is_some_and(|fc| fc.corner_of(u).is_some() && fc.corner_of(v).is_some())
            });
            let Some(g) = target else {
                return Err(ToolError::internal("loop cut lost track of a quad"));
            };
            let fc = mesh.face(g).unwrap();
            let (i, j) = (fc.corner_of(u).unwrap(), fc.corner_of(v).unwrap());
            let nf = mesh.split_face(g, i, j)?;
            pieces.push(nf);
            loops[c].push([u, v]);
        }
    }
    mesh.sync_edges();
    Ok(LoopCutResult {
        edge_loops: loops,
        ring: ring.iter().map(|&(p, q)| [p, q]).collect(),
    })
}

/// Subdivide faces: quads into a (cuts+1)² grid, triangles into (cuts+1)²
/// triangles, other polygons (cuts = 1 only) into quads around a center vertex.
/// Neighbouring faces receive the new edge vertices (no T-junction cracks).
pub fn subdivide(mesh: &mut Mesh, faces: &BTreeSet<FaceId>, cuts: u32) -> ToolResult<Vec<FaceId>> {
    if !(1..=16).contains(&cuts) {
        return Err(ToolError::invalid("cuts must be between 1 and 16"));
    }
    for &f in faces {
        let n = mesh.get_face(f)?.len();
        if n > 4 && cuts != 1 {
            return Err(ToolError::invalid(format!(
                "face {f} has {n} sides: polygons with more than 4 sides only support cuts=1"
            )));
        }
    }
    let k = cuts as usize;
    // Original corners and UVs.
    let orig: BTreeMap<FaceId, (Vec<VertId>, Option<Vec<Vec2>>)> = faces
        .iter()
        .map(|&f| {
            (
                f,
                (
                    mesh.face(f).unwrap().verts.clone(),
                    mesh.face(f).unwrap().uvs.clone(),
                ),
            )
        })
        .collect();
    // Split each unique edge once; mids stored from the smaller vertex ID.
    let mut edge_mids: BTreeMap<(VertId, VertId), Vec<VertId>> = BTreeMap::new();
    let ts: Vec<f32> = (1..=k).map(|i| i as f32 / (k + 1) as f32).collect();
    for (verts, _) in orig.values() {
        for i in 0..verts.len() {
            let (a, b) = (verts[i], verts[(i + 1) % verts.len()]);
            let key = edge_key(a, b);
            if edge_mids.contains_key(&key) {
                continue;
            }
            let (pa, pb) = (mesh.pos(key.0)?, mesh.pos(key.1)?);
            let new: Vec<VertId> = ts
                .iter()
                .map(|&t| mesh.add_vertex(pa.lerp(pb, t)))
                .collect();
            mesh.split_edge(key.0, key.1, &new, &ts);
            edge_mids.insert(key, new);
        }
    }
    let side = |a: VertId, b: VertId| -> Vec<VertId> {
        let m = &edge_mids[&edge_key(a, b)];
        if a < b {
            m.clone()
        } else {
            m.iter().rev().copied().collect()
        }
    };
    let mut created = Vec::new();
    for (&f, (c, uvs)) in &orig {
        let n = c.len();
        let pos: Vec<Vec3> = c.iter().map(|&v| mesh.pos(v).unwrap()).collect();
        let mut polys: Vec<(Vec<VertId>, Option<Vec<Vec2>>)> = Vec::new();
        if n == 4 {
            let m = k + 1;
            let mut grid = vec![vec![0u32; m + 1]; m + 1];
            let mut guv = vec![vec![Vec2::ZERO; m + 1]; m + 1];
            let (s01, s12, s32, s03) = (
                side(c[0], c[1]),
                side(c[1], c[2]),
                side(c[3], c[2]),
                side(c[0], c[3]),
            );
            for i in 0..=m {
                for j in 0..=m {
                    let (u, v) = (i as f32 / m as f32, j as f32 / m as f32);
                    let p = pos[0].lerp(pos[1], u).lerp(pos[3].lerp(pos[2], u), v);
                    if let Some(uv) = uvs {
                        guv[i][j] = uv[0].lerp(uv[1], u).lerp(uv[3].lerp(uv[2], u), v);
                    }
                    grid[i][j] = match (i, j) {
                        (0, 0) => c[0],
                        (i, 0) if i == m => c[1],
                        (i, j) if i == m && j == m => c[2],
                        (0, j) if j == m => c[3],
                        (i, 0) => s01[i - 1],
                        (i, j) if j == m => s32[i - 1],
                        (0, j) => s03[j - 1],
                        (i, j) if i == m => s12[j - 1],
                        _ => mesh.add_vertex(p),
                    };
                }
            }
            for j in 0..m {
                for i in 0..m {
                    let idx = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
                    polys.push((
                        idx.iter().map(|&(a, b)| grid[a][b]).collect(),
                        uvs.as_ref()
                            .map(|_| idx.iter().map(|&(a, b)| guv[a][b]).collect()),
                    ));
                }
            }
        } else if n == 3 {
            let m = k + 1;
            let (s01, s12, s20) = (side(c[0], c[1]), side(c[1], c[2]), side(c[2], c[0]));
            let mut grid: BTreeMap<(usize, usize), (VertId, Vec2)> = BTreeMap::new();
            for i in 0..=m {
                for j in 0..=(m - i) {
                    let (u, v) = (i as f32 / m as f32, j as f32 / m as f32);
                    let p = pos[0] + (pos[1] - pos[0]) * u + (pos[2] - pos[0]) * v;
                    let uv = uvs
                        .as_ref()
                        .map(|t| t[0] + (t[1] - t[0]) * u + (t[2] - t[0]) * v)
                        .unwrap_or(Vec2::ZERO);
                    let id = if (i, j) == (0, 0) {
                        c[0]
                    } else if (i, j) == (m, 0) {
                        c[1]
                    } else if (i, j) == (0, m) {
                        c[2]
                    } else if j == 0 {
                        s01[i - 1]
                    } else if i + j == m {
                        s12[j - 1]
                    } else if i == 0 {
                        s20[m - j - 1]
                    } else {
                        mesh.add_vertex(p)
                    };
                    grid.insert((i, j), (id, uv));
                }
            }
            let mut tri = |idx: [(usize, usize); 3]| {
                polys.push((
                    idx.iter().map(|k| grid[k].0).collect(),
                    uvs.as_ref()
                        .map(|_| idx.iter().map(|k| grid[k].1).collect()),
                ));
            };
            for i in 0..m {
                for j in 0..(m - i) {
                    tri([(i, j), (i + 1, j), (i, j + 1)]);
                    if i + j + 1 < m {
                        tri([(i + 1, j), (i + 1, j + 1), (i, j + 1)]);
                    }
                }
            }
        } else {
            let centroid = pos.iter().copied().sum::<Vec3>() / n as f32;
            let center = mesh.add_vertex(centroid);
            let cuv = uvs
                .as_ref()
                .map(|t| t.iter().copied().sum::<Vec2>() / n as f32);
            for i in 0..n {
                let prev = (i + n - 1) % n;
                let m_prev = side(c[prev], c[i])[0];
                let m_next = side(c[i], c[(i + 1) % n])[0];
                let uv = uvs.as_ref().map(|t| {
                    vec![
                        t[i],
                        (t[i] + t[(i + 1) % n]) * 0.5,
                        cuv.unwrap(),
                        (t[prev] + t[i]) * 0.5,
                    ]
                });
                polys.push((vec![c[i], m_next, center, m_prev], uv));
            }
        }
        let mut it = polys.into_iter();
        let (v0, u0) = it.next().unwrap();
        mesh.set_face_verts(f, v0, u0)?;
        for (v, u) in it {
            let mut nf = mesh.face(f).unwrap().derive(v);
            nf.uvs = u;
            created.push(mesh.add_derived_face(f, nf)?);
        }
    }
    mesh.sync_edges();
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::{create_box, create_cylinder};
    use glam::Mat4;

    fn closed(m: &Mesh) -> bool {
        Topology::new(m).edge_use.values().all(|&c| c == 2)
    }

    #[test]
    fn loop_cut_box_ring() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        // pick a vertical edge of the front face
        let front = m
            .faces()
            .find(|(_, f)| m.face_normal(f).z > 0.9)
            .unwrap()
            .1
            .clone();
        let (a, b) = front
            .half_edges()
            .find(|&(a, b)| (m.pos(a).unwrap().y - m.pos(b).unwrap().y).abs() > 0.5)
            .unwrap();
        m.begin_op();
        let r = loop_cut(&mut m, a, b, 2, 0.5).unwrap();
        let rep = m.end_op();
        m.check_invariants().unwrap();
        assert!(closed(&m));
        assert_eq!(r.ring.len(), 4);
        assert_eq!(r.edge_loops.len(), 2);
        assert_eq!(r.edge_loops[0].len(), 4);
        assert_eq!(m.face_count(), 6 + 8);
        assert_eq!(rep.replaced.len(), 4);
        assert!(rep.replaced.values().all(|v| v.len() == 3));
    }

    #[test]
    fn loop_cut_cylinder_stops_at_caps() {
        let mut m = Mesh::new();
        let r = create_cylinder(&mut m, Mat4::IDENTITY, 0.5, 1.0, 8, true).unwrap();
        let side = m.face(r["sides"][0]).unwrap().clone();
        // horizontal edge of a side quad → ring goes around the cylinder
        let (a, b) = side
            .half_edges()
            .find(|&(a, b)| (m.pos(a).unwrap().y - m.pos(b).unwrap().y).abs() > 0.5)
            .unwrap();
        let res = loop_cut(&mut m, a, b, 1, 0.5).unwrap();
        assert_eq!(res.ring.len(), 8);
        m.check_invariants().unwrap();
        assert!(closed(&m));
    }

    #[test]
    fn subdivide_quads_and_ngons() {
        let mut m = Mesh::new();
        let r = create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        let top: BTreeSet<_> = r["top"].iter().copied().collect();
        subdivide(&mut m, &top, 2).unwrap();
        m.check_invariants().unwrap();
        assert!(closed(&m));
        assert_eq!(m.face_count(), 5 + 9);
        let mut c = Mesh::new();
        let r = create_cylinder(&mut c, Mat4::IDENTITY, 0.5, 1.0, 6, true).unwrap();
        subdivide(&mut c, &r["top_cap"].iter().copied().collect(), 1).unwrap();
        c.check_invariants().unwrap();
        assert!(closed(&c));
        let all: BTreeSet<_> = c
            .face_ids()
            .into_iter()
            .filter(|&f| c.face(f).unwrap().len() == 3)
            .collect();
        let _ = all;
    }
}
