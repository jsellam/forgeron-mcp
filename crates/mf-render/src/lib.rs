//! MeshForge CPU renderer (§8): orthographic views of meshes, an ID buffer,
//! overlays and labels, composed into one PNG. Output is deterministic.

pub mod canvas;
pub mod text;
pub mod uvmap;

use canvas::{Canvas, Color, PixelId, SVert, line, line_depth, pack_id, triangle, unpack_id};
use glam::{Mat3, Mat4, Vec2, Vec3};
use mf_core::{FaceId, Mesh, Topology};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// The six orthographic views (§5).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
}

impl View {
    pub const ALL: [View; 6] = [
        View::Front,
        View::Back,
        View::Left,
        View::Right,
        View::Top,
        View::Bottom,
    ];

    pub fn name(self) -> &'static str {
        match self {
            View::Front => "front",
            View::Back => "back",
            View::Left => "left",
            View::Right => "right",
            View::Top => "top",
            View::Bottom => "bottom",
        }
    }

    /// (screen right, screen up, look direction) in world space.
    pub fn basis(self) -> (Vec3, Vec3, Vec3) {
        let (f, u) = match self {
            View::Front => (-Vec3::Z, Vec3::Y),
            View::Back => (Vec3::Z, Vec3::Y),
            View::Left => (Vec3::X, Vec3::Y),
            View::Right => (-Vec3::X, Vec3::Y),
            View::Top => (-Vec3::Y, -Vec3::Z),
            View::Bottom => (Vec3::Y, Vec3::Z),
        };
        (f.cross(u), u, f)
    }

    /// World axes pointing right and up on screen, e.g. ("+X", "+Y").
    pub fn axis_labels(self) -> (&'static str, &'static str) {
        match self {
            View::Front => ("+X", "+Y"),
            View::Back => ("-X", "+Y"),
            View::Left => ("+Z", "+Y"),
            View::Right => ("-Z", "+Y"),
            View::Top => ("+X", "-Z"),
            View::Bottom => ("+X", "+Z"),
        }
    }
}

/// Per-face color lookup: `(face, uv) → color`.
pub type ShadeFn<'a> = dyn Fn(FaceId, Option<Vec2>) -> Color + Sync + 'a;

/// One mesh instance to draw.
pub struct RenderItem<'a> {
    pub name: String,
    pub mesh: &'a Mesh,
    pub world: Mat4,
    pub shade: &'a ShadeFn<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Shaded,
    /// Faces in graph-coloring colors with ID labels.
    Ids,
}

#[derive(Debug, Clone, Default)]
pub struct Overlays {
    pub edges: bool,
    pub seams: bool,
    pub pivots: bool,
    pub vertex_ids: bool,
    pub face_ids: bool,
    /// N×N labeled grid.
    pub grid: Option<u32>,
}

/// A sub-rectangle of a view, in normalized cell coordinates (x right, y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Window {
    pub const FULL: Window = Window {
        x0: 0.0,
        y0: 0.0,
        x1: 1.0,
        y1: 1.0,
    };
}

#[derive(Debug, Clone)]
pub struct RenderOptions {
    pub views: Vec<View>,
    pub cell: u32,
    pub style: Style,
    pub overlays: Overlays,
    pub min_label_area: u32,
    /// Zoom into one view instead of composing several.
    pub window: Option<(View, Window)>,
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions {
            views: View::ALL.to_vec(),
            cell: 256,
            style: Style::Shaded,
            overlays: Overlays {
                edges: true,
                ..Default::default()
            },
            min_label_area: 150,
            window: None,
        }
    }
}

/// A pivot gizmo to draw: node name and world matrix.
pub struct Pivot {
    pub name: String,
    pub world: Mat4,
}

/// Faces visible in one view.
#[derive(Debug, Clone)]
pub struct ViewInfo {
    pub view: View,
    pub px_per_m: f32,
    /// Per item: visible faces with their pixel area, largest first.
    pub visible: Vec<Vec<(FaceId, u32)>>,
}

pub struct RenderOutput {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub views: Vec<ViewInfo>,
}

/// How world space maps to a view cell.
#[derive(Debug, Clone, Copy)]
pub struct Framing {
    pub center: Vec3,
    /// Pixels per meter in the full cell.
    pub scale: f32,
    pub extent: f32,
}

