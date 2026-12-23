//! M3: render_ids and pick_faces.

use fm_tools::{Engine, EngineConfig, ErrorCode, ToolContext, ToolOutput, registry};
use serde_json::{Value, json};

struct Env {
    engine: Engine,
    reg: fm_tools::Registry,
}

impl Env {
    fn new(name: &str) -> Env {
        let dir =
            std::env::temp_dir().join(format!("forgeron-mcp-m3-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Env {
            engine: Engine::new(EngineConfig::new(&dir)),
            reg: registry(),
        }
    }
    fn call(&self, tool: &str, args: Value) -> ToolOutput {
        match self
            .reg
            .call(&ToolContext::new(&self.engine), tool, args.clone())
        {
            Ok(o) => o,
            Err(e) => panic!("{tool} {args} failed: {e:?}"),
        }
    }
    fn err(&self, tool: &str, args: Value) -> fm_tools::ToolError {
        self.reg
            .call(&ToolContext::new(&self.engine), tool, args)
            .expect_err("expected an error")
    }
}

fn house() -> Env {
    let env = Env::new("house");
    env.call("create_object", json!({"object": "house"}));
    env.call(
        "create_box",
        json!({"object": "house", "size": [4, 3, 4], "center": [0, 1.5, 0], "segments": [2, 2, 1]}),
    );
    env
}

#[test]
fn render_ids_lists_visible_faces_per_view() {
    let env = house();
    let out = env.call("render_ids", json!({"object": "house"}));
    assert_eq!(out.images.len(), 1);
    let views = out.json["views"].as_array().unwrap();
    assert_eq!(views.len(), 6);
    let front = &views[0];
    assert_eq!(front["view"], "front");
    // the 2x2 front side, and nothing from the back
    let ids = front["visible"]["house"].as_str().unwrap();
    let g = env.call(
        "select_faces",
        json!({"object": "house", "selector": {"normal": {"direction": [0, 0, 1]}}}),
    );
    assert_eq!(ids, g.json["faces"].as_str().unwrap());
    // zoom
    let z = env.call(
        "render_ids",
        json!({"object": "house", "region": {"view": "front", "cells": "A1:D4"}}),
    );
    assert_eq!(z.json["views"].as_array().unwrap().len(), 1);
}

#[test]
fn pick_faces_by_cells_rect_and_point() {
    let env = house();
    let front = env.call(
        "select_faces",
        json!({"object": "house", "selector": {"normal": {"direction": [0, 0, 1]}}}),
    );
    let all_front = front.json["faces"].as_str().unwrap().to_string();
    // whole view: exactly the visible front faces, never back faces
    let p = env.call(
        "pick_faces",
        json!({"object": "house", "view": "front", "region": [0, 0, 1, 1]}),
    );
    assert_eq!(p.json["faces"]["house"], all_front.as_str());
    assert_eq!(
        p.json["selectors"]["house"]["selector"]["faces"],
        all_front.as_str()
    );
    // left half of the view (+X right in the front view): the two -X faces
    let left = env.call(
        "pick_faces",
        json!({"object": "house", "view": "front", "region": [0, 0, 0.5, 1], "min_inside": 0.9}),
    );
    assert_eq!(left.json["count"], 2);
    let sel = left.json["selectors"]["house"]["selector"].clone();
    let g = env.call(
        "get_geometry",
        json!({"object": "house", "selector": sel, "space": "world"}),
    );
    for p in g.json["positions"].as_object().unwrap().values() {
        assert!(p[0].as_f64().unwrap() <= 0.0 + 1e-6);
    }
    // point at the center of the top-right quadrant
    let pt = env.call(
        "pick_faces",
        json!({"object": "house", "view": "front", "point_norm": [0.6, 0.4]}),
    );
    assert_eq!(pt.json["count"], 1);
    // cells on an 8x8 grid
    let c = env.call(
        "pick_faces",
        json!({"object": "house", "view": "top", "cells": "D4:E5"}),
    );
    assert!(c.json["count"].as_u64().unwrap() >= 1);
    // empty corner
    let e = env.call(
        "pick_faces",
        json!({"object": "house", "view": "front", "point_norm": [0.01, 0.01]}),
    );
    assert_eq!(e.json["count"], 0);
    assert!(e.json["hint"].is_string());
    // errors
    assert_eq!(
        env.err("pick_faces", json!({"object": "house", "view": "front"}))
            .code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        env.err(
            "pick_faces",
            json!({"object": "house", "view": "front", "cells": "Z9"})
        )
        .code,
        ErrorCode::InvalidArgument
    );
}

#[test]
fn picks_respect_occlusion_and_nodes() {
    let env = Env::new("occl");
    env.call("create_object", json!({"object": "o"}));
    env.call(
        "create_box",
        json!({"object": "o", "size": [2, 2, 0.2], "center": [0, 1, 0]}),
    );
    // a small box in front of the wall, in its own node
    env.call("create_box", json!({"object": "o", "node": "knob", "parent": "o", "size": [0.4, 0.4, 0.4], "center": [0, 1, 0.5]}));
    let p = env.call(
        "pick_faces",
        json!({"object": "o", "view": "front", "point_norm": [0.5, 0.5]}),
    );
    assert_eq!(
        p.json["faces"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        vec!["knob"]
    );
    let ids = env.call("render_ids", json!({"object": "o", "views": ["front"]}));
    assert!(ids.json["views"][0]["visible"]["knob"].is_string());
    assert!(ids.json["views"][0]["visible"]["o"].is_string());
    // restricted to the wall node's subtree, the knob still occludes nothing outside it
    let w = env.call(
        "pick_faces",
        json!({"object": "o", "node": "knob", "view": "front", "region": [0, 0, 1, 1]}),
    );
    assert_eq!(w.json["faces"].as_object().unwrap().len(), 1);
}
