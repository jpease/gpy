//! Render epochs, status and detection order: an instant entry rendered
//! with inputs read before a reload re-rendered never lands after it, a git
//! entry never lands with a status older than the one the status cache
//! holds, a language entry never with a detection older than the one the
//! detection cache holds, and a git entry never with another CI state than
//! the one the CI board shows.

use super::key::{cache_file_parts, find_project_root, path_to_cache_key};
use super::lang::LanguageReaders;
use super::name::{CacheKind, LangScope, parse_cache_file_name};
use super::sweep::remove_entries_except;
use super::{InstantPromptCache, render_all_dialects, render_context};
use crate::Result;
use crate::ci::CiState;
use crate::ci::board::CiBoard;
use crate::config::Config;
use crate::git::RepositoryStatus;
use crate::ipc::{LanguageInfo, Response};
use crate::language::detection_cache::Detection;
use crate::language::{DetectedLanguage, DetectionCache};
use crate::palette::PaletteCache;
use crate::sync_ext::MutexExt;
use crate::template::Palette;
use crate::theme::{ThemeConfig, ThemeManager};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

/// The render inputs of the instant entries since the latest reload
/// re-rendered them.
///
/// Invariant: once a reload has begun an epoch
/// ([`InstantPromptCache::begin_render_epoch`]), no git or language entry is
/// written with render inputs read before it began. The reload begins its
/// epoch after it has swapped in its theme and palette and adopted its
/// config, and before it re-renders or deletes any entry. Every other writer
/// ([`InstantPromptCache::publish_git`],
/// [`InstantPromptCache::publish_language`]) takes the epoch before it reads
/// the theme and palette, and before it computes language entries from them
/// and the config, and each file it writes, the language presence marker
/// included, is checked against the epoch under the `last_written` lock,
/// which the reload's own writes and deletions take too. A writer whose epoch
/// has ended renders again with the new epoch's inputs instead of dropping
/// its write, so what it carries is still published.
///
/// A language writer renders again rather than leave its key to the reload's
/// own language re-render, because that re-render does not provably cover
/// it: it renders only the projects a shell is in, from the detection cache
/// as it is when its job runs, which may be before the writer stored what it
/// detected.
///
/// Each write record holds the epoch its file was last written or confirmed
/// unchanged in, so the reload's cleanup
/// ([`InstantPromptCache::remove_rendered_before_epoch`]) deletes the files
/// rendered before the epoch began and keeps any a refresh published in it,
/// and the language files its own jobs are about to render again.
///
/// The epoch holds the config because a config reload re-renders before the
/// [`ConfigManager`](crate::config::manager::ConfigManager) stores the new
/// config: until it does, the manager returns the old one, and a writer that
/// took its config before the reload holds the old one for as long as its
/// scan or detection runs. Every accepted config reload adopts its config
/// ([`InstantPromptCache::adopt_render_config`]), including one that changes
/// nothing rendered and so begins no epoch, so the epoch's config is never
/// older than the manager's.
///
/// The same config decides whether a repository's git entries may be
/// written at all ([`Config::git_enabled_for`]): a reload suppresses only
/// the repositories shells are in, and a writer admitted under the old
/// config (a status job for a repository no shell is in) would otherwise
/// publish a repository the reload excludes. A writer checks it for each
/// attempt, against the epoch that attempt took. A reload that changes
/// which repositories are enabled adopts its config before it begins its
/// epoch, so an attempt that took an earlier epoch and passed the check
/// writes only until that epoch begins; the reload's cleanup then deletes
/// what it wrote, and its next attempt takes the new epoch and its config.
#[derive(Clone, Default)]
pub(super) struct RenderEpoch {
    /// Advanced by each [`InstantPromptCache::begin_render_epoch`].
    pub(super) generation: u64,
    /// The config of the latest accepted config reload; `None` before the
    /// first, while each writer's own config is current.
    pub(super) config: Option<Arc<Config>>,
}