impl Framing {
    pub fn new(bounds: (Vec3, Vec3), cell: u32) -> Framing {
        let (lo, hi) = bounds;
        let size = (hi - lo).max(Vec3::splat(1e-3));
        let extent = size.max_element();
        Framing {
            center: (lo + hi) * 0.5,
            scale: cell as f32 * 0.84 / extent,
            extent,
        }
    }
}

const BG: Color = [236, 236, 236, 255];
const CAPTION_H: u32 = 20;
const GAP: u32 = 2;

/// Distinct colors for face identification (graph coloring).
pub const ID_COLORS: [Color; 8] = [
    [230, 85, 75, 255],
    [70, 150, 230, 255],
    [110, 200, 90, 255],
    [245, 190, 50, 255],
    [175, 110, 220, 255],
    [60, 200, 200, 255],
    [240, 130, 190, 255],
    [150, 120, 80, 255],
];

/// Greedy graph coloring of face adjacency (faces sharing an edge differ when possible).
pub fn face_coloring(mesh: &Mesh) -> HashMap<FaceId, u8> {
    let topo = Topology::new(mesh);
    let mut out: HashMap<FaceId, u8> = HashMap::new();
    for (f, _) in mesh.faces() {
        let mut used = [0u32; 8];
        for g in topo.face_neighbors(mesh, f) {
            if let Some(&c) = out.get(&g) {
                used[c as usize] += 1;
            }
        }
        let c = (0..8)
            .find(|&c| used[c] == 0)
            .unwrap_or_else(|| (0..8).min_by_key(|&c| used[c]).unwrap());
        out.insert(f, c as u8);
    }
    out
}

struct Proj {
    right: Vec3,
    up: Vec3,
    fwd: Vec3,
    center: Vec3,
    s: f32,
    ox: f32,
    oy: f32,
    cell: f32,
}

impl Proj {
    fn new(view: View, fr: Framing, cell: u32, win: Window) -> (Proj, u32, u32) {
        let (right, up, fwd) = view.basis();
        let (ww, wh) = (win.x1 - win.x0, win.y1 - win.y0);
        let k = 1.0 / ww.max(wh);
        let (w, h) = (
            (cell as f32 * ww * k).round().max(1.0) as u32,
            (cell as f32 * wh * k).round().max(1.0) as u32,
        );
        (
            Proj {
                right,
                up,
                fwd,
                center: fr.center,
                s: fr.scale * k,
                ox: win.x0 * cell as f32 * k,
                oy: win.y0 * cell as f32 * k,
                cell: cell as f32 * k,
            },
            w,
            h,
        )
    }

    /// World point → screen (pixels) + depth.
    fn project(&self, p: Vec3) -> SVert {
        let d = p - self.center;
        SVert {
            x: self.cell * 0.5 + d.dot(self.right) * self.s - self.ox,
            y: self.cell * 0.5 - d.dot(self.up) * self.s - self.oy,
            z: d.dot(self.fwd),
        }
    }

    /// Full-cell normalized coordinate → screen pixel.
    fn cell_to_screen(&self, u: f32, v: f32) -> (f32, f32) {
        (u * self.cell - self.ox, v * self.cell - self.oy)
    }
}

