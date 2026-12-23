//! join_nodes: merging node meshes into one, keeping placement and attributes.

mod common;
use common::Env;
use serde_json::{Value, json};

fn world_points(env: &Env, node: &str) -> Vec<[f64; 3]> {
    let g = env.call(
        "get_geometry",
        json!({"object": "bot", "node": node, "space": "world"}),
    );
    g.json["positions"]
        .as_object()
        .unwrap()
        .values()
        .map(|p| {
            let a = p.as_array().unwrap();
            [0, 1, 2].map(|i| a[i].as_f64().unwrap())
        })
        .collect()
}

fn contains_point(set: &[[f64; 3]], p: [f64; 3]) -> bool {
    set.iter()
        .any(|q| (0..3).all(|i| (q[i] - p[i]).abs() < 2e-3))
}

fn pivot_world(env: &Env, node: &str) -> Value {
    let d = env.call("describe", json!({"object": "bot", "node": node}));
    d.json["tree"]["pivot_world"].clone()
}

/// body (box) with an arm (rotated box, painted, sharp edges, its own group), a mirrored
/// instance of the arm (negative scale) and a hand under the arm.
fn build(env: &Env) {
    env.call("create_object", json!({"object": "bot"}));
    env.call(
        "create_box",
        json!({"object": "bot", "node": "body", "parent": "bot", "size": [1, 1, 1]}),
    );
    env.call(
        "add_node",
        json!({"object": "bot", "node": "arm", "parent": "body",
               "transform": {"position": [1, 0.5, 0], "rotation_deg": [0, 0, 30]}}),
    );
    env.call(
        "create_box",
        json!({"object": "bot", "node": "arm", "size": [0.4, 1, 0.4], "group": "armor"}),
    );
    env.call(
        "paint_faces",
        json!({"object": "bot", "node": "arm", "selector": {"all": true}, "color": "#C42027"}),
    );
    env.call(
        "mark_sharp",
        json!({"object": "bot", "node": "arm", "edges": {"all": true}}),
    );
    env.call(
        "instance_node",
        json!({"object": "bot", "source": "arm", "node": "arm_m", "parent": "body",
               "transform": {"position": [-1, 0.5, 0], "rotation_deg": [0, 0, -30], "scale": [-1, 1, 1]}}),
    );
    env.call(
        "add_node",
        json!({"object": "bot", "node": "hand", "parent": "arm",
               "transform": {"position": [0, -0.7, 0]}}),
    );
    env.call(
        "create_box",
        json!({"object": "bot", "node": "hand", "size": [0.2, 0.2, 0.2]}),
    );
}

#[test]
fn join_keeps_world_geometry_paint_groups_and_flags() {
    let env = Env::new("join_nodes");
    build(&env);
    let arm = world_points(&env, "arm");
    let arm_m = world_points(&env, "arm_m");
    let hand_pivot = pivot_world(&env, "hand");

    let out = env.call(
        "join_nodes",
        json!({"object": "bot", "target": "body", "exclude": ["hand"]}),
    );
    assert_eq!(out.json["joined"], json!(["arm", "arm_m"]));
    assert_eq!(out.json["reparented"], json!(["hand"]));
    assert_eq!(out.json["faces_added"], 12);
    assert_eq!(out.json["target_faces"], 18);

    // Same place in the world.
    let body = world_points(&env, "body");
    for p in arm.iter().chain(&arm_m) {
        assert!(contains_point(&body, *p), "{p:?} lost by the join");
    }
    // The hand stays where it was, now under the body.
    let d = env.call("describe", json!({"object": "bot"}));
    let names: Vec<String> = d.json["tree"]["children"][0]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, vec!["hand"]);
    assert_eq!(pivot_world(&env, "hand"), hand_pivot);

    // Groups (original and per joined node), paint and sharp edges survive.
    let g = env.call("list_groups", json!({"object": "bot", "node": "body"}));
    let groups = g.json["groups"].to_string();
    for name in ["armor", "arm", "arm_m"] {
        assert!(
            groups.contains(&format!("\"{name}\"")),
            "group {name} missing: {groups}"
        );
    }
    let pal = env.call("get_palette", json!({"object": "bot"}));
    let red = pal.json["colors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["color"] == "#C42027")
        .unwrap();
    assert_eq!(red["faces"], 12);
    let e = env.call(
        "get_geometry",
        json!({"object": "bot", "node": "body", "selector": {"group": "arm_m"}, "include": ["edges"]}),
    );
    assert!(e.json["edges"].to_string().contains("sharp"));

    // The mirrored copy still faces outward: no flipped or inside-out shells.
    let v = env.call("validate_mesh", json!({"object": "bot", "node": "body"}));
    assert_eq!(v.json["valid"], true, "{}", v.json);
    let issues = v.json["issues"].to_string();
    assert!(!issues.contains("inside"), "{issues}");
    assert!(!issues.contains("winding"), "{issues}");

    // One undo brings the three nodes back.
    env.call("undo", json!({"object": "bot"}));
    let l = env.call("list_objects", json!({}));
    assert_eq!(l.json["objects"][0]["nodes"], 5);
}

#[test]
fn join_refuses_ancestors_and_empty_selections() {
    let env = Env::new("join_nodes_errors");
    build(&env);
    let err = env.err(
        "join_nodes",
        json!({"object": "bot", "target": "hand", "nodes": ["body"], "descendants": false}),
    );
    assert!(err.message.contains("ancestor"), "{}", err.message);
    let err = env.err(
        "join_nodes",
        json!({"object": "bot", "target": "body", "exclude": ["arm", "arm_m"]}),
    );
    assert!(err.message.contains("no node left"), "{}", err.message);
    // nodes listed explicitly, without their descendants
    let out = env.call(
        "join_nodes",
        json!({"object": "bot", "target": "body", "nodes": ["arm"], "descendants": false}),
    );
    assert_eq!(out.json["joined"], json!(["arm"]));
    assert_eq!(out.json["reparented"], json!(["hand"]));
}
