//! The daemon keeps nothing of the process that started it: neither its
//! working directory nor its open descriptors. Socket-dependent, so Unix-only.
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "test code may panic on failure")]
#![allow(clippy::expect_used, reason = "test code may panic on failure")]
#![allow(clippy::panic, reason = "test code may panic on failure")]

mod common;

use common::agent_sandbox::{AgentSandbox, DaemonReaper, RUNNING_LINE, pids_matching};
use common::fixtures::gpy_test_root;
use nix::fcntl::{FcntlArg, FdFlag, fcntl};
use std::io::{PipeReader, Read as _};
use std::path::PathBuf;
use std::time::Duration;

fn process_cwd(pid: &str) -> PathBuf {
    if cfg!(target_os = "linux") {
        return std::fs::read_link(format!("/proc/{pid}/cwd")).expect("read /proc cwd");
    }
    let output = std::process::Command::new("lsof")
        .args(["-a", "-p", pid, "-d", "cwd", "-Fn"])
        .output()
        .expect("run lsof");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.strip_prefix('n'))
        .map(PathBuf::from)
        .expect("lsof reports a cwd")
}

#[test]
fn daemon_does_not_keep_the_launch_directory_as_cwd() {
    let sandbox = AgentSandbox::new();
    let launch = tempfile::tempdir_in(gpy_test_root().expect("GPY test root")).expect("tempdir");
    let socket = sandbox.socket_path.to_string_lossy().into_owned();
    let _reaper = DaemonReaper(sandbox.socket_path.clone());

    let status = sandbox
        .env
        .gpy_agent_command()
        .args(["start", "--socket", &socket])
        .current_dir(launch.path())
        .status()
        .expect("spawn gpy-agent start");
    assert!(status.success());
    sandbox.wait_until_responding();

    let daemons = pids_matching(&sandbox.socket_path);
    let [pid] = daemons.as_slice() else {
        panic!("expected one daemon, found {daemons:?}");
    };
    assert_eq!(process_cwd(pid), PathBuf::from("/"));
}

/// Whether every write end of `reader`'s pipe closes within 5 s.
fn reaches_eof(mut reader: PipeReader) -> bool {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || sender.send(reader.read_to_end(&mut Vec::new()).is_ok()));
    receiver.recv_timeout(Duration::from_secs(5)) == Ok(true)
}

/// A pipe the launcher had open ends with the launcher, not with the daemon,
/// whatever the descriptor's number. The daemon's own descriptors survive: it
/// answers, and `SIGTERM` (which reaches it through a socket pair made before
/// the fork) still stops it.
#[test]
fn daemon_closes_descriptors_of_the_process_that_started_it() {
    for command in ["start", "restart"] {
        let sandbox = AgentSandbox::new();
        if command == "restart" {
            sandbox.start_and_wait();
        }
        let (low_reader, low_writer) = std::io::pipe().expect("pipe");
        fcntl(&low_writer, FcntlArg::F_SETFD(FdFlag::empty())).expect("clear close-on-exec");
        let (high_reader, high_writer) = std::io::pipe().expect("pipe");
        let high = fcntl(&high_writer, FcntlArg::F_DUPFD(100)).expect("duplicate to 100 or more");

        sandbox.gpy_agent(&[command]).assert_success(command);
        drop((low_writer, high_writer));
        nix::unistd::close(high).expect("close the high duplicate");

        assert!(reaches_eof(low_reader), "{command}: a low descriptor stays");
        assert!(reaches_eof(high_reader), "{command}: a high one stays");
        let status = sandbox.gpy(&["status"]);
        assert!(
            status.stdout.contains(RUNNING_LINE),
            "{command}: {status:?}"
        );

        let pid = status
            .stdout
            .lines()
            .find_map(|line| line.strip_prefix("pid: "))
            .expect("status reports a pid");
        let killed = std::process::Command::new("kill").arg(pid).status();
        assert!(killed.expect("run kill").success());
        assert!(
            sandbox.wait_until_socket_gone(),
            "{command}: SIGTERM must still stop the daemon"
        );
    }
}
