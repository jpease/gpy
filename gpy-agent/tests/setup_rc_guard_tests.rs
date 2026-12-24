//! Integration tests for the rc block `gpy setup --shell bash` writes: it loads
//! GPY only in interactive Bash, the login loader is inert outside Bash, and
//! blocks written by earlier releases are upgraded in place.
//!
//! Drives the real `gpy` binary against an isolated HOME, then starts real
//! `bash` and `dash` login shells in it.

#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test code may panic on failure")]
#![allow(clippy::unwrap_used, reason = "test code may panic on failure")]

#[path = "common/setup_harness.rs"]
mod setup_harness;
#[path = "common/skip.rs"]
mod skip;

use setup_harness::{assert_ok, block_count, setup};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const LEGACY_LOADER: &str = "[ -f \"$HOME/.bashrc\" ] && . \"$HOME/.bashrc\"";
/// The loader up to 0.16.1: silent in `sh`, but without a re-entry check.
const REENTRANT_LOADER: &str =
    "[ -n \"${BASH_VERSION:-}\" ] && [ -f \"$HOME/.bashrc\" ] && . \"$HOME/.bashrc\"";
const GUARDED_LOADER: &str = "[ -n \"${BASH_VERSION:-}\" ] && [ -f \"$HOME/.bashrc\" ] && \
     case \":${BASH_SOURCE[*]}\" in *\"/.bashrc\"*) ;; *) . \"$HOME/.bashrc\" ;; esac";

fn gpy_bash(home: &Path) -> String {
    home.join(".local/share/gpy/bash/gpy.bash")
        .display()
        .to_string()
}

/// A GPY block as an earlier release wrote it.
fn block(header: &str, body: &str) -> String {
    format!("\n# >>> gpy-init >>>\n# {header}\n{body}\n# <<< gpy-init <<<\n")
}

fn guarded_rc_body(home: &Path) -> String {
    format!(
        "case $- in\n    *i*) source \"{}\" ;;\nesac",
        gpy_bash(home)
    )
}

fn bash_login(home: &Path, interactive: bool) -> Output {
    let mut command = Command::new("bash");
    command.arg("--login");
    if interactive {
        command.arg("-i");
    }
    command
        .args([
            "-c",
            "declare -F __gpy_precmd >/dev/null && echo loaded || echo absent",
        ])
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GPY_AGENT_ENABLED", "0")
        .env("GPY_AGENT_SUPERVISOR_ENABLED", "0")
        .output()
        .expect("failed to spawn bash")
}

fn stdout_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn dash_login(home: &Path) -> Output {
    Command::new("dash")
        .args(["-l", "-c", "echo ok"])
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .output()
        .expect("failed to spawn dash")
}

fn dash_is_missing() -> bool {
    Command::new("dash").args(["-c", "true"]).output().is_err()
}

