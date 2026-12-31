//! Paint tools (§10, §14.8): palette and texture modes, paint operations, baking.

use super::common::*;
use super::finish::{
    SetFinishParams, SurfaceParam, digits4, entry_surface, fine_warnings, finish_json,
    has_material, material_json, names_warning, opt_color, override_json, palette_material, r3,
    share_resolution, shield_material, unused_fields, unused_warning,
};
use super::scale_advice::scale_warning;
use super::uv::AxisParam;
use crate::context::ToolContext;
use crate::output::ToolOutput;
use crate::registry::{Scope, ToolKind, ToolSpec};
use fm_core::selector::Selector;
use fm_core::{ErrorCode, ToolError, ToolResult};
use fm_paint::Channel;
use fm_scene::paint::{
    Finish, FinishOverride, MapSet, Maps, PALETTE_MAX, PaintData, PaintKind, PaintMode, PaintOp,
    PaintSpace, PatternKind, Rgba, SurfaceFinish, SurfaceOverride, Texture,
};
use fm_scene::{NodeId, Object};
use glam::{Vec2, Vec3};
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
    /// "palette" (flat colors per face, no UVs needed) or "texture" (needs UVs; enables gradients, noise, ramps, patterns, materials and finishes).
    pub mode: PaintMode,
    /// "color" (default): one color texture on a matte material, with edges and shadows painted into it. "pbr": real materials (metal, roughness, emitted light, relief), lit by the renderer. Left out: unchanged. Switching maps alone loses no setting.
    #[serde(default)]
    pub maps: Option<Maps>,
    /// Texture resolution: power of two, 64-4096 (default 512). With maps="pbr", 4096 takes
    /// 1.2-1.4 GB of memory while baking.
    #[serde(default)]
    pub resolution: Option<u32>,
    /// Border painted around the UV islands, in pixels (0-64, default 4). With maps="pbr" the
    /// default follows the resolution: 4 up to 1024, 8 at 2048, 16 at 4096. It is set when the
    /// resolution changes or pbr is turned on; a value you gave stays, unless it is 4 or the
    /// default of the resolution before.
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
    /// entry with this color (and exactly this material when one is given), else a new one.
    #[serde(default)]
    pub index: Option<u16>,
    /// "#RRGGBB" or "#RRGGBBAA".
    pub color: String,
    /// 0 = not a metal (default), 1 = bare metal. Needs maps="pbr" (set_paint_mode).
    #[serde(default)]
    pub metallic: Option<f32>,
    /// 0 = mirror, 1 = matte (default). Needs maps="pbr".
    #[serde(default)]
    pub roughness: Option<f32>,
    /// Color of the light the surface gives off (default "#000000": none). Needs maps="pbr".
    #[serde(default)]
    pub emissive: Option<String>,
    /// Multiplier of emissive, 0-100 (default 1). Needs maps="pbr".
    #[serde(default)]
    pub emissive_strength: Option<f32>,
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
    /// Existing palette entry, with its color and material (or give color).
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
pub struct PaintRampParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    /// 2-8 colors, from the noise's low values to its high values.
    pub colors: Vec<String>,
    /// Feature size in meters.
    pub scale: f32,
    /// Feature size multiplier per axis [x, y, z] (e.g. [4, 1, 1] for grain along x; default [1, 1, 1]).
    #[serde(default)]
    pub stretch: Option<[f32; 3]>,
    /// Domain warp, 0-1 (organic swirls; default 0).
    #[serde(default)]
    pub warp: Option<f32>,
    #[serde(default)]
    pub seed: u32,
    /// "local" (default: the node's axes, the pattern follows the part) or "world".
    #[serde(default = "local_space")]
    pub space: PaintSpace,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaintPatternParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    /// "bricks", "tiles", "planks" or "cells" (Voronoi stones / scales).
    pub pattern: PatternKind,
    /// Cell size [length along `axis`, height] in meters (cells: spacing = size[0]).
    pub size: [f32; 2],
    /// 1-8 colors; each cell picks one along this ramp.
    pub colors: Vec<String>,
    /// Joint width in meters (default 0.02).
    #[serde(default)]
    pub gap: Option<f32>,
    /// Joint color (default: the first color, darkened).
    #[serde(default)]
    pub gap_color: Option<String>,
    /// Variation inside each cell, 0-1 (wood grain, speckles; default 0.15).
    #[serde(default)]
    pub grain: Option<f32>,
    /// Row offset as a fraction of the cell length (bricks default 0.5, tiles 0; planks are staggered randomly).
    #[serde(default)]
    pub offset: Option<f32>,
    /// Direction the cells are long along: "x", "y", "z" or a vector (default "x").
    #[serde(default)]
    pub axis: Option<AxisParam>,
    #[serde(default)]
    pub seed: u32,
    /// "local" (default) or "world" (lines up across several nodes).
    #[serde(default = "local_space")]
    pub space: PaintSpace,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PaintMaterialParams {
    pub object: String,
    #[serde(default)]
    pub node: Option<String>,
    pub selector: Selector,
    /// wood_planks, stone_bricks, rough_stone, roof_tiles, painted_metal, fabric; made for maps="pbr": bare_metal, worn_metal, varnished_wood, plastic.
    pub preset: String,
    /// Main color; the preset derives its shades from it (default: the preset's own).
    #[serde(default)]
    pub base: Option<String>,
    /// Multiplier of every length in the preset (planks, bricks, edge width, AO radius, relief, rounding; default 1).
    #[serde(default)]
    pub scale: Option<f32>,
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
    /// New texture resolution (power of two, 64-4096). With maps="pbr", 4096 takes 1.2-1.4 GB
    /// of memory while baking.
    #[serde(default)]
    pub resolution: Option<u32>,
    /// New border around the UV islands, in pixels. Left out: unchanged, but with maps="pbr" a
    /// default one follows a new resolution (4 up to 1024, 8 at 2048, 16 at 4096).
    #[serde(default)]
    pub padding_px: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderTextureParams {
    pub object: String,
    /// "color" (default: the texture as exported). With maps="pbr": "roughness", "metallic", "emissive", and in texture mode "occlusion", "normal" (the normal map, green up: relief and rounded edges) and "height" (grey 128 = the surface, lighter stands out, darker is engraved, scaled to the largest, which the response gives as `max_height` in world meters). In texture mode: the masks "edges" (lighter = highlight, or wear with maps="pbr"; darker = crease) and "ao".
    #[serde(default)]
    pub channel: Channel,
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
paint_gradient, paint_noise, paint_ramp, paint_pattern, paint_material, paint_decal and set_finish become available; palette colors and their materials carry over. Back to palette, each face takes its color at its center and, with maps \"pbr\", its material (PALETTE_FULL past 256 different entries). Converting with maps \"color\" does not keep materials: set maps \"pbr\" in the same call to keep them. \
In either mode, `maps` chooses what the object is made of: \"color\" (default) for one hand-painted texture, \"pbr\" for materials with metal, roughness and emitted light. \
Settings the current maps do not use are kept, and reported in `warnings` when you set them. \
Example: set_paint_mode {\"object\":\"house\",\"mode\":\"texture\",\"resolution\":1024,\"maps\":\"pbr\"}",
            set_paint_mode,
        ),
        ToolSpec::new(
            "get_palette",
            "paint",
            Read,
            Object,
            "List the palette: index, color, material if it has one, and number of faces using it (palette mode). Example: get_palette {\"object\":\"house\"}",
            get_palette,
        ),
        ToolSpec::new(
            "set_palette_color",
            "paint",
            Mutate,
            Object,
            "Set a palette entry, a color with an optional material (metallic, roughness, emissive); in palette mode every face using it changes. \
With index, the material values you leave out stay as they are. Without index, returns the entry with that color (and that material, if you give one) \
or adds one (PALETTE_FULL past 256). paint_faces with a color uses the first entry of that color: pass palette_index to choose between materials. \
Example: set_palette_color {\"object\":\"house\",\"index\":0,\"color\":\"#B03A2E\",\"metallic\":1,\"roughness\":0.35}",
            set_palette_color,
        ),
        ToolSpec::new(
            "paint_faces",
            "paint",
            Mutate,
            Object,
            "Paint faces with a flat color (\"#RRGGBB\" / \"#RRGGBBAA\") or a palette_index. \
Texture mode: a color keeps the faces' finish and material (red paint on metal gives red metal; with maps \"pbr\" the response then says kept_material), a palette_index brings its own material. Paint lives on the mesh: instances share it, \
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
            "paint_ramp",
            "paint",
            Mutate,
            Object,
            "Texture mode: organic noise mapped through 2-8 colors (dark to light), feature size `scale` in meters; `stretch` \
elongates it per axis, `warp` swirls it. Use hue-shifted colors (cool darks, warm lights) for a hand-painted look. \
Example: paint_ramp {\"object\":\"rock\",\"selector\":{\"all\":true},\"colors\":[\"#4A4A5A\",\"#7A7268\",\"#A89C84\"],\"scale\":0.4,\"warp\":0.4}",
            paint_ramp,
        ),
        ToolSpec::new(
            "paint_pattern",
            "paint",
            Mutate,
            Object,
            "Texture mode: procedural pattern projected on each face: bricks, tiles, planks or cells (stones), cells of `size` \
meters separated by `gap` joints, each cell a color from `colors`, with `grain` inside. Follows the node (space local) unless \
space=\"world\". Example: paint_pattern {\"object\":\"crate\",\"selector\":{\"all\":true},\"pattern\":\"planks\",\"size\":[1.2,0.15],\
\"colors\":[\"#7A4E28\",\"#8B5A2B\",\"#9C6A38\"],\"grain\":0.35}",
            paint_pattern,
        ),
        ToolSpec::new(
            "paint_material",
            "paint",
            Mutate,
            Object,
            "Texture mode: one-call material: a pattern or color ramp plus matching finishes (painted edges, creases, AO, variation; with \
maps=\"pbr\" also metal, roughness, relief, wear and rounded edges). Presets: wood_planks (staggered boards), stone_bricks (cut blocks, wide joints), \
rough_stone (uneven rock), roof_tiles (rows of clay tiles), painted_metal (satin paint, chipped to steel on the edges), fabric (matte streaked cloth); \
and made for maps=\"pbr\" (set_paint_mode): bare_metal (clean satin steel), worn_metal (dull patchy steel, polished edges), varnished_wood (glossy, fine figure along x), \
plastic (smooth, one color). `base` recolors it, `scale` resizes it. It replaces the material the faces had, their own or the object's (surface, relief, wear, rounding). The response echoes the expanded operation and finish, to fine-tune with paint_pattern / paint_ramp / \
set_finish. Example: paint_material {\"object\":\"crate\",\"selector\":{\"all\":true},\"preset\":\"wood_planks\",\"base\":\"#8B5A2B\"}",
            paint_material,
        ),
        ToolSpec::new(
            "set_finish",
            "paint",
            Mutate,
            Object,
            "Texture mode: finishes over the paint: `edges` (light band on convex edges, dark line in creases, \
ragged with irregularity; wear, rounding), `ao` (darker recesses and contacts), `variation` (slow hue/value drift), `surface` (metallic, roughness, \
emitted light) and `relief` (joints and grain). Surface, relief, wear and round need maps=\"pbr\"; highlight and the shadow tints need maps=\"color\" (set_paint_mode): \
a setting the current maps do not use is stored and reported in `warnings`. Without node/selector it sets \
the object defaults; with them it overrides those faces only (unset fields keep following the defaults; repainting keeps \
overrides). Warns when the band is under 1.5 texels, or relief too fine for the texture. Check with render_texture channel=\"edges\" / \"ao\", or \"roughness\", \"metallic\", \"occlusion\", \"height\", \"normal\", \"emissive\". \
Example: set_finish {\"object\":\"crate\",\"edges\":{\"highlight\":0.5,\"width\":0.02,\"crease\":0.4},\"ao\":{\"strength\":0.5}}; \
with maps=\"pbr\": set_finish {\"object\":\"crate\",\"surface\":{\"metallic\":1,\"roughness\":0.35},\"edges\":{\"round\":0.01}}",
            set_finish,
        ),
        ToolSpec::new(
            "clear_paint",
            "paint",
            Mutate,
            Object,
            "Remove paint from faces (default: all faces of the node, with its decals). Example: clear_paint {\"object\":\"house\",\"selector\":{\"group\":\"roof\"}}",
            clear_paint,
        ),
        ToolSpec::new(
            "bake_texture",
            "paint",
            Mutate,
            Object,
            "Texture mode: bake paint into the texture now (render and export bake automatically) and return it with stats and `textures`, \
the list of those made (with maps=\"pbr\", a material that is the same everywhere needs none). Warns when relief is too fine for the texture, with the resolution that is enough, or on nodes whose scale spoils it. Optionally change resolution (64-4096, power of two) and padding_px (border dilation). Example: bake_texture {\"object\":\"house\",\"resolution\":1024}",
            bake_texture,
        ),
        ToolSpec::new(
            "render_texture",
            "paint",
            Read,
            Object,
            "Show the object's texture as exported: the palette swatches (palette mode) or the baked texture with UV islands outlined \
(texture mode). With maps=\"pbr\", `channel` shows the other maps. Example: render_texture {\"object\":\"house\"}; \
render_texture {\"object\":\"house\",\"channel\":\"roughness\"}",
            render_texture,
        ),
    ]
}

