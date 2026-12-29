//! Persistence of objects to `<project>/.forgeron-mcp/scene/<object>.mfo` (§16).
//!
//! File layout: 8-byte magic `MFOBJ\0\0\0`, little-endian u32 format version,
//! then a postcard-encoded [`ObjectFile`]. Writes are atomic (temp + rename) and
//! debounced: an object is saved 2 s after its last change, at most 5 s after the first
//! unsaved one, and on shutdown. Failed writes are retried and reported to agents.

use crate::engine::{ChangeListener, Engine, UnreadableFile, panic_message};
use fm_core::{ToolError, ToolResult};
use fm_scene::Object;
use fm_scene::paint::PaintData;
use fm_scene::v3::ObjectV3;
use fm_scene::v4::ObjectV4;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

const MAGIC: &[u8; 8] = b"MFOBJ\0\0\0";
/// Bump when the encoded layout changes, and convert files of the previous versions in
/// [`decode`]: versions 3 and 4 are read, older ones are refused.
pub const FORMAT_VERSION: u32 = 5;
const DEBOUNCE: Duration = Duration::from_secs(2);
/// Longest time a change waits while an object keeps changing.
const MAX_DELAY: Duration = Duration::from_secs(5);
/// Wait after a failed write.
const RETRY: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize)]
struct ObjectFile {
    object: Object,
}

/// The object as it is saved: without the images that only its undo history may still use.
fn saved(obj: &Object) -> Cow<'_, Object> {
    let used = obj.used_images();
    if obj.images.keys().all(|k| used.contains(k)) {
        return Cow::Borrowed(obj);
    }
    let mut o = obj.scratch();
    o.images.retain(|k, _| used.contains(k));
    Cow::Owned(o)
}

/// Encode an object to bytes.
pub fn encode(obj: &Object) -> ToolResult<Vec<u8>> {
    #[derive(Serialize)]
    struct Ref<'a> {
        object: &'a Object,
    }
    let body = postcard::to_stdvec(&Ref {
        object: &saved(obj),
    })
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
            "{source} is not a Forgeron MCP object file"
        )));
    }
    let v = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    if !(3..=FORMAT_VERSION).contains(&v) {
        return Err(ToolError::io(format!(
            "{source} has format version {v}; this build reads versions 3 to {FORMAT_VERSION}"
        ))
        .hint("open it with the Forgeron MCP version that wrote it, or move the file away"));
    }
    let corrupt = |e: postcard::Error| ToolError::io(format!("{source} is corrupt: {e}"));
    let body = &bytes[12..];
    // `ObjectFile` has one field, so it is encoded like the object itself.
    let mut o: Object = match v {
        3 => ObjectV4::from(postcard::from_bytes::<ObjectV3>(body).map_err(corrupt)?).into(),
        4 => postcard::from_bytes::<ObjectV4>(body)
            .map_err(corrupt)?
            .into(),
        _ => {
            postcard::from_bytes::<ObjectFile>(body)
                .map_err(corrupt)?
                .object
        }
    };
    check(&o).map_err(|e| ToolError::io(format!("{source} is corrupt: {e}")))?;
    o.after_load();
    Ok(o)
}

/// Refuse what decodes but that no tool could have made, and that would harm the other objects
/// too: nodes that go round in circles never end, and a bake takes the memory and the time that
/// the resolution and the padding ask for.
fn check(o: &Object) -> Result<(), String> {
    let checkpoints = o.history.checkpoints.values().map(|c| &c.state);
    for state in std::iter::once(&o.state).chain(checkpoints) {
        if !state.is_tree() {
            return Err("its nodes are not a tree".into());
        }
        let r = state.paint.resolution;
        if !PaintData::is_resolution(r) {
            return Err(format!("texture resolution {r}"));
        }
        if state.paint.padding > PaintData::MAX_PADDING {
            return Err(format!("texture padding {}", state.paint.padding));
        }
    }
    Ok(())
}

pub fn scene_dir(project: &Path) -> PathBuf {
    project.join(".forgeron-mcp").join("scene")
}

fn object_path(project: &Path, name: &str) -> PathBuf {
    scene_dir(project).join(format!("{name}.mfo"))
}

