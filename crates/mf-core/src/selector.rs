//! Face selectors (§13.3).

use crate::error::{ToolError, ToolResult};
use crate::idlist::IdList;
use crate::mesh::{FaceId, Mesh};
use crate::topology::Topology;
use glam::{Mat3, Mat4, Vec3};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeSet, VecDeque};

/// Coordinate space of a selector criterion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    #[default]
    World,
    Local,
}

/// Where `connected_to` stops growing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StopAt {
    SharpEdges,
    Seams,
    Groups,
    #[default]
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NormalCriterion {
    pub direction: [f32; 3],
    #[serde(default = "default_angle")]
    pub max_angle_deg: f32,
    #[serde(default)]
    pub space: Space,
}

fn default_angle() -> f32 {
    30.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PositionCriterion {
    pub axis: Axis,
    #[serde(default)]
    pub min: Option<f32>,
    #[serde(default)]
    pub max: Option<f32>,
    #[serde(default)]
    pub space: Space,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn index(self) -> usize {
        match self {
            Axis::X => 0,
            Axis::Y => 1,
            Axis::Z => 2,
        }
    }
    pub fn unit(self) -> Vec3 {
        match self {
            Axis::X => Vec3::X,
            Axis::Y => Vec3::Y,
            Axis::Z => Vec3::Z,
        }
    }
}

/// A face selector. See the JSON Schema for the accepted forms.
#[derive(Debug, Clone, PartialEq)]
pub enum Selector {
    Faces(IdList),
    Group(String),
    All,
    Normal(NormalCriterion),
    ConnectedTo { face: FaceId, stop_at: StopAt },
    UvIslandOf(FaceId),
    Position(PositionCriterion),
    AllOf(Vec<Selector>),
    AnyOf(Vec<Selector>),
    Not(Box<Selector>),
}

fn bad(msg: impl Into<String>) -> ToolError {
    ToolError::invalid(msg).hint(
        "a selector is one of {\"faces\":\"1-4\"}, {\"group\":\"roof\"}, {\"all\":true}, \
{\"normal\":{\"direction\":[0,1,0],\"max_angle_deg\":30}}, {\"connected_to\":12,\"stop_at\":\"sharp_edges\"}, \
{\"uv_island_of\":12}, {\"position\":{\"axis\":\"y\",\"min\":1.5}}, {\"all_of\":[...]}, {\"any_of\":[...]}, {\"not\":{...}}",
    )
}

impl Selector {
    /// Parse from JSON. A bare ID list (string / array / integer) means `{"faces": ...}`.
    pub fn from_value(v: &Value) -> ToolResult<Selector> {
        match v {
            Value::String(_) | Value::Array(_) | Value::Number(_) => {
                let l: IdList =
                    serde_json::from_value(v.clone()).map_err(|e| bad(e.to_string()))?;
                return Ok(Selector::Faces(l));
            }
            Value::Object(_) => {}
            _ => return Err(bad("selector must be a JSON object")),
        }
        let m = v.as_object().unwrap();
        let keys: Vec<&str> = m.keys().map(|k| k.as_str()).collect();
        let only = |allowed: &[&str]| -> ToolResult<()> {
            for k in &keys {
                if !allowed.contains(k) {
                    return Err(bad(format!("unexpected key '{k}' in selector")));
                }
            }
            Ok(())
        };
        let de = |k: &str| -> ToolResult<Value> { Ok(m.get(k).cloned().unwrap_or(Value::Null)) };
        if m.contains_key("faces") {
            only(&["faces"])?;
            let l: IdList =
                serde_json::from_value(de("faces")?).map_err(|e| bad(format!("faces: {e}")))?;
            Ok(Selector::Faces(l))
        } else if m.contains_key("group") {
            only(&["group"])?;
            match de("group")? {
                Value::String(s) => Ok(Selector::Group(s)),
                _ => Err(bad("group must be a string")),
            }
        } else if m.contains_key("all") {
            only(&["all"])?;
            match de("all")? {
                Value::Bool(true) => Ok(Selector::All),
                _ => Err(bad("use {\"all\": true}")),
            }
        } else if m.contains_key("normal") {
            only(&["normal"])?;
            let c: NormalCriterion =
                serde_json::from_value(de("normal")?).map_err(|e| bad(format!("normal: {e}")))?;
            Ok(Selector::Normal(c))
        } else if m.contains_key("connected_to") {
            only(&["connected_to", "stop_at"])?;
            let face: FaceId = serde_json::from_value(de("connected_to")?)
                .map_err(|e| bad(format!("connected_to: {e}")))?;
            let stop_at: StopAt = match m.get("stop_at") {
                None | Some(Value::Null) => StopAt::None,
                Some(v) => {
                    serde_json::from_value(v.clone()).map_err(|e| bad(format!("stop_at: {e}")))?
                }
            };
            Ok(Selector::ConnectedTo { face, stop_at })
        } else if m.contains_key("uv_island_of") {
            only(&["uv_island_of"])?;
            let f: FaceId = serde_json::from_value(de("uv_island_of")?)
                .map_err(|e| bad(format!("uv_island_of: {e}")))?;
            Ok(Selector::UvIslandOf(f))
        } else if m.contains_key("position") {
            only(&["position"])?;
            let c: PositionCriterion = serde_json::from_value(de("position")?)
                .map_err(|e| bad(format!("position: {e}")))?;
            Ok(Selector::Position(c))
        } else if m.contains_key("all_of") || m.contains_key("any_of") {
            let key = if m.contains_key("all_of") {
                "all_of"
            } else {
                "any_of"
            };
            only(&[key])?;
            let Value::Array(items) = de(key)? else {
                return Err(bad(format!("{key} must be an array")));
            };
            let subs = items
                .iter()
                .map(Selector::from_value)
                .collect::<ToolResult<Vec<_>>>()?;
            Ok(if key == "all_of" {
                Selector::AllOf(subs)
            } else {
                Selector::AnyOf(subs)
            })
        } else if m.contains_key("not") {
            only(&["not"])?;
            Ok(Selector::Not(Box::new(Selector::from_value(&de("not")?)?)))
        } else {
            Err(bad("empty or unknown selector"))
        }
    }

    /// Evaluate against a mesh. `world` maps the mesh's local space to world space.
    pub fn eval(&self, mesh: &Mesh, world: Mat4) -> ToolResult<BTreeSet<FaceId>> {
        let mut ctx = EvalCtx {
            mesh,
            world,
            topo: None,
        };
        ctx.eval(self)
    }

    /// Evaluate and fail with NOT_FOUND-style INVALID_ARGUMENT if nothing matches.
    pub fn eval_nonempty(&self, mesh: &Mesh, world: Mat4) -> ToolResult<BTreeSet<FaceId>> {
        let s = self.eval(mesh, world)?;
        if s.is_empty() {
            return Err(ToolError::invalid("the selector matched no faces")
                .hint("check it with select_faces, or look at render_ids to find face IDs"));
        }
        Ok(s)
    }
}

struct EvalCtx<'a> {
    mesh: &'a Mesh,
    world: Mat4,
    topo: Option<Topology>,
}

