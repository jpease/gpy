//! Assemble translated fragments into serialized GPY palette + theme TOML.

use crate::config::LanguageTheme;
use crate::config::defaults::{STARSHIP_PALETTE_CONTENT, STARSHIP_THEME_CONTENT};
use crate::import::starship::error::{ImportError, Result};
use crate::import::starship::model::StarshipConfig;
use crate::import::starship::modules::{
    translate_character, translate_directory, translate_directory_layout, translate_duration,
    translate_git, translate_hostname, translate_languages, translate_time, translate_username,
};
use crate::import::starship::palette::{selected_palette, translate_palette};
use crate::import::starship::{WarningKind, Warnings, layout};
use crate::palette::config::PaletteConfig;
use crate::template::{Color, parse_color};
use crate::theme::{
    DirectoryTheme, DurationTheme, GitTheme, RecommendedDirectory, RecommendedUi, SegmentThemes,
    ThemeConfig, UiTheme,
};

/// The translated output of an import.
#[derive(Debug, Clone)]
pub struct ImportArtifacts {
    /// The translated theme.
    pub theme: ThemeConfig,
    /// The translated palette.
    pub palette: PaletteConfig,
    /// Recommended `enabled_segments` order.
    pub segments: Vec<String>,
    /// Non-fatal warnings collected during translation.
    pub warnings: Warnings,
    /// The artifact base name.
    pub palette_name: String,
}

impl ImportArtifacts {
    /// Serialize the theme to TOML with a provenance header.
    ///
    /// # Errors
    /// Returns [`ImportError::Serialize`] if `theme` fails to serialize.
    pub fn theme_toml(&self) -> Result<String> {
        // Through a `toml::Table` (sorted), not the struct: its `HashMap`
        // fields would otherwise serialize in a different order per process.
        let to_error = |error: &dyn std::fmt::Display| ImportError::Serialize {
            artifact: "theme",
            message: error.to_string(),
        };
        let table = toml::Table::try_from(&self.theme).map_err(|error| to_error(&error))?;
        let body = toml::to_string(&table).map_err(|error| to_error(&error))?;
        Ok(format!("{}{body}", header("theme", &self.palette_name)))
    }

    /// Serialize the palette to TOML with a provenance header.
    ///
    /// # Errors
    /// Returns [`ImportError::Serialize`] if `palette` fails to serialize.
    pub fn palette_toml(&self) -> Result<String> {
        let body = toml::to_string(&self.palette).map_err(|error| ImportError::Serialize {
            artifact: "palette",
            message: error.to_string(),
        })?;
        Ok(format!("{}{body}", header("palette", &self.palette_name)))
    }
}

/// Translate `model` into palette + theme artifacts named `name`.
///
/// Segments start from the builtin `starship` preset; configured modules replace theirs.
///
/// # Errors
/// Returns [`ImportError::Preset`] if the embedded preset fails to parse.
pub fn build(model: &StarshipConfig, name: &str) -> Result<ImportArtifacts> {
    let mut warnings = Warnings::new();
    let preset = load_preset()?;

    let (enabled_owned, disabled) = without_disabled(model, &mut warnings);
    let enabled = &enabled_owned;
    let selected = selected_palette(enabled, &mut warnings);
    let mut segments = preset.segments;
    let language = translate_languages(
        enabled,
        std::mem::take(&mut segments.language),
        selected,
        &mut warnings,
    );
    segments.language = language.theme;
    overlay_preset_modules(&mut segments, enabled, &disabled, &mut warnings);
    if let Some(table) = enabled.module_table("character") {
        segments.character = translate_character(table, selected, &mut warnings);
    }
    if let Some(table) = enabled.module_table("time") {
        segments.clock = translate_time(table, &mut warnings);
    }
    if let Some(table) = enabled.module_table("hostname") {
        let theme = translate_hostname(table, selected, &mut warnings);
        segments.plugin.insert("hostname".to_owned(), theme);
    }
    if let Some(table) = enabled.module_table("username") {
        let theme = translate_username(table, selected, &mut warnings);
        segments.plugin.insert("username".to_owned(), theme);
    }

    let ui = build_ui(enabled, &mut warnings);
    let theme = ThemeConfig { ui, segments };

    let mut palette = translate_palette(name, selected, &language.palette_colors, &mut warnings);
    add_preset_language_roles(&mut palette, &theme.segments.language, &preset.palette);

    let mut segments_order = enabled
        .format
        .as_deref()
        .map_or_default(|format| layout::derive_segments(format, &mut warnings));
    if let Some(format) = enabled.format.as_deref() {
        layout::drop_disabled(format, &mut segments_order, &disabled);
    }
    if enabled
        .modules
        .get("right_format")
        .and_then(toml::Value::as_str)
        .is_some_and(|format| !format.is_empty())
    {
        warnings.push(
            WarningKind::UnrepresentableOption,
            "right_format: GPY renders a single left-aligned prompt; the right prompt is not imported",
        );
    }

    Ok(ImportArtifacts {
        theme,
        palette,
        segments: segments_order,
        warnings,
        palette_name: name.to_owned(),
    })
}

