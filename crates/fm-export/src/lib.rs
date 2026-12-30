//! glTF 2.0 binary writer (§12).

mod optimize;

pub use fm_core::UvFn;
use fm_core::{FaceId, Mesh, triangle_corners};
use glam::{Quat, Vec2, Vec3, Vec4};
use serde_json::{Value, json};
use std::collections::HashMap;

pub use optimize::{OptimizePng, optimize_png};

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

impl ExportNode {
    /// Whether viewers can read its transform.
    pub fn is_finite(&self) -> bool {
        // A rotation next to zero has no direction left.
        let rotation = self.rotation.normalize();
        self.translation.is_finite() && rotation.is_finite() && self.scale.is_finite()
    }
}

/// What has numbers that are infinite or not numbers: an index into the meshes or the nodes of
/// the [`ExportScene`]. Viewers refuse such a file, or show nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotFinite {
    Mesh(usize),
    Node(usize),
}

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
    /// The maps of a material lit by the engine. `None`: a matte material, the color alone.
    pub pbr: Option<ExportPbr>,
}

/// What a material has besides its base color. Its textures are sampled like the color.
pub struct ExportPbr {
    /// Tangent-space normals, green up.
    pub normal_png: Option<Vec<u8>>,
    /// Occlusion in red, roughness in green, metallic in blue.
    pub orm_png: Option<Vec<u8>>,
    /// Emitted light divided by `emissive_strength`; `None`: nothing glows.
    pub emissive_png: Option<Vec<u8>>,
    /// Whether the red of `orm_png` holds occlusion.
    pub occlusion: bool,
    /// Multiplies the blue of `orm_png`, or is the value everywhere without one.
    pub metallic: f32,
    /// As `metallic`, for the green.
    pub roughness: f32,
    /// Written only with an emissive texture, and only above 1.
    pub emissive_strength: f32,
}

/// An image embedded in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureStat {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Size of the PNG.
    pub bytes: usize,
}

pub struct ExportScene<'a> {
    pub generator: String,
    pub nodes: Vec<ExportNode>,
    pub roots: Vec<usize>,
    pub meshes: Vec<ExportMesh<'a>>,
    pub materials: Vec<ExportMaterial>,
    pub tangents: Tangents,
}

/// Which meshes get MikkTSpace tangents. Only meshes with UVs can.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tangents {
    /// Those whose material has a normal map.
    #[default]
    Auto,
    Always,
    Never,
}

/// Statistics of an export.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportStats {
    pub nodes: usize,
    pub meshes: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub bytes: usize,
    /// In the order of the file's images.
    pub textures: Vec<TextureStat>,
}

#[derive(Default)]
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

/// Build export geometry: triangulated, one vertex per unique (position, normal, uv,
/// color, tangent). With `tangents`, meshes with UVs get those of [`triangle_corners`],
/// computed before welding.
pub fn build_geometry(em: &ExportMesh, tangents: bool) -> Geometry {
    let no_uv: &UvFn = &|_, _, _| None;
    let with_tangents = tangents && em.uv.is_some();
    let corners = triangle_corners(em.mesh, em.uv.unwrap_or(no_uv), with_tangents);
    let mut g = Geometry::default();
    let mut map: HashMap<(u32, [u32; 3], [u32; 2], [u8; 4], [u32; 4]), u32> = HashMap::new();
    for c in &corners {
        let color = em.color.map(|f| f(c.face)).unwrap_or([255; 4]);
        let key = (
            c.vert,
            c.normal.to_array().map(f32::to_bits),
            c.uv.to_array().map(f32::to_bits),
            color,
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
            g.colors.push(color);
            if with_tangents {
                g.tangents.push(c.tangent);
            }
            (g.positions.len() - 1) as u32
        });
        g.indices.push(id);
    }
    g
}

/// The images of the file with their textures and samplers.
#[derive(Default)]
struct Textures {
    images: Vec<Value>,
    samplers: Vec<Value>,
    textures: Vec<Value>,
    /// The name and the file of each image.
    files: Vec<(String, Vec<u8>)>,
}

