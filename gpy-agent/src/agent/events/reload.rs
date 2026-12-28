//! Config, theme, and palette reload handling and the watcher that feeds file events.

use super::{
    AgentContext, LanguagePaths, LanguageRefreshMode, SharedWatcherSlot, config_refresh_required,
    git_event_lacks_subscriber, git_segment_bg, handle_file_event, note_reported_change,
    note_worktree_change, refresh, refresh_and_notify_coalesced, refresh_language_for,
};
use crate::cache::InstantPromptCache;
use crate::cache::instant_prompt::CachedStatus;
use crate::config::Config;
use crate::config::validation::ValidationError;
use crate::config::validation::templates::validate_segment_templates;
use crate::debug_log;
use crate::git::RepositoryStatus;
use crate::palette::PaletteCache;
use crate::sync_ext::MutexExt;
use crate::template::Palette;
use crate::theme::manager::ThemeCheckFn;
use crate::theme::{LoadedTheme, ThemeConfig, ThemeManager};
use crate::watcher::{DebouncedEvent, WatcherConfig, multi_repo::MultiRepoWatcher};
use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Create the filesystem watcher used for live updates.
///
/// # Errors
/// Returns an error if watcher initialization fails.
pub(in crate::agent) fn create_watcher(
    watcher_config: WatcherConfig,
    ctx: &AgentContext,
) -> Result<Arc<MultiRepoWatcher>> {
    let ctx_for_callback = ctx.clone();

    MultiRepoWatcher::builder()
        .registry(Arc::clone(&ctx.watch_registry))
        .config(watcher_config)
        // Zero grace: a repo is released as soon as its last client leaves,
        // since Git events for a repo no client is in are dropped.
        .teardown_grace(crate::watcher::multi_repo::DEFAULT_TEARDOWN_GRACE)
        .callback(Box::new(move |event: DebouncedEvent| {
            let _t = crate::profiling::Timer::new("live_event");
            note_worktree_change(&ctx_for_callback, &event);
            note_reported_change(&ctx_for_callback, &event);
            if git_event_lacks_subscriber(&ctx_for_callback, &event) {
                debug_log!(
                    "agent",
                    "Skipping git refresh for {}: no registered client subscribes to it",
                    event.repo.display()
                );
                return;
            }
            let config = ctx_for_callback.config_manager.get();
            handle_file_event(&ctx_for_callback, &event, &config);
        }))
        .build()
        .map(Arc::new)
}

/// The check a theme must pass before a reload or switch applies it (ADR-0005:
/// validate before applying): every segment template renders against
/// `palette`. A theme is refused only for failures the `active` theme it
/// replaces does not already have with that palette, so a reload never
/// makes rendering worse but a theme already broken there can still be
/// edited. A failure names the file and line that set the template.
///
/// # Errors
/// Returns the first template that fails to render.
fn check_theme_templates(
    loaded: &LoadedTheme,
    palette: &Palette,
    active: &ThemeConfig,
) -> Result<()> {
    match validate_segment_templates(&loaded.theme, palette) {
        Ok(()) => Ok(()),
        Err(_) if validate_segment_templates(active, palette).is_err() => Ok(()),
        Err(error) => Err(loaded.template_error(error)),
    }
}

/// Switch to the config's theme when its name changed; returns whether it did.
///
/// Runs outside [`AgentContext::announce_gate`]: `switch_theme` joins the theme
/// poll thread, whose reloads take that gate.
///
/// # Errors
/// Returns an error when a newly selected theme cannot be loaded or fails `check`.
fn switch_renamed_theme(
    theme_manager: &ThemeManager,
    old_config: &Config,
    new_config: &Config,
    check: &ThemeCheckFn<'_>,
) -> Result<bool> {
    if old_config.ui.theme == new_config.ui.theme {
        return Ok(false);
    }

    debug_log!(
        "config",
        "Theme name changed from '{}' to '{}', switching theme...",
        old_config.ui.theme,
        new_config.ui.theme
    );

    theme_manager.switch_theme_with(new_config.ui.theme.as_str(), check)?;
    debug_log!(
        "config",
        "Successfully switched to theme: {}",
        new_config.ui.theme
    );
    Ok(true)
}

