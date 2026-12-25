//! `batch`: several tool calls on one object as a single atomic edit.

use super::common::resp;
use crate::context::ToolContext;
use crate::engine::Engine;
use crate::output::ToolOutput;
use crate::registry::{Registry, Scope, ToolKind, ToolSpec};
use fm_core::{ErrorCode, ToolError, ToolResult};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::OnceLock;

const MAX_CALLS: usize = 100;
/// Times a batch is run again when another agent changed the object meanwhile.
const ATTEMPTS: usize = 3;

/// Tools that act on more than the object's content.
const EXCLUDED: [&str; 12] = [
    "batch",
    "export_glb",
    "delete_object",
    "rename_object",
    "claim_object",
    "release_object",
    "undo",
    "redo",
    "checkpoint",
    "rollback",
    "delete_checkpoint",
    "preview",
];

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchCall {
    /// Tool name.
    pub tool: String,
    /// Its arguments, without `object`.
    #[serde(default)]
    pub args: Map<String, Value>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchParams {
    pub object: String,
    /// Calls to run in order (1-100).
    pub calls: Vec<BatchCall>,
}

pub fn tools() -> Vec<ToolSpec> {
    vec![ToolSpec::new(
        "batch",
        "server",
        ToolKind::Mutate,
        Scope::Object,
        "Run several tool calls on one object as a single edit: all of them succeed (one version, one undo step) or nothing changes. \
Much faster than separate calls when the next steps are known. An argument \"$N.path\" is replaced by a value from the result of call N \
(from 0), for example \"$0.faces.top\". Takes any tool that works on an object, except history, ownership, object management and export. \
End with a render to see the result. Example: batch {\"object\":\"crate\",\"calls\":[{\"tool\":\"create_box\",\"args\":{\"size\":[1,1,1]}},\
{\"tool\":\"inset\",\"args\":{\"selector\":\"$0.faces.top\",\"thickness\":0.1,\"depth\":-0.05}},{\"tool\":\"render\"}]}",
        batch,
    )]
}

fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(super::registry)
}

/// Look up "N.path" in the results so far.
fn reference(path: &str, results: &[Value]) -> ToolResult<Value> {
    let bad = |why: String| {
        ToolError::invalid(format!("cannot resolve \"${path}\": {why}"))
            .hint("references look like \"$0.faces.top\": the index of an earlier call, then a path in its result")
    };
    let mut parts = path.split('.');
    let n: usize = parts
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| bad("it does not start with a call index".into()))?;
    let mut v = results
        .get(n)
        .ok_or_else(|| bad(format!("call {n} has not run before this one")))?;
    for key in parts {
        let next = match v {
            Value::Object(m) => m.get(key),
            Value::Array(a) => key.parse::<usize>().ok().and_then(|i| a.get(i)),
            _ => None,
        };
        v = next.ok_or_else(|| {
            let known = match v {
                Value::Object(m) => m.keys().cloned().collect::<Vec<_>>().join(", "),
                Value::Array(a) => format!("indices below {}", a.len()),
                _ => "nothing, it is a plain value".into(),
            };
            bad(format!("no '{key}' there (it has: {known})"))
        })?;
    }
    Ok(v.clone())
}

/// Replace every "$N.path" string (N a number) in a value.
fn resolve(v: &mut Value, results: &[Value]) -> ToolResult<()> {
    match v {
        Value::String(s) => {
            if let Some(path) = s.strip_prefix('$')
                && path.starts_with(|c: char| c.is_ascii_digit())
            {
                *v = reference(path, results)?;
            }
        }
        Value::Array(a) => a.iter_mut().try_for_each(|x| resolve(x, results))?,
        Value::Object(m) => m.values_mut().try_for_each(|x| resolve(x, results))?,
        _ => {}
    }
    Ok(())
}

