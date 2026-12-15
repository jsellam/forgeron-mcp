//! Geometry operations. Callers wrap them in [`crate::Mesh::begin_op`] /
//! [`crate::Mesh::end_op`] to get created / deleted / replaced IDs.

pub mod bevel;
pub mod cut;
pub mod edit;
pub mod extrude;
pub mod mirror;
pub mod validate;

pub use bevel::{BevelResult, bevel};
pub use cut::{LoopCutResult, loop_cut, subdivide};
pub use edit::*;
pub use extrude::{Direction, ExtrudeResult, InsetResult, extrude, inset, region_normal};
pub use mirror::{MirrorResult, mirror, mirror_plane};
pub use validate::{ValidationReport, validate};
