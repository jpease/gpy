//! Script segments drawn by `gpy prompt` with the agent disabled: a replaced
//! script against the session state its predecessor left, and theme styles of
//! segments whose names overlap.

use crate::harness::{Run, Shell};
use std::path::{Path, PathBuf};

/// The line a segment prints when the circuit breaker turns it off.
const DISABLED: &str = "disabled for this shell";

/// Scaffold plugin `id` and give it a script with body `body`.
fn scaffold(shell: &Shell, id: &str, body: &str) -> PathBuf {
    shell
        .sandbox
        .gpy(&["plugin", "new", id])
        .assert_success("gpy plugin new");
    let dir = shell.sandbox.env.plugins_dir().join(id);
    write_script(&dir, id, body);
    dir
}

fn write_script(plugin: &Path, id: &str, body: &str) {
    std::fs::write(
        plugin.join(format!("bin/{id}.sh")),
        format!("#!/bin/sh\n{body}\n"),
    )
    .expect("write script");
}

/// The prompt of the shell's command number `cmd`.
fn render(shell: &Shell, cmd: &str) -> Run {
    let mut command = shell.command(shell.root());
    command.args(["--cmd", cmd]).env("GPY_AGENT_ENABLED", "0");
    Shell::run(&mut command)
}

/// Install, over plugin `id`, a copy of it whose script has body `body`.
fn reinstall(shell: &Shell, id: &str, body: &str) {
    let copy = shell
        .sandbox
        .env
        .private_copy_of(&shell.sandbox.env.plugins_dir().join(id));
    write_script(&copy, id, body);
    shell
        .sandbox
        .gpy(&["plugin", "install", &copy.to_string_lossy(), "--force"])
        .assert_success("gpy plugin install --force");
}

/// A shell whose `slow` segment has timed out twice.
fn tripped_shell() -> Shell {
    let shell = Shell::new("\"slow\"");
    scaffold(&shell, "slow", "sleep 1");
    render(&shell, "1");
    let second = render(&shell, "2");
    assert!(second.stderr.contains(DISABLED), "{}", second.stderr);
    shell
}

#[test]
fn reinstalled_script_is_no_longer_off() {
    let shell = tripped_shell();
    reinstall(&shell, "slow", "echo FIXED");

    let run = render(&shell, "3");

    assert!(run.stdout.contains("FIXED"), "{:?}", run.stdout);
}

#[test]
fn reinstall_of_the_same_version_drops_the_cached_text() {
    let shell = Shell::new("\"seg\"");
    let dir = scaffold(&shell, "seg", "echo OLD");
    let manifest = dir.join("segments/seg.toml");
    let text = std::fs::read_to_string(&manifest).expect("read segment manifest");
    std::fs::write(&manifest, text.replace("ttl_secs = 5", "ttl_secs = 600"))
        .expect("write segment manifest");
    let first = render(&shell, "1");
    assert!(first.stdout.contains("OLD"), "{:?}", first.stdout);

    reinstall(&shell, "seg", "echo NEW");
    let second = render(&shell, "2");

    assert!(second.stdout.contains("NEW"), "{:?}", second.stdout);
    assert!(!second.stdout.contains("OLD"), "{:?}", second.stdout);
}

#[test]
fn an_unchanged_script_stays_off() {
    let shell = tripped_shell();

    for cmd in ["3", "4"] {
        let run = render(&shell, cmd);
        assert!(!run.stderr.contains(DISABLED), "{cmd}: {}", run.stderr);
    }
}

#[test]
fn a_repaint_after_a_reinstall_keeps_the_text() {
    let shell = Shell::new("\"seg\"");
    scaffold(&shell, "seg", "echo OLD");
    render(&shell, "1");

    reinstall(&shell, "seg", "echo NEW");
    let repaint = render(&shell, "1");

    assert!(repaint.stdout.contains("OLD"), "{:?}", repaint.stdout);
}

/// A theme that styles only `aws`, followed by `more`.
fn theme(more: &str) -> String {
    format!(
        "extends = \"default\"\n\
         [segments.AWS]\nbg_color = \"#111111\"\ntext_color = \"#222222\"\n{more}"
    )
}

/// One prompt drawing the plugin segments `ids` under `theme_toml`. Each
/// prints its own name in brackets; `aws` adds the variant `prod`.
fn styled_prompt(ids: &[&str], theme_toml: &str) -> String {
    let segments: Vec<String> = ids.iter().map(|id| format!("\"{id}\"")).collect();
    let shell = Shell::with_theme(&segments.join(", "), "mine", Some(theme_toml));
    for id in ids {
        let variant = if *id == "aws" { "prod" } else { "" };
        scaffold(
            &shell,
            id,
            &format!("printf '%s\\n%s\\n' '[{id}]' '{variant}'"),
        );
    }
    render(&shell, "1").stdout
}

/// The colour sequence in force at segment `id`'s text.
fn colours<'p>(prompt: &'p str, id: &str) -> &'p str {
    let (before, _) = prompt
        .split_once(&format!("[{id}]"))
        .unwrap_or_else(|| panic!("no segment {id} in {prompt:?}"));
    let (_, sgr) = before.rsplit_once("\u{1b}[").expect("a colour sequence");
    sgr.split_once('m').expect("a colour sequence end").0
}

#[test]
fn an_unstyled_variant_keeps_the_segments_own_style() {
    let prompt = styled_prompt(
        &["aws", "aws-prod"],
        &theme(
            "[segments.aws-prod]\nicon = \"ICON\"\nbg_color = \"#ff0000\"\n\
             text_color = \"#ffffff\"\n",
        ),
    );

    assert_eq!(colours(&prompt, "aws"), "38;2;34;34;34;48;2;17;17;17");
    assert_eq!(prompt.matches("ICON").count(), 1, "{prompt:?}");
    assert_eq!(
        colours(&prompt, "aws-prod"),
        "38;2;255;255;255;48;2;255;0;0"
    );
}

#[test]
fn a_segment_without_a_section_takes_no_variant_colours() {
    let prompt = styled_prompt(
        &["aws", "aws-prod"],
        &theme("prod_bg_color = \"#00ff00\"\nprod_text_color = \"#010101\"\n"),
    );

    assert_eq!(colours(&prompt, "aws"), "38;2;1;1;1;48;2;0;255;0");
    assert_eq!(colours(&prompt, "aws-prod"), "39;49");
}

#[test]
fn a_segment_without_a_cap_draws_no_other_segments_icon() {
    let prompt = styled_prompt(
        &["aws", "aws-open"],
        &theme("[segments.aws-open]\nicon = \"CAP\"\n"),
    );

    assert_eq!(prompt.matches("CAP").count(), 1, "{prompt:?}");
    assert!(prompt.contains("CAP [aws-open]"), "{prompt:?}");
}

#[test]
fn an_unstyled_segment_takes_no_builtin_colours() {
    let prompt = styled_prompt(&["git-clean", "other"], &theme(""));

    assert_eq!(colours(&prompt, "git-clean"), colours(&prompt, "other"));
}

#[test]
fn a_styled_variant_is_still_applied() {
    let prompt = styled_prompt(
        &["aws"],
        &theme("prod_bg_color = \"#00ff00\"\nprod_icon = \"PRODICON\"\n"),
    );

    assert_eq!(colours(&prompt, "aws"), "38;2;34;34;34;48;2;0;255;0");
    assert!(prompt.contains("PRODICON [aws]"), "{prompt:?}");
    // The closing separator starts from the variant's background.
    assert!(prompt.contains("38;2;0;255;0"), "{prompt:?}");
}
