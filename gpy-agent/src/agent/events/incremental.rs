//! The incremental route of a git refresh: which changed paths allow a
//! pathspec-limited scan, and that scan folded into the cached status.

use super::{AgentContext, RepoRefresh, write_status_caches};
use crate::config::Config;
use crate::debug_log;
use crate::git::incremental::affects_other_paths;
use crate::git::status::GitBackend;
use crate::watcher::GitPaths;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Pathspec hint for an incremental scan of a git event, or `None` for a full scan.
///
/// Escalates the whole burst on a path that affects others
/// ([`affects_other_paths`]), the repo root or paths outside it, and
/// [`GitPaths::WholeRepo`].
pub(super) fn git_paths_hint(paths: &GitPaths, git_root: &Path) -> Option<Vec<PathBuf>> {
    let candidates = paths.as_slice()?;
    if candidates.is_empty() {
        return None;
    }

    for path in candidates {
        if affects_other_paths(incremental_relative_path(path, git_root)?) {
            return None;
        }
    }

    Some(candidates.to_vec())
}

/// Repo-relative path for an incremental scan, or `None` outside `git_root` or
/// for the root itself (git rejects an empty pathspec).
pub(super) fn incremental_relative_path<'a>(
    changed: &'a Path,
    git_root: &Path,
) -> Option<&'a Path> {
    let relative_path = changed.strip_prefix(git_root).ok()?;
    if relative_path.is_empty() {
        return None;
    }
    Some(relative_path)
}

/// Map a path inside a nested working tree (submodule or nested repo) to that
/// tree's root, since the superproject pathspec would match nothing below it.
/// The outermost directory holding `.git` wins.
fn nested_worktree_root(relative: &Path, git_root: &Path) -> PathBuf {
    relative
        .ancestors()
        .skip(1)
        .take_while(|dir| !dir.is_empty())
        .filter(|dir| git_root.join(dir).join(".git").symlink_metadata().is_ok())
        .last()
        .unwrap_or(relative)
        .to_path_buf()
}

/// Pathspec-limited incremental status update for `changed`; `None` means fall
/// back to a full scan.
///
/// A path missing from the output is clean now (that is how git reports it,
/// including a rename's source); `.git` paths never reach here. What the
/// cache refuses whatever git answers (no entry, a stale one, a file added
/// with `git add -N`, a path below an untracked directory reported whole)
/// is asked before the scan, so such an event costs the full scan alone.
pub(super) fn try_incremental_update_with<B: GitBackend>(
    backend: &B,
    ctx: &AgentContext,
    git_root: &Path,
    config: &Config,
    changed: &[PathBuf],
) -> RepoRefresh {
    let mut relative_paths: Vec<PathBuf> = Vec::with_capacity(changed.len());
    for path in changed {
        let Some(relative) = incremental_relative_path(path, git_root) else {
            return RepoRefresh::NOTHING;
        };
        let scan_path = nested_worktree_root(relative, git_root);
        // Index may use another Unicode normalization (NFC vs NFD on macOS),
        // so the pathspec could match nothing; fall back to a full scan.
        if !scan_path.to_str().is_some_and(str::is_ascii) {
            return RepoRefresh::NOTHING;
        }
        if !relative_paths.contains(&scan_path) {
            relative_paths.push(scan_path);
        }
    }
    if relative_paths.is_empty()
        || ctx
            .cache
            .refuses_incremental_canonical(git_root, &relative_paths)
    {
        return RepoRefresh::NOTHING;
    }

    match backend.pathspec_status(
        git_root,
        &relative_paths,
        Duration::from_secs(config.git.timeout_seconds.get()),
    ) {
        Ok(scan) => {
            let Some(updated_status) = ctx.cache.update_paths_canonical(
                git_root,
                &relative_paths,
                &scan.files,
                scan.ignore_case,
            ) else {
                return RepoRefresh::NOTHING;
            };
            debug_log!(
                "agent",
                "Incremental cache update for {} path(s) under {}",
                relative_paths.len(),
                git_root.display()
            );
            let cache_write = write_status_caches(ctx, git_root, config, &updated_status);
            RepoRefresh {
                status: Some(updated_status),
                cache_write,
            }
        }
        Err(e) => {
            debug_log!("agent", "Incremental check failed: {}", e);
            RepoRefresh::NOTHING
        }
    }
}