/// Reload the active name from wherever it now resolves, so a user override
/// added or removed, or an edit the theme watcher has not applied yet, takes
/// effect, and a configured theme a fallback stands in for is retried.
/// Returns whether the theme changed; an edit the watcher already applied
/// reports `false`. A failed reload, or one whose theme fails `check`, keeps
/// the current theme, as the theme watcher does, rather than rejecting
/// unrelated config changes.
fn reload_active_theme(
    theme_manager: &ThemeManager,
    config: &Config,
    check: &ThemeCheckFn<'_>,
) -> bool {
    theme_manager.reload_with(check).unwrap_or_else(|error| {
        crate::debug::warn_fallback(
            &format!("Theme '{}' reload", config.ui.theme),
            "keeping the current theme",
            &error,
        );
        false
    })
}

fn sync_watcher_state(
    watcher_slot: &SharedWatcherSlot,
    ctx: &AgentContext,
    watcher_config: WatcherConfig,
    new_config: &Config,
    reload_required: bool,
) {
    let mut watcher_guard = watcher_slot.lock_or_recover();

    if !new_config.agent.live_updates || !new_config.any_agent_segment_enabled() {
        if let Some(watcher) = watcher_guard.take() {
            watcher.stop();
        }
        drop(watcher_guard);
        if reload_required {
            ctx.registry.notify_reload();
        }
        return;
    }

    if watcher_guard.is_none() {
        match create_watcher(watcher_config, ctx) {
            Ok(new_watcher) => {
                let repos = ctx.registry.get_registered_repos();
                for (pid, path) in repos {
                    if let Err(e) = new_watcher.attach_client(pid, &path) {
                        debug_log!("config", "registration failed for {pid}: {e}");
                    }
                }
                *watcher_guard = Some(new_watcher);
            }
            Err(err) => {
                debug_log!(
                    "config",
                    "Failed to start watcher after config reload: {err}"
                );
            }
        }
    } else if let Some(watcher) = watcher_guard.as_ref() {
        // Existing watcher: apply the new `git.watch_worktree` to active repos.
        // Lock order: this slot before `MultiRepoWatcher`'s internal locks.
        watcher.resync_watch_worktree();
        watcher.resync_repo_filter(&ctx.registry.get_registered_repos());
    }
    drop(watcher_guard);

    if reload_required {
        ctx.registry.notify_reload();
    }
}

/// Load the palette a config reload selects, re-reading it even when `ui.palette`
/// is unchanged because palette file edits leave the name alone.
///
/// A newly selected palette that fails to load rejects the reload, like an unknown
/// theme. A failed re-read of the same palette keeps the last good one (`None`),
/// so a broken palette file neither blanks segments nor blocks unrelated changes.
///
/// # Errors
/// Returns an error when a newly selected palette cannot be loaded.
fn reload_palette(old_config: &Config, new_config: &Config) -> Result<Option<Palette>> {
    let name = &new_config.ui.palette;
    match crate::palette::load_active_palette(new_config) {
        Ok(palette) => Ok(Some(palette)),
        Err(error) if old_config.ui.palette != *name => Err(Error::config(format!(
            "palette '{name}' could not be loaded: {error}"
        ))),
        Err(error) => {
            crate::debug::warn_fallback(
                &format!("Palette '{name}' reload"),
                "keeping the last good palette",
                &error,
            );
            Ok(None)
        }
    }
}

/// The template error `palette` would add to `theme`: `None` when it renders
/// `theme`, or when `theme` already fails with `current`, so it is no worse.
fn palette_regression(
    theme: &ThemeConfig,
    current: &Palette,
    palette: &Palette,
) -> Option<ValidationError> {
    let error = validate_segment_templates(theme, palette).err()?;
    validate_segment_templates(theme, current)
        .is_ok()
        .then_some(error)
}

/// Reject a newly selected `candidate` palette that cannot render `theme`
/// ([`palette_regression`]). A re-read of the same palette is not rejected:
/// [`palette_rendering_active_theme`] keeps the last good one instead.
///
/// # Errors
/// Returns an error when a newly selected palette cannot render `theme`.
fn check_new_palette(
    theme: &ThemeConfig,
    current: &Palette,
    candidate: Option<&Palette>,
    old_config: &Config,
    new_config: &Config,
) -> Result<()> {
    let name = &new_config.ui.palette;
    if old_config.ui.palette == *name {
        return Ok(());
    }
    let Some(error) = candidate.and_then(|palette| palette_regression(theme, current, palette))
    else {
        return Ok(());
    };
    Err(Error::config(format!(
        "palette '{name}' cannot render theme '{}': {error}",
        new_config.ui.theme
    )))
}

