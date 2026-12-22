//! M12: extrude_steps, limbs grown out of a face in one skin.

mod common;
use common::*;
use mf_tools::ErrorCode;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn bar(env: &Env, segments: [u32; 3]) -> String {
    env.call("create_object", json!({"object": "o"}));
    let b = env.call(
        "create_box",
        json!({"object": "o", "size": [2, 1, 1], "segments": segments}),
    );
    b.json["faces"]["top"].as_str().unwrap().to_string()
}

fn steps(env: &Env, selector: &Value, steps: Value, point: bool) -> Value {
    let r = env.call(
        "extrude_steps",
        json!({"object": "o", "selector": selector, "steps": steps, "point": point}),
    );
    let v = env.call("validate_mesh", json!({"object": "o"})).json;
    assert_eq!(v["valid"], true, "{v}");
    assert_eq!(v["closed"], true, "{v}");
    r.json
}

/// Number of connected pieces of the root mesh.
fn shells(env: &Env) -> usize {
    env.engine
        .read("o", |o| {
            let m = o.node_mesh(o.root()).unwrap();
            let mut root: BTreeMap<u32, u32> = m.vertices().map(|(v, _)| (v, v)).collect();
            fn find(r: &BTreeMap<u32, u32>, mut v: u32) -> u32 {
                while r[&v] != v {
                    v = r[&v];
                }
                v
            }
            for (_, f) in m.faces() {
                for w in f.verts.windows(2) {
                    let (a, b) = (find(&root, w[0]), find(&root, w[1]));
                    root.insert(a, b);
                }
            }
            Ok(root.iter().filter(|(a, b)| a == b).count())
        })
        .unwrap()
}

/// Center and normal of a face.
fn face(env: &Env, id: &str) -> ([f32; 3], [f32; 3]) {
    let id: u32 = id.parse().unwrap();
    env.engine
        .read("o", |o| {
            let m = o.node_mesh(o.root()).unwrap();
            let f = m.face(id).unwrap();
            Ok((m.face_centroid(f).into(), m.face_normal(f).into()))
        })
        .unwrap()
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
}

#[test]
fn steps_follow_the_end_face() {
    let env = Env::new("m12-path");
    let top = bar(&env, [1, 1, 1]);
    // Up 1, turn right (+X), then 2 that way.
    let r = steps(
        &env,
        &json!(top),
        json!([{"extrude": 1, "scale": [0.25, 0.5], "tilt": [90, 0]}, {"extrude": 2}]),
        false,
    );
    assert_eq!(r["faces"]["top"], top.as_str());
    assert_eq!(r["rings"].as_array().unwrap().len(), 2);
    let (c, n) = face(&env, &top);
    assert!(near(n, [1.0, 0.0, 0.0]), "{n:?}");
    assert!(near(c, [2.0, 1.5, 0.0]), "{c:?}");
    // `aim` ends facing the direction whatever came before.
    steps(
        &env,
        &json!(top),
        json!([{"extrude": 1, "aim": [0, 0, 1], "scale": 0.3}]),
        false,
    );
    assert!(near(face(&env, &top).1, [0.0, 0.0, 1.0]));
    assert_eq!(shells(&env), 1);
}

#[test]
fn a_step_without_extrude_only_reshapes() {
    let env = Env::new("m12-reshape");
    let top = bar(&env, [1, 1, 1]);
    let before = env.call("describe", json!({"object": "o"})).json["faces"].clone();
    let r = steps(
        &env,
        &json!(top),
        json!([{"scale": 0.5, "offset": [0.2, 0]}]),
        false,
    );
    assert_eq!(r["faces"]["sides"], "");
    assert_eq!(
        env.call("describe", json!({"object": "o"})).json["faces"],
        before
    );
    assert!(near(face(&env, &top).0, [0.2, 0.5, 0.0]));
}

#[test]
fn neighbours_grow_in_one_skin_and_points_close() {
    let env = Env::new("m12-fingers");
    bar(&env, [4, 1, 1]);
    for i in 0..4 {
        let x = -0.75 + 0.5 * i as f32;
        let sel = json!({"all_of": [{"normal": {"direction": [0, 1, 0]}},
            {"position": {"axis": "x", "min": x - 0.1, "max": x + 0.1}}, {"position": {"axis": "y", "max": 0.51}}]});
        let r = steps(
            &env,
            &sel,
            json!([{"inset": 0.03, "extrude": 0.5}, {"extrude": 0.3, "tilt": [0, 20], "scale": 0.8, "repeat": 3}]),
            i == 3,
        );
        assert_eq!(r["rings"].as_array().unwrap().len(), 4);
        assert_eq!(r["faces"]["top"] == "", i == 3);
        assert!(r.get("warnings").is_none(), "{r}");
    }
    assert_eq!(shells(&env), 1);
}