/// Render one view into a canvas. Returns the canvas and per-item visible faces.
fn render_view(
    items: &[RenderItem],
    pivots: &[Pivot],
    fr: Framing,
    view: View,
    cell: u32,
    win: Window,
    opts: &RenderOptions,
) -> (Canvas, ViewInfo) {
    let (pj, w, h) = Proj::new(view, fr, cell, win);
    let mut cv = Canvas::new(w, h, BG);
    let light = (pj.right * 0.3 + pj.up * 0.8 - pj.fwd * 0.55).normalize();
    for (ii, it) in items.iter().enumerate() {
        let normals = mf_core::normals::corner_normals(it.mesh);
        let nm = Mat3::from_mat4(it.world).inverse().transpose();
        let mirrored = Mat3::from_mat4(it.world).determinant() < 0.0;
        let ids_style = opts.style == Style::Ids;
        for (fid, f) in it.mesh.faces() {
            let pts: Vec<Vec3> = it
                .mesh
                .face_points(f)
                .iter()
                .map(|&p| it.world.transform_point3(p))
                .collect();
            let mut fnrm = mf_core::mesh::newell(&pts).normalize_or_zero();
            if mirrored {
                fnrm = -fnrm;
            }
            let back = fnrm.dot(pj.fwd) > 1e-4;
            let cn: Vec<Vec3> = normals[&fid]
                .iter()
                .map(|n| (nm * *n).normalize_or_zero())
                .collect();
            let sv: Vec<SVert> = pts.iter().map(|&p| pj.project(p)).collect();
            let local_pts = it.mesh.face_points(f);
            let id = pack_id(ii, fid);
            for t in mf_core::triangulate::triangulate(&local_pts) {
                let tri = [sv[t[0]], sv[t[1]], sv[t[2]]];
                let uvs = f.uvs.as_ref().map(|u| [u[t[0]], u[t[1]], u[t[2]]]);
                let ns = [cn[t[0]], cn[t[1]], cn[t[2]]];
                let smooth = f.smooth;
                triangle(&mut cv, tri, id, |_, _, b| {
                    let mut n = if smooth {
                        (ns[0] * b[0] + ns[1] * b[1] + ns[2] * b[2]).normalize_or_zero()
                    } else {
                        fnrm
                    };
                    if back {
                        n = -n;
                    }
                    let lam = n.dot(light).max(0.0);
                    // In ID style the color is a grey intensity, tinted after
                    // the screen-space coloring pass below.
                    let (base, intensity) = if ids_style {
                        ([255, 255, 255, 255], 0.8 + 0.2 * lam)
                    } else {
                        let uv = uvs.map(|u| u[0] * b[0] + u[1] * b[1] + u[2] * b[2]);
                        ((it.shade)(fid, uv), 0.38 + 0.62 * lam)
                    };
                    let mut c = [0u8; 4];
                    for k in 0..3 {
                        let mut v = base[k] as f32 * intensity;
                        if back {
                            // Back faces (flipped normals) are tinted red.
                            v = v * 0.45 + [200.0, 30.0, 30.0][k] * 0.55;
                        }
                        c[k] = v.round().clamp(0.0, 255.0) as u8;
                    }
                    c[3] = 255;
                    Some(c)
                });
            }
        }
    }
    // Visible faces from the ID buffer.
    let mut acc: BTreeMap<PixelId, (u32, f64, f64)> = BTreeMap::new();
    for y in 0..h {
        for x in 0..w {
            let id = cv.ids[(y * w + x) as usize];
            if id != 0 {
                let e = acc.entry(id).or_insert((0, 0.0, 0.0));
                e.0 += 1;
                e.1 += x as f64;
                e.2 += y as f64;
            }
        }
    }
    let mut visible = vec![Vec::new(); items.len()];
    for (&id, &(n, _, _)) in &acc {
        if let Some((ii, f)) = unpack_id(id) {
            visible[ii].push((f, n));
        }
    }
    for v in visible.iter_mut() {
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    }
    if opts.style == Style::Ids {
        color_ids(&mut cv, &acc);
    }
    // Overlays: edges.
    let bias = fr.extent * 0.004;
    if opts.overlays.edges || opts.style == Style::Ids || opts.overlays.seams {
        for it in items {
            for (_, e) in it.mesh.edges() {
                let (a, b) = (
                    it.mesh.vertex(e.v[0]).unwrap(),
                    it.mesh.vertex(e.v[1]).unwrap(),
                );
                let (sa, sb) = (
                    pj.project(it.world.transform_point3(a)),
                    pj.project(it.world.transform_point3(b)),
                );
                if opts.overlays.seams && e.seam {
                    line_depth(&mut cv, sa, sb, bias, [235, 20, 20, 255], 2);
                } else if opts.overlays.seams && e.sharp {
                    line_depth(&mut cv, sa, sb, bias, [0, 160, 220, 255], 2);
                } else if opts.overlays.edges || opts.style == Style::Ids {
                    line_depth(&mut cv, sa, sb, bias, [25, 25, 25, 255], 1);
                }
            }
        }
    }
    // Grid.
    if let Some(n) = opts.overlays.grid {
        let n = n.clamp(1, 26);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let (x0, y0) = pj.cell_to_screen(t, 0.0);
            let (x1, y1) = pj.cell_to_screen(t, 1.0);
            line(&mut cv, x0, y0, x1, y1, [40, 90, 200, 255], 1);
            let (x0, y0) = pj.cell_to_screen(0.0, t);
            let (x1, y1) = pj.cell_to_screen(1.0, t);
            line(&mut cv, x0, y0, x1, y1, [40, 90, 200, 255], 1);
        }
        for i in 0..n {
            let t = (i as f32 + 0.5) / n as f32;
            let (cx, _) = pj.cell_to_screen(t, 0.0);
            let col = ((b'A' + i as u8) as char).to_string();
            text::label_centered(
                &mut cv,
                cx as i32,
                8,
                &col,
                11.0,
                [255, 255, 255, 255],
                [40, 90, 200, 255],
            );
            let (_, cy) = pj.cell_to_screen(0.0, t);
            text::label_centered(
                &mut cv,
                9,
                cy as i32,
                &(i + 1).to_string(),
                11.0,
                [255, 255, 255, 255],
                [40, 90, 200, 255],
            );
        }
    }
    // Face labels.
    let mut placed: Vec<(i32, i32, i32, i32)> = Vec::new();
    if opts.style == Style::Ids || opts.overlays.face_ids {
        let mut cands: Vec<(u32, PixelId, f64, f64)> = acc
            .iter()
            .filter(|(_, v)| v.0 >= opts.min_label_area)
            .map(|(&id, &(n, sx, sy))| (n, id, sx / n as f64, sy / n as f64))
            .collect();
        cands.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        // Nearest pixel of each face to its visible centroid (always on the face), in one pass.
        let centroid: HashMap<PixelId, (f64, f64)> = cands
            .iter()
            .map(|&(_, id, cx, cy)| (id, (cx, cy)))
            .collect();
        let mut nearest: HashMap<PixelId, (f64, i32, i32)> = HashMap::new();
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let id = cv.ids[(y as u32 * w + x as u32) as usize];
                if let Some(&(cx, cy)) = centroid.get(&id) {
                    let d = (x as f64 - cx).powi(2) + (y as f64 - cy).powi(2);
                    let e = nearest.entry(id).or_insert((f64::INFINITY, 0, 0));
                    if d < e.0 {
                        *e = (d, x, y);
                    }
                }
            }
        }
        let prefix = items.iter().filter(|i| i.mesh.face_count() > 0).count() > 1;
        for (_, id, _, _) in cands {
            let best = nearest[&id];
            let (item, f) = unpack_id(id).unwrap();
            let txt = if prefix {
                format!("{}:{f}", items[item].name)
            } else {
                f.to_string()
            };
            let (tw, th) = text::measure(&txt, 11.0);
            let r = (
                best.1 - tw / 2 - 2,
                best.2 - th / 2 - 1,
                best.1 + tw / 2 + 2,
                best.2 + th / 2 + 1,
            );
            if placed
                .iter()
                .any(|p| r.0 < p.2 && r.2 > p.0 && r.1 < p.3 && r.3 > p.1)
            {
                continue;
            }
            placed.push(r);
            text::label_centered(
                &mut cv,
                best.1,
                best.2,
                &txt,
                11.0,
                [255, 255, 255, 255],
                [20, 20, 20, 255],
            );
        }
    }
    // Vertex labels.
    if opts.overlays.vertex_ids {
        let prefix = items.iter().filter(|i| i.mesh.vertex_count() > 0).count() > 1;
        for it in items {
            for (v, p) in it.mesh.vertices() {
                let s = pj.project(it.world.transform_point3(p));
                let (x, y) = (s.x.floor() as i32, s.y.floor() as i32);
                // Visible if some covered neighbour pixel is not in front of the vertex.
                // Empty neighbours do not count, so vertices behind a silhouette stay hidden.
                let (mut vis, mut covered, mut inside) = (false, false, false);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if let Some(i) = cv.idx(x + dx, y + dy) {
                            inside = true;
                            if cv.depth[i].is_finite() {
                                covered = true;
                                vis |= s.z <= cv.depth[i] + bias;
                            }
                        }
                    }
                }
                if !inside || (covered && !vis) {
                    continue;
                }
                cv.fill_rect(x - 1, y - 1, x + 2, y + 2, [20, 20, 20, 255]);
                let txt = if prefix {
                    format!("{}:{v}", it.name)
                } else {
                    v.to_string()
                };
                // Try a few positions around the vertex; skip the label if all overlap.
                let (tw, th) = text::measure(&txt, 10.0);
                let (lw, lh) = (tw + 4, th + 2);
                let spots = [(3, -lh - 1), (3, 2), (-lw - 3, -lh - 1), (-lw - 3, 2)];
                for (dx, dy) in spots {
                    let r = (x + dx, y + dy, x + dx + lw, y + dy + lh);
                    if r.0 < 0 || r.1 < 0 || r.2 > w as i32 || r.3 > h as i32 {
                        continue;
                    }
                    if placed
                        .iter()
                        .any(|p| r.0 < p.2 && r.2 > p.0 && r.1 < p.3 && r.3 > p.1)
                    {
                        continue;
                    }
                    placed.push(r);
                    text::label_at(
                        &mut cv,
                        r.0,
                        r.1,
                        &txt,
                        10.0,
                        [0, 0, 0, 255],
                        [255, 225, 80, 255],
                    );
                    break;
                }
            }
        }
    }
    // Pivots.
    if opts.overlays.pivots {
        let len = fr.extent * 0.15;
        for pv in pivots {
            let (_, rot, t) = pv.world.to_scale_rotation_translation();
            let o = pj.project(t);
            for (axis, c) in [
                (Vec3::X, [220, 30, 30, 255]),
                (Vec3::Y, [30, 170, 30, 255]),
                (Vec3::Z, [40, 70, 230, 255]),
            ] {
                let e = pj.project(t + rot * axis * len);
                line(&mut cv, o.x, o.y, e.x, e.y, c, 2);
            }
            cv.fill_rect(
                o.x as i32 - 2,
                o.y as i32 - 2,
                o.x as i32 + 3,
                o.y as i32 + 3,
                [0, 0, 0, 255],
            );
            if pivots.len() <= 16 {
                text::label_at(
                    &mut cv,
                    o.x as i32 + 4,
                    o.y as i32 + 3,
                    &pv.name,
                    10.0,
                    [255, 255, 255, 255],
                    [60, 60, 60, 255],
                );
            }
        }
    }
    (
        cv,
        ViewInfo {
            view,
            px_per_m: pj.s,
            visible,
        },
    )
}

