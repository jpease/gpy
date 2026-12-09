use super::*;

/// Write a `GIT_SEQUENCE_EDITOR` that prepends two `break` lines, so an
/// interactive rebase stops twice. Advancing between breaks moves only
/// `rebase-merge/msgnum`; the first stop still writes `HEAD`.
#[cfg(unix)]
fn double_break_sequence_editor(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let script = dir.join("insert_two_breaks.sh");
    fs::write(
        &script,
        "#!/bin/sh\n{ echo break; echo break; cat \"$1\"; } > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"\n",
    )
    .expect("write sequence-editor script");
    let mut perms = fs::metadata(&script).expect("stat script").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script, perms).expect("chmod script executable");
    script
}

/// An interactive-rebase step advance (msgnum only, no `HEAD`) is significant.
/// Uses real `git rebase` so an incidental `HEAD` write can't satisfy it.
#[test]
#[cfg(unix)]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn rebase_msgnum_progress_is_metadata_only_and_refreshes_repository() {
    let temp = tempdir().expect("create temp dir");
    let repo = create_git_repo(temp.path(), "rebase_progress");
    let canonical_repo = fs::canonicalize(&repo).expect("canonicalize repo root");
    let editor = double_break_sequence_editor(temp.path());

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &repo)
        .expect("register client");

    arm_watch(&events, &[&canonical_repo]);

    let rebase_start_status = git_command(&repo)
        .args(["rebase", "-i", "--root"])
        .env("GIT_SEQUENCE_EDITOR", &editor)
        .status()
        .expect("start interactive rebase, paused at the first break");
    assert!(
        rebase_start_status.success(),
        "rebase -i --root should stop cleanly at the first break"
    );

    // Setup wake: the initial detached checkout writes HEAD.
    assert!(
        wait_for_repo(&events, &canonical_repo, Duration::from_secs(20)),
        "setup: starting the rebase must refresh the repository"
    );
    events.lock().unwrap().clear();

    let head_before = fs::read_to_string(repo.join(".git").join("HEAD")).expect("read HEAD");

    // Under test: advances `rebase-merge/msgnum` only.
    git(&repo, &["rebase", "--continue"]);

    let head_after = fs::read_to_string(repo.join(".git").join("HEAD")).expect("read HEAD");
    assert_eq!(
        head_before, head_after,
        "self-check: the continue step must be metadata-only, or this test proves nothing"
    );

    assert!(
        wait_for_repo(&events, &canonical_repo, Duration::from_secs(20)),
        "a metadata-only rebase-merge/msgnum advance must refresh the repository"
    );
}

/// Creating `rebase-apply/applying` and removing `rebase-apply` each refresh
/// the repo on their own.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn rebase_operation_state_transitions_refresh_repository() {
    let temp = tempdir().expect("create temp dir");
    let repo = create_git_repo(temp.path(), "rebase_state");
    let canonical_repo = fs::canonicalize(&repo).expect("canonicalize repo root");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &repo)
        .expect("register client");

    arm_watch(&events, &[&canonical_repo]);

    let rebase_apply = repo.join(".git").join("rebase-apply");
    fs::create_dir_all(&rebase_apply).expect("create rebase-apply dir");
    fs::write(rebase_apply.join("applying"), "").expect("write applying marker");

    assert!(
        wait_for_repo(&events, &canonical_repo, Duration::from_secs(20)),
        "creating rebase-apply/applying must refresh the repository (Applying state)"
    );
    events.lock().unwrap().clear();

    fs::remove_dir_all(&rebase_apply).expect("remove rebase-apply dir");

    assert!(
        wait_for_repo(&events, &canonical_repo, Duration::from_secs(20)),
        "removing rebase-apply must refresh the repository (state clears)"
    );
}

