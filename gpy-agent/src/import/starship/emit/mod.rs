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
    /// Recommended `enabled_segments` order; `None` without a top-level
    /// `format` unless a module GPY draws by default is disabled, empty when
    /// the format names no GPY segment.
    pub segments: Option<Vec<String>>,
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
#[optimize(size)]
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
        segments.clock = translate_time(table, std::mem::take(&mut segments.clock), &mut warnings);
    }
    if let Some(table) = enabled.module_table("hostname") {
        let theme = translate_hostname(table, selected, &mut warnings);
        segments.plugin.insert("hostname".to_owned(), theme);
    }
    if let Some(table) = enabled.module_table("username") {
        let theme = translate_username(table, selected, &mut warnings);
        segments.plugin.insert("username".to_owned(), theme);
    }

    let ui = build_ui(enabled, &disabled, &mut warnings);
    let theme = ThemeConfig { ui, segments };

    let mut palette = translate_palette(name, selected, &language.palette_colors, &mut warnings);
    add_preset_language_roles(&mut palette, &theme.segments.language, &preset.palette);

    // From `model`: `enabled` no longer has the disabled tables.
    let segments_order = layout::layout_format(model)
        .map(|format| layout::derive_segments(format, enabled, &disabled, &mut warnings));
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
        // `line_break` is no segment: disabling it only sets `ui.two_line`.
        if disabled_flag(module) == Some(true) && module != layout::LINE_BREAK {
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
#[optimize(size)]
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
    let is_disabled = |name: &str| disabled.iter().any(|module| module == name);
    let format = model.format.as_deref();
    let drawn = |name: &str| {
        !is_disabled(name)
            && format.is_none_or(|text| {
                layout::references_module(text, name) || layout::references_module(text, "all")
            })
    };
    let (branch_drawn, status_drawn) = (drawn("git_branch"), drawn("git_status"));
    // Starship draws `$git_state` by default. When the format does not name it,
    // that only matters once the source configures or disables another git
    // module; otherwise the preset's own git segment stands.
    let state_default = toml::value::Table::new();
    let git_state = model.module_table("git_state").or_else(|| {
        let named = format.is_some_and(|text| layout::references_module(text, "git_state"));
        let customized = git_branch.is_some()
            || git_status.is_some()
            || is_disabled("git_branch")
            || is_disabled("git_status");
        (drawn("git_state") && (named || customized)).then_some(&state_default)
    });
    if (branch_drawn && git_branch.is_some())
        || (status_drawn && git_status.is_some())
        || branch_drawn != status_drawn
        || git_state.is_some()
    {
        // An empty `format` leaves that half out; an absent table means
        // Starship's default for it.
        let hidden: toml::value::Table =
            std::iter::once(("format".to_owned(), toml::Value::String(String::new()))).collect();
        let git = translate_git(
            if branch_drawn {
                git_branch
            } else {
                Some(&hidden)
            },
            if status_drawn {
                git_status
            } else {
                Some(&hidden)
            },
            git_state,
            warnings,
        );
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

/// Build the theme's `[ui]` block; two-line when `line_break` is not disabled and
/// `format` is absent or uses it.
fn build_ui(model: &StarshipConfig, disabled: &[String], warnings: &mut Warnings) -> UiTheme {
    let mut ui = UiTheme {
        add_newline: model.add_newline.unwrap_or(true),
        two_line: !disabled.iter().any(|name| name == layout::LINE_BREAK)
            && model.format.as_deref().is_none_or(layout::has_line_break),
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
mod tests;
