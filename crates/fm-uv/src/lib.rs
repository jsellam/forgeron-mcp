//! UV unwrapping, packing and statistics for Forgeron MCP.
//!
//! Units: unwraps produce UVs in meters (v pointing down, as in glTF); `pack` then
//! places every island of an object in [0, 1] at one texel density.

pub mod charts;
pub mod lscm;
pub mod pack;
pub mod place;
pub mod project;
pub mod stats;
pub mod xatlas;

pub use pack::{PackInput, PackOptions, PackResult, pack};
pub use stats::UvStats;

use fm_core::mesh::edge_key;
use fm_core::{ErrorCode, FaceId, Mesh, ToolError, ToolResult, Topology};
use glam::{Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet};

/// Unwrap method (§9).
#[derive(Debug, Clone, Copy)]
pub enum Method {
    /// xatlas charts and parameterization; ignores existing seams.
    Auto(xatlas::AutoOptions),
    /// Split by marked seams, LSCM per chart.
    Seams,
    /// Each face projected along the closest axis.
    Box,
    /// Every face projected along one direction.
    Planar(Vec3),
    /// Around an axis through a center (default: the selection's bounds center).
    Cylinder { axis: Vec3, center: Option<Vec3> },
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UnwrapOutput {
    pub faces: usize,
    pub charts: usize,
    /// Seam flags changed to match the new UV discontinuities.
    pub seams_written: usize,
}

/// Unwrap `faces` of `mesh` in place (UVs in meters, not packed).
pub fn unwrap(
    mesh: &mut Mesh,
    faces: &BTreeSet<FaceId>,
    method: Method,
    write_seams: bool,
) -> ToolResult<UnwrapOutput> {
    if faces.is_empty() {
        return Err(ToolError::invalid("no faces to unwrap"));
    }
    let topo = Topology::new(mesh);
    let mut uvs: BTreeMap<FaceId, Vec<Vec2>> = BTreeMap::new();
    let mut charts = 0;
    match method {
        Method::Seams => {
            let cs = charts::seam_charts(mesh, &topo, faces);
            for chart in &cs {
                // A chart with no boundary cannot be flattened.
                let open = chart.iter().any(|&f| {
                    mesh.face(f).unwrap().half_edges().any(|(a, b)| {
                        mesh.edge_between(a, b).is_some_and(|e| e.seam)
                            || topo
                                .edge_faces(a, b)
                                .iter()
                                .filter(|g| faces.contains(g))
                                .count()
                                != 2
                    })
                });
                if !open {
                    return Err(ToolError::new(
                        ErrorCode::GeometryError,
                        format!(
                            "chart of faces {} is closed: it cannot be flattened without seams",
                            fm_core::format_ids(chart.iter().copied())
                        ),
                    )
                    .hint("call auto_seams, or mark_seams along a cut, then unwrap again"));
                }
                let mut part = lscm::lscm(mesh, &topo, chart)?;
                project::orient_down(&mut part, chart);
                uvs.extend(part);
            }
            charts = cs.len();
        }
        Method::Auto(opts) => {
            let r = xatlas::auto_unwrap(mesh, faces, opts)?;
            let mut by_chart: BTreeMap<u32, Vec<FaceId>> = BTreeMap::new();
            for (&f, &c) in &r.chart_of {
                by_chart.entry(c).or_default().push(f);
            }
            uvs = r.uvs;
            for fs in by_chart.values() {
                project::orient_down(&mut uvs, fs);
            }
            charts = r.charts;
        }
        Method::Box => uvs = project::box_project(mesh, faces),
        Method::Planar(d) => {
            if !(d.is_finite() && d.length() > 1e-9) {
                return Err(ToolError::invalid(
                    "planar direction must be a non-zero vector",
                ));
            }
            uvs = project::planar(mesh, faces, d)
        }
        Method::Cylinder { axis, center } => {
            if !(axis.is_finite() && axis.length() > 1e-9) {
                return Err(ToolError::invalid(
                    "cylinder axis must be a non-zero vector",
                ));
            }
            let c = center.unwrap_or_else(|| {
                let mut lo = Vec3::splat(f32::INFINITY);
                let mut hi = Vec3::splat(f32::NEG_INFINITY);
                for &f in faces {
                    for &v in &mesh.face(f).unwrap().verts {
                        let p = mesh.vertex(v).unwrap();
                        lo = lo.min(p);
                        hi = hi.max(p);
                    }
                }
                (lo + hi) * 0.5
            });
            uvs = project::cylinder(mesh, faces, axis, c);
        }
    }
    for (f, uv) in &uvs {
        mesh.face_mut(*f).unwrap().uvs = Some(uv.clone());
    }
    let mut seams_written = 0;
    if write_seams && !matches!(method, Method::Seams) {
        seams_written = write_uv_seams(mesh, faces);
    }
    if !matches!(method, Method::Seams | Method::Auto(_)) {
        charts = fm_core::selector::uv_islands(mesh).len();
    }
    Ok(UnwrapOutput {
        faces: uvs.len(),
        charts,
        seams_written,
    })
}

/// Set the seam flag of edges between two faces of `faces` to whether the UVs are discontinuous there.
pub fn write_uv_seams(mesh: &mut Mesh, faces: &BTreeSet<FaceId>) -> usize {
    let topo = Topology::new(mesh);
    let mut changes: BTreeMap<(u32, u32), bool> = BTreeMap::new();
    for &f in faces {
        let face = mesh.face(f).unwrap();
        for (a, b) in face.half_edges() {
            let fs = topo.edge_faces(a, b);
            if fs.len() != 2 || !fs.iter().all(|g| faces.contains(g)) {
                continue;
            }
            let g = if fs[0] == f { fs[1] } else { fs[0] };
            let gf = mesh.face(g).unwrap();
            let uv = |x: &fm_core::mesh::Face, v| {
                x.uvs.as_ref().and_then(|u| x.corner_of(v).map(|c| u[c]))
            };
            let cont = |v| match (uv(face, v), uv(gf, v)) {
                (Some(p), Some(q)) => p.distance(q) < 1e-6,
                _ => false,
            };
            changes.insert(edge_key(a, b), !(cont(a) && cont(b)));
        }
    }
    let mut n = 0;
    for ((a, b), seam) in changes {
        if let Some(id) = mesh.edge_id(a, b) {
            let e = mesh.edge_mut(id).unwrap();
            if e.seam != seam {
                e.seam = seam;
                n += 1;
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_core::primitives::{create_box, create_cylinder, create_sphere};
    use glam::Mat4;

    fn check(mesh: &mut Mesh, method: Method, max_angle: f32) -> UvStats {
        let faces: BTreeSet<FaceId> = mesh.face_ids().into_iter().collect();
        if matches!(method, Method::Seams) {
            for [a, b] in charts::auto_seams(mesh, &faces, 60.0) {
                let id = mesh.edge_id(a, b).unwrap();
                mesh.edge_mut(id).unwrap().seam = true;
            }
        }
        unwrap(mesh, &faces, method, true).unwrap();
        pack(
            &mut [PackInput {
                mesh,
                scale: 1.0,
                weight: 1.0,
                face_weights: Default::default(),
            }],
            &PackOptions::default(),
        )
        .unwrap();
        let s = stats::compute(&[(mesh, 1.0)]);
        assert_eq!(s.faces_without_uvs, 0);
        assert_eq!(s.overlapping_islands, 0, "{method:?}: {s:?}");
        assert_eq!(s.out_of_bounds, 0, "{method:?}: {s:?}");
        assert_eq!(s.flipped_faces, 0, "{method:?}: {s:?}");
        assert!(s.max_angle_distortion < max_angle, "{method:?}: {s:?}");
        assert!(s.packing_efficiency > 20.0, "{method:?}: {s:?}");
        s
    }

    #[test]
    fn primitives_unwrap_without_overlaps() {
        let methods = [
            (Method::Auto(Default::default()), 3.0),
            (Method::Seams, 3.0),
            (Method::Box, 1.01),
        ];
        for (method, max_angle) in methods {
            let mut m = Mesh::new();
            create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 1.0], [2, 2, 2]).unwrap();
            check(&mut m, method, max_angle);
            let mut m = Mesh::new();
            create_cylinder(&mut m, Mat4::IDENTITY, 0.5, 2.0, 16, true).unwrap();
            check(
                &mut m,
                method,
                if matches!(method, Method::Box) {
                    100.0
                } else {
                    max_angle
                },
            );
            let mut m = Mesh::new();
            create_sphere(&mut m, Mat4::IDENTITY, 1.0, 16, 8).unwrap();
            check(
                &mut m,
                method,
                if matches!(method, Method::Box) {
                    100.0
                } else {
                    6.0
                },
            );
        }
        let mut m = Mesh::new();
        create_cylinder(&mut m, Mat4::IDENTITY, 0.5, 2.0, 16, true).unwrap();
        check(
            &mut m,
            Method::Cylinder {
                axis: Vec3::Y,
                center: None,
            },
            1.2,
        );
    }

    #[test]
    fn texel_density_is_uniform_across_meshes() {
        let mut a = Mesh::new();
        create_box(&mut a, Mat4::IDENTITY, [2.0, 2.0, 2.0], [1, 1, 1]).unwrap();
        let mut b = Mesh::new();
        create_box(&mut b, Mat4::IDENTITY, [1.0, 1.0, 1.0], [1, 1, 1]).unwrap();
        for m in [&mut a, &mut b] {
            let f: BTreeSet<FaceId> = m.face_ids().into_iter().collect();
            unwrap(m, &f, Method::Box, true).unwrap();
        }
        let r = pack(
            &mut [
                PackInput {
                    mesh: &mut a,
                    scale: 1.0,
                    weight: 1.0,
                    face_weights: Default::default(),
                },
                PackInput {
                    mesh: &mut b,
                    scale: 2.0,
                    weight: 1.0,
                    face_weights: Default::default(),
                },
            ],
            &PackOptions::default(),
        )
        .unwrap();
        assert_eq!(r.islands, 12);
        // b is scaled x2 by its node: same world size as a, so same UV size
        let ua = project::signed_area(a.face(0).unwrap().uvs.as_ref().unwrap()).abs();
        let ub = project::signed_area(b.face(0).unwrap().uvs.as_ref().unwrap()).abs();
        assert!((ua / ub - 1.0).abs() < 1e-3, "{ua} vs {ub}");
        let s = stats::compute(&[(&a, 1.0), (&b, 2.0)]);
        assert_eq!(s.overlapping_islands, 0);
        assert!(s.max_area_distortion < 1.01, "{s:?}");
        // fixed density that does not fit
        let e = pack(
            &mut [PackInput {
                mesh: &mut a,
                scale: 1.0,
                weight: 1.0,
                face_weights: Default::default(),
            }],
            &PackOptions {
                texel_density: Some(5000.0),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::TooLarge);
    }

    #[test]
    fn closed_chart_is_refused_for_seams() {
        let mut m = Mesh::new();
        create_sphere(&mut m, Mat4::IDENTITY, 1.0, 8, 6).unwrap();
        let f: BTreeSet<FaceId> = m.face_ids().into_iter().collect();
        let e = unwrap(&mut m, &f, Method::Seams, false).unwrap_err();
        assert_eq!(e.code, ErrorCode::GeometryError);
        assert!(e.hint.unwrap().contains("auto_seams"));
    }
}
