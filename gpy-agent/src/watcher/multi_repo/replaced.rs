//! Re-arming repositories deleted and recreated at the same path while their
//! shells stayed put, which no registration reports.

use super::{DirIdentity, MultiRepoWatcher, WatchTarget, dir_identity, identity_changed};
use crate::debug_log;
use crate::sync_ext::MutexExt;
use std::path::{Path, PathBuf};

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
        self.rearm_replaced_with(dir_identity);
    }

    /// [`Self::rearm_replaced_repos`], reading the disk through `identity`.
    ///
    /// A read can block for as long as a dead mount takes to time out. The
    /// first comparison therefore holds no lock, and `ops_lock` is taken only
    /// when it found a repository to re-arm.
    pub(super) fn rearm_replaced_with(&self, identity: impl Fn(&Path) -> DirIdentity) {
        let suspects = self.replaced_among(None, &identity);
        if suspects.is_empty() {
            return;
        }
        let _ops_guard = self.ops_lock.lock_or_recover();
        // Compared again: while this waited for the lock, a joining client
        // may have re-armed a suspect, or its last client may have left.
        for git_root in self.replaced_among(Some(&suspects), &identity) {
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

    /// The repositories with clients, all of them or those among `only`,
    /// whose working root or git directory `identity` no longer reports as
    /// the watched one. Paths and watched identities are copied under the
    /// `watched_repos` lock; the disk is read after it is released.
    fn replaced_among(
        &self,
        only: Option<&[PathBuf]>,
        identity: &impl Fn(&Path) -> DirIdentity,
    ) -> Vec<PathBuf> {
        let watched: Vec<Watched> = self
            .watched_repos
            .lock_or_recover()
            .values()
            .filter(|repo| {
                !repo.clients.is_empty() && only.is_none_or(|roots| roots.contains(&repo.git_root))
            })
            .map(|repo| Watched {
                root: repo.git_root.clone(),
                git_dir: repo.git_dir.clone(),
                root_id: repo.git_root_id,
                git_dir_id: repo.git_dir_id,
            })
            .collect();
        watched
            .into_iter()
            .filter(|repo| {
                identity_changed(repo.root_id, identity(&repo.root))
                    || identity_changed(repo.git_dir_id, identity(&repo.git_dir))
            })
            .map(|repo| repo.root)
            .collect()
    }
}

/// What the replacement check needs of a watched repository once the
/// `watched_repos` lock is released.
struct Watched {
    root: PathBuf,
    git_dir: PathBuf,
    root_id: DirIdentity,
    git_dir_id: DirIdentity,
}
