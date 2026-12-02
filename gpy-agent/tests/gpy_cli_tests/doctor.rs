use super::NONEXISTENT_THEME_NAME;
use crate::cli_harness::CliTestEnv;
use std::fs;

#[test]
fn test_doctor_accepts_starship_recommended_segments() {
    // The default CliTestEnv config pins `ui.enabled_segments`, and `theme use`
    // never overrides a user-set layout field, so the starship order would not
    // be applied and this test would pass vacuously. Start from a config that
    // leaves the layout unset.
    let env = CliTestEnv::with_config("[ui]\ntheme = \"default\"\n")
        .expect("Failed to create isolated CLI test environment");

    let bundled = [("GPY_BUNDLED_PLUGIN_DIR", env.bundled_plugins_dir())];
    let theme_use = env
        .run_gpy_with_env(&["theme", "use", "starship", "--force"], &bundled)
        .expect("Failed to run gpy theme use starship --force");
    theme_use.assert_success("gpy theme use starship --force");
    assert!(
        theme_use.stdout.contains("ui.enabled_segments: ")
            && theme_use.stdout.contains("→ username hostname"),
        "starship layout should have been applied: {:?}",
        theme_use.stdout
    );

    // No agent runs in CliTestEnv, so doctor's exit code is not asserted.
    let output = env
        .run_gpy_with_env(&["doctor"], &bundled)
        .expect("Failed to run gpy doctor");
    assert!(
        output
            .stdout
            .contains("ok: Enabled segments: All segments recognized"),
        "doctor should accept the starship layout: {:?}",
        output.stdout
    );
    assert!(
        !output.stdout.contains("Unrecognized segments"),
        "doctor should not flag shipped segments: {:?}",
        output.stdout
    );
}

#[test]
fn doctor_points_uninstalled_bundled_segments_at_setup() {
    let env = CliTestEnv::with_config(
        "[ui]\nenabled_segments = [\"username\", \"usrname\", \"directory\"]\n",
    )
    .expect("Failed to create isolated CLI test environment");

    // No GPY_BUNDLED_PLUGIN_DIR: the bundled root is the (empty) data root's,
    // which `gpy setup` fills.
    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    assert!(
        output.stdout.contains("Unrecognized segments found"),
        "missing bundled plugin must stay a failure: {output:?}"
    );
    assert!(
        output.stdout.contains("Remediation: Run `gpy setup`"),
        "bundled segment must point at `gpy setup`: {output:?}"
    );
    assert!(
        output.stdout.contains("Check for typos"),
        "a genuinely unknown segment keeps the typo remediation: {output:?}"
    );
}

#[test]
fn doctor_does_not_send_an_overridden_bundled_dir_to_setup() {
    let env = CliTestEnv::with_config("[ui]\nenabled_segments = [\"username\", \"directory\"]\n")
        .expect("Failed to create isolated CLI test environment");
    let empty_bundled = env.config_dir().join("empty-bundled");
    fs::create_dir_all(&empty_bundled).expect("Failed to create empty bundled dir");

    let output = env
        .run_gpy_with_env(
            &["doctor"],
            &[("GPY_BUNDLED_PLUGIN_DIR", empty_bundled.as_path())],
        )
        .expect("Failed to run gpy doctor");
    assert!(
        output.stdout.contains("Unrecognized segments found"),
        "missing bundled plugin must stay a failure: {output:?}"
    );
    assert!(
        output.stdout.contains(&format!(
            "GPY_BUNDLED_PLUGIN_DIR points at {}",
            empty_bundled.display()
        )),
        "the remediation must name the override: {output:?}"
    );
    assert!(
        !output.stdout.contains("Remediation: Run `gpy setup`"),
        "`gpy setup` never installs into the override: {output:?}"
    );
}

#[test]
fn doctor_reports_unknown_config_key() {
    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    fs::write(env.config_path(), "[git]\nenabeld = true\n").expect("Failed to write config");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    assert!(
        output.stdout.contains("1 unknown key ignored")
            && output.stdout.contains("- git.enabeld")
            && output.stdout.lines().any(
                |line| line.trim_start().starts_with("Path: ") && line.ends_with("config.toml")
            ),
        "doctor must name the unknown key and its file: {output:?}"
    );
}

