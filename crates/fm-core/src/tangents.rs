//! Triangle corners with MikkTSpace tangents (§12), shared by the GLB export and the bake of
//! the normal map: a map only decodes right with the very tangents it was baked with.

use crate::mesh::{FaceId, Mesh};
use glam::{Vec2, Vec3, Vec4};

/// UV of a face corner: `(face, corner index, stored corner UV) → UV`.
pub type UvFn<'a> = dyn Fn(FaceId, usize, Option<Vec2>) -> Option<Vec2> + 'a;

/// One corner of one triangle, before any welding.
#[derive(Debug, Clone, Copy)]
pub struct TriCorner {
    pub face: FaceId,
    /// Index of the corner in the face.
    pub corner: usize,
    pub vert: u32,
    pub pos: Vec3,
    /// Shading normal.
    pub normal: Vec3,
    /// Zero where `uv` gives none.
    pub uv: Vec2,
    /// Unit tangent along +U in xyz, side of the bitangent in w.
    pub tangent: Vec4,
}

/// Three corners per triangle, in `mesh.faces()` then `triangulate` order. Bitangent =
/// cross(normal, tangent.xyz) * tangent.w, pointing toward the top of the image (-V), as glTF
/// wants it. Without `tangents`, or where the UVs give no direction, the tangent is any one
/// perpendicular to the normal, with w = 1.
pub fn triangle_corners(mesh: &Mesh, uv: &UvFn, tangents: bool) -> Vec<TriCorner> {
    let normals = crate::normals::corner_normals(mesh);
    let mut corners = Vec::new();
    for (face, f) in mesh.faces() {
        let pts = mesh.face_points(f);
        let per: Vec<TriCorner> = f
            .verts
            .iter()
            .enumerate()
            .map(|(corner, &vert)| {
                let normal = normals[&face][corner];
                let stored = f.uvs.as_ref().map(|u| u[corner]);
                TriCorner {
                    face,
                    corner,
                    vert,
                    pos: pts[corner],
                    normal,
                    uv: uv(face, corner, stored).unwrap_or(Vec2::ZERO),
                    tangent: any_tangent(normal),
                }
            })
            .collect();
        for t in crate::triangulate::triangulate(&pts) {
            corners.extend([per[t[0]], per[t[1]], per[t[2]]]);
        }
    }
    if tangents {
        // Over unwelded triangles, as the algorithm expects.
        let _ = bevy_mikktspace::generate_tangents(&mut MikkTris(&mut corners));
    }
    corners
}

struct MikkTris<'a>(&'a mut [TriCorner]);

impl bevy_mikktspace::Geometry for MikkTris<'_> {
    fn num_faces(&self) -> usize {
        self.0.len() / 3
    }
    fn num_vertices_of_face(&self, _face: usize) -> usize {
        3
    }
    fn position(&self, face: usize, vert: usize) -> [f32; 3] {
        self.0[face * 3 + vert].pos.to_array()
    }
    fn normal(&self, face: usize, vert: usize) -> [f32; 3] {
        self.0[face * 3 + vert].normal.to_array()
    }
    fn tex_coord(&self, face: usize, vert: usize) -> [f32; 2] {
        self.0[face * 3 + vert].uv.to_array()
    }
    fn set_tangent(&mut self, ts: Option<bevy_mikktspace::TangentSpace>, face: usize, vert: usize) {
        if let Some(ts) = ts {
            // Its sign is for a V that goes up; ours goes down the image.
            let t = Vec4::from_array(ts.tangent_encoded());
            self.0[face * 3 + vert].tangent = t.truncate().extend(-t.w);
        }
    }
}

