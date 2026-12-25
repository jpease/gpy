//! Submodules whose git directory is neither their own `.git` nor directly
//! below the `.git/modules` of the outermost superproject, against real git.

use super::submodule_git_dir::{refreshes_once_settled, written_by};
use super::submodule_links::{edit, git_roots, linked_registry, settle};
use super::*;
use crate::git::native::NativeGitBackend;
use crate::watcher::filesystem::submodule_links;

/// A temporary directory holding `source`, a repository with two commits that
/// differ in nothing but their id, and `outer`, the superproject to be.
struct Layout {
    base: PathBuf,
    _dir: tempfile::TempDir,
}

/// How a repository comes to lie at a path.
#[derive(Clone, Copy, Debug)]
enum Checkout {
    /// `git clone --separate-git-dir`.
    SeparateGitDir,
    /// The same into a directory itself named `.git`, as if it belonged to
    /// the directory around it.
    SeparateDotGit,
    /// `git worktree add` from `source`, on a branch of its own.
    LinkedWorktree,
}

impl Layout {
    fn new() -> Self {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let base = std::fs::canonicalize(dir.path()).expect("canonical temp dir");
        let layout = Self { base, _dir: dir };
        layout.repo("source");
        layout.commit("source");
        layout.repo("outer");
        layout
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.base.join(relative)
    }

    fn git(&self, relative: &str, args: &[&str]) {
        // The daemon a global setting starts would add files of its own.
        let mut quiet = vec!["-c", "core.fsmonitor=false"];
        quiet.extend_from_slice(args);
        git_in(&self.path(relative), &quiet);
    }

    fn commit(&self, relative: &str) {
        self.git(
            relative,
            &["commit", "-q", "--allow-empty", "-m", "message"],
        );
    }

    fn repo(&self, relative: &str) {
        std::fs::create_dir_all(self.path(relative)).expect("repo dir");
        git_init(&self.path(relative));
        self.commit(relative);
    }

    /// Record the repository at `child` in `parent` as a submodule.
    fn add_gitlink(&self, parent: &str, child: &str) {
        self.git(parent, &["add", child]);
        self.git(parent, &["commit", "-q", "-m", "gitlink"]);
    }

    /// `outer/mid` with its own `.git`, holding the submodule `leaf` below its
    /// `.git/modules`.
    fn add_mid_with_leaf(&self) {
        self.repo("outer/mid");
        let source = self.path("source");
        self.git(
            "outer/mid",
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "--quiet",
                "add",
                source.to_str().expect("utf-8 path"),
                "leaf",
            ],
        );
        self.git("outer/mid", &["commit", "-q", "-m", "leaf"]);
        assert!(self.path("outer/mid/.git/modules/leaf").is_dir());
    }

    /// Check `source` out at `outer/sub`; returns the git directory `sub` uses.
    fn check_out_sub(&self, how: Checkout) -> PathBuf {
        let sub = self.path("outer/sub");
        let sub_arg = sub.to_str().expect("utf-8 path");
        match how {
            Checkout::SeparateGitDir | Checkout::SeparateDotGit => {
                let git_dir = self.path(match how {
                    Checkout::SeparateDotGit => "store/.git",
                    _ => "store.git",
                });
                let around = git_dir.parent().expect("parent");
                std::fs::create_dir_all(around).expect("directory around the git directory");
                self.git(
                    "",
                    &[
                        "clone",
                        "-q",
                        "--separate-git-dir",
                        git_dir.to_str().expect("utf-8 path"),
                        "source",
                        sub_arg,
                    ],
                );
            }
            Checkout::LinkedWorktree => {
                self.git("source", &["worktree", "add", "-q", "-b", "topic", sub_arg]);
            }
        }
        assert!(sub.join(".git").is_file());
        git_dir_of(&sub)
    }

    /// What `git status` in `outer` reports.
    fn outer_status(&self) -> String {
        let output = std::process::Command::new("git")
            .args(["-c", "core.fsmonitor=false", "status", "--porcelain=v2"])
            .current_dir(self.path("outer"))
            .output()
            .expect("git status");
        assert!(output.status.success());
        String::from_utf8(output.stdout).expect("utf-8 status")
    }

    /// Move the commit of `child` alone; returns the files written for it.
    fn soft_reset(&self, child: &str) -> Vec<PathBuf> {
        written_by(&self.base, || {
            self.git(child, &["reset", "-q", "--soft", "HEAD~1"]);
        })
    }

    /// A registry watching `roots` as the agent registers them.
    fn watch(&self, roots: &[&str]) -> Arc<WatchRegistry> {
        let registry = linked_registry(&[], Arc::new(NativeGitBackend::holds_gitlink));
        for relative in roots {
            let root = self.path(relative);
            let git_dir = git_dir_of(&root);
            if !git_dir.starts_with(&root) {
                registry.register_external_gitdir(&git_dir, &root);
            }
            if let Some(common_dir) = crate::git::resolve_common_dir(&git_dir) {
                registry.register_common_gitdir(&common_dir, &root);
            }
            submodule_links::repo_armed(&root, &registry);
            registry.insert_root(root.clone());
            registry.set_root_worktree_watched(&root, true);
        }
        settle(&registry);
        registry
    }

    /// How often changes of `written` refresh the repository at `relative`.
    fn refreshes(
        &self,
        registry: &Arc<WatchRegistry>,
        relative: &str,
        written: &[PathBuf],
    ) -> usize {
        let root = self.path(relative);
        let root_arg = root.to_str().expect("utf-8 path");
        refreshes_once_settled(registry, root_arg, written.iter().cloned(), || {})
    }
}

