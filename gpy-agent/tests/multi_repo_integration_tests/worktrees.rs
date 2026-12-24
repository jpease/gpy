use super::*;

/// A remote-tracking ref rewritten via the main checkout refreshes the linked
/// worktree, whose ahead/behind reads that ref.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn common_remote_ref_change_outside_worktree_refreshes_linked_worktree() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_remote", &["wtbranch"]);
    let linked = fixture
        .linked
        .first()
        .expect("fixture has a linked worktree")
        .clone();

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &linked)
        .expect("register worktree client");

    arm_watch(&events, &[&linked]);

    fs::write(
        fixture.common.join("refs/remotes/origin/main"),
        format!("{}\n", fixture.advanced_sha),
    )
    .expect("advance remote-tracking ref");

    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "a common-dir remote-ref change must refresh the linked worktree"
    );
}

/// Reftable's atomically replaced manifest must reach a linked-only subscriber.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn common_reftable_ref_change_refreshes_linked_worktree() {
    let temp = tempdir().expect("create temp dir");
    let base = fs::canonicalize(temp.path()).unwrap();
    let main = base.join("main");
    fs::create_dir_all(&main).unwrap();
    let initialized = git_helpers::git_output(
        &main,
        &["init", "-q", "-b", "main", "--ref-format=reftable"],
    );
    if !initialized.status.success() {
        let stderr = String::from_utf8_lossy(&initialized.stderr);
        assert!(
            stderr.contains("unknown option") || stderr.contains("unknown ref storage format"),
            "reftable init failed unexpectedly: {stderr}"
        );
        eprintln!("SKIP: installed Git does not support reftable: {stderr}");
        return;
    }
    git(&main, &["config", "core.fsmonitor", "false"]);
    git(&main, &["commit", "--allow-empty", "-qm", "seed"]);
    let seed = rev_parse(&main, "HEAD");
    git(&main, &["update-ref", "refs/remotes/origin/main", &seed]);
    git(&main, &["commit", "--allow-empty", "-qm", "advance"]);
    let advanced = rev_parse(&main, "HEAD");
    let linked = base.join("linked");
    git(
        &main,
        &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
    );
    git(&linked, &["config", "branch.linked.remote", "."]);
    git(
        &linked,
        &["config", "branch.linked.merge", "refs/remotes/origin/main"],
    );
    assert!(main.join(".git/reftable/tables.list").is_file());

    let (watcher, events) = recording_watcher();
    let linked_pid = std::process::id();
    watcher.attach_client(linked_pid, &linked).unwrap();
    arm_watch(&events, &[&linked]);
    git(
        &main,
        &["update-ref", "refs/remotes/origin/main", &advanced],
    );
    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "shared reftable transaction must refresh a linked-only subscriber"
    );

    watcher.attach_client(linked_pid + 1, &main).unwrap();
    arm_watch(&events, &[&linked, &main]);
    git(&main, &["update-ref", "refs/remotes/origin/main", &seed]);
    assert!(wait_for_repo(&events, &linked, Duration::from_secs(20)));
    assert!(wait_for_repo(&events, &main, Duration::from_secs(20)));
    watcher.unregister_client(linked_pid + 1);
    arm_watch(&events, &[&linked]);
    git(
        &main,
        &["update-ref", "refs/remotes/origin/main", &advanced],
    );
    assert!(wait_for_repo(&events, &linked, Duration::from_secs(20)));
    assert_eq!(wake_count(&events, &main), 0);
}

/// An upstream config change in the main checkout refreshes the linked worktree.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn common_config_upstream_change_outside_worktree_refreshes_linked_worktree() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_config", &["cfgbranch"]);
    let linked = fixture
        .linked
        .first()
        .expect("fixture has a linked worktree")
        .clone();

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &linked)
        .expect("register worktree client");

    arm_watch(&events, &[&linked]);

    // From the main checkout: rewrites the shared `<common>/config`.
    git(
        &fixture.main,
        &["config", "branch.cfgbranch.remote", "origin"],
    );

    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "a common-dir upstream config change must refresh the linked worktree"
    );
}

