//! M8: hand-painted textures: ramps, patterns, finishes, presets.

mod common;
use common::*;
use mf_tools::{ErrorCode, ToolContext};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The house, unwrapped, in texture mode, walls grey and roof brown.
fn textured_house(env: &Env) {
    build_house(env);
    env.call("unwrap", json!({"object": "house", "method": "box"}));
    env.call(
        "set_paint_mode",
        json!({"object": "house", "mode": "texture", "resolution": 256}),
    );
    env.call(
        "paint_faces",
        json!({"object": "house", "selector": {"all": true}, "color": "#808080"}),
    );
    env.call(
        "paint_group",
        json!({"object": "house", "group": "roof", "color": "#6B4A30"}),
    );
}

fn version(env: &Env, object: &str) -> u64 {
    env.engine.read(object, |o| Ok(o.version)).unwrap()
}

fn texture_colors(env: &Env, object: &str) -> BTreeSet<[u8; 4]> {
    env.engine
        .read(object, |o| {
            Ok(mf_paint::baked(o).rgba.iter().copied().collect())
        })
        .unwrap()
}

/// Finish overrides of the ops used by the roof faces.
fn roof_overrides(env: &Env) -> Vec<mf_scene::paint::FinishOverride> {
    env.engine
        .read("house", |o| {
            let mesh = &o.state.meshes[&o.node(o.root()).mesh.unwrap()];
            Ok(mesh.groups["roof"]
                .iter()
                .map(|f| {
                    let slot = mesh.face(*f).unwrap().paint.unwrap();
                    o.state.paint.ops[slot as usize].finish
                })
                .collect())
        })
        .unwrap()
}

#[test]
fn ramp_and_pattern_paint_faces() {
    let env = Env::new("m8-generators");
    textured_house(&env);
    let before = texture_colors(&env, "house").len();
    let r = env.call(
        "paint_pattern",
        json!({"object": "house", "selector": {"all": true}, "pattern": "bricks", "size": [0.4, 0.2],
               "colors": ["#8A8478", "#A49E90"], "gap_color": "#3A3530"}),
    );
    assert!(r.json["faces_painted"].as_u64().unwrap() > 0);
    let colors = texture_colors(&env, "house");
    assert!(colors.contains(&[0x3A, 0x35, 0x30, 255]));
    assert!(colors.len() > before + 3, "{} {}", colors.len(), before);
    let r = env.call(
        "paint_ramp",
        json!({"object": "house", "selector": {"group": "roof"}, "colors": ["#304020", "#60A040"], "scale": 0.5}),
    );
    assert!(r.json["faces_painted"].as_u64().unwrap() > 0);
    assert!(texture_colors(&env, "house").len() > colors.len());
}

#[test]
fn repaint_keeps_finish_override() {
    let env = Env::new("m8-inherit");
    textured_house(&env);
    let ctx = ToolContext::new(&env.engine);
    env.engine
        .mutate(&ctx, "house", |o| {
            let mesh = &o.state.meshes[&o.node(o.root()).mesh.unwrap()];
            let roof = *mesh.groups["roof"].iter().next().unwrap();
            let slot = mesh.face(roof).unwrap().paint.unwrap();
            o.state.paint.ops[slot as usize].finish.edges.highlight = Some(0.8);
            Ok(())
        })
        .unwrap();
    env.call(
        "paint_faces",
        json!({"object": "house", "selector": {"group": "roof"}, "color": "#AA2020"}),
    );
    env.call(
        "paint_pattern",
        json!({"object": "house", "selector": {"group": "roof"}, "pattern": "tiles", "size": [0.3, 0.3], "colors": ["#AA2020"]}),
    );
    let o = roof_overrides(&env);
    assert!(o.iter().all(|f| f.edges.highlight == Some(0.8)), "{o:?}");
    // walls never had an override
    let walls_clean = env
        .engine
        .read("house", |o| {
            let mesh = &o.state.meshes[&o.node(o.root()).mesh.unwrap()];
            Ok(mesh
                .faces()
                .filter(|(f, _)| !mesh.groups["roof"].contains(f))
                .all(|(_, face)| {
                    o.state.paint.ops[face.paint.unwrap() as usize]
                        .finish
                        .is_empty()
                }))
        })
        .unwrap();
    assert!(walls_clean);
    // modeling keeps it: extrude a roof face
    let roof_face = env
        .engine
        .read("house", |o| {
            let mesh = &o.state.meshes[&o.node(o.root()).mesh.unwrap()];
            Ok(*mesh.groups["roof"].iter().next().unwrap())
        })
        .unwrap();
    env.call(
        "extrude",
        json!({"object": "house", "selector": [roof_face], "distance": 0.2}),
    );
    let highlighted = env
        .engine
        .read("house", |o| {
            Ok(o.state
                .paint
                .ops
                .iter()
                .filter(|op| op.finish.edges.highlight == Some(0.8))
                .count())
        })
        .unwrap();
    assert!(highlighted >= 1);
}

