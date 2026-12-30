//! M16: PBR maps. First the safety net: what objects saved before them look like, recorded
//! before anything changed. The fixtures and references are never re-blessed.

mod common;
use common::*;
use fm_core::IdList;
use fm_scene::decal::{
    Decal, DecalFill, DecalGeom, DecalImage, DecalShape, ImageMode, ImageSamples,
};
use fm_scene::history::Checkpoint;
use fm_scene::object::ObjectState;
use fm_scene::paint::{
    BevelCurve, EdgeFinish, EdgeOverride, Finish, FinishOverride, MapSet, Maps, PaintKind, PaintOp,
    ReliefFinish, ReliefOverride, SurfaceFinish, SurfaceOverride, Texture,
};
use fm_scene::{Object, Rgba};
use fm_tools::tools::presets;
use fm_tools::tools::render::{paint_material, snapshot};
use fm_tools::{ErrorCode, ToolContext};
use glam::{Mat4, Vec2, Vec3};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Face count of the fixtures, and of their checkpoint "before".
const FACES: usize = 12;
const FACES_BEFORE: usize = 6;

/// Compare the baked color texture with `golden/<reference>.png`.
fn assert_bake_is_recorded(o: &Object, reference: &str) {
    assert_is_recorded(&fm_paint::baked(o), reference);
}

#[test]
fn color_maps_are_unchanged() {
    let o = fixture(4);
    assert_bake_is_recorded(&o, "m16_v4");
    let baked = fm_paint::baked(&o);

    let env = Env::new("m16-color");
    env.engine.insert_object_quiet(o).unwrap();
    env.call("export_glb", json!({"object": "old", "path": "old.glb"}));
    let glb = std::fs::read(env.engine.project_dir().join("old.glb")).unwrap();
    let (doc, bin) = glb_chunks(&glb);
    let materials: Value = serde_json::from_slice(&recorded("fixtures/v4_materials.json")).unwrap();
    assert_eq!(doc["materials"], materials);
    assert_eq!(doc.get("extensionsUsed"), None);
    for m in doc["materials"].as_array().unwrap() {
        assert_eq!(m.get("extras"), None);
    }
    for list in ["images", "textures", "samplers"] {
        assert_eq!(doc[list].as_array().unwrap().len(), 1, "{list}");
    }
    assert_eq!(
        doc["samplers"][0],
        json!({"magFilter": 9729, "minFilter": 9987, "wrapS": 33071, "wrapT": 33071})
    );
    let view = &doc["bufferViews"][doc["images"][0]["bufferView"].as_u64().unwrap() as usize];
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
    let end = start + view["byteLength"].as_u64().unwrap() as usize;
    let image = fm_render::image::decode(&bin[start..end]).unwrap();
    assert_eq!((image.w, image.h), (baked.width, baked.height));
    assert!(image.px == baked.rgba, "the embedded PNG is not the bake");
    let primitives: Vec<&Value> = doc["meshes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|m| m["primitives"].as_array().unwrap())
        .collect();
    assert!(!primitives.is_empty());
    for p in primitives {
        let mut attributes: Vec<&String> = p["attributes"].as_object().unwrap().keys().collect();
        attributes.sort();
        assert_eq!(attributes, ["NORMAL", "POSITION", "TEXCOORD_0"]);
    }
}

#[test]
fn version_3_and_4_files_load_with_their_checkpoints() {
    for v in [3, 4] {
        let o = fixture(v);
        assert_eq!(o.face_count(), FACES, "version {v}");
        assert_bake_is_recorded(&o, &format!("m16_v{v}"));

        let env = Env::new(&format!("m16-load-v{v}"));
        env.engine.insert_object_quiet(o).unwrap();
        env.call("rollback", json!({"object": "old", "name": "before"}));
        env.engine
            .read("old", |o| {
                assert_eq!(o.face_count(), FACES_BEFORE, "version {v}");
                assert_bake_is_recorded(o, &format!("m16_v{v}_before"));
                Ok(())
            })
            .unwrap();
    }
}

/// A decal of one shape that shows an image and sets every relief and material field.
fn image_decal(name: &str, mesh: u32, image: u64) -> Decal {
    Decal {
        name: name.into(),
        mesh,
        to_decal: Mat4::IDENTITY,
        mirrored: None,
        depth: 0.1,
        max_angle: 80.0,
        shapes: vec![DecalShape {
            id: Some("logo".into()),
            geom: DecalGeom::Image {
                image,
                size: Vec2::new(0.2, 0.1),
                mode: ImageMode::Height,
                invert: true,
                smooth: 1.5,
            },
            fill: None,
            opacity: 0.9,
            softness: 0.001,
            clip: None,
            flip: true,
            height: -0.002,
            bevel: 0.001,
            bevel_curve: BevelCurve::CircOut,
            surface: SurfaceOverride {
                metallic: Some(0.8),
                roughness: Some(0.3),
                roughness_variation: Some(0.1),
                emissive: Some(Rgba([9, 8, 7, 255])),
                emissive_strength: Some(4.0),
            },
        }],
    }
}

#[test]
fn version_5_round_trips() {
    let mut o = fixture(4);
    let mesh = *o.state.meshes.keys().next().unwrap();
    let shown = o.add_image(b"shown now".to_vec());
    let kept = o.add_image(b"shown in a checkpoint".to_vec());
    let unused = o.add_image(b"not shown".to_vec());

    let mut state = o.state.clone();
    state.paint.decals.push(image_decal("old_logo", mesh, kept));
    let checkpoint = Checkpoint { state, version: 7 };
    o.history.checkpoints.insert("logo".into(), checkpoint);

    let steel = Rgba([1, 2, 3, 255]);
    let surface = SurfaceOverride {
        metallic: Some(0.1),
        roughness: Some(0.2),
        roughness_variation: Some(0.3),
        emissive: Some(steel),
        emissive_strength: Some(5.0),
    };
    let p = &mut o.state.paint;
    p.maps = Maps::Pbr;
    p.finish = Finish {
        edges: EdgeFinish {
            wear: 0.1,
            wear_tint: steel,
            wear_metallic: 0.2,
            wear_roughness: 0.3,
            round: 0.004,
            ..p.finish.edges
        },
        surface: SurfaceFinish {
            metallic: 0.4,
            roughness: 0.5,
            roughness_variation: 0.6,
            emissive: steel,
            emissive_strength: 7.0,
        },
        relief: ReliefFinish {
            joint: 0.001,
            bevel: 0.002,
            bevel_curve: BevelCurve::CubicIn,
            grain: 0.003,
            grain_scale: 0.02,
            cavity: 0.7,
        },
        ..p.finish
    };
    let mut op = PaintOp::new(None, PaintKind::Fill { color: steel });
    op.finish = FinishOverride {
        edges: EdgeOverride {
            wear: Some(0.6),
            wear_tint: Some(steel),
            wear_metallic: Some(0.7),
            wear_roughness: Some(0.8),
            round: Some(0.009),
            ..Default::default()
        },
        surface,
        relief: ReliefOverride {
            joint: Some(0.01),
            bevel: Some(0.02),
            bevel_curve: Some(BevelCurve::Linear),
            grain: Some(0.03),
            grain_scale: Some(0.04),
            cavity: Some(0.05),
        },
        ..Default::default()
    };
    p.ops.push(op);
    p.find_or_add_material(steel, &surface).unwrap();
    p.decals.push(image_decal("logo", mesh, shown));
    let mut painted = image_decal("painted", mesh, shown);
    painted.shapes[0].fill = Some(DecalFill::Flat(steel));
    p.decals.push(painted);

    let bytes = fm_tools::store::encode(&o).unwrap();
    assert_eq!(bytes[8..12], 5u32.to_le_bytes());
    // Undo may still bring the unused image back in the live object.
    assert!(o.images.contains_key(&unused));

    let back = fm_tools::store::decode(&bytes, "test").unwrap();
    assert_eq!(back.state, o.state);
    assert_eq!(back.history.checkpoints.len(), o.history.checkpoints.len());
    for (name, c) in &o.history.checkpoints {
        let b = &back.history.checkpoints[name];
        assert_eq!((&b.state, b.version), (&c.state, c.version), "{name}");
    }
    assert_eq!(back.images.len(), 2);
    assert_eq!(back.images[&shown], o.images[&shown]);
    assert_eq!(back.images[&kept], o.images[&kept]);
}

#[test]
fn decoded_pixels_are_not_part_of_an_image() {
    let a = DecalImage::new(b"png".to_vec());
    let b = a.clone();
    let samples = ImageSamples {
        w: 1,
        h: 1,
        v: vec![1.0],
        distance: Default::default(),
    };
    a.samples.set(Arc::new(samples)).unwrap();
    assert_eq!(a, b);
}

/// An unwrapped 1 m box "box", in palette mode. Returns its faces by name.
fn unwrapped_box(env: &Env, segments: u32) -> Value {
    env.call("create_object", json!({"object": "box"}));
    let b = env.call(
        "create_box",
        json!({"object": "box", "size": [1, 1, 1], "segments": [segments, segments, segments]}),
    );
    env.call("unwrap", json!({"object": "box", "method": "box"}));
    b.json["faces"].clone()
}

/// The same box in texture mode with these maps, painted grey.
fn textured_box(env: &Env, maps: &str) -> Value {
    let faces = unwrapped_box(env, 1);
    let r = env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "resolution": 64, "maps": maps}),
    );
    assert_eq!(r.json["maps"], maps);
    paint(env, json!({"all": true}), json!({"color": "#808080"}));
    faces
}

/// Call `paint_faces` on the box with `with` (a color or a palette index).
fn paint(env: &Env, selector: Value, with: Value) -> Value {
    let mut args = json!({"object": "box", "selector": selector});
    args.as_object_mut()
        .unwrap()
        .extend(with.as_object().unwrap().clone());
    env.call("paint_faces", args).json
}

fn state(env: &Env) -> (ObjectState, u64) {
    env.engine
        .read("box", |o| Ok((o.state.clone(), o.version)))
        .unwrap()
}

/// The paint slot shared by the faces `ids` of the box.
fn slot(s: &ObjectState, ids: &Value) -> u16 {
    let mesh = s.meshes.values().next().unwrap();
    let faces = IdList::parse(ids.as_str().unwrap()).unwrap().sorted();
    let slots: BTreeSet<u16> = faces
        .iter()
        .map(|f| mesh.face(*f).unwrap().paint.unwrap())
        .collect();
    assert_eq!(slots.len(), 1, "faces {ids} have different paints");
    *slots.first().unwrap()
}

/// The operation shown by the faces `ids` of the box (texture mode).
fn op(env: &Env, ids: &Value) -> PaintOp {
    let (s, _) = state(env);
    s.paint.ops[slot(&s, ids) as usize].clone()
}

#[test]
fn settings_without_effect_are_reported() {
    let env = Env::new("m16-unused");
    let faces = textured_box(&env, "color");
    let finish = |args: Value| {
        let mut a = json!({"object": "box"});
        a.as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        env.call("set_finish", a).json
    };
    let first = |r: &Value| r["warnings"][0].as_str().unwrap_or_default().to_string();

    let r = finish(json!({"surface": {"metallic": 1}}));
    let w = first(&r);
    assert!(
        w.contains("surface.metallic") && w.contains("maps=\"pbr\""),
        "{w}"
    );
    assert_eq!(r["finish"]["surface"]["metallic"], 1.0);
    assert_eq!(state(&env).0.paint.finish.surface.metallic, 1.0);

    // Every setting of the call that does nothing is named, and only those.
    let w = first(&finish(json!({
        "selector": faces["top"],
        "edges": {"wear": 0.5, "wear_tint": "#FFFFFF", "wear_metallic": 1, "wear_roughness": 0.2,
                  "round": 0.15, "highlight": 0.2, "width": 0.2},
        "surface": {"roughness": 0.4, "roughness_variation": 0.1, "emissive": "#FF0000", "emissive_strength": 3},
        "relief": {"joint": 0.004, "bevel": 0.002, "bevel_curve": "circ_out", "grain": 0.0005,
                   "grain_scale": 0.02, "cavity": 0.3},
        "ao": {"tint": "#000000"},
    })));
    for field in [
        "edges.wear,",
        "edges.wear_tint",
        "edges.wear_metallic",
        "edges.wear_roughness",
        "edges.round",
        "surface.roughness,",
        "surface.roughness_variation",
        "surface.emissive,",
        "surface.emissive_strength",
        "relief.joint",
        "relief.bevel,",
        "relief.bevel_curve",
        "relief.grain,",
        "relief.grain_scale",
        "relief.cavity",
    ] {
        assert!(w.contains(field), "{field} missing from: {w}");
    }
    for field in ["highlight", "edges.width", "ao.", "surface.metallic"] {
        assert!(!w.contains(field), "{field} should not be in: {w}");
    }
    let (s, version) = state(&env);
    let relief = s.paint.ops[slot(&s, &faces["top"]) as usize].finish.relief;
    assert_eq!(relief.bevel_curve, Some(BevelCurve::CircOut));
    assert_eq!(relief.grain, Some(0.0005));

    // The switch alone changes: nothing stored is lost, and nothing stored before is reported.
    let r = env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "maps": "pbr"}),
    );
    assert_eq!(r.json["maps"], "pbr");
    let (after, v) = state(&env);
    assert_eq!(after.paint.maps, Maps::Pbr);
    assert_eq!((after.paint.finish, v), (s.paint.finish, version + 1));
    assert_eq!(after.paint.ops, s.paint.ops);

    let r = finish(json!({"surface": {"metallic": 1}, "relief": {"grain": 0.0005}}));
    assert_eq!(r.get("warnings"), None);
    assert_eq!(r["finish"]["relief"]["grain"], 0.0005);
    let w = first(&finish(json!({
        "edges": {"highlight": 0.5, "highlight_tint": "#FFFFFF", "crease": 0.3, "crease_tint": "#000000",
                  "width": 0.2},
        "ao": {"strength": 0.5, "tint": "#000000"},
    })));
    for field in [
        "edges.highlight,",
        "edges.highlight_tint",
        "edges.crease_tint",
        "ao.tint",
        "maps=\"color\"",
    ] {
        assert!(w.contains(field), "{field} missing from: {w}");
    }
    for field in ["edges.crease,", "ao.strength", "width"] {
        assert!(!w.contains(field), "{field} should not be in: {w}");
    }

    // Leaving `maps` out keeps it.
    let r = env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture"}),
    );
    assert_eq!(r.json["maps"], "pbr");
}

#[test]
fn a_new_color_keeps_the_metal_and_a_preset_replaces_it() {
    let env = Env::new("m16-repaint");
    let faces = textured_box(&env, "pbr");
    let r = paint(&env, faces["front"].clone(), json!({"color": "#909090"}));
    assert_eq!(r.get("kept_material"), None);
    env.call(
        "set_finish",
        json!({"object": "box", "selector": faces["top"], "surface": {"metallic": 1},
               "relief": {"joint": 0.01, "cavity": 0.9, "grain": 0.003},
               "edges": {"highlight": 0.8, "wear": 0.5, "round": 0.02}}),
    );
    let before = op(&env, &faces["top"]).finish;

    let r = paint(&env, faces["top"].clone(), json!({"color": "#C02020"}));
    assert_eq!(r["kept_material"], true);
    assert_eq!(op(&env, &faces["top"]).finish, before);
    assert_eq!(before.surface.metallic, Some(1.0));
    assert_eq!(before.edges.highlight, Some(0.8));
    for (tool, args) in [
        (
            "paint_gradient",
            json!({"from": "#C02020", "to": "#802020", "axis": "x"}),
        ),
        (
            "paint_noise",
            json!({"base": "#C02020", "variation": 0.2, "scale": 0.3}),
        ),
        (
            "paint_ramp",
            json!({"colors": ["#C02020", "#802020"], "scale": 0.3}),
        ),
        (
            "paint_pattern",
            json!({"pattern": "tiles", "size": [0.3, 0.3], "colors": ["#C02020"]}),
        ),
    ] {
        let mut a = args;
        a["object"] = json!("box");
        // One of the faces has no material: the other one is reported all the same.
        a["selector"] = json!({"any_of": [faces["top"], faces["front"]]});
        assert_eq!(env.call(tool, a).json["kept_material"], true, "{tool}");
        assert_eq!(op(&env, &faces["top"]).finish, before, "{tool}");
        assert!(op(&env, &faces["front"]).finish.is_empty(), "{tool}");
    }

    let r = env.call(
        "paint_material",
        json!({"object": "box", "selector": faces["top"], "preset": "fabric"}),
    );
    assert_eq!(r.json.get("kept_material"), None);
    // The preset sets a highlight, which these maps do not use. (At 64 px it has another warning.)
    let warnings = r.json.get("warnings").unwrap_or(&Value::Null).to_string();
    assert!(
        !warnings.contains("maps="),
        "presets do not warn: {warnings}"
    );
    let after = op(&env, &faces["top"]).finish;
    let (s, _) = state(&env);
    let resolved = s.paint.finish.resolve(&after);
    // All of the material is the preset's, none of which the faces had.
    let (_, preset) = presets::expand("fabric", None, 1.0, 0).unwrap();
    let alone = Finish::default().resolve(&preset);
    let had = s.paint.finish.resolve(&before);
    assert_ne!(had.relief.grain, alone.relief.grain);
    assert_ne!(had.edges.round, alone.edges.round);
    assert_eq!(resolved.surface, alone.surface);
    assert_eq!(resolved.relief, alone.relief);
    assert_eq!(resolved.edges.wear, alone.edges.wear);
    assert_eq!(resolved.edges.round, alone.edges.round);
    assert_eq!(after.edges.highlight, Some(0.15));
}

#[test]
fn kept_material_counts_the_defaults_of_the_object() {
    let env = Env::new("m16-kept-defaults");
    let faces = textured_box(&env, "pbr");
    let finish = |args: Value| {
        let mut a = args;
        a["object"] = json!("box");
        env.call("set_finish", a);
    };
    finish(json!({"surface": {"metallic": 1}}));
    let r = paint(&env, faces["front"].clone(), json!({"color": "#6B4A30"}));
    assert_eq!(r["kept_material"], true, "brown metal");

    finish(json!({"selector": faces["top"], "surface": {"metallic": 0}}));
    let r = paint(&env, faces["top"].clone(), json!({"color": "#6B4A30"}));
    assert_eq!(r.get("kept_material"), None, "a plain face");

    // An entry replaces the surface, whoever set it, and nothing else.
    let entry = env.call(
        "set_palette_color",
        json!({"object": "box", "color": "#123456"}),
    );
    let i = json!({"palette_index": entry.json["index"]});
    let r = paint(&env, faces["front"].clone(), i.clone());
    assert_eq!(r.get("kept_material"), None, "the metal is gone");
    for keep in [
        json!({"edges": {"round": 0.01}}),
        json!({"edges": {"wear": 0.5}}),
        json!({"relief": {"grain": 0.001}}),
    ] {
        finish(json!({"reset": true}));
        finish(keep.clone());
        let r = paint(&env, faces["front"].clone(), i.clone());
        assert_eq!(r["kept_material"], true, "{keep}");
    }
}

#[test]
fn a_preset_ignores_the_material_of_the_object() {
    let env = Env::new("m16-preset-defaults");
    let faces = textured_box(&env, "pbr");
    env.call(
        "set_finish",
        json!({"object": "box", "surface": {"metallic": 1, "emissive": "#FF0000"},
               "relief": {"joint": 0.01, "cavity": 0.9, "grain": 0.003},
               "edges": {"wear": 0.5, "round": 0.02, "angle": 50}}),
    );
    let r = env.call(
        "paint_material",
        json!({"object": "box", "selector": faces["top"], "preset": "fabric"}),
    );
    let (_, preset) = presets::expand("fabric", None, 1.0, 0).unwrap();
    let alone = Finish::default().resolve(&preset);
    let shown = state(&env)
        .0
        .paint
        .finish
        .resolve(&op(&env, &faces["top"]).finish);
    assert_eq!(shown.surface, alone.surface);
    assert_eq!(shown.relief, alone.relief);
    // The edges keep following the object for what is not material.
    let edges = EdgeFinish {
        angle: 50.0,
        ..alone.edges
    };
    assert_eq!(shown.edges, edges);
    // Only the preset's own finish is echoed, not the values that shield it.
    let echoed = r.json["finish"].to_string();
    assert!(echoed.contains("grain"), "{echoed}");
    for hidden in ["emissive", "joint", "wear"] {
        assert!(!echoed.contains(hidden), "{hidden} in {echoed}");
    }
}

