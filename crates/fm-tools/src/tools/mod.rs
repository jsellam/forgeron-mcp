//! Tool definitions, grouped by category.

use crate::registry::{Registry, ToolSpec};

pub mod batch;
pub mod common;
pub mod decals;
pub mod export;
mod finish;
pub mod history;
pub mod modeling;
pub mod nodes;
pub mod paint;
pub mod picking;
pub mod pivots;
pub mod placement;
pub mod presets;
pub mod preview;
pub mod primitives;
pub mod reference;
pub mod render;
mod scale_advice;
pub mod scene;
mod symmetric;
pub mod uv;

/// All tool definitions, in catalog order.
pub fn all_tools() -> Vec<ToolSpec> {
    let mut v = Vec::new();
    // server_info, then guide, then the scene tools (docs group tools by category)
    let mut scene = scene::tools();
    let scene_rest = scene.split_off(1);
    v.extend(scene);
    v.extend(crate::guide::tools());
    v.extend(scene_rest);
    v.extend(batch::tools());
    v.extend(nodes::tools());
    v.extend(primitives::tools());
    v.extend(modeling::tools());
    v.extend(placement::tools());
    v.extend(history::tools());
    v.extend(pivots::tools());
    v.extend(uv::tools());
    v.extend(paint::tools());
    v.extend(decals::tools());
    v.extend(render::tools());
    v.extend(reference::tools());
    v.extend(preview::tools());
    v.extend(picking::tools());
    v.extend(export::tools());
    v
}

pub fn registry() -> Registry {
    Registry::new(all_tools())
}