fn check(calls: &[BatchCall]) -> ToolResult<()> {
    if calls.is_empty() || calls.len() > MAX_CALLS {
        return Err(ToolError::invalid(format!(
            "calls must contain 1 to {MAX_CALLS} tool calls"
        )));
    }
    for (i, c) in calls.iter().enumerate() {
        let spec = registry()
            .get(&c.tool)
            .ok_or_else(|| ToolError::not_found(format!("call {i}: unknown tool '{}'", c.tool)))?;
        if spec.scope != Scope::Object || EXCLUDED.contains(&spec.name) {
            return Err(ToolError::invalid(format!(
                "call {i}: '{}' cannot run in a batch",
                c.tool
            ))
            .hint("call it on its own, before or after the batch"));
        }
        if let Some(k) = ["object", "agent_id", "expected_version"]
            .iter()
            .find(|k| c.args.contains_key(**k))
        {
            return Err(ToolError::invalid(format!(
                "call {i}: '{k}' belongs to the batch, not to its calls"
            )));
        }
    }
    Ok(())
}

/// The editing steps of a batch, for the activity log: "12 × add_face, paint_faces".
fn summary(calls: &[BatchCall]) -> String {
    let mut steps: Vec<(&str, usize)> = Vec::new();
    for c in calls {
        if !registry().get(&c.tool).is_some_and(ToolSpec::is_mutating) {
            continue;
        }
        match steps.iter_mut().find(|(t, _)| *t == c.tool) {
            Some((_, n)) => *n += 1,
            None => steps.push((&c.tool, 1)),
        }
    }
    let step = |&(t, n): &(&str, usize)| match n {
        1 => t.to_string(),
        n => format!("{n} × {t}"),
    };
    steps.iter().map(step).collect::<Vec<_>>().join(", ")
}

fn batch(ctx: &ToolContext, p: BatchParams) -> ToolResult<ToolOutput> {
    check(&p.calls)?;
    let mut ctx = ctx.clone();
    ctx.note = Some(summary(&p.calls));
    let ctx = &ctx;
    for attempt in 1.. {
        // Run on a private copy, then swap it in: other agents never see half a batch, and
        // the object stays unlocked for them while it runs.
        let scratch = Engine::new(ctx.engine.config().clone());
        let base = ctx.engine.read(&p.object, |o| {
            crate::engine::check_version(ctx, o)?;
            scratch.insert_object_quiet(o.scratch())?;
            Ok(o.version)
        })?;
        let inner = ToolContext::new(&scratch);
        let mut results: Vec<Value> = Vec::with_capacity(p.calls.len());
        let mut images = Vec::new();
        for (i, c) in p.calls.iter().enumerate() {
            let mut args = Value::Object(c.args.clone());
            let out = resolve(&mut args, &results).and_then(|()| {
                args["object"] = json!(p.object);
                registry().call(&inner, &c.tool, args)
            });
            let mut out = out.map_err(|mut e| {
                e.message = format!(
                    "call {i} ({}) failed, nothing was changed: {}",
                    c.tool, e.message
                );
                let inner = e.details.take();
                e.details(json!({ "failed_call": i, "details": inner }))
            })?;
            if let Value::Object(m) = &mut out.json {
                m.remove("object");
                m.remove("version");
                m.insert("tool".into(), json!(c.tool));
            }
            results.push(out.json);
            images.append(&mut out.images);
        }
        let after = scratch.read(&p.object, |o| {
            let changed = o.version != base;
            Ok(changed.then(|| (o.state.clone(), o.counters.clone(), o.images.clone())))
        })?;
        let version = match after {
            None => base,
            Some((state, counters, images)) => {
                let swapped = ctx.engine.mutate(ctx, &p.object, |o| {
                    if o.version != base {
                        return Err(ToolError::new(
                            ErrorCode::Conflict,
                            format!(
                                "object '{}' kept changing while the batch ran; nothing was changed",
                                o.name
                            ),
                        )
                        .hint("claim_object keeps other agents out while you work"));
                    }
                    o.state = state;
                    o.counters = counters;
                    // The copy started with those of the object, so none is lost.
                    o.images = images;
                    Ok(())
                });
                match swapped {
                    Ok((_, v)) => v,
                    Err(e)
                        if e.code == ErrorCode::Conflict
                            && ctx.meta.expected_version.is_none()
                            && attempt < ATTEMPTS =>
                    {
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
        };
        let mut m = resp(&p.object, None, version);
        m.insert("results".into(), Value::Array(results));
        return Ok(ToolOutput {
            json: Value::Object(m),
            images,
        });
    }
    unreachable!()
}
