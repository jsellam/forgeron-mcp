//! Comparing the model with a reference picture.

use super::common::*;
use super::render::{
    CameraParam, CameraPreset, FaceColors, SceneSnapshot, camera_json, camera_of, snapshot,
    with_items,
};
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::math::round4;
use fm_core::{ToolError, ToolResult};
use fm_render::canvas::Canvas;
use fm_render::image::{self, Rgba};
use fm_render::{Overlays, RenderOptions};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf, Prefix};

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
    /// Find the camera: search the yaw, pitch and field of view whose silhouette matches the reference best (needs a plain background and at least a rough block-out). With `camera`, only search close to it.
    #[serde(default)]
    pub fit_camera: bool,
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
until the two line up, or let fit_camera find it from the silhouettes and reuse the `camera` it returns. When the reference has a plain background, a third panel compares silhouettes after aligning their bounding boxes: \
red = in the reference but missing from the model, blue = extra in the model; `silhouette` reports IoU, both aspect ratios and the regions \
that differ most. Then list the differences you see (missing parts, proportions, colors, details on each visible face) and fix them one by one. \
Example: compare_reference {\"object\":\"chair\",\"reference\":\"refs/chair.jpg\",\"camera\":{\"yaw_deg\":-30,\"pitch_deg\":20}}",
        compare_reference,
    )]
}

/// Largest image file that is read.
const MAX_FILE: u64 = 64 << 20;

/// Read an image file: its path, resolved, and its bytes. `what` names it in errors.
pub(super) fn read_input(
    ctx: &ToolContext,
    path: &str,
    what: &str,
) -> ToolResult<(PathBuf, Vec<u8>)> {
    let path = resolve_input(ctx, path, what)?;
    let failed = |e: std::io::Error| {
        ToolError::invalid(format!("{what}: cannot read {}: {e}", path.display()))
    };
    let too_large = || {
        ToolError::invalid(format!(
            "{what}: {} is too large: image files are at most {} MB",
            path.display(),
            MAX_FILE >> 20
        ))
        .hint("make the image smaller, or save it with more compression")
    };
    let file = std::fs::File::open(&path).map_err(failed)?;
    if file.metadata().map_err(failed)?.len() > MAX_FILE {
        return Err(too_large());
    }
    // It may still grow while it is read.
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(too_large());
    }
    Ok((path, bytes))
}

