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
use fm_tools::{Engine, EngineConfig};
use glam::{Mat4, Vec2, Vec3, Vec4};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, mpsc};
use std::time::Duration;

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

/// `o` written to a file and read again.
fn reread(o: &Object) -> fm_tools::ToolResult<Object> {
    fm_tools::store::decode(&fm_tools::store::encode(o).unwrap(), "v5.mfo")
}

/// Loading refuses `o` once `damage` is done to its state, or to that of its checkpoint.
fn assert_refused(why: &str, damage: impl Fn(&mut ObjectState)) {
    let (mut o, mut checkpoint) = (fixture(5), fixture(5));
    damage(&mut o.state);
    let c = checkpoint.history.checkpoints.get_mut("swatches").unwrap();
    damage(&mut c.state);
    for o in [o, checkpoint] {
        let e = reread(&o).expect_err(why);
        assert_eq!(e.message, format!("v5.mfo is corrupt: {why}"));
    }
}

/// The memory and time of a bake follow them, so a damaged one could ask for any amount.
#[test]
fn texture_sizes_out_of_range_make_a_file_unreadable() {
    for r in [0, 32, 100, 8192, 1 << 20] {
        assert_refused(&format!("texture resolution {r}"), |s| {
            s.paint.resolution = r
        });
    }
    assert_refused("texture padding 65", |s| s.paint.padding = 65);
    for (r, padding) in [(64, 0), (4096, 64)] {
        let mut o = fixture(5);
        (o.state.paint.resolution, o.state.paint.padding) = (r, padding);
        assert_eq!(reread(&o).unwrap().state, o.state);
    }

    // Such a file is reported, and its name is kept.
    let env = Env::new("m16-bad-resolution");
    let mut o = fixture(5);
    o.state.paint.resolution = 1 << 20;
    let dir = fm_tools::store::scene_dir(env.engine.project_dir());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("v5.mfo"), fm_tools::store::encode(&o).unwrap()).unwrap();
    assert_eq!(fm_tools::store::load_all(&env.engine).len(), 1);
    let list = env.call("list_objects", json!({})).json;
    let error = &list["unreadable_files"][0]["error"];
    let error = error.as_str().unwrap();
    assert!(error.ends_with("texture resolution 1048576"), "{error}");
}

/// Walking such nodes never ends, or overflows the stack: the server would go down with them.
#[test]
fn nodes_that_are_not_a_tree_make_a_file_unreadable() {
    let why = "its nodes are not a tree";
    let o = fixture(5);
    let (root, lamp) = (o.root(), o.find_node("lamp").unwrap());
    let set = |n: u32, edit: fn(&mut fm_scene::Node, u32), to: u32| {
        assert_refused(why, |s| edit(s.nodes.get_mut(&n).unwrap(), to));
    };
    let parent = |n: &mut fm_scene::Node, to: u32| n.parent = Some(to);
    set(lamp, parent, lamp);
    set(root, parent, lamp);
    set(root, parent, 999);
    let child = |n: &mut fm_scene::Node, to: u32| n.children.push(to);
    set(root, child, root);
    set(root, child, lamp);
    set(lamp, child, 999);
    set(root, |n, _| n.children.clear(), 0);
    set(lamp, |n, to| n.mesh = Some(to), 999);
    assert_refused(why, |s| s.root = 999);
}

/// JSON has no way to write them, and viewers refuse or hide what holds them.
#[test]
fn numbers_that_are_not_finite_are_not_exported() {
    let env = Env::new("m16-not-finite");
    let refused = |damage: &dyn Fn(&mut ObjectState)| {
        let mut o = fixture(5);
        o.state.paint.resolution = 64;
        damage(&mut o.state);
        env.engine.insert_object_quiet(o).unwrap();
        let args = json!({"object": "v5", "path": "v5.glb"});
        let e = env.err("export_glb", args);
        env.call("delete_object", json!({"object": "v5"}));
        e.message
    };
    let lamp = fixture(5).find_node("lamp").unwrap();
    let node = "cannot export object 'v5': node 'lamp' has a transform that is not finite";
    let still = glam::Quat::from_xyzw(0.0, 0.0, 0.0, 1e-30);
    let e = refused(&|s| s.nodes.get_mut(&lamp).unwrap().rotation = still);
    assert_eq!(e, node);
    let e = refused(&|s| s.nodes.get_mut(&lamp).unwrap().scale.x = f32::INFINITY);
    assert_eq!(e, node);
    let mesh = "cannot export object 'v5': the mesh of 'old' has numbers that are not finite";
    let e = refused(&|s| {
        let mesh = Arc::make_mut(s.meshes.get_mut(&0).unwrap());
        mesh.face_mut(3).unwrap().uvs.as_mut().unwrap()[0].x = f32::NAN;
    });
    assert_eq!(e, mesh);
}

