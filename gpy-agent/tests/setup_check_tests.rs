//! Integration tests for `gpy setup --check`: it validates the source tree and
//! the install path, and writes nothing.

#![cfg(unix)]
#![allow(clippy::expect_used)]
#![allow(clippy::unwrap_used)]

#[path = "common/setup_harness.rs"]
mod setup_harness;

use setup_harness::{assert_ok, repo_root, setup};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for dirent in fs::read_dir(from).unwrap() {
        let entry = dirent.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A source root holding the three shell trees and nothing else.
fn complete_tree() -> TempDir {
    let source = TempDir::new().unwrap();
    for shell in ["fish", "zsh", "bash"] {
        copy_dir(&repo_root().join(shell), &source.path().join(shell));
    }
    source
}

fn check_from(source: &Path, home: &Path, shell: &str, xdg_data_home: Option<&Path>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_gpy"));
    cmd.args(["setup", "--check", "--shell", shell, "--from"])
        .arg(source)
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default());
    // `env_clear` drops the profile path cargo-llvm-cov exports; without it an
    // instrumented child writes `default_*.profraw` into its cwd (the temp HOME).
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    if let Some(dir) = xdg_data_home {
        cmd.env("XDG_DATA_HOME", dir);
    }
    cmd.output().expect("failed to spawn gpy setup --check")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Every entry below `root` with its mode and its bytes (a symlink's target),
/// so two snapshots differ on any change, permissions included.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let meta = fs::symlink_metadata(&path).unwrap();
        let bytes = if meta.is_symlink() {
            fs::read_link(&path)
                .unwrap()
                .into_os_string()
                .into_encoded_bytes()
        } else if meta.is_dir() {
            pending.extend(
                fs::read_dir(&path)
                    .unwrap()
                    .map(|entry| entry.unwrap().path()),
            );
            Vec::new()
        } else {
            fs::read(&path).unwrap()
        };
        found.insert(path, (meta.permissions().mode(), bytes));
    }
    found
}

/// `gpy setup --check` refuses and changes nothing in `home` or `source`;
/// `gpy setup` then gives the same error.
fn assert_check_refuses_like_setup(home: &Path, source: &Path, shell: &str, names: &Path) {
    let before = (snapshot(home), snapshot(source));

    let check = check_from(source, home, shell, None);

    assert_eq!(check.status.code(), Some(1_i32), "{shell}: {check:?}");
    let error = stderr(&check);
    assert!(error.contains(&names.display().to_string()), "{error}");
    assert_eq!((snapshot(home), snapshot(source)), before, "{shell}");

    let real = Command::new(env!("CARGO_BIN_EXE_gpy"))
        .args(["setup", "--non-interactive", "--shell", shell, "--from"])
        .arg(source)
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GPY_NERD_FONT", "0")
        .output()
        .expect("failed to spawn gpy setup");
    assert!(!real.status.success(), "{real:?}");
    assert_eq!(stderr(&real), error, "{shell}");
}

#[test]
fn check_passes_for_a_complete_tree() {
    let home = TempDir::new().unwrap();
    let source = complete_tree();
    for shell in ["fish", "zsh", "bash"] {
        let output = check_from(source.path(), home.path(), shell, None);
        assert_ok(&output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("ok: "), "{stdout}");
        assert!(stdout.contains(shell), "{stdout}");
    }
}

#[test]
fn check_names_the_first_missing_file() {
    let home = TempDir::new().unwrap();
    let cases = [
        ("fish", "fish/functions/fish_prompt.fish"),
        ("fish", "fish/completions/gpy-dynamic.fish"),
        ("zsh", "zsh/gpy.zsh"),
        ("bash", "bash/gpy.bash"),
    ];
    for (shell, missing) in cases {
        let source = complete_tree();
        fs::remove_file(source.path().join(missing)).unwrap();

        let output = check_from(source.path(), home.path(), shell, None);

        assert!(!output.status.success(), "{shell} without {missing}");
        let err = stderr(&output);
        assert!(err.contains(&format!("has no {missing}")), "{err}");
        assert!(err.contains("--from"), "{err}");
    }
}

#[test]
fn check_refuses_an_unsourceable_install_path() {
    let home = TempDir::new().unwrap();
    let source = complete_tree();
    for hostile in ["quo\"te", "dol$lar", "back`tick", "back\\slash"] {
        let data_home = home.path().join(hostile);

        let output = check_from(source.path(), home.path(), "bash", Some(&data_home));

        assert!(!output.status.success(), "{hostile} must be refused");
        assert!(stderr(&output).contains("cannot be sourced"), "{hostile}");
    }
}

