//! Event handlers for git, config, and theme file changes.

use crate::cache::InstantPromptCache;
use crate::cache::instant_prompt::{CachedDetection, CachedStatus};
use crate::config::Config;
use crate::debug_log;
use crate::git::RepositoryStatus;
use crate::git::cache::GitStatusCache;
use crate::git::incremental::affects_other_paths;
use crate::git::native::NativeGitBackend;
use crate::git::status::GitBackend;
use crate::ipc::ClientDirectory;
use crate::language::detection_cache::{Detection, LANGUAGE_REFRESH_INTERVAL};
use crate::language::display::background_display_info;
use crate::palette::PaletteCache;
use crate::theme::ThemeManager;
use crate::watcher::{DebouncedEvent, FileEvent, GitPaths, multi_repo::MultiRepoWatcher};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod coalesce;
mod pace;
mod refresh;
mod reload;
pub use coalesce::RepoRefreshCoordinator;
use coalesce::run_coalesced;
pub use pace::ReconcilePace;
pub(crate) use refresh::{config_refresh_required, git_repo_filter, git_segment_bg};
pub(in crate::agent) use reload::{
    check_reloaded_theme, create_watcher, handle_config_reload, handle_theme_reload,
};

/// Shared thread-safe storage for the file watcher, allowing it to be replaced or stopped
pub type SharedWatcherSlot = Arc<Mutex<Option<Arc<MultiRepoWatcher>>>>;

/// Context holding shared agent components required for event handling
#[derive(Clone)]
pub struct AgentContext {
    /// Registered shell clients.
    pub registry: Arc<ClientDirectory>,
    /// Git status cache.
    pub cache: Arc<GitStatusCache>,
    /// Live configuration.
    pub config_manager: Arc<crate::config::manager::ConfigManager>,
    /// Active theme.
    pub theme_manager: Arc<ThemeManager>,
    /// On-disk instant-prompt cache.
    pub instant_cache: Arc<InstantPromptCache>,
    /// Language detection cache.
    pub language_cache: crate::language::DetectionCache,
    /// Resolved palettes.
    pub palette_cache: Arc<PaletteCache>,
    /// Serializes per-repository refreshes.
    pub dispatch_guard: Arc<RepoRefreshCoordinator>,
    /// Registry shared by the repo, config, and theme watchers; `create_watcher` needs it.
    pub watch_registry: Arc<crate::watcher::WatchRegistry>,
    /// Held by each config or theme reload over its theme reload, so one
    /// theme change is seen as new, and rung for, by one path, and over its
    /// re-render of the instant caches, so two re-renders never interleave.
    pub announce_gate: Arc<Mutex<()>>,
    /// Which watched repositories each reconcile tick scans.
    pub reconcile_pace: Arc<ReconcilePace>,
    /// Who the CI poller asks.
    pub(crate) ci_source: Arc<dyn crate::ci::cli::CiSource>,
}

/// Handle a debounced file system event.
pub fn handle_file_event(ctx: &AgentContext, event: &DebouncedEvent, config: &Config) {
    debug_log!("agent", "handle_file_event called: {:?}", event);
    match &event.event {
        FileEvent::Git { paths } => {
            if !config.agent.live_updates {
                debug_log!("agent", "Skipping git event (live_updates=false)");
                return;
            }

            debug_log!("agent", "Git event for: {paths:?}");

            // `event.repo` is canonical, so the cache `*_canonical` fast paths apply.
            let git_root = &event.repo;
            let paths_hint = git_paths_hint(paths, git_root);
            if paths_hint.is_none() {
                // HEAD, refs or the index may have moved: a full scan already
                // in flight (an IPC job or prewarm) took its view too early.
                ctx.cache.note_change_canonical(git_root);
            }
            refresh_and_notify_coalesced(ctx, git_root, config, paths_hint.as_deref());
        }
        FileEvent::Language { path } => {
            debug_log!("agent", "Language event for: {}", path.display());

            if !config.agent.live_updates || !config.segment_enabled("language") {
                return;
            }

            let Some(repo_root) = crate::git::find_worktree_root(path)
                .or_else(|| path.parent().map(Path::to_path_buf))
            else {
                return;
            };

            // A language marker changed, so version-release data may be stale too.
            invalidate_language_caches(ctx, &repo_root);
            // Re-detection probes the now-cold versions (up to 10 s with mise),
            // so it must not hold the event thread. The job renders with the
            // inputs current when it writes, not `config` (see
            // `refresh_language_for`).
            let refresh_ctx = ctx.clone();
            let refresh_config = config.clone();
            crate::ipc::handlers::spawn_detached(move || {
                refresh_language_for(
                    &refresh_ctx,
                    LanguagePaths::at(&repo_root),
                    &refresh_config,
                    LanguageRefreshMode::Immediate,
                    None,
                );
            });
        }
        FileEvent::Config { path } => {
            debug_log!("agent", "Config event for: {}", path.display());
        }
        FileEvent::Theme { path } => {
            debug_log!("agent", "Theme event for: {}", path.display());
        }
    }
}

