//! The language segment outside git, drawn by a live agent's cache: any
//! directory the agent's `markers` detection finds a language in shows it.

use crate::common::wait::wait_until;
use crate::harness::{LANDING, Shell};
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

#[test]
#[serial]
fn languages_outside_git_show_without_an_exactly_named_marker() {
    let shell = shell_with_agent();
    let scripts = directory(&shell, "ext-only", &["example.py"]);
    let odd_case = directory(&shell, "odd-case", &["PACKAGE.JSON"]);

    assert!(comes_to_show(&shell, &scripts, "python"));
    assert!(comes_to_show(&shell, &odd_case, "node"));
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
