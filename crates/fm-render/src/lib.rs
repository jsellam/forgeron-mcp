//! Forgeron MCP CPU renderer (§8): orthographic views of meshes, an ID buffer,
//! overlays and labels, composed into one PNG. Output is deterministic.

pub mod canvas;
pub mod fit;
pub mod image;
pub mod pbr;
pub mod text;
pub mod uvmap;

use canvas::{Canvas, Color, PixelId, SVert, line, line_depth, pack_id, triangle, unpack_id};
use fm_core::{FaceId, Mesh, Topology, TriCorner};
use glam::{Mat3, Mat4, Vec2, Vec3};
pub use pbr::{MaterialFn, MaterialSample};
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
    /// Lights the front faces with their material, in the shaded style. With `None` they show
    /// the color of `shade` under a plain matte light, as back faces always do.
    pub material: Option<&'a MaterialFn<'a>>,
    /// For a material with a normal map: the corners of all the triangles of the mesh, from
    /// [`fm_core::triangle_corners`] with the UVs and tangents of the exported file. They are
    /// found by their place in the list, so none may be missing.
    pub corners: Option<&'a [TriCorner]>,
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

/// See [`Proj::to_eye`].
const EYE_EXTENTS: f32 = 2.5;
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
    persp: Option<Persp>,
}

/// Perspective part of a projection.
#[derive(Debug, Clone, Copy)]
struct Persp {
    eye: Vec3,
    /// Focal length in pixels.
    focal: f32,
    cx: f32,
    cy: f32,
    near: f32,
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
                persp: None,
            },
            w,
            h,
        )
    }

    /// Perspective projection of a camera into a `w × h` image.
    fn camera(cam: &CameraSetup, w: u32, h: u32) -> Proj {
        let focal = h as f32 * 0.5 / (cam.fov_deg.to_radians() * 0.5).tan();
        Proj {
            right: cam.right,
            up: cam.up,
            fwd: cam.fwd,
            center: cam.target,
            // pixels per meter at the target's distance
            s: focal / cam.distance,
            ox: 0.0,
            oy: 0.0,
            cell: w.max(h) as f32,
            persp: Some(Persp {
                eye: cam.eye,
                focal,
                cx: w as f32 * 0.5,
                cy: h as f32 * 0.5,
                near: cam.distance * 0.01,
            }),
        }
    }

    /// World point → screen (pixels) + depth.
    fn project(&self, p: Vec3) -> SVert {
        if let Some(ps) = self.persp {
            let d = p - ps.eye;
            let z = d.dot(self.fwd);
            let zz = z.max(ps.near * 0.5);
            return SVert {
                x: ps.cx + d.dot(self.right) / zz * ps.focal,
                y: ps.cy - d.dot(self.up) / zz * ps.focal,
                z,
                w: zz,
            };
        }
        let d = p - self.center;
        SVert {
            x: self.cell * 0.5 + d.dot(self.right) * self.s - self.ox,
            y: self.cell * 0.5 - d.dot(self.up) * self.s - self.oy,
            z: d.dot(self.fwd),
            w: 1.0,
        }
    }

    /// Direction from the eye toward `p`.
    fn view_dir(&self, p: Vec3) -> Vec3 {
        match self.persp {
            Some(ps) => (p - ps.eye).normalize_or(self.fwd),
            None => self.fwd,
        }
    }

    /// Direction from `p` toward the eye, for reflections. A view without perspective is lit
    /// as if seen from some `extent`s away: from infinity, a flat face would reflect a
    /// single point of the environment, and metal would look like paint.
    fn to_eye(&self, p: Vec3, extent: f32) -> Vec3 {
        match self.persp {
            Some(_) => -self.view_dir(p),
            None => (self.center - self.fwd * (EYE_EXTENTS * extent) - p).normalize_or(-self.fwd),
        }
    }

    /// Whether a projected point is in front of the near plane.
    fn visible_depth(&self, v: &SVert) -> bool {
        self.persp.is_none_or(|ps| v.z >= ps.near)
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
    let (cv, visible) = draw(items, pivots, &pj, w, h, fr.extent, opts);
    (
        cv,
        ViewInfo {
            view,
            px_per_m: pj.s,
            visible,
        },
    )
}

