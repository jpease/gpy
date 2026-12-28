use super::*;

/// Backend whose pathspec scans always return `scan`.
struct FixedScanBackend {
    scan: crate::git::PathspecScan,
}

impl GitBackend for FixedScanBackend {
    fn complete_status(
        &self,
        path: &Path,
        max_ahead_behind: usize,
        stash_enabled: bool,
        timeout: Duration,
    ) -> Result<Option<CompleteStatus>> {
        NativeGitBackend.complete_status(path, max_ahead_behind, stash_enabled, timeout)
    }

    fn pathspec_status(
        &self,
        _repo_root: &Path,
        _paths: &[PathBuf],
        _timeout: Duration,
    ) -> Result<crate::git::PathspecScan> {
        Ok(self.scan.clone())
    }
}

/// Backend whose full scans fail on demand, as `git` does when its working
/// directory is unreadable; otherwise delegates to the native backend.
struct FlakyBackend {
    failing: std::sync::atomic::AtomicBool,
}

impl FlakyBackend {
    fn new(failing: bool) -> Self {
        Self {
            failing: std::sync::atomic::AtomicBool::new(failing),
        }
    }

    fn set_failing(&self, failing: bool) {
        self.failing
            .store(failing, std::sync::atomic::Ordering::SeqCst);
    }
}

impl GitBackend for FlakyBackend {
    fn complete_status(
        &self,
        path: &Path,
        max_ahead_behind: usize,
        stash_enabled: bool,
        timeout: Duration,
    ) -> Result<Option<CompleteStatus>> {
        if self.failing.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::Error::git(
                "Unable to read current working directory: Operation not permitted".to_owned(),
            ));
        }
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

#[test]
fn failed_refresh_publishes_the_last_good_status_as_stale_and_success_restores_it() {
    let (_tmp, repo) = create_temp_repo();
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    commit_all(&repo);
    let ctx = make_agent_context();
    let config = Config::default();
    let backend = FlakyBackend::new(false);

    let good = refresh_repo_status_with(&backend, &ctx, &repo, &config, None);
    let good_status = good.status.expect("first scan succeeds");
    assert!(!good_status.stale_error);

    backend.set_failing(true);
    let failed = refresh_repo_status_with(&backend, &ctx, &repo, &config, None);
    let stale = failed.status.expect("last good status is kept");
    assert!(
        stale.stale_error,
        "a failed scan must mark the status stale"
    );
    assert_eq!(
        crate::git::RepositoryStatus {
            stale_error: false,
            ..stale.clone()
        },
        good_status,
        "everything but the upstream slot comes from the last good status"
    );
    assert_eq!(
        failed.cache_write,
        CacheWriteOutcome::Written,
        "the stale rendering must reach the instant-prompt cache"
    );
    assert_eq!(ctx.cache.get_any_canonical(&repo), Some(stale));

    backend.set_failing(false);
    let recovered = refresh_repo_status_with(&backend, &ctx, &repo, &config, None);
    assert_eq!(recovered.status, Some(good_status.clone()));
    assert_eq!(ctx.cache.get_any_canonical(&repo), Some(good_status));
}

#[test]
fn failed_refresh_without_a_last_good_status_invents_none() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();
    let backend = FlakyBackend::new(true);

    let failed = refresh_repo_status_with(&backend, &ctx, &repo, &config, None);

    assert_eq!(failed.status, None);
    assert_eq!(failed.cache_write, CacheWriteOutcome::NotAttempted);
    assert_eq!(ctx.cache.get_any_canonical(&repo), None);
}

/// Backend that records whether the cache still held the repo's entry while
/// its full scan ran, and optionally publishes `newer` as a full scan that
/// finished first (an IPC-side job), before returning its own result.
struct ObservingBackend {
    cache: Arc<GitStatusCache>,
    entry_during_scan: std::sync::atomic::AtomicBool,
    newer: Option<RepositoryStatus>,
}

impl ObservingBackend {
    fn new(cache: &Arc<GitStatusCache>, newer: Option<RepositoryStatus>) -> Self {
        Self {
            cache: Arc::clone(cache),
            entry_during_scan: std::sync::atomic::AtomicBool::new(false),
            newer,
        }
    }
}