/// With color maps, the material that came with a preset changes nothing later: the answers,
/// the palette and its GLB are those of the colors alone.
#[test]
fn color_maps_ignore_the_material_of_a_preset() {
    let red = json!({"color": "#C02020"});
    // Paint two faces with `first`, one of them again in the red of a plain face, then switch.
    let run = |name: &str, maps: &str, to: Value, first: &dyn Fn(&Env, &Value)| {
        let env = Env::new(&format!("m16-preset-palette-{name}"));
        let faces = textured_box(&env, maps);
        first(&env, &faces);
        let on_plain = paint(&env, faces["front"].clone(), red.clone());
        assert_eq!(on_plain.get("kept_material"), None);
        let kept = paint(&env, faces["top"].clone(), red.clone());
        let kept = kept.get("kept_material").is_some();
        let colors = env.engine.read("box", |o| {
            let mesh = o.state.meshes.keys().next().unwrap();
            Ok(fm_paint::face_colors(o, *mesh))
        });
        env.call("set_paint_mode", to);
        env.call("export_glb", json!({"object": "box", "path": "box.glb"}));
        let glb = std::fs::read(env.engine.project_dir().join("box.glb")).unwrap();
        (kept, colors.unwrap(), state(&env).0.paint, glb)
    };
    let with_presets = |env: &Env, faces: &Value| {
        for (face, preset) in [("top", "bare_metal"), ("left", "painted_metal")] {
            let a = json!({"object": "box", "selector": faces[face], "preset": preset});
            env.call("paint_material", a);
        }
    };
    let to = |maps: Option<&str>| {
        let mut a = json!({"object": "box", "mode": "palette"});
        if let Some(maps) = maps {
            a["maps"] = json!(maps);
        }
        a
    };
    // The maps after the call are what counts.
    let (kept, colors, paint_a, glb_a) = run("a", "color", to(None), &with_presets);
    assert!(!kept);
    let (kept, _, paint_b, glb_b) = run("b", "pbr", to(Some("color")), &with_presets);
    assert!(kept);
    let (_, _, plain, glb) = run("c", "color", to(None), &|env, faces| {
        let ids = IdList::parse(faces["left"].as_str().unwrap()).unwrap();
        let color = colors[&ids.sorted()[0]].hex();
        paint(env, faces["left"].clone(), json!({"color": color}));
    });
    assert_eq!(plain.palette.len(), 3);
    for (paint, exported) in [(paint_a, glb_a), (paint_b, glb_b)] {
        assert_eq!(paint.palette, plain.palette);
        assert!(paint.palette_surface.is_empty());
        assert!(exported == glb, "another GLB");
    }
    for (name, from, maps) in [("d", "color", Some("pbr")), ("e", "pbr", None)] {
        let (_, _, paint, _) = run(name, from, to(maps), &with_presets);
        // Red metal and plain red are two entries.
        assert_eq!(paint.palette.len(), 4, "{name}");
        let metals = paint.palette_surface.values();
        let metals = metals.filter(|s| s.metallic == Some(1.0)).count();
        assert_eq!(metals, 1, "{name}");
    }
}

#[test]
fn a_large_preset_has_lengths_that_set_finish_accepts() {
    let env = Env::new("m16-preset-large");
    let faces = textured_box(&env, "pbr");
    for preset in presets::NAMES {
        let r = env.call(
            "paint_material",
            json!({"object": "box", "selector": faces["top"], "preset": preset, "scale": 100}),
        );
        let ov = &r.json["finish"];
        let mut again = json!({"object": "box", "selector": faces["top"],
                               "edges": {"round": ov["edges"]["round"]}});
        if let Some(relief) = ov.get("relief") {
            again["relief"] = relief.clone();
        }
        env.call("set_finish", again);
    }
    let (_, large) = presets::expand("rough_stone", None, 100.0, 0).unwrap();
    let (_, normal) = presets::expand("rough_stone", None, 1.0, 0).unwrap();
    assert_eq!(large.edges.round, Some(1.0));
    assert_eq!(large.relief.grain, Some(1.0));
    // What color maps show keeps its size.
    assert_eq!(large.edges.width, normal.edges.width.map(|w| w * 100.0));
}

/// The 1 m crate of [`presets_fit_a_crate`] and others, unwrapped, packed and in texture mode.
fn packed_crate(env: &Env, method: &str, maps: &str) {
    env.call("create_object", json!({"object": "crate"}));
    env.call("create_box", json!({"object": "crate", "size": [1, 1, 1]}));
    env.call("unwrap", json!({"object": "crate", "method": method}));
    env.call("pack_uvs", json!({"object": "crate"}));
    env.call(
        "set_paint_mode",
        json!({"object": "crate", "mode": "texture", "resolution": 1024, "maps": maps}),
    );
}

fn use_preset(env: &Env, object: &str, preset: &str) -> Value {
    let args = json!({"object": object, "selector": {"all": true}, "preset": preset});
    env.call("paint_material", args).json
}

#[test]
fn new_presets_ask_for_pbr() {
    let env = Env::new("m16-presets-color");
    packed_crate(&env, "box", "color");
    for preset in presets::NAMES {
        let w = warnings(&use_preset(&env, "crate", preset));
        if presets::needs_pbr(preset) {
            assert_eq!(w.len(), 1, "{preset}: {w:?}");
            assert!(w[0].contains(preset), "{w:?}");
            assert!(
                w[0].contains("maps=\"pbr\"") && w[0].contains("set_paint_mode"),
                "{w:?}"
            );
        } else {
            assert_eq!(w, [""; 0], "{preset}");
        }
    }
    env.call(
        "set_paint_mode",
        json!({"object": "crate", "mode": "texture", "maps": "pbr"}),
    );
    assert_eq!(warnings(&use_preset(&env, "crate", "bare_metal")), [""; 0]);
}

#[test]
fn presets_fit_a_crate() {
    let env = Env::new("m16-presets-fit");
    for method in ["auto", "box"] {
        packed_crate(&env, method, "pbr");
        for preset in presets::NAMES {
            let w = warnings(&use_preset(&env, "crate", preset));
            // The gaps of the planks are 8 mm wide in the color too.
            let joints =
                *preset == "wood_planks" && w.len() == 1 && w[0].contains("joint of planks");
            assert!(joints || w.is_empty(), "{preset}, {method}: {w:?}");
        }
        env.call("delete_object", json!({"object": "crate"}));
    }
}

#[test]
fn palette_entries_carry_their_material() {
    let env = Env::new("m16-palette");
    let faces = unwrapped_box(&env, 1);
    let set_color = |args: Value| {
        let mut a = json!({"object": "box"});
        a.as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        env.call("set_palette_color", a).json
    };
    // In color maps the material is stored and reported, under the names of this tool.
    let r = set_color(json!({"color": "#C0C0C0", "metallic": 1, "roughness": 0.3}));
    let metal = r["index"].clone();
    assert_eq!(r["material"], json!({"metallic": 1.0, "roughness": 0.3}));
    let w = r["warnings"][0].as_str().unwrap();
    assert!(
        w.contains("metallic, roughness") && w.contains("maps=\"pbr\"") && !w.contains("surface."),
        "{w}"
    );
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "palette", "maps": "pbr"}),
    );
    // Asking for the same entry again finds it; the same color without material is another.
    let r = set_color(json!({"color": "#C0C0C0", "metallic": 1, "roughness": 0.3}));
    assert_eq!(
        (&r["index"], r.get("warnings")),
        (&metal, None),
        "found again, nothing unused"
    );
    let plain = set_color(json!({"color": "#C0C0C0", "metallic": 0}));
    assert_ne!(plain["index"], metal);
    assert_eq!(plain.get("material"), None);
    // Painting by color finds the metal, which came first: the response says so.
    assert_eq!(r.get("note"), None);
    let note = plain["note"].as_str().unwrap();
    assert!(
        note.contains("uses entry 0") && note.contains("palette_index 1"),
        "{note}"
    );
    let r = paint(&env, faces["bottom"].clone(), json!({"color": "#C0C0C0"}));
    assert_eq!(r["palette_index"], metal);
    // An index changes what is given and keeps the rest; default values are no material.
    let r = set_color(
        json!({"index": 2, "color": "#FF8000", "emissive": "#FF8000", "emissive_strength": 5}),
    );
    assert_eq!(
        r["material"],
        json!({"emissive": "#FF8000", "emissive_strength": 5.0})
    );
    let r = set_color(json!({"index": 2, "color": "#FF0000", "emissive_strength": 2}));
    assert_eq!(
        r["material"],
        json!({"emissive": "#FF8000", "emissive_strength": 2.0})
    );
    let r = set_color(
        json!({"index": 2, "color": "#FF0000", "emissive": "#000000", "emissive_strength": 1}),
    );
    assert_eq!(r.get("material"), None);
    let palette = env.call("get_palette", json!({"object": "box"})).json;
    assert_eq!(
        palette["colors"][0]["material"],
        json!({"metallic": 1.0, "roughness": 0.3})
    );
    assert_eq!(palette["colors"][1].get("material"), None);
    assert_eq!(palette["colors"][2].get("material"), None);

    paint(&env, faces["top"].clone(), json!({"palette_index": metal}));
    let mode = |mode: &str| {
        env.call("set_paint_mode", json!({"object": "box", "mode": mode}));
    };
    mode("texture");
    let top = op(&env, &faces["top"]).finish;
    assert_eq!(top.surface.metallic, Some(1.0));
    assert_eq!(top.surface.roughness, Some(0.3));

    // An index applies the entry's material, or its absence, and keeps the other settings.
    env.call(
        "set_finish",
        json!({"object": "box", "selector": faces["top"], "surface": {"roughness_variation": 0.2},
               "edges": {"highlight": 0.8}}),
    );
    paint(&env, faces["front"].clone(), json!({"color": "#123456"}));
    let r = paint(
        &env,
        faces["front"].clone(),
        json!({"palette_index": metal}),
    );
    assert_eq!(r.get("kept_material"), None);
    assert_eq!(op(&env, &faces["front"]).finish, top);
    let r = paint(&env, faces["back"].clone(), json!({"palette_index": metal}));
    assert_eq!(r.get("kept_material"), None);
    env.call(
        "set_finish",
        json!({"object": "box", "selector": faces["back"], "edges": {"highlight": 0.4, "round": 0.01}}),
    );
    let r = paint(
        &env,
        faces["back"].clone(),
        json!({"palette_index": plain["index"]}),
    );
    assert_eq!(r["kept_material"], true, "the rounding stays");
    let back = op(&env, &faces["back"]).finish;
    assert!(back.surface.is_empty());
    assert_eq!(back.edges.highlight, Some(0.4));
    // A plain face of the same color, never painted before.
    paint(&env, faces["left"].clone(), json!({"color": "#C0C0C0"}));

    mode("palette");
    let (s, _) = state(&env);
    let top = slot(&s, &faces["top"]);
    assert_eq!(json!(top), metal, "roughness_variation is dropped");
    assert_eq!(slot(&s, &faces["front"]), top);
    let left = slot(&s, &faces["left"]);
    assert_eq!(json!(left), plain["index"]);
    assert_eq!(slot(&s, &faces["back"]), left);
    assert_eq!(s.paint.palette_surface[&top].metallic, Some(1.0));
    assert_eq!(
        s.paint.palette[top as usize],
        s.paint.palette[left as usize]
    );
    assert!(!s.paint.palette_surface.contains_key(&left));
}

#[test]
fn object_defaults_reach_the_palette() {
    let env = Env::new("m16-palette-defaults");
    let faces = textured_box(&env, "pbr");
    env.call(
        "set_finish",
        json!({"object": "box", "surface": {"metallic": 1, "roughness": 0.2}}),
    );
    env.call(
        "set_finish",
        json!({"object": "box", "selector": faces["top"], "surface": {"roughness": 1}}),
    );
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "palette"}),
    );
    let (s, _) = state(&env);
    let material = |f: &str| s.paint.palette_surface[&slot(&s, &faces[f])];
    assert_eq!(
        material("front"),
        SurfaceOverride {
            metallic: Some(1.0),
            roughness: Some(0.2),
            ..Default::default()
        }
    );
    // Only what differs from the plain material is kept.
    assert_eq!(
        material("top"),
        SurfaceOverride {
            metallic: Some(1.0),
            ..Default::default()
        }
    );
}

#[test]
fn a_plain_entry_stays_plain_on_a_metal_object() {
    let env = Env::new("m16-palette-plain");
    let faces = textured_box(&env, "pbr");
    let metal = json!({"metallic": 1, "roughness": 0.2, "roughness_variation": 0.1,
                       "emissive": "#FF0000", "emissive_strength": 3});
    env.call("set_finish", json!({"object": "box", "surface": metal}));
    let plain = json!({"metallic": 0, "roughness": 1, "roughness_variation": 0,
                       "emissive": "#000000", "emissive_strength": 1});
    env.call(
        "set_finish",
        json!({"object": "box", "selector": faces["top"], "surface": plain}),
    );
    let surface = |ids: &Value| {
        let op = op(&env, ids);
        state(&env).0.paint.finish.resolve(&op.finish).surface
    };
    let metal = SurfaceFinish {
        // An entry has no roughness variation.
        roughness_variation: 0.0,
        ..surface(&faces["front"])
    };
    assert_eq!(metal.metallic, 1.0);
    for mode in ["palette", "texture"] {
        env.call("set_paint_mode", json!({"object": "box", "mode": mode}));
    }
    assert_eq!(surface(&faces["top"]), SurfaceFinish::default());
    assert_eq!(surface(&faces["front"]), metal);

    let i = env
        .call(
            "set_palette_color",
            json!({"object": "box", "color": "#123456"}),
        )
        .json["index"]
        .clone();
    paint(&env, faces["front"].clone(), json!({"palette_index": i}));
    assert_eq!(surface(&faces["front"]), SurfaceFinish::default());
}

#[test]
fn too_many_materials_for_a_palette_change_nothing() {
    let env = Env::new("m16-palette-full");
    unwrapped_box(&env, 7);
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "resolution": 64}),
    );
    // One color and `n` materials, one per face.
    let paint_materials = |n: usize| {
        env.engine
            .mutate(&ToolContext::new(&env.engine), "box", |o| {
                o.state.paint.ops = (0..n)
                    .map(|i| {
                        let color = Rgba([90, 90, 90, 255]);
                        let mut op = PaintOp::new(None, PaintKind::Fill { color });
                        op.finish.surface.metallic = Some(i as f32 / n as f32);
                        op
                    })
                    .collect();
                let mesh = o.mesh_mut(o.root());
                for (i, f) in mesh.face_ids().into_iter().enumerate() {
                    mesh.face_mut(f).unwrap().paint = (i < n).then_some(i as u16);
                }
                Ok(())
            })
            .unwrap();
    };
    paint_materials(257);
    let before = state(&env);
    let to_palette = json!({"object": "box", "mode": "palette", "maps": "pbr"});
    let e = env.err("set_paint_mode", to_palette.clone());
    assert_eq!(e.code, ErrorCode::PaletteFull);
    assert_eq!(state(&env), before);

    paint_materials(256);
    let r = env.call("set_paint_mode", to_palette).json;
    assert_eq!(r["palette_colors"], 256);
}

#[test]
fn material_values_are_checked() {
    let env = Env::new("m16-ranges");
    let faces = textured_box(&env, "pbr");
    env.call(
        "set_palette_color",
        json!({"object": "box", "color": "#808080"}),
    );
    let before = state(&env);
    // JSON has no NaN; a number too large for an f32 becomes infinite.
    // (NaN itself is checked in the unit tests of `finish.rs`.)
    let huge = 1e300;
    for (section, field, bad) in [
        ("surface", "metallic", json!(1.5)),
        ("surface", "metallic", json!(-0.1)),
        ("surface", "roughness", json!(huge)),
        ("surface", "roughness_variation", json!(2)),
        ("surface", "emissive", json!("red")),
        ("surface", "emissive_strength", json!(101)),
        ("relief", "joint", json!(-1)),
        ("relief", "bevel", json!(1.1)),
        ("relief", "grain", json!(-0.001)),
        ("relief", "grain_scale", json!(0)),
        ("relief", "grain_scale", json!(1001)),
        ("relief", "cavity", json!(1.1)),
        ("edges", "wear", json!(1.1)),
        ("edges", "wear_tint", json!("white")),
        ("edges", "wear_metallic", json!(-1)),
        ("edges", "wear_roughness", json!(huge)),
        ("edges", "round", json!(1.1)),
    ] {
        for scope in [json!({}), json!({"selector": faces["top"]})] {
            let mut args = scope;
            args["object"] = json!("box");
            args[section] = json!({ field: bad });
            let e = env.err("set_finish", args);
            assert_eq!(e.code, ErrorCode::InvalidArgument, "{section}.{field}");
            assert!(
                e.message.contains(&format!("{section}.{field}")),
                "{}",
                e.message
            );
        }
        if section == "surface" && field != "roughness_variation" {
            let mut args = json!({"object": "box", "index": 0, "color": "#FFFFFF"});
            args[field] = bad;
            let e = env.err("set_palette_color", args);
            assert_eq!(e.code, ErrorCode::InvalidArgument, "{field}");
            assert!(e.message.starts_with(field), "{}", e.message);
        }
    }
    env.err(
        "set_finish",
        json!({"object": "box", "relief": {"bevel_curve": "round"}}),
    );
    assert_eq!(state(&env), before);
}

/// Viewers shrink the texture, and its islands take the color of what is around them.
#[test]
fn the_border_of_the_islands_follows_the_resolution() {
    let env = Env::new("m16-border");
    env.call("create_object", json!({"object": "box"}));
    env.call("create_box", json!({"object": "box", "size": [1, 1, 1]}));
    env.call("unwrap", json!({"object": "box", "method": "box"}));
    let border = |tool: &str, with: Value| {
        let mut args = json!({"object": "box"});
        if tool == "set_paint_mode" {
            args["mode"] = json!("texture");
        }
        let with = with.as_object().unwrap().clone();
        args.as_object_mut().unwrap().extend(with);
        let shown = env.call(tool, args).json["padding_px"].clone();
        assert_eq!(shown, state(&env).0.paint.padding);
        shown
    };
    // Color maps keep theirs, whatever the resolution.
    assert_eq!(border("set_paint_mode", json!({"resolution": 2048})), 4);
    assert_eq!(border("bake_texture", json!({"resolution": 4096})), 4);
    assert_eq!(border("set_paint_mode", json!({"resolution": 2048})), 4);
    // Turning pbr on at the same resolution, then changing it.
    assert_eq!(border("set_paint_mode", json!({"maps": "pbr"})), 8);
    for (resolution, px) in [(4096, 16), (1024, 4), (2048, 8), (64, 4), (4096, 16)] {
        assert_eq!(
            border("bake_texture", json!({"resolution": resolution})),
            px
        );
    }
    assert_eq!(border("set_paint_mode", json!({"resolution": 512})), 4);
    assert_eq!(border("set_paint_mode", json!({"resolution": 4096})), 16);
    // One that was given stays, unless it is the default of that resolution.
    let given = json!({"resolution": 2048, "padding_px": 6});
    assert_eq!(border("bake_texture", given), 6);
    assert_eq!(border("bake_texture", json!({"resolution": 4096})), 6);
    assert_eq!(border("set_paint_mode", json!({"maps": "color"})), 6);
    assert_eq!(border("set_paint_mode", json!({"maps": "pbr"})), 6);
    let given = json!({"resolution": 4096, "padding_px": 4});
    assert_eq!(border("set_paint_mode", given), 4);
    // Nothing changes, so neither does the border: files made before this rule bake as they did.
    let same = json!({"maps": "pbr", "resolution": 4096});
    assert_eq!(border("set_paint_mode", same), 4);
    assert_eq!(border("bake_texture", json!({"resolution": 4096})), 4);
    assert_eq!(border("bake_texture", json!({})), 4);
}

