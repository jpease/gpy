//! Integration tests for `gpy theme import`.
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]

use std::fs;

#[path = "common/cli_harness.rs"]
mod cli_harness;
use cli_harness::CliTestEnv;

const STARSHIP_SAMPLE: &str = r##"
format = "$directory$git_branch$git_status$rust$cmd_duration$character$kubernetes"
palette = "demo"

[palettes.demo]
accent = "#88c0d0"

[directory]
style = "bold cyan"

[git_branch]
symbol = " "
style = "bold purple"

[git_status]
style = "bold red"

[rust]
symbol = " "
style = "bold red"

[cmd_duration]
min_time = 2000
style = "bold yellow"

[character]
success_symbol = "[>](bold green)"
error_symbol = "[>](bold red)"
"##;

fn write_sample(env: &CliTestEnv) -> std::path::PathBuf {
    let path = env.root().join("starship.toml");
    fs::write(&path, STARSHIP_SAMPLE).unwrap();
    path
}

#[test]
fn import_writes_palette_and_theme_files() {
    let env = CliTestEnv::new().unwrap();
    let source = write_sample(&env);
    let result = env
        .run_gpy(&[
            "theme",
            "import",
            source.to_str().unwrap(),
            "--name",
            "demo",
        ])
        .unwrap();
    result.assert_success("theme import");

    let palette = env.config_dir().join("palettes").join("demo.toml");
    let theme = env.themes_dir().join("demo.toml");
    assert!(palette.exists(), "palette written");
    assert!(theme.exists(), "theme written");

    let theme_body = fs::read_to_string(&theme).unwrap();
    assert!(theme_body.contains("imported from starship.toml"));
    // Activation hints + warnings (kubernetes unsupported) surfaced.
    assert!(result.stdout.contains("gpy theme use demo"));
    assert!(result.stderr.contains("kubernetes"));
}

#[test]
fn activation_hints_list_palette_first_and_work_verbatim() {
    let env = CliTestEnv::new().unwrap();
    let source = env.root().join("cat.toml");
    fs::write(
        &source,
        "palette = \"catppuccin_mocha\"\n[git_branch]\nstyle = \"bold mauve\"\n[palettes.catppuccin_mocha]\nmauve = \"#cba6f7\"\n",
    )
    .unwrap();
    let result = env
        .run_gpy(&["theme", "import", source.to_str().unwrap(), "--name", "cat"])
        .unwrap();
    result.assert_success("theme import");

    let palette_at = result.stdout.find("gpy palette use cat");
    let theme_at = result.stdout.find("gpy theme use cat");
    assert!(
        palette_at.is_some() && theme_at.is_some() && palette_at < theme_at,
        "palette hint must precede theme hint: {}",
        result.stdout
    );

    // Run the printed hint commands verbatim, in the order printed.
    let hints: Vec<Vec<&str>> = result
        .stdout
        .lines()
        .filter_map(|line| line.trim().strip_prefix("gpy "))
        .map(|rest| rest.split_whitespace().collect())
        .filter(|args: &Vec<&str>| matches!(args.as_slice(), ["palette" | "theme", "use", _]))
        .collect();
    assert_eq!(hints.len(), 2, "two activation hints: {}", result.stdout);
    for args in hints {
        env.run_gpy(&args).unwrap().assert_success(&args.join(" "));
    }
}

#[test]
fn import_stdout_prints_both_artifacts_without_writing() {
    let env = CliTestEnv::new().unwrap();
    let source = write_sample(&env);
    let result = env
        .run_gpy(&[
            "theme",
            "import",
            source.to_str().unwrap(),
            "--name",
            "demo",
            "--stdout",
        ])
        .unwrap();
    result.assert_success("theme import --stdout");
    assert!(result.stdout.contains("# ---- palette ----"));
    assert!(result.stdout.contains("# ---- theme ----"));
    assert!(
        !env.themes_dir().join("demo.toml").exists(),
        "no file written for --stdout"
    );
}

#[test]
fn import_stdout_with_apply_layout_is_a_usage_error() {
    let env = CliTestEnv::new().unwrap();
    let source = write_sample(&env);
    let config_path = env.config_path();
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    let body = "[ui]\nenabled_segments = [\"directory\"]\n";
    fs::write(&config_path, body).unwrap();
    let result = env
        .run_gpy(&[
            "theme",
            "import",
            source.to_str().unwrap(),
            "--name",
            "demo",
            "--stdout",
            "--apply-layout",
        ])
        .unwrap();
    assert_eq!(result.exit_code, 2_i32, "stderr: {}", result.stderr);
    assert!(
        result.stderr.contains("cannot be used with"),
        "{}",
        result.stderr
    );
    assert_eq!(fs::read(&config_path).unwrap(), body.as_bytes());
    assert!(!env.themes_dir().join("demo.toml").exists());
}

