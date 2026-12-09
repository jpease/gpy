//! Best-effort removal of cache files: the age sweep (at startup and hourly in
//! the agent), the restart clear of unrefreshable entries, one repository's
//! git caches, and every repository's but a kept set.

use super::key::{CACHE_KEY_CHUNK_BYTES, cache_key_path, split_key_path};
use super::name::parse_cache_file_name;
use crate::debug_log;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Age (by mtime) after which the age sweep removes an unused entry.
pub(super) const CACHE_ENTRY_MAX_AGE: Duration = Duration::from_hours(14 * 24);

/// Age after which a `.tmp-*` file is an orphan from a killed writer.
pub(super) const ORPHAN_TMP_MAX_AGE: Duration = Duration::from_hours(1);

/// Entries of `dir`; `None`, logged unless `dir` is missing, if it cannot be read.
fn read_entries(dir: &Path) -> Option<std::fs::ReadDir> {
    match std::fs::read_dir(dir) {
        Ok(entries) => Some(entries),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            debug_log!("cache", "Could not scan {}: {e}", dir.display());
            None
        }
    }
}

/// Whether `entry` is a chunk directory ([`CACHE_KEY_CHUNK_BYTES`] long, not
/// a symlink). Counted in characters, which equal bytes for today's ASCII
/// keys, so the chunk directories of keys older versions cut by character
/// are still swept.
fn is_chunk_dir(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().is_ok_and(|t| t.is_dir())
        && entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.chars().count() == CACHE_KEY_CHUNK_BYTES)
}

/// Call `visit` on every entry under `dir` except chunk directories, which
/// are descended into and removed once the visits leave them empty.
fn walk(dir: &Path, visit: &mut impl FnMut(&std::fs::DirEntry)) {
    let Some(entries) = read_entries(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if is_chunk_dir(&entry) {
            let path = entry.path();
            walk(&path, visit);
            // Fails, harmlessly, unless the walk emptied it.
            let _ = std::fs::remove_dir(&path);
        } else {
            visit(&entry);
        }
    }
}

/// Remove entries unused for [`CACHE_ENTRY_MAX_AGE`] and temp files orphaned
/// for [`ORPHAN_TMP_MAX_AGE`] under `dir`, ignoring errors.
/// Returns `(entries_removed, orphans_removed)`.
pub(super) fn prune_stale_entries(dir: &Path, now: SystemTime) -> (u64, u64) {
    let mut removed_entries = 0_u64;
    let mut removed_orphans = 0_u64;
    walk(dir, &mut |entry| {
        let path = entry.path();
        if !path.is_file() {
            return;
        }
        let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else {
            return;
        };
        let Ok(age) = now.duration_since(modified) else {
            // Future mtime (clock skew or in-flight write): leave it.
            return;
        };

        let is_orphan_tmp = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with(".tmp-"));
        let (limit, counter) = if is_orphan_tmp {
            (ORPHAN_TMP_MAX_AGE, &mut removed_orphans)
        } else {
            (CACHE_ENTRY_MAX_AGE, &mut removed_entries)
        };

        if age > limit && std::fs::remove_file(&path).is_ok() {
            *counter = counter.saturating_add(1);
        }
    });
    (removed_entries, removed_orphans)
}

/// Remove every cache file under `dir` that
/// [`is_unrefreshable`](super::name::CacheFileName::is_unrefreshable).
pub(super) fn clear_unrefreshable_files(dir: &Path) {
    walk(dir, &mut |entry| {
        let file_name = entry.file_name();
        if file_name
            .to_str()
            .and_then(parse_cache_file_name)
            .is_some_and(|name| name.is_unrefreshable())
            && let Err(e) = std::fs::remove_file(entry.path())
        {
            debug_log!(
                "cache",
                "Could not remove unrefreshable cache {}: {e}",
                entry.path().display()
            );
        }
    });
}