#[test]
fn bad_params_are_rejected_without_mutation() {
    let env = Env::new("m8-bad");
    textured_house(&env);
    let v = version(&env, "house");
    let bad: Vec<(&str, Value)> = vec![
        (
            "paint_ramp",
            json!({"object": "house", "selector": {"all": true}, "colors": ["#000000"], "scale": 1}),
        ),
        (
            "paint_ramp",
            json!({"object": "house", "selector": {"all": true}, "colors": vec!["#000000"; 9], "scale": 1}),
        ),
        (
            "paint_ramp",
            json!({"object": "house", "selector": {"all": true}, "colors": ["#000000", "#FFFFFF"], "scale": 0}),
        ),
        (
            "paint_ramp",
            json!({"object": "house", "selector": {"all": true}, "colors": ["#000000", "#FFFFFF"], "scale": -1}),
        ),
        (
            "paint_ramp",
            json!({"object": "house", "selector": {"all": true}, "colors": ["#000000", "nope"], "scale": 1}),
        ),
        (
            "paint_ramp",
            json!({"object": "house", "selector": {"all": true}, "colors": ["#000000", "#FFFFFF"], "scale": 1, "warp": 2}),
        ),
        (
            "paint_pattern",
            json!({"object": "house", "selector": {"all": true}, "pattern": "bricks", "size": [0, 1], "colors": ["#000000"]}),
        ),
        (
            "paint_pattern",
            json!({"object": "house", "selector": {"all": true}, "pattern": "bricks", "size": [1, 1], "colors": []}),
        ),
        (
            "paint_pattern",
            json!({"object": "house", "selector": {"all": true}, "pattern": "bricks", "size": [1, 1], "colors": ["#000000"], "gap": -0.1}),
        ),
        (
            "paint_pattern",
            json!({"object": "house", "selector": {"all": true}, "pattern": "bricks", "size": [1, 1], "colors": ["#000000"], "grain": 1.5}),
        ),
    ];
    for (tool, args) in bad {
        let e = env.err(tool, args.clone());
        assert_eq!(e.code, ErrorCode::InvalidArgument, "{tool} {args}: {e:?}");
    }
    // unknown enum values are rejected by the schema
    assert!(
        env.reg
            .call(
                &ToolContext::new(&env.engine),
                "paint_pattern",
                json!({"object": "house", "selector": {"all": true}, "pattern": "hexes", "size": [1, 1], "colors": ["#000000"]}),
            )
            .is_err()
    );
    assert_eq!(version(&env, "house"), v);
}

#[test]
fn new_tools_need_texture_mode() {
    let env = Env::new("m8-mode");
    build_house(&env);
    let e = env.err(
        "paint_ramp",
        json!({"object": "house", "selector": {"all": true}, "colors": ["#000000", "#FFFFFF"], "scale": 1}),
    );
    assert_eq!(e.code, ErrorCode::ModeUnsupported);
    let e = env.err(
        "paint_pattern",
        json!({"object": "house", "selector": {"all": true}, "pattern": "planks", "size": [1, 0.1], "colors": ["#000000"]}),
    );
    assert_eq!(e.code, ErrorCode::ModeUnsupported);
}

fn baked_bytes(env: &Env, object: &str) -> Vec<[u8; 4]> {
    env.engine
        .read(object, |o| Ok(mf_paint::baked(o).rgba.clone()))
        .unwrap()
}

fn object_finish(env: &Env) -> mf_scene::paint::Finish {
    env.engine
        .read("house", |o| Ok(o.state.paint.finish))
        .unwrap()
}

