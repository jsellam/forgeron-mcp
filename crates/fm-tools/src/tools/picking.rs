//! Picking tools: render_ids and pick_faces (§8.3, §14.9).

use super::common::*;
use super::render::{
    RegionParam, SceneSnapshot, cell_size, cells_window, palette_shade, region_window,
    render_snapshot, snapshot,
};
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::{ToolError, ToolResult, format_ids};
use fm_render::{Overlays, RenderItem, RenderOptions, Style, View, Window, decode_id};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderIdsParams {
    pub object: String,
    /// Render only this node's subtree (default: whole object).
    #[serde(default)]
    pub node: Option<String>,
    /// Views to include (default all six).
    #[serde(default)]
    pub views: Option<Vec<View>>,
    /// Pixel size of each view (128-1024, default 384).
    #[serde(default)]
    pub cell_size: Option<u32>,
    /// Zoom into part of one view (labels become readable on small faces).
    #[serde(default)]
    pub region: Option<RegionParam>,
    /// Faces covering fewer pixels than this get no label (default 150).
    #[serde(default, alias = "min_label_area")]
    pub min_label_area_px: Option<u32>,
    /// Also draw a labeled N×N grid (for pick_faces cells).
    #[serde(default)]
    pub grid: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PickFacesParams {
    pub object: String,
    /// Restrict to this node's subtree (must match the `node` of the render you are looking at).
    #[serde(default)]
    pub node: Option<String>,
    pub view: View,
    /// One grid cell like "C3" (same grid as the render's `grid` overlay).
    #[serde(default)]
    pub cell: Option<String>,
    /// A block of grid cells like "B2:D4".
    #[serde(default)]
    pub cells: Option<String>,
    /// Or a normalized rectangle [x0, y0, x1, y1] of the view (0-1, y down).
    #[serde(default, alias = "rect")]
    pub region: Option<[f32; 4]>,
    /// Or a single normalized point [x, y] of the view (0-1, y down): the face under it.
    #[serde(default, alias = "point")]
    pub point_norm: Option<[f32; 2]>,
    /// Grid size used by `cells` (default 8).
    #[serde(default)]
    pub grid_size: Option<u32>,
    /// Keep a face only if at least this fraction (0-1) of its visible pixels lies in the region (default 0: any pixel).
    #[serde(default)]
    pub min_inside: Option<f32>,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "render_ids",
            "render",
            Read,
            Object,
            "Render views with each face in a distinct flat color (faces touching on screen always differ) and its ID printed on it. \
With several meshes, labels read node:face. The response lists, per view and node, every visible face, and the faces too small to label: \
zoom with `region` (e.g. {\"view\":\"front\",\"cells\":\"C3:D4\"}) to read those. \
Example: render_ids {\"object\":\"house\",\"views\":[\"front\",\"top\"]}",
            render_ids,
        ),
        ToolSpec::new(
            "pick_faces",
            "render",
            Read,
            Object,
            "Return the faces visible in part of a view: a grid `cell` (\"C3\") or `cells` (\"B2:D4\", as drawn by the grid overlay), a normalized `region` [x0,y0,x1,y1], or a `point_norm` [x,y]. \
Only faces actually visible in that view are returned (occluded faces are not). The result has a ready-to-use selector per node. \
Example: pick_faces {\"object\":\"house\",\"view\":\"front\",\"cells\":\"C5:F8\"}",
            pick_faces,
        ),
    ]
}

fn render_ids(ctx: &ToolContext, p: RenderIdsParams) -> ToolResult<ToolOutput> {
    let min_label_area = p.min_label_area_px.unwrap_or(150);
    let opts = RenderOptions {
        views: p.views.clone().unwrap_or_else(|| View::ALL.to_vec()),
        cell: cell_size(Some(p.cell_size.unwrap_or(384)))?,
        style: Style::Ids,
        overlays: Overlays {
            edges: true,
            grid: p.grid.map(|n| n.clamp(1, 26)),
            ..Default::default()
        },
        min_label_area,
        window: p.region.as_ref().map(region_window).transpose()?,
    };
    let snap = ctx.engine.read(&p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        Ok(snapshot(o, id, false, &BTreeMap::new()))
    })?;
    let out = render_snapshot(&snap, &opts, super::render::FaceColors::Paint)?;
    let mut views = Vec::new();
    for info in &out.views {
        let mut visible = Map::new();
        let mut small = Map::new();
        for (i, faces) in info.visible.iter().enumerate() {
            if faces.is_empty() {
                continue;
            }
            let name = &snap.items[i].0;
            visible.insert(name.clone(), json!(format_ids(faces.iter().map(|f| f.0))));
            let tiny: Vec<u32> = faces
                .iter()
                .filter(|f| f.1 < min_label_area)
                .map(|f| f.0)
                .collect();
            if !tiny.is_empty() {
                small.insert(name.clone(), json!(format_ids(tiny)));
            }
        }
        let mut v = Map::new();
        v.insert("view".into(), json!(info.view.name()));
        v.insert("visible".into(), Value::Object(visible));
        if !small.is_empty() {
            v.insert("too_small_to_label".into(), Value::Object(small));
        }
        views.push(Value::Object(v));
    }
    let mut m = resp(&p.object, p.node.as_deref(), snap.version);
    m.insert("views".into(), json!(views));
    m.insert(
        "image".into(),
        json!({ "width": out.width, "height": out.height }),
    );
    Ok(ToolOutput::json(Value::Object(m)).with_image(format!("{}-ids", p.object), out.png))
}

