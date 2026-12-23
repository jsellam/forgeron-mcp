//! Per-call context handed to tool handlers.

use crate::engine::Engine;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::{ToolError, ToolResult};
use serde_json::{Map, Value};

/// Common parameters accepted by every object-scoped tool.
#[derive(Debug, Clone, Default)]
pub struct CallMeta {
    pub agent_id: Option<String>,
    pub expected_version: Option<u64>,
}

impl CallMeta {
    /// Remove the common parameters from `args` so the typed parameter struct
    /// can deny unknown fields.
    pub(crate) fn extract(args: &mut Map<String, Value>, spec: &ToolSpec) -> ToolResult<Self> {
        let mut meta = CallMeta::default();
        if spec.scope == Scope::Object {
            if let Some(v) = args.remove("agent_id") {
                match v {
                    Value::Null => {}
                    Value::String(s) => meta.agent_id = Some(s),
                    _ => return Err(ToolError::invalid("agent_id must be a string")),
                }
            }
            if spec.kind == ToolKind::Mutate
                && let Some(v) = args.remove("expected_version")
                && !v.is_null()
            {
                meta.expected_version = Some(v.as_u64().ok_or_else(|| {
                    ToolError::invalid("expected_version must be a non-negative integer")
                })?);
            }
        }
        Ok(meta)
    }
}

/// What a handler sees: the engine, plus the call's common parameters.
#[derive(Clone)]
pub struct ToolContext<'a> {
    pub engine: &'a Engine,
    pub meta: CallMeta,
    /// Default agent identity supplied by the transport (e.g. the MCP session id).
    pub session_agent: Option<String>,
    pub tool: Option<&'static str>,
    /// Shown next to the tool in the activity log.
    pub note: Option<String>,
}

impl<'a> ToolContext<'a> {
    pub fn new(engine: &'a Engine) -> Self {
        ToolContext {
            engine,
            meta: CallMeta::default(),
            session_agent: None,
            tool: None,
            note: None,
        }
    }

    pub fn with_session_agent(mut self, agent: Option<String>) -> Self {
        self.session_agent = agent;
        self
    }

    pub(crate) fn with_meta(&self, meta: CallMeta, spec: &ToolSpec) -> ToolContext<'a> {
        ToolContext {
            engine: self.engine,
            meta,
            session_agent: self.session_agent.clone(),
            tool: Some(spec.name),
            note: None,
        }
    }

    /// The effective agent id: explicit parameter first, then the transport default.
    pub fn agent_id(&self) -> Option<&str> {
        self.meta
            .agent_id
            .as_deref()
            .or(self.session_agent.as_deref())
    }
}
