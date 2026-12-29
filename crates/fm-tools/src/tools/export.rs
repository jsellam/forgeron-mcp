//! Export tools (§12, §14.10).

use super::scale_advice::scale_warning;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::{ToolError, ToolResult};
use fm_export::{
    ExportMaterial, ExportMesh, ExportNode, ExportPbr, ExportScene, ExportStats, NotFinite,
    Tangents, TextureFilter, write_glb,
};
use fm_scene::paint::{Maps, PaintMode};
use fm_scene::{MeshId, NodeId, Object};
use glam::Vec3;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FilterParam {
    #[default]
    Linear,
    Nearest,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportParams {
    pub object: String,
    /// Output path (.glb). Relative paths are resolved against the project directory.
    pub path: String,
    /// Texture sampling: "linear" (default) or "nearest" (crisp pixel art / palettes).
    #[serde(default)]
    pub texture_filter: FilterParam,
    /// Include hidden nodes (default false).
    #[serde(default)]
    pub include_hidden: bool,
    /// MikkTSpace tangents. Leave out to write them for the meshes that have a normal map. Set true
    /// if you will add one in your engine, false to leave them out and let the engine compute its own.
    #[serde(default)]
    pub tangents: Option<bool>,
    /// Allow writing outside the project directory (default false).
    #[serde(default)]
    pub allow_outside_project: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportSceneParams {
    pub path: String,
    /// Objects to export (default: all), placed side by side along +X.
    #[serde(default)]
    pub objects: Option<Vec<String>>,
    #[serde(default)]
    pub texture_filter: FilterParam,
    /// MikkTSpace tangents. Leave out to write them for the meshes that have a normal map. Set true
    /// if you will add one in your engine, false to leave them out and let the engine compute its own.
    #[serde(default)]
    pub tangents: Option<bool>,
    #[serde(default)]
    pub allow_outside_project: bool,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "export_glb",
            "export",
            Read,
            Object,
            "Export an object to a glTF binary (.glb): node hierarchy with pivots, instancing (shared meshes), normals, UVs and colors \
(tangents for meshes with a normal map, or as `tangents` says). With maps=\"pbr\" (set_paint_mode) the file also holds the normal (relief, rounded edges), metallic-roughness, occlusion and \
emissive maps that are used. `textures` lists the images written; `warnings` name the nodes whose scale spoils their relief. Example: export_glb {\"object\":\"house\",\"path\":\"exports/house.glb\"}",
            export_glb,
        ),
        ToolSpec::new(
            "export_scene_glb",
            "export",
            Read,
            Server,
            "Export several objects into one .glb, side by side along +X as top-level nodes, each with its own material and textures, as export_glb writes them. Example: export_scene_glb {\"path\":\"exports/all.glb\"}",
            export_scene_glb,
        ),
    ]
}

/// Resolve an output path inside the project (unless allowed outside).
pub fn resolve_output(
    ctx: &ToolContext,
    path: &str,
    ext: &str,
    allow_outside: bool,
) -> ToolResult<PathBuf> {
    if path.trim().is_empty() {
        return Err(ToolError::invalid("path is empty"));
    }
    let p = Path::new(path);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        ctx.engine.project_dir().join(p)
    };
    if abs
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        != Some(ext.into())
    {
        return Err(ToolError::invalid(format!("path must end with .{ext}")));
    }
    let norm = normalize(&abs);
    let root = normalize(
        &ctx.engine
            .project_dir()
            .canonicalize()
            .unwrap_or_else(|_| ctx.engine.project_dir().to_path_buf()),
    );
    let norm_c = canonical_parent(&norm);
    if !allow_outside && !norm_c.starts_with(&root) {
        return Err(ToolError::invalid(format!(
            "refusing to write outside the project directory: {}",
            norm.display()
        ))
        .hint("use a relative path, or pass allow_outside_project=true"));
    }
    Ok(norm)
}

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// Canonicalize the deepest existing ancestor (resolves symlinks like /tmp on macOS).
fn canonical_parent(p: &Path) -> PathBuf {
    let mut existing = p.to_path_buf();
    let mut rest = Vec::new();
    while !existing.exists() {
        match existing.file_name() {
            Some(n) => rest.push(n.to_os_string()),
            None => break,
        }
        if !existing.pop() {
            break;
        }
    }
    let mut base = existing.canonicalize().unwrap_or(existing);
    for r in rest.into_iter().rev() {
        base.push(r);
    }
    base
}

