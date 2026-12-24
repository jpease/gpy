//! Derive a GPY `enabled_segments` order from Starship's top-level `format`.

use crate::config::defaults::DEFAULT_ENABLED_SEGMENTS;
use crate::import::starship::format::{Token, tokens};
use crate::import::starship::model::StarshipConfig;
use crate::import::starship::modules::{canonical_language, language_modules};
use crate::import::starship::warn::{WarningKind, Warnings};

/// Starship's newline module; maps to `ui.two_line`, not a segment.
pub const LINE_BREAK: &str = "line_break";

/// Starship's prompt character; GPY always draws it and it is not listed.
const CHARACTER: &str = "character";

/// Starship's catch-all module; maps to GPY's default segment order.
const ALL: &str = "all";

/// Modules behind GPY's default segments, language modules aside.
const DEFAULT_MODULES: [&str; 6_usize] = [
    "time",
    "cmd_duration",
    "directory",
    "git_branch",
    "git_state",
    "git_status",
];

/// Modules `$all` adds only when the source configures them: GPY's default
/// order lacks their segments. In Starship's order.
const BUNDLED_MODULES: [&str; 2_usize] = ["username", "hostname"];

/// The format to derive the segment order from: the source's own, else `$all`
/// (Starship's default) when `disabled = true` hides a module GPY draws by
/// default. `None` leaves the user's layout alone.
#[must_use]
pub fn layout_format(model: &StarshipConfig) -> Option<&str> {
    model.format.as_deref().or_else(|| {
        DEFAULT_MODULES
            .into_iter()
            .chain(language_modules())
            .any(|name| {
                model
                    .module_table(name)
                    .and_then(|table| table.get("disabled"))
                    .and_then(toml::Value::as_bool)
                    == Some(true)
            })
            .then_some("$all")
    })
}

/// Whether `format` references `$line_break` or `$all` (escaped refs don't count).
#[must_use]
pub fn has_line_break(format: &str) -> bool {
    module_refs(format).any(|module| module == LINE_BREAK || module == ALL)
}

/// Map a Starship module reference to its GPY segment name.
#[must_use]
pub fn map_module(name: &str) -> Option<&'static str> {
    match name {
        "directory" => Some("directory"),
        "git_branch" | "git_status" | "git_state" => Some("git"),
        "cmd_duration" => Some("duration"),
        // `character` is no segment: the prompt character is always drawn.
        "time" => Some("clock"),
        "hostname" => Some("hostname"),
        "username" => Some("username"),
        other => canonical_language(other).map(|_| "language"),
    }
}

/// Parse a top-level Starship `format` into an ordered, deduped GPY segment list.
///
/// A segment is listed when a module behind it is drawn: one that is not in
/// `disabled` and that `format` names, or reaches through `$all`.
#[must_use]
pub fn derive_segments(
    format: &str,
    model: &StarshipConfig,
    disabled: &[String],
    warnings: &mut Warnings,
) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let mut warned: Vec<&str> = Vec::new();
    let enabled = |module: &str| !disabled.iter().any(|name| name == module);
    // Starship leaves out of `$all` every module the format names.
    let in_all = |module: &str| enabled(module) && !references_module(format, module);
    for module in module_refs(format) {
        if module == LINE_BREAK || module == CHARACTER {
            continue;
        }
        if module == ALL {
            for bundled in BUNDLED_MODULES {
                if model.module_table(bundled).is_some() && in_all(bundled) {
                    push_unique(&mut result, map_module(bundled));
                }
            }
            for segment in DEFAULT_ENABLED_SEGMENTS {
                if DEFAULT_MODULES
                    .into_iter()
                    .chain(language_modules())
                    .any(|name| map_module(name) == Some(segment) && in_all(name))
                {
                    push_unique(&mut result, Some(segment));
                }
            }
            continue;
        }
        match map_module(module) {
            Some(segment) => {
                if enabled(module) {
                    push_unique(&mut result, Some(segment));
                }
            }
            None => {
                if !warned.contains(&module) {
                    warnings.push(
                        WarningKind::UnsupportedModule,
                        format!("module '{module}' has no GPY equivalent; omitted from layout"),
                    );
                    warned.push(module);
                }
            }
        }
    }
    result
}

/// Append `segment` unless `segments` already lists it.
fn push_unique(segments: &mut Vec<String>, segment: Option<&str>) {
    if let Some(wanted) = segment
        && !segments.iter().any(|existing| existing == wanted)
    {
        segments.push(wanted.to_owned());
    }
}

/// Starship modules that draw nothing until a config sets `disabled = false`.
pub const OFF_BY_DEFAULT: [&str; 1_usize] = ["time"];

/// Whether `format` references the module `name` (escaped refs don't count).
#[must_use]
pub fn references_module(format: &str, name: &str) -> bool {
    module_refs(format).any(|module| module == name)
}

/// The variable names a format string references, in order.
///
/// An empty `${}` names no module, so it is skipped.
fn module_refs(format: &str) -> impl Iterator<Item = &str> {
    tokens(format).into_iter().filter_map(|token| match token {
        Token::Var { name, .. } if !name.is_empty() => Some(name),
        Token::Var { .. } | Token::Literal(_) => None,
    })
}

#[cfg(test)]
mod tests {

