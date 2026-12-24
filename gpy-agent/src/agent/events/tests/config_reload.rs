use super::*;

#[test]
#[serial_test::serial(global_ttl)]
fn config_reload_disables_and_reenables_watcher() {
    let (
        theme_manager,
        watcher_config,
        watcher_slot,
        client_registry,
        git_cache,
        config_manager,
        instant_cache,
    ) = setup_reload_context();

    let ctx = AgentContext {
        registry: client_registry,
        cache: git_cache,
        theme_manager,
        instant_cache,
        ..AgentContext::for_test(config_manager)
    };

    let apply = |old_cfg: &Config, new_cfg: &Config| {
        handle_config_reload(&ctx, &watcher_slot, watcher_config, false, old_cfg, new_cfg)
            .expect("config reload should succeed");
    };

    let original = Config::default();
    let mut git_disabled = original.clone();
    git_disabled
        .ui
        .enabled_segments
        .retain(|name| name != "git");
    apply(&original, &git_disabled);
    expect_watcher_state(
        &watcher_slot,
        true,
        "watcher should remain active when language live updates still need it",
    );

    let mut disabled = git_disabled.clone();
    disabled
        .ui
        .enabled_segments
        .retain(|name| name != "language");
    apply(&git_disabled, &disabled);
    expect_watcher_state(
        &watcher_slot,
        false,
        "watcher should be cleared when both git and language updates are disabled",
    );

    let mut reenabled = disabled.clone();
    reenabled.ui.enabled_segments = original.ui.enabled_segments.clone();
    apply(&disabled, &reenabled);
    expect_watcher_state(
        &watcher_slot,
        true,
        "watcher should be recreated when git is listed again",
    );

    let mut no_live_updates = reenabled.clone();
    no_live_updates.agent.live_updates = false;
    apply(&reenabled, &no_live_updates);
    expect_watcher_state(
        &watcher_slot,
        false,
        "watcher should stop when agent.live_updates is false",
    );
}

/// A reload adding a `git.skip_paths` entry for a watched repository stops
/// watching it; removing the entry arms it again for the registered client.
#[test]
#[serial_test::serial(global_ttl)]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn config_reload_skip_path_stops_and_restores_watching() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let watcher_config = WatcherConfig::default();
    let watcher = create_watcher(watcher_config, &ctx).expect("create real watcher");
    let pid = std::process::id();
    ctx.registry.register(pid, Some(repo.clone()));
    watcher
        .attach_client(pid, &repo)
        .expect("register with watcher");
    assert_eq!(watcher.watched_repo_count(), 1);
    let watcher_slot: SharedWatcherSlot = Arc::new(Mutex::new(Some(Arc::clone(&watcher))));

    let original = Config::default();
    let mut skipped = original.clone();
    skipped.git.skip_paths = vec![repo.to_string_lossy().into_owned()];

    handle_config_reload(
        &ctx,
        &watcher_slot,
        watcher_config,
        false,
        &original,
        &skipped,
    )
    .expect("reload adding the skip entry");
    assert_eq!(
        watcher.watched_repo_count(),
        0,
        "a newly skipped repository must stop being watched"
    );

    handle_config_reload(
        &ctx,
        &watcher_slot,
        watcher_config,
        false,
        &skipped,
        &original,
    )
    .expect("reload removing the skip entry");
    assert_eq!(
        watcher.watched_repo_count(),
        1,
        "removing the skip entry must watch the repository again"
    );
    assert_eq!(watcher.client_pids(), vec![pid]);
}