/// Pathspec hint for an incremental scan of a git event, or `None` for a full scan.
///
/// Escalates the whole burst on a path that affects others
/// ([`affects_other_paths`]), the repo root or paths outside it, and
/// [`GitPaths::WholeRepo`].
fn git_paths_hint(paths: &GitPaths, git_root: &Path) -> Option<Vec<PathBuf>> {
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
fn incremental_relative_path<'a>(changed: &'a Path, git_root: &Path) -> Option<&'a Path> {
    let relative_path = changed.strip_prefix(git_root).ok()?;
    if relative_path.is_empty() {
        return None;
    }
    Some(relative_path)
}

/// Clear the language and version caches for `repo_root`.
fn invalidate_language_caches(ctx: &AgentContext, repo_root: &Path) {
    ctx.language_cache.invalidate(repo_root);
    crate::language::version::invalidate_version_cache_at(repo_root);
}

/// How [`refresh_language_for`] obtains the detected-languages list.
#[derive(Clone, Copy)]
enum LanguageRefreshMode {
    /// Always re-detect; a marker-file event must not be throttled away.
    Immediate,
    /// Re-detect only if the detection cache says `signature` is due.
    Throttled { signature: u64 },
    /// Render cached data only (theme switch); write nothing if uncached.
    CachedOnly,
}

/// Where a project's languages live: detected, cached and probed for versions
/// at `root`, published under the instant-prompt key of `cache_path`. They
/// differ only outside git, where files are keyed by the request path.
#[derive(Clone, Copy)]
struct LanguagePaths<'a> {
    root: &'a Path,
    cache_path: &'a Path,
}

impl<'a> LanguagePaths<'a> {
    /// A root whose files are keyed by the root itself.
    const fn at(root: &'a Path) -> Self {
        Self {
            root,
            cache_path: root,
        }
    }
}

/// Refresh the languages of `paths.root` per `mode`, write their instant-cache
/// variants under `paths.cache_path`, and repaint on change. Returns whether
/// anything was written. Detection runs first; the entries are published
/// after ([`publish_detected_languages`]).
fn refresh_language_for(
    ctx: &AgentContext,
    paths: LanguagePaths<'_>,
    config: &Config,
    mode: LanguageRefreshMode,
    extra_prev_bg: Option<&str>,
) -> bool {
    let Some(detected) = detected_languages_for(ctx, paths.root, mode) else {
        return false;
    };
    publish_detected_languages(ctx, paths, config, &detected, extra_prev_bg)
}

/// Write the instant-cache variants of `detected`, read from the detection
/// cache for `paths.root`, under `paths.cache_path`, and repaint on change.
/// Returns whether anything was written.
///
/// The entries are computed and rendered through
/// [`InstantPromptCache::publish_language`], with the inputs current at write
/// time: the active theme and palette, and the latest reload's config, else
/// `config`. A job scheduled before a reload therefore never lands the old
/// rendering after it. They are written only while the detection cache still
/// holds `detected`: a detection stored after it (a `language.detection_mode`
/// reload's re-detection, or another job's) is rendered instead, and one the
/// cache dropped is not written ([`CachedDetection`]). `extra_prev_bg` seeds
/// a render context no shell has requested yet; it names a file only, so one
/// read from an older theme costs an unused entry, never a wrong one. Known
/// contexts are always refreshed, for every reader recorded for the project,
/// each with the virtualenv it forwarded
/// ([`LanguageReaders::Recorded`](crate::cache::instant_prompt::LanguageReaders)).
fn publish_detected_languages(
    ctx: &AgentContext,
    LanguagePaths { root, cache_path }: LanguagePaths<'_>,
    config: &Config,
    detected: &Detection,
    extra_prev_bg: Option<&str>,
) -> bool {
    let cached = CachedDetection {
        detection: detected,
        cache: &ctx.language_cache,
        root,
        watched: ctx.watches(root, config),
    };
    let wrote = match ctx.instant_cache.publish_language(
        cache_path,
        &[None, extra_prev_bg],
        crate::cache::instant_prompt::LanguageReaders::Recorded,
        cached,
        config,
        &ctx.theme_manager,
        &ctx.palette_cache,
        |render_config, theme, languages, venv| {
            background_display_info(languages, theme, &render_config.language, root, venv)
        },
    ) {
        Ok(changed) => changed,
        Err(e) => {
            debug_log!(
                "agent",
                "Failed to write language instant cache for {}: {}",
                cache_path.display(),
                e
            );
            false
        }
    };

    if wrote {
        ctx.registry.notify_repaint(Some(cache_path));
    }
    wrote
}

