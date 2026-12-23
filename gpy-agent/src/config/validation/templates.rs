//! Validates per-segment `format` templates so mistakes surface in `gpy doctor`.

use std::collections::HashMap;

use super::{ValidationError, ValidationErrorKind};
use crate::config::LanguageTheme;
use crate::config::types::ColorSpec;
use crate::template::{
    Color, EvalContext, Palette, StyledPiece, TemplateError, VariableResolver,
    check_template_controls, parse_color, render,
};
use crate::theme::{GitTheme, ThemeConfig};

/// Resolver that returns a non-empty placeholder for every variable, so all
/// conditional branches activate and every styled group is exercised.
///
/// Color-valued variables follow the runtime resolvers: `$bg` is absent for the
/// foreground-only `character` segment and `$color` exists only for `language`,
/// so `fg:$bg` there fails here as it would on every render.
struct PlaceholderResolver {
    segment: &'static str,
}

impl VariableResolver for PlaceholderResolver {
    fn resolve(&self, name: &str) -> Option<String> {
        match name {
            // Must parse as a style, else `($style)` falsely fails as an unknown color.
            "style" => Some("fg:white bg:black".to_owned()),
            // Color-valued vars (`fg:$var`, powerline `bg:$bg`) must be parseable colors.
            "bg" if self.segment != "character" => Some("white".to_owned()),
            "color" if self.segment == "language" => Some("white".to_owned()),
            "bg" | "color" => None,
            _ => Some("x".to_owned()),
        }
    }
}

/// Validate every segment `format` in `theme` against `palette`. Returns the first failure, if any.
///
/// Unknown color tokens (not ANSI, not in `palette`) fail with the segment name.
/// The first of [`segment_template_errors`].
///
/// # Errors
/// Returns `Err` describing the offending segment, the unknown color, and the template.
pub fn validate_segment_templates(
    theme: &ThemeConfig,
    palette: &Palette,
) -> Result<(), ValidationError> {
    segment_template_errors(theme, palette)
        .into_iter()
        .next()
        .map_or(Ok(()), Err)
}

/// Every segment `format` and style value of `theme` that fails against
/// `palette`, formats first, in a fixed order. Empty when the theme is valid.
#[must_use]
pub fn segment_template_errors(theme: &ThemeConfig, palette: &Palette) -> Vec<ValidationError> {
    let s = &theme.segments;
    let mut errors = Vec::new();
    for (name, field, format) in [
        ("git", "format", &s.git.format),
        ("language", "format", &s.language.format),
        ("directory", "format", &s.directory.format),
        ("duration", "format", &s.duration.format),
        ("character", "format", &s.character.format),
        ("clock", "format", &s.clock.format),
        ("status", "format", &s.status.format),
    ] {
        if let Some(template) = format.as_deref()
            && let Err(error) = validate_one(name, field, template, palette)
        {
            errors.push(error);
        }
    }
    validate_style_values(
        "language",
        "segments.language",
        &theme.segments.language.styles,
        palette,
        &mut errors,
    );
    validate_style_values(
        "git",
        "segments.git.git_style",
        &theme.segments.git.git_style,
        palette,
        &mut errors,
    );
    errors
}

/// Where a theme color key reaches a segment's template.
#[derive(Debug, Clone, Copy)]
enum ColorRole {
    /// The foreground of `$style`.
    Text,
    /// The background of `$style`, `$bg`, and a language's `$color`.
    Background,
    /// The foreground of the named variable alone.
    Variable(&'static str),
}

/// [`PlaceholderResolver`] with one theme color key's value in its role.
struct ColorProbe<'a> {
    placeholders: PlaceholderResolver,
    role: ColorRole,
    value: &'a str,
}

impl VariableResolver for ColorProbe<'_> {
    fn resolve(&self, name: &str) -> Option<String> {
        let placeholder = self.placeholders.resolve(name)?;
        Some(match (name, self.role) {
            ("style", ColorRole::Text) => format!("fg:{} bg:black", self.value),
            ("style", ColorRole::Background) => format!("fg:white bg:{}", self.value),
            ("bg" | "color", ColorRole::Background) => self.value.to_owned(),
            _ => placeholder,
        })
    }

    fn resolve_pieces(&self, name: &str) -> Option<Vec<StyledPiece>> {
        matches!(self.role, ColorRole::Variable(variable) if variable == name).then(|| {
            vec![StyledPiece {
                text: "x".to_owned(),
                fg: parse_color(self.value).ok(),
            }]
        })
    }
}