/// 0.6-era `starship` override: `format`/`show_always` on a segment that became a plugin.
const STALE_STARSHIP_THEME: &str =
    "[ui]\nseparator = \" \"\n\n[segments.username]\nformat = \"{value}\"\nshow_always = true\n";

#[test]
fn doctor_warns_on_broken_inactive_builtin_override_without_failing() {
    let baseline_env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    let baseline = baseline_env
        .run_gpy(&["doctor"])
        .expect("Failed to run gpy doctor");

    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    fs::write(env.themes_dir().join("starship.toml"), STALE_STARSHIP_THEME)
        .expect("Failed to write stale override");

    let output = env
        .run_gpy(&["doctor", "--verbose"])
        .expect("Failed to run gpy doctor");
    let stdout = &output.stdout;
    assert!(
        stdout.contains("starship: full copy") && stdout.contains("themes"),
        "doctor must list the override by name and directory: {output:?}"
    );
    assert!(
        stdout.contains("fails to load"),
        "a broken inactive override is a warning: {output:?}"
    );
    assert_eq!(
        stdout.matches("gpy theme reset starship").count(),
        1,
        "the recovery hint appears exactly once: {output:?}"
    );
    assert_eq!(
        output.exit_code, baseline.exit_code,
        "an inactive override warning must not change doctor's exit status: {output:?}"
    );
    assert_eq!(
        stdout.matches("Issues were found").count(),
        baseline.stdout.matches("Issues were found").count(),
        "the overall verdict is unchanged by the warning: {output:?}"
    );
}

#[test]
fn doctor_lists_valid_builtin_override_as_ok() {
    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    fs::write(
        env.themes_dir().join("starship.toml"),
        include_str!("../../../config/themes/starship.toml"),
    )
    .expect("Failed to write override");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    let line = output
        .stdout
        .lines()
        .find(|l| l.contains("starship: full copy"))
        .expect("doctor must list the override");
    assert!(
        line.starts_with("   ok: starship") && line.contains("full copy, inactive"),
        "a valid override loads OK: {output:?}"
    );
    assert!(
        !output.stdout.contains("fails to load"),
        "a valid override raises no warning: {output:?}"
    );
}

#[test]
fn test_doctor_checks_config() {
    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    let config_path = env.config_path();
    let valid_config = r#"
[agent]
enabled = true

[git]

[language]

[ui]
theme = "default"
enabled_segments = ["clock", "duration", "language", "directory", "git"]
"#;
    fs::write(&config_path, valid_config).expect("Failed to write config");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    // No agent runs in this env: a warning, not a failure.
    assert_eq!(
        output.exit_code, 0_i32,
        "a not-running agent only warns: {output:?}"
    );
    assert!(output.stdout.contains("warn:"), "{output:?}");
    let stdout = output.stdout;
    assert!(
        stdout.contains("warn: Process: Not running"),
        "doctor must not report a stopped agent as running: {stdout}"
    );
    assert!(
        stdout.contains("GPY Doctor - System Health Report"),
        "Should show diagnostics header"
    );
    assert!(stdout.contains("Config file:"), "Should check config");
    assert!(stdout.contains("Theme:"), "Should check theme");
    assert!(
        stdout.contains("Enabled segments:"),
        "Should check segments"
    );
    assert!(stdout.contains("Agent binary:"), "Should check binaries");
}

#[test]
fn test_doctor_reports_missing_configured_theme() {
    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    let config_path = env.config_path();
    let config = format!(
        r#"
[agent]
enabled = true

[ui]
theme = "{NONEXISTENT_THEME_NAME}"
enabled_segments = ["clock"]
"#
    );
    fs::write(&config_path, config).expect("Failed to write config");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    let combined = format!("{}{}", output.stdout, output.stderr);

    assert!(
        combined.contains(NONEXISTENT_THEME_NAME) && combined.contains("not found"),
        "doctor should report the configured theme as missing. Output: {combined}"
    );
    // Scoped to the theme's own line: the palette check legitimately prints
    // the same "Loaded successfully" phrase for the (valid) default palette.
    assert!(
        !combined.contains(&format!("Loaded successfully ('{NONEXISTENT_THEME_NAME}'")),
        "doctor must not report a missing theme as loaded. Output: {combined}"
    );
    assert!(
        !output.stdout.contains("Fix the segment `format` template"),
        "a missing theme is not a template error. Output: {}",
        output.stdout
    );
    assert!(
        output.stdout.contains("Skipped (theme failed to load)"),
        "template line should be skipped when the theme fails to load. Output: {}",
        output.stdout
    );
}