/// Load every object file of a project into the engine. Returns load errors; those files
/// are skipped and their names reserved (see [`Engine::add_unreadable`]).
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
            if let Some(name) = p.file_stem() {
                let file = UnreadableFile {
                    path: p.clone(),
                    error: e.message.clone(),
                };
                engine.add_unreadable(&name.to_string_lossy(), file);
            }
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

/// An object waiting to be saved.
struct Dirty {
    /// First change since the last save.
    first: Instant,
    due: Instant,
}

#[derive(Default)]
struct Pending {
    dirty: BTreeMap<String, Dirty>,
    /// Files to delete, by object name. After a rename, the value is the new name: the old
    /// file goes only once the object is saved under the new one.
    removed: BTreeMap<String, Option<String>>,
    /// Last error per object name, until it succeeds.
    errors: BTreeMap<String, String>,
    stop: bool,
}

impl Pending {
    fn change(&mut self, name: &str, delay: Duration) {
        let now = Instant::now();
        let d = self.dirty.entry(name.to_string()).or_insert(Dirty {
            first: now,
            due: now,
        });
        d.due = (now + delay).min(d.first + MAX_DELAY);
        self.removed.remove(name);
    }

    /// Old files of renamed objects follow the object: to its next name, or to deletion.
    fn redirect(&mut self, name: &str, to: Option<&str>) {
        for after in self.removed.values_mut() {
            if after.as_deref() == Some(name) {
                *after = to.map(String::from);
            }
        }
        self.dirty.remove(name);
        self.errors.remove(name);
        self.removed.insert(name.to_string(), to.map(String::from));
    }

    /// Whether the file of a removed object can be deleted now.
    fn removable(&self, after: &Option<String>) -> bool {
        after.as_ref().is_none_or(|n| !self.dirty.contains_key(n))
    }
}

/// Debounced autosave. Register with [`Engine::set_listener`] via [`Store::attach`].
pub struct Store {
    engine: Weak<Engine>,
    pending: Mutex<Pending>,
    cv: Condvar,
    /// Held while files are written, before `pending`: one writer at a time.
    io: Mutex<()>,
    project: PathBuf,
    log: Box<dyn Fn(&str) + Send + Sync>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl ChangeListener for Store {
    fn object_changed(&self, name: &str) {
        lock(&self.pending).change(name, DEBOUNCE);
        self.cv.notify_all();
    }

    fn object_removed(&self, name: &str) {
        lock(&self.pending).redirect(name, None);
        self.cv.notify_all();
    }

    fn object_renamed(&self, old: &str, new: &str) {
        let mut p = lock(&self.pending);
        p.redirect(old, Some(new));
        p.change(new, Duration::ZERO);
        drop(p);
        self.cv.notify_all();
    }

    fn warning(&self) -> Option<String> {
        let p = lock(&self.pending);
        let (name, e) = p.errors.first_key_value()?;
        let more = match p.errors.len() {
            1 => String::new(),
            n => format!(" (and {} more)", n - 1),
        };
        Some(format!(
            "changes to '{name}'{more} are in memory only, saving fails: {e}. Tell the user; saving is retried automatically."
        ))
    }
}

impl Store {
    /// Load the project's objects into `engine` and start autosaving. Problems go to stderr.
    pub fn attach(engine: &Arc<Engine>) -> (Arc<Store>, Vec<ToolError>) {
        Self::attach_with_log(engine, |m| eprintln!("forgeron-mcp: {m}"))
    }

    /// [`Store::attach`], reporting save problems to `log`.
    pub fn attach_with_log(
        engine: &Arc<Engine>,
        log: impl Fn(&str) + Send + Sync + 'static,
    ) -> (Arc<Store>, Vec<ToolError>) {
        let errors = load_all(engine);
        let store = Arc::new(Store {
            engine: Arc::downgrade(engine),
            pending: Mutex::new(Pending::default()),
            cv: Condvar::new(),
            io: Mutex::new(()),
            project: engine.project_dir().to_path_buf(),
            log: Box::new(log),
        });
        engine.set_listener(store.clone());
        let s = store.clone();
        std::thread::Builder::new()
            .name("forgeron-mcp-autosave".into())
            .spawn(move || s.run())
            .expect("spawn autosave thread");
        (store, errors)
    }

