//! M16: saved files. A file of format version 5 written once and for all, and damaged ones.

mod common;
use common::*;
use fm_scene::decal::{Decal, DecalFill, DecalGeom, DecalShape, ImageMode};
use fm_scene::history::Checkpoint;
use fm_scene::object::ObjectState;
use fm_scene::paint::{
    BevelCurve, EdgeFinish, EdgeOverride, Finish, FinishOverride, Maps, PaintKind, PaintMode,
    PaintOp, ReliefFinish, ReliefOverride, SurfaceFinish, SurfaceOverride,
};
use fm_scene::{Object, Rgba};
use glam::{Mat4, Vec2, Vec3, Vec4};
use serde_json::json;
use std::sync::Arc;

const STEEL: Rgba = Rgba([0x9A, 0xA4, 0xB1, 255]);
const EMBER: Rgba = Rgba([0xE0, 0x5A, 0x1C, 255]);
/// Its red, the brightest channel, in linear light.
const EMBER_PEAK: f32 = 0.745_404;

fn ellipse(x: f32, y: f32, radii: [f32; 2]) -> DecalGeom {
    DecalGeom::Ellipse {
        center: Vec2::new(x, y),
        radii: radii.into(),
        rotation: 0.4,
    }
}

/// A shape that only has relief.
fn relief(geom: DecalGeom, height: f32, bevel: f32, bevel_curve: BevelCurve) -> DecalShape {
    DecalShape {
        id: None,
        geom,
        fill: None,
        opacity: 0.85,
        softness: 0.013,
        clip: None,
        flip: true,
        height,
        bevel,
        bevel_curve,
        surface: SurfaceOverride::default(),
    }
}

/// A drawing whose axes x, y and z (out of the surface) are these ones of the mesh, `at` a point.
fn drawing(name: &str, [x, y, z]: [Vec3; 3], at: Vec3, shapes: Vec<DecalShape>) -> Decal {
    let turn = Mat4::from_cols(x.extend(0.0), y.extend(0.0), z.extend(0.0), Vec4::W);
    Decal {
        name: name.into(),
        mesh: 0,
        to_decal: turn.transpose() * Mat4::from_translation(-at),
        mirrored: None,
        depth: 0.11,
        max_angle: 70.0,
        shapes,
    }
}

/// The object of the version 5 fixture: that of version 4, with every field that version 5
/// added. No two fields side by side have the same value, or swapping them would not show.
/// Sizes suit its texels of 12.5 mm, and nothing falls on a tie that rounding could decide.
fn v5_object() -> Object {
    let mut o = fixture(4);
    o.name = "v5".into();
    o.version = 11;
    o.history.checkpoints.clear();
    // Far enough to cast no shadow on the first.
    let lamp = o.add_node("lamp", o.root()).unwrap();
    o.node_mut(lamp).translation = Vec3::new(0.0, 3.0, 0.0);
    o.node_mut(lamp).mesh = Some(0);
    let mask = o.add_image(recorded("fixtures/v5_mask.png"));
    let heights = o.add_image(recorded("fixtures/v5_height.png"));
    let kept = o.add_image(b"only in the checkpoint".to_vec());

    let p = &mut o.state.paint;
    p.maps = Maps::Pbr;
    p.finish = Finish {
        edges: EdgeFinish {
            wear: 0.55,
            wear_tint: STEEL,
            wear_metallic: 0.95,
            wear_roughness: 0.25,
            round: 0.03,
            ..p.finish.edges
        },
        surface: SurfaceFinish {
            metallic: 0.15,
            roughness: 0.7,
            roughness_variation: 0.2,
            emissive: Rgba([12, 30, 48, 255]),
            emissive_strength: 1.5,
        },
        relief: ReliefFinish {
            joint: 0.012,
            bevel: 0.035,
            bevel_curve: BevelCurve::CubicInOut,
            grain: 0.002,
            grain_scale: 0.13,
            cavity: 0.65,
        },
        ..p.finish
    };
    let mut op = PaintOp::new(Some(0), PaintKind::Fill { color: EMBER });
    op.finish = FinishOverride {
        edges: EdgeOverride {
            wear: Some(0.8),
            wear_tint: Some(Rgba([0xD8, 0xC0, 0x60, 255])),
            wear_metallic: Some(0.6),
            wear_roughness: Some(0.45),
            round: Some(0.05),
            ..Default::default()
        },
        surface: SurfaceOverride {
            metallic: Some(0.9),
            roughness: Some(0.35),
            roughness_variation: Some(0.1),
            emissive: Some(EMBER),
            emissive_strength: Some(4.0),
        },
        relief: ReliefOverride {
            joint: Some(0.011),
            bevel: Some(0.022),
            bevel_curve: Some(BevelCurve::Linear),
            grain: Some(0.004),
            grain_scale: Some(0.09),
            cavity: Some(0.3),
        },
        ..Default::default()
    };
    p.ops.push(op);
    p.palette = vec![STEEL, EMBER, Rgba([40, 90, 60, 255])];
    let steel = SurfaceOverride {
        metallic: Some(1.0),
        roughness: Some(0.3),
        ..Default::default()
    };
    let ember = SurfaceOverride {
        roughness: Some(0.8),
        roughness_variation: Some(0.4),
        emissive: Some(EMBER),
        emissive_strength: Some(3.0),
        ..Default::default()
    };
    p.palette_surface = [(0, steel), (1, ember)].into();
    p.decals.extend(v5_decals(mask, heights));
    paint(&mut o.state, |f, old| match f {
        6 | 8 | 10 => Some(2),
        _ => old,
    });

    // Flat swatches, whose materials only show in palette mode.
    let mut state = o.state.clone();
    let p = &mut state.paint;
    p.mode = PaintMode::Palette;
    p.resolution = 128;
    p.finish.edges.round = 0.07;
    p.decals.truncate(1);
    let hidden = image(kept, ImageMode::Mask, [0.31, 0.17], 0.5);
    let front = [Vec3::X, Vec3::Y, Vec3::Z];
    let hidden = drawing("hidden", front, Vec3::new(0.0, 0.5, 0.5), vec![hidden]);
    p.decals.push(hidden);
    paint(&mut state, |f, _| (f % 4 < 3).then_some(f as u16 % 4));
    let checkpoint = Checkpoint { state, version: 7 };
    o.history.checkpoints.insert("swatches".into(), checkpoint);
    o
}

