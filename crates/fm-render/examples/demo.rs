//! Render a small test scene to a PNG: `cargo run -p fm-render --example demo -- out.png`.
use fm_core::{FaceId, Mesh, ops, primitives};
use fm_render::*;
use glam::{Mat4, Vec2, Vec3};
use std::collections::BTreeSet;

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "demo.png".into());
    let mut m = Mesh::new();
    let r = primitives::create_box(&mut m, Mat4::IDENTITY, [2.0, 1.0, 1.5], [1, 1, 1]).unwrap();
    let top: BTreeSet<_> = r["top"].iter().copied().collect();
    ops::inset(&mut m, &top, 0.2, 0.0, false).unwrap();
    ops::extrude(&mut m, &top, 0.6, false, ops::Direction::Normal).unwrap();
    let mut wheel = Mesh::new();
    primitives::create_cylinder(
        &mut wheel,
        Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2),
        0.3,
        0.2,
        12,
        true,
    )
    .unwrap();
    let shade = |_f: FaceId, _uv: Option<Vec2>| [205, 160, 110, 255];
    let wshade = |_f: FaceId, _uv: Option<Vec2>| [70, 70, 80, 255];
    let wm = Mat4::from_translation(Vec3::new(1.1, -0.5, 0.5));
    let items = [
        RenderItem {
            name: "body".into(),
            mesh: &m,
            world: Mat4::IDENTITY,
            shade: &shade,
            material: None,
            corners: None,
        },
        RenderItem {
            name: "wheel".into(),
            mesh: &wheel,
            world: wm,
            shade: &wshade,
            material: None,
            corners: None,
        },
    ];
    let mut b = (Vec3::new(-1.0, -0.8, -0.75), Vec3::new(1.2, 1.1, 0.8));
    b.0 = b.0.min(Vec3::splat(-1.2));
    let mut opts = RenderOptions::default();
    opts.overlays.pivots = true;
    let pivots = [Pivot {
        name: "wheel".into(),
        world: wm,
    }];
    let o = render(&items, &pivots, b, &opts);
    std::fs::write(&out, &o.png).unwrap();
    let mut ids = RenderOptions {
        style: Style::Ids,
        ..Default::default()
    };
    ids.overlays.grid = Some(6);
    let o = render(&items, &[], b, &ids);
    std::fs::write(out.replace(".png", "-ids.png"), &o.png).unwrap();
    println!("{}x{}", o.width, o.height);
}
