//! docs/MODELING.md must only name tools, parameters and values that exist, so the guide
//! cannot drift from the registry.

use fm_tools::guide::MODELING_GUIDE;
use serde_json::Value;
use std::collections::BTreeSet;

/// Property names and string enum / const values of a JSON Schema, recursively.
fn schema_words(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::Object(props)) = m.get("properties") {
                out.extend(props.keys().cloned());
            }
            for key in ["enum", "const"] {
                match m.get(key) {
                    Some(Value::Array(a)) => {
                        out.extend(a.iter().filter_map(|x| x.as_str().map(String::from)))
                    }
                    Some(Value::String(s)) => {
                        out.insert(s.clone());
                    }
                    _ => {}
                }
            }
            for x in m.values() {
                schema_words(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| schema_words(x, out)),
        _ => {}
    }
}

/// Inline code spans (`...`) outside fenced blocks, and the first word of each line inside
/// fenced blocks (a tool call such as `extrude {...}`).
fn code_words(doc: &str) -> (Vec<String>, Vec<String>) {
    let (mut spans, mut calls) = (Vec::new(), Vec::new());
    let mut in_code = false;
    for line in doc.lines() {
        if line.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            if let Some((first, _)) = line.trim_start().split_once(" {") {
                calls.push(first.to_string());
            }
            continue;
        }
        let mut parts = line.split('`');
        parts.next();
        while let (Some(code), Some(_)) = (parts.next(), parts.next()) {
            spans.push(code.to_string());
        }
    }
    (spans, calls)
}

#[test]
fn guide_names_existing_tools_and_parameters() {
    let reg = fm_tools::registry();
    let tools: BTreeSet<String> = reg.tools().iter().map(|t| t.name.to_string()).collect();
    let mut words = tools.clone();
    for t in reg.tools() {
        schema_words(&t.input_schema, &mut words);
    }
    // Words of the guide that are not tool vocabulary: example node names, result fields,
    // CLI words.
    let extra = [
        "door_left",
        "door_right",
        "wheel_front_right",
        "forearm_l",
        "upper_arm_l",
        "hand_l",
        "torso",
        "carcass",
        "closed",
        "inside_out",
        "non_planar_faces",
        "z_fighting",
        "shells",
        "warnings",
        "live_preview",
        "iou",
        "alternatives",
        "missing_in_model",
        "extra_in_model",
        "silhouette",
        "l",
        "r",
        "top",
        "edges",
        "ao",
        "forgeron-mcp",
        "low",
        "body",
        "px_per_m",
        // paint_material presets (a free string parameter, not an enum)
        "wood_planks",
        "stone_bricks",
        "rough_stone",
        "roof_tiles",
        "painted_metal",
        "fabric",
        "bare_metal",
        "worn_metal",
        "varnished_wood",
        "plastic",
    ];
    words.extend(extra.iter().map(|s| s.to_string()));
    words.extend(fm_tools::guide::topics().into_iter().map(|t| t.key));

    let (spans, calls) = code_words(MODELING_GUIDE);
    let ident = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    let mut unknown: Vec<String> = spans
        .iter()
        .map(|s| {
            // `tool {...}` and `forgeron-mcp <cmd> ...` name their first word
            s.split([' ', '{']).next().unwrap_or("").to_string()
        })
        .filter(|w| ident(w) && !w.chars().next().unwrap().is_ascii_digit() && !words.contains(w))
        .collect();
    unknown.extend(calls.into_iter().filter(|c| !tools.contains(c)));
    unknown.sort();
    unknown.dedup();
    assert!(
        unknown.is_empty(),
        "docs/MODELING.md names unknown tools or parameters: {unknown:?}"
    );
}

#[test]
fn guide_tool_serves_topics() {
    let e = fm_tools::Engine::new(fm_tools::EngineConfig::new(std::env::temp_dir()));
    let ctx = fm_tools::ToolContext::new(&e);
    let out = fm_tools::registry()
        .call(&ctx, "guide", serde_json::json!({}))
        .unwrap();
    assert!(out.json["text"].as_str().unwrap().contains("## Workflow"));
    assert!(out.json["topics"].as_array().unwrap().len() >= 10);
    let one = fm_tools::registry()
        .call(&ctx, "guide", serde_json::json!({"topic":"checking"}))
        .unwrap();
    assert!(
        one.json["text"]
            .as_str()
            .unwrap()
            .starts_with("## Checking")
    );
    let err = fm_tools::registry()
        .call(&ctx, "guide", serde_json::json!({"topic":"nope"}))
        .unwrap_err();
    assert_eq!(err.code, fm_tools::ErrorCode::InvalidArgument);
}