/// Set the paint slot of each face of the first mesh, from its ID and its slot.
fn paint(state: &mut ObjectState, slot: impl Fn(u32, Option<u16>) -> Option<u16>) {
    let mesh = Arc::make_mut(state.meshes.get_mut(&0).unwrap());
    for f in mesh.face_ids() {
        let face = mesh.face_mut(f).unwrap();
        face.paint = slot(f, face.paint);
    }
}

fn image(image: u64, mode: ImageMode, size: [f32; 2], smooth: f32) -> DecalShape {
    let geom = DecalGeom::Image {
        image,
        size: size.into(),
        mode,
        invert: true,
        smooth,
    };
    relief(geom, -0.03, 0.04, BevelCurve::Smoothstep)
}

/// Drawings on three sides of the 1 m crate, whose middle is 0.5 m up.
fn v5_decals(mask: u64, heights: u64) -> [Decal; 3] {
    // Every curve, up and down, each on a shape of its own.
    let curves = [
        BevelCurve::Linear,
        BevelCurve::CubicIn,
        BevelCurve::CubicOut,
        BevelCurve::CubicInOut,
        BevelCurve::Smoothstep,
        BevelCurve::CircOut,
    ];
    let mut discs: Vec<DecalShape> = Vec::new();
    for (i, curve) in curves.into_iter().enumerate() {
        let (x, y) = (i % 3, i / 3);
        let at = ellipse(
            x as f32 * 0.3 - 0.303,
            y as f32 * 0.37 - 0.187,
            [0.13, 0.11],
        );
        let height = [0.03, -0.027][i % 2];
        discs.push(relief(at, height, 0.05 + i as f32 * 0.003, curve));
    }
    discs[1].surface = SurfaceOverride {
        metallic: Some(0.75),
        roughness: Some(0.15),
        roughness_variation: Some(0.05),
        emissive: Some(Rgba([30, 200, 120, 255])),
        emissive_strength: Some(2.5),
    };
    discs[2].fill = Some(DecalFill::Flat(STEEL));
    discs[4].surface.roughness = Some(0.05);

    let mut logo = image(mask, ImageMode::Mask, [0.45, 0.3], 2.5);
    logo.surface.metallic = Some(0.85);
    let mut carving = image(heights, ImageMode::Height, [0.6, 0.4], 1.5);
    carving.height = 0.035;
    // Images are centered on the drawing: a window for each keeps them apart.
    let window = |y: f32| {
        let points = [
            [-0.4, y - 0.2],
            [0.4, y - 0.2],
            [0.4, y + 0.2],
            [-0.4, y + 0.2],
        ];
        let geom = DecalGeom::Polygon {
            points: points.map(Vec2::from).to_vec(),
        };
        let mut s = relief(geom, 0.0, 0.0, BevelCurve::Smoothstep);
        (s.id, s.surface.roughness) = (Some(format!("window{y}")), Some(0.55));
        s
    };
    (logo.clip, carving.clip) = (Some(0), Some(1));
    let images = vec![window(0.205), window(-0.207), logo, carving];

    // An L in a frame, twice in the copy: turned with it, and kept as it is.
    let frame = relief(
        ellipse(0.01, 0.02, [0.2, 0.3]),
        0.02,
        0.03,
        BevelCurve::CubicOut,
    );
    let points = [[-0.07, 0.17], [-0.07, -0.13], [0.09, -0.13]];
    let leg = DecalGeom::Stroke {
        points: points.map(|[x, y]| Vec3::new(x, y, 0.035)).to_vec(),
    };
    let mut turned = relief(leg.clone(), -0.025, 0.031, BevelCurve::CircOut);
    turned.clip = Some(0);
    let mut kept = turned.clone();
    kept.flip = false;
    kept.fill = Some(DecalFill::Flat(EMBER));
    kept.height = -0.015;
    let mut pair = drawing(
        "pair",
        [Vec3::Z, Vec3::Y, Vec3::NEG_X],
        Vec3::new(-0.5, 0.5, 0.25),
        vec![frame, turned, kept],
    );
    let other_side = Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0));
    pair.mirrored = Some(pair.to_decal * other_side);

    [
        drawing(
            "curves",
            [Vec3::NEG_Z, Vec3::Y, Vec3::X],
            Vec3::new(0.5, 0.5, 0.0),
            discs,
        ),
        drawing(
            "images",
            [Vec3::NEG_X, Vec3::Y, Vec3::NEG_Z],
            Vec3::new(0.0, 0.5, -0.5),
            images,
        ),
        pair,
    ]
}