#[test]
fn test_doctor_basic_checks() {
    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    let config_path = env.config_path();
    let valid_config = r#"
[agent]
enabled = true

[git]

[language]

[ui]
theme = "default"
enabled_segments = ["clock", "duration", "language", "directory", "git"]
"#;
    fs::write(&config_path, valid_config).expect("Failed to write config");

    // No agent runs in this env: a warning, not a failure.
    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    assert_eq!(
        output.exit_code, 0_i32,
        "a not-running agent only warns: {output:?}"
    );
    assert!(output.stdout.contains("warn:"), "{output:?}");
    let stdout = output.stdout;
    assert!(
        stdout.contains("ok: Config file: Valid"),
        "a valid config passes its check: {stdout}"
    );

    assert!(
        stdout.contains("diagnostics") || stdout.contains("Config file:"),
        "Should show diagnostics output"
    );
}

#[test]
fn test_doctor_with_invalid_theme() {
    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    let themes_dir = env.themes_dir();

    fs::write(
        themes_dir.join("broken.toml"),
        r#"
[ui]

[segments.character]
success_symbol = "❯"
success_color = "invalid-color"
"#,
    )
    .expect("Failed to write broken theme");

    let config_path = env.config_path();
    let invalid_config = r#"
[agent]
enabled = true

[ui]
theme = "broken"
enabled_segments = ["clock"]
"#;
    fs::write(&config_path, invalid_config).expect("Failed to write config");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    let combined = format!("{}{}", output.stdout, output.stderr);

    assert!(
        combined.contains("theme")
            && combined.contains("Reason:")
            && combined.contains("Remediation:"),
        "Should detect missing theme with actionable guidance. Output: {combined}"
    );
}

#[test]
fn test_doctor_with_broken_segment_template() {
    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    let themes_dir = env.themes_dir();

    // A theme whose git.format has an unbalanced bracket must fail doctor.
    fs::write(
        themes_dir.join("badtemplate.toml"),
        r#"
[ui]

[segments.character]
success_symbol = "❯"
success_color = "white"

[segments.git]
format = "on [$branch(green)"
"#,
    )
    .expect("Failed to write broken-template theme");

    let config_path = env.config_path();
    let invalid_config = r#"
[agent]
enabled = true

[ui]
theme = "badtemplate"
enabled_segments = ["git"]
"#;
    fs::write(&config_path, invalid_config).expect("Failed to write config");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    let combined = format!("{}{}", output.stdout, output.stderr);

    assert_ne!(
        output.exit_code, 0_i32,
        "Doctor should exit non-zero for a broken segment template. Output: {combined}"
    );
    assert!(
        combined.contains("segment 'git'"),
        "Output should name the offending segment. Output: {combined}"
    );
}