#[cfg(unix)]
#[test]
#[serial_test::serial(global_ttl)]
fn config_reload_notifies_on_language_toggles() {
    let mut ctx = make_agent_context();
    let rings = count_rings(&mut ctx);
    let watcher_slot: SharedWatcherSlot = Arc::new(Mutex::new(None));
    let watcher_config = WatcherConfig::default();

    let original = Config::default();
    let mut toggled = original.clone();
    toggled.language.show_versions = !original.language.show_versions;

    let before = rung(&rings);
    handle_config_reload(
        &ctx,
        &watcher_slot,
        watcher_config,
        true,
        &original,
        &toggled,
    )
    .expect("config reload should succeed");
    let after = rung(&rings);
    assert!(
        after > before,
        "toggling show_versions should trigger notification"
    );

    let mut toggled_enabled = toggled.clone();
    toggled_enabled
        .ui
        .enabled_segments
        .retain(|name| name != "language");
    let before_enabled = rung(&rings);
    handle_config_reload(
        &ctx,
        &watcher_slot,
        watcher_config,
        true,
        &toggled,
        &toggled_enabled,
    )
    .expect("config reload should succeed");
    let after_enabled = rung(&rings);
    assert!(
        after_enabled > before_enabled,
        "unlisting language should trigger notification"
    );

    // A real builtin theme: unresolvable theme names are a hard error.
    let mut theme_changed = toggled_enabled.clone();
    theme_changed.ui.theme =
        crate::config::types::ThemeName::new("text".to_owned()).expect("valid theme name");
    let before_theme = rung(&rings);
    handle_config_reload(
        &ctx,
        &watcher_slot,
        watcher_config,
        true,
        &toggled_enabled,
        &theme_changed,
    )
    .expect("config reload should succeed");
    let after_theme = rung(&rings);
    assert!(
        after_theme > before_theme,
        "changing ui.theme should trigger notification"
    );
}

#[allow(clippy::type_complexity)]
fn setup_reload_context() -> (
    Arc<ThemeManager>,
    WatcherConfig,
    SharedWatcherSlot,
    Arc<ClientDirectory>,
    Arc<GitStatusCache>,
    Arc<crate::config::manager::ConfigManager>,
    Arc<InstantPromptCache>,
) {
    let theme_manager = make_theme_manager();
    let watcher_config = WatcherConfig::default();
    let mock_watcher = Arc::new(
        MultiRepoWatcher::builder()
            .config(watcher_config)
            .callback(Box::new(|_event: DebouncedEvent| {}))
            .build()
            .expect("mock watcher should initialize"),
    );
    let watcher_slot: SharedWatcherSlot = Arc::new(Mutex::new(Some(mock_watcher)));
    let client_registry = make_client_registry();
    let git_cache = make_git_cache();
    let config_manager = make_config_manager();
    let instant_cache = make_instant_cache();

    (
        theme_manager,
        watcher_config,
        watcher_slot,
        client_registry,
        git_cache,
        config_manager,
        instant_cache,
    )
}

fn expect_watcher_state(watcher_slot: &SharedWatcherSlot, expect_some: bool, message: &str) {
    let watcher_guard = watcher_slot.lock().expect("watcher lock poisoned");
    assert_eq!(watcher_guard.is_some(), expect_some, "{message}");
}

#[test]
#[serial_test::serial(global_ttl)]
fn config_reload_updates_language_ttl() {
    use crate::cache::ttl_map::{LanguageTtlGuard, shared_cache_ttl_seconds};
    let _ttl = LanguageTtlGuard::set(24);
    let ctx = make_agent_context();
    let watcher_slot: SharedWatcherSlot = Arc::new(Mutex::new(None));
    let watcher_config = WatcherConfig::default();

    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    let before = shared_cache_ttl_seconds();
    let initial_hours = before / 3600;

    let mut old_config = Config::default();
    old_config.language.cache_ttl_hours =
        crate::config::types::CacheTtlHours::new(initial_hours).expect("valid ttl");

    let mut updated = Config::default();
    updated.language.cache_ttl_hours =
        crate::config::types::CacheTtlHours::new(36).expect("valid ttl");

    handle_config_reload(
        &ctx,
        &watcher_slot,
        watcher_config,
        true,
        &old_config,
        &updated,
    )
    .expect("config reload should succeed");

    let after = shared_cache_ttl_seconds();
    assert_eq!(
        after,
        36 * 3600,
        "cache TTL should update to new value after reload"
    );
    assert_ne!(after, before, "TTL should change from previous value");
}

