//! Rendering tools (§8, §14.9).

use super::common::*;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::math::round_vec;
use fm_core::{FaceId, Mesh, ToolError, ToolResult, TriCorner};
use fm_render::{
    MaterialSample, Overlays, Pivot, RenderItem, RenderOptions, Style, View, Window, pbr,
};
use fm_scene::paint::{MapSet, Maps, PaintMode, Texture};
use fm_scene::{NodeId, Object, PaintData};
use glam::{Mat3, Mat4, Vec2, Vec3};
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
    pub texture: Option<Arc<Texture>>,
    /// The maps to light the object with; `None` with maps="color", which is only colored.
    pub maps: Option<Arc<MapSet>>,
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
    let paint = &o.state.paint;
    let textured = paint.mode == PaintMode::Texture;
    let maps = (textured || paint.maps == Maps::Pbr).then(|| fm_paint::baked_maps(o));
    SceneSnapshot {
        object: o.name.clone(),
        version: o.version,
        items,
        pivots,
        paint: paint.clone(),
        texture: maps.as_ref().filter(|_| textured).map(|m| m.color.clone()),
        maps: maps.filter(|_| paint.maps == Maps::Pbr),
        bounds,
    }
}

/// Checker shading for UV inspection (magenta where a face has no UVs).
pub fn checker_shade(uv: Option<Vec2>) -> [u8; 4] {
    match uv {
        Some(uv) => fm_render::uvmap::checker(uv),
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
            None => fm_scene::paint::Rgba::UNPAINTED.0,
        }),
        None => Box::new(palette_shade(&snap.paint, mesh)),
    }
}

/// Face material as exported: the maps at the point where the exported face samples them,
/// which is its swatch in palette mode, and texel (0,0) for a face without UVs. `None` for
/// objects with maps="color". The normal map needs the tangent space of the point (see
/// [`paint_corners`]); without it the surface shows its own normal.
pub fn paint_material<'a>(
    snap: &'a SceneSnapshot,
    mesh: &'a Mesh,
) -> Option<Box<dyn Fn(FaceId, Option<Vec2>, Option<Mat3>) -> MaterialSample + Sync + 'a>> {
    let maps = snap.maps.as_ref()?;
    let place = fm_paint::corner_uvs(&snap.paint, mesh, maps.color.width, maps.color.height);
    Some(Box::new(move |f, uv, space| {
        // The same for every corner of a face, unless `uv` says otherwise.
        let at = place(f, 0, uv).unwrap_or(Vec2::ZERO);
        let orm = maps
            .orm
            .as_ref()
            .map_or([255; 4], |t| t.sample_bilinear(at));
        let [occlusion, roughness, metallic, _] = orm.map(|v| v as f32 / 255.0);
        let emissive = maps.emissive.as_ref().map_or(Vec3::ZERO, |t| {
            let [r, g, b, _] = t.sample_decoded(at, |c| c.map(pbr::linear));
            Vec3::new(r, g, b) * maps.emissive_strength
        });
        let normal = maps.normal.as_ref().zip(space).map(|(t, space)| {
            // Filtered as numbers, then turned into a direction, as shaders do.
            let [x, y, z, _] = t.sample_decoded(at, |c| c.map(f32::from));
            let n = Vec3::new(x, y, z) / 127.5 - 1.0;
            (space * n).normalize_or(space.z_axis)
        });
        MaterialSample {
            base: maps.color.sample_bilinear(at),
            metallic: metallic * maps.metallic,
            roughness: roughness * maps.roughness,
            occlusion,
            emissive,
            normal,
        }
    }))
}

/// The corners that the normal map of the exported file is read with, tangents included. `None`
/// for objects without one.
fn paint_corners(snap: &SceneSnapshot, mesh: &Mesh) -> Option<Vec<TriCorner>> {
    let map = snap.maps.as_ref()?.normal.as_ref()?;
    let uvs = fm_paint::corner_uvs(&snap.paint, mesh, map.width, map.height);
    Some(fm_core::triangle_corners(mesh, &uvs, true))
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
    /// Color faces by smoothing group (flat faces grey), to check where the shading breaks.
    #[serde(default)]
    pub smoothing: bool,
}

/// What colors the faces of a render.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FaceColors {
    #[default]
    Paint,
    Checker,
    Smoothing,
}

