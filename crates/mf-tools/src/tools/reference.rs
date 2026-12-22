//! Comparing the model with a reference picture.

use super::common::*;
use super::render::{CameraParam, CameraPreset, camera_json, camera_of, snapshot, with_items};
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use mf_core::math::round4;
use mf_core::{ToolError, ToolResult};
use mf_render::canvas::Canvas;
use mf_render::image::{self, Rgba};
use mf_render::{Overlays, RenderOptions};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompareParams {
    pub object: String,
    /// Render only this node's subtree (default: whole object).
    #[serde(default)]
    pub node: Option<String>,
    /// Reference picture (PNG or JPEG), relative to the project directory or absolute.
    pub reference: String,
    /// Camera matching the reference's point of view (default "three_quarter"); see render.camera.
    #[serde(default)]
    pub camera: Option<CameraParam>,
    /// Long side of each panel in pixels (128-2048, default 768).
    #[serde(default)]
    pub size: Option<u32>,
    /// Draw edges on the render (default false, to look like the reference).
    #[serde(default)]
    pub edges: bool,
    /// Compare silhouettes when the reference has a plain background (default true).
    #[serde(default = "yes")]
    pub silhouette: bool,
    /// Treat the reference's soft shadows (background color darkened, without hue) as background (default true).
    /// Turn off for grey or white subjects.
    #[serde(default = "yes")]
    pub ignore_shadows: bool,
}

fn yes() -> bool {
    true
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![ToolSpec::new(
        "compare_reference",
        "render",
        Read,
        Object,
        "Put a reference picture (PNG/JPEG) next to a perspective render of the object with the same aspect ratio. \
Pick the camera that matches the reference's point of view (yaw: 0 = front, 90 = right side, -90 = left side; pitch > 0 = from above) and adjust \
until the two line up. When the reference has a plain background, a third panel compares silhouettes after aligning their bounding boxes: \
red = in the reference but missing from the model, blue = extra in the model; `silhouette` reports IoU, both aspect ratios and the regions \
that differ most. Then list the differences you see (missing parts, proportions, colors, details on each visible face) and fix them one by one. \
Example: compare_reference {\"object\":\"chair\",\"reference\":\"refs/chair.jpg\",\"camera\":{\"yaw_deg\":-30,\"pitch_deg\":20}}",
        compare_reference,
    )]
}

/// Resolve a readable path (project-relative unless absolute).
fn resolve_input(ctx: &ToolContext, path: &str) -> ToolResult<std::path::PathBuf> {
    if path.trim().is_empty() {
        return Err(ToolError::invalid("reference path is empty"));
    }
    let p = Path::new(path);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        ctx.engine.project_dir().join(p)
    };
    if !abs.is_file() {
        return Err(
            ToolError::not_found(format!("reference image not found: {}", abs.display()))
                .hint("give a path relative to the project directory, or an absolute path"),
        );
    }
    Ok(abs)
}

/// Foreground mask of a reference with a plain background.
/// Foreground mask of a reference with a plain background. With `shadows`,
/// pixels that are the background color uniformly darkened (down to 50%) count
/// as background: soft drop shadows under the subject.
fn reference_mask(img: &Rgba, bg: [u8; 4], shadows: bool) -> Vec<bool> {
    img.px
        .iter()
        .map(|c| {
            if c[3] < 128 || image::color_close(*c, bg, 28) {
                return false;
            }
            if shadows {
                let r: Vec<f32> = (0..3)
                    .map(|k| c[k] as f32 / (bg[k] as f32).max(1.0))
                    .collect();
                let (lo, hi) = (
                    r.iter().copied().fold(f32::MAX, f32::min),
                    r.iter().copied().fold(0.0, f32::max),
                );
                if hi - lo < 0.06 && lo >= 0.5 && hi <= 1.02 {
                    return false;
                }
            }
            true
        })
        .collect()
}