/// A unit tangent perpendicular to `n`, with w = 1.
fn any_tangent(n: Vec3) -> Vec4 {
    let t = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    (t - n * n.dot(t)).normalize_or_zero().extend(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Face;
    use crate::primitives::create_box;
    use glam::Mat4;

    fn stored(_: FaceId, _: usize, uv: Option<Vec2>) -> Option<Vec2> {
        uv
    }

    /// A square in XY facing +Z, U along +X and V down, or with U mirrored.
    fn quad(mirrored: bool) -> Mesh {
        let mut mesh = Mesh::new();
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        let verts = corners.map(|(x, y)| mesh.add_vertex(Vec3::new(x, y, 0.0)));
        let uvs = corners.map(|(x, y)| Vec2::new(if mirrored { 1.0 - x } else { x }, 1.0 - y));
        mesh.add_face(Face {
            verts: verts.to_vec(),
            uvs: Some(uvs.to_vec()),
            smooth: false,
            paint: None,
        })
        .unwrap();
        mesh
    }

    #[test]
    fn the_bitangent_points_to_the_top_of_the_image() {
        for (mirrored, sign) in [(false, 1.0), (true, -1.0)] {
            let corners = triangle_corners(&quad(mirrored), &stored, true);
            let order: Vec<_> = corners.iter().map(|c| c.corner).collect();
            assert_eq!(order, [0, 1, 2, 0, 2, 3]);
            for c in corners {
                assert_eq!(c.tangent, Vec4::new(sign, 0.0, 0.0, sign), "{c:?}");
                // The image's top is at +Y, mirrored or not.
                let bitangent = c.normal.cross(c.tangent.truncate()) * c.tangent.w;
                assert_eq!(bitangent, Vec3::Y);
            }
        }
    }

    #[test]
    fn degenerate_uvs_still_give_unit_tangents() {
        // A box has faces along every axis, +X and -X included.
        let mut mesh = Mesh::new();
        create_box(&mut mesh, Mat4::IDENTITY, [1.0, 2.0, 3.0], [1, 1, 1]).unwrap();
        let one_point = |_: FaceId, _: usize, _: Option<Vec2>| Some(Vec2::splat(0.25));
        let a_line = |_: FaceId, c: usize, _: Option<Vec2>| Some(Vec2::new(c as f32 * 0.1, 0.5));
        // One triangle of two has no area in the image.
        let collapsed =
            |_: FaceId, c: usize, uv: Option<Vec2>| if c == 3 { Some(Vec2::X) } else { uv };
        let square = quad(false);
        let cases = [
            (&mesh, &one_point as &UvFn),
            (&mesh, &a_line),
            (&square, &collapsed),
        ];
        for (mesh, uv) in cases {
            for c in triangle_corners(mesh, uv, true) {
                let t = c.tangent.truncate();
                assert!((t.length() - 1.0).abs() < 1e-4, "{c:?}");
                assert!(t.dot(c.normal).abs() < 1e-4, "{c:?}");
                assert_eq!(c.tangent.w.abs(), 1.0, "{c:?}");
            }
        }
        // All on one point: nothing gives the side, so w is 1.
        let corners = triangle_corners(&mesh, &one_point, true);
        assert!(corners.iter().all(|c| c.tangent.w == 1.0), "{corners:?}");
    }

    #[test]
    fn corners_come_in_face_then_triangle_order() {
        // The bake finds a triangle by its index here, so faces without UVs count too, and
        // the place of a deleted face does not.
        let mut mesh = Mesh::new();
        let mut face = |x: f32, sides: usize, with_uvs: bool| {
            let turn = std::f32::consts::TAU / sides as f32;
            let at: Vec<Vec2> = (0..sides)
                .map(|i| Vec2::from_angle(i as f32 * turn))
                .collect();
            let verts = at
                .iter()
                .map(|p| mesh.add_vertex(p.extend(0.0) + Vec3::X * x));
            let verts = verts.collect();
            mesh.add_face(Face {
                verts,
                uvs: with_uvs.then(|| at.iter().map(|p| *p * 0.1 + 0.5).collect()),
                smooth: false,
                paint: None,
            })
            .unwrap()
        };
        let first = face(0.0, 4, true);
        let deleted = face(3.0, 4, true);
        let bare = face(6.0, 5, false);
        let last = face(9.0, 3, true);
        mesh.remove_face(deleted).unwrap();
        let mut want = Vec::new();
        for (f, face) in mesh.faces() {
            for t in crate::triangulate::triangulate(&mesh.face_points(face)) {
                want.extend(t.map(|corner| (f, corner)));
            }
        }
        for tangents in [false, true] {
            let corners = triangle_corners(&mesh, &stored, tangents);
            let order: Vec<_> = corners.iter().map(|c| (c.face, c.corner)).collect();
            assert_eq!(order, want);
            let faces: Vec<FaceId> = corners.chunks(3).map(|t| t[0].face).collect();
            assert_eq!(faces, [first, first, bare, bare, bare, last]);
        }
    }
}
