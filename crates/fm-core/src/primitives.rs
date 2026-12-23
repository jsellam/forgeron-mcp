//! Primitive generators (§14.3). Geometry is added into an existing mesh.
//! Faces are counter-clockwise seen from outside (outward normals).

use crate::error::{ToolError, ToolResult};
use crate::mesh::{Face, FaceId, Mesh, VertId};
use glam::{Mat4, Vec3};
use std::collections::{BTreeMap, HashMap};
use std::f32::consts::TAU;

/// Face roles of a generated primitive, e.g. `top → [5]`.
pub type Roles = BTreeMap<&'static str, Vec<FaceId>>;

/// Adds vertices with exact-position welding (deterministic).
pub(crate) struct Builder<'a> {
    mesh: &'a mut Mesh,
    xf: Mat4,
    map: HashMap<[i64; 3], VertId>,
}

impl<'a> Builder<'a> {
    pub(crate) fn new(mesh: &'a mut Mesh, xf: Mat4) -> Self {
        Builder {
            mesh,
            xf,
            map: HashMap::new(),
        }
    }

    /// Add (or reuse) a vertex at local primitive position `p`.
    pub(crate) fn vert(&mut self, p: Vec3) -> VertId {
        let key = [p.x, p.y, p.z].map(|c| (c as f64 * 1e6).round() as i64);
        if let Some(&v) = self.map.get(&key) {
            return v;
        }
        let v = self.mesh.add_vertex(self.xf.transform_point3(p));
        self.map.insert(key, v);
        v
    }

    pub(crate) fn face(&mut self, verts: Vec<VertId>) -> ToolResult<FaceId> {
        self.mesh.add_face(Face::new(verts))
    }

    /// A grid of quads starting at `o`, spanning `u` and `v` with `nu × nv`
    /// cells; the face normal is `u × v`.
    fn grid(&mut self, o: Vec3, u: Vec3, v: Vec3, nu: u32, nv: u32) -> ToolResult<Vec<FaceId>> {
        let mut ids = vec![vec![0; (nv + 1) as usize]; (nu + 1) as usize];
        for i in 0..=nu {
            for j in 0..=nv {
                let p = o + u * (i as f32 / nu as f32) + v * (j as f32 / nv as f32);
                ids[i as usize][j as usize] = self.vert(p);
            }
        }
        let mut faces = Vec::new();
        for j in 0..nv as usize {
            for i in 0..nu as usize {
                faces.push(self.face(vec![
                    ids[i][j],
                    ids[i + 1][j],
                    ids[i + 1][j + 1],
                    ids[i][j + 1],
                ])?);
            }
        }
        Ok(faces)
    }
}

pub(crate) fn positive(name: &str, v: f32) -> ToolResult<()> {
    if !(v.is_finite() && v > 0.0) {
        return Err(ToolError::invalid(format!(
            "{name} must be a positive number (got {v})"
        )));
    }
    Ok(())
}

pub(crate) fn count(name: &str, v: u32, min: u32, max: u32) -> ToolResult<()> {
    if v < min || v > max {
        return Err(ToolError::invalid(format!(
            "{name} must be between {min} and {max} (got {v})"
        )));
    }
    Ok(())
}

/// Axis-aligned box centered at the origin before placement.
/// Roles: top (+Y), bottom (−Y), front (+Z), back (−Z), right (+X), left (−X).
pub fn create_box(
    mesh: &mut Mesh,
    xf: Mat4,
    size: [f32; 3],
    segments: [u32; 3],
) -> ToolResult<Roles> {
    for (i, n) in ["size[0]", "size[1]", "size[2]"].iter().enumerate() {
        positive(n, size[i])?;
        count("segments", segments[i], 1, 64)?;
    }
    let h = Vec3::from(size) * 0.5;
    let [sx, sy, sz] = segments;
    let (x, y, z) = (Vec3::X * size[0], Vec3::Y * size[1], Vec3::Z * size[2]);
    let mut b = Builder::new(mesh, xf);
    let mut roles = Roles::new();
    roles.insert("top", b.grid(Vec3::new(-h.x, h.y, h.z), x, -z, sx, sz)?);
    roles.insert("bottom", b.grid(Vec3::new(-h.x, -h.y, -h.z), x, z, sx, sz)?);
    roles.insert("front", b.grid(Vec3::new(-h.x, -h.y, h.z), x, y, sx, sy)?);
    roles.insert("back", b.grid(Vec3::new(h.x, -h.y, -h.z), -x, y, sx, sy)?);
    roles.insert("right", b.grid(Vec3::new(h.x, -h.y, h.z), -z, y, sz, sy)?);
    roles.insert("left", b.grid(Vec3::new(-h.x, -h.y, -h.z), z, y, sz, sy)?);
    Ok(roles)
}