/// Tint an ID-style canvas: faces that touch on screen get different colors
/// (greedy coloring of screen adjacency, largest faces first).
fn color_ids(cv: &mut Canvas, acc: &BTreeMap<PixelId, (u32, f64, f64)>) {
    let (w, h) = (cv.w as i32, cv.h as i32);
    let mut adj: HashMap<PixelId, std::collections::BTreeSet<PixelId>> = HashMap::new();
    for y in 0..h {
        for x in 0..w {
            let a = cv.ids[(y * w + x) as usize];
            if a == 0 {
                continue;
            }
            for (dx, dy) in [(1, 0), (0, 1), (2, 0), (0, 2)] {
                if x + dx < w && y + dy < h {
                    let b = cv.ids[((y + dy) * w + x + dx) as usize];
                    if b != 0 && b != a {
                        adj.entry(a).or_default().insert(b);
                        adj.entry(b).or_default().insert(a);
                    }
                }
            }
        }
    }
    let mut order: Vec<(u32, PixelId)> = acc.iter().map(|(&id, v)| (v.0, id)).collect();
    order.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut color: HashMap<PixelId, usize> = HashMap::new();
    for (_, id) in order {
        let mut used = [0u32; 8];
        if let Some(ns) = adj.get(&id) {
            for n in ns {
                if let Some(&c) = color.get(n) {
                    used[c] += 1;
                }
            }
        }
        let c = (0..8)
            .find(|&c| used[c] == 0)
            .unwrap_or_else(|| (0..8).min_by_key(|&c| used[c]).unwrap());
        color.insert(id, c);
    }
    for i in 0..cv.color.len() {
        if let Some(&c) = color.get(&cv.ids[i]) {
            let g = cv.color[i];
            let base = ID_COLORS[c];
            for k in 0..3 {
                // g[k] holds the lit intensity (white * light), possibly red-tinted for back faces.
                cv.color[i][k] = ((base[k] as u32 * g[k] as u32) / 255) as u8;
            }
        }
    }
}