#[test]
fn bake_texture_lists_the_textures() {
    let env = Env::new("m16-bake-maps");
    let faces = textured_box(&env, "color");
    let finish = |args: Value| {
        let mut a = json!({"object": "box"});
        a.as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        env.call("set_finish", a).json
    };
    let maps = || env.call("bake_texture", json!({"object": "box"})).json["textures"].clone();
    // A uniform metal is two factors, and color maps have a single texture anyway.
    finish(json!({"surface": {"metallic": 1, "roughness": 0.3}}));
    assert_eq!(maps(), json!(["color"]));
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "maps": "pbr"}),
    );
    assert_eq!(maps(), json!(["color"]));
    finish(json!({
        "selector": faces["top"],
        "surface": {"metallic": 0, "emissive": "#FF0000"}
    }));
    assert_eq!(
        maps(),
        json!(["color", "occlusion_roughness_metallic", "emissive"])
    );
    // The warning on thin bands follows what these maps show: wear, not the highlight.
    let r = finish(json!({"edges": {"highlight": 1, "width": 0.001}}));
    assert!(
        !r["warnings"].to_string().contains("texels"),
        "{}",
        r["warnings"]
    );
    let r = finish(json!({"edges": {"wear": 1}}));
    assert!(r["warnings"].to_string().contains("texels"), "{r}");
}

#[test]
fn render_texture_shows_the_material_channels() {
    let env = Env::new("m16-channels");
    unwrapped_box(&env, 1);
    let args = |ch: &str| json!({"object": "box", "channel": ch, "show_islands": false});
    // The pixel values of the image, without repeats.
    let shown = |ch: &str| -> BTreeSet<[u8; 4]> {
        let r = env.call("render_texture", args(ch));
        assert_eq!(r.json["channel"], ch);
        let image = fm_render::image::decode(&r.images[0].png).unwrap();
        image.px.into_iter().collect()
    };
    let refused = |ch: &str, hint: &str| {
        let e = env.err("render_texture", args(ch));
        assert_eq!(e.code, ErrorCode::ModeUnsupported, "{ch}");
        let given = e.hint.unwrap_or_default();
        assert!(given.contains(hint), "{ch}: {given}");
    };
    let set = |mode: &str, maps: &str| {
        let a = json!({"object": "box", "mode": mode, "maps": maps, "resolution": 64});
        env.call("set_paint_mode", a);
    };
    let grey = |v: u8| [v, v, v, 255];
    let all = ["roughness", "metallic", "occlusion", "emissive", "normal"];

    env.call(
        "set_palette_color",
        json!({"object": "box", "color": "#C0C0C0", "metallic": 1, "roughness": 0.2, "emissive": "#00FF00"}),
    );
    paint(&env, json!({"all": true}), json!({"palette_index": 0}));
    all.iter().for_each(|ch| refused(ch, "maps=\"pbr\""));
    set("palette", "pbr");
    refused("occlusion", "mode=\"texture\"");
    refused("normal", "mode=\"texture\"");
    assert_eq!(shown("roughness"), [grey(51)].into());
    assert_eq!(shown("metallic"), [grey(255)].into());
    assert_eq!(shown("emissive"), [grey(0), [0, 255, 0, 255]].into());

    set("texture", "pbr");
    assert_eq!(shown("roughness"), [grey(51)].into());
    assert_eq!(shown("occlusion"), [grey(255)].into());
    // Without relief, the normal of the surface everywhere.
    assert_eq!(shown("normal"), [[128, 128, 255, 255]].into());
    assert!(shown("emissive").contains(&[0, 255, 0, 255]));
    set("texture", "color");
    all.iter().for_each(|ch| refused(ch, "maps=\"pbr\""));
}

#[test]
fn relief_makes_a_normal_map() {
    let env = Env::new("m16-normal-map");
    let top = decal_box(&env, "pbr");
    let baked = || env.call("bake_texture", json!({"object": "box"})).json["textures"].clone();
    assert_eq!(baked(), json!(["color"]));
    mark(
        &env,
        top,
        json!([small_square(json!({"height": -0.03, "bevel": 0.05}))]),
    );
    assert!(baked().as_array().unwrap().contains(&json!("normal")));
    let args = json!({"object": "box", "channel": "normal", "show_islands": false});
    let r = env.call("render_texture", args);
    let image = fm_render::image::decode(&r.images[0].png).unwrap();
    let normal = maps_of(&env).normal.clone().unwrap();
    let shown: BTreeSet<[u8; 4]> = image.px.into_iter().collect();
    let stored: BTreeSet<[u8; 4]> = normal.rgba.iter().copied().collect();
    assert_eq!(shown, stored);
    // The setting is kept, but these maps do not show it.
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "maps": "color"}),
    );
    assert_eq!(baked(), json!(["color"]));
}

#[test]
fn an_engraved_plate_keeps_its_texels() {
    let env = Env::new("m16-detail");
    let top = decal_box(&env, "pbr");
    let strokes: Vec<Value> = (0..8)
        .map(|i| {
            let y = i as f32 * 0.1 - 0.35;
            json!({"stroke": {"points": [[-0.4, y], [0.4, y]], "width": 0.05}, "height": -0.02})
        })
        .collect();
    mark(&env, top, json!(strokes));
    // Texels per meter of the engraved face over those of the most detailed bare one.
    let ratio = || {
        env.call(
            "pack_uvs",
            json!({"object": "box", "resolution": 256, "detail": 1}),
        );
        let (s, _) = state(&env);
        let mesh = s.meshes.values().next().unwrap();
        let density = |face: &fm_core::Face| {
            let uv = face.uvs.as_ref().unwrap();
            let at = |i: usize| mesh.vertex(face.verts[i]).unwrap();
            uv[0].distance(uv[1]) / at(0).distance(at(1))
        };
        let bare = mesh.faces().filter(|(f, _)| *f != top);
        let bare = bare.map(|(_, f)| density(f)).fold(0.0, f32::max);
        density(mesh.face(top).unwrap()) / bare
    };
    let engraved = ratio();
    assert!(engraved > 1.5, "{engraved}");
    // The color alone says nothing of it.
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "maps": "color"}),
    );
    let plain = ratio();
    assert!((plain - 1.0).abs() < 0.05, "{plain}");
}

/// The textured box with these maps at 256 px, and the face on its top.
fn decal_box(env: &Env, maps: &str) -> u32 {
    let faces = textured_box(env, maps);
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "resolution": 256}),
    );
    IdList::parse(faces["top"].as_str().unwrap())
        .unwrap()
        .sorted()[0]
}

/// Draw "mark" on the middle of the face `top`, facing up: x right, y towards -Z.
fn mark(env: &Env, top: u32, shapes: Value) -> Value {
    let args = json!({"object": "box", "name": "mark", "at": {"face": top}, "shapes": shapes});
    env.call("paint_decal", args).json
}

/// A square of half side 0.2 m in the middle of the drawing, with these other fields.
fn small_square(with: Value) -> Value {
    let mut s =
        json!({"polygon": {"points": [[-0.2, -0.2], [0.2, -0.2], [0.2, 0.2], [-0.2, 0.2]]}});
    s.as_object_mut()
        .unwrap()
        .extend(with.as_object().unwrap().clone());
    s
}

fn maps_of(env: &Env) -> Arc<MapSet> {
    env.engine
        .read("box", |o| Ok(fm_paint::baked_maps(o)))
        .unwrap()
}

/// The texels of a map in the middle of the face `top`, inside the square, and near a
/// corner of that face, outside it.
fn inside_and_outside(env: &Env, top: u32, t: &Texture) -> ([u8; 4], [u8; 4]) {
    let (s, _) = state(env);
    let face = s.meshes.values().next().unwrap().face(top).unwrap();
    let uv = face.uvs.as_ref().unwrap();
    // The face is a square: blends of its corners.
    let middle: Vec2 = uv.iter().copied().sum::<Vec2>() / uv.len() as f32;
    (
        t.sample_nearest(middle),
        t.sample_nearest(middle.lerp(uv[0], 0.8)),
    )
}

#[test]
fn a_shape_can_change_only_the_material() {
    let env = Env::new("m16-decal-material");
    let top = decal_box(&env, "pbr");
    let before = maps_of(&env);
    let r = mark(&env, top, json!([small_square(json!({"metallic": 1}))]));
    assert_eq!(r.get("warnings"), None);
    let after = maps_of(&env);
    assert_eq!(after.color, before.color);
    let (inside, outside) = inside_and_outside(&env, top, after.orm.as_ref().unwrap());
    assert_eq!((inside[2], outside[2]), (255, 0));
    // Only what is given changes: the roughness stays.
    assert_eq!((inside[1], outside[1]), (255, 255));
}

#[test]
fn a_glowing_shape_exports_emissive() {
    let env = Env::new("m16-decal-glow");
    let top = decal_box(&env, "pbr");
    let square = small_square(json!({"emissive": "#00FF00", "emissive_strength": 4}));
    mark(&env, top, json!([square]));
    let r = env.call("bake_texture", json!({"object": "box"})).json;
    assert!(
        r["textures"]
            .as_array()
            .unwrap()
            .contains(&json!("emissive")),
        "{r}"
    );
    let maps = maps_of(&env);
    assert_eq!(maps.emissive_strength, 4.0);
    let (inside, outside) = inside_and_outside(&env, top, maps.emissive.as_ref().unwrap());
    assert_eq!((inside, outside), ([0, 255, 0, 255], [0, 0, 0, 255]));

    let glb = export(
        &env,
        "export_glb",
        json!({"object": "box", "path": "glow.glb"}),
    );
    let material = &glb.json["materials"][0];
    assert_eq!(material["emissiveFactor"], json!([1.0, 1.0, 1.0]));
    assert_eq!(strength(material), Some(4.0));
    let emissive = glb.pixels(&material["emissiveTexture"]);
    assert!(emissive == bytes(maps.emissive.as_ref().unwrap()));
}

/// An exported GLB: the response of the tool, the JSON chunk and the whole file.
struct Glb {
    answer: Value,
    json: Value,
    file: Vec<u8>,
}

impl Glb {
    /// The index of the image that `info` (a textureInfo of the JSON chunk) points to.
    fn image(&self, info: &Value) -> usize {
        assert_eq!(info["texCoord"].as_u64().unwrap_or(0), 0, "{info}");
        let texture = &self.json["textures"][info["index"].as_u64().unwrap() as usize];
        texture["source"].as_u64().unwrap() as usize
    }

    /// The RGBA pixels of the image of `info`, read with the `gltf` crate.
    fn pixels(&self, info: &Value) -> Vec<u8> {
        let (_, _, images) = gltf::import_slice(&self.file).expect("valid glb");
        rgba(&images[self.image(info)])
    }

    /// The names of the images, after checking that `textures` of the response lists each
    /// of them with its size.
    fn listed(&self) -> Vec<String> {
        let (_, _, images) = gltf::import_slice(&self.file).expect("valid glb");
        let listed = self.answer["textures"].as_array().unwrap();
        assert_eq!(listed.len(), images.len(), "{}", self.answer);
        let mut names = Vec::new();
        for (i, (t, image)) in listed.iter().zip(&images).enumerate() {
            let entry = &self.json["images"][i];
            let view = entry["bufferView"].as_u64().unwrap() as usize;
            let want = json!({
                "name": entry["name"], "width": image.width, "height": image.height,
                "bytes": self.json["bufferViews"][view]["byteLength"],
            });
            assert_eq!(*t, want);
            names.push(t["name"].as_str().unwrap().to_string());
        }
        names
    }
}

fn export(env: &Env, tool: &str, args: Value) -> Glb {
    let answer = env.call(tool, args.clone()).json;
    let path = env
        .engine
        .project_dir()
        .join(args["path"].as_str().unwrap());
    let file = std::fs::read(path).unwrap();
    Glb {
        answer,
        json: glb_chunks(&file).0,
        file,
    }
}

fn bytes(t: &Texture) -> Vec<u8> {
    t.rgba.iter().flatten().copied().collect()
}

fn strength(material: &Value) -> Option<f64> {
    material["extensions"]["KHR_materials_emissive_strength"]["emissiveStrength"].as_f64()
}

/// A crate "box" in texture mode with maps="pbr": metal, a recess that AO darkens and a
/// front face that glows with `glow` as its strength.
fn glowing_metal_crate(env: &Env, glow: f32) {
    env.call("create_object", json!({"object": "box"}));
    let b = env.call("create_box", json!({"object": "box", "size": [1, 1, 1]}));
    let faces = b.json["faces"].clone();
    env.call(
        "inset",
        json!({"object": "box", "selector": faces["top"], "thickness": 0.2, "depth": -0.3}),
    );
    env.call("unwrap", json!({"object": "box", "method": "box"}));
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "resolution": 64, "maps": "pbr"}),
    );
    paint(env, json!({"all": true}), json!({"color": "#808080"}));
    env.call(
        "set_finish",
        json!({"object": "box", "surface": {"metallic": 1, "roughness": 0.4}, "ao": {"strength": 1}}),
    );
    env.call(
        "set_finish",
        json!({"object": "box", "selector": faces["front"],
               "surface": {"emissive": "#FF8000", "emissive_strength": glow}}),
    );
}

#[test]
fn pbr_maps_are_exported() {
    let env = Env::new("m16-export-maps");
    glowing_metal_crate(&env, 4.0);
    let maps = maps_of(&env);
    assert!(maps.occlusion && maps.orm.is_some() && maps.emissive.is_some());
    let glb = export(
        &env,
        "export_glb",
        json!({"object": "box", "path": "box.glb"}),
    );

    let material = &glb.json["materials"][0];
    let pbr = &material["pbrMetallicRoughness"];
    assert_eq!(material["extras"], json!({"maps": "pbr"}));
    assert_eq!(pbr["metallicFactor"], 1.0);
    assert_eq!(pbr["roughnessFactor"], 1.0);
    let orm = &pbr["metallicRoughnessTexture"];
    assert_eq!(material["occlusionTexture"]["index"], orm["index"]);
    assert_eq!(material["emissiveFactor"], json!([1.0, 1.0, 1.0]));
    assert_eq!(strength(material), Some(4.0));
    assert_eq!(material.get("normalTexture"), None);
    assert_eq!(
        glb.json["extensionsUsed"],
        json!(["KHR_materials_emissive_strength"])
    );
    assert_eq!(glb.json.get("extensionsRequired"), None);

    assert!(glb.pixels(&pbr["baseColorTexture"]) == bytes(&maps.color));
    assert!(glb.pixels(orm) == bytes(maps.orm.as_ref().unwrap()));
    assert!(glb.pixels(&material["emissiveTexture"]) == bytes(maps.emissive.as_ref().unwrap()));

    assert_eq!(glb.listed(), ["box", "box_orm", "box_emissive"]);
    assert_eq!(glb.json["samplers"].as_array().unwrap().len(), 1);
    for t in glb.json["textures"].as_array().unwrap() {
        assert_eq!(t["sampler"], 0);
    }
}

/// The files of the images of a GLB, by name.
fn image_files(glb: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let (json, bin) = glb_chunks(glb);
    let files = list(&json, "images").iter().map(|image| {
        let view = &json["bufferViews"][index(&image["bufferView"])];
        let file = &bin[index(&view["byteOffset"])..][..index(&view["byteLength"])];
        (image["name"].as_str().unwrap().to_string(), file.to_vec())
    });
    files.collect()
}

/// Exported textures are optimized, the same on every run; those of the live preview are not,
/// since it has to be fast.
#[test]
fn only_exported_textures_are_optimized() {
    let env = Env::new("m16-export-optimized");
    glowing_metal_crate(&env, 4.0);
    let mark_top = json!({"object": "box", "name": "dot", "at": {"point": [0.4, 0.5, 0.4], "normal": [0, 1, 0]},
        "shapes": [{"ellipse": {"size": [0.1, 0.1]}, "fill": "#C02020", "height": 0.01, "bevel": 0.02}]});
    env.call("paint_decal", mark_top);
    let maps = maps_of(&env);
    let baked = [
        ("box", &maps.color),
        ("box_normal", maps.normal.as_ref().unwrap()),
        ("box_orm", maps.orm.as_ref().unwrap()),
        ("box_emissive", maps.emissive.as_ref().unwrap()),
    ];
    let args = json!({"object": "box", "path": "box.glb"});
    let one = export(&env, "export_glb", args.clone());
    let all = export(&env, "export_scene_glb", json!({"path": "all.glb"}));
    assert_eq!(one.listed(), baked.map(|(name, _)| name));
    assert_eq!(all.listed(), baked.map(|(name, _)| name));
    let (one_files, all_files) = (image_files(&one.file), image_files(&all.file));
    assert!(one_files == all_files);
    let shown = fm_tools::tools::export::preview_glb(&env.engine, &[]).unwrap();
    let shown = image_files(&shown.bytes);
    for (name, map) in baked {
        let plain = fm_paint::encode_png(map);
        let file = &one_files[name];
        assert!(shown[name] == plain, "{name} of the preview");
        assert!(file.len() < plain.len(), "{name}: {} bytes", file.len());
        // Opaque: 8-bit RGB, not interlaced.
        assert_eq!((file[24], file[25], file[28]), (8, 2, 0), "{name}");
        let image = fm_render::image::decode(file).unwrap();
        assert!(image.px == map.rgba, "{name}: other pixels");
    }
    assert!(export(&env, "export_glb", args).file == one.file);
}

#[test]
fn relief_exports_a_normal_map_and_tangents() {
    let env = Env::new("m16-export-relief");
    let top = decal_box(&env, "pbr");
    mark(
        &env,
        top,
        json!([small_square(json!({"height": 0.03, "bevel": 0.05}))]),
    );
    // Another object, with materials but no relief.
    env.call("create_object", json!({"object": "flat"}));
    env.call("create_box", json!({"object": "flat", "size": [1, 1, 1]}));
    env.call("unwrap", json!({"object": "flat", "method": "box"}));
    env.call(
        "set_paint_mode",
        json!({"object": "flat", "mode": "texture", "resolution": 64, "maps": "pbr"}),
    );
    // Whether each mesh has tangents.
    let tangents = |glb: &Glb| -> Vec<bool> {
        let meshes = glb.json["meshes"].as_array().unwrap().iter();
        meshes
            .map(|m| m["primitives"][0]["attributes"].get("TANGENT").is_some())
            .collect()
    };
    let normal = maps_of(&env).normal.clone().unwrap();
    for (given, written) in [(None, true), (Some(false), false)] {
        let mut args = json!({"objects": ["box", "flat"], "path": "all.glb"});
        if let Some(t) = given {
            args["tangents"] = json!(t);
        }
        let glb = export(&env, "export_scene_glb", args);
        assert_eq!(tangents(&glb), [written, false]);
        assert_eq!(glb.listed(), ["box", "box_normal", "flat"]);
        let materials = &glb.json["materials"];
        assert!(glb.pixels(&materials[0]["normalTexture"]) == bytes(&normal));
        assert_eq!(materials[1].get("normalTexture"), None);
    }
}

#[test]
fn a_dim_glow_needs_no_extension() {
    let env = Env::new("m16-export-dim");
    glowing_metal_crate(&env, 1.0);
    let glb = export(
        &env,
        "export_glb",
        json!({"object": "box", "path": "box.glb"}),
    );
    let material = &glb.json["materials"][0];
    assert_eq!(material["emissiveFactor"], json!([1.0, 1.0, 1.0]));
    assert!(material.get("emissiveTexture").is_some());
    assert_eq!(material.get("extensions"), None);
    assert_eq!(glb.json.get("extensionsUsed"), None);
}

