//! Writers of one repository's instant entries racing each other or a
//! reload: the newest status and the reload's settings must win.

use super::*;
use crate::agent::events::reload::rerender_git;
use crate::git::RepositoryState;
use crate::language::DetectedLanguage;

/// The default config without the language segment, whose jobs write on
/// threads of their own.
fn git_only_config() -> Config {
    let mut config = Config::default();
    config.ui.enabled_segments.retain(|name| name != "language");
    config
}

/// Whether `repo`'s git entries hold `status` rendered with `config` and the
/// context's theme and palette: rewriting them so changes nothing. Writes
/// when they do not, so a control check comes last.
fn holds(ctx: &AgentContext, repo: &Path, status: &RepositoryStatus, config: &Config) -> bool {
    !ctx.instant_cache
        .write_git(
            repo,
            status,
            config,
            &ctx.theme_manager.get(),
            None,
            &ctx.palette_cache.get(),
        )
        .expect("write git cache")
}

/// A watcher refresh applies its scan to the status cache and stalls before
/// publishing; an IPC scan job that started later applies and publishes the
/// newer status. The refresh must then leave the newer status on disk, and
/// change nothing, so it rings no shell.
#[test]
fn a_refresh_publishing_after_a_newer_scan_leaves_the_newer_status() {
    let (_tmp, repo) = create_temp_repo();
    let cache_tmp = tempdir().expect("cache dir");
    let ctx = make_hermetic_ctx(cache_tmp.path());
    let config = git_only_config();
    let older = status(0, RepositoryState::Clean);
    let newer = status(2, RepositoryState::Dirty);
    let refresh_started = Instant::now();
    let job_started = Instant::now();

    let refreshed = ctx
        .cache
        .apply_full_scan(&repo, refresh_started, older.clone(), HashMap::new())
        .expect("control: the refresh's scan is cached");
    let scanned = ctx
        .cache
        .apply_full_scan(&repo, job_started, newer.clone(), HashMap::new())
        .expect("control: the job's later scan replaces it");
    let newest = || ctx.cache.get_any_canonical(&repo);
    let cached = CachedStatus {
        status: &scanned,
        newest: &newest,
        as_of: None,
    };
    ctx.instant_cache
        .publish_git(
            &repo,
            cached,
            &config,
            &ctx.theme_manager,
            &ctx.palette_cache,
            None,
        )
        .expect("the job publishes");

    assert_eq!(
        write_status_caches(&ctx, &repo, &config, &refreshed),
        CacheWriteOutcome::Unchanged,
        "the refresh's older status must change nothing on disk"
    );
    assert!(
        holds(&ctx, &repo, &newer, &config),
        "the newer status must stay on disk"
    );
    assert!(
        !holds(&ctx, &repo, &older, &config),
        "control: the two statuses render differently"
    );
}

/// A reload reads a repository's cached status; a refresh then replaces it
/// and publishes the newer one in the reload's epoch before the reload's
/// re-render writes. The re-render must not put the older status back.
#[test]
fn a_reload_rerender_of_an_older_status_leaves_the_newer_refresh() {
    let (_tmp, repo) = create_temp_repo();
    let cache_tmp = tempdir().expect("cache dir");
    let ctx = make_hermetic_ctx(cache_tmp.path());
    let config = git_only_config();
    let older = status(0, RepositoryState::Clean);
    let newer = status(2, RepositoryState::Dirty);
    ctx.cache
        .set_canonical(&repo, older.clone(), HashMap::new());

    ctx.instant_cache.begin_render_epoch();
    let read = ctx
        .cache
        .get_any_canonical(&repo)
        .expect("control: the reload reads a status");
    ctx.cache
        .set_canonical(&repo, newer.clone(), HashMap::new());
    assert_eq!(
        write_status_caches(&ctx, &repo, &config, &newer),
        CacheWriteOutcome::Written,
        "control: the refresh publishes"
    );
    rerender_git(
        &ctx,
        &repo,
        &repo,
        &read,
        &config,
        &ctx.theme_manager.get(),
        &ctx.palette_cache.get(),
    );

    assert!(
        holds(&ctx, &repo, &newer, &config),
        "the refresh's newer status must stay on disk, in every context"
    );
    assert!(
        !holds(&ctx, &repo, &older, &config),
        "control: the two statuses render differently"
    );
}

/// A language job takes its config when it is scheduled (by a git refresh
/// or a marker event) and renders later on a thread of its own. A config
/// reload that lands in between must not have its rendering replaced by the
/// job's: the job renders with the reloaded config.
#[test]
#[serial_test::serial(global_ttl)]
fn a_language_job_scheduled_before_a_config_reload_renders_with_the_reloaded_config() {
    let (_tmp, repo) = create_temp_repo();
    let cache_tmp = tempdir().expect("cache dir");
    let ctx = make_hermetic_ctx(cache_tmp.path());
    let detected = vec![DetectedLanguage {
        name: "rust".to_owned(),
        confidence: 1.0,
        file_count: 1,
        total_bytes: 128,
    }];
    ctx.language_cache.set(&repo, detected.clone());
    let mut scheduled_with = Config::default();
    // Cached data only: no version probe runs.
    scheduled_with.language.show_versions = false;
    let mut reloaded = scheduled_with.clone();
    reloaded.ui.show_icons = !scheduled_with.ui.show_icons;
    let watcher_slot: SharedWatcherSlot = Arc::new(Mutex::new(None));

    handle_config_reload(
        &ctx,
        &watcher_slot,
        WatcherConfig::default(),
        true,
        &scheduled_with,
        &reloaded,
    )
    .expect("config reload should succeed");
    let wrote = refresh_language_for(
        &ctx,
        LanguagePaths::at(&repo),
        &scheduled_with,
        LanguageRefreshMode::CachedOnly,
        None,
    );
    assert!(wrote, "control: the job writes into an empty cache");

    let theme = ctx.theme_manager.get();
    let palette = ctx.palette_cache.get();
    let languages = background_display_info(&detected, &theme, &reloaded.language, &repo, None);
    let rewrite_with = |config: &Config| {
        ctx.instant_cache
            .write_language_variants(&repo, &languages, config, &theme, None, &palette)
            .expect("write language cache")
    };
    assert!(
        !rewrite_with(&reloaded),
        "the job's entries must be rendered with the reloaded config"
    );
    assert!(
        rewrite_with(&scheduled_with),
        "control: the two configs render differently"
    );
}
