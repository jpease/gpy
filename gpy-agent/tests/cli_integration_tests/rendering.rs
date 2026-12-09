use super::*;

#[test]
fn test_fish_rendered_delimiter_when_not_last_git() {
    let temp_repo = create_test_git_repo().expect("Failed to create test git repo");
    let temp_path = temp_repo.path();

    let (exit_code, stdout, stderr) = run_gpy_agent(&[
        "oneshot",
        "git",
        "--cwd",
        temp_path.to_string_lossy().as_ref(),
        "--format",
        "ansi",
        "--not-last",
    ]);

    assert_eq!(exit_code, 0_i32, "Command failed: {stderr}");
    assert!(!stdout.is_empty(), "Output should not be empty");

    assert_delimiter_usage(&stdout, false, "git");
}

#[test]
fn test_fish_rendered_delimiter_when_is_last_git() {
    let temp_repo = create_test_git_repo().expect("Failed to create test git repo");
    let temp_path = temp_repo.path();

    let (exit_code, stdout, stderr) = run_gpy_agent(&[
        "oneshot",
        "git",
        "--cwd",
        temp_path.to_string_lossy().as_ref(),
        "--format",
        "ansi",
        // No --not-last: is_last=true.
    ]);

    assert_eq!(exit_code, 0_i32, "Command failed: {stderr}");
    assert!(!stdout.is_empty(), "Output should not be empty");

    assert_delimiter_usage(&stdout, true, "git");
}

/// `oneshot lang` on a Rust project (language listed in the test config's
/// `ui.enabled_segments`) must render a delimiter-closed segment.
fn assert_lang_delimiter(is_last: bool) {
    let temp_project = create_test_rust_project().expect("Failed to create test Rust project");
    let cwd = temp_project.path().to_string_lossy().into_owned();
    let mut args = vec!["oneshot", "lang", "--cwd", &cwd, "--format", "ansi"];
    if !is_last {
        args.push("--not-last");
    }

    let (exit_code, stdout, stderr) = run_gpy_agent(&args);

    assert_eq!(exit_code, 0_i32, "Command failed: {stderr}");
    assert!(!stdout.is_empty(), "Output should not be empty");
    assert_delimiter_usage(&stdout, is_last, "language");
}

#[test]
fn test_fish_rendered_delimiter_when_not_last_lang() {
    assert_lang_delimiter(false);
}

#[test]
fn test_fish_rendered_delimiter_when_is_last_lang() {
    assert_lang_delimiter(true);
}

/// Plain text of a default-theme `oneshot <segment>` render with `extra` flags.
fn default_theme_pill_text(env: &CliTestEnv, args: &[&str], extra: &[&str]) -> String {
    let mut all = vec!["oneshot"];
    all.extend_from_slice(args);
    all.extend_from_slice(&["--format", "ansi"]);
    all.extend_from_slice(extra);
    let output = env
        .run_gpy_agent(&all)
        .expect("failed to run gpy-agent oneshot");
    output.assert_success("oneshot pill");
    strip_ansi_codes(output.stdout.trim_end_matches('\n'))
}

/// Every default-theme pill carries exactly one leading space inside the pill:
/// first position has no opening cap, any other position opens with the cap.
#[test]
fn test_cli_oneshot_default_theme_pills_have_one_leading_space() {
    let env = CliTestEnv::new().expect("failed to create CLI test env");
    let open = '\u{e0ba}';
    let close = '\u{e0bc}';
    let gap = ' ';
    let cases: [(&[&str], &str); 3] = [
        (&["exit-status", "--exit-code", "0"], "\u{f058}"),
        (&["exit-status", "--exit-code", "2"], "\u{f057}"),
        // A negative value parses as a value, not a flag, and is a failure.
        (&["exit-status", "--exit-code", "-1"], "\u{f057}"),
    ];
    for (args, content) in cases {
        let first = default_theme_pill_text(&env, args, &["--first", "--not-last"]);
        assert_eq!(
            first,
            format!(" {content}{gap}{close}"),
            "first pill: one leading space, no opening cap ({args:?})"
        );
        let middle = default_theme_pill_text(&env, args, &["--not-last"]);
        assert_eq!(
            middle,
            format!("{open} {content}{gap}{close}"),
            "non-first pill opens with the cap then one space ({args:?})"
        );
    }
}

/// Every numeric SGR parameter from all `\x1b[...m` sequences, including
/// combined ones like `\x1b[30;42m`.
fn ansi_sgr_params(output: &str) -> Vec<u16> {
    let re = regex::Regex::new(r"\x1b\[([0-9;]*)m").unwrap();
    let mut params = Vec::new();
    for caps in re.captures_iter(output) {
        for part in caps[1].split(';') {
            if let Ok(value) = part.parse::<u16>() {
                params.push(value);
            }
        }
    }
    params
}

fn has_ansi_foreground_colors(output: &str) -> bool {
    ansi_sgr_params(output)
        .iter()
        .any(|&n| (30..=37).contains(&n) || (90..=97).contains(&n))
}

fn has_ansi_background_colors(output: &str) -> bool {
    ansi_sgr_params(output)
        .iter()
        .any(|&n| (40..=47).contains(&n) || (100..=107).contains(&n))
}

#[test]
fn test_fish_rendered_uses_theme_colors_not_default() {
    let temp_repo = create_test_git_repo().expect("Failed to create test git repo");
    let temp_path = temp_repo.path();

    // Dirty repo so output is colored.
    fs::write(temp_path.join("test.txt"), "test").ok();

    let (exit_code, stdout, stderr) = run_gpy_agent(&[
        "oneshot",
        "git",
        "--cwd",
        temp_path.to_string_lossy().as_ref(),
        "--format",
        "ansi",
    ]);

    assert_eq!(exit_code, 0_i32, "Command failed: {stderr}");
    assert!(!stdout.is_empty(), "Output should not be empty");

    assert!(
        stdout.contains("\x1b["),
        "ansi output should contain ANSI escape codes. Got: {stdout}"
    );

    // Theme colors, not 39m/49m defaults.
    let uses_foreground_colors = has_ansi_foreground_colors(&stdout);
    assert!(
        uses_foreground_colors,
        "Output should use specific foreground colors (30-37m or 90-97m), not default (39m). Got: {stdout}"
    );

    let uses_background_colors = has_ansi_background_colors(&stdout);
    assert!(
        uses_background_colors,
        "Output should use specific background colors (40-47m or 100-107m), not default (49m). Got: {stdout}"
    );
}
