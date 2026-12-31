//! The engine: the scene store shared by every transport (§3.1, §6).

use crate::activity::{Activity, ActivityLog, changed_nodes};
use crate::context::ToolContext;
use crate::exports::Exports;
use fm_core::{ErrorCode, ToolError, ToolResult};
use fm_scene::Object;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

/// Engine configuration.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub project_dir: PathBuf,
    /// Undo stack depth per object.
    pub undo_limit: usize,
    /// Ownership expires after this idle time.
    pub owner_timeout: Duration,
}

impl EngineConfig {
    pub fn new(project_dir: impl Into<PathBuf>) -> Self {
        EngineConfig {
            project_dir: project_dir.into(),
            undo_limit: 64,
            owner_timeout: Duration::from_secs(30 * 60),
        }
    }
}

pub type ObjectRef = Arc<RwLock<Object>>;

/// Hooks called after changes (persistence plugs in here).
pub trait ChangeListener: Send + Sync {
    fn object_changed(&self, _name: &str) {}
    fn object_removed(&self, _name: &str) {}
    fn object_renamed(&self, old: &str, new: &str) {
        self.object_removed(old);
        self.object_changed(new);
    }
    /// A problem that keeps changes from being saved, to show to agents.
    fn warning(&self) -> Option<String> {
        None
    }
}

/// A scene file that could not be loaded. Its name stays reserved while the file exists,
/// so that saving another object never overwrites it.
#[derive(Debug, Clone)]
pub struct UnreadableFile {
    pub path: PathBuf,
    pub error: String,
}

/// A web preview server provided by the process hosting the engine (the daemon, or
/// `mcp --standalone`). The `preview` tool asks it for its address.
pub trait PreviewHost: Send + Sync {
    /// Start the server if it is not running yet; return its base URL (ends with `/`).
    fn base_url(&self) -> Result<String, String>;
    /// The scene changed (called after every edit; must return at once).
    fn changed(&self) {}
    /// Whether someone has the page open, or had it open recently.
    fn watched(&self) -> bool {
        false
    }
}

/// Holds the scene and configuration.
pub struct Engine {
    config: EngineConfig,
    objects: RwLock<BTreeMap<String, ObjectRef>>,
    listener: RwLock<Option<Arc<dyn ChangeListener>>>,
    preview: RwLock<Option<Arc<dyn PreviewHost>>>,
    /// By object name (file stem).
    unreadable: RwLock<BTreeMap<String, UnreadableFile>>,
    counter: AtomicU64,
    exports: Exports,
    /// Locked last: never take another lock while holding it.
    activity: Mutex<ActivityLog>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("project_dir", &self.config.project_dir)
            .finish()
    }
}

fn read<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(|e| e.into_inner())
}

