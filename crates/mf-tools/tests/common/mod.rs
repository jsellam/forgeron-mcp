//! Shared helpers for the milestone tests: a tool environment and reference assets.
#![allow(dead_code)]

use mf_tools::{Engine, EngineConfig, ToolContext, ToolOutput, registry};
use serde_json::{Value, json};

pub struct Env {
    pub engine: Engine,
    pub reg: mf_tools::Registry,
}

impl Env {
    pub fn new(name: &str) -> Env {
        let dir =
            std::env::temp_dir().join(format!("meshforge-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Env {
            engine: Engine::new(EngineConfig::new(&dir)),
            reg: registry(),
        }
    }
    pub fn call(&self, tool: &str, args: Value) -> ToolOutput {
        match self
            .reg
            .call(&ToolContext::new(&self.engine), tool, args.clone())
        {
            Ok(o) => o,
            Err(e) => panic!("{tool} {args} failed: {e:?}"),
        }
    }
    pub fn err(&self, tool: &str, args: Value) -> mf_tools::ToolError {
        self.reg
            .call(&ToolContext::new(&self.engine), tool, args)
            .expect_err("expected an error")
    }
}

pub fn build_house(env: &Env) {
    env.call("create_object", json!({"object": "house"}));
    let b = env.call(
        "create_box",
        json!({"object": "house", "size": [4, 3, 4], "center": [0, 1.5, 0]}),
    );
    let top = b.json["faces"]["top"].as_str().unwrap().to_string();
    env.call(
        "extrude",
        json!({"object": "house", "selector": top, "distance": 1.6, "group": "roof"}),
    );
    env.call(
        "scale",
        json!({"object": "house", "selector": top, "factor": [1, 1, 0.02]}),
    );
    env.call("inset", json!({"object": "house", "selector": b.json["faces"]["front"], "thickness": 0.6, "depth": -0.1}));
}

pub fn build_car(env: &Env) {
    env.call("create_object", json!({"object": "car"}));
    let b = env.call("create_box", json!({"object": "car", "size": [1.6, 0.6, 3.6], "center": [0, 0.6, 0], "segments": [1, 1, 3]}));
    // cabin: extrude the middle top face
    let g = env.call("select_faces", json!({"object": "car", "selector": {"all_of": [{"normal": {"direction": [0, 1, 0]}}, {"position": {"axis": "z", "min": -0.5, "max": 0.5}}]}}));
    let mid = g.json["faces"].as_str().unwrap().to_string();
    env.call(
        "inset",
        json!({"object": "car", "selector": mid, "thickness": 0.1}),
    );
    env.call(
        "extrude",
        json!({"object": "car", "selector": mid, "distance": 0.5}),
    );
    env.call(
        "scale",
        json!({"object": "car", "selector": mid, "factor": [0.85, 1, 0.8]}),
    );
    let _ = b;
    env.call("create_cylinder", json!({"object": "car", "node": "wheel_fl", "parent": "car", "radius": 0.35, "height": 0.25, "segments": 12, "rotation_deg": [0, 0, 90]}));
    env.call(
        "set_transform",
        json!({"object": "car", "node": "wheel_fl", "position": [0.85, 0.35, 1.1]}),
    );
    for (n, p) in [
        ("wheel_fr", [-0.85, 0.35, 1.1]),
        ("wheel_rl", [0.85, 0.35, -1.1]),
        ("wheel_rr", [-0.85, 0.35, -1.1]),
    ] {
        env.call(
            "instance_node",
            json!({"object": "car", "source": "wheel_fl", "node": n, "transform": {"position": p}}),
        );
    }
}
