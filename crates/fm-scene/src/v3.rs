//! Objects as saved in format version 3 (before decals), converted to version 4.

use crate::object::{Counters, MeshId, Node, NodeId};
use crate::paint::{PaintMode, Rgba};
use crate::v4::{CheckpointV4, FinishV4, HistoryV4, ObjectV4, PaintOpV4, PaintV4, StateV4};
use fm_core::Mesh;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Deserialize)]
struct PaintV3 {
    mode: PaintMode,
    palette: Vec<Rgba>,
    ops: Vec<PaintOpV4>,
    resolution: u32,
    padding: u32,
    finish: FinishV4,
}

#[derive(Deserialize)]
struct StateV3 {
    nodes: BTreeMap<NodeId, Node>,
    root: NodeId,
    meshes: BTreeMap<MeshId, Arc<Mesh>>,
    paint: PaintV3,
}

#[derive(Deserialize)]
struct CheckpointV3 {
    state: StateV3,
    version: u64,
}

#[derive(Deserialize)]
struct HistoryV3 {
    checkpoints: BTreeMap<String, CheckpointV3>,
}

#[derive(Deserialize)]
pub struct ObjectV3 {
    name: String,
    state: StateV3,
    version: u64,
    counters: Counters,
    history: HistoryV3,
}

impl From<StateV3> for StateV4 {
    fn from(s: StateV3) -> StateV4 {
        let p = s.paint;
        StateV4 {
            nodes: s.nodes,
            root: s.root,
            meshes: s.meshes,
            paint: PaintV4 {
                mode: p.mode,
                palette: p.palette,
                ops: p.ops,
                resolution: p.resolution,
                padding: p.padding,
                finish: p.finish,
                decals: Vec::new(),
            },
        }
    }
}

impl From<CheckpointV3> for CheckpointV4 {
    fn from(c: CheckpointV3) -> CheckpointV4 {
        CheckpointV4 {
            state: c.state.into(),
            version: c.version,
        }
    }
}

impl From<ObjectV3> for ObjectV4 {
    fn from(o: ObjectV3) -> ObjectV4 {
        let checkpoints = o.history.checkpoints.into_iter();
        ObjectV4 {
            name: o.name,
            state: o.state.into(),
            version: o.version,
            counters: o.counters,
            history: HistoryV4 {
                checkpoints: checkpoints.map(|(n, c)| (n, c.into())).collect(),
            },
        }
    }
}