/// Draw items with a projection. Returns the canvas and per-item visible faces.
fn draw(
    items: &[RenderItem],
    pivots: &[Pivot],
    pj: &Proj,
    w: u32,
    h: u32,
    extent: f32,
    opts: &RenderOptions,
) -> (Canvas, Vec<Vec<(FaceId, u32)>>) {
    let mut cv = Canvas::new(w, h, BG);
    let light = (pj.right * 0.3 + pj.up * 0.8 - pj.fwd * 0.55).normalize();
    for (ii, it) in items.iter().enumerate() {
        let normals = fm_core::normals::corner_normals(it.mesh);
        let nm = Mat3::from_mat4(it.world).inverse().transpose();
        let mirrored = Mat3::from_mat4(it.world).determinant() < 0.0;
        let ids_style = opts.style == Style::Ids;
        // The corners of the triangles still to draw, in the order of `triangle_corners`.
        let mut corners = it.corners.map(|c| c.chunks_exact(3));
        for (fid, f) in it.mesh.faces() {
            let pts: Vec<Vec3> = it
                .mesh
                .face_points(f)
                .iter()
                .map(|&p| it.world.transform_point3(p))
                .collect();
            let mut fnrm = fm_core::mesh::newell(&pts).normalize_or_zero();
            if mirrored {
                fnrm = -fnrm;
            }
            let centroid = pts.iter().copied().sum::<Vec3>() / pts.len().max(1) as f32;
            let back = fnrm.dot(pj.view_dir(centroid)) > 1e-4;
            // ID colors say nothing of the material, and back faces are a warning.
            let material = it.material.filter(|_| !back && !ids_style);
            let cn: Vec<Vec3> = normals[&fid]
                .iter()
                .map(|n| (nm * *n).normalize_or_zero())
                .collect();
            let sv: Vec<SVert> = pts.iter().map(|&p| pj.project(p)).collect();
            let local_pts = it.mesh.face_points(f);
            let id = pack_id(ii, fid);
            for t in fm_core::triangulate::triangulate(&local_pts) {
                let corners = corners.as_mut().and_then(Iterator::next);
                let tri = [sv[t[0]], sv[t[1]], sv[t[2]]];
                if !tri.iter().all(|v| pj.visible_depth(v)) {
                    continue; // crosses the near plane
                }
                let uvs = f.uvs.as_ref().map(|u| [u[t[0]], u[t[1]], u[t[2]]]);
                let ns = [cn[t[0]], cn[t[1]], cn[t[2]]];
                let ps = [pts[t[0]], pts[t[1]], pts[t[2]]];
                let smooth = f.smooth;
                let tangents = corners
                    .filter(|_| material.is_some())
                    .map(|c| pbr::Tangents::new(c, Mat3::from_mat4(it.world), nm));
                triangle(&mut cv, tri, id, |_, _, b| {
                    let mut n = if smooth {
                        (ns[0] * b[0] + ns[1] * b[1] + ns[2] * b[2]).normalize_or_zero()
                    } else {
                        fnrm
                    };
                    if back {
                        n = -n;
                    }
                    let uv = || uvs.map(|u| u[0] * b[0] + u[1] * b[1] + u[2] * b[2]);
                    if let Some(material) = material {
                        let p = ps[0] * b[0] + ps[1] * b[1] + ps[2] * b[2];
                        let m = material(fid, uv(), tangents.as_ref().map(|t| t.at(b)));
                        let [r, g, b] = pbr::shade(&m, n, pj.to_eye(p, extent), light);
                        return Some([r, g, b, 255]);
                    }
                    let lam = n.dot(light).max(0.0);
                    // In ID style the color is a grey intensity, tinted after
                    // the screen-space coloring pass below.
                    let (base, intensity) = if ids_style {
                        ([255, 255, 255, 255], 0.8 + 0.2 * lam)
                    } else {
                        ((it.shade)(fid, uv()), 0.38 + 0.62 * lam)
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
    let bias = extent * 0.004;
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
                if !(pj.visible_depth(&sa) && pj.visible_depth(&sb)) {
                    continue;
                }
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
    if let Some(n) = opts.overlays.grid.filter(|_| pj.persp.is_none()) {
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
        let len = extent * 0.15;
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
    (cv, visible)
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

/// A perspective camera orbiting a target (§ reference fidelity).
///
/// Yaw 0 looks from +Z (like the front view), 90 from +X (the right view),
/// -90 from -X; pitch > 0 looks from above.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    /// Vertical field of view in degrees.
    pub fov_deg: f32,
    /// Point looked at (default: center of the bounds).
    pub target: Option<Vec3>,
    /// Distance from the target (default: the closest that frames everything).
    pub distance: Option<f32>,
    /// Divides the distance (2 = twice as close).
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            yaw_deg: 35.0,
            pitch_deg: 25.0,
            fov_deg: 35.0,
            target: None,
            distance: None,
            zoom: 1.0,
        }
    }
}

/// A camera resolved for an image size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraSetup {
    pub eye: Vec3,
    pub target: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub fwd: Vec3,
    pub distance: f32,
    pub fov_deg: f32,
}

/// Resolve a camera for a `w × h` image showing `points` (world space).
pub fn camera_setup(
    cam: &Camera,
    points: &[Vec3],
    bounds: (Vec3, Vec3),
    w: u32,
    h: u32,
) -> CameraSetup {
    let (yaw, pitch) = (
        cam.yaw_deg.to_radians(),
        cam.pitch_deg.clamp(-89.0, 89.0).to_radians(),
    );
    let fov = cam.fov_deg.clamp(5.0, 120.0);
    let dir = Vec3::new(
        yaw.sin() * pitch.cos(),
        pitch.sin(),
        yaw.cos() * pitch.cos(),
    );
    let fwd = -dir;
    let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
    let up = right.cross(fwd).normalize();
    let target = cam.target.unwrap_or((bounds.0 + bounds.1) * 0.5);
    let distance = cam.distance.unwrap_or_else(|| {
        // The closest distance at which every point fits with an 8% margin.
        let tan_v = (fov.to_radians() * 0.5).tan() * 0.92;
        let tan_h = tan_v * w as f32 / h as f32;
        let radius = points
            .iter()
            .map(|p| p.distance(target))
            .fold(1e-3, f32::max);
        let mut d = radius * 1.05;
        for p in points {
            let o = *p - target;
            let z = o.dot(fwd);
            d = d
                .max(o.dot(right).abs() / tan_h - z)
                .max(o.dot(up).abs() / tan_v - z);
        }
        d
    }) / cam.zoom.max(0.05);
    CameraSetup {
        eye: target + dir * distance,
        target,
        right,
        up,
        fwd,
        distance,
        fov_deg: fov,
    }
}

/// A perspective render.
pub struct CameraRender {
    pub canvas: Canvas,
    pub setup: CameraSetup,
    /// Per item: visible faces with their pixel area, largest first.
    pub visible: Vec<Vec<(FaceId, u32)>>,
}

/// Render items through a perspective camera into a `w × h` canvas (no caption).
pub fn render_camera_canvas(
    items: &[RenderItem],
    pivots: &[Pivot],
    bounds: (Vec3, Vec3),
    cam: &Camera,
    w: u32,
    h: u32,
    opts: &RenderOptions,
) -> CameraRender {
    let (w, h) = (w.clamp(16, 4096), h.clamp(16, 4096));
    let points: Vec<Vec3> = items
        .iter()
        .flat_map(|it| {
            it.mesh
                .vertices()
                .map(|(_, p)| it.world.transform_point3(p))
        })
        .collect();
    let setup = camera_setup(cam, &points, bounds, w, h);
    let pj = Proj::camera(&setup, w, h);
    let extent = (bounds.1 - bounds.0).max_element().max(1e-3);
    let (canvas, visible) = draw(items, pivots, &pj, w, h, extent, opts);
    CameraRender {
        canvas,
        setup,
        visible,
    }
}

/// Caption text for a camera render.
pub fn camera_caption(cam: &Camera, setup: &CameraSetup) -> String {
    format!(
        "camera  yaw {:.0}°  pitch {:.0}°  fov {:.0}°  distance {:.2} m",
        cam.yaw_deg, cam.pitch_deg, setup.fov_deg, setup.distance
    )
}

/// A captioned perspective render as PNG.
pub struct CameraOutput {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub setup: CameraSetup,
    pub visible: Vec<Vec<(FaceId, u32)>>,
}

pub fn render_camera(
    items: &[RenderItem],
    pivots: &[Pivot],
    bounds: (Vec3, Vec3),
    cam: &Camera,
    w: u32,
    h: u32,
    opts: &RenderOptions,
) -> CameraOutput {
    let r = render_camera_canvas(items, pivots, bounds, cam, w, h, opts);
    let mut out = Canvas::new(r.canvas.w, r.canvas.h + CAPTION_H, [50, 50, 50, 255]);
    out.blit(&r.canvas, 0, CAPTION_H as i32);
    caption(&mut out, 0, 0, r.canvas.w, &camera_caption(cam, &r.setup));
    CameraOutput {
        png: out.to_png(),
        width: out.w,
        height: out.h,
        setup: r.setup,
        visible: r.visible,
    }
}

/// Draw a caption bar (used by composed images).
pub fn draw_caption(out: &mut Canvas, x: i32, y: i32, width: u32, text: &str) {
    out.fill_rect(
        x,
        y,
        x + width as i32,
        y + CAPTION_H as i32,
        [50, 50, 50, 255],
    );
    caption(out, x, y, width, text);
}

pub const CAPTION_HEIGHT: u32 = CAPTION_H;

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
    use fm_core::primitives::create_box;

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
            material: None,
            corners: None,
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

    #[test]
    fn camera_sees_three_sides_and_frames_the_object() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 2.0], [1, 1, 1]).unwrap();
        let shade = |_f: FaceId, _uv: Option<Vec2>| [200, 200, 200, 255];
        let items = [RenderItem {
            name: "box".into(),
            mesh: &m,
            world: Mat4::IDENTITY,
            shade: &shade,
            material: None,
            corners: None,
        }];
        let b = m.bounds().unwrap();
        let opts = RenderOptions::default();
        let r = render_camera_canvas(&items, &[], b, &Camera::default(), 320, 240, &opts);
        // yaw 35, pitch 25: front (+Z), right (+X) and top faces are visible
        let normals: Vec<Vec3> = r.visible[0]
            .iter()
            .map(|(f, _)| m.face_normal(m.face(*f).unwrap()))
            .collect();
        assert_eq!(normals.len(), 3, "{normals:?}");
        for n in [Vec3::X, Vec3::Y, Vec3::Z] {
            assert!(normals.iter().any(|x| x.dot(n) > 0.99), "missing {n}");
        }
        // framed: object pixels touch neither border but fill a good part of the image
        let (mut lo, mut hi) = ((u32::MAX, u32::MAX), (0, 0));
        for y in 0..r.canvas.h {
            for x in 0..r.canvas.w {
                if r.canvas.ids[(y * r.canvas.w + x) as usize] != 0 {
                    lo = (lo.0.min(x), lo.1.min(y));
                    hi = (hi.0.max(x), hi.1.max(y));
                }
            }
        }
        assert!(
            lo.0 > 0 && lo.1 > 0 && hi.0 < 319 && hi.1 < 239,
            "{lo:?} {hi:?}"
        );
        assert!(hi.0 - lo.0 > 200 || hi.1 - lo.1 > 170, "{lo:?} {hi:?}");
        // yaw 90 looks from +X: like the right view
        let cam = Camera {
            yaw_deg: 90.0,
            pitch_deg: 0.0,
            ..Default::default()
        };
        let r = render_camera_canvas(&items, &[], b, &cam, 200, 200, &opts);
        assert_eq!(r.visible[0].len(), 1);
        let f = m.face(r.visible[0][0].0).unwrap();
        assert!(m.face_normal(f).x > 0.99);
        assert!((r.setup.right - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-5);
    }

    fn metal(_f: FaceId, _uv: Option<Vec2>, _space: Option<Mat3>) -> MaterialSample {
        MaterialSample {
            base: [200, 200, 200, 255],
            metallic: 1.0,
            roughness: 0.3,
            occlusion: 1.0,
            emissive: Vec3::ZERO,
            normal: None,
        }
    }

    #[test]
    fn a_material_lights_only_the_front_faces_of_shaded_views() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 1.0], [1, 1, 1]).unwrap();
        let mut flipped = m.clone();
        let all = flipped.face_ids().into_iter().collect();
        fm_core::ops::flip_normals(&mut flipped, &all).unwrap();
        let shade = |_f: FaceId, _uv: Option<Vec2>| [200, 200, 200, 255];
        let views = |mesh: &Mesh, material: Option<&MaterialFn>, style: Style| {
            let item = RenderItem {
                name: "box".into(),
                mesh,
                world: Mat4::IDENTITY,
                shade: &shade,
                material,
                corners: None,
            };
            let opts = RenderOptions {
                cell: 64,
                style,
                ..Default::default()
            };
            render(&[item], &[], m.bounds().unwrap(), &opts).png
        };
        let same = |mesh, style| views(mesh, Some(&metal), style) == views(mesh, None, style);
        assert!(!same(&m, Style::Shaded));
        assert!(same(&m, Style::Ids));
        assert!(same(&flipped, Style::Shaded));
    }

    /// Flat polygons facing +Z, side by side along X: a square, one that is deleted, a pentagon
    /// without UVs and a triangle.
    fn row_of_faces() -> Mesh {
        let mut mesh = Mesh::new();
        let mut face = |x: f32, sides: usize, with_uvs: bool| {
            let turn = std::f32::consts::TAU / sides as f32;
            let at = (0..sides).map(|i| Vec2::from_angle(i as f32 * turn));
            let at: Vec<Vec2> = at.collect();
            let verts = at
                .iter()
                .map(|p| mesh.add_vertex(Vec3::new(x + p.x, p.y, 0.0)));
            let verts = verts.collect();
            mesh.add_face(fm_core::Face {
                verts,
                uvs: with_uvs.then(|| at.iter().map(|p| *p * 0.1 + 0.5).collect()),
                smooth: false,
                paint: None,
            })
            .unwrap()
        };
        face(0.0, 4, true);
        let deleted = face(2.5, 4, true);
        face(5.0, 5, false);
        face(7.5, 3, true);
        mesh.remove_face(deleted).unwrap();
        mesh
    }

    #[test]
    fn each_triangle_is_drawn_with_its_own_corners() {
        let mesh = row_of_faces();
        let stored = |_: FaceId, _: usize, uv: Option<Vec2>| uv;
        let mut corners = fm_core::triangle_corners(&mesh, &stored, true);
        // Turn the tangent of each triangle by its number, to tell which one a pixel got.
        const STEP: f32 = 0.3;
        for (i, tri) in corners.chunks_mut(3).enumerate() {
            let t = Vec2::from_angle(i as f32 * STEP);
            tri.iter_mut()
                .for_each(|c| c.tangent = t.extend(0.0).extend(1.0));
        }
        // It glows with 30 times that number, plus 20.
        let glow = |i: usize| (20 + 30 * i) as u8;
        let material = |_: FaceId, _: Option<Vec2>, space: Option<Mat3>| {
            let t = space.expect("corners were given").x_axis;
            let i = (t.y.atan2(t.x) / STEP).round() as usize;
            MaterialSample {
                base: [0, 0, 0, 255],
                metallic: 0.0,
                roughness: 1.0,
                emissive: Vec3::splat(pbr::linear(glow(i))),
                ..metal(0, None, None)
            }
        };
        let shade = |_: FaceId, _: Option<Vec2>| [255, 0, 0, 255];
        let items = [RenderItem {
            name: "row".into(),
            mesh: &mesh,
            world: Mat4::IDENTITY,
            shade: &shade,
            material: Some(&material),
            corners: Some(&corners),
        }];
        let fr = Framing::new(mesh.bounds().unwrap(), 512);
        let opts = RenderOptions {
            overlays: Overlays::default(),
            ..Default::default()
        };
        let (cv, _) = render_view(&items, &[], fr, View::Front, 512, Window::FULL, &opts);
        let (mut seen, mut pixels) = (std::collections::BTreeSet::new(), 0);
        for y in 0..512 {
            for x in 0..512 {
                let p = Vec2::new(x as f32 - 255.5, 255.5 - y as f32) / fr.scale;
                let p = p + fr.center.truncate();
                // The triangle under this pixel, away from its sides.
                let over = corners.chunks(3).position(|t| {
                    let [a, b, c] = [0, 1, 2].map(|i| t[i].pos.truncate());
                    let side = |a: Vec2, b: Vec2| (b - a).normalize().perp_dot(p - a);
                    side(a, b).min(side(b, c)).min(side(c, a)) > 0.03
                });
                if let Some(i) = over {
                    let c = cv.color[(y * cv.w + x) as usize];
                    assert_eq!(c[0], glow(i), "triangle {i} at {p}");
                    seen.insert(i);
                    pixels += 1;
                }
            }
        }
        // Two triangles in the square, three in the pentagon, and the last one.
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
        assert!(pixels > 2000, "{pixels}");
    }

    #[test]
    fn the_tangent_space_follows_the_node() {
        let mesh = row_of_faces();
        let stored = |_: FaceId, _: usize, uv: Option<Vec2>| uv;
        // The UVs of the square go right and down the image, so the top of the image is at -Y.
        let corners = &fm_core::triangle_corners(&mesh, &stored, true)[..3];
        let place = |world: Mat4| {
            let m = Mat3::from_mat4(world);
            let space = pbr::Tangents::new(corners, m, m.inverse().transpose());
            space.at([0.2, 0.3, 0.5])
        };
        let near = |world: Mat4, t: Vec3, b: Vec3, n: Vec3| {
            let got = place(world);
            let want = Mat3::from_cols(t, b, n);
            assert!(got.abs_diff_eq(want, 1e-5), "{got}, not {want}");
        };
        near(Mat4::IDENTITY, Vec3::X, Vec3::NEG_Y, Vec3::Z);
        // Turned and resized: unit vectors, turned the same.
        let turned = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.3, -1.1, 2.0);
        let world = Mat4::from_scale_rotation_translation(Vec3::splat(3.0), turned, Vec3::ONE);
        near(
            world,
            turned * Vec3::X,
            turned * Vec3::NEG_Y,
            turned * Vec3::Z,
        );
        // Sheared: the tangent goes with the surface, the normal stays perpendicular to it.
        let mut leaning = Mat4::IDENTITY;
        leaning.x_axis.z = 1.0;
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let (t, n) = (Vec3::new(half, 0.0, half), Vec3::new(-half, 0.0, half));
        near(leaning, t, Vec3::NEG_Y, n);
        // Mirrored: the normal still looks out, but the bitangent that viewers derive from the
        // others is upside down.
        let mirror = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        near(mirror, Vec3::NEG_X, Vec3::Y, Vec3::Z);
    }

    #[test]
    fn a_flat_metal_face_varies_in_a_view_without_perspective() {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 1.0], [1, 1, 1]).unwrap();
        let shade = |_f: FaceId, _uv: Option<Vec2>| [200, 200, 200, 255];
        let items = [RenderItem {
            name: "box".into(),
            mesh: &m,
            world: Mat4::IDENTITY,
            shade: &shade,
            material: Some(&metal),
            corners: None,
        }];
        let fr = Framing::new(m.bounds().unwrap(), 128);
        let opts = RenderOptions {
            overlays: Overlays::default(),
            ..Default::default()
        };
        let (cv, _) = render_view(&items, &[], fr, View::Front, 128, Window::FULL, &opts);
        let at = |x: u32, y: u32| cv.color[(y * cv.w + x) as usize][1];
        // The sky is reflected above the horizon, the ground below.
        assert!(
            at(64, 30) > at(64, 98) + 40,
            "{} {}",
            at(64, 30),
            at(64, 98)
        );
    }
}
