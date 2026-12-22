//! Objects as saved in format version 3 (before decals), and their conversion.
//! postcard is not self-describing: the old layout has to be spelled out.

use crate::history::{Checkpoint, History};
use crate::object::{Counters, MeshId, Node, NodeId, Object, ObjectState};
use crate::paint::{Finish, PaintData, PaintMode, PaintOp, Rgba};
use mf_core::Mesh;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Serialize, Deserialize)]
struct PaintV3 {
    mode: PaintMode,
    palette: Vec<Rgba>,
    ops: Vec<PaintOp>,
    resolution: u32,
    padding: u32,
    finish: Finish,
}

#[derive(Serialize, Deserialize)]
struct StateV3 {
    nodes: BTreeMap<NodeId, Node>,
    root: NodeId,
    meshes: BTreeMap<MeshId, Arc<Mesh>>,
    paint: PaintV3,
}

#[derive(Serialize, Deserialize)]
struct CheckpointV3 {
    state: StateV3,
    version: u64,
}

#[derive(Serialize, Deserialize)]
struct HistoryV3 {
    checkpoints: BTreeMap<String, CheckpointV3>,
}

#[derive(Serialize, Deserialize)]
pub struct ObjectV3 {
    name: String,
    state: StateV3,
    version: u64,
    counters: Counters,
    history: HistoryV3,
}

impl From<StateV3> for ObjectState {
    fn from(s: StateV3) -> ObjectState {
        let p = s.paint;
        ObjectState {
            nodes: s.nodes,
            root: s.root,
            meshes: s.meshes,
            paint: PaintData {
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

impl From<ObjectV3> for Object {
    fn from(o: ObjectV3) -> Object {
        let checkpoints = o
            .history
            .checkpoints
            .into_iter()
            .map(|(name, c)| {
                let c = Checkpoint {
                    state: c.state.into(),
                    version: c.version,
                };
                (name, c)
            })
            .collect();
        Object {
            name: o.name,
            state: o.state.into(),
            version: o.version,
            counters: o.counters,
            history: History {
                checkpoints,
                ..Default::default()
            },
            owner: None,
            owner_seen: None,
            bake_cache: Default::default(),
            ao_cache: Default::default(),
        }
    }
}

/// The version 3 form of an object, without its decals (to test the conversion).
#[doc(hidden)]
pub fn downgrade(o: &Object) -> ObjectV3 {
    fn state(s: &ObjectState) -> StateV3 {
        let p = s.paint.clone();
        StateV3 {
            nodes: s.nodes.clone(),
            root: s.root,
            meshes: s.meshes.clone(),
            paint: PaintV3 {
                mode: p.mode,
                palette: p.palette,
                ops: p.ops,
                resolution: p.resolution,
                padding: p.padding,
                finish: p.finish,
            },
        }
    }
    ObjectV3 {
        name: o.name.clone(),
        state: state(&o.state),
        version: o.version,
        counters: o.counters.clone(),
        history: HistoryV3 {
            checkpoints: o
                .history
                .checkpoints
                .iter()
                .map(|(n, c)| {
                    let c = CheckpointV3 {
                        state: state(&c.state),
                        version: c.version,
                    };
                    (n.clone(), c)
                })
                .collect(),
        },
    }
}
