//! Temp directories behind [`InstantPromptCache::new_for_test`].
//!
//! A directory is removed when its [`TestDir`] drops. That alone is not enough:
//! the agent hands `AgentContext` clones, and with them the cache, to detached
//! jobs (`ipc::handlers::spawn_detached`: language refreshes, background git
//! writes) that a test cannot join, and a test process exits as soon as its
//! last test returns. A job still running then holds the last reference, the
//! drop never runs, and the directory stays in the temp dir.
//!
//! Nothing runs at process exit without `unsafe`, so the first
//! [`TestDir::reserve`] in each process sweeps instead: it removes every
//! `<temp dir>/gpy-test-instant-cache/<pid>-<n>` directory whose `<pid>` is
//! not a live process. The directories share one parent so the sweep lists
//! only that parent, not the whole temp dir (35 ms for 68 000 entries on the
//! development machine, per process). A directory left by a run therefore stays until the next test
//! process starts; at most the directories of the processes that ended last
//! remain. A recycled pid that now belongs to an unrelated live process only
//! delays the removal. Where liveness cannot be checked (non-Unix), nothing is
//! swept.
//!
//! [`InstantPromptCache::new_for_test`]: super::InstantPromptCache::new_for_test

use crate::ipc::ClientDirectory;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

/// Directory under the temp dir holding every test cache, named `<pid>-<n>`.
const PARENT: &str = "gpy-test-instant-cache";

/// A uniquely named directory path under [`PARENT`], removed on drop. The
/// directory itself is created by the cache.
pub(super) struct TestDir(PathBuf);

impl TestDir {
    /// Reserve a fresh path, first sweeping the directories of dead processes
    /// once per process.
    pub(super) fn reserve() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        static SWEPT: Once = Once::new();
        let parent = std::env::temp_dir().join(PARENT);
        SWEPT.call_once(|| sweep_dead(&parent, ClientDirectory::is_client_alive));
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(parent.join(format!("{}-{n}", std::process::id())))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            crate::debug_log!("cache", "Failed to remove {}: {e}", self.0.display());
        }
    }
}

/// The `<pid>` of a directory name `<pid>-<n>`, with both fields plain decimal
/// numbers; `None` for any other name.
fn owner_pid(name: &str) -> Option<u32> {
    let (pid, n) = name.split_once('-')?;
    let decimal = |field: &str| !field.is_empty() && field.bytes().all(|b| b.is_ascii_digit());
    if !decimal(pid) || !decimal(n) {
        return None;
    }
    pid.parse().ok()
}

/// Remove the test cache directories in `parent` whose owner `is_alive`
/// rejects, except this process's own. Symlinks are never followed; a
/// directory another sweep removed first is not an error.
fn sweep_dead(parent: &Path, is_alive: impl Fn(u32) -> bool) {
    if !parent
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_dir())
    {
        return;
    }
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let own = std::process::id();
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(owner_pid) else {
            continue;
        };
        if pid == own || is_alive(pid) {
            continue;
        }
        let is_dir = entry
            .path()
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_dir());
        if is_dir
            && let Err(e) = std::fs::remove_dir_all(entry.path())
            && e.kind() != std::io::ErrorKind::NotFound
        {
            crate::debug_log!("cache", "Failed to sweep {}: {e}", entry.path().display());
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::sweep_dead;
    use crate::ipc::ClientDirectory;

    fn make(parent: &std::path::Path, name: &str) -> std::io::Result<std::path::PathBuf> {
        let dir = parent.join(name);
        std::fs::create_dir_all(dir.join("inner"))?;
        std::fs::write(dir.join("inner/file"), b"x")?;
        Ok(dir)
    }

    #[test]
    fn sweep_removes_dead_owners_only() -> std::io::Result<()> {
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn child");
        let dead_pid = child.id();
        child.wait().expect("reap child");
        assert!(!ClientDirectory::is_client_alive(dead_pid));

        let parent = tempfile::tempdir().expect("temp parent");
        let root = parent.path();
        let dead = make(root, &format!("{dead_pid}-0"))?;
        let own = make(root, &format!("{}-0", std::process::id()))?;
        let lookalikes = [
            format!("{dead_pid}"),
            format!("{dead_pid}-x"),
            format!("-{dead_pid}-0"),
            format!("{dead_pid}-0-1"),
            format!("+{dead_pid}-0"),
        ]
        .iter()
        .map(|name| make(root, name))
        .collect::<std::io::Result<Vec<_>>>()?;

        sweep_dead(root, ClientDirectory::is_client_alive);

        assert!(!dead.exists(), "a dead owner's directory is removed");
        assert!(own.exists(), "this process's directory stays");
        for kept in lookalikes {
            assert!(
                kept.exists(),
                "{} is not a test cache directory",
                kept.display()
            );
        }
        Ok(())
    }

    #[test]
    fn sweep_keeps_directories_of_live_owners_and_symlinks() -> std::io::Result<()> {
        let parent = tempfile::tempdir().expect("temp parent");
        let root = parent.path();
        let live = make(root, "1-0")?;
        let target = make(root, "target")?;
        let link = root.join("999999999-0");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");

        sweep_dead(root, |pid| pid == 1);

        assert!(live.exists(), "a live owner's directory stays");
        assert!(
            target.join("inner/file").exists(),
            "a symlink is not followed"
        );
        assert!(link.symlink_metadata().is_ok(), "the symlink itself stays");
        Ok(())
    }
}
