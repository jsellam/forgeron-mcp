//! Charts from seams, chart-local vertices, and automatic seams.

use glam::Vec3;
use mf_core::mesh::edge_key;
use mf_core::{FaceId, Mesh, Topology, VertId};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, VecDeque};

/// Whether the edge a–b separates charts: a seam, a boundary or a non-manifold edge.
fn is_cut(mesh: &Mesh, topo: &Topology, a: VertId, b: VertId) -> bool {
    mesh.edge_between(a, b).is_some_and(|e| e.seam) || topo.edge_face_count(a, b) != 2
}

/// Faces of `faces` grouped into charts: connected through edges that are not seams,
/// boundaries or non-manifold. Deterministic order (by smallest face ID).
pub fn seam_charts(mesh: &Mesh, topo: &Topology, faces: &BTreeSet<FaceId>) -> Vec<Vec<FaceId>> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for &f0 in faces {
        if !seen.insert(f0) {
            continue;
        }
        let mut chart = vec![f0];
        let mut q = VecDeque::from([f0]);
        while let Some(f) = q.pop_front() {
            for (a, b) in mesh.face(f).unwrap().half_edges() {
                if is_cut(mesh, topo, a, b) {
                    continue;
                }
                for g in topo.edge_faces(a, b) {
                    if faces.contains(&g) && seen.insert(g) {
                        chart.push(g);
                        q.push_back(g);
                    }
                }
            }
        }
        chart.sort_unstable();
        out.push(chart);
    }
    out
}

/// Chart-local vertices: corners of the chart's faces grouped across non-cut edges, so a
/// vertex on a seam inside the chart gets one chart vertex per side.
pub struct ChartVerts {
    /// (face, corner index) -> chart vertex
    pub index: HashMap<(FaceId, usize), usize>,
    /// chart vertex -> mesh vertex
    pub vert: Vec<VertId>,
}

pub fn chart_vertices(mesh: &Mesh, topo: &Topology, chart: &[FaceId]) -> ChartVerts {
    let in_chart: BTreeSet<FaceId> = chart.iter().copied().collect();
    let mut corners: Vec<(FaceId, usize)> = Vec::new();
    let mut id: HashMap<(FaceId, usize), usize> = HashMap::new();
    for &f in chart {
        for c in 0..mesh.face(f).unwrap().verts.len() {
            id.insert((f, c), corners.len());
            corners.push((f, c));
        }
    }
    let mut parent: Vec<usize> = (0..corners.len()).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for &f in chart {
        let face = mesh.face(f).unwrap();
        let n = face.verts.len();
        for ca in 0..n {
            let cb = (ca + 1) % n;
            let (a, b) = (face.verts[ca], face.verts[cb]);
            if is_cut(mesh, topo, a, b) {
                continue;
            }
            for g in topo.edge_faces(a, b) {
                if g == f || !in_chart.contains(&g) {
                    continue;
                }
                let gf = mesh.face(g).unwrap();
                for (v, c) in [(a, ca), (b, cb)] {
                    if let Some(gc) = gf.corner_of(v) {
                        let (x, y) = (
                            find(&mut parent, id[&(f, c)]),
                            find(&mut parent, id[&(g, gc)]),
                        );
                        if x != y {
                            parent[x.max(y)] = x.min(y);
                        }
                    }
                }
            }
        }
    }
    let mut class: BTreeMap<usize, usize> = BTreeMap::new();
    let mut index = HashMap::new();
    let mut vert = Vec::new();
    for (i, &(f, c)) in corners.iter().enumerate() {
        let r = find(&mut parent, i);
        let k = *class.entry(r).or_insert_with(|| {
            vert.push(mesh.face(f).unwrap().verts[c]);
            vert.len() - 1
        });
        index.insert((f, c), k);
    }
    ChartVerts { index, vert }
}

/// Angle between the normals of the two faces of an edge, in degrees.
fn dihedral(mesh: &Mesh, f: FaceId, g: FaceId) -> f32 {
    let (a, b) = (mesh.face(f).unwrap(), mesh.face(g).unwrap());
    mesh.face_normal(a)
        .dot(mesh.face_normal(b))
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}

