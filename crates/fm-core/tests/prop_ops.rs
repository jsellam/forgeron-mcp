//! Property test: random sequences of operations keep the mesh valid and never reuse IDs.

use fm_core::idlist::EdgeRef;
use fm_core::ops;
use fm_core::primitives::create_box;
use fm_core::{Mesh, Topology};
use glam::{Mat4, Vec3};
use proptest::prelude::*;
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
enum Op {
    Extrude(usize, f32, bool),
    Inset(usize, f32),
    LoopCut(usize, u32),
    Bevel(usize, f32, u32),
    Subdivide(usize),
    Delete(usize),
    Move(usize, [f32; 3]),
    Flip(usize),
    Mirror,
    Merge,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        (any::<usize>(), -1.0f32..1.0, any::<bool>()).prop_map(|(f, d, i)| Op::Extrude(f, d, i)),
        (any::<usize>(), 0.01f32..0.4).prop_map(|(f, t)| Op::Inset(f, t)),
        (any::<usize>(), 1u32..3).prop_map(|(e, c)| Op::LoopCut(e, c)),
        (any::<usize>(), 0.01f32..0.2, 1u32..3).prop_map(|(e, w, s)| Op::Bevel(e, w, s)),
        any::<usize>().prop_map(Op::Subdivide),
        any::<usize>().prop_map(Op::Delete),
        (any::<usize>(), prop::array::uniform3(-0.5f32..0.5)).prop_map(|(f, o)| Op::Move(f, o)),
        any::<usize>().prop_map(Op::Flip),
        Just(Op::Mirror),
        Just(Op::Merge),
    ]
}

fn nth<T: Copy>(v: &[T], i: usize) -> Option<T> {
    if v.is_empty() {
        None
    } else {
        Some(v[i % v.len()])
    }
}

fn apply(m: &mut Mesh, op: &Op) -> Result<(), fm_core::ToolError> {
    let faces = m.face_ids();
    let edges: Vec<[u32; 2]> = m.edges().map(|(_, e)| e.v).collect();
    let Some(f) = nth(
        &faces,
        match op {
            Op::Extrude(i, ..)
            | Op::Inset(i, _)
            | Op::Subdivide(i)
            | Op::Delete(i)
            | Op::Move(i, _)
            | Op::Flip(i) => *i,
            _ => 0,
        },
    ) else {
        return Ok(());
    };
    let one = BTreeSet::from([f]);
    match op {
        Op::Extrude(_, d, ind) => ops::extrude(m, &one, *d, *ind, ops::Direction::Normal).map(drop),
        Op::Inset(_, t) => ops::inset(m, &one, *t, 0.0, false).map(drop),
        Op::LoopCut(i, c) => {
            let e = nth(&edges, *i).unwrap();
            ops::loop_cut(m, e[0], e[1], *c, 0.5).map(drop)
        }
        Op::Bevel(i, w, s) => {
            let e = nth(&edges, *i).unwrap();
            ops::bevel(m, &[EdgeRef::Pair(e)], *w, *s).map(drop)
        }
        Op::Subdivide(_) => ops::subdivide(m, &one, 1).map(drop),
        Op::Delete(_) => ops::delete_faces(m, &one),
        Op::Move(_, o) => {
            ops::translate(m, &ops::verts_of_faces(m, &one), Vec3::from(*o)).map(drop)
        }
        Op::Flip(_) => ops::flip_normals(m, &one).map(drop),
        Op::Mirror => ops::mirror(m, fm_core::Axis::X, 1e-4).map(drop),
        Op::Merge => ops::merge_vertices(m, None, 1e-4, false).map(drop),
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 200, ..ProptestConfig::default() })]

    #[test]
    fn random_op_sequences_keep_invariants(seq in prop::collection::vec(op(), 1..12)) {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 1.0], [2, 1, 1]).unwrap();
        let mut seen_faces: BTreeSet<u32> = m.face_ids().into_iter().collect();
        let mut seen_verts: BTreeSet<u32> = m.vertices().map(|(v, _)| v).collect();
        for op in &seq {
            let before = m.clone();
            m.begin_op();
            let res = apply(&mut m, op);
            let rep = m.end_op();
            if res.is_err() {
                m = before; // the tool layer restores the snapshot on error
                m.rebuild_index();
                continue;
            }
            prop_assert!(m.check_invariants().is_ok(), "{:?}: {:?}", op, m.check_invariants());
            let _ = Topology::new(&m);
            for f in &rep.faces_created {
                prop_assert!(seen_faces.insert(*f), "face id {} reused after {:?}", f, op);
            }
            for v in &rep.vertices_created {
                prop_assert!(seen_verts.insert(*v), "vertex id {} reused after {:?}", v, op);
            }
        }
    }
}
