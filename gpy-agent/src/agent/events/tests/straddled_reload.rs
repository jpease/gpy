//! A git refresh whose scan straddles a config reload.

use super::*;

/// Backend whose full scan first runs `during_scan` (what lands while git
/// runs), then scans natively.
struct StraddlingBackend<'a> {
    during_scan: &'a dyn Fn(),
}

impl GitBackend for StraddlingBackend<'_> {
    fn complete_status(
        &self,
        path: &Path,
        max_ahead_behind: usize,
        stash_enabled: bool,
        timeout: Duration,
    ) -> Result<Option<CompleteStatus>> {
        (self.during_scan)();
        NativeGitBackend.complete_status(path, max_ahead_behind, stash_enabled, timeout)
    }

    fn pathspec_status(
        &self,
        repo_root: &Path,
        paths: &[PathBuf],
        timeout: Duration,
    ) -> Result<crate::git::PathspecScan> {
        NativeGitBackend.pathspec_status(repo_root, paths, timeout)
    }
}

/// A refresh takes its config when it starts. A config reload that lands
/// while it scans re-renders the entries; the refresh must then publish its
/// own, newer status with the reloaded config, not put the old rendering
/// back or leave the reload's rendering of the older status.
#[test]
#[serial_test::serial(global_ttl)]
fn a_refresh_straddling_a_config_reload_publishes_with_the_reloaded_config() {
    let (_tmp, repo) = create_temp_repo();
    let cache_tmp = tempdir().expect("cache dir");
    let ctx = make_hermetic_ctx(cache_tmp.path());
    // A shell in the repository, under a PID no process can have, so the
    // reload's doorbell signals nothing.
    ctx.registry.register(u32::MAX, Some(repo.clone()));
    let mut before = Config::default();
    // No language jobs: they add render contexts to the repository's key
    // on a thread of their own.
    before.ui.enabled_segments.retain(|name| name != "language");
    let mut after = before.clone();
    after.ui.show_icons = !before.ui.show_icons;
    let watcher_slot: SharedWatcherSlot = Arc::new(Mutex::new(None));

    let first = refresh_repo_status_with(&NativeGitBackend, &ctx, &repo, &before, None);
    assert_eq!(
        first.cache_write,
        CacheWriteOutcome::Written,
        "control: the repository is published before the reload"
    );

    let reload_then_edit = || {
        handle_config_reload(
            &ctx,
            &watcher_slot,
            WatcherConfig::default(),
            true,
            &before,
            &after,
        )
        .expect("config reload should succeed");
        fs::write(repo.join("new.txt"), "new\n").expect("write new.txt");
    };
    let backend = StraddlingBackend {
        during_scan: &reload_then_edit,
    };
    let refreshed = refresh_repo_status_with(&backend, &ctx, &repo, &before, None)
        .status
        .expect("the straddling scan succeeds");
    assert_eq!(
        refreshed.untracked, 1,
        "control: the scan sees the edit made while it ran"
    );

    let rewrite_with = |config: &Config| {
        ctx.instant_cache
            .write_git(
                &repo,
                &refreshed,
                config,
                &ctx.theme_manager.get(),
                None,
                &ctx.palette_cache.get(),
            )
            .expect("write git cache")
    };
    assert!(
        !rewrite_with(&after),
        "the entries must carry the refreshed status rendered with the reloaded config"
    );
    assert!(
        rewrite_with(&before),
        "control: the two configs render differently"
    );
}

/// A scan that began before a reload changed a setting scans apply must not
/// leave the old value in the status cache, whichever scan finishes last.
#[test]
#[serial_test::serial(global_ttl)]
fn a_scan_straddling_a_stash_reload_does_not_bring_the_count_back() {
    let (_tmp, repo) = create_temp_repo();
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    commit_all(&repo);
    fs::write(repo.join("a.txt"), "two\n").expect("modify a.txt");
    assert!(git_in(&repo, &["stash", "-q"]));
    let ctx = make_agent_context();
    ctx.registry.register(u32::MAX, Some(repo.clone()));
    let mut before = Config::default();
    before.ui.enabled_segments.retain(|name| name != "language");
    let mut after = before.clone();
    after.git.stash_enabled = false;
    let watcher_slot: SharedWatcherSlot = Arc::new(Mutex::new(None));
    let reload = || {
        handle_config_reload(
            &ctx,
            &watcher_slot,
            WatcherConfig::default(),
            true,
            &before,
            &after,
        )
        .expect("config reload should succeed");
    };

    // Dropping the runtime waits for the scan the reload spawned on it.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let entered = runtime.enter();
    let backend = StraddlingBackend {
        during_scan: &reload,
    };
    refresh_repo_status_with(&backend, &ctx, &repo, &before, None);
    drop(entered);
    drop(runtime);

    let cached = ctx.cache.get_any(&repo).expect("the reload's scan landed");
    assert_eq!(cached.stash_count, 0);
}