/// An editor replacement of the shared exclude file refreshes linked status.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn common_exclude_change_refreshes_linked_worktree() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_exclude", &["excluded"]);
    let linked = fixture.linked.first().expect("one linked worktree");
    let info = fixture.common.join("info");
    fs::create_dir_all(&info).unwrap();
    fs::write(linked.join("u.tmp"), "untracked").unwrap();
    assert_eq!(
        git_stdout(linked, &["status", "--porcelain", "--", "u.tmp"]),
        "?? u.tmp\n"
    );
    let (watcher, events) = recording_watcher();
    let pid = std::process::id();
    watcher.attach_client(pid, linked).unwrap();
    arm_watch(&events, &[linked]);
    fs::write(info.join("exclude.new"), "*.tmp\n").unwrap();
    fs::rename(info.join("exclude.new"), info.join("exclude")).unwrap();
    assert!(
        wait_for_repo(&events, linked, Duration::from_secs(20)),
        "shared info/exclude replacement must refresh linked-only status"
    );
    assert_eq!(
        git_stdout(linked, &["status", "--porcelain", "--", "u.tmp"]),
        ""
    );

    let main = fs::canonicalize(&fixture.main).unwrap();
    watcher.attach_client(pid + 1, &main).unwrap();
    arm_watch(&events, &[linked, &main]);
    fs::write(info.join("exclude"), "").unwrap();
    assert!(wait_for_repo(&events, linked, Duration::from_secs(20)));
    assert!(wait_for_repo(&events, &main, Duration::from_secs(20)));
    thread::sleep(ABSENCE_WINDOW);
    assert_eq!(wake_count(&events, linked), 1);
    assert_eq!(wake_count(&events, &main), 1);
}

/// Bare common directories have no `.git` component to aid classification.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn bare_common_exclude_change_refreshes_linked_worktree() {
    let temp = tempdir().unwrap();
    let fixture = create_worktree_fixture(temp.path(), "source", &[]);
    let bare = temp.path().join("bare.git");
    git(
        temp.path(),
        &[
            "clone",
            "--bare",
            fixture.main.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    let linked_dir = temp.path().join("linked");
    git(
        &bare,
        &["worktree", "add", linked_dir.to_str().unwrap(), "main"],
    );
    let linked = fs::canonicalize(linked_dir).unwrap();
    let info = bare.join("info");
    fs::create_dir_all(&info).unwrap();
    let (watcher, events) = recording_watcher();
    watcher.attach_client(std::process::id(), &linked).unwrap();
    arm_watch(&events, &[&linked]);
    fs::write(info.join("exclude"), "*.tmp\n").unwrap();
    assert!(wait_for_repo(&events, &linked, Duration::from_secs(20)));
}

/// A main-checkout `index` write is per-checkout state and must wake zero
/// linked worktrees. Counted, not rendered: a spurious refresh looks identical
/// but costs a capture round.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn main_checkout_index_write_wakes_zero_linked_worktrees() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_index", &["idxbranch"]);
    let linked = fixture
        .linked
        .first()
        .expect("fixture has a linked worktree")
        .clone();

    let canonical_main = fs::canonicalize(&fixture.main).expect("canonicalize main checkout");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &linked)
        .expect("register worktree client");

    arm_watch(&events, &[&linked]);

    create_and_stage_file(&fixture.main, "staged.txt", "staged");

    // Well past debounce, poll interval, and native->poll fallback.
    assert!(
        !wait_for_repo(&events, &linked, Duration::from_secs(8)),
        "a main-checkout index write must not wake the linked worktree"
    );
    assert_eq!(
        wake_count(&events, &linked),
        0,
        "a main-checkout index write must cost zero capture rounds in the linked worktree"
    );
    // No shell is registered at `<main>`, so any wake there is wasted work.
    assert_eq!(
        wake_count(&events, &canonical_main),
        0,
        "a main-checkout index write must not wake the UNREGISTERED main checkout either"
    );

    // Positive control: shared changes still arrive, so the zero above is real.
    fs::write(
        fixture.common.join("refs/remotes/origin/main"),
        format!("{}\n", fixture.advanced_sha),
    )
    .expect("advance remote-tracking ref");
    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "control: a shared remote-ref change must still refresh the linked worktree"
    );
}

