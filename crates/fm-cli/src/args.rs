//! CLI arguments → tool JSON arguments, driven by each tool's JSON Schema (§15.4).
//!
//! - the first positional argument is `object` for tools that take one;
//! - `--name value` for every schema property (`--angle-deg` = `--angle_deg`);
//! - numbers and booleans are typed from the schema (`--face-ids` alone means true);
//! - arrays of numbers or strings are comma-separated: `--size 4,3,4`;
//! - selectors and other objects are JSON (`--selector '{"group":"roof"}'`), with the
//!   shortcuts `--faces 12-16` and `--group roof` when the tool has no parameter of
//!   that name;
//! - `--agent-id` and `--expected-version` pass the common parameters.

use serde_json::{Map, Value, json};

/// Options consumed by the CLI itself, not sent to the tool.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CliOpts {
    pub json: bool,
    pub output: Option<String>,
    /// `--project` given after the tool name.
    pub project: Option<String>,
}

fn resolve<'a>(root: &'a Value, s: &'a Value) -> &'a Value {
    if let Some(r) = s.get("$ref").and_then(Value::as_str)
        && let Some(name) = r.strip_prefix("#/$defs/")
        && let Some(d) = root.get("$defs").and_then(|d| d.get(name))
    {
        return d;
    }
    s
}

/// The JSON types a schema accepts (`null` excluded).
fn types(root: &Value, s: &Value) -> Vec<String> {
    let s = resolve(root, s);
    let mut out = Vec::new();
    match s.get("type") {
        Some(Value::String(t)) => out.push(t.clone()),
        Some(Value::Array(a)) => out.extend(a.iter().filter_map(|t| t.as_str().map(String::from))),
        _ => {}
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(Value::Array(alts)) = s.get(key) {
            for a in alts {
                out.extend(types(root, a));
            }
        }
    }
    if s.get("enum").is_some() || s.get("const").is_some() {
        out.push("string".into());
    }
    out.retain(|t| t != "null");
    out.dedup();
    out
}

fn item_types(root: &Value, s: &Value) -> Vec<String> {
    let s = resolve(root, s);
    s.get("items").map(|i| types(root, i)).unwrap_or_default()
}

fn parse_number(s: &str, integer: bool, flag: &str) -> Result<Value, String> {
    if integer && let Ok(i) = s.parse::<i64>() {
        return Ok(json!(i));
    }
    if !integer && let Ok(f) = s.parse::<f64>() {
        return Ok(json!(f));
    }
    Err(format!(
        "--{flag} expects {}, got '{s}'",
        if integer { "an integer" } else { "a number" }
    ))
}

/// Convert one raw string to the JSON value a property expects.
pub fn convert(root: &Value, prop: &Value, raw: &str, flag: &str) -> Result<Value, String> {
    let ts = types(root, prop);
    let has = |t: &str| ts.iter().any(|x| x == t);
    // A single, simple type.
    if ts.len() == 1 {
        match ts[0].as_str() {
            "integer" => return parse_number(raw, true, flag),
            "number" => return parse_number(raw, false, flag),
            "boolean" => {
                return match raw {
                    "true" | "yes" | "1" => Ok(json!(true)),
                    "false" | "no" | "0" => Ok(json!(false)),
                    _ => Err(format!("--{flag} expects true or false, got '{raw}'")),
                };
            }
            "string" => return Ok(json!(raw)),
            "array" => {
                if raw.trim_start().starts_with('[') {
                    return serde_json::from_str(raw)
                        .map_err(|e| format!("--{flag}: invalid JSON array: {e}"));
                }
                let its = item_types(root, prop);
                let parts = raw.split(',').map(str::trim).filter(|p| !p.is_empty());
                return if its.iter().any(|t| t == "number" || t == "integer") {
                    let integer = !its.iter().any(|t| t == "number");
                    parts
                        .map(|p| parse_number(p, integer, flag))
                        .collect::<Result<Vec<_>, _>>()
                        .map(Value::Array)
                } else {
                    Ok(Value::Array(parts.map(|p| json!(p)).collect()))
                };
            }
            _ => {}
        }
    }
    // Unions and objects: JSON when it parses to a structure, else typed scalars.
    match serde_json::from_str::<Value>(raw) {
        Ok(v @ (Value::Object(_) | Value::Array(_))) => Ok(v),
        Ok(Value::Bool(b)) if has("boolean") => Ok(json!(b)),
        Ok(Value::Number(n)) if has("integer") || has("number") => Ok(Value::Number(n)),
        _ => {
            if !has("string") && has("array") && raw.contains(',') {
                // e.g. a vector given as 1,2,3 for a [x,y,z] | "name" union
                let nums: Result<Vec<f64>, _> =
                    raw.split(',').map(|p| p.trim().parse::<f64>()).collect();
                if let Ok(n) = nums {
                    return Ok(json!(n));
                }
            }
            if has("string") || ts.is_empty() {
                Ok(json!(raw))
            } else {
                Err(format!(
                    "--{flag}: cannot read '{raw}' (expected {})",
                    ts.join(" or ")
                ))
            }
        }
    }
}

