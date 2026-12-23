//! M9: reference fidelity: shaped primitives, sweep / lathe / array, edge selectors,
//! parts on faces, z-fighting checks, perspective cameras and reference comparison.

mod common;
use common::*;
use fm_tools::ErrorCode;
use serde_json::{Value, json};

fn count_ids(v: &Value) -> usize {
    let s = v.as_str().unwrap_or("");
    if s.is_empty() {
        return 0;
    }
    s.split(',')
        .map(|p| match p.split_once('-') {
            Some((a, b)) => b.parse::<usize>().unwrap() - a.parse::<usize>().unwrap() + 1,
            None => 1,
        })
        .sum()
}

fn valid(env: &Env, object: &str, node: Option<&str>) -> Value {
    let mut args = json!({"object": object});
    if let Some(n) = node {
        args["node"] = json!(n);
    }
    env.call("validate_mesh", args).json
}

#[test]
fn shaped_boxes_and_cylinders() {
    let env = Env::new("m9-shaped");
    env.call("create_object", json!({"object": "plinth"}));
    let out = env.call(
        "create_box",
        json!({"object": "plinth", "size": [1, 0.5, 1], "taper": [0.7, 0.7], "bevel": 0.03, "bevel_segments": 2}),
    );
    assert_eq!(count_ids(&out.json["faces"]["bevel"]), 12 * 2 + 8);
    let v = valid(&env, "plinth", None);
    assert_eq!(v["valid"], true, "{v}");
    assert_eq!(v["closed"], true);
    // a bevel too large for the box is explained
    let e = env.err(
        "create_box",
        json!({"object": "plinth", "size": [0.1, 0.1, 0.1], "bevel": 0.2, "center": [3, 0, 0]}),
    );
    assert_eq!(e.code, ErrorCode::GeometryError);
    assert!(e.message.contains("too large for this box"));
    let out = env.call(
        "create_cylinder",
        json!({"object": "plinth", "node": "knob", "parent": "plinth", "radius": 0.1, "height": 0.1, "segments": 6, "bevel": 0.01, "center": [0, 0.3, 0]}),
    );
    assert!(count_ids(&out.json["faces"]["bevel"]) > 0);
    assert_eq!(valid(&env, "plinth", Some("knob"))["valid"], true);
}

#[test]
fn edge_selectors_drive_bevel_and_flags() {
    let env = Env::new("m9-edges");
    env.call("create_object", json!({"object": "crate"}));
    env.call(
        "create_box",
        json!({"object": "crate", "size": [1, 1, 1], "segments": [2, 1, 1]}),
    );
    let out = env.call(
        "mark_sharp",
        json!({"object": "crate", "edges": {"sharper_than": 30}}),
    );
    // 12 box edges, 4 of them split in two by the X segment
    assert_eq!(out.json["edges_changed"], 16);
    let out = env.call(
        "bevel",
        json!({"object": "crate", "edges": {"all_of": [{"flag": "sharp"}, {"parallel_to": {"axis": [0, 1, 0]}}]}, "width": 0.05}),
    );
    assert_eq!(count_ids(&out.json["faces_created"]), 4);
    assert_eq!(valid(&env, "crate", None)["valid"], true);
    let e = env.err(
        "bevel",
        json!({"object": "crate", "edges": {"boundary": true}, "width": 0.05}),
    );
    assert_eq!(e.code, ErrorCode::InvalidArgument);
    assert!(e.message.contains("matched no edges"));
    let e = env.err(
        "mark_seams",
        json!({"object": "crate", "edges": {"sharpest": 1}}),
    );
    assert_eq!(e.code, ErrorCode::InvalidArgument);
}

#[test]
fn torus_tube_lathe_sweep_are_valid() {
    let env = Env::new("m9-shapes");
    env.call("create_object", json!({"object": "set"}));
    env.call(
        "create_torus",
        json!({"object": "set", "node": "ring", "parent": "set", "major_radius": 0.5, "minor_radius": 0.1}),
    );
    env.call(
        "create_tube",
        json!({"object": "set", "node": "pipe", "parent": "set", "outer_radius": 0.2, "inner_radius": 0.15, "height": 1, "rotation_deg": [0, 0, 90]}),
    );
    env.call(
        "lathe",
        json!({"object": "set", "node": "vase", "parent": "set", "profile": [[0.0, 0.0], [0.3, 0.05], [0.2, 0.6], [0.25, 0.8]], "segments": 12}),
    );
    let out = env.call(
        "sweep",
        json!({"object": "set", "node": "arch", "parent": "set", "profile": {"rect": [0.1, 0.2]},
               "path": {"arc": {"center": [0, 1, 0], "radius": 0.6, "plane": "xy"}}}),
    );
    assert_eq!(out.json["up"], json!([0.0, 0.0, 1.0]));
    assert_eq!(out.json["path_points"], 13);
    env.call(
        "sweep",
        json!({"object": "set", "node": "rim", "parent": "set", "profile": {"circle": {"radius": 0.03, "segments": 6}},
               "path": {"arc": {"radius": 1, "plane": "xz", "end_deg": 360, "segments": 24}}, "closed": true}),
    );
    for n in ["ring", "pipe", "vase", "arch", "rim"] {
        let v = valid(&env, "set", Some(n));
        assert_eq!(v["valid"], true, "{n}: {v}");
        assert_eq!(v["closed"], true, "{n}: {v}");
    }
}