/// A color key of a segment: its name, its value and where the value is drawn.
type ColorKey<'a> = (&'a str, &'a str, ColorRole);

/// Every color key a segment's `format` draws whose value is a name `palette`
/// lacks. Each error's `field_path` is the key, e.g. `segments.directory.bg_color`.
///
/// Such a theme loads and is accepted; the segment fails only when that color
/// is needed (a Git state, one language). A segment without a `format`, or
/// whose `format` fails [`segment_template_errors`], is skipped.
#[must_use]
pub fn segment_color_errors(theme: &ThemeConfig, palette: &Palette) -> Vec<ValidationError> {
    let s = &theme.segments;
    let (directory, duration, clock) = (&s.directory, &s.duration, &s.clock);
    let mut errors = Vec::new();
    for (segment, format, keys) in [
        ("git", &s.git.format, git_color_keys(&s.git)),
        (
            "language",
            &s.language.format,
            language_color_keys(&s.language),
        ),
        (
            "directory",
            &directory.format,
            pill_color_keys(&directory.bg_color, &directory.text_color),
        ),
        (
            "duration",
            &duration.format,
            pill_color_keys(&duration.bg_color, &duration.text_color),
        ),
        (
            "character",
            &s.character.format,
            vec![
                (
                    "success_color",
                    &*s.character.success_color,
                    ColorRole::Text,
                ),
                ("error_color", &*s.character.error_color, ColorRole::Text),
            ],
        ),
        (
            "clock",
            &clock.format,
            pill_color_keys(&clock.bg_color, &clock.text_color),
        ),
        (
            "status",
            &s.status.format,
            vec![
                ("ok_bg_color", &*s.status.ok_bg_color, ColorRole::Background),
                ("ok_text_color", &*s.status.ok_text_color, ColorRole::Text),
                (
                    "fail_bg_color",
                    &*s.status.fail_bg_color,
                    ColorRole::Background,
                ),
                (
                    "fail_text_color",
                    &*s.status.fail_text_color,
                    ColorRole::Text,
                ),
            ],
        ),
    ] {
        if let Some(template) = format.as_deref() {
            push_color_errors(segment, template, keys, palette, &mut errors);
        }
    }
    errors
}

/// Render `template` once for each of `keys` that names a palette color,
/// pushing each value `palette` lacks onto `errors`.
fn push_color_errors(
    segment: &'static str,
    template: &str,
    mut keys: Vec<ColorKey<'_>>,
    palette: &Palette,
    errors: &mut Vec<ValidationError>,
) {
    keys.retain(|(_, value, _)| matches!(parse_color(value), Ok(Color::Palette(_))));
    if keys.is_empty() || validate_one(segment, "format", template, palette).is_err() {
        return;
    }
    for (key, value, role) in keys {
        let resolver = ColorProbe {
            placeholders: PlaceholderResolver { segment },
            role,
            value,
        };
        let ctx = EvalContext::new(&resolver).with_palette(palette.clone());
        if let Err(source @ TemplateError::UnknownColor { .. }) = render(template, &ctx) {
            errors.push(ValidationError {
                field_path: format!("segments.{segment}.{key}"),
                kind: ValidationErrorKind::TemplateRenderFailed {
                    segment,
                    template: escape_controls(template),
                    source,
                },
            });
        }
    }
}

/// The color keys of a segment with one background and one text color.
fn pill_color_keys<'a>(bg_color: &'a str, text_color: &'a str) -> Vec<ColorKey<'a>> {
    vec![
        ("bg_color", bg_color, ColorRole::Background),
        ("text_color", text_color, ColorRole::Text),
    ]
}