#[test]
fn set_finish_defaults_and_overrides() {
    let env = Env::new("m8-finish");
    textured_house(&env);
    let plain = baked_bytes(&env, "house");
    let r = env.call(
        "set_finish",
        json!({"object": "house", "edges": {"highlight": 0.5, "highlight_tint": "#FFFFFF"}}),
    );
    assert_eq!(r.json["finish"]["edges"]["highlight"], 0.5);
    assert_eq!(r.json["finish"]["edges"]["highlight_tint"], "#FFFFFF");
    assert_ne!(baked_bytes(&env, "house"), plain);
    assert_eq!(object_finish(&env).edges.highlight, 0.5);
    // a scoped override
    let r = env.call(
        "set_finish",
        json!({"object": "house", "selector": {"group": "roof"}, "edges": {"crease": 0.8}}),
    );
    let roof_count = roof_overrides(&env).len();
    assert_eq!(r.json["faces"], roof_count);
    assert_eq!(r.json["finish"]["edges"]["crease"], 0.8);
    assert!(
        roof_overrides(&env)
            .iter()
            .all(|o| o.edges.crease == Some(0.8))
    );
    // object defaults still reach the roof for fields it did not set
    env.call(
        "set_finish",
        json!({"object": "house", "edges": {"highlight": 0.2}}),
    );
    let fin = object_finish(&env);
    for o in roof_overrides(&env) {
        let r = fin.resolve(&o);
        assert_eq!((r.edges.highlight, r.edges.crease), (0.2, 0.8));
    }
    // reset the roof
    env.call(
        "set_finish",
        json!({"object": "house", "selector": {"group": "roof"}, "reset": true}),
    );
    assert!(roof_overrides(&env).iter().all(|o| o.is_empty()));
    // node alone overrides every face of the node, not the object defaults
    env.call(
        "set_finish",
        json!({"object": "house", "node": "house", "ao": {"strength": 0.5}}),
    );
    assert_eq!(object_finish(&env).ao.strength, 0.0);
    assert!(
        roof_overrides(&env)
            .iter()
            .all(|o| o.ao.strength == Some(0.5))
    );
    // object reset
    env.call("set_finish", json!({"object": "house", "reset": true}));
    assert_eq!(object_finish(&env), mf_scene::paint::Finish::default());
}

#[test]
fn set_finish_validates() {
    let env = Env::new("m8-finish-bad");
    textured_house(&env);
    let v = version(&env, "house");
    for args in [
        json!({"object": "house", "edges": {"highlight": 2}}),
        json!({"object": "house", "edges": {"width": 0}}),
        json!({"object": "house", "edges": {"angle": 200}}),
        json!({"object": "house", "edges": {"highlight_tint": "red"}}),
        json!({"object": "house", "ao": {"radius": -1}}),
        json!({"object": "house", "variation": {"hue": 400}}),
        json!({"object": "house", "variation": {"scale": 0}}),
    ] {
        let e = env.err("set_finish", args.clone());
        assert_eq!(e.code, ErrorCode::InvalidArgument, "{args}");
    }
    assert_eq!(version(&env, "house"), v);
    let env = Env::new("m8-finish-palette");
    build_house(&env);
    let e = env.err(
        "set_finish",
        json!({"object": "house", "edges": {"highlight": 0.5}}),
    );
    assert_eq!(e.code, ErrorCode::ModeUnsupported);
}

#[test]
fn undo_restores_previous_bake() {
    let env = Env::new("m8-undo");
    textured_house(&env);
    let before = baked_bytes(&env, "house");
    env.call(
        "set_finish",
        json!({"object": "house", "edges": {"highlight": 0.6}, "ao": {"strength": 0.5}}),
    );
    assert_ne!(baked_bytes(&env, "house"), before);
    env.call("undo", json!({"object": "house"}));
    assert_eq!(baked_bytes(&env, "house"), before);
}

#[test]
fn instances_share_overrides() {
    let env = Env::new("m8-instances");
    build_house(&env);
    env.call(
        "create_box",
        json!({"object": "house", "node": "chimney", "parent": "house", "size": [0.4, 1, 0.4], "center": [1, 4, 1]}),
    );
    env.call(
        "instance_node",
        json!({"object": "house", "source": "chimney", "node": "chimney2"}),
    );
    env.call("unwrap", json!({"object": "house", "method": "box"}));
    env.call(
        "set_paint_mode",
        json!({"object": "house", "mode": "texture", "resolution": 256}),
    );
    env.call(
        "paint_faces",
        json!({"object": "house", "node": "chimney", "selector": {"all": true}, "color": "#884422"}),
    );
    let r = env.call(
        "set_finish",
        json!({"object": "house", "node": "chimney", "edges": {"highlight": 0.5}}),
    );
    assert_eq!(r.json["affected_instances"], json!(["chimney2"]));
}

