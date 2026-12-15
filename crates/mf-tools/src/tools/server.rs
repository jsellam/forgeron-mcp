//! Server-level tools.

use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use mf_core::ToolResult;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

pub fn tools() -> Vec<ToolSpec> {
    vec![ToolSpec::new(
        "server_info",
        "server",
        ToolKind::Read,
        Scope::Server,
        "Return the server version, project directory, limits and coordinate conventions. \
Call this first to learn the conventions. Example: server_info {}",
        server_info,
    )]
}

fn server_info(ctx: &ToolContext, _p: NoParams) -> ToolResult<ToolOutput> {
    Ok(ToolOutput::json(json!({
        "name": "meshforge",
        "version": env!("CARGO_PKG_VERSION"),
        "project_dir": ctx.engine.project_dir().display().to_string(),
        "conventions": {
            "units": "meters",
            "handedness": "right-handed",
            "up": "+Y",
            "front": "+Z",
            "rotations": "Euler angles in degrees, applied in XYZ order"
        }
    })))
}