/// A per-worktree `HEAD` under the common dir reaches its own worktree only.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn per_worktree_head_write_wakes_zero_sibling_worktrees() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_sib", &["sibone", "sibtwo"]);
    let (first, second) = (
        fixture
            .linked
            .first()
            .expect("fixture has a first linked worktree")
            .clone(),
        fixture
            .linked
            .get(1)
            .expect("fixture has a second linked worktree")
            .clone(),
    );

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &first)
        .expect("register first worktree");
    watcher
        .attach_client(std::process::id() + 1, &second)
        .expect("register second worktree");

    arm_watch(&events, &[&first, &second]);

    // Detach in place: rewriting the same ref is byte-identical and invisible
    // to the poll backend.
    let admin_dir = fixture.common.join("worktrees").join("wt_sib_sibone");
    assert!(
        admin_dir.is_dir(),
        "expected per-worktree admin dir at {}",
        admin_dir.display()
    );
    let detached_head = format!("{}\n", rev_parse(&first, "HEAD"));
    fs::write(admin_dir.join("HEAD"), detached_head).expect("rewrite worktree HEAD");

    assert!(
        wait_for_repo(&events, &first, Duration::from_secs(20)),
        "a per-worktree HEAD write must refresh its own worktree"
    );
    assert_eq!(
        wake_count(&events, &second),
        0,
        "a per-worktree HEAD write must not fan out to a sibling worktree"
    );
}

/// The shared common-dir watch is refcounted: dropping one worktree keeps the
/// other receiving shared events.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn common_dir_watch_survives_until_last_dependent_worktree_unregisters() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_rc", &["rcone", "rctwo"]);
    let (first, second) = (
        fixture
            .linked
            .first()
            .expect("fixture has a first linked worktree")
            .clone(),
        fixture
            .linked
            .get(1)
            .expect("fixture has a second linked worktree")
            .clone(),
    );

    let (watcher, events) = recording_watcher();
    let first_pid = std::process::id();
    let second_pid = first_pid + 1;
    watcher
        .attach_client(first_pid, &first)
        .expect("register first worktree");
    watcher
        .attach_client(second_pid, &second)
        .expect("register second worktree");

    watcher.unregister_client(first_pid);

    arm_watch(&events, &[&second]);

    fs::write(
        fixture.common.join("refs/remotes/origin/main"),
        format!("{}\n", fixture.advanced_sha),
    )
    .expect("advance remote-tracking ref");

    assert!(
        wait_for_repo(&events, &second, Duration::from_secs(20)),
        "the remaining dependent worktree must still receive shared metadata events"
    );
    arm_watch(&events, &[&second]);
    fs::write(fixture.common.join("info/exclude"), "*.tmp\n").unwrap();
    assert!(
        wait_for_repo(&events, &second, Duration::from_secs(20)),
        "the surviving worktree must retain its shared info watch"
    );
    assert_eq!(
        wake_count(&events, &first),
        0,
        "the unregistered worktree must receive nothing"
    );
}

/// A registered main checkout's recursive watch covers `<common>`, so the
/// worktree arms nothing extra; unregistering main must not drop its coverage.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn linked_worktree_keeps_common_coverage_after_main_checkout_unregisters() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_cover", &["covbranch"]);
    let linked = fixture
        .linked
        .first()
        .expect("fixture has a linked worktree")
        .clone();

    let (watcher, events) = recording_watcher();
    let main_pid = std::process::id();
    let linked_pid = main_pid + 1;
    watcher
        .attach_client(main_pid, &fixture.main)
        .expect("register main checkout");
    watcher
        .attach_client(linked_pid, &linked)
        .expect("register worktree client");

    watcher.unregister_client(main_pid);

    arm_watch(&events, &[&linked]);

    fs::write(
        fixture.common.join("refs/remotes/origin/main"),
        format!("{}\n", fixture.advanced_sha),
    )
    .expect("advance remote-tracking ref");

    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "the linked worktree must keep receiving shared metadata after the covering watch is dropped"
    );
}

