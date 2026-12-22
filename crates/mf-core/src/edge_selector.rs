//! Edge selectors: pick edges by geometry or by relation to faces, instead of
//! listing vertex pairs.

use crate::error::{ToolError, ToolResult};
use crate::idlist::{EdgeRef, IdList};
use crate::mesh::{Mesh, VertId, edge_key};
use crate::selector::{PositionCriterion, Selector, Space};
use crate::topology::Topology;
use glam::{Mat3, Mat4, Vec3};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Which edge flag `{"flag": ...}` tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeFlag {
    Sharp,
    Seam,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParallelCriterion {
    pub axis: [f32; 3],
    #[serde(default = "ten")]
    pub max_angle_deg: f32,
    #[serde(default)]
    pub space: Space,
}

fn ten() -> f32 {
    10.0
}

/// An edge selector.
#[derive(Debug, Clone, PartialEq)]
pub enum EdgeSelector {
    /// Explicit edges.
    Edges(Vec<EdgeRef>),
    /// Every edge.
    All,
    /// Edges between two faces whose normals differ by more than this angle (degrees).
    SharperThan(f32),
    /// Edges used by one face only.
    Boundary,
    /// Every edge of the selected faces.
    OfFaces(Selector),
    /// The outline of the selected faces: edges with exactly one selected face.
    BorderOf(Selector),
    /// Edges (nearly) parallel to an axis.
    ParallelTo(ParallelCriterion),
    /// Edges carrying a flag.
    Flag(EdgeFlag),
    /// Edges whose midpoint is in a range along an axis.
    Position(PositionCriterion),
    AllOf(Vec<EdgeSelector>),
    AnyOf(Vec<EdgeSelector>),
    Not(Box<EdgeSelector>),
}

pub const EDGE_SELECTOR_FORMS: &str = "{\"sharper_than\":30} | {\"boundary\":true} | {\"all\":true} | \
{\"of_faces\":<face selector>} | {\"border_of\":<face selector>} | \
{\"parallel_to\":{\"axis\":[0,1,0],\"max_angle_deg\":10,\"space\":\"world\"}} | {\"flag\":\"sharp\"|\"seam\"} | \
{\"position\":{\"axis\":\"y\",\"min\":0.5}} | {\"edges\":[[a,b],...]} | {\"all_of\":[...]} | {\"any_of\":[...]} | {\"not\":{...}}";

fn bad(msg: impl Into<String>) -> ToolError {
    ToolError::invalid(msg).hint(format!("an edge selector is one of {EDGE_SELECTOR_FORMS}"))
}

impl EdgeSelector {
    /// Parse an edge selector object.
    pub fn from_value(v: &Value) -> ToolResult<EdgeSelector> {
        let Some(m) = v.as_object() else {
            return Err(bad("an edge selector must be a JSON object"));
        };
        if m.len() != 1 {
            return Err(bad(format!(
                "an edge selector has exactly one key (got {})",
                m.len()
            )));
        }
        let (k, val) = m.iter().next().unwrap();
        let number = |what: &str| -> ToolResult<f32> {
            val.as_f64()
                .map(|x| x as f32)
                .filter(|x| x.is_finite())
                .ok_or_else(|| bad(format!("{what} must be a number")))
        };
        let list = |what: &str| -> ToolResult<Vec<EdgeSelector>> {
            let Value::Array(items) = val else {
                return Err(bad(format!("{what} must be an array")));
            };
            items.iter().map(EdgeSelector::from_value).collect()
        };
        Ok(match k.as_str() {
            "edges" => {
                let refs: Vec<EdgeRef> = match val {
                    Value::String(s) => IdList::parse(s)?.0.into_iter().map(EdgeRef::Id).collect(),
                    _ => serde_json::from_value(val.clone())
                        .map_err(|e| bad(format!("edges: {e}")))?,
                };
                EdgeSelector::Edges(refs)
            }
            "all" => match val {
                Value::Bool(true) => EdgeSelector::All,
                _ => return Err(bad("use {\"all\": true}")),
            },
            "sharper_than" => {
                let a = number("sharper_than")?;
                if !(0.0..180.0).contains(&a) {
                    return Err(bad("sharper_than must be an angle in degrees in [0, 180)"));
                }
                EdgeSelector::SharperThan(a)
            }
            "boundary" => match val {
                Value::Bool(true) => EdgeSelector::Boundary,
                _ => return Err(bad("use {\"boundary\": true}")),
            },
            "of_faces" => EdgeSelector::OfFaces(Selector::from_value(val)?),
            "border_of" => EdgeSelector::BorderOf(Selector::from_value(val)?),
            "parallel_to" => {
                let c: ParallelCriterion = serde_json::from_value(val.clone())
                    .map_err(|e| bad(format!("parallel_to: {e}")))?;
                if Vec3::from(c.axis).length_squared() < 1e-12 || !Vec3::from(c.axis).is_finite() {
                    return Err(bad("parallel_to.axis must be a non-zero vector"));
                }
                EdgeSelector::ParallelTo(c)
            }
            "flag" => EdgeSelector::Flag(
                serde_json::from_value(val.clone())
                    .map_err(|_| bad("flag must be \"sharp\" or \"seam\""))?,
            ),
            "position" => {
                let c: PositionCriterion = serde_json::from_value(val.clone())
                    .map_err(|e| bad(format!("position: {e}")))?;
                if c.min.is_none() && c.max.is_none() {
                    return Err(bad("position needs min, max or both"));
                }
                EdgeSelector::Position(c)
            }
            "all_of" => EdgeSelector::AllOf(list("all_of")?),
            "any_of" => EdgeSelector::AnyOf(list("any_of")?),
            "not" => EdgeSelector::Not(Box::new(EdgeSelector::from_value(val)?)),
            other => return Err(bad(format!("unknown edge selector key '{other}'"))),
        })
    }

    pub fn to_value(&self) -> Value {
        match self {
            EdgeSelector::Edges(e) => json!({ "edges": e }),
            EdgeSelector::All => json!({ "all": true }),
            EdgeSelector::SharperThan(a) => json!({ "sharper_than": a }),
            EdgeSelector::Boundary => json!({ "boundary": true }),
            EdgeSelector::OfFaces(s) => json!({ "of_faces": s.to_value() }),
            EdgeSelector::BorderOf(s) => json!({ "border_of": s.to_value() }),
            EdgeSelector::ParallelTo(c) => json!({ "parallel_to": {
                "axis": c.axis, "max_angle_deg": c.max_angle_deg, "space": c.space } }),
            EdgeSelector::Flag(f) => {
                json!({ "flag": match f { EdgeFlag::Sharp => "sharp", EdgeFlag::Seam => "seam" } })
            }
            EdgeSelector::Position(c) => json!({ "position": c }),
            EdgeSelector::AllOf(v) => {
                json!({ "all_of": v.iter().map(|s| s.to_value()).collect::<Vec<_>>() })
            }
            EdgeSelector::AnyOf(v) => {
                json!({ "any_of": v.iter().map(|s| s.to_value()).collect::<Vec<_>>() })
            }
            EdgeSelector::Not(s) => json!({ "not": s.to_value() }),
        }
    }

    /// Evaluate to canonical vertex pairs. `world` maps the mesh's local space to world.
    pub fn eval(&self, mesh: &Mesh, world: Mat4) -> ToolResult<BTreeSet<(VertId, VertId)>> {
        let topo = Topology::new(mesh);
        eval(self, mesh, world, &topo)
    }

    /// Evaluate and fail if nothing matches.
    pub fn eval_nonempty(&self, mesh: &Mesh, world: Mat4) -> ToolResult<Vec<EdgeRef>> {
        let s = self.eval(mesh, world)?;
        if s.is_empty() {
            return Err(ToolError::invalid("the edge selector matched no edges").hint(
                "loosen the criteria (e.g. a smaller sharper_than angle), or check the mesh with render overlays edges",
            ));
        }
        Ok(s.into_iter().map(|(a, b)| EdgeRef::Pair([a, b])).collect())
    }
}

fn all_edges(mesh: &Mesh) -> BTreeSet<(VertId, VertId)> {
    mesh.edges().map(|(_, e)| (e.v[0], e.v[1])).collect()
}

fn eval(
    s: &EdgeSelector,
    mesh: &Mesh,
    world: Mat4,
    topo: &Topology,
) -> ToolResult<BTreeSet<(VertId, VertId)>> {
    let edges = || mesh.edges().map(|(_, e)| (e.v[0], e.v[1]));
    Ok(match s {
        EdgeSelector::Edges(refs) => {
            let mut out = BTreeSet::new();
            for &r in refs {
                let (_, [a, b]) = mesh.resolve_edge(r)?;
                out.insert(edge_key(a, b));
            }
            out
        }
        EdgeSelector::All => all_edges(mesh),
        EdgeSelector::SharperThan(deg) => {
            let cos = deg.to_radians().cos();
            edges()
                .filter(|&(a, b)| {
                    let f = topo.edge_faces(a, b);
                    if f.len() != 2 {
                        return false;
                    }
                    let n0 = mesh.face_normal(mesh.face(f[0]).unwrap());
                    let n1 = mesh.face_normal(mesh.face(f[1]).unwrap());
                    n0 != Vec3::ZERO && n1 != Vec3::ZERO && n0.dot(n1) < cos - 1e-6
                })
                .collect()
        }
        EdgeSelector::Boundary => edges()
            .filter(|&(a, b)| topo.edge_face_count(a, b) == 1)
            .collect(),
        EdgeSelector::OfFaces(sel) => {
            let faces = sel.eval(mesh, world)?;
            let mut out = BTreeSet::new();
            for f in faces {
                for (a, b) in mesh.face(f).unwrap().half_edges() {
                    out.insert(edge_key(a, b));
                }
            }
            out
        }
        EdgeSelector::BorderOf(sel) => {
            let faces = sel.eval(mesh, world)?;
            let mut out = BTreeSet::new();
            for &f in &faces {
                for (a, b) in mesh.face(f).unwrap().half_edges() {
                    let n = topo
                        .edge_faces(a, b)
                        .iter()
                        .filter(|g| faces.contains(g))
                        .count();
                    if n == 1 {
                        out.insert(edge_key(a, b));
                    }
                }
            }
            out
        }
        EdgeSelector::ParallelTo(c) => {
            let axis = Vec3::from(c.axis).normalize();
            let cos = c.max_angle_deg.clamp(0.0, 90.0).to_radians().cos();
            let lin = Mat3::from_mat4(world);
            edges()
                .filter(|&(a, b)| {
                    let mut d = mesh.vertex(b).unwrap() - mesh.vertex(a).unwrap();
                    if c.space == Space::World {
                        d = lin * d;
                    }
                    let d = d.normalize_or_zero();
                    d != Vec3::ZERO && d.dot(axis).abs() >= cos - 1e-6
                })
                .collect()
        }
        EdgeSelector::Flag(flag) => mesh
            .edges()
            .filter(|(_, e)| match flag {
                EdgeFlag::Sharp => e.sharp,
                EdgeFlag::Seam => e.seam,
            })
            .map(|(_, e)| (e.v[0], e.v[1]))
            .collect(),
        EdgeSelector::Position(c) => {
            let i = c.axis.index();
            edges()
                .filter(|&(a, b)| {
                    let mut p = (mesh.vertex(a).unwrap() + mesh.vertex(b).unwrap()) * 0.5;
                    if c.space == Space::World {
                        p = world.transform_point3(p);
                    }
                    let v = p[i];
                    c.min.is_none_or(|m| v >= m - 1e-6) && c.max.is_none_or(|m| v <= m + 1e-6)
                })
                .collect()
        }
        EdgeSelector::AllOf(v) => {
            let mut acc: Option<BTreeSet<(VertId, VertId)>> = None;
            for s in v {
                let r = eval(s, mesh, world, topo)?;
                acc = Some(match acc {
                    None => r,
                    Some(a) => a.intersection(&r).copied().collect(),
                });
            }
            acc.unwrap_or_default()
        }
        EdgeSelector::AnyOf(v) => {
            let mut acc = BTreeSet::new();
            for s in v {
                acc.extend(eval(s, mesh, world, topo)?);
            }
            acc
        }
        EdgeSelector::Not(s) => {
            let r = eval(s, mesh, world, topo)?;
            all_edges(mesh).difference(&r).copied().collect()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::primitives::create_box;

    fn cube() -> Mesh {
        let mut m = Mesh::new();
        create_box(&mut m, Mat4::IDENTITY, [1.0, 2.0, 1.0], [1, 2, 1]).unwrap();
        m
    }

    fn sel(v: Value) -> EdgeSelector {
        EdgeSelector::from_value(&v).unwrap()
    }

    #[test]
    fn sharper_than_finds_the_box_outline() {
        let m = cube();
        // 12 box edges are 90°; the middle loop (from segments y=2) is flat.
        let e = sel(json!({"sharper_than": 30}))
            .eval(&m, Mat4::IDENTITY)
            .unwrap();
        assert_eq!(
            e.len(),
            12 + 4,
            "vertical edges are split in two by the middle loop"
        );
        let all = sel(json!({"all": true})).eval(&m, Mat4::IDENTITY).unwrap();
        assert_eq!(all.len(), m.edge_count());
    }

    #[test]
    fn parallel_and_combinators() {
        let m = cube();
        let vertical = sel(json!({"parallel_to": {"axis": [0, 1, 0]}}))
            .eval(&m, Mat4::IDENTITY)
            .unwrap();
        assert_eq!(vertical.len(), 8);
        let top_outline = sel(json!({"border_of": {"normal": {"direction": [0, 1, 0]}}}))
            .eval(&m, Mat4::IDENTITY)
            .unwrap();
        assert_eq!(top_outline.len(), 4);
        let horizontal_sharp = sel(json!({"all_of": [
            {"sharper_than": 45},
            {"not": {"parallel_to": {"axis": [0, 1, 0]}}}
        ]}))
        .eval(&m, Mat4::IDENTITY)
        .unwrap();
        assert_eq!(horizontal_sharp.len(), 8);
        let upper = sel(json!({"position": {"axis": "y", "min": 0.99}}))
            .eval(&m, Mat4::IDENTITY)
            .unwrap();
        assert_eq!(upper.len(), 4);
    }

    #[test]
    fn rejects_unknown_and_empty() {
        assert!(EdgeSelector::from_value(&json!({"sharpest": 1})).is_err());
        assert!(EdgeSelector::from_value(&json!({"boundary": true, "all": true})).is_err());
        let m = cube();
        assert!(
            sel(json!({"boundary": true}))
                .eval_nonempty(&m, Mat4::IDENTITY)
                .is_err()
        );
    }

    #[test]
    fn roundtrips_through_json() {
        let s = sel(json!({"any_of": [{"flag": "sharp"}, {"of_faces": {"group": "x"}}]}));
        assert_eq!(EdgeSelector::from_value(&s.to_value()).unwrap(), s);
    }
}