/// The `[segments.git]` color keys some state draws: the segment-wide pair
/// counts only while a state falls back to it.
fn git_color_keys(git: &GitTheme) -> Vec<ColorKey<'_>> {
    use ColorRole::{Background, Text};

    // `untracked_only_*` and `in_progress_*` fall back to `dirty_*` first.
    let falls_back = |pair: [&Option<ColorSpec>; 4]| pair.iter().any(|color| color.is_none());
    let bg_color = falls_back([
        &git.clean_bg_color,
        &git.dirty_bg_color,
        &git.ahead_behind_bg_color,
        &git.conflicts_bg_color,
    ])
    .then_some(&git.bg_color);
    let text_color = falls_back([
        &git.clean_text_color,
        &git.dirty_text_color,
        &git.ahead_behind_text_color,
        &git.conflicts_text_color,
    ])
    .then_some(&git.text_color);
    [
        ("bg_color", bg_color, Background),
        ("text_color", text_color, Text),
        ("clean_bg_color", git.clean_bg_color.as_ref(), Background),
        ("clean_text_color", git.clean_text_color.as_ref(), Text),
        ("dirty_bg_color", git.dirty_bg_color.as_ref(), Background),
        ("dirty_text_color", git.dirty_text_color.as_ref(), Text),
        (
            "ahead_behind_bg_color",
            git.ahead_behind_bg_color.as_ref(),
            Background,
        ),
        (
            "ahead_behind_text_color",
            git.ahead_behind_text_color.as_ref(),
            Text,
        ),
        (
            "conflicts_bg_color",
            git.conflicts_bg_color.as_ref(),
            Background,
        ),
        (
            "conflicts_text_color",
            git.conflicts_text_color.as_ref(),
            Text,
        ),
        (
            "untracked_only_bg_color",
            git.untracked_only_bg_color.as_ref(),
            Background,
        ),
        (
            "untracked_only_text_color",
            git.untracked_only_text_color.as_ref(),
            Text,
        ),
        (
            "in_progress_bg_color",
            git.in_progress_bg_color.as_ref(),
            Background,
        ),
        (
            "in_progress_text_color",
            git.in_progress_text_color.as_ref(),
            Text,
        ),
    ]
    .into_iter()
    .chain(git_element_color_keys(git))
    .filter_map(|(key, color, role)| Some((key, color?.as_str(), role)))
    .collect()
}

/// The `[segments.git]` color keys of single elements, with the variable each
/// one colors.
const fn git_element_color_keys(git: &GitTheme) -> [(&str, Option<&ColorSpec>, ColorRole); 7] {
    use ColorRole::Variable;

    [
        (
            "branch_text_color",
            git.branch_text_color.as_ref(),
            Variable("branch"),
        ),
        (
            "arrows_text_color",
            git.arrows_text_color.as_ref(),
            Variable("ahead_behind"),
        ),
        (
            "staged_text_color",
            git.staged_text_color.as_ref(),
            Variable("status"),
        ),
        (
            "unstaged_text_color",
            git.unstaged_text_color.as_ref(),
            Variable("status"),
        ),
        (
            "untracked_text_color",
            git.untracked_text_color.as_ref(),
            Variable("status"),
        ),
        (
            "conflicts_indicator_text_color",
            git.conflicts_indicator_text_color.as_ref(),
            Variable("status"),
        ),
        (
            "state_text_color",
            git.state_text_color.as_ref(),
            Variable("state"),
        ),
    ]
}

/// The `[segments.language]` color keys: the segment-wide pair, then the
/// per-language ones in key order. Any other override is not a color key
/// (`gpy theme validate` reports it).
fn language_color_keys(language: &LanguageTheme) -> Vec<ColorKey<'_>> {
    let mut keys: Vec<ColorKey<'_>> = language
        .overrides
        .iter()
        .filter_map(|(key, color)| {
            let role = if key.ends_with("_bg_color") {
                ColorRole::Background
            } else if key.ends_with("_text_color") {
                ColorRole::Text
            } else {
                return None;
            };
            Some((key.as_str(), color.as_str(), role))
        })
        .collect();
    keys.sort_unstable_by_key(|(key, ..)| *key);
    keys.splice(
        0..0,
        pill_color_keys(&language.bg_color, &language.text_color),
    );
    keys
}

