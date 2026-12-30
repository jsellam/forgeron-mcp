//! Decal tools: vector drawings projected on a node and baked into its texture.

use super::common::*;
use super::finish::{SurfaceParam, check_range, fine_warnings, names_warning, unused_fields};
use super::paint::{check_positive, check_unit, parse_color, require_texture};
use super::reference::read_input;
use super::symmetric::Half;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::{ErrorCode, Mesh, ToolError, ToolResult};
use fm_paint::DrawnPart;
use fm_paint::hidden::Covered;
use fm_paint::image::{ImageField, MAX_SMOOTH, SourcePixels, stored_png};
use fm_paint::symmetry::{Line, is_symmetric, stale_images};
use fm_scene::decal::{
    Decal, DecalFill, DecalGeom, DecalShape, ImageMode, bounds, free_image_name, is_image_name,
};
use fm_scene::paint::{BevelCurve, FinishOverride, Maps, Rgba, SurfaceOverride};
use fm_scene::{NodeId, Object, validate_name};
use glam::{Mat4, Vec2, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

const MAX_SHAPES: usize = 64;
const MAX_POINTS: usize = 128;
pub(super) const MAX_DECALS: usize = 256;
/// Segments per span of a smoothed line.
const SMOOTH_STEPS: usize = 8;

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EllipseParam {
    /// Center [x, y] (default [0, 0]).
    #[serde(default)]
    pub center: [f32; 2],
    /// Full width and height.
    pub size: [f32; 2],
    /// Counter-clockwise rotation.
    #[serde(default)]
    pub rotation_deg: f32,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolygonParam {
    /// 3-128 points [x, y], concave allowed.
    pub points: Vec<[f32; 2]>,
    /// Round the outline: a smooth closed curve through the points (default false).
    #[serde(default)]
    pub smooth: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StrokeParam {
    /// 2-128 points [x, y].
    pub points: Vec<[f32; 2]>,
    /// Line width.
    #[serde(default)]
    pub width: Option<f32>,
    /// Or one width per point (tapered brush strokes).
    #[serde(default)]
    pub widths: Option<Vec<f32>>,
    /// A smooth curve through the points (default true) or straight segments.
    #[serde(default = "yes")]
    pub smooth: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImageParam {
    /// PNG or JPEG file, relative to the project directory or absolute, up to 8192 px on a side (reduced to 1024) and 64 MB. It is copied into the object: the file is not needed afterwards.
    pub path: String,
    /// Full width and height in meters, centered on the anchor. Keep the proportions of the image, unless it has to be stretched.
    pub size: [f32; 2],
    /// "mask" (default): a black and white shape. White is the shape, or the opaque part of an image with transparency. "height": a height map. Mid-grey (128, or 32768 with 16 bits) and transparent are the surface, white is the shape's `height`, black the opposite; `bevel` only fades the border of the image, and `fill` and the material cover its whole rectangle.
    #[serde(default)]
    pub mode: ImageMode,
    /// Swap the shape and what is around it (mode "mask"), or up and down (mode "height"). Default false.
    #[serde(default)]
    pub invert: bool,
    /// Mode "height" only: Gaussian blur in pixels, 0-32, against the steps of 8-bit images (default 1 for 8 bits, 0 for 16). Raise it when a gentle slope shows terraces.
    #[serde(default)]
    pub smooth: Option<f32>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum FillParam {
    /// "#RRGGBB" or "#RRGGBBAA".
    Flat(String),
    /// Linear gradient over the shape.
    Linear {
        /// 2-8 colors.
        gradient: Vec<String>,
        /// Direction from the first color to the last, counter-clockwise from +x (default -90: from top to bottom).
        #[serde(default = "down")]
        angle_deg: f32,
    },
    /// Radial gradient over the shape: 2-8 colors from its center to its border.
    Radial { radial: Vec<String> },
}

/// One shape of the drawing: exactly one of ellipse, polygon, stroke or image, with at least one of a `fill`, a `height` and material fields (metallic, roughness, emissive). Coordinates are meters in the drawing's plane, x right and y up as when looking at the surface, from the anchor.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShapeParam {
    #[serde(default)]
    pub ellipse: Option<EllipseParam>,
    #[serde(default)]
    pub polygon: Option<PolygonParam>,
    #[serde(default)]
    pub stroke: Option<StrokeParam>,
    /// A picture as a shape or as a height map: {"path":"refs/logo.png","size":[0.2,0.1]}.
    #[serde(default)]
    pub image: Option<ImageParam>,
    /// A color, {"gradient":[colors],"angle_deg":-90} or {"radial":[colors]}. Leave it out to change only the relief or the material.
    #[serde(default)]
    pub fill: Option<FillParam>,
    /// How far the shape stands out in meters, -1 to 1: 0.002 is raised by 2 mm, -0.002 is engraved (default 0: flat). It is shading, not geometry: the silhouette does not change. Within a drawing, shapes with the same height and clip merge like their colors, whatever their bevels and what is drawn between them: give the same height to strokes and blocks that meet. Different heights add up where shapes overlap, so letters engraved in a raised plate work, and so do the heights of separate drawings. Needs maps="pbr" (set_paint_mode).
    #[serde(default)]
    pub height: Option<f32>,
    /// Width in meters, above 0, of the slope from the outline inward to the full height (default: the absolute height). A line narrower than two bevels never reaches the full height: it becomes a V-shaped groove or ridge. Needs `height`.
    #[serde(default)]
    pub bevel: Option<f32>,
    /// Shape of that slope, from the outline inward (default "smoothstep"). "circ_out" with a bevel as wide as the radius of a disc makes a dome. Needs `height`.
    #[serde(default)]
    pub bevel_curve: Option<BevelCurve>,
    /// 0 = not a metal, 1 = bare metal (default: as under the shape). Needs maps="pbr" (set_paint_mode).
    #[serde(default)]
    pub metallic: Option<f32>,
    /// 0 = mirror, 1 = matte (default: as under the shape). Needs maps="pbr".
    #[serde(default)]
    pub roughness: Option<f32>,
    /// Color of the light the shape gives off; "#000000" turns off the light under it (default: as under the shape). Needs maps="pbr".
    #[serde(default)]
    pub emissive: Option<String>,
    /// Multiplier of the shape's `emissive`, 0-100 (default 1). Needs `emissive`, and maps="pbr".
    #[serde(default)]
    pub emissive_strength: Option<f32>,
    /// Name for `clip`.
    #[serde(default)]
    pub id: Option<String>,
    /// Only show inside the earlier shape with this id.
    #[serde(default)]
    pub clip: Option<String>,
    /// 0-1 (default 1), of the color and material; `height` is not affected.
    #[serde(default)]
    pub opacity: Option<f32>,
    /// Width of the border's fade in meters (default 0: crisp and antialiased), of the color and material; `height` has `bevel`.
    #[serde(default)]
    pub softness: Option<f32>,
    /// With `mirror`: false keeps this shape unflipped in the mirrored copy (light reflections, letters), within its `clip` shape. Default true.
    #[serde(default = "yes")]
    pub flip: bool,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecalAnchor {
    /// Where the drawing's origin goes; moved onto the surface (along `normal` if given, else to the nearest point).
    #[serde(default)]
    pub point: Option<[f32; 3]>,
    /// Or the center of this face.
    #[serde(default)]
    pub face: Option<u32>,
    /// Direction the drawing faces, out of the surface (default: the normal of the face under the anchor).
    #[serde(default)]
    pub normal: Option<[f32; 3]>,
    /// Direction of the drawing's y axis (default +Y; -Z on horizontal surfaces).
    #[serde(default)]
    pub up: Option<[f32; 3]>,
    /// Space of point, normal and up: "world" (default) or "local".
    #[serde(default = "world")]
    pub space: ParamSpace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MirrorAxis {
    X,
    Y,
    Z,
}

impl MirrorAxis {
    fn unit(self) -> Vec3 {
        match self {
            MirrorAxis::X => Vec3::X,
            MirrorAxis::Y => Vec3::Y,
            MirrorAxis::Z => Vec3::Z,
        }
    }

    /// The reflection of a node's space across its plane square to this axis.
    fn across(self) -> Mat4 {
        Mat4::from_scale(Vec3::ONE - self.unit() * 2.0)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaintDecalParams {
    pub object: String,
    /// Node to draw on (default: root). Other nodes are not touched.
    #[serde(default)]
    pub node: Option<String>,
    /// Name of the drawing; an existing one on this node is replaced in place.
    pub name: String,
    pub at: DecalAnchor,
    /// Shapes painted in order (1-64), later ones on top.
    pub shapes: Vec<ShapeParam>,
    /// Also draw the mirror image across the node's local plane x, y or z = 0: a pair, such as two eyes. For a drawing that touches or crosses that plane, use `symmetric`.
    #[serde(default)]
    pub mirror: Option<MirrorAxis>,
    /// One drawing, symmetric across the node's local plane x, y or z = 0: give the shapes of one half, the plane goes through the drawing's origin (the anchor is moved onto it). An outline or a line that ends on the plane is joined with its mirror image into one shape, without a seam or a ridge; what does not touch the plane is drawn on both sides. Points within 0.5 % of the drawing's size, or 0.1 mm, are on the plane. Not with `mirror`.
    #[serde(default)]
    pub symmetric: Option<MirrorAxis>,
    /// How far the projection reaches in front of and behind the anchor (default: the drawing's larger side). Raise it on strongly curved surfaces, lower it when the drawing also shows on another layer.
    #[serde(default)]
    pub depth: Option<f32>,
    /// Skip faces turned further than this from the drawing's direction, in degrees (default 80).
    #[serde(default)]
    pub max_angle_deg: Option<f32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListDecalsParams {
    pub object: String,
    /// Only this node (default: every node).
    #[serde(default)]
    pub node: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveDecalParams {
    pub object: String,
    /// Node the drawing is on (default: root).
    #[serde(default)]
    pub node: Option<String>,
    pub name: String,
}

fn yes() -> bool {
    true
}
fn down() -> f32 {
    -90.0
}
fn world() -> ParamSpace {
    ParamSpace::World
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "paint_decal",
            "paint",
            Mutate,
            Object,
            "Texture mode: draw on a surface: eyes and mouths, logos, numbers, dials, stripes, stains. Ellipses, polygons, \
brush strokes and black and white images in meters, projected on the node and baked over its paint, independent of the mesh's edges and of UV seams. \
Calling it again with the same `name` replaces the drawing. `mirror` draws the other side too, which a drawing made after the mirror tool needs: the two halves share their texels; `symmetric` completes one half of a drawing that lies across the plane of symmetry. \
With maps=\"pbr\" a shape can also stand out or be engraved (`height`, in meters), and set metallic, roughness and emissive, with or without a `fill`. \
An `image` (PNG or JPEG) draws a logo as any other shape, or a height map; `covered_pct` in the result is the share of it inside the shape, or not at mid-grey. Small drawings need pixels: \
the result gives the drawing's size in texels; raise the density of the node with pack_uvs `weights`, or the resolution. \
Example: paint_decal {\"object\":\"clock\",\"node\":\"dial\",\"name\":\"face\",\"at\":{\"point\":[0,1.2,0.1],\"normal\":[0,0,1]},\
\"shapes\":[{\"id\":\"disc\",\"ellipse\":{\"size\":[0.3,0.3]},\"fill\":\"#F5F0E0\"},\
{\"stroke\":{\"points\":[[0,0],[0.02,0.11]],\"widths\":[0.014,0.004]},\"fill\":\"#202028\",\"clip\":\"disc\"}]}",
            paint_decal,
        ),
        ToolSpec::new(
            "list_decals",
            "paint",
            Read,
            Object,
            "List the drawings of an object: name, node, size in meters and in texels, number of shapes, what they set (`has`: color, material, relief), the local axes across whose planes they are `symmetric`, and which ones are images. \
Example: list_decals {\"object\":\"clock\"}",
            list_decals,
        ),
        ToolSpec::new(
            "remove_decal",
            "paint",
            Mutate,
            Object,
            "Remove a drawing made with paint_decal; the paint under it shows again. \
Example: remove_decal {\"object\":\"clock\",\"node\":\"dial\",\"name\":\"face\"}",
            remove_decal,
        ),
    ]
}

// ---------------------------------------------------------------- shapes

/// Catmull-Rom interpolation of `p` (any quantity per point), `SMOOTH_STEPS` per span.
fn smooth(p: &[Vec3], closed: bool) -> Vec<Vec3> {
    let n = p.len() as isize;
    let at = |i: isize| -> Vec3 {
        if closed {
            p[i.rem_euclid(n) as usize]
        } else if i < 0 {
            p[0] * 2.0 - p[1]
        } else if i >= n {
            p[n as usize - 1] * 2.0 - p[n as usize - 2]
        } else {
            p[i as usize]
        }
    };
    let spans = if closed { n } else { n - 1 };
    let mut out = Vec::new();
    for i in 0..spans {
        let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        for s in 0..SMOOTH_STEPS {
            let t = s as f32 / SMOOTH_STEPS as f32;
            out.push(
                0.5 * (2.0 * b
                    + (c - a) * t
                    + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
                    + (3.0 * b - a - 3.0 * c + d) * t * t * t),
            );
        }
    }
    if !closed {
        out.push(p[n as usize - 1]);
    }
    out
}

fn points(v: &[[f32; 2]], min: usize, what: &str) -> ToolResult<Vec<Vec2>> {
    if !(min..=MAX_POINTS).contains(&v.len()) {
        return Err(ToolError::invalid(format!(
            "{what} needs {min} to {MAX_POINTS} points, got {}",
            v.len()
        )));
    }
    if v.iter().flatten().any(|x| !x.is_finite()) {
        return Err(ToolError::invalid(format!("{what}: points must be finite")));
    }
    Ok(v.iter().map(|&p| Vec2::from(p)).collect())
}

/// The geometry of a shape. Given for one `half` of a drawing, it is made whole, unless it has
/// to be drawn twice, which is then said.
fn geometry(s: &ShapeParam, half: Option<&Half>, what: &str) -> ToolResult<(DecalGeom, bool)> {
    match (&s.ellipse, &s.polygon, &s.stroke, &s.image) {
        (Some(e), None, None, None) => {
            for v in e.size {
                check_positive(v, &format!("{what}: size"))?;
            }
            let center = Vec2::from(e.center);
            if !center.is_finite() || !e.rotation_deg.is_finite() {
                return Err(ToolError::invalid(format!(
                    "{what}: center and rotation must be finite"
                )));
            }
            let (radii, rotation) = (Vec2::from(e.size) * 0.5, e.rotation_deg.to_radians());
            Ok(match half {
                Some(h) => h.ellipse(center, radii, rotation),
                None => (
                    DecalGeom::Ellipse {
                        center,
                        radii,
                        rotation,
                    },
                    false,
                ),
            })
        }
        (None, Some(g), None, None) => {
            let pts = points(&g.points, 3, what)?;
            let mut p: Vec<Vec3> = pts.iter().map(|p| p.extend(0.0)).collect();
            let mut twice = false;
            if let Some(h) = half {
                // Before it is rounded, which would round the corners on the plane too.
                let whole = h.outline(&p, what)?;
                (p, twice) = (whole.points, whole.twice);
            }
            if g.smooth {
                p = smooth(&p, true);
            }
            let points = p.iter().map(|p| p.truncate()).collect();
            Ok((DecalGeom::Polygon { points }, twice))
        }
        (None, None, Some(k), None) => {
            let pts = points(&k.points, 2, what)?;
            let widths = match (&k.width, &k.widths) {
                (Some(w), None) => vec![*w; pts.len()],
                (None, Some(ws)) if ws.len() == pts.len() => ws.clone(),
                _ => {
                    return Err(ToolError::invalid(format!(
                        "{what}: give `width`, or `widths` with one value per point"
                    )));
                }
            };
            for w in &widths {
                check_positive(*w, &format!("{what}: width"))?;
            }
            let mut p: Vec<Vec3> = pts
                .iter()
                .zip(&widths)
                .map(|(p, w)| p.extend(w * 0.5))
                .collect();
            let thin = widths.iter().copied().fold(f32::INFINITY, f32::min) * 0.5;
            let (mut closed, mut twice) = (false, false);
            if let Some(h) = half {
                let whole = h.stroke(&p, what)?;
                (p, closed, twice) = (whole.points, whole.closed, whole.twice);
            }
            if k.smooth {
                p = smooth(&p, closed);
            }
            if closed {
                p.push(p[0]);
            }
            // The curve may overshoot between two very different widths.
            for q in &mut p {
                q.z = q.z.max(thin);
            }
            Ok((DecalGeom::Stroke { points: p }, twice))
        }
        (None, None, None, Some(i)) => {
            for v in i.size {
                check_positive(v, &format!("{what}: size"))?;
            }
            let smooth = check_range(i.smooth, &format!("{what}: smooth"), 0.0, MAX_SMOOTH, false)?;
            if smooth.is_some() && i.mode == ImageMode::Mask {
                return Err(ToolError::invalid(format!(
                    "{what}: smooth has no effect on a mask: it blurs the heights of mode \"height\""
                )));
            }
            // What depends on the file comes with it, in `read_images`.
            let geom = DecalGeom::Image {
                image: 0,
                size: Vec2::from(i.size),
                mode: i.mode,
                invert: i.invert,
                smooth: smooth.unwrap_or(0.0),
            };
            // Centered on the anchor, so on the plane of a half.
            Ok((geom, false))
        }
        _ => Err(ToolError::invalid(format!(
            "{what}: give exactly one of ellipse, polygon, stroke or image"
        ))),
    }
}

fn fill(f: &FillParam, g: &DecalGeom, what: &str) -> ToolResult<DecalFill> {
    let colors = |v: &[String]| -> ToolResult<Vec<Rgba>> {
        if !(2..=8).contains(&v.len()) {
            return Err(ToolError::invalid(format!(
                "{what}: a gradient needs 2 to 8 colors, got {}",
                v.len()
            )));
        }
        v.iter().map(|c| parse_color(c, "fill")).collect()
    };
    let (lo, hi) = g.bounds();
    let (mid, half) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
    Ok(match f {
        FillParam::Flat(c) => DecalFill::Flat(parse_color(c, "fill")?),
        FillParam::Linear {
            gradient,
            angle_deg,
        } => {
            if !angle_deg.is_finite() {
                return Err(ToolError::invalid(format!(
                    "{what}: angle_deg must be finite"
                )));
            }
            let d = Vec2::from_angle(angle_deg.to_radians());
            let reach = d * (half.x * d.x.abs() + half.y * d.y.abs());
            DecalFill::Linear {
                colors: colors(gradient)?,
                from: mid - reach,
                to: mid + reach,
            }
        }
        FillParam::Radial { radial } => DecalFill::Radial {
            colors: colors(radial)?,
            center: mid,
            radii: half.max(Vec2::splat(1e-6)),
        },
    })
}

/// The material a shape sets, validated. `what` names the shape in errors.
fn material(s: &ShapeParam, what: &str) -> ToolResult<SurfaceOverride> {
    let surface = SurfaceParam {
        metallic: s.metallic,
        roughness: s.roughness,
        roughness_variation: None,
        emissive: s.emissive.clone(),
        emissive_strength: s.emissive_strength,
    }
    .to_override(&format!("{what}: "))?;
    // The strength goes with the color: what is under the shape keeps its own.
    if surface.emissive_strength.is_some() && surface.emissive.is_none() {
        return Err(ToolError::invalid(format!(
            "{what}: emissive_strength has no effect alone: set `emissive` too"
        )));
    }
    Ok(surface)
}

/// The relief a shape sets, validated: height, bevel and curve. The bevel is stored as it
/// is used, so that 0 only goes with a flat shape.
fn relief(s: &ShapeParam, what: &str) -> ToolResult<(f32, f32, BevelCurve)> {
    let height = check_range(s.height, &format!("{what}: height"), -1.0, 1.0, false)?;
    let bevel = s
        .bevel
        .map(|b| check_positive(b, &format!("{what}: bevel")));
    let bevel = bevel.transpose()?;
    match height.filter(|h| *h != 0.0) {
        Some(h) => Ok((
            h,
            bevel.unwrap_or(h.abs()),
            s.bevel_curve.unwrap_or_default(),
        )),
        None if bevel.is_some() || s.bevel_curve.is_some() => Err(ToolError::invalid(format!(
            "{what}: bevel and bevel_curve have no effect on a flat shape: set `height` too"
        ))),
        None => Ok((0.0, 0.0, BevelCurve::default())),
    }
}

/// The shapes of a drawing, ready to be stored.
struct Shapes {
    shapes: Vec<DecalShape>,
    /// The one of the call that each comes from: a half may give two shapes for one.
    from: Vec<usize>,
}

/// Build the shapes of a call, made whole when they are given for one `half` of the drawing.
fn build_shapes(params: &[ShapeParam], half: Option<&Half>) -> ToolResult<Shapes> {
    if !(1..=MAX_SHAPES).contains(&params.len()) {
        return Err(ToolError::invalid(format!(
            "a drawing has 1 to {MAX_SHAPES} shapes, got {}",
            params.len()
        )));
    }
    let mut out: Vec<DecalShape> = Vec::new();
    let mut from = Vec::new();
    // Where each shape of the call went, with its mirror image when it has one.
    let mut places: Vec<(u16, Option<u16>)> = Vec::new();
    for (i, s) in params.iter().enumerate() {
        let what = format!("shape {i}");
        let (geom, twice) = geometry(s, half, &what)?;
        if let Some(id) = &s.id
            && params[..i].iter().any(|x| x.id.as_ref() == Some(id))
        {
            return Err(ToolError::invalid(format!(
                "{what}: id '{id}' is used twice"
            )));
        }
        let clip = match &s.clip {
            None => None,
            Some(c) => {
                let k = params[..i].iter().position(|x| x.id.as_ref() == Some(c));
                Some(
                    places[k.ok_or_else(|| {
                        ToolError::invalid(format!("{what}: no earlier shape has the id '{c}'"))
                            .hint("a clip shape comes before the shapes it clips")
                    })?],
                )
            }
        };
        let softness = s.softness.unwrap_or(0.0);
        if !(softness >= 0.0 && softness.is_finite()) {
            return Err(ToolError::invalid(format!(
                "{what}: softness must be a size in meters, 0 or more"
            )));
        }
        let surface = material(s, &what)?;
        let (height, bevel, bevel_curve) = relief(s, &what)?;
        if matches!(geom, DecalGeom::Image { mode, .. } if mode == ImageMode::Height)
            && height == 0.0
        {
            return Err(ToolError::invalid(format!(
                "{what}: an image with mode \"height\" needs `height` (not 0): it is the amplitude, how far white stands out and black goes down"
            )));
        }
        if s.fill.is_none() && height == 0.0 && surface.is_empty() {
            return Err(ToolError::invalid(format!(
                "{what}: nothing to draw: give fill, height (not 0), metallic, roughness or emissive (with an optional emissive_strength)"
            )));
        }
        let fill = s.fill.as_ref().map(|f| fill(f, &geom, &what)).transpose()?;
        let shape = DecalShape {
            id: s.id.clone(),
            fill,
            geom,
            opacity: check_unit(s.opacity.unwrap_or(1.0), &format!("{what}: opacity"))?,
            softness,
            clip: clip.map(|c| c.0),
            flip: s.flip,
            height,
            bevel,
            bevel_curve,
            surface,
        };
        let at = out.len() as u16;
        let mut image = None;
        if let Some(half) = half {
            // Inside a pair of clip shapes, a whole shape is a pair too: one in each.
            if twice || clip.is_some_and(|c| c.1.is_some()) {
                let clip = clip.map(|c| c.1.unwrap_or(c.0));
                image = Some(half.image(&shape, clip, &out, &what)?);
            } else {
                half.check_fill(&shape, &what)?;
            }
        }
        places.push((at, image.is_some().then_some(at + 1)));
        for s in std::iter::once(shape).chain(image) {
            out.push(s);
            from.push(i);
        }
    }
    Ok(Shapes { shapes: out, from })
}

/// The shapes of a call that gives one half of a drawing, whose plane of symmetry crosses it at
/// `line`. `given` are the same shapes as they are in the call.
fn complete(params: &[ShapeParam], given: &[DecalShape], line: Line) -> ToolResult<Shapes> {
    let half = Half {
        line,
        near: near_plane(given),
    };
    let mut whole = build_shapes(params, Some(&half))?;
    for (s, from) in whole.shapes.iter_mut().zip(&whole.from) {
        // With what was read from their files.
        if matches!(s.geom, DecalGeom::Image { .. }) {
            s.geom = given[*from].geom.clone();
        }
    }
    Ok(whole)
}

/// How close to the plane of symmetry a point of these shapes is on it, in meters.
fn near_plane(shapes: &[DecalShape]) -> f32 {
    let (lo, hi) = bounds(shapes);
    ((hi - lo).max_element() * 0.005).max(1e-4)
}

/// Read the image files of `shapes`, made from `params`. Returns the index of each shape that
/// shows one, with the PNG to keep in the object.
fn read_images(
    ctx: &ToolContext,
    params: &[ShapeParam],
    shapes: &mut [DecalShape],
) -> ToolResult<Vec<(usize, Vec<u8>)>> {
    let mut out = Vec::new();
    for (i, (p, s)) in params.iter().zip(shapes).enumerate() {
        let (Some(p), DecalGeom::Image { mode, smooth, .. }) = (&p.image, &mut s.geom) else {
            continue;
        };
        let (path, bytes) = read_input(ctx, &p.path, &format!("shape {i}: image"))?;
        let g = fm_render::image::decode_gray16(&bytes).map_err(|e| {
            ToolError::invalid(format!("shape {i}: cannot decode {}: {e}", path.display()))
                .hint("use a PNG or JPEG file")
        })?;
        if p.smooth.is_none() && *mode == ImageMode::Height && !g.sixteen {
            *smooth = 1.0;
        }
        let pixels = SourcePixels {
            w: g.w,
            h: g.h,
            v: &g.v,
            alpha: g.alpha.as_deref(),
            sixteen: g.sixteen,
        };
        out.push((i, stored_png(&pixels, *mode)));
    }
    Ok(out)
}

/// The warning for materials and heights that the maps of the object do not show.
fn unused_warning(maps: Maps, shapes: &[DecalShape]) -> Option<String> {
    // Each field once, whatever the number of shapes that set it.
    let mut set = FinishOverride::default();
    for s in shapes {
        set.merge(&FinishOverride {
            surface: s.surface,
            ..Default::default()
        });
    }
    let mut names: Vec<&str> = unused_fields(maps, &set).map(|(_, field)| field).collect();
    if maps == Maps::Color && shapes.iter().any(|s| s.height != 0.0) {
        names.push("height");
    }
    names_warning(maps, &names)
}

// ---------------------------------------------------------------- placement

/// Closest point to `p` on triangle `t`.
fn closest_on_triangle(p: Vec3, t: [Vec3; 3]) -> Vec3 {
    let [a, b, c] = t;
    let n = (b - a).cross(c - a);
    let l = n.length_squared();
    if l > 1e-20 {
        let q = p - n * ((p - a).dot(n) / l);
        let inside = [(a, b), (b, c), (c, a)]
            .iter()
            .all(|(s, e)| (*e - *s).cross(q - *s).dot(n) >= 0.0);
        if inside {
            return q;
        }
    }
    [(a, b), (b, c), (c, a)]
        .map(|(s, e)| {
            let d = e - s;
            s + d * ((p - s).dot(d) / d.length_squared().max(1e-20)).clamp(0.0, 1.0)
        })
        .into_iter()
        .min_by(|x, y| x.distance_squared(p).total_cmp(&y.distance_squared(p)))
        .unwrap()
}

/// Where the line through `p` along unit `n` crosses triangle `t`, as a distance from `p`.
fn line_hit(p: Vec3, n: Vec3, t: [Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
    let h = n.cross(e2);
    let det = e1.dot(h);
    if det.abs() < 1e-14 {
        return None;
    }
    let s = p - t[0];
    let u = s.dot(h) / det;
    let q = s.cross(e1);
    let v = n.dot(q) / det;
    (u >= -1e-5 && v >= -1e-5 && u + v <= 1.0 + 1e-5).then(|| e2.dot(q) / det)
}

struct Frame {
    /// Drawing space → world.
    to_world: Mat4,
    face: u32,
    /// How far the anchor was moved onto a plane of symmetry, in meters.
    moved: f32,
}

/// The surface of a node, where anchors are put.
struct Surface<'a> {
    o: &'a Object,
    node: NodeId,
    mesh: &'a Mesh,
    /// Local → world, for points and for normals.
    w: Mat4,
    nw: Mat4,
}

impl<'a> Surface<'a> {
    fn new(o: &'a Object, node: NodeId) -> ToolResult<Surface<'a>> {
        let w = o.world_matrix(node);
        Ok(Surface {
            o,
            node,
            mesh: o.require_mesh(node)?,
            w,
            nw: w.inverse().transpose(),
        })
    }

    /// The world direction of an anchor's vector.
    fn dir(&self, v: [f32; 3], space: ParamSpace, name: &str) -> ToolResult<Vec3> {
        let v = vec3(v, name)?;
        let v = match space {
            ParamSpace::World => v,
            ParamSpace::Local => self.w.transform_vector3(v),
        };
        v.try_normalize()
            .ok_or_else(|| ToolError::invalid(format!("{name} must not be zero")))
    }

    fn normal(&self, f: u32) -> Vec3 {
        self.nw
            .transform_vector3(self.mesh.face_normal(self.mesh.face(f).unwrap()))
            .normalize_or_zero()
    }

    /// The normal of `f`, which must have one.
    fn facing(&self, f: u32) -> ToolResult<Vec3> {
        self.normal(f)
            .try_normalize()
            .ok_or_else(|| ToolError::invalid(format!("face {f} is degenerate: pass normal")))
    }

    /// The point of the anchor in the world, and its face when it is the center of one.
    fn anchor(&self, a: &DecalAnchor) -> ToolResult<(Vec3, Option<u32>)> {
        match (a.point, a.face) {
            (None, Some(f)) => {
                let face = self
                    .mesh
                    .get_face(f)
                    .map_err(|e| with_node_context(e, self.o, self.node))?;
                let p = self.w.transform_point3(self.mesh.face_centroid(face));
                Ok((p, Some(f)))
            }
            (Some(p), None) => {
                let p = vec3(p, "point")?;
                let local = a.space == ParamSpace::Local;
                Ok((if local { self.w.transform_point3(p) } else { p }, None))
            }
            _ => Err(ToolError::invalid("at: give exactly one of point or face")),
        }
    }

    /// The point of the surface nearest to `p`, along `normal` when it is given, and its face.
    fn under(&self, p: Vec3, normal: Option<Vec3>) -> ToolResult<(Vec3, u32)> {
        let mut best: Option<(f32, Vec3, u32)> = None;
        for (f, face) in self.mesh.faces() {
            if normal.is_some_and(|n| self.normal(f).dot(n) <= 0.0) {
                continue;
            }
            let pts: Vec<Vec3> = self
                .mesh
                .face_points(face)
                .iter()
                .map(|q| self.w.transform_point3(*q))
                .collect();
            for t in fm_core::triangulate::triangulate(&pts) {
                let t = t.map(|i| pts[i]);
                let q = match normal {
                    Some(n) => match line_hit(p, n, t) {
                        Some(d) => p + n * d,
                        None => continue,
                    },
                    None => closest_on_triangle(p, t),
                };
                let d = q.distance(p);
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, q, f));
                }
            }
        }
        let (_, q, f) = best.ok_or_else(|| {
            ToolError::new(
                ErrorCode::GeometryError,
                format!(
                    "the line through the anchor along its normal misses node '{}'",
                    self.o.node_name(self.node)
                ),
            )
            .hint("check point and normal, or omit normal to use the nearest point of the surface")
        })?;
        Ok((q, f))
    }

    /// The frame of a drawing at `origin`, facing `n`.
    fn frame(&self, a: &DecalAnchor, origin: Vec3, n: Vec3, face: u32) -> ToolResult<Frame> {
        let up = match a.up {
            Some(u) => self.dir(u, a.space, "up")?,
            None if n.y.abs() > 0.999 => Vec3::new(0.0, 0.0, -n.y.signum()),
            None => Vec3::Y,
        };
        let v = (up - n * up.dot(n)).normalize_or_zero();
        if v == Vec3::ZERO {
            return Err(ToolError::invalid("up must not be parallel to the normal"));
        }
        let u = v.cross(n);
        Ok(Frame {
            to_world: Mat4::from_cols(
                u.extend(0.0),
                v.extend(0.0),
                n.extend(0.0),
                origin.extend(1.0),
            ),
            face,
            moved: 0.0,
        })
    }
}

/// Put the anchor on the surface of the node.
fn frame(o: &Object, node: NodeId, a: &DecalAnchor) -> ToolResult<Frame> {
    let s = Surface::new(o, node)?;
    let normal = a.normal.map(|n| s.dir(n, a.space, "normal")).transpose()?;
    let (origin, face) = match s.anchor(a)? {
        (p, Some(f)) => (p, f),
        (p, None) => s.under(p, normal)?,
    };
    let n = match normal {
        Some(n) => n,
        None => s.facing(face)?,
    };
    s.frame(a, origin, n, face)
}

/// The same for a drawing that is symmetric across the local plane of the node square to
/// `axis`: its origin is on the plane, and it faces along the plane.
fn frame_on_plane(
    o: &Object,
    node: NodeId,
    a: &DecalAnchor,
    axis: MirrorAxis,
) -> ToolResult<Frame> {
    let s = Surface::new(o, node)?;
    let normal = a.normal.map(|n| s.dir(n, a.space, "normal")).transpose()?;
    let across = s.nw.transform_vector3(axis.unit()).normalize_or_zero();
    let (p, face) = s.anchor(a)?;
    let moved = across.dot(p - s.w.transform_point3(Vec3::ZERO));
    let p = p - across * moved;
    let n = match (normal, face) {
        (Some(n), _) => n,
        (None, Some(f)) => s.facing(f)?,
        (None, None) => s.facing(s.under(p, None)?.1)?,
    };
    if n.dot(across).abs() > 10f32.to_radians().cos() {
        return Err(ToolError::invalid(
            "symmetric: the drawing faces along the axis of its plane of symmetry, which does not cross it",
        )
        .hint("pass a `normal` along the plane, choose another axis, or use `mirror` to draw on both sides"));
    }
    let n = (n - across * n.dot(across)).normalize();
    let (origin, face) = s.under(p, Some(n))?;
    Ok(Frame {
        moved: moved.abs(),
        ..s.frame(a, origin, n, face)?
    })
}

// ---------------------------------------------------------------- tools

fn round(v: f32, k: f64) -> f64 {
    (v as f64 * k).round() / k
}

/// Size of a decal: meters, and texels at the density of the faces it covers.
/// Returns the size of these texels in meters.
fn describe(o: &Object, d: &Decal, m: &mut Map<String, Value>) -> Option<f32> {
    let (lo, hi) = d.bounds();
    let size = hi - lo;
    m.insert(
        "size".into(),
        json!([round(size.x, 1e4), round(size.y, 1e4)]),
    );
    m.insert("shapes".into(), json!(d.shapes.len()));
    m.insert("mirrored".into(), json!(d.mirrored.is_some()));
    let mesh = &o.state.meshes[&d.mesh];
    let w = o.world_matrix(*o.mesh_users(d.mesh).first()?);
    let nrm = d.to_decal.inverse().transpose();
    let limit = d.max_angle.to_radians().cos();
    // Coarsest texel among the faces the drawing touches (by bounds).
    let (mut texel, mut faces, mut bare) = (0.0f32, 0usize, 0usize);
    for (_, f) in mesh.faces() {
        let (mut a, mut b) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for p in mesh.face_points(f) {
            let q = d.to_decal.transform_point3(p);
            (a, b) = (a.min(q), b.max(q));
        }
        if a.x > hi.x || b.x < lo.x || a.y > hi.y || b.y < lo.y || a.z > d.depth || b.z < -d.depth {
            continue;
        }
        let facing = nrm
            .transform_vector3(mesh.face_normal(f))
            .normalize_or_zero();
        if facing.z < limit {
            continue;
        }
        faces += 1;
        match fm_paint::texel_size(mesh, f, w, o.state.paint.resolution) {
            Some(t) => texel = texel.max(t),
            None => bare += 1,
        }
    }
    m.insert("faces_touched".into(), json!(faces));
    if bare > 0 {
        m.insert("faces_without_uvs".into(), json!(bare));
    }
    if texel <= 0.0 {
        return None;
    }
    let px = size / texel;
    m.insert("size_px".into(), json!([px.x.round(), px.y.round()]));
    Some(texel)
}

/// Width in texels of the thinnest of `shapes`.
fn thinnest<'a>(
    o: &Object,
    shapes: impl Iterator<Item = &'a DecalShape>,
    texel: f32,
) -> Option<f32> {
    shapes
        .filter_map(|s| match &s.geom {
            DecalGeom::Stroke { points } => {
                Some(points.iter().map(|p| p.z).fold(0.0, f32::max) * 2.0 / texel)
            }
            // An empty one is reported as such.
            g @ DecalGeom::Image { .. } => {
                let width = ImageField::of(o, g)?.thickness();
                (width > 0.0).then_some(width / texel)
            }
            g => {
                let (a, b) = g.bounds();
                Some((b - a).min_element() / texel)
            }
        })
        .reduce(f32::min)
}

/// Index, mode and size of shape `i` of a drawing, when it is an image.
fn describe_image(i: usize, s: &DecalShape) -> Option<Value> {
    let DecalGeom::Image { mode, size, .. } = s.geom else {
        return None;
    };
    Some(json!({
        "shape": i,
        "mode": match mode {
            ImageMode::Mask => "mask",
            ImageMode::Height => "height",
        },
        "size": [round(size.x, 1e4), round(size.y, 1e4)],
    }))
}

/// Percentage of an image that its shape covers. Only an empty image gives 0, and only a full
/// one 100.
fn covered_pct(image: &ImageField) -> f64 {
    match image.covered() {
        0.0 => 0.0,
        1.0 => 100.0,
        c => round(c * 100.0, 10.0).clamp(0.1, 99.9),
    }
}

/// Tell how much of each image of `d` is drawn. Returns warnings for the masks that are empty
/// or full. `from` gives the shape of the call that each one comes from.
fn describe_images(
    o: &Object,
    d: &Decal,
    from: &[usize],
    m: &mut Map<String, Value>,
) -> Vec<String> {
    let mut list = Vec::new();
    let mut warnings = Vec::new();
    for (k, s) in d.shapes.iter().enumerate() {
        let i = from[k];
        if from[..k].last() == Some(&i) {
            continue;
        }
        let (Some(mut entry), Some(image)) = (describe_image(i, s), ImageField::of(o, &s.geom))
        else {
            continue;
        };
        let covered = covered_pct(&image);
        entry["covered_pct"] = json!(covered);
        list.push(entry);
        let problem = match covered {
            _ if image.mode() == ImageMode::Height => continue,
            0.0 => "nothing of the image is inside the shape, so it draws nothing",
            100.0 => "the whole image is inside the shape, so it draws a plain rectangle",
            _ => continue,
        };
        warnings.push(format!(
            "shape {i}: {problem}: white, or the opaque part of an image with transparency, is the shape; `invert` swaps it with the rest"
        ));
    }
    if !list.is_empty() {
        m.insert("images".into(), json!(list));
    }
    warnings
}

/// The warning for two shapes whose heights add up where they cross, which is rarely meant.
fn sum_warning(o: &Object, d: &Decal, from: &[usize]) -> Option<String> {
    let (a, b) = fm_paint::accidental_sum(o, d)?;
    let shape = |i: usize| &d.shapes[i];
    let name = |i: usize| shape_name(d, from, i);
    Some(format!(
        "{} and {} overlap in part and have different heights ({} and {} m), which add up where they overlap: with the same `height` (and `clip`) they merge",
        name(a),
        name(b),
        shape(a).height,
        shape(b).height
    ))
}

/// The warning for shapes whose relief is lost in others of the same height, as a dome on a plate.
/// `from`: the shape of the call that each one comes from.
fn swallowed_warning(o: &Object, d: &Decal, from: &[usize]) -> Option<String> {
    let lost = fm_paint::swallowed(o, d);
    let is_lost = |i: usize| lost.iter().any(|(k, _)| *k == i);
    let mut said: Vec<(usize, usize)> = Vec::new();
    for &(i, over) in &lost {
        // `symmetric` makes two shapes of one: it only counts when both are lost.
        let mut all = (0..from.len()).filter(|k| from[*k] == from[i]);
        if all.all(is_lost) && !said.iter().any(|(k, _)| from[*k] == from[i]) {
            said.push((i, over));
        }
    }
    if said.is_empty() {
        return None;
    }
    // Another height for each, close to its own and on the same side of the surface, that no
    // shape has. Shapes of one height get the same one, so they still merge with one another.
    let mut other: Vec<(f32, f64)> = Vec::new();
    for &(i, _) in &said {
        let height = d.shapes[i].height;
        if other.iter().any(|(h, _)| *h == height) {
            continue;
        }
        // In the range that `height` takes.
        let step = if height.abs() > 0.5 { 0.99f64 } else { 1.01 };
        let steps = (1..).map(|k| height as f64 * step.powi(k));
        let mut steps = steps.map(|h| format!("{h:.3e}").parse::<f64>().unwrap_or(h));
        let taken = |h: f64| {
            d.shapes.iter().any(|s| s.height == h as f32) || other.iter().any(|(_, o)| *o == h)
        };
        // As many as can be taken, and one more.
        let free = steps
            .by_ref()
            .take(2 * d.shapes.len() + 1)
            .find(|h| !taken(*h))?;
        other.push((height, free));
    }
    const LISTED: usize = 4;
    let list = said.iter().take(LISTED);
    let list = list.map(|(i, over)| {
        let free = other.iter().find(|(h, _)| *h == d.shapes[*i].height);
        format!(
            "{}, covered by {} (try `height` {})",
            shape_name(d, from, *i),
            shape_name(d, from, *over),
            free.map_or(0.0, |(_, h)| *h)
        )
    });
    let mut list = list.collect::<Vec<_>>().join("; ");
    if said.len() > LISTED {
        list += &format!("; and {} more", said.len() - LISTED);
    }
    let any = |up: bool| other.iter().any(|(h, _)| (*h > 0.0) == up);
    let effect = match (any(true), any(false)) {
        (true, false) => "stands out on top",
        (false, _) => "cuts deeper",
        (true, true) => "stands out on top, or cuts deeper if it is engraved",
    };
    Some(format!(
        "some shapes add nothing to the relief: {list}. Shapes with the same `height` (and `clip`) merge, and the others reach as far there already. If they are there for their color or material, or if the flat look is wanted, nothing is wrong. With a slightly different `height`, a shape {effect}: different heights add up"
    ))
}

/// How a warning names shape `i` of a drawing.
fn shape_name(d: &Decal, from: &[usize], i: usize) -> String {
    match &d.shapes[i].id {
        Some(id) => format!("'{id}' (shape {})", from[i]),
        None => format!("shape {}", from[i]),
    }
}

/// What the shapes of a drawing set.
fn contents(d: &Decal) -> Vec<&'static str> {
    let any = |f: fn(&DecalShape) -> bool| d.shapes.iter().any(f);
    [
        ("color", any(|s| s.fill.is_some())),
        ("material", any(|s| !s.surface.is_empty())),
        ("relief", any(|s| s.height != 0.0)),
    ]
    .into_iter()
    .filter_map(|(name, has)| has.then_some(name))
    .collect()
}

fn paint_decal(ctx: &ToolContext, p: PaintDecalParams) -> ToolResult<ToolOutput> {
    validate_name("decal", &p.name)?;
    if p.symmetric.is_some() {
        if p.mirror.is_some() {
            return Err(ToolError::invalid(
                "give `mirror` or `symmetric`, not both: a symmetric drawing is on both sides already",
            ));
        }
        if let Some(i) = p.shapes.iter().position(|s| !s.flip) {
            return Err(ToolError::invalid(format!(
                "shape {i}: flip has no effect with `symmetric`, which has no mirrored copy: use `mirror`"
            )));
        }
    }
    let Shapes {
        mut shapes,
        mut from,
    } = build_shapes(&p.shapes, None)?;
    let depth = p.depth.map(|d| check_positive(d, "depth")).transpose()?;
    let max_angle = p.max_angle_deg.unwrap_or(80.0);
    if !(1.0..=90.0).contains(&max_angle) {
        return Err(ToolError::invalid("max_angle_deg must be between 1 and 90"));
    }
    let pictures = read_images(ctx, &p.shapes, &mut shapes)?;
    let ((name, out), version) = ctx.engine.mutate(ctx, &p.object, |o| {
        require_texture(o, "paint_decal")?;
        let id = o.resolve_node(p.node.as_deref())?;
        let fr = match p.symmetric {
            Some(axis) => frame_on_plane(o, id, &p.at, axis)?,
            None => frame(o, id, &p.at)?,
        };
        let mid = o.node(id).mesh.unwrap();
        let to_decal = fr.to_world.inverse() * o.world_matrix(id);
        if !to_decal.is_finite() || !to_decal.inverse().is_finite() {
            return Err(ToolError::new(
                ErrorCode::GeometryError,
                format!("node '{}' has a degenerate transform", o.node_name(id)),
            ));
        }
        let mirrored = p.mirror.map(|a| to_decal * a.across());
        let mut warnings = Vec::new();
        if let Some(a) = p.symmetric {
            let near = near_plane(&shapes);
            let image = shapes.iter().position(|s| matches!(s.geom, DecalGeom::Image { .. }));
            if let Some(i) = image.filter(|_| fr.moved > near) {
                return Err(ToolError::invalid(format!(
                    "shape {i}: an image is centered on the anchor, which is {} m from the plane of symmetry",
                    round(fr.moved, 1e4)
                ))
                .hint("put the anchor on the plane, or use `mirror` to draw the image on both sides"));
            }
            let line = Line::of(to_decal, a.across(), near).ok_or_else(|| {
                ToolError::new(
                    ErrorCode::GeometryError,
                    format!(
                        "symmetric: node '{}' is skewed by the uneven scale of a node above it, so its two halves are not mirror images",
                        o.node_name(id)
                    ),
                )
                .hint("use `mirror`, or give the nodes above an even scale")
            })?;
            Shapes { shapes, from } = complete(&p.shapes, &shapes, line)?;
            if fr.moved > near {
                warnings.push(format!(
                    "the anchor was {} m from the plane of symmetry and was moved onto it, with the drawing",
                    round(fr.moved, 1e4)
                ));
            }
        }
        let mut d = Decal {
            name: p.name.clone(),
            mesh: mid,
            to_decal,
            mirrored,
            depth: 0.0,
            max_angle,
            shapes,
        };
        let (lo, hi) = d.bounds();
        d.depth = depth.unwrap_or((hi - lo).max_element());
        let mut out = Map::new();
        out.insert("decal".into(), json!(d.name));
        out.insert("face".into(), json!(fr.face));
        if let Some(a) = p.symmetric {
            out.insert("symmetric".into(), json!(a));
        }
        let texel = describe(o, &d, &mut out);
        warnings.extend(unused_warning(o.state.paint.maps, &d.shapes));
        if out["faces_touched"] == json!(0) {
            warnings.push(
                "no face is under the drawing: check the anchor, `depth` and `max_angle_deg`"
                    .to_string(),
            );
        }
        if out.contains_key("faces_without_uvs") {
            warnings.push("some faces under the drawing have no UVs: unwrap again".to_string());
        }
        let decals = o.state.paint.decals.iter();
        let old = decals
            .clone()
            .position(|x| x.mesh == mid && x.name == p.name);
        out.insert("replaced".into(), json!(old.is_some()));
        if old.is_none() && decals.len() >= MAX_DECALS {
            return Err(ToolError::invalid(format!(
                "an object holds at most {MAX_DECALS} decals"
            ))
            .hint("draw several shapes in one decal, or remove some with remove_decal"));
        }
        // Nothing fails from here on, so no image is added in vain.
        for (i, png) in pictures {
            let key = o.add_image(png);
            for (s, _) in d.shapes.iter_mut().zip(&from).filter(|(_, f)| **f == i) {
                if let DecalGeom::Image { image, .. } = &mut s.geom {
                    *image = key;
                }
            }
        }
        warnings.extend(describe_images(o, &d, &from, &mut out));
        if o.state.paint.maps == Maps::Pbr {
            warnings.extend(sum_warning(o, &d, &from));
            warnings.extend(swallowed_warning(o, &d, &from));
        }
        let stale = match old {
            Some(_) => stale_images(o, mid, &p.name, Some(&d)),
            None => Vec::new(),
        };
        let decals = &mut o.state.paint.decals;
        match old {
            Some(i) => decals[i] = d.clone(),
            None => decals.push(d.clone()),
        }
        warnings.extend(hidden_warnings(o, id, &p, &d, stale));
        // Of this drawing only: an object can have many.
        let mut fine = fm_paint::relief_issues(o).fine;
        let users = o.mesh_users(mid);
        fine.retain(|f| {
            f.node == o.node_name(users[0]) && f.drawing.as_ref().is_some_and(|d| d.0 == p.name)
        });
        // A line whose relief is reported as too fine needs no second warning.
        let reported = |part| fine.iter().any(|f| f.drawing.as_ref().unwrap().1 == part);
        let others = d.shapes.iter().filter(|s| {
            let part = match &s.geom {
                DecalGeom::Stroke { .. } => DrawnPart::Line,
                DecalGeom::Ellipse { .. } => DrawnPart::Ellipse,
                DecalGeom::Image { mode, .. } if *mode == ImageMode::Mask => DrawnPart::Image,
                DecalGeom::Polygon { .. } | DecalGeom::Image { .. } => return true,
            };
            s.height == 0.0 || !reported(part)
        });
        let thin = texel.and_then(|t| thinnest(o, others, t));
        if let Some(t) = thin.filter(|t| *t < 2.0) {
            warnings.push(format!(
                "the thinnest shape is {t:.1} texels wide and will look blurred: raise this node's density with pack_uvs `weights`, or the resolution"
            ));
        }
        warnings.extend(fine_warnings(&fine));
        if !warnings.is_empty() {
            out.insert("warnings".into(), json!(warnings));
        }
        let shared: Vec<String> = users
            .into_iter()
            .filter(|&n| n != id)
            .map(|n| o.node_name(n).to_string())
            .collect();
        if !shared.is_empty() {
            out.insert("affected_instances".into(), json!(shared));
        }
        Ok((o.node_name(id).to_string(), out))
    })?;
    let mut m = resp(&p.object, Some(&name), version);
    m.extend(out);
    Ok(ToolOutput::json(Value::Object(m)))
}

/// The `images` that `mirror` or `join_nodes` made of the former drawing `name` of `node` stay as
/// they are when it is replaced or removed.
/// `when` they can be removed: "" for now.
fn stale_warning(
    o: &Object,
    node: NodeId,
    name: &str,
    images: &[String],
    when: &str,
) -> Option<String> {
    let call = json!({"object": o.name, "node": o.node_name(node), "name": images.first()?});
    Some(format!(
        "the mirror image of the former '{name}' is still there: '{}'. Remove it{when} if it is not wanted: remove_decal {call}",
        images.join("', '")
    ))
}

/// What to say when the drawing `d` was just put on faces that are baked under others, as those
/// of the first half are once a mesh is mirrored: it does not show, or only in part. With the
/// argument that makes it show, when there is one. `stale` are the images of the drawing that it
/// replaces: without them both halves would be blank, so they are to be drawn again.
fn hidden_warnings(
    o: &Object,
    node: NodeId,
    p: &PaintDecalParams,
    d: &Decal,
    stale: Vec<String>,
) -> Vec<String> {
    let covered = Covered::of(o, d.mesh).filter(|c| c.hides(&[d], &stale));
    let Some(covered) = covered else {
        return Vec::from_iter(stale_warning(o, node, &p.name, &stale, ""));
    };
    let shown = if covered.hides(&[d], &[]) {
        "does not show, or only in part"
    } else {
        "only shows by its former image"
    };
    let mut why = format!(
        "'{}' {shown}: it is on faces of node '{}' that share their texels with other faces, baked over them, where it is not drawn",
        p.name,
        o.node_name(node)
    );
    const AXES: [MirrorAxis; 3] = [MirrorAxis::X, MirrorAxis::Y, MirrorAxis::Z];
    let with_copy = |a: MirrorAxis| Decal {
        mirrored: Some(d.to_decal * a.across()),
        ..d.clone()
    };
    let image = |d: &Decal, a: MirrorAxis| Decal {
        to_decal: d.to_decal * a.across(),
        mirrored: d.mirrored.map(|m| m * a.across()),
        ..d.clone()
    };
    let shows = |d: &Decal, a: MirrorAxis| !covered.hides(&[d, &image(d, a)], &stale);
    let mirror = |a: MirrorAxis| {
        format!(
            ". A drawing made after `mirror` needs the argument too: draw it again with {}",
            json!({"mirror": a})
        )
    };
    let free = p.mirror.is_none() && p.symmetric.is_none();
    if let Some(a) = AXES
        .into_iter()
        .find(|a| free && !covered.hides(&[&with_copy(*a)], &stale))
    {
        let when = format!(", once '{}' is drawn again,", p.name);
        let stale = stale_warning(o, node, &p.name, &stale, &when);
        return std::iter::once(why + &mirror(a)).chain(stale).collect();
    }
    let mut second = AXES.into_iter().find(|a| shows(d, *a)).map(|a| (None, a));
    if free && second.is_none() {
        let pairs = AXES.into_iter().flat_map(|a| AXES.map(|b| (a, b)));
        let mut pairs = pairs.filter(|(a, b)| a != b);
        let found = pairs.find(|(a, b)| shows(&with_copy(*a), *b));
        second = found.map(|(a, b)| (Some(a), b));
    }
    let mut others = stale.clone();
    match second {
        Some((first, across)) => {
            let decals = &o.state.paint.decals;
            let there = |n: &str| decals.iter().any(|x| x.mesh == d.mesh && x.name == n);
            // One that is there holds the former drawing.
            let mut known = decals
                .iter()
                .filter(|x| x.mesh == d.mesh && is_image_name(&p.name, &x.name));
            let known = stale.first().or_else(|| known.next().map(|x| &x.name));
            let name = known
                .cloned()
                .unwrap_or_else(|| free_image_name(&p.name, there));
            others.retain(|n| *n != name);
            if let Some(a) = first {
                why += &mirror(a);
                why += ", and then";
            } else {
                why += ". Draw it";
            }
            why += &format!(
                " a second time, as '{name}', with the same arguments except {}",
                json!({"name": name, "at": mirrored_place(o, node, d, across)})
            );
            if known.is_some() {
                why += ": this replaces the former image";
            }
            let turned = d.to_decal.inverse() * MirrorAxis::X.across() * d.to_decal;
            if !is_symmetric(o, d, turned) {
                why +=
                    ". For a mirror image, all the x of its shapes are negated, and their angles";
            }
        }
        None => {
            why += ". Mirror the drawing onto these faces (`mirror`, or a second drawing), or give the faces their own texels with unwrap";
        }
    }
    if !others.is_empty() {
        why += &format!(
            ". The images of the former drawing are still there: draw them again too, at the mirrored places: '{}'",
            others.join("', '")
        );
    }
    vec![why]
}

/// The anchor, in the world, of the image of `d` across the local plane of its node square to
/// `axis`.
fn mirrored_place(o: &Object, node: NodeId, d: &Decal, axis: MirrorAxis) -> Value {
    // From the drawing to the world, through its image in the node.
    let m = o.world_matrix(node) * axis.across() * d.to_decal.inverse();
    let v = |v: Vec3| v.to_array().map(|x| round(x, 1e5) + 0.0);
    let (x, up) = (m.transform_vector3(Vec3::X), m.transform_vector3(Vec3::Y));
    // The mirrored axes are left-handed.
    let normal = up.cross(x).normalize_or_zero();
    json!({
        "point": v(m.transform_point3(Vec3::ZERO)), "normal": v(normal), "up": v(up.normalize_or_zero()),
    })
}

fn list_decals(ctx: &ToolContext, p: ListDecalsParams) -> ToolResult<ToolOutput> {
    ctx.engine.read(&p.object, |o| {
        let only = match &p.node {
            Some(n) => {
                let id = o.resolve_node(Some(n))?;
                o.require_mesh(id)?;
                o.node(id).mesh
            }
            None => None,
        };
        let list: Vec<Value> = o
            .state
            .paint
            .decals
            .iter()
            .filter(|d| only.is_none_or(|m| d.mesh == m))
            .map(|d| {
                let mut m = Map::new();
                m.insert("name".into(), json!(d.name));
                let nodes: Vec<&str> = o
                    .mesh_users(d.mesh)
                    .into_iter()
                    .map(|n| o.node_name(n))
                    .collect();
                m.insert("nodes".into(), json!(nodes));
                describe(o, d, &mut m);
                let symmetric: Vec<MirrorAxis> = [MirrorAxis::X, MirrorAxis::Y, MirrorAxis::Z]
                    .into_iter()
                    .filter(|a| is_symmetric(o, d, a.across()))
                    .collect();
                if !symmetric.is_empty() {
                    m.insert("symmetric".into(), json!(symmetric));
                }
                m.insert("has".into(), json!(contents(d)));
                let shapes = d.shapes.iter().enumerate();
                let images: Vec<Value> = shapes.filter_map(|(i, s)| describe_image(i, s)).collect();
                if !images.is_empty() {
                    m.insert("images".into(), json!(images));
                }
                Value::Object(m)
            })
            .collect();
        let mut m = resp(&o.name, p.node.as_deref(), o.version);
        m.insert("decals".into(), json!(list));
        Ok(ToolOutput::json(Value::Object(m)))
    })
}

fn remove_decal(ctx: &ToolContext, p: RemoveDecalParams) -> ToolResult<ToolOutput> {
    let ((name, stale), version) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        let mid = o.node(id).mesh;
        let stale =
            mid.and_then(|m| stale_warning(o, id, &p.name, &stale_images(o, m, &p.name, None), ""));
        let decals = &mut o.state.paint.decals;
        let before = decals.len();
        decals.retain(|d| !(Some(d.mesh) == mid && d.name == p.name));
        if decals.len() == before {
            return Err(ToolError::not_found(format!(
                "node '{}' has no decal '{}'",
                o.node_name(id),
                p.name
            ))
            .hint("call list_decals"));
        }
        Ok((o.node_name(id).to_string(), stale))
    })?;
    let mut m = resp(&p.object, Some(&name), version);
    m.insert("removed".into(), json!(p.name));
    if let Some(w) = stale {
        m.insert("warnings".into(), json!([w]));
    }
    Ok(ToolOutput::json(Value::Object(m)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_that_are_not_numbers_are_refused() {
        // JSON cannot carry them, but a tool call in Rust can.
        let shape = |height, bevel| -> ShapeParam {
            let s = json!({"ellipse": {"size": [1, 1]}, "fill": "#FF0000"});
            ShapeParam {
                height: Some(height),
                bevel: Some(bevel),
                ..serde_json::from_value(s).unwrap()
            }
        };
        assert!(build_shapes(&[shape(0.01, 0.01)], None).is_ok());
        for (h, b, field) in [
            (f32::NAN, 0.01, "height"),
            (0.01, f32::NAN, "bevel"),
            (0.01, f32::INFINITY, "bevel"),
        ] {
            let e = build_shapes(&[shape(h, b)], None).err().unwrap();
            assert_eq!(e.code, ErrorCode::InvalidArgument);
            assert!(e.message.contains(field), "{}", e.message);
        }
    }
}