/// The nodes of two objects can have the same names: the message says which object to repair.
#[test]
fn a_scene_that_cannot_be_exported_names_the_object() {
    let env = Env::new("m16-not-finite-scene");
    let lamp = fixture(5).find_node("lamp").unwrap();
    let put = |name: &str, damage: &dyn Fn(&mut ObjectState)| {
        let mut o = fixture(5);
        o.name = name.into();
        o.state.paint.resolution = 64;
        damage(&mut o.state);
        env.engine.insert_object_quiet(o).unwrap();
    };
    let transform = |s: &mut ObjectState| s.nodes.get_mut(&lamp).unwrap().scale.x = f32::INFINITY;
    let mesh = |s: &mut ObjectState| {
        let mesh = Arc::make_mut(s.meshes.get_mut(&0).unwrap());
        mesh.face_mut(3).unwrap().uvs.as_mut().unwrap()[0].x = f32::NAN;
    };
    let cases: [(&dyn Fn(&mut ObjectState), &str); 2] = [
        (&transform, "node 'lamp' has a transform that is not finite"),
        (&mesh, "the mesh of 'old' has numbers that are not finite"),
    ];
    for (damage, why) in cases {
        for bad in ["left", "right"] {
            for name in ["left", "right"] {
                put(name, if name == bad { damage } else { &|_| {} });
            }
            let expected = format!("cannot export object '{bad}': {why}");
            let names = ["left", "right"].map(String::from);
            let e = env.err(
                "export_scene_glb",
                json!({"objects": names, "path": "scene.glb"}),
            );
            assert_eq!(e.message, expected);
            let shown = fm_tools::tools::export::preview_glb(&env.engine, &names);
            assert_eq!(shown.err().unwrap().message, expected);
            for name in ["left", "right"] {
                env.call("delete_object", json!({"object": name}));
            }
        }
    }
}

#[test]
fn a_hidden_object_does_not_change_which_one_is_named() {
    let env = Env::new("m16-not-finite-hidden");
    let lamp = fixture(5).find_node("lamp").unwrap();
    for hidden in ["left", "right", "third"] {
        for bad in ["left", "right", "third"] {
            for name in ["left", "right", "third"] {
                let mut o = fixture(5);
                o.name = name.into();
                o.state.paint.resolution = 64;
                let root = o.root();
                o.state.nodes.get_mut(&root).unwrap().visible = name != hidden;
                if name == bad {
                    o.state.nodes.get_mut(&lamp).unwrap().scale.x = f32::INFINITY;
                }
                env.engine.insert_object_quiet(o).unwrap();
            }
            let args = json!({"objects": ["left", "right", "third"], "path": "scene.glb"});
            if bad == hidden {
                // Its numbers are not written.
                env.call("export_scene_glb", args);
                let glb = std::fs::read(env.engine.project_dir().join("scene.glb")).unwrap();
                let (doc, _) = glb_chunks(&glb);
                let roots = doc["scenes"][0]["nodes"].as_array().unwrap();
                assert_eq!(roots.len(), 2, "{roots:?}");
                assert_ne!(roots[0], roots[1]);
            } else {
                let e = env.err("export_scene_glb", args);
                let why = "node 'lamp' has a transform that is not finite";
                assert_eq!(e.message, format!("cannot export object '{bad}': {why}"));
            }
            for name in ["left", "right", "third"] {
                env.call("delete_object", json!({"object": name}));
            }
        }
    }
}

/// glTF has no way to write a scene without nodes, or meshes without accessors.
#[test]
fn an_export_that_would_show_nothing_is_refused() {
    let env = Env::new("m16-export-hidden");
    let show = |object: &str, node: &str, visible: bool| {
        let args = json!({"object": object, "node": node, "visible": visible});
        env.call("set_visibility", args);
    };
    for name in ["left", "right"] {
        env.call("create_object", json!({"object": name}));
        env.call(
            "create_box",
            json!({"object": name, "node": "part", "parent": name, "size": [1, 1, 1]}),
        );
    }
    let one = json!({"object": "left", "path": "one.glb"});
    let all = json!({"path": "all.glb"});
    let refused = |tool: &str, args: &Value, hints: &[&str]| {
        let e = env.err(tool, args.clone());
        assert_eq!(e.code, fm_tools::ErrorCode::InvalidArgument);
        assert!(e.message.contains("hidden"), "{}", e.message);
        let hint = e.hint.unwrap();
        assert!(hints.iter().all(|h| hint.contains(h)), "{hint}");
        let file = args["path"].as_str().unwrap();
        assert!(!env.engine.project_dir().join(file).exists());
    };
    // The root, or the only node that has faces.
    for node in ["left", "part"] {
        show("left", node, false);
        refused("export_glb", &one, &["include_hidden", "set_visibility"]);
        let mut args = one.clone();
        args["include_hidden"] = json!(true);
        env.call("export_glb", args);
        std::fs::remove_file(env.engine.project_dir().join("one.glb")).unwrap();
        // The other object is enough for a scene.
        env.call("export_scene_glb", all.clone());
        std::fs::remove_file(env.engine.project_dir().join("all.glb")).unwrap();

        show("right", "right", false);
        refused("export_scene_glb", &all, &["set_visibility"]);
        // The preview shows an empty scene, as it does while an agent hides parts.
        fm_tools::tools::export::preview_glb(&env.engine, &[]).unwrap();
        show("right", "right", true);
        show("left", node, true);
    }
    env.call("create_object", json!({"object": "empty"}));
    let e = env.err(
        "export_scene_glb",
        json!({"objects": ["empty"], "path": "all.glb"}),
    );
    assert!(e.message.contains("no geometry"), "{}", e.message);
}