#[test]
fn a_uniform_material_is_factors_and_each_object_keeps_its_own() {
    let env = Env::new("m16-export-uniform");
    textured_box(&env, "pbr");
    env.call("create_object", json!({"object": "plain"}));
    env.call("create_box", json!({"object": "plain", "size": [1, 1, 1]}));

    // Nothing but the defaults: no map, and still a pbr material.
    let glb = export(
        &env,
        "export_glb",
        json!({"object": "box", "path": "box.glb"}),
    );
    assert_eq!(glb.json["materials"][0]["extras"], json!({"maps": "pbr"}));

    env.call(
        "set_finish",
        json!({"object": "box", "surface": {"metallic": 1, "roughness": 0.25}}),
    );
    let glb = export(&env, "export_scene_glb", json!({"path": "all.glb"}));
    assert_eq!(glb.listed(), ["box", "plain"]);
    let materials = glb.json["materials"].as_array().unwrap();
    let [metal, plain] = &materials[..] else {
        panic!("two materials: {materials:?}");
    };
    assert_eq!(
        (&metal["name"], &plain["name"]),
        (&json!("box"), &json!("plain"))
    );
    assert_eq!(metal["pbrMetallicRoughness"]["metallicFactor"], 1.0);
    assert_eq!(metal["pbrMetallicRoughness"]["roughnessFactor"], 0.25);
    assert_eq!(metal["extras"], json!({"maps": "pbr"}));
    assert_eq!(plain["pbrMetallicRoughness"]["metallicFactor"], 0.0);
    assert_eq!(plain["pbrMetallicRoughness"]["roughnessFactor"], 1.0);
    assert_eq!(plain.get("extras"), None);
    for m in [metal, plain] {
        assert_eq!(
            m["pbrMetallicRoughness"].get("metallicRoughnessTexture"),
            None
        );
        for field in [
            "occlusionTexture",
            "emissiveTexture",
            "emissiveFactor",
            "extensions",
        ] {
            assert_eq!(m.get(field), None, "{field}");
        }
    }
}

#[test]
fn palette_maps_are_exported_like_the_swatches() {
    let env = Env::new("m16-export-palette");
    unwrapped_box(&env, 1);
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "palette", "maps": "pbr"}),
    );
    env.call(
        "set_palette_color",
        json!({"object": "box", "color": "#C0C0C0", "metallic": 1, "roughness": 0.2,
               "emissive": "#00FF00"}),
    );
    paint(&env, json!({"all": true}), json!({"palette_index": 0}));
    // A face without paint keeps the matte material, so the factors alone cannot say it.
    env.call(
        "create_box",
        json!({"object": "box", "size": [1, 1, 1], "center": [2, 0, 0]}),
    );
    let maps = maps_of(&env);
    let glb = export(
        &env,
        "export_glb",
        json!({"object": "box", "path": "box.glb"}),
    );

    let material = &glb.json["materials"][0];
    let orm = &material["pbrMetallicRoughness"]["metallicRoughnessTexture"];
    assert_eq!(material.get("occlusionTexture"), None);
    assert!(glb.pixels(orm) == bytes(maps.orm.as_ref().unwrap()));
    assert!(glb.pixels(&material["emissiveTexture"]) == bytes(maps.emissive.as_ref().unwrap()));
    assert_eq!(glb.listed(), ["box", "box_orm", "box_emissive"]);
    // Swatches are not mipmapped, the other maps no more than the color.
    assert_eq!(
        glb.json["samplers"],
        json!([{"magFilter": 9729, "minFilter": 9729, "wrapS": 33071, "wrapT": 33071}])
    );
}

#[test]
fn an_empty_shape_is_refused() {
    let env = Env::new("m16-decal-empty");
    let top = decal_box(&env, "pbr");
    let before = state(&env);
    let err = |shape: Value| {
        let args = json!({"object": "box", "name": "mark", "at": {"face": top},
                          "shapes": [small_square(json!({"fill": "#FF0000"})), shape]});
        let e = env.err("paint_decal", args);
        assert_eq!(e.code, ErrorCode::InvalidArgument, "{}", e.message);
        assert!(e.message.starts_with("shape 1"), "{}", e.message);
        e.message
    };
    let m = err(small_square(json!({})));
    for field in [
        "fill",
        "height (not 0)",
        "metallic",
        "roughness",
        "emissive",
        "emissive_strength",
    ] {
        assert!(m.contains(field), "{field} missing from: {m}");
    }
    let m = err(small_square(json!({"height": 0})));
    assert!(m.contains("nothing to draw"), "{m}");
    // A strength of no light does nothing, with or without something else.
    for shape in [
        json!({"emissive_strength": 2}),
        json!({"emissive_strength": 2, "fill": "#FF0000"}),
        json!({"emissive_strength": 2, "metallic": 1}),
    ] {
        let m = err(small_square(shape));
        assert!(m.contains("set `emissive` too"), "{m}");
    }
    for (field, bad) in [
        ("metallic", json!(1.5)),
        ("roughness", json!(-0.1)),
        ("roughness", json!(1e300)),
        ("emissive", json!("red")),
        ("emissive_strength", json!(101)),
    ] {
        let mut shape = json!({"emissive": "#FFFFFF"});
        shape[field] = bad;
        let m = err(small_square(shape));
        assert!(m.contains(field), "{field} missing from: {m}");
    }
    assert_eq!(state(&env), before);
}

#[test]
fn a_material_shape_in_color_maps_warns() {
    let env = Env::new("m16-decal-color");
    let top = decal_box(&env, "color");
    let before = maps_of(&env);
    let r = mark(
        &env,
        top,
        json!([
            small_square(json!({"metallic": 1})),
            small_square(json!({"metallic": 0.5, "emissive": "#FF0000"})),
            small_square(json!({"height": -0.01, "bevel": 0.02})),
        ]),
    );
    let warnings = r["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let w = warnings[0].as_str().unwrap();
    // Each field once.
    assert!(
        w.contains(": metallic, emissive, height;") && w.contains("maps=\"pbr\""),
        "{w}"
    );
    // Stored, and nothing drawn.
    let shapes = &state(&env).0.paint.decals[0].shapes;
    assert_eq!(shapes[0].surface.metallic, Some(1.0));
    assert_eq!((shapes[2].height, shapes[2].bevel), (-0.01, 0.02));
    assert_eq!(maps_of(&env).color, before.color);
}

#[test]
fn list_decals_says_what_each_drawing_has() {
    let env = Env::new("m16-decal-list");
    let top = decal_box(&env, "pbr");
    let has = || env.call("list_decals", json!({"object": "box"})).json["decals"][0]["has"].clone();
    let fill = small_square(json!({"fill": "#FF0000"}));
    let metal = small_square(json!({"metallic": 1}));
    mark(&env, top, json!([fill]));
    assert_eq!(has(), json!(["color"]));
    mark(&env, top, json!([metal]));
    assert_eq!(has(), json!(["material"]));
    mark(&env, top, json!([metal, fill]));
    assert_eq!(has(), json!(["color", "material"]));
    mark(
        &env,
        top,
        json!([
            metal,
            small_square(json!({"fill": "#FF0000", "height": -0.001}))
        ]),
    );
    assert_eq!(has(), json!(["color", "material", "relief"]));
    mark(&env, top, json!([small_square(json!({"height": 0.001}))]));
    assert_eq!(has(), json!(["relief"]));
}

#[test]
fn a_shape_can_change_the_color_and_the_material() {
    let env = Env::new("m16-decal-both");
    let top = decal_box(&env, "pbr");
    let both = small_square(json!({"fill": "#204060", "metallic": 1, "roughness": 0.2}));
    let r = mark(&env, top, json!([both]));
    assert_eq!(r.get("warnings"), None);
    let maps = maps_of(&env);
    let (inside, outside) = inside_and_outside(&env, top, &maps.color);
    assert_eq!((inside, outside), ([32, 64, 96, 255], [128, 128, 128, 255]));
    let (inside, outside) = inside_and_outside(&env, top, maps.orm.as_ref().unwrap());
    assert_eq!((inside, outside), ([255, 51, 255, 255], [255, 255, 0, 255]));
}

#[test]
fn a_shape_can_be_clipped_to_one_without_fill() {
    let env = Env::new("m16-decal-clip");
    let top = decal_box(&env, "pbr");
    let wide = json!({"polygon": {"points": [[-0.45, -0.45], [0.45, -0.45], [0.45, 0.45], [-0.45, 0.45]]},
                      "fill": "#FF0000", "clip": "frame"});
    let frame = small_square(json!({"metallic": 1, "id": "frame"}));
    mark(&env, top, json!([frame, wide]));
    let maps = maps_of(&env);
    let (inside, outside) = inside_and_outside(&env, top, &maps.color);
    assert_eq!((inside, outside), ([255, 0, 0, 255], [128, 128, 128, 255]));
    let (inside, outside) = inside_and_outside(&env, top, maps.orm.as_ref().unwrap());
    assert_eq!((inside[2], outside[2]), (255, 0));
}

#[test]
fn decal_heights_are_checked() {
    let env = Env::new("m16-relief-values");
    let top = decal_box(&env, "pbr");
    let before = state(&env);
    let err = |shape: Value| {
        let args = json!({"object": "box", "name": "mark", "at": {"face": top},
                          "shapes": [small_square(shape)]});
        let e = env.err("paint_decal", args);
        assert_eq!(e.code, ErrorCode::InvalidArgument, "{}", e.message);
        assert!(e.message.starts_with("shape 0"), "{}", e.message);
        e.message
    };
    for (field, bad) in [
        ("height", json!(1.5)),
        ("height", json!(-1.01)),
        ("height", json!(1e300)),
        ("bevel", json!(0)),
        ("bevel", json!(-0.001)),
        // Too large, and too small, for the precision that is stored.
        ("bevel", json!(1e300)),
        ("bevel", json!(1e-300)),
    ] {
        let mut shape = json!({"fill": "#FF0000", "height": 0.01});
        shape[field] = bad;
        let m = err(shape);
        assert!(m.contains(field), "{field} missing from: {m}");
    }
    // A slope of nothing.
    for shape in [
        json!({"bevel": 0.01}),
        json!({"bevel": 0.01, "fill": "#FF0000"}),
        json!({"bevel": 0.01, "height": 0, "fill": "#FF0000"}),
        json!({"bevel_curve": "linear", "metallic": 1}),
    ] {
        let m = err(shape);
        assert!(m.contains("set `height` too"), "{m}");
    }
    assert_eq!(state(&env), before);
}

#[test]
fn a_shape_can_engrave_without_repainting() {
    let env = Env::new("m16-engrave");
    let top = decal_box(&env, "pbr");
    // Enough for a slope of 2 cm.
    env.call("bake_texture", json!({"object": "box", "resolution": 512}));
    let before = maps_of(&env);
    let shapes = json!([
        small_square(json!({"height": -0.02})),
        small_square(json!({"height": -0.02, "bevel": 0.05, "bevel_curve": "circ_out"})),
        small_square(json!({"height": 0, "fill": "#808080"})),
    ]);
    let r = mark(&env, top, shapes);
    assert_eq!(r.get("warnings"), None);
    let (s, _) = state(&env);
    let stored: Vec<_> = s.paint.decals[0]
        .shapes
        .iter()
        .map(|s| (s.height, s.bevel, s.bevel_curve))
        .collect();
    assert_eq!(
        stored,
        [
            // The slope is as wide as the height unless given.
            (-0.02, 0.02, BevelCurve::Smoothstep),
            (-0.02, 0.05, BevelCurve::CircOut),
            (0.0, 0.0, BevelCurve::Smoothstep),
        ]
    );
    let after = maps_of(&env);
    assert_eq!(after.color, before.color);
    // The floor of an engraving is a cavity.
    let (inside, outside) = inside_and_outside(&env, top, after.orm.as_ref().unwrap());
    assert_eq!((inside[0], outside[0]), (128, 255));
}

#[test]
fn heights_that_add_up_by_accident_are_reported() {
    let env = Env::new("m16-sum");
    let top = decal_box(&env, "pbr");
    let sums = |shapes: Value| -> Vec<String> {
        let mut w = warnings(&mark(&env, top, shapes));
        w.retain(|w| w.contains("add up"));
        w
    };
    let bar = |points: Value, height: f32| json!({"stroke": {"points": points, "width": 0.1, "smooth": false}, "height": height, "bevel": 0.02});
    let across = json!([[-0.3, 0], [0.3, 0]]);
    let up = json!([[0, -0.3], [0, 0.3]]);
    let mut named = bar(up.clone(), -0.03);
    named["id"] = json!("stem");
    // Three crossings, one warning.
    let w = sums(json!([
        bar(across.clone(), -0.02),
        named,
        bar(up.clone(), -0.04)
    ]));
    assert_eq!(w.len(), 1, "{w:?}");
    for part in ["shape 0", "'stem'", "same `height`"] {
        assert!(w[0].contains(part), "{w:?}");
    }
    assert!(sums(json!([bar(across.clone(), -0.02), bar(up.clone(), -0.02)])).is_empty());
    assert!(sums(json!([bar(across.clone(), 0.02), bar(up.clone(), -0.03)])).is_empty());
    // Color maps show no height at all.
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "maps": "color"}),
    );
    assert!(sums(json!([bar(across, -0.02), bar(up, -0.03)])).is_empty());
}

/// The warnings about shapes whose relief is lost in another of the same height.
fn swallowed(r: &Value) -> Vec<String> {
    let mut w = warnings(r);
    w.retain(|w| w.contains("nothing to the relief"));
    w
}

/// A disc of this diameter, height and bevel, in millimeters.
fn ring(d: f64, height: f64, bevel: f64, curve: &str) -> Value {
    json!({"ellipse": {"size": [d / 1e3, d / 1e3]}, "height": height / 1e3,
           "bevel": bevel / 1e3, "bevel_curve": curve})
}

/// The height, in millimeters, this far to the right of the middle of the face `top`.
fn height_at(env: &Env, top: u32, x: f32) -> f32 {
    let height = |o: &Object| {
        let (id, mesh) = o.state.meshes.iter().next().unwrap();
        let points = mesh.face_points(mesh.face(top).unwrap());
        let middle = points.iter().sum::<Vec3>() / points.len() as f32;
        let field = fm_paint::relief::HeightField::new(o, *id);
        field.at(top, middle + Vec3::X * x / 1e3).local * 1e3
    };
    env.engine.read("box", |o| Ok(height(o))).unwrap()
}

#[test]
fn a_relief_that_is_swallowed_is_reported() {
    let env = Env::new("m16-swallowed");
    let top = decal_box(&env, "pbr");
    // The ear cap of a helmet: the dome in the middle has the height of the second disc.
    let cap = |dome: f64| {
        json!([
            ring(46.0, -0.9, 1.2, "smoothstep"),
            ring(35.0, 2.6, 3.2, "circ_out"),
            ring(26.0, -3.0, 1.2, "smoothstep"),
            ring(20.0, 1.6, 1.6, "circ_out"),
            ring(14.5, -1.6, 0.9, "smoothstep"),
            ring(9.5, dome, 4.7, "circ_out"),
        ])
    };
    let r = mark(&env, top, cap(2.6));
    assert!((height_at(&env, top, 0.0) - height_at(&env, top, 4.5)).abs() < 1e-3);
    let w = swallowed(&r);
    assert_eq!(w.len(), 1, "{r}");
    for part in ["shape 5", "shape 1", "`height`", "0.002626"] {
        assert!(w[0].contains(part), "{part}: {w:?}");
    }
    // The advice brings the dome back.
    let r = mark(&env, top, cap(2.626));
    assert_eq!(swallowed(&r), [""; 0]);
    let dome = height_at(&env, top, 0.0) - height_at(&env, top, 4.74);
    assert!(dome > 2.0, "{dome}");
}

#[test]
fn swallowed_shapes_share_one_warning() {
    let env = Env::new("m16-swallowed-many");
    let top = decal_box(&env, "pbr");
    let mut plate = small_square(json!({"height": 0.01, "fill": "#808080"}));
    plate["id"] = json!("plate");
    let disc = |x: f64, with: Value| {
        let mut s = json!({"ellipse": {"center": [x, 0], "size": [0.04, 0.04]}, "height": 0.01});
        s.as_object_mut()
            .unwrap()
            .extend(with.as_object().unwrap().clone());
        s
    };
    // Drawn before or after the plate, for its relief or for its color. Another height, another
    // clip and no height at all are not concerned.
    let shapes = json!([
        disc(-0.1, json!({})),
        plate,
        disc(0.0, json!({"id": "inlay", "fill": "#FF0000"})),
        disc(0.05, json!({"height": 0.012})),
        disc(0.1, json!({"clip": "plate"})),
        disc(0.1, json!({"height": 0, "fill": "#00FF00"})),
        plate_again(),
    ]);
    let w = swallowed(&mark(&env, top, shapes));
    assert_eq!(w.len(), 1, "{w:?}");
    for part in [
        "shape 0",
        "'plate' (shape 1)",
        "'inlay' (shape 2)",
        "shape 6",
    ] {
        assert!(w[0].contains(part), "{part}: {w:?}");
    }
    for part in ["shape 3", "shape 4", "shape 5"] {
        assert!(!w[0].contains(part), "{part}: {w:?}");
    }
    // Many are counted, not listed.
    let many: Vec<Value> = std::iter::once(small_square(json!({"height": 0.01})))
        .chain((0..20).map(|k| disc(-0.15 + k as f64 * 0.015, json!({}))))
        .collect();
    let w = swallowed(&mark(&env, top, json!(many)));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("shape 1,") && w[0].contains("more"), "{w:?}");
    assert!(w[0].len() < 700, "{w:?}");
}

/// The square of the plate once more, for its material.
fn plate_again() -> Value {
    small_square(json!({"height": 0.01, "metallic": 1}))
}

#[test]
fn shapes_that_change_the_relief_are_not_reported() {
    let env = Env::new("m16-not-swallowed");
    let top = decal_box(&env, "pbr");
    let draw = |with: Value, shapes: Value| {
        let mut args = json!({"object": "box", "name": "mark", "at": {"face": top}});
        let fields = args.as_object_mut().unwrap();
        fields.insert("shapes".into(), shapes);
        fields.extend(with.as_object().unwrap().clone());
        env.call("paint_decal", args).json
    };
    let quiet = |with: Value, shapes: Value| {
        let r = draw(with, shapes);
        assert_eq!(swallowed(&r), [""; 0], "{r}");
    };
    let bar = |points: Value| json!({"stroke": {"points": points, "width": 0.05, "smooth": false}, "height": -0.01});
    let block = |x: f64, w: f64| json!({"polygon": {"points": [[x, -0.1], [x + w, -0.1], [x + w, 0.1], [x, 0.1]]}, "height": -0.01});
    // Strokes that cross, or continue one another.
    quiet(
        json!({}),
        json!([
            bar(json!([[-0.2, 0], [0.2, 0]])),
            bar(json!([[0, -0.2], [0, 0.2]]))
        ]),
    );
    quiet(
        json!({}),
        json!([
            bar(json!([[-0.2, 0], [0, 0]])),
            bar(json!([[0, 0], [0.2, 0.1]]))
        ]),
    );
    // A groove made of blocks, side by side and overlapping.
    quiet(
        json!({}),
        json!([block(-0.2, 0.2), block(0.0, 0.1), block(0.05, 0.15)]),
    );
    // A thin line that comes out of a block.
    let mut line = bar(json!([[-0.3, 0], [0.1, 0]]));
    line["stroke"]["width"] = json!(0.002);
    quiet(json!({}), json!([block(-0.2, 0.4), line]));
    // The copies of one shape, that overlap or not, and halves that are completed.
    quiet(json!({"mirror": "x"}), json!([block(-0.05, 0.1)]));
    quiet(json!({"mirror": "x"}), json!([block(0.05, 0.1)]));
    quiet(
        json!({"symmetric": "x"}),
        json!([block(0.0, 0.1), bar(json!([[0, 0], [0.2, 0.15]]))]),
    );
    // One warning for a shape and the half that completes it.
    let hole =
        |x: f64| json!({"ellipse": {"center": [x, 0], "size": [0.04, 0.04]}, "height": -0.01});
    let w = swallowed(&draw(
        json!({"symmetric": "x"}),
        json!([block(0.0, 0.2), hole(0.1)]),
    ));
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].matches("shape 1").count(), 1, "{w:?}");
    // Color maps show no height at all.
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "maps": "color"}),
    );
    quiet(json!({}), json!([block(-0.1, 0.2), hole(0.0)]));
}