/// Worktree registered before its main checkout: unregistering main must keep
/// the overlapping admin-dir watch (inotify, poll).
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn linked_worktree_registered_first_keeps_admin_events_after_main_unregisters() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_first", &["firstbranch"]);
    let linked = fixture
        .linked
        .first()
        .expect("fixture has a linked worktree")
        .clone();
    git(&fixture.main, &["branch", "other"]);

    let (watcher, events) = recording_watcher();
    let linked_pid = std::process::id();
    let main_pid = linked_pid + 1;
    watcher
        .attach_client(linked_pid, &linked)
        .expect("register worktree client");
    watcher
        .attach_client(main_pid, &fixture.main)
        .expect("register main checkout");
    let canonical_main = fs::canonicalize(&fixture.main).expect("canonicalize main checkout");
    arm_watch(&events, &[&linked, &canonical_main]);
    watcher.unregister_client(main_pid);
    arm_watch(&events, &[&linked]);

    // Writes `<main>/.git/worktrees/<name>/HEAD`.
    git(&linked, &["symbolic-ref", "HEAD", "refs/heads/other"]);

    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "the linked worktree must keep its admin-dir watch after the main checkout \
         unregisters, got: {:?}",
        events.lock().unwrap()
    );
}

/// `watch_worktree = false`: worktree arms `<common>` shallow, main arms it
/// recursively. Unregistering main must keep the shallow watch (`FSEvents`
/// removes every stream entry equal to the path).
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn gitdir_only_main_unregister_keeps_worktree_common_config_fanout() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_gitdir", &["gdbranch"]);
    let linked = fixture
        .linked
        .first()
        .expect("fixture has a linked worktree")
        .clone();

    let (watcher, events) = recording_watcher();
    watcher.set_watch_worktree(false);
    let linked_pid = std::process::id();
    let main_pid = linked_pid + 1;
    watcher
        .attach_client(linked_pid, &linked)
        .expect("register worktree client");
    arm_watch_by_config(&events, &fixture.main, &linked);

    git(
        &fixture.main,
        &["config", "branch.gdbranch.remote", "origin"],
    );
    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "control: a common config write must reach the worktree before the main checkout \
         registers"
    );

    watcher
        .attach_client(main_pid, &fixture.main)
        .expect("register main checkout");
    let canonical_main = fs::canonicalize(&fixture.main).expect("canonicalize main checkout");
    arm_watch_by_config(&events, &fixture.main, &canonical_main);
    watcher.unregister_client(main_pid);
    // Releasing main's watch rebuilds the FSEvents stream.
    arm_watch_by_config(&events, &fixture.main, &linked);

    // Writes `<common>/config`.
    git(
        &fixture.main,
        &["config", "branch.gdbranch.merge", "refs/heads/gdbranch"],
    );

    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "a common config write must still reach the worktree after the main checkout \
         registers and unregisters, got: {:?}",
        events.lock().unwrap()
    );
}

/// A commit inside the worktree writes shared `<common>/refs/heads/<branch>`,
/// attributed to the unregistered main checkout: must not wake it.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn worktree_commit_wakes_only_the_linked_worktree() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_commit", &["cmtbranch"]);
    let linked = fixture
        .linked
        .first()
        .expect("fixture has a linked worktree")
        .clone();
    let canonical_main = fs::canonicalize(&fixture.main).expect("canonicalize main checkout");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &linked)
        .expect("register worktree client");

    arm_watch(&events, &[&linked]);

    fs::write(linked.join("wt.txt"), b"worktree file").expect("write worktree file");
    git(&linked, &["add", "wt.txt"]);
    git_commit(&linked, "Worktree commit");

    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "a commit in the linked worktree must refresh the linked worktree"
    );
    thread::sleep(ABSENCE_WINDOW);
    assert_eq!(
        wake_count(&events, &canonical_main),
        0,
        "a commit in the linked worktree must not wake the unregistered main checkout"
    );
}