#[test]
fn flat_gives_a_planar_end_on_a_curved_start() {
    let env = Env::new("m12-flat");
    bar(&env, [4, 1, 1]);
    // Bend the top: its two ends drop.
    env.call(
        "move",
        json!({"object": "o", "selector": {"all_of": [{"normal": {"direction": [1, 0, 0]}}]}, "offset": [0, -0.3, 0]}),
    );
    let sel = json!({"all_of": [{"normal": {"direction": [0, 1, 0], "max_angle_deg": 45}}, {"position": {"axis": "x", "min": 0}}]});
    let spread = |env: &Env| {
        env.engine
            .read("o", |o| {
                let m = o.node_mesh(o.root()).unwrap();
                let ys = m.vertices().map(|(_, p)| p.y).filter(|y| *y > 1.0);
                Ok(ys.fold((f32::MAX, f32::MIN), |a, y| (a.0.min(y), a.1.max(y))))
            })
            .unwrap()
    };
    let r = steps(
        &env,
        &sel,
        json!([{"extrude": 1, "flat": 1, "aim": [0, 1, 0]}]),
        false,
    );
    assert!(r.get("warnings").is_none(), "{r}");
    let (lo, hi) = spread(&env);
    assert!(hi - lo < 1e-4, "{lo} {hi}");
}

#[test]
fn round_makes_the_section_elliptic() {
    let env = Env::new("m12-round");
    let top = bar(&env, [4, 1, 4]);
    // Repeated: rounding a round section changes nothing.
    let r = steps(
        &env,
        &json!(top),
        json!([{"extrude": 0.5, "round": 1, "repeat": 4}]),
        false,
    );
    let ring = r["rings"][3].as_str().unwrap().to_string();
    let g = env.call(
        "get_geometry",
        json!({"object": "o", "selector": ring, "include": ["positions"]}),
    );
    let mut seen = 0;
    env.engine
        .read("o", |o| {
            let m = o.node_mesh(o.root()).unwrap();
            for (_, p) in m.vertices().filter(|(_, p)| p.y > 2.4) {
                let r = (p.x / 1.0).hypot(p.z / 0.5);
                assert!(r < 1.0001, "{p}");
                seen += usize::from(r > 0.9999);
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(seen, 16, "{}", g.json); // every border vertex is on the ellipse
}

#[test]
fn folds_are_reported_and_bad_steps_refused() {
    let env = Env::new("m12-errors");
    let top = bar(&env, [1, 1, 1]);
    let r = steps(
        &env,
        &json!(top),
        json!([{"extrude": 0.1, "tilt": [60, 0]}]),
        false,
    );
    assert!(r["warnings"][0].as_str().unwrap().contains("section(s) 0"));
    let version = env.call("describe", json!({"object": "o"})).json["version"].clone();
    for bad in [
        json!([]),
        json!([{}]),
        json!([{"extrude": 1}, {"scale": 0}]),
        json!([{"round": 2}]),
        json!([{"flat": -1}]),
        json!([{"extrude": 1, "repeat": 0}]),
        json!([{"aim": [0, 0, 0]}]),
    ] {
        let e = env.err(
            "extrude_steps",
            json!({"object": "o", "selector": top, "steps": bad}),
        );
        assert_eq!(e.code, ErrorCode::InvalidArgument, "{bad}");
    }
    // Too large an inset fails as a whole, naming the step.
    let e = env.err(
        "extrude_steps",
        json!({"object": "o", "selector": top, "steps": [{"extrude": 1}, {"inset": 5}]}),
    );
    assert!(e.message.contains("step 1"), "{e:?}");
    assert_eq!(
        env.call("describe", json!({"object": "o"})).json["version"],
        version
    );
    // Opposite faces have no common direction.
    let e = env.err(
        "extrude_steps",
        json!({"object": "o", "selector": {"any_of": [{"normal": {"direction": [0, 0, 1]}}, {"normal": {"direction": [0, 0, -1]}}]}, "steps": [{"extrude": 1}]}),
    );
    assert_eq!(e.code, ErrorCode::GeometryError);
}
