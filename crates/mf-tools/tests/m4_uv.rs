//! M4: seams, unwrap, packing, stats, UV renders.

use mf_tools::{Engine, EngineConfig, ErrorCode, ToolContext, ToolOutput, registry};
use serde_json::{Value, json};

pub struct Env {
    engine: Engine,
    reg: mf_tools::Registry,
}

impl Env {
    pub fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("meshforge-m4-{name}-{}", std::process::id()));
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

fn assert_clean(stats: &Value, max_angle: f64, ctx: &str) {
    assert_eq!(stats["faces_without_uvs"], 0, "{ctx}: {stats}");
    assert_eq!(stats["overlapping_islands"], 0, "{ctx}: {stats}");
    assert_eq!(stats["out_of_bounds"], 0, "{ctx}: {stats}");
    assert_eq!(stats["flipped_faces"], 0, "{ctx}: {stats}");
    let a = stats["angle_distortion"]["avg"].as_f64().unwrap();
    assert!(a < max_angle, "{ctx}: angle distortion {a}: {stats}");
    assert!(
        stats["area_distortion"]["avg"].as_f64().unwrap() < 1.5,
        "{ctx}: {stats}"
    );
    assert!(
        stats["packing_efficiency_pct"].as_f64().unwrap() > 15.0,
        "{ctx}: {stats}"
    );
}

#[test]
fn cube_and_cylinder_unwrap_cleanly_with_every_method() {
    let env = Env::new("prims");
    for (i, method) in ["auto", "seams", "box", "cylinder"].iter().enumerate() {
        let o = format!("o{i}");
        env.call("create_object", json!({"object": o}));
        env.call("create_box", json!({"object": o, "size": [1, 1, 1]}));
        env.call("create_cylinder", json!({"object": o, "node": "c", "parent": o, "radius": 0.4, "height": 1.5, "center": [2, 0, 0]}));
        if *method == "seams" {
            env.call("auto_seams", json!({"object": o}));
            env.call("auto_seams", json!({"object": o, "node": "c"}));
        }
        let r = env.call("unwrap", json!({"object": o, "method": method}));
        let max_angle = if *method == "box" { 3.0 } else { 1.3 };
        assert_clean(&r.json["stats"], max_angle, method);
        assert!(r.json["packed"]["px_per_m"].as_f64().unwrap() > 10.0);
    }
}

#[test]
fn house_and_car_unwrap_without_overlaps() {
    let env = Env::new("assets");
    build_house(&env);
    build_car(&env);
    for (o, method) in [("house", "box"), ("house", "auto"), ("car", "auto")] {
        let r = env.call("unwrap", json!({"object": o, "method": method}));
        assert_clean(&r.json["stats"], 1.3, &format!("{o}/{method}"));
    }
    // seams on the car: auto seams per node, then LSCM
    env.call("auto_seams", json!({"object": "car", "angle_deg": 50}));
    env.call("auto_seams", json!({"object": "car", "node": "wheel_fl"}));
    let r = env.call("unwrap", json!({"object": "car", "method": "seams"}));
    assert_clean(&r.json["stats"], 1.3, "car/seams");
    // instances share UVs: 2 meshes unwrapped
    assert_eq!(r.json["unwrapped"].as_object().unwrap().len(), 2);
    // stats and renders
    let s = env.call("uv_stats", json!({"object": "car"}));
    assert_eq!(s.json["stats"], r.json["stats"]);
    assert!(s.json["nodes"]["wheel_fl"]["islands"].as_u64().unwrap() >= 3);
    let img = env.call("render_uvs", json!({"object": "car", "face_ids": true}));
    assert_eq!(img.images.len(), 1);
    let chk = env.call(
        "render",
        json!({"object": "car", "overlays": {"checker": true}}),
    );
    assert_eq!(chk.images.len(), 1);
}

#[test]
fn packing_options_and_errors() {
    let env = Env::new("pack");
    build_house(&env);
    let e = env.err("render_uvs", json!({"object": "house"}));
    assert_eq!(e.code, ErrorCode::MissingUvs);
    let e = env.err("pack_uvs", json!({"object": "house"}));
    assert_eq!(e.code, ErrorCode::MissingUvs);
    env.call(
        "unwrap",
        json!({"object": "house", "method": "box", "options": {"pack": false}}),
    );
    let s = env.call("uv_stats", json!({"object": "house"}));
    assert!(
        s.json["stats"]["out_of_bounds"].as_u64().unwrap() > 0,
        "unpacked metric UVs leave [0,1]"
    );
    let p = env.call(
        "pack_uvs",
        json!({"object": "house", "resolution": 1024, "margin_px": 8, "texel_density": 40}),
    );
    assert_eq!(p.json["px_per_m"], 40.0);
    assert_eq!(p.json["stats"]["out_of_bounds"], 0);
    let e = env.err(
        "pack_uvs",
        json!({"object": "house", "texel_density": 4000}),
    );
    assert_eq!(e.code, ErrorCode::TooLarge);
    assert!(e.hint.unwrap().contains("texel_density <="));
    // closed chart for seams
    env.call("create_object", json!({"object": "ball"}));
    env.call("create_sphere", json!({"object": "ball", "radius": 1}));
    let e = env.err("unwrap", json!({"object": "ball", "method": "seams"}));
    assert_eq!(e.code, ErrorCode::GeometryError);
    // planar with an explicit axis on a selection
    env.call("unwrap", json!({"object": "ball", "node": "ball", "selector": {"normal": {"direction": [0, 1, 0], "max_angle_deg": 60}}, "method": "planar", "options": {"axis": "y"}}));
    // seams written by projections
    let g = env.call(
        "get_geometry",
        json!({"object": "house", "include": ["edges"]}),
    );
    assert!(g.json.to_string().contains("seam"));
}