/// Bake `o` and compare every map with its reference. `strength` is that of the brightest light.
fn assert_maps_are_recorded(o: &Object, name: &str, has_normal: bool, strength: f32) {
    let maps = fm_paint::baked_maps(o);
    assert_eq!(maps.normal.is_some(), has_normal);
    let brightest = strength * EMBER_PEAK;
    assert!(
        (maps.emissive_strength - brightest).abs() < 1e-3,
        "{name}: {} instead of {brightest}",
        maps.emissive_strength
    );
    let (orm, emissive) = (maps.orm.as_ref().unwrap(), maps.emissive.as_ref().unwrap());
    assert_is_recorded(&maps.color, name);
    assert_is_recorded(orm, &format!("{name}_orm"));
    assert_is_recorded(emissive, &format!("{name}_emissive"));
    if let Some(normal) = &maps.normal {
        assert_is_recorded(normal, &format!("{name}_normal"));
    }
}

/// `encode` and `decode` alone would agree on any layout. This file was written once: a field
/// or a variant that moves changes what it says.
#[test]
fn a_version_5_file_keeps_its_meaning() {
    let (o, want) = (fixture(5), v5_object());
    assert_eq!((&o.name, o.version), (&want.name, want.version));
    let counters = |o: &Object| format!("{:?}", o.counters);
    assert_eq!(counters(&o), counters(&want));
    // The PNG files included.
    assert_eq!(o.images, want.images);
    assert_eq!(o.images.len(), 3);
    let same = |a: &ObjectState, b: &ObjectState| {
        assert_eq!(a.nodes, b.nodes);
        assert_eq!(a.meshes, b.meshes);
        assert_eq!(a.paint.finish, b.paint.finish);
        assert_eq!(a.paint.ops, b.paint.ops);
        assert_eq!(a.paint.decals, b.paint.decals);
        assert_eq!(a.paint.palette_surface, b.paint.palette_surface);
        assert_eq!(a, b);
    };
    same(&o.state, &want.state);
    let names: Vec<&String> = o.history.checkpoints.keys().collect();
    assert_eq!(names, ["swatches"]);
    let (old, new) = (
        &o.history.checkpoints["swatches"],
        &want.history.checkpoints["swatches"],
    );
    assert_eq!(old.version, new.version);
    same(&old.state, &new.state);

    assert_maps_are_recorded(&o, "m16_v5", true, 4.0);

    let env = Env::new("m16-load-v5");
    env.engine.insert_object_quiet(o).unwrap();
    env.call("rollback", json!({"object": "v5", "name": "swatches"}));
    let check = |o: &Object| {
        assert_maps_are_recorded(o, "m16_v5_swatches", false, 3.0);
        Ok(())
    };
    env.engine.read("v5", check).unwrap();
}