/// Validate free-form style strings by rendering each as a one-group template,
/// pushing each failure onto `errors`.
///
/// Keys are visited in sorted order so the reported failures are stable; each
/// names `<prefix>.<key>`.
fn validate_style_values(
    segment: &'static str,
    prefix: &str,
    styles: &HashMap<String, String>,
    palette: &Palette,
    errors: &mut Vec<ValidationError>,
) {
    let resolver = PlaceholderResolver { segment };
    let ctx = EvalContext::new(&resolver).with_palette(palette.clone());
    let mut entries: Vec<(&String, &String)> = styles.iter().collect();
    entries.sort_unstable();
    for (key, value) in entries {
        let checked = check_template_controls(value)
            .and_then(|()| render(&format!("[x]({value})"), &ctx).map(drop));
        if let Err(error) = checked {
            errors.push(ValidationError {
                field_path: format!("{prefix}.{key}"),
                kind: ValidationErrorKind::TemplateRenderFailed {
                    segment,
                    template: escape_controls(value),
                    source: error,
                },
            });
        }
    }
}

/// Reject terminal controls in `format`, render it against a placeholder
/// resolver and `palette`, and report the first error.
///
/// # Errors
/// Returns `Err` with the segment name and template error if either check fails.
fn validate_one(
    segment: &'static str,
    field: &str,
    format: &str,
    palette: &Palette,
) -> Result<(), ValidationError> {
    let resolver = PlaceholderResolver { segment };
    let ctx = EvalContext::new(&resolver).with_palette(palette.clone());
    check_template_controls(format)
        .and_then(|()| render(format, &ctx).map(drop))
        .map_err(|error| ValidationError {
            field_path: format!("segments.{segment}.{field}"),
            kind: ValidationErrorKind::TemplateRenderFailed {
                segment,
                template: escape_controls(format),
                source: error,
            },
        })
}

