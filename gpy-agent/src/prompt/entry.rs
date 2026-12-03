//! The shell-side read of the instant prompt cache (`__gpy_read_instant_cache`).

use super::Dialect;
use super::link;
use super::pill::Place;
use crate::cache::InstantPromptCache;
use crate::env_config::{GIT_INSTANT_CACHE_TTL_SECONDS, LANGUAGE_CACHE_TTL_SECONDS};
use std::path::Path;

/// The cache variant at `place` (`git`, `git_first`, `git_last`,
/// `git_first_last`), as the agent's `position_suffix` names its files.
pub(super) fn variant_suffix(base: &str, place: Place) -> String {
    let mut suffix = base.to_owned();
    if place.is_first {
        suffix.push_str("_first");
    }
    if place.is_last {
        suffix.push_str("_last");
    }
    suffix
}

/// Whether the agent's language presence marker exists under `key`.
pub(super) fn lang_marker_present(key: &Path, dialect: Dialect) -> bool {
    InstantPromptCache::lang_marker_for_dir(key, dialect.prompt_dialect())
        .is_ok_and(|path| path.is_file())
}

/// One instant-cache read (`__gpy_read_instant_cache`).
pub(super) struct Entry {
    pub(super) text: String,
    /// Older than the shell-side TTL.
    pub(super) stale: bool,
    /// Served from the `.none` file for a request with a real `prev_bg`.
    pub(super) variant: bool,
}

/// Read the entry for `suffix` under `key`, falling back to `.none`.
pub(super) fn read_entry(
    key: &Path,
    suffix: &str,
    prev_bg: &str,
    base: &str,
    shell: Dialect,
) -> Option<Entry> {
    let dialect = shell.prompt_dialect();
    let exact = InstantPromptCache::cache_file_for_dir(
        key,
        suffix,
        (!prev_bg.is_empty()).then_some(prev_bg),
        dialect,
    )
    .ok()?;
    let (path, variant) = if !exact.is_file() && !prev_bg.is_empty() {
        (
            InstantPromptCache::cache_file_for_dir(key, suffix, None, dialect).ok()?,
            true,
        )
    } else {
        (exact, false)
    };
    let metadata = std::fs::metadata(&path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let ttl = if base == "git" {
        GIT_INSTANT_CACHE_TTL_SECONDS.count()
    } else {
        LANGUAGE_CACHE_TTL_SECONDS.count()
    };
    let stale = metadata
        .modified()
        .ok()
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .is_some_and(|m| link::now_secs().saturating_sub(m.as_secs()) >= ttl);
    let text = std::fs::read_to_string(&path).ok()?;
    Some(Entry {
        text: text.trim_end_matches('\n').to_owned(),
        stale,
        variant,
    })
}