#[test]
fn a_shape_that_keeps_its_side_is_measured_where_it_is() {
    let env = Env::new("m16-swallowed-flip");
    decal_box(&env, "pbr");
    let draw = |shapes: Value| {
        let args = json!({"object": "box", "name": "mark", "mirror": "x", "shapes": shapes,
                          "at": {"point": [0.25, 0.5, 0], "normal": [0, 1, 0]}});
        swallowed(&env.call("paint_decal", args).json)
    };
    let block = |x: [f64; 2], y: f64| json!({"polygon": {"points": [[x[0], -y], [x[1], -y], [x[1], y], [x[0], y]]}, "height": 0.002});
    // On a plate that is the same on both sides, the line is lost on both.
    let line = json!({"stroke": {"points": [[0.06, -0.03], [0.06, 0.03]], "width": 0.012},
                      "height": 0.002, "flip": false});
    let w = draw(json!([block([-0.1, 0.1], 0.05), line]));
    assert_eq!(w.len(), 1);
    assert!(w[0].contains("shape 1, covered by shape 0"), "{w:?}");
    // It comes out of the plate in the copy only.
    let mut out = block([-0.025, 0.065], 0.02);
    out["flip"] = json!(false);
    assert_eq!(draw(json!([block([-0.03, 0.1], 0.05), out])), [""; 0]);
}

/// The heights that a warning about swallowed shapes proposes, in its order.
fn proposed(w: &str) -> Vec<f64> {
    let parts = w.split("try `height` ").skip(1);
    parts
        .map(|p| p.split(')').next().unwrap().parse().unwrap())
        .collect()
}

#[test]
fn the_advice_for_a_swallowed_shape_ends_there() {
    let env = Env::new("m16-swallowed-advice");
    let top = decal_box(&env, "pbr");
    let block = |a: f64, b: f64, h: f64| json!({"polygon": {"points": [[a, -0.05], [b, -0.05], [b, 0.05], [a, 0.05]]}, "height": h});
    let disc = |x: f64, d: f64, h: f64| {
        json!({"ellipse": {"center": [x, 0], "size": [d, d]}, "height": h,
               "bevel": d / 2.0, "bevel_curve": "circ_out"})
    };
    let about_heights = |r: &Value| {
        let mut w = warnings(r);
        w.retain(|w| w.contains("add up") || w.contains("nothing to the relief"));
        w
    };
    // A plate of two blocks, and of three tiles, under a dome over the joint. They overlap a
    // little: without that there is a groove between them, which the dome fills.
    let two = vec![block(-0.2, 0.02, 0.002), block(-0.02, 0.2, 0.002)];
    let three = vec![
        block(-0.16, -0.04, 0.002),
        block(-0.06, 0.06, 0.002),
        block(0.04, 0.16, 0.002),
    ];
    for (plate, x) in [(two, 0.0), (three, 0.05)] {
        let with = |h: f64| {
            let mut shapes = plate.clone();
            shapes.push(disc(x, 0.06, h));
            json!(shapes)
        };
        let w = about_heights(&mark(&env, top, with(0.002)));
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(proposed(&w[0]), [0.00202]);
        assert!(w[0].contains("stands out on top"), "{w:?}");
        let r = mark(&env, top, with(0.00202));
        assert_eq!(about_heights(&r), [""; 0]);
    }
    // One lost in a raised plate and one in an engraved one: each has its own way out.
    let shapes = |a: f64, b: f64| {
        json!([
            block(-0.2, -0.02, 0.01),
            disc(-0.1, 0.03, a),
            block(0.02, 0.2, -0.003),
            disc(0.1, 0.03, b),
        ])
    };
    let w = about_heights(&mark(&env, top, shapes(0.01, -0.003)));
    assert_eq!(w.len(), 1, "{w:?}");
    let free = proposed(&w[0]);
    assert_eq!(free, [0.0101, -0.00303]);
    assert!(w[0].contains("cuts deeper"), "{w:?}");
    let r = mark(&env, top, shapes(free[0], free[1]));
    assert_eq!(about_heights(&r), [""; 0]);
    // Only engraved ones.
    let w = about_heights(&mark(
        &env,
        top,
        json!([block(0.02, 0.2, -0.003), disc(0.1, 0.03, -0.003)]),
    ));
    assert!(
        w[0].contains("cuts deeper") && !w[0].contains("on top"),
        "{w:?}"
    );
}

#[test]
fn render_texture_shows_the_heights() {
    let env = Env::new("m16-height-channel");
    let top = decal_box(&env, "pbr");
    let args = json!({"object": "box", "channel": "height", "show_islands": false});
    let r = env.call("render_texture", args.clone()).json;
    assert_eq!(r["max_height"], json!(0.0));
    mark(&env, top, json!([small_square(json!({"height": -0.0025}))]));
    let r = env.call("render_texture", args.clone());
    assert_eq!(r.json["max_height"], json!(0.0025));
    let image = fm_render::image::decode(&r.images[0].png).unwrap();
    let shown: BTreeSet<[u8; 4]> = image.px.into_iter().collect();
    assert!(shown.contains(&[1, 1, 1, 255]) && shown.contains(&[128, 128, 128, 255]));
    assert!(shown.iter().all(|p| p[0] <= 128), "nothing stands out");
    // In world meters, so it follows the node.
    env.call(
        "set_transform",
        json!({"object": "box", "scale": [2, 2, 2]}),
    );
    let r = env.call("render_texture", args.clone()).json;
    assert_eq!(r["max_height"], json!(0.005));
    env.call(
        "set_transform",
        json!({"object": "box", "scale": [1, 1, 1]}),
    );
    // However small, a height that the image shows is given.
    mark(
        &env,
        top,
        json!([small_square(json!({"height": 1.234e-7}))]),
    );
    let r = env.call("render_texture", args.clone()).json;
    assert_eq!(r["max_height"], json!(1.234e-7));
    // Other channels have no such value.
    let color = env.call("render_texture", json!({"object": "box"})).json;
    assert_eq!(color.get("max_height"), None);

    let refused = |hint: &str| {
        let e = env.err("render_texture", args.clone());
        assert_eq!(e.code, ErrorCode::ModeUnsupported);
        let given = e.hint.unwrap_or_default();
        assert!(given.contains(hint), "{given}");
    };
    let set = |mode: &str, maps: &str| {
        let a = json!({"object": "box", "mode": mode, "maps": maps});
        env.call("set_paint_mode", a);
    };
    set("texture", "color");
    refused("maps=\"pbr\"");
    set("palette", "pbr");
    refused("mode=\"texture\"");
}

/// Export the box and check every triangle at its UV centroid: the material that the images
/// and factors of the GLB give there is the one `render` lights.
fn assert_render_samples_the_glb(env: &Env) {
    let glb = export(
        env,
        "export_glb",
        json!({"object": "box", "path": "box.glb"}),
    );
    let material = &glb.json["materials"][0];
    let pbr = &material["pbrMetallicRoughness"];
    let (doc, buffers, _) = gltf::import_slice(&glb.file).expect("valid glb");
    let texture = |info: &Value| {
        let image = &glb.json["images"][glb.image(info)];
        let listed = glb.answer["textures"].as_array().unwrap();
        let t = listed.iter().find(|t| t["name"] == image["name"]).unwrap();
        let size = |k: &str| t[k].as_u64().unwrap() as u32;
        Texture {
            width: size("width"),
            height: size("height"),
            rgba: glb
                .pixels(info)
                .chunks(4)
                .map(|c| [c[0], c[1], c[2], c[3]])
                .collect(),
        }
    };
    let color = texture(&pbr["baseColorTexture"]);
    let orm = texture(&pbr["metallicRoughnessTexture"]);
    let emissive = texture(&material["emissiveTexture"]);
    let factor = |k: &str| pbr[k].as_f64().unwrap() as f32;
    let glow = strength(material).unwrap_or(1.0) as f32;
    let linear = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };

    let snap = env
        .engine
        .read("box", |o| {
            Ok(snapshot(o, o.root(), false, &Default::default()))
        })
        .unwrap();
    let (_, mesh, _) = &snap.items[0];
    let shown = paint_material(&snap, mesh).expect("pbr objects have a material");
    let primitive = doc.meshes().next().unwrap().primitives().next().unwrap();
    let reader = primitive.reader(|b| Some(&buffers[b.index()]));
    let uvs: Vec<[f32; 2]> = reader.read_tex_coords(0).unwrap().into_f32().collect();
    let indices: Vec<u32> = reader.read_indices().unwrap().into_u32().collect();
    let mut triangles = indices.chunks(3);
    let mut seen = BTreeSet::new();
    for (f, face) in mesh.faces() {
        for t in fm_core::triangulate::triangulate(&mesh.face_points(face)) {
            let corners = triangles.next().unwrap().iter();
            let at = corners
                .map(|&i| Vec2::from_array(uvs[i as usize]))
                .sum::<Vec2>()
                / 3.0;
            let uv = face.uvs.as_ref();
            let m = shown(f, uv.map(|u| (u[t[0]] + u[t[1]] + u[t[2]]) / 3.0), None);
            let near = |a: f32, b: f32, what: &str| {
                assert!((a - b).abs() < 0.01, "face {f}, {what}: {a}, not {b}");
            };
            let want = color.sample_bilinear(at);
            for (a, b) in m.base.into_iter().zip(want) {
                near(a as f32 / 255.0, b as f32 / 255.0, "color");
            }
            let want = orm.sample_bilinear(at).map(|v| v as f32 / 255.0);
            near(m.occlusion, want[0], "occlusion");
            near(
                m.roughness,
                want[1] * factor("roughnessFactor"),
                "roughness",
            );
            near(m.metallic, want[2] * factor("metallicFactor"), "metallic");
            // The centroids are away from the borders of the glowing faces.
            let want = emissive.sample_nearest(at);
            for (a, b) in m.emissive.to_array().into_iter().zip(want) {
                near(a, linear(b) * glow, "emissive");
            }
            assert_eq!(m.normal, None);
            seen.insert((want, m.metallic > 0.5));
        }
    }
    assert!(triangles.next().is_none());
    assert!(seen.len() > 1, "one material everywhere proves little");
}

#[test]
fn render_samples_the_exported_maps() {
    let env = Env::new("m16-render-maps");
    glowing_metal_crate(&env, 4.0);
    // Faces without UVs show the texel (0,0).
    let bare = json!({"object": "box", "size": [1, 1, 1], "center": [2, 0, 0]});
    env.call("create_box", bare.clone());
    assert_render_samples_the_glb(&env);

    let env = Env::new("m16-render-swatches");
    unwrapped_box(&env, 1);
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "palette", "maps": "pbr"}),
    );
    env.call(
        "set_palette_color",
        json!({"object": "box", "color": "#C0C0C0", "metallic": 1, "roughness": 0.2,
               "emissive": "#00FF00", "emissive_strength": 3}),
    );
    paint(&env, json!({"all": true}), json!({"palette_index": 0}));
    env.call("create_box", bare);
    assert_render_samples_the_glb(&env);
}

#[test]
fn light_is_blended_after_decoding() {
    let env = Env::new("m16-render-glow");
    let top = decal_box(&env, "pbr");
    mark(
        &env,
        top,
        json!([small_square(json!({"emissive": "#FFFFFF"}))]),
    );
    let maps = maps_of(&env);
    let emissive = maps.emissive.as_ref().unwrap();
    // Two texels side by side, one dark and one white.
    let w = emissive.width as usize;
    let i = (0..emissive.rgba.len() - 1)
        .find(|i| (i + 1) % w != 0 && emissive.rgba[*i][0] == 0 && emissive.rgba[i + 1][0] == 255)
        .expect("a sharp border");
    let between = Vec2::new((i % w + 1) as f32, (i / w) as f32 + 0.5) / w as f32;
    let snap = env
        .engine
        .read("box", |o| {
            Ok(snapshot(o, o.root(), false, &Default::default()))
        })
        .unwrap();
    let shown = paint_material(&snap, &snap.items[0].1).unwrap()(top, Some(between), None);
    assert!((shown.emissive.x - 0.5).abs() < 0.01, "{}", shown.emissive);
}

#[test]
fn only_pbr_objects_are_lit_by_their_material() {
    let env = Env::new("m16-render-switch");
    textured_box(&env, "pbr");
    env.call(
        "set_finish",
        json!({"object": "box", "surface": {"metallic": 1, "roughness": 0.3}}),
    );
    let shots = |mode: &str, maps: &str| {
        env.call(
            "set_paint_mode",
            json!({"object": "box", "mode": mode, "maps": maps}),
        );
        [
            json!({}),
            json!({"checker": true}),
            json!({"smoothing": true}),
        ]
        .map(|overlays| {
            let args = json!({"object": "box", "cell_size": 128, "overlays": overlays});
            env.call("render", args).images[0].png.clone()
        })
    };
    let (pbr, color) = (shots("texture", "pbr"), shots("texture", "color"));
    assert!(pbr[0] != color[0], "the metal does not show");
    // The checker and the smoothing groups are diagrams.
    assert!(pbr[1..] == color[1..]);
    for mode in ["texture", "palette"] {
        shots(mode, "color");
        env.engine
            .read("box", |o| {
                let snap = snapshot(o, o.root(), false, &Default::default());
                assert!(paint_material(&snap, &snap.items[0].1).is_none(), "{mode}");
                Ok(())
            })
            .unwrap();
    }
}

/// Two crates with recessed panels, of the same steel grey: the left one is matte, the right
/// one is metal. Looked at before it was blessed.
#[test]
fn metal_crate_golden() {
    let env = Env::new("m16-golden");
    env.call("create_object", json!({"object": "box"}));
    for x in [-0.7, 0.7] {
        let b = env.call(
            "create_box",
            json!({"object": "box", "size": [1, 1, 1], "center": [x, 0.5, 0]}),
        );
        for side in ["front", "right"] {
            env.call(
                "inset",
                json!({"object": "box", "selector": b.json["faces"][side],
                       "thickness": 0.12, "depth": -0.05}),
            );
        }
    }
    env.call("unwrap", json!({"object": "box", "method": "box"}));
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "resolution": 512, "maps": "pbr"}),
    );
    paint(&env, json!({"all": true}), json!({"color": "#A8ACB2"}));
    env.call(
        "set_finish",
        json!({"object": "box", "selector": {"position": {"axis": "x", "min": 0}},
               "surface": {"metallic": 1, "roughness": 0.3}}),
    );
    let r = env.call(
        "render",
        json!({"object": "box", "camera": "three_quarter", "cell_size": 768}),
    );
    check_golden("m16_metal_crate", &r.images[0].png);
}

/// A sign whose rim, rivets and letters are drawn on one flat face. Look at the golden image
/// before you replace it.
#[test]
fn golden_engraved_plate() {
    let env = Env::new("m16-golden-plate");
    env.call("create_object", json!({"object": "sign"}));
    let b = env.call(
        "create_box",
        json!({"object": "sign", "size": [1.2, 0.8, 0.08], "center": [0, 0.4, 0]}),
    );
    env.call("unwrap", json!({"object": "sign", "method": "box"}));
    env.call(
        "set_paint_mode",
        json!({"object": "sign", "mode": "texture", "resolution": 2048, "maps": "pbr"}),
    );
    env.call(
        "paint_faces",
        json!({"object": "sign", "selector": {"all": true}, "color": "#B08D57"}),
    );
    env.call(
        "set_finish",
        json!({"object": "sign", "surface": {"metallic": 1, "roughness": 0.7},
               "edges": {"round": 0.01}}),
    );
    let rim = json!([
        [-0.45, -0.27],
        [0.45, -0.27],
        [0.45, 0.27],
        [-0.45, 0.27],
        [-0.45, -0.27]
    ]);
    // One shape per letter.
    let f = json!([
        [-0.34, -0.17],
        [-0.28, -0.17],
        [-0.28, -0.03],
        [-0.14, -0.03],
        [-0.14, 0.03],
        [-0.28, 0.03],
        [-0.28, 0.11],
        [-0.09, 0.11],
        [-0.09, 0.17],
        [-0.34, 0.17]
    ]);
    let m = json!([
        [0.04, -0.145],
        [0.04, 0.145],
        [0.18, -0.02],
        [0.32, 0.145],
        [0.32, -0.145]
    ]);
    let mut shapes = vec![
        json!({"stroke": {"points": rim, "width": 0.03, "smooth": false}, "height": 0.008, "bevel": 0.01}),
        json!({"polygon": {"points": f}, "height": -0.012, "bevel": 0.015}),
        json!({"stroke": {"points": m, "width": 0.05, "smooth": false}, "height": -0.012, "bevel": 0.015}),
    ];
    for (x, y) in [(-0.54, -0.34), (0.54, -0.34), (0.54, 0.34), (-0.54, 0.34)] {
        shapes.push(json!({"ellipse": {"center": [x, y], "size": [0.06, 0.06]},
                           "height": 0.015, "bevel": 0.03, "bevel_curve": "circ_out"}));
    }
    let r = env.call(
        "paint_decal",
        json!({"object": "sign", "name": "relief", "at": {"face": first(&b.json["faces"]["front"])},
               "shapes": shapes}),
    );
    assert_eq!(r.json.get("warnings"), None);
    let r = env.call(
        "render",
        json!({"object": "sign", "camera": "three_quarter", "cell_size": 768,
               "overlays": {"edges": false}}),
    );
    check_golden("m16_engraved_plate", &r.images[0].png);
}

/// The showcase of the maps: a crate of planks, worn metal corners with rivets and an engraved
/// brass plate, unwrapped and painted, as "crate".
fn showcase(env: &Env) {
    let call = |tool: &str, mut args: Value| {
        args["object"] = json!("crate");
        let r = env.call(tool, args).json;
        (r["faces"].clone(), warnings(&r))
    };
    call("create_object", json!({}));
    call(
        "create_box",
        json!({"size": [1, 1, 1], "center": [0, 0.5, 0]}),
    );
    // Cubes around the corners, 15 mm out of the wood.
    for i in 0..8 {
        let side = |bit: i32| if i & bit == 0 { -0.395 } else { 0.395 };
        call(
            "create_box",
            json!({"node": "corners", "parent": "crate", "size": [0.24, 0.24, 0.24],
                   "center": [side(1), 0.5 + side(2), side(4)]}),
        );
    }
    call(
        "create_box",
        json!({"node": "plate", "parent": "crate", "size": [0.44, 0.3, 0.03],
               "center": [0, 0.5, 0.505]}),
    );
    call("unwrap", json!({"method": "box"}));
    call("pack_uvs", json!({"weights": {"plate": 3, "corners": 2}}));
    call(
        "set_paint_mode",
        json!({"mode": "texture", "resolution": 512, "maps": "pbr"}),
    );
    for (node, preset, base, scale) in [
        ("crate", "wood_planks", "#8B5A2B", 1.67),
        ("corners", "worn_metal", "#787A7D", 1.5),
        ("plate", "bare_metal", "#C79A55", 1.0),
    ] {
        call(
            "paint_material",
            json!({"node": node, "selector": {"all": true}, "preset": preset, "base": base,
                   "scale": scale}),
        );
        // Most of the time would go into rays: the joints darken the occlusion map all the same.
        call("set_finish", json!({"node": node, "ao": {"strength": 0}}));
    }
    let rivet = |x: f32, y: f32, size: f32| {
        json!({"ellipse": {"center": [x, y], "size": [size, size]}, "height": size * 0.3,
               "bevel": size * 0.5, "bevel_curve": "circ_out"})
    };
    // Three on each corner, on the sides that the camera sees.
    let mut rivets = Vec::new();
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        for (u, v) in [(0.45, 0.45), (0.34, 0.45), (0.45, 0.34)] {
            // From the middle of the top right one, where the drawings are held.
            rivets.push(rivet(x * u - 0.395, y * v - 0.395, 0.06));
        }
    }
    for (name, point, normal) in [
        ("front", [0.395, 0.895, 0.515], [0, 0, 1]),
        ("right", [0.515, 0.895, -0.395], [1, 0, 0]),
        ("top", [0.395, 1.015, -0.395], [0, 1, 0]),
    ] {
        let at = json!({"point": point, "normal": normal});
        let (_, w) = call(
            "paint_decal",
            json!({"node": "corners", "name": name, "at": at, "shapes": rivets}),
        );
        assert!(!w.iter().any(|w| w.contains("drawing")), "{w:?}");
    }
    // "This side up": two arrows over a line, dark with old paint.
    let mut shapes = Vec::new();
    for x in [-0.08, 0.08] {
        let tip: Vec<[f32; 2]> = [
            [0.0, 0.1],
            [0.06, 0.03],
            [0.022, 0.03],
            [0.022, -0.05],
            [-0.022, -0.05],
            [-0.022, 0.03],
            [-0.06, 0.03],
        ]
        .map(|[u, v]| [x + u, v])
        .to_vec();
        shapes.push(
            json!({"polygon": {"points": tip}, "height": -0.006, "bevel": 0.007,
                            "fill": "#2A2118", "metallic": 0, "roughness": 0.9}),
        );
    }
    shapes.push(
        json!({"stroke": {"points": [[-0.14, -0.09], [0.14, -0.09]], "width": 0.024,
                          "smooth": false},
               "height": -0.006, "bevel": 0.007,
               "fill": "#2A2118", "metallic": 0, "roughness": 0.9}),
    );
    for (x, y) in [(-0.19, -0.12), (0.19, -0.12), (0.19, 0.12), (-0.19, 0.12)] {
        shapes.push(rivet(x, y, 0.032));
    }
    call(
        "paint_decal",
        json!({"node": "plate", "name": "up", "shapes": shapes,
               "at": {"point": [0, 0.5, 0.52], "normal": [0, 0, 1]}}),
    );
}