// ---------------------------------------------------------------- helpers

pub(super) fn parse_color(s: &str, field: &str) -> ToolResult<Rgba> {
    Rgba::parse(s).ok_or_else(|| {
        ToolError::invalid(format!(
            "{field} '{s}' is not a color: use \"#RRGGBB\" or \"#RRGGBBAA\""
        ))
    })
}

fn check_resolution(r: u32) -> ToolResult<u32> {
    if !PaintData::is_resolution(r) {
        return Err(ToolError::invalid(format!(
            "resolution {r} must be a power of two between 64 and 4096"
        )));
    }
    Ok(r)
}

fn check_padding(p: u32) -> ToolResult<u32> {
    if p > PaintData::MAX_PADDING {
        return Err(ToolError::invalid("padding_px must be between 0 and 64"));
    }
    Ok(p)
}

pub(super) fn require_texture(o: &Object, tool: &str) -> ToolResult<()> {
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
            "the palette of object '{}' already has {PALETTE_MAX} entries",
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

/// Give `faces` of `node` new operations built by `make` from each face's current op
/// (`None` when unpainted). Equal results share one op. Returns `affected_instances`.
fn retarget(
    o: &mut Object,
    node: NodeId,
    faces: &BTreeSet<u32>,
    make: impl Fn(Option<&PaintOp>) -> PaintOp,
) -> ToolResult<Vec<String>> {
    let mesh = o.require_mesh(node)?;
    let mut by_slot: BTreeMap<Option<u16>, Vec<u32>> = BTreeMap::new();
    for &f in faces {
        if let Some(face) = mesh.face(f) {
            by_slot.entry(face.paint).or_default().push(f);
        }
    }
    let mut groups: Vec<(PaintOp, Vec<u32>)> = Vec::new();
    for (slot, fs) in by_slot {
        let op = make(slot.and_then(|s| o.state.paint.ops.get(s as usize)));
        match groups.iter_mut().find(|(p, _)| *p == op) {
            Some(g) => g.1.extend(fs),
            None => groups.push((op, fs)),
        }
    }
    for (op, fs) in groups {
        let slot = push_op(o, op)?;
        let m = o.mesh_mut(node);
        for f in fs {
            if let Some(face) = m.face_mut(f) {
                face.paint = Some(slot);
            }
        }
    }
    Ok(assign(o, node, &BTreeSet::new(), None))
}

/// What painting faces changed or kept beyond their color.
struct Painted {
    /// Other nodes sharing the mesh.
    instances: Vec<String>,
    /// Whether a painted face shows a material it had before, its own or the object's.
    /// Never with color maps, which do not show materials.
    kept_material: bool,
}

/// Paint `faces` with `op` (texture mode), each face keeping the finish override of
/// the op it had, except the surface when `surface` replaces it.
fn assign_op(
    o: &mut Object,
    node: NodeId,
    faces: &BTreeSet<u32>,
    op: PaintOp,
    surface: Option<SurfaceOverride>,
) -> ToolResult<Painted> {
    let mesh = o.require_mesh(node)?;
    let paint = &o.state.paint;
    let kept_material = paint.maps == Maps::Pbr
        && faces.iter().any(|&f| {
            let slot = mesh.face(f).and_then(|x| x.paint);
            let old = slot.and_then(|s| paint.ops.get(s as usize));
            // Resolved: the material may be the object's, or be cancelled on these faces.
            let mut kept = paint
                .finish
                .resolve(&old.map(|x| x.finish).unwrap_or_default());
            if surface.is_some() {
                kept.surface = SurfaceFinish::default();
            }
            has_material(&kept)
        });
    let instances = retarget(o, node, faces, |old| {
        let mut finish = old.map(|x| x.finish).unwrap_or_default();
        if let Some(s) = surface {
            finish.surface = s;
        }
        PaintOp {
            finish,
            ..op.clone()
        }
    })?;
    Ok(Painted {
        instances,
        kept_material,
    })
}

fn parse_colors(v: &[String], field: &str, min: usize) -> ToolResult<Vec<Rgba>> {
    if v.len() < min || v.len() > 8 {
        return Err(ToolError::invalid(format!(
            "{field} needs {min} to 8 colors, got {}",
            v.len()
        )));
    }
    v.iter().map(|c| parse_color(c, field)).collect()
}

pub(super) fn check_positive(v: f32, field: &str) -> ToolResult<f32> {
    if !(v > 0.0 && v.is_finite()) {
        return Err(ToolError::invalid(format!(
            "{field} must be a positive size in meters"
        )));
    }
    Ok(v)
}

pub(super) fn check_unit(v: f32, field: &str) -> ToolResult<f32> {
    if !(0.0..=1.0).contains(&v) {
        return Err(ToolError::invalid(format!(
            "{field} must be between 0 and 1"
        )));
    }
    Ok(v)
}

fn local_space() -> PaintSpace {
    PaintSpace::Local
}

fn finish(
    object: &str,
    node: &str,
    version: u64,
    count: usize,
    painted: Painted,
    extra: Value,
) -> ToolOutput {
    let mut m = resp(object, Some(node), version);
    m.insert("faces_painted".into(), json!(count));
    if let Value::Object(e) = extra {
        m.extend(e);
    }
    if painted.kept_material {
        m.insert("kept_material".into(), json!(true));
    }
    if !painted.instances.is_empty() {
        m.insert("affected_instances".into(), json!(painted.instances));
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
    let ((count, name, painted, extra), version) = ctx.engine.mutate(ctx, object, |o| {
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
        let (painted, extra) = match o.state.paint.mode {
            PaintMode::Palette => {
                let i = match palette_index {
                    Some(i) => i,
                    None => o
                        .state
                        .paint
                        .find_or_add(color)
                        .ok_or_else(|| palette_full(o))?,
                };
                (
                    Painted {
                        instances: assign(o, id, &faces, Some(i)),
                        kept_material: false,
                    },
                    json!({ "color": color.hex(), "palette_index": i }),
                )
            }
            PaintMode::Texture => {
                // An entry is a color and its material, which may be none.
                let surface = palette_index.map(|i| {
                    let d = &o.state.paint;
                    entry_surface(d.palette_surface.get(&i), &d.finish.surface)
                });
                let op = PaintOp::new(Some(id), PaintKind::Fill { color });
                (
                    assign_op(o, id, &faces, op, surface)?,
                    json!({ "color": color.hex() }),
                )
            }
        };
        Ok((faces.len(), o.node_name(id).to_string(), painted, extra))
    })?;
    Ok(finish(object, &name, version, count, painted, extra))
}

// ---------------------------------------------------------------- tools

/// Change what is given. The border of PBR maps follows the resolution as long as it is a
/// default one: files do not say whether somebody chose it.
fn set_texture(d: &mut PaintData, maps: Option<Maps>, res: Option<u32>, pad: Option<u32>) {
    let before = (d.maps, d.resolution);
    d.maps = maps.unwrap_or(d.maps);
    d.resolution = res.unwrap_or(d.resolution);
    let is_default = [PaintData::PADDING, PaintData::pbr_padding(before.1)].contains(&d.padding);
    if let Some(pad) = pad {
        d.padding = pad;
    } else if d.maps == Maps::Pbr && (d.maps, d.resolution) != before && is_default {
        d.padding = PaintData::pbr_padding(d.resolution);
    }
}

fn set_paint_mode(ctx: &ToolContext, p: SetPaintModeParams) -> ToolResult<ToolOutput> {
    let res = p.resolution.map(check_resolution).transpose()?;
    let pad = p.padding_px.map(check_padding).transpose()?;
    let (out, version) = ctx.engine.mutate(ctx, &p.object, |o| {
        let from = o.state.paint.mode;
        let mut out = Map::new();
        match (from, p.mode) {
            (PaintMode::Palette, PaintMode::Texture) => {
                let meshes: Vec<_> = o.state.meshes.keys().copied().collect();
                let missing = fm_paint::missing_uvs(o, &meshes);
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
                let d = &o.state.paint;
                let ops = d
                    .palette
                    .iter()
                    .enumerate()
                    .map(|(i, &c)| {
                        let mut op = PaintOp::new(None, PaintKind::Fill { color: c });
                        let entry = d.palette_surface.get(&(i as u16));
                        op.finish.surface = entry_surface(entry, &d.finish.surface);
                        op
                    })
                    .collect();
                o.state.paint.ops = ops;
                o.state.paint.mode = PaintMode::Texture;
                gc_ops(o);
            }
            (PaintMode::Texture, PaintMode::Palette) => {
                // Color maps have no use for materials: entries are then told apart by color
                // only, or one color would take several entries for no visible reason.
                let materials = p.maps.unwrap_or(o.state.paint.maps) == Maps::Pbr;
                let mut approximated = 0;
                let mut slots: BTreeMap<u32, BTreeMap<u32, Option<u16>>> = BTreeMap::new();
                let mut palette = o.state.paint.clone();
                for &mid in o.state.meshes.keys() {
                    let colors = fm_paint::face_colors(o, mid);
                    let mesh = &o.state.meshes[&mid];
                    let mut per = BTreeMap::new();
                    for (fid, face) in mesh.faces() {
                        let slot = match face.paint.and_then(|s| o.state.paint.ops.get(s as usize)) {
                            None => None,
                            Some(op) => {
                                if !matches!(op.kind, PaintKind::Fill { .. }) {
                                    approximated += 1;
                                }
                                let color = colors[&fid];
                                let entry = if materials {
                                    let resolved = o.state.paint.finish.resolve(&op.finish);
                                    let material = palette_material(&resolved.surface);
                                    palette.find_or_add_material(color, &material)
                                } else {
                                    palette.find_or_add(color)
                                };
                                Some(entry.ok_or_else(|| palette_full(o))?)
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
        set_texture(&mut o.state.paint, p.maps, res, pad);
        out.insert("maps".into(), json!(o.state.paint.maps));
        out.insert("mode".into(), json!(o.state.paint.mode));
        out.insert("previous_mode".into(), json!(from));
        out.insert("resolution".into(), json!(o.state.paint.resolution));
        out.insert("padding_px".into(), json!(o.state.paint.padding));
        out.insert("palette_colors".into(), json!(o.state.paint.palette.len()));
        if p.mode == PaintMode::Palette && !o.state.paint.decals.is_empty() {
            out.insert(
                "hidden_decals".into(),
                json!("decals do not show in palette mode; they come back in texture mode"),
            );
        }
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
            .map(|(i, c)| {
                let mut e = json!({ "index": i, "color": c.hex(), "faces": uses[i] });
                let surface = o.state.paint.palette_surface.get(&(i as u16));
                if let Some(material) = material_json(surface) {
                    e["material"] = material;
                }
                e
            })
            .collect();
        let mut m = resp(&o.name, None, o.version);
        m.insert("mode".into(), json!(o.state.paint.mode));
        if o.state.paint.maps == Maps::Pbr {
            m.insert("maps".into(), json!(Maps::Pbr));
        }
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
    let given = SurfaceParam {
        metallic: p.metallic,
        roughness: p.roughness,
        roughness_variation: None,
        emissive: p.emissive,
        emissive_strength: p.emissive_strength,
    };
    let ov = FinishOverride {
        surface: given.to_override("")?,
        ..Default::default()
    };
    let ((idx, first, material, maps), version) = ctx.engine.mutate(ctx, &p.object, |o| {
        let n = o.state.paint.palette.len();
        let i = match p.index {
            Some(i) if (i as usize) < n => {
                o.state.paint.palette[i as usize] = color;
                i
            }
            Some(i) if i as usize == n => {
                if n >= PALETTE_MAX {
                    return Err(palette_full(o));
                }
                o.state.paint.palette.push(color);
                i
            }
            Some(i) => {
                return Err(ToolError::invalid(format!(
                    "index {i} is past the end of the palette ({n} colors); use {n} to append"
                )));
            }
            None if ov.is_empty() => o
                .state
                .paint
                .find_or_add(color)
                .ok_or_else(|| palette_full(o))?,
            None => {
                let material = palette_material(&Finish::default().resolve(&ov).surface);
                o.state
                    .paint
                    .find_or_add_material(color, &material)
                    .ok_or_else(|| palette_full(o))?
            }
        };
        let entries = &mut o.state.paint.palette_surface;
        if p.index.is_some() {
            // The entry keeps the values that are not given.
            let mut all = FinishOverride {
                surface: entries.remove(&i).unwrap_or_default(),
                ..Default::default()
            };
            all.merge(&ov);
            let material = palette_material(&Finish::default().resolve(&all).surface);
            if !material.is_empty() {
                entries.insert(i, material);
            }
        }
        let d = &o.state.paint;
        let first = d.palette.iter().position(|&c| c == color);
        let material = material_json(d.palette_surface.get(&i));
        Ok((i, first, material, d.maps))
    })?;
    let mut m = resp(&p.object, None, version);
    m.insert("index".into(), json!(idx));
    m.insert("color".into(), json!(color.hex()));
    if let Some(material) = material {
        m.insert("material".into(), material);
    }
    if let Some(first) = first.filter(|&f| f < idx as usize) {
        m.insert(
            "note".into(),
            json!(format!(
                "in palette mode, paint_faces with color {} uses entry {first}, which has the same color; palette_index {idx} selects this one",
                color.hex()
            )),
        );
    }
    // This tool has the fields of the section at its top level.
    let unused: Vec<&str> = unused_fields(maps, &ov).map(|(_, field)| field).collect();
    if let Some(w) = names_warning(maps, &unused) {
        m.insert("warnings".into(), json!([w]));
    }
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
        let inst = assign_op(
            o,
            id,
            &faces,
            PaintOp::new(
                Some(id),
                PaintKind::Gradient {
                    from,
                    to,
                    axis,
                    space: p.space,
                    range,
                },
            ),
            None,
        )?;
        Ok((faces.len(), o.node_name(id).to_string(), inst, range))
    })?;
    let r4 = |v: f32| (v as f64 * 1e4).round() / 1e4;
    Ok(finish(
        &p.object,
        &name,
        version,
        count,
        inst,
        json!({ "range": [r4(range[0]), r4(range[1])], "axis": fm_core::math::round_vec(axis) }),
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
        let inst = assign_op(
            o,
            id,
            &faces,
            PaintOp::new(
                Some(id),
                PaintKind::Noise {
                    base,
                    variation: p.variation,
                    scale: p.scale,
                    seed: p.seed,
                },
            ),
            None,
        )?;
        Ok((faces.len(), o.node_name(id).to_string(), inst))
    })?;
    Ok(finish(&p.object, &name, version, count, inst, json!({})))
}

fn paint_ramp(ctx: &ToolContext, p: PaintRampParams) -> ToolResult<ToolOutput> {
    let colors = parse_colors(&p.colors, "colors", 2)?;
    let scale = check_positive(p.scale, "scale")?;
    let stretch = Vec3::from_array(p.stretch.unwrap_or([1.0; 3]));
    if !(stretch.min_element() > 0.0 && stretch.is_finite()) {
        return Err(ToolError::invalid("stretch values must be positive"));
    }
    let warp = check_unit(p.warp.unwrap_or(0.0), "warp")?;
    let kind = PaintKind::Ramp {
        colors: colors.clone(),
        scale,
        stretch,
        warp,
        seed: p.seed,
        space: p.space,
    };
    let ((count, name, inst), version) = ctx.engine.mutate(ctx, &p.object, |o| {
        require_texture(o, "paint_ramp")?;
        let id = o.resolve_node(p.node.as_deref())?;
        let faces = select(o, id, &p.selector)?;
        let inst = assign_op(o, id, &faces, PaintOp::new(Some(id), kind), None)?;
        Ok((faces.len(), o.node_name(id).to_string(), inst))
    })?;
    let hex: Vec<String> = colors.iter().map(|c| c.hex()).collect();
    Ok(finish(
        &p.object,
        &name,
        version,
        count,
        inst,
        json!({ "colors": hex }),
    ))
}

fn paint_pattern(ctx: &ToolContext, p: PaintPatternParams) -> ToolResult<ToolOutput> {
    let colors = parse_colors(&p.colors, "colors", 1)?;
    let size = Vec2::new(
        check_positive(p.size[0], "size[0]")?,
        check_positive(p.size[1], "size[1]")?,
    );
    let gap = p.gap.unwrap_or(0.02);
    if !(gap >= 0.0 && gap.is_finite()) {
        return Err(ToolError::invalid(
            "gap must be 0 or a positive width in meters",
        ));
    }
    let gap_color = match &p.gap_color {
        Some(c) => parse_color(c, "gap_color")?,
        None => fm_paint::color::shift(colors[0], 0.0, 0.45),
    };
    let grain = check_unit(p.grain.unwrap_or(0.15), "grain")?;
    let offset = p.offset.map(|v| check_unit(v, "offset")).transpose()?;
    let axis = match &p.axis {
        Some(a) => axis_vec(a)?,
        None => Vec3::X,
    };
    let kind = PaintKind::Pattern {
        pattern: p.pattern,
        size,
        gap,
        gap_color,
        colors,
        grain,
        offset,
        axis,
        space: p.space,
        seed: p.seed,
    };
    let ((count, name, inst), version) = ctx.engine.mutate(ctx, &p.object, |o| {
        require_texture(o, "paint_pattern")?;
        let id = o.resolve_node(p.node.as_deref())?;
        let faces = select(o, id, &p.selector)?;
        let inst = assign_op(o, id, &faces, PaintOp::new(Some(id), kind), None)?;
        Ok((faces.len(), o.node_name(id).to_string(), inst))
    })?;
    Ok(finish(
        &p.object,
        &name,
        version,
        count,
        inst,
        json!({ "pattern": p.pattern, "gap_color": gap_color.hex() }),
    ))
}

/// The thin-band warning, if any node has one.
pub(crate) fn thin_warning(nodes: &[String]) -> Option<String> {
    (!nodes.is_empty()).then(|| {
        format!(
            "edge band under 1.5 texels on nodes: {}; raise the resolution (bake_texture) or widen edges.width",
            nodes.join(", ")
        )
    })
}

/// Give `faces` (painted ones) of `node` their op with `ov` merged into its override
/// (after clearing it when `reset`). Returns (faces changed, affected instances, first
/// face's override).
pub(crate) fn override_faces(
    o: &mut Object,
    node: NodeId,
    faces: &BTreeSet<u32>,
    ov: &FinishOverride,
    reset: bool,
) -> ToolResult<(BTreeSet<u32>, Vec<String>, FinishOverride)> {
    let mesh = o.require_mesh(node)?;
    let painted: BTreeSet<u32> = faces
        .iter()
        .copied()
        .filter(|f| mesh.face(*f).is_some_and(|x| x.paint.is_some()))
        .collect();
    if painted.is_empty() {
        return Err(ToolError::invalid(
            "the selected faces are unpainted: paint them first (finishes apply over paint)",
        ));
    }
    let inst = retarget(o, node, &painted, |old| {
        let mut op = old.cloned().expect("painted faces have an op");
        if reset {
            op.finish = FinishOverride::default();
        }
        op.finish.merge(ov);
        op
    })?;
    let first = *painted.iter().next().unwrap();
    let mesh = o.require_mesh(node)?;
    let slot = mesh.face(first).and_then(|f| f.paint).unwrap();
    Ok((painted, inst, o.state.paint.ops[slot as usize].finish))
}

/// A paint kind as tool JSON (ramps and patterns).
fn kind_json(k: &PaintKind) -> Value {
    let hexes = |c: &[Rgba]| c.iter().map(|x| x.hex()).collect::<Vec<_>>();
    let v3 = |v: Vec3| [r3(v.x), r3(v.y), r3(v.z)];
    match k {
        PaintKind::Ramp {
            colors,
            scale,
            stretch,
            warp,
            space,
            ..
        } => json!({
            "tool": "paint_ramp", "colors": hexes(colors), "scale": r3(*scale),
            "stretch": v3(*stretch), "warp": r3(*warp), "space": space,
        }),
        PaintKind::Pattern {
            pattern,
            size,
            gap,
            gap_color,
            colors,
            grain,
            axis,
            space,
            ..
        } => json!({
            "tool": "paint_pattern", "pattern": pattern, "size": [r3(size.x), r3(size.y)],
            "gap": r3(*gap), "gap_color": gap_color.hex(), "colors": hexes(colors),
            "grain": r3(*grain), "axis": v3(*axis), "space": space,
        }),
        _ => json!({}),
    }
}

/// The relief too fine on faces of a node that were just edited.
fn fine_relief(o: &Object, node: NodeId, faces: &BTreeSet<u32>) -> Vec<fm_paint::FineRelief> {
    let mesh = o.node(node).mesh;
    mesh.map_or_else(Vec::new, |m| fm_paint::fine_relief_on(o, m, faces))
}

fn paint_material(ctx: &ToolContext, p: PaintMaterialParams) -> ToolResult<ToolOutput> {
    let base = opt_color(&p.base, "base")?;
    let scale = check_positive(p.scale.unwrap_or(1.0), "scale")?;
    let (kind, ov) = super::presets::expand(&p.preset, base, scale, p.seed)?;
    let k = kind.clone();
    let ((count, name, painted, maps, found), version) =
        ctx.engine.mutate(ctx, &p.object, |o| {
            require_texture(o, "paint_material")?;
            let id = o.resolve_node(p.node.as_deref())?;
            let faces = select(o, id, &p.selector)?;
            let object = o.state.paint.finish;
            let instances = retarget(o, id, &faces, |old| {
                let mut finish = old.map(|x| x.finish).unwrap_or_default();
                finish.clear_material();
                finish.merge(&ov);
                shield_material(&mut finish, &object);
                PaintOp {
                    node: Some(id),
                    kind: k.clone(),
                    finish,
                }
            })?;
            Ok((
                faces.len(),
                o.node_name(id).to_string(),
                Painted {
                    instances,
                    kept_material: false,
                },
                o.state.paint.maps,
                (fm_paint::thin_edge_nodes(o), fine_relief(o, id, &faces)),
            ))
        })?;
    let (thin, fine) = found;
    let mut extra = json!({
        "preset": p.preset,
        "operation": kind_json(&kind),
        "finish": override_json(&ov),
    });
    let mut warnings = Vec::new();
    if maps == Maps::Color && super::presets::needs_pbr(&p.preset) {
        warnings.push(format!(
            "{} is made for maps=\"pbr\": with maps=\"color\" only its color and painted edges show; set_paint_mode with maps=\"pbr\" shows the material",
            p.preset
        ));
    }
    warnings.extend(thin_warning(&thin));
    warnings.extend(fine_warnings(&fine));
    if !warnings.is_empty() {
        extra["warnings"] = json!(warnings);
    }
    Ok(finish(&p.object, &name, version, count, painted, extra))
}

fn set_finish(ctx: &ToolContext, p: SetFinishParams) -> ToolResult<ToolOutput> {
    let ov = p.to_override()?;
    let scoped = p.node.is_some() || p.selector.is_some();
    let ((node, count, inst, resolved, (thin, fine), maps), version) =
        ctx.engine.mutate(ctx, &p.object, |o| {
            require_texture(o, "set_finish")?;
            let maps = o.state.paint.maps;
            if !scoped {
                if p.reset {
                    o.state.paint.finish = Finish::default();
                }
                o.state.paint.finish = o.state.paint.finish.resolve(&ov);
                let f = o.state.paint.finish;
                return Ok((
                    None,
                    None,
                    Vec::new(),
                    f,
                    (
                        fm_paint::thin_edge_nodes(o),
                        fm_paint::relief_issues(o).fine,
                    ),
                    maps,
                ));
            }
            let id = o.resolve_node(p.node.as_deref())?;
            let faces = select(o, id, p.selector.as_ref().unwrap_or(&Selector::All))?;
            let (edited, inst, fo) = override_faces(o, id, &faces, &ov, p.reset)?;
            let f = o.state.paint.finish.resolve(&fo);
            Ok((
                Some(o.node_name(id).to_string()),
                Some(edited.len()),
                inst,
                f,
                (fm_paint::thin_edge_nodes(o), fine_relief(o, id, &edited)),
                maps,
            ))
        })?;
    let mut m = resp(&p.object, node.as_deref(), version);
    if let Some(n) = count {
        m.insert("faces".into(), json!(n));
    }
    m.insert("finish".into(), finish_json(&resolved));
    if !inst.is_empty() {
        m.insert("affected_instances".into(), json!(inst));
    }
    let warnings: Vec<String> = [unused_warning(maps, &ov), thin_warning(&thin)]
        .into_iter()
        .flatten()
        .chain(fine_warnings(&fine))
        .collect();
    if !warnings.is_empty() {
        m.insert("warnings".into(), json!(warnings));
    }
    Ok(ToolOutput::json(Value::Object(m)))
}

fn clear_paint(ctx: &ToolContext, p: ClearPaintParams) -> ToolResult<ToolOutput> {
    let sel = p.selector.clone().unwrap_or(Selector::All);
    let ((count, name, inst, decals), version) = ctx.engine.mutate(ctx, &p.object, |o| {
        let id = o.resolve_node(p.node.as_deref())?;
        let faces = select(o, id, &sel)?;
        let inst = assign(o, id, &faces, None);
        // Clearing the whole node also clears its drawings.
        let mid = o.node(id).mesh;
        let before = o.state.paint.decals.len();
        if p.selector.is_none() {
            o.state.paint.decals.retain(|d| Some(d.mesh) != mid);
        }
        let decals = before - o.state.paint.decals.len();
        Ok((faces.len(), o.node_name(id).to_string(), inst, decals))
    })?;
    let mut m = resp(&p.object, Some(&name), version);
    m.insert("faces_cleared".into(), json!(count));
    if decals > 0 {
        m.insert("decals_removed".into(), json!(decals));
    }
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
            set_texture(&mut o.state.paint, None, res, pad);
            Ok(())
        })?;
    }
    let (maps, stats, relief, version, padding) = ctx.engine.read(&p.object, |o| {
        check(o)?;
        let (m, s) = fm_paint::bake_with_stats(o);
        let mut issues = fm_paint::relief_issues(o);
        share_resolution(&mut issues.fine);
        let mut relief = fine_warnings(&issues.fine);
        relief.extend(scale_warning(o, &issues.mirrored, &issues.stretched));
        Ok((m, s, relief, o.version, o.state.paint.padding))
    })?;
    let tex = &maps.color;
    let total = (tex.width * tex.height) as f64;
    let mut m = resp(&p.object, None, version);
    m.insert("resolution".into(), json!(tex.width));
    m.insert("textures".into(), json!(texture_names(&maps)));
    m.insert("padding_px".into(), json!(padding));
    m.insert("faces_baked".into(), json!(stats.faces_baked));
    m.insert("faces_without_uvs".into(), json!(stats.faces_without_uvs));
    m.insert(
        "coverage_pct".into(),
        json!((stats.texels_painted as f64 / total * 1000.0).round() / 10.0),
    );
    let mut warnings = Vec::from_iter(thin_warning(&stats.thin_edge_nodes));
    warnings.extend(relief);
    if !warnings.is_empty() {
        m.insert("warnings".into(), json!(warnings));
    }
    if stats.faces_without_uvs > 0 {
        m.insert(
            "hint".into(),
            json!("faces without UVs (often new faces from modeling) show unpainted: unwrap again"),
        );
    }
    let preview = preview_image(tex, None);
    Ok(ToolOutput::json(Value::Object(m)).with_image(format!("{}-texture", p.object), preview))
}

/// The textures of a set, as tools name them.
fn texture_names(m: &MapSet) -> Vec<&'static str> {
    [
        ("color", true),
        ("normal", m.normal.is_some()),
        ("occlusion_roughness_metallic", m.orm.is_some()),
        ("emissive", m.emissive.is_some()),
    ]
    .into_iter()
    .filter_map(|(name, made)| made.then_some(name))
    .collect()
}

/// Refuse a channel that the object's paint mode or maps do not have.
fn check_channel(o: &Object, channel: Channel) -> ToolResult<()> {
    match channel {
        Channel::Color => Ok(()),
        Channel::Edges | Channel::Ao => require_texture(o, "render_texture with a mask channel"),
        _ if o.state.paint.maps == Maps::Color => Err(ToolError::new(
            ErrorCode::ModeUnsupported,
            format!(
                "this channel needs maps=\"pbr\"; object '{}' has maps=\"color\"",
                o.name
            ),
        )
        .hint("call set_paint_mode with maps=\"pbr\"")),
        // Every corner of a face shares one point of the palette texture.
        Channel::Occlusion => require_texture(o, "render_texture with the occlusion channel"),
        Channel::Height => require_texture(o, "render_texture with the height channel"),
        Channel::Normal => require_texture(o, "render_texture with the normal channel"),
        Channel::Roughness | Channel::Metallic | Channel::Emissive => Ok(()),
    }
}

fn render_texture(ctx: &ToolContext, p: RenderTextureParams) -> ToolResult<ToolOutput> {
    let (tex, max_height, mode, edges, version) = ctx.engine.read(&p.object, |o| {
        let mode = o.state.paint.mode;
        check_channel(o, p.channel)?;
        let (tex, max_height) = match p.channel {
            Channel::Height => {
                let (tex, max) = fm_paint::height_texture(o);
                (Arc::new(tex), Some(max))
            }
            c => (fm_paint::channel_texture(o, c), None),
        };
        let edges = (mode == PaintMode::Texture && p.show_islands).then(|| island_edges(o));
        Ok((tex, max_height, mode, edges, o.version))
    })?;
    let png = preview_image(&tex, edges.as_ref());
    let mut m = resp(&p.object, None, version);
    m.insert("mode".into(), json!(mode));
    m.insert("channel".into(), json!(p.channel));
    m.insert(
        "texture".into(),
        json!({ "width": tex.width, "height": tex.height }),
    );
    if let Some(h) = max_height {
        m.insert("max_height".into(), json!(digits4(h)));
    }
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
    fm_paint::encode_png(&img)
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