/// A git status read from the status cache, with a way to read the status
/// the cache holds for the repository now.
///
/// Invariant: a git file is written only while `newest` returns the status it
/// renders, checked under the `last_written` lock. The status cache orders
/// the statuses of a repository (a full scan by when it started, see
/// [`GitStatusCache::apply_full_scan`](crate::git::cache::GitStatusCache::apply_full_scan)),
/// and every writer that changes the cached status publishes the new one
/// after changing it, so an older status never lands after a newer one,
/// whichever writer holds it: a watcher refresh, an IPC scan job, a request
/// or a reload's re-render. A writer whose status was replaced renders the
/// newer one instead: the newer status's own writer may have published
/// before this one recorded a render context only it knows. A status the
/// cache no longer holds at all (invalidated) is not written. The check
/// compares content, not a scan-start token: an incremental update and a
/// request's republish have no scan start of their own, and two equal
/// statuses render alike.
///
/// Lock order: `last_written` is held while `newest` runs, so `newest` may
/// take only locks never held while `last_written` is taken. The agent's
/// `newest` reads [`GitStatusCache`](crate::git::cache::GitStatusCache),
/// whose entries lock is such a leaf: while holding it the status cache takes
/// only its own `changed` lock. In full: announce gate, then `last_written`,
/// then `suppressed_git`, the status cache's locks or the detection cache's
/// lock ([`CachedDetection`]), never two at once.
#[derive(Clone, Copy)]
pub struct CachedStatus<'a> {
    /// The status to render first.
    pub status: &'a RepositoryStatus,
    /// The status the status cache holds for the repository now; called once
    /// per file written.
    pub newest: &'a dyn Fn() -> Option<RepositoryStatus>,
    /// When the status was last known to be current, `None` for now. The
    /// files get it as their mtime, from which shells tell their age: a
    /// status nothing has confirmed since its scan
    /// ([`GitStatusCache::unwatched_as_of`](crate::git::cache::GitStatusCache::unwatched_as_of))
    /// must not hold off the refresh that would replace it.
    pub as_of: Option<SystemTime>,
}

/// A detection read from the detection cache, with the cache and the
/// directory it holds the detection under (the project root).
///
/// Invariant: a language file, the presence marker included, is written
/// only while the detection cache holds the detection it renders
/// ([`DetectionCache::holds`]), checked under the `last_written` lock. The
/// cache numbers each detection it stores, and every writer that stores one
/// publishes it after storing it, so a detection never lands after a newer
/// one, whichever writer holds it: a refresh, a re-render a reload queued,
/// or a request, its detection job or its version probe. That covers a
/// `language.detection_mode` reload: no walk under the old mode is stored
/// after it (`DetectionCache::detect_and_store`), so the re-detection's
/// store replaces each detection under the old mode the reload kept. A
/// writer whose detection was replaced renders the one the cache holds
/// instead: its own writer may have published before this one recorded a
/// render context only it knows. One the cache no longer holds at all is
/// not written: a marker change dropped it, and its re-detection publishes;
/// or a detection-mode reload dropped it from a project no shell is in, or
/// the cache evicted it, and the project's next request detects again. A
/// detection the reload kept for a project a shell is in is still written
/// until the re-detection replaces it, so that project is never left
/// without entries meanwhile. The check compares stores, not content: equal
/// detections render alike, so a writer refused for an equal one changes
/// nothing when it renders that.
///
/// Lock order: `last_written` is held while the check reads the detection
/// cache, whose lock is a leaf ([`DetectionCache::holds`]): nothing takes
/// `last_written` while holding it.
#[derive(Clone, Copy)]
pub struct CachedDetection<'a> {
    /// The detection to render first.
    pub detection: &'a Detection,
    /// The cache it was read from.
    pub cache: &'a DetectionCache,
    /// The directory `cache` holds it under.
    pub root: &'a Path,
    /// Whether change events keep it current. If not, the files get the time
    /// it was stored as their mtime, from which shells tell their age:
    /// nothing has confirmed it since, so publishing it again must not hold
    /// off the refresh that would replace it. It must be `false` only where a
    /// request re-detects an entry past `LANGUAGE_REFRESH_INTERVAL`, or every
    /// prompt would find the files stale and nothing would renew them.
    pub watched: bool,
}

