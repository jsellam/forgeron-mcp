//! Objects as saved in format version 4 (before material maps), and their conversion.
//! postcard is not self-describing: the old layout has to be spelled out.
//!
//! What did not change since is shared with the current types: enums, which may only get
//! new variants at their end, and structs such as `Node`, `Mesh`, `AoFinish` or
//! `VariationFinish`, to be copied here before their fields change.

use crate::decal::{Decal, DecalFill, DecalGeom, DecalShape};
use crate::history::{Checkpoint, History};
use crate::object::{Counters, MeshId, Node, NodeId, Object, ObjectState};
use crate::paint::{
    AoFinish, AoOverride, BevelCurve, EdgeFinish, EdgeOverride, Falloff, Finish, FinishOverride,
    Maps, PaintData, PaintKind, PaintMode, PaintOp, Rgba, SurfaceOverride, VariationFinish,
    VariationOverride,
};
use fm_core::Mesh;
use glam::Mat4;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Deserialize)]
struct EdgeFinishV4 {
    highlight: f32,
    highlight_tint: Rgba,
    width: f32,
    crease: f32,
    crease_tint: Rgba,
    angle: f32,
    irregularity: f32,
    falloff: Falloff,
}

#[derive(Deserialize)]
struct EdgeOverrideV4 {
    highlight: Option<f32>,
    highlight_tint: Option<Rgba>,
    width: Option<f32>,
    crease: Option<f32>,
    crease_tint: Option<Rgba>,
    angle: Option<f32>,
    irregularity: Option<f32>,
    falloff: Option<Falloff>,
}

#[derive(Deserialize)]
pub(crate) struct FinishV4 {
    edges: EdgeFinishV4,
    ao: AoFinish,
    variation: VariationFinish,
}

#[derive(Deserialize)]
struct FinishOverrideV4 {
    edges: EdgeOverrideV4,
    ao: AoOverride,
    variation: VariationOverride,
}

#[derive(Deserialize)]
pub(crate) struct PaintOpV4 {
    node: Option<NodeId>,
    kind: PaintKind,
    finish: FinishOverrideV4,
}

#[derive(Deserialize)]
pub(crate) struct PaintV4 {
    pub(crate) mode: PaintMode,
    pub(crate) palette: Vec<Rgba>,
    pub(crate) ops: Vec<PaintOpV4>,
    pub(crate) resolution: u32,
    pub(crate) padding: u32,
    pub(crate) finish: FinishV4,
    pub(crate) decals: Vec<DecalV4>,
}

#[derive(Deserialize)]
struct DecalShapeV4 {
    id: Option<String>,
    geom: DecalGeom,
    fill: DecalFill,
    opacity: f32,
    softness: f32,
    clip: Option<u16>,
    flip: bool,
}

#[derive(Deserialize)]
pub(crate) struct DecalV4 {
    name: String,
    mesh: MeshId,
    to_decal: Mat4,
    mirrored: Option<Mat4>,
    depth: f32,
    max_angle: f32,
    shapes: Vec<DecalShapeV4>,
}

#[derive(Deserialize)]
pub(crate) struct StateV4 {
    pub(crate) nodes: BTreeMap<NodeId, Node>,
    pub(crate) root: NodeId,
    pub(crate) meshes: BTreeMap<MeshId, Arc<Mesh>>,
    pub(crate) paint: PaintV4,
}

#[derive(Deserialize)]
pub(crate) struct CheckpointV4 {
    pub(crate) state: StateV4,
    pub(crate) version: u64,
}

#[derive(Deserialize)]
pub(crate) struct HistoryV4 {
    pub(crate) checkpoints: BTreeMap<String, CheckpointV4>,
}

#[derive(Deserialize)]
pub struct ObjectV4 {
    pub(crate) name: String,
    pub(crate) state: StateV4,
    pub(crate) version: u64,
    pub(crate) counters: Counters,
    pub(crate) history: HistoryV4,
}

impl From<EdgeFinishV4> for EdgeFinish {
    fn from(e: EdgeFinishV4) -> EdgeFinish {
        EdgeFinish {
            highlight: e.highlight,
            highlight_tint: e.highlight_tint,
            width: e.width,
            crease: e.crease,
            crease_tint: e.crease_tint,
            angle: e.angle,
            irregularity: e.irregularity,
            falloff: e.falloff,
            ..Default::default()
        }
    }
}