/// Presets, relief and drawings together: a crate of planks with worn metal corners, held by
/// domed rivets, and an engraved brass plate. The plate and the corners are geometry of their own,
/// or the joints of the planks would show through them. Under the render, the maps: color, normal,
/// then occlusion, roughness and metallic. Look at the golden image before you replace it.
#[test]
fn golden_showcase() {
    let env = Env::new("m16-golden-showcase");
    showcase(&env);
    let r = env.call(
        "render",
        json!({"object": "crate", "camera": "three_quarter", "cell_size": 640,
               "overlays": {"edges": false}}),
    );
    let mut image = fm_render::image::decode(&r.images[0].png).unwrap();
    let maps = env
        .engine
        .read("crate", |o| Ok(fm_paint::baked_maps(o)))
        .unwrap();
    let (normal, orm) = (maps.normal.as_ref().unwrap(), maps.orm.as_ref().unwrap());
    let side = image.w / 3;
    let small = [&maps.color, normal, orm].map(|t| {
        let full = fm_render::image::Rgba {
            w: t.width,
            h: t.height,
            px: t.rgba.clone(),
        };
        full.resize(side, side)
    });
    for y in 0..side {
        for x in 0..image.w {
            let map = small.get((x / side) as usize);
            image.px.push(map.map_or([255; 4], |m| m.get(x % side, y)));
        }
    }
    image.h += side;
    check_golden("m16_showcase", &image.to_canvas().to_png());
}

/// The view of "box" from the front, without edges.
struct Front {
    image: fm_render::image::Rgba,
    px_per_m: f32,
}

const FRONT_CELL: u32 = 512;

impl Front {
    fn of(env: &Env) -> Front {
        let r = env.call(
            "render",
            json!({"object": "box", "views": ["front"], "cell_size": FRONT_CELL,
                   "overlays": {"edges": false}}),
        );
        Front {
            image: fm_render::image::decode(&r.images[0].png).unwrap(),
            px_per_m: r.json["px_per_m"].as_f64().unwrap() as f32,
        }
    }

    /// The green at (x, y) meters from the middle of the view.
    fn at(&self, x: f32, y: f32) -> i32 {
        let middle = FRONT_CELL as f32 / 2.0 + 2.0;
        let px = |v: f32| (middle + v * self.px_per_m) as u32;
        self.image.get(px(x), px(-y) + fm_render::CAPTION_HEIGHT)[1] as i32
    }
}

/// The textured box at 512 px, with `shapes` drawn in the middle of its front.
fn engraved_box(env: &Env, maps: &str, shapes: Value) {
    let faces = textured_box(env, maps);
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "resolution": 512}),
    );
    env.call(
        "paint_decal",
        json!({"object": "box", "name": "mark", "at": {"face": first(&faces["front"])},
               "shapes": shapes}),
    );
}

fn first(ids: &Value) -> u32 {
    IdList::parse(ids.as_str().unwrap()).unwrap().sorted()[0]
}

#[test]
fn render_shows_relief() {
    let groove = json!([{"stroke": {"points": [[-0.4, 0], [0.4, 0]], "width": 0.1},
                         "height": -0.03, "bevel": 0.05, "bevel_curve": "linear"}]);
    // The two sides of the groove: the light comes from above, so the lower one catches it.
    let sides = |maps: &str| {
        let env = Env::new(&format!("m16-render-relief-{maps}"));
        engraved_box(&env, maps, groove.clone());
        let v = Front::of(&env);
        (v.at(0.1, 0.025), v.at(0.1, -0.025), v.at(0.1, 0.2))
    };
    let (upper, lower, flat) = sides("pbr");
    assert!(lower > upper + 30, "{upper} {lower}");
    assert!(upper < flat && flat < lower, "{upper} {flat} {lower}");
    let (upper, lower, flat) = sides("color");
    assert_eq!((upper, lower), (flat, flat));
}

#[test]
fn a_raised_disc_is_lit_on_the_side_of_the_light() {
    // The key light of the front view comes from above and from the right.
    let rims = |height: f32| {
        let env = Env::new(&format!("m16-render-disc-{height}"));
        let disc = json!([{"ellipse": {"size": [0.5, 0.5]}, "height": height, "bevel": 0.08}]);
        engraved_box(&env, "pbr", disc);
        let v = Front::of(&env);
        let r = 0.21;
        [v.at(0.0, r), v.at(0.0, -r), v.at(r, 0.0), v.at(-r, 0.0)]
    };
    let [top, bottom, right, left] = rims(0.05);
    assert!(
        top > bottom + 30 && right > left + 10,
        "raised: {top} {bottom} {right} {left}"
    );
    let [top, bottom, right, left] = rims(-0.05);
    assert!(
        bottom > top + 30 && left > right + 10,
        "engraved: {top} {bottom} {right} {left}"
    );
}

/// Renders of objects with color maps, to the last bit: the golden images are too tolerant.
/// The hash was recorded before `render` showed any relief. This scene stays clear of what
/// differs from one platform to another (sines, powers, letters): plain colors, square angles and
/// round sizes, with flat, smooth, mirrored and stretched boxes.
#[test]
fn color_renders_do_not_change() {
    let env = Env::new("m16-render-exact");
    textured_box(&env, "color");
    for (i, dir) in [[0, 1, 0], [1, 0, 0], [0, 0, 1]].iter().enumerate() {
        let color = ["#C0392B", "#2E86C1", "#F4D03F"][i];
        paint(
            &env,
            json!({"normal": {"direction": dir}}),
            json!({"color": color}),
        );
    }
    env.call(
        "create_box",
        json!({"object": "box", "node": "smooth", "parent": "box", "size": [0.5, 0.5, 0.5]}),
    );
    env.call(
        "set_shading",
        json!({"object": "box", "node": "smooth", "selector": {"all": true}, "mode": "smooth"}),
    );
    env.call(
        "set_transform",
        json!({"object": "box", "node": "smooth", "position": [1, 0.25, 0]}),
    );
    env.call(
        "instance_node",
        json!({"object": "box", "source": "smooth", "node": "turned",
               "transform": {"position": [-1, 0, 0.5], "scale": [-1, 2, 1]}}),
    );
    env.call("unwrap", json!({"object": "box", "method": "box"}));
    env.call(
        "paint_faces",
        json!({"object": "box", "node": "smooth", "selector": {"all": true}, "color": "#8E9AA6"}),
    );
    // Settings that only the other maps show.
    env.call(
        "set_finish",
        json!({"object": "box", "surface": {"metallic": 1}, "edges": {"round": 0.05}}),
    );
    let r = env.call("render", json!({"object": "box", "cell_size": 128}));
    let image = fm_render::image::decode(&r.images[0].png).unwrap();
    // Each row of views is a gap of 2 px, a caption of 20 and the 128 px of the views.
    let shown = image.px.chunks(image.w as usize).enumerate();
    let shown = shown
        .filter(|(y, _)| y % 150 >= 22)
        .flat_map(|(_, row)| row.as_flattened());
    // FNV-1a.
    let hash = shown.fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ *b as u64).wrapping_mul(0x100_0000_01b3)
    });
    assert_eq!(hash, 0xce06_f648_8418_4744, "{hash:#x}");
}

/// The entries of `warnings` in a response.
fn warnings(r: &Value) -> Vec<String> {
    let list = r["warnings"].as_array().cloned().unwrap_or_default();
    list.iter()
        .map(|w| w.as_str().unwrap().to_string())
        .collect()
}

/// An unwrapped plate of 1 m, "plate", that fills the texture of 512 px.
fn plate(env: &Env, maps: &str) {
    env.call("create_object", json!({"object": "plate"}));
    env.call("create_plane", json!({"object": "plate", "size": [1, 1]}));
    env.call("unwrap", json!({"object": "plate", "method": "planar"}));
    env.call(
        "set_paint_mode",
        json!({"object": "plate", "mode": "texture", "resolution": 512, "maps": maps}),
    );
    env.call(
        "paint_faces",
        json!({"object": "plate", "selector": {"all": true}, "color": "#808080"}),
    );
}

fn draw_line(env: &Env, name: &str, width: f32, bevel: f32) -> Value {
    let line = json!({"stroke": {"points": [[-0.3, 0], [0.3, 0]], "width": width},
                      "height": -0.001, "bevel": bevel});
    let args = json!({"object": "plate", "name": name, "at": {"point": [0, 0, 0], "normal": [0, 1, 0]},
                      "shapes": [line]});
    env.call("paint_decal", args).json
}

#[test]
fn too_fine_relief_is_reported() {
    let env = Env::new("m16-fine");
    plate(&env, "pbr");
    let drawn = draw_line(&env, "logo", 0.002, 0.01);
    let about = |w: &[String], what: &str| w.iter().filter(|w| w.contains(what)).count();
    let w = warnings(&drawn);
    let line = w
        .iter()
        .find(|w| w.contains("line in drawing 'logo'"))
        .expect("a warning");
    // A texel is 2 mm: the line takes one, and needs three.
    assert!(
        line.contains("node 'plate'") && line.contains("1.0 texels"),
        "{line}"
    );
    assert!(line.contains("resolution 2048"), "{line}");
    assert_eq!(about(&w, "bevel in drawing"), 0, "{w:?}");

    // The other tools say it too, until the resolution is enough.
    let finish = json!({"object": "plate", "relief": {"cavity": 0.4}});
    let fabric = json!({"object": "plate", "selector": {"all": true}, "preset": "fabric"});
    let bake = |r: u32| {
        env.call("bake_texture", json!({"object": "plate", "resolution": r}))
            .json
    };
    for r in [
        env.call("set_finish", finish.clone()).json,
        env.call("paint_material", fabric).json,
        bake(512),
        bake(1024),
    ] {
        assert_eq!(about(&warnings(&r), "line in drawing 'logo'"), 1, "{r}");
    }
    assert_eq!(about(&warnings(&bake(2048)), "drawing"), 0);
    assert_eq!(
        about(&warnings(&env.call("set_finish", finish).json), "drawing"),
        0
    );

    // A drawing only answers for itself.
    draw_line(&env, "scratch", 0.0002, 0.01);
    let w = warnings(&draw_line(&env, "logo", 0.05, 0.02));
    assert_eq!(about(&w, "drawing"), 0, "{w:?}");
    // No texture is large enough for the scratch, and the plate already has all of it.
    let w = warnings(&bake(2048));
    let scratch = w.iter().find(|w| w.contains("scratch")).unwrap();
    assert!(
        scratch.contains("make it wider") && !scratch.contains("pack_uvs"),
        "{scratch}"
    );
}

/// The calls written in a warning, such as `join_nodes {...}`.
fn calls(warning: &str) -> Vec<(String, Value)> {
    let starts = warning.match_indices(" {\"");
    let call = |(at, _): (usize, &str)| {
        let tool = warning[..at].rsplit(' ').next().unwrap();
        let args = serde_json::Deserializer::from_str(&warning[at..]).into_iter();
        (tool.to_string(), args.map(Result::unwrap).next().unwrap())
    };
    // What is not a tool is an argument.
    let tools = |(t, _): &(String, Value)| !t.starts_with('`');
    starts.map(call).filter(tools).collect()
}

/// The `weights` a warning suggests for pack_uvs.
fn weights_in(warning: &str) -> Option<Value> {
    let (_, rest) = warning.split_once("pack_uvs `weights` ")?;
    let mut json = serde_json::Deserializer::from_str(rest).into_iter();
    json.next().map(Result::unwrap)
}

#[test]
fn the_weight_suggested_is_enough() {
    let env = Env::new("m16-fine-weight");
    plate(&env, "pbr");
    let dial = json!({"object": "plate", "node": "dial", "parent": "plate", "size": [0.2, 0.2],
                      "center": [2, 0, 0]});
    env.call("create_plane", dial);
    env.call("unwrap", json!({"object": "plate", "method": "planar"}));
    env.call("pack_uvs", json!({"object": "plate"}));
    env.call(
        "paint_faces",
        json!({"object": "plate", "node": "dial", "selector": {"all": true}, "color": "#808080"}),
    );
    // A texel is a bit over 2 mm at 512 px.
    let look = |r: u32| {
        let args = json!({"object": "plate", "mode": "texture", "resolution": r});
        env.call("set_paint_mode", args);
        warnings(
            &env.call(
                "set_finish",
                json!({"object": "plate", "ao": {"strength": 0.1}}),
            )
            .json,
        )
    };
    for (width, alone) in [(0.003, true), (0.0004, false)] {
        env.call(
            "paint_decal",
            json!({"object": "plate", "node": "dial", "name": "tick",
                   "at": {"point": [2, 0, 0], "normal": [0, 1, 0]},
                   "shapes": [{"stroke": {"points": [[-0.05, 0], [0.05, 0]], "width": width},
                               "height": -0.001, "bevel": 0.05}]}),
        );
        let resolution = if alone { 512 } else { 4096 };
        env.call("pack_uvs", json!({"object": "plate"}));
        let w = look(resolution);
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(w[0].contains("no resolution up to 4096"), !alone, "{w:?}");
        let weights = weights_in(&w[0]).unwrap_or_else(|| panic!("{w:?}"));
        env.call("pack_uvs", json!({"object": "plate", "weights": weights}));
        assert_eq!(look(resolution), [""; 0], "{weights}");
        // Not far more than needed: half of it is not enough.
        let half = json!({"dial": weights["dial"].as_f64().unwrap() / 2.0});
        env.call("pack_uvs", json!({"object": "plate", "weights": half}));
        assert_eq!(look(resolution).len(), 1, "{weights}");
    }
}

#[test]
fn a_thin_line_is_reported_once() {
    let env = Env::new("m16-fine-once");
    plate(&env, "pbr");
    let w = warnings(&draw_line(&env, "logo", 0.002, 0.01));
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains("line in drawing 'logo'"), "{w:?}");
    // A line without relief beside it is another problem.
    let line = |y: f32, more: Value| {
        let mut s = json!({"stroke": {"points": [[-0.3, y], [0.3, y]], "width": 0.002}});
        s.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        s
    };
    let relief = line(0.0, json!({"height": -0.001, "bevel": 0.01}));
    let args = json!({"object": "plate", "name": "logo", "at": {"point": [0, 0, 0], "normal": [0, 1, 0]},
                      "shapes": [relief, line(0.1, json!({"fill": "#FF0000"}))]});
    let w = warnings(&env.call("paint_decal", args).json);
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].contains("the thinnest shape is 1.0 texels"), "{w:?}");
}

#[test]
fn the_example_of_set_finish_gives_no_warning() {
    let env = Env::new("m16-example");
    let reg = fm_tools::registry();
    let mut tools = reg.tools().iter();
    let about = tools.find(|t| t.name == "set_finish").unwrap();
    let example = calls(about.description).pop().unwrap().1;
    assert_eq!(example["object"], "crate");
    assert!(example["edges"]["round"].is_number(), "{example}");
    env.call("create_object", json!({"object": "crate"}));
    env.call("create_box", json!({"object": "crate", "size": [1, 1, 1]}));
    for method in ["auto", "box"] {
        env.call("unwrap", json!({"object": "crate", "method": method}));
        env.call("pack_uvs", json!({"object": "crate"}));
        env.call(
            "set_paint_mode",
            json!({"object": "crate", "mode": "texture", "resolution": 1024, "maps": "pbr"}),
        );
        env.call(
            "paint_faces",
            json!({"object": "crate", "selector": {"all": true}, "color": "#808080"}),
        );
        let r = env.call("set_finish", example.clone()).json;
        assert_eq!(r.get("warnings"), None, "{method}");
    }
}

#[test]
fn color_maps_have_no_relief_to_report() {
    let env = Env::new("m16-fine-color");
    plate(&env, "color");
    let drawn = draw_line(&env, "logo", 0.002, 0.002);
    assert!(
        !warnings(&drawn).iter().any(|w| w.contains("relief")),
        "{drawn}"
    );
    env.call(
        "set_transform",
        json!({"object": "plate", "scale": [-1, 3, 1]}),
    );
    let r = env.call("bake_texture", json!({"object": "plate"})).json;
    assert_eq!(r.get("warnings"), None);
    let r = env
        .call("export_glb", json!({"object": "plate", "path": "p.glb"}))
        .json;
    assert_eq!(r.get("warnings"), None);
}

#[test]
fn a_long_list_of_fine_relief_is_cut() {
    let env = Env::new("m16-fine-many");
    plate(&env, "pbr");
    for i in 0..8 {
        draw_line(&env, &format!("line{i}"), 0.001 + i as f32 * 0.0001, 0.05);
    }
    let w = warnings(&env.call("bake_texture", json!({"object": "plate"})).json);
    assert_eq!(w.len(), 6, "{w:?}");
    // The finest first.
    assert!(
        w[0].contains("'line0'") && w[4].contains("'line4'"),
        "{w:?}"
    );
    assert!(w[5].starts_with("and 3 more"), "{w:?}");
}

/// Editing one part of an object says nothing about the others.
#[test]
fn fine_relief_is_reported_where_it_was_edited() {
    let env = Env::new("m16-fine-scope");
    let faces = unwrapped_box(&env, 1);
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "resolution": 512, "maps": "pbr"}),
    );
    paint(&env, json!({"all": true}), json!({"color": "#808080"}));
    let side = |face: &str, normal: [i32; 3], name: &str| {
        let point = normal.map(|n| n as f32 * 0.5);
        let line = json!({"stroke": {"points": [[-0.3, 0], [0.3, 0]], "width": 0.002},
                          "height": -0.001, "bevel": 0.05});
        let args = json!({"object": "box", "name": name, "shapes": [line],
                          "at": {"point": point, "normal": normal}});
        env.call("paint_decal", args);
        faces[face].clone()
    };
    let right = side("right", [1, 0, 0], "right_line");
    let front = side("front", [0, 0, 1], "front_line");
    let about = |r: &Value| {
        let w = warnings(r);
        let named = ["right_line", "front_line", "rounded edges", "joint of"];
        named.map(|n| w.iter().filter(|w| w.contains(n)).count())
    };
    let finish = |mut args: Value| {
        args["object"] = json!("box");
        env.call("set_finish", args).json
    };
    let round = |face: &Value, r: f32| finish(json!({"selector": face, "edges": {"round": r}}));

    let r = round(&faces["left"], 0.001);
    assert_eq!(about(&r), [0, 0, 1, 0], "{r}");
    // The drawing on the faces edited is one of theirs, and the left side is not.
    let r = round(&right, 0.0);
    assert_eq!(about(&r), [1, 0, 0, 0], "{r}");
    let bricks =
        json!({"object": "box", "selector": front, "preset": "stone_bricks", "scale": 0.05});
    let r = env.call("paint_material", bricks).json;
    // This preset also rounds the edges of the front.
    assert_eq!(about(&r), [0, 1, 1, 1], "{r}");
    let r = round(&faces["back"], 0.0);
    assert_eq!(about(&r), [0, 0, 0, 0], "{r}");
    // A finish of the object is about all of it, and so is a bake.
    let r = finish(json!({"relief": {"cavity": 0.4}}));
    assert_eq!(about(&r), [1, 1, 1, 1], "{r}");
    let r = env.call("bake_texture", json!({"object": "box"})).json;
    assert_eq!(about(&r), [1, 1, 1, 1], "{r}");
}