/// Atomic file write: temp file in the same directory, then rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> ToolResult<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| ToolError::io(format!("cannot create {}: {e}", dir.display())))?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    // Synced before the rename, or a power cut could leave an empty file under the final name.
    std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            ToolError::io(format!("cannot write {}: {e}", tmp.display()))
        })?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        ToolError::io(format!("cannot write {}: {e}", path.display()))
    })
}

/// Collect export nodes of one object (appended to `nodes`). Returns the root index, `None`
/// when the root is hidden: nothing of the object is written.
fn collect<'a>(
    o: &'a Object,
    include_hidden: bool,
    nodes: &mut Vec<ExportNode>,
    meshes: &mut Vec<(MeshId, &'a Object)>,
    mesh_index: &mut BTreeMap<(String, MeshId), usize>,
) -> Option<usize> {
    fn walk<'a>(
        o: &'a Object,
        id: NodeId,
        include_hidden: bool,
        nodes: &mut Vec<ExportNode>,
        meshes: &mut Vec<(MeshId, &'a Object)>,
        mesh_index: &mut BTreeMap<(String, MeshId), usize>,
    ) -> Option<usize> {
        let n = o.node(id);
        if !include_hidden && !n.visible {
            return None;
        }
        let mesh = n.mesh.filter(|&m| o.mesh(m).face_count() > 0).map(|m| {
            *mesh_index.entry((o.name.clone(), m)).or_insert_with(|| {
                meshes.push((m, o));
                meshes.len() - 1
            })
        });
        let idx = nodes.len();
        nodes.push(ExportNode {
            name: n.name.clone(),
            translation: n.translation,
            rotation: n.rotation,
            scale: n.scale,
            mesh,
            children: vec![],
        });
        let children: Vec<usize> = n
            .children
            .iter()
            .filter_map(|&c| walk(o, c, include_hidden, nodes, meshes, mesh_index))
            .collect();
        nodes[idx].children = children;
        Some(idx)
    }
    walk(o, o.root(), include_hidden, nodes, meshes, mesh_index)
}