/// Languages to render under `mode`, updating the detection cache on re-detect.
/// `None` means write nothing (throttled, or no cached data for `CachedOnly`).
/// The signature is taken before the walk, so a status change during it
/// leaves the result due.
fn detected_languages_for(
    ctx: &AgentContext,
    root: &Path,
    mode: LanguageRefreshMode,
) -> Option<Detection> {
    let signature = match mode {
        LanguageRefreshMode::Immediate => ctx
            .cache
            .get_any(root)
            .map(|status| git_status_signature(&status)),
        LanguageRefreshMode::Throttled { signature } => {
            // Re-checked: another job may have refreshed this repo since scheduling.
            if !language_refresh_due(ctx, root, signature) {
                return None;
            }
            Some(signature)
        }
        LanguageRefreshMode::CachedOnly => return ctx.language_cache.detection(root),
    };
    Some(
        ctx.language_cache
            .detect_and_store(root, signature, || detect_languages(ctx, root)),
    )
}

/// Run language detection for `root` with the detection mode of the render
/// config: a config reload adopts its config there before it restarts the
/// detections ([`DetectionCache::restart_detections`]), and the config
/// manager stores it only after the reload.
///
/// [`DetectionCache::restart_detections`]: crate::language::DetectionCache::restart_detections
fn detect_languages(ctx: &AgentContext, root: &Path) -> Vec<crate::language::DetectedLanguage> {
    let detection_mode = ctx
        .instant_cache
        .render_config(ctx.config_manager.get())
        .language
        .detection_mode;
    crate::language::Detector::detect_directory_bounded(root, detection_mode)
}

/// Outcome of the instant-prompt cache write for a refresh, mirroring
/// [`InstantPromptCache::publish_git`]. A failed write leaves the file and the
/// last-written memo untouched, so a later identical write reports `Written`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CacheWriteOutcome {
    /// No write attempted (repo unavailable, or the scan failed with no last good status).
    NotAttempted,
    /// `publish_git` returned `Err`; on-disk file unchanged.
    Failed,
    /// `publish_git` returned `Ok(false)`: no attempt changed a file; they
    /// already held what it rendered (the newer status, if one replaced this one).
    Unchanged,
    /// `publish_git` returned `Ok(true)`; fresh content on disk.
    Written,
}

/// New repository status plus the cache write outcome.
struct RepoRefresh {
    status: Option<RepositoryStatus>,
    cache_write: CacheWriteOutcome,
}

impl RepoRefresh {
    /// No status, and no write attempted.
    const NOTHING: Self = Self {
        status: None,
        cache_write: CacheWriteOutcome::NotAttempted,
    };
}

