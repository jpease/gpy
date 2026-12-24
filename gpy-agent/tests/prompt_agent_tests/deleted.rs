//! A shell whose working directory was removed under it (a branch switch, a
//! cleaned build directory): the prompt keeps showing `$PWD`, and tells the
//! agent nothing until the shell is in a live directory again.

use crate::harness::{ScriptedAgent, Shell, ack};
use serial_test::serial;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A shell drawing only the directory, and the canonical path of a
/// directory `gone` under its home.
fn shell_with_gone() -> (Shell, PathBuf) {
    let shell = Shell::new(r#""directory""#);
    let root = std::fs::canonicalize(shell.root()).expect("canonical root");
    let gone = root.join("gone");
    std::fs::create_dir_all(&gone).expect("mkdir gone");
    (shell, gone)
}

/// `gpy prompt` in `dir` with agent mode `agent`, started by a `/bin/sh` that
/// first runs `before` there: a process cannot be started in a directory
/// that is already gone.
fn prompt_after(shell: &Shell, dir: &Path, before: &str, agent: &str) -> Command {
    let prompt = shell.command(dir);
    let mut sh = Command::new("/bin/sh");
    sh.args(["-c", &format!("{before} && exec \"$@\""), "sh"])
        .arg(prompt.get_program())
        .args(prompt.get_args())
        .env_clear()
        .envs(
            prompt
                .get_envs()
                .filter_map(|(name, value)| Some((name, value?))),
        )
        .env("GPY_AGENT_ENABLED", agent)
        .current_dir(dir);
    sh
}

/// The shell still reports the removed directory as `$PWD`: the prompt shows
/// it, not `/`.
#[test]
#[serial]
fn deleted_directory_still_shows_its_path() {
    let (shell, gone) = shell_with_gone();
    let run = Shell::run(&mut prompt_after(&shell, &gone, r#"rm -r "$PWD""#, "0"));
    assert!(run.stdout.contains("gone"), "{:?}", run.stdout);
}

/// A directory created again at the path is another directory: the shell is
/// still in the removed one, and the prompt still shows where it says it is.
#[test]
#[serial]
fn deleted_and_recreated_directory_still_shows_its_path() {
    let (shell, gone) = shell_with_gone();
    let run = Shell::run(&mut prompt_after(
        &shell,
        &gone,
        r#"rm -r "$PWD" && mkdir "$PWD""#,
        "0",
    ));
    assert!(run.stdout.contains("gone"), "{:?}", run.stdout);
}

/// With no usable `$PWD` there is no path to show for a removed directory:
/// the prompt is drawn all the same.
#[test]
#[serial]
fn deleted_directory_without_a_usable_pwd_still_draws() {
    for pwd in ["unset PWD", "PWD=relative/gone"] {
        let (shell, gone) = shell_with_gone();
        let before = format!(r#"rm -r "$PWD" && {pwd} && export PWD"#);
        let run = Shell::run(&mut prompt_after(&shell, &gone, &before, "0"));
        assert!(!run.stdout.is_empty(), "{pwd}: a prompt is drawn");
        assert!(!run.stdout.contains("gone"), "{pwd}: {:?}", run.stdout);
    }
}

/// A `$PWD` that names another existing directory (inherited, stale) loses
/// to the directory the process is in.
#[test]
#[serial]
fn deleted_check_keeps_a_stale_pwd_out_of_a_live_directory() {
    let shell = Shell::new(r#""directory""#);
    let (real, stale) = (
        shell.root().join("physical-dir"),
        shell.root().join("stale-dir"),
    );
    std::fs::create_dir_all(&real).expect("mkdir physical-dir");
    std::fs::create_dir_all(&stale).expect("mkdir stale-dir");
    let mut command = shell.command(&real);
    command.env("PWD", &stale).env("GPY_AGENT_ENABLED", "0");
    let run = Shell::run(&mut command);
    assert!(run.stdout.contains("physical-dir"), "{:?}", run.stdout);
    assert!(!run.stdout.contains("stale-dir"), "{:?}", run.stdout);
}

/// The agent keeps the workspace it has while the shell's directory is gone,
/// and hears about the directory once when the shell is in a live one
/// again, also at the same path.
#[test]
#[serial]
fn deleted_directory_is_not_reported_until_it_is_live_again() {
    let (shell, gone) = shell_with_gone();
    let agent = ScriptedAgent::spawn(shell.socket(), |_| ack());
    let cwd = gone.to_string_lossy().into_owned();
    let registered = [("register".to_owned(), cwd.clone())];
    shell.prompt(&gone, &[]);
    assert_eq!(agent.ops(), registered, "control: registered in gone");

    // `rm -r`: a coverage build of the prompt above left a profile in it.
    Shell::run(&mut prompt_after(&shell, &gone, r#"rm -r "$PWD""#, "1"));
    std::fs::create_dir_all(&gone).expect("mkdir gone again");
    Shell::run(&mut prompt_after(&shell, &gone, r#"rm -r "$PWD""#, "1"));
    assert_eq!(agent.ops(), registered, "a removed directory sends nothing");

    std::fs::create_dir_all(&gone).expect("mkdir gone again");
    shell.prompt(&gone, &[]);
    shell.prompt(&gone, &[]);
    assert_eq!(
        agent.ops(),
        [registered, [("workspace".to_owned(), cwd)]].concat(),
        "the live directory is reported once"
    );
}