/// `candidate`, unless the active theme renders with the current palette but
/// not with it: a newly selected palette is then rejected, and a re-read of
/// the same palette keeps the last good one (`None`), as a failed load does.
///
/// # Errors
/// Returns an error when a newly selected palette cannot render the theme.
fn palette_rendering_active_theme(
    ctx: &AgentContext,
    old_config: &Config,
    new_config: &Config,
    candidate: Option<Palette>,
) -> Result<Option<Palette>> {
    let Some(palette) = candidate else {
        return Ok(None);
    };
    let theme = ctx.theme_manager.get();
    let current = ctx.palette_cache.get();
    check_new_palette(&theme, &current, Some(&palette), old_config, new_config)?;
    let Some(error) = palette_regression(&theme, &current, &palette) else {
        return Ok(Some(palette));
    };
    crate::debug::warn_fallback(
        &format!("Palette '{}' reload", new_config.ui.palette),
        "keeping the last good palette",
        &Error::from(error),
    );
    Ok(None)
}

/// Apply non-filesystem runtime side effects for a validated config reload.
///
/// # Errors
/// Returns an error when a runtime subsystem rejects the config (e.g. unknown theme
/// or palette, or a theme the palette cannot render); nothing is applied in that case.
pub(in crate::agent) fn handle_config_reload(
    ctx: &AgentContext,
    watcher_slot: &SharedWatcherSlot,
    watcher_config: WatcherConfig,
    disable_watcher: bool,
    old_config: &Config,
    new_config: &Config,
) -> Result<()> {
    // Loaded before the theme switch so a rejected palette leaves nothing
    // half-applied. Every theme this reload applies is checked against it,
    // and must not make a newly selected palette fail, which would reject
    // the reload after the theme had switched.
    let candidate = reload_palette(old_config, new_config)?;
    let current_palette = ctx.palette_cache.get();
    let render_palette = candidate.clone().unwrap_or_else(|| current_palette.clone());
    let check = |loaded: &LoadedTheme, active: &ThemeConfig| {
        check_theme_templates(loaded, &render_palette, active)?;
        check_new_palette(
            &loaded.theme,
            &current_palette,
            candidate.as_ref(),
            old_config,
            new_config,
        )
    };
    let theme_switched = switch_renamed_theme(&ctx.theme_manager, old_config, new_config, &check)?;

    // One gate scope from the theme reload through the re-render, so a theme
    // reload sees this reload's theme, palette and config together or none.
    let refresh_required = {
        let _announcing = ctx.announce_gate.lock_or_recover();
        let theme_changed =
            theme_switched || reload_active_theme(&ctx.theme_manager, new_config, &check);
        // A theme this reload applied passed `check_new_palette`, so only an
        // unchanged theme can reject the palette here, with nothing applied yet.
        let palette = palette_rendering_active_theme(ctx, old_config, new_config, candidate)?;
        let palette_changed = palette.is_some_and(|loaded| ctx.palette_cache.replace(loaded));
        // Accepted from here on. Every accepted config is adopted, not only
        // one that re-renders, so the render epoch's config never falls
        // behind the one the manager is about to store.
        ctx.instant_cache.adopt_render_config(new_config);
        ctx.rearm_timers.notify_one();
        if old_config.git.ci_enabled != new_config.git.ci_enabled
            || old_config.git.ci_hosts != new_config.git.ci_hosts
        {
            ctx.instant_cache.ci().restart(std::time::Instant::now());
        }

        crate::language::version::set_version_cache_ttl(new_config.language.cache_ttl_hours.get());
        refresh::apply_watch_settings(&ctx.watch_registry, new_config);

        // After the config is adopted: detection reads its mode from there.
        let redetect = old_config.language.detection_mode != new_config.language.detection_mode;
        let languages = if redetect {
            restart_language_detection(ctx, new_config);
            LanguageRefreshMode::Immediate
        } else {
            LanguageRefreshMode::CachedOnly
        };

        let refresh_required =
            theme_changed || palette_changed || config_refresh_required(old_config, new_config);
        // Re-render cached data with the new theme before the doorbell to
        // avoid flicker. No synchronous detection on this path.
        if refresh_required {
            regenerate_instant_caches_for_theme_change(ctx, new_config, languages);
        } else if redetect {
            // Nothing else changed: the re-detection rings only for entries
            // it changes.
            for project in shell_projects(ctx) {
                schedule_language_cache_regen(ctx, &project, new_config, languages);
            }
        }
        if refresh::git_rescan_required(&old_config.git, &new_config.git) {
            rescan_shell_repositories(ctx, new_config);
        }
        refresh_required
    };
    if disable_watcher {
        if refresh_required {
            ctx.registry.notify_reload();
        }
        return Ok(());
    }

    sync_watcher_state(
        watcher_slot,
        ctx,
        watcher_config,
        new_config,
        refresh_required,
    );
    Ok(())
}