fn git_dir_of(root: &Path) -> PathBuf {
    let git_dir = crate::git::resolve_gitdir(root).expect("git dir");
    std::fs::canonicalize(git_dir).expect("canonical git dir")
}

/// The commit of `leaf` moves below `mid/.git/modules`: `mid` shows a moved
/// submodule and `outer` in turn a modified `mid`, with a shell there or not.
#[test]
fn ref_change_below_the_modules_of_a_submodule_with_its_own_git_dir_reaches_every_owner() {
    let layout = Layout::new();
    layout.add_mid_with_leaf();
    layout.add_gitlink("outer", "mid");
    assert_eq!(layout.outer_status(), "");
    let written = layout.soft_reset("outer/mid/leaf");
    assert!(
        layout.outer_status().starts_with("1 .M S.M."),
        "git must report `mid` as modified, got: {}",
        layout.outer_status()
    );

    let both = layout.watch(&["outer", "outer/mid"]);
    assert!(layout.refreshes(&both, "outer/mid", &written) > 0);
    assert!(layout.refreshes(&both, "outer", &written) > 0);

    let outer_only = layout.watch(&["outer"]);
    assert!(layout.refreshes(&outer_only, "outer", &written) > 0);
}

#[test]
fn ref_change_below_the_modules_of_an_ordinary_nested_repository_stays_in_it() {
    let layout = Layout::new();
    layout.add_mid_with_leaf();
    let registry = layout.watch(&["outer", "outer/mid"]);
    let written = layout.soft_reset("outer/mid/leaf");

    assert!(layout.refreshes(&registry, "outer/mid", &written) > 0);
    assert_eq!(layout.refreshes(&registry, "outer", &written), 0);
}

/// The path of the change names neither the submodule nor its superproject.
#[test]
fn ref_change_in_an_external_git_dir_refreshes_only_a_superproject() {
    for how in [
        Checkout::SeparateGitDir,
        Checkout::SeparateDotGit,
        Checkout::LinkedWorktree,
    ] {
        for is_submodule in [true, false] {
            let layout = Layout::new();
            layout.check_out_sub(how);
            if is_submodule {
                layout.add_gitlink("outer", "sub");
                assert_eq!(layout.outer_status(), "");
            }
            let registry = layout.watch(&["outer", "outer/sub"]);
            let written = layout.soft_reset("outer/sub");
            assert_eq!(layout.outer_status().starts_with("1 .M SC"), is_submodule);

            assert!(layout.refreshes(&registry, "outer/sub", &written) > 0);
            let refreshes = layout.refreshes(&registry, "outer", &written);
            assert_eq!(
                refreshes > 0,
                is_submodule,
                "{how:?}, submodule: {is_submodule}, refreshes: {refreshes}"
            );
        }
    }
}

/// The directory around a git directory named `.git` is a repository to git
/// too: it refreshes along with the owner, but only while it is watched.
#[test]
fn ref_change_in_an_external_dot_git_refreshes_the_directory_around_it_only_if_watched() {
    let layout = Layout::new();
    layout.check_out_sub(Checkout::SeparateDotGit);
    let written = layout.soft_reset("outer/sub");

    let owner_only = layout.watch(&["outer/sub"]);
    assert!(layout.refreshes(&owner_only, "outer/sub", &written) > 0);
    assert_eq!(layout.refreshes(&owner_only, "store", &written), 0);

    let both = layout.watch(&["outer/sub", "store"]);
    assert!(layout.refreshes(&both, "outer/sub", &written) > 0);
    assert!(layout.refreshes(&both, "store", &written) > 0);
}

/// A linked worktree's branch lives in the common git directory, where another
/// checkout can move it without touching the worktree's own.
#[test]
fn shared_ref_change_reaches_the_superproject_of_a_linked_worktree() {
    let layout = Layout::new();
    layout.check_out_sub(Checkout::LinkedWorktree);
    layout.add_gitlink("outer", "sub");
    let registry = layout.watch(&["outer", "outer/sub"]);
    let branch = layout.path("source/.git/refs/heads/topic");
    layout.git("source", &["update-ref", "refs/heads/topic", "topic~1"]);
    assert!(layout.outer_status().starts_with("1 .M SC"));

    assert!(layout.refreshes(&registry, "outer", &[branch]) > 0);
}

