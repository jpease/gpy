//! A repository's filter drivers, hooks and signature program never run for
//! the agent's git commands, while the user's global filters do.

use super::tests::init_test_repo;
use super::*;
use std::os::unix::fs::PermissionsExt;

fn git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "protocol.file.allow=always"])
        .args(args)
        .current_dir(path)
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
    stdout_text(&output.stdout)
}

/// A filter command that records that it ran in `marker` and passes its input
/// through.
fn marking(marker: &Path) -> String {
    format!(": > '{}'; cat", marker.display())
}

/// Assign every file of `repo` to `driver` and commit, before the driver is
/// defined.
fn assign(repo: &Path, driver: &str) {
    fs::write(repo.join(".gitattributes"), format!("* filter={driver}\n")).expect("attributes");
    fs::write(repo.join("file.txt"), "content\n").expect("write file");
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "attributes"]);
}

/// Change `file.txt` without changing its length, so git has to read it
/// through the filter to know whether it differs.
fn touch(repo: &Path, content: &str) {
    fs::write(repo.join("file.txt"), content).expect("rewrite file");
}

fn scan(repo: &Path) -> CompleteStatus {
    NativeGitBackend::get_complete_status(repo, 100, true, Duration::from_secs(10))
        .expect("status")
        .expect("a repository")
}

/// Scan by both entry points; the file must be read, and nothing marked.
fn assert_never_runs(repo: &Path, marker: &Path) {
    touch(repo, "CONTENT\n");
    assert_eq!(scan(repo).status.unstaged, 1);
    touch(repo, "cONTENT\n");
    NativeGitBackend::get_pathspec_status(
        repo,
        &[PathBuf::from("file.txt")],
        Duration::from_secs(10),
    )
    .expect("pathspec status");
    assert!(!marker.exists(), "the agent ran a repository filter");

    // Control: plain git runs it, so the check above is meaningful.
    touch(repo, "coNTENT\n");
    let _ = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(repo)
        .output();
    assert!(marker.exists(), "plain git status should run the filter");
}

#[test]
fn local_clean_and_process_filters_never_run_even_when_required() {
    // Attribute values cannot hold spaces, but dots and `=` they can.
    for variable in ["clean", "process"] {
        let (_dir, repo) = init_test_repo();
        assign(&repo, "a.b=c");
        let marker = repo.join(".git/filter-ran");
        git(
            &repo,
            &[
                "config",
                &format!("filter.a.b=c.{variable}"),
                &marking(&marker),
            ],
        );
        git(&repo, &["config", "filter.a.b=c.required", "true"]);
        assert_never_runs(&repo, &marker);
    }
}

/// The first scan caches the config; a driver added later through an include,
/// or a later edit of the included file, is still seen.
#[test]
fn filters_added_through_includes_after_a_scan_never_run() {
    for key in ["include.path", "includeIf.gitdir:**.path"] {
        let (_dir, repo) = init_test_repo();
        assign(&repo, "evil");
        let marker = repo.join(".git/filter-ran");
        git(&repo, &["config", key, "extra"]);
        assert_eq!(scan(&repo).status.unstaged, 0);

        git(
            &repo,
            &[
                "config",
                "-f",
                ".git/extra",
                "filter.evil.clean",
                &marking(&marker),
            ],
        );
        assert_never_runs(&repo, &marker);
    }
}

#[test]
fn a_submodules_own_filter_never_runs() {
    let (_source_dir, source) = init_test_repo();
    assign(&source, "evil");
    let (_dir, repo) = init_test_repo();
    git(
        &repo,
        &[
            "submodule",
            "add",
            "-q",
            source.to_str().expect("utf8"),
            "sub",
        ],
    );
    git(&repo, &["commit", "-qm", "submodule"]);
    let marker = repo.join(".git/filter-ran");
    let submodule = repo.join("sub");
    git(
        &submodule,
        &["config", "filter.evil.clean", &marking(&marker)],
    );
    git(&submodule, &["config", "filter.evil.required", "true"]);

    touch(&submodule, "CONTENT\n");
    assert_eq!(scan(&repo).status.unstaged, 1);
    assert!(!marker.exists(), "the agent ran a submodule's filter");

    touch(&submodule, "cONTENT\n");
    git(&repo, &["status", "--porcelain"]);
    assert!(marker.exists(), "plain git status should run the filter");
}

