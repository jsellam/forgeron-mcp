//! Extrude and inset (§14.4).

use crate::error::{ErrorCode, ToolError, ToolResult};
use crate::mesh::{FaceId, Mesh, VertId};
use crate::topology::Topology;
use glam::Vec3;
use std::collections::{BTreeMap, BTreeSet};

/// Extrusion direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Direction {
    /// Along the region's average normal (region mode) or each face's normal (individual mode).
    Normal,
    /// Along a fixed vector (local space); its length is ignored.
    Vector(Vec3),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtrudeResult {
    /// The moved (original) faces.
    pub top: Vec<FaceId>,
    /// The new side faces.
    pub sides: Vec<FaceId>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct InsetResult {
    pub inner: Vec<FaceId>,
    pub rim: Vec<FaceId>,
}

/// Boundary half-edges of a face region, in face-ID / corner order.
fn region_boundary(
    mesh: &Mesh,
    topo: &Topology,
    region: &BTreeSet<FaceId>,
) -> Vec<(FaceId, VertId, VertId)> {
    let mut out = Vec::new();
    for &f in region {
        let face = mesh.face(f).unwrap();
        for (a, b) in face.half_edges() {
            let inner = topo.half_faces(b, a).iter().any(|g| region.contains(g));
            if !inner {
                out.push((f, a, b));
            }
        }
    }
    out
}

fn region_verts(mesh: &Mesh, region: &BTreeSet<FaceId>) -> BTreeSet<VertId> {
    region
        .iter()
        .flat_map(|&f| mesh.face(f).unwrap().verts.clone())
        .collect()
}

/// Area-weighted average normal of a region (may be zero).
pub fn region_normal(mesh: &Mesh, region: &BTreeSet<FaceId>) -> Vec3 {
    region
        .iter()
        .map(|&f| mesh.face_normal_raw(mesh.face(f).unwrap()))
        .sum::<Vec3>()
        .normalize_or_zero()
}

/// Per-vertex normals averaged over the region's faces.
fn vertex_normals(mesh: &Mesh, region: &BTreeSet<FaceId>) -> BTreeMap<VertId, Vec3> {
    let mut acc: BTreeMap<VertId, Vec3> = BTreeMap::new();
    for &f in region {
        let face = mesh.face(f).unwrap();
        let n = mesh.face_normal(face);
        for &v in &face.verts {
            *acc.entry(v).or_default() += n;
        }
    }
    acc.values_mut().for_each(|n| *n = n.normalize_or_zero());
    acc
}

/// Duplicate the boundary vertices of `region` to `new_pos(v)`, re-point the
/// region's faces at them, and bridge the gap with quads `[a, b, b', a']`.
/// Returns (side faces, map original→duplicate).
fn split_region(
    mesh: &mut Mesh,
    region: &BTreeSet<FaceId>,
    new_pos: &dyn Fn(VertId, Vec3) -> Vec3,
    side_inherits_groups: bool,
) -> ToolResult<(Vec<FaceId>, BTreeMap<VertId, VertId>)> {
    let topo = Topology::new(mesh);
    let boundary = region_boundary(mesh, &topo, region);
    let bverts: BTreeSet<VertId> = boundary.iter().flat_map(|&(_, a, b)| [a, b]).collect();
    let mut dup = BTreeMap::new();
    for &v in &bverts {
        let p = mesh.pos(v)?;
        dup.insert(v, mesh.add_vertex(new_pos(v, p)));
    }
    for &f in region {
        let face = mesh.face(f).unwrap().clone();
        let verts: Vec<VertId> = face
            .verts
            .iter()
            .map(|v| *dup.get(v).unwrap_or(v))
            .collect();
        mesh.set_face_verts(f, verts, face.uvs.clone())?;
    }
    let mut sides = Vec::new();
    for &(f, a, b) in &boundary {
        let tmpl = mesh.face(f).unwrap().derive(vec![a, b, dup[&b], dup[&a]]);
        let id = if side_inherits_groups {
            mesh.add_face_like(f, tmpl)?
        } else {
            mesh.add_face(tmpl)?
        };
        sides.push(id);
    }
    mesh.sync_edges();
    Ok((sides, dup))
}

fn check_region(mesh: &Mesh, region: &BTreeSet<FaceId>) -> ToolResult<()> {
    if region.is_empty() {
        return Err(ToolError::invalid("no faces selected"));
    }
    for &f in region {
        mesh.get_face(f)?;
    }
    Ok(())
}

/// Extrude faces. `individual` extrudes each face separately.
pub fn extrude(
    mesh: &mut Mesh,
    region: &BTreeSet<FaceId>,
    distance: f32,
    individual: bool,
    dir: Direction,
) -> ToolResult<ExtrudeResult> {
    check_region(mesh, region)?;
    if !distance.is_finite() {
        return Err(ToolError::invalid("distance must be a finite number"));
    }
    if let Direction::Vector(v) = dir
        && v.length_squared() < 1e-12
    {
        return Err(ToolError::invalid("direction vector must be non-zero"));
    }
    let mut res = ExtrudeResult::default();
    let groups: Vec<BTreeSet<FaceId>> = if individual {
        region.iter().map(|&f| BTreeSet::from([f])).collect()
    } else {
        vec![region.clone()]
    };
    for g in groups {
        let interior: BTreeSet<VertId> = region_verts(mesh, &g);
        let offset_of: Box<dyn Fn(VertId) -> Vec3> = match dir {
            Direction::Vector(v) => {
                let o = v.normalize() * distance;
                Box::new(move |_| o)
            }
            Direction::Normal => {
                let n = region_normal(mesh, &g);
                if n.length_squared() > 0.25 {
                    let o = n * distance;
                    Box::new(move |_| o)
                } else {
                    let vn = vertex_normals(mesh, &g);
                    Box::new(move |v| vn.get(&v).copied().unwrap_or(Vec3::ZERO) * distance)
                }
            }
        };
        let (sides, dup) = split_region(mesh, &g, &|v, p| p + offset_of(v), false)?;
        for v in interior {
            if !dup.contains_key(&v) {
                let p = mesh.pos(v)?;
                mesh.set_pos(v, p + offset_of(v));
            }
        }
        res.top.extend(g.iter().copied());
        res.sides.extend(sides);
    }
    res.top.sort_unstable();
    Ok(res)
}

/// Inset faces by `thickness` (in the face plane), then optionally push the
/// inner faces along their normal by `depth`.
pub fn inset(
    mesh: &mut Mesh,
    region: &BTreeSet<FaceId>,
    thickness: f32,
    depth: f32,
    individual: bool,
) -> ToolResult<InsetResult> {
    check_region(mesh, region)?;
    if !(thickness.is_finite() && thickness > 0.0) {
        return Err(ToolError::invalid("thickness must be a positive number"));
    }
    let mut res = InsetResult::default();
    let groups: Vec<BTreeSet<FaceId>> = if individual {
        region.iter().map(|&f| BTreeSet::from([f])).collect()
    } else {
        vec![region.clone()]
    };
    for g in groups {
        let topo = Topology::new(mesh);
        let boundary = region_boundary(mesh, &topo, &g);
        // Inward offset per boundary vertex.
        let mut dirs: BTreeMap<VertId, Vec<Vec3>> = BTreeMap::new();
        for &(f, a, b) in &boundary {
            let n = mesh.face_normal(mesh.face(f).unwrap());
            let e = (mesh.pos(b)? - mesh.pos(a)?).normalize_or_zero();
            let d = n.cross(e).normalize_or_zero();
            dirs.entry(a).or_default().push(d);
            dirs.entry(b).or_default().push(d);
        }
        let mut offset: BTreeMap<VertId, Vec3> = BTreeMap::new();
        for (v, ds) in &dirs {
            let sum: Vec3 = ds.iter().copied().sum();
            let m = if sum.length_squared() < 1e-8 {
                ds[0]
            } else {
                sum.normalize()
            };
            let c = ds.iter().map(|d| m.dot(*d)).fold(1.0f32, f32::min).max(0.2);
            offset.insert(*v, m * (thickness / c));
        }
        // The inset must not flip boundary edges or fold any face of the region over.
        for &(f, a, b) in &boundary {
            let (pa, pb) = (mesh.pos(a)?, mesh.pos(b)?);
            let na = pa + offset.get(&a).copied().unwrap_or(Vec3::ZERO);
            let nb = pb + offset.get(&b).copied().unwrap_or(Vec3::ZERO);
            if (nb - na).dot(pb - pa) <= (pb - pa).length_squared() * 1e-3 {
                return Err(ToolError::new(
                    ErrorCode::GeometryError,
                    format!("thickness {thickness} is too large for face {f} (side {a}-{b} would collapse)"),
                )
                .hint("use a smaller thickness"));
            }
        }
        for &f in &g {
            let face = mesh.face(f).unwrap();
            let old: Vec<Vec3> = mesh.face_points(face);
            let new: Vec<Vec3> = face
                .verts
                .iter()
                .zip(&old)
                .map(|(v, p)| *p + offset.get(v).copied().unwrap_or(Vec3::ZERO))
                .collect();
            let (no, nn) = (crate::mesh::newell(&old), crate::mesh::newell(&new));
            if nn.dot(no) <= no.length_squared() * 1e-4 {
                return Err(ToolError::new(
                    ErrorCode::GeometryError,
                    format!("thickness {thickness} is too large: face {f} would fold over"),
                )
                .hint("use a smaller thickness"));
            }
        }
        let normal = region_normal(mesh, &g);
        let vn = vertex_normals(mesh, &g);
        let interior = region_verts(mesh, &g);
        let (rim, dup) = split_region(
            mesh,
            &g,
            &|v, p| p + offset.get(&v).copied().unwrap_or(Vec3::ZERO),
            true,
        )?;
        if depth != 0.0 {
            for v in interior {
                let target = *dup.get(&v).unwrap_or(&v);
                let n = if normal.length_squared() > 0.25 {
                    normal
                } else {
                    vn.get(&v).copied().unwrap_or(Vec3::ZERO)
                };
                let p = mesh.pos(target)?;
                mesh.set_pos(target, p + n * depth);
            }
        }
        res.inner.extend(g.iter().copied());
        res.rim.extend(rim);
    }
    res.inner.sort_unstable();
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::{create_box, create_plane};
    use glam::Mat4;

    fn closed(m: &Mesh) -> bool {
        Topology::new(m).edge_use.values().all(|&c| c == 2)
    }

    #[test]
    fn extrude_box_top() {
        let mut m = Mesh::new();
        let roles = create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 1.0], [1, 1, 1]).unwrap();
        let top = roles["top"][0];
        m.begin_op();
        let r = extrude(
            &mut m,
            &BTreeSet::from([top]),
            0.5,
            false,
            Direction::Normal,
        )
        .unwrap();
        let rep = m.end_op();
        m.check_invariants().unwrap();
        assert!(closed(&m));
        assert_eq!(r.top, vec![top]);
        assert_eq!(r.sides.len(), 4);
        assert_eq!(rep.vertices_created.len(), 4);
        assert_eq!(m.face_count(), 10);
        let (_, hi) = m.bounds().unwrap();
        assert!((hi.y - 1.0).abs() < 1e-6);
        for &s in &r.sides {
            let n = m.face_normal(m.face(s).unwrap());
            assert!(n.y.abs() < 1e-5, "side normal {n}");
        }
    }

    #[test]
    fn extrude_region_two_faces_and_individual() {
        let mut m = Mesh::new();
        let roles = create_box(&mut m, Mat4::IDENTITY, [2.0, 1.0, 1.0], [2, 1, 1]).unwrap();
        let tops: BTreeSet<_> = roles["top"].iter().copied().collect();
        let r = extrude(&mut m, &tops, 0.3, false, Direction::Normal).unwrap();
        assert_eq!(r.sides.len(), 6);
        assert!(closed(&m));
        m.check_invariants().unwrap();
        let mut m2 = Mesh::new();
        let roles = create_box(&mut m2, Mat4::IDENTITY, [2.0, 1.0, 1.0], [2, 1, 1]).unwrap();
        let tops: BTreeSet<_> = roles["top"].iter().copied().collect();
        let r = extrude(&mut m2, &tops, 0.3, true, Direction::Normal).unwrap();
        assert_eq!(r.sides.len(), 8);
        m2.check_invariants().unwrap();
    }

    #[test]
    fn extrude_open_plane() {
        let mut m = Mesh::new();
        let roles = create_plane(&mut m, Mat4::IDENTITY, [1.0, 1.0], [1, 1]).unwrap();
        let r = extrude(
            &mut m,
            &roles["faces"].iter().copied().collect(),
            1.0,
            false,
            Direction::Normal,
        )
        .unwrap();
        assert_eq!(r.sides.len(), 4);
        m.check_invariants().unwrap();
    }

    #[test]
    fn inset_face() {
        let mut m = Mesh::new();
        let roles = create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 1.0], [1, 1, 1]).unwrap();
        let front = roles["front"][0];
        let r = inset(&mut m, &BTreeSet::from([front]), 0.1, -0.05, false).unwrap();
        m.check_invariants().unwrap();
        assert!(closed(&m));
        assert_eq!(r.rim.len(), 4);
        let f = m.face(front).unwrap();
        let c = m.face_centroid(f);
        assert!((c.z - 0.45).abs() < 1e-5, "{c}");
        let area = m.face_area(f);
        assert!((area - 0.64).abs() < 1e-4, "{area}");
        assert!(inset(&mut m, &BTreeSet::from([front]), 0.5, 0.0, false).is_err());
    }
}