/// Echo `text` with control characters as `\u{…}` so an error message never replays them.
fn escape_controls(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            escaped.extend(ch.escape_unicode());
        } else {
            escaped.push(ch);
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::{
        ValidationErrorKind, segment_color_errors, segment_template_errors,
        validate_segment_templates,
    };
    use crate::template::{Color, Palette};
    use crate::theme::ThemeConfig;

    #[test]
    fn ok_when_no_format() {
        let theme = ThemeConfig::default();
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn ok_for_valid_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.git.format = Some("on [$branch](bold green)".to_owned());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn err_for_unbalanced_bracket() {
        let mut theme = ThemeConfig::default();
        theme.segments.git.format = Some("on [$branch(green)".to_owned());
        let err = validate_segment_templates(&theme, &Palette::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("git"));
    }

    #[test]
    fn err_for_bg_variable_in_character_format() {
        // `$bg` is unresolved for the foreground-only character segment, so
        // `fg:$bg` fails on every render and must fail validation.
        let mut theme = ThemeConfig::default();
        theme.segments.character.format = Some("[x](fg:$bg)".to_owned());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_err());
        theme.segments.git.format = Some("[x](fg:$bg)".to_owned());
        theme.segments.character.format = None;
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn err_for_unknown_color() {
        let mut theme = ThemeConfig::default();
        theme.segments.git.format = Some("[$branch](fg:nonsuch)".to_owned());
        let err = validate_segment_templates(&theme, &Palette::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("git"));
        assert!(
            err.contains("nonsuch"),
            "error must name the unknown color: {err}"
        );
    }

    #[test]
    fn segment_template_errors_reports_every_failing_segment() {
        let mut theme = ThemeConfig::default();
        theme.segments.git.format = Some("[$branch](fg:nonsuch)".to_owned());
        theme.segments.directory.format = Some("[$path](fg:alsonope)".to_owned());

        let errors = segment_template_errors(&theme, &Palette::default());

        let paths: Vec<&str> = errors.iter().map(|e| e.field_path.as_str()).collect();
        assert_eq!(paths, ["segments.git.format", "segments.directory.format"]);
        assert_eq!(
            validate_segment_templates(&theme, &Palette::default())
                .unwrap_err()
                .field_path,
            "segments.git.format",
            "the validating form still stops at the first failure"
        );
    }

    #[test]
    fn err_for_terminal_control_in_format_without_echoing_it() {
        let mut theme = ThemeConfig::default();
        theme.segments.directory.format = Some("\u{1b}]0;title\u{7}$path".to_owned());
        let err = validate_segment_templates(&theme, &Palette::default()).unwrap_err();
        assert_eq!(err.field_path, "segments.directory.format");
        assert_matches!(
            err.kind,
            ValidationErrorKind::TemplateRenderFailed {
                source: crate::template::TemplateError::ControlCharacter { code: 0x1b, .. },
                ..
            }
        );
        let message = err.to_string();
        assert!(
            !message.chars().any(char::is_control),
            "message replays control characters: {message:?}"
        );
    }

    #[test]
    fn ok_for_newline_in_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.directory.format = Some("[$path](bold cyan)\n".to_owned());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn err_for_terminal_control_in_style_value() {
        let mut theme = ThemeConfig::default();
        theme
            .segments
            .git
            .git_style
            .insert("conflicts".into(), "fg:red\u{7}".into());
        let err = validate_segment_templates(&theme, &Palette::default()).unwrap_err();
        assert_eq!(err.field_path, "segments.git.git_style.conflicts");
        assert!(!err.to_string().chars().any(char::is_control));
    }

    #[test]
    fn ok_for_valid_language_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.language.format = Some("[$symbol $version]($style)".to_owned());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn err_for_broken_language_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.language.format = Some("[$version(green)".to_owned());
        let err = validate_segment_templates(&theme, &Palette::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("language"));
    }

    #[test]
    fn err_for_invalid_language_style_override() {
        let mut theme = ThemeConfig::default();
        theme.segments.language.format = Some("[$symbol]($attr fg:$color)".into());
        theme
            .segments
            .language
            .styles
            .insert("rust_style".into(), "fg:#12".into());
        let err = validate_segment_templates(&theme, &Palette::default()).unwrap_err();
        assert_eq!(err.field_path, "segments.language.rust_style");
    }

    #[test]
    fn err_for_invalid_git_style_value() {
        let mut theme = ThemeConfig::default();
        theme
            .segments
            .git
            .git_style
            .insert("conflicts".into(), "fg:#12".into());
        let err = validate_segment_templates(&theme, &Palette::default()).unwrap_err();
        assert_eq!(err.field_path, "segments.git.git_style.conflicts");
    }

    #[test]
    fn ok_for_empty_and_attribute_only_language_styles() {
        let mut theme = ThemeConfig::default();
        theme.segments.language.format = Some("[$symbol]($attr fg:$color)".into());
        theme
            .segments
            .language
            .styles
            .insert("rust_style".into(), String::new());
        theme
            .segments
            .language
            .styles
            .insert("java_style".into(), "dimmed".into());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn every_builtin_theme_validates_against_every_builtin_palette() {
        use crate::palette::config::PaletteConfig;
        use crate::palette::manager::BUILTIN_PALETTES;
        use crate::theme::manager::BUILTIN_THEMES;

        for (theme_name, theme_content) in BUILTIN_THEMES {
            let theme: ThemeConfig = toml::from_str(theme_content).expect("builtin theme parses");
            for (palette_name, palette_content) in BUILTIN_PALETTES {
                let parsed: PaletteConfig =
                    toml::from_str(palette_content).expect("builtin palette parses");
                let palette = parsed.to_template_palette();
                if let Err(error) = validate_segment_templates(&theme, &palette) {
                    panic!("theme {theme_name} x palette {palette_name}: {error}");
                }
                if let Some(error) = segment_color_errors(&theme, &palette).first() {
                    panic!(
                        "theme {theme_name} x palette {palette_name}: {}: {error}",
                        error.field_path
                    );
                }
            }
        }
    }

    /// The color errors' keys for `[segments]` text `segments`, with a palette
    /// defining `defined` only.
    fn color_error_keys(segments: &str, defined: &[&str]) -> Vec<String> {
        let theme: ThemeConfig = toml::from_str(segments).expect("theme parses");
        let palette = Palette::new(
            defined
                .iter()
                .map(|name| ((*name).to_owned(), Color::Ansi256(208)))
                .collect(),
        );
        segment_color_errors(&theme, &palette)
            .into_iter()
            .map(|error| error.field_path)
            .collect()
    }

    #[test]
    fn a_color_key_the_palette_lacks_is_an_error_only_when_drawn() {
        let directory = |format: &str, color: &str| {
            format!("[segments.directory]\nformat = '{format}'\nbg_color = \"{color}\"\n")
        };
        let key = ["segments.directory.bg_color"];
        assert_eq!(
            color_error_keys(&directory("[$path]($style)", "orange"), &[]),
            key
        );
        assert_eq!(
            color_error_keys(&directory("[$path](fg:$bg)", "orange"), &[]),
            key
        );
        assert_eq!(
            color_error_keys(&directory("[$path]($style)", "match_bg"), &[]),
            key
        );
        for (format, color, defined) in [
            ("[$path]($style)", "orange", &["orange"][..]),
            ("[$path](red)", "orange", &[]),
            ("[$path]($style)", "red", &[]),
            ("[$path]($style)", "#010203", &[]),
        ] {
            assert_eq!(
                color_error_keys(&directory(format, color), defined),
                Vec::<String>::new(),
                "{format} {color}"
            );
        }
        assert_eq!(
            color_error_keys("[segments.directory]\nbg_color = \"orange\"\n", &[]),
            Vec::<String>::new(),
            "no format"
        );
        assert_eq!(
            color_error_keys(&directory("[$path]($style)[x](fg:nonsuch)", "orange"), &[]),
            Vec::<String>::new(),
            "the format error is reported on its own"
        );
    }

    #[test]
    fn every_kind_of_color_key_is_checked() {
        let format = "format = '[$symbol $branch $status $ahead_behind $state]($style)'\n";
        for (segment, keys) in [
            (
                "git",
                &[
                    "clean_bg_color",
                    "untracked_only_text_color",
                    "branch_text_color",
                    "arrows_text_color",
                    "staged_text_color",
                    "unstaged_text_color",
                    "untracked_text_color",
                    "conflicts_indicator_text_color",
                    "state_text_color",
                ][..],
            ),
            (
                "language",
                &["text_color", "swift_bg_color", "go_text_color"],
            ),
            ("duration", &["bg_color", "text_color"]),
            ("character", &["success_color", "error_color"]),
            ("clock", &["bg_color", "text_color"]),
            ("status", &["ok_bg_color", "fail_text_color"]),
        ] {
            for key in keys {
                assert_eq!(
                    color_error_keys(
                        &format!("[segments.{segment}]\n{format}{key} = \"orange\"\n"),
                        &[]
                    ),
                    [format!("segments.{segment}.{key}")]
                );
            }
        }
    }

    #[test]
    fn the_segment_wide_git_color_counts_only_while_a_state_uses_it() {
        let states = "clean_bg_color = \"red\"\nahead_behind_bg_color = \"red\"\nconflicts_bg_color = \"red\"\n";
        let git = |extra: &str| {
            format!(
                "[segments.git]\nformat = '[$branch]($style)'\nbg_color = \"orange\"\n{states}{extra}"
            )
        };
        assert_eq!(color_error_keys(&git(""), &[]), ["segments.git.bg_color"]);
        assert_eq!(
            color_error_keys(&git("dirty_bg_color = \"red\"\n"), &[]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn ok_for_style_indirection() {
        let mut theme = ThemeConfig::default();
        theme.segments.git.format = Some("on [$symbol$branch]($style)".to_owned());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn ok_for_valid_directory_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.directory.format = Some("[$path]($style)".to_owned());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn err_for_broken_directory_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.directory.format = Some("[$path(green)".to_owned());
        let err = validate_segment_templates(&theme, &Palette::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("directory"));
    }

    #[test]
    fn ok_for_valid_duration_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.duration.format = Some("[$duration]($style)".to_owned());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn err_for_broken_duration_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.duration.format = Some("[$duration(green)".to_owned());
        let err = validate_segment_templates(&theme, &Palette::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("duration"));
    }

    #[test]
    fn ok_for_valid_character_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.character.format = Some("[$symbol]($style)".to_owned());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn err_for_broken_character_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.character.format = Some("[$symbol(green)".to_owned());
        let err = validate_segment_templates(&theme, &Palette::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("character"));
    }

    #[test]
    fn ok_for_palette_defined_color() {
        use std::collections::HashMap;
        let mut theme = ThemeConfig::default();
        theme.segments.git.format = Some("[$branch](fg:accent)".to_owned());
        let mut map = HashMap::new();
        map.insert("accent".to_owned(), Color::Named("blue".to_owned()));
        let palette = Palette::new(map);
        assert!(validate_segment_templates(&theme, &palette).is_ok());
    }

    #[test]
    fn ok_for_powerline_bg_variable_in_format() {
        // `$bg` must resolve to a valid color or validation false-fails.
        let mut theme = ThemeConfig::default();
        theme.segments.git.format =
            Some("[ ](fg:prev_bg bg:$bg)[$branch]($style)([$sep_close](fg:$bg))".to_owned());
        assert!(
            validate_segment_templates(&theme, &Palette::default()).is_ok(),
            "powerline $bg format must pass validation"
        );
    }

    #[test]
    fn err_for_color_absent_from_palette_and_standard() {
        let mut theme = ThemeConfig::default();
        theme.segments.git.format = Some("[$branch](fg:accent)".to_owned());
        // Empty palette + `accent` is not a standard name → must fail.
        let err = validate_segment_templates(&theme, &Palette::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("git"), "error must name the segment: {err}");
        assert!(
            err.contains("accent"),
            "error must name the unknown color: {err}"
        );
    }

    /// Wording is user-visible in `gpy theme check`.
    #[test]
    fn display_text_is_unchanged_by_the_structured_error() {
        let mut theme = ThemeConfig::default();
        theme.segments.git.format = Some("[$branch](fg:nonsuch)".to_owned());

        let err = validate_segment_templates(&theme, &Palette::default()).unwrap_err();

        assert_eq!(
            err.to_string(),
            "segment 'git': unknown color: nonsuch (template: [$branch](fg:nonsuch))"
        );
    }

    /// Callers can locate the failing field without parsing the message.
    #[test]
    fn field_path_locates_the_failing_segment_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.duration.format = Some("[$duration](fg:nonsuch)".to_owned());

        let err = validate_segment_templates(&theme, &Palette::default()).unwrap_err();

        assert_eq!(err.field_path, "segments.duration.format");
        let ValidationErrorKind::TemplateRenderFailed {
            segment, template, ..
        } = &err.kind
        else {
            panic!("expected TemplateRenderFailed, got {:?}", err.kind);
        };
        assert_eq!(*segment, "duration");
        assert_eq!(template, "[$duration](fg:nonsuch)");
    }

    #[test]
    fn ok_for_clock_none_and_valid() {
        let mut theme = ThemeConfig::default();
        assert!(theme.segments.clock.format.is_none());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());

        theme.segments.clock.format = Some("[$time](fg:white)".to_owned());
        assert!(validate_segment_templates(&theme, &Palette::default()).is_ok());
    }

    #[test]
    fn err_for_broken_clock_format() {
        let mut theme = ThemeConfig::default();
        theme.segments.clock.format = Some("[$time(white)".to_owned());
        let syntax_err = validate_segment_templates(&theme, &Palette::default()).unwrap_err();
        assert_eq!(syntax_err.field_path, "segments.clock.format");
        assert!(syntax_err.to_string().contains("clock"));

        theme.segments.clock.format = Some("[$time](fg:nonsuch)".to_owned());
        let color_err = validate_segment_templates(&theme, &Palette::default()).unwrap_err();
        assert_eq!(color_err.field_path, "segments.clock.format");
        assert!(color_err.to_string().contains("clock"));
        assert!(color_err.to_string().contains("nonsuch"));
    }

    #[test]
    fn clock_palette_color_and_conditional() {
        use std::collections::HashMap;

        let mut theme = ThemeConfig::default();
        theme.segments.clock.format = Some("([$time](fg:custom_accent))".to_owned());

        // Without palette role -> error
        let err = validate_segment_templates(&theme, &Palette::default()).unwrap_err();
        assert_eq!(err.field_path, "segments.clock.format");
        assert!(err.to_string().contains("custom_accent"));

        // With palette role -> ok
        let mut map = HashMap::new();
        map.insert("custom_accent".to_owned(), Color::Named("cyan".to_owned()));
        let palette = Palette::new(map);
        assert!(validate_segment_templates(&theme, &palette).is_ok());
    }
}
