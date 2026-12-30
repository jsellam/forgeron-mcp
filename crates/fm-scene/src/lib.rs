//! Forgeron MCP scene model: objects, nodes, meshes, paint data and history (§4, §7).

pub mod decal;
pub mod history;
pub mod object;
pub mod paint;
pub mod v3;
pub mod v4;

pub use decal::{Decal, DecalFill, DecalGeom, DecalImage, DecalShape};
pub use history::History;
pub use object::{
    JoinReport, JoinedMesh, MeshId, Node, NodeId, Object, ObjectState, validate_name,
};
pub use paint::{PaintData, PaintMode, Rgba};
