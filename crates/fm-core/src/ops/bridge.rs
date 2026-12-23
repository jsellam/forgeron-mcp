//! Bridge: connect two openings (or two face regions, which are removed) with new faces.

use super::edit::delete_faces;
use crate::error::{ErrorCode, ToolError, ToolResult};
use crate::idlist::EdgeRef;
use crate::mesh::{Face, FaceId, Mesh, VertId};
use crate::topology::Topology;
use glam::Vec3;
use std::collections::{BTreeMap, BTreeSet};

/// One end of a bridge.
#[derive(Debug, Clone)]
pub enum BridgeEnd {
    /// A connected region; its faces are removed and its outline is bridged.
    Faces(BTreeSet<FaceId>),
    /// Boundary edges forming one loop or one chain.
    Edges(Vec<EdgeRef>),
}

/// Vertices in the direction the new faces run along them, and for each edge the face whose
/// attributes the new face takes.
struct Rail {
    verts: Vec<VertId>,
    like: Vec<FaceId>,
    closed: bool,
}

fn geometry(msg: impl Into<String>) -> ToolError {
    ToolError::new(ErrorCode::GeometryError, msg)
}

/// Order directed edges into one loop or chain.
fn order(edges: BTreeMap<VertId, Vec<(VertId, FaceId)>>, what: &str) -> ToolResult<Rail> {
    let total: usize = edges.values().map(Vec::len).sum();
    let one = || {
        geometry(format!("{what} do not form a single loop or chain"))
            .hint("each end must be one connected opening, or a face region without holes")
    };
    if total == 0 || edges.values().any(|v| v.len() > 1) {
        return Err(one());
    }
    let ends: BTreeSet<VertId> = edges.values().map(|v| v[0].0).collect();
    let start = edges.keys().find(|v| !ends.contains(v)).copied();
    let closed = start.is_none();
    let first = start.unwrap_or(*edges.keys().next().unwrap());
    let (mut verts, mut like) = (vec![first], Vec::new());
    let mut at = first;
    while let Some(next) = edges.get(&at).map(|v| v[0]) {
        like.push(next.1);
        at = next.0;
        if at == first || like.len() > total {
            break;
        }
        verts.push(at);
    }
    if like.len() != total || (closed && at != first) {
        return Err(one());
    }
    Ok(Rail {
        verts,
        like,
        closed,
    })
}

fn rail(mesh: &Mesh, topo: &Topology, end: &BridgeEnd, name: &str) -> ToolResult<Rail> {
    let mut edges: BTreeMap<VertId, Vec<(VertId, FaceId)>> = BTreeMap::new();
    match end {
        BridgeEnd::Faces(faces) => {
            for &f in faces {
                for (a, b) in mesh.get_face(f)?.half_edges() {
                    if !topo.half_faces(b, a).iter().any(|g| faces.contains(g)) {
                        // The new face replaces `f` along this edge.
                        edges.entry(a).or_default().push((b, f));
                    }
                }
            }
            order(
                edges,
                &format!("the outline edges of the faces of `{name}`"),
            )
        }
        BridgeEnd::Edges(refs) => {
            let mut seen = BTreeSet::new();
            for &r in refs {
                let (id, [a, b]) = mesh.resolve_edge(r)?;
                if !seen.insert(id) {
                    continue;
                }
                if topo.edge_face_count(a, b) != 1 {
                    return Err(geometry(format!(
                        "edge [{a}, {b}] of `{name}` is not on an open boundary"
                    ))
                    .hint("bridge faces instead (they are removed), or delete the faces that close the opening"));
                }
                // The existing face runs one way along the edge, the new one the other way.
                let (from, to) = if topo.half_face(a, b).is_some() {
                    (b, a)
                } else {
                    (a, b)
                };
                edges
                    .entry(from)
                    .or_default()
                    .push((to, topo.edge_faces(a, b)[0]));
            }
            order(edges, &format!("the edges of `{name}`"))
        }
    }
}

