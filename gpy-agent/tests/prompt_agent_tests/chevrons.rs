//! `prev_bg` around pills the prompt draws itself and after language pills
//! (#307): a chevron in `fg:prev_bg` takes the colour of the pill before
//! it, whichever path drew that pill.

use crate::common::git::TestRepo;
use crate::common::wait::wait_until;
use crate::harness::{LANDING, Shell};
use serial_test::serial;
use std::time::Duration;

/// Every pill opens with `>` in the previous pill's background colour.
const CHEVRONS: &str = r#"extends = "default"
[segments.directory]
format = "[>](fg:prev_bg bg:$bg)[$path]($style)"
[segments.git]
format = "[>](fg:prev_bg bg:$bg)[$branch]($style)"
[segments.language]
format = "[$symbol]($style)"
"#;

const OFF: (&str, &str) = ("GPY_AGENT_ENABLED", "0");

/// A shell drawing `segments` with [`CHEVRONS`], icons off, in 16 colours
/// so a colour reads as its SGR code (`31` red, `32` green, `30` black).
fn shell(segments: &str) -> Shell {
    let shell = Shell::with_theme(segments, "chev", Some(CHEVRONS));
    configure(&shell, segments, "default");
    shell
}

fn configure(shell: &Shell, segments: &str, palette: &str) {
    shell
        .sandbox
        .env
        .write_config(&format!(
            "[agent]\nenabled = true\n\n[agent.supervisor]\nenabled = false\n\n\
             [language]\nshow_versions = false\n\n\
             [ui]\ntheme = \"chev\"\npalette = \"{palette}\"\nshow_icons = false\n\
             enabled_segments = [{segments}]\n"
        ))
        .expect("write config");
}

/// The foreground code of the `>` that opens the pill holding `text`.
fn chevron_before(prompt: &str, text: &str) -> String {
    let pill = prompt
        .find(text)
        .unwrap_or_else(|| panic!("no {text} in {prompt}"));
    let chevron = prompt
        .get(..pill)
        .and_then(|before| before.rfind('>'))
        .unwrap_or_else(|| panic!("no chevron before {text} in {prompt}"));
    let sgr = prompt
        .get(..chevron)
        .and_then(|before| before.rfind("\x1b["))
        .unwrap_or_else(|| panic!("no colour before the chevron in {prompt}"));
    let codes = prompt
        .get(sgr.saturating_add(2)..chevron)
        .unwrap_or_default();
    codes
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// A repository with a staged file (the git pill is red) or none (green).
fn repository(staged: bool) -> TestRepo {
    let repo = TestRepo::new().with_initial_commit();
    if staged {
        repo.create_file("staged.txt", "x").stage_file("staged.txt");
    }
    repo
}

const ANSI16: (&str, &str) = ("GPY_COLOR_DEPTH", "16");

/// With no agent the git pill is drawn in process: the directory after it
/// starts from the colour of the state just read, red for a changed
/// repository and green for a clean one, never an older recorded colour.
#[test]
#[serial]
fn a_oneshot_git_pill_hands_its_state_colour_to_the_next_chevron() {
    let shell = shell(r#""git", "directory""#);
    for (staged, expected) in [(true, "31"), (false, "32")] {
        let repo = repository(staged);
        let name = repo
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .expect("repository name")
            .to_owned();

        let run = shell.prompt(repo.path(), &[OFF, ANSI16]);

        assert_eq!(
            chevron_before(&run.stdout, &name),
            expected,
            "staged {staged}: {}",
            run.stdout
        );
    }
}

/// The git pill drawn in process starts from the pill before it: black
/// after the directory, not the terminal default.
#[test]
#[serial]
fn a_oneshot_git_pill_starts_from_the_previous_background() {
    let shell = shell(r#""directory", "git""#);
    let repo = repository(true);

    let run = shell.prompt(repo.path(), &[OFF, ANSI16]);

    assert_eq!(chevron_before(&run.stdout, "main"), "30", "{}", run.stdout);
}

/// After a language pill the next chevron takes that pill's colour (node is
/// green), not the language segment's plain background: from the agent's
/// cache, and from the detection the prompt runs with no agent.
#[test]
#[serial]
fn the_chevron_after_a_language_pill_takes_its_colour() {
    let shell = shell(r#""language", "directory""#);
    assert_node_colours_the_next_chevron(&shell, &["package.json"]);
}

/// A second language whose colour the palette lacks is not drawn, so the
/// next chevron still takes the first one's.
#[test]
#[serial]
fn the_chevron_after_a_language_that_is_not_drawn_takes_the_pill_before_it() {
    let segments = r#""language", "directory""#;
    let theme = format!("{CHEVRONS}swift_bg_color = \"orange\"\n");
    let shell = Shell::with_theme(segments, "chev", Some(&theme));
    let palettes = shell.root().join(".config/gpy/palettes");
    std::fs::create_dir_all(&palettes).expect("mkdir palettes");
    std::fs::write(
        palettes.join("bare.toml"),
        "name = \"bare\"\n[colors]\nred = \"red\"\n",
    )
    .expect("write palette");
    configure(&shell, segments, "bare");
    assert_node_colours_the_next_chevron(&shell, &["package.json", "Package.swift"]);
}

/// In a project holding `files`, node's among them, the directory pill after
/// the languages starts from node's green, with no agent and with one.
fn assert_node_colours_the_next_chevron(shell: &Shell, files: &[&str]) {
    let project = shell.root().join("webapp");
    std::fs::create_dir_all(&project).expect("mkdir");
    for file in files {
        std::fs::write(project.join(file), "{}").expect("write a marker file");
    }

    let agentless = shell.prompt(&project, &[OFF, ANSI16]);
    assert!(agentless.stdout.contains("node"), "{}", agentless.stdout);
    assert_eq!(
        chevron_before(&agentless.stdout, "webapp"),
        "32",
        "in process: {}",
        agentless.stdout
    );

    shell.sandbox.start_and_wait();
    let mut cached = String::new();
    let drawn = wait_until(LANDING, Duration::from_millis(50), || {
        cached = shell.prompt(&project, &[ANSI16]).stdout;
        cached.contains("node")
    });
    assert!(drawn, "the agent never cached the language: {cached}");
    assert_eq!(
        chevron_before(&cached, "webapp"),
        "32",
        "from the cache: {cached}"
    );
}
