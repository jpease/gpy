//! The language segment of `gpy prompt`: drawn from the instant cache the
//! agent keeps, in the scope of the virtualenv this shell forwards, or,
//! with no agent to keep it, from a detection in this process.

use super::entry::{Presence, language_presence, read_entry, variant_suffix};
use super::link;
use super::pill::Place;
use super::visible::MIDDLE;
use super::{Drawn, Render, env};
use crate::agent::oneshot;
use crate::cache::InstantPromptCache;
use crate::cache::instant_prompt::LangScope;
use crate::formatter::language_resolver::drawn_languages;
use crate::ipc::{LanguageInfo, Response};
use crate::language::display::{DisplayRequest, Versions, display_info};
use crate::language::venv::resolve_python_venv;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

/// What the language segment draws in one render. Decided before the
/// segments are placed, so a segment with nothing to draw takes no place.
#[derive(Debug)]
pub(super) enum Plan {
    /// Nothing: no language, or no answer yet.
    Nothing,
    /// The agent's entries; `asked` when this render already asked the
    /// agent to refresh them.
    Cached { asked: bool },
    /// The languages detected in this process, with no agent to ask.
    Detected(Response),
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

    /// Whether the language segment draws.
    pub(super) fn would_render_language(&self) -> bool {
        !matches!(self.language_plan(), Plan::Nothing)
    }

    /// This render's [`Plan`], decided on first use.
    ///
    /// A fresh answer in the cache is final, "none" included, so a directory
    /// costs one request per TTL. A missing or stale one is asked for again;
    /// while an agent has the request, the old entries are drawn meanwhile,
    /// and a late agent is waited for by later prompts, never replaced by a
    /// scan here. Only when no agent listens (agent mode off, no socket, a
    /// refused connect) are the languages detected in this process.
    fn language_plan(&self) -> &Plan {
        self.memo.language.get_or_init(|| {
            let presence = self.phases.time("lang_presence", || {
                self.lang_key().map_or(Presence::Unknown, |key| {
                    language_presence(&key, &self.reader.scope, self.dialect)
                })
            });
            let cached = |asked| match presence {
                Presence::Present { .. } => Plan::Cached { asked },
                Presence::Unknown | Presence::Absent { .. } => Plan::Nothing,
            };
            if !presence.is_due() {
                return cached(false);
            }
            if self.refresh("lang", "lang", self.reader.scope.label(), MIDDLE, "") {
                return cached(true);
            }
            self.phases.time("lang_oneshot", || self.detect_language())
        })
    }

    /// The languages of this directory's project, detected and probed in
    /// this process within the budget a cold agent request gets
    /// ([`link::cold_timeout_ms`]). A scan that outlasts it leaves the
    /// segment out of this prompt; a version probe that does is killed, as
    /// nothing could end it once this process is gone, and its language has
    /// no version. A detection that renders to no text
    /// (nothing detected, or every language dropped for want of a version)
    /// is [`Plan::Nothing`]: the same rule as for the agent's entries.
    fn detect_language(&self) -> Plan {
        let Some(directory) = self.canonical.clone() else {
            return Plan::Nothing;
        };
        let budget = Duration::from_millis(link::cold_timeout_ms());
        let deadline = Instant::now().checked_add(budget);
        let mode = self.config.language.detection_mode;
        let (answer, scanned) = std::sync::mpsc::channel();
        // Detached: a scoped thread would be joined, however long it scans.
        std::thread::spawn(move || {
            // The prompt may have stopped waiting.
            let _ = answer.send(oneshot::scan_project(&directory, mode));
        });
        let Ok(project) = scanned.recv_timeout(budget) else {
            return Plan::Nothing;
        };
        let response = Response::Language {
            languages: self.probe_versions(&project, deadline),
        };
        if self.render_response(&response, MIDDLE, "").is_empty() {
            Plan::Nothing
        } else {
            Plan::Detected(response)
        }
    }

    /// `project`'s languages to display, their versions probed until
    /// `deadline`. A probe that ran into it is left out of this shell's
    /// prompts for a while (see [`super::slow_probes`]), or every one of them
    /// would take the whole budget.
    fn probe_versions(
        &self,
        project: &oneshot::ScannedProject,
        deadline: Option<Instant>,
    ) -> Vec<LanguageInfo> {
        let key = InstantPromptCache::cache_key(&project.root);
        let scope = self.reader.scope.label();
        let unprobed = self
            .slow_probes
            .borrow()
            .recent(&key, scope, link::now_secs());
        let venv = resolve_python_venv(&project.root, self.reader.venv.as_deref().map(Path::new));
        let request = DisplayRequest::new(&project.detected, self.theme, &self.config.language)
            .with_cwd(Some(&project.root))
            .with_venv(venv.as_ref())
            .with_probe_deadline(deadline)
            .with_unprobed(&unprobed);
        let languages = display_info(&request, Versions::Probe).unwrap_or_default();
        if deadline.is_some_and(|at| Instant::now() >= at) {
            let overran = languages
                .iter()
                .filter(|language| language.version.is_none())
                .map(|language| language.name.as_str())
                .filter(|name| !unprobed.iter().any(|skipped| skipped == name));
            self.slow_probes
                .borrow_mut()
                .note(&key, scope, overran, link::now_secs());
        }
        languages
    }

    /// `__gpy_segment_language`: the cached entry, with a background
    /// refresh for a miss or a stale or wrong-variant entry, or the
    /// languages this render detected. Each refresh
    /// bucket names the scope, so a virtualenv activated a moment after
    /// another scope's refresh still asks for its own entries.
    pub(super) fn language(&self, place: Place, prev_bg: &str) -> Drawn {
        let asked = match self.language_plan() {
            Plan::Nothing => return Drawn::plain(String::new()),
            Plan::Detected(response) => {
                return Drawn {
                    text: self.render_response(response, place, prev_bg),
                    bg: self.detected_bg(response),
                };
            }
            Plan::Cached { asked } => *asked,
        };
        let suffix = variant_suffix("lang", place);
        let scope = &self.reader.scope;
        let Some(entry) = self.lang_key().and_then(|key| {
            self.phases.time("lang_cache", || {
                read_entry(&key, &suffix, prev_bg, "lang", scope, self.dialect)
            })
        }) else {
            self.refresh("lang", &suffix, scope.label(), place, prev_bg);
            return Drawn::plain(String::new());
        };
        if entry.variant {
            let token = InstantPromptCache::prev_bg_token(prev_bg);
            let bucket = format!("{token}{}", scope.label());
            self.refresh("lang", &suffix, &bucket, place, prev_bg);
        }
        // A refresh sent while planning rewrites every context the agent
        // knows, this one included.
        if entry.stale && !asked {
            self.refresh("lang", &suffix, scope.label(), place, prev_bg);
        }
        Drawn::plain(entry.text)
    }

    /// The background of the last pill `detected` draws, as the agent
    /// records it beside its entries.
    fn detected_bg(&self, detected: &Response) -> Option<String> {
        let Response::Language { languages } = detected else {
            return None;
        };
        drawn_languages(self.config, self.theme, &self.palette, languages)
            .0
            .last()
            .map(|language| self.shell_color(language.color.as_str()))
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
