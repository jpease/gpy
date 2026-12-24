//! `gpy palette` through the real binary. Hermetic (no socket, no agent).
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![allow(clippy::panic)]

mod common;

use common::cli_harness::{CliCommandResult, CliTestEnv};
use std::fmt::Write as _;
use std::path::PathBuf;

/// The base16 scheme fixture shared with the import golden tests.
fn tokyo_night_fixture() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/base16/tokyo-night-dark.yaml");
    assert!(path.exists(), "fixture missing: {}", path.display());
    path
}

fn palette_section(env: &CliTestEnv) -> String {
    let config = std::fs::read_to_string(env.config_path()).expect("read config");
    config
        .lines()
        .find(|line| line.trim_start().starts_with("palette"))
        .map_or_default(str::to_owned)
}

fn assert_error_names(result: &CliCommandResult, needle: &str, context: &str) {
    assert_eq!(result.exit_code, 1_i32, "{context}: {result:?}");
    assert!(
        result.stderr.starts_with("Error: "),
        "{context}: one Error: line: {result:?}"
    );
    assert!(
        result.stderr.contains(needle),
        "{context}: must name {needle}: {result:?}"
    );
}

#[test]
fn list_shows_builtins_and_marks_the_active_one() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");

    let listed = env.run_gpy(&["palette", "list"]).expect("spawn gpy");
    listed.assert_success("gpy palette list");

    let entries: Vec<&str> = listed
        .stdout
        .lines()
        .filter(|line| line.starts_with("  "))
        .map(str::trim)
        .collect();
    assert!(
        entries.contains(&"default * [builtin]"),
        "the builtin default is listed and marked active: {listed:?}"
    );
    for builtin in [
        "nord",
        "starship",
        "catppuccin-mocha",
        "gruvbox-dark-medium",
    ] {
        assert!(
            entries.contains(&format!("{builtin} [builtin]").as_str()),
            "builtin {builtin} must be listed: {listed:?}"
        );
    }
}

#[test]
fn show_prints_the_active_palette_name() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");

    let shown = env.run_gpy(&["palette", "show"]).expect("spawn gpy");
    shown.assert_success("gpy palette show");
    assert_eq!(shown.stdout.trim(), "default", "{shown:?}");
}

#[test]
fn use_writes_ui_palette_and_show_follows() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");

    let switched = env.run_gpy(&["palette", "use", "nord"]).expect("spawn gpy");
    switched.assert_success("gpy palette use nord");
    assert!(
        switched.stdout.contains("Switched to 'nord' palette"),
        "{switched:?}"
    );
    assert_eq!(
        palette_section(&env).replace(' ', ""),
        "palette=\"nord\"",
        "ui.palette is persisted"
    );

    let shown = env.run_gpy(&["palette", "show"]).expect("spawn gpy");
    assert_eq!(shown.stdout.trim(), "nord", "{shown:?}");

    let listed = env.run_gpy(&["palette", "list"]).expect("spawn gpy");
    assert!(
        listed.stdout.contains("  nord * [builtin]"),
        "list marks the new active palette: {listed:?}"
    );
}

#[test]
fn use_unknown_palette_exits_1_naming_it() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");

    let result = env.run_gpy(&["palette", "use", "nope"]).expect("spawn gpy");
    assert_error_names(&result, "'nope'", "gpy palette use nope");
    assert!(
        palette_section(&env).is_empty(),
        "a failed switch leaves the config untouched (no ui.palette line is written)"
    );
    let shown = env.run_gpy(&["palette", "show"]).expect("spawn gpy");
    assert_eq!(shown.stdout.trim(), "default", "{shown:?}");
}

#[test]
fn validate_covers_active_named_file_and_unknown_targets() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");

    let active = env.run_gpy(&["palette", "validate"]).expect("spawn gpy");
    active.assert_success("gpy palette validate");
    assert!(active.stdout.contains("ok: Palette: "), "{active:?}");
    assert!(active.stdout.contains("is valid"), "{active:?}");
    assert!(
        active.stdout.contains("Source: active config palette"),
        "{active:?}"
    );

    let named = env
        .run_gpy(&["palette", "validate", "nord"])
        .expect("spawn gpy");
    named.assert_success("gpy palette validate nord");
    assert!(named.stdout.contains("'nord' is valid"), "{named:?}");

    let imported = env
        .run_gpy(&["palette", "import", tokyo_night_fixture().to_str().unwrap()])
        .expect("spawn gpy");
    imported.assert_success("gpy palette import");
    let file = env.config_dir().join("palettes/tokyo-night-dark.toml");
    assert!(file.exists(), "import writes {}", file.display());
    let by_file = env
        .run_gpy(&["palette", "validate", file.to_str().unwrap()])
        .expect("spawn gpy");
    by_file.assert_success("gpy palette validate <file>");
    assert!(by_file.stdout.contains("ok: Palette: "), "{by_file:?}");

    let unknown = env
        .run_gpy(&["palette", "validate", "nope"])
        .expect("spawn gpy");
    assert_eq!(unknown.exit_code, 1_i32, "{unknown:?}");
    assert!(
        unknown.stdout.contains("FAIL: Palette: Invalid"),
        "{unknown:?}"
    );
    assert!(unknown.stdout.contains("'nope'"), "{unknown:?}");
    assert!(
        unknown.stdout.contains("Remediation:"),
        "a failed validation carries a remediation hint: {unknown:?}"
    );
}