/// What each file write of one render is checked against, under the
/// `last_written` lock; see [`RenderEpoch`], [`CachedStatus`] and
/// [`CachedDetection`].
#[derive(Clone, Copy)]
pub(super) struct WriteGate<'a> {
    /// The render epoch the inputs were read in; `None` for a reload's own
    /// re-render, which owns the current epoch.
    pub(super) generation: Option<u64>,
    /// The git status rendered; `None` for language files.
    pub(super) status: Option<CachedStatus<'a>>,
    /// The detection rendered; `None` for git files.
    pub(super) detection: Option<CachedDetection<'a>>,
    /// The CI state rendered; `None` for language files.
    pub(super) ci: Option<RenderedCi<'a>>,
}

/// The CI state a git file renders, with where to read the current one.
///
/// Invariant, as for [`CachedStatus`]: a git file is written only while the
/// board shows the state it renders for the repository, checked under the
/// `last_written` lock, and a writer whose state was replaced renders again.
/// So a result that lands during a scan or a reload is in whichever write is
/// last. Lock order: the board's lock is a leaf.
#[derive(Clone, Copy)]
pub(super) struct RenderedCi<'a> {
    pub(super) state: Option<CiState>,
    pub(super) board: &'a CiBoard,
    pub(super) root: &'a Path,
}

impl WriteGate<'_> {
    /// When what is rendered was last known to be current, `None` for now:
    /// the mtime of the files; see [`CachedStatus::as_of`] and
    /// [`CachedDetection::watched`].
    pub(super) fn as_of(&self) -> Option<SystemTime> {
        self.status.and_then(|cached| cached.as_of).or_else(|| {
            self.detection
                .filter(|cached| !cached.watched)
                .and_then(|cached| cached.detection.as_of())
        })
    }

    /// Whether a file of this render may be written while `current` is the
    /// render epoch.
    pub(super) fn admits(&self, current: u64) -> bool {
        self.generation.is_none_or(|read_in| read_in == current)
            && self
                .status
                .is_none_or(|cached| (cached.newest)().as_ref() == Some(cached.status))
            && self
                .detection
                .is_none_or(|cached| cached.cache.holds(cached.root, cached.detection))
            && self.ci.is_none_or(|ci| ci.board.shown(ci.root) == ci.state)
    }
}

/// What a git write renders with. `generation` and `newest` gate every file
/// it writes ([`WriteGate`]); `None` leaves that check out (see
/// [`InstantPromptCache::rerender_git`], and `write_git` in tests).
pub(super) struct GitRendering<'a> {
    pub(super) generation: Option<u64>,
    pub(super) newest: Option<&'a dyn Fn() -> Option<RepositoryStatus>>,
    /// See [`CachedStatus::as_of`]; applies only beside `newest`.
    pub(super) as_of: Option<SystemTime>,
    /// What the CI board shows for the repository.
    pub(super) ci: Option<CiState>,
    pub(super) config: &'a Config,
    pub(super) theme: &'a ThemeConfig,
    pub(super) palette: &'a Palette,
}

/// Where one reader's language entries go: the project's cache key, the
/// `prev_bg` context to record, and the reader's virtualenv with its scope.
struct ScopeTarget<'a> {
    key: &'a str,
    prev_bg: Option<&'a str>,
    venv: Option<&'a Path>,
    scope: LangScope,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the render-epoch methods live in their own submodule of the instant cache"
)]
impl InstantPromptCache {
    /// Begin a render epoch for a reload about to re-render the instant
    /// entries with the theme, palette and config now active; see
    /// [`RenderEpoch`]. Call it after swapping those in and before
    /// re-rendering or deleting any entry, from one reload at a time.
    pub fn begin_render_epoch(&self) {
        let mut cache = self.last_written.lock_or_recover();
        cache.epoch.generation = cache.epoch.generation.wrapping_add(1);
    }