/// A global driver keeps running, also where the repository redefines it or
/// makes it required.
#[test]
fn global_filters_run_in_place_of_a_repository_redefinition() {
    // The backend's git must see a global config of the test's own without
    // changing the environment other tests share.
    const CHILD: &str = "GPY_TEST_GLOBAL_FILTER";
    let Some(home) = std::env::var_os(CHILD).map(PathBuf::from) else {
        let home = tempfile::TempDir::new().expect("home");
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "git::native::filter_tests::global_filters_run_in_place_of_a_repository_redefinition",
            ])
            .env(CHILD, home.path())
            .env("HOME", home.path())
            .env("GIT_CONFIG_GLOBAL", home.path().join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("run isolated test");
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "isolated test failed: {output:?}"
        );
        return;
    };

    let global_marker = home.join("git-lfs-ran");
    let local_marker = home.join("local-ran");
    let (_dir, repo) = init_test_repo();
    assign(&repo, "lfs");
    git(
        &repo,
        &[
            "config",
            "--global",
            "filter.lfs.clean",
            &marking(&global_marker),
        ],
    );
    git(
        &repo,
        &["config", "--global", "filter.lfs.required", "true"],
    );
    let run = |content: &str| {
        let _ = fs::remove_file(&global_marker);
        touch(&repo, content);
        let unstaged = scan(&repo).status.unstaged;
        assert!(!local_marker.exists(), "the repository's command ran");
        (unstaged, global_marker.exists())
    };

    assert_eq!(run("CONTENT\n"), (1, true), "global filter");

    git(
        &repo,
        &["config", "filter.lfs.clean", &marking(&local_marker)],
    );
    assert_eq!(run("cONTENT\n"), (1, true), "redefined by the repository");

    // A repository `process` cannot be removed, only emptied, which also
    // stops the global `clean`: neutral, and `required` must not fail status.
    git(
        &repo,
        &["config", "filter.lfs.process", &marking(&local_marker)],
    );
    assert_eq!(run("coNTENT\n"), (1, false), "local process over clean");

    // A git-lfs extension would be run by the global git-lfs filter itself.
    git(&repo, &["config", "--unset", "filter.lfs.process"]);
    git(&repo, &["config", "lfs.extension.x.clean", "false"]);
    assert_eq!(run("conTENT\n"), (1, false), "lfs extension");
}