impl GitBackend for ObservingBackend {
    fn complete_status(
        &self,
        path: &Path,
        max_ahead_behind: usize,
        stash_enabled: bool,
        timeout: Duration,
    ) -> Result<Option<CompleteStatus>> {
        self.entry_during_scan.store(
            self.cache.get_any_canonical(path).is_some(),
            std::sync::atomic::Ordering::SeqCst,
        );
        let scan = NativeGitBackend.complete_status(path, max_ahead_behind, stash_enabled, timeout);
        if let Some(newer) = &self.newer {
            self.cache
                .set_canonical(path, newer.clone(), HashMap::new());
        }
        scan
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
/// A prompt drawn during an agent-side scan (a reconcile tick, a watcher
/// event) is served the previous status instead of missing and scanning again.
fn full_refresh_keeps_the_cached_status_while_it_scans() {
    let (_tmp, repo) = create_temp_repo();
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    commit_all(&repo);
    let ctx = make_agent_context();
    let config = Config::default();
    let first = refresh_repo_status_with(&NativeGitBackend, &ctx, &repo, &config, None);
    assert!(first.status.is_some(), "first scan succeeds");

    let backend = ObservingBackend::new(&ctx.cache, None);
    refresh_repo_status_with(&backend, &ctx, &repo, &config, None);

    assert!(
        backend
            .entry_during_scan
            .load(std::sync::atomic::Ordering::SeqCst),
        "the cache entry must survive while the scan runs"
    );
}

#[test]
/// A full scan that started earlier never overwrites one published meanwhile.
fn full_refresh_keeps_a_newer_full_scan_published_meanwhile() {
    let (_tmp, repo) = create_temp_repo();
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    commit_all(&repo);
    let ctx = make_agent_context();
    let config = Config::default();
    let newer = status(7, RepositoryState::Dirty);
    let backend = ObservingBackend::new(&ctx.cache, Some(newer.clone()));

    let refresh = refresh_repo_status_with(&backend, &ctx, &repo, &config, None);

    assert_eq!(refresh.status, Some(newer.clone()));
    assert_eq!(ctx.cache.get_any_canonical(&repo), Some(newer));
}

#[test]
/// A checkout on a clean tree moves no status count but must still make the
/// language detection due again.
fn language_signature_tracks_branch_and_upstream_position() {
    let base = status(0, RepositoryState::Clean);
    let checked_out = RepositoryStatus {
        branch: "feature".to_owned(),
        ..base.clone()
    };
    let fast_forwarded = RepositoryStatus {
        behind: 3,
        ..base.clone()
    };
    assert_ne!(
        git_status_signature(&base),
        git_status_signature(&checked_out)
    );
    assert_ne!(
        git_status_signature(&base),
        git_status_signature(&fast_forwarded)
    );
}

#[test]
/// A `.git/index` write costs one full scan, not a failed incremental round first.
fn git_index_write_triggers_exactly_one_capture_round() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();
    let backend = CountingGitBackend::new();

    let index_path = repo.join(".git/index");
    let paths_hint = git_paths_hint(&GitPaths::single(index_path), &repo);
    assert!(
        paths_hint.is_none(),
        "precondition: a .git/index write must hint a full scan"
    );

    refresh_repo_status_with(&backend, &ctx, &repo, &config, paths_hint.as_deref());

    assert_eq!(
        (backend.full_count(), backend.pathspec_count()),
        (1, 0),
        "a .git/index write must cost exactly one full scan and no pathspec scan"
    );
}

#[test]
fn ordinary_file_write_takes_the_incremental_route_in_one_capture_round() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();
    let backend = CountingGitBackend::new();

    let source = repo.join("a.txt");
    fs::write(&source, "one\n").expect("write a.txt");
    commit_all(&repo);
    fs::write(&source, "one changed\n").expect("modify a.txt");

    // The incremental route needs a warm complete-detail cache entry.
    refresh_repo_status_with(&backend, &ctx, &repo, &config, None);
    assert_eq!(backend.full_count(), 1, "warm-up scan should be one call");

    let paths_hint = git_paths_hint(&GitPaths::single(source.clone()), &repo);
    assert_eq!(
        paths_hint,
        Some(vec![source]),
        "precondition: an ordinary file write must hint a single-path incremental scan"
    );

    refresh_repo_status_with(&backend, &ctx, &repo, &config, paths_hint.as_deref());

