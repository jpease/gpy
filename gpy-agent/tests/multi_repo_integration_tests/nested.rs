use super::*;

/// Unregistering the outer repo keeps the nested repo's OS watches.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn nested_repo_keeps_events_after_outer_unregisters() {
    let temp = tempdir().expect("create temp dir");
    let (outer, inner) = nested_repos(temp.path());

    let (watcher, events) = recording_watcher();
    let outer_pid = std::process::id();
    let inner_pid = outer_pid + 1;
    watcher
        .attach_client(outer_pid, &outer)
        .expect("register outer");
    watcher
        .attach_client(inner_pid, &inner)
        .expect("register inner");
    arm_watch(&events, &[&outer, &inner]);
    watcher.unregister_client(outer_pid);
    arm_watch(&events, &[&inner]);

    fs::write(inner.join("README.md"), b"changed content here\n").expect("edit inner file");

    assert!(
        wait_for_repo(&events, &inner, Duration::from_secs(20)),
        "the nested repository must keep receiving events after the outer one unregisters, \
         got: {:?}",
        events.lock().unwrap()
    );
}

/// Unregistering the nested repo keeps the outer repo's shared descriptors (inotify).
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn nested_repo_outer_keeps_inner_subtree_after_inner_unregisters() {
    let temp = tempdir().expect("create temp dir");
    let (outer, inner) = nested_repos(temp.path());

    let (watcher, events) = recording_watcher();
    let outer_pid = std::process::id();
    let inner_pid = outer_pid + 1;
    watcher
        .attach_client(outer_pid, &outer)
        .expect("register outer");
    watcher
        .attach_client(inner_pid, &inner)
        .expect("register inner");
    arm_watch(&events, &[&outer, &inner]);
    watcher.unregister_client(inner_pid);
    arm_watch(&events, &[&outer]);

    fs::write(inner.join("newfile.txt"), b"x\n").expect("create file in inner subtree");

    assert!(
        wait_for_repo(&events, &outer, Duration::from_secs(20)),
        "the outer repository must keep its watch on the nested subtree after the nested \
         repository unregisters, got: {:?}",
        events.lock().unwrap()
    );
}

/// A ref-only submodule checkout refreshes the superproject even with no shell
/// registered in the submodule; no existing attribution route covers it.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn ref_only_submodule_checkout_refreshes_unregistered_parent() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_submodule_fixture(temp.path(), "sm_parent_only");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &fixture.super_root)
        .expect("register superproject client");

    arm_watch(&events, &[&fixture.super_root]);

    // Rewrites `<super>/.git/modules/sub/HEAD` only; no working-tree file.
    git(&fixture.sub_dir, &["checkout", &fixture.identical_tree_sha]);

    assert!(
        wait_for_repo(&events, &fixture.super_root, Duration::from_secs(20)),
        "a ref-only submodule checkout must refresh the superproject whose gitlink moved"
    );
}

/// Linked superprojects own a separate modules tree under their resolved admin dir.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn ref_only_submodule_checkout_refreshes_linked_parent_only() {
    let temp = tempdir().unwrap();
    let fixture = create_submodule_fixture(temp.path(), "sm_linked");
    let linked_dir = temp.path().join("linked");
    git(
        &fixture.super_root,
        &[
            "worktree",
            "add",
            "-b",
            "linked",
            linked_dir.to_str().unwrap(),
        ],
    );
    git(
        &linked_dir,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
        ],
    );
    let linked = fs::canonicalize(linked_dir).unwrap();
    let sub = linked.join("sub");
    let admin = PathBuf::from(git_stdout(&linked, &["rev-parse", "--absolute-git-dir"]).trim());
    let sub_admin = PathBuf::from(git_stdout(&sub, &["rev-parse", "--absolute-git-dir"]).trim());
    assert_eq!(sub_admin, admin.join("modules/sub"));
    assert_eq!(
        rev_parse(&sub, "HEAD^{tree}"),
        rev_parse(&sub, &format!("{}^{{tree}}", fixture.identical_tree_sha))
    );
    assert_eq!(
        git_stdout(&linked, &["status", "--porcelain", "--", "sub"]),
        ""
    );

    let (watcher, events) = recording_watcher();
    watcher.attach_client(std::process::id(), &linked).unwrap();
    watcher
        .attach_client(std::process::id() + 1, &fixture.super_root)
        .unwrap();
    arm_watch(&events, &[&linked, &fixture.super_root]);
    git(&sub, &["checkout", &fixture.identical_tree_sha]);
    assert_eq!(
        git_stdout(&linked, &["status", "--porcelain", "--", "sub"]),
        " M sub\n"
    );
    assert!(wait_for_repo(&events, &linked, Duration::from_secs(20)));
    thread::sleep(ABSENCE_WINDOW);
    assert_eq!(wake_count(&events, &fixture.super_root), 0);
    assert_eq!(wake_count(&events, &sub), 0);

    arm_watch(&events, &[&linked, &fixture.super_root]);
    fs::write(sub_admin.join("description"), "unrelated metadata\n").unwrap();
    assert!(!wait_for_repo(&events, &linked, ABSENCE_WINDOW));
    assert_eq!(wake_count(&events, &fixture.super_root), 0);
}