fn do_export(
    objs: &[&Object],
    include_hidden: bool,
    filter: FilterParam,
    side_by_side: bool,
    tangents: Option<bool>,
) -> ToolResult<(Vec<u8>, ExportStats)> {
    let mut nodes = Vec::new();
    let mut meshes: Vec<(MeshId, &Object)> = Vec::new();
    let mut mesh_index = BTreeMap::new();
    let mut roots = Vec::new();
    // The object of each node.
    let mut owners: Vec<&Object> = Vec::new();
    let mut x = 0.0f32;
    for o in objs {
        let r = collect(o, include_hidden, &mut nodes, &mut meshes, &mut mesh_index);
        owners.resize(nodes.len(), o);
        let Some(r) = r else { continue };
        if side_by_side && let Some((lo, hi)) = o.world_bounds(o.root(), include_hidden) {
            nodes[r].translation += Vec3::new(x - lo.x, 0.0, 0.0);
            x += (hi.x - lo.x) + 1.0;
        }
        roots.push(r);
    }
    let filter = if filter == FilterParam::Nearest {
        TextureFilter::Nearest
    } else {
        TextureFilter::Linear
    };
    // One material per object, with its palette or baked textures (§12).
    let mut materials = Vec::new();
    let mut sizes = Vec::new();
    for o in objs {
        let maps = fm_paint::baked_maps(o);
        let tex = &maps.color;
        sizes.push((tex.width, tex.height));
        let png = |t: &Option<_>| t.as_deref().map(fm_paint::encode_png);
        let pbr = (o.state.paint.maps == Maps::Pbr).then(|| ExportPbr {
            normal_png: png(&maps.normal),
            orm_png: png(&maps.orm),
            emissive_png: png(&maps.emissive),
            occlusion: maps.occlusion,
            metallic: maps.metallic,
            roughness: maps.roughness,
            emissive_strength: maps.emissive_strength,
        });
        materials.push(ExportMaterial {
            name: o.name.clone(),
            base_color_factor: [1.0; 4],
            base_color_png: Some(fm_paint::encode_png(tex)),
            filter,
            mipmaps: o.state.paint.mode != PaintMode::Palette,
            pbr,
        });
    }
    let obj_index = |o: &Object| objs.iter().position(|x| std::ptr::eq(*x, o)).unwrap_or(0);
    let uvs: Vec<_> = meshes
        .iter()
        .map(|(m, o)| {
            let (width, height) = sizes[obj_index(o)];
            fm_paint::corner_uvs(&o.state.paint, o.mesh(*m), width, height)
        })
        .collect();
    let export_meshes: Vec<ExportMesh> = meshes
        .iter()
        .zip(&uvs)
        .map(|((m, o), uv)| {
            let users = o.mesh_users(*m);
            let name = users
                .first()
                .map(|&u| o.node_name(u).to_string())
                .unwrap_or_else(|| format!("mesh{m}"));
            ExportMesh {
                name,
                mesh: o.mesh(*m),
                uv: Some(uv as &fm_export::UvFn),
                color: None,
                material: obj_index(o),
            }
        })
        .collect();
    let scene = ExportScene {
        generator: format!("forgeron-mcp {}", env!("CARGO_PKG_VERSION")),
        nodes,
        roots,
        meshes: export_meshes,
        materials,
        tangents: match tangents {
            None => Tangents::Auto,
            Some(true) => Tangents::Always,
            Some(false) => Tangents::Never,
        },
    };
    write_glb(&scene).map_err(|e| {
        let (object, why) = match e {
            NotFinite::Mesh(i) => {
                let name = &scene.meshes[i].name;
                let why = format!("the mesh of '{name}' has numbers that are not finite");
                (meshes[i].1, why)
            }
            NotFinite::Node(i) => {
                // Next to others, an object is moved by its size: a bad node inside it spoils
                // the place of its root too, and is the one to repair.
                let o = owners[i];
                let bad = &scene.nodes[i];
                let moved = scene.roots.contains(&i)
                    && !bad.translation.is_finite()
                    && o.node(o.root()).translation.is_finite();
                let mut others = scene.nodes.iter().zip(&owners).skip(i + 1);
                let inside = others.find(|(n, of)| std::ptr::eq(**of, o) && !n.is_finite());
                let bad = inside.filter(|_| moved).map_or(bad, |(n, _)| n);
                let why = format!("node '{}' has a transform that is not finite", bad.name);
                (o, why)
            }
        };
        ToolError::invalid(format!("cannot export object '{}': {why}", object.name))
            .hint("set that transform again, or remove the faces with bad positions or UVs")
    })
}

/// The `textures` of an export's response: every image embedded in the file.
fn textures(stats: &ExportStats) -> Value {
    stats
        .textures
        .iter()
        .map(|t| json!({ "name": t.name, "width": t.width, "height": t.height, "bytes": t.bytes }))
        .collect()
}

/// The warning on the nodes of an exported object whose relief viewers may show wrong.
fn relief_warning(o: &Object, include_hidden: bool) -> Option<String> {
    let issues = fm_paint::relief_issues(o);
    let written = |nodes: Vec<String>| -> Vec<String> {
        let shown = |n: &String| {
            let id = o.resolve_node(Some(n));
            include_hidden || id.is_ok_and(|id| o.effective_visible(id))
        };
        nodes.into_iter().filter(shown).collect()
    };
    scale_warning(o, &written(issues.mirrored), &written(issues.stretched))
}

/// Add `warnings` to an export's response, if there are any.
fn with_warnings(mut answer: Value, warnings: Vec<String>) -> ToolOutput {
    if !warnings.is_empty() {
        answer["warnings"] = json!(warnings);
    }
    ToolOutput::json(answer)
}

