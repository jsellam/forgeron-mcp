//! Tool definitions, grouped by category.

use crate::registry::{Registry, ToolSpec};

pub mod common;
pub mod export;
pub mod modeling;
pub mod nodes;
pub mod primitives;
pub mod render;
pub mod scene;

/// All tool definitions, in catalog order.
pub fn all_tools() -> Vec<ToolSpec> {
    let mut v = Vec::new();
    v.extend(scene::tools());
    v.extend(nodes::tools());
    v.extend(primitives::tools());
    v.extend(modeling::tools());
    v.extend(render::tools());
    v.extend(export::tools());
    v
}

pub fn registry() -> Registry {
    Registry::new(all_tools())
}