    assert_eq!(
        (backend.full_count(), backend.pathspec_count()),
        (1, 1),
        "the warm-up full scan plus exactly one pathspec scan and no second full scan"
    );
    assert_eq!(
        backend.pathspec_paths(0),
        Some(vec![PathBuf::from("a.txt")]),
        "the incremental scan must be pathspec-limited to the changed file"
    );
}

/// A save of an untracked file the cache lists by itself stays incremental:
/// git lists it by itself for as long as the index keeps a file in its
/// directory, and an index change is a full scan anyway. One new to the
/// cache may sit in a directory git reports whole, and takes the full scan.
#[test]
fn a_listed_untracked_file_in_a_subdirectory_is_rescanned_alone() {
    let (_tmp, repo) = create_temp_repo();
    fs::create_dir_all(repo.join("src")).expect("src dir");
    fs::write(repo.join("src/lib.txt"), "lib\n").expect("write lib.txt");
    commit_all(&repo);
    let listed = repo.join("src/new.txt");
    fs::write(&listed, "one\n").expect("write new.txt");
    let ctx = make_agent_context();
    let config = Config::default();
    let backend = CountingGitBackend::new();
    refresh_repo_status_with(&backend, &ctx, &repo, &config, None);

    fs::write(&listed, "two\n").expect("rewrite new.txt");
    let refreshed = refresh_repo_status_with(
        &backend,
        &ctx,
        &repo,
        &config,
        Some(std::slice::from_ref(&listed)),
    );

    assert_eq!(
        (backend.full_count(), backend.pathspec_count()),
        (1, 1),
        "the warm-up full scan plus one pathspec scan"
    );
    assert_eq!(refreshed.status.map(|status| status.untracked), Some(1));

    let unknown = repo.join("src/other.txt");
    fs::write(&unknown, "x\n").expect("write other.txt");
    refresh_repo_status_with(&backend, &ctx, &repo, &config, Some(&[unknown]));
    assert_eq!(
        backend.full_count(),
        2,
        "a nested untracked file new to the cache takes a full scan"
    );
}

/// A refusal the cache decides by itself costs no pathspec scan first: no
/// entry, a path below an untracked directory git reports whole, and a file
/// added with `git add -N` anywhere in the repository.
#[test]
fn a_refusal_the_cache_decides_costs_no_pathspec_scan() {
    let (_tmp, repo) = create_temp_repo();
    let tracked = repo.join("a.txt");
    fs::write(&tracked, "one\n").expect("write a.txt");
    commit_all(&repo);
    let ctx = make_agent_context();
    let config = Config::default();
    let backend = CountingGitBackend::new();
    let scans = || (backend.full_count(), backend.pathspec_count());
    let refresh = |hint: Option<&[PathBuf]>| {
        refresh_repo_status_with(&backend, &ctx, &repo, &config, hint);
    };

    fs::write(&tracked, "two\n").expect("modify a.txt");
    refresh(Some(std::slice::from_ref(&tracked)));
    assert_eq!(scans(), (1, 0), "no cache entry");

    let nested = repo.join("fresh/f.txt");
    fs::create_dir_all(repo.join("fresh")).expect("fresh dir");
    fs::write(&nested, "x\n").expect("write fresh/f.txt");
    refresh(None);
    fs::write(&nested, "y\n").expect("rewrite fresh/f.txt");
    refresh(Some(&[nested]));
    assert_eq!(scans(), (3, 0), "a path below a directory reported whole");

    assert!(git_in(&repo, &["add", "-N", "fresh/f.txt"]));
    refresh(None);
    fs::write(&tracked, "three\n").expect("modify a.txt again");
    refresh(Some(&[tracked]));
    assert_eq!(scans(), (5, 0), "a file added with git add -N");
}

#[test]
fn incremental_and_full_scan_share_one_backend() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();
    let backend = CountingGitBackend::new();

    let index_path = repo.join(".git/index");
    let forced_hint = vec![index_path];

    // The incremental route is taken only over a cache entry.
    refresh_repo_status_with(&backend, &ctx, &repo, &config, None);
    refresh_repo_status_with(&backend, &ctx, &repo, &config, Some(&forced_hint));

    assert_eq!(
        backend.pathspec_paths(0),
        Some(vec![PathBuf::from(".git/index")]),
        "the incremental call site must share the caller's backend, or a \
         scan counter is blind to it"
    );
    assert_eq!(backend.full_count(), 1, "the warm-up scan");
}

