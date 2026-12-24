//! Integration tests for the old-layout directories `gpy setup` tells the user
//! to delete: only those no shell's GPY startup wiring loads any more.
//!
//! Every test seeds a pre-0.9 install in an isolated HOME and runs the real
//! `gpy` binary; nothing is ever deleted.

#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test code may panic on failure")]
#![allow(clippy::unwrap_used, reason = "test code may panic on failure")]

#[path = "common/setup_harness.rs"]
mod setup_harness;
#[path = "common/skip.rs"]
mod skip;

use setup_harness::{assert_ok, setup};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Output;
use tempfile::TempDir;

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Whether setup printed the command that deletes `dir`.
fn offers_removal(output: &Output, dir: &Path) -> bool {
    let command = format!("rm -rf '{}'", dir.display());
    stdout(output).lines().any(|line| line.trim() == command)
}

/// The line that says `dir` is kept, and why.
fn kept_line(output: &Output, dir: &Path) -> String {
    let text = stdout(output);
    let prefix = format!("{}: ", dir.display());
    text.lines()
        .find(|line| line.trim_start().starts_with(&prefix))
        .unwrap_or_else(|| panic!("{} must be listed as kept: {text}", dir.display()))
        .to_owned()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A pre-0.9 Zsh or Bash tree below `~/.config/gpy`; returns the tree.
fn old_tree(home: &Path, shell: &str) -> PathBuf {
    let tree = home.join(".config/gpy").join(shell);
    write(&tree.join(format!("gpy.{shell}")), "# old\n");
    tree
}

fn block(body: &str) -> String {
    format!("\n# >>> gpy-init >>>\n# GPY shell integration\n{body}\n# <<< gpy-init <<<\n")
}

fn source_line(tree: &Path) -> String {
    format!("source \"{}/gpy.zsh\"", tree.display())
}

#[test]
fn a_zsh_tree_still_wired_is_kept_until_zsh_is_migrated() {
    let home = TempDir::new().unwrap();
    let tree = old_tree(home.path(), "zsh");
    let unused = old_tree(home.path(), "bash");
    let zshrc = home.path().join(".zshrc");
    let text = format!("export A=1\n{}", block(&source_line(&tree)));
    write(&zshrc, &text);

    let output = setup(home.path(), &["--shell", "bash"]);

    assert_ok(&output);
    assert_eq!(fs::read_to_string(&zshrc).unwrap(), text);
    assert!(!offers_removal(&output, &tree), "{}", stdout(&output));
    assert!(offers_removal(&output, &unused), "{}", stdout(&output));
    let kept = kept_line(&output, &tree);
    assert!(kept.contains("gpy setup --shell zsh"), "{kept}");

    let migrated = setup(home.path(), &["--shell", "zsh"]);
    assert_ok(&migrated);
    assert!(offers_removal(&migrated, &tree), "{}", stdout(&migrated));
}

/// Before 0.9, Fish needed no block: `conf.d` autoloaded the tree and
/// `fish_prompt` was a link into it. Either alone keeps the tree in use.
#[test]
fn a_fish_tree_still_autoloaded_is_kept_until_fish_is_migrated() {
    for (with_loader, with_link) in [(true, false), (false, true), (true, true)] {
        let home = TempDir::new().unwrap();
        let fish = home.path().join(".config/fish");
        let tree = fish.join("gpy");
        write(&tree.join("functions/fish_prompt.fish"), "# old\n");
        write(&tree.join("conf.d/gpy_init.fish"), "# old\n");
        let loader = fish.join("conf.d/gpy_init.fish");
        if with_loader {
            write(&loader, "# old loader\n");
        }
        let prompt = fish.join("functions/fish_prompt.fish");
        if with_link {
            fs::create_dir_all(prompt.parent().unwrap()).unwrap();
            symlink(tree.join("functions/fish_prompt.fish"), &prompt).unwrap();
        }

        let output = setup(home.path(), &["--shell", "zsh"]);

        assert_ok(&output);
        assert_eq!(loader.is_file(), with_loader);
        assert_eq!(prompt.is_symlink(), with_link);
        assert!(!fish.join("config.fish").exists());
        assert!(!offers_removal(&output, &tree), "{}", stdout(&output));
        let kept = kept_line(&output, &tree);
        assert!(kept.contains("gpy setup --shell fish"), "{kept}");

        let migrated = setup(home.path(), &["--shell", "fish"]);
        assert_ok(&migrated);
        assert!(offers_removal(&migrated, &tree), "{}", stdout(&migrated));
    }
}

/// Setup leaves an edited or incomplete block alone, for the chosen shell as
/// for the others, so the tree it may load has to stay.
#[test]
fn a_tree_behind_an_edited_or_incomplete_block_is_kept() {
    for shell in ["zsh", "bash"] {
        let home = TempDir::new().unwrap();
        let tree = old_tree(home.path(), "zsh");
        let zshrc = home.path().join(".zshrc");
        let source = source_line(&tree);
        for text in [
            block(&format!("{source} # mine")),
            block("source ~/.config/gpy/zsh/gpy.zsh"),
            format!("# >>> gpy-init >>>\n# GPY shell integration\n{source}\n"),
        ] {
            write(&zshrc, &text);

            let output = setup(home.path(), &["--shell", shell]);

            assert_eq!(fs::read_to_string(&zshrc).unwrap(), text);
            assert!(!offers_removal(&output, &tree), "{}", stdout(&output));
            let kept = kept_line(&output, &tree);
            assert!(
                kept.contains("review") && kept.contains(&zshrc.display().to_string()),
                "{kept}"
            );
        }
    }
}

#[test]
fn a_tree_is_kept_when_the_startup_file_cannot_be_read() {
    if nix::unistd::Uid::effective().is_root() {
        skip::skip_test("root ignores file modes");
        return;
    }
    let home = TempDir::new().unwrap();
    let tree = old_tree(home.path(), "zsh");
    let zshrc = home.path().join(".zshrc");
    write(&zshrc, "export A=1\n");
    fs::set_permissions(&zshrc, fs::Permissions::from_mode(0o000)).unwrap();

    let output = setup(home.path(), &["--shell", "bash"]);

    assert_ok(&output);
    assert!(!offers_removal(&output, &tree), "{}", stdout(&output));
    assert!(kept_line(&output, &tree).contains("could not be read"));
}

/// `~/.zshenv` often sets `ZDOTDIR`, which a setup run from Bash cannot see:
/// a `~/.zshrc` without a block says nothing about the one Zsh reads.
#[test]
fn a_zsh_tree_is_kept_when_no_zshrc_with_a_block_was_found() {
    let home = TempDir::new().unwrap();
    let tree = old_tree(home.path(), "zsh");

    let output = setup(home.path(), &["--shell", "bash"]);

    assert_ok(&output);
    assert!(!offers_removal(&output, &tree), "{}", stdout(&output));
    assert!(kept_line(&output, &tree).contains("ZDOTDIR"));
}

/// The block names the new location, but a symlink there leads to the old tree.
#[test]
fn an_old_tree_the_data_root_links_to_is_kept() {
    let home = TempDir::new().unwrap();
    let tree = old_tree(home.path(), "zsh");
    let data = home.path().join(".local/share/gpy");
    fs::create_dir_all(&data).unwrap();
    symlink(&tree, data.join("zsh")).unwrap();

    let output = setup(home.path(), &["--shell", "zsh"]);

    assert_ok(&output);
    assert!(!offers_removal(&output, &tree), "{}", stdout(&output));
    kept_line(&output, &tree);
}