/// Run a theme watcher or poll reload: `reload` swaps in the active theme and
/// reports whether it changed. Under [`AgentContext::announce_gate`], so a
/// change a concurrent config reload already applied, and rang for, reads as
/// unchanged here; otherwise refresh the caches, then ring.
pub(in crate::agent) fn handle_theme_reload(ctx: &AgentContext, reload: &dyn Fn() -> bool) {
    let _announcing = ctx.announce_gate.lock_or_recover();
    if !reload() {
        return;
    }
    ctx.rearm_timers.notify_one();
    // The latest config reload's config, which its manager stores only once
    // that reload returns.
    let config = ctx.instant_cache.render_config(ctx.config_manager.get());
    adopt_disk_palette(ctx, &config);
    regenerate_instant_caches_for_theme_change(ctx, &config, LanguageRefreshMode::CachedOnly);
    ctx.registry.notify_reload();
}

/// The check a theme watcher or poll reload runs (see
/// [`check_theme_templates`]): the templates render with the active palette,
/// or with the palette the config selects as it is on disk now. The latter
/// covers a palette edit a config reload held back because the old theme
/// could not render it; [`handle_theme_reload`] then applies that palette.
///
/// # Errors
/// Returns the active palette's first failing template.
pub(in crate::agent) fn check_reloaded_theme(
    palette_cache: &PaletteCache,
    config: &Config,
    loaded: &LoadedTheme,
    active: &ThemeConfig,
) -> Result<()> {
    check_theme_templates(loaded, &palette_cache.get(), active).or_else(|error| {
        let renders_with_disk_palette = crate::palette::load_active_palette(config)
            .is_ok_and(|on_disk| validate_segment_templates(&loaded.theme, &on_disk).is_ok());
        if renders_with_disk_palette {
            Ok(())
        } else {
            Err(error)
        }
    })
}

/// After a theme reload, apply the palette the config selects as it is on
/// disk when the active palette cannot render the new theme but that one can
/// (see [`check_reloaded_theme`]).
fn adopt_disk_palette(ctx: &AgentContext, config: &Config) {
    let theme = ctx.theme_manager.get();
    if validate_segment_templates(&theme, &ctx.palette_cache.get()).is_ok() {
        return;
    }
    if let Ok(on_disk) = crate::palette::load_active_palette(config)
        && validate_segment_templates(&theme, &on_disk).is_ok()
    {
        let _changed = ctx.palette_cache.replace(on_disk);
    }
}

/// A project a shell is in. Languages are detected and cached at
/// `lang_root` (the git root, else the nearest marker ancestor) but, outside
/// git, published under the shell's directory, `cache_path`, as the
/// language handler does.
struct ShellProject {
    lang_root: PathBuf,
    cache_path: PathBuf,
    in_git: bool,
}

/// The projects shells are in, each once: several shells may share one.
fn shell_projects(ctx: &AgentContext) -> Vec<ShellProject> {
    let mut seen_keys = std::collections::HashSet::new();
    ctx.registry
        .get_registered_repos()
        .into_iter()
        .filter_map(|(_pid, cwd)| {
            let project_root = crate::language::project_root(&cwd);
            let in_git = project_root.is_git();
            let lang_root = project_root.into_path();
            let cache_path = if in_git { lang_root.clone() } else { cwd };
            seen_keys
                .insert(cache_path.clone())
                .then_some(ShellProject {
                    lang_root,
                    cache_path,
                    in_git,
                })
        })
        .collect()
}

