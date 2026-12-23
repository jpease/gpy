//! Re-arming repositories deleted and recreated at the same path while their
//! shells stayed put, which no registration reports.

use super::{MultiRepoWatcher, WatchTarget, dir_identity};
use crate::debug_log;
use crate::sync_ext::MutexExt;
use std::path::PathBuf;

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the replaced-repository check lives in its own submodule of the watcher"
)]
impl<T: WatchTarget> MultiRepoWatcher<T> {
    /// Re-arm every repository with clients whose working root or git
    /// directory is no longer the watched one: inotify watches an inode, so a
    /// repository recreated at the same path reports nothing. A repository
    /// that is missing, or not one yet, is left for the next call. Failures
    /// are logged, so one cannot stop the others.
    pub fn rearm_replaced_repos(&self) {
        let _ops_guard = self.ops_lock.lock_or_recover();
        let replaced: Vec<PathBuf> = self
            .watched_repos
            .lock_or_recover()
            .values()
            .filter(|repo| {
                !repo.clients.is_empty()
                    && repo.was_replaced(dir_identity(&repo.git_root), dir_identity(&repo.git_dir))
            })
            .map(|repo| repo.git_root.clone())
            .collect();

        for git_root in replaced {
            // The root may have become a plain directory inside another
            // repository, which is not the one its clients are attached to.
            let target = match self.discover_repo(&git_root) {
                Ok(Some(found)) if found.git_root == git_root => found,
                Ok(_) => continue,
                Err(err) => {
                    debug_log!(
                        "watcher",
                        "Replaced repository {} has no git directory yet: {err}",
                        git_root.display()
                    );
                    continue;
                }
            };
            if let Err(err) =
                self.rearm_repo_watch(None, &git_root, &target.git_dir, target.watch_worktree)
            {
                debug_log!(
                    "watcher",
                    "Failed to re-arm replaced repository {}: {err}",
                    git_root.display()
                );
            }
        }
    }
}
