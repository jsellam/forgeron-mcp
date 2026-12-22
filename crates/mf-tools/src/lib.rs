//! MeshForge tools: definitions, registry, engine.

/// Modeling rule against z-fighting, shown to agents in the MCP instructions, `server_info`,
/// the CLI help and the docs. A macro so it can be spliced into `concat!` constants.
#[macro_export]
macro_rules! overlap_rule {
    () => {
        "Parts that overlap must never share a plane: when a part sits on or into another \
(trim on a body, a rail ending inside a post, a bolt on a plate), make its faces stick out or sit back \
by at least 1-2 mm (about 1% of the part size). Coplanar overlapping faces flicker in game engines (z-fighting)."
    };
}

/// Short form of [`overlap_rule!`] for the descriptions of tools that place geometry.
#[macro_export]
macro_rules! overlap_hint {
    () => {
        "Parts that overlap must not share a plane: offset their faces by at least 1-2 mm (z-fighting)."
    };
}

pub mod context;
pub mod docs;
pub mod engine;
pub mod guide;
pub mod output;
pub mod registry;
pub mod store;
pub mod tools;

pub use context::{CallMeta, ToolContext};
pub use engine::{Engine, EngineConfig, PreviewHost};
pub use mf_core::{ErrorCode, ToolError, ToolResult};
pub use output::{Image, ToolOutput};
pub use registry::{Registry, Scope, ToolKind, ToolSpec, schema_of};
pub use store::Store;
pub use tools::registry;
