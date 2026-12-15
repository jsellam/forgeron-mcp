//! Shading normals per face corner (§4.2, §12).
//!
//! Flat faces use their face normal. Smooth faces share an area-weighted normal
//! with the smooth faces around the same vertex that can be reached without
//! crossing a sharp edge or a flat face (a smoothing region).

use crate::mesh::{FaceId, Mesh};
use crate::topology::Topology;
use glam::Vec3;
use std::collections::HashMap;

/// Normal of every face corner: `normals[&face][corner]`.
pub fn corner_normals(mesh: &Mesh) -> HashMap<FaceId, Vec<Vec3>> {
    let mut out: HashMap<FaceId, Vec<Vec3>> = HashMap::new();
    let face_n: HashMap<FaceId, (Vec3, Vec3)> = mesh
        .faces()
        .map(|(id, f)| {
            let raw = mesh.face_normal_raw(f);
            (id, (raw.normalize_or_zero(), raw))
        })
        .collect();
    let any_smooth = mesh.faces().any(|(_, f)| f.smooth);
    let topo = if any_smooth {
        Some(Topology::new(mesh))
    } else {
        None
    };
    for (fid, f) in mesh.faces() {
        let n = face_n[&fid].0;
        if !f.smooth {
            out.insert(fid, vec![n; f.len()]);
            continue;
        }
        let topo = topo.as_ref().unwrap();
        let mut corners = Vec::with_capacity(f.len());
        for &v in &f.verts {
            // Flood across smooth faces around v through non-sharp edges at v.
            let mut region = vec![fid];
            let mut stack = vec![fid];
            while let Some(g) = stack.pop() {
                let gf = mesh.face(g).unwrap();
                let Some(gc) = gf.corner_of(v) else { continue };
                let k = gf.len();
                for x in [gf.verts[(gc + 1) % k], gf.verts[(gc + k - 1) % k]] {
                    if mesh.edge_between(v, x).is_some_and(|e| e.sharp) {
                        continue;
                    }
                    for h in topo.edge_faces(v, x) {
                        if h != g
                            && !region.contains(&h)
                            && mesh.face(h).is_some_and(|hf| hf.smooth)
                        {
                            region.push(h);
                            stack.push(h);
                        }
                    }
                }
            }
            let sum: Vec3 = region.iter().map(|g| face_n[g].1).sum();
            let s = sum.normalize_or_zero();
            corners.push(if s == Vec3::ZERO { n } else { s });
        }
        out.insert(fid, corners);
    }
    out
}