#[test]
fn arrays_copy_faces() {
    let env = Env::new("m9-array");
    env.call("create_object", json!({"object": "fence"}));
    env.call(
        "create_box",
        json!({"object": "fence", "size": [0.1, 1, 0.1], "group": "post"}),
    );
    let out = env.call(
        "array",
        json!({"object": "fence", "count": 5, "offset": [0.5, 0, 0], "group": "posts"}),
    );
    assert_eq!(out.json["copies"].as_array().unwrap().len(), 4);
    assert_eq!(count_ids(&out.json["faces_created"]), 24);
    let g = env.call("list_groups", json!({"object": "fence"})).json;
    assert!(g.to_string().contains("posts"), "{g}");
    env.call("create_object", json!({"object": "hub"}));
    env.call(
        "create_box",
        json!({"object": "hub", "size": [0.1, 0.1, 0.6], "center": [0, 0, 0.5]}),
    );
    env.call(
        "array",
        json!({"object": "hub", "count": 6, "radial": {"axis": [0, 1, 0]}}),
    );
    let v = valid(&env, "hub", None);
    assert_eq!(v["valid"], true);
    assert_eq!(v["z_fighting_count"], 0);
    let e = env.err("array", json!({"object": "hub", "count": 3}));
    assert!(e.message.contains("offset"));
}

#[test]
fn parts_on_faces() {
    let env = Env::new("m9-place");
    env.call("create_object", json!({"object": "cabinet"}));
    env.call("create_box", json!({"object": "cabinet", "node": "body", "parent": "cabinet", "size": [1, 2, 0.5], "center": [0, 1, 0]}));
    let fr = env.call(
        "face_frame",
        json!({"object": "cabinet", "node": "body", "faces": {"normal": {"direction": [0, 0, 1]}}}),
    );
    let f = &fr.json["frames"][0];
    assert_eq!(f["u"], json!([1.0, 0.0, 0.0]));
    assert_eq!(f["v"], json!([0.0, 1.0, 0.0]));
    assert_eq!(f["size"], json!([1.0, 2.0]));
    assert_eq!(f["origin"], json!([0.0, 1.0, 0.25]));
    let out = env.call(
        "place_on_face",
        json!({"object": "cabinet", "node": "body", "faces": {"normal": {"direction": [0, 0, 1]}},
               "shape": "cylinder", "radius": 0.02, "height": 0.02, "segments": 6, "bevel": 0.004,
               "pattern": "corners", "margin": 0.03, "target_node": "screws", "group": "metal"}),
    );
    assert_eq!(out.json["parts"], 4);
    assert_eq!(out.json["node_created"], true);
    let pts = out.json["placements"][0]["points"].as_array().unwrap();
    assert!(
        pts.iter().any(|p| p == &json!([0.45, 1.95, 0.25])),
        "{pts:?}"
    );
    // a raised panel centered on the front, then a row of handles on the panel
    // (parts stacked on the same face would share their sunken base plane)
    env.call(
        "place_on_face",
        json!({"object": "cabinet", "node": "body", "faces": {"normal": {"direction": [0, 0, 1]}},
               "shape": "box", "size": [0.8, 1.8, 0.02], "bevel": 0.005, "target_node": "panel"}),
    );
    env.call(
        "place_on_face",
        json!({"object": "cabinet", "node": "panel", "faces": {"normal": {"direction": [0, 0, 1], "max_angle_deg": 1}},
               "shape": "box", "size": [0.15, 0.03, 0.04], "pattern": {"row": 2}, "anchor": "top", "margin": 0.2,
               "target_node": "handles"}),
    );
    let v = env
        .call(
            "validate_mesh",
            json!({"object": "cabinet", "all_nodes": true}),
        )
        .json;
    assert_eq!(v["valid"], true, "{v}");
    assert_eq!(v["z_fighting_count"], 0, "parts sink into the face: {v}");
    // too small a face for the pattern
    let e = env.err(
        "place_on_face",
        json!({"object": "cabinet", "node": "body", "faces": {"normal": {"direction": [0, 0, 1]}},
               "shape": "sphere", "radius": 0.6, "pattern": {"grid": [3, 3]}}),
    );
    assert!(e.message.contains("too small"), "{}", e.message);
    // an oversized part is placed with a warning
    let out = env.call(
        "place_on_face",
        json!({"object": "cabinet", "node": "body", "faces": {"normal": {"direction": [1, 0, 0]}},
               "shape": "box", "size": [1, 0.1, 0.05], "target_node": "trim"}),
    );
    assert!(
        out.json["warnings"]
            .to_string()
            .contains("larger than face")
    );
}