#[test]
fn import_refuses_overwrite_without_force() {
    let env = CliTestEnv::new().unwrap();
    let source = write_sample(&env);
    let args = [
        "theme",
        "import",
        source.to_str().unwrap(),
        "--name",
        "demo",
    ];
    env.run_gpy(&args).unwrap().assert_success("first import");

    let second = env.run_gpy(&args).unwrap();
    assert_ne!(second.exit_code, 0_i32, "second import should fail");
    assert!(
        second.stderr.contains("--force") || second.stdout.contains("--force"),
        "expected --force hint in output"
    );

    let forced = env
        .run_gpy(&[
            "theme",
            "import",
            source.to_str().unwrap(),
            "--name",
            "demo",
            "--force",
        ])
        .unwrap();
    forced.assert_success("forced import");
}

#[test]
fn import_refuses_to_shadow_builtin_starship_without_force() {
    // `starship.toml` derives the name `starship`, which is a builtin
    // theme and palette; user files would silently replace both.
    let env = CliTestEnv::new().unwrap();
    let source = write_sample(&env);
    let theme = env.themes_dir().join("starship.toml");
    let palette = env.config_dir().join("palettes").join("starship.toml");

    let refused = env
        .run_gpy(&["theme", "import", source.to_str().unwrap()])
        .unwrap();
    assert_ne!(refused.exit_code, 0_i32, "import should fail: {refused:?}");
    assert!(refused.stderr.contains("builtin"), "{refused:?}");
    assert!(refused.stderr.contains("--name"), "{refused:?}");
    assert!(!theme.exists(), "no theme file written");
    assert!(!palette.exists(), "no palette file written");

    for kind in ["theme", "palette"] {
        let listed = env.run_gpy(&[kind, "list"]).unwrap();
        assert!(
            listed.stdout.contains("  starship [builtin]")
                || listed.stdout.contains("  starship * [builtin]"),
            "{kind} list: {listed:?}"
        );
    }

    env.run_gpy(&["theme", "import", source.to_str().unwrap(), "--force"])
        .unwrap()
        .assert_success("forced import");
    assert!(theme.exists(), "--force writes the theme");
    assert!(palette.exists(), "--force writes the palette");
}

#[test]
fn import_apply_layout_writes_enabled_segments() {
    let env = CliTestEnv::new().unwrap();
    let source = write_sample(&env);
    let result = env
        .run_gpy(&[
            "theme",
            "import",
            source.to_str().unwrap(),
            "--name",
            "demo",
            "--apply-layout",
        ])
        .unwrap();
    result.assert_success("theme import --apply-layout");

    let config = fs::read_to_string(env.config_path()).unwrap();
    assert!(config.contains("enabled_segments"));
    assert!(config.contains("directory"));
    assert!(config.contains("git"));
    assert!(config.contains("language"));
}

#[test]
fn import_missing_file_is_hard_error() {
    let env = CliTestEnv::new().unwrap();
    let result = env
        .run_gpy(&["theme", "import", "/no/such/starship.toml"])
        .unwrap();
    assert_ne!(result.exit_code, 0_i32, "missing file should fail");
    assert!(
        result.stderr.contains("not found") || result.stdout.contains("not found"),
        "expected 'not found' in output"
    );
}

#[test]
fn import_rejects_traversal_name() {
    let env = CliTestEnv::new().unwrap();
    let source = write_sample(&env);
    let result = env
        .run_gpy(&[
            "theme",
            "import",
            source.to_str().unwrap(),
            "--name",
            "../../etc/passwd",
        ])
        .unwrap();
    assert_ne!(result.exit_code, 0_i32, "traversal name must fail");
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("invalid artifact name") || combined.contains("path separator"),
        "expected path-traversal error in output, got: {combined}"
    );
}

#[test]
fn import_is_also_wired_into_the_gpy_binary() {
    let env = CliTestEnv::new().unwrap();
    let source = write_sample(&env);
    let result = env
        .run_gpy(&[
            "theme",
            "import",
            source.to_str().unwrap(),
            "--name",
            "demo",
        ])
        .unwrap();
    result.assert_success("gpy theme import");

    let palette = env.config_dir().join("palettes").join("demo.toml");
    let theme = env.themes_dir().join("demo.toml");
    assert!(palette.exists(), "palette written");
    assert!(theme.exists(), "theme written");
}