fn assert_silent_ok(output: &Output) {
    assert_eq!(stdout_of(output), "ok");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn bash_setup_does_not_load_gpy_in_a_non_interactive_login_shell() {
    let home = TempDir::new().unwrap();
    assert_ok(&setup(home.path(), &["--shell", "bash"]));

    assert_eq!(stdout_of(&bash_login(home.path(), false)), "absent");
}

#[test]
fn bash_setup_loads_gpy_in_an_interactive_login_shell() {
    let home = TempDir::new().unwrap();
    assert_ok(&setup(home.path(), &["--shell", "bash"]));

    assert_eq!(stdout_of(&bash_login(home.path(), true)), "loaded");
}

#[test]
fn bash_login_loader_is_inert_in_sh() {
    if dash_is_missing() {
        skip::skip_test("dash not found in PATH");
        return;
    }
    let home = TempDir::new().unwrap();
    assert_ok(&setup(home.path(), &["--shell", "bash"]));

    assert_silent_ok(&dash_login(home.path()));
}

#[test]
fn setup_upgrades_an_unguarded_bash_block_in_place() {
    let home = TempDir::new().unwrap();
    let legacy = block(
        "GPY shell integration",
        &format!("source \"{}\"", gpy_bash(home.path())),
    );
    let rc = home.path().join(".bashrc");
    fs::write(&rc, format!("export A=1\n{legacy}alias b=2\n")).unwrap();

    let output = setup(home.path(), &["--shell", "bash"]);
    assert_ok(&output);

    let upgraded = block("GPY shell integration", &guarded_rc_body(home.path()));
    assert_eq!(
        fs::read_to_string(&rc).unwrap(),
        format!("export A=1\n{upgraded}alias b=2\n")
    );
    assert_eq!(block_count(&rc), 1);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("Updated the GPY block in"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_ok(&setup(home.path(), &["--shell", "bash"]));
    assert_eq!(block_count(&rc), 1);
}

#[test]
fn setup_upgrades_an_unguarded_login_loader_in_place() {
    let home = TempDir::new().unwrap();
    let legacy = block("GPY: load ~/.bashrc in login shells", LEGACY_LOADER);
    let profile = home.path().join(".profile");
    fs::write(&profile, format!("export A=1\n{legacy}echo done\n")).unwrap();

    assert_ok(&setup(home.path(), &["--shell", "bash"]));

    let upgraded = block("GPY: load ~/.bashrc in login shells", GUARDED_LOADER);
    assert_eq!(
        fs::read_to_string(&profile).unwrap(),
        format!("export A=1\n{upgraded}echo done\n")
    );
    if dash_is_missing() {
        skip::skip_test("dash not found in PATH");
        return;
    }
    let output = dash_login(home.path());
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn setup_upgrades_the_reentrant_login_loader_in_place() {
    let home = TempDir::new().unwrap();
    let old = block("GPY: load ~/.bashrc in login shells", REENTRANT_LOADER);
    let profile = home.path().join(".bash_profile");
    fs::write(&profile, format!("export A=1\n{old}echo done\n")).unwrap();

    let output = setup(home.path(), &["--shell", "bash"]);
    assert_ok(&output);

    let upgraded = block("GPY: load ~/.bashrc in login shells", GUARDED_LOADER);
    assert_eq!(
        fs::read_to_string(&profile).unwrap(),
        format!("export A=1\n{upgraded}echo done\n")
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("to the current login loader"), "{stdout}");
}

/// A `.bashrc` that sources the login file (as `mathiasbynens/dotfiles` does)
/// must not send the login loader round in circles until Bash crashes.
#[test]
fn bash_starts_when_bashrc_sources_the_login_file() {
    for login in [".bash_profile", ".bash_login", ".profile"] {
        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join(".bashrc"),
            format!(
                "GPY_TEST_BASHRC_RUNS=$((${{GPY_TEST_BASHRC_RUNS:-0}} + 1))\n\
                 [ -n \"$PS1\" ] && . ~/{login}\n"
            ),
        )
        .unwrap();
        fs::write(home.path().join(login), "export EDITOR=vi\n").unwrap();
        assert_ok(&setup(home.path(), &["--shell", "bash"]));
        assert_eq!(block_count(&home.path().join(login)), 1, "{login}");

        for flags in [&["-i"][..], &["--login", "-i"][..]] {
            let output = Command::new("bash")
                .args(flags)
                .args([
                    "-c",
                    "declare -F __gpy_precmd >/dev/null && echo \"loaded $GPY_TEST_BASHRC_RUNS\"",
                ])
                .current_dir(home.path())
                .env_clear()
                .env("HOME", home.path())
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("GPY_AGENT_ENABLED", "0")
                .env("GPY_AGENT_SUPERVISOR_ENABLED", "0")
                .output()
                .expect("failed to spawn bash");
            assert!(
                output.status.success(),
                "{login} {flags:?}: {}",
                output.status
            );
            assert_eq!(stdout_of(&output), "loaded 1", "{login} {flags:?}");
        }
    }
}

#[test]
fn non_interactive_bash_login_shell_still_runs_bashrc_through_the_loader() {
    let home = TempDir::new().unwrap();
    fs::write(
        home.path().join(".bashrc"),
        "GPY_TEST_BASHRC_RUNS=$((${GPY_TEST_BASHRC_RUNS:-0} + 1))\n",
    )
    .unwrap();
    assert_ok(&setup(home.path(), &["--shell", "bash"]));

    let output = Command::new("bash")
        .args(["--login", "-c", "printf %s \"${GPY_TEST_BASHRC_RUNS:-0}\""])
        .current_dir(home.path())
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .output()
        .expect("failed to spawn bash");

    assert_eq!(stdout_of(&output), "1");
}

#[test]
fn setup_leaves_an_edited_gpy_block_alone() {
    let home = TempDir::new().unwrap();
    let edited = block(
        "GPY shell integration",
        &format!("source \"{}\" # mine", gpy_bash(home.path())),
    );
    let rc = home.path().join(".bashrc");
    fs::write(&rc, format!("export A=1\n{edited}")).unwrap();
    let before = fs::read(&rc).unwrap();

    let output = setup(home.path(), &["--shell", "bash"]);
    assert_ok(&output);

    assert_eq!(fs::read(&rc).unwrap(), before);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("left unchanged"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn setup_exits_zero_and_warns_when_a_legacy_block_cannot_be_upgraded() {
    if nix::unistd::Uid::effective().is_root() {
        skip::skip_test("root ignores directory modes");
        return;
    }
    let home = TempDir::new().unwrap();
    // The first run leaves the guarded loader in ~/.profile and ~/.config in place.
    assert_ok(&setup(home.path(), &["--shell", "bash"]));
    fs::remove_file(home.path().join(".bashrc")).unwrap();

    let away = TempDir::new().unwrap();
    let target = away.path().join("bashrc");
    let legacy = block(
        "GPY shell integration",
        &format!("source \"{}\"", gpy_bash(home.path())),
    );
    fs::write(&target, &legacy).unwrap();
    std::os::unix::fs::symlink(&target, home.path().join(".bashrc")).unwrap();
    fs::set_permissions(away.path(), fs::Permissions::from_mode(0o555)).unwrap();

    let output = setup(home.path(), &["--shell", "bash"]);
    let after = fs::read_to_string(&target).unwrap();
    fs::set_permissions(away.path(), fs::Permissions::from_mode(0o755)).unwrap();

    assert_ok(&output);
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        combined.contains("warn: could not update the GPY block in"),
        "{combined}"
    );
    assert_eq!(after, legacy);
}

fn block_count_bytes(rc: &Path) -> usize {
    String::from_utf8_lossy(&fs::read(rc).unwrap())
        .matches("# >>> gpy-init >>>")
        .count()
}

#[test]
fn setup_appends_to_a_non_utf8_bashrc_and_profile() {
    let home = TempDir::new().unwrap();
    let bashrc = home.path().join(".bashrc");
    let profile = home.path().join(".profile");
    let original = b"export A=1 # caf\xe9\n";
    fs::write(&bashrc, original).unwrap();
    fs::write(&profile, b"# caf\xe9\n[ -f ~/.bashrc ] && . ~/.bashrc\n").unwrap();

    assert_ok(&setup(home.path(), &["--shell", "bash"]));

    assert_eq!(block_count_bytes(&bashrc), 1);
    assert!(fs::read(&bashrc).unwrap().starts_with(original));
    assert_eq!(block_count_bytes(&profile), 0);
}

#[test]
fn setup_leaves_a_crlf_current_block_alone() {
    let home = TempDir::new().unwrap();
    let rc = home.path().join(".bashrc");
    let text = block("GPY shell integration", &guarded_rc_body(home.path())).replace('\n', "\r\n");
    fs::write(&rc, &text).unwrap();

    let output = setup(home.path(), &["--shell", "bash"]);

    assert_ok(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains("differs from the current text"),
        "{stdout}"
    );
    assert_eq!(fs::read(&rc).unwrap(), text.as_bytes());
}

#[test]
fn setup_next_steps_quotes_the_rc_path() {
    let parent = TempDir::new().unwrap();
    let home = parent.path().join("my home");
    fs::create_dir_all(&home).unwrap();

    let output = setup(&home, &["--shell", "bash"]);

    assert_ok(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let expected = format!("source '{}'", home.join(".bashrc").display());
    assert!(stdout.contains(&expected), "{stdout}");
}

#[test]
fn fish_setup_repoints_a_block_that_sources_the_pre_0_9_tree() {
    let home = TempDir::new().unwrap();
    let fish = |tree: &str| {
        format!(
            "if status is-interactive\n    source \"{}/{tree}/conf.d/gpy_init.fish\"\nend",
            home.path().display()
        )
    };
    let legacy = block("GPY Prompt Enhancement", &fish(".config/fish/gpy"));
    let config = home.path().join(".config/fish/config.fish");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, format!("set -x A 1\n{legacy}")).unwrap();

    let output = setup(home.path(), &["--shell", "fish"]);
    assert_ok(&output);

    let text = fs::read_to_string(&config).unwrap();
    assert!(
        text.contains(&fish(".local/share/gpy/fish")) && !text.contains(".config/fish/gpy/"),
        "{text}"
    );
    assert!(text.starts_with("set -x A 1\n"), "{text}");
    assert_eq!(block_count(&config), 1);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("Updated the GPY block in"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn zsh_and_bash_setup_repoint_a_block_that_sources_the_pre_0_9_tree() {
    for (shell, rc_name, old, new) in [
        (
            "zsh",
            ".zshrc",
            ".config/gpy/zsh/gpy.zsh",
            "source \".local/share/gpy/zsh/gpy.zsh\"",
        ),
        (
            "bash",
            ".bashrc",
            ".config/gpy/bash/gpy.bash",
            "*i*) source \".local/share/gpy/bash/gpy.bash\" ;;",
        ),
    ] {
        let home = TempDir::new().unwrap();
        let prefix = format!("{}/", home.path().display());
        let legacy = block(
            "GPY shell integration",
            &format!("source \"{prefix}{old}\""),
        );
        let rc = home.path().join(rc_name);
        fs::write(&rc, format!("export A=1\n{legacy}")).unwrap();

        let output = setup(home.path(), &["--shell", shell]);
        assert_ok(&output);

        let text = fs::read_to_string(&rc).unwrap().replace(&prefix, "");
        assert!(text.contains(new) && !text.contains(old), "{shell}: {text}");
        assert!(text.starts_with("export A=1\n"), "{shell}: {text}");
        assert_eq!(block_count(&rc), 1, "{shell}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("Updated the GPY block in"),
            "{shell}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn setup_leaves_a_bash_profile_linked_to_bashrc_alone() {
    let home = TempDir::new().unwrap();
    let bashrc = home.path().join(".bashrc");
    fs::write(&bashrc, "export A=1\n").unwrap();
    let profile = home.path().join(".bash_profile");
    std::os::unix::fs::symlink(".bashrc", &profile).unwrap();

    for run in 1_u8..=2_u8 {
        let output = setup(home.path(), &["--shell", "bash"]);
        assert_ok(&output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.contains("differs from the current text") && !stdout.contains("loader"),
            "run {run}: {stdout}"
        );
    }

    assert_eq!(block_count(&bashrc), 1);
    assert!(profile.symlink_metadata().unwrap().is_symlink());
    assert!(!home.path().join(".profile").exists());
}

/// The rc file and every block text `gpy setup` has written for `shell`,
/// sourcing the tree at `tree`; the current text comes first.
fn generated_blocks(shell: &str, tree: &str) -> (&'static str, Vec<String>) {
    match shell {
        "zsh" => (".zshrc", vec![format!("source \"{tree}/gpy.zsh\"")]),
        "bash" => (
            ".bashrc",
            vec![
                format!("case $- in\n    *i*) source \"{tree}/gpy.bash\" ;;\nesac"),
                format!("source \"{tree}/gpy.bash\""),
            ],
        ),
        _ => (
            ".config/fish/config.fish",
            vec![format!(
                "if status is-interactive\n    source \"{tree}/conf.d/gpy_init.fish\"\nend"
            )],
        ),
    }
}

/// Set `shell` up over an rc file whose block sources `tree` and check that
/// only the block's body changed, to the text for the current data root.
fn assert_setup_repoints(home: &Path, shell: &str, tree: &str) {
    let installed = home.join(".local/share/gpy").join(shell);
    let (rc_name, old_bodies) = generated_blocks(shell, tree);
    let (_, current) = generated_blocks(shell, &installed.display().to_string());
    let rc = home.join(rc_name);
    fs::create_dir_all(rc.parent().unwrap()).unwrap();
    for old in old_bodies {
        let around = |body: &str| {
            format!(
                "# before\n{}# after\n",
                block("GPY shell integration", body)
            )
        };
        fs::write(&rc, around(&old)).unwrap();

        let output = setup(home, &["--shell", shell]);

        assert_ok(&output);
        assert_eq!(
            fs::read_to_string(&rc).unwrap(),
            around(current.first().unwrap()),
            "{shell}: {old}"
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("Updated the GPY block in"),
            "{shell}: {stdout}"
        );

        let rerun = setup(home, &["--shell", shell]);
        assert_ok(&rerun);
        let again = String::from_utf8_lossy(&rerun.stdout);
        assert!(!again.contains("Updated the GPY block"), "{shell}: {again}");
    }
}

#[test]
fn setup_repoints_an_unedited_block_whose_tree_is_missing() {
    for shell in ["zsh", "bash", "fish"] {
        let home = TempDir::new().unwrap();
        assert_setup_repoints(
            home.path(),
            shell,
            &format!("/nonexistent/.local/share/gpy/{shell}"),
        );
    }
}

#[test]
fn setup_repoints_an_unedited_block_that_sources_another_installed_tree() {
    for shell in ["zsh", "bash", "fish"] {
        let home = TempDir::new().unwrap();
        // What `gpy setup` left under an earlier XDG_DATA_HOME.
        let old = home.path().join("old-data/gpy").join(shell);
        for entry in ["gpy.zsh", "gpy.bash", "conf.d/gpy_init.fish"] {
            let path = old.join(entry);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        fs::write(old.join(".gpy-version"), "0.15.0\n").unwrap();
        assert_setup_repoints(home.path(), shell, &old.display().to_string());
    }
}

/// Setup must leave these blocks alone: an edited one, one spelled with
/// `$HOME`, and one that sources a tree setup did not install (a checkout).
#[test]
fn setup_never_repoints_an_edited_block_or_a_checkout() {
    let checkout = TempDir::new().unwrap();
    fs::write(checkout.path().join("gpy.zsh"), "").unwrap();
    for (body, missing) in [
        (
            "source \"/nonexistent/gpy/zsh/gpy.zsh\" # mine".to_owned(),
            Some("/nonexistent/gpy/zsh/gpy.zsh".to_owned()),
        ),
        (
            "source \"$HOME/old/gpy/zsh/gpy.zsh\"".to_owned(),
            Some("/old/gpy/zsh/gpy.zsh".to_owned()),
        ),
        (
            format!("source \"{}/gpy.zsh\"", checkout.path().display()),
            None,
        ),
    ] {
        let home = TempDir::new().unwrap();
        let rc = home.path().join(".zshrc");
        let text = format!("export A=1\n{}", block("GPY shell integration", &body));
        fs::write(&rc, &text).unwrap();

        let output = setup(home.path(), &["--shell", "zsh"]);

        assert_ok(&output);
        assert_eq!(fs::read_to_string(&rc).unwrap(), text);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            stdout.contains("GPY already configured"),
            missing.is_none(),
            "{body}: {stdout}"
        );
        if let Some(path) = missing {
            assert!(
                stderr.contains(&path) && stderr.contains(&rc.display().to_string()),
                "{body}: {stderr}"
            );
        }
    }
}

/// Doctor's advice for a block whose file is missing has to work: setup
/// repoints only a block it wrote, so an edited one has to go first.
#[test]
fn doctor_tells_how_to_fix_a_block_whose_file_is_missing() {
    let missing = "source \"/nonexistent/gpy/zsh/gpy.zsh\"";
    for (body, edited) in [
        (missing.to_owned(), false),
        (format!("{missing} # mine"), true),
        ("source \"$HOME/old/gpy/zsh/gpy.zsh\"".to_owned(), true),
    ] {
        let home = TempDir::new().unwrap();
        fs::write(
            home.path().join(".zshrc"),
            block("GPY shell integration", &body),
        )
        .unwrap();

        let output = Command::new(env!("CARGO_BIN_EXE_gpy"))
            .arg("doctor")
            .current_dir(home.path())
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .output()
            .expect("failed to spawn gpy doctor");

        let report = String::from_utf8_lossy(&output.stdout);
        let advice = report
            .lines()
            .skip_while(|line| !line.contains("which does not exist"))
            .nth(1)
            .unwrap_or_else(|| panic!("{body}: no advice: {report}"));
        assert!(advice.contains("gpy setup --shell zsh"), "{body}: {advice}");
        assert_eq!(
            advice.contains("delete the lines"),
            edited,
            "{body}: {advice}"
        );
        assert_eq!(
            advice.contains("update the block"),
            !edited,
            "{body}: {advice}"
        );
    }
}

/// Setup updates only the data root's tree, so an edited block sourcing another
/// old tree has to be deleted before setup can help.
#[test]
fn doctor_tells_how_to_fix_a_block_sourcing_an_old_tree() {
    for (relative, comment, delete) in [
        ("old/zsh", "", false),
        ("old/zsh", " # mine", true),
        (".local/share/gpy/zsh", " # mine", false),
    ] {
        let home = TempDir::new().unwrap();
        let tree = home.path().join(relative);
        fs::create_dir_all(&tree).unwrap();
        let entry = tree.join("gpy.zsh");
        fs::write(&entry, "").unwrap();
        fs::write(tree.join(".gpy-version"), "0.0.1\n").unwrap();
        let body = format!("source \"{}\"{comment}", entry.display());
        fs::write(
            home.path().join(".zshrc"),
            block("GPY shell integration", &body),
        )
        .unwrap();

        let output = Command::new(env!("CARGO_BIN_EXE_gpy"))
            .arg("doctor")
            .current_dir(home.path())
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .output()
            .expect("failed to spawn gpy doctor");

        let report = String::from_utf8_lossy(&output.stdout);
        let advice = report
            .lines()
            .skip_while(|line| !line.contains("installed by gpy 0.0.1"))
            .nth(1)
            .unwrap_or_else(|| panic!("{body}: no advice: {report}"));
        assert!(advice.contains("gpy setup --shell zsh"), "{body}: {advice}");
        assert_eq!(
            advice.contains("delete the lines"),
            delete,
            "{body}: {advice}"
        );
        assert_eq!(
            advice.contains("install the current scripts"),
            !delete,
            "{body}: {advice}"
        );
    }
}