/// High-churn `rebase-merge/patch` writes must not refresh; only
/// `msgnum`/`end` are read.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn rebase_high_churn_file_wakes_zero_times() {
    let temp = tempdir().expect("create temp dir");
    let repo = create_git_repo(temp.path(), "rebase_churn");
    let canonical_repo = fs::canonicalize(&repo).expect("canonicalize repo root");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &repo)
        .expect("register client");

    arm_watch(&events, &[&canonical_repo]);

    let rebase_merge = repo.join(".git").join("rebase-merge");
    fs::create_dir_all(&rebase_merge).expect("create rebase-merge dir");
    assert!(
        wait_for_repo(&events, &canonical_repo, Duration::from_secs(20)),
        "setup: creating rebase-merge must refresh the repository"
    );
    events.lock().unwrap().clear();

    fs::write(rebase_merge.join("patch"), "diff --git a/f b/f\n").expect("write patch");

    assert!(
        !wait_for_repo(&events, &canonical_repo, Duration::from_secs(8)),
        "a rebase-merge/patch write is high-churn and must not refresh the repository"
    );
    assert_eq!(
        wake_count(&events, &canonical_repo),
        0,
        "a rebase-merge/patch write must cost zero capture rounds"
    );

    // Positive control: `msgnum` does refresh.
    fs::write(rebase_merge.join("msgnum"), "1\n").expect("write msgnum");
    assert!(
        wait_for_repo(&events, &canonical_repo, Duration::from_secs(20)),
        "control: a rebase-merge/msgnum write must still refresh the repository"
    );
}

/// A rebase in a registered submodule refreshes the submodule and the
/// registered superproject (whose status renders the gitlink).
#[test]
#[cfg(unix)]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn submodule_rebase_msgnum_progress_refreshes_both_registered_parent_and_child() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_submodule_fixture(temp.path(), "sm_rebase");
    let editor = double_break_sequence_editor(temp.path());
    let submodule_gitdir = fixture.super_root.join(".git").join("modules").join("sub");
    // A registered unrelated repo must never wake.
    let unrelated_root = fs::canonicalize(create_git_repo(temp.path(), "sm_rebase_unrelated"))
        .expect("canonicalize unrelated root");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &fixture.super_root)
        .expect("register superproject client");
    watcher
        .attach_client(std::process::id() + 1, &fixture.sub_root)
        .expect("register submodule client");
    watcher
        .attach_client(std::process::id() + 2, &unrelated_root)
        .expect("register unrelated client");

    arm_watch(
        &events,
        &[&fixture.super_root, &fixture.sub_root, &unrelated_root],
    );

    let rebase_start_status = git_command(&fixture.sub_dir)
        .args(["rebase", "-i", "--root"])
        .env("GIT_SEQUENCE_EDITOR", &editor)
        .status()
        .expect("start interactive rebase inside the submodule, paused at the first break");
    assert!(
        rebase_start_status.success(),
        "rebase -i --root should stop cleanly at the first break"
    );

    assert!(
        wait_for_repo(&events, &fixture.sub_root, Duration::from_secs(20)),
        "setup: starting the rebase must refresh the submodule"
    );
    assert!(
        wait_for_repo(&events, &fixture.super_root, Duration::from_secs(20)),
        "setup: starting the rebase must also refresh the registered superproject"
    );
    events.lock().unwrap().clear();

    let head_before = fs::read_to_string(submodule_gitdir.join("HEAD")).expect("read HEAD");

    git(&fixture.sub_dir, &["rebase", "--continue"]);

    let head_after = fs::read_to_string(submodule_gitdir.join("HEAD")).expect("read HEAD");
    assert_eq!(
        head_before, head_after,
        "self-check: the continue step must be metadata-only, or this test proves nothing"
    );

    assert!(
        wait_for_repo(&events, &fixture.sub_root, Duration::from_secs(20)),
        "a metadata-only submodule rebase advance must refresh the submodule itself"
    );
    assert!(
        wait_for_repo(&events, &fixture.super_root, Duration::from_secs(20)),
        "a metadata-only submodule rebase advance must also refresh the registered superproject, \
whose gitlink is about to move"
    );
    assert_eq!(
        wake_count(&events, &unrelated_root),
        0,
        "a submodule rebase must wake the submodule and its registered superproject and nothing else"
    );
}
