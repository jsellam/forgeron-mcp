//! The tool registry: one definition per tool, from which every interface
//! (MCP, CLI, docs) is generated (§1.3, principle 1).

use crate::context::{CallMeta, ToolContext};
use crate::output::ToolOutput;
use fm_core::{ToolError, ToolResult};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// Whether a tool changes state. Mutating object-scoped tools accept `expected_version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Read,
    Mutate,
}

/// Whether a tool works on one object (and therefore takes `object` and `agent_id`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Server,
    Object,
}

type Handler = Arc<dyn Fn(&ToolContext, Value) -> ToolResult<ToolOutput> + Send + Sync>;

/// One tool definition.
#[derive(Clone)]
pub struct ToolSpec {
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub kind: ToolKind,
    pub scope: Scope,
    /// JSON Schema of the parameters, including the common parameters.
    pub input_schema: Value,
    handler: Handler,
}

impl std::fmt::Debug for ToolSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolSpec")
            .field("name", &self.name)
            .finish()
    }
}

impl ToolSpec {
    /// Build a tool from a typed handler. Parameter structs should use
    /// `#[serde(deny_unknown_fields)]`; the common parameters (`agent_id`,
    /// `expected_version`) are handled here and must not appear in `P`.
    pub fn new<P, F>(
        name: &'static str,
        category: &'static str,
        kind: ToolKind,
        scope: Scope,
        description: &'static str,
        handler: F,
    ) -> Self
    where
        P: DeserializeOwned + JsonSchema + 'static,
        F: Fn(&ToolContext, P) -> ToolResult<ToolOutput> + Send + Sync + 'static,
    {
        let input_schema = build_schema::<P>(kind, scope);
        let handler: Handler = Arc::new(move |ctx: &ToolContext, args: Value| {
            let params: P = serde_json::from_value(args).map_err(|e| {
                ToolError::invalid(format!("invalid parameters for '{name}': {e}")).hint(format!(
                    "call `tools {name}` (CLI) or read the tool schema for the expected parameters"
                ))
            })?;
            handler(ctx, params)
        });
        ToolSpec {
            name,
            category,
            description,
            kind,
            scope,
            input_schema,
            handler,
        }
    }

    pub fn is_mutating(&self) -> bool {
        self.kind == ToolKind::Mutate
    }

    /// Whether the tool has no effect at all: not on the scene, nor outside it (files, the
    /// browser). MCP clients may run such tools without asking.
    pub fn is_read_only(&self) -> bool {
        !self.is_mutating() && !matches!(self.name, "export_glb" | "export_scene_glb" | "preview")
    }

    /// Whether the tool can destroy something `undo` does not bring back: an object with its
    /// history, or a file it overwrites.
    pub fn is_destructive(&self) -> bool {
        matches!(
            self.name,
            "delete_object" | "delete_checkpoint" | "export_glb" | "export_scene_glb"
        )
    }
}

fn schema_settings() -> schemars::generate::SchemaSettings {
    let mut s = schemars::generate::SchemaSettings::draft2020_12();
    s.inline_subschemas = true;
    s
}

/// JSON Schema for any parameter type, generated with the registry's settings.
pub fn schema_of<P: JsonSchema>() -> Value {
    let generator = schema_settings().into_generator();
    let schema = generator.into_root_schema_for::<P>();
    schema.to_value()
}

fn build_schema<P: JsonSchema>(kind: ToolKind, scope: Scope) -> Value {
    let mut schema = schema_of::<P>();
    let obj = schema
        .as_object_mut()
        .expect("tool params must be a JSON object schema");
    obj.remove("title");
    obj.remove("$schema");
    obj.entry("type").or_insert(json!("object"));
    let props = obj
        .entry("properties")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .expect("properties must be an object");
    if scope == Scope::Object {
        props.insert(
            "agent_id".into(),
            json!({ "type": "string", "description": "Caller identity, for claimed objects." }),
        );
        if kind == ToolKind::Mutate {
            props.insert(
                "expected_version".into(),
                json!({ "type": "integer", "minimum": 0, "description": "Fail with CONFLICT if the object is at another version." }),
            );
        }
    }
    schema
}

/// The set of all tools.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    tools: Vec<ToolSpec>,
}

impl Registry {
    pub fn new(tools: Vec<ToolSpec>) -> Self {
        let mut names = std::collections::BTreeSet::new();
        for t in &tools {
            assert!(names.insert(t.name), "duplicate tool name {}", t.name);
        }
        Registry { tools }
    }

    pub fn tools(&self) -> &[ToolSpec] {
        &self.tools
    }

    pub fn get(&self, name: &str) -> Option<&ToolSpec> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// Dispatch a call. `args` must be a JSON object (or null for no parameters).
    pub fn call(&self, ctx: &ToolContext, name: &str, args: Value) -> ToolResult<ToolOutput> {
        let spec = self.get(name).ok_or_else(|| {
            ToolError::not_found(format!("unknown tool '{name}'"))
                .hint("call server_info (or `forgeron-mcp tools`) to list the available tools")
        })?;
        let mut args = match args {
            Value::Null => Map::new(),
            Value::Object(m) => m,
            _ => return Err(ToolError::invalid("tool arguments must be a JSON object")),
        };
        let meta = CallMeta::extract(&mut args, spec)?;
        let ctx = ctx.with_meta(meta, spec);
        let mut out = (spec.handler)(&ctx, Value::Object(args))?;
        // Agents must learn that their edits are not being saved.
        if (spec.is_mutating() || spec.name == "list_objects")
            && let Some(w) = ctx.engine.storage_warning()
            && let Value::Object(m) = &mut out.json
        {
            m.insert("storage_warning".into(), Value::String(w));
        }
        Ok(out)
    }
}
