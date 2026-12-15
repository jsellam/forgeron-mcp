//! glTF 2.0 binary writer (§12).

use glam::{Quat, Vec2, Vec3, Vec4};
use mf_core::{FaceId, Mesh};
use serde_json::{Value, json};
use std::collections::HashMap;

/// A node of the exported hierarchy.
#[derive(Debug, Clone)]
pub struct ExportNode {
    pub name: String,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    /// Index into [`ExportScene::meshes`].
    pub mesh: Option<usize>,
    pub children: Vec<usize>,
}

/// UV of a face corner: `(face, corner index, stored corner UV) → UV`.
pub type UvFn<'a> = dyn Fn(FaceId, usize, Option<Vec2>) -> Option<Vec2> + 'a;
/// Vertex color of a face.
pub type ColorFn<'a> = dyn Fn(FaceId) -> [u8; 4] + 'a;

pub struct ExportMesh<'a> {
    pub name: String,
    pub mesh: &'a Mesh,
    /// Texture coordinates; `None` exports no TEXCOORD_0.
    pub uv: Option<&'a UvFn<'a>>,
    /// Vertex colors (COLOR_0); `None` exports none.
    pub color: Option<&'a ColorFn<'a>>,
    /// Index into [`ExportScene::materials`].
    pub material: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureFilter {
    Linear,
    Nearest,
}

pub struct ExportMaterial {
    pub name: String,
    pub base_color_factor: [f32; 4],
    /// Embedded PNG base color texture.
    pub base_color_png: Option<Vec<u8>>,
    pub filter: TextureFilter,
    /// Allow mipmapped minification (linear filter only). Off for palette textures,
    /// whose 4 px cells would bleed into each other at lower mip levels.
    pub mipmaps: bool,
}

pub struct ExportScene<'a> {
    pub generator: String,
    pub nodes: Vec<ExportNode>,
    pub roots: Vec<usize>,
    pub meshes: Vec<ExportMesh<'a>>,
    pub materials: Vec<ExportMaterial>,
    /// Compute MikkTSpace tangents for meshes with UVs.
    pub tangents: bool,
}

/// Statistics of an export.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportStats {
    pub nodes: usize,
    pub meshes: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub bytes: usize,
}

struct Bin {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Bin {
    fn align(&mut self) {
        while !self.data.len().is_multiple_of(4) {
            self.data.push(0);
        }
    }

    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        self.align();
        let offset = self.data.len();
        self.data.extend_from_slice(bytes);
        let mut v = json!({ "buffer": 0, "byteOffset": offset, "byteLength": bytes.len() });
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.views.push(v);
        self.views.len() - 1
    }

    fn accessor(&mut self, view: usize, ctype: u32, count: usize, ty: &str, extra: Value) -> usize {
        let mut a =
            json!({ "bufferView": view, "componentType": ctype, "count": count, "type": ty });
        if let Value::Object(m) = extra {
            for (k, v) in m {
                a[k] = v;
            }
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }

    fn floats(&mut self, data: &[f32], ty: &str, count: usize, minmax: bool) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(34962));
        let extra = if minmax {
            let n = data.len() / count.max(1);
            let mut lo = vec![f32::INFINITY; n];
            let mut hi = vec![f32::NEG_INFINITY; n];
            for c in data.chunks(n) {
                for k in 0..n {
                    lo[k] = lo[k].min(c[k]);
                    hi[k] = hi[k].max(c[k]);
                }
            }
            json!({ "min": lo, "max": hi })
        } else {
            json!({})
        };
        self.accessor(view, 5126, count, ty, extra)
    }
}

/// Triangulated, vertex-split geometry of one mesh.
#[derive(Default)]
pub struct Geometry {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub colors: Vec<[u8; 4]>,
    pub tangents: Vec<Vec4>,
    pub indices: Vec<u32>,
}

/// One triangle corner before welding.
#[derive(Clone, Copy)]
struct Corner {
    vert: u32,
    pos: Vec3,
    normal: Vec3,
    uv: Vec2,
    color: [u8; 4],
    tangent: Vec4,
}