#[test]
fn test_doctor_with_malformed_config() {
    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");

    let config_path = env.config_path();
    let malformed_config = r"
[agent
enabled = true
this is not valid toml
";
    fs::write(&config_path, malformed_config).expect("Failed to write malformed config");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    let combined = format!("{}{}", output.stdout, output.stderr);

    assert!(
        combined.contains("config") || combined.contains("error") || combined.contains("TOML"),
        "Should detect malformed config. Output: {combined}"
    );
}

#[test]
fn doctor_lists_agent_tuning_and_warns_on_ignored_env() {
    let env = CliTestEnv::with_config("[agent]\nenabled = false\n")
        .expect("Failed to create isolated CLI test environment");

    let output = env
        .run_gpy_with_env(&["doctor"], &[("GPY_DEBOUNCE_MS", "abc")])
        .expect("Failed to run gpy doctor");
    assert!(
        output.stdout.contains("[Agent tuning]"),
        "doctor must print the Agent tuning section: {output:?}"
    );
    let line = output
        .stdout
        .lines()
        .find(|line| line.contains("GPY_DEBOUNCE_MS"))
        .unwrap_or_else(|| panic!("no GPY_DEBOUNCE_MS line: {output:?}"));
    assert!(
        line.contains("ignored") && line.contains("100 ms"),
        "an ignored value must say so and show the default: {line:?}"
    );
    assert_eq!(
        output.exit_code, 0_i32,
        "an ignored tunable is a warning, not a failure: {output:?}"
    );
}

/// The variables `gpy prompt` reads are listed too, with what the prompt
/// makes of them.
#[test]
fn doctor_lists_the_prompt_environment() {
    let env = CliTestEnv::with_config("[agent]\nenabled = false\n")
        .expect("Failed to create isolated CLI test environment");

    let output = env
        .run_gpy_with_env(
            &["doctor"],
            &[("GPY_IPC_TIMEOUT_MS", "soon"), ("GPY_SHOW_STATUS", " off ")],
        )
        .expect("Failed to run gpy doctor");
    assert!(
        output.stdout.contains("[Prompt environment]"),
        "doctor must print the Prompt environment section: {output:?}"
    );
    let line = |name: &str| {
        output
            .stdout
            .lines()
            .find(|line| line.contains(name))
            .unwrap_or_else(|| panic!("no {name} line: {output:?}"))
            .to_owned()
    };
    let timeout = line("GPY_IPC_TIMEOUT_MS");
    assert!(
        timeout.contains("ignored") && timeout.contains("150 ms"),
        "an ignored value must say so and show the default: {timeout:?}"
    );
    let status = line("GPY_SHOW_STATUS");
    assert!(
        status.contains("off (env)"),
        "a padded flag counts: {status:?}"
    );
}

/// A relative path variable is ignored; doctor names it and says why.
#[test]
fn doctor_flags_a_relative_path_variable() {
    let env = CliTestEnv::with_config("[agent]\nenabled = false\n")
        .expect("Failed to create isolated CLI test environment");

    let output = env
        .run_gpy_with_env(&["doctor"], &[("GPY_AGENT_SOCKET_PATH", "gpy.sock")])
        .expect("Failed to run gpy doctor");
    let line = output
        .stdout
        .lines()
        .find(|line| line.contains("GPY_AGENT_SOCKET_PATH"))
        .unwrap_or_else(|| panic!("no GPY_AGENT_SOCKET_PATH line: {output:?}"));
    assert!(
        line.contains("ignored \"gpy.sock\": expected an absolute path"),
        "{line:?}"
    );
    assert_eq!(
        output.exit_code, 0_i32,
        "a warning, not a failure: {output:?}"
    );
}

#[test]
fn doctor_warns_on_an_unknown_config_key() {
    let env = CliTestEnv::with_config(
        "[agent]\nenabled = false\n\n[git]\nenabledd = false\n\n[ui]\nenabled_segments = [\"directory\", \"git\"]\n",
    )
    .expect("Failed to create isolated CLI test environment");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");

    output.assert_success("gpy doctor");
    let report = output.stdout.split("Summary:").next().unwrap_or_default();
    let listed = report
        .lines()
        .filter(|line| line.contains("git.enabledd"))
        .count();
    assert_eq!(listed, 1, "the key is listed once: {output:?}");
    assert_eq!(
        report.matches("unknown key ignored").count(),
        1,
        "one unknown-key warning: {output:?}"
    );
}

/// Variables at their default are counted, not listed, unless `--verbose`.
#[test]
fn doctor_lists_only_non_default_tuning_unless_verbose() {
    let env = CliTestEnv::with_config("[agent]\nenabled = false\n")
        .expect("Failed to create isolated CLI test environment");

    let brief = env
        .run_gpy_with_env(&["doctor"], &[("GPY_DEBOUNCE_MS", "250")])
        .expect("Failed to run gpy doctor");
    assert!(
        brief.stdout.contains("GPY_DEBOUNCE_MS = 250 ms (env)"),
        "a set variable is listed: {brief:?}"
    );
    assert!(
        !brief.stdout.contains("GPY_PROFILE"),
        "a variable at its default is not listed: {brief:?}"
    );
    assert!(
        brief
            .stdout
            .contains("at default (`gpy doctor --verbose` lists them)"),
        "the count of hidden variables points at --verbose: {brief:?}"
    );

    let verbose = env
        .run_gpy_with_env(&["doctor", "--verbose"], &[("GPY_DEBOUNCE_MS", "250")])
        .expect("Failed to run gpy doctor --verbose");
    assert!(
        verbose.stdout.contains("GPY_PROFILE = off (default)"),
        "--verbose lists every variable: {verbose:?}"
    );
}

/// The closing summary counts the warnings and lists each, without turning
/// them into a failure.
#[test]
fn doctor_summary_counts_and_lists_warnings() {
    let env = CliTestEnv::with_config("[agent]\nenabled = false\n")
        .expect("Failed to create isolated CLI test environment");

    let output = env
        .run_gpy_with_env(&["doctor"], &[("GPY_DEBOUNCE_MS", "abc")])
        .expect("Failed to run gpy doctor");
    let summary = output
        .stdout
        .split("Summary:")
        .nth(1)
        .unwrap_or_else(|| panic!("no Summary: {output:?}"));
    assert!(
        summary.contains("No check failed;") && summary.contains("warning"),
        "the summary must count the warnings: {summary:?}"
    );
    assert!(
        summary.contains("GPY_DEBOUNCE_MS"),
        "the summary must list the warning: {summary:?}"
    );
    assert!(
        !summary.contains("All checks passed"),
        "warnings must not read as a clean pass: {summary:?}"
    );
    assert_eq!(
        output.exit_code, 0_i32,
        "warnings do not fail doctor: {output:?}"
    );
}

/// A warning with a known fix is followed by the command that clears it.
#[test]
fn doctor_summary_names_the_fix_for_a_warning() {
    let env = CliTestEnv::with_config("[agent]\nenabled = false\n\n[git]\nenabeld = true\n")
        .expect("Failed to create isolated CLI test environment");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    let summary = output
        .stdout
        .split("Summary:")
        .nth(1)
        .unwrap_or_else(|| panic!("no Summary: {output:?}"));
    assert!(summary.contains("git.enabeld"), "{summary:?}");
    assert!(summary.contains("→ gpy config open"), "{summary:?}");
}

/// Several unknown keys in one file are one warning.
#[test]
fn doctor_groups_unknown_keys_of_one_file() {
    let env =
        CliTestEnv::with_config("[agent]\nenabled = false\n\n[git]\nenabeld = true\nshwo = true\n")
            .expect("Failed to create isolated CLI test environment");

    let output = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    let report = output.stdout.split("Summary:").next().unwrap_or_default();
    let headlines = report
        .lines()
        .filter(|l| l.contains("unknown keys"))
        .count();
    assert_eq!(headlines, 1, "one warning for the file: {output:?}");
    assert!(
        report.contains("\n         - git.enabeld\n         - git.shwo\n"),
        "the keys are listed under it, one per line: {output:?}"
    );
}

/// Without `--verbose` a broken inactive override shows its cause on one line
/// and points at the full diagnostic.
#[test]
fn doctor_shows_one_line_for_a_broken_override_unless_verbose() {
    let env = CliTestEnv::new().expect("Failed to create isolated CLI test environment");
    fs::write(env.themes_dir().join("starship.toml"), STALE_STARSHIP_THEME)
        .expect("Failed to write stale override");

    let brief = env.run_gpy(&["doctor"]).expect("Failed to run gpy doctor");
    assert!(
        brief.stdout.contains("segments.username.format"),
        "the cause stays: {brief:?}"
    );
    assert!(
        brief
            .stdout
            .contains("`gpy doctor --verbose` shows the full diagnostic"),
        "the full diagnostic is one flag away: {brief:?}"
    );
    assert!(
        !brief.stdout.contains("Recovery:") && !brief.stdout.contains("Check the key/value"),
        "the long recovery text is verbose-only: {brief:?}"
    );
}