/// The resolutions named in warnings on fine relief, without repeats.
fn resolutions(warnings: &[String]) -> BTreeSet<u32> {
    let named = warnings.iter().filter_map(|w| {
        let (_, rest) = w.split_once("resolution ")?;
        rest.split(' ').next()?.parse().ok()
    });
    named.collect()
}

#[test]
fn a_bake_names_one_resolution_for_all() {
    let env = Env::new("m16-fine-one-resolution");
    plate(&env, "pbr");
    let bake = |args: Value| {
        let mut a = json!({"object": "plate"});
        a.as_object_mut()
            .unwrap()
            .extend(args.as_object().unwrap().clone());
        warnings(&env.call("bake_texture", a).json)
    };
    // A texel is 2 mm: 1.5, 0.75 and 0.4 texels, of the 3 needed.
    draw_line(&env, "a", 0.003, 0.05);
    draw_line(&env, "b", 0.0015, 0.05);
    assert_eq!(resolutions(&bake(json!({}))), [2048].into());
    draw_line(&env, "c", 0.0008, 0.05);
    let w = bake(json!({}));
    assert_eq!((w.len(), resolutions(&w)), (3, [4096].into()), "{w:?}");
    // Also when the one that needs it is not shown.
    for i in 0..6 {
        draw_line(&env, &format!("fine{i}"), 0.00001, 0.05);
    }
    let w = bake(json!({}));
    assert!(w[5].starts_with("and 4 more"), "{w:?}");
    // It is enough, but for what no resolution can show.
    let w = bake(json!({"resolution": 4096}));
    assert!(
        w.iter().all(|w| !w.contains("'a'") && !w.contains("'c'")),
        "{w:?}"
    );
    assert_eq!(w.len(), 6, "{w:?}");
    assert!(w[0].contains("make it wider"), "{w:?}");
}

/// What tools say of an object tells whether it has PBR maps. Responses for others are as before.
#[test]
fn pbr_objects_are_told_apart() {
    let env = Env::new("m16-told-apart");
    unwrapped_box(&env, 1);
    let said = || {
        let object = json!({"object": "box"});
        [
            env.call("list_objects", json!({})).json["objects"][0].clone(),
            env.call("describe", object.clone()).json,
            env.call("get_palette", object).json,
        ]
    };
    let set = |mode: &str, maps: &str| {
        env.call(
            "set_paint_mode",
            json!({"object": "box", "mode": mode, "maps": maps}),
        );
    };
    for mode in ["texture", "palette"] {
        set(mode, "pbr");
        for r in said() {
            assert_eq!(r["maps"], "pbr", "{r}");
        }
        set(mode, "color");
        for r in said() {
            assert_eq!(r.get("maps"), None, "{r}");
        }
    }
}

/// The warnings of the tools that write maps.
fn map_warnings(env: &Env, object: &str) -> [Vec<String>; 3] {
    [
        env.call("bake_texture", json!({"object": object})),
        env.call("export_glb", json!({"object": object, "path": "a.glb"})),
        env.call("export_scene_glb", json!({"path": "b.glb"})),
    ]
    .map(|r| warnings(&r.json))
}

#[test]
fn mirrored_nodes_are_reported() {
    let env = Env::new("m16-mirrored");
    plate(&env, "pbr");
    env.call(
        "instance_node",
        json!({"object": "plate", "source": "plate", "node": "other", "parent": "plate",
               "transform": {"position": [2, 0, 0], "scale": [-1, 1, 1]}}),
    );
    // Without relief there is nothing to get wrong.
    assert_eq!(
        map_warnings(&env, "plate"),
        [[], [], []] as [[String; 0]; 3]
    );
    draw_line(&env, "logo", 0.05, 0.02);
    for w in map_warnings(&env, "plate") {
        assert_eq!(w.len(), 1, "{w:?}");
        // Only that node is listed.
        assert!(
            w[0].contains("mirrored by a negative scale: other;"),
            "{w:?}"
        );
    }
    // A file only answers for the nodes it holds.
    env.call(
        "set_visibility",
        json!({"object": "plate", "node": "other", "visible": false}),
    );
    let [baked, exported, scene] = map_warnings(&env, "plate");
    assert_eq!((baked.len(), exported.len(), scene.len()), (1, 0, 0));
    let args = json!({"object": "plate", "path": "a.glb", "include_hidden": true});
    assert_eq!(warnings(&env.call("export_glb", args).json).len(), 1);
}

/// Do what the warning of `bake_texture` about the scales of "object" says, call by call, until
/// there is none. Returns the warnings.
fn follow_scale_advice(env: &Env, object: &str) -> Vec<String> {
    let mut seen = Vec::new();
    loop {
        let [baked, exported, scene] = map_warnings(env, object);
        assert_eq!(exported, baked);
        let Some(w) = baked.first() else {
            return seen;
        };
        assert_eq!(baked.len(), 1, "{baked:?}");
        assert_eq!(scene, [format!("{object}: {w}")]);
        let calls = calls(w);
        assert!(calls.len() > 1, "{w}");
        for (tool, args) in calls {
            env.call(&tool, args);
        }
        seen.push(w.clone());
        assert!(seen.len() < 6, "{seen:#?}");
    }
}

/// Parent name, world matrix and local transform of a node of "box".
fn placed(env: &Env, node: &str) -> (String, Mat4, Mat4) {
    let of = |o: &Object| {
        let id = o.resolve_node(Some(node))?;
        let n = o.node(id);
        let parent = o.node_name(n.parent.unwrap()).to_string();
        Ok((parent, o.world_matrix(id), n.local_matrix()))
    };
    env.engine.read("box", of).unwrap()
}

fn world_box(env: &Env) -> (Vec3, Vec3) {
    let of = |o: &Object| Ok(o.world_bounds(o.root(), true).unwrap());
    env.engine.read("box", of).unwrap()
}

/// A body with a brick door on a hinge: placed, turned and scaled, with a raised disc in the
/// middle. The door is 1 m wide and 1 m high, from its hinge to its right.
fn door(env: &Env, body: [f32; 3], scale: [f32; 3]) {
    env.call("create_object", json!({"object": "box"}));
    env.call(
        "add_node",
        json!({"object": "box", "node": "body",
               "transform": {"position": [0.2, 0.1, 0], "scale": body}}),
    );
    env.call(
        "create_box",
        json!({"object": "box", "node": "door", "parent": "body", "size": [1, 1, 0.1],
               "center": [0.5, 0, 0]}),
    );
    env.call(
        "set_transform",
        json!({"object": "box", "node": "door", "position": [-0.5, 0, 0.5],
               "rotation_deg": [0, 25, 10], "scale": scale}),
    );
    env.call("unwrap", json!({"object": "box", "method": "box"}));
    env.call(
        "set_paint_mode",
        json!({"object": "box", "mode": "texture", "resolution": 1024, "maps": "pbr"}),
    );
    env.call(
        "paint_pattern",
        json!({"object": "box", "node": "door", "selector": {"all": true}, "pattern": "bricks",
               "size": [0.4, 0.2], "gap": 0.03, "gap_color": "#000000", "colors": ["#808080"],
               "grain": 0, "space": "local"}),
    );
    env.call(
        "set_finish",
        json!({"object": "box", "relief": {"joint": 0.002, "bevel": 0.012}}),
    );
    let world = placed(env, "door").1;
    let normal = world.inverse().transpose().transform_vector3(Vec3::Z);
    env.call(
        "paint_decal",
        json!({"object": "box", "node": "door", "name": "disc",
               "at": {"point": world.transform_point3(Vec3::new(0.5, 0.0, 0.05)).to_array(),
                      "normal": normal.normalize().to_array()},
               "shapes": [{"ellipse": {"size": [0.5, 0.5]}, "fill": "#808080", "height": 0.05,
                           "bevel": 0.08}]}),
    );
}

/// Give the door a handle, itself with a knob, both without relief.
fn add_handle(env: &Env) {
    for (node, parent, at, turn) in [
        ("handle", "door", [0.9, 0.0, 0.1], 30),
        ("knob", "handle", [0.0, 0.1, 0.0], 45),
    ] {
        env.call(
            "create_box",
            json!({"object": "box", "node": node, "parent": parent, "size": [0.1, 0.06, 0.04]}),
        );
        env.call(
            "set_transform",
            json!({"object": "box", "node": node, "position": at, "rotation_deg": [0, 0, turn]}),
        );
    }
    env.call(
        "unwrap",
        json!({"object": "box", "node": "handle", "method": "box"}),
    );
    env.call(
        "unwrap",
        json!({"object": "box", "node": "knob", "method": "box"}),
    );
}

/// The door still hangs where it did (`before` is what [`placed`] gave), with its rows of bricks
/// along it and its disc lit from above.
fn check_door(env: &Env, before: &(String, Mat4, Mat4)) {
    let (parent, world, local) = placed(env, "door");
    assert_eq!(parent, before.0);
    let (scale, turn, at) = local.to_scale_rotation_translation();
    assert!(scale.abs_diff_eq(Vec3::ONE, 1e-4), "{scale}");
    let old = before.2.to_scale_rotation_translation().2;
    assert!(at.abs_diff_eq(old, 1e-4), "{at} {old}");
    let want = fm_core::math::euler_xyz_deg([0.0, 25.0, 10.0]);
    assert!(turn.angle_between(want).to_degrees() < 0.05, "{turn}");
    // A row of joints goes along the whole front, seen where the old door was.
    let rows = |o: &Object| {
        let mesh = o.node(o.resolve_node(Some("door"))?).mesh.unwrap();
        let paint = fm_paint::Evaluator::new(o, mesh);
        let slot = o.state.meshes[&mesh].faces().next().unwrap().1.paint;
        let to_new = world.inverse() * before.1;
        let joint = |x: usize, y: usize| {
            let p = Vec3::new(x as f32 * 0.09 + 0.05, y as f32 * 0.01 - 0.45, 0.05);
            let c = paint.color(slot, to_new.transform_point3(p), Vec3::Z);
            c.0[0] < 10
        };
        Ok((0..90).filter(|y| (0..11).all(|x| joint(x, *y))).count())
    };
    let rows = env.engine.read("box", rows).unwrap();
    assert!((8..30).contains(&rows), "{rows}");

    let v = Front::of(env);
    let (lo, hi) = world_box(env);
    let middle = before.1.transform_point3(Vec3::new(0.5, 0.0, 0.05)) - (lo + hi) * 0.5;
    let side = |from: i32| {
        let points = (from..from + 7).map(|i| Vec2::from_angle((i as f32 * 10.0).to_radians()));
        let light = |p: Vec2| v.at(middle.x + 0.18 * p.x, middle.y + 0.2 * p.y);
        points.map(light).sum::<i32>() / 7
    };
    let (top, bottom) = (side(6), side(24));
    assert!(top > bottom + 30, "{top} {bottom}");
}

fn same_place(a: Mat4, b: Mat4) -> bool {
    a.abs_diff_eq(b, 1e-3)
}

#[test]
fn a_scaled_door_keeps_its_hinge_its_bricks_and_its_light() {
    for scale in [[-1.0, 1.0, 1.0], [1.6, 1.0, 1.0]] {
        let env = Env::new(&format!("m16-door-{}", scale[0]));
        door(&env, [1.0; 3], scale);
        let (before, bounds) = (placed(&env, "door"), world_box(&env));
        let w = follow_scale_advice(&env, "box");
        assert_eq!(w.len(), 1, "{w:#?}");
        assert!(
            !w[0].contains("descendants") && !w[0].contains("merge"),
            "{w:?}"
        );
        check_door(&env, &before);
        let after = world_box(&env);
        assert!(
            after.0.abs_diff_eq(bounds.0, 1e-3) && after.1.abs_diff_eq(bounds.1, 1e-3),
            "{after:?} {bounds:?}"
        );
    }
}

#[test]
fn the_children_of_a_mirrored_door_stay_nodes() {
    let env = Env::new("m16-door-children");
    door(&env, [1.0; 3], [-1.0, 1.0, 1.0]);
    add_handle(&env);
    let old = ["door", "handle", "knob"].map(|n| placed(&env, n));
    let w = follow_scale_advice(&env, "box");
    assert!(w[0].contains("\"descendants\":false"), "{w:?}");
    check_door(&env, &old[0]);
    for (node, old) in ["handle", "knob"].into_iter().zip(&old[1..]) {
        let (parent, world, _) = placed(&env, node);
        assert_eq!(parent, old.0);
        assert!(same_place(world, old.1), "{node}: {world} {}", old.1);
    }
}

#[test]
fn what_a_stretched_door_would_swallow_is_named() {
    let env = Env::new("m16-door-merged");
    door(&env, [1.0; 3], [1.6, 1.0, 1.0]);
    add_handle(&env);
    let (before, bounds) = (placed(&env, "door"), world_box(&env));
    let text = |env: &Env| map_warnings(env, "box")[0][0].clone();
    let w = text(&env);
    assert!(w.contains("merges") && w.contains(": handle, knob"), "{w}");
    for i in 0..5 {
        let node = format!("pin{i}");
        env.call(
            "add_node",
            json!({"object": "box", "node": node, "parent": "door"}),
        );
    }
    let w = text(&env);
    assert!(w.contains(" and 2 more"), "{w}");
    follow_scale_advice(&env, "box");
    check_door(&env, &before);
    let after = world_box(&env);
    assert!(after.0.abs_diff_eq(bounds.0, 1e-3) && after.1.abs_diff_eq(bounds.1, 1e-3));
}

#[test]
fn the_topmost_scaled_node_comes_first() {
    let env = Env::new("m16-door-body");
    door(&env, [-1.0, 1.0, 1.0], [1.0; 3]);
    let before = placed(&env, "door").1;
    let w = follow_scale_advice(&env, "box");
    // The body has no relief, but its scale is what mirrors the door.
    assert!(w[0].contains("start with 'body'"), "{w:#?}");
    assert_eq!(w.len(), 2, "{w:#?}");
    let (parent, world, _) = placed(&env, "door");
    assert_eq!(parent, "body");
    // The same place, from a frame that is not mirrored.
    assert!(same_place(
        world,
        before * Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0))
    ));
}

#[test]
fn a_door_under_a_mirrored_root_moves_under_a_node_that_undoes_it() {
    let env = Env::new("m16-door-root");
    door(&env, [1.0; 3], [1.0; 3]);
    env.call(
        "set_transform",
        json!({"object": "box", "position": [1, 0, 2], "rotation_deg": [20, 0, 40], "scale": [-1, 1, 1]}),
    );
    let (before, bounds) = (placed(&env, "door").1, world_box(&env));
    let w = follow_scale_advice(&env, "box");
    for w in &w {
        assert!(
            w.contains("The root 'box' stays scaled") || w.contains("\"parent\":\"body\""),
            "{w}"
        );
    }
    let ((parent, world, _), (above, ..)) = (placed(&env, "door"), placed(&env, "body"));
    assert_eq!((parent.as_str(), above.as_str()), ("body", "even"));
    let flip = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
    assert!(same_place(world, before * flip), "{world} {before}");
    let after = world_box(&env);
    assert!(after.0.abs_diff_eq(bounds.0, 1e-3) && after.1.abs_diff_eq(bounds.1, 1e-3));
}

#[test]
fn other_nodes_are_left_for_the_next_time() {
    let env = Env::new("m16-advice-others");
    plate(&env, "pbr");
    for i in 0..7 {
        env.call(
            "instance_node",
            json!({"object": "plate", "source": "plate", "node": format!("p{i}"),
                   "transform": {"position": [2 + i, 0, 0], "scale": [-1, 1, 1]}}),
        );
    }
    draw_line(&env, "logo", 0.05, 0.02);
    let w = map_warnings(&env, "plate")[0][0].clone();
    assert!(w.contains("Same for: p1, p2, p3, p4, p5 and 1 more"), "{w}");
    assert!(calls(&w).iter().all(|(_, a)| !a.to_string().contains("p1")));
}

#[test]
fn the_advice_on_scales_keeps_the_relief_in_place() {
    // A raised disc of 50 cm, away from the middle of a box of 1 m that is then scaled.
    for (node, scale, x) in [
        ("box", [3, 1, 1], 0.8),
        ("box", [-1, 1, 1], 0.2),
        ("part", [3, 1, 1], 0.8),
        ("part", [-1, 1, 1], 0.2),
    ] {
        let env = Env::new(&format!("m16-advice-{node}-{x}"));
        env.call("create_object", json!({"object": "box"}));
        let mut args = json!({"object": "box", "node": node, "size": [1, 1, 1]});
        if node != "box" {
            args["parent"] = json!("box");
        }
        env.call("create_box", args);
        env.call("unwrap", json!({"object": "box", "method": "box"}));
        env.call(
            "set_paint_mode",
            json!({"object": "box", "mode": "texture", "resolution": 1024, "maps": "pbr"}),
        );
        env.call(
            "paint_faces",
            json!({"object": "box", "node": node, "selector": {"all": true}, "color": "#808080"}),
        );
        env.call(
            "set_transform",
            json!({"object": "box", "node": node, "scale": scale}),
        );
        env.call(
            "paint_decal",
            json!({"object": "box", "node": node, "name": "disc",
                   "at": {"point": [x, 0, 0.5], "normal": [0, 0, 1]},
                   "shapes": [{"ellipse": {"size": [0.5, 0.5]}, "height": 0.05, "bevel": 0.08}]}),
        );
        follow_scale_advice(&env, "box");
        if node == "box" {
            // The drawing left behind, on the empty root.
            env.call("remove_decal", json!({"object": "box", "name": "disc"}));
        }
        let v = Front::of(&env);
        let r = 0.21;
        let rim = |x: f32| [v.at(x, r), v.at(x, -r), v.at(x + r, 0.0), v.at(x - r, 0.0)];
        let [top, bottom, right, left] = rim(x);
        assert!(
            top > bottom + 30 && right > left + 10,
            "{node} {scale:?}: {top} {bottom} {right} {left}"
        );
        // Nothing where a drawing that did not follow the mesh would be.
        let wrong = if x > 0.5 { x / 3.0 } else { -x };
        let flat = v.at(wrong - 0.27, 0.4);
        for y in [r, -r] {
            let there = v.at(wrong - 0.05, y);
            assert!(
                (there - flat).abs() < 15,
                "{node} {scale:?}: {there} {flat}"
            );
        }
    }
}

#[test]
fn the_advice_on_scales_spares_the_other_nodes() {
    let env = Env::new("m16-advice-shared");
    plate(&env, "pbr");
    let scale = json!({"object": "plate", "scale": [4, 1, 1], "rotation_deg": [0, 30, 0]});
    env.call("set_transform", scale);
    // Both use the mesh of the root. The first makes up for its scale, the second is mirrored.
    for (node, scale) in [("kept", [0.25, 1.0, 1.0]), ("other", [-1.0, 1.0, 1.0])] {
        env.call(
            "instance_node",
            json!({"object": "plate", "source": "plate", "node": node,
                   "transform": {"position": [0, 1, 0], "scale": scale}}),
        );
    }
    draw_line(&env, "logo", 0.05, 0.02);
    let look = || {
        let r = env.call("describe", json!({"object": "plate"})).json;
        (r["bounds"].clone(), r["faces"].clone())
    };
    let before = look();
    let w = follow_scale_advice(&env, "plate");
    assert!(w[0].contains("The root 'plate' stays scaled"), "{w:#?}");
    assert_eq!(look(), before);
    let kept = env.call("list_decals", json!({"object": "plate", "node": "kept"}));
    assert_eq!(kept.json["decals"][0]["faces_touched"], 1, "{}", kept.json);
}