/// After a reload changed a setting git scans apply: scan the repositories
/// shells are in again, off this thread. Their entries keep the old status
/// until the scan publishes. Call after the reload adopted `config`, where
/// every scan reads those settings: a scan that read the old ones then began
/// before the change noted here, so the status cache refuses it. Repositories
/// no shell is in need nothing: the reload deletes their entries, and their
/// next request scans.
fn rescan_shell_repositories(ctx: &AgentContext, config: &Config) {
    for project in shell_projects(ctx) {
        let root = project.lang_root;
        if !project.in_git || !config.git_enabled_for(&root) {
            continue;
        }
        let key = std::fs::canonicalize(&root).unwrap_or(root);
        ctx.cache.note_change_canonical(&key);
        let job_ctx = ctx.clone();
        let job_config = config.clone();
        crate::ipc::handlers::spawn_detached(move || {
            refresh_and_notify_coalesced(&job_ctx, &key, &job_config, None);
        });
    }
}

/// After a reload changed `language.detection_mode`: drop the detections of
/// projects no shell is in, so their next request detects under the new
/// mode, and make detections under way walk again
/// ([`DetectionCache::restart_detections`]). Projects a shell is in keep
/// theirs until the caller's re-detection replaces it, so their prompts keep
/// a language segment meanwhile. A job still holding a detection made before
/// the reload publishes it only while the cache holds it, and the one the
/// cache holds instead once the re-detection stored it ([`CachedDetection`]).
/// Call after the reload adopted `config` as the render config, where
/// detection reads the mode.
///
/// [`DetectionCache::restart_detections`]: crate::language::DetectionCache::restart_detections
/// [`CachedDetection`]: crate::cache::instant_prompt::CachedDetection
fn restart_language_detection(ctx: &AgentContext, config: &Config) {
    let kept: std::collections::HashSet<_> = if config.segment_enabled("language") {
        shell_projects(ctx)
            .into_iter()
            .map(|project| project.lang_root)
            .collect()
    } else {
        std::collections::HashSet::new()
    };
    ctx.language_cache
        .restart_detections(|path| kept.contains(path));
}

/// Re-render instant-prompt caches for every registered repo from cached data
/// with the new theme, so the post-reload repaint is warm and flicker-free.
/// A status past its TTL is rendered too: the shell shows that status already,
/// in the old theme. A repo that an unlisted `git` or `git.skip_paths` excludes
/// has its git caches deleted instead, so shells stop showing a segment
/// nothing refreshes. So is every other git or language entry not written in
/// this pass's epoch (no shell is in its project, or the project has no
/// cached status or detection): it carries the old rendering, and
/// `gpy prompt` would draw it without asking for as long as it is fresh. An
/// entry a refresh published in this epoch, after the loop below, stays, and
/// so do the language entries a scheduled job is about to render again
/// ([`InstantPromptCache::remove_rendered_before_epoch`](crate::cache::InstantPromptCache::remove_rendered_before_epoch)).
///
/// Begins a render epoch first
/// ([`InstantPromptCache::begin_render_epoch`](crate::cache::InstantPromptCache::begin_render_epoch)),
/// so a refresh that read its render inputs earlier renders again with the
/// current ones instead of writing over this pass. Callers hold
/// [`AgentContext::announce_gate`], and a config reload has adopted `config`
/// as the render config before calling.
///
/// Renders both the context-free fallback and the new theme's `prev_bg` token the
/// shell will send. Language rendering runs version detection, so it is deferred
/// to a background job rather than blocking the reload handler; `languages`
/// says whether that job renders the cached detection (`CachedOnly`) or
/// detects again (`Immediate`, after a detection-mode change).
pub(super) fn regenerate_instant_caches_for_theme_change(
    ctx: &AgentContext,
    config: &Config,
    languages: LanguageRefreshMode,
) {
    ctx.instant_cache.begin_render_epoch();
    let theme = ctx.theme_manager.get();
    let palette = ctx.palette_cache.get();
    // Repos `config` includes again may publish git caches once more.
    ctx.instant_cache
        .release_git_suppression(|root| config.git_enabled_for(root));

    let mut rerendering_languages = std::collections::HashSet::new();
    for project in shell_projects(ctx) {
        if project.in_git {
            let root = &project.lang_root;
            if config.git_enabled_for(root) {
                let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
                if let Some(status) = ctx.cache.get_any_canonical(&key) {
                    rerender_git(ctx, root, &key, &status, config, &theme, &palette);
                }
            } else {
                ctx.instant_cache.remove_git(root);
                // Nothing refreshes an excluded repo, so its status goes stale;
                // re-including it must rescan rather than republish this one.
                ctx.cache.invalidate_canonical(root);
            }
        }

        if schedule_language_cache_regen(ctx, &project, config, languages) {
            rerendering_languages.insert(InstantPromptCache::cache_key(&project.cache_path));
        }
    }
    ctx.instant_cache
        .remove_rendered_before_epoch(&rerendering_languages);
}

