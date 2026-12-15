//! Per-object undo / redo and named checkpoints (§7).

use crate::object::ObjectState;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

pub const DEFAULT_UNDO_LIMIT: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    pub state: ObjectState,
    /// Object version when the checkpoint was taken.
    pub version: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct History {
    /// Undo stack (in memory only).
    #[serde(skip)]
    pub undo: VecDeque<ObjectState>,
    #[serde(skip)]
    pub redo: Vec<ObjectState>,
    /// Named checkpoints (persisted).
    pub checkpoints: BTreeMap<String, Checkpoint>,
    #[serde(skip)]
    pub limit: usize,
}

impl History {
    pub fn new(limit: usize) -> Self {
        History {
            limit,
            ..Default::default()
        }
    }

    /// Record the state before a mutation.
    pub fn push(&mut self, before: ObjectState) {
        let limit = if self.limit == 0 {
            DEFAULT_UNDO_LIMIT
        } else {
            self.limit
        };
        self.undo.push_back(before);
        while self.undo.len() > limit {
            self.undo.pop_front();
        }
        self.redo.clear();
    }
}