#[test]
fn incremental_refresh_reuses_the_ignore_case_of_its_scan() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();
    let cached = FileStatus {
        unstaged: true,
        ..FileStatus::default()
    };
    let seeded = crate::git::RepositoryStatus {
        branch: "main".to_owned(),
        ahead: 0,
        behind: 0,
        ahead_capped: false,
        behind_capped: false,
        staged: 0,
        unstaged: 1,
        untracked: 0,
        conflicts: 0,
        state: RepositoryState::Dirty,
        stash_count: 0,
        detached: false,
        stale_error: false,
        rebase_progress: None,
    };
    ctx.cache.set_canonical(
        &repo,
        seeded,
        HashMap::from([(PathBuf::from("Readme.md"), cached)]),
    );
    let backend = FixedScanBackend {
        scan: crate::git::PathspecScan {
            files: HashMap::new(),
            ignore_case: true,
        },
    };

    let refreshed =
        try_incremental_update_with(&backend, &ctx, &repo, &config, &[repo.join("README.md")]);

    let status = refreshed.status.expect("incremental update applied");
    assert_eq!(
        status.unstaged, 0,
        "the scan's case rule must replace the differently-cased cached entry"
    );
}

#[test]
fn coalesced_multi_file_event_matches_a_full_scan() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();

    let first = repo.join("a.txt");
    let second = repo.join("b.txt");
    fs::write(&first, "one\n").expect("write a.txt");
    fs::write(&second, "two\n").expect("write b.txt");
    commit_all(&repo);

    handle_file_event(&ctx, &whole_repo_event(&repo), &config);
    assert_eq!(ctx.cache.get(&repo).expect("warm cache").unstaged, 0);

    fs::write(&first, "one changed\n").expect("modify a.txt");
    fs::write(&second, "two changed\n").expect("modify b.txt");

    let event = DebouncedEvent {
        event: FileEvent::Git {
            paths: GitPaths::Paths(vec![first, second]),
        },
        repo: repo.clone(),
    };
    handle_file_event(&ctx, &event, &config);
    let incremental = ctx.cache.get(&repo).expect("status after coalesced event");

    ctx.cache.invalidate(&repo);
    handle_file_event(&ctx, &whole_repo_event(&repo), &config);
    let full = ctx.cache.get(&repo).expect("status after full scan");

    assert_eq!(
        incremental.unstaged, 2,
        "both modified files must be counted"
    );
    assert_eq!(incremental, full, "coalesced event must match a full scan");
}

#[test]
fn attributes_event_reclassifies_unnamed_files() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();
    assert!(git_in(&repo, &["config", "core.autocrlf", "false"]));
    let committed = repo.join("win.txt");
    fs::write(&committed, "x\r\ny\r\n").expect("CRLF file");
    commit_all(&repo);
    // Not the time in the index, so git compares the contents again. The size
    // must stay: older gits call any other size modified without comparing.
    fs::File::options()
        .write(true)
        .open(&committed)
        .and_then(|file| file.set_modified(std::time::SystemTime::UNIX_EPOCH))
        .expect("backdate the file");
    handle_file_event(&ctx, &whole_repo_event(&repo), &config);
    assert_eq!(ctx.cache.get(&repo).expect("warm cache").unstaged, 0);
    let attributes = repo.join(".gitattributes");
    fs::write(&attributes, "*.txt text\n").expect("attributes");
    handle_file_event(
        &ctx,
        &DebouncedEvent {
            event: FileEvent::Git {
                paths: GitPaths::single(attributes),
            },
            repo: repo.clone(),
        },
        &config,
    );
    let refreshed = ctx.cache.get(&repo).expect("refreshed status");
    assert_eq!(refreshed.unstaged, 1);
    assert_eq!(refreshed.untracked, 1);
    ctx.cache.invalidate(&repo);
    handle_file_event(&ctx, &whole_repo_event(&repo), &config);
    assert_eq!(refreshed, ctx.cache.get(&repo).expect("full status"));
}

