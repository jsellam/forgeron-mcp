//! Geometry operations. Callers wrap them in [`crate::Mesh::begin_op`] /
//! [`crate::Mesh::end_op`] to get created / deleted / replaced IDs.

pub mod array;
pub mod bevel;
pub mod bridge;
pub mod cut;
pub mod edit;
pub mod extrude;
pub mod frame;
pub mod mirror;
pub mod overlap;
pub mod shells;
pub mod smoothing;
pub mod steps;
pub mod validate;

pub use array::duplicate_faces;
pub use bevel::{BevelResult, bevel};
pub use bridge::{BridgeEnd, bridge};
pub use cut::{LoopCutResult, loop_cut, subdivide};
pub use edit::*;
pub use extrude::{Direction, ExtrudeResult, InsetResult, extrude, inset, region_normal};
pub use frame::{Anchor, FaceFrame, Pattern, face_frame, pattern_points};
pub use mirror::{MirrorResult, mirror, mirror_plane};
pub use overlap::{Overlap, coplanar_overlaps};
pub use shells::{Sunk, shells, sunk_shells};
pub use smoothing::{SmoothingGroups, smooth_by_angle, smooth_by_groups, smoothing_groups};
pub use steps::{Step, StepsResult, extrude_steps};
pub use validate::{ValidationReport, validate};