/// Edges to mark as seams so that every chart is a topological disk: edges sharper than
/// `angle_deg`, non-manifold edges, then a minimal cut graph per chart (boundaries are
/// joined, handles are cut, closed charts get one cut path). Existing seams are kept.
/// Returns the new seam edges (vertex pairs, sorted).
pub fn auto_seams(mesh: &Mesh, faces: &BTreeSet<FaceId>, angle_deg: f32) -> BTreeSet<[VertId; 2]> {
    let topo = Topology::new(mesh);
    let mut seams: BTreeSet<[VertId; 2]> = BTreeSet::new();
    // 1. Sharp and non-manifold edges.
    for &f in faces {
        for (a, b) in mesh.face(f).unwrap().half_edges() {
            let k = edge_key(a, b);
            let key = [k.0, k.1];
            if mesh.edge_between(a, b).is_some_and(|e| e.seam) {
                continue;
            }
            let fs = topo.edge_faces(a, b);
            if fs.len() > 2 || (fs.len() == 2 && dihedral(mesh, fs[0], fs[1]) > angle_deg) {
                seams.insert(key);
            }
        }
    }
    // 2. Cut graph per chart.
    let is_seam = |a: VertId, b: VertId, extra: &BTreeSet<[VertId; 2]>| {
        let k = edge_key(a, b);
        mesh.edge_between(a, b).is_some_and(|e| e.seam) || extra.contains(&[k.0, k.1])
    };
    // Charts with the provisional seams.
    let mut seen = BTreeSet::new();
    let mut charts: Vec<Vec<FaceId>> = Vec::new();
    for &f0 in faces {
        if !seen.insert(f0) {
            continue;
        }
        let mut chart = vec![f0];
        let mut q = VecDeque::from([f0]);
        while let Some(f) = q.pop_front() {
            for (a, b) in mesh.face(f).unwrap().half_edges() {
                if is_seam(a, b, &seams) || topo.edge_face_count(a, b) != 2 {
                    continue;
                }
                for g in topo.edge_faces(a, b) {
                    if faces.contains(&g) && seen.insert(g) {
                        chart.push(g);
                        q.push_back(g);
                    }
                }
            }
        }
        charts.push(chart);
    }
    let mut added = BTreeSet::new();
    for chart in &charts {
        let in_chart: BTreeSet<FaceId> = chart.iter().copied().collect();
        // Interior and boundary edges.
        let mut interior: BTreeMap<(VertId, VertId), [FaceId; 2]> = BTreeMap::new();
        let mut boundary: BTreeSet<(VertId, VertId)> = BTreeSet::new();
        for &f in chart {
            for (a, b) in mesh.face(f).unwrap().half_edges() {
                let k = edge_key(a, b);
                let fs: Vec<FaceId> = topo
                    .edge_faces(a, b)
                    .into_iter()
                    .filter(|g| in_chart.contains(g))
                    .collect();
                if fs.len() == 2 && !is_seam(a, b, &seams) && topo.edge_face_count(a, b) == 2 {
                    interior.insert(k, [fs[0], fs[1]]);
                } else {
                    boundary.insert(k);
                }
            }
        }
        // Dual spanning tree (BFS from the smallest face).
        let mut adj: BTreeMap<FaceId, Vec<((VertId, VertId), FaceId)>> = BTreeMap::new();
        for (&k, &[f, g]) in &interior {
            adj.entry(f).or_default().push((k, g));
            adj.entry(g).or_default().push((k, f));
        }
        let mut tree = BTreeSet::new();
        let mut visited = BTreeSet::from([chart[0]]);
        let mut q = VecDeque::from([chart[0]]);
        while let Some(f) = q.pop_front() {
            for &(k, g) in adj.get(&f).map(Vec::as_slice).unwrap_or(&[]) {
                if visited.insert(g) {
                    tree.insert(k);
                    q.push_back(g);
                }
            }
        }
        let mut cuts: Vec<(VertId, VertId)> = interior
            .keys()
            .filter(|k| !tree.contains(*k))
            .copied()
            .collect();
        // Boundary loops (components of boundary edges) become single, unprunable nodes.
        let mut bparent: BTreeMap<VertId, VertId> = BTreeMap::new();
        fn bfind(p: &mut BTreeMap<VertId, VertId>, x: VertId) -> VertId {
            let mut r = x;
            while let Some(&q) = p.get(&r) {
                if q == r {
                    break;
                }
                r = q;
            }
            p.insert(x, r);
            r
        }
        for &(a, b) in &boundary {
            bparent.entry(a).or_insert(a);
            bparent.entry(b).or_insert(b);
            let (x, y) = (bfind(&mut bparent, a), bfind(&mut bparent, b));
            if x != y {
                bparent.insert(x.max(y), x.min(y));
            }
        }
        let loops: BTreeSet<VertId> = bparent
            .keys()
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
            .map(|v| bfind(&mut bparent, v))
            .collect();
        // Node ids: boundary vertices -> (true, loop root), others -> (false, vertex).
        let node = |v: VertId, bp: &mut BTreeMap<VertId, VertId>| -> (bool, VertId) {
            if bp.contains_key(&v) {
                (true, bfind(bp, v))
            } else {
                (false, v)
            }
        };
        // Prune dangling cut edges (leaves that are not boundary loops).
        loop {
            let mut deg: BTreeMap<(bool, VertId), usize> = BTreeMap::new();
            let ends: Vec<((bool, VertId), (bool, VertId))> = cuts
                .iter()
                .map(|&(a, b)| (node(a, &mut bparent), node(b, &mut bparent)))
                .collect();
            for &(x, y) in &ends {
                *deg.entry(x).or_default() += 1;
                *deg.entry(y).or_default() += 1;
            }
            let before = cuts.len();
            let keep: Vec<bool> = ends
                .iter()
                .map(|(x, y)| !((!x.0 && deg[x] == 1) || (!y.0 && deg[y] == 1)))
                .collect();
            cuts = cuts
                .into_iter()
                .zip(keep)
                .filter(|(_, k)| *k)
                .map(|(c, _)| c)
                .collect();
            if cuts.len() == before {
                break;
            }
        }
        if loops.is_empty() && cuts.is_empty() {
            // Closed genus-0 chart: one cut path between two far-apart vertices.
            cuts = cut_path(mesh, &interior);
        }
        for (a, b) in cuts {
            added.insert([a, b]);
        }
    }
    seams.extend(added);
    seams
}

