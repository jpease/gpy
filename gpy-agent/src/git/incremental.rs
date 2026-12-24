//! When an incremental (pathspec-limited) scan must become a full one.
//!
//! An incremental scan replaces the cached entries under the changed paths and
//! keeps every other. That equals a full scan only while the change leaves the
//! status of unnamed paths alone; [`affects_other_paths`] judges that.

use std::path::Path;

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