fn write<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(|e| e.into_inner())
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        Engine {
            config,
            objects: RwLock::new(BTreeMap::new()),
            listener: RwLock::new(None),
            preview: RwLock::new(None),
            unreadable: RwLock::new(BTreeMap::new()),
            counter: AtomicU64::new(0),
            exports: Exports::default(),
            activity: Mutex::new(ActivityLog::default()),
        }
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    pub fn project_dir(&self) -> &Path {
        &self.config.project_dir
    }

    /// The exports that are running, of all the tools that write a scene.
    pub fn exports(&self) -> &Exports {
        &self.exports
    }

    pub fn set_listener(&self, l: Arc<dyn ChangeListener>) {
        *write(&self.listener) = Some(l);
    }

    pub fn set_preview_host(&self, host: Arc<dyn PreviewHost>) {
        *write(&self.preview) = Some(host);
    }

    pub fn preview_host(&self) -> Option<Arc<dyn PreviewHost>> {
        read(&self.preview).clone()
    }

    fn activity_log(&self) -> std::sync::MutexGuard<'_, ActivityLog> {
        self.activity.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Log an edit made by the call `ctx`.
    fn record(&self, ctx: &ToolContext, a: Activity) {
        self.activity_log().record(Activity {
            tool: ctx.tool.unwrap_or("edit").to_string(),
            agent: ctx.meta.agent_id.clone(),
            note: ctx.note.clone(),
            ..a
        });
    }

    /// Edits after `seq`, oldest first, at most the `max` latest.
    pub fn activity_since(&self, seq: u64, max: usize) -> Vec<Activity> {
        self.activity_log().since(seq, max)
    }

    /// Number of the last edit of an object in this process (0: none since it was loaded).
    /// Unlike the version, it never comes back when an object is deleted and built again.
    pub fn revision(&self, name: &str) -> u64 {
        self.activity_log().revision(name)
    }

    fn notify_preview(&self) {
        if let Some(h) = read(&self.preview).as_ref() {
            h.changed();
        }
    }

    fn notify_changed(&self, name: &str) {
        if let Some(l) = read(&self.listener).as_ref() {
            l.object_changed(name);
        }
    }

    fn notify_removed(&self, name: &str) {
        if let Some(l) = read(&self.listener).as_ref() {
            l.object_removed(name);
        }
    }

    fn notify_renamed(&self, old: &str, new: &str) {
        if let Some(l) = read(&self.listener).as_ref() {
            l.object_renamed(old, new);
        }
    }

    /// Why recent changes are not saved yet, if saving fails.
    pub fn storage_warning(&self) -> Option<String> {
        read(&self.listener).as_ref().and_then(|l| l.warning())
    }

    /// Reserve the name of a scene file that could not be loaded.
    pub fn add_unreadable(&self, name: &str, file: UnreadableFile) {
        write(&self.unreadable).insert(name.to_string(), file);
    }

    /// Scene files that could not be loaded and are still there.
    pub fn unreadable_files(&self) -> Vec<(String, UnreadableFile)> {
        read(&self.unreadable)
            .iter()
            .filter(|(_, f)| f.path.exists())
            .map(|(n, f)| (n.clone(), f.clone()))
            .collect()
    }

    /// Check that a new object can take `name`. Names must differ by more than their case:
    /// they are file names, and macOS and Windows would give both objects the same file.
    /// `renaming` is the object's current name when it is being renamed.
    fn check_name_free(
        &self,
        map: &BTreeMap<String, ObjectRef>,
        name: &str,
        renaming: Option<&str>,
    ) -> ToolResult<()> {
        if let Some(other) = map
            .keys()
            .find(|k| k.eq_ignore_ascii_case(name) && (*k == name || Some(k.as_str()) != renaming))
        {
            let msg = if other == name {
                format!("object '{name}' already exists")
            } else {
                format!(
                    "object '{other}' already exists; names must differ by more than their case"
                )
            };
            return Err(ToolError::new(ErrorCode::AlreadyExists, msg)
                .hint("pick another name, or call delete_object first"));
        }
        if let Some((n, f)) = self
            .unreadable_files()
            .into_iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            return Err(ToolError::new(
                ErrorCode::AlreadyExists,
                format!(
                    "a saved object '{n}' exists but could not be loaded, and would be overwritten: {}",
                    f.error
                ),
            )
            .hint(format!(
                "pick another name, or ask the user before moving {} away",
                f.path.display()
            )));
        }
        Ok(())
    }

    /// A process-wide increasing counter (render file names, etc.).
    pub fn next_counter(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::Relaxed) + 1
    }

    // ------------------------------------------------------------ objects

    pub fn object_names(&self) -> Vec<String> {
        read(&self.objects).keys().cloned().collect()
    }

    pub fn has_object(&self, name: &str) -> bool {
        read(&self.objects).contains_key(name)
    }

    pub fn object(&self, name: &str) -> ToolResult<ObjectRef> {
        read(&self.objects).get(name).cloned().ok_or_else(|| {
            if let Some((_, f)) = self.unreadable_files().into_iter().find(|(n, _)| n == name) {
                return ToolError::not_found(format!(
                    "object '{name}' is saved but could not be loaded: {}",
                    f.error
                ));
            }
            ToolError::not_found(format!("object '{name}' does not exist"))
                .hint("call list_objects to see existing objects, or create_object to make one")
        })
    }

    /// Insert a loaded or new object.
    pub fn insert_object(&self, obj: Object) -> ToolResult<()> {
        let mut map = write(&self.objects);
        self.check_name_free(&map, &obj.name, None)?;
        let name = obj.name.clone();
        map.insert(name.clone(), Arc::new(RwLock::new(obj)));
        drop(map);
        self.notify_changed(&name);
        Ok(())
    }

    pub fn create_object(&self, ctx: &ToolContext, name: &str) -> ToolResult<()> {
        let mut obj = Object::new(name)?;
        obj.history.limit = self.config.undo_limit;
        let version = obj.version;
        self.insert_object(obj)?;
        self.record(
            ctx,
            Activity {
                object: name.to_string(),
                version,
                ..Default::default()
            },
        );
        self.notify_preview();
        Ok(())
    }

    pub fn delete_object(&self, ctx: &ToolContext, name: &str) -> ToolResult<()> {
        let arc = self.object(name)?;
        let version = {
            let mut obj = write(&arc);
            self.check_owner(ctx, &mut obj)?;
            obj.version
        };
        write(&self.objects).remove(name);
        self.record(
            ctx,
            Activity {
                object: name.to_string(),
                version,
                ..Default::default()
            },
        );
        self.activity_log().forget(name);
        self.notify_removed(name);
        self.notify_preview();
        Ok(())
    }

    pub fn rename_object(&self, ctx: &ToolContext, name: &str, new_name: &str) -> ToolResult<u64> {
        fm_scene::validate_name("object", new_name)?;
        let mut map = write(&self.objects);
        self.check_name_free(&map, new_name, Some(name))?;
        let arc = map
            .get(name)
            .cloned()
            .ok_or_else(|| ToolError::not_found(format!("object '{name}' does not exist")))?;
        let version = {
            let mut obj = write(&arc);
            self.check_owner(ctx, &mut obj)?;
            check_version(ctx, &obj)?;
            obj.name = new_name.to_string();
            let root = obj.root();
            if obj.node_name(root) == name {
                let _ = obj.rename_node(root, new_name);
            }
            obj.version += 1;
            obj.version
        };
        map.remove(name);
        map.insert(new_name.to_string(), arc);
        self.record(
            ctx,
            Activity {
                object: new_name.to_string(),
                version,
                previous_name: Some(name.to_string()),
                ..Default::default()
            },
        );
        drop(map);
        self.notify_renamed(name, new_name);
        self.notify_preview();
        Ok(version)
    }

    // ------------------------------------------------------------ access

    /// Run a read-only closure on an object.
    pub fn read<R>(&self, name: &str, f: impl FnOnce(&Object) -> ToolResult<R>) -> ToolResult<R> {
        let arc = self.object(name)?;
        let obj = read(&arc);
        f(&obj)
    }

    /// Read several objects at once, given to `f` in the order of `names` (a name can be
    /// repeated). Never lock two objects any other way. A thread that locks one twice, or two
    /// threads that lock the same ones in different orders, wait forever once a writer waits
    /// between their locks: so each is locked once, in one order for everybody.
    pub fn read_many<R>(
        &self,
        names: &[String],
        f: impl FnOnce(&[&Object]) -> ToolResult<R>,
    ) -> ToolResult<R> {
        let arcs = names
            .iter()
            .map(|n| self.object(n))
            .collect::<ToolResult<Vec<_>>>()?;
        // By address, which a rename does not change.
        let locks: BTreeMap<_, _> = arcs.iter().map(|a| (Arc::as_ptr(a), a)).collect();
        let guards: BTreeMap<_, _> = locks.into_iter().map(|(at, a)| (at, read(a))).collect();
        let objects: Vec<&Object> = arcs.iter().map(|a| &*guards[&Arc::as_ptr(a)]).collect();
        f(&objects)
    }

    fn check_owner(&self, ctx: &ToolContext, obj: &mut Object) -> ToolResult<()> {
        if let (Some(owner), Some(seen)) = (&obj.owner, obj.owner_seen) {
            if seen.elapsed() > self.config.owner_timeout {
                obj.owner = None;
                obj.owner_seen = None;
            } else if ctx.agent_id() != Some(owner.as_str()) {
                return Err(ToolError::new(
                    ErrorCode::NotOwner,
                    format!("object '{}' is claimed by agent '{owner}'", obj.name),
                )
                .hint(
                    "pass the owner's agent_id, wait for release_object, or work on another object",
                )
                .details(serde_json::json!({ "owner": owner })));
            } else {
                obj.owner_seen = Some(Instant::now());
            }
        }
        Ok(())
    }

    /// Run a mutation atomically: owner and version checks, snapshot for undo,
    /// restore on error, version bump on success.
    pub fn mutate<R>(
        &self,
        ctx: &ToolContext,
        name: &str,
        f: impl FnOnce(&mut Object) -> ToolResult<R>,
    ) -> ToolResult<(R, u64)> {
        self.mutate_with(ctx, name, true, f)
    }

    /// Like [`Engine::mutate`]; `record = false` skips the undo stack (used by undo/redo/rollback).
    pub fn mutate_with<R>(
        &self,
        ctx: &ToolContext,
        name: &str,
        record: bool,
        f: impl FnOnce(&mut Object) -> ToolResult<R>,
    ) -> ToolResult<(R, u64)> {
        let arc = self.object(name)?;
        let mut obj = write(&arc);
        self.check_owner(ctx, &mut obj)?;
        check_version(ctx, &obj)?;
        let before = obj.state.clone();
        // A panic must not leave a half-edited object behind (it would be saved).
        let res = catch_unwind(AssertUnwindSafe(|| f(&mut obj))).unwrap_or_else(|p| {
            Err(ToolError::internal(format!(
                "the operation panicked: {}; the object is unchanged",
                panic_message(p.as_ref())
            )))
        });
        match res {
            Ok(r) => {
                #[cfg(debug_assertions)]
                for (id, m) in &obj.state.meshes {
                    if let Err(e) = m.check_invariants() {
                        let msg = format!("internal mesh invariant violated in mesh {id}: {e}");
                        obj.restore(before);
                        return Err(ToolError::internal(msg));
                    }
                }
                // A saved object that breaks this cannot be loaded again.
                debug_assert!(obj.state.is_tree(), "the nodes are no longer a tree");
                let nodes = changed_nodes(&before, &obj.state);
                if record {
                    obj.history.push(before);
                }
                obj.version += 1;
                obj.update_watermarks();
                let v = obj.version;
                // While the object is locked: its version and revision change together.
                self.record(
                    ctx,
                    Activity {
                        object: name.to_string(),
                        version: v,
                        nodes,
                        ..Default::default()
                    },
                );
                drop(obj);
                self.notify_changed(name);
                self.notify_preview();
                Ok((r, v))
            }
            Err(e) => {
                obj.restore(before);
                Err(e)
            }
        }
    }

    /// Mutate without the version / owner checks or history (claim/release bookkeeping).
    pub fn with_object_mut<R>(
        &self,
        name: &str,
        f: impl FnOnce(&mut Object) -> ToolResult<R>,
    ) -> ToolResult<R> {
        let arc = self.object(name)?;
        let mut obj = write(&arc);
        f(&mut obj)
    }

    /// Insert an object loaded from disk (no change notification).
    pub fn insert_object_quiet(&self, obj: Object) -> ToolResult<()> {
        let mut map = write(&self.objects);
        if map.contains_key(&obj.name) {
            return Err(ToolError::new(
                ErrorCode::AlreadyExists,
                format!("object '{}' already exists", obj.name),
            ));
        }
        map.insert(obj.name.clone(), Arc::new(RwLock::new(obj)));
        Ok(())
    }

    /// Change object metadata (checkpoints) with the owner check, without a
    /// version bump or undo entry. The change is persisted.
    pub fn meta_mutate<R>(
        &self,
        ctx: &ToolContext,
        name: &str,
        f: impl FnOnce(&mut Object) -> ToolResult<R>,
    ) -> ToolResult<R> {
        let arc = self.object(name)?;
        let r = {
            let mut obj = write(&arc);
            self.check_owner(ctx, &mut obj)?;
            f(&mut obj)?
        };
        self.notify_changed(name);
        Ok(r)
    }

    pub fn owner_timeout(&self) -> Duration {
        self.config.owner_timeout
    }
}

/// The text of a caught panic.
pub fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

pub(crate) fn check_version(ctx: &ToolContext, obj: &Object) -> ToolResult<()> {
    if let Some(ev) = ctx.meta.expected_version
        && ev != obj.version
    {
        return Err(ToolError::new(
            ErrorCode::Conflict,
            format!(
                "object '{}' is at version {}, not {ev}",
                obj.name, obj.version
            ),
        )
        .hint("re-read the object (describe) and retry with the current version")
        .details(serde_json::json!({ "current_version": obj.version })));
    }
    Ok(())
}