/// `model` without its disabled module tables, plus those modules' names
/// (sorted): a disabled module is not imported and not in the layout.
///
/// A module is disabled by `disabled = true`, or, for [`layout::OFF_BY_DEFAULT`]
/// modules, by not setting `disabled = false`.
fn without_disabled(
    model: &StarshipConfig,
    warnings: &mut Warnings,
) -> (StarshipConfig, Vec<String>) {
    let disabled_flag = |name: &str| {
        model
            .modules
            .get(name)
            .and_then(|value| value.get("disabled"))
            .and_then(toml::Value::as_bool)
    };
    let mut disabled: Vec<String> = model
        .modules
        .iter()
        .filter(|(_, value)| {
            value
                .get("disabled")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false)
        })
        .map(|(name, _)| name.clone())
        .collect();
    for module in layout::OFF_BY_DEFAULT {
        if disabled_flag(module) != Some(false) && !disabled.iter().any(|name| name == module) {
            disabled.push((*module).to_owned());
            let named = model.module_table(module).is_some()
                || model
                    .format
                    .as_deref()
                    .is_some_and(|format| layout::references_module(format, module));
            if named {
                warnings.push(
                    WarningKind::UnrepresentableOption,
                    format!("module '{module}' is off by default in Starship (set disabled = false to show it); not imported and left out of the layout"),
                );
            }
        }
    }
    disabled.sort();
    let mut kept = model.clone();
    for module in &disabled {
        kept.modules.remove(module);
        if disabled_flag(module) == Some(true) {
            warnings.push(
                WarningKind::UnrepresentableOption,
                format!("module '{module}' is disabled (disabled = true); not imported and left out of the layout"),
            );
        }
    }
    (kept, disabled)
}

/// Overlay configured `directory`, git and `cmd_duration` modules onto `segments`.
///
/// Only Starship-controlled keys are replaced; colors and icons keep preset values.
fn overlay_preset_modules(
    segments: &mut SegmentThemes,
    model: &StarshipConfig,
    disabled: &[String],
    warnings: &mut Warnings,
) {
    if let Some(table) = model.module_table("directory") {
        let imported = translate_directory(table, warnings);
        let existing = std::mem::take(&mut segments.directory);
        segments.directory = DirectoryTheme {
            format: imported.format,
            read_only_icon: imported.read_only_icon.or(existing.read_only_icon),
            ..existing
        };
    }
    let git_branch = model.module_table("git_branch");
    let git_status = model.module_table("git_status");
    // Starship draws `$git_state` by default: with no `format`, and through
    // `$all`, as well as when the format names it, unless it is disabled. The
    // implicit cases only matter once another git module is configured; with
    // none, the preset's own git segment stands.
    let state_default = toml::value::Table::new();
    let git_state = model.module_table("git_state").or_else(|| {
        let format = model.format.as_deref();
        let named = format.is_some_and(|text| layout::references_module(text, "git_state"));
        let implied = (git_branch.is_some() || git_status.is_some())
            && format.is_none_or(|text| layout::references_module(text, "all"));
        (!disabled.iter().any(|name| name == "git_state") && (named || implied))
            .then_some(&state_default)
    });
    if git_branch.is_some() || git_status.is_some() || git_state.is_some() {
        let git = translate_git(git_branch, git_status, git_state, warnings);
        let existing = std::mem::take(&mut segments.git);
        segments.git = GitTheme {
            format: git.format,
            staged_icon: git.staged_icon.or(existing.staged_icon),
            unstaged_icon: git.unstaged_icon.or(existing.unstaged_icon),
            untracked_icon: git.untracked_icon.or(existing.untracked_icon),
            conflicts_icon: git.conflicts_icon.or(existing.conflicts_icon),
            ..existing
        };
    }
    if let Some(table) = model.module_table("cmd_duration") {
        let imported = translate_duration(table, warnings);
        segments.duration = DurationTheme {
            format: imported.format,
            show_if_exceeds_ms: imported.show_if_exceeds_ms,
            show_milliseconds: imported.show_milliseconds,
            ..std::mem::take(&mut segments.duration)
        };
    }
}

