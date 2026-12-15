//! Rendering tools (§8, §14.9).

use super::common::*;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use glam::{Mat4, Vec2, Vec3};
use mf_core::math::round_vec;
use mf_core::{FaceId, Mesh, ToolError, ToolResult};
use mf_render::{Overlays, Pivot, RenderItem, RenderOptions, Style, View, Window};
use mf_scene::{NodeId, Object, PaintData};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;

/// What a render needs, copied out of the object so its lock can be released.
pub struct SceneSnapshot {
    pub object: String,
    pub version: u64,
    pub items: Vec<(String, Arc<Mesh>, Mat4)>,
    pub pivots: Vec<(String, Mat4)>,
    pub paint: PaintData,
    /// Baked texture (texture paint mode).
    pub texture: Option<Arc<mf_scene::paint::Texture>>,
    pub bounds: Option<(Vec3, Vec3)>,
}

/// Snapshot the visible meshes of a node subtree, with optional local transform overrides.
pub fn snapshot(
    o: &Object,
    root: NodeId,
    include_hidden: bool,
    overrides: &BTreeMap<NodeId, Mat4>,
) -> SceneSnapshot {
    let mut items = Vec::new();
    let mut pivots = Vec::new();
    let mut bounds: Option<(Vec3, Vec3)> = None;
    for id in o.subtree(root) {
        if !include_hidden && !o.effective_visible(id) {
            continue;
        }
        let world = o.world_matrix_with(id, overrides);
        pivots.push((o.node_name(id).to_string(), world));
        if let Some(mid) = o.node(id).mesh {
            let mesh = o.state.meshes[&mid].clone();
            for (_, p) in mesh.vertices() {
                let w = world.transform_point3(p);
                bounds = Some(match bounds {
                    None => (w, w),
                    Some((lo, hi)) => (lo.min(w), hi.max(w)),
                });
            }
            items.push((o.node_name(id).to_string(), mesh, world));
        }
    }
    SceneSnapshot {
        object: o.name.clone(),
        version: o.version,
        items,
        pivots,
        paint: o.state.paint.clone(),
        texture: (o.state.paint.mode == mf_scene::paint::PaintMode::Texture)
            .then(|| mf_paint::baked(o)),
        bounds,
    }
}

/// Checker shading for UV inspection (magenta where a face has no UVs).
pub fn checker_shade(uv: Option<Vec2>) -> [u8; 4] {
    match uv {
        Some(uv) => mf_render::uvmap::checker(uv),
        None => [230, 0, 200, 255],
    }
}

/// Face color as exported: the baked texture at the UV in texture mode (unpainted
/// without UVs), the palette color of the face otherwise.
pub fn paint_shade<'a>(
    snap: &'a SceneSnapshot,
    mesh: &'a Mesh,
) -> Box<dyn Fn(FaceId, Option<Vec2>) -> [u8; 4] + Sync + 'a> {
    match &snap.texture {
        Some(t) => Box::new(move |_f, uv| match uv {
            Some(uv) => t.sample_bilinear(uv),
            None => mf_scene::paint::Rgba::UNPAINTED.0,
        }),
        None => Box::new(palette_shade(&snap.paint, mesh)),
    }
}

/// Face color from palette paint data.
pub fn palette_shade<'a>(
    paint: &'a PaintData,
    mesh: &'a Mesh,
) -> impl Fn(FaceId, Option<Vec2>) -> [u8; 4] + Sync + 'a {
    move |f, _uv| paint.face_color(mesh.face(f).and_then(|x| x.paint)).0
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum GridParam {
    On(bool),
    Size(u32),
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OverlaysParam {
    /// Draw edges (default true).
    #[serde(default)]
    pub edges: Option<bool>,
    /// Seams in red and sharp edges in blue.
    #[serde(default)]
    pub seams: bool,
    /// Node pivots as axis gizmos (X red, Y green, Z blue).
    #[serde(default)]
    pub pivots: bool,
    /// Vertex ID labels (visible vertices only).
    #[serde(default)]
    pub vertex_ids: bool,
    /// Face ID labels.
    #[serde(default)]
    pub face_ids: bool,
    /// Labeled grid: true (8x8) or a size N (columns A.., rows 1..), used with pick_faces.
    #[serde(default)]
    pub grid: Option<GridParam>,
    /// Shade faces with a UV checker (8x8 squares over [0,1]) to judge UV distortion; faces without UVs show magenta.
    #[serde(default)]
    pub checker: bool,
}

/// Zoom into part of one view.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RegionParam {
    pub view: View,
    /// Grid cells like "B2:C4" or "C3" (grid of `grid_size`, default 8).
    #[serde(default)]
    pub cells: Option<String>,
    /// Or a normalized rectangle [x0, y0, x1, y1] of the view (0-1, y down).
    #[serde(default)]
    pub rect: Option<[f32; 4]>,
    /// Grid size used to interpret `cells` (default 8).
    #[serde(default)]
    pub grid_size: Option<u32>,
}

