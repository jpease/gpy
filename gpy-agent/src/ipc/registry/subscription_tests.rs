//! Which clients a change concerns: delivery and `has_subscriber` agree on it.
//!
//! A `.git` directory or pointer file is all that marks a worktree root here.

#![allow(
    clippy::expect_used,
    reason = "cfg(all(test, unix)) is not recognized by clippy's in-tests config"
)]

use super::ClientDirectory;
use crate::sync_ext::MutexExt;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Above every PID a system hands out, so none has a start time to compare.
const PID_BASE: u32 = 0x7000_0000;

/// A canonical temporary tree and a registry that records its rings. Clients
/// are numbered from 1.
struct Shells {
    base: PathBuf,
    registry: ClientDirectory,
    rung: Arc<Mutex<BTreeSet<u32>>>,
    _tmp: tempfile::TempDir,
}

impl Shells {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("temp dir");
        let base = fs::canonicalize(tmp.path()).expect("canonical temp dir");
        let (registry, rung) = ClientDirectory::recording_rings();
        Self {
            base,
            registry,
            rung,
            _tmp: tmp,
        }
    }

    fn dir(&self, relative: &str) -> PathBuf {
        let path = self.base.join(relative);
        fs::create_dir_all(&path).expect("create directory");
        path
    }

    /// Make `relative` a worktree root.
    fn repo(&self, relative: &str) -> PathBuf {
        self.dir(&format!("{relative}/.git"));
        self.base.join(relative)
    }

    fn enter(&self, client: u32, cwd: &Path) {
        self.registry
            .register(PID_BASE.saturating_add(client), Some(cwd.to_path_buf()));
    }

    /// What a prompt drawn in `cwd` sends after its repository changed.
    fn report(&self, client: u32, cwd: &Path) {
        let pid = PID_BASE.saturating_add(client);
        assert!(self.registry.update_workspace(pid, cwd));
    }

    /// The clients a change of `target` rings.
    fn rung_for(&self, target: &Path) -> Vec<u32> {
        self.registry.notify_repaint(Some(target));
        let rung: Vec<u32> = std::mem::take(&mut *self.rung.lock_or_recover())
            .into_iter()
            .map(|pid| pid.saturating_sub(PID_BASE))
            .collect();
        assert_eq!(
            self.registry.has_subscriber(target),
            !rung.is_empty(),
            "`has_subscriber` must agree with delivery for {}",
            target.display()
        );
        rung
    }
}

#[test]
fn nested_repositories_ring_only_their_own_shells() {
    let shells = Shells::new();
    let outer = shells.repo("outer");
    let nested = shells.repo("outer/libs/nested");
    shells.enter(1, &outer);
    shells.enter(2, &shells.dir("outer/src/deep"));
    shells.enter(3, &shells.dir("outer/libs"));
    shells.enter(4, &nested);
    shells.enter(5, &shells.dir("outer/libs/nested/src"));
    shells.enter(6, &shells.repo("outer-sibling"));

    assert_eq!(shells.rung_for(&nested), [4, 5]);
    assert_eq!(shells.rung_for(&outer), [1, 2, 3]);
}

#[test]
fn only_the_nested_shell_leaves_the_outer_repository_without_a_subscriber() {
    let shells = Shells::new();
    let outer = shells.repo("outer");
    shells.enter(1, &shells.repo("outer/nested"));

    assert_eq!(shells.rung_for(&outer), Vec::<u32>::new());
}

/// Each linked worktree gets an event of its own, also one checked out inside
/// the main checkout or inside its `.git`.
#[test]
fn linked_worktrees_ring_only_their_own_shells() {
    let shells = Shells::new();
    let main = shells.repo("main");
    let linked = [
        shells.dir("main/wt"),
        shells.dir("main/.git/inner"),
        shells.dir("beside"),
    ];
    shells.enter(1, &main);
    for (client, root) in (2_u32..).zip(&linked) {
        fs::write(root.join(".git"), "gitdir: elsewhere\n").expect("pointer file");
        shells.enter(client, root);
    }

    assert_eq!(shells.rung_for(&main), [1]);
    for (client, root) in (2_u32..).zip(&linked) {
        assert_eq!(shells.rung_for(root), [client], "{}", root.display());
    }
}

