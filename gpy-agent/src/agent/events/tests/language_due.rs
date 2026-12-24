//! What the event path tells the language detection cache about a
//! repository: its `HEAD` commit and reported working-tree changes; and how
//! old a detection it renders again looks.

use super::*;
use crate::agent::events::reload::regen_language_caches;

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

/// A reload renders the cached detection again without looking at the files.
/// Only a live watch makes it current: without one its entries keep the age
/// of the detection, so the next prompt still asks for a new one (#348).
#[test]
fn a_reload_keeps_the_age_of_an_unwatched_detection() {
    use std::time::{Duration, SystemTime};
    const AGE: Duration = Duration::from_mins(10);

    for (watched, live_updates, keeps_age) in [
        (false, true, true),
        (true, false, true),
        (true, true, false),
    ] {
        let (_tmp, repo) = create_temp_repo();
        let cache_tmp = tempdir().expect("cache dir");
        let ctx = make_hermetic_ctx(cache_tmp.path());
        let mut config = Config::default();
        config.agent.live_updates = live_updates;
        config.language.show_versions = false;
        if watched {
            ctx.watch_registry.insert_root(repo.clone());
        }
        let rust = crate::language::DetectedLanguage {
            name: "rust".to_owned(),
            confidence: 1.0,
            file_count: 1,
            total_bytes: 128,
        };
        ctx.language_cache.set(&repo, vec![rust]);
        ctx.language_cache.age_entry_for_test(&repo, AGE);

        assert!(regen_language_caches(
            &ctx,
            &repo,
            &repo,
            &config,
            LanguageRefreshMode::CachedOnly
        ));

        let half_age_ago = SystemTime::now().checked_sub(AGE / 2).expect("minutes ago");
        for file in fs::read_dir(cache_tmp.path()).expect("cache dir").flatten() {
            let modified = file.metadata().and_then(|meta| meta.modified());
            assert_eq!(
                modified.expect("mtime") < half_age_ago,
                keeps_age,
                "watched {watched}, live updates {live_updates}: {:?}",
                file.file_name()
            );
        }
    }
}