impl EvalCtx<'_> {
    fn topo(&mut self) -> &Topology {
        if self.topo.is_none() {
            self.topo = Some(Topology::new(self.mesh));
        }
        self.topo.as_ref().unwrap()
    }

    fn check_face(&self, f: FaceId) -> ToolResult<()> {
        self.mesh.get_face(f).map(|_| ())
    }

    fn eval(&mut self, s: &Selector) -> ToolResult<BTreeSet<FaceId>> {
        let mesh = self.mesh;
        Ok(match s {
            Selector::Faces(l) => {
                for &f in &l.0 {
                    self.check_face(f)?;
                }
                l.0.iter().copied().collect()
            }
            Selector::Group(g) => mesh.groups.get(g).cloned().ok_or_else(|| {
                ToolError::not_found(format!("group '{g}' does not exist"))
                    .hint("call list_groups to see the groups of this node")
            })?,
            Selector::All => mesh.face_ids().into_iter().collect(),
            Selector::Normal(c) => {
                let dir = Vec3::from(c.direction).normalize_or_zero();
                if dir == Vec3::ZERO {
                    return Err(bad("normal.direction must be a non-zero vector"));
                }
                let cos = c.max_angle_deg.clamp(0.0, 180.0).to_radians().cos();
                let nm = Mat3::from_mat4(self.world).inverse().transpose();
                mesh.faces()
                    .filter(|(_, f)| {
                        let mut n = mesh.face_normal(f);
                        if c.space == Space::World {
                            n = (nm * n).normalize_or_zero();
                        }
                        n != Vec3::ZERO && n.dot(dir) >= cos - 1e-6
                    })
                    .map(|(i, _)| i)
                    .collect()
            }
            Selector::Position(c) => {
                if c.min.is_none() && c.max.is_none() {
                    return Err(bad("position needs min, max or both"));
                }
                let i = c.axis.index();
                mesh.faces()
                    .filter(|(_, f)| {
                        let mut p = mesh.face_centroid(f);
                        if c.space == Space::World {
                            p = self.world.transform_point3(p);
                        }
                        let v = p[i];
                        c.min.is_none_or(|m| v >= m - 1e-6) && c.max.is_none_or(|m| v <= m + 1e-6)
                    })
                    .map(|(i, _)| i)
                    .collect()
            }
            Selector::ConnectedTo { face, stop_at } => {
                self.check_face(*face)?;
                let stop = *stop_at;
                let start_groups: Vec<String> = mesh
                    .groups_of(*face)
                    .into_iter()
                    .map(String::from)
                    .collect();
                let topo = self.topo().clone();
                let mut seen = BTreeSet::from([*face]);
                let mut q = VecDeque::from([*face]);
                while let Some(f) = q.pop_front() {
                    let fc = mesh.face(f).unwrap();
                    for (a, b) in fc.half_edges() {
                        let blocked = match stop {
                            StopAt::SharpEdges => mesh.edge_between(a, b).is_some_and(|e| e.sharp),
                            StopAt::Seams => mesh.edge_between(a, b).is_some_and(|e| e.seam),
                            _ => false,
                        };
                        if blocked {
                            continue;
                        }
                        for g in topo.edge_faces(a, b) {
                            if seen.contains(&g) {
                                continue;
                            }
                            if stop == StopAt::Groups {
                                let gg: Vec<&str> = mesh.groups_of(g);
                                if gg != start_groups.iter().map(|s| s.as_str()).collect::<Vec<_>>()
                                {
                                    continue;
                                }
                            }
                            seen.insert(g);
                            q.push_back(g);
                        }
                    }
                }
                seen
            }
            Selector::UvIslandOf(f) => {
                self.check_face(*f)?;
                let islands = uv_islands(mesh);
                islands.into_iter().find(|i| i.contains(f)).ok_or_else(|| {
                    ToolError::new(crate::ErrorCode::MissingUvs, format!("face {f} has no UVs"))
                        .hint("call unwrap on this node first")
                })?
            }
            Selector::AllOf(v) => {
                let mut acc: Option<BTreeSet<FaceId>> = None;
                for s in v {
                    let r = self.eval(s)?;
                    acc = Some(match acc {
                        None => r,
                        Some(a) => a.intersection(&r).copied().collect(),
                    });
                }
                acc.unwrap_or_default()
            }
            Selector::AnyOf(v) => {
                let mut acc = BTreeSet::new();
                for s in v {
                    acc.extend(self.eval(s)?);
                }
                acc
            }
            Selector::Not(s) => {
                let r = self.eval(s)?;
                mesh.face_ids()
                    .into_iter()
                    .filter(|f| !r.contains(f))
                    .collect()
            }
        })
    }
}