#[test]
fn z_fighting_is_reported() {
    let env = Env::new("m9-zfight");
    env.call("create_object", json!({"object": "wall"}));
    env.call(
        "create_box",
        json!({"object": "wall", "node": "a", "parent": "wall", "size": [2, 2, 0.2]}),
    );
    // b's front face lies in a's front plane and overlaps it
    env.call("create_box", json!({"object": "wall", "node": "b", "parent": "wall", "size": [0.5, 0.5, 0.2], "center": [0.5, 0.5, 0]}));
    let v = valid(&env, "wall", Some("b"));
    assert!(v["z_fighting_count"].as_u64().unwrap() >= 2, "{v}");
    let z = &v["z_fighting"][0];
    assert_eq!(z["node"], "b");
    assert_eq!(z["other_node"], "a");
    assert!(v["issues"].to_string().contains("z-fighting"));
    env.call(
        "move",
        json!({"object": "wall", "node": "b", "selector": {"all": true}, "offset": [0, 0, 0.01]}),
    );
    let v = valid(&env, "wall", Some("b"));
    // the top and bottom of b still lie inside a's volume but in no shared plane
    assert_eq!(v["z_fighting_count"], 0, "{v}");
}

#[test]
fn camera_renders() {
    let env = Env::new("m9-camera");
    build_house(&env);
    let out = env.call(
        "render",
        json!({"object": "house", "camera": "three_quarter"}),
    );
    assert_eq!(out.images.len(), 1);
    assert_eq!(out.json["image"], json!({"width": 772, "height": 600}));
    assert_eq!(out.json["cameras"][0]["yaw_deg"], 35.0);
    let out = env.call(
        "render",
        json!({"object": "house", "cameras": ["three_quarter", {"yaw_deg": -120, "pitch_deg": 10, "zoom": 1.5}], "cell_size": 256, "aspect": 1}),
    );
    assert_eq!(out.json["cameras"].as_array().unwrap().len(), 2);
    let e = env.err(
        "render",
        json!({"object": "house", "camera": "three_quarter", "views": ["front"]}),
    );
    assert_eq!(e.code, ErrorCode::InvalidArgument);
    let e = env.err(
        "render",
        json!({"object": "house", "camera": {"fov_deg": 200}}),
    );
    assert!(e.message.contains("fov_deg"));
}

fn write_png(env: &Env, name: &str, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) {
    let mut cv = fm_render::canvas::Canvas::new(w, h, [255, 255, 255, 255]);
    for y in 0..h {
        for x in 0..w {
            cv.put(x as i32, y as i32, f(x, y));
        }
    }
    std::fs::write(env.engine.project_dir().join(name), cv.to_png()).unwrap();
}

#[test]
fn compare_reference_with_silhouettes() {
    let env = Env::new("m9-compare");
    env.call("create_object", json!({"object": "sign"}));
    env.call(
        "create_box",
        json!({"object": "sign", "size": [2, 1, 0.05]}),
    );
    // reference: a dark 2:1 rectangle on a white background
    write_png(&env, "ref.png", 400, 300, |x, y| {
        if (100..300).contains(&x) && (100..200).contains(&y) {
            [40, 60, 90, 255]
        } else {
            [250, 250, 250, 255]
        }
    });
    let front = json!({"yaw_deg": 0, "pitch_deg": 0, "fov_deg": 20});
    let out = env.call(
        "compare_reference",
        json!({"object": "sign", "reference": "ref.png", "camera": front, "size": 400}),
    );
    assert_eq!(out.images.len(), 1);
    let s = &out.json["silhouette"];
    assert!(s["iou"].as_f64().unwrap() > 0.9, "{s}");
    assert!(
        (s["reference_aspect"].as_f64().unwrap() - 2.0).abs() < 0.05,
        "{s}"
    );
    assert_eq!(s["missing_in_model"], json!([]));
    // a square model against the same reference: the sides are missing
    env.call("create_object", json!({"object": "tile"}));
    env.call(
        "create_box",
        json!({"object": "tile", "size": [1, 1, 0.05]}),
    );
    let out = env.call(
        "compare_reference",
        json!({"object": "tile", "reference": "ref.png", "camera": front, "size": 400}),
    );
    let s = &out.json["silhouette"];
    assert!(s["iou"].as_f64().unwrap() < 0.6, "{s}");
    let missing = s["missing_in_model"].to_string();
    assert!(missing.contains("left") && missing.contains("right"), "{s}");
    // a busy background: no silhouette, a reason instead
    write_png(&env, "busy.png", 64, 64, |x, y| {
        [(x * 4) as u8, (y * 4) as u8, 128, 255]
    });
    let out = env.call(
        "compare_reference",
        json!({"object": "sign", "reference": "busy.png"}),
    );
    assert!(out.json["silhouette_skipped"].is_string());
    let e = env.err(
        "compare_reference",
        json!({"object": "sign", "reference": "missing.png"}),
    );
    assert_eq!(e.code, ErrorCode::NotFound);
}
