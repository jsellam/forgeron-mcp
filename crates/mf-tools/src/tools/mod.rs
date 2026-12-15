//! Tool definitions, grouped by category.

use crate::registry::{Registry, ToolSpec};

mod server;

/// Build the full registry.
pub fn all_tools() -> Vec<ToolSpec> {
    let mut v = Vec::new();
    v.extend(server::tools());
    v
}

pub fn registry() -> Registry {
    Registry::new(all_tools())
}
