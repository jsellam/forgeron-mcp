//! M2: history, persistence and pivots, driven through the tool registry.

use fm_tools::{Engine, EngineConfig, ErrorCode, Store, ToolContext, ToolOutput, registry};
use serde_json::{Value, json};
use std::sync::Arc;

struct Env {
    engine: Arc<Engine>,
    store: Option<Arc<Store>>,
    reg: fm_tools::Registry,
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("forgeron-mcp-m2-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

impl Env {
    fn open(dir: &std::path::Path, persist: bool) -> Env {
        let engine = Arc::new(Engine::new(EngineConfig::new(dir)));
        let store = persist.then(|| {
            let (s, errors) = Store::attach(&engine);
            assert!(errors.is_empty(), "{errors:?}");
            s
        });
        Env {
            engine,
            store,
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
    fn faces(&self, object: &str) -> u64 {
        self.call("describe", json!({"object": object})).json["faces"]
            .as_u64()
            .unwrap()
    }
}

fn max_id(s: &str) -> u32 {
    s.split(',')
        .flat_map(|p| p.split('-'))
        .filter_map(|x| x.parse().ok())
        .max()
        .unwrap()
}

#[test]
fn undo_redo_and_ids_never_reused() {
    let dir = temp_dir("undo");
    let env = Env::open(&dir, false);
    env.call("create_object", json!({"object": "a"}));
    env.call("create_box", json!({"object": "a"}));
    let e1 = env.call(
        "extrude",
        json!({"object": "a", "selector": "0", "distance": 1}),
    );
    let first_sides = e1.json["faces"]["sides"].as_str().unwrap().to_string();
    assert_eq!(env.faces("a"), 10);
    let u = env.call("undo", json!({"object": "a"}));
    assert_eq!(u.json["undone"], 1);
    assert_eq!(u.json["version"], 3); // undo is a new version
    assert_eq!(env.faces("a"), 6);
    let r = env.call("redo", json!({"object": "a"}));
    assert_eq!(r.json["redone"], 1);
    assert_eq!(env.faces("a"), 10);
    env.call("undo", json!({"object": "a"}));
    // a new edit clears redo, and never reuses the undone IDs
    let e2 = env.call(
        "extrude",
        json!({"object": "a", "selector": "0", "distance": 2}),
    );
    let sides = e2.json["faces"]["sides"].as_str().unwrap();
    assert!(
        max_id(sides) > max_id(&first_sides),
        "{sides} vs {first_sides}"
    );
    assert_eq!(
        env.err("redo", json!({"object": "a"})).code,
        ErrorCode::InvalidArgument
    );
    // undo past the first primitive, then recreate: still fresh IDs
    env.call("undo", json!({"object": "a", "steps": 10}));
    assert_eq!(
        env.call("describe", json!({"object": "a"})).json["faces"],
        0
    );
    let b = env.call("create_box", json!({"object": "a"}));
    let top: u32 = b.json["faces"]["top"].as_str().unwrap().parse().unwrap();
    assert!(top > max_id(sides), "face {top} reuses an old ID");
}

#[test]
fn checkpoints_and_rollback() {
    let dir = temp_dir("cp");
    let env = Env::open(&dir, false);
    env.call("create_object", json!({"object": "a"}));
    env.call("create_box", json!({"object": "a"}));
    env.call("checkpoint", json!({"object": "a", "name": "box"}));
    env.call(
        "extrude",
        json!({"object": "a", "selector": "0", "distance": 1}),
    );
    env.call(
        "bevel",
        json!({"object": "a", "edges": [[0, 1]], "width": 0.05}),
    );
    let cps = env.call("list_checkpoints", json!({"object": "a"}));
    assert_eq!(cps.json["checkpoints"][0]["name"], "box");
    let r = env.call("rollback", json!({"object": "a", "name": "box"}));
    assert_eq!(r.json["checkpoint_version"], 1);
    assert_eq!(env.faces("a"), 6);
    let e = env.err(
        "extrude",
        json!({"object": "a", "selector": "12", "distance": 1}),
    );
    assert_eq!(e.code, ErrorCode::NotFound);
    // rollback is undoable
    env.call("undo", json!({"object": "a"}));
    assert!(env.faces("a") > 6);
    assert_eq!(
        env.err("rollback", json!({"object": "a", "name": "nope"}))
            .code,
        ErrorCode::NotFound
    );
    env.call("delete_checkpoint", json!({"object": "a", "name": "box"}));
    assert_eq!(
        env.call("list_checkpoints", json!({"object": "a"})).json["checkpoints"],
        json!([])
    );
}

#[test]
fn scene_persists_across_restarts() {
    let dir = temp_dir("persist");
    let last_face;
    {
        let env = Env::open(&dir, true);
        env.call("create_object", json!({"object": "cart"}));
        env.call("create_box", json!({"object": "cart", "size": [1, 0.4, 2]}));
        env.call("create_cylinder", json!({"object": "cart", "node": "wheel", "parent": "cart", "radius": 0.3, "height": 0.1}));
        env.call("instance_node", json!({"object": "cart", "source": "wheel", "node": "wheel2", "transform": {"position": [1, 0, 0]}}));
        env.call("checkpoint", json!({"object": "cart", "name": "v1"}));
        let e = env.call(
            "extrude",
            json!({"object": "cart", "selector": "0", "distance": 0.2}),
        );
        last_face = max_id(e.json["faces"]["sides"].as_str().unwrap());
        env.call("create_object", json!({"object": "tmp"}));
        env.call("delete_object", json!({"object": "tmp"}));
        env.store.as_ref().unwrap().flush(true);
    }
    let files: Vec<_> = std::fs::read_dir(dir.join(".forgeron-mcp/scene"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(files, vec!["cart.mfo".to_string()]);
    let env = Env::open(&dir, true);
    let d = env.call("describe", json!({"object": "cart", "detail": "full"}));
    assert_eq!(d.json["version"], 4); // checkpoint does not bump the version
    let s = d.json.to_string();
    assert!(s.contains("wheel2"), "{s}");
    assert_eq!(
        env.call("list_checkpoints", json!({"object": "cart"})).json["checkpoints"][0]["name"],
        "v1"
    );
    // counters survive: new IDs continue after the old ones
    let e = env.call(
        "extrude",
        json!({"object": "cart", "selector": "0", "distance": 0.2}),
    );
    assert!(max_id(e.json["faces"]["sides"].as_str().unwrap()) > last_face);
    // undo history is not persisted (by design)
    env.call("undo", json!({"object": "cart"}));
    assert_eq!(
        env.err("undo", json!({"object": "cart"})).code,
        ErrorCode::InvalidArgument
    );
    env.call("rollback", json!({"object": "cart", "name": "v1"}));
    env.call("render", json!({"object": "cart"}));
}

#[test]
fn bad_scene_files_are_reported_not_fatal() {
    let dir = temp_dir("bad");
    let scene = dir.join(".forgeron-mcp/scene");
    std::fs::create_dir_all(&scene).unwrap();
    std::fs::write(scene.join("junk.mfo"), b"not a mesh").unwrap();
    let mut future = b"MFOBJ\0\0\0".to_vec();
    future.extend_from_slice(&99u32.to_le_bytes());
    std::fs::write(scene.join("future.mfo"), future).unwrap();
    let engine = Arc::new(Engine::new(EngineConfig::new(&dir)));
    let (_s, errors) = Store::attach(&engine);
    assert_eq!(errors.len(), 2);
    assert!(
        errors
            .iter()
            .any(|e| e.message.contains("format version 99"))
    );
    assert!(engine.object_names().is_empty());
}

fn world_points(env: &Env, object: &str, node: &str) -> Vec<[f64; 3]> {
    let g = env.call(
        "get_geometry",
        json!({"object": object, "node": node, "space": "world"}),
    );
    g.json["positions"]
        .as_object()
        .unwrap()
        .values()
        .map(|p| {
            let a = p.as_array().unwrap();
            [
                a[0].as_f64().unwrap(),
                a[1].as_f64().unwrap(),
                a[2].as_f64().unwrap(),
            ]
        })
        .collect()
}

#[test]
fn door_hinge_pivot_and_preview() {
    let dir = temp_dir("pivot");
    let env = Env::open(&dir, false);
    env.call("create_object", json!({"object": "car"}));
    env.call(
        "create_box",
        json!({"object": "car", "size": [2, 1, 4], "center": [0, 0.5, 0]}),
    );
    env.call("create_box", json!({"object": "car", "node": "door_l", "parent": "car", "size": [0.1, 0.8, 1.2], "center": [-1.05, 0.5, 0.2]}));
    let before = world_points(&env, "car", "door_l");
    // hinge along the door's front vertical edge (+Z side, outer -X face)
    let r = env.call("set_pivot", json!({"object": "car", "node": "door_l", "position": {"point": [-1.1, 0.5, 0.8]}, "align_to": "world"}));
    assert_eq!(r.json["translation"], json!([-1.1, 0.5, 0.8]));
    assert_eq!(world_points(&env, "car", "door_l"), before);
    let p = env.call(
        "preview_pose",
        json!({"object": "car", "poses": {"door_l": {"rotation": [0, 70, 0]}}, "views": ["top"]}),
    );
    assert_eq!(p.images.len(), 1);
    let b = &p.json["posed_bounds"];
    assert!(b["min"][0].as_f64().unwrap() < -2.0, "door swings out: {b}");
    assert_eq!(
        world_points(&env, "car", "door_l"),
        before,
        "preview changes nothing"
    );
    // presets and instances
    env.call("create_cylinder", json!({"object": "car", "node": "wheel", "parent": "car", "radius": 0.3, "height": 0.2, "center": [1, 0.3, 1.5], "rotation_deg": [0, 0, 90]}));
    env.call("instance_node", json!({"object": "car", "source": "wheel", "node": "wheel_b", "transform": {"position": [0, 0, -3]}}));
    let wb_before = world_points(&env, "car", "wheel_b");
    let r = env.call(
        "set_pivot",
        json!({"object": "car", "node": "wheel", "position": "center"}),
    );
    assert_eq!(r.json["affected_instances"], json!(["wheel_b"]));
    assert_eq!(r.json["translation"], json!([1.0, 0.3, 1.5]));
    let wb_after = world_points(&env, "car", "wheel_b");
    for (a, b) in wb_before.iter().zip(&wb_after) {
        for k in 0..3 {
            assert!((a[k] - b[k]).abs() < 1e-4);
        }
    }
    // undo restores the old pivot
    env.call("undo", json!({"object": "car"}));
    let d = env.call("describe", json!({"object": "car", "detail": "full"}));
    assert!(d.json.to_string().contains("wheel"));
    let e = env.err(
        "set_pivot",
        json!({"object": "car", "node": "door_l", "position": {"face": 999}}),
    );
    assert_eq!(e.code, ErrorCode::NotFound);
}

#[test]
fn align_to_edge_aims_y_along_the_hinge() {
    let dir = temp_dir("hinge");
    let env = Env::open(&dir, false);
    env.call("create_object", json!({"object": "car"}));
    env.call("create_box", json!({"object": "car", "node": "door", "parent": "car", "size": [0.1, 0.8, 1.2], "center": [-1.05, 0.5, 0.2]}));
    // the hinge: outer (-X) front (+Z) vertical edge, bottom vertex first
    let g = env.call(
        "get_geometry",
        json!({"object": "car", "node": "door", "space": "world"}),
    );
    let mut hinge: Vec<(f64, u32)> = g.json["positions"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, p)| {
            (p[0].as_f64().unwrap() + 1.1).abs() < 1e-4
                && (p[2].as_f64().unwrap() - 0.8).abs() < 1e-4
        })
        .map(|(k, p)| (p[1].as_f64().unwrap(), k.parse().unwrap()))
        .collect();
    hinge.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let edge = [hinge[0].1, hinge[1].1];
    let r = env.call("set_pivot", json!({"object": "car", "node": "door", "position": {"edge": edge}, "align_to": {"edge": edge}}));
    assert_eq!(r.json["translation"], json!([-1.1, 0.5, 0.8]));
    assert_eq!(r.json["rotation_deg"], json!([0.0, 0.0, 0.0])); // already vertical: smallest rotation is none
    // reversed edge flips Y: the rotation is 180 degrees about some horizontal axis
    let r = env.call("set_pivot", json!({"object": "car", "node": "door", "position": {"edge": edge}, "align_to": {"edge": [edge[1], edge[0]]}}));
    let rot = r.json["rotation_deg"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap().abs())
        .fold(0.0, f64::max);
    assert!((rot - 180.0).abs() < 1e-3, "{}", r.json);
    // axle-style: Y along a face normal, and a world direction
    env.call("set_pivot", json!({"object": "car", "node": "door", "position": "center", "align_to": {"face_normal": 0}}));
    let r = env.call("set_pivot", json!({"object": "car", "node": "door", "position": "base", "align_to": {"axis": [0, 1, 0]}}));
    assert_eq!(r.json["translation"][1], json!(0.1));
}
