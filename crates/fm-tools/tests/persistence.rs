//! Saving must never lose work: unreadable files, name case, renames, failed writes,
//! uninterrupted editing, panics inside a tool.

use fm_tools::{Engine, EngineConfig, ErrorCode, Store, ToolContext, ToolError, registry};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Project {
        let dir =
            std::env::temp_dir().join(format!("forgeron-mcp-save-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Project(dir)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0
            .join(".forgeron-mcp/scene")
            .join(format!("{name}.mfo"))
    }
    fn open(&self) -> Env {
        let engine = Arc::new(Engine::new(EngineConfig::new(&self.0)));
        let log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let (store, errors) =
            Store::attach_with_log(&engine, move |m| l.lock().unwrap().push(m.to_string()));
        Env {
            engine,
            store,
            errors,
            log,
        }
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Env {
    engine: Arc<Engine>,
    store: Arc<Store>,
    errors: Vec<ToolError>,
    log: Arc<Mutex<Vec<String>>>,
}

impl Env {
    fn try_call(&self, tool: &str, args: Value) -> Result<Value, ToolError> {
        registry()
            .call(&ToolContext::new(&self.engine), tool, args)
            .map(|o| o.json)
    }
    fn call(&self, tool: &str, args: Value) -> Value {
        self.try_call(tool, args.clone())
            .unwrap_or_else(|e| panic!("{tool} {args}: {e:?}"))
    }
    fn cube(&self, name: &str) {
        self.call("create_object", json!({ "object": name }));
        self.call("create_box", json!({ "object": name }));
    }
    fn faces(&self, name: &str) -> u64 {
        self.call("describe", json!({ "object": name }))["faces"]
            .as_u64()
            .unwrap()
    }
    fn close(self) {
        self.store.flush(true);
    }
}

fn wait_for(what: &str, limit: Duration, mut ok: impl FnMut() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < limit, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Make a saved file look like one written by another format version.
fn make_unreadable(path: &Path) -> Vec<u8> {
    let mut b = std::fs::read(path).unwrap();
    b[8] = 2;
    std::fs::write(path, &b).unwrap();
    b
}

#[test]
fn unreadable_files_are_reported_and_never_overwritten() {
    let p = Project::new("unreadable");
    let e = p.open();
    e.cube("chest");
    e.close();
    let bytes = make_unreadable(&p.file("chest"));

    let e = p.open();
    assert_eq!(e.errors.len(), 1);
    let list = e.call("list_objects", json!({}));
    assert!(
        list["unreadable_files"][0]["error"]
            .as_str()
            .unwrap()
            .contains("format version 2"),
        "{list}"
    );
    let err = e
        .try_call("describe", json!({"object": "chest"}))
        .unwrap_err();
    assert!(err.message.contains("format version 2"), "{err:?}");
    // the name is taken, whatever its case, for new and renamed objects
    for name in ["chest", "Chest"] {
        let err = e
            .try_call("create_object", json!({ "object": name }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::AlreadyExists);
    }
    e.cube("other");
    let err = e
        .try_call(
            "rename_object",
            json!({"object": "other", "new_name": "chest"}),
        )
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::AlreadyExists);
    e.store.flush(false);
    assert_eq!(std::fs::read(p.file("chest")).unwrap(), bytes);
    // moving the file away frees the name, without a restart
    std::fs::rename(p.file("chest"), p.0.join("chest.bak")).unwrap();
    e.cube("chest");
    let list = e.call("list_objects", json!({}));
    assert!(list.get("unreadable_files").is_none(), "{list}");
    e.close();
}

#[test]
fn names_differing_only_by_case_are_refused() {
    let p = Project::new("case");
    let e = p.open();
    e.cube("Tank");
    let err = e
        .try_call("create_object", json!({"object": "tank"}))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::AlreadyExists);
    assert!(err.message.contains("Tank"), "{err:?}");
    e.store.flush(false);
    // changing the case of an object's own name works and keeps its file
    e.call(
        "rename_object",
        json!({"object": "Tank", "new_name": "tank"}),
    );
    e.close();
    let e = p.open();
    assert_eq!(e.engine.object_names(), ["tank"]);
    assert_eq!(e.faces("tank"), 6);
    e.close();
}

#[test]
fn a_rename_never_leaves_the_object_without_a_file() {
    let p = Project::new("rename");
    let e = p.open();
    e.cube("a");
    e.store.flush(false);
    e.call("rename_object", json!({"object": "a", "new_name": "b"}));
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(1500) {
        // checked in this order: a is only removed once b is there
        assert!(p.file("a").exists() || p.file("b").exists());
        if !p.file("a").exists() {
            break;
        }
    }
    assert!(p.file("b").exists() && !p.file("a").exists());
    // a chain of renames, and a new object under a freed name
    e.call("rename_object", json!({"object": "b", "new_name": "c"}));
    e.call("rename_object", json!({"object": "c", "new_name": "d"}));
    e.call("create_object", json!({"object": "b"}));
    e.close();
    let e = p.open();
    assert!(e.errors.is_empty(), "{:?}", e.errors);
    assert_eq!(e.engine.object_names(), ["b", "d"]);
    assert_eq!((e.faces("b"), e.faces("d")), (0, 6));
    e.call("delete_object", json!({"object": "d"}));
    e.close();
    assert!(!p.file("d").exists());
}

#[test]
fn uninterrupted_editing_is_saved() {
    let p = Project::new("busy");
    let e = p.open();
    e.cube("o");
    // edits closer together than the 2 s debounce
    wait_for("a save while editing", Duration::from_secs(9), || {
        e.call(
            "move",
            json!({"object": "o", "selector": {"all": true}, "offset": [0, 0.01, 0]}),
        );
        std::thread::sleep(Duration::from_millis(180));
        p.file("o").exists()
    });
    e.close();
}

#[test]
fn failed_saves_are_reported_and_retried() {
    let p = Project::new("fail");
    let e = p.open();
    // a file where the scene directory should be: every write fails
    let scene = p.0.join(".forgeron-mcp/scene");
    std::fs::create_dir_all(p.0.join(".forgeron-mcp")).unwrap();
    std::fs::write(&scene, b"").unwrap();
    e.cube("o");
    e.store.flush(false);
    assert!(e.store.is_dirty());
    assert!(!e.log.lock().unwrap().is_empty());
    let r = e.call(
        "move",
        json!({"object": "o", "selector": {"all": true}, "offset": [0, 1, 0]}),
    );
    assert!(
        r["storage_warning"].as_str().unwrap().contains("'o'"),
        "{r}"
    );
    // the autosave thread retries by itself once the cause is gone
    std::fs::remove_file(&scene).unwrap();
    wait_for("the retry", Duration::from_secs(9), || !e.store.is_dirty());
    wait_for("the file", Duration::from_secs(2), || p.file("o").exists());
    wait_for("the warning to clear", Duration::from_secs(2), || {
        e.call("list_objects", json!({}))
            .get("storage_warning")
            .is_none()
    });
    e.close();
    let e = p.open();
    assert_eq!(e.faces("o"), 6);
    e.close();
}

#[test]
fn a_panic_in_an_edit_leaves_the_object_unchanged() {
    let p = Project::new("panic");
    let e = p.open();
    e.cube("o");
    let ctx = ToolContext::new(&e.engine);
    let err = e
        .engine
        .mutate(&ctx, "o", |o| -> fm_tools::ToolResult<()> {
            o.state.meshes.clear();
            panic!("boom");
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Internal);
    assert!(err.message.contains("boom"), "{err:?}");
    assert_eq!(e.faces("o"), 6);
    assert_eq!(e.call("describe", json!({"object": "o"}))["version"], 1);
    e.close();
}

#[test]
fn version_3_files_are_converted_with_their_checkpoints() {
    let p = Project::new("v3");
    let e = p.open();
    e.cube("chest");
    e.call("checkpoint", json!({"object": "chest", "name": "before"}));
    e.call(
        "create_box",
        json!({"object": "chest", "size": [1, 1, 1], "center": [3, 0, 0]}),
    );
    let faces = e.faces("chest");
    e.close();

    // Rewrite the file as the previous version did.
    let path = p.file("chest");
    let o = fm_tools::store::decode(&std::fs::read(&path).unwrap(), "chest").unwrap();
    let mut old = b"MFOBJ\0\0\0".to_vec();
    old.extend_from_slice(&3u32.to_le_bytes());
    old.extend(postcard::to_stdvec(&fm_scene::v3::downgrade(&o)).unwrap());
    std::fs::write(&path, old).unwrap();

    let e = p.open();
    assert!(e.errors.is_empty(), "{:?}", e.errors);
    assert_eq!(e.faces("chest"), faces);
    e.call("rollback", json!({"object": "chest", "name": "before"}));
    assert_eq!(e.faces("chest"), faces - 6);
    e.close();
    // Saved again in the current version.
    assert_eq!(std::fs::read(&path).unwrap()[8], 4);
}
