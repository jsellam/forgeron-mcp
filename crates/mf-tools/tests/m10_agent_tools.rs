//! M10: smoothing groups, outline extrusion, bridge, batch, camera fitting, tool hints.

mod common;
use common::*;
use mf_render::{Camera, Overlays, RenderOptions};
use mf_tools::ErrorCode;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn smoothing_groups_by_angle_selection_and_face_groups() {
    let env = Env::new("m10-smooth");
    env.call("create_object", json!({"object": "can"}));
    let c = env.call(
        "create_cylinder",
        json!({"object": "can", "radius": 0.5, "height": 1, "segments": 16}),
    );
    let r = env.call(
        "set_smoothing_groups",
        json!({"object": "can", "angle": 30}),
    );
    assert_eq!(r.json["group_count"], 3, "{}", r.json);
    assert_eq!(r.json["groups"][0]["faces"], c.json["faces"]["sides"]);
    assert_eq!(r.json["flat_faces"], "");
    // one undo step brings flat shading back
    env.call("undo", json!({"object": "can"}));
    let l = env.call("list_smoothing_groups", json!({"object": "can"}));
    assert_eq!(l.json["group_count"], 0);
    // named face groups become smoothing groups; ungrouped faces stay flat
    env.call(
        "set_group",
        json!({"object": "can", "selector": c.json["faces"]["sides"], "group": "body"}),
    );
    let r = env.call(
        "set_smoothing_groups",
        json!({"object": "can", "from_face_groups": true}),
    );
    assert_eq!(r.json["group_count"], 1, "{}", r.json);
    // a 45 degree chamfer lets a 50 degree limit smooth the whole can
    env.call(
        "bevel",
        json!({"object": "can", "edges": {"border_of": {"group": "body"}}, "width": 0.05}),
    );
    let r = env.call(
        "set_smoothing_groups",
        json!({"object": "can", "angle": 50}),
    );
    assert_eq!(r.json["group_count"], 1, "{}", r.json);
    // the overlay colors the faces
    let plain = env.call("render", json!({"object": "can"}));
    let tinted = env.call(
        "render",
        json!({"object": "can", "overlays": {"smoothing": true}}),
    );
    assert_ne!(plain.images[0].png, tinted.images[0].png);
    for bad in [
        json!({"object": "can"}),
        json!({"object": "can", "angle": 30, "from_face_groups": true}),
        json!({"object": "can", "from_face_groups": true, "selector": {"all": true}}),
        json!({"object": "can", "angle": 200}),
    ] {
        assert_eq!(
            env.err("set_smoothing_groups", bad).code,
            ErrorCode::InvalidArgument
        );
    }
}

#[test]
fn outlines_become_closed_solids_in_every_plane() {
    let env = Env::new("m10-outline");
    env.call("create_object", json!({"object": "o"}));
    // a concave L, drawn both ways round
    let l = [[0, 0], [2, 0], [2, 1], [1, 1], [1, 3], [0, 3]];
    let rev: Vec<_> = l.iter().rev().collect();
    for (plane, axis) in [("xy", 2), ("zy", 0), ("xz", 1)] {
        for (k, outline) in [json!(l), json!(rev)].into_iter().enumerate() {
            let node = format!("{plane}{k}");
            let r = env.call(
                "extrude_outline",
                json!({"object": "o", "node": node, "parent": "o", "outline": outline, "plane": plane,
                       "depth": 0.5, "bevel": if k == 1 { 0.05 } else { 0.0 }}),
            );
            let v = env
                .call("validate_mesh", json!({"object": "o", "node": node}))
                .json;
            assert!(
                v["closed"] == true && v["inside_out"] != true && v["valid"] == true,
                "{node}: {v}"
            );
            // the front faces the plane's positive axis
            let mut dir = [0.0; 3];
            dir[axis] = 1.0;
            let f = env.call(
                "select_faces",
                json!({"object": "o", "node": node, "selector": {"normal": {"direction": dir, "max_angle_deg": 5}}}),
            );
            assert_eq!(f.json["faces"], r.json["faces"]["front"], "{node}");
        }
    }
    let e = env.err(
        "extrude_outline",
        json!({"object": "o", "node": "x", "parent": "o", "outline": [[0,0],[1,1],[1,0],[0,1]], "depth": 1}),
    );
    assert!(e.message.contains("crosses itself"), "{e:?}");
}