/// Delete the git cache files of `key` under `cache_dir`. Only the key's own
/// directory is scanned: files below it belong to longer keys.
pub(super) fn remove_git_files(cache_dir: &Path, key: &str) {
    let stem = cache_key_path(key);
    let (dir, last_chunk) = split_key_path(cache_dir, &stem);
    let Some(entries) = read_entries(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        if file_name
            .to_str()
            .and_then(parse_cache_file_name)
            .is_some_and(|name| name.kind.is_git() && name.key == last_chunk)
            && let Err(e) = std::fs::remove_file(entry.path())
        {
            debug_log!(
                "cache",
                "Could not remove git cache {}: {e}",
                entry.path().display()
            );
        }
    }
}

/// Delete every git cache file under `cache_dir` whose key is not in `keep`.
pub(super) fn remove_git_files_except(cache_dir: &Path, keep: &HashSet<String>) {
    // Each kept key as the path its file names start with.
    let kept_stems: HashSet<PathBuf> = keep
        .iter()
        .map(|key| {
            let stem = cache_key_path(key);
            let (dir, last_chunk) = split_key_path(cache_dir, &stem);
            dir.join(last_chunk)
        })
        .collect();
    walk(cache_dir, &mut |entry| {
        let file_name = entry.file_name();
        let path = entry.path();
        if file_name
            .to_str()
            .and_then(parse_cache_file_name)
            .is_some_and(|name| {
                name.kind.is_git() && !kept_stems.contains(&path.with_file_name(name.key))
            })
            && let Err(e) = std::fs::remove_file(&path)
        {
            debug_log!(
                "cache",
                "Could not remove git cache {}: {e}",
                path.display()
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::InstantPromptCache;
    use super::{CACHE_ENTRY_MAX_AGE, CACHE_KEY_CHUNK_BYTES, cache_key_path};
    use std::time::{Duration, SystemTime};

    /// The agent's periodic sweep removes entries past the age limit from a
    /// live cache, not only the startup sweep in `new`.
    #[test]
    fn live_cache_sweep_removes_ancient_entries() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let cache = InstantPromptCache::new_in_dir(dir.path().to_path_buf()).expect("cache");
        let fresh = dir.path().join("repo.git.none.ansi");
        let ancient = dir.path().join("old.git.none.ansi");
        std::fs::write(&fresh, "x").expect("write fresh entry");
        std::fs::write(&ancient, "x").expect("write ancient entry");
        let long_ago = SystemTime::now()
            .checked_sub(CACHE_ENTRY_MAX_AGE.saturating_add(Duration::from_mins(1)))
            .expect("backdating stays within SystemTime range");
        std::fs::set_times(&ancient, std::fs::FileTimes::new().set_modified(long_ago))
            .expect("set mtime");

        cache.sweep_stale_entries();

        assert!(fresh.exists(), "a recently used entry must survive");
        assert!(
            !ancient.exists(),
            "an entry unused for weeks must be removed"
        );
    }

    /// Keys long enough to be chunked into directories are kept or deleted by
    /// their whole key, and language entries are left alone.
    #[test]
    fn remove_git_files_except_keeps_only_the_kept_keys() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let long = |tail: &str| format!("{}{tail}", "k".repeat(CACHE_KEY_CHUNK_BYTES * 2));
        let entry = |key: &str, variant: &str| {
            let path = dir
                .path()
                .join(format!("{}.{variant}.none.ansi", cache_key_path(key)));
            std::fs::create_dir_all(path.parent().expect("entry directory")).expect("chunk dirs");
            std::fs::write(&path, "x").expect("write entry");
            path
        };
        let kept = [entry("short", "git"), entry(&long("a"), "git_bg")];
        let deleted = [entry("other", "git_last"), entry(&long("b"), "git")];
        let language = entry("other", "lang");

        let keep = ["short".to_owned(), long("a")].into_iter().collect();
        super::remove_git_files_except(dir.path(), &keep);

        for path in kept.iter().chain([&language]) {
            assert!(path.exists(), "{} must survive", path.display());
        }
        for path in &deleted {
            assert!(!path.exists(), "{} must be deleted", path.display());
        }
    }
}
