//! M15: what the live preview needs from the engine: a log of the edits, revisions, and the
//! advice to open it.

mod common;
use common::*;
use fm_tools::{Activity, PreviewHost};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn last(env: &Env) -> Activity {
    env.engine.activity_since(0, 1).pop().unwrap()
}

#[test]
fn edits_name_the_nodes_they_change() {
    let env = Env::new("m15-nodes");
    env.call("create_object", json!({"object": "o"}));
    let a = last(&env);
    assert_eq!((a.tool.as_str(), a.object.as_str()), ("create_object", "o"));
    assert_eq!(a.agent, None);

    env.call("add_node", json!({"object": "o", "node": "a"}));
    env.call(
        "add_node",
        json!({"object": "o", "node": "b", "agent_id": "ana"}),
    );
    assert_eq!(last(&env).agent.as_deref(), Some("ana"));
    assert_eq!(last(&env).nodes, ["b"]);
    for n in ["a", "b"] {
        env.call(
            "create_box",
            json!({"object": "o", "node": n, "size": [1.0, 1.0, 1.0]}),
        );
        assert_eq!(last(&env).nodes, [n]);
    }
    env.call(
        "set_transform",
        json!({"object": "o", "node": "b", "position": [2.0, 0.0, 0.0]}),
    );
    let a = last(&env);
    assert_eq!(
        (a.tool.as_str(), &a.nodes[..]),
        ("set_transform", &["b".to_string()][..])
    );
    env.call("undo", json!({"object": "o"}));
    let a = last(&env);
    assert_eq!(
        (a.tool.as_str(), &a.nodes[..]),
        ("undo", &["b".to_string()][..])
    );

    // Reading and failing leave no trace.
    let seq = last(&env).seq;
    env.call("describe", json!({"object": "o"}));
    env.err(
        "create_box",
        json!({"object": "o", "node": "a", "size": [-1.0, 1.0, 1.0]}),
    );
    assert_eq!(last(&env).seq, seq);
}

#[test]
fn a_batch_is_one_edit_with_its_steps() {
    let env = Env::new("m15-batch");
    env.call("create_object", json!({"object": "o"}));
    let before = last(&env).seq;
    let size = json!({"size": [1.0, 1.0, 1.0]});
    env.call(
        "batch",
        json!({"object": "o", "calls": [
            {"tool": "create_box", "args": size}, {"tool": "describe"},
            {"tool": "create_box", "args": {"size": [1.0, 1.0, 1.0], "center": [3.0, 0.0, 0.0]}},
            {"tool": "paint_faces", "args": {"selector": {"all": true}, "color": "#ff0000"}},
        ]}),
    );
    let new = env.engine.activity_since(before, 50);
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].tool, "batch");
    assert_eq!(new[0].note.as_deref(), Some("2 × create_box, paint_faces"));
}

#[test]
fn revisions_tell_rebuilt_objects_apart() {
    let env = Env::new("m15-revisions");
    let build = || {
        env.call("create_object", json!({"object": "o"}));
        let r = env.call(
            "create_box",
            json!({"object": "o", "size": [1.0, 1.0, 1.0]}),
        );
        (r.json["version"].clone(), env.engine.revision("o"))
    };
    let (v1, r1) = build();
    env.call("delete_object", json!({"object": "o"}));
    assert_eq!(last(&env).tool, "delete_object");
    assert_eq!(env.engine.revision("o"), 0);
    let (v2, r2) = build();
    assert_eq!(v1, v2);
    assert!(r2 > r1);

    env.call("rename_object", json!({"object": "o", "new_name": "p"}));
    let a = last(&env);
    assert_eq!(
        (a.object.as_str(), a.previous_name.as_deref()),
        ("p", Some("o"))
    );
    assert_eq!(
        (env.engine.revision("o"), env.engine.revision("p")),
        (0, a.seq)
    );
}

#[derive(Default)]
struct Host {
    changes: AtomicUsize,
    watched: AtomicBool,
}

impl PreviewHost for Host {
    fn base_url(&self) -> Result<String, String> {
        Ok("http://127.0.0.1:1/x/".into())
    }
    fn changed(&self) {
        self.changes.fetch_add(1, Ordering::Relaxed);
    }
    fn watched(&self) -> bool {
        self.watched.load(Ordering::Relaxed)
    }
}

#[test]
fn create_object_suggests_the_preview_when_nobody_watches() {
    let env = Env::new("m15-advice");
    let hint = |object: &str| {
        let r = env.call("create_object", json!({"object": object}));
        r.json["live_preview"].as_str().map(String::from)
    };
    // This process has no preview.
    assert_eq!(hint("a"), None);
    let host = Arc::new(Host::default());
    env.engine.set_preview_host(host.clone());
    if std::env::var_os("FORGERON_MCP_NO_BROWSER").is_none() {
        assert!(hint("b").unwrap().contains("preview {\"object\":\"b\"}"));
    }
    host.watched.store(true, Ordering::Relaxed);
    let before = host.changes.load(Ordering::Relaxed);
    assert_eq!(hint("c"), None);
    env.call(
        "create_box",
        json!({"object": "c", "size": [1.0, 1.0, 1.0]}),
    );
    assert_eq!(host.changes.load(Ordering::Relaxed), before + 2);
}
