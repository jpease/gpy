//! `gpy prompt` ended by a signal while a program it runs still works: that
//! program leads its own process group, so a Ctrl-C at the terminal does not
//! reach it, and nothing else would end it (#337). The same for `gpy-agent
//! oneshot`, `gpy doctor` and `gpy uninstall` (#351).

use crate::agentless::{OFF, lines, project, shell, stub};
use crate::common::child_guard::KillOnDrop;
use crate::common::git::TestRepo;
use crate::common::wait::wait_until;
use crate::harness::{LANDING, Shell};
use nix::sys::signal::{Signal, kill, killpg};
use nix::unistd::Pid;
use serial_test::serial;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

const POLL: Duration = Duration::from_millis(20);

/// How long a killed process may take to be gone on a busy machine.
const GONE: Duration = Duration::from_secs(5);

/// A program body that starts a child, writes both PIDs to `log` and hangs.
fn hang(log: &Path) -> String {
    format!(
        "sleep 60 & echo $! >>'{log}'; echo $$ >>'{log}'; wait; sleep 60",
        log = log.display()
    )
}

/// `gpy prompt` in `dir` with agent mode off and `path` as its `PATH`.
fn agentless(shell: &Shell, dir: &Path, path: &str) -> Command {
    let mut command = shell.command(dir);
    command.envs([OFF, ("PATH", path)]);
    command
}

/// `program` with `leading` and then `command`'s own arguments, in the
/// environment and directory of `command`.
fn rerun(program: &Path, leading: &[&str], command: &Command) -> Command {
    let mut other = beside(program, command);
    other.args(leading).args(command.get_args());
    other
}

/// `program` in the environment and directory of `command`.
fn beside(program: &Path, command: &Command) -> Command {
    let mut other = Command::new(program);
    other
        .env_clear()
        .envs(
            command
                .get_envs()
                .filter_map(|(name, value)| Some((name, value?))),
        )
        .current_dir(command.get_current_dir().expect("a directory is set"));
    other
}

/// Start `command` leading a process group, as a shell's foreground job does.
fn start(command: &mut Command) -> KillOnDrop {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("spawn the command");
    KillOnDrop::new(child)
}

/// Send `signal` to the prompt's group, as the terminal does for Ctrl-C.
fn interrupt(prompt: &KillOnDrop, signal: Signal) {
    let group = Pid::from_raw(i32::try_from(prompt.id()).expect("a PID"));
    killpg(group, signal).expect("signal the prompt");
}

/// The `count` PIDs written to `log`, once they all are.
fn started(log: &Path, count: usize) -> Vec<Pid> {
    let running = wait_until(LANDING, POLL, || lines(log).len() == count);
    assert!(running, "expected {count} PIDs, got {:?}", lines(log));
    lines(log)
        .iter()
        .map(|pid| Pid::from_raw(pid.parse().expect("a PID")))
        .collect()
}

/// Those of `pids` that do not end; they are killed, so a failing test
/// leaves nothing running.
fn survivors(pids: &[Pid]) -> Vec<Pid> {
    let running = |pid: &Pid| kill(*pid, None).is_ok();
    let _ = wait_until(GONE, POLL, || !pids.iter().any(running));
    let left: Vec<Pid> = pids.iter().copied().filter(running).collect();
    for pid in &left {
        let _ = kill(*pid, Signal::SIGKILL);
    }
    left
}

fn ending_signal(status: ExitStatus) -> Option<Signal> {
    status
        .signal()
        .and_then(|number| Signal::try_from(number).ok())
}