#[test]
fn palette_change_triggers_refresh_required() {
    use crate::config::types::PaletteName;
    let old = Config::default();
    let mut new_cfg = Config::default();
    new_cfg.ui.palette = PaletteName::new("other-palette".to_owned()).expect("valid name");
    assert!(
        config_refresh_required(&old, &new_cfg),
        "a ui.palette change must be recognized as requiring a prompt refresh"
    );
}

#[test]
fn plugin_segment_override_change_triggers_refresh_required() {
    let old = Config::default();
    let new_cfg = crate::config::loader::parse_config_toml("[plugin.k8s]\nttl_secs = 30\n")
        .expect("valid plugin override");
    assert!(
        config_refresh_required(&old, &new_cfg),
        "a [plugin.<segment>] change must be recognized as requiring a prompt refresh"
    );
}

#[test]
fn unchanged_config_does_not_require_refresh() {
    let config = Config::default();
    assert!(
        !config_refresh_required(&config, &config),
        "identical configs must not trigger a prompt refresh"
    );
}

#[test]
fn ui_show_icons_change_triggers_refresh_required() {
    let old = crate::config::UiSettings::default();
    let new = crate::config::UiSettings {
        show_icons: !old.show_icons,
        ..crate::config::UiSettings::default()
    };
    assert!(
        ui_refresh_required(&old, &new),
        "ui.show_icons is rendered directly; changing it must require a refresh"
    );
}

/// Shells re-source `ui.transient_prompt` only after a reload doorbell.
#[test]
fn ui_transient_prompt_change_triggers_refresh_required() {
    let old = crate::config::UiSettings::default();
    let new = crate::config::UiSettings {
        transient_prompt: !old.transient_prompt,
        ..crate::config::UiSettings::default()
    };
    assert!(ui_refresh_required(&old, &new));
}

#[test]
fn git_stash_enabled_change_triggers_refresh_required() {
    let old = crate::config::GitSettings::default();
    let new = crate::config::GitSettings {
        stash_enabled: !old.stash_enabled,
        ..crate::config::GitSettings::default()
    };
    assert!(
        git_refresh_required(&old, &new),
        "git.stash_enabled affects the rendered $stash indicator; must require a refresh"
    );
}