/// Recompute a repo's git status, refresh caches, and notify clients when the
/// status changed or a cache write recovered. A `Failed` write suppresses the
/// repaint (the shell would re-read a stale file); the next refresh retries.
///
/// Returns whether the refresh found nothing new: a current status that
/// needed no repaint and no cache write.
pub(super) fn refresh_and_notify_if_changed(
    ctx: &AgentContext,
    git_root: &Path,
    config: &Config,
    paths_hint: Option<&[PathBuf]>,
) -> bool {
    let _pass = crate::profiling::Timer::new("live_refresh_pass");
    let _pass_cpu = crate::profiling::CpuSpan::new("live_pass_cpu_us");
    // Ignore TTL: an expired entry must not count as "changed".
    let previous = ctx.cache.get_any_canonical(git_root);

    let scan = crate::profiling::Timer::new("live_scan");
    let refresh = refresh_repo_status(ctx, git_root, config, paths_hint);
    drop(scan);

    let should_notify = match refresh.cache_write {
        CacheWriteOutcome::Written => true,
        // Failed write: never notify on this pass; see doc comment.
        CacheWriteOutcome::Failed => false,
        CacheWriteOutcome::Unchanged | CacheWriteOutcome::NotAttempted => {
            status_changed(previous.as_ref(), refresh.status.as_ref())
        }
    };

    if should_notify {
        debug_log!(
            "agent",
            "Status changed for {}, notifying clients via SIGURG",
            git_root.display()
        );
        let _ring = crate::profiling::Timer::new("live_notify");
        ctx.registry.notify_repaint(Some(git_root));
    } else {
        debug_log!(
            "agent",
            "Status unchanged for {}, skipping notification",
            git_root.display()
        );
    }

    !should_notify
        && !matches!(refresh.cache_write, CacheWriteOutcome::Failed)
        && refresh.status.is_some_and(|status| !status.stale_error)
}

/// Per-repo-serialized [`refresh_and_notify_if_changed`]; production callers
/// (watcher events, reconcile ticks) must use this, as it applies the
/// [`Config::git_enabled_for`](crate::config::Config::git_enabled_for)
/// gate. Follow-up passes force a full scan since the original hint is stale.
///
/// Returns whether this call scanned the repository and every pass found
/// nothing new; `false` when git is off for it or another thread owns its
/// refresh.
pub(super) fn refresh_and_notify_coalesced(
    ctx: &AgentContext,
    git_root: &Path,
    config: &Config,
    paths_hint: Option<&[PathBuf]>,
) -> bool {
    if !config.git_enabled_for(git_root) {
        debug_log!(
            "agent",
            "Skipping git refresh for {} (git unlisted or git.skip_paths)",
            git_root.display()
        );
        return false;
    }
    let mut passes_unchanged = None;
    run_coalesced(&ctx.dispatch_guard, git_root, |is_follow_up| {
        let hint = if is_follow_up { None } else { paths_hint };
        let unchanged = refresh_and_notify_if_changed(ctx, git_root, config, hint);
        passes_unchanged = Some(passes_unchanged.unwrap_or(true) && unchanged);
    });
    passes_unchanged.unwrap_or(false)
}

/// One reconcile scan of `git_root`, coalesced with watcher-dispatched scans
/// of it. The pace hears whether it found anything new, and backs the
/// repository off (to every `max_stride`-th tick at most) only when it did
/// not and no change was reported while it ran.
pub(super) fn reconcile_scan(
    ctx: &AgentContext,
    git_root: &Path,
    config: &Config,
    max_stride: u32,
) {
    let reports_before = ctx.reconcile_pace.reports(git_root);
    let unchanged = refresh_and_notify_coalesced(ctx, git_root, config, None);
    ctx.reconcile_pace
        .scanned(git_root, unchanged, reports_before, max_stride);
}