/// The tool and what it started are gone, also when they ignore the signal,
/// and the shell sees a prompt that died of it.
#[test]
#[serial]
fn a_version_probe_ends_with_an_interrupted_prompt() {
    for (signal, trap) in [
        (Signal::SIGINT, ""),
        (Signal::SIGINT, "trap '' HUP INT TERM; "),
        (Signal::SIGTERM, ""),
        (Signal::SIGHUP, ""),
    ] {
        let shell = shell(r#""language""#, true);
        let app = project(&shell, "app", &["package.json"]);
        let log = shell.root().join("pids");
        let path = stub(&shell, "node", &format!("{trap}{}", hang(&log)));

        let mut prompt = start(&mut agentless(&shell, &app, &path));
        let probe = started(&log, 2);
        interrupt(&prompt, signal);
        let status = prompt.wait().expect("wait for gpy prompt");

        assert_eq!(survivors(&probe), [], "{signal} {trap:?}");
        assert_eq!(ending_signal(status), Some(signal), "{status:?}");
    }
}

/// Two tools at once: each leads a group of its own.
#[test]
#[serial]
fn every_version_probe_ends_with_an_interrupted_prompt() {
    let shell = shell(r#""language""#, true);
    let app = project(&shell, "app", &["package.json", "go.mod"]);
    let log = shell.root().join("pids");
    stub(&shell, "go", &hang(&log));
    let path = stub(&shell, "node", &hang(&log));

    let mut prompt = start(&mut agentless(&shell, &app, &path));
    let probes = started(&log, 4);
    interrupt(&prompt, Signal::SIGINT);
    prompt.wait().expect("wait for gpy prompt");

    assert_eq!(survivors(&probes), []);
}

#[test]
#[serial]
fn git_ends_with_an_interrupted_prompt() {
    let shell = shell(r#""git""#, false);
    let repo = TestRepo::new().with_initial_commit();
    let log = shell.root().join("pids");
    let path = stub(&shell, "git", &hang(&log));

    let mut prompt = start(&mut agentless(&shell, repo.path(), &path));
    let git = started(&log, 2);
    interrupt(&prompt, Signal::SIGINT);
    let status = prompt.wait().expect("wait for gpy prompt");

    assert_eq!(survivors(&git), []);
    assert_eq!(ending_signal(status), Some(Signal::SIGINT), "{status:?}");
}

/// A signal the prompt was started to ignore, as under `nohup`, still does
/// nothing: the probe finishes and its version is drawn.
#[test]
#[serial]
fn an_ignored_signal_ends_neither_the_prompt_nor_its_probe() {
    let shell = shell(r#""language""#, true);
    let app = project(&shell, "app", &["package.json"]);
    let log = shell.root().join("pids");
    let release = shell.root().join("release");
    let path = stub(
        &shell,
        "node",
        &format!(
            "echo $$ >>'{}'; while [ ! -e '{}' ]; do sleep 0.05; done; echo v20.11.1",
            log.display(),
            release.display()
        ),
    );
    let gpy = env!("CARGO_BIN_EXE_gpy");
    let ignoring = ["-c", "trap '' INT; exec \"$0\" \"$@\"", gpy];

    let prompt = start(&mut rerun(
        Path::new("/bin/sh"),
        &ignoring,
        &agentless(&shell, &app, &path),
    ));
    started(&log, 1);
    interrupt(&prompt, Signal::SIGINT);
    std::fs::write(&release, "").expect("release the probe");
    let output = prompt.wait_with_output().expect("wait for gpy prompt");

    assert!(output.status.success(), "{output:?}");
    let drawn = String::from_utf8_lossy(&output.stdout);
    assert!(drawn.contains("20.11.1"), "{drawn}");
}

/// The agent that a shell's first prompt starts is not the prompt's to end.
#[test]
#[serial]
fn a_starting_agent_outlives_an_interrupted_prompt() {
    let shell = shell(r#""language""#, true);
    let app = project(&shell, "app", &["package.json"]);
    let probe_log = shell.root().join("pids");
    let path = stub(&shell, "node", &hang(&probe_log));
    let agent_log = shell.root().join("agent-pid");
    let gpy = gpy_beside_a_stub_agent(
        &shell,
        &format!("echo $$ >>'{}'; exec sleep 60", agent_log.display()),
    );
    // Any live process but the one whose session `Shell::new` seeded.
    let mut first_prompt = shell.command_as(std::os::unix::process::parent_id(), &app);
    first_prompt.env("PATH", &path);

    let mut prompt = start(&mut rerun(&gpy, &[], &first_prompt));
    let agent = started(&agent_log, 1);
    let probe = started(&probe_log, 2);
    interrupt(&prompt, Signal::SIGINT);
    prompt.wait().expect("wait for gpy prompt");

    assert_eq!(survivors(&probe), []);
    let alive = agent.iter().all(|pid| kill(*pid, None).is_ok());
    for pid in &agent {
        let _ = kill(*pid, Signal::SIGKILL);
    }
    assert!(alive, "the starting agent was ended too");
}

#[test]
#[serial]
fn a_version_probe_ends_with_an_interrupted_oneshot() {
    let shell = shell(r#""language""#, true);
    let app = project(&shell, "app", &["package.json"]);
    let log = shell.root().join("pids");
    let path = stub(&shell, "node", &hang(&log));
    let agent = Path::new(env!("CARGO_BIN_EXE_gpy-agent"));

    let mut oneshot = start(
        beside(agent, &agentless(&shell, &app, &path)).args(["oneshot", "lang", "--cwd", "."]),
    );
    let probe = started(&log, 2);
    interrupt(&oneshot, Signal::SIGINT);
    let status = oneshot.wait().expect("wait for gpy-agent oneshot");

    assert_eq!(survivors(&probe), []);
    assert_eq!(ending_signal(status), Some(Signal::SIGINT), "{status:?}");
}

/// The script interrupts `gpy doctor` itself: its trial run is too short to
/// do so from here.
#[test]
#[serial]
fn a_script_segment_ends_with_an_interrupted_doctor() {
    let shell = shell(r#""demo""#, false);
    let log = shell.root().join("pids");
    let plugin = shell.sandbox.env.plugins_dir().join("demo-tools");
    std::fs::create_dir_all(plugin.join("segments")).expect("mkdir segments");
    for (file, text) in [
        (
            "plugin.toml",
            "id = \"demo-tools\"\nname = \"Demo\"\nversion = \"0.1.0\"\napi_version = \"v1\"\n\
             entry_type = \"script\"\nprovided_segments = [\"demo\"]\n",
        ),
        ("segments/demo.toml", "command = \"demo.sh\"\n"),
        (
            "demo.sh",
            &format!(
                "#!/bin/sh\ntrap '' TERM\nsleep 60 &\necho $! >>'{log}'\necho $$ >>'{log}'\n\
                 kill -INT $PPID\nwait\nsleep 60\n",
                log = log.display()
            ),
        ),
    ] {
        std::fs::write(plugin.join(file), text).expect("write plugin file");
    }
    let gpy = Path::new(env!("CARGO_BIN_EXE_gpy"));

    let mut doctor = start(beside(gpy, &shell.command(shell.root())).arg("doctor"));
    let script = started(&log, 2);
    let status = doctor.wait().expect("wait for gpy doctor");

    assert_eq!(survivors(&script), []);
    assert_eq!(ending_signal(status), Some(Signal::SIGINT), "{status:?}");
}

/// `gpy uninstall` still ends at once and removes nothing more when it is
/// interrupted after its first `ps`, here while it waits for a supervisor
/// that does not stop.
#[test]
#[serial]
fn an_interrupted_uninstall_removes_nothing_more() {
    let shell = shell(r#""language""#, false);
    let log = shell.root().join("terms");
    let supervisor = KillOnDrop::new(
        Command::new("sh")
            .args([
                "-c",
                "trap 'echo term >>\"$1\"' TERM; echo ready >>\"$1\"; while :; do sleep 0.05; done",
                "__gpy_agent_supervisor_loop",
            ])
            .arg(&log)
            .spawn()
            .expect("spawn supervisor"),
    );
    assert!(wait_until(LANDING, POLL, || lines(&log).len() == 1));
    let runtime = shell.sandbox.env.xdg_runtime_dir().join("gpy");
    std::fs::create_dir_all(&runtime).expect("mkdir runtime");
    let pidfile = runtime.join("supervisor.pid");
    std::fs::write(&pidfile, supervisor.id().to_string()).expect("write pidfile");
    let gpy = Path::new(env!("CARGO_BIN_EXE_gpy"));

    let mut uninstall =
        start(beside(gpy, &shell.command(shell.root())).args(["uninstall", "--yes"]));
    assert!(
        wait_until(LANDING, POLL, || lines(&log).len() == 2),
        "the supervisor was not asked to stop"
    );
    interrupt(&uninstall, Signal::SIGINT);
    let status = uninstall.wait().expect("wait for gpy uninstall");

    assert_eq!(ending_signal(status), Some(Signal::SIGINT), "{status:?}");
    assert!(pidfile.exists(), "went on after the signal");
}

/// A copy of `gpy` whose `gpy-agent`, which it looks for beside itself, is a
/// script running `body`.
fn gpy_beside_a_stub_agent(shell: &Shell, body: &str) -> PathBuf {
    let dir = shell.root().join("bin");
    std::fs::create_dir_all(&dir).expect("mkdir bin");
    let gpy = dir.join("gpy");
    std::fs::copy(env!("CARGO_BIN_EXE_gpy"), &gpy).expect("copy gpy");
    let agent = dir.join("gpy-agent");
    std::fs::write(&agent, format!("#!/bin/sh\n{body}\n")).expect("write stub agent");
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    gpy
}
