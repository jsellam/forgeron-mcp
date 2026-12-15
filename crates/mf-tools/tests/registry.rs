use mf_tools::{Engine, EngineConfig, ErrorCode, ToolContext, registry};
use serde_json::json;

fn engine() -> Engine {
    Engine::new(EngineConfig {
        project_dir: std::env::temp_dir(),
    })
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
}