/// `git status` of the gitlink `sub` in `parent`. Untracked files in the
/// submodule (the arm probes) are left out. Without `--no-optional-locks` the
/// status would rewrite the parent's index, which refreshes the parent
/// whether or not the submodule edit reached it.
fn gitlink_status(parent: &Path) -> String {
    git_stdout(
        parent,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--ignore-submodules=untracked",
            "--",
            "sub",
        ],
    )
}

/// Wait until a working-tree write in `child` does (`expected`) or does not
/// refresh `parent` as well. The watcher asks git about the two in the
/// background and exposes no "answered" signal, so a probe write is the proof.
fn wait_for_fanout(events: &RepoEvents, child: &Path, parent: &Path, expected: bool) {
    let mut generation = 0_u32;
    let settled = wait_until(Duration::from_secs(20), Duration::from_millis(25), || {
        events.lock().unwrap().clear();
        generation = generation.saturating_add(1);
        fs::write(child.join(ARM_PROBE), generation.to_string()).expect("write probe");
        let delivered = wait_until(Duration::from_secs(2), Duration::from_millis(25), || {
            events.lock().unwrap().contains(&probe_marker(child))
        });
        if !delivered {
            return false;
        }
        // Both events leave the debouncer in one flush; allow for dispatch.
        thread::sleep(Duration::from_millis(250));
        let seen = events.lock().unwrap();
        (seen.contains(&probe_marker(parent)) || seen.iter().any(|repo| repo == parent)) == expected
    });
    assert!(
        settled,
        "a write in {} must{} refresh {}",
        child.display(),
        if expected { "" } else { " not" },
        parent.display()
    );
}

/// A shell in the submodule must not hide its working-tree edits from the
/// superproject: with both registered, an edit that touches no index or ref
/// refreshes both, for an ordinary file and for a tracked language marker.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn submodule_worktree_edit_refreshes_both_registered_roots() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_submodule_fixture(temp.path(), "sm_edits");
    fs::write(fixture.sub_root.join(".python-version"), "3.12\n").expect("write marker");
    git(&fixture.sub_root, &["add", ".python-version"]);
    git_commit(&fixture.sub_root, "Track marker");
    git(&fixture.super_root, &["add", "sub"]);
    git_commit(&fixture.super_root, "Update gitlink");

    let (watcher, events) = recording_watcher();
    let pid = std::process::id();
    watcher
        .attach_client(pid, &fixture.super_root)
        .expect("register superproject client");
    watcher
        .attach_client(pid + 1, &fixture.sub_root)
        .expect("register submodule client");
    let both = [&fixture.super_root, &fixture.sub_root];
    wait_for_fanout(&events, &fixture.sub_root, &fixture.super_root, true);
    assert_eq!(gitlink_status(&fixture.super_root), "");

    for file in ["README.md", ".python-version"] {
        let path = fixture.sub_root.join(file);
        let original = fs::read(&path).expect("read tracked file");

        arm_watch(&events, &both);
        fs::write(&path, "edited\n").expect("edit tracked file");
        assert_eq!(gitlink_status(&fixture.super_root), " M sub\n");
        assert!(
            wait_for_repo(&events, &fixture.sub_root, Duration::from_secs(20)),
            "a {file} edit must refresh the submodule"
        );
        assert!(
            wait_for_repo(&events, &fixture.super_root, Duration::from_secs(20)),
            "a {file} edit must refresh the superproject whose gitlink is now dirty"
        );

        // Written back, not `git restore`d: that rewrites the submodule's
        // index, which already refreshes the superproject.
        arm_watch(&events, &both);
        fs::write(&path, original).expect("restore tracked file");
        assert_eq!(gitlink_status(&fixture.super_root), "");
        assert!(
            wait_for_repo(&events, &fixture.super_root, Duration::from_secs(20)),
            "restoring {file} must refresh the superproject whose gitlink is clean again"
        );
    }
}

