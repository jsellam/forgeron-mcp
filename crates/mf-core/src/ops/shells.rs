//! Shells: the connected pieces of a mesh, and those planted into another one.

use crate::mesh::{FaceId, Mesh, VertId};
use crate::triangulate::triangulate;
use glam::Vec3;
use std::collections::{BTreeMap, BTreeSet};

/// A piece partly or fully inside another piece of the same mesh. Indices into [`shells`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sunk {
    pub shell: usize,
    pub into: usize,
    /// Share of its vertices inside the other one (0-1).
    pub buried: f32,
}

/// Faces of each connected piece (faces sharing a vertex), ordered by first face ID.
pub fn shells(mesh: &Mesh) -> Vec<Vec<FaceId>> {
    fn find(root: &mut BTreeMap<VertId, VertId>, v: VertId) -> VertId {
        let mut r = v;
        while let Some(&p) = root.get(&r).filter(|&&p| p != r) {
            r = p;
        }
        root.insert(v, r);
        r
    }
    let mut root: BTreeMap<VertId, VertId> = BTreeMap::new();
    for (_, f) in mesh.faces() {
        let a = find(&mut root, f.verts[0]);
        for &v in &f.verts[1..] {
            let b = find(&mut root, v);
            root.insert(b, a);
        }
    }
    let mut index: BTreeMap<VertId, usize> = BTreeMap::new();
    let mut out: Vec<Vec<FaceId>> = Vec::new();
    for (id, f) in mesh.faces() {
        let r = find(&mut root, f.verts[0]);
        let i = *index.entry(r).or_insert_with(|| {
            out.push(Vec::new());
            out.len() - 1
        });
        out[i].push(id);
    }
    out
}

/// Vertices tested per piece.
const SAMPLES: usize = 128;

struct Piece {
    verts: Vec<Vec3>,
    tris: Vec<[Vec3; 3]>,
    lo: Vec3,
    hi: Vec3,
}

impl Piece {
    fn new(mesh: &Mesh, faces: &[FaceId]) -> Piece {
        let mut ids = BTreeSet::new();
        let mut tris = Vec::new();
        for &f in faces {
            let face = mesh.face(f).unwrap();
            ids.extend(face.verts.iter().copied());
            let p = mesh.face_points(face);
            tris.extend(triangulate(&p).into_iter().map(|t| t.map(|i| p[i])));
        }
        let verts: Vec<Vec3> = ids.into_iter().filter_map(|v| mesh.vertex(v)).collect();
        let (lo, hi) = verts
            .iter()
            .fold((Vec3::MAX, Vec3::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
        Piece {
            verts,
            tris,
            lo,
            hi,
        }
    }

    /// Winding number: 1 inside a closed surface, 0 outside, 0.5 on it.
    fn winding(&self, p: Vec3) -> f32 {
        let mut sum = 0.0f64;
        for t in &self.tris {
            let [a, b, c] = t.map(|q| q - p);
            let (la, lb, lc) = (a.length(), b.length(), c.length());
            let den = la * lb * lc + a.dot(b) * lc + b.dot(c) * la + c.dot(a) * lb;
            sum += 2.0 * f64::from(a.dot(b.cross(c))).atan2(f64::from(den));
        }
        (sum / (4.0 * std::f64::consts::PI)) as f32
    }

    /// Share of `other`'s vertices inside this piece.
    fn holds(&self, other: &Piece) -> f32 {
        if self.lo.cmpgt(other.hi).any() || other.lo.cmpgt(self.hi).any() {
            return 0.0;
        }
        let step = other.verts.len().div_ceil(SAMPLES).max(1);
        let (mut n, mut inside) = (0, 0);
        for &p in other.verts.iter().step_by(step) {
            n += 1;
            if p.cmpgt(self.lo).all() && p.cmplt(self.hi).all() && self.winding(p).abs() > 0.75 {
                inside += 1;
            }
        }
        inside as f32 / n.max(1) as f32
    }
}

/// Pieces planted into another one, each with the piece that holds most of it. In a pair,
/// the one with fewer faces is the planted one, unless only the other has vertices inside.
/// `related` tells which pairs to look at.
pub fn sunk_shells(
    mesh: &Mesh,
    shells: &[Vec<FaceId>],
    related: impl Fn(usize, usize) -> bool,
) -> Vec<Sunk> {
    let pieces: Vec<Piece> = shells.iter().map(|s| Piece::new(mesh, s)).collect();
    let mut best: BTreeMap<usize, Sunk> = BTreeMap::new();
    for i in 0..shells.len() {
        for j in i + 1..shells.len() {
            if !related(i, j) {
                continue;
            }
            let (small, big) = if shells[j].len() <= shells[i].len() {
                (j, i)
            } else {
                (i, j)
            };
            for (a, b) in [(small, big), (big, small)] {
                let buried = pieces[b].holds(&pieces[a]);
                if buried > 0.0 {
                    let s = Sunk {
                        shell: a,
                        into: b,
                        buried,
                    };
                    let e = best.entry(a).or_insert(s);
                    if buried > e.buried {
                        *e = s;
                    }
                    break;
                }
            }
        }
    }
    best.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::create_box;
    use glam::Mat4;

    #[test]
    fn pieces_and_planted_pieces() {
        let mut m = Mesh::new();
        let mut add = |at: [f32; 3], size: [f32; 3]| {
            create_box(
                &mut m,
                Mat4::from_translation(Vec3::from(at)),
                size,
                [1, 1, 1],
            )
            .unwrap();
        };
        add([0.0; 3], [1.0; 3]);
        add([0.0, 0.6, 0.0], [0.2, 0.4, 0.2]); // half in
        add([0.0, 0.0, 0.0], [0.1; 3]); // hidden
        add([2.0, 0.0, 0.0], [1.0; 3]); // apart
        add([0.0, 0.0, 1.0], [1.0; 3]); // touching
        let s = shells(&m);
        assert_eq!(s.len(), 5);
        assert!(s.iter().all(|f| f.len() == 6));
        let sunk = sunk_shells(&m, &s, |_, _| true);
        let got: Vec<(usize, usize, f32)> =
            sunk.iter().map(|s| (s.shell, s.into, s.buried)).collect();
        assert_eq!(got, vec![(1, 0, 0.5), (2, 0, 1.0)]);
        assert!(sunk_shells(&m, &s, |_, _| false).is_empty());
    }
}
