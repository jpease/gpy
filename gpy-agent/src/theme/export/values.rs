//! [`prompt_shell_values`]: a theme and config as the named values `gpy prompt` reads.

use super::plugin_segments::insert_plugin_segment_values;
use super::segments::{
    insert_builtin_segment_values, insert_delimiter_values, insert_git_language_color_values,
    insert_global_values, insert_prompt_values, insert_status_values,
};
use super::shell_colors::ShellColors;
use crate::config::Config;
use crate::formatter::separator::Glyphs;
use crate::shell::Shell;
use crate::template::Palette;
use crate::theme::model::ThemeConfig;
use std::collections::HashMap;

/// Values by name while they are collected. `None` marks a name the theme
/// leaves unset (an erased icon): it is reserved but has no value.
pub(super) type Assignments = HashMap<String, Option<String>>;

/// Assign `value` to `name`.
pub(super) fn set(
    assignments: &mut Assignments,
    name: impl Into<String>,
    value: impl Into<String>,
) {
    assignments.insert(name.into(), Some(value.into()));
}

/// The built-in values: global settings, prompt, built-in segments, status,
/// git/language colours and delimiters.
fn insert_builtin_values(
    assignments: &mut Assignments,
    theme: &ThemeConfig,
    config: &Config,
    colors: ShellColors<'_>,
    glyphs: Glyphs,
) {
    insert_global_values(assignments, theme, config);
    insert_prompt_values(assignments, colors, theme);
    insert_builtin_segment_values(assignments, colors, theme);
    insert_status_values(assignments, colors, theme, glyphs);
    insert_git_language_color_values(assignments, colors, theme);
    insert_delimiter_values(assignments, colors, theme, glyphs);
}

/// Every name the built-in values use, sorted. Plugin segment themes must
/// not use any of these.
pub(super) const BUILTIN_VALUE_NAMES: &[&str] = &[
    "__clock_format",
    "__clock_show_leading_zero",
    "__clock_show_seconds",
    "__color_clock_bg",
    "__color_clock_fg",
    "__color_directory_bg",
    "__color_duration_bg",
    "__color_git_clean_bg",
    "__color_git_dirty_bg",
    "__color_language_bg",
    "__color_status_fail_bg",
    "__color_status_fail_fg",
    "__color_status_ok_bg",
    "__color_status_ok_fg",
    "__duration_threshold_ms",
    "__gpy_add_newline",
    "__gpy_two_line",
    "__icon_powerline_segment_end",
    "__icon_powerline_segment_start",
    "__icon_prompt",
    "__icon_root_prompt",
    "__icon_status_fail",
    "__icon_status_ok",
    "__prompt_close_bg",
    "__prompt_close_color",
    "__prompt_color",
    "__prompt_icons",
    "__prompt_open_bg",
    "__prompt_open_color",
    "__root_prompt_color",
    "__segment_delim_end",
    "__segment_delim_first",
    "__segment_delim_last",
    "__segment_delim_start",
    "__segment_delimiter_bg",
    "__segment_delimiter_close_bg",
    "__segment_delimiter_close_color",
    "__segment_delimiter_color",
    "__status_format",
    "__time_format",
];

/// Whether `name` is one the built-in values use.
pub(crate) fn is_builtin_value_name(name: &str) -> bool {
    BUILTIN_VALUE_NAMES.binary_search(&name).is_ok()
}

/// The names [`insert_builtin_values`] assigns, sorted: what
/// [`BUILTIN_VALUE_NAMES`] must list. Each built-in name is unconditional
/// (values vary, names do not), so a default theme and config name them all.
#[cfg(test)]
pub(super) fn derived_builtin_value_names() -> Vec<String> {
    let palette = Palette::default();
    let colors = ShellColors {
        shell: Shell::Bash,
        palette: &palette,
    };
    let mut assignments = Assignments::new();
    insert_builtin_values(
        &mut assignments,
        &ThemeConfig::default(),
        &Config::default(),
        colors,
        Glyphs::Nerd,
    );
    let mut names: Vec<String> = assignments.into_keys().collect();
    names.sort_unstable();
    names
}

/// The values the prompt renderer reads for `theme` under `config`, colours
/// resolved through `palette`: the built-in values, then every plugin segment
/// style. A name the theme leaves unset has no entry.
#[must_use]
pub fn prompt_shell_values(
    theme: &ThemeConfig,
    config: &Config,
    palette: &Palette,
) -> HashMap<String, String> {
    let colors = ShellColors {
        shell: Shell::Bash,
        palette,
    };
    let glyphs = Glyphs::from(&config.ui);
    let mut assignments = Assignments::new();
    insert_builtin_values(&mut assignments, theme, config, colors, glyphs);
    insert_plugin_segment_values(&mut assignments, colors, glyphs, &theme.segments.plugin);
    assignments
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .collect()
}
