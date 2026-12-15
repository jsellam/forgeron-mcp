//! Automatic charting and parameterization with the vendored xatlas (C API).
//!
//! The declarations below mirror `vendor/xatlas/xatlas_c.h` exactly (C enums are `int`).

use glam::Vec2;
use mf_core::{ErrorCode, FaceId, Mesh, ToolError, ToolResult};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::c_void;
use std::sync::Mutex;

#[repr(C)]
struct XChart {
    face_array: *mut u32,
    atlas_index: u32,
    face_count: u32,
    chart_type: i32,
    material: u32,
}

#[repr(C)]
struct XVertex {
    atlas_index: i32,
    chart_index: i32,
    uv: [f32; 2],
    xref: u32,
}

#[repr(C)]
struct XMesh {
    chart_array: *mut XChart,
    index_array: *mut u32,
    vertex_array: *mut XVertex,
    chart_count: u32,
    index_count: u32,
    vertex_count: u32,
}

#[repr(C)]
struct XAtlas {
    image: *mut u32,
    meshes: *mut XMesh,
    utilization: *mut f32,
    width: u32,
    height: u32,
    atlas_count: u32,
    chart_count: u32,
    mesh_count: u32,
    texels_per_unit: f32,
}

#[repr(C)]
struct XMeshDecl {
    vertex_position_data: *const c_void,
    vertex_normal_data: *const c_void,
    vertex_uv_data: *const c_void,
    index_data: *const c_void,
    face_ignore_data: *const bool,
    face_material_data: *const u32,
    face_vertex_count: *const u8,
    vertex_count: u32,
    vertex_position_stride: u32,
    vertex_normal_stride: u32,
    vertex_uv_stride: u32,
    index_count: u32,
    index_offset: i32,
    face_count: u32,
    index_format: i32,
    epsilon: f32,
}

#[repr(C)]
struct XChartOptions {
    param_func: *const c_void,
    max_chart_area: f32,
    max_boundary_length: f32,
    normal_deviation_weight: f32,
    roundness_weight: f32,
    straightness_weight: f32,
    normal_seam_weight: f32,
    texture_seam_weight: f32,
    max_cost: f32,
    max_iterations: u32,
    use_input_mesh_uvs: bool,
    fix_winding: bool,
}

#[repr(C)]
struct XPackOptions {
    max_chart_size: u32,
    padding: u32,
    texels_per_unit: f32,
    resolution: u32,
    bilinear: bool,
    block_align: bool,
    brute_force: bool,
    create_image: bool,
    rotate_charts_to_axis: bool,
    rotate_charts: bool,
}

const INDEX_FORMAT_UINT32: i32 = 1;

unsafe extern "C" {
    fn xatlasCreate() -> *mut XAtlas;
    fn xatlasDestroy(atlas: *mut XAtlas);
    fn xatlasAddMesh(atlas: *mut XAtlas, decl: *const XMeshDecl, mesh_count_hint: u32) -> i32;
    fn xatlasGenerate(atlas: *mut XAtlas, chart: *const XChartOptions, pack: *const XPackOptions);
    fn xatlasSetPrint(print: *const c_void, verbose: bool);
    fn xatlasMeshDeclInit(decl: *mut XMeshDecl);
    fn xatlasChartOptionsInit(o: *mut XChartOptions);
    fn xatlasPackOptionsInit(o: *mut XPackOptions);
}

/// xatlas keeps a few globals (print/alloc hooks); serialize all use.
static LOCK: Mutex<()> = Mutex::new(());

/// Options for automatic charting.
#[derive(Debug, Clone, Copy)]
pub struct AutoOptions {
    /// Charts are not grown beyond this normal deviation weight (xatlas default 2.0).
    pub normal_deviation_weight: f32,
    /// Max cost before a chart is closed (xatlas default 2.0); lower gives more, flatter charts.
    pub max_cost: f32,
}

impl Default for AutoOptions {
    fn default() -> Self {
        AutoOptions {
            normal_deviation_weight: 2.0,
            max_cost: 2.0,
        }
    }
}

/// Result of automatic unwrapping: per-face corner UVs (in surface units, roughly meters) and the chart of each face.
pub struct AutoResult {
    pub uvs: BTreeMap<FaceId, Vec<Vec2>>,
    pub chart_of: BTreeMap<FaceId, u32>,
    pub charts: usize,
}

