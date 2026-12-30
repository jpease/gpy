//! CI results landing beside git scans and reloads, and what starts a query.

use super::*;
use crate::agent::events::reload::rerender_git;
use crate::ci::board::Claim;
use crate::ci::board::test_scan::{commit, scan};
use crate::ci::cli::CiSource;
use crate::ci::{CiState, QueryError};
use crate::config::GitSettings;
use crate::formatter::PromptDialect;
use crate::ipc::handlers::GitHandler;

/// A source that gives `answer` and counts how often it was asked.
#[derive(Default)]
pub(super) struct Answers {
    answer: Mutex<Option<CiState>>,
    asked: std::sync::atomic::AtomicUsize,
    /// Held by a test to keep every query hanging.
    hang: Mutex<()>,
}

impl Answers {
    fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl CiSource for Answers {
    fn state(
        &self,
        _claim: &Claim,
        _git: &GitSettings,
    ) -> std::result::Result<Option<CiState>, QueryError> {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        drop(self.hang.lock().expect("hang lock"));
        Ok(*self.answer.lock().expect("answer lock"))
    }
}

/// A repository with a registered shell and a context rendering only git.
struct Setup {
    dirs: (tempfile::TempDir, tempfile::TempDir),
    ctx: AgentContext,
    repo: PathBuf,
    config: Config,
    source: Arc<Answers>,
}

fn setup(ci_enabled: bool) -> Setup {
    let (repo_dir, repo) = create_temp_repo();
    let cache_dir = tempdir().expect("cache dir");
    let mut config = Config::default();
    config.git.ci_enabled = ci_enabled;
    config.ui.enabled_segments = vec!["git".to_owned()];
    let manager = crate::config::manager::ConfigManager::from_config(config.clone());
    let source = Arc::new(Answers::default());
    let ci_source: Arc<dyn CiSource> = Arc::<Answers>::clone(&source);
    let ctx = AgentContext {
        config_manager: Arc::new(manager.expect("config")),
        ci_source,
        ..make_hermetic_ctx(cache_dir.path())
    };
    // A PID no process can have, so no doorbell is delivered.
    ctx.registry.register(u32::MAX, Some(repo.clone()));
    Setup {
        dirs: (repo_dir, cache_dir),
        ctx,
        repo,
        config,
        source,
    }
}

impl Setup {
    /// Store and publish a scan that saw `head`, as a refresh does.
    fn scanned(&self, head: &str) {
        let started = Instant::now();
        let seen = scan(head);
        self.ctx
            .instant_cache
            .ci()
            .note_scan(&self.repo, started, &seen, started);
        self.ctx
            .cache
            .set_canonical(&self.repo, seen.status.clone(), HashMap::new());
        write_status_caches(&self.ctx, &self.repo, &self.config, &seen.status);
    }

    /// The query for the commit checked out now.
    fn claim(&self) -> Claim {
        self.ctx
            .instant_cache
            .ci()
            .claim(&self.repo, Instant::now())
            .expect("a query is due")
    }

    /// Finish `claim` with `state` the way the poller does.
    fn land(&self, claim: Claim, state: CiState) {
        *self.source.answer.lock().expect("answer lock") = Some(state);
        self.ctx.ci_poller().run(claim);
    }

