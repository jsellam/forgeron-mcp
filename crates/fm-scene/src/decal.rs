//! Decals: vector drawings projected on a mesh and baked over its paint.

use crate::object::MeshId;
use crate::paint::{BevelCurve, Rgba, SurfaceOverride};
use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};

/// How a shape is colored. Points are in the drawing's plane (meters).
// Stored in files of every version: append variants only.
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

/// What an image's pixels mean.
// Stored in files of every version: append variants only.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ImageMode {
    /// A black and white shape.
    #[default]
    Mask,
    /// A height map: mid-grey is the surface.
    Height,
}

/// Outline of a shape, in the drawing's plane (meters, x right, y up).
// Stored in files of every version: append variants only.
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
    /// An image centered on the origin.
    Image {
        /// Key in [`Object::images`](crate::Object::images).
        image: u64,
        /// Full width and height.
        size: Vec2,
        mode: ImageMode,
        /// Swap inside and outside, or up and down.
        invert: bool,
        /// Blur radius in pixels, against the steps of 8-bit heights.
        smooth: f32,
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
            DecalGeom::Image { size, .. } => (*size * -0.5, *size * 0.5),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecalShape {
    /// Name other shapes use to clip to this one.
    pub id: Option<String>,
    pub geom: DecalGeom,
    /// `None`: the shape leaves the color as it is.
    pub fill: Option<DecalFill>,
    /// 0-1, of the color and material (not of the height).
    pub opacity: f32,
    /// Width of the border's fade in meters (0 = crisp, antialiased), also
    /// of the color and material only.
    pub softness: f32,
    /// Index of an earlier shape: this one only shows inside it.
    pub clip: Option<u16>,
    /// Whether the mirrored copy of the decal also mirrors this shape.
    pub flip: bool,
    /// Meters: positive stands out, negative is engraved, 0 is flat.
    pub height: f32,
    /// Width in meters of the slope from the outline inward (0 = the absolute height).
    pub bevel: f32,
    pub bevel_curve: BevelCurve,
    /// Material mixed over what is under the shape. Unset fields leave it as it is.
    pub surface: SurfaceOverride,
}

/// The decoded pixels of a [`DecalImage`], row by row from the top.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageSamples {
    pub w: u32,
    pub h: u32,
    /// Value of each pixel.
    pub v: Vec<f32>,
    /// Signed distance of each pixel to the outline, once a mask has needed it.
    pub distance: OnceLock<Arc<Vec<f32>>>,
}

/// An image that decal shapes show, kept as a grayscale PNG so that a scene does not
/// depend on the file it came from.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DecalImage {
    pub png: Vec<u8>,
    /// Decoded at the first use. What fills it must never wait for another thread, such as
    /// those of a parallel loop: they may be waiting for it.
    #[serde(skip)]
    pub samples: OnceLock<Arc<ImageSamples>>,
}

impl DecalImage {
    pub fn new(png: Vec<u8>) -> DecalImage {
        DecalImage {
            png,
            samples: OnceLock::new(),
        }
    }
}

/// The pixels are derived from the PNG, so whether they are decoded yet does not count.
impl PartialEq for DecalImage {
    fn eq(&self, other: &DecalImage) -> bool {
        self.png == other.png
    }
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

/// Bounds of shapes in the plane of their drawing.
pub fn bounds(shapes: &[DecalShape]) -> (Vec2, Vec2) {
    shapes.iter().fold(
        (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
        |(lo, hi), s| {
            let (a, b) = s.geom.bounds();
            let m = Vec2::splat(s.softness * 0.5);
            (lo.min(a - m), hi.max(b + m))
        },
    )
}

impl Decal {
    /// Bounds of the drawing in its plane.
    pub fn bounds(&self) -> (Vec2, Vec2) {
        bounds(&self.shapes)
    }

    /// Follow a change of the mesh's local space (`inv`: new local → old local).
    pub fn rebase(&mut self, inv: Mat4) {
        self.to_decal *= inv;
        if let Some(m) = self.mirrored.as_mut() {
            *m *= inv;
        }
    }
}

/// The names of the decals that hold more mirror images of the drawing `name`, by order of
/// preference: `<name>_mirror`, `<name>_mirror_2`... Cut to the 64 characters of a name. Only
/// `mirror` and `join_nodes` write them on an image: with the place of the decal, the name says
/// that both are one drawing.
fn image_name(name: &str, n: usize) -> String {
    let end = if n < 2 {
        "_mirror".to_string()
    } else {
        format!("_mirror_{n}")
    };
    // A damaged file can hold any characters.
    let mut len = name.len().min(64_usize.saturating_sub(end.len()));
    while !name.is_char_boundary(len) {
        len -= 1;
    }
    format!("{}{end}", &name[..len])
}

/// The first of these names that is not `taken`.
pub fn free_image_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let names = (1..).map(|n| image_name(name, n));
    names
        .into_iter()
        .find(|n| !taken(n))
        .expect("names without end")
}

/// Whether `image` is one of these names.
pub fn is_image_name(name: &str, image: &str) -> bool {
    let Some((_, end)) = image.rsplit_once("_mirror") else {
        return false;
    };
    let n = match end.strip_prefix('_') {
        Some(n) => n.parse().unwrap_or(0),
        None => 1,
    };
    n > 0 && image_name(name, n) == image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_images() {
        let long = "n".repeat(64);
        for name in ["d", "d_mirror", "d_2", &long, &"\u{e9}".repeat(40)] {
            let first = free_image_name(name, |_| false);
            let second = free_image_name(name, |n| n == first);
            for image in [&first, &second] {
                assert!(image.len() <= 64 && is_image_name(name, image), "{image}");
            }
            assert!(second.ends_with("_mirror_2"));
        }
        assert!(!is_image_name("d_mirror", "d_mirror_2"));
        for other in [
            "d",
            "d_2",
            "d_mirror_0",
            "d_mirror_1",
            "d_mirror_02",
            "d_mirrored",
            "e_mirror",
        ] {
            assert!(!is_image_name("d", other), "{other}");
        }
    }
}