#[test]
fn import_names_the_palette_after_the_scheme_and_refuses_to_overwrite() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");
    let fixture = tokyo_night_fixture();

    let first = env
        .run_gpy(&["palette", "import", fixture.to_str().unwrap()])
        .expect("spawn gpy");
    first.assert_success("first import");
    assert!(
        first.stdout.contains("Imported palette 'tokyo-night-dark'"),
        "{first:?}"
    );

    let listed = env.run_gpy(&["palette", "list"]).expect("spawn gpy");
    assert!(
        listed.stdout.contains("  tokyo-night-dark [user]"),
        "an imported palette lists as user-provided: {listed:?}"
    );

    let second = env
        .run_gpy(&["palette", "import", fixture.to_str().unwrap()])
        .expect("spawn gpy");
    assert_error_names(&second, "already exists", "second import without --force");
    assert!(second.stderr.contains("--force"), "{second:?}");

    let forced = env
        .run_gpy(&["palette", "import", fixture.to_str().unwrap(), "--force"])
        .expect("spawn gpy");
    forced.assert_success("import --force");
}

#[test]
fn import_refuses_to_shadow_builtin_palette_without_force() {
    // A scheme named `Nord` imports as `nord`, a builtin palette; the
    // user file would silently shadow it.
    let env = CliTestEnv::new().expect("create isolated CLI test env");
    let slots = (0_u8..16_u8).fold(String::new(), |mut acc, slot| {
        writeln!(acc, "  base0{slot:X}: \"#2E3440\"").expect("write to String");
        acc
    });
    let scheme = env.root().join("nord.yaml");
    std::fs::write(
        &scheme,
        format!("system: \"base16\"\nname: \"Nord\"\npalette:\n{slots}"),
    )
    .expect("write scheme");
    let dest = env.config_dir().join("palettes").join("nord.toml");

    let refused = env
        .run_gpy(&["palette", "import", scheme.to_str().unwrap()])
        .expect("spawn gpy");
    assert_error_names(&refused, "builtin", "import over builtin nord");
    assert!(refused.stderr.contains("--name"), "{refused:?}");
    assert!(!dest.exists(), "no palette file written");

    let listed = env.run_gpy(&["palette", "list"]).expect("spawn gpy");
    assert!(listed.stdout.contains("  nord [builtin]"), "{listed:?}");

    env.run_gpy(&["palette", "import", scheme.to_str().unwrap(), "--force"])
        .expect("spawn gpy")
        .assert_success("import --force");
    assert!(dest.exists(), "--force writes the palette");
}

#[test]
fn import_honours_name_override_and_use_can_select_it() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");
    let fixture = tokyo_night_fixture();

    let imported = env
        .run_gpy(&[
            "palette",
            "import",
            fixture.to_str().unwrap(),
            "--name",
            "night",
        ])
        .expect("spawn gpy");
    imported.assert_success("import --name night");
    assert!(
        env.config_dir().join("palettes/night.toml").exists(),
        "the override names the written file"
    );

    let switched = env
        .run_gpy(&["palette", "use", "night"])
        .expect("spawn gpy");
    switched.assert_success("gpy palette use night");
    let shown = env.run_gpy(&["palette", "show"]).expect("spawn gpy");
    assert_eq!(shown.stdout.trim(), "night", "{shown:?}");
}

#[test]
fn import_rejects_a_traversal_name() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");
    let fixture = tokyo_night_fixture();

    let result = env
        .run_gpy(&[
            "palette",
            "import",
            fixture.to_str().unwrap(),
            "--name",
            "../../etc/passwd",
        ])
        .expect("spawn gpy");
    assert_eq!(
        result.exit_code, 1_i32,
        "traversal name must fail: {result:?}"
    );
    assert!(result.stderr.contains("invalid palette name"), "{result:?}");
    assert!(
        !env.config_dir().join("etc").exists() && !env.root().join("etc").exists(),
        "nothing is written outside the palettes directory"
    );
}