fn bbox(mask: &[bool], w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..h {
        for x in 0..w {
            if mask[(y * w + x) as usize] {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    (x0 <= x1).then_some((x0, y0, x1 + 1, y1 + 1))
}

const ROWS: [&str; 3] = ["top", "middle", "bottom"];
const COLS: [&str; 3] = ["left", "center", "right"];

struct Silhouette {
    panel: Canvas,
    json: Value,
}

/// Compare the reference mask with the render's mask (render bbox scaled
/// uniformly to the reference bbox height, centers aligned).
fn silhouette(ref_mask: &[bool], model: &Canvas, w: u32, h: u32) -> Option<Silhouette> {
    let model_mask: Vec<bool> = model.ids.iter().map(|&i| i != 0).collect();
    let rb = bbox(ref_mask, w, h)?;
    let mb = bbox(&model_mask, w, h)?;
    let (rw, rh) = ((rb.2 - rb.0) as f32, (rb.3 - rb.1) as f32);
    let (mw, mh) = ((mb.2 - mb.0) as f32, (mb.3 - mb.1) as f32);
    let k = mh / rh; // model pixels per reference pixel
    let (rcx, rcy) = ((rb.0 + rb.2) as f32 * 0.5, (rb.1 + rb.3) as f32 * 0.5);
    let (mcx, mcy) = ((mb.0 + mb.2) as f32 * 0.5, (mb.1 + mb.3) as f32 * 0.5);
    let model_at = |x: u32, y: u32| -> bool {
        let mx = mcx + (x as f32 + 0.5 - rcx) * k;
        let my = mcy + (y as f32 + 0.5 - rcy) * k;
        if mx < 0.0 || my < 0.0 || mx >= w as f32 || my >= h as f32 {
            return false;
        }
        model_mask[(my as u32 * w + mx as u32) as usize]
    };
    let mut panel = Canvas::new(w, h, [255, 255, 255, 255]);
    let (mut inter, mut union) = (0u64, 0u64);
    // 3x3 cells over the union of both boxes (in reference coordinates)
    let half_mw = mw / k * 0.5;
    let ux0 = (rb.0 as f32).min(rcx - half_mw);
    let ux1 = (rb.2 as f32).max(rcx + half_mw);
    let (uy0, uy1) = (rb.1 as f32, rb.3 as f32);
    let mut cells = [[(0u32, 0u32, 0u32); 3]; 3]; // (missing, extra, area)
    for y in 0..h {
        for x in 0..w {
            let r = ref_mask[(y * w + x) as usize];
            let m = model_at(x, y);
            let c = match (r, m) {
                (true, true) => [190, 190, 190, 255],
                (true, false) => [225, 50, 45, 255],
                (false, true) => [50, 110, 230, 255],
                _ => [255, 255, 255, 255],
            };
            panel.put(x as i32, y as i32, c);
            inter += (r && m) as u64;
            union += (r || m) as u64;
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            if fx >= ux0 && fx < ux1 && fy >= uy0 && fy < uy1 {
                let cx = (((fx - ux0) / (ux1 - ux0)) * 3.0) as usize;
                let cy = (((fy - uy0) / (uy1 - uy0)) * 3.0) as usize;
                let cell = &mut cells[cy.min(2)][cx.min(2)];
                cell.0 += (r && !m) as u32;
                cell.1 += (m && !r) as u32;
                cell.2 += 1;
            }
        }
    }
    let regions = |pick: fn(&(u32, u32, u32)) -> u32| -> Vec<Value> {
        let mut v: Vec<(f32, String)> = Vec::new();
        for (ry, row) in cells.iter().enumerate() {
            for (cx, cell) in row.iter().enumerate() {
                let frac = pick(cell) as f32 / cell.2.max(1) as f32;
                if frac > 0.08 {
                    v.push((frac, format!("{} {}", ROWS[ry], COLS[cx])));
                }
            }
        }
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
        v.into_iter()
            .map(|(f, n)| json!({ "region": n, "fraction": round4(f) }))
            .collect()
    };
    let iou = inter as f32 / union.max(1) as f32;
    Some(Silhouette {
        panel,
        json: json!({
            "iou": round4(iou),
            "reference_aspect": round4(rw / rh),
            "model_aspect": round4(mw / mh),
            "missing_in_model": regions(|c| c.0),
            "extra_in_model": regions(|c| c.1),
            "note": "boxes aligned on centers and heights; aspect = width / height of the silhouette's bounding box",
        }),
    })
}

fn compare_reference(ctx: &ToolContext, p: CompareParams) -> ToolResult<ToolOutput> {
    let path = resolve_input(ctx, &p.reference)?;
    let bytes = std::fs::read(&path)
        .map_err(|e| ToolError::invalid(format!("cannot read {}: {e}", path.display())))?;
    let src = image::decode(&bytes).map_err(|e| {
        ToolError::invalid(format!("cannot decode {}: {e}", path.display()))
            .hint("use a PNG or JPEG file")
    })?;
    let size = p.size.unwrap_or(768);
    if !(128..=2048).contains(&size) {
        return Err(ToolError::invalid("size must be between 128 and 2048"));
    }
    let a = src.w as f32 / src.h as f32;
    let (w, h) = if a >= 1.0 {
        (size, ((size as f32 / a).round() as u32).max(16))
    } else {
        (((size as f32 * a).round() as u32).max(16), size)
    };
    let reference = src.resize(w, h);
    let cam = camera_of(
        p.camera
            .as_ref()
            .unwrap_or(&CameraParam::Preset(CameraPreset::ThreeQuarter)),
    )?;
    let opts = RenderOptions {
        overlays: Overlays {
            edges: p.edges,
            ..Default::default()
        },
        ..Default::default()
    };
    let snap = ctx.engine.read(&p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        Ok(snapshot(o, id, false, &BTreeMap::new()))
    })?;
    let r = with_items(&snap, false, |items, pivots, bounds| {
        mf_render::render_camera_canvas(items, pivots, bounds, &cam, w, h, &opts)
    })?;
    let bg = p
        .silhouette
        .then(|| image::plain_background(&reference, 24))
        .flatten();
    let sil = bg.and_then(|bg| {
        silhouette(
            &reference_mask(&reference, bg, p.ignore_shadows),
            &r.canvas,
            w,
            h,
        )
    });

    let panels = 2 + sil.is_some() as u32;
    let cap = mf_render::CAPTION_HEIGHT;
    let gap = 2;
    let mut out = Canvas::new(
        panels * w + (panels + 1) * gap,
        h + cap + 2 * gap,
        [170, 170, 170, 255],
    );
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut x = gap as i32;
    let y = gap as i32;
    mf_render::draw_caption(&mut out, x, y, w, &format!("reference  {name}"));
    out.blit(&reference.to_canvas(), x, y + cap as i32);
    x += (w + gap) as i32;
    mf_render::draw_caption(
        &mut out,
        x,
        y,
        w,
        &mf_render::camera_caption(&cam, &r.setup),
    );
    out.blit(&r.canvas, x, y + cap as i32);
    if let Some(s) = &sil {
        x += (w + gap) as i32;
        mf_render::draw_caption(&mut out, x, y, w, "silhouette  red = missing  blue = extra");
        out.blit(&s.panel, x, y + cap as i32);
    }

    let mut m = resp(&p.object, p.node.as_deref(), snap.version);
    m.insert(
        "reference".into(),
        json!({ "path": path.display().to_string(), "width": src.w, "height": src.h }),
    );
    m.insert("camera".into(), camera_json(&cam, &r.setup));
    match (&sil, p.silhouette, bg) {
        (Some(s), _, _) => {
            m.insert("silhouette".into(), s.json.clone());
        }
        (None, false, _) => {}
        (None, true, None) => {
            m.insert(
                "silhouette_skipped".into(),
                json!("the reference's background is not plain (uniform border), so its silhouette cannot be extracted; compare visually"),
            );
        }
        (None, true, Some(_)) => {
            m.insert(
                "silhouette_skipped".into(),
                json!("no foreground found in the reference or nothing visible in the render"),
            );
        }
    }
    m.insert("image".into(), json!({ "width": out.w, "height": out.h }));
    Ok(
        ToolOutput::json(Value::Object(m))
            .with_image(format!("{}-compare", p.object), out.to_png()),
    )
}