/// MikkTSpace over unwelded triangles.
struct MikkTris<'a>(&'a mut [Corner]);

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
            self.0[face * 3 + vert].tangent = Vec4::from_array(ts.tangent_encoded());
        }
    }
}

/// A tangent orthogonal to `n` (used where MikkTSpace has no answer, e.g. degenerate UVs).
fn fallback_tangent(n: Vec3) -> Vec4 {
    let t = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    (t - n * n.dot(t)).normalize_or_zero().extend(1.0)
}

/// Build export geometry: triangulated, one vertex per unique (position, normal, uv,
/// color, tangent). With `tangents`, MikkTSpace tangents are computed on the corners
/// before welding, as the algorithm expects.
pub fn build_geometry(em: &ExportMesh, tangents: bool) -> Geometry {
    let mesh = em.mesh;
    let normals = mf_core::normals::corner_normals(mesh);
    let has_uv = em.uv.is_some();
    let mut corners: Vec<Corner> = Vec::new();
    for (fid, f) in mesh.faces() {
        let pts = mesh.face_points(f);
        let color = em.color.map(|c| c(fid)).unwrap_or([255; 4]);
        let per: Vec<Corner> = f
            .verts
            .iter()
            .enumerate()
            .map(|(c, &v)| {
                let n = normals[&fid][c];
                let uv = if has_uv {
                    (em.uv.unwrap())(fid, c, f.uvs.as_ref().map(|u| u[c])).unwrap_or(Vec2::ZERO)
                } else {
                    Vec2::ZERO
                };
                Corner {
                    vert: v,
                    pos: pts[c],
                    normal: n,
                    uv,
                    color,
                    tangent: fallback_tangent(n),
                }
            })
            .collect();
        for t in mf_core::triangulate::triangulate(&pts) {
            corners.extend([per[t[0]], per[t[1]], per[t[2]]]);
        }
    }
    let with_tangents = tangents && has_uv;
    if with_tangents {
        let _ = bevy_mikktspace::generate_tangents(&mut MikkTris(&mut corners));
    }
    let mut g = Geometry::default();
    let mut map: HashMap<(u32, [u32; 3], [u32; 2], [u8; 4], [u32; 4]), u32> = HashMap::new();
    for c in &corners {
        let key = (
            c.vert,
            c.normal.to_array().map(f32::to_bits),
            c.uv.to_array().map(f32::to_bits),
            c.color,
            if with_tangents {
                c.tangent.to_array().map(f32::to_bits)
            } else {
                [0; 4]
            },
        );
        let id = *map.entry(key).or_insert_with(|| {
            g.positions.push(c.pos);
            g.normals.push(c.normal);
            g.uvs.push(c.uv);
            g.colors.push(c.color);
            if with_tangents {
                g.tangents.push(c.tangent);
            }
            (g.positions.len() - 1) as u32
        });
        g.indices.push(id);
    }
    g
}