/// The relation follows the superproject's index, and ends with its watch.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn submodule_fanout_follows_the_gitlink_and_the_parent_registration() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_submodule_fixture(temp.path(), "sm_relation");
    let (watcher, events) = recording_watcher();
    let pid = std::process::id();
    watcher
        .attach_client(pid, &fixture.super_root)
        .expect("register superproject client");
    watcher
        .attach_client(pid + 1, &fixture.sub_root)
        .expect("register submodule client");
    let both = [&fixture.super_root, &fixture.sub_root];
    let readme = fixture.sub_root.join("README.md");
    let edit_wakes_only_the_submodule = |content: &str| {
        fs::write(&readme, content).expect("edit tracked file");
        assert!(
            wait_for_repo(&events, &fixture.sub_root, Duration::from_secs(20)),
            "control: the edit must refresh the submodule itself"
        );
        thread::sleep(ABSENCE_WINDOW);
        wake_count(&events, &fixture.super_root) == 0
    };

    // No gitlink: the directory is now a repository that merely lies inside.
    git(&fixture.super_root, &["rm", "-q", "--cached", "sub"]);
    wait_for_fanout(&events, &fixture.sub_root, &fixture.super_root, false);
    arm_watch(&events, &both);
    assert!(
        edit_wakes_only_the_submodule("no gitlink\n"),
        "a repository the parent holds no gitlink for must not refresh it"
    );

    git(&fixture.super_root, &["add", "sub"]);
    wait_for_fanout(&events, &fixture.sub_root, &fixture.super_root, true);
    arm_watch(&events, &both);
    fs::write(&readme, "gitlink restored\n").expect("edit tracked file");
    assert!(
        wait_for_repo(&events, &fixture.super_root, Duration::from_secs(20)),
        "a restored gitlink must refresh the superproject again"
    );

    watcher.unregister_client(pid);
    arm_watch(&events, &[&fixture.sub_root]);
    assert!(
        edit_wakes_only_the_submodule("child only\n"),
        "an unregistered superproject must not be refreshed"
    );
}

/// A submodule of a submodule dirties every gitlink above it.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn nested_submodule_worktree_edit_refreshes_every_registered_gitlink_owner() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_submodule_fixture(temp.path(), "sm_nested");
    let source = create_git_repo(temp.path(), "inner_source");
    git(
        &fixture.sub_root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            source.to_str().expect("utf-8 path"),
            "inner",
        ],
    );
    git_commit(&fixture.sub_root, "Add nested submodule");
    git(&fixture.super_root, &["add", "sub"]);
    git_commit(&fixture.super_root, "Update gitlink");
    let inner = fixture.sub_root.join("inner");
    git(&inner, &["config", "core.fsmonitor", "false"]);

    let (watcher, events) = recording_watcher();
    let pid = std::process::id();
    let roots = [&fixture.super_root, &fixture.sub_root, &inner];
    for (offset, root) in (0_u32..).zip(roots) {
        watcher
            .attach_client(pid + offset, root)
            .expect("register client");
    }
    arm_watch(&events, &roots);

    fs::write(inner.join("README.md"), "nested change\n").expect("edit tracked file");

    for root in roots {
        assert!(
            wait_for_repo(&events, root, Duration::from_secs(20)),
            "{} must refresh, got: {:?}",
            root.display(),
            events.lock().unwrap()
        );
    }
}

/// An ordinary nested repo is not a submodule: an edit in its working tree
/// must wake the enclosing registered repo zero times.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn ordinary_nested_repo_worktree_edit_wakes_zero_parents() {
    let temp = tempdir().expect("create temp dir");
    let (outer, inner) = nested_repos(temp.path());

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &outer)
        .expect("register outer client");
    watcher
        .attach_client(std::process::id() + 1, &inner)
        .expect("register inner client");
    arm_watch(&events, &[&outer, &inner]);

    fs::write(inner.join("README.md"), "nested edit\n").expect("edit inner file");

    assert!(
        wait_for_repo(&events, &inner, Duration::from_secs(20)),
        "control: the nested repository must refresh itself"
    );
    thread::sleep(ABSENCE_WINDOW);
    assert_eq!(
        wake_count(&events, &outer),
        0,
        "an ordinary nested repository must not refresh the repository containing it"
    );
}

/// With only the submodule registered, a working-tree edit there must wake
/// the unsubscribed superproject zero times.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn submodule_worktree_edit_wakes_zero_unregistered_parents() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_submodule_fixture(temp.path(), "sm_edit_child_only");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &fixture.sub_root)
        .expect("register submodule client");
    arm_watch(&events, &[&fixture.sub_root]);

    fs::write(fixture.sub_root.join("README.md"), "edited\n").expect("edit tracked file");

    assert!(
        wait_for_repo(&events, &fixture.sub_root, Duration::from_secs(20)),
        "control: the edit must refresh the submodule itself"
    );
    thread::sleep(ABSENCE_WINDOW);
    assert_eq!(
        wake_count(&events, &fixture.super_root),
        0,
        "an unregistered superproject must not buy a capture round"
    );
}

