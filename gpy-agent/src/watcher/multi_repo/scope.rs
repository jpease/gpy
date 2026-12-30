//! What [`MultiRepoWatcher`] arms: the repository a client's directory
//! resolves to, the repository filter, and the home/root exclusion from
//! recursive worktree watching.

use super::{MultiRepoWatcher, WatchTarget, WatchedRepo};
use crate::debug_log;
use crate::sync_ext::MutexExt;
use crate::{Error, Result};
use std::fs;
use std::path::{Path, PathBuf};

/// Where a client's directory resolves to.
pub(super) struct RepoTarget {
    pub(super) git_root: PathBuf,
    pub(super) git_dir: PathBuf,
    pub(super) watch_worktree: bool,
}

/// A repository rooted at `/` or at the user's home directory (a dotfiles
/// repository) owns every non-repository directory beneath it, so a recursive
/// worktree watch would cover far more than the project the user is in.
fn is_home_or_filesystem_root(git_root: &Path) -> bool {
    git_root.parent().is_none()
        || crate::paths::home_path()
            .is_some_and(|home| fs::canonicalize(&home).unwrap_or(home) == git_root)
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the `scope` helpers live in their own submodule of the watcher"
)]
impl<T: WatchTarget> MultiRepoWatcher<T> {
    /// Whether `git_root` gets a recursive worktree watch: `git.watch_worktree`
    /// is in effect and the root is neither the home directory nor `/`.
    pub(super) fn worktree_watch_wanted(&self, git_root: &Path) -> bool {
        self.registry.worktree_enabled() && !is_home_or_filesystem_root(git_root)
    }

    /// The repository `cwd` belongs to; `None` when outside any repo, the
    /// repository filter skips it, or its git directory is not safe to watch
    /// ([`crate::git::watchable_common_dir`]).
    ///
    /// # Errors
    /// Returns an error if the repository's git directory cannot be resolved.
    pub(super) fn discover_repo(&self, cwd: &Path) -> Result<Option<RepoTarget>> {
        let Some(git_root) = crate::git::find_worktree_root(cwd) else {
            debug_log!("watcher", "No git root found for {}", cwd.display());
            return Ok(None);
        };

        if !self.registry.repo_allowed(&git_root) {
            debug_log!(
                "watcher",
                "Repository {} is skipped; not watching",
                git_root.display()
            );
            return Ok(None);
        }

        let git_dir = crate::git::resolve_gitdir(&git_root)
            .map(|dir| fs::canonicalize(&dir).unwrap_or(dir))
            .ok_or_else(|| {
                Error::watcher(format!(
                    "Could not resolve git directory at {}",
                    git_root.display()
                ))
            })?;
        if let Err(rejected) = crate::git::watchable_common_dir(&git_root, &git_dir) {
            debug_log!(
                "watcher",
                "Not watching {}: its git metadata points at {}, which is not safe to watch",
                git_root.display(),
                rejected.display()
            );
            return Ok(None);
        }
        let watch_worktree = self.worktree_watch_wanted(&git_root);
        Ok(Some(RepoTarget {
            git_root,
            git_dir,
            watch_worktree,
        }))
    }

    /// Log once per arming that `git_root` gets its gitdir watched only.
    pub(super) fn log_gitdir_only_scope(&self, git_root: &Path) {
        if self.registry.worktree_enabled() && is_home_or_filesystem_root(git_root) {
            debug_log!(
                "watcher",
                "{} is the home directory or a filesystem root; watching its gitdir only",
                git_root.display()
            );
        }
    }

    /// Apply the registry's repository filter to a running watcher: stop
    /// watching rejected repositories, then re-attach every client in
    /// `clients` (`(pid, cwd)`), which arms repositories the filter now allows.
    pub fn resync_repo_filter(&self, clients: &[(u32, PathBuf)]) {
        let _ops_guard = self.ops_lock.lock_or_recover();

        let rejected: Vec<WatchedRepo> = self
            .watched_repos
            .lock_or_recover()
            .values_mut()
            .filter(|repo| !self.registry.repo_allowed(&repo.git_root))
            .map(|repo| {
                repo.clients.clear();
                repo.clone()
            })
            .collect();
        for repo in &rejected {
            debug_log!(
                "watcher",
                "Repository {} is now skipped; unwatching",
                repo.git_root.display()
            );
        }
        self.tear_down_repos(&rejected);

        for (pid, cwd) in clients {
            if let Err(err) = self.attach_pid_to(*pid, cwd) {
                debug_log!(
                    "watcher",
                    "Failed to re-attach client {pid} at {}: {err}",
                    cwd.display()
                );
            }
        }
    }
}