/// Parse CLI tokens (after the tool name) into tool arguments and CLI options.
pub fn parse(schema: &Value, tokens: &[String]) -> Result<(Value, CliOpts), String> {
    let props = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut args = Map::new();
    let mut opts = CliOpts::default();
    let mut positional = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        i += 1;
        let Some(flag) = t
            .strip_prefix("--")
            .or_else(|| (t == "-o").then_some("output"))
        else {
            positional.push(t.clone());
            continue;
        };
        let (flag, inline) = match flag.split_once('=') {
            Some((f, v)) => (f.to_string(), Some(v.to_string())),
            None => (flag.to_string(), None),
        };
        let key = flag.replace('-', "_");
        let value = |i: &mut usize| -> Result<String, String> {
            if let Some(v) = &inline {
                return Ok(v.clone());
            }
            let v = tokens
                .get(*i)
                .cloned()
                .ok_or_else(|| format!("--{flag} needs a value"))?;
            *i += 1;
            Ok(v)
        };
        match key.as_str() {
            "json" => opts.json = true,
            "output" => opts.output = Some(value(&mut i)?),
            "project" => opts.project = Some(value(&mut i)?),
            "agent_id" => {
                args.insert("agent_id".into(), json!(value(&mut i)?));
            }
            "expected_version" => {
                let v = value(&mut i)?;
                args.insert("expected_version".into(), parse_number(&v, true, &flag)?);
            }
            k if props.contains_key(k) => {
                let prop = &props[k];
                let is_bool = types(schema, prop) == ["boolean"];
                let raw = if is_bool && inline.is_none() {
                    match tokens.get(i).map(String::as_str) {
                        Some("true" | "false") => value(&mut i)?,
                        _ => "true".to_string(),
                    }
                } else {
                    value(&mut i)?
                };
                args.insert(k.to_string(), convert(schema, prop, &raw, &flag)?);
            }
            "faces" | "group" if props.contains_key("selector") => {
                let v = value(&mut i)?;
                args.insert("selector".into(), json!({ key.as_str(): v }));
            }
            _ => {
                let mut names: Vec<String> = props
                    .keys()
                    .map(|k| format!("--{}", k.replace('_', "-")))
                    .collect();
                if props.contains_key("selector") {
                    names.extend(["--faces".into(), "--group".into()]);
                }
                return Err(format!(
                    "unknown option --{flag}; valid options: {}",
                    names.join(", ")
                ));
            }
        }
    }
    let mut pos = positional.into_iter();
    if props.contains_key("object")
        && !args.contains_key("object")
        && let Some(o) = pos.next()
    {
        args.insert("object".into(), json!(o));
    }
    if let Some(extra) = pos.next() {
        return Err(format!(
            "unexpected argument '{extra}' (options are given as --name value)"
        ));
    }
    Ok((Value::Object(args), opts))
}

