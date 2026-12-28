//! When an incremental (pathspec-limited) scan must become a full one.
//!
//! An incremental scan replaces the cached entries under the changed paths and
//! keeps every other. That equals a full scan only while the change leaves the
//! status of unnamed paths alone and git's answer for the named ones does not
//! depend on the rest of the repository. [`affects_other_paths`] judges the
//! changed path before a scan, [`matches_full_scan`] its result after one.

use super::FileStatus;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Whether a change to the repository-relative path `relative` can alter the
/// status of paths a scan of it would not name.
///
/// - Anything below a `.git` entry: git never reports its internals, so an
///   empty result would read as clean.
/// - `.gitignore` and `.gitattributes` at any depth: they reclassify files.
/// - `.gitmodules` at the root, the only place git reads it: its `ignore`
///   settings hide and reveal submodules.
#[must_use]
pub(crate) fn affects_other_paths(relative: &Path) -> bool {
    relative.components().any(|c| c.as_os_str() == ".git")
        || relative.ends_with(".gitignore")
        || relative.ends_with(".gitattributes")
        || relative == Path::new(".gitmodules")
}

/// Whether replacing the `cached` entries under `scanned` with `results`, the
/// pathspec scan of those paths, gives the file map a full scan would.
///
/// It may not when:
///
/// - Git collapsed an untracked directory to `dir/`: a cached untracked entry
///   is an ancestor of a scanned path, or the scan reports a nested untracked
///   file the cache does not hold. One it holds was listed by itself in a
///   full scan, so its directory has files in the index, and only an index
///   change, which is a full scan, takes them away.
/// - The scan disagrees with the cache about which scanned paths are staged.
///   A worktree edit stages nothing, so either the pathspec cut a staged
///   rename in half (git pairs renames across the paths it is given only, and
///   reports the lone source as deleted), or the index has moved.
/// - A file marked with `git add -N` is involved. Git pairs such files with
///   deleted ones as renames in the worktree, where any edit can make or
///   break a pair and change a path this scan did not name.
#[must_use]
pub(super) fn matches_full_scan(
    cached: &HashMap<PathBuf, FileStatus>,
    scanned: &[&Path],
    results: &HashMap<PathBuf, FileStatus>,
    ignore_case: bool,
) -> bool {
    let collapsed_ancestor = || {
        cached
            .iter()
            .filter(|(_, status)| status.untracked)
            .any(|(path, _)| {
                scanned.iter().any(|relative| {
                    !paths_equal(path, relative, ignore_case)
                        && path_starts_with(relative, path, ignore_case)
                })
            })
    };
    let nested_untracked = || {
        results.iter().any(|(path, status)| {
            status.untracked
                && path.parent().is_some_and(|parent| !parent.is_empty())
                && !cached.get(path).is_some_and(|known| known.untracked)
        })
    };
    let intent_to_add = || {
        cached
            .values()
            .chain(results.values())
            .any(|status| status.intent_to_add)
    };
    !collapsed_ancestor()
        && !nested_untracked()
        && !intent_to_add()
        && same_staged_paths(cached, scanned, results, ignore_case)
}

/// Whether `cached` alone rules an incremental scan of `scanned` out:
/// [`matches_full_scan`] refuses whatever such a scan reports, so the caller
/// need not run it. Paths are compared as spelled; one that differs in case
/// only is left to that check.
#[must_use]
pub(super) fn rules_out_incremental(
    cached: &HashMap<PathBuf, FileStatus>,
    scanned: &[&Path],
) -> bool {
    cached.iter().any(|(path, status)| {
        status.intent_to_add
            || (status.untracked
                && scanned
                    .iter()
                    .any(|relative| *relative != path.as_path() && relative.starts_with(path)))
    })
}

/// Whether `results` stages exactly the paths under `scanned` that `cached` does.
fn same_staged_paths(
    cached: &HashMap<PathBuf, FileStatus>,
    scanned: &[&Path],
    results: &HashMap<PathBuf, FileStatus>,
    ignore_case: bool,
) -> bool {
    let is_staged = |files: &HashMap<PathBuf, FileStatus>, path: &Path| {
        files.get(path).is_some_and(|status| status.staged)
    };
    results
        .iter()
        .all(|(path, status)| !status.staged || is_staged(cached, path))
        && cached
            .iter()
            .filter(|(_, status)| status.staged)
            .all(|(path, _)| {
                is_staged(results, path)
                    || !scanned
                        .iter()
                        .any(|relative| path_starts_with(path, relative, ignore_case))
            })
}

/// `path.starts_with(prefix)`, optionally comparing components
/// ASCII-case-insensitively (a `core.ignorecase=true` repository).
pub(super) fn path_starts_with(path: &Path, prefix: &Path, ignore_case: bool) -> bool {
    if !ignore_case {
        return path.starts_with(prefix);
    }
    let mut path_components = path.components();
    prefix.components().all(|wanted| {
        path_components
            .next()
            .is_some_and(|actual| actual.as_os_str().eq_ignore_ascii_case(wanted.as_os_str()))
    })
}

/// Whether `left` and `right` name the same path under the comparison
/// [`path_starts_with`] uses.
fn paths_equal(left: &Path, right: &Path, ignore_case: bool) -> bool {
    path_starts_with(left, right, ignore_case) && path_starts_with(right, left, ignore_case)
}
