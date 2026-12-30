use super::super::*;
use super::{HeldWatches, RecordingTarget, TempDir, init_git_dir, plain_watcher, unwatch_log};

// Randomized register/unregister/update sequences checked against a model
// derived from the fixture alone, never from the watcher's state.

struct FixtureRepo {
    root: PathBuf,
    git_dir: PathBuf,
    /// A linked worktree: its common directory is shared with `main`.
    linked: bool,
}

struct Fixture {
    _temp: TempDir,
    repos: Vec<FixtureRepo>,
    /// Pid cwds with owning repo index (`None` outside any repo).
    cwds: Vec<(PathBuf, Option<usize>)>,
    /// `main`'s `.git`: the common directory of both linked worktrees.
    common: PathBuf,
}

impl Fixture {
    fn root_of(&self, index: usize) -> &Path {
        &self.repos.get(index).expect("repo index in range").root
    }
}

/// A set of `(path, mode)` OS watches.
type WatchSpec = std::collections::BTreeSet<(PathBuf, WatchMode)>;

/// `main` (nested repo, external-gitdir submodule, two linked worktrees),
/// `other`, and a non-repo dir. No `git` process needed.
fn build_fixture() -> Fixture {
    let temp = TempDir::new().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let mk = |rel: &str| {
        let path = base.join(rel);
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    let main = mk("main");
    let common = mk("main/.git");
    mk("main/.git/refs");
    mk("main/.git/reftable");
    mk("main/.git/info");
    mk("main/src");
    let libs = mk("main/libs");
    let sub_admin = mk("main/.git/modules/sub");
    init_git_dir(&common);
    init_git_dir(&sub_admin);
    let sub = mk("main/libs/sub");
    std::fs::write(
        sub.join(".git"),
        format!("gitdir: {}\n", sub_admin.display()),
    )
    .unwrap();
    let nested = mk("main/nested");
    mk("main/nested/.git");
    mk("main/nested/src");
    let mut linked = Vec::new();
    for name in ["wt", "wt2"] {
        let admin = mk(&format!("main/.git/worktrees/{name}"));
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        std::fs::write(admin.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let root = mk(name);
        mk(&format!("{name}/src"));
        std::fs::write(root.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        linked.push((root, admin));
    }
    let other = mk("other");
    mk("other/.git");
    mk("other/deep");
    let plain = mk("plain");

    let mut repos = vec![
        FixtureRepo {
            root: main.clone(),
            git_dir: common.clone(),
            linked: false,
        },
        FixtureRepo {
            root: nested.clone(),
            git_dir: nested.join(".git"),
            linked: false,
        },
        FixtureRepo {
            root: sub.clone(),
            git_dir: sub_admin,
            linked: false,
        },
    ];
    for (root, admin) in &linked {
        repos.push(FixtureRepo {
            root: root.clone(),
            git_dir: admin.clone(),
            linked: true,
        });
    }
    repos.push(FixtureRepo {
        root: other.clone(),
        git_dir: other.join(".git"),
        linked: false,
    });

    let wt = linked.first().unwrap().0.clone();
    let wt2 = linked.get(1).expect("two linked worktrees").0.clone();
    let cwds = vec![
        (main.clone(), Some(0)),
        (main.join("src"), Some(0)),
        (libs, Some(0)),
        (nested.clone(), Some(1)),
        (nested.join("src"), Some(1)),
        (sub, Some(2)),
        (wt.clone(), Some(3)),
        (wt.join("src"), Some(3)),
        (wt2, Some(4)),
        (other.clone(), Some(5)),
        (other.join("deep"), Some(5)),
        (plain, None),
    ];
    Fixture {
        _temp: temp,
        repos,
        cwds,
        common,
    }
}

/// `(required, optional)` watches for live repos. Optional common-dir watches
/// depend on arrival order (the main checkout's watch may cover them).
fn needed_watches(
    fx: &Fixture,
    live: &std::collections::BTreeSet<usize>,
) -> (WatchSpec, WatchSpec) {
    let mut required = std::collections::BTreeSet::new();
    let mut optional = std::collections::BTreeSet::new();
    for repo in live.iter().filter_map(|index| fx.repos.get(*index)) {
        if !repo.git_dir.starts_with(&repo.root) {
            required.insert((repo.git_dir.clone(), WatchMode::Recursive));
        }
        required.insert((repo.root.clone(), WatchMode::Recursive));
        if repo.linked {
            optional.insert((fx.common.clone(), WatchMode::Shallow));
            optional.insert((fx.common.join("refs"), WatchMode::Recursive));
            optional.insert((fx.common.join("reftable"), WatchMode::Shallow));
            optional.insert((fx.common.join("info"), WatchMode::Shallow));
        }
    }
    (required, optional)
}

fn held_watches_of(watcher: &MultiRepoWatcher<RecordingTarget>) -> HeldWatches {
    watcher
        .watcher
        .lock()
        .unwrap()
        .as_ref()
        .expect("coordinator present")
        .inner
        .held_watches()
}

/// Assert tracked repos and held OS watches equal the model.
fn assert_matches_model(
    watcher: &MultiRepoWatcher<RecordingTarget>,
    fx: &Fixture,
    model: &std::collections::BTreeMap<u32, Option<usize>>,
    trace: &[(u8, u32, usize)],
) {
    use std::collections::{BTreeMap, BTreeSet};

    // (a) tracked repos == repos with >= 1 modelled client, same clients.
    let mut expected: BTreeMap<PathBuf, BTreeSet<u32>> = BTreeMap::new();
    let mut live = BTreeSet::new();
    for (pid, repo) in model {
        if let Some(index) = repo {
            live.insert(*index);
            let root = fx.root_of(*index).to_path_buf();
            expected.entry(root).or_default().insert(*pid);
        }
    }
    let tracked: BTreeMap<PathBuf, BTreeSet<u32>> = watcher
        .watched_repos
        .lock()
        .unwrap()
        .iter()
        .map(|(root, repo)| (root.clone(), repo.clients.iter().copied().collect()))
        .collect();
    assert_eq!(tracked, expected, "tracked repos/clients after {trace:?}");

    // (b) the held OS watches are exactly what the live repos need.
    let (owners, armed) = held_watches_of(watcher);
    let held: BTreeSet<(PathBuf, WatchMode)> = owners.keys().cloned().collect();
    let armed_pairs: BTreeSet<(PathBuf, WatchMode)> = armed.into_iter().collect();
    assert_eq!(
        armed_pairs, held,
        "OS watch set vs registrations after {trace:?}"
    );
    assert!(
        owners.values().all(|count| *count == 1),
        "every watch has exactly one owner: {owners:?} after {trace:?}"
    );
    let (required, optional) = needed_watches(fx, &live);
    let missing: Vec<_> = required.difference(&held).collect();
    assert!(
        missing.is_empty(),
        "missing watches {missing:?} after {trace:?}"
    );
    let leaked: Vec<_> = held
        .iter()
        .filter(|watch| !required.contains(*watch) && !optional.contains(*watch))
        .collect();
    assert!(
        leaked.is_empty(),
        "leaked watches {leaked:?} after {trace:?}"
    );
    for (path, mode) in &optional {
        let covered = held.iter().any(|(held_path, held_mode)| {
            path.starts_with(held_path)
                && (*held_mode == WatchMode::Recursive || held_path == path)
                && (*mode == WatchMode::Shallow || *held_mode == WatchMode::Recursive)
        });
        assert!(covered, "common watch {path:?} uncovered after {trace:?}");
    }
}

/// Held watches, unwatch-log length, and one repo's `armed`/`git_dir_id`/`clients`.
type RearmSnapshot = (HeldWatches, usize, Vec<PathBuf>, DirIdentity, HashSet<u32>);

/// What a same-repository re-attach must leave untouched.
fn rearm_snapshot(watcher: &MultiRepoWatcher<RecordingTarget>, root: &Path) -> RearmSnapshot {
    let repo = watcher
        .watched_repos
        .lock()
        .unwrap()
        .get(root)
        .unwrap()
        .clone();
    (
        held_watches_of(watcher),
        unwatch_log(watcher).len(),
        repo.armed,
        repo.git_dir_id,
        repo.clients,
    )
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig {
        cases: 48,
        failure_persistence: None,
        ..proptest::prelude::ProptestConfig::default()
    })]

    /// Random op sequences leave exactly the needed watches; a same-repo
    /// attach performs no backend watch operation.
    #[test]
    fn watch_set_matches_client_model(
        steps in proptest::collection::vec((0_u8..2_u8, 1_u32..=3_u32, 0_usize..12_usize), 1..=30),
    ) {
        let fx = build_fixture();
        let watcher = plain_watcher();
        let mut model: std::collections::BTreeMap<u32, Option<usize>> =
            std::collections::BTreeMap::new();
        for (done, (kind, pid, cwd_index)) in steps.iter().copied().enumerate() {
            let trace = steps.get(..=done).expect("in range");
            let (cwd, target) = fx.cwds.get(cwd_index).expect("cwd index in range");
            if kind == 1 {
                watcher.unregister_client(pid);
                model.insert(pid, None);
            } else {
                let same_repo = target.is_some() && model.get(&pid) == Some(target);
                let snapshot_before = same_repo.then(|| {
                    rearm_snapshot(&watcher, fx.root_of(target.unwrap()))
                });
                watcher.attach_client(pid, cwd).unwrap();
                model.insert(pid, *target);
                if let Some(snapshot) = snapshot_before {
                    let after =
                        rearm_snapshot(&watcher, fx.root_of(target.unwrap()));
                    assert_eq!(snapshot, after, "same-repo attach touched watches after {trace:?}");
                }
            }
            assert_matches_model(&watcher, &fx, &model, trace);
        }
    }
}