/// ID buffer of one full view, at a fixed resolution so picks do not depend on render sizes.
fn id_buffer(snap: &SceneSnapshot, view: View) -> ToolResult<(Vec<u64>, u32, u32)> {
    let bounds = snap.bounds.ok_or_else(|| {
        ToolError::invalid(format!("object '{}' has no visible geometry", snap.object))
    })?;
    let shades: Vec<_> = snap
        .items
        .iter()
        .map(|(_, m, _)| palette_shade(&snap.paint, m))
        .collect();
    let items: Vec<RenderItem> = snap
        .items
        .iter()
        .zip(&shades)
        .map(|((name, mesh, world), shade)| RenderItem {
            name: name.clone(),
            mesh,
            world: *world,
            shade,
            material: None,
            corners: None,
        })
        .collect();
    Ok(fm_render::view_ids(&items, bounds, view, 512, Window::FULL))
}

fn pick_faces(ctx: &ToolContext, p: PickFacesParams) -> ToolResult<ToolOutput> {
    let cells = match (&p.cell, &p.cells) {
        (Some(_), Some(_)) => {
            return Err(ToolError::invalid("pass `cell` or `cells`, not both"));
        }
        (Some(c), None) | (None, Some(c)) => Some(c.clone()),
        (None, None) => None,
    };
    let given = [cells.is_some(), p.region.is_some(), p.point_norm.is_some()]
        .iter()
        .filter(|x| **x)
        .count();
    if given != 1 {
        return Err(ToolError::invalid(
            "pass exactly one of `cell`, `cells`, `region` or `point_norm`",
        ));
    }
    let min_inside = p.min_inside.unwrap_or(0.0);
    if !(0.0..=1.0).contains(&min_inside) {
        return Err(ToolError::invalid("min_inside must be between 0 and 1"));
    }
    let win = if let Some(c) = &cells {
        cells_window(c, p.grid_size.unwrap_or(8).clamp(1, 26))?
    } else if let Some(r) = p.region {
        region_window(&RegionParam {
            view: p.view,
            cells: None,
            rect: Some(r),
            grid_size: None,
        })?
        .1
    } else {
        let [x, y] = p.point_norm.unwrap();
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return Err(ToolError::invalid(
                "point_norm must be [x, y] with 0 <= x, y <= 1",
            ));
        }
        Window {
            x0: x,
            y0: y,
            x1: x,
            y1: y,
        }
    };
    let snap = ctx.engine.read(&p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        Ok(snapshot(o, id, false, &BTreeMap::new()))
    })?;
    let (ids, w, h) = id_buffer(&snap, p.view)?;
    // total visible pixels per face, and pixels inside the region
    let mut total: BTreeMap<u64, u32> = BTreeMap::new();
    let mut inside: BTreeMap<u64, u32> = BTreeMap::new();
    let (px0, py0, px1, py1) = if p.point_norm.is_some() {
        let x = ((win.x0 * w as f32) as u32).min(w - 1);
        let y = ((win.y0 * h as f32) as u32).min(h - 1);
        (x, y, x + 1, y + 1)
    } else {
        (
            (win.x0 * w as f32).round() as u32,
            (win.y0 * h as f32).round() as u32,
            ((win.x1 * w as f32).round() as u32).min(w),
            ((win.y1 * h as f32).round() as u32).min(h),
        )
    };
    for y in 0..h {
        for x in 0..w {
            let id = ids[(y * w + x) as usize];
            if id == 0 {
                continue;
            }
            *total.entry(id).or_default() += 1;
            if x >= px0 && x < px1 && y >= py0 && y < py1 {
                *inside.entry(id).or_default() += 1;
            }
        }
    }
    let mut per_node: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    let mut details: Vec<(u32, Value)> = Vec::new();
    for (&id, &n) in &inside {
        let frac = n as f64 / total[&id] as f64;
        if frac + 1e-6 < min_inside as f64 {
            continue;
        }
        let (item, face) = decode_id(id).unwrap();
        let name = snap.items[item].0.clone();
        per_node.entry(name.clone()).or_default().push(face);
        details.push((
            n,
            json!({ "node": name, "face": face, "pixels": n, "inside": (frac * 1000.0).round() / 1000.0 }),
        ));
    }
    details.sort_by_key(|d| std::cmp::Reverse(d.0));
    let mut m = resp(&p.object, p.node.as_deref(), snap.version);
    m.insert("view".into(), json!(p.view.name()));
    let faces: Map<String, Value> = per_node
        .iter()
        .map(|(n, f)| (n.clone(), json!(format_ids(f.iter().copied()))))
        .collect();
    let count: usize = per_node.values().map(Vec::len).sum();
    m.insert("count".into(), json!(count));
    m.insert("faces".into(), Value::Object(faces));
    let selectors: Map<String, Value> = per_node
        .iter()
        .map(|(n, f)| {
            (
                n.clone(),
                json!({ "node": n, "selector": { "faces": format_ids(f.iter().copied()) } }),
            )
        })
        .collect();
    m.insert("selectors".into(), Value::Object(selectors));
    m.insert(
        "details".into(),
        json!(
            details
                .into_iter()
                .take(100)
                .map(|d| d.1)
                .collect::<Vec<_>>()
        ),
    );
    if count == 0 {
        m.insert(
            "hint".into(),
            json!("no visible face in that region; check the view and the grid with render {\"overlays\":{\"grid\":true}}"),
        );
    }
    Ok(ToolOutput::json(Value::Object(m)))
}
