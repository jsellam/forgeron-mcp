//! The files of exports: written whole or not at all, and never over those of a newer export.

use fm_core::{ToolError, ToolResult};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The exports that are running. The objects are free while textures are optimized, so another
/// export to the same file can start later and end sooner.
#[derive(Debug, Default)]
pub struct Exports(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    /// How many have started: the number of the last one.
    started: u64,
    running: BTreeSet<u64>,
    /// The files written while an older export was running, each with the number of its export.
    /// They are forgotten once no older one is left, so that the list stays short.
    written: BTreeMap<PathBuf, u64>,
}

/// An export that is running, until it is dropped.
#[derive(Debug)]
pub struct RunningExport<'a> {
    exports: &'a Exports,
    number: u64,
}

impl Exports {
    /// To be called while the objects are locked: a later export then holds no older version.
    pub fn start(&self) -> RunningExport<'_> {
        let mut state = self.state();
        state.started += 1;
        let number = state.started;
        state.running.insert(number);
        RunningExport {
            exports: self,
            number,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl RunningExport<'_> {
    /// Write the file at `path`, unless an export that started later has written it: `false`.
    pub fn write(self, path: &Path, bytes: &[u8]) -> ToolResult<bool> {
        let file = TempFile::write(path, bytes)?;
        // Locked until the file has its name, or another could take it in between.
        let mut state = self.exports.state();
        let mut newer = state.written.iter().filter(|(_, n)| **n > self.number);
        if newer.any(|(written, _)| is_same_file(written, path)) {
            return Ok(false);
        }
        file.rename(path)?;
        if state.running.first() < Some(&self.number) {
            state.written.insert(path.to_path_buf(), self.number);
        }
        Ok(true)
    }
}

impl Drop for RunningExport<'_> {
    fn drop(&mut self) {
        let mut state = self.exports.state();
        state.running.remove(&self.number);
        let oldest = state.running.first().copied();
        let matters = |n: u64| oldest.is_some_and(|oldest| oldest < n);
        state.written.retain(|_, n| matters(*n));
    }
}

/// Whether two paths name one file, through links to folders or in another case. A link that is
/// itself at the end of a path is not followed: a write replaces it.
fn is_same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    let id = |p: &Path| {
        use std::os::unix::fs::MetadataExt;
        p.symlink_metadata().map(|m| (m.dev(), m.ino()))
    };
    #[cfg(not(unix))]
    let id = |p: &Path| p.canonicalize();
    matches!((id(a), id(b)), (Ok(a), Ok(b)) if a == b)
}

/// Atomic file write: a temporary file in the same directory, then a rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> ToolResult<()> {
    TempFile::write(path, bytes)?.rename(path)
}

/// Rename a file, over the one that has that name. Windows refuses while another program has one
/// of them open, as an antivirus does for an instant with new files: it is tried for a second.
pub fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let start = Instant::now();
    loop {
        match std::fs::rename(from, to) {
            Err(e) if is_in_use(&e) && !to.is_dir() && start.elapsed() < Duration::from_secs(1) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            done => return done,
        }
    }
}

fn is_in_use(e: &std::io::Error) -> bool {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32))
}

/// Removed when it is dropped before it has its final name.
struct TempFile(PathBuf);

impl TempFile {
    /// Write `bytes` next to `path`, creating its folder.
    fn write(path: &Path, bytes: &[u8]) -> ToolResult<TempFile> {
        // Two writes of one file at once must not share it.
        static COUNT: AtomicU64 = AtomicU64::new(0);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| ToolError::io(format!("cannot create {}: {e}", dir.display())))?;
        }
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let tmp = TempFile(path.with_extension(format!("tmp{}-{count}", std::process::id())));
        // Synced before the rename, or a power cut could leave an empty file under the final name.
        std::fs::File::create(&tmp.0)
            .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
            .map_err(|e| ToolError::io(format!("cannot write {}: {e}", tmp.0.display())))?;
        Ok(tmp)
    }

    fn rename(self, path: &Path) -> ToolResult<()> {
        replace_file(&self.0, path)
            .map_err(|e| ToolError::io(format!("cannot write {}: {e}", path.display())))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // Nothing is there any more after a rename.
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A daemon runs for weeks: only what an older export still running may meet is kept.
    #[test]
    fn written_files_are_forgotten() {
        let dir = std::env::temp_dir().join(format!("fm-exports-{}", std::process::id()));
        let exports = Exports::default();
        let kept = || exports.state().written.len();
        let write = |export: RunningExport, name: &str| export.write(&dir.join(name), b"x");
        assert!(write(exports.start(), "a").unwrap());
        assert_eq!(kept(), 0);
        let (old, failed) = (exports.start(), exports.start());
        for _ in 0..3 {
            for name in ["a", "b"] {
                assert!(write(exports.start(), name).unwrap());
            }
        }
        assert_eq!(kept(), 2);
        drop(failed);
        let young = exports.start();
        assert!(!write(old, "a").unwrap());
        assert_eq!(kept(), 0);
        assert!(write(young, "a").unwrap());
        assert!(exports.state().running.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// As an antivirus does.
    #[cfg(windows)]
    #[test]
    fn a_file_that_is_open_for_an_instant_is_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("fm-in-use-{}", std::process::id()));
        std::fs::write(&path, b"old").unwrap();
        let mut only_reads = std::fs::OpenOptions::new();
        let open = only_reads.read(true).share_mode(1).open(&path).unwrap();
        assert!(std::fs::rename(&path, path.with_extension("other")).is_err());
        std::thread::scope(|s| {
            s.spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                drop(open);
            });
            write_atomic(&path, b"new").unwrap();
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        std::fs::remove_file(&path).unwrap();
    }
}