    /// Render instant entries with `config` from now on, for a config reload
    /// the manager is about to store; see [`RenderEpoch`]. Begins no epoch: a
    /// reload that changes what is rendered also calls
    /// [`Self::begin_render_epoch`]. Call it for every accepted config
    /// reload, from one reload at a time.
    pub fn adopt_render_config(&self, config: &Config) {
        let adopted = Arc::new(config.clone());
        self.last_written.lock_or_recover().epoch.config = Some(adopted);
    }

    /// The config instant entries are rendered with: the one the latest
    /// config reload adopted, else `fallback`.
    #[must_use]
    pub fn render_config(&self, fallback: Arc<Config>) -> Arc<Config> {
        self.adopted_config().unwrap_or(fallback)
    }

    /// The config of the latest accepted config reload; `None` before the
    /// first. For work holding an older config that must follow the reload.
    pub(crate) fn adopted_config(&self) -> Option<Arc<Config>> {
        self.render_epoch().config
    }

    /// The CI results drawn into the git entries.
    pub(crate) const fn ci(&self) -> &Arc<CiBoard> {
        &self.ci
    }

    /// The current render epoch.
    pub(super) fn render_epoch(&self) -> RenderEpoch {
        self.last_written.lock_or_recover().epoch.clone()
    }

    /// Whether `generation` is still the current render epoch.
    fn epoch_is(&self, generation: u64) -> bool {
        self.last_written.lock_or_recover().epoch.generation == generation
    }

    /// Run the hook a test set for after a language attempt's writes, once.
    #[cfg(test)]
    fn run_after_language_writes(&self) {
        let taken = self.after_language_writes.lock_or_recover().take();
        if let Some(hook) = taken {
            hook();
        }
    }

    /// Write the status the status cache holds for the repository at `path`,
    /// from `cached.status` on, as every git variant, dialect and known
    /// `prev_bg` context, rendered with the inputs current at write time:
    /// the active theme and palette, and the config of the latest config
    /// reload, else `config`. Returns `true` when any attempt changed any
    /// content. A reload that re-renders meanwhile makes it render again
    /// with that reload's inputs ([`RenderEpoch`]); a status the status cache
    /// replaced meanwhile makes it render the newer one ([`CachedStatus`]).
    /// Writes nothing while that config does not enable git for `path`, the
    /// repository root ([`Config::git_enabled_for`]).
    ///
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails.
    pub fn publish_git(
        &self,
        path: &Path,
        cached: CachedStatus<'_>,
        config: &Config,
        theme_manager: &ThemeManager,
        palette_cache: &PaletteCache,
        prev_bg: Option<&str>,
    ) -> Result<bool> {
        self.publish_git_reading(path, cached, config, prev_bg, || {
            (theme_manager.get(), palette_cache.get())
        })
    }

    /// [`Self::publish_git`] with the theme and palette from `read_inputs`,
    /// called once per attempt after the attempt has taken its epoch.
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails.
    pub(super) fn publish_git_reading(
        &self,
        path: &Path,
        cached: CachedStatus<'_>,
        config: &Config,
        prev_bg: Option<&str>,
        mut read_inputs: impl FnMut() -> (Arc<ThemeConfig>, Palette),
    ) -> Result<bool> {
        let mut status = Cow::Borrowed(cached.status);
        let mut changed = false;
        loop {
            let epoch = self.render_epoch();
            let render_config = epoch.config.as_deref().unwrap_or(config);
            if !render_config.git_enabled_for(path) {
                return Ok(changed);
            }
            let ci = self.ci.shown(path);
            let (theme, palette) = read_inputs();
            let rendering = GitRendering {
                generation: Some(epoch.generation),
                newest: Some(cached.newest),
                as_of: cached.as_of,
                ci,
                config: render_config,
                theme: &theme,
                palette: &palette,
            };
            changed |= self.write_git_as(path, &status, &rendering, prev_bg)?;
            match (cached.newest)() {
                // A writer put a newer status in its place: render that.
                Some(newest) if newest != *status => status = Cow::Owned(newest),
                // Still current, but a reload began or a CI result landed
                // meanwhile: render again with it.
                Some(_) if !self.epoch_is(epoch.generation) || self.ci.shown(path) != ci => {}
                // Written in the current epoch, or dropped from the status
                // cache (invalidated): nothing is left to write.
                _ => return Ok(changed),
            }
        }
    }

