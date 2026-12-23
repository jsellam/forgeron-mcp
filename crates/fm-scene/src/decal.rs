//! Decals: vector drawings projected on a mesh and baked over its paint.

use crate::object::MeshId;
use crate::paint::Rgba;
use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};

/// How a shape is colored. Points are in the drawing's plane (meters).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DecalFill {
    Flat(Rgba),
    /// Evenly spaced colors from `from` to `to`.
    Linear {
        colors: Vec<Rgba>,
        from: Vec2,
        to: Vec2,
    },
    /// Evenly spaced colors from `center` to the ellipse of `radii` around it.
    Radial {
        colors: Vec<Rgba>,
        center: Vec2,
        radii: Vec2,
    },
}

/// Outline of a shape, in the drawing's plane (meters, x right, y up).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DecalGeom {
    Ellipse {
        center: Vec2,
        radii: Vec2,
        /// Counter-clockwise rotation in radians.
        rotation: f32,
    },
    Polygon {
        points: Vec<Vec2>,
    },
    /// Line through `points` (x, y, half width), with round ends.
    Stroke {
        points: Vec<Vec3>,
    },
}

impl DecalGeom {
    /// Bounds in the drawing's plane.
    pub fn bounds(&self) -> (Vec2, Vec2) {
        let empty = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        match self {
            DecalGeom::Ellipse {
                center,
                radii,
                rotation,
            } => {
                let (s, c) = rotation.sin_cos();
                let h = Vec2::new(
                    (radii.x * c).hypot(radii.y * s),
                    (radii.x * s).hypot(radii.y * c),
                );
                (*center - h, *center + h)
            }
            DecalGeom::Polygon { points } => points
                .iter()
                .fold(empty, |(lo, hi), p| (lo.min(*p), hi.max(*p))),
            DecalGeom::Stroke { points } => points.iter().fold(empty, |(lo, hi), p| {
                let (q, r) = (p.truncate(), Vec2::splat(p.z));
                (lo.min(q - r), hi.max(q + r))
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecalShape {
    /// Name other shapes use to clip to this one.
    pub id: Option<String>,
    pub geom: DecalGeom,
    pub fill: DecalFill,
    /// 0-1.
    pub opacity: f32,
    /// Width of the border's fade in meters (0 = crisp, antialiased).
    pub softness: f32,
    /// Index of an earlier shape: this one only shows inside it.
    pub clip: Option<u16>,
    /// Whether the mirrored copy of the decal also mirrors this shape.
    pub flip: bool,
}

/// A drawing on a mesh: shapes painted in order over the faces' paint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decal {
    /// Unique among the decals of the mesh.
    pub name: String,
    pub mesh: MeshId,
    /// Mesh-local space → drawing space (meters; x right, y up, z out of the surface).
    pub to_decal: Mat4,
    /// The mirrored copy's transform, if any.
    pub mirrored: Option<Mat4>,
    /// Reach of the projection in front of and behind the anchor, in meters.
    pub depth: f32,
    /// Faces turned further than this from the drawing's direction are skipped (degrees).
    pub max_angle: f32,
    pub shapes: Vec<DecalShape>,
}

impl Decal {
    /// Bounds of the drawing in its plane.
    pub fn bounds(&self) -> (Vec2, Vec2) {
        self.shapes.iter().fold(
            (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
            |(lo, hi), s| {
                let (a, b) = s.geom.bounds();
                let m = Vec2::splat(s.softness * 0.5);
                (lo.min(a - m), hi.max(b + m))
            },
        )
    }

    /// Follow a change of the mesh's local space (`inv`: new local → old local).
    pub fn rebase(&mut self, inv: Mat4) {
        self.to_decal *= inv;
        if let Some(m) = self.mirrored.as_mut() {
            *m *= inv;
        }
    }
}
