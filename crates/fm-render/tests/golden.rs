//! Golden-image tests: renders compared to reference PNGs in tests/golden/.
//!
//! Regenerate after an intended visual change with `FORGERON_MCP_BLESS=1 cargo test -p fm-render --test golden`
//! and look at the new images before committing them.
//! The comparison tolerates small differences (anti-aliasing, float rounding across platforms):
//! at most 0.5 % of pixels may differ by more than 24 in any channel.

use fm_core::primitives::{create_box, create_cylinder};
use fm_core::{FaceId, Mesh};
use fm_render::{Overlays, Pivot, RenderItem, RenderOptions, Style, View, Window, render};
use glam::{Mat4, Quat, Vec2, Vec3};
use std::path::PathBuf;

fn decode(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let dec = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut r = dec.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    buf.truncate(info.buffer_size());
    let ch = info.color_type.samples();
    let rgb: Vec<u8> = buf.chunks(ch).flat_map(|p| [p[0], p[1], p[2]]).collect();
    (info.width, info.height, rgb)
}

fn check(name: &str, png: &[u8]) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.png"));
    if std::env::var_os("FORGERON_MCP_BLESS").is_some() || !path.exists() {
        std::fs::write(&path, png).unwrap();
        eprintln!("wrote {}", path.display());
        return;
    }
    let (w0, h0, a) = decode(&std::fs::read(&path).unwrap());
    let (w1, h1, b) = decode(png);
    assert_eq!((w0, h0), (w1, h1), "{name}: image size changed");
    let bad = a
        .chunks(3)
        .zip(b.chunks(3))
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 24))
        .count();
    let limit = (w0 * h0) as usize / 200;
    if bad > limit {
        let out = std::env::temp_dir().join(format!("forgeron-mcp-golden-{name}.png"));
        std::fs::write(&out, png).unwrap();
        panic!(
            "{name}: {bad} pixels differ (limit {limit}); new render written to {}",
            out.display()
        );
    }
}

struct Scene {
    body: Mesh,
    wheel: Mesh,
}

fn scene() -> Scene {
    let mut body = Mesh::new();
    create_box(
        &mut body,
        Mat4::from_translation(Vec3::new(0.0, 0.6, 0.0)),
        [1.2, 0.5, 2.0],
        [2, 1, 3],
    )
    .unwrap();
    let mut wheel = Mesh::new();
    create_cylinder(
        &mut wheel,
        Mat4::from_quat(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)),
        0.3,
        0.15,
        12,
        true,
    )
    .unwrap();
    // one flipped face, to show the back-face tint
    let f = body.face_ids()[0];
    fm_core::ops::flip_normals(&mut body, &std::collections::BTreeSet::from([f])).unwrap();
    Scene { body, wheel }
}

fn render_scene(opts: &RenderOptions) -> Vec<u8> {
    let s = scene();
    let shade_body = |f: FaceId, _uv: Option<Vec2>| {
        if f.is_multiple_of(2) {
            [200, 120, 80, 255]
        } else {
            [190, 190, 190, 255]
        }
    };
    let shade_wheel = |_f: FaceId, _uv: Option<Vec2>| [60, 60, 70, 255];
    let wl = Mat4::from_translation(Vec3::new(0.7, 0.3, 0.7));
    let wr = Mat4::from_translation(Vec3::new(0.7, 0.3, -0.7));
    let items = [
        RenderItem {
            name: "body".into(),
            mesh: &s.body,
            world: Mat4::IDENTITY,
            shade: &shade_body,
            material: None,
            corners: None,
        },
        RenderItem {
            name: "wheel_a".into(),
            mesh: &s.wheel,
            world: wl,
            shade: &shade_wheel,
            material: None,
            corners: None,
        },
        RenderItem {
            name: "wheel_b".into(),
            mesh: &s.wheel,
            world: wr,
            shade: &shade_wheel,
            material: None,
            corners: None,
        },
    ];
    let pivots = [
        Pivot {
            name: "body".into(),
            world: Mat4::IDENTITY,
        },
        Pivot {
            name: "wheel_a".into(),
            world: wl,
        },
    ];
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for it in &items {
        for (_, p) in it.mesh.vertices() {
            let q = it.world.transform_point3(p);
            lo = lo.min(q);
            hi = hi.max(q);
        }
    }
    render(&items, &pivots, (lo, hi), opts).png
}

#[test]
fn golden_shaded_six_views() {
    let opts = RenderOptions {
        cell: 192,
        overlays: Overlays {
            edges: true,
            pivots: true,
            seams: true,
            ..Default::default()
        },
        ..Default::default()
    };
    check("shaded_six_views", &render_scene(&opts));
}

#[test]
fn golden_ids_with_grid() {
    let opts = RenderOptions {
        views: vec![View::Front, View::Top],
        cell: 256,
        style: Style::Ids,
        overlays: Overlays {
            edges: true,
            grid: Some(6),
            ..Default::default()
        },
        ..Default::default()
    };
    check("ids_with_grid", &render_scene(&opts));
}

#[test]
fn golden_region_zoom_with_labels() {
    let opts = RenderOptions {
        cell: 256,
        overlays: Overlays {
            edges: true,
            face_ids: true,
            vertex_ids: true,
            ..Default::default()
        },
        window: Some((
            View::Right,
            Window {
                x0: 0.0,
                y0: 0.25,
                x1: 0.5,
                y1: 0.75,
            },
        )),
        ..Default::default()
    };
    check("region_zoom_labels", &render_scene(&opts));
}
