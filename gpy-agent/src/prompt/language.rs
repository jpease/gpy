//! The language segment of `gpy prompt`: drawn from the instant cache the
//! agent keeps, in the scope of the virtualenv this shell forwards.

use super::entry::{Presence, language_presence, read_entry, variant_suffix};
use super::pill::Place;
use super::{Render, env};
use crate::cache::InstantPromptCache;
use crate::cache::instant_prompt::LangScope;
use std::path::PathBuf;

/// Whose language entries a shell reads: the virtualenv it has active
/// decides the Python version drawn.
#[derive(Debug, Default)]
pub(super) struct Reader {
    /// The virtualenv forwarded with a language request.
    pub(super) venv: Option<String>,
    /// The entries the agent renders for `venv`.
    pub(super) scope: LangScope,
}

impl Reader {
    /// The reader this process's environment describes.
    pub(super) fn from_env() -> Self {
        let venv = forwarded_venv();
        Self {
            scope: LangScope::of(venv.as_deref()),
            venv,
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the language segment lives in its own submodule of the prompt"
)]
impl Render<'_> {
    /// The language cache key path: the git root, else the canonical `$PWD`.
    pub(super) fn lang_key(&self) -> Option<PathBuf> {
        self.git_root.clone().or_else(|| self.canonical.clone())
    }

    /// Whether the language segment draws. The agent alone decides what has
    /// a language; its answer, "none" included, is cached, so a directory
    /// costs a request per TTL.
    pub(super) fn would_render_language(&self) -> bool {
        let presence = self.phases.time("lang_presence", || {
            self.lang_key().map_or(Presence::Unknown, |key| {
                language_presence(&key, &self.reader.scope, self.dialect)
            })
        });
        if matches!(
            presence,
            Presence::Unknown | Presence::Absent { stale: true }
        ) {
            self.refresh(
                "lang",
                "lang",
                self.reader.scope.label(),
                Place {
                    is_last: false,
                    is_first: false,
                },
                "",
            );
        }
        matches!(presence, Presence::Present)
    }

    /// `__gpy_segment_language`: cache only; misses and stale or
    /// wrong-variant entries ask for a background refresh. Each refresh
    /// bucket names the scope, so a virtualenv activated a moment after
    /// another scope's refresh still asks for its own entries.
    pub(super) fn language(&self, place: Place, prev_bg: &str) -> String {
        let suffix = variant_suffix("lang", place);
        let scope = &self.reader.scope;
        let Some(entry) = self.lang_key().and_then(|key| {
            self.phases.time("lang_cache", || {
                read_entry(&key, &suffix, prev_bg, "lang", scope, self.dialect)
            })
        }) else {
            self.refresh("lang", &suffix, scope.label(), place, prev_bg);
            return String::new();
        };
        if entry.variant {
            let token = InstantPromptCache::prev_bg_token(prev_bg);
            let bucket = format!("{token}{}", scope.label());
            self.refresh("lang", &suffix, &bucket, place, prev_bg);
        }
        if entry.stale {
            self.refresh("lang", &suffix, scope.label(), place, prev_bg);
        }
        entry.text
    }
}

/// `__gpy_forwarded_venv_into`: `$VIRTUAL_ENV`, else a non-base conda prefix.
fn forwarded_venv() -> Option<String> {
    env("VIRTUAL_ENV").or_else(|| {
        let prefix = env("CONDA_PREFIX")?;
        let name = env("CONDA_DEFAULT_ENV")?;
        (name != "base").then_some(prefix)
    })
}
