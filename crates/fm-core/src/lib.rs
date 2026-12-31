//! Forgeron MCP core: mesh data structures and geometry operations.
//!
//! This crate is free of I/O and async code.

pub mod edge_selector;
pub mod error;
pub mod idlist;
pub mod math;
pub mod mesh;
pub mod normals;
pub mod ops;
pub mod primitives;
pub mod selector;
pub mod shapes;
pub mod tangents;
pub mod topology;
pub mod triangulate;

pub use edge_selector::EdgeSelector;
pub use error::{ErrorCode, ToolError, ToolResult};
pub use idlist::{EdgeList, EdgeRef, IdList, format_ids};
pub use mesh::{Edge, EdgeId, Face, FaceId, IdCounters, Mesh, OpReport, UvStatus, VertId};
pub use selector::{Axis, Selector, Space};
pub use tangents::{TriCorner, UvFn, triangle_corners};
pub use topology::Topology;
