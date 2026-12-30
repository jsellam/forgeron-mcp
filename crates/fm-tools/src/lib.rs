//! Forgeron MCP tools: definitions, registry, engine.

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

/// How to start a model, shown to agents by `create_object`, the MCP instructions, `server_info`,
/// the CLI help and the docs.
#[macro_export]
macro_rules! one_skin_rule {
    () => {
        "One material, one skin: what is continuous in reality is one connected mesh. Start it from a single box \
with `segments`, move its rows of vertices to the silhouette, and grow neck, arms, legs, fingers, ears or branches \
out of its faces with extrude_steps; do not push separate tubes or boxes into it. Separate pieces are for separate \
things (a button, a wheel, a strap, a lantern) and for rigid parts that move on their own."
    };
}

pub mod activity;
pub mod context;
pub mod docs;
pub mod engine;
pub mod exports;
pub mod guide;
pub mod output;
pub mod registry;
pub mod store;
pub mod tools;

pub use activity::Activity;
pub use context::{CallMeta, ToolContext};
pub use engine::{Engine, EngineConfig, PreviewHost};
pub use fm_core::{ErrorCode, ToolError, ToolResult};
pub use output::{Image, ToolOutput};
pub use registry::{Registry, Scope, ToolKind, ToolSpec, schema_of};
pub use store::Store;
pub use tools::registry;