#[test]
fn bridge_joins_openings() {
    let env = Env::new("m10-bridge");
    env.call("create_object", json!({"object": "o"}));
    let a = env.call("create_box", json!({"object": "o"}));
    let b = env.call("create_box", json!({"object": "o", "center": [0, 3, 0]}));
    let r = env.call(
        "bridge",
        json!({"object": "o", "a": {"faces": a.json["faces"]["top"]}, "b": {"faces": b.json["faces"]["bottom"]},
               "segments": 2, "group": "neck"}),
    );
    assert!(r.json["faces_created"].as_str().unwrap().contains('-'));
    let v = env.call("validate_mesh", json!({"object": "o"})).json;
    assert!(v["valid"] == true && v["closed"] == true, "{v}");
    assert_eq!(
        env.call("describe", json!({"object": "o"})).json["faces"],
        18
    );
    let e = env.err(
        "bridge",
        json!({"object": "o", "a": {}, "b": {"faces": "1"}}),
    );
    assert_eq!(e.code, ErrorCode::InvalidArgument);
}

#[test]
fn a_batch_is_one_edit_or_none() {
    let env = Env::new("m10-batch");
    env.call("create_object", json!({"object": "o"}));
    let r = env.call(
        "batch",
        json!({"object": "o", "calls": [
            {"tool": "create_box"},
            {"tool": "inset", "args": {"selector": "$0.faces.top", "thickness": 0.1, "depth": -0.1}},
            {"tool": "set_transform", "args": {"node": "o", "position": [0, 1, 0]}},
            {"tool": "render", "args": {"cell_size": 128}}
        ]}),
    );
    assert_eq!(r.json["version"], 1);
    assert_eq!(r.images.len(), 1);
    assert_eq!(r.json["results"][1]["tool"], "inset");
    let d = env.call("describe", json!({"object": "o"})).json;
    assert_eq!((&d["faces"], &d["undo_available"]), (&json!(10), &json!(1)));

    // a failing call leaves nothing behind
    let e = env.err(
        "batch",
        json!({"object": "o", "calls": [
            {"tool": "delete", "args": {"faces": {"all": true}}},
            {"tool": "extrude", "args": {"selector": "0", "distance": 1}}
        ]}),
    );
    assert!(e.message.contains("call 1 (extrude)"), "{e:?}");
    assert_eq!(e.details.unwrap()["failed_call"], 1);
    let d2 = env.call("describe", json!({"object": "o"})).json;
    assert_eq!(d, d2);

    // reading only: no new version
    let r = env.call(
        "batch",
        json!({"object": "o", "calls": [{"tool": "describe"}]}),
    );
    assert_eq!(r.json["version"], 1);

    let bad = |calls: Value| env.err("batch", json!({"object": "o", "calls": calls}));
    assert!(
        bad(json!([{"tool": "undo"}]))
            .message
            .contains("cannot run")
    );
    assert!(
        bad(json!([{"tool": "export_glb", "args": {"path": "x.glb"}}]))
            .message
            .contains("cannot run")
    );
    assert!(bad(json!([])).message.contains("1 to 100"));
    let e = bad(
        json!([{"tool": "describe"}, {"tool": "extrude", "args": {"selector": "$0.nope", "distance": 1}}]),
    );
    assert!(e.message.contains("no 'nope'"), "{e:?}");
    let e = env.err(
        "batch",
        json!({"object": "o", "expected_version": 9, "calls": [{"tool": "describe"}]}),
    );
    assert_eq!(e.code, ErrorCode::Conflict);
    // IDs keep growing after a batch and its undo
    env.call("undo", json!({"object": "o"}));
    let r = env.call("create_box", json!({"object": "o"}));
    assert_ne!(r.json["faces"]["top"], "0", "{}", r.json);
}

/// A lopsided little tractor: its outline differs from every side.
fn build_tractor(env: &Env, name: &str) {
    env.call("create_object", json!({"object": name}));
    env.call(
        "extrude_outline",
        json!({"object": name, "plane": "zy", "depth": 1.0,
               "outline": [[1.8, 0.5], [1.8, 1.1], [0.3, 1.3], [0.2, 2.2], [-0.9, 2.2], [-1.0, 0.5]]}),
    );
    env.call(
        "create_cylinder",
        json!({"object": name, "node": "wheel", "parent": name, "radius": 0.8, "height": 0.4,
               "rotation_deg": [0, 0, 90], "center": [0.8, 0.8, -0.6]}),
    );
    env.call(
        "create_cylinder",
        json!({"object": name, "node": "pipe", "parent": name, "radius": 0.08, "height": 0.9, "center": [-0.3, 1.6, 1.2]}),
    );
}