    use super::{has_line_break, map_module};
    use crate::config::defaults::DEFAULT_ENABLED_SEGMENTS;
    use crate::import::starship::Warnings;
    use crate::import::starship::format::retain_known_vars;
    use crate::import::starship::model::StarshipConfig;

    fn derive_segments(format: &str, warnings: &mut Warnings) -> Vec<String> {
        super::derive_segments(format, &StarshipConfig::default(), &[], warnings)
    }

    fn derive_without(format: &str, disabled: &[&str]) -> Vec<String> {
        let names: Vec<String> = disabled.iter().map(|name| (*name).to_owned()).collect();
        super::derive_segments(
            format,
            &StarshipConfig::default(),
            &names,
            &mut Warnings::new(),
        )
    }

    #[test]
    fn disabled_modules_are_left_out() {
        assert_eq!(
            derive_without("$all", &["directory"]),
            vec!["clock", "duration", "language", "git"]
        );
        assert_eq!(
            derive_without("$all", &["time"]),
            vec!["duration", "language", "directory", "git"]
        );
        assert_eq!(
            derive_without("$directory", &["directory"]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_shared_segment_stays_while_one_of_its_modules_is_enabled() {
        assert_eq!(
            derive_without("$git_branch$git_status", &["git_branch"]),
            vec!["git"]
        );
        assert_eq!(
            derive_without("$git_status$directory", &["git_status"]),
            vec!["directory"]
        );
        assert_eq!(
            derive_without("$rust$python$directory", &["rust"]),
            vec!["language", "directory"]
        );
        assert_eq!(
            derive_without("$all", &["git_branch", "git_state"]),
            derive_without("$all", &[])
        );
    }

    #[test]
    fn all_skips_modules_the_format_names() {
        assert_eq!(
            derive_without("$all$directory", &[]),
            vec!["clock", "duration", "language", "git", "directory"]
        );
    }

    #[test]
    fn maps_module_groups() {
        assert_eq!(map_module("directory"), Some("directory"));
        assert_eq!(map_module("git_branch"), Some("git"));
        assert_eq!(map_module("git_status"), Some("git"));
        assert_eq!(map_module("cmd_duration"), Some("duration"));
        assert_eq!(map_module("rust"), Some("language"));
        assert_eq!(map_module("nodejs"), Some("language"));
        assert_eq!(map_module("time"), Some("clock"));
        assert_eq!(map_module("hostname"), Some("hostname"));
        assert_eq!(map_module("kubernetes"), None);
    }

    #[test]
    fn derives_ordered_deduped_segments() {
        let mut warnings = Warnings::new();
        let segments = derive_segments(
            "$directory$git_branch$git_status$rust$python$cmd_duration$character",
            &mut warnings,
        );
        assert_eq!(segments, vec!["directory", "git", "language", "duration"]);
        assert!(warnings.is_empty());
    }

    #[test]
    fn derives_hostname_ahead_of_directory() {
        let mut warnings = Warnings::new();
        let segments = derive_segments("$hostname$directory$character", &mut warnings);
        assert_eq!(segments, vec!["hostname", "directory"]);
        assert!(warnings.is_empty());
    }

    #[test]
    fn warns_once_per_unsupported_module() {
        let mut warnings = Warnings::new();
        let segments = derive_segments("$directory$kubernetes$aws$kubernetes", &mut warnings);
        assert_eq!(segments, vec!["directory"]);
        assert_eq!(
            warnings.len(),
            2_usize,
            "kubernetes + aws, kubernetes only once"
        );
    }

    #[test]
    fn line_break_is_skipped_silently() {
        let mut warnings = Warnings::new();
        let segments = derive_segments("$directory$line_break$character", &mut warnings);
        assert_eq!(segments, vec!["directory"]);
        assert!(warnings.is_empty());
    }

    #[test]
    fn all_expands_to_default_order_without_warning() {
        let mut warnings = Warnings::new();
        let segments = derive_segments("$all", &mut warnings);
        assert_eq!(segments, DEFAULT_ENABLED_SEGMENTS);
        assert!(warnings.is_empty());
    }

    #[test]
    fn all_keeps_position_and_dedupes() {
        let mut warnings = Warnings::new();
        let segments = derive_segments("$character$all", &mut warnings);
        let expected: Vec<String> = DEFAULT_ENABLED_SEGMENTS.map(str::to_owned).to_vec();
        assert_eq!(segments, expected);
        assert!(warnings.is_empty());
    }

    #[test]
    fn detects_line_break_references() {
        assert!(has_line_break("$directory$line_break$character"));
        assert!(has_line_break("$directory${line_break}$character"));
        assert!(has_line_break("$all"));
        assert!(!has_line_break("$directory$character"));
        assert!(!has_line_break("$directory\\$line_break$character"));
    }
    #[test]
    fn unclosed_brace_is_literal_in_layout_and_module_formats() {
        let mut warnings = Warnings::new();
        assert_eq!(
            derive_segments("${rust$directory", &mut warnings),
            vec!["directory"]
        );
        assert!(!has_line_break("${line_break"));
        assert_eq!(
            retain_known_vars("${rust$directory", &["directory"], "test", &mut warnings),
            "${rust$directory"
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn empty_braced_reference_names_no_module() {
        let mut warnings = Warnings::new();
        assert_eq!(
            derive_segments("${}$directory", &mut warnings),
            vec!["directory"]
        );
        assert!(warnings.is_empty());
    }
}