    /// The git segment Fish would draw from the instant cache.
    fn drawn(&self) -> String {
        let suffix = format!(".git_last.none.{}", PromptDialect::Ansi.cache_ext());
        let mut entries: Vec<PathBuf> = fs::read_dir(self.dirs.1.path())
            .expect("read the cache directory")
            .map(|entry| entry.expect("directory entry").path())
            .filter(|path| path.to_string_lossy().ends_with(&suffix))
            .collect();
        let entry = entries.pop().expect("a published git entry");
        assert!(entries.is_empty(), "one repository");
        fs::read_to_string(entry).expect("read the entry")
    }
}

#[test]
fn a_result_is_drawn_and_a_new_commit_takes_it_away() {
    let setup = setup(true);
    setup.scanned(&commit('a'));
    assert!(!setup.drawn().contains('✓'));
    let first = setup.claim();
    setup.land(first, CiState::Passed);
    // The space lets a terminal draw a wide icon glyph at full size.
    assert!(
        visible(&setup.drawn()).contains("✓ "),
        "{:?}",
        setup.drawn()
    );

    setup.scanned(&commit('b'));
    let late = setup.claim();
    assert!(!setup.drawn().contains('✓'), "{:?}", setup.drawn());
    setup.scanned(&commit('c'));
    setup.land(late, CiState::Failed);
    assert!(
        !setup.drawn().contains('✗'),
        "the result of an earlier commit: {:?}",
        setup.drawn()
    );
}

#[cfg(unix)]
#[test]
fn a_changed_result_rings_the_shells_and_an_unchanged_one_does_not() {
    let mut setup = setup(true);
    let rings = count_rings(&mut setup.ctx);
    setup.scanned(&commit('a'));
    let first = setup.claim();
    setup.land(first, CiState::Running);
    assert_eq!(rung(&rings), 1, "a first result");

    let board = Arc::clone(setup.ctx.instant_cache.ci());
    let claim_again = |ahead: Duration| {
        board
            .claim(&setup.repo, Instant::now() + ahead)
            .expect("a running commit is due again")
    };
    let second = claim_again(Duration::from_mins(1));
    setup.land(second, CiState::Running);
    assert_eq!(rung(&rings), 1, "still running");
    let third = claim_again(Duration::from_mins(1));
    setup.land(third, CiState::Passed);
    assert_eq!(rung(&rings), 2, "Running to Passed");
    assert!(setup.drawn().contains('✓'));
}

fn commit_all_with_file(repo: &Path) {
    fs::write(repo.join("tracked"), "1").expect("write file");
    commit_all(repo);
}

#[test]
fn a_remote_ref_event_asks_again_though_the_scan_is_unchanged() {
    let setup = setup(true);
    commit_all_with_file(&setup.repo);
    refresh_repo_status_with(
        &NativeGitBackend,
        &setup.ctx,
        &setup.repo,
        &setup.config,
        None,
    );
    let asked = |times: usize| {
        let started = Instant::now();
        while setup.source.asked() < times {
            assert!(started.elapsed() < Duration::from_secs(10), "asked {times}");
            thread::sleep(Duration::from_millis(5));
        }
    };
    asked(1);

    let pushed = setup.repo.join(".git/refs/remotes/origin/topic");
    handle_file_event(
        &setup.ctx,
        &DebouncedEvent {
            event: FileEvent::Git {
                paths: GitPaths::single(pushed),
            },
            repo: setup.repo.clone(),
        },
        &setup.config,
    );
    // Without the event the next query is 10 s away.
    asked(2);
}

/// `drawn` without its `ESC [ … m` colour sequences.
fn visible(drawn: &str) -> String {
    drawn
        .split('\u{1b}')
        .enumerate()
        .map(|(index, part)| match index {
            0 => part,
            _ => part.split_once('m').map_or("", |(_, text)| text),
        })
        .collect()
}

/// Runs `during_scan` while git scans, then reports what git reports.
struct Interrupted<'a> {
    during_scan: &'a dyn Fn(),
}