/// Plane in XZ facing +Y. Role: faces.
pub fn create_plane(
    mesh: &mut Mesh,
    xf: Mat4,
    size: [f32; 2],
    subdivisions: [u32; 2],
) -> ToolResult<Roles> {
    positive("size[0]", size[0])?;
    positive("size[1]", size[1])?;
    count("subdivisions", subdivisions[0], 1, 256)?;
    count("subdivisions", subdivisions[1], 1, 256)?;
    let mut b = Builder::new(mesh, xf);
    let o = Vec3::new(-size[0] * 0.5, 0.0, size[1] * 0.5);
    let faces = b.grid(
        o,
        Vec3::X * size[0],
        -Vec3::Z * size[1],
        subdivisions[0],
        subdivisions[1],
    )?;
    Ok(Roles::from([("faces", faces)]))
}

fn ring(b: &mut Builder, r: f32, y: f32, segments: u32) -> Vec<VertId> {
    (0..segments)
        .map(|i| {
            // Counter-clockwise seen from +Y: angle grows from +X toward −Z.
            let a = i as f32 / segments as f32 * TAU;
            b.vert(Vec3::new(r * a.cos(), y, -r * a.sin()))
        })
        .collect()
}

/// Cylinder / cone / frustum along Y, centered at the origin before placement.
pub(crate) fn create_frustum(
    mesh: &mut Mesh,
    xf: Mat4,
    r_bottom: f32,
    r_top: f32,
    height: f32,
    segments: u32,
    caps: bool,
) -> ToolResult<Roles> {
    positive("height", height)?;
    count("segments", segments, 3, 256)?;
    if !(r_bottom >= 0.0 && r_top >= 0.0) || (r_bottom == 0.0 && r_top == 0.0) {
        return Err(ToolError::invalid(
            "radii must be non-negative and not both zero",
        ));
    }
    let hy = height * 0.5;
    let mut b = Builder::new(mesh, xf);
    let bottom = if r_bottom > 0.0 {
        ring(&mut b, r_bottom, -hy, segments)
    } else {
        vec![b.vert(Vec3::new(0.0, -hy, 0.0))]
    };
    let top = if r_top > 0.0 {
        ring(&mut b, r_top, hy, segments)
    } else {
        vec![b.vert(Vec3::new(0.0, hy, 0.0))]
    };
    let n = segments as usize;
    let mut sides = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        let f = match (bottom.len() > 1, top.len() > 1) {
            (true, true) => vec![bottom[i], bottom[j], top[j], top[i]],
            (true, false) => vec![bottom[i], bottom[j], top[0]],
            (false, true) => vec![bottom[0], top[j], top[i]],
            _ => unreachable!(),
        };
        sides.push(b.face(f)?);
    }
    let mut roles = Roles::new();
    roles.insert("sides", sides);
    if caps {
        if top.len() > 1 {
            let f = b.face(top.clone())?;
            roles.insert("top_cap", vec![f]);
        }
        if bottom.len() > 1 {
            let mut rev = bottom.clone();
            rev.reverse();
            let f = b.face(rev)?;
            roles.insert("bottom_cap", vec![f]);
        }
    }
    Ok(roles)
}

/// Cylinder along Y. Roles: top_cap, bottom_cap, sides.
pub fn create_cylinder(
    mesh: &mut Mesh,
    xf: Mat4,
    radius: f32,
    height: f32,
    segments: u32,
    caps: bool,
) -> ToolResult<Roles> {
    positive("radius", radius)?;
    create_frustum(mesh, xf, radius, radius, height, segments, caps)
}

/// Cone (or frustum when `radius_top > 0`) along Y. Roles: bottom_cap, top_cap (frustum), sides.
pub fn create_cone(
    mesh: &mut Mesh,
    xf: Mat4,
    radius_bottom: f32,
    radius_top: f32,
    height: f32,
    segments: u32,
) -> ToolResult<Roles> {
    create_frustum(mesh, xf, radius_bottom, radius_top, height, segments, true)
}