pub fn face_colors(p: &Option<OverlaysParam>) -> ToolResult<FaceColors> {
    match p.as_ref().map(|o| (o.checker, o.smoothing)) {
        Some((true, true)) => Err(ToolError::invalid(
            "overlays checker and smoothing both color the faces: use one at a time",
        )),
        Some((true, false)) => Ok(FaceColors::Checker),
        Some((false, true)) => Ok(FaceColors::Smoothing),
        _ => Ok(FaceColors::Paint),
    }
}

/// Face color by smoothing group.
fn smoothing_shade(mesh: &Mesh) -> impl Fn(FaceId, Option<Vec2>) -> [u8; 4] + Sync + 'static {
    let mut color = std::collections::HashMap::new();
    for (i, g) in fm_core::ops::smoothing_groups(mesh)
        .groups
        .iter()
        .enumerate()
    {
        // Golden-angle hues: consecutive groups get very different colors.
        let h = (i as f32 * 0.618_034).fract() * 6.0;
        let c = [0.0, 4.0, 2.0].map(|o| {
            let k = ((h + o) % 6.0 - 3.0).abs() - 1.0;
            (255.0 * (0.4 + 0.55 * k.clamp(0.0, 1.0))) as u8
        });
        for &f in g {
            color.insert(f, [c[0], c[1], c[2], 255]);
        }
    }
    move |f, _| color.get(&f).copied().unwrap_or([165, 165, 165, 255])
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

/// Named camera angles.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CameraPreset {
    /// yaw 35, pitch 25: front-right corner from above (the usual product shot).
    ThreeQuarter,
    /// yaw -35, pitch 25: front-left corner.
    ThreeQuarterLeft,
    /// yaw 145, pitch 25: back-right corner.
    ThreeQuarterBack,
    /// yaw -145, pitch 25: back-left corner.
    ThreeQuarterBackLeft,
    /// yaw 35, pitch 8: low front-right view.
    Low,
}

/// A perspective camera orbiting the object.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CameraSpec {
    /// Horizontal angle in degrees: 0 looks from +Z (front view), 90 from +X (right view), -90 from -X, 180 from -Z (default 35).
    #[serde(default)]
    pub yaw_deg: Option<f32>,
    /// Elevation in degrees: positive looks from above (default 25).
    #[serde(default)]
    pub pitch_deg: Option<f32>,
    /// Vertical field of view in degrees (5-120, default 35; smaller is flatter, larger exaggerates perspective).
    #[serde(default)]
    pub fov_deg: Option<f32>,
    /// World point looked at (default: center of the bounds).
    #[serde(default)]
    pub target: Option<[f32; 3]>,
    /// Distance from the target in meters (default: the closest that frames the whole object).
    #[serde(default)]
    pub distance: Option<f32>,
    /// Magnification (default 1; 2 = twice as close, to inspect details).
    #[serde(default)]
    pub zoom: Option<f32>,
}

/// A named camera or explicit angles.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum CameraParam {
    Preset(CameraPreset),
    Spec(CameraSpec),
}

pub fn camera_of(c: &CameraParam) -> ToolResult<fm_render::Camera> {
    let d = fm_render::Camera::default();
    let preset = |yaw: f32, pitch: f32| fm_render::Camera {
        yaw_deg: yaw,
        pitch_deg: pitch,
        ..d
    };
    Ok(match c {
        CameraParam::Preset(p) => match p {
            CameraPreset::ThreeQuarter => preset(35.0, 25.0),
            CameraPreset::ThreeQuarterLeft => preset(-35.0, 25.0),
            CameraPreset::ThreeQuarterBack => preset(145.0, 25.0),
            CameraPreset::ThreeQuarterBackLeft => preset(-145.0, 25.0),
            CameraPreset::Low => preset(35.0, 8.0),
        },
        CameraParam::Spec(s) => {
            let fin = |v: Option<f32>, name: &str| -> ToolResult<Option<f32>> {
                match v {
                    Some(x) if !x.is_finite() => Err(ToolError::invalid(format!(
                        "camera.{name} must be a finite number"
                    ))),
                    v => Ok(v),
                }
            };
            let fov = fin(s.fov_deg, "fov_deg")?.unwrap_or(d.fov_deg);
            if !(5.0..=120.0).contains(&fov) {
                return Err(ToolError::invalid(
                    "camera.fov_deg must be between 5 and 120",
                ));
            }
            let pitch = fin(s.pitch_deg, "pitch_deg")?.unwrap_or(d.pitch_deg);
            if !(-89.0..=89.0).contains(&pitch) {
                return Err(ToolError::invalid(
                    "camera.pitch_deg must be between -89 and 89",
                ));
            }
            let zoom = fin(s.zoom, "zoom")?.unwrap_or(1.0);
            if !(0.1..=50.0).contains(&zoom) {
                return Err(ToolError::invalid("camera.zoom must be between 0.1 and 50"));
            }
            let distance = fin(s.distance, "distance")?;
            if distance.is_some_and(|x| x <= 0.0) {
                return Err(ToolError::invalid("camera.distance must be positive"));
            }
            fm_render::Camera {
                yaw_deg: fin(s.yaw_deg, "yaw_deg")?.unwrap_or(d.yaw_deg),
                pitch_deg: pitch,
                fov_deg: fov,
                target: s.target.map(|t| vec3(t, "camera.target")).transpose()?,
                distance,
                zoom,
            }
        }
    })
}