/// The builtin `starship` preset's segments and palette: the import baseline.
struct Preset {
    /// Segment themes encoding Starship's default rendering per module.
    segments: SegmentThemes,
    /// The palette that resolves the color roles those segments reference.
    palette: PaletteConfig,
}

/// Parse the embedded `starship` preset; only `[segments]` are kept, not `[ui]`.
///
/// # Errors
/// Returns [`ImportError::Preset`] if either embedded file fails to parse.
fn load_preset() -> Result<Preset> {
    let theme = crate::theme::parse(STARSHIP_THEME_CONTENT, "starship").map_err(|error| {
        ImportError::Preset {
            message: error.to_string(),
        }
    })?;
    let palette: PaletteConfig =
        toml::from_str(STARSHIP_PALETTE_CONTENT).map_err(|error| ImportError::Preset {
            message: error.to_string(),
        })?;
    Ok(Preset {
        segments: theme.segments,
        palette,
    })
}

/// Add preset palette values for roles `language` colors reference but `palette`
/// lacks; otherwise the template engine rejects them as unknown.
fn add_preset_language_roles(
    palette: &mut PaletteConfig,
    language: &LanguageTheme,
    preset_palette: &PaletteConfig,
) {
    for spec in language.overrides.values() {
        if let Ok(Color::Palette(role)) = parse_color(spec.as_str())
            && !palette.colors.contains_key(&role)
            && let Some(value) = preset_palette.colors.get(&role)
        {
            palette.colors.insert(role, value.clone());
        }
    }
}

/// Build the theme's `[ui]` block; two-line when `format` is absent or uses `$line_break`.
fn build_ui(model: &StarshipConfig, warnings: &mut Warnings) -> UiTheme {
    let mut ui = UiTheme {
        add_newline: model.add_newline.unwrap_or(true),
        two_line: model.format.as_deref().is_none_or(layout::has_line_break),
        ..UiTheme::default()
    };
    let Some(table) = model.module_table("directory") else {
        return ui;
    };
    let layout = translate_directory_layout(table, warnings);
    if layout != RecommendedDirectory::default() {
        ui.recommended = Some(RecommendedUi {
            directory: Some(layout),
            ..Default::default()
        });
    }
    ui
}

/// Provenance header comment for an emitted artifact.
fn header(kind: &str, name: &str) -> String {
    format!(
        "# GPY {kind} '{name}' imported from starship.toml by `gpy theme import`.\n# Edit freely; re-import to regenerate.\n\n"
    )
}

#[cfg(test)]
mod tests {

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
            artifacts.segments,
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
        assert_eq!(artifacts.segments, vec!["directory"]);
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
        let model = parse(
            "[nodejs]\nstyle = \"fg:green\"\nformat = \"via [$symbol($version )]($style)\"\n",
        )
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
        let model =
            parse("[character]\nsuccess_symbol = \"[❯](bold bg:blue fg:white)\"\n").unwrap();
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
        assert_eq!(artifacts.segments, vec!["directory", "git"]);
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
}
