//! Reference-counted watches on the common git directory shared by linked worktrees.

use super::{ArmedWatches, MultiRepoWatcher, WatchTarget, unwatch_logged};
use crate::debug_log;
use crate::git::watchable_common_dir;
use crate::sync_ext::MutexExt;
use crate::watcher::watch_set::WatchMode;
use std::path::{Path, PathBuf};

/// Add `git_root` as a dependent of its common dir; the first arms watches.
/// The registry learns the common dir first: the poll backend picks its
/// poller from the registry.
pub(super) fn acquire_common_dir_watches<T: WatchTarget>(
    watcher: &MultiRepoWatcher<T>,
    w: &mut T,
    git_root: &Path,
    git_dir: &Path,
) {
    // Checked again here: a re-arm can reach this long after discovery.
    let Ok(Some(common_dir)) = watchable_common_dir(git_root, git_dir) else {
        return;
    };

    watcher
        .registry
        .register_common_gitdir(&common_dir, git_root);

    {
        let mut guard = watcher.common_watches.lock_or_recover();
        let entry = guard.entry(common_dir.clone()).or_default();
        let first_dependent = entry.dependents.is_empty();
        entry.dependents.insert(git_root.to_path_buf());
        if first_dependent {
            entry.armed = arm_common_dir(w, &common_dir);
        }
        drop(guard);
    }
}

/// Watch `<common>` shallow (`packed-refs`, `config`; a directory watch
/// survives git's lock-then-rename) and `<common>/refs` recursive (covers a
/// future `remotes/`), plus `reftable` and `info` shallowly for manifest and
/// exclude-file replacement.
/// Never recursive over `<common>`: the poll backend would stat-walk
/// `objects/**`. Already-covered paths are skipped. Optional subdirectories
/// absent at registration are picked up when the common watch is re-armed.
/// Symlinked subdirectories are skipped: the watch would follow them anywhere.
fn arm_common_dir(w: &mut impl WatchTarget, common_dir: &Path) -> ArmedWatches {
    let mut armed = Vec::new();

    if w.covers(common_dir) {
        debug_log!(
            "watcher",
            "Common gitdir {} already covered by an existing watch",
            common_dir.display()
        );
    } else if let Err(e) = w.watch_shallow(common_dir) {
        debug_log!(
            "watcher",
            "Shallow watch of common gitdir {} failed ({}); shared metadata changes may be missed",
            common_dir.display(),
            e
        );
    } else {
        armed.push((common_dir.to_path_buf(), WatchMode::Shallow));
    }

    for (name, mode) in [
        ("refs", WatchMode::Recursive),
        ("reftable", WatchMode::Shallow),
        ("info", WatchMode::Shallow),
    ] {
        let directory = common_dir.join(name);
        if !std::fs::symlink_metadata(&directory).is_ok_and(|meta| meta.is_dir())
            || w.covers(&directory)
        {
            continue;
        }
        let result = match mode {
            WatchMode::Recursive => w.watch(&directory),
            WatchMode::Shallow => w.watch_shallow(&directory),
        };
        if let Err(e) = result {
            debug_log!(
                "watcher",
                "Watch of common metadata {} failed ({}); shared changes may be missed",
                directory.display(),
                e
            );
        } else {
            armed.push((directory, mode));
        }
    }

    armed
}

/// Drop `git_root` from every common dir; unwatch when the last dependent
/// leaves, and re-arm survivors whose covering ancestor watch just went.
pub(super) fn release_common_dir_watches<T: WatchTarget>(
    watcher: &MultiRepoWatcher<T>,
    git_root: &Path,
) {
    let mut to_unwatch: ArmedWatches = Vec::new();
    let mut to_rearm: Vec<PathBuf> = Vec::new();

    // Release `common_watches` before taking the watcher lock: acquire
    // takes them in the opposite order.
    {
        let mut guard = watcher.common_watches.lock_or_recover();
        guard.retain(|common_dir, entry| {
            if entry.dependents.remove(git_root) {
                watcher
                    .registry
                    .unregister_common_gitdir(common_dir, git_root);
            }
            if entry.dependents.is_empty() {
                to_unwatch.append(&mut entry.armed);
                return false;
            }
            true
        });
        // Entries that armed nothing relied on an ancestor watch (usually
        // the main checkout's), which may have just been dropped.
        to_rearm.extend(
            guard
                .iter()
                .filter(|(_, entry)| entry.armed.is_empty())
                .map(|(common_dir, _)| common_dir.clone()),
        );
    }

    if to_unwatch.is_empty() && to_rearm.is_empty() {
        return;
    }

    let mut rearmed: Vec<(PathBuf, ArmedWatches)> = Vec::new();
    if let Some(w) = watcher.watcher.lock_or_recover().as_mut() {
        for (path, mode) in &to_unwatch {
            unwatch_logged(w, path, *mode);
        }
        for common_dir in to_rearm {
            let armed = arm_common_dir(w, &common_dir);
            if !armed.is_empty() {
                rearmed.push((common_dir, armed));
            }
        }
    }

    if rearmed.is_empty() {
        return;
    }
    let mut guard = watcher.common_watches.lock_or_recover();
    for (common_dir, armed) in rearmed {
        if let Some(entry) = guard.get_mut(&common_dir) {
            entry.armed = armed;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watcher::multi_repo::tests::{no_fault, recording_watcher, test_registry};

    #[test]
    fn common_subdirectories_are_watched_without_walking_objects() {
        let temp = tempfile::tempdir().unwrap();
        let common = std::fs::canonicalize(temp.path()).unwrap();
        for name in ["refs", "reftable", "info", "objects"] {
            std::fs::create_dir_all(common.join(name)).unwrap();
        }
        let watcher = recording_watcher(test_registry(true), no_fault());
        let mut guard = watcher.watcher.lock().unwrap();
        let target = guard.as_mut().unwrap();
        let armed = arm_common_dir(target, &common);
        assert_eq!(
            armed,
            vec![
                (common.clone(), WatchMode::Shallow),
                (common.join("refs"), WatchMode::Recursive),
                (common.join("reftable"), WatchMode::Shallow),
                (common.join("info"), WatchMode::Shallow),
            ]
        );
        for (path, mode) in armed {
            unwatch_logged(target, &path, mode);
        }
        assert!(!target.covers(&common.join("refs")));
        target.watch(&common).unwrap();
        assert_eq!(arm_common_dir(target, &common), Vec::new());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_common_subdirectory_is_not_watched() {
        let temp = tempfile::tempdir().unwrap();
        let common = std::fs::canonicalize(temp.path()).unwrap();
        std::os::unix::fs::symlink("/", common.join("refs")).unwrap();
        let watcher = recording_watcher(test_registry(true), no_fault());
        let mut guard = watcher.watcher.lock().unwrap();
        let armed = arm_common_dir(guard.as_mut().unwrap(), &common);
        assert_eq!(armed, vec![(common.clone(), WatchMode::Shallow)]);
    }
}
