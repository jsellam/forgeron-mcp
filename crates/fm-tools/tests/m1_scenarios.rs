//! M1 acceptance scenarios, driven only through the tool registry.

use fm_tools::{Engine, EngineConfig, ErrorCode, ToolContext, ToolOutput, registry};
use serde_json::{Value, json};

struct Env {
    engine: Engine,
    reg: fm_tools::Registry,
    dir: std::path::PathBuf,
}

impl Env {
    fn new(name: &str) -> Env {
        let dir =
            std::env::temp_dir().join(format!("forgeron-mcp-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Env {
            engine: Engine::new(EngineConfig::new(&dir)),
            reg: registry(),
            dir,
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

#[test]
fn house_with_extruded_roof() {
    let env = Env::new("house");
    env.call("create_object", json!({"object": "house"}));
    let b = env.call(
        "create_box",
        json!({"object": "house", "size": [4, 3, 4], "center": [0, 1.5, 0]}),
    );
    let top = b.json["faces"]["top"].as_str().unwrap().to_string();
    assert_eq!(b.json["version"], 1);
    // roof: inset the top a bit, extrude up, then scale the top in to make a hip roof
    let e = env.call(
        "extrude",
        json!({"object": "house", "selector": {"faces": top}, "distance": 1.5, "group": "roof"}),
    );
    assert_eq!(e.json["faces"]["sides"], "6-9");
    env.call(
        "scale",
        json!({"object": "house", "selector": {"faces": top}, "factor": [0.05, 1, 1]}),
    );
    let v = env.call("validate_mesh", json!({"object": "house"}));
    assert_eq!(v.json["valid"], true, "{}", v.json);
    assert_eq!(v.json["closed"], true);
    // a door: inset the front face and push it in
    let sel = env.call("select_faces", json!({"object": "house", "selector": {"all_of": [{"normal": {"direction": [0, 0, 1], "max_angle_deg": 5}}, {"position": {"axis": "y", "max": 3.0}}]}}));
    assert_eq!(sel.json["count"], 1);
    let r = env.call(
        "render",
        json!({"object": "house", "overlays": {"pivots": true}}),
    );
    assert_eq!(r.images.len(), 1);
    assert!(r.images[0].png.starts_with(b"\x89PNG"));
    let d = env.call("describe", json!({"object": "house"}));
    assert_eq!(d.json["tree"]["mesh"]["groups"]["roof"], 4);
    let x = env.call(
        "export_glb",
        json!({"object": "house", "path": "out/house.glb"}),
    );
    let path = x.json["path"].as_str().unwrap();
    let (doc, _, _) = gltf::import(path).expect("valid glb");
    assert_eq!(doc.meshes().count(), 1);
    std::fs::remove_dir_all(&env.dir).ok();
}

#[test]
fn cart_with_instanced_wheels() {
    let env = Env::new("cart");
    env.call("create_object", json!({"object": "cart"}));
    env.call(
        "create_box",
        json!({"object": "cart", "size": [1.2, 0.4, 2.0], "center": [0, 0.5, 0]}),
    );
    env.call(
        "add_node",
        json!({"object": "cart", "node": "wheel_fl", "transform": {"position": [0.7, 0.3, 0.7]}}),
    );
    env.call("create_cylinder", json!({"object": "cart", "node": "wheel_fl", "radius": 0.3, "height": 0.15, "segments": 12, "rotation_deg": [0, 0, 90]}));
    for (n, p) in [
        ("wheel_fr", [-0.7, 0.3, 0.7]),
        ("wheel_rl", [0.7, 0.3, -0.7]),
        ("wheel_rr", [-0.7, 0.3, -0.7]),
    ] {
        let r = env.call("instance_node", json!({"object": "cart", "source": "wheel_fl", "node": n, "transform": {"position": p}}));
        assert!(r.json["shares_mesh_with"].as_array().unwrap().len() >= 2);
    }
    // editing a shared mesh reports the other instances
    let s = env.call(
        "set_shading",
        json!({"object": "cart", "node": "wheel_fl", "selector": {"all": true}, "mode": "smooth"}),
    );
    assert_eq!(s.json["affected_instances"].as_array().unwrap().len(), 3);
    env.call(
        "render",
        json!({"object": "cart", "overlays": {"face_ids": true}}),
    );
    let x = env.call("export_glb", json!({"object": "cart", "path": "cart.glb"}));
    assert_eq!(x.json["meshes"], 2);
    let (doc, buffers, _) = gltf::import(x.json["path"].as_str().unwrap()).unwrap();
    let wheels: Vec<_> = doc
        .nodes()
        .filter(|n| n.name().unwrap().starts_with("wheel"))
        .collect();
    assert_eq!(wheels.len(), 4);
    let m0 = wheels[0].mesh().unwrap().index();
    assert!(wheels.iter().all(|w| w.mesh().unwrap().index() == m0));
    let root = doc.scenes().next().unwrap().nodes().next().unwrap();
    assert_eq!(root.name(), Some("cart"));
    assert_eq!(root.children().count(), 4);
    let prim = doc.meshes().nth(m0).unwrap().primitives().next().unwrap();
    let reader = prim.reader(|b| Some(&buffers[b.index()]));
    assert!(reader.read_normals().is_some());
    // Tangents follow the normal map, and these materials have none.
    for m in doc.meshes() {
        let p = m.primitives().next().unwrap();
        assert!(p.get(&gltf::Semantic::Tangents).is_none());
    }
    std::fs::remove_dir_all(&env.dir).ok();
}

#[test]
fn structured_errors() {
    let env = Env::new("errors");
    env.call("create_object", json!({"object": "a"}));
    let e = env.err("create_object", json!({"object": "a"}));
    assert_eq!(e.code, ErrorCode::AlreadyExists);
    let e = env.err(
        "extrude",
        json!({"object": "a", "selector": {"faces": "3"}, "distance": 1}),
    );
    assert_eq!(e.code, ErrorCode::NotFound); // node has no mesh
    env.call("create_box", json!({"object": "a", "size": [1, 1, 1]}));
    let e = env.err(
        "extrude",
        json!({"object": "a", "selector": {"faces": "99"}, "distance": 1}),
    );
    assert_eq!(e.code, ErrorCode::NotFound);
    assert!(
        e.message.contains("face 99") && e.message.contains("object 'a'"),
        "{}",
        e.message
    );
    let e = env.err(
        "create_box",
        json!({"object": "a", "size": [1, 1, 1], "colour": "red"}),
    );
    assert_eq!(e.code, ErrorCode::InvalidArgument);
    // failed ops leave the object untouched
    let before = env.call("describe", json!({"object": "a"})).json["version"].clone();
    let e = env.err(
        "inset",
        json!({"object": "a", "selector": {"faces": "0"}, "thickness": 5}),
    );
    assert_eq!(e.code, ErrorCode::GeometryError);
    assert_eq!(
        env.call("describe", json!({"object": "a"})).json["version"],
        before
    );
    let e = env.err("move", json!({"object": "a", "selector": {"all": true}, "offset": [0, 1, 0], "expected_version": 0}));
    assert_eq!(e.code, ErrorCode::Conflict);
    let e = env.err("export_glb", json!({"object": "a", "path": "/etc/x.glb"}));
    assert_eq!(e.code, ErrorCode::InvalidArgument);
    std::fs::remove_dir_all(&env.dir).ok();
}

#[test]
fn every_tool_schema_is_an_object() {
    for t in registry().tools() {
        assert_eq!(t.input_schema["type"], "object", "{}", t.name);
        assert!(
            t.description.contains("Example"),
            "{} lacks an example",
            t.name
        );
    }
}
