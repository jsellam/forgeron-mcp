//! What was done to the scene lately, for the person watching the live preview.

use fm_scene::ObjectState;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Entries kept: enough for a page to catch up, not a history (that is `undo`'s job).
const KEPT: usize = 200;

/// One successful edit.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Activity {
    /// Increases with every edit of the process, from 1.
    pub seq: u64,
    /// Unix time in milliseconds.
    pub time_ms: u64,
    pub tool: String,
    pub object: String,
    /// The object's version after the edit.
    pub version: u64,
    /// Nodes that look different after the edit (new, reshaped, moved, shown or hidden).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<String>,
    /// The `agent_id` given by the caller, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// More about the edit (the steps of a batch).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The object's name before a rename.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_name: Option<String>,
}

/// The latest edits, and the last one of each object.
#[derive(Debug, Default)]
pub(crate) struct ActivityLog {
    seq: u64,
    entries: VecDeque<Activity>,
    revisions: BTreeMap<String, u64>,
}

impl ActivityLog {
    /// Add an entry; `seq` and `time_ms` are set here.
    pub fn record(&mut self, mut a: Activity) {
        self.seq += 1;
        a.seq = self.seq;
        a.time_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        if let Some(old) = &a.previous_name {
            self.revisions.remove(old);
        }
        self.revisions.insert(a.object.clone(), a.seq);
        if self.entries.len() == KEPT {
            self.entries.pop_front();
        }
        self.entries.push_back(a);
    }

    pub fn forget(&mut self, object: &str) {
        self.revisions.remove(object);
    }

    pub fn revision(&self, object: &str) -> u64 {
        self.revisions.get(object).copied().unwrap_or(0)
    }

    /// Entries after `seq`, oldest first, at most the `max` latest.
    pub fn since(&self, seq: u64, max: usize) -> Vec<Activity> {
        let n = self.entries.iter().rev().take(max);
        let mut v: Vec<_> = n.take_while(|a| a.seq > seq).cloned().collect();
        v.reverse();
        v
    }
}

/// Names of the nodes that look different in `after`. Meshes are shared copy-on-write
/// between snapshots, so one that was not edited is still the same allocation.
pub(crate) fn changed_nodes(before: &ObjectState, after: &ObjectState) -> Vec<String> {
    let mesh = |s: &ObjectState, id: Option<u32>| id.and_then(|m| s.meshes.get(&m).cloned());
    after
        .nodes
        .iter()
        .filter(|(id, n)| {
            let Some(b) = before.nodes.get(id) else {
                return true;
            };
            let same_mesh = match (mesh(before, b.mesh), mesh(after, n.mesh)) {
                (None, None) => true,
                (Some(x), Some(y)) => Arc::ptr_eq(&x, &y),
                _ => false,
            };
            !same_mesh
                || b.translation != n.translation
                || b.rotation != n.rotation
                || b.scale != n.scale
                || b.visible != n.visible
        })
        .map(|(_, n)| n.name.clone())
        .collect()
}
