//! UV layout images: the [0,1] square with islands, edges and optional face IDs.

use crate::canvas::{Canvas, line};
use crate::text;
use glam::Vec2;
use mf_core::selector::uv_islands;
use mf_core::{FaceId, Mesh};

pub struct UvItem<'a> {
    pub name: String,
    pub mesh: &'a Mesh,
}

pub struct UvImage {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Checker color for a UV coordinate (8×8 squares over [0,1], with a 1/8 sub-grid tint).
pub fn checker(uv: Vec2) -> [u8; 4] {
    let n = 8.0;
    let (i, j) = ((uv.x * n).floor() as i64, (uv.y * n).floor() as i64);
    let fine =
        ((uv.x * n * 4.0).floor() as i64 + (uv.y * n * 4.0).floor() as i64).rem_euclid(2) == 0;
    let base: [u8; 3] = if (i + j).rem_euclid(2) == 0 {
        [235, 235, 235]
    } else {
        [60, 60, 60]
    };
    let t = if fine { 0 } else { 18 };
    // A hue per big row and column so stretched or mirrored regions are easy to spot.
    let hue = [
        (i.rem_euclid(8) * 24) as u8,
        0,
        (j.rem_euclid(8) * 24) as u8,
    ];
    [
        base[0].saturating_sub(t).saturating_add(hue[0] / 3),
        base[1].saturating_sub(t),
        base[2].saturating_sub(t).saturating_add(hue[2] / 3),
        255,
    ]
}

const ISLAND_COLORS: [[u8; 3]; 8] = [
    [230, 159, 0],
    [86, 180, 233],
    [0, 158, 115],
    [240, 228, 66],
    [0, 114, 178],
    [213, 94, 0],
    [204, 121, 167],
    [150, 150, 150],
];

/// Draw the UV layout of the items. Overlapping islands are painted red.
pub fn render_uv_layout(items: &[UvItem], size: u32, face_ids: bool) -> UvImage {
    let size = size.clamp(128, 2048);
    let pad = 24i32;
    let w = size + 2 * pad as u32;
    let h = size + 2 * pad as u32;
    let mut cv = Canvas::new(w, h, [40, 40, 40, 255]);
    let s = size as f32;
    let to_px = |p: Vec2| Vec2::new(pad as f32 + p.x * s, pad as f32 + p.y * s);
    // Faint checker background inside [0,1].
    for y in 0..size {
        for x in 0..size {
            let c = checker(Vec2::new((x as f32 + 0.5) / s, (y as f32 + 0.5) / s));
            let g = [c[0] / 4 + 30, c[1] / 4 + 30, c[2] / 4 + 30, 255];
            cv.color[((y + pad as u32) * w + x + pad as u32) as usize] = g;
        }
    }
    // Fill islands; track coverage to show overlaps.
    let mut owner = vec![0u32; (w * h) as usize];
    let mut island_no = 0u32;
    for it in items {
        for island in uv_islands(it.mesh) {
            island_no += 1;
            let col = ISLAND_COLORS[(island_no as usize - 1) % ISLAND_COLORS.len()];
            for &f in &island {
                let face = it.mesh.face(f).unwrap();
                let uv = face.uvs.as_ref().unwrap();
                for t in mf_core::triangulate::triangulate(&it.mesh.face_points(face)) {
                    let p = [to_px(uv[t[0]]), to_px(uv[t[1]]), to_px(uv[t[2]])];
                    fill_tri(
                        &mut cv,
                        &mut owner,
                        p,
                        island_no,
                        [col[0], col[1], col[2], 255],
                    );
                }
            }
        }
    }
    // Edges.
    for it in items {
        for (_, face) in it.mesh.faces() {
            let Some(uv) = face.uvs.as_ref() else {
                continue;
            };
            let n = uv.len();
            for i in 0..n {
                let (a, b) = (to_px(uv[i]), to_px(uv[(i + 1) % n]));
                let seam = it
                    .mesh
                    .edge_between(face.verts[i], face.verts[(i + 1) % n])
                    .is_some_and(|e| e.seam);
                let c = if seam {
                    [255, 255, 255, 255]
                } else {
                    [20, 20, 20, 255]
                };
                line(&mut cv, a.x, a.y, b.x, b.y, c, if seam { 2 } else { 1 });
            }
        }
    }
    // Frame of the unit square.
    let (x0, y0, x1, y1) = (
        pad as f32 - 1.0,
        pad as f32 - 1.0,
        pad as f32 + s,
        pad as f32 + s,
    );
    for (a, b) in [
        ((x0, y0), (x1, y0)),
        ((x1, y0), (x1, y1)),
        ((x1, y1), (x0, y1)),
        ((x0, y1), (x0, y0)),
    ] {
        line(&mut cv, a.0, a.1, b.0, b.1, [255, 255, 255, 255], 1);
    }
    text::draw(&mut cv, pad, 4, "UV 0,0", 11.0, [220, 220, 220, 255]);
    text::draw(
        &mut cv,
        pad + size as i32 - 40,
        h as i32 - pad + 6,
        "1,1",
        11.0,
        [220, 220, 220, 255],
    );
    if face_ids {
        let prefix = items.len() > 1;
        let mut placed: Vec<(i32, i32, i32, i32)> = Vec::new();
        for it in items {
            for (f, face) in it.mesh.faces() {
                let Some(uv) = face.uvs.as_ref() else {
                    continue;
                };
                let c = to_px(uv.iter().copied().sum::<Vec2>() / uv.len() as f32);
                label(
                    &mut cv,
                    &mut placed,
                    c,
                    &if prefix {
                        format!("{}:{f}", it.name)
                    } else {
                        f.to_string()
                    },
                );
            }
        }
    }
    UvImage {
        png: cv.to_png(),
        width: w,
        height: h,
    }
}

fn label(cv: &mut Canvas, placed: &mut Vec<(i32, i32, i32, i32)>, c: Vec2, txt: &str) {
    let (tw, th) = text::measure(txt, 10.0);
    let (x, y) = (c.x as i32, c.y as i32);
    let r = (
        x - tw / 2 - 2,
        y - th / 2 - 1,
        x + tw / 2 + 2,
        y + th / 2 + 1,
    );
    if placed
        .iter()
        .any(|p| r.0 < p.2 && r.2 > p.0 && r.1 < p.3 && r.3 > p.1)
    {
        return;
    }
    placed.push(r);
    text::label_centered(cv, x, y, txt, 10.0, [255, 255, 255, 255], [20, 20, 20, 255]);
}

fn fill_tri(cv: &mut Canvas, owner: &mut [u32], p: [Vec2; 3], id: u32, col: [u8; 4]) {
    let area = (p[1] - p[0]).perp_dot(p[2] - p[0]);
    if area.abs() < 1e-9 {
        return;
    }
    let lo = p[0].min(p[1]).min(p[2]).floor().max(Vec2::ZERO);
    let hi = p[0]
        .max(p[1])
        .max(p[2])
        .ceil()
        .min(Vec2::new(cv.w as f32, cv.h as f32));
    for y in lo.y as u32..hi.y as u32 {
        for x in lo.x as u32..hi.x as u32 {
            let c = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let w0 = (p[1] - c).perp_dot(p[2] - c) / area;
            let w1 = (p[2] - c).perp_dot(p[0] - c) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let i = (y * cv.w + x) as usize;
            if owner[i] != 0 && owner[i] != id {
                cv.color[i] = [230, 30, 30, 255];
            } else {
                owner[i] = id;
                // translucent over the checker
                let b = cv.color[i];
                cv.color[i] = [
                    ((col[0] as u16 * 3 + b[0] as u16) / 4) as u8,
                    ((col[1] as u16 * 3 + b[1] as u16) / 4) as u8,
                    ((col[2] as u16 * 3 + b[2] as u16) / 4) as u8,
                    255,
                ];
            }
        }
    }
}

/// Faces of the items without UVs.
pub fn faces_without_uvs(mesh: &Mesh) -> Vec<FaceId> {
    mesh.faces()
        .filter(|(_, f)| f.uvs.is_none())
        .map(|(id, _)| id)
        .collect()
}