/// Parse "B2:C4" / "C3" on an N×N grid into a normalized window.
pub fn cells_window(cells: &str, n: u32) -> ToolResult<Window> {
    let parse = |c: &str| -> ToolResult<(u32, u32)> {
        let c = c.trim().to_ascii_uppercase();
        let mut chars = c.chars();
        let col = chars
            .next()
            .filter(|ch| ch.is_ascii_uppercase())
            .ok_or_else(|| bad_cell(&c))? as u32
            - 'A' as u32;
        let row: u32 = chars.as_str().parse().map_err(|_| bad_cell(&c))?;
        if row == 0 || row > n || col >= n {
            return Err(ToolError::invalid(format!(
                "cell '{c}' is outside the {n}x{n} grid"
            )));
        }
        Ok((col, row - 1))
    };
    let (a, b) = match cells.split_once(':') {
        Some((x, y)) => (parse(x)?, parse(y)?),
        None => {
            let c = parse(cells)?;
            (c, c)
        }
    };
    let (c0, c1) = (a.0.min(b.0), a.0.max(b.0));
    let (r0, r1) = (a.1.min(b.1), a.1.max(b.1));
    let n = n as f32;
    Ok(Window {
        x0: c0 as f32 / n,
        y0: r0 as f32 / n,
        x1: (c1 + 1) as f32 / n,
        y1: (r1 + 1) as f32 / n,
    })
}

fn bad_cell(c: &str) -> ToolError {
    ToolError::invalid(format!("invalid grid cell '{c}'"))
        .hint("cells look like \"C3\" or \"B2:D4\" (column letter, row number)")
}