/// A bare repository has no worktree root; requests resolve it by the fallback
/// of `find_repo_root`, and its shells are rung for that root.
#[test]
fn a_bare_repository_rings_the_shells_inside_it() {
    let shells = Shells::new();
    let bare = shells.dir("project.git");
    shells.dir("project.git/objects");
    let refs = shells.dir("project.git/refs/heads");
    fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
    fs::write(bare.join("config"), "").expect("config");
    let checkout = shells.repo("project.git/main");
    shells.enter(1, &bare);
    shells.enter(2, &refs);
    shells.enter(3, &checkout);
    shells.enter(4, &shells.base);

    let root = crate::git::find_repo_root(&refs).expect("bare root");
    assert_eq!(root, bare);
    assert_eq!(shells.rung_for(&root), [1, 2]);
    assert_eq!(shells.rung_for(&checkout), [3]);
}

/// Outside git the target is a request directory or the project root above it.
#[test]
fn outside_git_a_directory_rings_the_shells_at_and_below_it() {
    let shells = Shells::new();
    let project = shells.dir("project");
    let docs = shells.dir("project/docs");
    let vendored = shells.repo("project/vendored");
    shells.enter(1, &project);
    shells.enter(2, &docs);
    shells.enter(3, &vendored);

    assert_eq!(shells.rung_for(&project), [1, 2]);
    assert_eq!(shells.rung_for(&docs), [2]);
    assert_eq!(
        shells.rung_for(&vendored),
        [3],
        "a shell above a repository is not in it"
    );
}

/// The first scan of a repository another shell created reaches the shells
/// already in it before they report their directory again.
#[test]
fn a_new_repository_rings_the_shells_it_was_created_around() {
    let shells = Shells::new();
    let plain = shells.dir("plain");
    let below = shells.dir("plain/sub");
    let outer = shells.repo("outer");
    let inner = shells.dir("outer/inner");
    let deep = shells.dir("outer/inner/deep");
    for (client, cwd) in (1_u32..).zip([&plain, &below, &outer, &inner, &deep]) {
        shells.enter(client, cwd);
    }

    shells.repo("plain");
    shells.repo("outer/inner");
    assert_eq!(shells.rung_for(&plain), [1, 2]);
    assert_eq!(shells.rung_for(&inner), [4, 5]);

    // Their next prompts report the directory again.
    shells.report(4, &inner);
    shells.report(5, &deep);
    assert_eq!(shells.rung_for(&outer), [3]);
    assert_eq!(shells.rung_for(&inner), [4, 5]);
}

#[test]
fn a_deleted_repository_hands_its_shells_to_the_one_around_it() {
    let shells = Shells::new();
    let outer = shells.repo("outer");
    let inner = shells.repo("outer/inner");
    let deep = shells.dir("outer/inner/deep");
    shells.enter(1, &outer);
    shells.enter(2, &inner);
    shells.enter(3, &deep);

    fs::remove_dir(inner.join(".git")).expect("delete the repository");
    assert_eq!(
        shells.rung_for(&inner),
        [2, 3],
        "the scan that finds it gone still reaches its shells"
    );

    // The prompts that ring draws report the directory again.
    shells.report(2, &inner);
    shells.report(3, &deep);
    assert_eq!(shells.rung_for(&outer), [1, 2, 3]);
}

#[test]
fn a_client_without_a_directory_hears_of_every_change() {
    let shells = Shells::new();
    let outer = shells.repo("outer");
    let nested = shells.repo("outer/nested");
    shells.registry.register(PID_BASE.saturating_add(1), None);

    assert_eq!(shells.rung_for(&outer), [1]);
    assert_eq!(shells.rung_for(&nested), [1]);
}