/// UV islands: faces with UVs connected through edges whose two corners share
/// UVs on both sides and that are not marked as seams. Sorted by smallest face ID.
pub fn uv_islands(mesh: &Mesh) -> Vec<BTreeSet<FaceId>> {
    let topo = Topology::new(mesh);
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let uv_of = |f: FaceId, v: u32| -> Option<glam::Vec2> {
        let face = mesh.face(f)?;
        let c = face.corner_of(v)?;
        face.uvs.as_ref().map(|u| u[c])
    };
    for (fid, f) in mesh.faces() {
        if f.uvs.is_none() || seen.contains(&fid) {
            continue;
        }
        let mut island = BTreeSet::from([fid]);
        seen.insert(fid);
        let mut q = VecDeque::from([fid]);
        while let Some(g) = q.pop_front() {
            let gf = mesh.face(g).unwrap();
            for (a, b) in gf.half_edges() {
                if mesh.edge_between(a, b).is_some_and(|e| e.seam) {
                    continue;
                }
                for h in topo.edge_faces(a, b) {
                    if seen.contains(&h) || mesh.face(h).is_none_or(|x| x.uvs.is_none()) {
                        continue;
                    }
                    let same = |v| match (uv_of(g, v), uv_of(h, v)) {
                        (Some(p), Some(q)) => p.distance(q) < 1e-6,
                        _ => false,
                    };
                    if same(a) && same(b) {
                        seen.insert(h);
                        island.insert(h);
                        q.push_back(h);
                    }
                }
            }
        }
        out.push(island);
    }
    out
}

