//! History tools: undo / redo and named checkpoints (§7, §14.6).

use super::common::*;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use mf_core::{ErrorCode, ToolError, ToolResult};
use mf_scene::history::Checkpoint;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StepsParams {
    pub object: String,
    /// Number of steps (default 1).
    #[serde(default = "one")]
    pub steps: usize,
}

fn one() -> usize {
    1
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckpointParams {
    pub object: String,
    /// Checkpoint name ([a-zA-Z0-9_-]{1,64}).
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ObjectOnly {
    pub object: String,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "checkpoint",
            "history",
            Mutate,
            Object,
            "Save the object's current state under a name (persisted with the scene). Overwrites a checkpoint of the same name. \
Use before risky edits; come back with rollback. Example: checkpoint {\"object\":\"car\",\"name\":\"before_doors\"}",
            checkpoint,
        ),
        ToolSpec::new(
            "rollback",
            "history",
            Mutate,
            Object,
            "Restore the object to a named checkpoint (only this object). Rollback is itself undoable. IDs created after the checkpoint \
are gone and are never reused, so stale IDs fail with NOT_FOUND. Example: rollback {\"object\":\"car\",\"name\":\"before_doors\"}",
            rollback,
        ),
        ToolSpec::new(
            "undo",
            "history",
            Mutate,
            Object,
            "Undo the last mutating calls on this object (default 1 step; up to 64 are kept). Example: undo {\"object\":\"car\",\"steps\":2}",
            undo,
        ),
        ToolSpec::new(
            "redo",
            "history",
            Mutate,
            Object,
            "Redo steps undone with undo (cleared by any new edit). Example: redo {\"object\":\"car\"}",
            redo,
        ),
        ToolSpec::new(
            "list_checkpoints",
            "history",
            Read,
            Object,
            "List an object's checkpoints with the version they were taken at, and how many undo/redo steps are available. \
Example: list_checkpoints {\"object\":\"car\"}",
            list_checkpoints,
        ),
        ToolSpec::new(
            "delete_checkpoint",
            "history",
            Mutate,
            Object,
            "Delete a named checkpoint. Example: delete_checkpoint {\"object\":\"car\",\"name\":\"before_doors\"}",
            delete_checkpoint,
        ),
    ]
}

fn checkpoint(ctx: &ToolContext, p: CheckpointParams) -> ToolResult<ToolOutput> {
    mf_scene::validate_name("checkpoint", &p.name)?;
    let (version, replaced) = ctx.engine.meta_mutate(ctx, &p.object, |o| {
        let cp = Checkpoint {
            state: o.state.clone(),
            version: o.version,
        };
        let replaced = o.history.checkpoints.insert(p.name.clone(), cp).is_some();
        Ok((o.version, replaced))
    })?;
    let mut m = resp(&p.object, None, version);
    m.insert("checkpoint".into(), json!(p.name));
    if replaced {
        m.insert("replaced_existing".into(), json!(true));
    }
    Ok(ToolOutput::json(Value::Object(m)))
}

fn rollback(ctx: &ToolContext, p: CheckpointParams) -> ToolResult<ToolOutput> {
    let (from, v) = ctx.engine.mutate(ctx, &p.object, |o| {
        let cp = o.history.checkpoints.get(&p.name).cloned().ok_or_else(|| {
            ToolError::not_found(format!(
                "checkpoint '{}' does not exist on object '{}'",
                p.name, o.name
            ))
            .hint("call list_checkpoints")
        })?;
        o.restore(cp.state);
        Ok(cp.version)
    })?;
    let mut m = resp(&p.object, None, v);
    m.insert("rolled_back_to".into(), json!(p.name));
    m.insert("checkpoint_version".into(), json!(from));
    m.insert("note".into(), json!("IDs created after the checkpoint no longer exist; call describe or render_ids for current IDs"));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn step(ctx: &ToolContext, p: StepsParams, undo: bool) -> ToolResult<ToolOutput> {
    if p.steps == 0 {
        return Err(ToolError::invalid("steps must be at least 1"));
    }
    let ((done, left_undo, left_redo), v) = ctx.engine.mutate_with(ctx, &p.object, false, |o| {
        let available = if undo {
            o.history.undo.len()
        } else {
            o.history.redo.len()
        };
        if available == 0 {
            return Err(ToolError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "nothing to {} on object '{}'",
                    if undo { "undo" } else { "redo" },
                    o.name
                ),
            ));
        }
        let n = p.steps.min(available);
        for _ in 0..n {
            if undo {
                let prev = o.history.undo.pop_back().unwrap();
                let cur = std::mem::replace(&mut o.state, prev.clone());
                o.history.redo.push(cur);
                o.restore(prev);
            } else {
                let next = o.history.redo.pop().unwrap();
                let cur = std::mem::replace(&mut o.state, next.clone());
                o.history.undo.push_back(cur);
                o.restore(next);
            }
        }
        Ok((n, o.history.undo.len(), o.history.redo.len()))
    })?;
    let mut m = resp(&p.object, None, v);
    m.insert(if undo { "undone" } else { "redone" }.into(), json!(done));
    m.insert("undo_available".into(), json!(left_undo));
    m.insert("redo_available".into(), json!(left_redo));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn undo(ctx: &ToolContext, p: StepsParams) -> ToolResult<ToolOutput> {
    step(ctx, p, true)
}

fn redo(ctx: &ToolContext, p: StepsParams) -> ToolResult<ToolOutput> {
    step(ctx, p, false)
}

fn list_checkpoints(ctx: &ToolContext, p: ObjectOnly) -> ToolResult<ToolOutput> {
    ctx.engine.read(&p.object, |o| {
        let mut m = resp(&o.name, None, o.version);
        let cps: Vec<Value> = o
            .history
            .checkpoints
            .iter()
            .map(|(n, c)| json!({ "name": n, "version": c.version }))
            .collect();
        m.insert("checkpoints".into(), json!(cps));
        m.insert("undo_available".into(), json!(o.history.undo.len()));
        m.insert("redo_available".into(), json!(o.history.redo.len()));
        Ok(ToolOutput::json(Value::Object(m)))
    })
}

fn delete_checkpoint(ctx: &ToolContext, p: CheckpointParams) -> ToolResult<ToolOutput> {
    let version = ctx.engine.meta_mutate(ctx, &p.object, |o| {
        o.history.checkpoints.remove(&p.name).ok_or_else(|| {
            ToolError::not_found(format!(
                "checkpoint '{}' does not exist on object '{}'",
                p.name, o.name
            ))
            .hint("call list_checkpoints")
        })?;
        Ok(o.version)
    })?;
    let mut m = resp(&p.object, None, version);
    m.insert("deleted".into(), json!(p.name));
    Ok(ToolOutput::json(Value::Object(m)))
}