impl Textures {
    /// Add `png` to the images and return the `textureInfo` that points to it.
    fn add(&mut self, bin: &Bin, name: String, png: &[u8], m: &ExportMaterial) -> Value {
        // Images come after everything else in the file, in their order.
        let view = bin.views.len() + self.files.len();
        let sampler = match m.filter {
            TextureFilter::Linear => {
                let min = if m.mipmaps { 9987 } else { 9729 };
                json!({ "magFilter": 9729, "minFilter": min, "wrapS": 33071, "wrapT": 33071 })
            }
            TextureFilter::Nearest => {
                json!({ "magFilter": 9728, "minFilter": 9728, "wrapS": 33071, "wrapT": 33071 })
            }
        };
        let si = self
            .samplers
            .iter()
            .position(|s| *s == sampler)
            .unwrap_or_else(|| {
                self.samplers.push(sampler);
                self.samplers.len() - 1
            });
        self.images
            .push(json!({ "bufferView": view, "mimeType": "image/png", "name": name }));
        self.textures
            .push(json!({ "source": self.images.len() - 1, "sampler": si }));
        self.files.push((name, png.to_vec()));
        json!({ "index": self.textures.len() - 1, "texCoord": 0 })
    }
}

/// Width and height from the header chunk, which starts every PNG.
fn png_size(png: &[u8]) -> (u32, u32) {
    let at = |i: usize| {
        png.get(i..i + 4)
            .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    (at(16), at(20))
}

/// The glTF material of `m`, adding its textures.
fn material(m: &ExportMaterial, bin: &Bin, textures: &mut Textures) -> Value {
    let mut material = json!({
        "name": m.name,
        "pbrMetallicRoughness": { "baseColorFactor": m.base_color_factor, "metallicFactor": 0.0, "roughnessFactor": 1.0 }
    });
    if let Some(png) = &m.base_color_png {
        material["pbrMetallicRoughness"]["baseColorTexture"] =
            textures.add(bin, m.name.clone(), png, m);
    }
    let Some(pbr) = &m.pbr else {
        return material;
    };
    // Tells the viewer which materials to light with an environment.
    material["extras"] = json!({ "maps": "pbr" });
    material["pbrMetallicRoughness"]["metallicFactor"] = json!(pbr.metallic);
    material["pbrMetallicRoughness"]["roughnessFactor"] = json!(pbr.roughness);
    if let Some(png) = &pbr.normal_png {
        material["normalTexture"] = textures.add(bin, format!("{}_normal", m.name), png, m);
    }
    if let Some(png) = &pbr.orm_png {
        let info = textures.add(bin, format!("{}_orm", m.name), png, m);
        if pbr.occlusion {
            material["occlusionTexture"] = info.clone();
        }
        material["pbrMetallicRoughness"]["metallicRoughnessTexture"] = info;
    }
    if let Some(png) = &pbr.emissive_png {
        material["emissiveTexture"] = textures.add(bin, format!("{}_emissive", m.name), png, m);
        material["emissiveFactor"] = json!([1.0, 1.0, 1.0]);
        if pbr.emissive_strength > 1.0 {
            material["extensions"] =
                json!({ EMISSIVE_STRENGTH: { "emissiveStrength": pbr.emissive_strength } });
        }
    }
    material
}

/// Lets emitted light exceed 1. Viewers without it show the glow dimmer, so it is never required.
const EMISSIVE_STRENGTH: &str = "KHR_materials_emissive_strength";

/// A file that is complete but for its bytes. It borrows nothing from the scene, so the long work
/// on its textures can wait until the objects are free again.
pub struct Glb {
    root: Value,
    bin: Bin,
    /// The name and the file of each image, whose buffer views follow those of `bin`.
    images: Vec<(String, Vec<u8>)>,
    stats: ExportStats,
}

/// Write a GLB file, unless it would hold numbers that viewers cannot read.
pub fn write_glb(scene: &ExportScene) -> Result<(Vec<u8>, ExportStats), NotFinite> {
    build_glb(scene).map(Glb::write)
}

/// Gather all that [`write_glb`] writes.
pub fn build_glb(scene: &ExportScene) -> Result<Glb, NotFinite> {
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
    for (i, em) in scene.meshes.iter().enumerate() {
        let tangents = match scene.tangents {
            Tangents::Auto => scene
                .materials
                .get(em.material)
                .and_then(|m| m.pbr.as_ref())
                .is_some_and(|p| p.normal_png.is_some()),
            Tangents::Always => true,
            Tangents::Never => false,
        };
        let g = build_geometry(em, tangents);
        stats.vertices += g.positions.len();
        stats.triangles += g.indices.len() / 3;
        let n = g.positions.len();
        let pos: Vec<f32> = g.positions.iter().flat_map(|p| p.to_array()).collect();
        let nor: Vec<f32> = g.normals.iter().flat_map(|p| p.to_array()).collect();
        let mut parts = pos.iter().chain(&nor);
        let finite = parts.all(|v| v.is_finite())
            && g.uvs.iter().all(|v| v.is_finite())
            && g.tangents.iter().all(|v| v.is_finite());
        if !finite {
            return Err(NotFinite::Mesh(i));
        }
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
    if let Some(i) = scene.nodes.iter().position(|n| !n.is_finite()) {
        return Err(NotFinite::Node(i));
    }
    let mut root = json!({
        "asset": { "version": "2.0", "generator": scene.generator },
        "scene": 0,
        "scenes": [{ "nodes": scene.roots }],
    });
    let mut textures = Textures::default();
    let materials: Vec<Value> = scene
        .materials
        .iter()
        .map(|m| material(m, &bin, &mut textures))
        .collect();
    if !textures.images.is_empty() {
        root["images"] = json!(textures.images);
        root["samplers"] = json!(textures.samplers);
        root["textures"] = json!(textures.textures);
    }
    if !meshes.is_empty()
        && materials
            .iter()
            .any(|m| m["extensions"].get(EMISSIVE_STRENGTH).is_some())
    {
        root["extensionsUsed"] = json!([EMISSIVE_STRENGTH]);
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
    Ok(Glb {
        root,
        bin,
        images: textures.files,
        stats,
    })
}

impl Glb {
    /// Replace each texture by what `optimize` makes of it, unless that fails or saves nothing.
    /// It takes seconds for large ones.
    pub fn optimize_textures(&mut self, optimize: &OptimizePng) {
        optimize::optimize_all(&mut self.images, optimize);
    }

    /// The bytes of the file.
    pub fn write(self) -> (Vec<u8>, ExportStats) {
        let Glb {
            mut root,
            mut bin,
            images,
            mut stats,
        } = self;
        for (name, png) in images {
            bin.view(&png, None);
            let (width, height) = png_size(&png);
            stats.textures.push(TextureStat {
                name,
                width,
                height,
                bytes: png.len(),
            });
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_core::Face;
    use fm_core::primitives::{create_box, create_cylinder};
    use glam::Mat4;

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
                pbr: None,
            }],
            tangents: Tangents::Never,
        };
        let (bytes, stats) = write_glb(&scene).unwrap();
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

    /// The header of a PNG of this size: all the writer reads of an image.
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(width.to_be_bytes());
        png.extend(height.to_be_bytes());
        png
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
    fn exported_bitangents_point_up_the_image() {
        let stored = |_: FaceId, _: usize, uv: Option<Vec2>| uv;
        for (mirrored, sign) in [(false, 1.0), (true, -1.0)] {
            let mesh = quad(mirrored);
            let em = ExportMesh {
                name: "quad".into(),
                mesh: &mesh,
                uv: Some(&stored),
                color: None,
                material: 0,
            };
            let g = build_geometry(&em, true);
            assert_eq!(g.tangents, [Vec4::new(sign, 0.0, 0.0, sign); 4]);
            // Tangents neither split nor reorder the vertices of this quad.
            let plain = build_geometry(&em, false);
            assert_eq!(g.positions, plain.positions);
            assert_eq!(g.indices, [0, 1, 2, 0, 2, 3]);
            assert_eq!(g.indices, plain.indices);
            assert!(plain.tangents.is_empty());
        }
    }

    #[test]
    fn tangents_follow_the_normal_map_unless_told_otherwise() {
        let mesh = quad(false);
        let stored = |_: FaceId, _: usize, uv: Option<Vec2>| uv;
        let writes = |normal_map: bool, tangents| {
            let scene = ExportScene {
                generator: "test".into(),
                nodes: Vec::new(),
                roots: Vec::new(),
                meshes: vec![ExportMesh {
                    name: "quad".into(),
                    mesh: &mesh,
                    uv: Some(&stored),
                    color: None,
                    material: 0,
                }],
                materials: vec![ExportMaterial {
                    name: "m".into(),
                    base_color_factor: [1.0; 4],
                    base_color_png: None,
                    filter: TextureFilter::Linear,
                    mipmaps: true,
                    pbr: Some(ExportPbr {
                        normal_png: normal_map.then(|| png_header(4, 4)),
                        orm_png: None,
                        emissive_png: None,
                        occlusion: false,
                        metallic: 0.0,
                        roughness: 1.0,
                        emissive_strength: 1.0,
                    }),
                }],
                tangents,
            };
            let (bytes, _) = write_glb(&scene).unwrap();
            let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
            let doc: Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
            doc["meshes"][0]["primitives"][0]["attributes"]
                .get("TANGENT")
                .is_some()
        };
        for normal_map in [false, true] {
            assert_eq!(writes(normal_map, Tangents::Auto), normal_map);
            assert!(writes(normal_map, Tangents::Always));
            assert!(!writes(normal_map, Tangents::Never));
        }
    }

    #[test]
    fn a_normal_map_is_written_and_occlusion_only_when_baked() {
        let mut body = Mesh::new();
        create_box(&mut body, Mat4::IDENTITY, [1.0; 3], [1, 1, 1]).unwrap();
        let scene = ExportScene {
            generator: "test".into(),
            nodes: Vec::new(),
            roots: Vec::new(),
            meshes: vec![ExportMesh {
                name: "body".into(),
                mesh: &body,
                uv: None,
                color: None,
                material: 0,
            }],
            materials: vec![ExportMaterial {
                name: "m".into(),
                base_color_factor: [1.0; 4],
                base_color_png: Some(png_header(64, 32)),
                filter: TextureFilter::Linear,
                mipmaps: true,
                pbr: Some(ExportPbr {
                    normal_png: Some(png_header(16, 8)),
                    orm_png: Some(png_header(4, 4)),
                    emissive_png: None,
                    occlusion: false,
                    metallic: 1.0,
                    roughness: 1.0,
                    emissive_strength: 3.0,
                }),
            }],
            tangents: Tangents::Never,
        };
        let (bytes, stats) = write_glb(&scene).unwrap();
        let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let doc: Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
        let names: Vec<_> = stats
            .textures
            .iter()
            .map(|t| (t.name.as_str(), t.width, t.height))
            .collect();
        assert_eq!(names, [("m", 64, 32), ("m_normal", 16, 8), ("m_orm", 4, 4)]);
        assert_eq!(doc.get("extensionsUsed"), None);
        let material = &doc["materials"][0];
        assert_eq!(
            material["normalTexture"],
            json!({ "index": 1, "texCoord": 0 })
        );
        assert_eq!(material.get("occlusionTexture"), None);
        // No emissive map: no emissive field, whatever the strength.
        for field in ["emissiveTexture", "emissiveFactor", "extensions"] {
            assert_eq!(material.get(field), None, "{field}");
        }
    }
}
