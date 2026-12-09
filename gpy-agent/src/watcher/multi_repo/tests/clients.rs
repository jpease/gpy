use super::super::*;
use super::{
    Arc, Error, plain_watcher, recording_watcher, test_registry, tracked_clients, two_plain_repos,
    unwatch_log,
};

/// A `cd` within the attached repo touches no watch or tracked state.
#[test]
fn attach_client_within_same_repo_does_not_rearm() {
    let (_temp, repo, _other) = two_plain_repos();
    let watcher = plain_watcher();
    watcher.attach_client(1, &repo).unwrap();
    let before = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(&repo)
        .unwrap()
        .clone();

    watcher.attach_client(1, &repo.join("sub")).unwrap();

    assert!(
        unwatch_log(&watcher).is_empty(),
        "an intra-repo cd must not unwatch anything, got {:?}",
        unwatch_log(&watcher)
    );
    let after = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(&repo)
        .unwrap()
        .clone();
    assert_eq!(after.armed, before.armed);
    assert_eq!(after.git_dir_id, before.git_dir_id);
    assert_eq!(after.clients, before.clients);
    assert_eq!(tracked_clients(&watcher, &repo), HashSet::from([1]));
}

/// Registering elsewhere detaches the pid, tearing down an emptied repo.
#[test]
fn attach_client_detaches_pid_from_previous_repo() {
    let (_temp, a, b) = two_plain_repos();
    let watcher = plain_watcher();
    watcher.attach_client(1, &a).unwrap();
    let a_armed = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(&a)
        .unwrap()
        .armed
        .clone();

    watcher.attach_client(1, &b).unwrap();

    assert!(
        !watcher.watched_repos.lock().unwrap().contains_key(&a),
        "the previous repository must be released"
    );
    assert_eq!(unwatch_log(&watcher), a_armed);
    assert_eq!(tracked_clients(&watcher, &b), HashSet::from([1]));
}

/// Moving one pid away leaves a repo other pids still use alone.
#[test]
fn attach_client_to_other_repo_keeps_shared_repo() {
    let (_temp, a, b) = two_plain_repos();
    let watcher = plain_watcher();
    watcher.attach_client(1, &a).unwrap();
    watcher.attach_client(2, &a).unwrap();

    watcher.attach_client(1, &b).unwrap();

    assert_eq!(tracked_clients(&watcher, &a), HashSet::from([2]));
    assert_eq!(tracked_clients(&watcher, &b), HashSet::from([1]));
    assert!(
        !unwatch_log(&watcher).contains(&a),
        "a still has a client, its watch must stay: {:?}",
        unwatch_log(&watcher)
    );
}

/// A failed arm of the target still detaches the pid from its old repo.
#[test]
fn attach_client_failed_arm_still_detaches_from_previous_repo() {
    let (_temp, a, b) = two_plain_repos();
    let fault_root = b.clone();
    let watcher = recording_watcher(
        test_registry(true),
        Arc::new(move |path: &Path| {
            path.starts_with(&fault_root)
                .then(|| Error::watcher("injected watch failure"))
        }),
    );
    watcher.attach_client(1, &a).unwrap();

    assert!(watcher.attach_client(1, &b).is_err());

    assert!(watcher.watched_repos.lock().unwrap().is_empty());
    assert_eq!(unwatch_log(&watcher), vec![a]);
}