pub fn region_window(r: &RegionParam) -> ToolResult<(View, Window)> {
    let n = r.grid_size.unwrap_or(8).clamp(1, 26);
    let w = match (&r.cells, r.rect) {
        (Some(c), None) => cells_window(c, n)?,
        (None, Some([x0, y0, x1, y1])) => {
            if !(0.0..=1.0).contains(&x0)
                || !(0.0..=1.0).contains(&x1)
                || !(0.0..=1.0).contains(&y0)
                || !(0.0..=1.0).contains(&y1)
                || x1 <= x0
                || y1 <= y0
            {
                return Err(ToolError::invalid(
                    "rect must be [x0,y0,x1,y1] with 0 <= x0 < x1 <= 1 and 0 <= y0 < y1 <= 1",
                ));
            }
            Window { x0, y0, x1, y1 }
        }
        _ => {
            return Err(ToolError::invalid(
                "region needs exactly one of `cells` or `rect`",
            ));
        }
    };
    Ok((r.view, w))
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderParams {
    pub object: String,
    /// Render only this node's subtree (default: whole object).
    #[serde(default)]
    pub node: Option<String>,
    /// Views to include (default all six: front, back, left, right, top, bottom).
    #[serde(default)]
    pub views: Option<Vec<View>>,
    /// Pixel size of each view (128-1024, default 256).
    #[serde(default)]
    pub cell_size: Option<u32>,
    #[serde(default)]
    pub overlays: Option<OverlaysParam>,
    /// Zoom into part of one view instead.
    #[serde(default)]
    pub region: Option<RegionParam>,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![ToolSpec::new(
        "render",
        "render",
        Read,
        Object,
        "Render shaded orthographic views (default all six in one PNG: front/back/left in row 1, right/top/bottom in row 2). \
All views share one scale (caption shows '1 m = N px' and which world axes point right/up). Back faces (flipped normals) are tinted red. \
Overlays: edges (default on), seams, pivots, vertex_ids, face_ids, grid. `region` zooms into part of one view. \
Example: render {\"object\":\"house\",\"overlays\":{\"pivots\":true}}",
        render,
    )]
}

pub fn cell_size(c: Option<u32>) -> ToolResult<u32> {
    let c = c.unwrap_or(256);
    if !(128..=1024).contains(&c) {
        return Err(ToolError::invalid("cell_size must be between 128 and 1024"));
    }
    Ok(c)
}

pub fn overlays_of(p: &Option<OverlaysParam>) -> Overlays {
    let o = p.clone().unwrap_or_default();
    Overlays {
        edges: o.edges.unwrap_or(true),
        seams: o.seams,
        pivots: o.pivots,
        vertex_ids: o.vertex_ids,
        face_ids: o.face_ids,
        grid: match o.grid {
            None | Some(GridParam::On(false)) => None,
            Some(GridParam::On(true)) => Some(8),
            Some(GridParam::Size(n)) => Some(n.clamp(1, 26)),
        },
    }
}

/// Render a snapshot. Returns (png, view infos).
pub fn render_snapshot(
    snap: &SceneSnapshot,
    opts: &RenderOptions,
    checker: bool,
) -> ToolResult<mf_render::RenderOutput> {
    let bounds = snap.bounds.ok_or_else(|| {
        ToolError::invalid(format!(
            "object '{}' has no visible geometry to render",
            snap.object
        ))
        .hint("add geometry with a create_* tool, or check set_visibility")
    })?;
    type Shade<'a> = Box<dyn Fn(FaceId, Option<Vec2>) -> [u8; 4] + Sync + 'a>;
    let shades: Vec<Shade> = snap
        .items
        .iter()
        .map(|(_, m, _)| -> Shade {
            if checker {
                Box::new(|_f, uv| checker_shade(uv))
            } else {
                paint_shade(snap, m)
            }
        })
        .collect();
    let items: Vec<RenderItem> = snap
        .items
        .iter()
        .zip(&shades)
        .map(|((name, mesh, world), shade)| RenderItem {
            name: name.clone(),
            mesh,
            world: *world,
            shade: shade.as_ref(),
        })
        .collect();
    let pivots: Vec<Pivot> = snap
        .pivots
        .iter()
        .map(|(n, w)| Pivot {
            name: n.clone(),
            world: *w,
        })
        .collect();
    Ok(mf_render::render(&items, &pivots, bounds, opts))
}

fn render(ctx: &ToolContext, p: RenderParams) -> ToolResult<ToolOutput> {
    let opts = RenderOptions {
        views: p.views.clone().unwrap_or_else(|| View::ALL.to_vec()),
        cell: cell_size(p.cell_size)?,
        style: Style::Shaded,
        overlays: overlays_of(&p.overlays),
        min_label_area: 150,
        window: p.region.as_ref().map(region_window).transpose()?,
    };
    let snap = ctx.engine.read(&p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        Ok(snapshot(o, id, false, &BTreeMap::new()))
    })?;
    let out = render_snapshot(&snap, &opts, p.overlays.as_ref().is_some_and(|o| o.checker))?;
    let mut m = resp(&p.object, p.node.as_deref(), snap.version);
    m.insert(
        "views".into(),
        json!(out.views.iter().map(|v| v.view.name()).collect::<Vec<_>>()),
    );
    m.insert(
        "px_per_m".into(),
        json!(
            out.views
                .first()
                .map(|v| ((v.px_per_m as f64) * 10.0).round() / 10.0)
        ),
    );
    m.insert(
        "image".into(),
        json!({ "width": out.width, "height": out.height }),
    );
    if let Some((lo, hi)) = snap.bounds {
        m.insert(
            "bounds".into(),
            json!({ "min": round_vec(lo), "max": round_vec(hi) }),
        );
    }
    m.insert(
        "nodes_rendered".into(),
        json!(snap.items.iter().map(|i| i.0.as_str()).collect::<Vec<_>>()),
    );
    Ok(ToolOutput::json(Value::Object(m)).with_image(format!("{}-render", p.object), out.png))
}