    /// Write the status the status cache holds for the repository at `path`,
    /// from `cached.status` on, as every git variant, dialect and known
    /// `prev_bg` context, rendered with exactly these inputs; returns `true`
    /// when any attempt changed any content. Unchecked against the
    /// render epoch: only for a reload's re-render, which holds the agent's
    /// announce gate and has just begun the current epoch, so no other epoch
    /// can start meanwhile. Checked against the status cache like every git
    /// write ([`CachedStatus`]): a status a refresh replaced after the reload
    /// read it is not written, and the newer one is rendered instead.
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails.
    pub(crate) fn rerender_git(
        &self,
        path: &Path,
        cached: CachedStatus<'_>,
        config: &Config,
        theme: &ThemeConfig,
        prev_bg: Option<&str>,
        palette: &Palette,
    ) -> Result<bool> {
        let mut status = Cow::Borrowed(cached.status);
        let mut changed = false;
        loop {
            let ci = self.ci.shown(path);
            let rendering = GitRendering {
                generation: None,
                newest: Some(cached.newest),
                as_of: cached.as_of,
                ci,
                config,
                theme,
                palette,
            };
            changed |= self.write_git_as(path, &status, &rendering, prev_bg)?;
            match (cached.newest)() {
                Some(newest) if newest != *status => status = Cow::Owned(newest),
                Some(_) if self.ci.shown(path) != ci => {}
                _ => return Ok(changed),
            }
        }
    }

    /// Write `status` with `rendering`, skipping each file its gate refuses.
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails.
    pub(super) fn write_git_as(
        &self,
        path: &Path,
        status: &RepositoryStatus,
        rendering: &GitRendering<'_>,
        prev_bg: Option<&str>,
    ) -> Result<bool> {
        let &GitRendering {
            generation,
            newest,
            as_of,
            ci,
            config,
            theme,
            palette,
        } = rendering;
        let gate = WriteGate {
            generation,
            status: newest.map(|current| CachedStatus {
                status,
                newest: current,
                as_of,
            }),
            detection: None,
            ci: Some(RenderedCi {
                state: ci,
                board: &self.ci,
                root: path,
            }),
        };
        let key = path_to_cache_key(&find_project_root(path));
        let rendered = if config.git.show_upstream {
            status.clone()
        } else {
            status.clone().without_upstream()
        };
        // Before the variants: a shell woken by their write finds the colour.
        let bg_changed = self.write_git_bg(&key, &rendered, rendering, &gate);
        let response = Response::RepositoryStatus(rendered);
        let variants_changed = self.write_variants(
            &key,
            CacheKind::Git,
            &LangScope::default(),
            prev_bg,
            Some(&gate),
            |position, prev_bg_color| {
                let ctx = render_context(config, theme, palette, position, prev_bg_color);
                Ok(render_all_dialects(&response, &ctx.with_ci(ci)))
            },
        )?;
        Ok(bg_changed || variants_changed)
    }