pub fn camera_json(cam: &fm_render::Camera, setup: &fm_render::CameraSetup) -> Value {
    json!({
        "yaw_deg": cam.yaw_deg,
        "pitch_deg": cam.pitch_deg,
        "fov_deg": setup.fov_deg,
        "target": round_vec(setup.target),
        "distance": fm_core::math::round4(setup.distance),
        "eye": round_vec(setup.eye),
        "zoom": cam.zoom,
    })
}

/// Pixel size of a perspective image: `size` on the long side, `aspect` = width / height.
pub fn camera_size(size: Option<u32>, aspect: Option<f32>) -> ToolResult<(u32, u32)> {
    let size = size.unwrap_or(768);
    if !(128..=2048).contains(&size) {
        return Err(ToolError::invalid(
            "image size must be between 128 and 2048",
        ));
    }
    let a = aspect.unwrap_or(4.0 / 3.0);
    if !(a.is_finite() && (0.25..=4.0).contains(&a)) {
        return Err(ToolError::invalid("aspect must be between 0.25 and 4"));
    }
    Ok(if a >= 1.0 {
        (size, ((size as f32 / a).round() as u32).max(16))
    } else {
        (((size as f32 * a).round() as u32).max(16), size)
    })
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
    /// Perspective camera instead of orthographic views: a preset ("three_quarter", "three_quarter_left", "three_quarter_back", "three_quarter_back_left", "low") or {"yaw_deg":35,"pitch_deg":25,"fov_deg":35,"zoom":1}. Shows the object as a reference picture would.
    #[serde(default)]
    pub camera: Option<CameraParam>,
    /// Several perspective cameras composed in one image (up to 6, three per row).
    #[serde(default)]
    pub cameras: Option<Vec<CameraParam>>,
    /// Camera renders: width / height of each image (default 4/3). cell_size is then the long side (128-2048, default 768).
    #[serde(default)]
    pub aspect: Option<f32>,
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
With maps=\"pbr\", shows materials and relief as glTF viewers do. \
Overlays: edges (default on), seams, smoothing, pivots, vertex_ids, face_ids, grid. `region` zooms into part of one view. \
`camera` (or `cameras`) renders in perspective instead, like a reference picture: use it to judge silhouettes, proportions and \
details on faces seen at an angle; compare_reference puts it next to the reference. \
Example: render {\"object\":\"house\",\"overlays\":{\"pivots\":true}}; render {\"object\":\"lamp\",\"cameras\":[\"three_quarter\",\"three_quarter_back_left\"]}",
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
    colors: FaceColors,
) -> ToolResult<fm_render::RenderOutput> {
    with_items(snap, colors, |items, pivots, bounds| {
        fm_render::render(items, pivots, bounds, opts)
    })
}