/// Draw a caption, shrinking the font (then dropping spaces) until it fits `width`.
fn caption(out: &mut Canvas, x: i32, y: i32, width: u32, text: &str) {
    let mut t = text.to_string();
    for pass in 0..2 {
        let mut size = 12.0;
        while size >= 9.0 {
            if text::measure(&t, size).0 + 8 <= width as i32 {
                text::draw(out, x + 4, y + 2, &t, size, [255, 255, 255, 255]);
                return;
            }
            size -= 0.5;
        }
        if pass == 0 {
            t = t.replace("  ", " ").replace(" = ", "=");
        }
    }
    text::draw(out, x + 4, y + 2, &t, 9.0, [255, 255, 255, 255]);
}

/// Render views of the items and compose them into one PNG.
pub fn render(
    items: &[RenderItem],
    pivots: &[Pivot],
    bounds: (Vec3, Vec3),
    opts: &RenderOptions,
) -> RenderOutput {
    let cell = opts.cell.clamp(64, 2048);
    let fr = Framing::new(bounds, cell);
    if let Some((view, win)) = opts.window {
        let (cv, info) = render_view(items, pivots, fr, view, cell, win, opts);
        let mut out = Canvas::new(cv.w, cv.h + CAPTION_H, [50, 50, 50, 255]);
        out.blit(&cv, 0, CAPTION_H as i32);
        let (r, u) = view.axis_labels();
        let cap = format!(
            "{} (zoom)  {r}→ {u}↑  1 m = {:.0} px",
            view.name(),
            info.px_per_m
        );
        caption(&mut out, 0, 0, cv.w, &cap);
        return RenderOutput {
            png: out.to_png(),
            width: out.w,
            height: out.h,
            views: vec![info],
        };
    }
    let views = if opts.views.is_empty() {
        View::ALL.to_vec()
    } else {
        opts.views.clone()
    };
    let results: Vec<(Canvas, ViewInfo)> = views
        .par_iter()
        .map(|&v| render_view(items, pivots, fr, v, cell, Window::FULL, opts))
        .collect();
    let cols = views.len().min(3) as u32;
    let rows = views.len().div_ceil(3) as u32;
    let (w, h) = (
        cols * cell + (cols + 1) * GAP,
        rows * (cell + CAPTION_H) + (rows + 1) * GAP,
    );
    let mut out = Canvas::new(w, h, [170, 170, 170, 255]);
    for (i, (cv, info)) in results.iter().enumerate() {
        let (c, r) = (i as u32 % 3, i as u32 / 3);
        let x = (GAP + c * (cell + GAP)) as i32;
        let y = (GAP + r * (cell + CAPTION_H + GAP)) as i32;
        out.fill_rect(
            x,
            y,
            x + cell as i32,
            y + CAPTION_H as i32,
            [50, 50, 50, 255],
        );
        let (rl, ul) = info.view.axis_labels();
        let cap = format!(
            "{}  {rl}→ {ul}↑  1 m = {:.0} px",
            info.view.name(),
            info.px_per_m
        );
        caption(&mut out, x, y, cell, &cap);
        out.blit(cv, x, y + CAPTION_H as i32);
    }
    RenderOutput {
        png: out.to_png(),
        width: w,
        height: h,
        views: results.into_iter().map(|(_, i)| i).collect(),
    }
}