#[test]
/// `git status` keys renames under the destination; the source must be cleared.
fn renamed_source_path_is_dropped_from_the_cache() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();

    let source = repo.join("a.txt");
    fs::write(&source, "one\n").expect("write a.txt");
    commit_all(&repo);

    fs::write(&source, "one changed\n").expect("modify a.txt");
    let edit = DebouncedEvent {
        event: FileEvent::Git {
            paths: GitPaths::single(source.clone()),
        },
        repo: repo.clone(),
    };
    handle_file_event(&ctx, &edit, &config);
    assert_eq!(ctx.cache.get(&repo).expect("edit cached").unstaged, 1);

    let destination = repo.join("b.txt");
    let output = std::process::Command::new("git")
        .args(["mv", "a.txt", "b.txt"])
        .current_dir(&repo)
        .output()
        .expect("git mv");
    assert!(output.status.success(), "git mv failed");

    let rename = DebouncedEvent {
        event: FileEvent::Git {
            paths: GitPaths::Paths(vec![source, destination]),
        },
        repo: repo.clone(),
    };
    handle_file_event(&ctx, &rename, &config);
    let incremental = ctx.cache.get(&repo).expect("status after rename burst");

    ctx.cache.invalidate(&repo);
    handle_file_event(&ctx, &whole_repo_event(&repo), &config);
    let full = ctx.cache.get(&repo).expect("status after full scan");

    assert_eq!(
        incremental, full,
        "a rename burst must not leave the source path counted"
    );
}

#[test]
/// A scan of the recreated source alone sees a staged deletion, not the
/// rename it is half of; counting both would report two staged changes.
fn recreated_rename_source_is_not_counted_as_a_second_staged_change() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();
    assert!(git_in(&repo, &["config", "status.renames", "true"]));
    let source = repo.join("a.txt");
    fs::write(&source, "one\ntwo\nthree\n").expect("write a.txt");
    commit_all(&repo);
    assert!(git_in(&repo, &["mv", "a.txt", "b.txt"]));
    handle_file_event(&ctx, &whole_repo_event(&repo), &config);
    assert_eq!(ctx.cache.get(&repo).expect("warm cache").staged, 1);

    fs::write(&source, "new\n").expect("recreate a.txt");
    let limited =
        NativeGitBackend::get_pathspec_status(&repo, &["a.txt".into()], Duration::from_secs(10))
            .expect("pathspec scan");
    assert!(
        limited
            .files
            .get(Path::new("a.txt"))
            .is_some_and(|file| file.staged && file.untracked),
        "precondition: git limited to the source reports its deletion"
    );
    let edit = DebouncedEvent {
        event: FileEvent::Git {
            paths: GitPaths::single(source),
        },
        repo: repo.clone(),
    };
    handle_file_event(&ctx, &edit, &config);
    let refreshed = ctx.cache.get(&repo).expect("status after recreation");
    assert_eq!((refreshed.staged, refreshed.untracked), (1, 1));

    ctx.cache.invalidate(&repo);
    handle_file_event(&ctx, &whole_repo_event(&repo), &config);
    assert_eq!(refreshed, ctx.cache.get(&repo).expect("full status"));
}

#[test]
/// A staged rename elsewhere, or an edit to the renamed file itself, must not
/// cost every later edit a full scan.
fn edits_beside_a_staged_rename_stay_incremental() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    fs::write(repo.join("other.txt"), "o\n").expect("write other.txt");
    commit_all(&repo);
    assert!(git_in(&repo, &["mv", "a.txt", "b.txt"]));
    let backend = CountingGitBackend::new();
    refresh_repo_status_with(&backend, &ctx, &repo, &config, None);

    for name in ["other.txt", "b.txt"] {
        let path = repo.join(name);
        fs::write(&path, "edited\n").expect("edit");
        refresh_repo_status_with(&backend, &ctx, &repo, &config, Some(&[path]));
    }

    assert_eq!((backend.full_count(), backend.pathspec_count()), (1, 2));
    let refreshed = ctx.cache.get(&repo).expect("status");
    assert_eq!((refreshed.staged, refreshed.unstaged), (1, 2));
}

/// Warms the cache, edits `other.txt`, returns `(incremental, full)`.
fn incremental_and_full_after_other_edit(
    ctx: &AgentContext,
    repo: &Path,
    config: &Config,
) -> (RepositoryStatus, RepositoryStatus) {
    handle_file_event(ctx, &whole_repo_event(repo), config);
    assert!(ctx.cache.get(repo).is_some(), "warm cache");

    let other = repo.join("other.txt");
    fs::write(&other, "edit\n").expect("modify other.txt");
    let edit = DebouncedEvent {
        event: FileEvent::Git {
            paths: GitPaths::single(other),
        },
        repo: repo.to_path_buf(),
    };
    handle_file_event(ctx, &edit, config);
    let incremental = ctx.cache.get(repo).expect("status after edit");

    ctx.cache.invalidate(repo);
    handle_file_event(ctx, &whole_repo_event(repo), config);
    let full = ctx.cache.get(repo).expect("status after full scan");
    (incremental, full)
}

