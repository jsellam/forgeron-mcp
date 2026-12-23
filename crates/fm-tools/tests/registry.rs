use fm_tools::{Engine, EngineConfig, ErrorCode, ToolContext, registry};
use serde_json::json;

fn engine() -> Engine {
    Engine::new(EngineConfig::new(std::env::temp_dir()))
}

#[test]
fn registry_lists_server_info_with_object_schema() {
    let reg = registry();
    let t = reg.get("server_info").expect("server_info registered");
    assert_eq!(t.input_schema["type"], "object");
}

#[test]
fn unknown_tool_is_not_found() {
    let e = engine();
    let err = registry()
        .call(&ToolContext::new(&e), "nope", json!({}))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    assert!(err.hint.is_some());
}

#[test]
fn unknown_parameter_is_invalid_argument() {
    let e = engine();
    let err = registry()
        .call(&ToolContext::new(&e), "server_info", json!({"bogus": 1}))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
}

#[test]
fn server_info_reports_conventions() {
    let e = engine();
    let out = registry()
        .call(&ToolContext::new(&e), "server_info", json!({}))
        .unwrap();
    assert_eq!(out.json["conventions"]["up"], "+Y");
    let rules = out.json["modeling_rules"].as_array().unwrap();
    assert!(
        rules
            .iter()
            .any(|r| r.as_str().unwrap().contains("z-fighting"))
    );
}

#[test]
fn geometry_placing_tools_carry_the_overlap_rule() {
    let reg = registry();
    for name in [
        "create_box",
        "create_plane",
        "create_cylinder",
        "create_cone",
        "create_sphere",
        "add_vertices",
        "move",
        "set_transform",
        "create_torus",
        "create_tube",
        "lathe",
        "sweep",
        "extrude_outline",
    ] {
        let spec = reg.tools().iter().find(|t| t.name == name).unwrap();
        assert!(
            spec.description.contains("z-fighting"),
            "{name} lacks the overlap rule"
        );
    }
}

#[test]
fn preview_needs_a_host_process() {
    let e = engine();
    let err = registry()
        .call(&ToolContext::new(&e), "preview", json!({"open": false}))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    assert!(err.hint.unwrap().contains("forgeron-mcp preview"));
    let err = registry()
        .call(&ToolContext::new(&e), "preview", json!({"object": "nope"}))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
}