/// Whether a status transition warrants notifying clients.
///
/// Content-based: states that render identically (e.g. ahead/behind already
/// clamped by the parser) are correctly treated as unchanged.
fn status_changed(previous: Option<&RepositoryStatus>, new: Option<&RepositoryStatus>) -> bool {
    match (previous, new) {
        (None, None) => false,
        (Some(old), Some(current)) => old != current,
        _ => true, // repo appeared or became unavailable
    }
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
/// including a rename's source); `.git` paths never reach here.
fn try_incremental_update_with<B: GitBackend>(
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
    if relative_paths.is_empty() {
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

/// Refresh a repo's git status and caches, incrementally when `paths_hint` allows.
fn refresh_repo_status(
    ctx: &AgentContext,
    git_root: &Path,
    config: &Config,
    paths_hint: Option<&[PathBuf]>,
) -> RepoRefresh {
    refresh_repo_status_with(&NativeGitBackend, ctx, git_root, config, paths_hint)
}

/// [`refresh_repo_status`] over an arbitrary [`GitBackend`], shared with the
/// incremental path so tests can count capture rounds.
fn refresh_repo_status_with<B: GitBackend>(
    backend: &B,
    ctx: &AgentContext,
    git_root: &Path,
    config: &Config,
    paths_hint: Option<&[PathBuf]>,
) -> RepoRefresh {
    // Git would answer here with the status of a repository above, if any.
    if !crate::git::is_repo_root(git_root) {
        return repository_gone(ctx, git_root);
    }
    if let Some(paths) = paths_hint
        && !paths.is_empty()
    {
        let incremental = try_incremental_update_with(backend, ctx, git_root, config, paths);
        if incremental.status.is_some() {
            return incremental;
        }
    }

    // The entry stays in place during the scan: a prompt drawn meanwhile is
    // served the previous status (the doorbell repaints it on change) instead
    // of missing and starting a second scan, and a failed scan can still
    // publish it as stale. `apply_full_scan` keeps a full scan that started
    // later (an IPC-side job) and discards this one if the entry was
    // invalidated after it started.
    let started = Instant::now();
    // Read after `started`: a reload adopts its config before it notes the
    // change that discards the scans begun under the old one.
    let adopted = ctx.instant_cache.adopted_config();
    let git = &adopted.as_deref().unwrap_or(config).git;
    match backend.complete_status(
        git_root,
        git.max_ahead_behind,
        git.stash_enabled,
        Duration::from_secs(git.timeout_seconds.get()),
    ) {
        Ok(Some(scan)) => {
            let board = ctx.instant_cache.ci();
            board.note_scan(git_root, started, &scan, Instant::now());
            debug_log!(
                "agent",
                "Refreshing cache (full scan) for: {}",
                git_root.display()
            );
            let Some(status) = ctx
                .cache
                .apply_full_scan(git_root, started, scan.status, scan.files)
                .or_else(|| ctx.cache.get_any_canonical(git_root))
            else {
                // Invalidated while scanning: this scan predates the change,
                // so publish nothing; the next request or event rescans.
                return RepoRefresh::NOTHING;
            };
            ctx.language_cache.note_head(git_root, scan.head.as_deref());
            let cache_write = write_status_caches(ctx, git_root, config, &status);
            ctx.ci_poller().poll(git_root);
            RepoRefresh {
                status: Some(status),
                cache_write,
            }
        }
        Ok(None) => repository_gone(ctx, git_root),
        Err(error) => {
            debug_log!(
                "agent",
                "Failed to refresh cache for {}: {}",
                git_root.display(),
                error
            );
            publish_stale_status(ctx, git_root, config)
        }
    }
}

/// `git_root` is no longer a repository: nothing about the old status is true.
fn repository_gone(ctx: &AgentContext, git_root: &Path) -> RepoRefresh {
    debug_log!(
        "agent",
        "Repository state unavailable for: {}",
        git_root.display()
    );
    ctx.cache.invalidate_canonical(git_root);
    RepoRefresh::NOTHING
}

/// After a failed full scan, serve and publish the cached status with its
/// upstream counts marked unknown (`↑?`) instead of leaving a stale segment
/// that looks current. Without a cached status nothing is invented.
fn publish_stale_status(ctx: &AgentContext, git_root: &Path, config: &Config) -> RepoRefresh {
    let Some(stale) = ctx.cache.mark_stale_error(git_root, None) else {
        return RepoRefresh::NOTHING;
    };
    let cache_write = write_status_caches(ctx, git_root, config, &stale);
    RepoRefresh {
        status: Some(stale),
        cache_write,
    }
}

/// Write the instant-prompt cache and schedule a language refresh for `status`.
///
/// The entries render with the inputs current at write time, not the config
/// the refresh started with: a reload that landed during the scan has
/// re-rendered them, and `publish_git` renders `status` with that reload's
/// config, theme and palette. They are written only while the status cache
/// still holds the status rendered: one a writer replaced meanwhile (an IPC
/// scan job or another refresh) never lands after the newer one, which is
/// rendered instead ([`CachedStatus`]).
fn write_status_caches(
    ctx: &AgentContext,
    git_root: &Path,
    config: &Config,
    status: &RepositoryStatus,
) -> CacheWriteOutcome {
    let newest = || ctx.cache.get_any_canonical(git_root);
    // No IPC request context, so prev_bg is None.
    let cache_write = match ctx.instant_cache.publish_git(
        git_root,
        CachedStatus {
            status,
            newest: &newest,
            as_of: None,
        },
        config,
        &ctx.theme_manager,
        &ctx.palette_cache,
        None,
    ) {
        Ok(true) => CacheWriteOutcome::Written,
        Ok(false) => CacheWriteOutcome::Unchanged,
        Err(e) => {
            debug_log!("agent", "Failed to write instant-prompt cache: {}", e);
            CacheWriteOutcome::Failed
        }
    };
    schedule_language_refresh_from_git_status(ctx, git_root, config, status);
    cache_write
}

fn schedule_language_refresh_from_git_status(
    ctx: &AgentContext,
    repo_root: &Path,
    config: &Config,
    status: &crate::git::RepositoryStatus,
) {
    if !config.agent.live_updates || !config.segment_enabled("language") {
        return;
    }

    let signature = git_status_signature(status);
    // Pre-check; `refresh_language_for` re-checks when the job runs.
    if !language_refresh_due(ctx, repo_root, signature) {
        return;
    }

    let refresh_ctx = ctx.clone();
    let refresh_repo_root = repo_root.to_path_buf();
    let refresh_config = config.clone();
    let job = move || {
        refresh_language_for(
            &refresh_ctx,
            LanguagePaths::at(&refresh_repo_root),
            &refresh_config,
            LanguageRefreshMode::Throttled { signature },
            None,
        );
    };

    crate::ipc::handlers::spawn_detached(job);
}

/// Whether the detection cache wants `root` re-detected under `signature`.
/// A repository whose working tree has no live watch never counts as quiet.
fn language_refresh_due(ctx: &AgentContext, root: &Path, signature: u64) -> bool {
    ctx.language_cache.should_refresh(
        root,
        signature,
        LANGUAGE_REFRESH_INTERVAL,
        ctx.watch_registry.root_worktree_watched(root),
    )
}

/// What a git status says about the worktree's content, for re-detection
/// gating: the file counts, plus the branch and upstream position, so a
/// checkout or a fast-forward on a clean tree (counts unchanged) still
/// re-detects once the refresh interval has passed. A commit that moves none
/// of these (a pull with no prior fetch) is caught by the `HEAD` commit the
/// detection cache tracks beside the signature.
pub(crate) fn git_status_signature(status: &crate::git::RepositoryStatus) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (
        status.staged,
        status.unstaged,
        status.untracked,
        status.conflicts,
        &status.branch,
        status.detached,
        status.ahead,
        status.behind,
    )
        .hash(&mut hasher);
    hasher.finish()
}

/// Whether `event` is a git change no registered client would see, so its
/// refresh is skipped. Applied by the watcher callback, not in
/// `handle_file_event`, whose tests use an empty registry.
fn git_event_lacks_subscriber(ctx: &AgentContext, event: &DebouncedEvent) -> bool {
    matches!(event.event, FileEvent::Git { .. }) && !ctx.registry.has_subscriber(&event.repo)
}

/// Tell the reconcile pacing that the watcher reported a git change in
/// `event`'s repository. Like [`note_worktree_change`], the watcher callback
/// runs this for every event, before it drops those nobody subscribes to.
fn note_reported_change(ctx: &AgentContext, event: &DebouncedEvent) {
    if matches!(event.event, FileEvent::Git { .. }) {
        ctx.reconcile_pace.reported(&event.repo);
    }
}

/// Tell the detection cache about a git event that reports a change in the
/// working tree. The watcher callback runs this for every event, before it
/// drops those no client subscribes to: the cache treats a repository as
/// quiet only while nothing was reported, so it must hear of every report.
fn note_worktree_change(ctx: &AgentContext, event: &DebouncedEvent) {
    if let FileEvent::Git { paths } = &event.event
        && touches_worktree(paths, &event.repo)
    {
        ctx.language_cache.note_worktree_change(&event.repo);
    }
}

/// Whether a git event covers a path of the working tree, not only paths
/// inside a git directory. A whole-repository event does: the watcher sends
/// one whenever changes may have gone unreported (overflow, a watch that
/// just went live, a client returning to a repository nobody subscribed to).
fn touches_worktree(paths: &GitPaths, git_root: &Path) -> bool {
    paths.as_slice().is_none_or(|changed| {
        changed.iter().any(|path| {
            path.strip_prefix(git_root).is_ok_and(|relative| {
                !relative
                    .components()
                    .any(|component| component.as_os_str() == ".git")
            })
        })
    })
}

#[cfg(test)]
mod coordinator_tests;
#[cfg(test)]
mod tests;
