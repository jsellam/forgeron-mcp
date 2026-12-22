//! M13: advice at the start, planted pieces reported, the guide's figure really built.

mod common;
use common::*;
use mf_tools::ErrorCode;
use serde_json::{Value, json};

fn validate(env: &Env, object: &str) -> Value {
    env.call("validate_mesh", json!({"object": object})).json
}

/// A palm with a finger planted in it and a button on it.
fn hand(env: &Env) {
    env.call("create_object", json!({"object": "hand"}));
    for (group, size, center) in [
        ("palm", [1.0, 1.0, 0.4], [0.0, 0.0, 0.0]),
        ("finger", [0.2, 0.8, 0.2], [0.0, 0.8, 0.0]),
        ("button", [0.1, 0.1, 0.1], [0.3, 0.0, 0.2]),
    ] {
        env.call(
            "create_box",
            json!({"object": "hand", "size": size, "center": center, "group": group}),
        );
    }
}

#[test]
fn create_object_says_how_to_start() {
    let env = Env::new("m13-advice");
    let r = env.call("create_object", json!({"object": "o"})).json;
    let advice = r["advice"].as_str().unwrap();
    assert!(advice.contains("One material, one skin") && advice.contains("extrude_steps"));
    // The example it points to exists.
    env.call("guide", json!({"topic": "skin"}));
    let rules = env.call("server_info", json!({})).json["modeling_rules"].to_string();
    assert!(rules.contains("One material, one skin"));
}

#[test]
fn planted_pieces_are_warnings_and_paint_tells_materials_apart() {
    let env = Env::new("m13-planted");
    hand(&env);
    let v = validate(&env, "hand");
    assert_eq!(v["shells"], 3);
    assert_eq!(v["sunk_shells"].as_array().unwrap().len(), 2); // all unpainted
    env.call("unwrap", json!({"object": "hand", "method": "box"}));
    for mode in ["palette", "texture"] {
        env.call("set_paint_mode", json!({"object": "hand", "mode": mode}));
        for (group, color) in [
            ("palm", "#EDB48E"),
            ("finger", "#EDB48E"),
            ("button", "#202020"),
        ] {
            env.call(
                "paint_group",
                json!({"object": "hand", "group": group, "color": color}),
            );
        }
        let v = validate(&env, "hand");
        let sunk = v["sunk_shells"].as_array().unwrap();
        assert_eq!(sunk.len(), 1, "{mode}: {v}");
        assert_eq!(sunk[0]["faces"], "6-11");
        assert_eq!(sunk[0]["into"], "0-5");
        assert_eq!(v["valid"], true);
        assert!(!v["issues"].to_string().contains("pieces"));
        assert!(v["warnings"][0].as_str().unwrap().contains("extrude_steps"));
    }
    let d = env.call("describe", json!({"object": "hand"})).json;
    assert_eq!(d["tree"]["mesh"]["shells"], 3);
    assert_eq!(d["tree"]["mesh"]["sunk_shells"], 1);
    let all = env
        .call(
            "validate_mesh",
            json!({"object": "hand", "all_nodes": true}),
        )
        .json;
    assert_eq!(all["nodes"]["hand"]["sunk_shells"], 1);
    assert!(all["warnings"][0].as_str().unwrap().starts_with("hand: "));
}

#[test]
fn one_piece_says_nothing() {
    let env = Env::new("m13-quiet");
    env.call("create_object", json!({"object": "o"}));
    env.call("create_box", json!({"object": "o", "size": [1, 1, 1]}));
    let v = validate(&env, "o");
    assert_eq!(v["shells"], 1);
    assert!(v.get("warnings").is_none());
    let d = env.call("describe", json!({"object": "o"})).json;
    assert!(d["tree"]["mesh"].get("shells").is_none());
}

#[test]
fn a_limb_grows_from_one_patch() {
    let env = Env::new("m13-patch");
    env.call("create_object", json!({"object": "o"}));
    let b = env.call(
        "create_box",
        json!({"object": "o", "size": [3, 1, 1], "segments": [3, 1, 1]}),
    );
    let top = b.json["faces"]["top"].as_str().unwrap();
    let first: u32 = top.split(['-', ',']).next().unwrap().parse().unwrap();
    let call = |faces: Value| json!({"object": "o", "selector": faces, "steps": [{"extrude": 1}]});
    let e = env.err("extrude_steps", call(json!([first, first + 2])));
    assert_eq!(e.code, ErrorCode::GeometryError);
    assert!(e.message.contains("2 separate patches"), "{e:?}");
    env.call("extrude_steps", call(json!([first, first + 1])));
}

#[test]
fn the_guides_figure_is_one_closed_skin() {
    let env = Env::new("m13-figure");
    let guide = env.call("guide", json!({"topic": "skin"})).json;
    let text = guide["text"].as_str().unwrap();
    let block = text.split("```").nth(1).unwrap();
    for line in block.trim().lines() {
        let (tool, args) = line.split_once(' ').unwrap();
        let r = env.call(tool, serde_json::from_str(args).unwrap()).json;
        assert!(r.get("warnings").is_none(), "{tool}: {r}");
    }
    let v = validate(&env, "figure");
    assert_eq!(
        (&v["valid"], &v["closed"], &v["shells"]),
        (&json!(true), &json!(true), &json!(1)),
        "{v}"
    );
    // Mirrored: as wide on both sides.
    let d = env.call("describe", json!({"object": "figure"})).json;
    let (lo, hi) = (&d["bounds"]["min"][0], &d["bounds"]["max"][0]);
    assert!((lo.as_f64().unwrap() + hi.as_f64().unwrap()).abs() < 1e-3);
}