impl From<EdgeOverrideV4> for EdgeOverride {
    fn from(e: EdgeOverrideV4) -> EdgeOverride {
        EdgeOverride {
            highlight: e.highlight,
            highlight_tint: e.highlight_tint,
            width: e.width,
            crease: e.crease,
            crease_tint: e.crease_tint,
            angle: e.angle,
            irregularity: e.irregularity,
            falloff: e.falloff,
            ..Default::default()
        }
    }
}

impl From<FinishV4> for Finish {
    fn from(f: FinishV4) -> Finish {
        Finish {
            edges: f.edges.into(),
            ao: f.ao,
            variation: f.variation,
            ..Default::default()
        }
    }
}

impl From<FinishOverrideV4> for FinishOverride {
    fn from(f: FinishOverrideV4) -> FinishOverride {
        FinishOverride {
            edges: f.edges.into(),
            ao: f.ao,
            variation: f.variation,
            ..Default::default()
        }
    }
}

impl From<PaintOpV4> for PaintOp {
    fn from(op: PaintOpV4) -> PaintOp {
        PaintOp {
            node: op.node,
            kind: op.kind,
            finish: op.finish.into(),
        }
    }
}

impl From<DecalShapeV4> for DecalShape {
    fn from(s: DecalShapeV4) -> DecalShape {
        DecalShape {
            id: s.id,
            geom: s.geom,
            fill: Some(s.fill),
            opacity: s.opacity,
            softness: s.softness,
            clip: s.clip,
            flip: s.flip,
            height: 0.0,
            bevel: 0.0,
            bevel_curve: BevelCurve::default(),
            surface: SurfaceOverride::default(),
        }
    }
}

impl From<DecalV4> for Decal {
    fn from(d: DecalV4) -> Decal {
        Decal {
            name: d.name,
            mesh: d.mesh,
            to_decal: d.to_decal,
            mirrored: d.mirrored,
            depth: d.depth,
            max_angle: d.max_angle,
            shapes: d.shapes.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<PaintV4> for PaintData {
    fn from(p: PaintV4) -> PaintData {
        PaintData {
            mode: p.mode,
            palette: p.palette,
            ops: p.ops.into_iter().map(Into::into).collect(),
            resolution: p.resolution,
            padding: p.padding,
            finish: p.finish.into(),
            decals: p.decals.into_iter().map(Into::into).collect(),
            maps: Maps::Color,
            palette_surface: BTreeMap::new(),
        }
    }
}

impl From<StateV4> for ObjectState {
    fn from(s: StateV4) -> ObjectState {
        ObjectState {
            nodes: s.nodes,
            root: s.root,
            meshes: s.meshes,
            paint: s.paint.into(),
        }
    }
}

impl From<CheckpointV4> for Checkpoint {
    fn from(c: CheckpointV4) -> Checkpoint {
        Checkpoint {
            state: c.state.into(),
            version: c.version,
        }
    }
}

impl From<ObjectV4> for Object {
    fn from(o: ObjectV4) -> Object {
        let checkpoints = o.history.checkpoints.into_iter();
        Object {
            name: o.name,
            state: o.state.into(),
            version: o.version,
            counters: o.counters,
            history: History {
                checkpoints: checkpoints.map(|(n, c)| (n, c.into())).collect(),
                ..Default::default()
            },
            owner: None,
            owner_seen: None,
            bake_cache: Default::default(),
            ao_cache: Default::default(),
            images: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The object-level finish of the recorded files only holds defaults, which a field
    /// mapped to the wrong one would not change.
    #[test]
    fn an_old_finish_keeps_every_field() {
        let [highlight_tint, crease_tint, tint] = [1, 2, 3].map(|i| Rgba([i, i, i, 255]));
        let ao = AoFinish {
            strength: 0.1,
            radius: 0.2,
            tint,
        };
        let variation = VariationFinish {
            hue: 0.11,
            value: 0.12,
            scale: 0.13,
        };
        let old = FinishV4 {
            edges: EdgeFinishV4 {
                highlight: 0.4,
                highlight_tint,
                width: 0.5,
                crease: 0.6,
                crease_tint,
                angle: 70.0,
                irregularity: 0.8,
                falloff: Falloff::Soft,
            },
            ao,
            variation,
        };
        let edges = EdgeFinish {
            highlight: 0.4,
            highlight_tint,
            width: 0.5,
            crease: 0.6,
            crease_tint,
            angle: 70.0,
            irregularity: 0.8,
            falloff: Falloff::Soft,
            ..Default::default()
        };
        let expected = Finish {
            edges,
            ao,
            variation,
            ..Default::default()
        };
        assert_eq!(Finish::from(old), expected);
    }
}
