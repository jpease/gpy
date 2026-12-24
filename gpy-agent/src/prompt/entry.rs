//! The shell-side read of the instant prompt cache (`__gpy_read_instant_cache`).

use super::Dialect;
use super::link;
use super::pill::Place;
use crate::cache::InstantPromptCache;
use crate::cache::instant_prompt::LangScope;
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

/// What the instant cache says about a project's language segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Presence {
    /// Never answered: the agent has no entry here yet.
    Unknown,
    /// Answered with nothing to draw; `stale` past the shell-side TTL.
    Absent { stale: bool },
    /// Entries to draw; `stale` past the shell-side TTL.
    Present { stale: bool },
}

impl Presence {
    /// Whether the answer is missing or old enough to ask for again.
    pub(super) const fn is_due(self) -> bool {
        matches!(
            self,
            Self::Unknown | Self::Absent { stale: true } | Self::Present { stale: true }
        )
    }
}

/// Whether the agent's language entries under `key` for the readers in
/// `scope` draw anything. The position-free entry stands for all of them:
/// whether there is something to draw depends neither on the position nor on
/// the previous background.
pub(super) fn language_presence(key: &Path, scope: &LangScope, dialect: Dialect) -> Presence {
    let answered = InstantPromptCache::lang_marker_for_dir(key, scope, dialect.prompt_dialect())
        .is_ok_and(|path| path.is_file());
    if !answered {
        return Presence::Unknown;
    }
    match read_entry(key, "lang", "", "lang", scope, dialect) {
        Some(entry) if entry.text.is_empty() => Presence::Absent { stale: entry.stale },
        Some(entry) => Presence::Present { stale: entry.stale },
        None => Presence::Present { stale: false },
    }
}

/// One instant-cache read (`__gpy_read_instant_cache`).
pub(super) struct Entry {
    pub(super) text: String,
    /// Older than the shell-side TTL, or stamped in the future.
    pub(super) stale: bool,
    /// Served from the `.none` file for a request with a real `prev_bg`.
    pub(super) variant: bool,
}

/// Read the entry for `suffix` under `key` as rendered for the readers in
/// `scope` (the default for git), falling back to `.none`.
pub(super) fn read_entry(
    key: &Path,
    suffix: &str,
    prev_bg: &str,
    base: &str,
    scope: &LangScope,
    shell: Dialect,
) -> Option<Entry> {
    let dialect = shell.prompt_dialect();
    let exact = InstantPromptCache::scoped_file_for_dir(
        key,
        suffix,
        (!prev_bg.is_empty()).then_some(prev_bg),
        scope,
        dialect,
    )
    .ok()?;
    let (path, variant) = if !exact.is_file() && !prev_bg.is_empty() {
        (
            InstantPromptCache::scoped_file_for_dir(key, suffix, None, scope, dialect).ok()?,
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
        .is_some_and(|m| !link::is_recent(m.as_secs().into(), link::now_secs().into(), ttl.into()));
    let text = std::fs::read_to_string(&path).ok()?;
    Some(Entry {
        text: text.trim_end_matches('\n').to_owned(),
        stale,
        variant,
    })
}