#[test]
fn incremental_refresh_matches_full_scan_during_merge_conflict() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();

    fs::write(repo.join("a"), "base\n").expect("write a");
    fs::write(repo.join("b"), "base\n").expect("write b");
    fs::write(repo.join("other.txt"), "o\n").expect("write other.txt");
    commit_all(&repo);
    assert!(git_in(&repo, &["checkout", "-qb", "side"]));
    fs::write(repo.join("a"), "side\n").expect("write a");
    fs::write(repo.join("b"), "side\n").expect("write b");
    assert!(git_in(&repo, &["commit", "-qam", "side"]));
    assert!(git_in(&repo, &["checkout", "-q", "-"]));
    fs::write(repo.join("a"), "main\n").expect("write a");
    fs::write(repo.join("b"), "main\n").expect("write b");
    assert!(git_in(&repo, &["commit", "-qam", "main"]));
    // The merge conflicts by design.
    let _conflicted = git_in(&repo, &["merge", "side"]);

    let (incremental, full) = incremental_and_full_after_other_edit(&ctx, &repo, &config);

    assert_eq!(
        incremental, full,
        "incremental refresh must match a full scan"
    );
    assert_eq!(
        (
            incremental.staged,
            incremental.unstaged,
            incremental.conflicts
        ),
        (0, 1, 2)
    );
}

#[test]
/// `git rm --cached` yields a staged delete and untracked record for one path.
fn incremental_refresh_keeps_staged_delete_with_untracked_same_path() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let config = Config::default();

    fs::write(repo.join("secret.env"), "s\n").expect("write secret.env");
    fs::write(repo.join("other.txt"), "o\n").expect("write other.txt");
    commit_all(&repo);
    assert!(git_in(&repo, &["rm", "-q", "--cached", "secret.env"]));

    let (incremental, full) = incremental_and_full_after_other_edit(&ctx, &repo, &config);

    assert_eq!(
        incremental, full,
        "incremental refresh must match a full scan"
    );
    assert_eq!(
        (
            incremental.staged,
            incremental.unstaged,
            incremental.untracked
        ),
        (1, 1, 1)
    );
}

#[test]
fn git_events_are_skipped_when_git_disabled() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let mut config = Config::default();
    config.ui.enabled_segments.retain(|name| name != "git");

    let head_path = repo.join(".git/HEAD");
    let event = DebouncedEvent {
        event: FileEvent::Git {
            paths: GitPaths::single(head_path),
        },
        repo,
    };

    handle_file_event(&ctx, &event, &config);
    assert!(
        ctx.cache.is_empty(),
        "cache should remain empty when git is disabled"
    );
}

#[test]
fn status_changed_detects_transitions() {
    use crate::git::RepositoryState;
    let clean = status(0, RepositoryState::Clean);
    let dirty = status(1, RepositoryState::Dirty);

    assert!(!status_changed(Some(&clean), Some(&clean)));
    assert!(!status_changed(None, None));

    assert!(status_changed(None, Some(&clean)));
    assert!(status_changed(Some(&clean), None));
    assert!(status_changed(Some(&clean), Some(&dirty)));
}

#[cfg(unix)]
#[test]
fn reconcile_full_scan_picks_up_untracked_changes() {
    let (_tmp, repo) = create_temp_repo();
    let mut ctx = make_agent_context();
    let rings = count_rings(&mut ctx);
    let config = Config::default();

    refresh_and_notify_if_changed(&ctx, &repo, &config, None);
    let baseline = ctx
        .cache
        .get(&repo)
        .expect("status cached after first scan");
    assert_eq!(baseline.untracked, 0, "fresh repo starts clean");

    fs::write(repo.join("dropped.txt"), "x").expect("write file");

    let before = rung(&rings);
    refresh_and_notify_if_changed(&ctx, &repo, &config, None);
    let after = rung(&rings);

    let updated = ctx.cache.get(&repo).expect("status cached");
    assert!(
        updated.untracked >= 1,
        "reconcile full scan should reflect the untracked file"
    );
    assert!(
        after > before,
        "reconcile should notify on the detected change"
    );
}
