//! Paint tools (§10, §14.8): palette and texture modes, paint operations, baking.

use super::common::*;
use super::uv::AxisParam;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use glam::{Vec2, Vec3};
use mf_core::selector::Selector;
use mf_core::{ErrorCode, ToolError, ToolResult};
use mf_scene::paint::{PALETTE_MAX, PaintKind, PaintMode, PaintOp, PaintSpace, Rgba, Texture};
use mf_scene::{NodeId, Object};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const TEXTURE_HINT: &str = "call set_paint_mode with mode=\"texture\"";

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPaintModeParams {
    pub object: String,
    /// "palette" (flat colors per face, no UVs needed) or "texture" (needs UVs; enables gradients and noise).
    pub mode: PaintMode,
    /// Texture resolution: power of two, 64-4096 (default 512).
    #[serde(default)]
    pub resolution: Option<u32>,
    /// Border dilation when baking, in pixels (default 4).
    #[serde(default)]
    pub padding_px: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ObjectOnly {
    pub object: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPaletteColorParams {
    pub object: String,
    /// Entry to set (0-255); an index equal to the palette size appends. Default: the
    /// entry with this color, else a new one.
    #[serde(default)]
    pub index: Option<u16>,
    /// "#RRGGBB" or "#RRGGBBAA".
    pub color: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaintFacesParams {
    pub object: String,
    /// Node whose faces to paint (default: root).
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    /// "#RRGGBB" or "#RRGGBBAA" (or give palette_index).
    #[serde(default)]
    pub color: Option<String>,
    /// Existing palette entry (or give color).
    #[serde(default)]
    pub palette_index: Option<u16>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaintGroupParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Face group name (see set_group).
    pub group: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub palette_index: Option<u16>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaintGradientParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    /// Color at range start.
    pub from: String,
    /// Color at range end.
    pub to: String,
    /// "x", "y", "z" or a vector.
    pub axis: AxisParam,
    /// "world" (default) or "local" (the node's own axes).
    #[serde(default)]
    pub space: PaintSpace,
    /// [min, max] along the axis in meters; default: the extent of the selected faces.
    #[serde(default)]
    pub range: Option<[f32; 2]>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaintNoiseParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    /// Base color.
    pub base: String,
    /// Brightness variation, 0-1 (0.2 = +-20%).
    pub variation: f32,
    /// Feature size in meters.
    pub scale: f32,
    /// Noise seed (default 0).
    #[serde(default)]
    pub seed: u32,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClearPaintParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    /// Faces to clear (default: all faces of the node).
    #[serde(default)]
    pub selector: Option<Selector>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BakeParams {
    pub object: String,
    /// New texture resolution (power of two, 64-4096).
    #[serde(default)]
    pub resolution: Option<u32>,
    /// New border dilation in pixels.
    #[serde(default)]
    pub padding_px: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderTextureParams {
    pub object: String,
    /// Outline UV islands (texture mode, default true).
    #[serde(default = "yes")]
    pub show_islands: bool,
}

fn yes() -> bool {
    true
}

pub fn tools() -> Vec<ToolSpec> {
    use Scope::*;
    use ToolKind::*;
    vec![
        ToolSpec::new(
            "set_paint_mode",
            "paint",
            Mutate,
            Object,
            "Switch paint mode. \"palette\" (default): one flat color per face from a palette of up to 256 colors, no UVs needed. \
\"texture\": paint is baked into a texture through the UVs (every face needs UVs: MISSING_UVS lists nodes to unwrap) and \
paint_gradient / paint_noise become available; palette colors carry over. Back to palette, each face takes its color at its center. \
Example: set_paint_mode {\"object\":\"house\",\"mode\":\"texture\",\"resolution\":1024}",
            set_paint_mode,
        ),
        ToolSpec::new(
            "get_palette",
            "paint",
            Read,
            Object,
            "List the palette: index, color and number of faces using it (palette mode). Example: get_palette {\"object\":\"house\"}",
            get_palette,
        ),
        ToolSpec::new(
            "set_palette_color",
            "paint",
            Mutate,
            Object,
            "Set a palette entry; in palette mode every face using it changes color. Without index, returns the entry with that color \
or adds one (PALETTE_FULL past 256). Example: set_palette_color {\"object\":\"house\",\"index\":0,\"color\":\"#B03A2E\"}",
            set_palette_color,
        ),
        ToolSpec::new(
            "paint_faces",
            "paint",
            Mutate,
            Object,
            "Paint faces with a flat color (\"#RRGGBB\" / \"#RRGGBBAA\") or a palette_index. Paint lives on the mesh: instances share it, \
and faces later split by modeling keep it. Example: paint_faces {\"object\":\"house\",\"node\":\"house\",\"selector\":{\"group\":\"roof\"},\"color\":\"#8B3A3A\"}",
            paint_faces,
        ),
        ToolSpec::new(
            "paint_group",
            "paint",
            Mutate,
            Object,
            "Paint every face of a group. Example: paint_group {\"object\":\"house\",\"group\":\"roof\",\"color\":\"#8B3A3A\"}",
            paint_group,
        ),
        ToolSpec::new(
            "paint_gradient",
            "paint",
            Mutate,
            Object,
            "Texture mode: linear gradient over faces along an axis, from `from` at range[0] to `to` at range[1] (default range: the \
selection's extent along the axis). Example: paint_gradient {\"object\":\"house\",\"selector\":{\"group\":\"walls\"},\"from\":\"#5A4632\",\
\"to\":\"#D8C8A8\",\"axis\":\"y\"}",
            paint_gradient,
        ),
        ToolSpec::new(
            "paint_noise",
            "paint",
            Mutate,
            Object,
            "Texture mode: base color with 3D noise brightness variation (0-1) at a feature size `scale` in meters. \
Example: paint_noise {\"object\":\"rock\",\"selector\":{\"all\":true},\"base\":\"#7A7268\",\"variation\":0.25,\"scale\":0.3,\"seed\":4}",
            paint_noise,
        ),
        ToolSpec::new(
            "clear_paint",
            "paint",
            Mutate,
            Object,
            "Remove paint from faces (default: all faces of the node). Example: clear_paint {\"object\":\"house\",\"selector\":{\"group\":\"roof\"}}",
            clear_paint,
        ),
        ToolSpec::new(
            "bake_texture",
            "paint",
            Mutate,
            Object,
            "Texture mode: bake paint into the texture now (render and export bake automatically) and return it with stats. \
Optionally change resolution (64-4096, power of two) and padding_px (border dilation). Example: bake_texture {\"object\":\"house\",\"resolution\":1024}",
            bake_texture,
        ),
        ToolSpec::new(
            "render_texture",
            "paint",
            Read,
            Object,
            "Show the object's texture as exported: the palette swatches (palette mode) or the baked texture with UV islands outlined \
(texture mode). Example: render_texture {\"object\":\"house\"}",
            render_texture,
        ),
    ]
}

// ---------------------------------------------------------------- helpers

fn parse_color(s: &str, field: &str) -> ToolResult<Rgba> {
    Rgba::parse(s).ok_or_else(|| {
        ToolError::invalid(format!(
            "{field} '{s}' is not a color: use \"#RRGGBB\" or \"#RRGGBBAA\""
        ))
    })
}

fn check_resolution(r: u32) -> ToolResult<u32> {
    if !(64..=4096).contains(&r) || !r.is_power_of_two() {
        return Err(ToolError::invalid(format!(
            "resolution {r} must be a power of two between 64 and 4096"
        )));
    }
    Ok(r)
}

fn check_padding(p: u32) -> ToolResult<u32> {
    if p > 64 {
        return Err(ToolError::invalid("padding_px must be between 0 and 64"));
    }
    Ok(p)
}

fn require_texture(o: &Object, tool: &str) -> ToolResult<()> {
    if o.state.paint.mode != PaintMode::Texture {
        return Err(ToolError::new(
            ErrorCode::ModeUnsupported,
            format!(
                "{tool} needs texture paint mode; object '{}' is in palette mode",
                o.name
            ),
        )
        .hint(TEXTURE_HINT));
    }
    Ok(())
}

fn palette_full(o: &Object) -> ToolError {
    ToolError::new(
        ErrorCode::PaletteFull,
        format!(
            "the palette of object '{}' already has {PALETTE_MAX} colors",
            o.name
        ),
    )
    .hint("reuse an entry (get_palette, palette_index), change one with set_palette_color, or call set_paint_mode with mode=\"texture\"")
}

/// Drop texture-mode ops no face uses and renumber the rest (keeps `ops` small).
fn gc_ops(o: &mut Object) {
    if o.state.paint.mode != PaintMode::Texture {
        return;
    }
    let used: BTreeSet<u16> = o
        .state
        .meshes
        .values()
        .flat_map(|m| m.faces().filter_map(|(_, f)| f.paint).collect::<Vec<_>>())
        .collect();
    let n = o.state.paint.ops.len();
    if used.len() == n && used.iter().next_back().is_none_or(|&i| (i as usize) < n) {
        return;
    }
    let remap: BTreeMap<u16, u16> = used
        .iter()
        .filter(|&&i| (i as usize) < n)
        .enumerate()
        .map(|(new, &old)| (old, new as u16))
        .collect();
    let ops = std::mem::take(&mut o.state.paint.ops);
    o.state.paint.ops = remap.keys().map(|&old| ops[old as usize].clone()).collect();
    for mesh in o.state.meshes.values_mut() {
        if !mesh
            .faces()
            .any(|(_, f)| f.paint.is_some_and(|s| remap.get(&s) != Some(&s)))
        {
            continue;
        }
        let m = Arc::make_mut(mesh);
        for fid in m.face_ids() {
            let face = m.face_mut(fid).unwrap();
            face.paint = face.paint.and_then(|s| remap.get(&s).copied());
        }
    }
}

/// Add a texture-mode op and return its slot.
fn push_op(o: &mut Object, op: PaintOp) -> ToolResult<u16> {
    gc_ops(o);
    if o.state.paint.ops.len() >= u16::MAX as usize {
        return Err(ToolError::invalid(
            "too many distinct paint operations on this object",
        ));
    }
    o.state.paint.ops.push(op);
    Ok((o.state.paint.ops.len() - 1) as u16)
}

/// Set the paint slot of faces of a node's mesh. Returns other nodes sharing the mesh.
fn assign(o: &mut Object, node: NodeId, faces: &BTreeSet<u32>, slot: Option<u16>) -> Vec<String> {
    let m = o.mesh_mut(node);
    for &f in faces {
        if let Some(face) = m.face_mut(f) {
            face.paint = slot;
        }
    }
    gc_ops(o);
    let mid = o.node(node).mesh.unwrap();
    o.mesh_users(mid)
        .into_iter()
        .filter(|&n| n != node)
        .map(|n| o.node_name(n).to_string())
        .collect()
}

fn finish(
    object: &str,
    node: &str,
    version: u64,
    count: usize,
    instances: Vec<String>,
    extra: Value,
) -> ToolOutput {
    let mut m = resp(object, Some(node), version);
    m.insert("faces_painted".into(), json!(count));
    if let Value::Object(e) = extra {
        m.extend(e);
    }
    if !instances.is_empty() {
        m.insert("affected_instances".into(), json!(instances));
    }
    ToolOutput::json(Value::Object(m))
}

/// Paint faces with a flat color or palette entry, in either mode.
fn paint_flat(
    ctx: &ToolContext,
    object: &str,
    node: Option<&str>,
    selector: &Selector,
    color: Option<&str>,
    palette_index: Option<u16>,
) -> ToolResult<ToolOutput> {
    let parsed = match (color, palette_index) {
        (Some(c), None) => Some(parse_color(c, "color")?),
        (None, Some(_)) => None,
        _ => {
            return Err(ToolError::invalid(
                "give exactly one of color (\"#RRGGBB\") or palette_index",
            ));
        }
    };
    let ((count, name, instances, extra), version) = ctx.engine.mutate(ctx, object, |o| {
        let id = o.resolve_node(node)?;
        let faces = select(o, id, selector)?;
        let color = match (parsed, palette_index) {
            (Some(c), _) => c,
            (None, Some(i)) => *o.state.paint.palette.get(i as usize).ok_or_else(|| {
                ToolError::invalid(format!(
                    "palette_index {i} does not exist (the palette has {} colors)",
                    o.state.paint.palette.len()
                ))
                .hint("call get_palette")
            })?,
            _ => unreachable!(),
        };
        let (slot, extra) = match o.state.paint.mode {
            PaintMode::Palette => {
                let i = match palette_index {
                    Some(i) => i,
                    None => o
                        .state
                        .paint
                        .find_or_add(color)
                        .ok_or_else(|| palette_full(o))?,
                };
                (i, json!({ "color": color.hex(), "palette_index": i }))
            }
            PaintMode::Texture => (
                push_op(
                    o,
                    PaintOp {
                        node: Some(id),
                        kind: PaintKind::Fill { color },
                    },
                )?,
                json!({ "color": color.hex() }),
            ),
        };
        let inst = assign(o, id, &faces, Some(slot));
        Ok((faces.len(), o.node_name(id).to_string(), inst, extra))
    })?;
    Ok(finish(object, &name, version, count, instances, extra))
}

// ---------------------------------------------------------------- tools

fn set_paint_mode(ctx: &ToolContext, p: SetPaintModeParams) -> ToolResult<ToolOutput> {
    let res = p.resolution.map(check_resolution).transpose()?;
    let pad = p.padding_px.map(check_padding).transpose()?;
    let (out, version) = ctx.engine.mutate(ctx, &p.object, |o| {
        let from = o.state.paint.mode;
        let mut out = Map::new();
        match (from, p.mode) {
            (PaintMode::Palette, PaintMode::Texture) => {
                let meshes: Vec<_> = o.state.meshes.keys().copied().collect();
                let missing = mf_paint::missing_uvs(o, &meshes);
                if !missing.is_empty() {
                    return Err(ToolError::new(
                        ErrorCode::MissingUvs,
                        format!(
                            "texture mode needs UVs on every face; these nodes have faces without UVs: {}",
                            missing.join(", ")
                        ),
                    )
                    .hint(format!(
                        "call unwrap first, e.g. unwrap {{\"object\":\"{}\",\"method\":\"box\"}}",
                        o.name
                    )));
                }
                // Palette entry i becomes op i: face slots stay as they are.
                let ops = o
                    .state
                    .paint
                    .palette
                    .iter()
                    .map(|&c| PaintOp { node: None, kind: PaintKind::Fill { color: c } })
                    .collect();
                o.state.paint.ops = ops;
                o.state.paint.mode = PaintMode::Texture;
                gc_ops(o);
            }
            (PaintMode::Texture, PaintMode::Palette) => {
                let mut approximated = 0;
                let mut slots: BTreeMap<u32, BTreeMap<u32, Option<u16>>> = BTreeMap::new();
                let mut palette = o.state.paint.clone();
                for &mid in o.state.meshes.keys() {
                    let colors = mf_paint::face_colors(o, mid);
                    let mesh = &o.state.meshes[&mid];
                    let mut per = BTreeMap::new();
                    for (fid, face) in mesh.faces() {
                        let slot = match face.paint.and_then(|s| o.state.paint.ops.get(s as usize)) {
                            None => None,
                            Some(op) => {
                                if !matches!(op.kind, PaintKind::Fill { .. }) {
                                    approximated += 1;
                                }
                                Some(palette.find_or_add(colors[&fid]).ok_or_else(|| palette_full(o))?)
                            }
                        };
                        per.insert(fid, slot);
                    }
                    slots.insert(mid, per);
                }
                palette.ops.clear();
                palette.mode = PaintMode::Palette;
                o.state.paint = palette;
                for (mid, per) in slots {
                    let m = Arc::make_mut(o.state.meshes.get_mut(&mid).unwrap());
                    for (fid, slot) in per {
                        m.face_mut(fid).unwrap().paint = slot;
                    }
                }
                out.insert("approximated_faces".into(), json!(approximated));
                if approximated > 0 {
                    out.insert(
                        "note".into(),
                        json!("gradient and noise faces now have one flat color each (their center color)"),
                    );
                }
            }
            _ => {}
        }
        if let Some(r) = res {
            o.state.paint.resolution = r;
        }
        if let Some(pd) = pad {
            o.state.paint.padding = pd;
        }
        out.insert("mode".into(), json!(o.state.paint.mode));
        out.insert("previous_mode".into(), json!(from));
        out.insert("resolution".into(), json!(o.state.paint.resolution));
        out.insert("padding_px".into(), json!(o.state.paint.padding));
        out.insert("palette_colors".into(), json!(o.state.paint.palette.len()));
        Ok(out)
    })?;
    let mut m = resp(&p.object, None, version);
    m.extend(out);
    Ok(ToolOutput::json(Value::Object(m)))
}

fn get_palette(ctx: &ToolContext, p: ObjectOnly) -> ToolResult<ToolOutput> {
    ctx.engine.read(&p.object, |o| {
        let mut uses = vec![0usize; o.state.paint.palette.len()];
        if o.state.paint.mode == PaintMode::Palette {
            for m in o.state.meshes.values() {
                for (_, f) in m.faces() {
                    if let Some(u) = f.paint.and_then(|s| uses.get_mut(s as usize)) {
                        *u += 1;
                    }
                }
            }
        }
        let colors: Vec<Value> = o
            .state
            .paint
            .palette
            .iter()
            .enumerate()
            .map(|(i, c)| json!({ "index": i, "color": c.hex(), "faces": uses[i] }))
            .collect();
        let mut m = resp(&o.name, None, o.version);
        m.insert("mode".into(), json!(o.state.paint.mode));
        m.insert("colors".into(), json!(colors));
        m.insert("capacity".into(), json!(PALETTE_MAX));
        if o.state.paint.mode == PaintMode::Texture {
            m.insert(
                "note".into(),
                json!("texture mode: palette entries are shortcuts for paint_faces; changing one does not repaint faces"),
            );
        }
        Ok(ToolOutput::json(Value::Object(m)))
    })
}

fn set_palette_color(ctx: &ToolContext, p: SetPaletteColorParams) -> ToolResult<ToolOutput> {
    let color = parse_color(&p.color, "color")?;
    let (idx, version) = ctx.engine.mutate(ctx, &p.object, |o| {
        let pal = &mut o.state.paint.palette;
        match p.index {
            Some(i) if (i as usize) < pal.len() => {
                pal[i as usize] = color;
                Ok(i)
            }
            Some(i) if i as usize == pal.len() => {
                if pal.len() >= PALETTE_MAX {
                    return Err(palette_full(o));
                }
                pal.push(color);
                Ok(i)
            }
            Some(i) => Err(ToolError::invalid(format!(
                "index {i} is past the end of the palette ({} colors); use {} to append",
                pal.len(),
                pal.len()
            ))),
            None => o
                .state
                .paint
                .find_or_add(color)
                .ok_or_else(|| palette_full(o)),
        }
    })?;
    let mut m = resp(&p.object, None, version);
    m.insert("index".into(), json!(idx));
    m.insert("color".into(), json!(color.hex()));
    Ok(ToolOutput::json(Value::Object(m)))
}

fn paint_faces(ctx: &ToolContext, p: PaintFacesParams) -> ToolResult<ToolOutput> {
    paint_flat(
        ctx,
        &p.object,
        p.node.as_deref(),
        &p.selector,
        p.color.as_deref(),
        p.palette_index,
    )
}

fn paint_group(ctx: &ToolContext, p: PaintGroupParams) -> ToolResult<ToolOutput> {
    let sel = Selector::Group(p.group.clone());
    paint_flat(
        ctx,
        &p.object,
        p.node.as_deref(),
        &sel,
        p.color.as_deref(),
        p.palette_index,
    )
}

fn axis_vec(a: &AxisParam) -> ToolResult<Vec3> {
    let v = match a {
        AxisParam::Named(s) => match s.as_str() {
            "x" => Vec3::X,
            "y" => Vec3::Y,
            "z" => Vec3::Z,
            _ => {
                return Err(ToolError::invalid(format!(
                    "axis '{s}' must be \"x\", \"y\", \"z\" or [x,y,z]"
                )));
            }
        },
        AxisParam::Vector(v) => Vec3::from_array(*v),
    };
    if v.length_squared() < 1e-12 || !v.is_finite() {
        return Err(ToolError::invalid("axis must be a non-zero vector"));
    }
    Ok(v.normalize())
}

fn paint_gradient(ctx: &ToolContext, p: PaintGradientParams) -> ToolResult<ToolOutput> {
    let from = parse_color(&p.from, "from")?;
    let to = parse_color(&p.to, "to")?;
    let axis = axis_vec(&p.axis)?;
    let ((count, name, inst, range), version) = ctx.engine.mutate(ctx, &p.object, |o| {
        require_texture(o, "paint_gradient")?;
        let id = o.resolve_node(p.node.as_deref())?;
        let faces = select(o, id, &p.selector)?;
        let range = match p.range {
            Some(r) => r,
            None => {
                let mesh = o.require_mesh(id)?;
                let xf = match p.space {
                    PaintSpace::World => o.world_matrix(id),
                    PaintSpace::Local => glam::Mat4::IDENTITY,
                };
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for &f in &faces {
                    for &v in &mesh.face(f).unwrap().verts {
                        let x = xf.transform_point3(mesh.vertex(v).unwrap()).dot(axis);
                        lo = lo.min(x);
                        hi = hi.max(x);
                    }
                }
                [lo, hi]
            }
        };
        let slot = push_op(
            o,
            PaintOp {
                node: Some(id),
                kind: PaintKind::Gradient {
                    from,
                    to,
                    axis,
                    space: p.space,
                    range,
                },
            },
        )?;
        let inst = assign(o, id, &faces, Some(slot));
        Ok((faces.len(), o.node_name(id).to_string(), inst, range))
    })?;
    let r4 = |v: f32| (v as f64 * 1e4).round() / 1e4;
    Ok(finish(
        &p.object,
        &name,
        version,
        count,
        inst,
        json!({ "range": [r4(range[0]), r4(range[1])], "axis": mf_core::math::round_vec(axis) }),
    ))
}

fn paint_noise(ctx: &ToolContext, p: PaintNoiseParams) -> ToolResult<ToolOutput> {
    let base = parse_color(&p.base, "base")?;
    if !(0.0..=1.0).contains(&p.variation) {
        return Err(ToolError::invalid("variation must be between 0 and 1"));
    }
    if !(p.scale > 0.0 && p.scale.is_finite()) {
        return Err(ToolError::invalid(
            "scale must be a positive size in meters",
        ));
    }
    let ((count, name, inst), version) = ctx.engine.mutate(ctx, &p.object, |o| {
        require_texture(o, "paint_noise")?;
        let id = o.resolve_node(p.node.as_deref())?;
        let faces = select(o, id, &p.selector)?;
        let slot = push_op(
            o,
            PaintOp {
                node: Some(id),
                kind: PaintKind::Noise {
                    base,
                    variation: p.variation,
                    scale: p.scale,
                    seed: p.seed,
                },
            },
        )?;
        let inst = assign(o, id, &faces, Some(slot));
        Ok((faces.len(), o.node_name(id).to_string(), inst))
    })?;
    Ok(finish(&p.object, &name, version, count, inst, json!({})))
}

fn clear_paint(ctx: &ToolContext, p: ClearPaintParams) -> ToolResult<ToolOutput> {
    let sel = p.selector.clone().unwrap_or(Selector::All);
    let ((count, name, inst), version) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        let faces = select(o, id, &sel)?;
        let inst = assign(o, id, &faces, None);
        Ok((faces.len(), o.node_name(id).to_string(), inst))
    })?;
    let mut m = resp(&p.object, Some(&name), version);
    m.insert("faces_cleared".into(), json!(count));
    if !inst.is_empty() {
        m.insert("affected_instances".into(), json!(inst));
    }
    Ok(ToolOutput::json(Value::Object(m)))
}

fn bake_texture(ctx: &ToolContext, p: BakeParams) -> ToolResult<ToolOutput> {
    let res = p.resolution.map(check_resolution).transpose()?;
    let pad = p.padding_px.map(check_padding).transpose()?;
    let check = |o: &Object| -> ToolResult<()> {
        if o.state.paint.mode != PaintMode::Texture {
            return Err(ToolError::new(
                ErrorCode::ModeUnsupported,
                format!(
                    "object '{}' is in palette mode: its palette texture needs no baking",
                    o.name
                ),
            )
            .hint(format!(
                "{TEXTURE_HINT} to paint through UVs; render_texture shows the palette texture"
            )));
        }
        Ok(())
    };
    if res.is_some() || pad.is_some() {
        ctx.engine.mutate(ctx, &p.object, |o| {
            check(o)?;
            if let Some(r) = res {
                o.state.paint.resolution = r;
            }
            if let Some(pd) = pad {
                o.state.paint.padding = pd;
            }
            Ok(())
        })?;
    }
    let (tex, stats, version, padding) = ctx.engine.read(&p.object, |o| {
        check(o)?;
        let (t, s) = mf_paint::bake_with_stats(o);
        Ok((t, s, o.version, o.state.paint.padding))
    })?;
    let total = (tex.width * tex.height) as f64;
    let mut m = resp(&p.object, None, version);
    m.insert("resolution".into(), json!(tex.width));
    m.insert("padding_px".into(), json!(padding));
    m.insert("faces_baked".into(), json!(stats.faces_baked));
    m.insert("faces_without_uvs".into(), json!(stats.faces_without_uvs));
    m.insert(
        "coverage_pct".into(),
        json!((stats.texels_painted as f64 / total * 1000.0).round() / 10.0),
    );
    if stats.faces_without_uvs > 0 {
        m.insert(
            "hint".into(),
            json!("faces without UVs (often new faces from modeling) show unpainted: unwrap again"),
        );
    }
    let preview = preview_image(&tex, None);
    Ok(ToolOutput::json(Value::Object(m)).with_image(format!("{}-texture", p.object), preview))
}

fn render_texture(ctx: &ToolContext, p: RenderTextureParams) -> ToolResult<ToolOutput> {
    let (tex, mode, edges, version) = ctx.engine.read(&p.object, |o| {
        let mode = o.state.paint.mode;
        let tex = match mode {
            PaintMode::Palette => Arc::new(o.state.paint.palette_texture()),
            PaintMode::Texture => mf_paint::baked(o),
        };
        let edges = (mode == PaintMode::Texture && p.show_islands).then(|| island_edges(o));
        Ok((tex, mode, edges, o.version))
    })?;
    let png = preview_image(&tex, edges.as_ref());
    let mut m = resp(&p.object, None, version);
    m.insert("mode".into(), json!(mode));
    m.insert(
        "texture".into(),
        json!({ "width": tex.width, "height": tex.height }),
    );
    if mode == PaintMode::Palette {
        m.insert(
            "note".into(),
            json!("palette mode: 4x4 px swatches, entry i at column i%32, row i/32; the last cell is the unpainted color"),
        );
    }
    Ok(ToolOutput::json(Value::Object(m)).with_image(format!("{}-texture", p.object), png))
}

/// UV segments of every face edge: (a, b, is_island_border).
fn island_edges(o: &Object) -> Vec<(Vec2, Vec2, bool)> {
    let mut out = Vec::new();
    for mesh in o.state.meshes.values() {
        // A corner edge is a border when no other face shares it with the same UVs.
        let mut count: BTreeMap<(u32, u32, [u32; 4]), usize> = BTreeMap::new();
        let key = |a: u32, b: u32, ua: Vec2, ub: Vec2| {
            if a < b {
                (
                    a,
                    b,
                    [
                        ua.x.to_bits(),
                        ua.y.to_bits(),
                        ub.x.to_bits(),
                        ub.y.to_bits(),
                    ],
                )
            } else {
                (
                    b,
                    a,
                    [
                        ub.x.to_bits(),
                        ub.y.to_bits(),
                        ua.x.to_bits(),
                        ua.y.to_bits(),
                    ],
                )
            }
        };
        let mut segs = Vec::new();
        for (_, f) in mesh.faces() {
            let Some(uv) = &f.uvs else { continue };
            let n = f.verts.len();
            for i in 0..n {
                let j = (i + 1) % n;
                let k = key(f.verts[i], f.verts[j], uv[i], uv[j]);
                *count.entry(k).or_default() += 1;
                segs.push((k, uv[i], uv[j]));
            }
        }
        for (k, a, b) in segs {
            out.push((a, b, count[&k] < 2));
        }
    }
    out
}

/// A PNG preview of a texture, 256-1024 px on its long side (nearest upscaling, box
/// downscaling), optionally with UV edges drawn over it.
fn preview_image(t: &Texture, edges: Option<&Vec<(Vec2, Vec2, bool)>>) -> Vec<u8> {
    let long = t.width.max(t.height);
    let (num, den) = if long < 512 {
        (512 / long, 1)
    } else if long > 1024 {
        (1, long / 1024)
    } else {
        (1, 1)
    };
    let (w, h) = (t.width * num / den, t.height * num / den);
    let mut img = Texture {
        width: w,
        height: h,
        rgba: vec![[0; 4]; (w * h) as usize],
    };
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0u32; 4];
            let mut k = 0;
            for sy in 0..den {
                for sx in 0..den {
                    let (tx, ty) = ((x * den + sx) / num, (y * den + sy) / num);
                    let p = t.rgba[(ty * t.width + tx) as usize];
                    for (a, v) in acc.iter_mut().zip(p) {
                        *a += v as u32;
                    }
                    k += 1;
                }
            }
            img.rgba[(y * w + x) as usize] = std::array::from_fn(|c| (acc[c] / k) as u8);
        }
    }
    if let Some(edges) = edges {
        let size = Vec2::new(w as f32, h as f32);
        // Inner edges faint, island borders white over a dark halo.
        for pass in 0..3 {
            for &(a, b, border) in edges {
                let (color, width) = match (pass, border) {
                    (0, false) => ([0, 0, 0, 70], 0),
                    (1, true) => ([20, 20, 20, 255], 1),
                    (2, true) => ([255, 255, 255, 255], 0),
                    _ => continue,
                };
                line(&mut img, a * size, b * size, color, width);
            }
        }
    }
    mf_paint::encode_png(&img)
}

fn line(img: &mut Texture, a: Vec2, b: Vec2, c: [u8; 4], width: i32) {
    let steps = (b - a).abs().max_element().ceil().max(1.0) as i32;
    for s in 0..=steps {
        let p = a + (b - a) * (s as f32 / steps as f32);
        for dy in -width..=width {
            for dx in -width..=width {
                let (x, y) = (p.x as i32 + dx, p.y as i32 + dy);
                if x < 0 || y < 0 || x >= img.width as i32 || y >= img.height as i32 {
                    continue;
                }
                let px = &mut img.rgba[(y as u32 * img.width + x as u32) as usize];
                let al = c[3] as f32 / 255.0;
                for k in 0..3 {
                    px[k] = (px[k] as f32 * (1.0 - al) + c[k] as f32 * al).round() as u8;
                }
                px[3] = 255;
            }
        }
    }
}