#[test]
fn mask_channels_render() {
    let env = Env::new("m8-channels");
    textured_house(&env);
    env.call(
        "set_finish",
        json!({"object": "house", "edges": {"highlight": 0.5}, "ao": {"strength": 0.5}}),
    );
    for ch in ["color", "edges", "ao"] {
        let r = env.call("render_texture", json!({"object": "house", "channel": ch}));
        assert_eq!(r.images.len(), 1, "{ch}");
        assert_eq!(r.json["channel"], ch);
    }
    let edges = env.call(
        "render_texture",
        json!({"object": "house", "channel": "edges", "show_islands": false}),
    );
    let color = env.call(
        "render_texture",
        json!({"object": "house", "channel": "color", "show_islands": false}),
    );
    assert_ne!(edges.images[0].png, color.images[0].png);
    let env = Env::new("m8-channels-palette");
    build_house(&env);
    let e = env.err(
        "render_texture",
        json!({"object": "house", "channel": "edges"}),
    );
    assert_eq!(e.code, ErrorCode::ModeUnsupported);
}

#[test]
fn thin_band_warning() {
    let env = Env::new("m8-thin");
    textured_house(&env);
    env.call("bake_texture", json!({"object": "house", "resolution": 64}));
    let r = env.call(
        "set_finish",
        json!({"object": "house", "edges": {"highlight": 1, "width": 0.005}}),
    );
    let w = r.json["warnings"].as_array().unwrap();
    assert!(w[0].as_str().unwrap().contains("house"), "{w:?}");
    let r = env.call("bake_texture", json!({"object": "house"}));
    assert!(!r.json["warnings"].as_array().unwrap().is_empty());
    let r = env.call(
        "set_finish",
        json!({"object": "house", "edges": {"width": 0.3}}),
    );
    assert!(r.json.get("warnings").is_none());
}

#[test]
fn paint_material_applies_preset_and_echoes_it() {
    let env = Env::new("m8-material");
    textured_house(&env);
    let plain = baked_bytes(&env, "house");
    let r = env.call(
        "paint_material",
        json!({"object": "house", "selector": {"all": true}, "preset": "stone_bricks", "base": "#8A8478"}),
    );
    assert_eq!(r.json["operation"]["pattern"], "bricks");
    assert_eq!(r.json["finish"]["edges"]["highlight"], 0.7);
    assert!(
        r.json["finish"].get("variation").is_none()
            || r.json["finish"]["variation"].get("value").is_none()
    );
    assert!(r.json["faces_painted"].as_u64().unwrap() > 0);
    assert_ne!(baked_bytes(&env, "house"), plain);
    // an object-level setting the preset left unset still applies
    env.call(
        "set_finish",
        json!({"object": "house", "variation": {"value": 0.3}}),
    );
    let fin = object_finish(&env);
    for o in roof_overrides(&env) {
        assert_eq!(fin.resolve(&o).variation.value, 0.3);
        assert_eq!(fin.resolve(&o).edges.highlight, 0.7);
    }
    let e = env.err(
        "paint_material",
        json!({"object": "house", "selector": {"all": true}, "preset": "lava"}),
    );
    assert_eq!(e.code, ErrorCode::InvalidArgument);
    assert!(e.message.contains("wood_planks"));
}

/// A crate with recessed panels: wood planks with stone-brick bottom, edges and AO.
#[test]
fn hand_painted_crate_golden() {
    let env = Env::new("m8-golden");
    env.call("create_object", json!({"object": "crate"}));
    let b = env.call(
        "create_box",
        json!({"object": "crate", "size": [1, 1, 1], "center": [0, 0.5, 0]}),
    );
    for side in ["front", "right"] {
        env.call(
            "inset",
            json!({"object": "crate", "selector": b.json["faces"][side], "thickness": 0.1, "depth": -0.04}),
        );
    }
    env.call("unwrap", json!({"object": "crate", "method": "box"}));
    env.call(
        "set_paint_mode",
        json!({"object": "crate", "mode": "texture", "resolution": 512}),
    );
    env.call(
        "paint_material",
        json!({"object": "crate", "selector": {"all": true}, "preset": "wood_planks"}),
    );
    env.call(
        "paint_material",
        json!({"object": "crate", "selector": b.json["faces"]["bottom"], "preset": "stone_bricks"}),
    );
    let r = env.call(
        "render",
        json!({"object": "crate", "views": ["front", "right", "top"], "cell_size": 384}),
    );
    check_golden("hand_painted_crate", &r.images[0].png);
}