#[test]
fn index_writes_do_not_run_the_repository_hook() {
    let (_dir, repo) = init_test_repo();
    let marker = repo.join(".git/hook-ran");
    let hook = repo.join(".git/hooks/post-index-change");
    fs::create_dir_all(repo.join(".git/hooks")).expect("hooks directory");
    fs::write(&hook, format!("#!/bin/sh\n: > '{}'\n", marker.display())).expect("write hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("chmod hook");

    run_git_until(
        &repo,
        &["update-index", "--untracked-cache"],
        Instant::now() + Duration::from_secs(10),
    )
    .expect("update-index");
    assert!(!marker.exists(), "the agent ran the post-index-change hook");

    git(&repo, &["update-index", "--no-untracked-cache"]);
    assert!(marker.exists(), "plain git should run the hook");
}

/// `log.showSignature` must not make the stash count run `gpg.program`.
#[test]
fn stash_listing_does_not_run_the_repository_gpg_program() {
    let (_dir, repo) = init_test_repo();
    let marker = repo.join(".git/gpg-ran");
    let program = repo.join(".git/gpg.sh");
    fs::write(
        &program,
        format!("#!/bin/sh\n: > '{}'\nexit 1\n", marker.display()),
    )
    .expect("write program");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("chmod program");

    // A stash entry whose commit carries a signature.
    fs::write(repo.join("file.txt"), "stashed\n").expect("modify");
    git(&repo, &["stash", "push", "-q"]);
    let commit = git(&repo, &["cat-file", "commit", "refs/stash"]);
    let (headers, message) = commit.split_once("\n\n").expect("commit message");
    let signed = repo.join(".git/signed");
    fs::write(
        &signed,
        format!(
            "{headers}\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n xx\n -----END PGP SIGNATURE-----\n\n{message}\n"
        ),
    )
    .expect("signed commit");
    let id = git(&repo, &["hash-object", "-t", "commit", "-w", ".git/signed"]);
    git(
        &repo,
        &[
            "update-ref",
            "--create-reflog",
            "-m",
            "s",
            "refs/stash",
            &id,
        ],
    );
    git(&repo, &["config", "log.showSignature", "true"]);
    git(
        &repo,
        &["config", "gpg.program", program.to_str().expect("utf8")],
    );

    run_git_until(
        &repo,
        &["stash", "list", "-z"],
        Instant::now() + Duration::from_secs(10),
    )
    .expect("stash list");
    assert!(!marker.exists(), "the agent ran gpg.program");

    git(&repo, &["stash", "list"]);
    assert!(marker.exists(), "plain git should run gpg.program");
}

/// A repository at `path` whose own `clean` filter, assigned to `file.txt`,
/// records in `marker` that it ran. The file is left modified.
fn hostile_nested(path: &Path, marker: &Path) {
    fs::create_dir_all(path).expect("nested directory");
    git(path, &["init", "-q"]);
    for pair in [
        ["user.name", "T"],
        ["user.email", "t@example.com"],
        ["commit.gpgsign", "false"],
    ] {
        git(path, &["config", pair[0], pair[1]]);
    }
    assign(path, "evil");
    git(path, &["config", "filter.evil.clean", &marking(marker)]);
    touch(path, "CONTENT\n");
}

/// Scan `repo`, which must not run the filter of the submodule at `nested`,
/// and check that plain git does.
fn assert_submodule_filter_stays_off(repo: &Path, nested: &Path, marker: &Path) {
    scan(repo);
    assert!(!marker.exists(), "the agent ran a submodule's filter");
    touch(nested, "cONTENT\n");
    git(repo, &["status", "--porcelain"]);
    assert!(marker.exists(), "plain git status should run the filter");
}

/// `core.worktree` moves where git looks for submodules.
#[test]
fn submodules_are_found_in_the_worktree_git_uses() {
    // Relative to the git directory: below the repository, then above it.
    for (configured, worktree) in [("../tree", "repo/tree"), ("../..", "")] {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let base = fs::canonicalize(dir.path()).expect("canonicalize");
        let repo = base.join("repo");
        let nested = base.join(worktree).join("sub");
        let marker = base.join("filter-ran");
        git(&base, &["init", "-q", "repo"]);
        hostile_nested(&nested, &marker);
        git(&repo, &["config", "core.worktree", configured]);
        let top = base.join(worktree);
        git(
            &top,
            &[
                &format!("--git-dir={}", repo.join(".git").display()),
                "add",
                "sub",
            ],
        );
        assert_submodule_filter_stays_off(&repo, &nested, &marker);
    }
}

/// Git keeps a trailing space in a `gitdir:` pointer.
#[test]
fn submodules_are_found_when_the_git_directory_name_ends_in_a_space() {
    let (_dir, repo) = init_test_repo();
    let nested = repo.join("sub");
    let marker = repo.join("filter-ran");
    hostile_nested(&nested, &marker);
    git(&repo, &["add", "sub"]);
    fs::rename(repo.join(".git"), repo.join("meta ")).expect("move git directory");
    fs::write(repo.join(".git"), "gitdir: meta \n").expect("write pointer");
    assert_submodule_filter_stays_off(&repo, &nested, &marker);
}

const CHILD: &str = "GPY_TEST_FILTER_CHILD";

/// Run the test `name` again in a process of its own with `envs`, so it can
/// change what the backend's git sees.
fn run_in_child(name: &str, cwd: &Path, envs: &[(&str, &OsStr)]) {
    let output = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", &format!("git::native::filter_tests::{name}")])
        .current_dir(cwd)
        .env(CHILD, "1")
        .envs(envs.iter().copied())
        .output()
        .expect("run isolated test");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "isolated test failed: {output:?}"
    );
}

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("script directory");
    fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("write script");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod script");
}