/// Shortest path (by length, over interior edges) between two far-apart vertices.
fn cut_path(
    mesh: &Mesh,
    interior: &BTreeMap<(VertId, VertId), [FaceId; 2]>,
) -> Vec<(VertId, VertId)> {
    let mut adj: BTreeMap<VertId, Vec<VertId>> = BTreeMap::new();
    for &(a, b) in interior.keys() {
        adj.entry(a).or_default().push(b);
        adj.entry(b).or_default().push(a);
    }
    let Some(&v0) = adj.keys().next() else {
        return vec![];
    };
    let pos = |v: VertId| mesh.vertex(v).unwrap_or(Vec3::ZERO);
    let far = |from: VertId| {
        adj.keys()
            .copied()
            .max_by(|&x, &y| {
                pos(x)
                    .distance(pos(from))
                    .total_cmp(&pos(y).distance(pos(from)))
                    .then(y.cmp(&x))
            })
            .unwrap()
    };
    let a = far(v0);
    let b = far(a);
    // Dijkstra with integer-scaled distances for a total order.
    let mut dist: BTreeMap<VertId, u64> = BTreeMap::from([(a, 0)]);
    let mut prev: BTreeMap<VertId, VertId> = BTreeMap::new();
    let mut heap = BinaryHeap::from([std::cmp::Reverse((0u64, a))]);
    while let Some(std::cmp::Reverse((d, v))) = heap.pop() {
        if v == b {
            break;
        }
        if dist.get(&v).is_some_and(|&x| x < d) {
            continue;
        }
        for &w in &adj[&v] {
            let nd = d + (pos(v).distance(pos(w)) as f64 * 1e6) as u64;
            if dist.get(&w).is_none_or(|&x| nd < x) {
                dist.insert(w, nd);
                prev.insert(w, v);
                heap.push(std::cmp::Reverse((nd, w)));
            }
        }
    }
    let mut out = Vec::new();
    let mut v = b;
    while let Some(&p) = prev.get(&v) {
        out.push(edge_key(p, v));
        v = p;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;
    use mf_core::primitives::{create_box, create_cylinder, create_sphere};

    fn mark(m: &mut Mesh, seams: &BTreeSet<[VertId; 2]>) {
        for &[a, b] in seams {
            if let Some(id) = m.edge_id(a, b) {
                m.edge_mut(id).unwrap().seam = true;
            }
        }
    }

    fn disk_like(m: &Mesh) -> bool {
        let topo = Topology::new(m);
        let faces: BTreeSet<FaceId> = m.face_ids().into_iter().collect();
        seam_charts(m, &topo, &faces).iter().all(|c| {
            let cv = chart_vertices(m, &topo, c);
            let v = cv.vert.len() as i64;
            let f = c.len() as i64;
            let mut edges = BTreeSet::new();
            for &x in c {
                let face = m.face(x).unwrap();
                let n = face.verts.len();
                for i in 0..n {
                    let (p, q) = (cv.index[&(x, i)], cv.index[&(x, (i + 1) % n)]);
                    edges.insert((p.min(q), p.max(q)));
                }
            }
            v - edges.len() as i64 + f == 1
        })
    }

    #[test]
    fn auto_seams_make_disks() {
        for kind in 0..3 {
            let mut m = Mesh::new();
            match kind {
                0 => drop(create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 1.0], [2, 2, 2]).unwrap()),
                1 => drop(create_cylinder(&mut m, Mat4::IDENTITY, 0.5, 2.0, 12, true).unwrap()),
                _ => drop(create_sphere(&mut m, Mat4::IDENTITY, 1.0, 12, 8).unwrap()),
            }
            let faces: BTreeSet<FaceId> = m.face_ids().into_iter().collect();
            let s = auto_seams(&m, &faces, 60.0);
            mark(&mut m, &s);
            assert!(disk_like(&m), "kind {kind}");
        }
    }
}
