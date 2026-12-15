//! Persistence of objects to `<project>/.meshforge/scene/<object>.mfo` (§16).
//!
//! File layout: 8-byte magic `MFOBJ\0\0\0`, little-endian u32 format version,
//! then a postcard-encoded [`ObjectFile`]. Writes are atomic (temp + rename) and
//! debounced: an object is saved 2 s after its last change, and on shutdown.

use crate::engine::{ChangeListener, Engine};
use mf_core::{ToolError, ToolResult};
use mf_scene::Object;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

const MAGIC: &[u8; 8] = b"MFOBJ\0\0\0";
/// Bump when the encoded layout changes; old files are refused (no silent migration).
pub const FORMAT_VERSION: u32 = 1;
const DEBOUNCE: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize)]
struct ObjectFile {
    object: Object,
}

/// Encode an object to bytes.
pub fn encode(obj: &Object) -> ToolResult<Vec<u8>> {
    #[derive(Serialize)]
    struct Ref<'a> {
        object: &'a Object,
    }
    let body = postcard::to_stdvec(&Ref { object: obj })
        .map_err(|e| ToolError::internal(format!("encode {}: {e}", obj.name)))?;
    let mut out = Vec::with_capacity(body.len() + 12);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Decode an object from bytes.
pub fn decode(bytes: &[u8], source: &str) -> ToolResult<Object> {
    if bytes.len() < 12 || &bytes[..8] != MAGIC {
        return Err(ToolError::io(format!(
            "{source} is not a MeshForge object file"
        )));
    }
    let v = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    if v != FORMAT_VERSION {
        return Err(ToolError::io(format!(
            "{source} has format version {v}; this build reads version {FORMAT_VERSION}"
        ))
        .hint("open it with the MeshForge version that wrote it, or move the file away"));
    }
    let f: ObjectFile = postcard::from_bytes(&bytes[12..])
        .map_err(|e| ToolError::io(format!("{source} is corrupt: {e}")))?;
    let mut o = f.object;
    o.after_load();
    Ok(o)
}

pub fn scene_dir(project: &Path) -> PathBuf {
    project.join(".meshforge").join("scene")
}

fn object_path(project: &Path, name: &str) -> PathBuf {
    scene_dir(project).join(format!("{name}.mfo"))
}

/// Load every object file of a project into the engine. Returns load errors (files are skipped).
pub fn load_all(engine: &Engine) -> Vec<ToolError> {
    let dir = scene_dir(engine.project_dir());
    let mut errors = Vec::new();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return errors;
    };
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "mfo"))
        .collect();
    paths.sort();
    for p in paths {
        let res = std::fs::read(&p)
            .map_err(|e| ToolError::io(format!("cannot read {}: {e}", p.display())))
            .and_then(|b| decode(&b, &p.display().to_string()))
            .and_then(|mut o| {
                o.history.limit = engine.config().undo_limit;
                engine.insert_object_quiet(o)
            });
        if let Err(e) = res {
            errors.push(e);
        }
    }
    errors
}

/// Save one object now.
pub fn save_object(engine: &Engine, name: &str) -> ToolResult<()> {
    let bytes = engine.read(name, encode)?;
    crate::tools::export::write_atomic(&object_path(engine.project_dir(), name), &bytes)
}

#[derive(Default)]
struct Pending {
    dirty: BTreeMap<String, Instant>,
    removed: Vec<String>,
    stop: bool,
}

/// Debounced autosave. Register with [`Engine::set_listener`] via [`Store::attach`].
pub struct Store {
    engine: Weak<Engine>,
    pending: Mutex<Pending>,
    cv: Condvar,
    project: PathBuf,
}

impl ChangeListener for Store {
    fn object_changed(&self, name: &str) {
        let mut p = self.pending.lock().unwrap();
        p.dirty.insert(name.to_string(), Instant::now());
        p.removed.retain(|n| n != name);
        self.cv.notify_all();
    }

    fn object_removed(&self, name: &str) {
        let mut p = self.pending.lock().unwrap();
        p.dirty.remove(name);
        p.removed.push(name.to_string());
        self.cv.notify_all();
    }
}

impl Store {
    /// Load the project's objects into `engine` and start autosaving.
    pub fn attach(engine: &Arc<Engine>) -> (Arc<Store>, Vec<ToolError>) {
        let errors = load_all(engine);
        let store = Arc::new(Store {
            engine: Arc::downgrade(engine),
            pending: Mutex::new(Pending::default()),
            cv: Condvar::new(),
            project: engine.project_dir().to_path_buf(),
        });
        engine.set_listener(store.clone());
        let s = store.clone();
        std::thread::Builder::new()
            .name("meshforge-autosave".into())
            .spawn(move || s.run())
            .expect("spawn autosave thread");
        (store, errors)
    }

    fn run(&self) {
        let mut p = self.pending.lock().unwrap();
        loop {
            if p.stop {
                return;
            }
            let now = Instant::now();
            let due: Vec<String> = p
                .dirty
                .iter()
                .filter(|(_, t)| now.duration_since(**t) >= DEBOUNCE)
                .map(|(n, _)| n.clone())
                .collect();
            let removed = std::mem::take(&mut p.removed);
            for n in &due {
                p.dirty.remove(n);
            }
            if !due.is_empty() || !removed.is_empty() {
                drop(p);
                self.write(&due, &removed);
                p = self.pending.lock().unwrap();
                continue;
            }
            let wait = p
                .dirty
                .values()
                .map(|t| DEBOUNCE.saturating_sub(now.duration_since(*t)))
                .min()
                .unwrap_or(Duration::from_secs(3600));
            p = self
                .cv
                .wait_timeout(p, wait.max(Duration::from_millis(20)))
                .unwrap()
                .0;
        }
    }

    fn write(&self, save: &[String], removed: &[String]) {
        for n in removed {
            let _ = std::fs::remove_file(object_path(&self.project, n));
        }
        if let Some(engine) = self.engine.upgrade() {
            for n in save {
                if let Err(e) = save_object(&engine, n) {
                    eprintln!("meshforge: autosave of '{n}' failed: {}", e.message);
                }
            }
        }
    }

    /// Write everything pending now (shutdown). Stops the autosave thread when `stop` is set.
    pub fn flush(&self, stop: bool) {
        let (save, removed) = {
            let mut p = self.pending.lock().unwrap();
            p.stop |= stop;
            let save: Vec<String> = std::mem::take(&mut p.dirty).into_keys().collect();
            (save, std::mem::take(&mut p.removed))
        };
        self.write(&save, &removed);
        self.cv.notify_all();
    }

    /// Whether changes are waiting to be written.
    pub fn is_dirty(&self) -> bool {
        let p = self.pending.lock().unwrap();
        !p.dirty.is_empty() || !p.removed.is_empty()
    }
}