/// A linked worktree checked out inside its own main checkout is no submodule.
#[test]
fn ref_change_in_a_linked_worktree_leaves_the_main_checkout_around_it_quiet() {
    let layout = Layout::new();
    layout.git("outer", &["worktree", "add", "-q", "--detach", "linked"]);
    let registry = layout.watch(&["outer", "outer/linked"]);
    let head = git_dir_of(&layout.path("outer/linked")).join("HEAD");

    let written = [head];
    assert_eq!(layout.refreshes(&registry, "outer/linked", &written), 1);
    assert_eq!(layout.refreshes(&registry, "outer", &written), 0);
}

/// An external git directory inside the superproject's own working tree: the
/// changed file must not be taken for the one path to scan there.
#[test]
fn superproject_refresh_names_the_submodule_not_a_file_of_its_git_dir() {
    let git_dir = Path::new("/gpy-links/outer/store/sub.git");
    let sub = Path::new("/gpy-links/outer/sub");
    let registry = linked_registry(
        &["/gpy-links/outer", "/gpy-links/outer/sub"],
        Arc::new(|_: &Path, _: &Path| Some(true)),
    );
    registry.register_external_gitdir(git_dir, sub);
    settle(&registry);

    let events = events_for(&registry, edit(), vec![git_dir.join("HEAD")]);
    let named: Vec<&[PathBuf]> = events
        .iter()
        .filter(|pending| pending.repo == Path::new("/gpy-links/outer"))
        .filter_map(|pending| match &pending.event {
            FileEvent::Git { paths } => paths.as_slice(),
            _ => None,
        })
        .collect();
    assert_eq!(named, [[sub.join(".git")]]);
}

/// The roots refreshed when events below `scope` were dropped.
fn rescanned(registry: &Arc<WatchRegistry>, scope: &Path) -> Vec<PathBuf> {
    let (callback, captured) = recording_callback();
    FileSystemWatcher::process_event(
        &Event::new(EventKind::Other)
            .set_flag(Flag::Rescan)
            .add_path(scope.to_path_buf()),
        &Arc::new(callback),
        registry,
        TEST_FOLLOWUP_DELAY,
        &no_op_scheduler(),
    );
    let roots = git_roots(&captured.lock().unwrap());
    settle(registry);
    roots
}

/// Dropped events name a directory at, below or above the git directory.
#[test]
fn events_dropped_in_an_external_git_dir_refresh_its_repository_and_superproject() {
    for how in [Checkout::SeparateGitDir, Checkout::LinkedWorktree] {
        let layout = Layout::new();
        let git_dir = layout.check_out_sub(how);
        layout.add_gitlink("outer", "sub");
        let registry = layout.watch(&["source", "outer", "outer/sub"]);

        let above = git_dir.parent().expect("parent").to_path_buf();
        for scope in [git_dir.clone(), git_dir.join("logs"), above] {
            let roots = rescanned(&registry, &scope);
            for wanted in ["outer/sub", "outer"] {
                assert!(
                    roots.contains(&layout.path(wanted)),
                    "{how:?}: dropped events in {} must refresh {wanted}, got: {roots:?}",
                    scope.display()
                );
            }
        }
    }
}

#[test]
fn events_dropped_below_git_modules_refresh_the_submodule_too() {
    let layout = Layout::new();
    layout.add_mid_with_leaf();
    let registry = layout.watch(&["outer/mid", "outer/mid/leaf"]);

    let roots = rescanned(&registry, &layout.path("outer/mid/.git/modules/leaf"));
    assert_eq!(
        roots,
        [layout.path("outer/mid"), layout.path("outer/mid/leaf")]
    );
}

/// Dropped events in one checkout's own metadata are not its siblings'; those
/// in shared metadata are everyone's.
#[test]
fn events_dropped_in_a_common_git_dir_refresh_the_worktrees_reading_it() {
    let layout = Layout::new();
    for name in ["one", "two"] {
        let path = layout.path(name);
        let path_arg = path.to_str().expect("utf-8 path");
        layout.git("source", &["worktree", "add", "-q", "-b", name, path_arg]);
    }
    let registry = layout.watch(&["source", "one", "two"]);
    let common = layout.path("source/.git");
    let all = ["one", "source", "two"].map(|name| layout.path(name));

    for shared in ["", "refs", "refs/heads", "info"] {
        assert_eq!(
            rescanned(&registry, &common.join(shared)),
            all,
            "dropped events in the common directory's `{shared}`"
        );
    }
    let own = git_dir_of(&layout.path("one"));
    assert_eq!(
        rescanned(&registry, &own),
        ["one", "source"].map(|name| layout.path(name))
    );
    assert_eq!(
        rescanned(&registry, &common.join("objects")),
        [layout.path("source")]
    );
}