/// ID buffer of one view (for picking): returns (ids, width, height).
pub fn view_ids(
    items: &[RenderItem],
    bounds: (Vec3, Vec3),
    view: View,
    cell: u32,
    win: Window,
) -> (Vec<PixelId>, u32, u32) {
    let fr = Framing::new(bounds, cell);
    let opts = RenderOptions {
        overlays: Overlays::default(),
        ..Default::default()
    };
    let (cv, _) = render_view(items, &[], fr, view, cell, win, &opts);
    (cv.ids, cv.w, cv.h)
}

pub use canvas::unpack_id as decode_id;

#[cfg(test)]
mod tests {
    use super::*;
    use mf_core::primitives::create_box;

    #[test]
    fn renders_box_deterministically() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0, 2.0, 1.0], [1, 1, 1]).unwrap();
        let shade = |_f: FaceId, _uv: Option<Vec2>| [200, 200, 200, 255];
        let items = [RenderItem {
            name: "box".into(),
            mesh: &m,
            world: Mat4::IDENTITY,
            shade: &shade,
        }];
        let b = m.bounds().unwrap();
        let o1 = render(&items, &[], b, &RenderOptions::default());
        let o2 = render(&items, &[], b, &RenderOptions::default());
        assert_eq!(o1.png, o2.png);
        assert_eq!(o1.views.len(), 6);
        // the front view sees exactly the front face
        assert_eq!(o1.views[0].visible[0].len(), 1);
        // the top view sees the top face
        let top = &o1.views[4].visible[0];
        assert_eq!(top.len(), 1);
        let f = m.face(top[0].0).unwrap();
        assert!(m.face_normal(f).y > 0.9);
    }
}