/// Shading closures and render items of a snapshot.
pub fn with_items<R>(
    snap: &SceneSnapshot,
    colors: FaceColors,
    f: impl FnOnce(&[RenderItem], &[Pivot], (Vec3, Vec3)) -> R,
) -> ToolResult<R> {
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
            match colors {
                FaceColors::Checker => Box::new(|_f, uv| checker_shade(uv)),
                FaceColors::Smoothing => Box::new(smoothing_shade(m)),
                FaceColors::Paint => paint_shade(snap, m),
            }
        })
        .collect();
    // The checker and the smoothing groups are diagrams: they stay under the plain light.
    let materials: Vec<_> = snap
        .items
        .iter()
        .map(|(_, m, _)| match colors {
            FaceColors::Paint => paint_material(snap, m),
            FaceColors::Checker | FaceColors::Smoothing => None,
        })
        .collect();
    let corners: Vec<_> = snap
        .items
        .iter()
        .zip(&materials)
        .map(|((_, m, _), lit)| lit.as_ref().and_then(|_| paint_corners(snap, m)))
        .collect();
    let items: Vec<RenderItem> = snap
        .items
        .iter()
        .zip(shades.iter().zip(&materials).zip(&corners))
        .map(
            |((name, mesh, world), ((shade, material), corners))| RenderItem {
                name: name.clone(),
                mesh,
                world: *world,
                shade: shade.as_ref(),
                material: material.as_deref(),
                corners: corners.as_deref(),
            },
        )
        .collect();
    let pivots: Vec<Pivot> = snap
        .pivots
        .iter()
        .map(|(n, w)| Pivot {
            name: n.clone(),
            world: *w,
        })
        .collect();
    Ok(f(&items, &pivots, bounds))
}

fn render_cameras(ctx: &ToolContext, p: &RenderParams) -> ToolResult<ToolOutput> {
    if p.views.is_some() || p.region.is_some() {
        return Err(ToolError::invalid(
            "camera renders do not take `views` or `region` (use camera.zoom and camera.target to look closer)",
        ));
    }
    let cams: Vec<CameraParam> = match (&p.camera, &p.cameras) {
        (Some(c), None) => vec![c.clone()],
        (None, Some(v)) if (1..=6).contains(&v.len()) => v.clone(),
        (None, Some(_)) => return Err(ToolError::invalid("cameras takes 1 to 6 cameras")),
        _ => return Err(ToolError::invalid("give `camera` or `cameras`, not both")),
    };
    let cams: Vec<fm_render::Camera> = cams.iter().map(camera_of).collect::<ToolResult<_>>()?;
    let (w, h) = camera_size(p.cell_size, p.aspect)?;
    let mut overlays = overlays_of(&p.overlays);
    overlays.grid = None;
    let opts = RenderOptions {
        overlays,
        ..Default::default()
    };
    let snap = ctx.engine.read(&p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        Ok(snapshot(o, id, false, &BTreeMap::new()))
    })?;
    let renders = with_items(&snap, face_colors(&p.overlays)?, |items, pivots, bounds| {
        cams.iter()
            .map(|c| fm_render::render_camera_canvas(items, pivots, bounds, c, w, h, &opts))
            .collect::<Vec<_>>()
    })?;
    let cap = fm_render::CAPTION_HEIGHT;
    let cols = renders.len().min(3) as u32;
    let rows = renders.len().div_ceil(3) as u32;
    let gap = 2;
    let mut out = fm_render::canvas::Canvas::new(
        cols * w + (cols + 1) * gap,
        rows * (h + cap) + (rows + 1) * gap,
        [170, 170, 170, 255],
    );
    for (i, (r, c)) in renders.iter().zip(&cams).enumerate() {
        let (cx, cy) = (i as u32 % 3, i as u32 / 3);
        let x = (gap + cx * (w + gap)) as i32;
        let y = (gap + cy * (h + cap + gap)) as i32;
        fm_render::draw_caption(&mut out, x, y, w, &fm_render::camera_caption(c, &r.setup));
        out.blit(&r.canvas, x, y + cap as i32);
    }
    let mut m = resp(&p.object, p.node.as_deref(), snap.version);
    m.insert(
        "cameras".into(),
        json!(
            renders
                .iter()
                .zip(&cams)
                .map(|(r, c)| camera_json(c, &r.setup))
                .collect::<Vec<_>>()
        ),
    );
    m.insert("image".into(), json!({ "width": out.w, "height": out.h }));
    m.insert(
        "nodes_rendered".into(),
        json!(snap.items.iter().map(|i| i.0.as_str()).collect::<Vec<_>>()),
    );
    Ok(ToolOutput::json(Value::Object(m)).with_image(format!("{}-camera", p.object), out.to_png()))
}

fn render(ctx: &ToolContext, p: RenderParams) -> ToolResult<ToolOutput> {
    if p.camera.is_some() || p.cameras.is_some() {
        return render_cameras(ctx, &p);
    }
    if p.aspect.is_some() {
        return Err(ToolError::invalid("aspect applies to camera renders only"));
    }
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
    let out = render_snapshot(&snap, &opts, face_colors(&p.overlays)?)?;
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