/// Chart and parameterize `faces` with xatlas. Seams already on the mesh are ignored.
///
/// Polygons are triangulated here (xatlas' own n-gon input is unreliable at the vendored
/// commit) and mapped back: a polygon whose triangles land in different charts goes to the
/// chart holding most of its area, and its remaining corners are unfolded rigidly into it.
// Parallel arrays (triangles, their UVs and charts) are walked by index.
#[allow(clippy::needless_range_loop)]
pub fn auto_unwrap(
    mesh: &Mesh,
    faces: &BTreeSet<FaceId>,
    opts: AutoOptions,
) -> ToolResult<AutoResult> {
    if faces.is_empty() {
        return Err(ToolError::invalid("no faces to unwrap"));
    }
    // Compact vertex table and triangle list (face, corner indices).
    let mut vindex: HashMap<u32, u32> = HashMap::new();
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut tris: Vec<(FaceId, [usize; 3])> = Vec::new();
    for &f in faces {
        let face = mesh.get_face(f)?;
        for &v in &face.verts {
            let next = positions.len() as u32;
            vindex.entry(v).or_insert_with(|| {
                positions.push(mesh.vertex(v).unwrap().to_array());
                next
            });
        }
        let pts = mesh.face_points(face);
        for t in mf_core::triangulate::triangulate(&pts) {
            for &c in &t {
                indices.push(vindex[&face.verts[c]]);
            }
            tris.push((f, t));
        }
    }
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tri_uv, tri_chart) = unsafe {
        // Never print: stdout carries the MCP protocol.
        xatlasSetPrint(std::ptr::null(), false);
        let atlas = xatlasCreate();
        if atlas.is_null() {
            return Err(ToolError::internal("xatlas: create failed"));
        }
        struct Guard(*mut XAtlas);
        impl Drop for Guard {
            fn drop(&mut self) {
                unsafe { xatlasDestroy(self.0) }
            }
        }
        let guard = Guard(atlas);
        let mut decl: XMeshDecl = std::mem::zeroed();
        xatlasMeshDeclInit(&mut decl);
        decl.vertex_position_data = positions.as_ptr() as *const c_void;
        decl.vertex_count = positions.len() as u32;
        decl.vertex_position_stride = 12;
        decl.index_data = indices.as_ptr() as *const c_void;
        decl.index_count = indices.len() as u32;
        decl.index_format = INDEX_FORMAT_UINT32;
        let err = xatlasAddMesh(atlas, &decl, 1);
        if err != 0 {
            return Err(ToolError::new(
                ErrorCode::GeometryError,
                format!("xatlas rejected the mesh (error {err})"),
            ));
        }
        let mut co: XChartOptions = std::mem::zeroed();
        xatlasChartOptionsInit(&mut co);
        co.normal_deviation_weight = opts.normal_deviation_weight;
        co.max_cost = opts.max_cost;
        co.fix_winding = true;
        let mut po: XPackOptions = std::mem::zeroed();
        xatlasPackOptionsInit(&mut po);
        po.texels_per_unit = 256.0;
        po.padding = 1;
        xatlasGenerate(atlas, &co, &po);
        let a = &*guard.0;
        if a.mesh_count != 1 || a.meshes.is_null() {
            return Err(ToolError::internal("xatlas produced no output mesh"));
        }
        let m = &*a.meshes;
        let tpu = if a.texels_per_unit > 0.0 {
            a.texels_per_unit
        } else {
            256.0
        };
        let idx = std::slice::from_raw_parts(m.index_array, m.index_count as usize);
        let verts = std::slice::from_raw_parts(m.vertex_array, m.vertex_count as usize);
        if idx.len() != indices.len() {
            return Err(ToolError::internal(format!(
                "xatlas returned {} indices for {}",
                idx.len(),
                indices.len()
            )));
        }
        let mut tri_uv = Vec::with_capacity(tris.len());
        let mut tri_chart = Vec::with_capacity(tris.len());
        for t in 0..tris.len() {
            let mut uv = [Vec2::ZERO; 3];
            let mut chart = -1;
            for c in 0..3 {
                let ov = &verts[idx[t * 3 + c] as usize];
                if ov.xref != indices[t * 3 + c] {
                    return Err(ToolError::internal(
                        "xatlas output does not match the input triangles",
                    ));
                }
                uv[c] = Vec2::new(ov.uv[0], ov.uv[1]) / tpu;
                chart = chart.max(ov.chart_index);
            }
            tri_uv.push(uv);
            tri_chart.push(chart);
        }
        (tri_uv, tri_chart)
    };
    // Back to polygons.
    let mut uvs = BTreeMap::new();
    let mut chart_of = BTreeMap::new();
    let mut charts = BTreeSet::new();
    let mut t0 = 0;
    while t0 < tris.len() {
        let f = tris[t0].0;
        let mut t1 = t0;
        while t1 < tris.len() && tris[t1].0 == f {
            t1 += 1;
        }
        let face = mesh.face(f).unwrap();
        let pts = mesh.face_points(face);
        let area = |t: usize| {
            let [a, b, c] = tris[t].1;
            (pts[b] - pts[a]).cross(pts[c] - pts[a]).length()
        };
        // Winning chart: most area among valid triangles.
        let mut by_chart: BTreeMap<i32, f32> = BTreeMap::new();
        for t in t0..t1 {
            *by_chart.entry(tri_chart[t]).or_default() += area(t);
        }
        let win = by_chart
            .iter()
            .filter(|(c, _)| **c >= 0)
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(c, _)| *c)
            .unwrap_or(-1);
        let n = face.verts.len();
        let mut corner: Vec<Option<Vec2>> = vec![None; n];
        for t in t0..t1 {
            if tri_chart[t] == win {
                for (k, &c) in tris[t].1.iter().enumerate() {
                    corner[c] = Some(tri_uv[t][k]);
                }
            }
        }
        // Unfold the other triangles into the winning chart, across known edges.
        for _ in 0..n {
            if corner.iter().all(Option::is_some) {
                break;
            }
            for t in t0..t1 {
                let tri = tris[t].1;
                let known: Vec<usize> = (0..3).filter(|&k| corner[tri[k]].is_some()).collect();
                if known.len() != 2 {
                    continue;
                }
                let u = (0..3).find(|k| !known.contains(k)).unwrap();
                // Corners in triangle order: i -> j -> u (counter-clockwise in 3D).
                let (i, j) = ((u + 1) % 3, (u + 2) % 3);
                let (pi, pj, pu) = (pts[tri[i]], pts[tri[j]], pts[tri[u]]);
                let (qi, qj) = (corner[tri[i]].unwrap(), corner[tri[j]].unwrap());
                let e = pj - pi;
                let len = e.length().max(1e-12);
                let x = (pu - pi).dot(e) / len;
                let y = (pu - pi).cross(e).length() / len;
                let d = (qj - qi) / (qj - qi).length().max(1e-12);
                // Keep the winding: the third corner is on the left of i->j for CCW triangles.
                let left = Vec2::new(-d.y, d.x);
                corner[tri[u]] = Some(qi + d * x + left * y);
            }
        }
        let c: Vec<Vec2> = corner
            .into_iter()
            .map(|c| c.unwrap_or(Vec2::ZERO))
            .collect();
        uvs.insert(f, c);
        let ch = if win >= 0 { win as u32 } else { u32::MAX };
        charts.insert(ch);
        chart_of.insert(f, ch);
        t0 = t1;
    }
    Ok(AutoResult {
        uvs,
        chart_of,
        charts: charts.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;
    use mf_core::primitives::{create_box, create_cylinder, create_sphere};

    fn all(m: &Mesh) -> BTreeSet<FaceId> {
        m.face_ids().into_iter().collect()
    }

    #[test]
    fn output_is_deterministic() {
        let mut m = Mesh::new();
        create_sphere(&mut m, Mat4::IDENTITY, 1.0, 16, 10).unwrap();
        let a = auto_unwrap(&m, &all(&m), AutoOptions::default()).unwrap();
        for _ in 0..5 {
            let b = auto_unwrap(&m, &all(&m), AutoOptions::default()).unwrap();
            assert_eq!(a.uvs, b.uvs);
            assert_eq!(a.chart_of, b.chart_of);
        }
    }

    #[test]
    fn unwraps_polygon_meshes() {
        for kind in 0..3 {
            let mut m = Mesh::new();
            match kind {
                0 => {
                    create_box(&mut m, Mat4::IDENTITY, [1.0, 2.0, 3.0], [2, 1, 1]).unwrap();
                }
                1 => {
                    create_cylinder(&mut m, Mat4::IDENTITY, 0.5, 2.0, 12, true).unwrap();
                }
                _ => {
                    create_sphere(&mut m, Mat4::IDENTITY, 1.0, 12, 8).unwrap();
                }
            }
            let r = auto_unwrap(&m, &all(&m), AutoOptions::default()).unwrap();
            assert_eq!(r.uvs.len(), m.face_count());
            assert!(r.charts >= 1);
            // area roughly preserved (units ≈ meters)
            let a3: f32 = m.faces().map(|(_, f)| m.face_area(f)).sum();
            let a2: f32 = r
                .uvs
                .values()
                .map(|uv| {
                    let n = uv.len();
                    (0..n)
                        .map(|i| uv[i].perp_dot(uv[(i + 1) % n]))
                        .sum::<f32>()
                        .abs()
                        * 0.5
                })
                .sum();
            assert!(
                (a2 / a3 - 1.0).abs() < 0.5,
                "kind {kind}: area ratio {}",
                a2 / a3
            );
        }
    }
}