impl<'de> Deserialize<'de> for Selector {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        Selector::from_value(&v).map_err(|e| serde::de::Error::custom(e.message))
    }
}

impl Serialize for Selector {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(s)
    }
}

impl Selector {
    pub fn to_value(&self) -> Value {
        use serde_json::json;
        match self {
            Selector::Faces(l) => json!({ "faces": l }),
            Selector::Group(g) => json!({ "group": g }),
            Selector::All => json!({ "all": true }),
            Selector::Normal(c) => json!({ "normal": c }),
            Selector::ConnectedTo { face, stop_at } => {
                json!({ "connected_to": face, "stop_at": stop_at })
            }
            Selector::UvIslandOf(f) => json!({ "uv_island_of": f }),
            Selector::Position(c) => json!({ "position": c }),
            Selector::AllOf(v) => {
                json!({ "all_of": v.iter().map(|s| s.to_value()).collect::<Vec<_>>() })
            }
            Selector::AnyOf(v) => {
                json!({ "any_of": v.iter().map(|s| s.to_value()).collect::<Vec<_>>() })
            }
            Selector::Not(s) => json!({ "not": s.to_value() }),
        }
    }
}

impl JsonSchema for Selector {
    fn schema_name() -> Cow<'static, str> {
        "Selector".into()
    }
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "Face selector. Forms: {\"faces\":\"12-16\"} | {\"group\":\"roof\"} | {\"all\":true} | \
        {\"normal\":{\"direction\":[0,1,0],\"max_angle_deg\":30,\"space\":\"world\"}} | \
        {\"connected_to\":12,\"stop_at\":\"sharp_edges|seams|groups|none\"} | {\"uv_island_of\":12} | \
        {\"position\":{\"axis\":\"y\",\"min\":1.5,\"max\":null,\"space\":\"world\"}} | \
        {\"all_of\":[...]} | {\"any_of\":[...]} | {\"not\":{...}}. A bare ID list like \"12-16\" means {\"faces\":\"12-16\"}. \
        Space defaults to world.",
            "anyOf": [
                { "type": "object" },
                { "type": "string" },
                { "type": "array", "items": { "type": "integer", "minimum": 0 } },
                { "type": "integer", "minimum": 0 }
            ]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::create_box;
    use serde_json::json;

    fn cube() -> Mesh {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0, 1.0, 1.0], [2, 2, 2]).unwrap();
        m
    }

    #[test]
    fn normal_and_position() {
        let m = cube();
        let s =
            Selector::from_value(&json!({"normal": {"direction": [0, 1, 0], "max_angle_deg": 10}}))
                .unwrap();
        assert_eq!(s.eval(&m, Mat4::IDENTITY).unwrap().len(), 4);
        let s = Selector::from_value(&json!({"position": {"axis": "y", "min": 0.4}})).unwrap();
        assert_eq!(s.eval(&m, Mat4::IDENTITY).unwrap().len(), 4);
    }

    #[test]
    fn combinators_and_shortcut() {
        let m = cube();
        let s = Selector::from_value(
            &json!({"not": {"normal": {"direction": [0, 1, 0], "max_angle_deg": 10}}}),
        )
        .unwrap();
        assert_eq!(s.eval(&m, Mat4::IDENTITY).unwrap().len(), 20);
        let s = Selector::from_value(&json!("0-3")).unwrap();
        assert_eq!(s.eval(&m, Mat4::IDENTITY).unwrap().len(), 4);
        let s = Selector::from_value(&json!({"connected_to": 0})).unwrap();
        assert_eq!(s.eval(&m, Mat4::IDENTITY).unwrap().len(), 24);
    }

    #[test]
    fn errors() {
        let m = cube();
        assert!(Selector::from_value(&json!({"bogus": 1})).is_err());
        assert!(Selector::from_value(&json!({"faces": "1", "group": "x"})).is_err());
        let e = Selector::from_value(&json!({"faces": "999"}))
            .unwrap()
            .eval(&m, Mat4::IDENTITY)
            .unwrap_err();
        assert_eq!(e.code, crate::ErrorCode::NotFound);
    }
}
