//! What the event path tells the reconcile pacing: whether a refresh found
//! anything new, and that the watcher reported a change.

use super::*;

#[test]
fn coalesced_refresh_reports_whether_it_found_anything_new() {
    let (_tmp, repo) = create_temp_repo();
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    commit_all(&repo);
    let ctx = make_agent_context();
    let config = Config::default();
    let refresh = || refresh_and_notify_coalesced(&ctx, &repo, &config, None);

    assert!(!refresh(), "the first scan publishes the status");
    assert!(refresh(), "a rescan of an untouched repository");

    fs::write(repo.join("new.txt"), "two\n").expect("write new.txt");
    assert!(!refresh(), "a change nothing reported");
    assert!(refresh(), "the change is known now");
}

#[test]
fn refresh_of_a_repository_git_is_off_for_never_counts_as_unchanged() {
    let (_tmp, repo) = create_temp_repo();
    let ctx = make_agent_context();
    let mut config = Config::default();
    config.git.skip_paths = vec![repo.to_string_lossy().into_owned()];

    assert!(!refresh_and_notify_coalesced(&ctx, &repo, &config, None));
    assert!(!refresh_and_notify_coalesced(&ctx, &repo, &config, None));
}

/// The reconcile scan tells the pace what its refresh found: only a
/// repository it found unchanged skips a tick.
#[test]
fn reconcile_scan_backs_off_only_a_repository_it_found_unchanged() {
    let (_tmp, repo) = create_temp_repo();
    fs::write(repo.join("a.txt"), "one\n").expect("write a.txt");
    commit_all(&repo);
    let ctx = make_agent_context();
    let config = Config::default();
    let due = || {
        !ctx.reconcile_pace
            .due(vec![repo.clone()], |_| true)
            .is_empty()
    };

    reconcile_scan(&ctx, &repo, &config, 6);
    assert!(due(), "the first scan published the status");
    reconcile_scan(&ctx, &repo, &config, 6);
    assert!(!due(), "a scan that found nothing skips the next tick");
    assert!(due(), "and is due on the one after");

    fs::write(repo.join("new.txt"), "two\n").expect("write new.txt");
    reconcile_scan(&ctx, &repo, &config, 6);
    assert!(due(), "a scan that found a change stays on every tick");
}

#[test]
fn watcher_git_event_puts_a_backed_off_repository_on_the_next_tick() {
    let ctx = make_agent_context();
    let repo = PathBuf::from("/repo");
    let due = || ctx.reconcile_pace.due(vec![repo.clone()], |_| true);
    assert_eq!(due(), vec![repo.clone()]);
    ctx.reconcile_pace.scanned(&repo, true, 0, 6);
    assert!(
        due().is_empty(),
        "backed off after a scan that found nothing"
    );

    // A commit elsewhere touches only the git directory; it still counts.
    note_reported_change(
        &ctx,
        &DebouncedEvent {
            event: FileEvent::Git {
                paths: GitPaths::Paths(vec![PathBuf::from("/repo/.git/HEAD")]),
            },
            repo: repo.clone(),
        },
    );

    assert_eq!(due(), vec![repo]);
}