/// Save what a camera sees as a reference picture.
fn photo(env: &Env, object: &str, file: &str, cam: Camera, w: u32, h: u32) {
    use mf_tools::tools::render::{FaceColors, snapshot, with_items};
    let snap = env
        .engine
        .read(object, |o| {
            Ok(snapshot(o, o.root(), false, &BTreeMap::new()))
        })
        .unwrap();
    let opts = RenderOptions {
        overlays: Overlays::default(),
        ..Default::default()
    };
    let png = with_items(&snap, FaceColors::Smoothing, |i, p, b| {
        mf_render::render_camera_canvas(i, p, b, &cam, w, h, &opts)
            .canvas
            .to_png()
    })
    .unwrap();
    std::fs::write(env.engine.project_dir().join(file), png).unwrap();
}

#[test]
fn the_camera_of_a_reference_is_found() {
    let env = Env::new("m10-fit");
    build_tractor(&env, "t");
    let shots = [(-40.0, 18.0, 35.0), (65.0, -8.0, 50.0), (150.0, 35.0, 25.0)];
    for (i, (yaw, pitch, fov)) in shots.into_iter().enumerate() {
        let cam = Camera {
            yaw_deg: yaw,
            pitch_deg: pitch,
            fov_deg: fov,
            ..Default::default()
        };
        let file = format!("shot{i}.png");
        photo(&env, "t", &file, cam, 640, 480);
        let t = std::time::Instant::now();
        let r = env.call(
            "compare_reference",
            json!({"object": "t", "reference": file, "fit_camera": true, "ignore_shadows": false}),
        );
        let f = &r.json["camera_fit"];
        eprintln!("shot {i}: {f} in {:?}", t.elapsed());
        assert!(f["iou"].as_f64().unwrap() > 0.97, "{f}");
        let found = std::iter::once(f).chain(f["alternatives"].as_array().unwrap());
        // the true camera is the answer, or one of the listed look-alikes
        assert!(
            found.into_iter().any(|c| {
                close(c["yaw_deg"].as_f64().unwrap(), yaw as f64, 4.0)
                    && close(c["pitch_deg"].as_f64().unwrap(), pitch as f64, 4.0)
            }),
            "{f}"
        );
        assert!(close(
            r.json["camera"]["yaw_deg"].as_f64().unwrap(),
            f["yaw_deg"].as_f64().unwrap(),
            0.01
        ));
        // from a rough guess, the right one directly
        let r = env.call(
            "compare_reference",
            json!({"object": "t", "reference": file, "fit_camera": true, "ignore_shadows": false,
                   "camera": {"yaw_deg": yaw + 20.0, "pitch_deg": pitch + 12.0}}),
        );
        let f = &r.json["camera_fit"];
        assert!(
            close(f["yaw_deg"].as_f64().unwrap(), yaw as f64, 4.0),
            "{f}"
        );
        assert!(r.json["silhouette"]["iou"].as_f64().unwrap() > 0.95);
    }
    // a model that does not look like the picture says so
    env.call("create_object", json!({"object": "pole"}));
    env.call(
        "create_box",
        json!({"object": "pole", "size": [0.1, 5, 0.1]}),
    );
    let r = env.call(
        "compare_reference",
        json!({"object": "pole", "reference": "shot0.png", "fit_camera": true, "ignore_shadows": false}),
    );
    assert!(
        r.json["camera_fit"]["note"]
            .as_str()
            .unwrap()
            .contains("weak match")
    );
    env.call("create_object", json!({"object": "empty"}));
    let e = env.err(
        "compare_reference",
        json!({"object": "empty", "reference": "shot0.png", "fit_camera": true, "ignore_shadows": false}),
    );
    assert!(e.message.contains("no visible geometry"), "{e:?}");
}

#[test]
fn only_harmless_tools_claim_to_be_read_only() {
    let reg = mf_tools::registry();
    let get = |n: &str| reg.get(n).unwrap();
    for n in [
        "render",
        "describe",
        "compare_reference",
        "list_smoothing_groups",
    ] {
        assert!(get(n).is_read_only(), "{n}");
    }
    // these write files or open a browser
    for n in [
        "export_glb",
        "export_scene_glb",
        "preview",
        "extrude",
        "batch",
    ] {
        assert!(!get(n).is_read_only(), "{n}");
    }
    assert!(get("delete_object").is_destructive() && !get("extrude").is_destructive());
}