#[test]
fn palette_use_warns_about_each_segment_that_would_render_empty() {
    let env = CliTestEnv::with_config("[ui]\ntheme = \"mine\"\npalette = \"default\"\n")
        .expect("create isolated CLI test env");
    std::fs::create_dir_all(env.themes_dir()).expect("themes dir");
    std::fs::write(
        env.themes_dir().join("mine.toml"),
        "extends = \"default\"\n\n[segments.git]\nformat = \"[$branch](fg:no_such_role)\"\n\n[segments.directory]\nformat = \"[$path](fg:no_such_role)\"\n",
    )
    .expect("write theme");

    let result = env.run_gpy(&["palette", "use", "nord"]).expect("spawn gpy");

    result.assert_success("gpy palette use nord");
    let warnings: Vec<&str> = result
        .stdout
        .lines()
        .filter(|line| line.contains("would render empty with palette nord"))
        .collect();
    assert_eq!(warnings.len(), 2, "one warning per segment: {result:?}");
    assert!(warnings.iter().any(|line| line.contains("segment git")));
    assert!(
        warnings
            .iter()
            .any(|line| line.contains("segment directory"))
    );
    let shown = env.run_gpy(&["palette", "show"]).expect("spawn gpy");
    assert_eq!(shown.stdout.trim(), "nord", "it still switches: {shown:?}");
}

#[test]
fn palette_use_warns_about_a_theme_color_the_palette_lacks() {
    let env = CliTestEnv::with_config("[ui]\ntheme = \"mine\"\npalette = \"default\"\n")
        .expect("create isolated CLI test env");
    std::fs::create_dir_all(env.themes_dir()).expect("themes dir");
    std::fs::write(
        env.themes_dir().join("mine.toml"),
        "extends = \"default\"\n\n[segments.directory]\nbg_color = \"orange\"\ntext_color = \"orange\"\n",
    )
    .expect("write theme");
    let palettes = env.config_dir().join("palettes");
    std::fs::create_dir_all(&palettes).expect("palettes dir");
    std::fs::write(
        palettes.join("mini.toml"),
        "name = \"mini\"\n[colors]\nred = \"#ff0000\"\n",
    )
    .expect("write palette");

    let result = env.run_gpy(&["palette", "use", "mini"]).expect("spawn gpy");

    result.assert_success("gpy palette use mini");
    let warnings: Vec<&str> = result
        .stdout
        .lines()
        .filter(|line| line.contains("orange"))
        .collect();
    let [warning] = warnings.as_slice() else {
        panic!("one warning per segment: {result:?}");
    };
    assert!(
        warning.contains("segments.directory.bg_color") && warning.contains("palette mini"),
        "{warning}"
    );
    let shown = env.run_gpy(&["palette", "show"]).expect("spawn gpy");
    assert_eq!(shown.stdout.trim(), "mini", "it still switches: {shown:?}");
}

#[test]
fn import_refuses_a_case_variant_of_a_builtin_palette_without_force() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");
    let fixture = tokyo_night_fixture();
    let import = [
        "palette",
        "import",
        fixture.to_str().unwrap(),
        "--name",
        "Nord",
    ];
    let dest = env.config_dir().join("palettes").join("Nord.toml");

    let refused = env.run_gpy(&import).expect("spawn gpy");
    assert_error_names(&refused, "builtin palette 'nord'", "import as Nord");
    assert!(refused.stderr.contains("--name"), "{refused:?}");
    assert!(!dest.exists(), "no palette file written");

    env.run_gpy(&[&import[..], &["--force"]].concat())
        .expect("spawn gpy")
        .assert_success("import --name Nord --force");
    assert!(dest.exists(), "--force writes the palette");
}

#[test]
fn import_of_a_name_with_no_ascii_letters_asks_for_a_name() {
    let env = CliTestEnv::new().expect("create isolated CLI test env");
    let slots = (0_u8..16_u8).fold(String::new(), |mut acc, slot| {
        writeln!(acc, "base0{slot:X}: \"112233\"").expect("write to String");
        acc
    });
    let scheme = env.root().join("s.yaml");
    let write = |name: &str| {
        std::fs::write(&scheme, format!("scheme: \"{name}\"\n{slots}")).expect("write scheme");
    };
    let import = |extra: &[&str]| {
        let mut args = vec!["palette", "import", scheme.to_str().unwrap()];
        args.extend_from_slice(extra);
        env.run_gpy(&args).expect("spawn gpy")
    };
    let palettes = env.config_dir().join("palettes");

    for name in ["夜", "---"] {
        write(name);
        assert_error_names(&import(&[]), "--name", name);
        let written = std::fs::read_dir(&palettes).map_or(0, Iterator::count);
        assert_eq!(written, 0, "{name}: no palette written");
    }

    write("夜");
    import(&["--name", "yoru"]).assert_success("import --name yoru");
    assert!(palettes.join("yoru.toml").exists());

    write("Tokyo 夜");
    import(&[]).assert_success("import Tokyo 夜");
    assert!(palettes.join("tokyo.toml").exists());
}