/// Connect two ends with `segments` rows of quads. Ends must have the same number of edges;
/// closed loops are matched so that the connecting edges are shortest, then turned by
/// `twist` edges. Returns the new faces.
pub fn bridge(
    mesh: &mut Mesh,
    a: &BridgeEnd,
    b: &BridgeEnd,
    segments: u32,
    twist: i32,
) -> ToolResult<Vec<FaceId>> {
    if !(1..=64).contains(&segments) {
        return Err(ToolError::invalid("segments must be between 1 and 64"));
    }
    let topo = Topology::new(mesh);
    let (ra, rb) = (rail(mesh, &topo, a, "a")?, rail(mesh, &topo, b, "b")?);
    if ra.closed != rb.closed {
        return Err(geometry(
            "one end is a closed loop and the other an open chain",
        ));
    }
    if ra.like.len() != rb.like.len() {
        return Err(geometry(format!(
            "`a` has {} edges and `b` has {}: both ends need the same number",
            ra.like.len(),
            rb.like.len()
        ))
        .hint("add edges to the simpler end with loop_cut or subdivide, or build both with the same segments"));
    }
    if ra.verts.iter().any(|v| rb.verts.contains(v)) {
        return Err(geometry("the two ends share a vertex"));
    }
    if twist != 0 && !ra.closed {
        return Err(ToolError::invalid("twist applies to closed loops only"));
    }
    // Along the new surface the two ends run in opposite directions.
    let n = ra.verts.len();
    let mut other = rb.verts.clone();
    other.reverse();
    let pa: Vec<Vec3> = ra
        .verts
        .iter()
        .map(|&v| mesh.pos(v))
        .collect::<Result<_, _>>()?;
    let pb: Vec<Vec3> = other
        .iter()
        .map(|&v| mesh.pos(v))
        .collect::<Result<_, _>>()?;
    if ra.closed {
        let cost = |r: usize| -> f32 {
            (0..n)
                .map(|i| pa[i].distance_squared(pb[(i + r) % n]))
                .sum()
        };
        let best = (0..n)
            .min_by(|&x, &y| cost(x).total_cmp(&cost(y)))
            .unwrap_or(0);
        let shift = (best as i64 + twist as i64).rem_euclid(n as i64) as usize;
        other.rotate_left(shift);
    }
    let pb: Vec<Vec3> = other
        .iter()
        .map(|&v| mesh.pos(v))
        .collect::<Result<_, _>>()?;
    let mut rows: Vec<Vec<VertId>> = vec![ra.verts.clone()];
    for s in 1..segments {
        let t = s as f32 / segments as f32;
        rows.push(
            (0..n)
                .map(|i| mesh.add_vertex(pa[i].lerp(pb[i], t)))
                .collect(),
        );
    }
    rows.push(other);
    let mut created = Vec::new();
    for w in 0..rows.len() - 1 {
        for (i, &like) in ra.like.iter().enumerate() {
            let k = (i + 1) % n;
            let quad = vec![rows[w][i], rows[w][k], rows[w + 1][k], rows[w + 1][i]];
            let face: Face = mesh.get_face(like)?.derive(quad);
            created.push(mesh.add_face(face)?);
        }
    }
    let mut gone = BTreeSet::new();
    for end in [a, b] {
        if let BridgeEnd::Faces(f) = end {
            gone.extend(f.iter().copied());
        }
    }
    if !gone.is_empty() {
        delete_faces(mesh, &gone)?;
    }
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{inset, validate};
    use crate::primitives::create_box;
    use glam::Mat4;

    fn set(f: &[FaceId]) -> BridgeEnd {
        BridgeEnd::Faces(f.iter().copied().collect())
    }

    #[test]
    fn joins_two_boxes_into_one_closed_mesh() {
        let mut m = Mesh::new();
        let l = create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1; 3]).unwrap();
        let far = Mat4::from_translation(Vec3::new(3.0, 0.5, 0.0));
        let r = create_box(&mut m, far, [1.0; 3], [1; 3]).unwrap();
        let new = bridge(&mut m, &set(&l["right"]), &set(&r["left"]), 3, 0).unwrap();
        assert_eq!(new.len(), 12);
        assert_eq!(m.face_count(), 10 + 12);
        let v = validate(&m);
        assert!(v.closed && v.issues.is_empty() && !v.inside_out, "{v:?}");
    }

    #[test]
    fn cuts_a_hole_through_a_box_and_twists() {
        let mut m = Mesh::new();
        let r = create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1; 3]).unwrap();
        let ends: BTreeSet<FaceId> = [r["front"][0], r["back"][0]].into();
        let i = inset(&mut m, &ends, 0.2, 0.0, true).unwrap();
        let before = m.clone();
        bridge(&mut m, &set(&i.inner[..1]), &set(&i.inner[1..]), 1, 0).unwrap();
        let v = validate(&m);
        assert!(v.closed && v.issues.is_empty() && !v.inside_out, "{v:?}");
        // the tunnel's walls are straight: axis-aligned normals
        for (_, f) in m.faces() {
            assert!(m.face_normal(f).abs().max_element() > 0.999);
        }
        let mut t = before;
        bridge(&mut t, &set(&i.inner[..1]), &set(&i.inner[1..]), 1, 1).unwrap();
        assert!(
            t.faces()
                .any(|(_, f)| t.face_normal(f).abs().max_element() < 0.99)
        );
    }

    #[test]
    fn edges_need_an_opening_and_equal_counts() {
        let mut m = Mesh::new();
        let a = create_box(&mut m, Mat4::IDENTITY, [1.0; 3], [1; 3]).unwrap();
        let up = Mat4::from_translation(Vec3::Y * 3.0);
        let b = create_box(&mut m, up, [1.0; 3], [2, 1, 1]).unwrap();
        let e = bridge(&mut m, &set(&a["top"]), &set(&b["bottom"]), 1, 0).unwrap_err();
        assert!(
            e.message.contains("4 edges") && e.message.contains("6"),
            "{e}"
        );
        let outline = |m: &Mesh, f: FaceId| {
            m.face(f)
                .unwrap()
                .half_edges()
                .map(|(x, y)| EdgeRef::Pair([x, y]))
                .collect::<Vec<_>>()
        };
        let top = outline(&m, a["top"][0]);
        let e = bridge(
            &mut m,
            &BridgeEnd::Edges(top.clone()),
            &set(&b["left"]),
            1,
            0,
        );
        assert!(e.unwrap_err().message.contains("open boundary"));
        delete_faces(&mut m, &a["top"].iter().copied().collect()).unwrap();
        bridge(&mut m, &BridgeEnd::Edges(top), &set(&b["left"]), 1, 0).unwrap();
        let v = validate(&m);
        assert!(v.closed && !v.inside_out, "{v:?}");
    }
}
