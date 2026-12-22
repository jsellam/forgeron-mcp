//! UV tools (§9, §14.7): seams, unwrap, packing, statistics, UV layout images.

use super::common::*;
use super::modeling::{EdgesParams, mark_seams_impl};
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use glam::{Mat4, Vec3};
use mf_core::selector::Selector;
use mf_core::{ErrorCode, FaceId, Mesh, ToolError, ToolResult};
use mf_scene::paint::PaintMode;
use mf_scene::{MeshId, NodeId, Object};
use mf_uv::{Method, PackInput, PackOptions, UvStats};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutoSeamsParams {
    pub object: String,
    /// Node whose mesh gets seams (default: root).
    #[serde(default)]
    pub node: Option<String>,
    /// Edges whose faces meet at more than this angle become seams (default 60).
    #[serde(default = "sixty")]
    pub angle_deg: f32,
    /// Restrict to these faces (default all).
    #[serde(default)]
    pub selector: Option<Selector>,
}

fn sixty() -> f32 {
    60.0
}

#[derive(Debug, Clone, Copy, serde::Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UnwrapMethod {
    /// Automatic charts (xatlas). Ignores existing seams; writes the new ones back.
    Auto,
    /// Split along marked seams, then a conformal (LSCM) flattening per chart.
    Seams,
    /// Each face projected along the closest axis (great for boxy shapes).
    Box,
    /// Every face projected along one direction (`options.axis`, default "normal").
    Planar,
    /// Projection around `options.axis` (default "y") through `options.center`.
    Cylinder,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum AxisParam {
    /// "x", "y", "z" or "normal" (average normal of the selection, planar only).
    Named(String),
    Vector([f32; 3]),
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnwrapOptions {
    /// Planar / cylinder axis.
    #[serde(default)]
    pub axis: Option<AxisParam>,
    /// Cylinder center in the node's local space (default: selection bounds center).
    #[serde(default)]
    pub center: Option<[f32; 3]>,
    /// Set seam flags where the new UVs are discontinuous (default true; not used by "seams").
    #[serde(default)]
    pub write_seams: Option<bool>,
    /// Pack the whole object's UVs into [0,1] afterwards (default true).
    #[serde(default)]
    pub pack: Option<bool>,
    /// Packing margin in pixels (default 4).
    #[serde(default)]
    pub margin_px: Option<u32>,
    /// Packing resolution (default 512).
    #[serde(default)]
    pub resolution: Option<u32>,
    /// auto: lower values make more, flatter charts (default 2.0).
    #[serde(default)]
    pub max_cost: Option<f32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnwrapParams {
    pub object: String,
    /// Node to unwrap (default: every node with geometry).
    #[serde(default)]
    pub node: Option<String>,
    /// Restrict to these faces (requires `node`; default all faces).
    #[serde(default)]
    pub selector: Option<Selector>,
    pub method: UnwrapMethod,
    #[serde(default)]
    pub options: Option<UnwrapOptions>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PackParams {
    pub object: String,
    /// Only these nodes (default: every node with UVs). Other nodes keep their UVs and may overlap.
    #[serde(default)]
    pub nodes: Option<Vec<String>>,
    /// Gap between islands in pixels at `resolution` (default 4).
    #[serde(default = "four")]
    pub margin_px: u32,
    /// Texture resolution the margin and density refer to (default 512).
    #[serde(default = "five12")]
    pub resolution: u32,
    /// Fixed texel density in pixels per meter; default: the largest that fits.
    #[serde(default)]
    pub texel_density: Option<f32>,
    /// Rotate islands for a tighter fit (default true).
    #[serde(default = "yes")]
    pub allow_rotation: bool,
    /// Texel density per node relative to the others (default 1), e.g. {"dial": 3}: three times more pixels per meter where drawings need them. Applies to this packing only: unwrap packs evenly again.
    #[serde(default)]
    pub weights: BTreeMap<String, f32>,
    /// Texture mode, once painted: take texels from plain islands and give them to those with drawings, facets and fine gradients. 0 = even density (default), 1 = plain islands get about a third of the density. Combines with `weights`; applies to this packing only.
    #[serde(default)]
    pub detail: f32,
}

/// Density a plain island loses at `detail` 1.
const PLAIN_CUT: f32 = 0.65;

fn four() -> u32 {
    4
}
fn five12() -> u32 {
    512
}
fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UvStatsParams {
    pub object: String,
    /// One node (default: the whole object).
    #[serde(default)]
    pub node: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderUvsParams {
    pub object: String,
    /// One node (default: every node with UVs).
    #[serde(default)]
    pub node: Option<String>,
    /// Image size of the [0,1] square in pixels (128-2048, default 512).
    #[serde(default)]
    pub size: Option<u32>,
    /// Print face IDs at their UV centroids.
    #[serde(default)]
    pub face_ids: bool,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "mark_seams",
            "uv",
            Mutate,
            Object,
            "Mark edges as UV seams (where the 'seams' unwrap may cut). Edges are vertex pairs [[a,b],...] or edge IDs. \
Example: mark_seams {\"object\":\"barrel\",\"node\":\"body\",\"edges\":[[0,16],[1,17]]}",
            |ctx, p: EdgesParams| mark_seams_impl(ctx, p, true),
        ),
        ToolSpec::new(
            "clear_seams",
            "uv",
            Mutate,
            Object,
            "Remove the seam flag from edges. Example: clear_seams {\"object\":\"barrel\",\"node\":\"body\",\"edges\":[[0,16]]}",
            |ctx, p: EdgesParams| mark_seams_impl(ctx, p, false),
        ),
        ToolSpec::new(
            "auto_seams",
            "uv",
            Mutate,
            Object,
            "Mark seams automatically: edges where faces meet at more than angle_deg (default 60), plus the fewest extra cuts \
so every chart can be flattened (closed or ring-shaped parts get a cut). Then unwrap with method \"seams\". \
Example: auto_seams {\"object\":\"barrel\",\"angle_deg\":45}",
            auto_seams,
        ),
        ToolSpec::new(
            "unwrap",
            "uv",
            Mutate,
            Object,
            "Compute UVs. method: \"auto\" (automatic charts, good default for organic or mixed shapes), \"seams\" (cut along marked \
seams, conformal flattening; use after auto_seams or mark_seams), \"box\" (each face along its closest axis: boxy shapes), \"planar\" \
(options.axis: x|y|z|normal|[x,y,z]), \"cylinder\" (options.axis, options.center). By default the whole object's UVs are then packed \
into [0,1] at one texel density (options.pack=false to skip). Returns stats: islands, distortion (1 = none), overlaps, packing efficiency. \
Example: unwrap {\"object\":\"house\",\"method\":\"box\"}",
            unwrap,
        ),
        ToolSpec::new(
            "pack_uvs",
            "uv",
            Mutate,
            Object,
            "Pack the UV islands of all nodes into [0,1] without overlaps, by their real shape, with one texel density for the whole object, or more on the nodes given in `weights` (instances \
share their mesh's islands). Once painted, `detail` moves texels from plain islands to drawn ones. margin_px and texel_density refer to `resolution`. TOO_LARGE if a fixed texel_density does not fit (the hint \
gives the largest that does). Example: pack_uvs {\"object\":\"car\",\"margin_px\":8,\"resolution\":1024}",
            pack_uvs,
        ),
        ToolSpec::new(
            "uv_stats",
            "uv",
            Read,
            Object,
            "UV statistics: islands, faces with/without UVs, area and angle distortion (max/avg, 1 = perfect), packing efficiency \
(% of [0,1] covered), overlapping islands, out-of-bounds corners, flipped faces. Example: uv_stats {\"object\":\"car\"}",
            uv_stats,
        ),
        ToolSpec::new(
            "render_uvs",
            "uv",
            Read,
            Object,
            "Draw the UV layout: the [0,1] square over a checker, islands in colors, seams in white, overlaps in red, optional face IDs. \
To see distortion on the model, use render with overlays {\"checker\":true}. Example: render_uvs {\"object\":\"car\",\"face_ids\":true}",
            render_uvs,
        ),
    ]
}

fn stats_json(s: &UvStats) -> Value {
    let r2 = |v: f32| (v as f64 * 100.0).round() / 100.0;
    json!({
        "islands": s.islands,
        "faces_with_uvs": s.faces_with_uvs,
        "faces_without_uvs": s.faces_without_uvs,
        "area_distortion": { "max": r2(s.max_area_distortion), "avg": r2(s.avg_area_distortion) },
        "angle_distortion": { "max": r2(s.max_angle_distortion), "avg": r2(s.avg_angle_distortion) },
        "packing_efficiency_pct": r2(s.packing_efficiency),
        "overlapping_islands": s.overlapping_islands,
        "out_of_bounds": s.out_of_bounds,
        "flipped_faces": s.flipped_faces,
    })
}

/// World size factor of a mesh: from the first node using it.
fn mesh_scale(o: &Object, mid: MeshId) -> f32 {
    o.mesh_users(mid)
        .first()
        .map(|&n| world_scale(o.world_matrix(n)))
        .unwrap_or(1.0)
}

fn world_scale(m: Mat4) -> f32 {
    let d = m.determinant().abs();
    if d > 1e-12 { d.cbrt() } else { 1.0 }
}

/// Meshes of a node subtree (or one node), each once, in node order.
fn meshes_of(o: &Object, root: NodeId, only_root: bool) -> Vec<(MeshId, NodeId)> {
    let ids = if only_root {
        vec![root]
    } else {
        o.subtree(root)
    };
    let mut seen = BTreeSet::new();
    ids.into_iter()
        .filter_map(|n| o.node(n).mesh.map(|m| (m, n)))
        .filter(|(m, _)| seen.insert(*m))
        .collect()
}

fn object_stats(o: &Object, list: &[(MeshId, NodeId)]) -> UvStats {
    let ms: Vec<(&Mesh, f32)> = list
        .iter()
        .map(|(m, _)| (&*o.state.meshes[m], mesh_scale(o, *m)))
        .collect();
    mf_uv::stats::compute(&ms)
}

/// Pack the given meshes (default: all meshes with UVs).
fn pack_object(
    o: &mut Object,
    only: Option<&BTreeSet<MeshId>>,
    opts: &PackOptions,
    weights: &BTreeMap<MeshId, f32>,
    detail: &BTreeMap<MeshId, BTreeMap<FaceId, f32>>,
) -> ToolResult<mf_uv::PackResult> {
    let scales: BTreeMap<MeshId, f32> = o
        .state
        .meshes
        .keys()
        .map(|&m| (m, mesh_scale(o, m)))
        .collect();
    let mut inputs: Vec<PackInput> = Vec::new();
    for (mid, arc) in o.state.meshes.iter_mut() {
        if only.is_some_and(|s| !s.contains(mid)) || arc.faces().all(|(_, f)| f.uvs.is_none()) {
            continue;
        }
        inputs.push(PackInput {
            mesh: Arc::make_mut(arc),
            scale: scales[mid],
            weight: weights.get(mid).copied().unwrap_or(1.0),
            face_weights: detail.get(mid).cloned().unwrap_or_default(),
        });
    }
    mf_uv::pack(&mut inputs, opts)
}

fn auto_seams(ctx: &ToolContext, p: AutoSeamsParams) -> ToolResult<ToolOutput> {
    if !(0.0..=180.0).contains(&p.angle_deg) {
        return Err(ToolError::invalid("angle_deg must be between 0 and 180"));
    }
    let ((added, total, charts, name), v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        o.require_mesh(id)?;
        let world = o.world_matrix(id);
        let name = o.node_name(id).to_string();
        let mesh = o.mesh_mut(id);
        let faces: BTreeSet<FaceId> = match &p.selector {
            Some(s) => s.eval_nonempty(mesh, world)?,
            None => mesh.face_ids().into_iter().collect(),
        };
        let seams = mf_uv::charts::auto_seams(mesh, &faces, p.angle_deg);
        let mut added = 0;
        for [a, b] in seams {
            if let Some(e) = mesh.edge_id(a, b) {
                let e = mesh.edge_mut(e).unwrap();
                if !e.seam {
                    e.seam = true;
                    added += 1;
                }
            }
        }
        let total = mesh.edges().filter(|(_, e)| e.seam).count();
        let topo = mf_core::Topology::new(mesh);
        let charts = mf_uv::charts::seam_charts(mesh, &topo, &faces).len();
        Ok((added, total, charts, name))
    })?;
    let mut m = resp(&p.object, Some(&name), v);
    m.insert("seams_added".into(), json!(added));
    m.insert("seam_count".into(), json!(total));
    m.insert("charts".into(), json!(charts));
    m.insert("next".into(), json!("unwrap with method \"seams\""));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn axis_of(a: &Option<AxisParam>, default: &str) -> ToolResult<Option<Vec3>> {
    let named = |s: &str| -> ToolResult<Option<Vec3>> {
        match s.to_ascii_lowercase().as_str() {
            "x" => Ok(Some(Vec3::X)),
            "y" => Ok(Some(Vec3::Y)),
            "z" => Ok(Some(Vec3::Z)),
            "normal" => Ok(None),
            other => Err(ToolError::invalid(format!("unknown axis '{other}'"))
                .hint("use \"x\", \"y\", \"z\", \"normal\" or [x, y, z]")),
        }
    };
    match a {
        None => named(default),
        Some(AxisParam::Named(s)) => named(s),
        Some(AxisParam::Vector(v)) => Ok(Some(vec3(*v, "axis")?)),
    }
}

fn unwrap(ctx: &ToolContext, p: UnwrapParams) -> ToolResult<ToolOutput> {
    let opts = p.options.clone().unwrap_or_default();
    if p.selector.is_some() && p.node.is_none() {
        return Err(ToolError::invalid(
            "`selector` needs `node`: face IDs belong to one node's mesh",
        ));
    }
    let pack_opts = PackOptions {
        margin_px: opts.margin_px.unwrap_or(4),
        resolution: opts.resolution.unwrap_or(512),
        texel_density: None,
        allow_rotation: true,
    };
    let ((per_node, packed, stats), v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let targets: Vec<(MeshId, NodeId)> = match &p.node {
            Some(n) => {
                let id = o.resolve_node(Some(n))?;
                o.require_mesh(id)?;
                vec![(o.node(id).mesh.unwrap(), id)]
            }
            None => meshes_of(o, o.root(), false),
        };
        if targets.is_empty() {
            return Err(ToolError::invalid(format!(
                "object '{}' has no geometry to unwrap",
                o.name
            )));
        }
        let mut per_node = Map::new();
        for (_, nid) in &targets {
            let world = o.world_matrix(*nid);
            let name = o.node_name(*nid).to_string();
            let mesh = o.mesh_mut(*nid);
            let faces: BTreeSet<FaceId> = match &p.selector {
                Some(s) => s.eval_nonempty(mesh, world)?,
                None => mesh.face_ids().into_iter().collect(),
            };
            if faces.is_empty() {
                continue;
            }
            let method = match p.method {
                UnwrapMethod::Auto => Method::Auto(mf_uv::xatlas::AutoOptions {
                    max_cost: opts.max_cost.unwrap_or(2.0),
                    ..Default::default()
                }),
                UnwrapMethod::Seams => Method::Seams,
                UnwrapMethod::Box => Method::Box,
                UnwrapMethod::Planar => {
                    let d = match axis_of(&opts.axis, "normal")? {
                        Some(d) => d,
                        None => {
                            let n: Vec3 = faces
                                .iter()
                                .map(|&f| {
                                    let face = mesh.face(f).unwrap();
                                    mesh.face_normal(face) * mesh.face_area(face)
                                })
                                .sum();
                            if n.length() < 1e-9 {
                                return Err(ToolError::new(
                                    ErrorCode::GeometryError,
                                    "the selection has no average normal",
                                )
                                .hint("pass options.axis"));
                            }
                            n.normalize()
                        }
                    };
                    Method::Planar(d)
                }
                UnwrapMethod::Cylinder => Method::Cylinder {
                    axis: axis_of(&opts.axis, "y")?.unwrap_or(Vec3::Y),
                    center: opts.center.map(|c| vec3(c, "center")).transpose()?,
                },
            };
            let r = mf_uv::unwrap(mesh, &faces, method, opts.write_seams.unwrap_or(true))
                .map_err(|e| with_node_context(e, o, *nid))?;
            per_node.insert(
                name,
                json!({ "faces": r.faces, "charts": r.charts, "seams_written": r.seams_written }),
            );
        }
        let packed = if opts.pack.unwrap_or(true) {
            Some(pack_object(
                o,
                None,
                &pack_opts,
                &BTreeMap::new(),
                &BTreeMap::new(),
            )?)
        } else {
            None
        };
        let all = meshes_of(o, o.root(), false);
        Ok((per_node, packed, object_stats(o, &all)))
    })?;
    let mut m = resp(&p.object, p.node.as_deref(), v);
    m.insert("method".into(), json!(p.method));
    m.insert("unwrapped".into(), Value::Object(per_node));
    match packed {
        Some(pr) => {
            m.insert("packed".into(), json!({ "islands": pr.islands, "px_per_m": (pr.px_per_m * 10.0).round() / 10.0, "resolution": pack_opts.resolution }));
        }
        None => {
            m.insert("packed".into(), json!(false));
        }
    }
    m.insert("stats".into(), stats_json(&stats));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn pack_uvs(ctx: &ToolContext, p: PackParams) -> ToolResult<ToolOutput> {
    if !(0.0..=1.0).contains(&p.detail) {
        return Err(ToolError::invalid("detail must be between 0 and 1"));
    }
    let opts = PackOptions {
        margin_px: p.margin_px,
        resolution: p.resolution,
        texel_density: p.texel_density,
        allow_rotation: p.allow_rotation,
    };
    let ((pr, stats), v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let only = match &p.nodes {
            Some(ns) => {
                let mut s = BTreeSet::new();
                for n in ns {
                    let id = o.resolve_node(Some(n))?;
                    s.insert(o.require_mesh(id).map(|_| o.node(id).mesh.unwrap())?);
                }
                Some(s)
            }
            None => None,
        };
        let mut weights = BTreeMap::new();
        for (n, &w) in &p.weights {
            if !(0.05..=20.0).contains(&w) {
                return Err(ToolError::invalid(format!(
                    "the weight of '{n}' must be between 0.05 and 20"
                )));
            }
            let id = o.resolve_node(Some(n))?;
            o.require_mesh(id)?;
            weights.insert(o.node(id).mesh.unwrap(), w);
        }
        let mut detail = BTreeMap::new();
        if p.detail > 0.0 {
            if o.state.paint.mode != PaintMode::Texture {
                return Err(ToolError::invalid(
                    "`detail` measures the painted texture, and this object is in palette mode",
                )
                .hint("call set_paint_mode {\"mode\":\"texture\"} and paint first, or leave `detail` out"));
            }
            // An even layout first, to compare the islands at one density.
            pack_object(o, only.as_ref(), &opts, &BTreeMap::new(), &BTreeMap::new())?;
            detail = mf_paint::detail::face_detail(o, p.resolution.clamp(64, 1024));
            for d in detail.values_mut().flat_map(|m| m.values_mut()) {
                *d = 1.0 - p.detail * PLAIN_CUT * (1.0 - *d);
            }
        }
        let pr = pack_object(o, only.as_ref(), &opts, &weights, &detail)?;
        let all = meshes_of(o, o.root(), false);
        Ok((pr, object_stats(o, &all)))
    })?;
    let mut m = resp(&p.object, None, v);
    m.insert("islands".into(), json!(pr.islands));
    m.insert(
        "px_per_m".into(),
        json!((pr.px_per_m * 10.0).round() / 10.0),
    );
    if !p.weights.is_empty() {
        let per: Map<String, Value> = p
            .weights
            .iter()
            .map(|(n, w)| (n.clone(), json!((pr.px_per_m * w * 10.0).round() / 10.0)))
            .collect();
        m.insert("weighted_px_per_m".into(), Value::Object(per));
    }
    m.insert("resolution".into(), json!(p.resolution));
    m.insert("stats".into(), stats_json(&stats));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn uv_stats(ctx: &ToolContext, p: UvStatsParams) -> ToolResult<ToolOutput> {
    ctx.engine.read(&p.object, |o| {
        let list = match &p.node {
            Some(n) => {
                let id = o.resolve_node(Some(n))?;
                o.require_mesh(id)?;
                meshes_of(o, id, true)
            }
            None => meshes_of(o, o.root(), false),
        };
        let mut m = resp(&o.name, p.node.as_deref(), o.version);
        m.insert("stats".into(), stats_json(&object_stats(o, &list)));
        if p.node.is_none() {
            let per: Map<String, Value> = list
                .iter()
                .map(|(mid, nid)| {
                    let s = object_stats(o, &[(*mid, *nid)]);
                    (
                        o.node_name(*nid).to_string(),
                        json!({ "islands": s.islands, "faces_without_uvs": s.faces_without_uvs }),
                    )
                })
                .collect();
            m.insert("nodes".into(), Value::Object(per));
        }
        Ok(ToolOutput::json(Value::Object(m)))
    })
}

fn render_uvs(ctx: &ToolContext, p: RenderUvsParams) -> ToolResult<ToolOutput> {
    let size = p.size.unwrap_or(512);
    if !(128..=2048).contains(&size) {
        return Err(ToolError::invalid("size must be between 128 and 2048"));
    }
    let (items, stats, version) = ctx.engine.read(&p.object, |o| {
        let list = match &p.node {
            Some(n) => {
                let id = o.resolve_node(Some(n))?;
                o.require_mesh(id)?;
                meshes_of(o, id, true)
            }
            None => meshes_of(o, o.root(), false),
        };
        let items: Vec<(String, Arc<Mesh>)> = list
            .iter()
            .map(|(m, n)| (o.node_name(*n).to_string(), o.state.meshes[m].clone()))
            .collect();
        Ok((items, object_stats(o, &list), o.version))
    })?;
    if stats.faces_with_uvs == 0 {
        return Err(
            ToolError::new(ErrorCode::MissingUvs, "no face has UVs yet").hint("call unwrap first")
        );
    }
    let uv_items: Vec<mf_render::uvmap::UvItem> = items
        .iter()
        .map(|(n, m)| mf_render::uvmap::UvItem {
            name: n.clone(),
            mesh: m,
        })
        .collect();
    let img = mf_render::uvmap::render_uv_layout(&uv_items, size, p.face_ids);
    let mut m = resp(&p.object, p.node.as_deref(), version);
    m.insert(
        "image".into(),
        json!({ "width": img.width, "height": img.height }),
    );
    m.insert("stats".into(), stats_json(&stats));
    Ok(ToolOutput::json(Value::Object(m)).with_image(format!("{}-uvs", p.object), img.png))
}