    fn run(&self) {
        let mut p = lock(&self.pending);
        while !p.stop {
            let now = Instant::now();
            let next = p.dirty.values().map(|d| d.due).min();
            // A deletion that failed is tried again with the next write, not in a loop.
            let delete = p
                .removed
                .iter()
                .any(|(n, after)| !p.errors.contains_key(n) && p.removable(after));
            if delete || next.is_some_and(|t| t <= now) {
                drop(p);
                self.write(false);
                p = lock(&self.pending);
                continue;
            }
            let wait = next.map_or(Duration::from_secs(3600), |t| t - now);
            p = self
                .cv
                .wait_timeout(p, wait.max(Duration::from_millis(20)))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Save what is due (or everything), then delete the files of removed objects.
    fn write(&self, all: bool) {
        let _io = lock(&self.io);
        let Some(engine) = self.engine.upgrade() else {
            return;
        };
        let now = Instant::now();
        let save: Vec<(String, Instant)> = {
            let mut p = lock(&self.pending);
            let due: Vec<_> = p
                .dirty
                .iter()
                .filter(|(_, d)| all || d.due <= now)
                .map(|(n, d)| (n.clone(), d.first))
                .collect();
            // Changes made from here on mark the object dirty again.
            for (n, _) in &due {
                p.dirty.remove(n);
            }
            due
        };
        for (n, first) in save {
            let res = catch_unwind(AssertUnwindSafe(|| save_object(&engine, &n)))
                .unwrap_or_else(|p| Err(ToolError::internal(panic_message(p.as_ref()))));
            let mut p = lock(&self.pending);
            match res {
                Ok(()) => {
                    p.errors.remove(&n);
                }
                // Deleted or renamed in the meantime.
                Err(_) if !engine.has_object(&n) => {}
                Err(e) => {
                    let retry = Instant::now() + RETRY;
                    p.dirty
                        .entry(n.clone())
                        .and_modify(|d| d.due = retry)
                        .or_insert(Dirty { first, due: retry });
                    let new = p.errors.insert(n.clone(), e.message.clone());
                    drop(p);
                    if new.as_ref() != Some(&e.message) {
                        (self.log)(&format!("saving '{n}' failed: {}", e.message));
                    }
                }
            }
        }
        let remove: Vec<String> = {
            let p = lock(&self.pending);
            p.removed
                .iter()
                .filter(|(_, after)| p.removable(after))
                .map(|(n, _)| n.clone())
                .collect()
        };
        for n in remove {
            let res = self.remove_file(&engine, &n);
            let mut p = lock(&self.pending);
            match res {
                Ok(()) => {
                    p.removed.remove(&n);
                    p.errors.remove(&n);
                }
                Err(e) => {
                    let msg = format!("cannot delete its file: {e}");
                    let new = p.errors.insert(n.clone(), msg.clone());
                    drop(p);
                    if new.as_ref() != Some(&msg) {
                        (self.log)(&format!("'{n}': {msg}"));
                    }
                }
            }
        }
    }

    /// Delete the file of a removed object, unless a live object uses it: one that took
    /// the name since, or whose name differs by its case only where file names ignore it.
    fn remove_file(&self, engine: &Engine, name: &str) -> std::io::Result<()> {
        let path = object_path(&self.project, name);
        let Ok(real) = path.canonicalize() else {
            return Ok(());
        };
        let used = engine
            .object_names()
            .iter()
            .filter(|n| n.eq_ignore_ascii_case(name))
            .any(|n| {
                object_path(&self.project, n)
                    .canonicalize()
                    .is_ok_and(|p| p == real)
            });
        if used {
            return Ok(());
        }
        std::fs::remove_file(path)
    }

    /// Write everything pending now. Stops the autosave thread when `stop` is set.
    /// What could not be written stays pending and is logged.
    pub fn flush(&self, stop: bool) {
        if stop {
            lock(&self.pending).stop = true;
        }
        self.write(true);
        self.cv.notify_all();
    }

    /// Whether changes are waiting to be written.
    pub fn is_dirty(&self) -> bool {
        let p = lock(&self.pending);
        !p.dirty.is_empty() || !p.removed.is_empty()
    }
}