/// Split a script line like a POSIX shell would (quotes and backslashes), dropping
/// comments: a `#` starting a word and followed by a space or the end of the line, so
/// colors like `#FF8800` need no quotes.
pub fn split_line(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '#' if !in_token && chars.peek().is_none_or(|c| c.is_whitespace()) => break,
            c if c.is_whitespace() => {
                if in_token {
                    out.push(std::mem::take(&mut cur));
                    in_token = false;
                }
            }
            '\'' => {
                in_token = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err("unterminated ' quote".into()),
                    }
                }
            }
            '"' => {
                in_token = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\' | '$' | '`')) => cur.push(c),
                            Some(c) => {
                                cur.push('\\');
                                cur.push(c);
                            }
                            None => return Err("unterminated \" quote".into()),
                        },
                        Some(c) => cur.push(c),
                        None => return Err("unterminated \" quote".into()),
                    }
                }
            }
            '\\' => {
                in_token = true;
                if let Some(c) = chars.next() {
                    cur.push(c);
                }
            }
            c => {
                in_token = true;
                cur.push(c);
            }
        }
    }
    if in_token {
        out.push(cur);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(tool: &str) -> Value {
        fm_tools::registry().get(tool).unwrap().input_schema.clone()
    }

    fn toks(s: &str) -> Vec<String> {
        split_line(s).unwrap()
    }

    #[test]
    fn spec_example() {
        let (a, o) = parse(
            &schema("extrude"),
            &toks("house --faces 5 --distance 1.5 --group roof"),
        )
        .unwrap();
        assert_eq!(
            a,
            json!({"object": "house", "selector": {"faces": "5"}, "distance": 1.5, "group": "roof"})
        );
        assert_eq!(o, CliOpts::default());
    }

    #[test]
    fn vectors_json_booleans_and_options() {
        let (a, o) = parse(
            &schema("create_box"),
            &toks("house --size 4,3,4 --center=0,1.5,0 --json -o out.json"),
        )
        .unwrap();
        assert_eq!(a["size"], json!([4.0, 3.0, 4.0]));
        assert_eq!(a["center"], json!([0.0, 1.5, 0.0]));
        assert!(o.json);
        assert_eq!(o.output.as_deref(), Some("out.json"));
        let (a, _) = parse(&schema("paint_faces"), &toks(r##"house --selector '{"group":"roof"}' --color "#8B3A3A" --agent-id a1 --expected-version 7"##)).unwrap();
        assert_eq!(a["selector"], json!({"group": "roof"}));
        assert_eq!(a["color"], "#8B3A3A");
        assert_eq!(a["agent_id"], "a1");
        assert_eq!(a["expected_version"], 7);
        let (a, _) = parse(&schema("render_uvs"), &toks("house --face-ids --size 256")).unwrap();
        assert_eq!(a["face_ids"], true);
        assert_eq!(a["size"], 256);
        let (a, _) = parse(
            &schema("paint_group"),
            &toks("house --group roof --color #FF0000"),
        )
        .unwrap();
        assert_eq!(a["group"], "roof");
        let e = parse(&schema("create_box"), &toks("house --sise 1,1,1")).unwrap_err();
        assert!(e.contains("--size"), "{e}");
        let e = parse(&schema("create_box"), &toks("house extra")).unwrap_err();
        assert!(e.contains("extra"));
        let (a, _) = parse(&schema("create_object"), &toks("house")).unwrap();
        assert_eq!(a, json!({"object": "house"}));
        let e = parse(&schema("list_objects"), &toks("house")).unwrap_err();
        assert!(e.contains("house"));
    }

    #[test]
    fn shell_splitting() {
        assert_eq!(
            toks(r#"a 'b c' "d \"e\"" f\ g # comment"#),
            vec!["a", "b c", "d \"e\"", "f g"]
        );
        assert!(split_line("a 'b").is_err());
        assert!(toks("   # only a comment").is_empty());
        assert!(toks("#").is_empty());
        assert_eq!(
            toks("paint --color #FF0000 # red"),
            vec!["paint", "--color", "#FF0000"]
        );
    }
}