/// UV sphere. Roles: faces, top_pole_faces, bottom_pole_faces.
pub fn create_sphere(
    mesh: &mut Mesh,
    xf: Mat4,
    radius: f32,
    segments: u32,
    rings: u32,
) -> ToolResult<Roles> {
    positive("radius", radius)?;
    count("segments", segments, 3, 256)?;
    count("rings", rings, 2, 256)?;
    let mut b = Builder::new(mesh, xf);
    let top = b.vert(Vec3::new(0.0, radius, 0.0));
    let bottom = b.vert(Vec3::new(0.0, -radius, 0.0));
    let mut rows = Vec::new();
    for k in 1..rings {
        let phi = k as f32 / rings as f32 * std::f32::consts::PI;
        rows.push(ring(
            &mut b,
            radius * phi.sin(),
            radius * phi.cos(),
            segments,
        ));
    }
    let n = segments as usize;
    let (mut all, mut tp, mut bp) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..n {
        let j = (i + 1) % n;
        let f = b.face(vec![top, rows[0][i], rows[0][j]])?;
        tp.push(f);
        all.push(f);
    }
    for r in 0..rows.len() - 1 {
        for i in 0..n {
            let j = (i + 1) % n;
            let (u, d) = (&rows[r], &rows[r + 1]);
            all.push(b.face(vec![u[i], d[i], d[j], u[j]])?);
        }
    }
    let last = rows.last().unwrap();
    for i in 0..n {
        let j = (i + 1) % n;
        let f = b.face(vec![bottom, last[j], last[i]])?;
        bp.push(f);
        all.push(f);
    }
    Ok(Roles::from([
        ("faces", all),
        ("top_pole_faces", tp),
        ("bottom_pole_faces", bp),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outward(mesh: &Mesh) {
        mesh.check_invariants().unwrap();
        let (lo, hi) = mesh.bounds().unwrap();
        let c = (lo + hi) * 0.5;
        for (id, f) in mesh.faces() {
            let n = mesh.face_normal(f);
            let d = mesh.face_centroid(f) - c;
            assert!(n.dot(d) > 0.0, "face {id} points inward: n={n} d={d}");
        }
    }

    #[test]
    fn box_roles_and_normals() {
        let mut m = Mesh::new();
        let roles = create_box(&mut m, Mat4::IDENTITY, [2.0, 1.0, 3.0], [1, 1, 1]).unwrap();
        assert_eq!(m.vertex_count(), 8);
        assert_eq!(m.face_count(), 6);
        assert_eq!(m.edge_count(), 12);
        outward(&m);
        let top = m.face(roles["top"][0]).unwrap();
        assert!(m.face_normal(top).y > 0.99);
        let left = m.face(roles["left"][0]).unwrap();
        assert!(m.face_normal(left).x < -0.99);
        let front = m.face(roles["front"][0]).unwrap();
        assert!(m.face_normal(front).z > 0.99);
    }

    #[test]
    fn segmented_box_is_welded() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 1.0], [2, 3, 4]).unwrap();
        // closed: every edge used by exactly two faces
        let t = crate::topology::Topology::new(&m);
        assert!(t.edge_use.values().all(|&c| c == 2));
        outward(&m);
    }

    #[test]
    fn cylinder_cone_sphere_closed_and_outward() {
        for build in 0..4 {
            let mut m = Mesh::new();
            match build {
                0 => drop(create_cylinder(&mut m, Mat4::IDENTITY, 0.5, 2.0, 8, true).unwrap()),
                1 => drop(create_cone(&mut m, Mat4::IDENTITY, 0.5, 0.0, 1.0, 6).unwrap()),
                2 => drop(create_cone(&mut m, Mat4::IDENTITY, 0.5, 0.2, 1.0, 6).unwrap()),
                _ => drop(create_sphere(&mut m, Mat4::IDENTITY, 1.0, 8, 6).unwrap()),
            }
            let t = crate::topology::Topology::new(&m);
            assert!(
                t.edge_use.values().all(|&c| c == 2),
                "build {build} not closed"
            );
            outward(&m);
        }
    }
}