#[test]
fn hidden_nodes_have_to_be_shown_before_they_are_joined() {
    let env = Env::new("m16-advice-hidden");
    plate(&env, "pbr");
    env.call(
        "instance_node",
        json!({"object": "plate", "source": "plate", "node": "other",
               "transform": {"position": [2, 0, 0], "scale": [-1, 1, 1]}}),
    );
    draw_line(&env, "logo", 0.05, 0.02);
    let shown = map_warnings(&env, "plate")[0][0].clone();
    assert!(!shown.contains("hidden"), "{shown}");
    let hide = json!({"object": "plate", "node": "other", "visible": false});
    env.call("set_visibility", hide);
    let hidden = map_warnings(&env, "plate")[0][0].clone();
    let asks = |w: &str, node: &str| {
        let first =
            format!("First show {node} (set_visibility): join_nodes leaves hidden nodes out");
        let at = w.find(&first).unwrap_or_else(|| panic!("{first}: {w}"));
        assert!(at < w.find("add_node").unwrap(), "{w}");
    };
    asks(&hidden, "other");
    // Showing a node does nothing when it is the one above that is hidden.
    env.call(
        "set_visibility",
        json!({"object": "plate", "node": "other", "visible": true}),
    );
    env.call(
        "set_visibility",
        json!({"object": "plate", "node": "plate", "visible": false}),
    );
    // Not the exports, which refuse an object that is hidden as a whole.
    let baked = env.call("bake_texture", json!({"object": "plate"})).json;
    asks(&warnings(&baked)[0], "plate");
}

#[test]
fn nodes_that_shared_a_mesh_still_share_texels() {
    let overlaps = |env: &Env| {
        let r = env.call("uv_stats", json!({"object": "plate"})).json;
        r["stats"]["overlapping_islands"].as_u64().unwrap()
    };
    // One copy to apply the scale of, then the root itself.
    for root in [false, true] {
        let env = Env::new(&format!("m16-advice-texels-{root}"));
        plate(&env, "pbr");
        let bad = json!([-1, 1, 1]);
        let (of_root, of_copy) = if root {
            (bad.clone(), bad)
        } else {
            (json!([1, 1, 1]), bad)
        };
        env.call(
            "instance_node",
            json!({"object": "plate", "source": "plate", "node": "other",
                   "transform": {"position": [2, 0, 0], "scale": of_copy}}),
        );
        env.call(
            "set_transform",
            json!({"object": "plate", "scale": of_root}),
        );
        draw_line(&env, "logo", 0.05, 0.02);
        let w = follow_scale_advice(&env, "plate");
        let with = if root { "other" } else { "plate" };
        // The geometry of the root goes to another node.
        let name = if root { "even" } else { "other" };
        let note = format!("'{name}' still shares its texels with {with}: pack_uvs separates them");
        assert!(w[0].contains(&note), "{note}: {w:?}");
        assert_ne!(overlaps(&env), 0);
        env.call("pack_uvs", json!({"object": "plate"}));
        assert_eq!(overlaps(&env), 0);
    }
    // Two copies that are joined into one node share them with each other, whoever else does.
    for more in [false, true] {
        let env = Env::new(&format!("m16-advice-texels-joined-{more}"));
        env.call("create_object", json!({"object": "plate"}));
        env.call(
            "create_plane",
            json!({"object": "plate", "node": "wing", "parent": "plate", "size": [1, 1]}),
        );
        let copy = |node: &str, parent: &str, x: f32| {
            let args = json!({"object": "plate", "source": "wing", "node": node, "parent": parent,
                              "transform": {"position": [x, 0, 0]}});
            env.call("instance_node", args);
        };
        copy("tip", "wing", 2.0);
        if more {
            copy("spare", "plate", -4.0);
        }
        env.call("unwrap", json!({"object": "plate", "method": "planar"}));
        env.call(
            "set_paint_mode",
            json!({"object": "plate", "mode": "texture", "resolution": 512, "maps": "pbr"}),
        );
        env.call(
            "paint_decal",
            json!({"object": "plate", "node": "wing", "name": "logo",
                   "at": {"point": [0, 0, 0], "normal": [0, 1, 0]},
                   "shapes": [{"stroke": {"points": [[-0.3, 0], [0.3, 0]], "width": 0.05},
                               "height": -0.001, "bevel": 0.02}]}),
        );
        env.call(
            "set_transform",
            json!({"object": "plate", "node": "wing", "scale": [1.5, 1, 1]}),
        );
        let w = follow_scale_advice(&env, "plate");
        let note = if more {
            "The parts of 'wing' still share their texels, with each other and with spare: pack_uvs separates them"
        } else {
            "The parts of 'wing' still share their texels: pack_uvs separates them"
        };
        assert!(w[0].contains(note), "{note}: {w:?}");
        assert_ne!(overlaps(&env), 0);
        env.call("pack_uvs", json!({"object": "plate"}));
        assert_eq!(overlaps(&env), 0);
    }
    // A mesh of its own has nothing to separate.
    let env = Env::new("m16-advice-texels-own");
    plate(&env, "pbr");
    env.call(
        "set_transform",
        json!({"object": "plate", "scale": [-1, 1, 1]}),
    );
    draw_line(&env, "logo", 0.05, 0.02);
    let w = follow_scale_advice(&env, "plate");
    assert!(!w[0].contains("texels"), "{w:?}");
}

#[test]
fn stretched_nodes_are_reported() {
    let env = Env::new("m16-stretched");
    plate(&env, "pbr");
    draw_line(&env, "logo", 0.05, 0.02);
    env.call(
        "instance_node",
        json!({"object": "plate", "source": "plate", "node": "long", "parent": "plate",
               "transform": {"position": [3, 0, 0], "scale": [4, 1, 1]}}),
    );
    for w in map_warnings(&env, "plate") {
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("an uneven scale: long;"), "{w:?}");
        assert!(w[0].contains("join_nodes"), "{w:?}");
    }
    // What the warning says to do works, and keeps the drawing.
    env.call("add_node", json!({"object": "plate", "node": "even"}));
    env.call(
        "join_nodes",
        json!({"object": "plate", "target": "even", "nodes": ["long"]}),
    );
    assert_eq!(
        map_warnings(&env, "plate"),
        [[], [], []] as [[String; 0]; 3]
    );
    let decals = env.call("list_decals", json!({"object": "plate", "node": "even"}));
    assert_eq!(
        decals.json["decals"].as_array().unwrap().len(),
        1,
        "{}",
        decals.json
    );
}

/// What the glTF validator flags most, checked on the showcase. This is not a validator run.
#[test]
fn the_showcase_glb_is_well_formed() {
    let env = Env::new("m16-showcase-glb");
    showcase(&env);
    let export = |name: &str| {
        let r = env.call("export_glb", json!({"object": "crate", "path": name}));
        std::fs::read(r.json["path"].as_str().unwrap()).unwrap()
    };
    let assert_maps = |glb: &[u8], glows: bool| {
        let (json, _) = glb_chunks(glb);
        assert!(!list(&json, "materials").is_empty());
        for m in list(&json, "materials") {
            let pbr = &m["pbrMetallicRoughness"];
            for texture in [
                &m["normalTexture"],
                &pbr["metallicRoughnessTexture"],
                &m["occlusionTexture"],
            ] {
                assert!(texture["index"].is_u64(), "{m}");
            }
            assert_eq!(m["emissiveTexture"]["index"].is_u64(), glows, "{m}");
        }
    };
    let glb = export("showcase.glb");
    let used = assert_well_formed(&glb);
    assert_eq!(used, BTreeSet::new(), "nothing glows");
    assert_maps(&glb, false);
    // The same with a glowing plate, for the emissive texture and its extension.
    env.call(
        "set_finish",
        json!({"object": "crate", "node": "plate",
               "surface": {"emissive": "#FFAA33", "emissive_strength": 3}}),
    );
    let glb = export("glowing.glb");
    assert_maps(&glb, true);
    let used = assert_well_formed(&glb);
    assert_eq!(
        used,
        BTreeSet::from(["KHR_materials_emissive_strength".to_string()])
    );
}

/// A hidden object leaves nothing in the file, and one given twice is written once.
#[test]
fn only_what_is_shown_brings_its_textures() {
    let env = Env::new("m16-export-unused");
    glowing_metal_crate(&env, 4.0);
    for name in ["plain", "last"] {
        env.call("create_object", json!({"object": name}));
        env.call("create_box", json!({"object": name, "size": [1, 1, 1]}));
    }
    let maps = "box box_orm box_emissive";
    let show = |object: &str, visible: bool| {
        let args = json!({"object": object, "node": object, "visible": visible});
        env.call("set_visibility", args);
    };
    for (hidden, objects, images) in [
        ("box", ["box", "plain", "last"], "plain last".to_string()),
        ("plain", ["plain", "box", "last"], format!("{maps} last")),
        ("last", ["box", "plain", "last"], format!("{maps} plain")),
        ("plain", ["last", "box", "last"], format!("last {maps}")),
    ] {
        show(hidden, false);
        let args = json!({"path": "all.glb", "objects": objects});
        let glb = export(&env, "export_scene_glb", args);
        assert_eq!(glb.listed().join(" "), images);
        let shown = fm_tools::tools::export::preview_glb(&env.engine, &objects.map(String::from));
        let (shown, _) = glb_chunks(&shown.unwrap().bytes);
        for doc in [&glb.json, &shown] {
            let names: Vec<&Value> = list(doc, "images").iter().map(|i| &i["name"]).collect();
            assert_eq!(names, images.split(' ').collect::<Vec<_>>());
            // Each root still has the material of its object.
            let roots = doc["scenes"][0]["nodes"].as_array().unwrap();
            assert_eq!(
                roots.len(),
                objects.iter().filter(|o| **o != hidden).count()
            );
            let mut used = BTreeSet::new();
            for root in roots {
                let node = &doc["nodes"][index(root)];
                let mesh = &doc["meshes"][index(&node["mesh"])];
                let material = index(&mesh["primitives"][0]["material"]);
                assert_eq!(doc["materials"][material]["name"], node["name"]);
                used.insert(material);
            }
            assert_eq!(list(doc, "materials").len(), used.len());
        }
        show(hidden, true);
    }
}

/// The entries of an array of the glTF JSON; none when it is left out.
fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], Vec::as_slice)
}

fn index(v: &Value) -> usize {
    v.as_u64().unwrap_or_else(|| panic!("not an index: {v}")) as usize
}

/// Checks a GLB written with PBR maps and returns the extensions it uses.
fn assert_well_formed(glb: &[u8]) -> BTreeSet<String> {
    // The `gltf` crate checks the schema and the indices it follows.
    gltf::Gltf::from_slice(glb).unwrap();
    assert_eq!(glb[..4], *b"glTF");
    assert_eq!(glb[8..12], (glb.len() as u32).to_le_bytes());
    assert_eq!(glb.len() % 4, 0);
    let (json, bin) = glb_chunks(glb);
    assert_no_empty(&json, "root");
    let buffer = index(&json["buffers"][0]["byteLength"]);
    assert_eq!(list(&json, "buffers").len(), 1);
    assert!(buffer <= bin.len() && bin.len() < buffer + 4);

    let views: Vec<&[u8]> = list(&json, "bufferViews")
        .iter()
        .map(|v| {
            let at = v["byteOffset"].as_u64().unwrap_or(0) as usize;
            let len = index(&v["byteLength"]);
            assert!(at.is_multiple_of(4) && len > 0 && at + len <= buffer, "{v}");
            &bin[at..at + len]
        })
        .collect();
    let mut used_views = BTreeSet::new();
    let mut used_accessors = BTreeSet::new();

    // The numbers of an accessor, and how many make one element.
    let mut read = |i: usize, target: u64| -> (Vec<f64>, usize) {
        used_accessors.insert(i);
        let a = &json["accessors"][i];
        let width = match a["type"].as_str().unwrap() {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            t => panic!("type {t}"),
        };
        let (component, size) = (index(&a["componentType"]), index(&a["count"]) * width);
        let view = index(&a["bufferView"]);
        used_views.insert(view);
        assert_eq!(json["bufferViews"][view]["target"], target, "{a}");
        let values: Vec<f64> = match component {
            5123 => views[view]
                .chunks(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]) as f64)
                .collect(),
            5125 => views[view]
                .chunks(4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64)
                .collect(),
            5126 => views[view]
                .chunks(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64)
                .collect(),
            t => panic!("component type {t}"),
        };
        assert!(size > 0 && values.len() == size, "{a}");
        assert!(values.iter().all(|v| v.is_finite()), "{a}");
        // Declared bounds are the true ones.
        for (key, pick) in [("min", f64::min as fn(f64, f64) -> f64), ("max", f64::max)] {
            if let Some(bounds) = a.get(key) {
                for k in 0..width {
                    let column = values.iter().skip(k).step_by(width).copied();
                    let (said, true_) = (bounds[k].as_f64().unwrap(), column.reduce(pick).unwrap());
                    assert_eq!(said as f32, true_ as f32, "{a}");
                }
            }
        }
        (values, width)
    };

    let unit = |v: &[f64]| (v[..3].iter().map(|x| x * x).sum::<f64>().sqrt() - 1.0).abs() < 1e-4;
    let materials = list(&json, "materials");
    for mesh in list(&json, "meshes") {
        for p in list(mesh, "primitives") {
            let attributes = p["attributes"].as_object().unwrap();
            let material = &materials[index(&p["material"])];
            assert_eq!(
                attributes.contains_key("TANGENT"),
                material.get("normalTexture").is_some(),
                "tangents go with a normal map"
            );
            let position = &json["accessors"][index(&attributes["POSITION"])];
            assert!(position["min"].is_array() && position["max"].is_array());
            let n = index(&position["count"]);
            for (name, accessor) in attributes {
                let (values, width) = read(index(accessor), 34962);
                assert_eq!(values.len(), n * width, "{name}");
                let want = match name.as_str() {
                    "POSITION" | "NORMAL" => 3,
                    "TANGENT" => 4,
                    "TEXCOORD_0" => 2,
                    other => panic!("attribute {other}"),
                };
                assert_eq!(width, want, "{name}");
                for v in values.chunks(width) {
                    match name.as_str() {
                        "NORMAL" => assert!(unit(v), "{v:?}"),
                        "TANGENT" => assert!(unit(v) && v[3].abs() == 1.0, "{v:?}"),
                        "TEXCOORD_0" => assert!(v.iter().all(|x| (0.0..=1.0).contains(x))),
                        _ => {}
                    }
                }
            }
            let (indices, width) = read(index(&p["indices"]), 34963);
            assert!(width == 1 && indices.len() % 3 == 0);
            assert!(indices.iter().all(|&i| (i as usize) < n));
        }
    }

    for image in list(&json, "images") {
        assert_eq!(image["mimeType"], "image/png");
        let view = index(&image["bufferView"]);
        used_views.insert(view);
        assert!(json["bufferViews"][view].get("target").is_none());
        let png = views[view];
        assert_eq!(png[..8], *b"\x89PNG\r\n\x1a\n");
        assert_eq!(png[12..16], *b"IHDR");
        let header = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        assert_eq!((header(16), header(20)), (512, 512));
        let decoded = fm_render::image::decode(png).unwrap();
        assert_eq!((decoded.w, decoded.h), (512, 512));
    }

    let mut used_textures = BTreeSet::new();
    let mut extensions = BTreeSet::new();
    let factor = |v: &Value| {
        if !v.is_null() {
            let all = v.as_array().map_or_else(|| vec![v.clone()], Clone::clone);
            assert!(
                all.iter()
                    .all(|x| (0.0..=1.0).contains(&x.as_f64().unwrap()))
            );
        }
    };
    for m in materials {
        let pbr = &m["pbrMetallicRoughness"];
        for info in [
            &pbr["baseColorTexture"],
            &pbr["metallicRoughnessTexture"],
            &m["normalTexture"],
            &m["occlusionTexture"],
            &m["emissiveTexture"],
        ] {
            if !info.is_null() {
                used_textures.insert(index(&info["index"]));
                assert_eq!(info["texCoord"], 0);
            }
        }
        for v in [
            &pbr["baseColorFactor"],
            &pbr["metallicFactor"],
            &pbr["roughnessFactor"],
            &m["emissiveFactor"],
        ] {
            factor(v);
        }
        if let Some(used) = m["extensions"].as_object() {
            extensions.extend(used.keys().cloned());
            let strength = &m["extensions"]["KHR_materials_emissive_strength"];
            assert!(strength["emissiveStrength"].as_f64().unwrap() > 1.0);
        }
    }
    let declared: BTreeSet<String> = list(&json, "extensionsUsed")
        .iter()
        .map(|e| e.as_str().unwrap().to_string())
        .collect();
    assert_eq!(declared, extensions);
    assert!(list(&json, "extensionsRequired").is_empty());

    let mut used_images = BTreeSet::new();
    let mut used_samplers = BTreeSet::new();
    for t in list(&json, "textures") {
        used_images.insert(index(&t["source"]));
        used_samplers.insert(index(&t["sampler"]));
    }
    // Indices are in range, and nothing is left unused.
    for (what, used) in [
        ("textures", used_textures),
        ("images", used_images),
        ("samplers", used_samplers),
        ("accessors", used_accessors),
        ("bufferViews", used_views),
    ] {
        let all: BTreeSet<usize> = (0..list(&json, what).len()).collect();
        assert_eq!(used, all, "{what}");
    }
    extensions
}

/// glTF forbids empty arrays and objects.
fn assert_no_empty(v: &Value, at: &str) {
    match v {
        Value::Array(a) => {
            assert!(!a.is_empty(), "empty array at {at}");
            a.iter().for_each(|x| assert_no_empty(x, at));
        }
        Value::Object(m) => {
            assert!(!m.is_empty(), "empty object at {at}");
            m.iter().for_each(|(k, x)| assert_no_empty(x, k));
        }
        _ => {}
    }
}

/// Prints the bake and export times of the showcase. It asserts nothing about time: run it
/// alone, in release, on a quiet machine:
/// `cargo test --release -p fm-tools --test m16_materials showcase_timings -- --ignored --nocapture`.
/// `SHOWCASE_RESOLUTION` changes the 1024 px.
#[test]
#[ignore = "timing, prints only"]
fn showcase_timings() {
    let env = Env::new("m16-showcase-timings");
    showcase(&env);
    let resolution = std::env::var("SHOWCASE_RESOLUTION");
    let resolution: u32 = resolution.map_or(1024, |r| r.parse().unwrap());
    env.call(
        "set_paint_mode",
        json!({"object": "crate", "mode": "texture", "resolution": resolution}),
    );
    for node in ["crate", "corners", "plate"] {
        env.call(
            "set_finish",
            json!({"object": "crate", "node": node, "ao": {"strength": 0.5}}),
        );
    }
    for maps in ["pbr", "color"] {
        env.call(
            "set_paint_mode",
            json!({"object": "crate", "mode": "texture", "maps": maps}),
        );
        let bake = || {
            let start = std::time::Instant::now();
            env.engine
                .read("crate", |o| {
                    fm_paint::bake_with_stats(o);
                    Ok(())
                })
                .unwrap();
            start.elapsed().as_secs_f64()
        };
        let first = bake();
        let mut cached: Vec<f64> = (0..5).map(|_| bake()).collect();
        cached.sort_by(f64::total_cmp);
        let start = std::time::Instant::now();
        env.call("export_glb", json!({"object": "crate", "path": "t.glb"}));
        println!(
            "{resolution} px, maps {maps}: first bake {first:.3} s, with AO cached {:.3} s (median of 5, {:.3} to {:.3}), export after a bake {:.3} s",
            cached[2],
            cached[0],
            cached[4],
            start.elapsed().as_secs_f64()
        );
    }
}