#[test]
fn check_writes_nothing() {
    let home = TempDir::new().unwrap();
    let source = complete_tree();
    let before = snapshot(home.path());
    let source_before = snapshot(source.path());

    assert_ok(&check_from(source.path(), home.path(), "fish", None));
    assert_ok(&setup(home.path(), &["--check", "--shell", "zsh"]));

    assert_eq!(snapshot(home.path()), before);
    assert_eq!(snapshot(source.path()), source_before);
}

#[test]
fn check_refuses_a_symlinked_bundled_plugins_target() {
    let home = TempDir::new().unwrap();
    let source = complete_tree();
    copy_dir(&repo_root().join("plugins"), &source.path().join("plugins"));
    let mine = home.path().join("mine");
    fs::create_dir_all(&mine).unwrap();
    fs::write(mine.join("mine.txt"), "mine\n").unwrap();
    let data = home.path().join(".local/share/gpy");
    fs::create_dir_all(&data).unwrap();
    symlink(&mine, data.join("plugins")).unwrap();

    assert_check_refuses_like_setup(home.path(), source.path(), "zsh", &data.join("plugins"));
}

#[test]
fn check_refuses_a_target_of_the_chosen_shell_that_aliases_the_source() {
    for (shell, target, aliased) in [
        ("zsh", ".local/share/gpy/zsh", "zsh"),
        ("bash", ".local/share/gpy/bash", "bash"),
        ("fish", ".local/share/gpy/fish", "fish"),
        ("fish", ".config/fish/completions", "fish/completions"),
    ] {
        let home = TempDir::new().unwrap();
        let source = complete_tree();
        let link = home.path().join(target);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(source.path().join(aliased), &link).unwrap();

        assert_check_refuses_like_setup(home.path(), source.path(), shell, &link);
    }
}

/// Setup only warns about another shell's target, so the check must pass.
#[test]
fn check_ignores_a_target_of_another_shell_that_aliases_the_source() {
    let home = TempDir::new().unwrap();
    let source = complete_tree();
    let data = home.path().join(".local/share/gpy");
    fs::create_dir_all(&data).unwrap();
    symlink(source.path().join("bash"), data.join("bash")).unwrap();

    assert_ok(&check_from(source.path(), home.path(), "zsh", None));
}

/// The installed tree as its own source copies nothing, so the overlap guard
/// does not apply; the check also leaves a shared data root's mode alone.
#[test]
fn check_passes_for_an_existing_install_and_in_place() {
    let home = TempDir::new().unwrap();
    assert_ok(&setup(home.path(), &["--shell", "zsh"]));
    let data = home.path().join(".local/share/gpy");
    fs::set_permissions(&data, fs::Permissions::from_mode(0o775)).unwrap();
    let before = snapshot(home.path());

    assert_ok(&check_from(&repo_root(), home.path(), "zsh", None));
    assert_ok(&check_from(&data, home.path(), "zsh", None));

    assert_eq!(snapshot(home.path()), before);
}

/// Setup finds a file in place of a directory only when it swaps the new files
/// in, which is after an installer has replaced the binaries.
#[test]
fn check_refuses_a_target_that_is_not_a_directory() {
    for (shell, target) in [
        ("zsh", ".local/share/gpy/zsh"),
        ("bash", ".local/share/gpy/bash"),
        ("fish", ".local/share/gpy/fish"),
        ("fish", ".config/fish/completions"),
        ("zsh", ".local/share/gpy/plugins"),
    ] {
        let home = TempDir::new().unwrap();
        let source = complete_tree();
        copy_dir(&repo_root().join("plugins"), &source.path().join("plugins"));
        let file = home.path().join(target);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "mine\n").unwrap();

        assert_check_refuses_like_setup(home.path(), source.path(), shell, &file);

        let error = stderr(&check_from(source.path(), home.path(), shell, None));
        assert!(error.contains("exists and is not a directory"), "{error}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
    }
}

/// Another shell's target that is a file is a warning in setup.
#[test]
fn check_ignores_a_target_of_another_shell_that_is_not_a_directory() {
    let home = TempDir::new().unwrap();
    let data = home.path().join(".local/share/gpy");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("bash"), "mine\n").unwrap();

    assert_ok(&check_from(&repo_root(), home.path(), "zsh", None));
    assert_ok(&setup(home.path(), &["--shell", "zsh"]));
    assert_eq!(fs::read_to_string(data.join("bash")).unwrap(), "mine\n");
}