#[test]
fn import_warns_when_no_palette_defined() {
    let env = CliTestEnv::new().unwrap();
    let path = env.root().join("nopalette.toml");
    fs::write(
        &path,
        "format = \"$directory\"\n[directory]\nstyle = \"bold cyan\"\n",
    )
    .unwrap();
    let result = env
        .run_gpy(&["theme", "import", path.to_str().unwrap(), "--name", "np"])
        .unwrap();
    result.assert_success("import without palette");
    assert!(
        result.stderr.contains("no palette"),
        "expected 'no palette' warning in stderr"
    );
}

#[test]
fn import_refuses_a_case_variant_of_a_shipped_name() {
    let env = CliTestEnv::new().unwrap();
    let source = write_sample(&env);
    for (name, shipped) in [
        ("Text", "builtin theme 'text'"),
        ("Nord", "builtin palette 'nord'"),
        ("Default", "builtin theme 'default'"),
    ] {
        let result = env
            .run_gpy(&["theme", "import", source.to_str().unwrap(), "--name", name])
            .unwrap();

        assert_eq!(result.exit_code, 1_i32, "{name}: {result:?}");
        assert!(result.stderr.contains(shipped), "{name}: {result:?}");
        assert!(
            !env.config_dir()
                .join("palettes")
                .join(format!("{name}.toml"))
                .exists(),
            "{name}: no palette written"
        );
        // Listed, not `exists()`: the seeded `default.toml` answers for
        // `Default.toml` on a case-insensitive filesystem.
        let written = fs::read_dir(env.themes_dir())
            .unwrap()
            .any(|entry| entry.unwrap().file_name() == format!("{name}.toml").as_str());
        assert!(!written, "{name}: no theme written");
    }
}

const SEEDED_CONFIG: &str = r#"[ui]
two_line = false # kept
enabled_segments = [
    "directory", # where
    "git",
]
"#;

/// Import `source` over [`SEEDED_CONFIG`]; returns the run and the config text.
fn import_over_seeded_config(source: &str, apply: bool) -> (cli_harness::CliCommandResult, String) {
    let env = CliTestEnv::new().unwrap();
    let path = env.root().join("starship.toml");
    fs::write(&path, source).unwrap();
    let config_path = env.config_path();
    fs::create_dir_all(config_path.parent().unwrap()).unwrap();
    fs::write(&config_path, SEEDED_CONFIG).unwrap();
    let mut args = vec!["theme", "import", path.to_str().unwrap(), "--name", "demo"];
    if apply {
        args.push("--apply-layout");
    }
    let result = env.run_gpy(&args).unwrap();
    result.assert_success("theme import");
    let config = fs::read_to_string(&config_path).unwrap();
    (result, config)
}

fn enabled_segments(config: &str) -> Vec<String> {
    let table: toml::Table = toml::from_str(config).unwrap();
    let ui = table.get("ui").unwrap();
    assert_eq!(
        ui.get("two_line").and_then(toml::Value::as_bool),
        Some(false),
        "{config}"
    );
    ui.get("enabled_segments")
        .and_then(toml::Value::as_array)
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn import_apply_layout_writes_an_explicitly_empty_layout() {
    for (source, warned) in [
        ("format = \"$character\"\n", None),
        ("format = \"$kubernetes$character\"\n", Some("kubernetes")),
        (
            "format = \"$directory$character\"\n[directory]\ndisabled = true\n",
            Some("'directory' is disabled"),
        ),
    ] {
        let (result, config) = import_over_seeded_config(source, true);
        assert_eq!(enabled_segments(&config), Vec::<String>::new(), "{source}");
        assert!(
            result.stdout.contains("Applied enabled_segments"),
            "{result:?}"
        );
        if let Some(needle) = warned {
            assert!(result.stderr.contains(needle), "{result:?}");
        }
    }
}

#[test]
fn import_without_apply_layout_suggests_an_empty_layout() {
    let (result, config) = import_over_seeded_config("format = \"$character\"\n", false);
    assert!(
        result.stdout.contains("enabled_segments = []"),
        "{result:?}"
    );
    assert_eq!(config, SEEDED_CONFIG);
}

#[test]
fn import_of_a_source_without_format_recommends_no_layout() {
    let (result, config) = import_over_seeded_config("[character]\n", true);
    assert!(!result.stdout.contains("enabled_segments"), "{result:?}");
    assert_eq!(config, SEEDED_CONFIG);
}

#[test]
fn import_apply_layout_leaves_disabled_modules_out_of_dollar_all() {
    let (result, config) = import_over_seeded_config(
        "format = \"$all$character\"\n[directory]\ndisabled = true\n[hostname]\ndisabled = false\n",
        true,
    );
    assert_eq!(
        enabled_segments(&config),
        vec!["hostname", "duration", "language", "git"]
    );
    assert!(
        result
            .stderr
            .contains("module 'directory' is disabled (disabled = true); not imported and left out of the layout"),
        "{result:?}"
    );
}
