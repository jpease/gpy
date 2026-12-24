use super::{ImportArtifacts, build};
use crate::config::types::ColorSpec;
use crate::import::starship::WarningKind;
use crate::import::starship::model::parse;

const SAMPLE: &str = r##"
format = "$directory$git_branch$git_status$rust$cmd_duration$character"
palette = "demo"

[palettes.demo]
accent = "#88c0d0"

[directory]
format = "[$path]($style)[$read_only]($read_only_style) "
style = "bold cyan"

[git_branch]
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
success_symbol = "[❯](bold green)"
error_symbol = "[❯](bold red)"
"##;

#[test]
fn build_emits_parseable_palette_and_theme() {
    let model = parse(SAMPLE).unwrap();
    let artifacts = build(&model, "demo").expect("build");

    // The provenance header is only observable in the rendered TOML.
    assert!(
        artifacts
            .palette_toml()
            .expect("palette serializes")
            .contains("imported from starship.toml")
    );
    assert!(
        artifacts
            .theme_toml()
            .expect("theme serializes")
            .contains("imported from starship.toml")
    );

    assert_eq!(
        artifacts.theme.segments.directory.format.as_deref(),
        Some("[$path](bold cyan)[$read_only](red) ")
    );
    assert_eq!(
        artifacts.theme.segments.git.format.as_deref(),
        Some(r"on [($symbol )$branch](bold purple) ([\[$status$ahead_behind\]](bold red) )")
    );
    assert_eq!(
        artifacts.theme.segments.duration.show_if_exceeds_ms,
        2000_u64
    );
    assert_eq!(
        artifacts.theme.segments.character.success_color.as_str(),
        "green"
    );

    assert_eq!(
        artifacts
            .palette
            .colors
            .get("accent")
            .map(ColorSpec::as_str),
        Some("#88c0d0")
    );
    assert_eq!(
        artifacts.palette.colors.get("rust").map(ColorSpec::as_str),
        Some("red")
    );
}

#[test]
fn build_carries_recommended_directory_layout() {
    let source = "\n[directory]\ntruncation_length = 3\ntruncation_symbol = \"…\"\n";
    let model = parse(source).unwrap();
    let artifacts = build(&model, "demo").expect("build");
    let theme_toml = artifacts.theme_toml().expect("theme serializes");
    assert!(
        theme_toml.contains("[ui.recommended.directory]"),
        "theme_toml missing recommended directory block: {theme_toml}"
    );
    assert!(
        theme_toml.contains("truncation_length = 3"),
        "theme_toml missing truncation_length: {theme_toml}"
    );
    assert!(
        theme_toml.contains("truncation_symbol = \"…\""),
        "theme_toml missing truncation_symbol: {theme_toml}"
    );

    let recommended = artifacts
        .theme
        .ui
        .recommended
        .as_ref()
        .expect("recommended block present")
        .directory
        .as_ref()
        .expect("recommended directory present");
    assert_eq!(
        recommended
            .truncation_length
            .map(crate::config::types::DirectoryTruncationLength::get),
        Some(3_usize)
    );
    assert_eq!(
        recommended
            .truncation_symbol
            .as_ref()
            .map(crate::config::types::DirectoryTruncationSymbol::as_str),
        Some("…")
    );
}

