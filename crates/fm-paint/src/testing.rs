//! Small painted objects and texel lookups for the tests of this crate.

use fm_core::{FaceId, Mesh};
use fm_scene::Object;
use fm_scene::paint::{PaintKind, PaintMode, PaintOp, Rgba, Texture};
use glam::{Mat4, Vec2, Vec3};
use std::sync::Arc;

/// One planar UV island per face in a grid, same texel density everywhere.
pub(crate) fn atlas_uvs(m: &mut Mesh) {
    let ids = m.face_ids();
    let n = (ids.len() as f32).sqrt().ceil() as usize;
    let cell = 1.0 / n as f32;
    let mut ext: f32 = 0.0;
    let mut flat = Vec::new();
    for &f in &ids {
        let face = m.face(f).unwrap();
        let nrm = m.face_normal(face);
        let a = nrm.any_orthonormal_vector();
        let b = nrm.cross(a);
        let pts: Vec<Vec2> = m
            .face_points(face)
            .iter()
            .map(|p| Vec2::new(p.dot(a), p.dot(b)))
            .collect();
        let lo = pts.iter().fold(Vec2::splat(f32::MAX), |x, p| x.min(*p));
        let pts: Vec<Vec2> = pts.iter().map(|p| *p - lo).collect();
        for p in &pts {
            ext = ext.max(p.x).max(p.y);
        }
        flat.push(pts);
    }
    let k = cell * 0.9 / ext;
    for (i, (&f, pts)) in ids.iter().zip(flat).enumerate() {
        let o = Vec2::new((i % n) as f32, (i / n) as f32) * cell + Vec2::splat(cell * 0.05);
        m.face_mut(f).unwrap().uvs = Some(pts.iter().map(|p| o + *p * k).collect());
    }
}

pub(crate) fn object_from(build: impl FnOnce(&mut Mesh)) -> Object {
    let mut o = Object::new("t").unwrap();
    let root = o.root();
    let m = o.mesh_mut(root);
    build(m);
    atlas_uvs(m);
    o.state.paint.mode = PaintMode::Texture;
    o
}

pub(crate) fn fill_all(o: &mut Object, c: [u8; 4]) {
    o.state.paint.ops = vec![PaintOp::new(None, PaintKind::Fill { color: Rgba(c) })];
    let mid = o.node(o.root()).mesh.unwrap();
    let m = Arc::make_mut(o.state.meshes.get_mut(&mid).unwrap());
    for f in m.face_ids() {
        m.face_mut(f).unwrap().paint = Some(0);
    }
}

pub(crate) fn root_mesh(o: &Object) -> &Mesh {
    &o.state.meshes[&o.node(o.root()).mesh.unwrap()]
}

/// The face whose normal is closest to `n` among faces whose centroid is nearest `c`.
pub(crate) fn face_near(o: &Object, n: Vec3, c: Vec3) -> FaceId {
    let m = root_mesh(o);
    m.faces()
        .filter(|(_, f)| m.face_normal(f).dot(n) > 0.99)
        .min_by(|a, b| {
            let da = (m.face_centroid(a.1) - c).length();
            let db = (m.face_centroid(b.1) - c).length();
            da.partial_cmp(&db).unwrap()
        })
        .unwrap()
        .0
}

/// Baked texel at local point `p` of face `f`.
pub(crate) fn texel(o: &Object, t: &Texture, f: FaceId, p: Vec3) -> [u8; 4] {
    let m = root_mesh(o);
    let face = m.face(f).unwrap();
    let pts = m.face_points(face);
    let uv = face.uvs.as_ref().unwrap();
    for tr in fm_core::triangulate::triangulate(&pts) {
        let (a, b, c) = (pts[tr[0]], pts[tr[1]], pts[tr[2]]);
        let n = (b - a).cross(c - a);
        let area = n.length_squared();
        let w0 = (b - p).cross(c - p).dot(n) / area;
        let w1 = (c - p).cross(a - p).dot(n) / area;
        let w2 = 1.0 - w0 - w1;
        if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
            return t.sample_nearest(uv[tr[0]] * w0 + uv[tr[1]] * w1 + uv[tr[2]] * w2);
        }
    }
    panic!("point {p} not on face {f}");
}

pub(crate) const GREY: [u8; 4] = [128, 128, 128, 255];

pub(crate) fn cube() -> Object {
    let mut o = object_from(|m| {
        fm_core::primitives::create_box(m, Mat4::IDENTITY, [2.0, 2.0, 2.0], [1, 1, 1]).unwrap();
    });
    fill_all(&mut o, GREY);
    o
}

pub(crate) fn hard_edges(o: &mut Object, width: f32) {
    let e = &mut o.state.paint.finish.edges;
    e.highlight = 1.0;
    e.width = width;
    e.irregularity = 0.0;
}

/// A 2×1×1 box whose right half is extruded 1 m up: a concave edge along x = 0, y = 0.5.
pub(crate) fn l_shape() -> Object {
    let mut o = object_from(|m| {
        fm_core::primitives::create_box(m, Mat4::IDENTITY, [2.0, 1.0, 1.0], [2, 1, 1]).unwrap();
        let right_top = m
            .faces()
            .find(|(_, f)| m.face_normal(f).y > 0.99 && m.face_centroid(f).x > 0.0)
            .unwrap()
            .0;
        fm_core::ops::extrude::extrude(
            m,
            &[right_top].into(),
            1.0,
            false,
            fm_core::ops::extrude::Direction::Normal,
        )
        .unwrap();
    });
    fill_all(&mut o, GREY);
    o
}