#[test]
fn excluded_field_changes_do_not_trigger_refresh_required() {
    type Case = (&'static str, fn() -> bool);
    let cases: [Case; 3] = [
        ("git.timeout_seconds", || {
            let old = crate::config::GitSettings::default();
            let new = crate::config::GitSettings {
                timeout_seconds: crate::config::types::GitTimeout::new(
                    old.timeout_seconds.get() + 1,
                )
                .expect("valid git timeout"),
                ..crate::config::GitSettings::default()
            };
            assert_ne!(old.timeout_seconds, new.timeout_seconds);
            git_refresh_required(&old, &new)
        }),
        ("language.cache_ttl_hours", || {
            let old = crate::config::LanguageSettings::default();
            let new = crate::config::LanguageSettings {
                cache_ttl_hours: crate::config::types::CacheTtlHours::new(
                    old.cache_ttl_hours.get() + 1,
                )
                .expect("valid cache ttl"),
                ..crate::config::LanguageSettings::default()
            };
            assert_ne!(old.cache_ttl_hours, new.cache_ttl_hours);
            language_refresh_required(&old, &new)
        }),
        ("agent.timeout_seconds", || {
            let old = crate::config::AgentSettings::default();
            let new = crate::config::AgentSettings {
                timeout_seconds: crate::config::types::AgentTimeout::new(
                    old.timeout_seconds.get() + 1,
                )
                .expect("valid agent timeout"),
                ..crate::config::AgentSettings::default()
            };
            assert_ne!(old.timeout_seconds, new.timeout_seconds);
            agent_refresh_required(&old, &new)
        }),
    ];
    for (field, refresh_required) in cases {
        assert!(
            !refresh_required(),
            "{field} does not affect rendering; must not require a refresh"
        );
    }
}

#[test]
fn language_filter_change_triggers_refresh_required() {
    let old = crate::config::LanguageSettings::default();
    let new = crate::config::LanguageSettings {
        filter: crate::config::types::LanguageFilter::Primary,
        ..crate::config::LanguageSettings::default()
    };
    assert_ne!(
        old.filter, new.filter,
        "the mutation must actually change the field for this test to mean anything"
    );
    assert!(
        language_refresh_required(&old, &new),
        "language.filter is a render-time decision over already-detected languages; must require a refresh"
    );
}

#[test]
fn agent_live_updates_change_triggers_refresh_required() {
    let old = crate::config::AgentSettings::default();
    let new = crate::config::AgentSettings {
        live_updates: !old.live_updates,
        ..crate::config::AgentSettings::default()
    };
    assert!(
        agent_refresh_required(&old, &new),
        "agent.live_updates gates whether renders are pushed at all; must require a refresh"
    );
}

/// A config reload that changes nothing rendered begins no render epoch but
/// must still become the render config: the manager stores it, and a later
/// theme reload re-renders with the render config, so an older one left
/// there would undo the reload's changes.
#[test]
#[serial_test::serial(global_ttl)]
fn every_accepted_config_reload_becomes_the_render_config() {
    let ctx = make_agent_context();
    let watcher_slot: SharedWatcherSlot = Arc::new(Mutex::new(None));
    let reload = |old: &Config, new: &Config| {
        handle_config_reload(
            &ctx,
            &watcher_slot,
            WatcherConfig::default(),
            true,
            old,
            new,
        )
        .expect("config reload should succeed");
    };
    let original = Config::default();
    let mut rendered = original.clone();
    rendered.ui.show_icons = !original.ui.show_icons;
    let mut timeout = rendered.clone();
    timeout.git.timeout_seconds =
        crate::config::types::GitTimeout::new(rendered.git.timeout_seconds.get() + 1)
            .expect("valid git timeout");
    assert!(
        config_refresh_required(&original, &rendered)
            && !config_refresh_required(&rendered, &timeout),
        "control: only the first reload changes what is rendered"
    );

    reload(&original, &rendered);
    reload(&rendered, &timeout);

    let render_config = ctx.instant_cache.render_config(Arc::new(original));
    assert_eq!(
        render_config.git.timeout_seconds, timeout.git.timeout_seconds,
        "the render config must be the latest accepted one"
    );
    assert_eq!(render_config.ui.show_icons, timeout.ui.show_icons);
}

/// `language.confidence_threshold` selects among the detected languages when
/// the entries render, so a reload changing only it re-renders the language
/// entries of a project a shell is in with the new selection, and rings the
/// doorbell so the shell redraws them.
#[cfg(unix)]
#[test]
#[serial_test::serial(global_ttl)]
fn a_confidence_threshold_reload_rerenders_language_entries() {
    use crate::agent::events::reload::regen_language_caches;
    use crate::language::DetectedLanguage;
    use crate::language::display::background_display_info;

    let (_tmp, repo) = create_temp_repo();
    let cache_tmp = tempdir().expect("cache dir");
    let mut ctx = make_hermetic_ctx(cache_tmp.path());
    let rings = count_rings(&mut ctx);
    ctx.registry
        .register(std::process::id(), Some(repo.clone()));
    let detected = vec![
        DetectedLanguage {
            name: "rust".to_owned(),
            confidence: 1.0,
            file_count: 3,
            total_bytes: 384,
        },
        DetectedLanguage {
            name: "python".to_owned(),
            confidence: 0.4,
            file_count: 1,
            total_bytes: 128,
        },
    ];
    ctx.language_cache.set(&repo, detected.clone());
    let mut original = Config::default();
    // Cached data only: no version probe runs.
    original.language.show_versions = false;
    let mut raised = original.clone();
    raised.language.confidence_threshold =
        crate::config::types::ConfidenceThreshold::new(0.9).expect("valid threshold");

    let theme = ctx.theme_manager.get();
    let selected =
        |config: &Config| background_display_info(&detected, &theme, &config.language, &repo, None);
    let (before, after) = (selected(&original), selected(&raised));
    assert!(
        before.len() == 2 && after.len() == 1,
        "control: the raised threshold drops python: {before:?} -> {after:?}"
    );
    assert!(
        regen_language_caches(
            &ctx,
            &repo,
            &repo,
            &original,
            LanguageRefreshMode::CachedOnly
        ),
        "control: the entries exist before the reload"
    );

    let rung_before = rung(&rings);
    // The language job is spawned on this runtime's blocking pool; dropping
    // the runtime waits for it.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let entered = runtime.enter();
    handle_config_reload(
        &ctx,
        &Arc::new(Mutex::new(None)),
        WatcherConfig::default(),
        true,
        &original,
        &raised,
    )
    .expect("config reload should succeed");
    drop(entered);
    drop(runtime);

    assert!(
        rung(&rings) > rung_before,
        "a confidence_threshold reload must ring the doorbell"
    );
    let palette = ctx.palette_cache.get();
    let rewrite_with = |languages: &[crate::ipc::LanguageInfo], config: &Config| {
        ctx.instant_cache
            .write_language_variants(&repo, languages, config, &theme, None, &palette)
            .expect("write language cache")
    };
    assert!(
        !rewrite_with(&after, &raised),
        "the reload must re-render the entries with the raised threshold's selection"
    );
    assert!(
        rewrite_with(&before, &original),
        "control: the two selections render differently"
    );
}

/// Apply a config reload with a shell in `repo` and wait for the jobs it
/// spawned: they run on this runtime's blocking pool, and dropping the
/// runtime waits for them. The shell's PID is one no process can have, so a
/// real doorbell signals nothing and forgets the shell; hence one per reload.
fn reload_and_settle(ctx: &AgentContext, repo: &Path, old: &Config, new: &Config) {
    ctx.registry.register(u32::MAX, Some(repo.to_path_buf()));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let entered = runtime.enter();
    handle_config_reload(
        ctx,
        &Arc::new(Mutex::new(None)),
        WatcherConfig::default(),
        true,
        old,
        new,
    )
    .expect("config reload should succeed");
    drop(entered);
    drop(runtime);
}

/// The default config without the language segment, so a reload spawns no
/// language job.
fn config_without_language() -> Config {
    let mut config = Config::default();
    config.ui.enabled_segments.retain(|name| name != "language");
    config
}

/// A repository with one stash.
fn repo_with_stash() -> (tempfile::TempDir, PathBuf) {
    let (tmp, repo) = create_temp_repo();
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    commit_all(&repo);
    fs::write(repo.join("a.txt"), "two\n").expect("modify a.txt");
    assert!(git_in(&repo, &["stash", "-q"]));
    (tmp, repo)
}

/// `git.stash_enabled` is applied while git is scanned, so re-rendering the
/// cached status cannot apply a change of it: the reload must scan again,
/// with live updates off too.
#[cfg(unix)]
#[test]
#[serial_test::serial(global_ttl)]
fn a_stash_enabled_reload_rescans() {
    for live_updates in [true, false] {
        let (_tmp, repo) = repo_with_stash();
        let cache_tmp = tempdir().expect("cache dir");
        let mut ctx = make_hermetic_ctx(cache_tmp.path());
        let rings = count_rings(&mut ctx);
        let mut on = config_without_language();
        on.agent.live_updates = live_updates;
        let mut off = on.clone();
        off.git.stash_enabled = false;
        let stashes = || ctx.cache.get_any(&repo).expect("cached").stash_count;
        refresh_and_notify_if_changed(&ctx, &repo, &on, None);
        assert_eq!(stashes(), 1, "control: the stash is counted");

        let before = rung(&rings);
        reload_and_settle(&ctx, &repo, &on, &off);
        assert_eq!(stashes(), 0, "live_updates={live_updates}");
        let after_off = rung(&rings);
        assert!(after_off > before);

        reload_and_settle(&ctx, &repo, &off, &on);
        assert_eq!(stashes(), 1, "live_updates={live_updates}");
        assert!(rung(&rings) > after_off);
    }
}

/// The scan clamps the counts to `git.max_ahead_behind`, so lowering or
/// raising it needs one too.
#[test]
#[serial_test::serial(global_ttl)]
fn a_max_ahead_behind_reload_rescans() {
    let (_tmp, upstream) = create_temp_repo();
    fs::write(upstream.join("a.txt"), "one\n").expect("write a.txt");
    commit_all(&upstream);
    let clone_tmp = tempdir().expect("clone dir");
    let clone = clone_tmp.path().join("clone");
    let destination = clone.to_str().expect("utf-8 path");
    assert!(git_in(&upstream, &["clone", "-q", ".", destination]));
    let repo = fs::canonicalize(&clone).expect("canonical clone");
    assert!(git_in(&repo, &["config", "core.fsmonitor", "false"]));
    for step in 0_u32..5 {
        fs::write(repo.join("a.txt"), format!("{step}\n")).expect("edit");
        commit_all(&repo);
    }
    let ctx = make_agent_context();
    let mut wide = config_without_language();
    wide.git.max_ahead_behind = 100;
    let mut narrow = wide.clone();
    narrow.git.max_ahead_behind = 3;
    let ahead = || {
        let cached = ctx.cache.get_any(&repo).expect("cached");
        (cached.ahead, cached.ahead_capped)
    };
    refresh_and_notify_if_changed(&ctx, &repo, &wide, None);
    assert_eq!(ahead(), (5, false), "control: the commits are counted");

    reload_and_settle(&ctx, &repo, &wide, &narrow);
    assert_eq!(ahead(), (3, true));
    reload_and_settle(&ctx, &repo, &narrow, &wide);
    assert_eq!(ahead(), (5, false));
}

/// Only the settings a scan applies cost one; the rest of a config edit is
/// drawn from the cached status, and an excluded repository is not scanned.
#[test]
#[serial_test::serial(global_ttl)]
fn a_reload_scans_only_for_a_scan_setting_of_an_enabled_repo() {
    let (_tmp, repo) = repo_with_stash();
    let ctx = make_agent_context();
    let original = config_without_language();
    refresh_and_notify_if_changed(&ctx, &repo, &original, None);
    let age = Duration::from_secs(20);
    ctx.cache.age_entry_for_test(&repo, age, age);

    let mut upstream_hidden = original.clone();
    upstream_hidden.git.show_upstream = !original.git.show_upstream;
    reload_and_settle(&ctx, &repo, &original, &upstream_hidden);
    let (_status, scanned_ago) = ctx
        .cache
        .get_any_with_age_canonical(&repo)
        .expect("still cached");
    assert!(scanned_ago >= age, "scanned {scanned_ago:?} ago");

    let mut excluded = upstream_hidden.clone();
    excluded.git.stash_enabled = !upstream_hidden.git.stash_enabled;
    excluded.git.skip_paths = vec![repo.to_string_lossy().into_owned()];
    reload_and_settle(&ctx, &repo, &upstream_hidden, &excluded);
    assert_eq!(ctx.cache.get_any(&repo), None);
}

/// A refresh holds the config it started with, across follow-up passes too;
/// each scan must read its settings from the latest accepted reload.
#[test]
fn a_scan_uses_the_settings_of_the_latest_reload() {
    let (_tmp, repo) = repo_with_stash();
    let ctx = make_agent_context();
    let held = config_without_language();
    let mut reloaded = held.clone();
    reloaded.git.stash_enabled = false;
    ctx.instant_cache.adopt_render_config(&reloaded);

    let refreshed = refresh_repo_status_with(&NativeGitBackend, &ctx, &repo, &held, None);

    assert_eq!(refreshed.status.expect("status").stash_count, 0);
}