fn export_glb(ctx: &ToolContext, p: ExportParams) -> ToolResult<ToolOutput> {
    let path = resolve_output(ctx, &p.path, "glb", p.allow_outside_project)?;
    let (bytes, stats, warnings, version) = ctx.engine.read(&p.object, |o| {
        if o.face_count() == 0 {
            return Err(ToolError::invalid(format!(
                "object '{}' has no geometry to export",
                o.name
            )));
        }
        let (b, s) = do_export(&[o], p.include_hidden, p.texture_filter, false, p.tangents)?;
        let warnings = Vec::from_iter(relief_warning(o, p.include_hidden));
        Ok((b, s, warnings, o.version))
    })?;
    write_atomic(&path, &bytes)?;
    let answer = json!({
        "object": p.object, "version": version, "path": path.display().to_string(),
        "bytes": stats.bytes, "nodes": stats.nodes, "meshes": stats.meshes, "vertices": stats.vertices, "triangles": stats.triangles,
        "textures": textures(&stats),
    });
    Ok(with_warnings(answer, warnings))
}

fn export_scene_glb(ctx: &ToolContext, p: ExportSceneParams) -> ToolResult<ToolOutput> {
    let path = resolve_output(ctx, &p.path, "glb", p.allow_outside_project)?;
    let names = p
        .objects
        .clone()
        .unwrap_or_else(|| ctx.engine.object_names());
    if names.is_empty() {
        return Err(ToolError::invalid("there are no objects to export"));
    }
    let (bytes, stats, warnings) = ctx.engine.read_many(&names, |objs| {
        let (bytes, stats) = do_export(objs, false, p.texture_filter, true, p.tangents)?;
        let warnings = objs
            .iter()
            .filter_map(|o| Some(format!("{}: {}", o.name, relief_warning(o, false)?)));
        Ok((bytes, stats, warnings.collect()))
    })?;
    write_atomic(&path, &bytes)?;
    let answer = json!({
        "objects": names, "path": path.display().to_string(),
        "bytes": stats.bytes, "nodes": stats.nodes, "meshes": stats.meshes, "triangles": stats.triangles,
        "textures": textures(&stats),
    });
    Ok(with_warnings(answer, warnings))
}

/// What the web preview shows: a GLB built in memory, as `export_glb` would write it
/// (one object), or as `export_scene_glb` (several, side by side).
pub struct PreviewGlb {
    pub bytes: Vec<u8>,
    /// `(object, version)` of each exported object.
    pub versions: Vec<(String, u64)>,
    /// Polygon faces (Forgeron MCP faces, before triangulation) of the visible nodes.
    pub faces: usize,
    pub triangles: usize,
    pub vertices: usize,
}

/// Build the preview GLB of `objects` (empty: every object). Hidden nodes are left out.
pub fn preview_glb(engine: &crate::Engine, objects: &[String]) -> ToolResult<PreviewGlb> {
    let names = if objects.is_empty() {
        engine.object_names()
    } else {
        objects.to_vec()
    };
    if names.is_empty() {
        return Err(ToolError::invalid("there are no objects to show"));
    }
    engine.read_many(&names, build_preview)
}

fn build_preview(all: &[&Object]) -> ToolResult<PreviewGlb> {
    let versions = all.iter().map(|o| (o.name.clone(), o.version)).collect();
    let mut objs = all.to_vec();
    objs.retain(|o| o.face_count() > 0);
    if objs.is_empty() {
        return Err(
            ToolError::invalid("nothing to show yet: the objects have no geometry")
                .hint("add geometry with create_box, create_cylinder, ..."),
        );
    }
    let faces = objs
        .iter()
        .map(|o| {
            o.subtree(o.root())
                .into_iter()
                .filter(|&id| o.effective_visible(id))
                .filter_map(|id| o.node(id).mesh)
                .map(|m| o.mesh(m).face_count())
                .sum::<usize>()
        })
        .sum();
    let (bytes, stats) = do_export(&objs, false, FilterParam::Linear, objs.len() > 1, None)?;
    Ok(PreviewGlb {
        bytes,
        versions,
        faces,
        triangles: stats.triangles,
        vertices: stats.vertices,
    })
}