impl GitBackend for Interrupted<'_> {
    fn complete_status(
        &self,
        path: &Path,
        max_ahead_behind: usize,
        stash_enabled: bool,
        timeout: Duration,
    ) -> Result<Option<CompleteStatus>> {
        let seen = NativeGitBackend.complete_status(path, max_ahead_behind, stash_enabled, timeout);
        (self.during_scan)();
        seen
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

#[test]
fn a_result_landing_during_a_scan_is_drawn_beside_the_scans_status() {
    let setup = setup(true);
    commit_all_with_file(&setup.repo);
    refresh_repo_status_with(
        &NativeGitBackend,
        &setup.ctx,
        &setup.repo,
        &setup.config,
        None,
    );
    // The refresh asked at once; let that query finish.
    let started = Instant::now();
    while setup.ctx.instant_cache.ci().shown(&setup.repo).is_none() && setup.source.asked() == 0 {
        assert!(started.elapsed() < Duration::from_secs(10), "never asked");
        thread::sleep(Duration::from_millis(5));
    }
    setup.ctx.instant_cache.ci().restart(Instant::now());

    let claim = Mutex::new(Some(setup.claim()));
    let land = || {
        let taken = claim.lock().expect("claim lock").take();
        setup.land(taken.expect("one scan"), CiState::Failed);
    };
    fs::write(setup.repo.join("untracked"), "1").expect("write file");
    let backend = Interrupted { during_scan: &land };
    refresh_repo_status_with(&backend, &setup.ctx, &setup.repo, &setup.config, None);

    let drawn = setup.drawn();
    assert!(
        drawn.contains('✗'),
        "the scan dropped the result: {drawn:?}"
    );
    assert!(drawn.contains('?'), "the scan's own status: {drawn:?}");
}

fn reload(setup: &Setup, after: &Config) {
    // A ring prunes the unreachable shell; it is still in the repository.
    setup
        .ctx
        .registry
        .register(u32::MAX, Some(setup.repo.clone()));
    handle_config_reload(
        &setup.ctx,
        &Arc::new(Mutex::new(None)),
        WatcherConfig::default(),
        true,
        &setup.config,
        after,
    )
    .expect("reload");
}

#[test]
#[serial_test::serial(global_ttl)]
fn a_result_landing_across_a_config_reload_is_drawn_with_the_new_settings() {
    let setup = setup(true);
    setup.scanned(&commit('a'));
    let claim = setup.claim();
    let mut after = setup.config.clone();
    after.git.icons.ci_passed = Some(crate::config::types::Icon::new("ok!").expect("icon"));
    reload(&setup, &after);
    setup.land(claim, CiState::Passed);
    assert!(setup.drawn().contains("ok!"), "{:?}", setup.drawn());
}

#[test]
#[serial_test::serial(global_ttl)]
fn turning_the_feature_off_removes_the_icon_and_drops_the_answer_in_flight() {
    let setup = setup(true);
    setup.scanned(&commit('a'));
    let first = setup.claim();
    setup.land(first, CiState::Passed);
    let board = Arc::clone(setup.ctx.instant_cache.ci());
    let in_flight = board
        .claim(&setup.repo, Instant::now() + Duration::from_mins(5))
        .expect("a settled commit is due again");
    let mut off = setup.config.clone();
    off.git.ci_enabled = false;
    reload(&setup, &off);
    assert!(!setup.drawn().contains('✓'), "{:?}", setup.drawn());

    setup.land(in_flight, CiState::Failed);
    assert_eq!(
        board.shown(&setup.repo),
        None,
        "asked under the old settings"
    );
}

/// A theme reload re-renders the status and result it read; one landing right
/// after that read must still be what stays on disk.
#[test]
fn a_result_landing_during_a_theme_rerender_is_not_put_back() {
    let setup = setup(true);
    setup.scanned(&commit('a'));
    let first = setup.claim();
    setup.land(first, CiState::Running);
    let status = setup
        .ctx
        .cache
        .get_any_canonical(&setup.repo)
        .expect("a cached status");

    setup.ctx.instant_cache.begin_render_epoch();
    let landed = std::cell::Cell::new(false);
    let newest = || {
        // Runs under the write check, after the re-render read the board.
        if !landed.replace(true) {
            let due = Instant::now() + Duration::from_mins(1);
            let board = setup.ctx.instant_cache.ci();
            board
                .claim(&setup.repo, due)
                .expect("due again")
                .finish(Ok(Some(CiState::Passed)), due);
        }
        setup.ctx.cache.get_any_canonical(&setup.repo)
    };
    setup
        .ctx
        .instant_cache
        .rerender_git(
            &setup.repo,
            CachedStatus {
                status: &status,
                newest: &newest,
                as_of: None,
            },
            &setup.config,
            &setup.ctx.theme_manager.get(),
            None,
            &setup.ctx.palette_cache.get(),
        )
        .expect("re-render");
    assert!(setup.drawn().contains('✓'), "{:?}", setup.drawn());

    // And the reload's usual entry point keeps it.
    rerender_git(
        &setup.ctx,
        &setup.repo,
        &setup.repo,
        &status,
        &setup.config,
        &setup.ctx.theme_manager.get(),
        &setup.ctx.palette_cache.get(),
    );
    assert!(setup.drawn().contains('✓'), "{:?}", setup.drawn());
}

/// Wait for the queries started so far to end.
fn settle(setup: &Setup, asked: usize) {
    let started = Instant::now();
    while setup.source.asked() < asked && started.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn nothing_is_asked_with_the_feature_off() {
    let setup = setup(false);
    setup.scanned(&commit('a'));
    setup.ctx.ci_poller().poll(&setup.repo);
    setup.ctx.ci_poller().poll_due();
    let board = setup.ctx.instant_cache.ci();
    assert!(
        board.claim(&setup.repo, Instant::now()).is_some(),
        "control: a query was due, and none was started"
    );
    assert_eq!(setup.source.asked(), 0);
    assert_eq!(
        setup
            .ctx
            .ci_poller()
            .render
            .instant_cache
            .ci()
            .shown(&setup.repo),
        None
    );
}

#[test]
fn only_a_repository_with_a_shell_is_asked_about() {
    let setup = setup(true);
    setup.ctx.registry.unregister(u32::MAX);
    setup.scanned(&commit('a'));
    setup.ctx.ci_poller().poll_due();
    let board = setup.ctx.instant_cache.ci();
    assert_eq!(board.due(Instant::now()).len(), 1, "still due, not claimed");

    // Nor is one whose only shell is in a repository nested in it.
    let nested = setup.repo.join("nested");
    fs::create_dir_all(nested.join(".git")).expect("nested repository");
    setup.ctx.registry.register(u32::MAX, Some(nested));
    setup.ctx.ci_poller().poll_due();
    assert_eq!(board.due(Instant::now()).len(), 1, "still due, not claimed");

    setup
        .ctx
        .registry
        .register(u32::MAX, Some(setup.repo.clone()));
    setup.ctx.ci_poller().poll_due();
    settle(&setup, 1);
    assert_eq!(setup.source.asked(), 1);
}

/// Would block for ever if anything but the query's own thread waited for it.
#[test]
fn a_hung_client_holds_up_neither_a_scan_nor_a_request() {
    let setup = setup(true);
    let hanging = setup.source.hang.lock().expect("hang lock");
    commit_all_with_file(&setup.repo);
    refresh_repo_status_with(
        &NativeGitBackend,
        &setup.ctx,
        &setup.repo,
        &setup.config,
        None,
    );
    settle(&setup, 1);
    assert_eq!(setup.source.asked(), 1, "control: a query is hanging");

    let handler = GitHandler::new(setup.ctx.ci_poller().render, Arc::clone(&setup.ctx.cache));
    let path =
        crate::security::SafePath::new(setup.repo.to_str().expect("utf-8")).expect("safe path");
    handler.status(&path, None).expect("answered meanwhile");
    assert!(setup.drawn().contains("ma"), "{:?}", setup.drawn());
    drop(hanging);
}

/// A reply drawn by the agent shows the same state as the instant entries.
#[cfg(unix)]
#[test]
fn the_git_handler_reports_the_state_only_while_the_feature_is_on() {
    for (enabled, expected) in [(true, Some(CiState::Passed)), (false, None)] {
        let setup = setup(enabled);
        setup.scanned(&commit('a'));
        let claim = setup.claim();
        setup.land(claim, CiState::Passed);
        let handler = GitHandler::new(setup.ctx.ci_poller().render, Arc::clone(&setup.ctx.cache));
        assert_eq!(handler.ci_state(&setup.repo), expected);
    }
}