#[test]
fn the_first_bad_node_is_named() {
    let env = Env::new("m16-not-finite-first");
    let mut o = fixture(5);
    let root = o.root();
    for name in ["one", "two"] {
        let id = o.add_node(name, root).unwrap();
        o.state.nodes.get_mut(&id).unwrap().scale.x = f32::INFINITY;
    }
    o.state.paint.resolution = 64;
    env.engine.insert_object_quiet(o).unwrap();
    let e = env.err("export_glb", json!({"object": "v5", "path": "v5.glb"}));
    let why = "cannot export object 'v5': node 'one' has a transform that is not finite";
    assert_eq!(e.message, why);
}

/// Numbers that are the same on every run (SplitMix64).
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % sides as u64) as usize
    }
}

/// `file` with one or two bytes changed after its header. Half of them are in its nodes, which
/// come first: most of a file is meshes and pictures.
fn damaged(file: &[u8], seed: u64) -> Vec<u8> {
    let mut dice = Dice(seed);
    let mut out = file.to_vec();
    for _ in 0..1 + dice.roll(2) {
        let len = [140, file.len() - 12][dice.roll(2)];
        // One bit, or any other value.
        let change = [1 << dice.roll(8), 1 + dice.roll(255)][dice.roll(2)];
        out[12 + dice.roll(len)] ^= change as u8;
    }
    out
}

/// Load a file and export it with small textures. `None` when it is refused.
fn exported(file: &[u8]) -> Option<Vec<u8>> {
    let mut o = fm_tools::store::decode(file, "damaged").ok()?;
    o.name = "damaged".into();
    o.state.paint.resolution = 32;
    let engine = Engine::new(EngineConfig::new(std::env::temp_dir()));
    engine.insert_object_quiet(o).unwrap();
    let glb = fm_tools::tools::export::preview_glb(&engine, &[]);
    glb.ok().map(|g| g.bytes)
}

/// Whether all the numbers of a GLB are finite, in its JSON and in its accessors.
fn is_finite(glb: &[u8]) -> bool {
    fn written(v: &Value) -> bool {
        match v {
            Value::Null => false,
            Value::Array(a) => a.iter().all(written),
            Value::Object(m) => m.values().all(written),
            _ => true,
        }
    }
    let (json, bin) = glb_chunks(glb);
    let accessors = json["accessors"].as_array().unwrap();
    let mut floats = accessors.iter().filter(|a| a["componentType"] == 5126);
    let index = |v: &Value| v.as_u64().unwrap() as usize;
    written(&json)
        && floats.all(|a| {
            let view = &json["bufferViews"][index(&a["bufferView"])];
            let bytes = &bin[index(&view["byteOffset"])..][..index(&view["byteLength"])];
            let mut values = bytes.chunks_exact(4);
            values.all(|b| f32::from_le_bytes(b.try_into().unwrap()).is_finite())
        })
}

/// Damage no check looks for may be refused, load or even panic, which tools survive. It must
/// not stop the process, never end, or write a file that viewers refuse.
#[test]
fn damaged_files_do_no_harm() {
    const FILES: u64 = 200;
    const THREADS: u64 = 8;
    let file = Arc::new(recorded("fixtures/v5.mfo"));
    let (done, wait) = mpsc::channel();
    for thread in 0..THREADS {
        let (file, done) = (file.clone(), done.clone());
        std::thread::spawn(move || {
            for seed in (thread..FILES).step_by(THREADS as usize) {
                let glb = catch_unwind(AssertUnwindSafe(|| exported(&damaged(&file, seed))));
                let glb = glb.ok().flatten();
                done.send((seed, glb.map(|g| is_finite(&g)))).unwrap();
            }
        });
    }
    drop(done);
    let (mut waiting, mut written) = (BTreeSet::from_iter(0..FILES), 0);
    while !waiting.is_empty() {
        // The threads are left behind: nothing can stop them.
        let end = wait.recv_timeout(Duration::from_secs(20));
        let (seed, finite) = end.unwrap_or_else(|_| {
            let first: Vec<_> = waiting.iter().take(THREADS as usize).collect();
            panic!("no end for one of the files {first:?}")
        });
        assert_ne!(finite, Some(false), "file {seed}: a number is not finite");
        waiting.remove(&seed);
        written += finite.is_some() as u64;
    }
    // Most damage only changes a value.
    assert!(written > FILES / 3, "{written}");
}