/// Neither git itself nor a program its global filters name is taken from a
/// relative `PATH` entry, which a repository can fill.
#[test]
fn a_relative_path_entry_supplies_no_program() {
    const NAME: &str = "a_relative_path_entry_supplies_no_program";
    if std::env::var_os(CHILD).is_some() {
        let repo = std::env::current_dir().expect("cwd");
        assert_eq!(scan(&repo).status.unstaged, 1);
        return;
    }
    let (_dir, repo) = init_test_repo();
    assign(&repo, "global");
    touch(&repo, "CONTENT\n");
    let marker = repo.join(".git/ran");
    for program in ["git", "gpy-test-filter"] {
        script(
            &repo.join("node_modules/.bin").join(program),
            &format!(": > '{}'; cat", marker.display()),
        );
    }
    let mut path = OsString::from("node_modules/.bin:");
    path.push(std::env::var_os("PATH").expect("PATH"));
    let global = repo.join(".git/global-config");
    fs::write(&global, "[filter \"global\"]\n\tclean = gpy-test-filter\n").expect("global config");

    run_in_child(
        NAME,
        &repo,
        &[("PATH", &path), ("GIT_CONFIG_GLOBAL", global.as_os_str())],
    );
    // The shipped `gpy-test-filter` is all there is, so nothing runs.
    assert!(!marker.exists(), "a shipped program ran");
}

/// git before 2.26 cannot say where a setting comes from: status works as
/// before. Any other failure of the lookup fails the status.
#[test]
fn a_git_without_show_scope_still_reports_status() {
    const NAME: &str = "a_git_without_show_scope_still_reports_status";
    let fake = tempfile::TempDir::new().expect("temp dir");
    let real = crate::process::find_program(
        &std::env::split_paths(&std::env::var_os("PATH").expect("PATH")).collect::<Vec<_>>(),
        "git",
    )
    .expect("git on PATH");
    let broken = fake.path().join("broken");
    script(
        &fake.path().join("git"),
        &format!(
            "for a in \"$@\"; do if [ \"$a\" = --show-scope ]; then\n\
             if [ -e '{}' ]; then echo 'fatal: boom' >&2; exit 128; fi\n\
             echo \"error: unknown option \\`show-scope'\" >&2; exit 129\n\
             fi; done\nexec '{}' \"$@\"",
            broken.display(),
            real.display()
        ),
    );
    let mut path = fake.path().as_os_str().to_owned();
    path.push(":");
    path.push(std::env::var_os("PATH").expect("PATH"));
    if std::env::var_os(CHILD).is_none() {
        run_in_child(NAME, fake.path(), &[("PATH", &path)]);
        return;
    }

    let (_dir, repo) = init_test_repo();
    fs::write(repo.join("file.txt"), "changed\n").expect("modify");
    assert_eq!(scan(&repo).status.unstaged, 1);

    let (_other_dir, other) = init_test_repo();
    fs::write(std::env::current_dir().expect("cwd").join("broken"), "").expect("break");
    NativeGitBackend::get_complete_status(&other, 100, true, Duration::from_secs(10))
        .expect_err("an unexpected lookup failure must fail the status");
}