/// Re-render the git entries of the repository at `root` from `status`, the
/// status the status cache held under `key` when the reload read it: the
/// context-free fallback and the `prev_bg` of the directory segment drawn
/// before git under `theme`. Unchecked against the epoch, which the caller
/// began. A file is written only while the status cache still holds the
/// status it renders ([`CachedStatus`]): one a refresh replaced after the
/// read is not put back over the refresh's newer one, which is rendered
/// instead, and a repository the cache dropped meanwhile is left to the
/// cleanup at the end of the pass.
pub(super) fn rerender_git(
    ctx: &AgentContext,
    root: &Path,
    key: &Path,
    status: &RepositoryStatus,
    config: &Config,
    theme: &ThemeConfig,
    palette: &Palette,
) {
    let newest = || ctx.cache.get_any_canonical(key);
    let cached = CachedStatus {
        status,
        newest: &newest,
        as_of: ctx.cache.unwatched_as_of(key),
    };
    // prev_bg for git under the new theme: the directory segment drawn before it.
    for prev_bg in [None, Some(theme.segments.directory.bg_color.as_str())] {
        if let Err(e) = ctx
            .instant_cache
            .rerender_git(root, cached, config, theme, prev_bg, palette)
        {
            debug_log!(
                "agent",
                "theme-change git cache regen failed for {}: {}",
                root.display(),
                e
            );
        }
    }
}

/// Refresh the language caches of a project a shell is in per `mode` off the
/// event loop and repaint on change, when the language segment is on and the
/// project has a cached detection: a cold one is detected by its next
/// request, and re-detection walks the tree and may probe versions. Returns
/// whether a job was scheduled.
fn schedule_language_cache_regen(
    ctx: &AgentContext,
    project: &ShellProject,
    config: &Config,
    mode: LanguageRefreshMode,
) -> bool {
    if !config.segment_enabled("language") || ctx.language_cache.get(&project.lang_root).is_none() {
        return false;
    }
    let regen_ctx = ctx.clone();
    let root = project.lang_root.clone();
    let published_at = project.cache_path.clone();
    let regen_config = config.clone();

    let job = move || {
        regen_language_caches(&regen_ctx, &root, &published_at, &regen_config, mode);
    };

    crate::ipc::handlers::spawn_detached(job);
    true
}

/// Synchronous body of [`schedule_language_cache_regen`]: render the languages
/// of `lang_root`, cached or detected again per `mode`, into the files of
/// `cache_path`; returns `true` when a cache file changed. The theme read
/// here only names the context of the git pill's background to seed; the
/// render reads the inputs current when it writes (see `refresh_language_for`).
pub(super) fn regen_language_caches(
    ctx: &AgentContext,
    lang_root: &Path,
    cache_path: &Path,
    config: &Config,
    mode: LanguageRefreshMode,
) -> bool {
    let theme = ctx.theme_manager.get();
    let lang_prev_bg = git_segment_bg(ctx, lang_root, config, &theme);

    refresh_language_for(
        ctx,
        LanguagePaths {
            root: lang_root,
            cache_path,
        },
        config,
        mode,
        Some(lang_prev_bg),
    )
}
