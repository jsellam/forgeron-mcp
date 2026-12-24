//! Finish settings of the paint tools: parameters, their validation, their JSON, and which
//! of them the current maps use.

use super::paint::parse_color;
use fm_core::selector::Selector;
use fm_core::{ToolError, ToolResult};
use fm_paint::FineRelief;
use fm_scene::Object;
use fm_scene::paint::{
    AoOverride, BevelCurve, EdgeFinish, EdgeOverride, Falloff, Finish, FinishOverride, Maps,
    ReliefOverride, Rgba, SurfaceFinish, SurfaceOverride, VariationOverride,
};
use glam::Vec3;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct EdgesParam {
    /// Lightening of convex edges, 0-1. Needs maps="color".
    #[serde(default)]
    pub highlight: Option<f32>,
    /// Highlight color (default warm off-white "#FFF4E0"). Needs maps="color".
    #[serde(default)]
    pub highlight_tint: Option<String>,
    /// Band width in meters (default 0.03).
    #[serde(default)]
    pub width: Option<f32>,
    /// Darkening of concave edges, 0-1: in the color, or in the occlusion map with maps="pbr".
    #[serde(default)]
    pub crease: Option<f32>,
    /// Crease color, multiplied in (default "#4A4058"). Needs maps="color".
    #[serde(default)]
    pub crease_tint: Option<String>,
    /// Minimum angle between faces for an edge to count, degrees (default 30). Sharp edges always count; edges between two smooth faces never do.
    #[serde(default)]
    pub angle: Option<f32>,
    /// Ragged band border, 0-1 (chipped paint, brush strokes; default 0.3).
    #[serde(default)]
    pub irregularity: Option<f32>,
    /// "hard" (painted stroke, default) or "soft" (gradient).
    #[serde(default)]
    pub falloff: Option<Falloff>,
    /// How much another material, such as bare metal under chipped paint, shows along convex edges, 0-1 (default 0). It fills the band set by width, angle, irregularity and falloff. Needs maps="pbr".
    #[serde(default)]
    pub wear: Option<f32>,
    /// Color of the worn edges (default steel "#C8CCD0"). Needs maps="pbr".
    #[serde(default)]
    pub wear_tint: Option<String>,
    /// Metallic of the worn edges, 0-1 (default 1). Needs maps="pbr".
    #[serde(default)]
    pub wear_metallic: Option<f32>,
    /// Roughness of the worn edges, 0-1 (default 0.35). Needs maps="pbr".
    #[serde(default)]
    pub wear_roughness: Option<f32>,
    /// Shade hard edges as if rounded over this distance in meters, 0-1 (default 0: off). The geometry does not change. Keep it under the width of the faces beside the edge: over narrower ones the rounding breaks off where they end. Needs maps="pbr".
    #[serde(default)]
    pub round: Option<f32>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AoParam {
    /// Darkening of occluded areas, 0-1: in the color, or in the occlusion map with maps="pbr".
    #[serde(default)]
    pub strength: Option<f32>,
    /// Occlusion distance in meters (default 0.5).
    #[serde(default)]
    pub radius: Option<f32>,
    /// Shadow color, multiplied in (default cool "#5A5A78"). Needs maps="color".
    #[serde(default)]
    pub tint: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct VariationParam {
    /// Hue drift amplitude in degrees, 0-180.
    #[serde(default)]
    pub hue: Option<f32>,
    /// Brightness drift amplitude, 0-1.
    #[serde(default)]
    pub value: Option<f32>,
    /// Feature size in meters (default 1).
    #[serde(default)]
    pub scale: Option<f32>,
}

/// The material under the light. Needs maps="pbr".
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SurfaceParam {
    /// 0 = not a metal (default), 1 = bare metal.
    #[serde(default)]
    pub metallic: Option<f32>,
    /// 0 = mirror, 1 = matte (default).
    #[serde(default)]
    pub roughness: Option<f32>,
    /// Slow drift of the roughness, 0-1 (default 0), with features of variation.scale meters.
    #[serde(default)]
    pub roughness_variation: Option<f32>,
    /// Color of the light the surface gives off (default "#000000": none).
    #[serde(default)]
    pub emissive: Option<String>,
    /// Multiplier of emissive, 0-100 (default 1).
    #[serde(default)]
    pub emissive_strength: Option<f32>,
}

/// Fine relief of the paint, without changing the geometry. Needs maps="pbr".
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ReliefParam {
    /// Depth of a pattern's joints in meters, 0-1 (default 0: flat). It is shading, not geometry: the silhouette does not change.
    #[serde(default)]
    pub joint: Option<f32>,
    /// Width in meters, 0-1, of the slope between a joint and the top of the cell, measured from the joint inward (default 0: as wide as the joint is deep, or as the grain is high without a joint).
    #[serde(default)]
    pub bevel: Option<f32>,
    /// Shape of that slope, from the joint inward to the top of the cell (default "smoothstep").
    #[serde(default)]
    pub bevel_curve: Option<BevelCurve>,
    /// Height of the fine relief in meters, 0-1 (default 0). It follows the noise of the color.
    #[serde(default)]
    pub grain: Option<f32>,
    /// Feature size in meters of the grain on flat colors and gradients, above 0 and up to 1000 (default 0.01).
    #[serde(default)]
    pub grain_scale: Option<f32>,
    /// How much joints and engraved shapes darken the occlusion map, 0-1 (default 0.5).
    #[serde(default)]
    pub cavity: Option<f32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SetFinishParams {
    pub object: String,
    /// With neither node nor selector: set the object defaults. With node (and/or selector): override those faces only.
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub selector: Option<Selector>,
    #[serde(default)]
    pub edges: Option<EdgesParam>,
    #[serde(default)]
    pub ao: Option<AoParam>,
    #[serde(default)]
    pub variation: Option<VariationParam>,
    /// Material: metal, roughness, emitted light. Needs maps="pbr" (set_paint_mode).
    #[serde(default)]
    pub surface: Option<SurfaceParam>,
    /// Fine relief: joints and grain, heights in meters. Needs maps="pbr" (set_paint_mode).
    #[serde(default)]
    pub relief: Option<ReliefParam>,
    /// Back to the defaults first (object: all finishes off; faces: drop their overrides).
    #[serde(default)]
    pub reset: bool,
}

pub(super) fn check_range(
    v: Option<f32>,
    field: &str,
    lo: f32,
    hi: f32,
    lo_open: bool,
) -> ToolResult<Option<f32>> {
    if let Some(x) = v {
        let ok = x.is_finite() && (if lo_open { x > lo } else { x >= lo }) && x <= hi;
        if !ok {
            let open = if lo_open { "above" } else { "at least" };
            return Err(ToolError::invalid(format!(
                "{field} must be {open} {lo} and at most {hi}"
            )));
        }
    }
    Ok(v)
}

pub(super) fn opt_color(v: &Option<String>, field: &str) -> ToolResult<Option<Rgba>> {
    v.as_deref().map(|c| parse_color(c, field)).transpose()
}

impl SetFinishParams {
    /// The validated override these parameters describe.
    pub(super) fn to_override(&self) -> ToolResult<FinishOverride> {
        let mut o = FinishOverride::default();
        if let Some(e) = &self.edges {
            o.edges = EdgeOverride {
                highlight: check_range(e.highlight, "edges.highlight", 0.0, 1.0, false)?,
                highlight_tint: opt_color(&e.highlight_tint, "edges.highlight_tint")?,
                width: check_range(e.width, "edges.width", 0.0, 1.0, true)?,
                crease: check_range(e.crease, "edges.crease", 0.0, 1.0, false)?,
                crease_tint: opt_color(&e.crease_tint, "edges.crease_tint")?,
                angle: check_range(e.angle, "edges.angle", 0.0, 180.0, false)?,
                irregularity: check_range(e.irregularity, "edges.irregularity", 0.0, 1.0, false)?,
                falloff: e.falloff,
                wear: check_range(e.wear, "edges.wear", 0.0, 1.0, false)?,
                wear_tint: opt_color(&e.wear_tint, "edges.wear_tint")?,
                wear_metallic: check_range(
                    e.wear_metallic,
                    "edges.wear_metallic",
                    0.0,
                    1.0,
                    false,
                )?,
                wear_roughness: check_range(
                    e.wear_roughness,
                    "edges.wear_roughness",
                    0.0,
                    1.0,
                    false,
                )?,
                round: check_range(e.round, "edges.round", 0.0, 1.0, false)?,
            };
        }
        if let Some(a) = &self.ao {
            o.ao = AoOverride {
                strength: check_range(a.strength, "ao.strength", 0.0, 1.0, false)?,
                radius: check_range(a.radius, "ao.radius", 0.0, 10.0, true)?,
                tint: opt_color(&a.tint, "ao.tint")?,
            };
        }
        if let Some(v) = &self.variation {
            o.variation = VariationOverride {
                hue: check_range(v.hue, "variation.hue", 0.0, 180.0, false)?,
                value: check_range(v.value, "variation.value", 0.0, 1.0, false)?,
                scale: check_range(v.scale, "variation.scale", 0.0, 1000.0, true)?,
            };
        }
        if let Some(s) = &self.surface {
            o.surface = s.to_override("surface.")?;
        }
        if let Some(r) = &self.relief {
            o.relief = ReliefOverride {
                joint: check_range(r.joint, "relief.joint", 0.0, 1.0, false)?,
                bevel: check_range(r.bevel, "relief.bevel", 0.0, 1.0, false)?,
                bevel_curve: r.bevel_curve,
                grain: check_range(r.grain, "relief.grain", 0.0, 1.0, false)?,
                grain_scale: check_range(r.grain_scale, "relief.grain_scale", 0.0, 1000.0, true)?,
                cavity: check_range(r.cavity, "relief.cavity", 0.0, 1.0, false)?,
            };
        }
        Ok(o)
    }
}

impl SurfaceParam {
    /// The validated override. `prefix` comes before the field names in errors.
    pub(super) fn to_override(&self, prefix: &str) -> ToolResult<SurfaceOverride> {
        let range =
            |v, field: &str, hi| check_range(v, &format!("{prefix}{field}"), 0.0, hi, false);
        Ok(SurfaceOverride {
            metallic: range(self.metallic, "metallic", 1.0)?,
            roughness: range(self.roughness, "roughness", 1.0)?,
            roughness_variation: range(self.roughness_variation, "roughness_variation", 1.0)?,
            emissive: opt_color(&self.emissive, &format!("{prefix}emissive"))?,
            emissive_strength: range(self.emissive_strength, "emissive_strength", 100.0)?,
        })
    }
}

pub(super) fn r3(v: f32) -> f64 {
    (v as f64 * 1e3).round() / 1e3
}

/// Relief is often under a millimeter: micrometers are kept.
fn r6(v: f32) -> f64 {
    (v as f64 * 1e6).round() / 1e6
}

/// Four significant digits, for lengths of any size.
pub(super) fn digits4(v: f32) -> f64 {
    format!("{v:.3e}").parse().unwrap_or(0.0)
}

/// A finish as tool JSON (colors as hex).
pub(crate) fn finish_json(f: &Finish) -> Value {
    json!({
        "edges": {
            "highlight": r3(f.edges.highlight), "highlight_tint": f.edges.highlight_tint.hex(),
            "width": r3(f.edges.width), "crease": r3(f.edges.crease),
            "crease_tint": f.edges.crease_tint.hex(), "angle": r3(f.edges.angle),
            "irregularity": r3(f.edges.irregularity), "falloff": f.edges.falloff,
            "wear": r3(f.edges.wear), "wear_tint": f.edges.wear_tint.hex(),
            "wear_metallic": r3(f.edges.wear_metallic),
            "wear_roughness": r3(f.edges.wear_roughness), "round": r6(f.edges.round),
        },
        "ao": { "strength": r3(f.ao.strength), "radius": r3(f.ao.radius), "tint": f.ao.tint.hex() },
        "variation": { "hue": r3(f.variation.hue), "value": r3(f.variation.value), "scale": r3(f.variation.scale) },
        "surface": {
            "metallic": r3(f.surface.metallic), "roughness": r3(f.surface.roughness),
            "roughness_variation": r3(f.surface.roughness_variation),
            "emissive": f.surface.emissive.hex(),
            "emissive_strength": r3(f.surface.emissive_strength),
        },
        "relief": {
            "joint": r6(f.relief.joint), "bevel": r6(f.relief.bevel),
            "bevel_curve": f.relief.bevel_curve, "grain": r6(f.relief.grain),
            "grain_scale": r6(f.relief.grain_scale), "cavity": r3(f.relief.cavity),
        },
    })
}

/// The set fields of an override, as (section, field).
fn set_fields(o: &FinishOverride) -> impl Iterator<Item = (&'static str, &'static str)> {
    [
        ("edges", "highlight", o.edges.highlight.is_some()),
        ("edges", "highlight_tint", o.edges.highlight_tint.is_some()),
        ("edges", "width", o.edges.width.is_some()),
        ("edges", "crease", o.edges.crease.is_some()),
        ("edges", "crease_tint", o.edges.crease_tint.is_some()),
        ("edges", "angle", o.edges.angle.is_some()),
        ("edges", "irregularity", o.edges.irregularity.is_some()),
        ("edges", "falloff", o.edges.falloff.is_some()),
        ("ao", "strength", o.ao.strength.is_some()),
        ("ao", "radius", o.ao.radius.is_some()),
        ("ao", "tint", o.ao.tint.is_some()),
        ("variation", "hue", o.variation.hue.is_some()),
        ("variation", "value", o.variation.value.is_some()),
        ("variation", "scale", o.variation.scale.is_some()),
        ("edges", "wear", o.edges.wear.is_some()),
        ("edges", "wear_tint", o.edges.wear_tint.is_some()),
        ("edges", "wear_metallic", o.edges.wear_metallic.is_some()),
        ("edges", "wear_roughness", o.edges.wear_roughness.is_some()),
        ("edges", "round", o.edges.round.is_some()),
        ("surface", "metallic", o.surface.metallic.is_some()),
        ("surface", "roughness", o.surface.roughness.is_some()),
        (
            "surface",
            "roughness_variation",
            o.surface.roughness_variation.is_some(),
        ),
        ("surface", "emissive", o.surface.emissive.is_some()),
        (
            "surface",
            "emissive_strength",
            o.surface.emissive_strength.is_some(),
        ),
        ("relief", "joint", o.relief.joint.is_some()),
        ("relief", "bevel", o.relief.bevel.is_some()),
        ("relief", "bevel_curve", o.relief.bevel_curve.is_some()),
        ("relief", "grain", o.relief.grain.is_some()),
        ("relief", "grain_scale", o.relief.grain_scale.is_some()),
        ("relief", "cavity", o.relief.cavity.is_some()),
    ]
    .into_iter()
    .filter_map(|(sec, field, is_set)| is_set.then_some((sec, field)))
}

/// Only the set fields of an override, as tool JSON.
pub(crate) fn override_json(o: &FinishOverride) -> Value {
    let full = finish_json(&Finish::default().resolve(o));
    let mut out = Map::new();
    for (sec, field) in set_fields(o) {
        let e = out
            .entry(sec.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        e[field] = full[sec][field].clone();
    }
    Value::Object(out)
}

/// A palette entry's material as tool JSON, `None` when it has none.
pub(super) fn material_json(s: Option<&SurfaceOverride>) -> Option<Value> {
    let surface = *s.filter(|s| !s.is_empty())?;
    let ov = FinishOverride {
        surface,
        ..Default::default()
    };
    Some(override_json(&ov)["surface"].take())
}

/// A material as palette entries store it: only the values that differ from the plain one,
/// so that equal materials share an entry. A palette cell is a single point: its roughness
/// cannot vary.
pub(super) fn palette_material(s: &SurfaceFinish) -> SurfaceOverride {
    fn differs<T: PartialEq>(v: T, default: T) -> Option<T> {
        (v != default).then_some(v)
    }
    let d = SurfaceFinish::default();
    SurfaceOverride {
        metallic: differs(s.metallic, d.metallic),
        roughness: differs(s.roughness, d.roughness),
        roughness_variation: None,
        emissive: differs(s.emissive, d.emissive),
        emissive_strength: differs(s.emissive_strength, d.emissive_strength),
    }
}

/// Write the plain value of the listed fields that `$set` leaves unset and where the object's
/// default `$object` is another one: unset, they would follow the object.
macro_rules! shield {
    ($set:expr, $object:expr, $plain:expr, $($field:ident),+ $(,)?) => {
        $(if $set.$field.is_none() && $object.$field != $plain.$field {
            $set.$field = Some($plain.$field);
        })+
    };
}

/// Keep the object's current default surface from showing through an override. Fields where
/// that default is plain stay unset.
fn shield_surface(s: &mut SurfaceOverride, object: &SurfaceFinish) {
    let plain = SurfaceFinish::default();
    shield!(
        s,
        object,
        plain,
        metallic,
        roughness,
        roughness_variation,
        emissive,
        emissive_strength,
    );
}

/// Same for every material setting of an override. The others keep following the object.
pub(super) fn shield_material(o: &mut FinishOverride, object: &Finish) {
    let plain = Finish::default();
    shield_surface(&mut o.surface, &object.surface);
    shield!(
        o.relief,
        object.relief,
        plain.relief,
        joint,
        bevel,
        bevel_curve,
        grain,
        grain_scale,
        cavity,
    );
    shield!(
        o.edges,
        object.edges,
        plain.edges,
        wear,
        wear_tint,
        wear_metallic,
        wear_roughness,
        round,
    );
}

/// The surface override that gives faces the material of a palette entry (`None` when it has
/// none), on an object with these default surface settings.
pub(super) fn entry_surface(
    entry: Option<&SurfaceOverride>,
    object: &SurfaceFinish,
) -> SurfaceOverride {
    let mut s = entry.copied().unwrap_or_default();
    shield_surface(&mut s, object);
    s
}

/// Whether the material settings of a resolved finish (surface, relief, wear, rounding)
/// differ from the plain ones.
pub(super) fn has_material(f: &Finish) -> bool {
    let plain = Finish::default();
    let edges = EdgeFinish {
        wear: f.edges.wear,
        wear_tint: f.edges.wear_tint,
        wear_metallic: f.edges.wear_metallic,
        wear_roughness: f.edges.wear_roughness,
        round: f.edges.round,
        ..plain.edges
    };
    (f.surface, f.relief, edges) != (plain.surface, plain.relief, plain.edges)
}

/// Whether nothing shows this setting with these maps.
fn unused(maps: Maps, sec: &str, field: &str) -> bool {
    match (maps, sec) {
        // Painted light and tinted shadows: PBR maps leave them to the renderer.
        (Maps::Pbr, "edges") => matches!(field, "highlight" | "highlight_tint" | "crease_tint"),
        (Maps::Pbr, "ao") => field == "tint",
        (Maps::Pbr, _) => false,
        (Maps::Color, "surface" | "relief") => true,
        (Maps::Color, "edges") => field.starts_with("wear") || field == "round",
        (Maps::Color, _) => false,
    }
}

/// The settings of `ov` that have no effect with `maps`, as (section, field).
pub(super) fn unused_fields(
    maps: Maps,
    ov: &FinishOverride,
) -> impl Iterator<Item = (&'static str, &'static str)> {
    set_fields(ov).filter(move |(sec, field)| unused(maps, sec, field))
}

/// The warning for settings of `ov` that have no effect with `maps`. It names them and the
/// `maps` value that shows them.
pub(super) fn unused_warning(maps: Maps, ov: &FinishOverride) -> Option<String> {
    let names = unused_fields(maps, ov).map(|(sec, field)| format!("{sec}.{field}"));
    names_warning(maps, &names.collect::<Vec<_>>())
}

/// The same warning for settings already named as the tool's caller knows them.
pub(super) fn names_warning<S: AsRef<str>>(maps: Maps, names: &[S]) -> Option<String> {
    let (now, other) = match maps {
        Maps::Color => ("color", "pbr"),
        Maps::Pbr => ("pbr", "color"),
    };
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    (!names.is_empty()).then(|| {
        format!(
            "stored, but without effect while maps=\"{now}\": {}; set_paint_mode with maps=\"{other}\" shows them",
            names.join(", ")
        )
    })
}

/// At most this many warnings about fine relief in one response.
const FINE_SHOWN: usize = 5;

/// The warnings for relief too fine for the texture, the finest first.
pub(super) fn fine_warnings(fine: &[FineRelief]) -> Vec<String> {
    let mut out: Vec<String> = fine
        .iter()
        .take(FINE_SHOWN)
        .map(|f| {
            // Rounded down, or a line of 2.98 texels would seem to have the 3 it needs.
            let texels = match (f.texels * 10.0).floor() / 10.0 {
                t if t < 0.1 => "under 0.1".to_string(),
                t => format!("{t:.1}"),
            };
            let weights = f
                .weight
                .map(|w| format!("pack_uvs `weights` {{\"{}\":{w}}}", f.node));
            let fix = match (f.resolution, weights) {
                (0, None) => "no resolution up to 4096 is enough: make it wider".to_string(),
                (0, Some(w)) => format!(
                    "no resolution up to 4096 is enough alone: make it wider, or use 4096 with {w}"
                ),
                (r, None) => format!("resolution {r} is enough (bake_texture)"),
                (r, Some(w)) => format!("resolution {r} is enough (bake_texture), or {w}"),
            };
            format!(
                "relief too fine for the normal map: {} on node '{}', {texels} texels wide; {fix}",
                f.what, f.node
            )
        })
        .collect();
    if fine.len() > FINE_SHOWN {
        out.push(format!(
            "and {} more too fine for the normal map",
            fine.len() - FINE_SHOWN
        ));
    }
    out
}

/// The warning for nodes with relief whose scale changes how viewers show it, with the calls
/// that apply the scale to the mesh and keep the drawings in place.
pub(super) fn scale_warning(
    o: &Object,
    mirrored: &[String],
    stretched: &[String],
) -> Option<String> {
    let mut nodes: Vec<&String> = mirrored.iter().collect();
    nodes.extend(stretched.iter().filter(|n| !mirrored.contains(n)));
    if nodes.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    if !mirrored.is_empty() {
        out.push(format!(
            "relief on nodes mirrored by a negative scale: {}; viewers do not agree on it and some show it inverted",
            mirrored.join(", ")
        ));
    }
    if !stretched.is_empty() {
        out.push(format!(
            "relief on nodes with an uneven scale: {}; viewers show it too steep or too flat",
            stretched.join(", ")
        ));
    }

    let id = |n: &str| o.resolve_node(Some(n)).ok();
    let free = |name: &str| {
        let more = (2..).map(|i| format!("{name}_{i}"));
        let mut names = std::iter::once(name.to_string()).chain(more);
        names.find(|n| id(n).is_none()).unwrap_or_default()
    };
    let (even, copy) = (free("even"), free("copy"));
    // Any node inherits the scale of the root, so the new one has to undo it.
    let root = o.node(o.root());
    let mut add = json!({"object": o.name, "node": even});
    let s = root.scale;
    if s != Vec3::splat(s.x.abs()) {
        add["transform"] = json!({"scale": s.to_array().map(|v| digits4(1.0 / v))});
    }
    let mut calls = vec![("add_node", add)];
    // The root cannot be joined: a node that shares its mesh is, and the root is emptied.
    let of_root = nodes.iter().any(|n| **n == root.name);
    if of_root {
        let args = json!({"object": o.name, "source": root.name, "node": copy});
        calls.push(("instance_node", args));
    }
    let sources: Vec<&str> = nodes
        .iter()
        .map(|n| if **n == root.name { &copy } else { *n })
        .map(String::as_str)
        .collect();
    calls.push((
        "join_nodes",
        json!({"object": o.name, "target": even, "nodes": sources}),
    ));
    let mut notes = Vec::new();
    if nodes.len() > 1 {
        notes.push(
            "Joined nodes no longer move apart: give each part that moves a new node of its own"
                .to_string(),
        );
    }
    if let Some(mesh) = root.mesh.filter(|_| of_root) {
        let args = json!({"object": o.name, "node": root.name});
        if o.mesh_users(mesh).len() > 1 {
            calls.push(("make_unique", args.clone()));
        }
        let mut delete = args;
        delete["faces"] = json!({"all": true});
        calls.push(("delete", delete));
        if o.state.paint.decals.iter().any(|d| d.mesh == mesh) {
            notes.push(format!(
                "The drawings moved too: remove_decal those left on the empty '{}'",
                root.name
            ));
        }
    }
    let hidden = |n: &&String| id(n).is_some_and(|n| !o.effective_visible(n));
    if nodes.iter().any(hidden) {
        notes.push("Call set_visibility first: join_nodes leaves hidden nodes out".into());
    }
    let calls: Vec<String> = calls.iter().map(|(t, a)| format!("{t} {a}")).collect();
    let mut out = format!(
        "{}. To apply the scale to the mesh, call {}",
        out.join("; "),
        calls.join(", then ")
    );
    for n in notes {
        out.push_str(". ");
        out.push_str(&n);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_that_are_not_numbers_are_refused() {
        let nan = Some(f32::NAN);
        let s = SurfaceParam {
            roughness: nan,
            ..Default::default()
        };
        let e = s.to_override("surface.").unwrap_err();
        assert_eq!(e.code, fm_core::ErrorCode::InvalidArgument);
        assert!(e.message.starts_with("surface.roughness"), "{}", e.message);

        let mut p: SetFinishParams =
            serde_json::from_value(json!({"object": "o", "relief": {}, "edges": {}})).unwrap();
        assert!(p.to_override().unwrap().is_empty());
        p.relief.as_mut().unwrap().grain_scale = nan;
        assert!(p.to_override().is_err());
        p.relief = None;
        p.edges.as_mut().unwrap().round = nan;
        assert!(p.to_override().is_err());
    }
}