#[test]
fn build_recommends_truncated_display_without_explicit_truncation_settings() {
    // Always emitted for a `[directory]` table: Starship's default truncation applies.
    let model = parse(SAMPLE).unwrap();
    let artifacts = build(&model, "demo").expect("build");
    let theme_toml = artifacts.theme_toml().expect("theme serializes");
    assert!(
        theme_toml.contains("[ui.recommended.directory]"),
        "recommendation should be emitted even without explicit truncation settings: {theme_toml}"
    );
    assert!(
        theme_toml.contains(r#"display = "truncated""#),
        "recommendation should default display to truncated: {theme_toml}"
    );
    assert!(
        theme_toml.contains("truncate_to_repo = true"),
        "recommendation should default truncate_to_repo to true: {theme_toml}"
    );
    assert!(
        !theme_toml.contains("truncation_length"),
        "truncation_length should stay absent when Starship doesn't set it: {theme_toml}"
    );
}

#[test]
fn build_derives_recommended_segments() {
    let model = parse(SAMPLE).unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert_eq!(
        artifacts.segments.as_deref().unwrap(),
        vec!["directory", "git", "language", "duration"]
    );
}

#[test]
fn add_newline_false_is_carried_into_ui() {
    let model = parse("add_newline = false\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert!(!artifacts.theme.ui.add_newline);
}

#[test]
fn add_newline_defaults_to_true() {
    let model = parse("[character]\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert!(artifacts.theme.ui.add_newline);
}

#[test]
fn line_break_sets_two_line_without_warning() {
    let model = parse("format = \"$directory$line_break$character\"\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert!(artifacts.theme.ui.two_line);
    assert!(
        artifacts
            .warnings
            .iter()
            .all(|warning| !warning.message.contains("line_break")),
        "{:?}",
        artifacts.warnings
    );
    assert_eq!(artifacts.segments.as_deref().unwrap(), vec!["directory"]);
}

#[test]
fn missing_format_defaults_to_two_line() {
    let model = parse("[character]\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert!(artifacts.theme.ui.two_line);
}

#[test]
fn format_without_line_break_is_single_line() {
    let model = parse("format = \"$directory$character\"\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert!(!artifacts.theme.ui.two_line);
}

#[test]
fn a_disabled_line_break_is_single_line_without_warning() {
    for format in [
        "",
        "format = \"$all\"\n",
        "format = \"$directory$line_break\"\n",
    ] {
        let source = format!("{format}[line_break]\ndisabled = true\n");
        let artifacts = build(&parse(&source).unwrap(), "demo").unwrap();
        assert!(!artifacts.theme.ui.two_line, "{source}");
        assert!(
            !artifacts.warnings.render().contains("line_break"),
            "{source}"
        );
    }
}

#[test]
fn escaped_line_break_does_not_set_two_line() {
    let model = parse("format = \"$directory\\\\$line_break$character\"\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert!(!artifacts.theme.ui.two_line);
}

#[test]
fn build_keeps_preset_fields_starship_has_no_key_for_in_partial_tables() {
    // Only the template/threshold is replaced; preset icons and colors survive.
    let model = parse(
        "[git_branch]\nsymbol = \"b \"\n[directory]\ntruncation_length = 3\n[cmd_duration]\nmin_time = 500\n",
    )
    .unwrap();
    let theme = build(&model, "demo").expect("build").theme;
    let git = &theme.segments.git;
    assert_eq!(git.show_counts, Some(false));
    assert_eq!(git.unstaged_icon.as_deref(), Some("!"));
    assert_eq!(git.staged_icon.as_deref(), Some("+"));
    assert_eq!(git.untracked_icon.as_deref(), Some("?"));
    assert_eq!(git.conflicts_icon.as_deref(), Some("="));
    assert_eq!(git.text_color.as_str(), "magenta");
    assert_eq!(theme.segments.directory.text_color.as_str(), "cyan");
    assert_eq!(theme.segments.directory.bg_color.as_str(), "transparent");
    assert_eq!(theme.segments.duration.text_color.as_str(), "yellow");
    assert_eq!(theme.segments.duration.bg_color.as_str(), "transparent");
    assert_eq!(theme.segments.duration.show_if_exceeds_ms, 500_u64);
}

fn language_override<'a>(artifacts: &'a ImportArtifacts, key: &str) -> Option<&'a str> {
    artifacts
        .theme
        .segments
        .language
        .overrides
        .get(key)
        .map(ColorSpec::as_str)
}

fn invalid_color_warnings(artifacts: &ImportArtifacts) -> Vec<&str> {
    artifacts
        .warnings
        .iter()
        .filter(|w| w.kind == WarningKind::InvalidColor)
        .map(|w| w.message.as_str())
        .collect()
}

fn lossy_warnings(artifacts: &ImportArtifacts) -> Vec<&str> {
    artifacts
        .warnings
        .iter()
        .filter(|w| w.kind == WarningKind::LossyMapping)
        .map(|w| w.message.as_str())
        .collect()
}

#[test]
fn language_fg_prefixed_style_is_accepted() {
    let model = parse("[nodejs]\nstyle = \"fg:green\"\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert_eq!(
        language_override(&artifacts, "node_bg_color"),
        Some("green")
    );
    assert!(
        invalid_color_warnings(&artifacts).is_empty(),
        "{:?}",
        artifacts.warnings
    );
}

#[test]
fn language_palette_alias_resolves_via_selected_palette() {
    let model = parse(
        "palette = \"p\"\n[python]\nstyle = \"bold peach\"\n[palettes.p]\npeach = \"#fab387\"\n",
    )
    .unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert_eq!(
        language_override(&artifacts, "python_bg_color"),
        Some("#fab387")
    );
    assert_eq!(
        artifacts.palette.colors.get("peach").map(ColorSpec::as_str),
        Some("#fab387")
    );
    assert_eq!(invalid_color_warnings(&artifacts), Vec::<&str>::new());
}

#[test]
fn language_bg_only_style_is_lossy_not_invalid() {
    let model = parse("[rust]\nstyle = \"bg:#212736\"\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert_eq!(invalid_color_warnings(&artifacts), Vec::<&str>::new());
    let lossy = lossy_warnings(&artifacts);
    assert_eq!(lossy.len(), 1_usize, "{lossy:?}");
    assert!(lossy.iter().all(|m| m.contains("language rust")));
    let untouched = build(&parse("").unwrap(), "demo").expect("build");
    assert_eq!(
        artifacts
            .theme
            .segments
            .language
            .overrides
            .get("rust_bg_color"),
        untouched
            .theme
            .segments
            .language
            .overrides
            .get("rust_bg_color")
    );
}

#[test]
fn language_own_format_is_reported_lossy() {
    let model =
        parse("[nodejs]\nstyle = \"fg:green\"\nformat = \"via [$symbol($version )]($style)\"\n")
            .unwrap();
    let artifacts = build(&model, "demo").expect("build");
    let lossy = lossy_warnings(&artifacts);
    assert_eq!(lossy.len(), 1_usize, "{lossy:?}");
    assert!(lossy.iter().all(|m| m.contains("language nodejs")));
    assert!(lossy.iter().all(|m| m.contains("format")));
}

#[test]
fn language_fg_and_bg_style_keeps_fg_and_warns_about_bg() {
    let model = parse("[rust]\nstyle = \"bg:blue fg:white\"\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert_eq!(
        language_override(&artifacts, "rust_bg_color"),
        Some("white")
    );
    assert_eq!(lossy_warnings(&artifacts).len(), 1_usize);
    assert_eq!(invalid_color_warnings(&artifacts), Vec::<&str>::new());
}

#[test]
fn character_fg_prefixed_style_is_accepted() {
    let model = parse("[character]\nsuccess_symbol = \"[❯](fg:green)\"\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert_eq!(
        artifacts.theme.segments.character.success_color.as_str(),
        "green"
    );
    assert_eq!(invalid_color_warnings(&artifacts), Vec::<&str>::new());
}

#[test]
fn character_palette_alias_resolves_via_selected_palette() {
    let model = parse(
        "palette = \"p\"\n[character]\nsuccess_symbol = \"[❯](bold peach)\"\nerror_symbol = \"[✗](fg:peach)\"\n[palettes.p]\npeach = \"#fab387\"\n",
    )
    .unwrap();
    let artifacts = build(&model, "demo").expect("build");
    let character = &artifacts.theme.segments.character;
    assert_eq!(character.success_color.as_str(), "#fab387");
    assert_eq!(character.error_color.as_str(), "#fab387");
    assert_eq!(invalid_color_warnings(&artifacts), Vec::<&str>::new());
}

#[test]
fn character_shared_background_lands_in_the_format() {
    let model = parse(
        "[character]\nsuccess_symbol = \"[❯](bg:blue fg:white)\"\nerror_symbol = \"[✗](bg:blue fg:red)\"\n",
    )
    .unwrap();
    let artifacts = build(&model, "demo").expect("build");
    let character = &artifacts.theme.segments.character;
    assert_eq!(character.success_color.as_str(), "white");
    assert_eq!(
        character.format.as_deref(),
        Some("[$symbol]($style bg:blue) ")
    );
    assert_eq!(invalid_color_warnings(&artifacts), Vec::<&str>::new());
}

#[test]
fn character_diverging_background_is_lossy() {
    let model = parse("[character]\nsuccess_symbol = \"[❯](bold bg:blue fg:white)\"\n").unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert_eq!(
        artifacts.theme.segments.character.format.as_deref(),
        Some("[$symbol](bold $style) ")
    );
    assert_eq!(lossy_warnings(&artifacts).len(), 1_usize);
}

#[test]
fn theme_toml_is_deterministic_across_builds() {
    let model = parse(SAMPLE).unwrap();
    let first = build(&model, "demo").expect("build").theme_toml().unwrap();
    for _ in 0_i32..8_i32 {
        let again = build(&model, "demo").expect("build").theme_toml().unwrap();
        assert_eq!(first, again);
    }
}

#[test]
fn directory_truncate_to_repo_and_duration_milliseconds_are_imported() {
    let model = parse(
        "[directory]\ntruncate_to_repo = false\n[cmd_duration]\nshow_milliseconds = true\nmin_time = 500\n",
    )
    .unwrap();
    let artifacts = build(&model, "demo").expect("build");
    let directory = artifacts
        .theme
        .ui
        .recommended
        .as_ref()
        .and_then(|recommended| recommended.directory.as_ref())
        .expect("recommended directory");
    assert_eq!(directory.truncate_to_repo, Some(false));
    assert!(artifacts.theme.segments.duration.show_milliseconds);
    assert_eq!(artifacts.theme.segments.duration.show_if_exceeds_ms, 500);
}

#[test]
fn disabled_modules_are_skipped_with_a_warning() {
    let model = parse(
        "format = \"$directory$cmd_duration$git_branch\"\n[cmd_duration]\ndisabled = true\nshow_milliseconds = true\n",
    )
    .unwrap();
    let artifacts = build(&model, "demo").expect("build");
    assert_eq!(
        artifacts.segments.as_deref().unwrap(),
        vec!["directory", "git"]
    );
    assert!(!artifacts.theme.segments.duration.show_milliseconds);
    assert!(
        artifacts
            .warnings
            .iter()
            .any(|warning| warning.message.contains("'cmd_duration' is disabled")),
        "{:?}",
        artifacts.warnings
    );
}

fn layout(source: &str) -> Vec<String> {
    let model = parse(source).unwrap();
    build(&model, "demo")
        .expect("build")
        .segments
        .expect("derived layout")
}

#[test]
fn all_leaves_out_disabled_modules() {
    assert_eq!(
        layout("format = \"$all\"\n[directory]\ndisabled = true\n"),
        vec!["duration", "language", "git"]
    );
    // One enabled module keeps a shared segment.
    assert_eq!(
        layout(
            "format = \"$git_branch$all\"\n[git_branch]\ndisabled = true\n[rust]\ndisabled = true\n"
        ),
        vec!["duration", "language", "directory", "git"]
    );
    assert_eq!(
        layout(
            "format = \"$all\"\n[git_branch]\ndisabled = true\n[git_state]\ndisabled = true\n[git_status]\ndisabled = true\n"
        ),
        vec!["duration", "language", "directory"]
    );
}

#[test]
fn all_adds_configured_bundled_modules_and_skips_named_ones() {
    assert_eq!(
        layout("format = \"$all\"\n[hostname]\ndisabled = false\n[username]\nshow_always = true\n"),
        vec![
            "username",
            "hostname",
            "duration",
            "language",
            "directory",
            "git"
        ]
    );
    assert_eq!(
        layout(
            "format = \"$all$directory\"\n[hostname]\ndisabled = true\n[time]\ndisabled = false\n"
        ),
        vec!["clock", "duration", "language", "git", "directory"]
    );
}
