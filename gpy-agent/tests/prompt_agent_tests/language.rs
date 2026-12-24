//! The language segment outside git, drawn by a live agent's cache: any
//! directory the agent's `markers` detection finds a language in shows it,
//! with the version its version files select now.

use crate::common::wait::wait_until;
use crate::harness::{LANDING, Shell, backdate};
use serial_test::serial;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A shell drawing the directory and the language as plain text, with a
/// live agent.
fn shell_with_agent() -> Shell {
    let shell = Shell::new(r#""directory", "language""#);
    shell
        .sandbox
        .env
        .write_config(
            "[agent]\nenabled = true\n\n[agent.supervisor]\nenabled = false\n\n\
             [language]\nshow_versions = false\ndisplay = \"text\"\n\n\
             [ui]\ntheme = \"default\"\nshow_icons = false\n\
             enabled_segments = [\"directory\", \"language\"]\n",
        )
        .expect("write config");
    shell.sandbox.start_and_wait();
    shell
}

/// A `python` that, as pyenv's shim does, reports the version
/// `.python-version` names. For 3.11.1 it creates `started` and waits for
/// `release`, both beside itself.
const PINNED_PYTHON: &str = r#"#!/bin/sh
here=${0%/*}
read -r version < .python-version
if [ "$version" = 3.11.1 ]; then
    : > "$here/started"
    while [ ! -e "$here/release" ]; do sleep 0.05; done
fi
echo "Python $version"
"#;

/// A shell drawing the language with its version, whose live agent finds
/// [`PINNED_PYTHON`] in the returned directory first on its `PATH`.
fn shell_with_pinned_python() -> (Shell, PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;

    let shell = Shell::new(r#""language""#);
    shell
        .sandbox
        .env
        .write_config(
            "[agent]\nenabled = true\n\n[agent.supervisor]\nenabled = false\n\n\
             [language]\nshow_versions = true\ndisplay = \"text\"\n\n\
             [ui]\ntheme = \"default\"\nshow_icons = false\n\
             enabled_segments = [\"language\"]\n",
        )
        .expect("write config");
    let stubs = directory(&shell, "stubs", &[]);
    let python = stubs.join("python");
    std::fs::write(&python, PINNED_PYTHON).expect("write python");
    std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let binaries = Path::new(env!("CARGO_BIN_EXE_gpy"))
        .parent()
        .expect("binary directory");
    let path = format!("{}:{}:/usr/bin:/bin", stubs.display(), binaries.display());
    let socket = shell.socket().to_string_lossy().into_owned();
    shell
        .sandbox
        .env
        .run_gpy_with_env(
            &["start"],
            &[
                ("GPY_AGENT_SOCKET_PATH", socket.as_str()),
                ("PATH", path.as_str()),
            ],
        )
        .expect("spawn gpy start")
        .assert_success("gpy start");
    shell.sandbox.wait_until_responding();
    (shell, stubs)
}

/// `<home>/<name>`, holding an empty file per name in `files`.
fn directory(shell: &Shell, name: &str, files: &[&str]) -> PathBuf {
    let dir = shell.root().join(name);
    std::fs::create_dir_all(&dir).expect("mkdir");
    for file in files {
        std::fs::write(dir.join(file), "").expect("write file");
    }
    std::fs::canonicalize(dir).expect("canonical directory")
}

/// Whether a prompt in `dir` names `language` once the agent has answered.
fn comes_to_show(shell: &Shell, dir: &Path, language: &str) -> bool {
    wait_until(LANDING, Duration::from_millis(50), || {
        shell.prompt(dir, &[]).stdout.contains(language)
    })
}

/// A live process whose PID stands for one more shell.
struct OtherShell(std::process::Child);

impl OtherShell {
    fn spawn() -> Self {
        Self(
            std::process::Command::new("sleep")
                .arg("300")
                .spawn()
                .expect("spawn a stand-in shell"),
        )
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for OtherShell {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A venv directory whose `pyvenv.cfg` names `version`.
fn venv(dir: &Path, version: &str) -> PathBuf {
    std::fs::create_dir_all(dir).expect("venv dir");
    std::fs::write(
        dir.join("pyvenv.cfg"),
        format!("home = /x\nversion = {version}\n"),
    )
    .expect("pyvenv.cfg");
    std::fs::canonicalize(dir).expect("canonical venv")
}

/// Two shells with different virtualenvs active and a third with none, in
/// one project (#246): each draws the version of its own environment, from
/// its first prompt on, once the caches are warm, after another shell's
/// refresh, and after it activates or deactivates without leaving the
/// directory.
#[test]
#[serial]
fn shells_in_one_project_draw_their_own_virtualenv_version() {
    let shell = Shell::new(r#""language""#);
    shell
        .sandbox
        .env
        .write_config(
            "[agent]\nenabled = true\n\n[agent.supervisor]\nenabled = false\n\n\
             [language]\nshow_versions = true\ndisplay = \"text\"\n\n\
             [ui]\ntheme = \"default\"\nshow_icons = false\n\
             enabled_segments = [\"language\"]\n",
        )
        .expect("write config");
    shell.sandbox.start_and_wait();
    let project = directory(&shell, "venvs", &["pyproject.toml"]);
    venv(&project.join(".venv"), "3.8.8");
    let first = venv(&shell.root().join("venv-first"), "3.9.9");
    let second = venv(&shell.root().join("venv-second"), "3.10.10");
    let (one, two, three) = (
        OtherShell::spawn(),
        OtherShell::spawn(),
        OtherShell::spawn(),
    );
    let draw = |pid: u32, active: Option<&Path>, ttl: &str| {
        let mut command = shell.command_as(pid, &project);
        command.env("GPY_LANGUAGE_CACHE_TTL_SECONDS", ttl);
        if let Some(dir) = active {
            command.env("VIRTUAL_ENV", dir);
        }
        Shell::run(&mut command).stdout
    };
    let comes_to_draw = |pid: u32, active: Option<&Path>, version: &str| {
        wait_until(LANDING, Duration::from_millis(50), || {
            draw(pid, active, "3600").contains(version)
        })
    };
    let versions = ["3.8.8", "3.9.9", "3.10.10"];
    let draws_only = |pid: u32, active: Option<&Path>, version: &str| {
        let prompt = draw(pid, active, "3600");
        assert!(prompt.contains(version), "expected {version}: {prompt}");
        for other in versions.iter().filter(|other| **other != version) {
            assert!(
                !prompt.contains(other),
                "{other} beside {version}: {prompt}"
            );
        }
    };

    assert!(comes_to_draw(one.pid(), Some(&first), "3.9.9"));
    // A cold context waits for its own answer: never another's meanwhile.
    let cold_second = draw(two.pid(), Some(&second), "3600");
    assert!(!cold_second.contains("3.9.9"), "{cold_second}");
    assert!(comes_to_draw(two.pid(), Some(&second), "3.10.10"));
    let cold_third = draw(three.pid(), None, "3600");
    assert!(
        !cold_third.contains("3.9.9") && !cold_third.contains("3.10.10"),
        "{cold_third}"
    );
    assert!(comes_to_draw(three.pid(), None, "3.8.8"));

    // Warm.
    draws_only(one.pid(), Some(&first), "3.9.9");
    draws_only(two.pid(), Some(&second), "3.10.10");
    draws_only(three.pid(), None, "3.8.8");

    // Each of the other two refreshes (a zero TTL makes its entry stale);
    // the first shell's entry is neither replaced nor borrowed.
    for (pid, active) in [(two.pid(), Some(second.as_path())), (three.pid(), None)] {
        let entry = shell.lang_file(&project, "lang_first_last", Some("black"), active);
        // A refresh stamps the entry with the time of the detection it reuses
        // (#348), which moves forward only from an older stamp.
        backdate(&entry);
        let written = || std::fs::metadata(&entry).and_then(|m| m.modified()).ok();
        let before = written().expect("a warm entry");
        // Drawn until it lands: a refresh within 500 ms of the last is held.
        let refreshed = wait_until(LANDING, Duration::from_millis(50), || {
            draw(pid, active, "0");
            written().is_some_and(|now| now > before)
        });
        assert!(refreshed, "the agent never refreshed {}", entry.display());
        draws_only(one.pid(), Some(&first), "3.9.9");
    }
    draws_only(two.pid(), Some(&second), "3.10.10");
    draws_only(three.pid(), None, "3.8.8");

    // Deactivate, activate the other, and come back, without a `cd`.
    draws_only(one.pid(), None, "3.8.8");
    draws_only(one.pid(), Some(&second), "3.10.10");
    draws_only(one.pid(), Some(&first), "3.9.9");
}

#[test]
#[serial]
fn languages_outside_git_show_without_an_exactly_named_marker() {
    let shell = shell_with_agent();
    let scripts = directory(&shell, "ext-only", &["example.py"]);
    let odd_case = directory(&shell, "odd-case", &["PACKAGE.JSON"]);

    assert!(comes_to_show(&shell, &scripts, "python"));
    assert!(comes_to_show(&shell, &odd_case, "node"));
}

/// A version file edited while the probe for its old version still runs:
/// the prompt comes to show the new version, and the old probe's end neither
/// blanks the segment nor brings the old version back.
#[test]
#[serial]
fn a_pin_edited_during_its_probe_ends_in_the_new_version() {
    let (shell, stubs) = shell_with_pinned_python();
    let project = directory(&shell, "pinned", &["pyproject.toml"]);
    let pin = project.join(".python-version");
    std::fs::write(&pin, "3.11.1\n").expect("write old pin");

    let probing = wait_until(LANDING, Duration::from_millis(50), || {
        shell.prompt(&project, &[]);
        stubs.join("started").exists()
    });
    assert!(probing, "the agent never probed the old pin");
    std::fs::write(&pin, "3.12.20\n").expect("write new pin");
    assert!(comes_to_show(&shell, &project, "3.12.20"));

    std::fs::write(stubs.join("release"), "").expect("release the old probe");
    let lost = wait_until(Duration::from_secs(1), Duration::from_millis(50), || {
        !shell.prompt(&project, &[]).stdout.contains("3.12.20")
    });
    assert!(!lost, "the old pin's probe replaced the new version");
}

/// Neither a directory without evidence nor one below a directory with only
/// a source file shows a language, and the segments left still end the
/// prompt as if no language segment were listed.
#[test]
#[serial]
fn a_directory_without_a_language_draws_no_language_segment() {
    let shell = shell_with_agent();
    directory(&shell, "ext-only", &["example.py"]);
    let below = directory(&shell, "ext-only/below", &[]);
    let plain = directory(&shell, "plain", &["notes.txt"]);

    for dir in [below, plain] {
        let before = shell.prompt(&dir, &[]).stdout;
        let marker = shell.lang_marker(&dir);
        let answered = wait_until(LANDING, Duration::from_millis(50), || {
            shell.prompt(&dir, &[]);
            marker.is_file()
        });
        assert!(answered, "the agent never cached {}", dir.display());
        assert_eq!(shell.prompt(&dir, &[]).stdout, before);
        assert!(!before.contains("python"), "{before}");
    }
}