    /// Write the language entries `render` computes from the detection the
    /// detection cache holds for the project, from `cached.detection` on, as
    /// every variant, dialect and known `prev_bg` context of the project at
    /// `path`, after recording each of `contexts`, for each of `readers` in
    /// its own [`LangScope`], rendered with the inputs
    /// current at write time: the active theme and palette, and the config
    /// of the latest config reload, else `config`. `render` computes the
    /// entries of a detection for one such config and theme and one reader's
    /// virtualenv, which set their
    /// colours and versions. A reload that re-renders meanwhile makes it
    /// compute and render again with that reload's inputs ([`RenderEpoch`]);
    /// a detection the cache replaced meanwhile makes it render the newer
    /// one, and one the cache dropped is not written ([`CachedDetection`]).
    /// Returns `true` when any attempt changed any content.
    ///
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails with no
    /// file written.
    #[expect(
        clippy::too_many_arguments,
        reason = "the theme and palette are read per attempt, after its epoch, so they come as their managers beside the target, the detection and how to render it"
    )]
    pub fn publish_language(
        &self,
        path: &Path,
        contexts: &[Option<&str>],
        readers: LanguageReaders<'_>,
        cached: CachedDetection<'_>,
        config: &Config,
        theme_manager: &ThemeManager,
        palette_cache: &PaletteCache,
        render: impl FnMut(
            &Config,
            &ThemeConfig,
            &[DetectedLanguage],
            Option<&Path>,
        ) -> Vec<LanguageInfo>,
    ) -> Result<bool> {
        self.publish_language_reading(
            path,
            contexts,
            readers,
            cached,
            config,
            || (theme_manager.get(), palette_cache.get()),
            render,
        )
    }

    /// [`Self::publish_language`] with the theme and palette from
    /// `read_inputs`, called once per attempt after the attempt has taken
    /// its epoch.
    /// # Errors
    /// Returns an error if prompt rendering or file writing fails with no
    /// file written.
    #[expect(
        clippy::too_many_arguments,
        reason = "publish_language's arguments, with the theme and palette as one reader"
    )]
    pub(super) fn publish_language_reading(
        &self,
        path: &Path,
        contexts: &[Option<&str>],
        readers: LanguageReaders<'_>,
        cached: CachedDetection<'_>,
        config: &Config,
        mut read_inputs: impl FnMut() -> (Arc<ThemeConfig>, Palette),
        mut render: impl FnMut(
            &Config,
            &ThemeConfig,
            &[DetectedLanguage],
            Option<&Path>,
        ) -> Vec<LanguageInfo>,
    ) -> Result<bool> {
        let key = path_to_cache_key(&find_project_root(path));
        // A write renders every known context of its key, so the other
        // contexts are recorded and one write covers them all.
        let Some((&written_with, recorded)) = contexts.split_last() else {
            return Ok(false);
        };
        for &prev_bg in recorded {
            let _known = self.known_contexts(&key, prev_bg);
        }
        let mut changed = false;
        let mut first_err = None;
        for venv in self.language_readers(&key, readers) {
            let target = ScopeTarget {
                key: &key,
                prev_bg: written_with,
                venv: venv.as_deref().map(Path::new),
                scope: LangScope::of(venv.as_deref()),
            };
            match self.publish_language_scope(
                &target,
                cached,
                config,
                &mut read_inputs,
                &mut render,
            ) {
                Ok(wrote) => changed |= wrote,
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        match first_err {
            Some(e) if !changed => Err(e),
            Some(e) => {
                crate::debug_log!("cache", "Some language scopes were not written: {e}");
                Ok(true)
            }
            None => Ok(changed),
        }
    }

    /// One reader's part of [`Self::publish_language_reading`].
    fn publish_language_scope(
        &self,
        target: &ScopeTarget<'_>,
        cached: CachedDetection<'_>,
        config: &Config,
        read_inputs: &mut impl FnMut() -> (Arc<ThemeConfig>, Palette),
        render: &mut impl FnMut(
            &Config,
            &ThemeConfig,
            &[DetectedLanguage],
            Option<&Path>,
        ) -> Vec<LanguageInfo>,
    ) -> Result<bool> {
        let &ScopeTarget {
            key,
            prev_bg: written_with,
            venv,
            ref scope,
        } = target;
        let mut detection = Cow::Borrowed(cached.detection);
        let mut changed = false;
        loop {
            let epoch = self.render_epoch();
            let (theme, palette) = read_inputs();
            let render_config = epoch.config.as_deref().unwrap_or(config);
            let languages = render(render_config, &theme, &detection.languages, venv);
            let gate = WriteGate {
                generation: Some(epoch.generation),
                status: None,
                detection: Some(CachedDetection {
                    detection: &detection,
                    ..cached
                }),
                ci: None,
            };
            // Before the variants: a shell woken by their write finds the colour.
            changed |= self.write_lang_bg(
                key,
                scope,
                &languages,
                (render_config, &theme, &palette),
                Some(&gate),
            );
            let response = Response::Language { languages };
            changed |= self.write_variants(
                key,
                CacheKind::Lang,
                scope,
                written_with,
                Some(&gate),
                |position, prev_bg_color| {
                    let ctx =
                        render_context(render_config, &theme, &palette, position, prev_bg_color);
                    Ok(render_all_dialects(&response, &ctx))
                },
            )?;
            #[cfg(test)]
            self.run_after_language_writes();
            if !cached.cache.holds(cached.root, &detection) {
                // A writer stored a newer detection: render that. One the
                // cache dropped leaves nothing to write.
                match cached.cache.detection(cached.root) {
                    Some(newest) => detection = Cow::Owned(newest),
                    None => return Ok(changed),
                }
            } else if self.epoch_is(epoch.generation) {
                return Ok(changed);
            }
        }
    }

    /// Delete every cache file not written or confirmed unchanged in the
    /// current render epoch, for a reload after its re-render: an entry it
    /// did not re-render (no shell is in the project, or nothing about it is
    /// cached) carries the old rendering, and `gpy prompt` would draw it
    /// without asking for as long as it is fresh. An entry a refresh
    /// published in this epoch, after the re-render, is current and stays;
    /// see [`RenderEpoch`]. So do the language files, presence marker
    /// included, of the cache keys in `rerendering_languages`, in the scopes
    /// of their recorded readers: a job of the
    /// reload's is about to render them again, and the segment would vanish
    /// until it had. Files no record names (left by an earlier agent, or
    /// whose record was evicted) go too: the next request or refresh renders
    /// them again. Best-effort.
    pub fn remove_rendered_before_epoch(&self, rerendering_languages: &HashSet<String>) {
        // Read before `last_written` is taken, so the two locks never nest.
        // A reader recorded after this loses its old files and asks again.
        let rerendering: HashMap<&str, Vec<LangScope>> = rerendering_languages
            .iter()
            .map(|key| {
                let readers = self.recorded_readers(key);
                let scopes = readers.iter().map(|venv| LangScope::of(venv.as_deref()));
                (key.as_str(), scopes.collect())
            })
            .collect();
        // Held across the deletion so the record keeps matching the disk, and
        // no write lands between choosing the files and deleting them.
        let mut last_written = self.last_written.lock_or_recover();
        let current = last_written.epoch.generation;
        let mut kept = HashSet::new();
        last_written.entries.retain(|name, written| {
            let Some(parsed) = parse_cache_file_name(name) else {
                return false;
            };
            let rerendered = parsed.kind.is_language()
                && rerendering
                    .get(parsed.key)
                    .is_some_and(|scopes| scopes.iter().any(|scope| scope.owns(parsed.token)));
            if written.generation != current && !rerendered {
                return false;
            }
            let (dir, file_name) = cache_file_parts(&self.cache_dir, parsed.key, &parsed.tail());
            kept.insert(dir.join(file_name));
            true
        });
        remove_entries_except(&self.cache_dir, &kept);
        drop(last_written);
    }
}