/// Resolve the path of an image to read (project-relative unless absolute), which must be a
/// regular file: reading a device or a pipe may never end.
fn resolve_input(ctx: &ToolContext, path: &str, what: &str) -> ToolResult<PathBuf> {
    if path.trim().is_empty() {
        return Err(ToolError::invalid(format!("{what} path is empty")));
    }
    let p = Path::new(path);
    let share = matches!(
        p.components().next(),
        Some(Component::Prefix(x)) if matches!(x.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    );
    if share || path.contains("://") {
        return Err(
            ToolError::invalid(format!("{what}: network paths are not read: {path}"))
                .hint("copy the file into the project directory and give its path there"),
        );
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        ctx.engine.project_dir().join(p)
    };
    if abs.exists() && !abs.is_file() {
        return Err(ToolError::not_found(format!(
            "{what}: {} is not a regular file",
            abs.display()
        ))
        .hint("give the path of a PNG or JPEG file"));
    }
    if !abs.is_file() {
        return Err(
            ToolError::not_found(format!("{what} image not found: {}", abs.display()))
                .hint("give a path relative to the project directory, or an absolute path"),
        );
    }
    Ok(abs)
}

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

fn tenth(x: f32) -> f32 {
    (x * 10.0).round() / 10.0
}

/// `tenth`, without the noise of single precision in JSON.
fn tenth_json(x: f32) -> f64 {
    (x as f64 * 10.0).round() / 10.0
}

/// The snapshot's triangles in world space, for the camera search.
fn solid_of(snap: &SceneSnapshot) -> ToolResult<(fm_render::fit::Solid, (glam::Vec3, glam::Vec3))> {
    let mut s = fm_render::fit::Solid::default();
    for (_, mesh, world) in &snap.items {
        let mut index = BTreeMap::new();
        for (v, p) in mesh.vertices() {
            index.insert(v, s.points.len() as u32);
            s.points.push(world.transform_point3(p));
        }
        for (_, f) in mesh.faces() {
            for t in fm_core::triangulate::triangulate(&mesh.face_points(f)) {
                s.tris.push([0, 1, 2].map(|k| index[&f.verts[t[k]]]));
            }
        }
    }
    let bounds = snap.bounds.filter(|_| !s.tris.is_empty()).ok_or_else(|| {
        ToolError::invalid(format!("object '{}' has no visible geometry", snap.object)).hint(
            "block the object out first: fit_camera compares its silhouette with the reference's",
        )
    })?;
    Ok((s, bounds))
}

fn fit_json(fits: &[fm_render::fit::Fit], near: bool) -> Value {
    let one = |f: &fm_render::fit::Fit| {
        json!({
            "yaw_deg": tenth_json(f.camera.yaw_deg),
            "pitch_deg": tenth_json(f.camera.pitch_deg),
            "fov_deg": tenth_json(f.camera.fov_deg),
            "iou": round4(f.iou),
        })
    };
    let best = fits[0].iou;
    // Other points of view that explain the outline almost as well.
    let others: Vec<Value> = fits[1..]
        .iter()
        .filter(|f| f.iou > best - 0.06)
        .map(one)
        .collect();
    let note = if best < 0.75 {
        "weak match: the model's proportions are still too far from the reference for a reliable camera; fix the block-out, then fit again"
    } else if !others.is_empty() {
        "several points of view give almost the same outline: look at the picture (which side is visible) and pass the right one as `camera`"
    } else {
        "reuse this camera for the next comparisons, so that only the model changes"
    };
    let mut v = one(&fits[0]);
    v["searched"] = json!(if near {
        "around camera"
    } else {
        "all directions"
    });
    v["alternatives"] = json!(others);
    v["note"] = json!(note);
    v
}

fn compare_reference(ctx: &ToolContext, p: CompareParams) -> ToolResult<ToolOutput> {
    let (path, bytes) = read_input(ctx, &p.reference, "reference")?;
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
    let mut cam = camera_of(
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
    let bg = (p.silhouette || p.fit_camera)
        .then(|| image::plain_background(&reference, 24))
        .flatten();
    let mask = bg.map(|bg| reference_mask(&reference, bg, p.ignore_shadows));
    let mut fit_info = None;
    if p.fit_camera {
        let mask = mask.as_ref().ok_or_else(|| {
            ToolError::invalid(
                "fit_camera needs a reference with a plain background (uniform border) to extract its silhouette",
            )
            .hint("find the camera by hand: start from the closest preset and change one angle at a time")
        })?;
        let (solid, bounds) = solid_of(&snap)?;
        let fits =
            fm_render::fit::fit_camera(&solid, bounds, mask, (w, h), cam, p.camera.is_some());
        let best = fits.first().ok_or_else(|| {
            ToolError::invalid("no foreground found in the reference: nothing to fit")
        })?;
        cam = fm_render::Camera {
            yaw_deg: tenth(best.camera.yaw_deg),
            pitch_deg: tenth(best.camera.pitch_deg),
            fov_deg: tenth(best.camera.fov_deg),
            ..best.camera
        };
        fit_info = Some(fit_json(&fits, p.camera.is_some()));
    }
    let r = with_items(&snap, FaceColors::Paint, |items, pivots, bounds| {
        fm_render::render_camera_canvas(items, pivots, bounds, &cam, w, h, &opts)
    })?;
    let sil = mask
        .as_ref()
        .filter(|_| p.silhouette)
        .and_then(|m| silhouette(m, &r.canvas, w, h));

    let panels = 2 + sil.is_some() as u32;
    let cap = fm_render::CAPTION_HEIGHT;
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
    fm_render::draw_caption(&mut out, x, y, w, &format!("reference  {name}"));
    out.blit(&reference.to_canvas(), x, y + cap as i32);
    x += (w + gap) as i32;
    fm_render::draw_caption(
        &mut out,
        x,
        y,
        w,
        &fm_render::camera_caption(&cam, &r.setup),
    );
    out.blit(&r.canvas, x, y + cap as i32);
    if let Some(s) = &sil {
        x += (w + gap) as i32;
        fm_render::draw_caption(&mut out, x, y, w, "silhouette  red = missing  blue = extra");
        out.blit(&s.panel, x, y + cap as i32);
    }

    let mut m = resp(&p.object, p.node.as_deref(), snap.version);
    m.insert(
        "reference".into(),
        json!({ "path": path.display().to_string(), "width": src.w, "height": src.h }),
    );
    m.insert("camera".into(), camera_json(&cam, &r.setup));
    if let Some(f) = fit_info {
        m.insert("camera_fit".into(), f);
    }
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
