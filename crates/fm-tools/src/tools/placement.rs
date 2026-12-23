//! Parts on faces: face frames and `place_on_face`.

use super::common::*;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::math::{round_vec, round4};
use fm_core::ops::{self, Anchor, FaceFrame, Pattern};
use fm_core::primitives::{self, Roles};
use fm_core::shapes::{self, BoxShape};
use fm_core::{ErrorCode, Selector, ToolError, ToolResult};
use fm_scene::Object;
use glam::{Mat4, Vec2, Vec3};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Most faces a single call may place parts on, and most parts.
const MAX_FACES: usize = 256;
const MAX_PARTS: usize = 2048;

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PartShape {
    /// `size` [width along u, height along v, depth out of the face].
    Box,
    /// `radius`, `height` out of the face, `segments`.
    Cylinder,
    /// `radius` (base), `radius_top` (default 0), `height` out of the face.
    Cone,
    /// `radius`; the sphere rests on the face.
    Sphere,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AnchorParam {
    Center,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl From<AnchorParam> for Anchor {
    fn from(a: AnchorParam) -> Anchor {
        match a {
            AnchorParam::Center => Anchor::Center,
            AnchorParam::Top => Anchor::Top,
            AnchorParam::Bottom => Anchor::Bottom,
            AnchorParam::Left => Anchor::Left,
            AnchorParam::Right => Anchor::Right,
            AnchorParam::TopLeft => Anchor::TopLeft,
            AnchorParam::TopRight => Anchor::TopRight,
            AnchorParam::BottomLeft => Anchor::BottomLeft,
            AnchorParam::BottomRight => Anchor::BottomRight,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PatternName {
    /// One part (default).
    Single,
    /// One part in each corner of the face.
    Corners,
}

/// Several parts per face.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PatternParam {
    /// "single" or "corners".
    Named(PatternName),
    /// {"grid": [nu, nv]}: evenly spaced over the face.
    Grid { grid: [u32; 2] },
    /// {"row": n}: n parts along u, at the anchor's height.
    Row { row: u32 },
    /// {"column": n}: n parts along v, at the anchor's horizontal position.
    Column { column: u32 },
    /// {"perimeter": spacing}: rivets along the face's outline, about `spacing` meters apart.
    Perimeter { perimeter: f32 },
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlaceParams {
    pub object: String,
    /// Node owning the faces (default: root).
    #[serde(default)]
    pub node: Option<String>,
    /// Faces to place parts on (each selected face gets the pattern).
    pub faces: Selector,
    pub shape: PartShape,
    /// Box size [width along u, height along v, depth out of the face] in meters.
    #[serde(default)]
    pub size: Option<[f32; 3]>,
    /// Radius of cylinders, cones and spheres.
    #[serde(default)]
    pub radius: Option<f32>,
    /// Top radius of cones (default 0 = pointed).
    #[serde(default)]
    pub radius_top: Option<f32>,
    /// Height out of the face for cylinders and cones.
    #[serde(default)]
    pub height: Option<f32>,
    /// Sides of cylinders and cones (default 16; 6 gives a hexagonal prism) and of spheres (default 12).
    #[serde(default)]
    pub segments: Option<u32>,
    /// Chamfer of box and cylinder edges (meters).
    #[serde(default)]
    pub bevel: Option<f32>,
    /// Where on the face (default center). Anchors keep the whole part inside the face, `margin` from its border.
    #[serde(default)]
    pub anchor: Option<AnchorParam>,
    /// Extra offset [u, v] in meters from the anchor (u = right, v = up, as when looking at the face).
    #[serde(default)]
    pub at: Option<[f32; 2]>,
    /// Free space between the parts and the face's border (meters, default 0).
    #[serde(default)]
    pub margin: Option<f32>,
    /// "single" (default), "corners", {"grid":[nu,nv]}, {"row":n}, {"column":n} or {"perimeter":spacing}.
    #[serde(default)]
    pub pattern: Option<PatternParam>,
    /// Rotation of the part around the face normal (degrees, counter-clockwise).
    #[serde(default)]
    pub spin_deg: Option<f32>,
    /// How far the part sinks into the face so its base never shares the face's plane (default 1 mm, at most a quarter of its depth).
    #[serde(default)]
    pub sink: Option<f32>,
    /// Node receiving the parts (default: `node`). Created under `parent` if missing.
    #[serde(default)]
    pub target_node: Option<String>,
    /// Parent for a new target_node (default: `node`).
    #[serde(default)]
    pub parent: Option<String>,
    /// Add the parts' faces to this group (paint them with paint_group).
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Faces to describe (at most 64).
    pub faces: Selector,
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "face_frame",
            "placement",
            Read,
            Object,
            "Describe faces in their own frame, in world space: origin (center of the face), n (out of the face), v (up on the face: world +Y \
projected on it; -Z for top faces, +Z for bottom faces, like the orthographic views), u = right, and size [along u, along v]. \
place_on_face positions are in this frame. Example: face_frame {\"object\":\"house\",\"node\":\"walls\",\"faces\":{\"normal\":{\"direction\":[1,0,0]}}}",
            face_frame,
        ),
        ToolSpec::new(
            "place_on_face",
            "placement",
            Mutate,
            Object,
            concat!(
                "Put parts (box, cylinder, cone, sphere) on faces, oriented by each face's frame (see face_frame): \
knobs on drawers, studs or screws in the corners of a panel, a row of windows, buttons on a device, feet under furniture, \
a raised panel or a handle centered on a door. \
Position with `anchor` (center, top, bottom, left, right, top_left, ...; parts stay `margin` inside the face) plus `at` [u, v], \
or repeat with `pattern` (corners, grid, row, column, perimeter). Parts sink 1 mm into the face (no z-fighting). \
Each selected face gets the pattern. Returns faces_created and the world position of each part. ",
                " Example: place_on_face {\"object\":\"cabinet\",\"node\":\"doors\",\"faces\":{\"normal\":{\"direction\":[0,0,1]}},\"shape\":\"cylinder\",\"radius\":0.015,\"height\":0.02,\"segments\":6,\"bevel\":0.003,\"pattern\":\"corners\",\"margin\":0.02,\"target_node\":\"screws\",\"group\":\"metal\"}"
            ),
            place_on_face,
        ),
    ]
}

fn frame_json(f: &FaceFrame) -> Value {
    json!({
        "face": f.face,
        "origin": round_vec(f.origin),
        "n": round_vec(f.n),
        "u": round_vec(f.u),
        "v": round_vec(f.v),
        "size": [round4(f.size.x), round4(f.size.y)],
        "corners": f.corners.len(),
    })
}

fn frames_of(
    o: &Object,
    node: fm_scene::NodeId,
    faces: &Selector,
    cap: usize,
) -> ToolResult<Vec<FaceFrame>> {
    let sel = select(o, node, faces)?;
    if sel.len() > cap {
        return Err(ToolError::invalid(format!(
            "the selector matched {} faces; at most {cap} per call",
            sel.len()
        ))
        .hint("narrow the selector (group, normal, position)"));
    }
    let mesh = o.require_mesh(node)?;
    let world = o.world_matrix(node);
    sel.into_iter()
        .map(|f| ops::face_frame(mesh, f, world).map_err(|e| with_node_context(e, o, node)))
        .collect()
}

fn face_frame(ctx: &ToolContext, p: FrameParams) -> ToolResult<ToolOutput> {
    let (frames, v, node) = ctx.engine.read(&p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        Ok((
            frames_of(o, id, &p.faces, 64)?,
            o.version,
            o.node_name(id).to_string(),
        ))
    })?;
    let mut m = resp(&p.object, Some(&node), v);
    m.insert("space".into(), json!("world"));
    m.insert(
        "frames".into(),
        json!(frames.iter().map(frame_json).collect::<Vec<_>>()),
    );
    Ok(ToolOutput::json(Value::Object(m)))
}

/// A part's geometry builder in its own space (X = u, Y = v, Z = out of the face,
/// base at z = 0), its half extent in (u, v), and its depth.
struct Part {
    half: Vec2,
    depth: f32,
    build: Box<dyn Fn(&mut fm_core::Mesh, Mat4) -> ToolResult<Roles>>,
}

fn need(v: Option<f32>, name: &str, shape: &str) -> ToolResult<f32> {
    let v = v.ok_or_else(|| ToolError::invalid(format!("shape {shape} needs `{name}`")))?;
    if !(v.is_finite() && v > 0.0) {
        return Err(ToolError::invalid(format!(
            "{name} must be a positive number"
        )));
    }
    Ok(v)
}

/// Rotation taking the primitives' local Y axis onto the face normal (Z).
fn y_to_z() -> Mat4 {
    Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
}

fn part_of(p: &PlaceParams) -> ToolResult<Part> {
    let spin = p.spin_deg.unwrap_or(0.0).to_radians();
    let (s, c) = (spin.sin().abs(), spin.cos().abs());
    let bevel = p.bevel.unwrap_or(0.0);
    Ok(match p.shape {
        PartShape::Box => {
            let size = p.size.ok_or_else(|| {
                ToolError::invalid("shape box needs `size` [width, height, depth]")
            })?;
            let [w, h, d] = size;
            let shape = BoxShape {
                bevel,
                ..Default::default()
            };
            Part {
                half: Vec2::new(c * w + s * h, s * w + c * h) * 0.5,
                depth: d,
                build: Box::new(move |m, xf| {
                    shapes::create_box_shaped(
                        m,
                        xf * Mat4::from_translation(Vec3::Z * d * 0.5),
                        size,
                        [1, 1, 1],
                        shape,
                    )
                }),
            }
        }
        PartShape::Cylinder => {
            let r = need(p.radius, "radius", "cylinder")?;
            let h = need(p.height, "height", "cylinder")?;
            let seg = p.segments.unwrap_or(16);
            Part {
                half: Vec2::splat(r),
                depth: h,
                build: Box::new(move |m, xf| {
                    shapes::create_cylinder_beveled(
                        m,
                        xf * Mat4::from_translation(Vec3::Z * h * 0.5) * y_to_z(),
                        r,
                        h,
                        seg,
                        true,
                        bevel,
                        1,
                    )
                }),
            }
        }
        PartShape::Cone => {
            let r = need(p.radius, "radius", "cone")?;
            let h = need(p.height, "height", "cone")?;
            let rt = p.radius_top.unwrap_or(0.0);
            let seg = p.segments.unwrap_or(16);
            Part {
                half: Vec2::splat(r.max(rt)),
                depth: h,
                build: Box::new(move |m, xf| {
                    primitives::create_cone(
                        m,
                        xf * Mat4::from_translation(Vec3::Z * h * 0.5) * y_to_z(),
                        r,
                        rt,
                        h,
                        seg,
                    )
                }),
            }
        }
        PartShape::Sphere => {
            let r = need(p.radius, "radius", "sphere")?;
            let seg = p.segments.unwrap_or(12);
            Part {
                half: Vec2::splat(r),
                depth: 2.0 * r,
                build: Box::new(move |m, xf| {
                    primitives::create_sphere(
                        m,
                        xf * Mat4::from_translation(Vec3::Z * r) * y_to_z(),
                        r,
                        seg,
                        (seg / 2).max(2),
                    )
                }),
            }
        }
    })
}

fn pattern_of(p: &Option<PatternParam>) -> Pattern {
    match p {
        None | Some(PatternParam::Named(PatternName::Single)) => Pattern::Single,
        Some(PatternParam::Named(PatternName::Corners)) => Pattern::Corners,
        Some(PatternParam::Grid { grid }) => Pattern::Grid(grid[0], grid[1]),
        Some(PatternParam::Row { row }) => Pattern::Row(*row),
        Some(PatternParam::Column { column }) => Pattern::Column(*column),
        Some(PatternParam::Perimeter { perimeter }) => Pattern::Perimeter(*perimeter),
    }
}

fn place_on_face(ctx: &ToolContext, p: PlaceParams) -> ToolResult<ToolOutput> {
    if let Some(g) = &p.group {
        fm_scene::validate_name("group", g)?;
    }
    let part = part_of(&p)?;
    let margin = p.margin.unwrap_or(0.0);
    if !(margin.is_finite() && margin >= 0.0) {
        return Err(ToolError::invalid("margin must be a non-negative number"));
    }
    let sink = match p.sink {
        Some(s) if !(s.is_finite() && s >= 0.0) => {
            return Err(ToolError::invalid("sink must be a non-negative number"));
        }
        Some(s) => s,
        None => (0.001f32).min(part.depth * 0.25),
    };
    let at = Vec2::from(p.at.unwrap_or([0.0, 0.0]));
    let anchor: Anchor = p.anchor.map(Into::into).unwrap_or_default();
    let pattern = pattern_of(&p.pattern);
    let spin = p.spin_deg.unwrap_or(0.0);

    type Out = (
        Vec<Value>,
        Vec<u32>,
        String,
        bool,
        (usize, Vec<u32>),
        fm_core::OpReport,
    );
    let ((placements, created, target, target_created, (outside, oversized), rep), version): (
        Out,
        u64,
    ) = ctx.engine.mutate(ctx, &p.object, |o: &mut Object| {
        let src = o.resolve_node(p.node.as_deref())?;
        let frames = frames_of(o, src, &p.faces, MAX_FACES)?;
        // Points first (all-or-nothing).
        let mut plan: Vec<(FaceFrame, Vec<Vec2>)> = Vec::new();
        let mut total = 0;
        let mut outside = 0;
        let mut oversized = Vec::new();
        for fr in frames {
            if (part.half * 2.0).cmpgt(fr.size + Vec2::splat(1e-6)).any() {
                oversized.push(fr.face);
            }
            let pts = ops::pattern_points(&fr, pattern, anchor, at, margin, part.half)
                .map_err(|e| with_node_context(e, o, src))?;
            outside += pts
                .iter()
                .filter(|q| !ops::frame::point_in_polygon(**q, &fr.corners))
                .count();
            total += pts.len();
            plan.push((fr, pts));
        }
        if total > MAX_PARTS {
            return Err(ToolError::invalid(format!(
                "this would place {total} parts; at most {MAX_PARTS} per call"
            )));
        }
        let target_name = p.target_node.as_deref().or(p.node.as_deref());
        let parent = p
            .parent
            .clone()
            .unwrap_or_else(|| o.node_name(src).to_string());
        let (tid, tcreated) = node_or_create(o, target_name, Some(&parent))?;
        let inv = o.world_matrix(tid).inverse();
        let tname = o.node_name(tid).to_string();
        let mesh = o.mesh_mut(tid);
        mesh.begin_op();
        let mut created = Vec::new();
        let mut placements = Vec::new();
        for (fr, pts) in &plan {
            let mut world_pts = Vec::new();
            for q in pts {
                let xf_world = fr.placement(*q, -sink, spin);
                let roles = (part.build)(mesh, inv * xf_world).map_err(|mut e| {
                    if e.code == ErrorCode::InvalidArgument || e.code == ErrorCode::GeometryError {
                        e.message = format!("part on face {}: {}", fr.face, e.message);
                    }
                    e
                })?;
                created.extend(roles.values().flatten().copied());
                world_pts.push(round_vec(fr.point(*q)));
            }
            placements.push(json!({ "face": fr.face, "points": world_pts }));
        }
        if let Some(g) = &p.group {
            mesh.add_to_group(g, created.iter().copied());
        }
        let rep = mesh.end_op();
        Ok((
            placements,
            created,
            tname,
            tcreated,
            (outside, oversized),
            rep,
        ))
    })?;
    let mut m: Map<String, Value> = resp(&p.object, Some(&target), version);
    m.insert(
        "parts".into(),
        json!(
            placements
                .iter()
                .map(|x| x["points"].as_array().map_or(0, |a| a.len()))
                .sum::<usize>()
        ),
    );
    m.insert("placements".into(), json!(placements));
    m.insert("faces_created".into(), ids(created.iter().copied()));
    m.insert(
        "vertices_created".into(),
        ids(rep.vertices_created.iter().copied()),
    );
    if target_created {
        m.insert("node_created".into(), json!(true));
    }
    let mut warnings = Vec::new();
    if outside > 0 {
        warnings.push(format!(
            "{outside} part(s) are centered outside their face's outline (non-rectangular face or large `at`)"
        ));
    }
    if !oversized.is_empty() {
        warnings.push(format!(
            "the part is larger than face(s) {} and overhangs them",
            fm_core::format_ids(oversized.iter().copied())
        ));
    }
    if !warnings.is_empty() {
        m.insert("warnings".into(), json!(warnings));
    }
    Ok(ToolOutput::json(Value::Object(m)))
}
