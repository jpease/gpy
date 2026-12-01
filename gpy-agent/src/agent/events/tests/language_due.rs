//! What the event path tells the language detection cache about a
//! repository: its `HEAD` commit and reported working-tree changes.

use super::*;

fn git_event(repo: &Path, paths: GitPaths) -> DebouncedEvent {
    DebouncedEvent {
        event: FileEvent::Git { paths },
        repo: repo.to_path_buf(),
    }
}

fn paths(list: &[&str]) -> GitPaths {
    GitPaths::Paths(list.iter().map(PathBuf::from).collect())
}

#[test]
fn only_tree_paths_and_whole_repo_events_count_as_worktree_changes() {
    let root = Path::new("/repo");

    assert!(touches_worktree(&GitPaths::WholeRepo, root));
    assert!(touches_worktree(&paths(&["/repo/src/main.rs"]), root));
    assert!(touches_worktree(
        &paths(&["/repo/.git/index", "/repo/new.py"]),
        root
    ));

    assert!(!touches_worktree(
        &paths(&["/repo/.git/HEAD", "/repo/.git/refs/heads/main"]),
        root
    ));
    assert!(
        !touches_worktree(&paths(&["/elsewhere/gitdir/index"]), root),
        "a git directory outside the working tree"
    );
    assert!(
        !touches_worktree(&paths(&["/repo/sub/.git/index"]), root),
        "a nested repository's git directory"
    );
}

#[test]
fn worktree_event_changes_the_stamp_and_a_git_directory_event_does_not() {
    let ctx = make_agent_context();
    let repo = Path::new("/repo");
    let before = ctx.language_cache.stamp(repo);

    note_worktree_change(&ctx, &git_event(repo, paths(&["/repo/.git/FETCH_HEAD"])));
    assert_eq!(ctx.language_cache.stamp(repo), before);

    note_worktree_change(&ctx, &git_event(repo, paths(&["/repo/notes/new.py"])));
    assert_ne!(ctx.language_cache.stamp(repo), before);
}

/// A commit that moves no status count (nothing staged before or after, no
/// upstream) still has to reach the detection cache, through the commit id
/// of the full scan.
#[test]
fn full_scan_reports_a_moved_head_to_the_detection_cache() {
    let (_tmp, repo) = create_temp_repo();
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    commit_all(&repo);
    let ctx = make_agent_context();
    let config = Config::default();

    refresh_repo_status(&ctx, &repo, &config, None);
    let before = ctx.language_cache.stamp(&repo);
    refresh_repo_status(&ctx, &repo, &config, None);
    assert_eq!(
        ctx.language_cache.stamp(&repo),
        before,
        "a rescan of the same commit reports nothing new"
    );

    let commit = std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false"])
        .args(["commit", "--allow-empty", "-m", "second"])
        .current_dir(&repo)
        .output()
        .expect("git commit");
    assert!(commit.status.success(), "empty commit failed");
    refresh_repo_status(&ctx, &repo, &config, None);

    assert_ne!(ctx.language_cache.stamp(&repo), before);
}
