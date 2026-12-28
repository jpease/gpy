//! Registration as `gpy prompt` keeps it: a `workspace` reply saying the
//! agent no longer knows the shell, or the agent's `.reregister` flag,
//! makes the prompt register again; a refused directory does not. A
//! repository that appears or goes around a shell that stays put is told to
//! the agent as a `cd` is.

use crate::common::git::git_init;
use crate::harness::{Answer, ScriptedAgent, Shell, ack, field};
use serial_test::serial;
use std::path::PathBuf;

/// A shell drawing only the directory (no git or language requests) and
/// two directories to `cd` between.
fn shell_with_dirs() -> (Shell, PathBuf, PathBuf) {
    let shell = Shell::new(r#""directory""#);
    let (a, b) = (shell.root().join("a"), shell.root().join("b"));
    std::fs::create_dir_all(&a).expect("mkdir a");
    std::fs::create_dir_all(&b).expect("mkdir b");
    (shell, a, b)
}

/// An agent that acks `register` and answers `workspace` with `error`.
fn agent_refusing_workspace(shell: &Shell, error: String) -> ScriptedAgent {
    ScriptedAgent::spawn(shell.socket(), move |request| {
        if field(request, "op") == "workspace" {
            Answer::Line(format!(r#"{{"error":"{error}"}}"#))
        } else {
            ack()
        }
    })
}

fn op(name: &str, cwd: &std::path::Path) -> (String, String) {
    (name.to_owned(), cwd.to_string_lossy().into_owned())
}

/// The agent lost the registration (it restarted): the `workspace` sync
/// after a `cd` is answered `not registered`, and the same prompt
/// registers again; later prompts in that directory send nothing.
#[test]
#[serial]
fn lost_registration_registers_again() {
    let (shell, a, b) = shell_with_dirs();
    let pid = std::process::id();
    let agent = agent_refusing_workspace(
        &shell,
        format!("PID {pid} not registered - please register first"),
    );
    shell.prompt(&a, &[]);
    shell.prompt(&a, &[]);
    assert_eq!(agent.ops(), [op("register", &a)], "registered once in a");
    shell.prompt(&b, &[]);
    shell.prompt(&b, &[]);
    assert_eq!(
        agent.ops(),
        [op("register", &a), op("workspace", &b), op("register", &b)],
        "a lost registration registers again, once"
    );
}

/// A refused directory keeps the registration and is not sent again until
/// the directory changes.
#[test]
#[serial]
fn refused_workspace_keeps_the_registration() {
    let (shell, a, b) = shell_with_dirs();
    let agent = agent_refusing_workspace(&shell, "path is not allowed".to_owned());
    shell.prompt(&a, &[]);
    shell.prompt(&b, &[]);
    shell.prompt(&b, &[]);
    git_init(&b);
    shell.prompt(&b, &[]);
    assert_eq!(
        agent.ops(),
        [op("register", &a), op("workspace", &b)],
        "a refusal neither re-registers nor repeats, also once it holds a repository"
    );
}

/// A shell that starts in a refused directory asks once there, and registers
/// from the next directory it goes to.
#[test]
#[serial]
fn refused_register_is_not_repeated_in_the_same_directory() {
    let (shell, a, b) = shell_with_dirs();
    let refused = serde_json::Value::from(a.to_string_lossy().into_owned());
    let agent = ScriptedAgent::spawn(shell.socket(), move |request| {
        if *field(request, "cwd") == refused {
            Answer::Line(r#"{"error":"path is not allowed"}"#.to_owned())
        } else {
            ack()
        }
    });
    shell.prompt(&a, &[]);
    shell.prompt(&a, &[]);
    assert_eq!(agent.ops(), [op("register", &a)], "asked once");
    shell.prompt(&b, &[]);
    assert_eq!(agent.ops(), [op("register", &a), op("register", &b)]);
}

/// The transient line Fish asks for on Enter is no prompt of its own: it
/// asks the agent nothing, so the prompt after it still registers.
#[test]
#[serial]
fn the_final_rendering_leaves_the_agent_alone() {
    let (shell, a, _) = shell_with_dirs();
    let agent = ScriptedAgent::spawn(shell.socket(), |_| ack());
    Shell::run(shell.command(&a).arg("--final"));
    assert_eq!(agent.ops(), Vec::<(String, String)>::new());
    shell.prompt(&a, &[]);
    assert_eq!(agent.ops(), [op("register", &a)]);
}

/// `git init` where the shell already is: the next prompt tells the agent
/// the directory again, so it starts watching the repository; the one after
/// sends nothing. The same when the repository goes away.
#[test]
#[serial]
fn git_init_in_place_sends_the_workspace_again() {
    let (shell, a, _) = shell_with_dirs();
    let agent = ScriptedAgent::spawn(shell.socket(), |_| ack());
    shell.prompt(&a, &[]);
    git_init(&a);
    shell.prompt(&a, &[]);
    shell.prompt(&a, &[]);
    assert_eq!(
        agent.ops(),
        [op("register", &a), op("workspace", &a)],
        "a new repository is reported once"
    );
    std::fs::rename(a.join(".git"), a.join("dot-git")).expect("move .git away");
    shell.prompt(&a, &[]);
    shell.prompt(&a, &[]);
    assert_eq!(
        agent.ops(),
        [op("register", &a), op("workspace", &a), op("workspace", &a)],
        "a repository that went away is reported once"
    );
}

/// `git init` in a subdirectory of a repository, or in a parent of a plain
/// directory, changes the shell's git root as well.
#[test]
#[serial]
fn nested_git_init_sends_the_workspace_once() {
    let (shell, a, b) = shell_with_dirs();
    let (inner, below) = (a.join("sub"), b.join("sub"));
    std::fs::create_dir_all(&inner).expect("mkdir a/sub");
    std::fs::create_dir_all(&below).expect("mkdir b/sub");
    git_init(&a);
    let agent = ScriptedAgent::spawn(shell.socket(), |_| ack());
    shell.prompt(&inner, &[]);
    git_init(&inner);
    shell.prompt(&inner, &[]);
    shell.prompt(&inner, &[]);
    assert_eq!(
        agent.ops(),
        [op("register", &inner), op("workspace", &inner)],
        "the inner repository is reported once"
    );
    shell.prompt(&below, &[]);
    git_init(&b);
    shell.prompt(&below, &[]);
    shell.prompt(&below, &[]);
    assert_eq!(
        agent.ops().get(2..),
        Some([op("workspace", &below), op("workspace", &below)].as_slice()),
        "the `cd`, then the repository created above the shell"
    );
}

/// The agent's `.reregister` flag (written before its SIGURG doorbell)
/// makes the next prompt register again, even without a `cd`, and is
/// consumed: the prompt after that one sends nothing.
#[test]
#[serial]
fn reregister_flag_registers_again() {
    let (shell, a, _) = shell_with_dirs();
    let agent = ScriptedAgent::spawn(shell.socket(), |_| ack());
    shell.prompt(&a, &[]);
    let flag = shell.shell_flag("reregister");
    assert!(
        flag.parent().is_some_and(std::path::Path::is_dir),
        "registering tracks the shell under {}",
        flag.display()
    );
    std::fs::write(&flag, "").expect("write the reregister flag");
    shell.prompt(&a, &[]);
    assert!(!flag.exists(), "the flag is consumed");
    shell.prompt(&a, &[]);
    assert_eq!(agent.ops(), [op("register", &a), op("register", &a)]);
}

/// `GPY_AGENT_ENABLED` follows the one `GPY_*` flag rule, which ignores
/// surrounding whitespace: a padded `0` turns agent mode off, so the prompt
/// never registers.
#[test]
#[serial]
fn padded_agent_enabled_off_keeps_the_prompt_from_registering() {
    let (shell, a, _) = shell_with_dirs();
    let agent = ScriptedAgent::spawn(shell.socket(), |_| ack());
    shell.prompt(&a, &[("GPY_AGENT_ENABLED", " 0 ")]);
    let ops = agent.ops();
    assert!(ops.is_empty(), "agent mode is off: {ops:?}");
}