/// With both registered, a submodule branch switch refreshes both.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn submodule_branch_switch_refreshes_both_registered_parent_and_child() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_submodule_fixture(temp.path(), "sm_both");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &fixture.super_root)
        .expect("register superproject client");
    watcher
        .attach_client(std::process::id() + 1, &fixture.sub_root)
        .expect("register submodule client");

    arm_watch(&events, &[&fixture.super_root, &fixture.sub_root]);

    git(&fixture.sub_dir, &["checkout", "-b", "other"]);

    assert!(
        wait_for_repo(&events, &fixture.sub_root, Duration::from_secs(20)),
        "a submodule branch switch must still refresh the submodule itself"
    );
    assert!(
        wait_for_repo(&events, &fixture.super_root, Duration::from_secs(20)),
        "a submodule branch switch must also refresh the registered superproject"
    );
}

/// With only the submodule registered, the unsubscribed superproject must
/// wake zero times.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn submodule_branch_switch_wakes_zero_unregistered_parents() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_submodule_fixture(temp.path(), "sm_child_only");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &fixture.sub_root)
        .expect("register submodule client");

    arm_watch(&events, &[&fixture.sub_root]);

    git(&fixture.sub_dir, &["checkout", "-b", "other"]);

    // Positive control first, so the zero below isn't a dead watcher.
    assert!(
        wait_for_repo(&events, &fixture.sub_root, Duration::from_secs(20)),
        "control: a submodule branch switch must refresh the submodule itself"
    );
    assert_eq!(
        wake_count(&events, &fixture.super_root),
        0,
        "an unregistered superproject must not buy a capture round"
    );
}

/// An ordinary nested repo is not a submodule: its `.git`-only changes must
/// wake the enclosing registered repo zero times.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn ordinary_nested_repo_metadata_change_wakes_zero_parents() {
    let temp = tempdir().expect("create temp dir");
    let outer = create_git_repo(temp.path(), "nest_outer");
    let inner = create_git_repo(&outer, "nested");
    assert!(
        inner.join(".git").is_dir(),
        "an ordinary nested repo keeps an in-tree .git directory"
    );
    let canonical_outer = fs::canonicalize(&outer).expect("canonicalize outer root");
    let canonical_inner = fs::canonicalize(&inner).expect("canonicalize inner root");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &outer)
        .expect("register outer client");
    watcher
        .attach_client(std::process::id() + 1, &inner)
        .expect("register inner client");

    arm_watch(&events, &[&canonical_outer, &canonical_inner]);

    git(&inner, &["checkout", "-b", "innerbranch"]);

    assert!(
        wait_for_repo(&events, &canonical_inner, Duration::from_secs(20)),
        "control: the nested repository must refresh itself"
    );
    assert_eq!(
        wake_count(&events, &canonical_outer),
        0,
        "an ordinary nested repository must not refresh the repository containing it"
    );
}

/// A worktree admin dir sits under `.git` like a submodule's but has no
/// gitlink, so its `HEAD` write must not wake the main checkout. Guards keying
/// parent fan-out on `/.git/modules/` rather than any external gitdir.
#[test]
#[serial_test::file_serial(watcher_fsevents_bootstrap)]
fn linked_worktree_admin_write_wakes_zero_parent_repos() {
    let temp = tempdir().expect("create temp dir");
    let fixture = create_worktree_fixture(temp.path(), "wt_notparent", &["npbranch"]);
    let linked = fixture
        .linked
        .first()
        .expect("fixture has a linked worktree")
        .clone();
    let canonical_main = fs::canonicalize(&fixture.main).expect("canonicalize main checkout");

    let (watcher, events) = recording_watcher();
    watcher
        .attach_client(std::process::id(), &fixture.main)
        .expect("register main checkout client");
    watcher
        .attach_client(std::process::id() + 1, &linked)
        .expect("register worktree client");

    arm_watch(&events, &[&canonical_main, &linked]);

    let admin_dir = fixture
        .common
        .join("worktrees")
        .join("wt_notparent_npbranch");
    assert!(
        admin_dir.is_dir(),
        "expected per-worktree admin dir at {}",
        admin_dir.display()
    );
    // Detach: a byte-identical ref rewrite is invisible to the poll backend.
    let detached_head = format!("{}\n", rev_parse(&linked, "HEAD"));
    fs::write(admin_dir.join("HEAD"), detached_head).expect("rewrite worktree HEAD");

    assert!(
        wait_for_repo(&events, &linked, Duration::from_secs(20)),
        "control: a per-worktree HEAD write must refresh its own worktree"
    );
    assert_eq!(
        wake_count(&events, &canonical_main),
        0,
        "a linked worktree is not a submodule: its admin dir must not refresh the main checkout"
    );
}
