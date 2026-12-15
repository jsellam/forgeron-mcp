//! Tool definitions, grouped by category.

use crate::registry::{Registry, ToolSpec};

pub mod common;
pub mod export;
pub mod history;
pub mod modeling;
pub mod nodes;
pub mod paint;
pub mod picking;
pub mod pivots;
pub mod primitives;
pub mod render;
pub mod scene;
pub mod uv;

/// All tool definitions, in catalog order.
pub fn all_tools() -> Vec<ToolSpec> {
    let mut v = Vec::new();
    v.extend(scene::tools());
    v.extend(nodes::tools());
    v.extend(primitives::tools());
    v.extend(modeling::tools());
    v.extend(history::tools());
    v.extend(pivots::tools());
    v.extend(uv::tools());
    v.extend(paint::tools());
    v.extend(render::tools());
    v.extend(picking::tools());
    v.extend(export::tools());
    v
}

pub fn registry() -> Registry {
    Registry::new(all_tools())
}