/// Write a GLB file.
pub fn write_glb(scene: &ExportScene) -> (Vec<u8>, ExportStats) {
    let mut bin = Bin {
        data: Vec::new(),
        views: Vec::new(),
        accessors: Vec::new(),
    };
    let mut stats = ExportStats {
        nodes: scene.nodes.len(),
        meshes: scene.meshes.len(),
        ..Default::default()
    };
    let mut meshes = Vec::new();
    for em in &scene.meshes {
        let g = build_geometry(em, scene.tangents);
        stats.vertices += g.positions.len();
        stats.triangles += g.indices.len() / 3;
        let n = g.positions.len();
        let pos: Vec<f32> = g.positions.iter().flat_map(|p| p.to_array()).collect();
        let nor: Vec<f32> = g.normals.iter().flat_map(|p| p.to_array()).collect();
        let mut attrs = serde_json::Map::new();
        attrs.insert("POSITION".into(), json!(bin.floats(&pos, "VEC3", n, true)));
        attrs.insert("NORMAL".into(), json!(bin.floats(&nor, "VEC3", n, false)));
        if em.uv.is_some() {
            let uv: Vec<f32> = g.uvs.iter().flat_map(|p| p.to_array()).collect();
            attrs.insert(
                "TEXCOORD_0".into(),
                json!(bin.floats(&uv, "VEC2", n, false)),
            );
        }
        if !g.tangents.is_empty() {
            let t: Vec<f32> = g.tangents.iter().flat_map(|p| p.to_array()).collect();
            attrs.insert("TANGENT".into(), json!(bin.floats(&t, "VEC4", n, false)));
        }
        if em.color.is_some() {
            let bytes: Vec<u8> = g.colors.iter().flat_map(|c| *c).collect();
            let view = bin.view(&bytes, Some(34962));
            let acc = bin.accessor(view, 5121, n, "VEC4", json!({ "normalized": true }));
            attrs.insert("COLOR_0".into(), json!(acc));
        }
        let indices = if n <= u16::MAX as usize {
            let b: Vec<u8> = g
                .indices
                .iter()
                .flat_map(|&i| (i as u16).to_le_bytes())
                .collect();
            let v = bin.view(&b, Some(34963));
            bin.accessor(v, 5123, g.indices.len(), "SCALAR", json!({}))
        } else {
            let b: Vec<u8> = g.indices.iter().flat_map(|&i| i.to_le_bytes()).collect();
            let v = bin.view(&b, Some(34963));
            bin.accessor(v, 5125, g.indices.len(), "SCALAR", json!({}))
        };
        meshes.push(json!({ "name": em.name, "primitives": [{ "attributes": attrs, "indices": indices, "material": em.material, "mode": 4 }] }));
    }
    let mut root = json!({
        "asset": { "version": "2.0", "generator": scene.generator },
        "scene": 0,
        "scenes": [{ "nodes": scene.roots }],
    });
    let mut materials = Vec::new();
    let (mut images, mut samplers, mut textures) = (Vec::new(), Vec::new(), Vec::new());
    for m in &scene.materials {
        let mut material = json!({
            "name": m.name,
            "pbrMetallicRoughness": { "baseColorFactor": m.base_color_factor, "metallicFactor": 0.0, "roughnessFactor": 1.0 }
        });
        if let Some(png) = &m.base_color_png {
            let view = bin.view(png, None);
            let sampler = match m.filter {
                TextureFilter::Linear => {
                    let min = if m.mipmaps { 9987 } else { 9729 };
                    json!({ "magFilter": 9729, "minFilter": min, "wrapS": 33071, "wrapT": 33071 })
                }
                TextureFilter::Nearest => {
                    json!({ "magFilter": 9728, "minFilter": 9728, "wrapS": 33071, "wrapT": 33071 })
                }
            };
            let si = samplers
                .iter()
                .position(|s| *s == sampler)
                .unwrap_or_else(|| {
                    samplers.push(sampler);
                    samplers.len() - 1
                });
            images.push(json!({ "bufferView": view, "mimeType": "image/png", "name": m.name }));
            textures.push(json!({ "source": images.len() - 1, "sampler": si }));
            material["pbrMetallicRoughness"]["baseColorTexture"] =
                json!({ "index": textures.len() - 1, "texCoord": 0 });
        }
        materials.push(material);
    }
    if !images.is_empty() {
        root["images"] = json!(images);
        root["samplers"] = json!(samplers);
        root["textures"] = json!(textures);
    }
    let nodes: Vec<Value> = scene
        .nodes
        .iter()
        .map(|n| {
            let mut v = json!({ "name": n.name });
            if n.translation != Vec3::ZERO {
                v["translation"] = json!(n.translation.to_array());
            }
            if n.rotation != Quat::IDENTITY {
                v["rotation"] = json!(n.rotation.normalize().to_array());
            }
            if n.scale != Vec3::ONE {
                v["scale"] = json!(n.scale.to_array());
            }
            if let Some(m) = n.mesh {
                v["mesh"] = json!(m);
            }
            if !n.children.is_empty() {
                v["children"] = json!(n.children);
            }
            v
        })
        .collect();
    root["nodes"] = json!(nodes);
    if !meshes.is_empty() {
        root["meshes"] = json!(meshes);
        root["materials"] = json!(materials);
    }
    bin.align();
    if !bin.data.is_empty() {
        root["buffers"] = json!([{ "byteLength": bin.data.len() }]);
        root["bufferViews"] = json!(bin.views);
        root["accessors"] = json!(bin.accessors);
    }
    let mut js = serde_json::to_vec(&root).unwrap();
    while !js.len().is_multiple_of(4) {
        js.push(b' ');
    }
    let total = 12
        + 8
        + js.len()
        + if bin.data.is_empty() {
            0
        } else {
            8 + bin.data.len()
        };
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(js.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&js);
    if !bin.data.is_empty() {
        out.extend_from_slice(&(bin.data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&bin.data);
    }
    stats.bytes = out.len();
    (out, stats)
}

/// Per-vertex tangents (filled in M5 with MikkTSpace).
#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;
    use mf_core::primitives::{create_box, create_cylinder};

    #[test]
    fn glb_roundtrip_with_instancing() {
        let mut body = Mesh::new();
        create_box(&mut body, Mat4::IDENTITY, [2.0, 1.0, 1.0], [1, 1, 1]).unwrap();
        let mut wheel = Mesh::new();
        create_cylinder(&mut wheel, Mat4::IDENTITY, 0.3, 0.2, 8, true).unwrap();
        let color = |_f: FaceId| [200, 50, 50, 255];
        let mut nodes = vec![ExportNode {
            name: "cart".into(),
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            mesh: Some(0),
            children: vec![],
        }];
        for (i, x) in [-1.0f32, 1.0].iter().enumerate() {
            nodes.push(ExportNode {
                name: format!("wheel_{i}"),
                translation: Vec3::new(*x, -0.5, 0.5),
                rotation: Quat::from_rotation_z(1.0),
                scale: Vec3::ONE,
                mesh: Some(1),
                children: vec![],
            });
        }
        nodes[0].children = vec![1, 2];
        let scene = ExportScene {
            generator: "test".into(),
            nodes,
            roots: vec![0],
            meshes: vec![
                ExportMesh {
                    name: "body".into(),
                    mesh: &body,
                    uv: None,
                    color: Some(&color),
                    material: 0,
                },
                ExportMesh {
                    name: "wheel".into(),
                    mesh: &wheel,
                    uv: None,
                    color: Some(&color),
                    material: 0,
                },
            ],
            materials: vec![ExportMaterial {
                name: "m".into(),
                base_color_factor: [1.0; 4],
                base_color_png: None,
                filter: TextureFilter::Linear,
                mipmaps: true,
            }],
            tangents: false,
        };
        let (bytes, stats) = write_glb(&scene);
        assert_eq!(stats.triangles, 12 + 8 * 2 + 2 * 6);
        let (doc, buffers, _) = gltf::import_slice(&bytes).expect("valid glb");
        assert_eq!(doc.nodes().count(), 3);
        assert_eq!(doc.meshes().count(), 2);
        let wheels: Vec<_> = doc
            .nodes()
            .filter(|n| n.name().unwrap().starts_with("wheel"))
            .collect();
        assert_eq!(
            wheels[0].mesh().unwrap().index(),
            wheels[1].mesh().unwrap().index()
        );
        let body = doc.meshes().next().unwrap();
        let prim = body.primitives().next().unwrap();
        let reader = prim.reader(|b| Some(&buffers[b.index()]));
        // flat box: 6 faces x 4 corners
        assert_eq!(reader.read_positions().unwrap().count(), 24);
        assert_eq!(reader.read_indices().unwrap().into_u32().count(), 36);
    }
}