/// When the main checkout is registered, its own gitdir writes still wake it.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn registered_main_checkout_still_wakes_on_its_own_gitdir_write() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_both", &["bothbranch"]);
    let linked = fixture
        .linked
        .first()
        .expect("fixture has a linked worktree")
        .clone();
    let canonical_main = fs::canonicalize(&fixture.main).expect("canonicalize main checkout");

    let (watcher, events) = recording_watcher();
    let main_pid = std::process::id();
    watcher
        .attach_client(main_pid, &fixture.main)
        .expect("register main checkout");
    watcher
        .attach_client(main_pid + 1, &linked)
        .expect("register worktree client");

    arm_watch(&events, &[&canonical_main, &linked]);

    // Direct write: `git add` would also touch the worktree and wake main
    // regardless of `.git` handling.
    fs::write(fixture.common.join("index"), b"gpy test index write").expect("rewrite index");

    assert!(
        wait_for_repo(&events, &canonical_main, Duration::from_secs(20)),
        "a registered main checkout must still wake on its own index write"
    );
    assert_eq!(
        wake_count(&events, &linked),
        0,
        "index is per-checkout state and must never fan out to the linked worktree"
    );
}

/// Linked worktree of a bare repo: the common dir has no `.git` component, so
/// events reach `process_event`'s third arm, not `classify_event`.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn bare_superproject_common_dir_fans_out_without_waking_the_bare_repo() {
    let temp = tempdir().expect("create temp dir");
    let root = temp.path();

    let bare = root.join("bare_super.git");
    git_bare(&bare);
    git(&bare, &["config", "core.fsmonitor", "false"]);

    let seed = root.join("seed");
    git(
        root,
        &["clone", bare.to_str().unwrap(), seed.to_str().unwrap()],
    );
    git(&seed, &["config", "core.fsmonitor", "false"]);
    fs::write(seed.join("a.txt"), b"a").expect("write a.txt");
    git(&seed, &["add", "a.txt"]);
    git_commit(&seed, "Seed");
    git(&seed, &["push", "origin", "HEAD:refs/heads/main"]);
    let seed_sha = rev_parse(&seed, "HEAD");

    let canonical_bare = fs::canonicalize(&bare).expect("canonicalize bare repo");
    git(
        &bare,
        &["update-ref", "refs/remotes/origin/main", &seed_sha],
    );

    let wt = root.join("bare_wt");
    git(&bare, &["worktree", "add", wt.to_str().unwrap(), "main"]);
    git(&wt, &["config", "core.fsmonitor", "false"]);
    let canonical_wt = fs::canonicalize(&wt).expect("canonicalize worktree");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &canonical_wt)
        .expect("register worktree client");
    arm_watch(&events, &[&canonical_wt]);

    // Per-checkout state in the unregistered bare repo: must wake nobody.
    fs::write(canonical_bare.join("ORIG_HEAD"), format!("{seed_sha}\n")).expect("write ORIG_HEAD");
    thread::sleep(ABSENCE_WINDOW);
    assert_eq!(
        wake_count(&events, &canonical_bare),
        0,
        "per-checkout state in a bare common dir must not wake the unregistered bare repo"
    );

    // Control: shared state still reaches the worktree.
    fs::write(
        canonical_bare.join("refs/remotes/origin/main"),
        format!("{seed_sha}\n"),
    )
    .expect("advance remote-tracking ref");
    assert!(
        wait_for_repo(&events, &canonical_wt, Duration::from_secs(20)),
        "control: shared metadata in a bare common dir must refresh the linked worktree"
    );
}
