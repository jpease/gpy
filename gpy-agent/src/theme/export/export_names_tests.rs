use super::tests::{golden_config, golden_theme};
use super::values::is_builtin_value_name;
use crate::template::Palette;

/// The built-in name set covers every value of a theme without plugin
/// segments, for the golden theme and config as well as the defaults.
#[test]
fn builtin_value_names_cover_every_builtin_value() {
    let mut theme = golden_theme();
    theme.segments.plugin.clear();
    let values = super::prompt_shell_values(&theme, &golden_config(), &Palette::default());
    for name in values.keys() {
        assert!(
            is_builtin_value_name(name),
            "`{name}` is set but missing from BUILTIN_VALUE_NAMES"
        );
    }
    for expected in [
        "__color_git_clean_bg",
        "__icon_status_fail",
        "__prompt_icons",
    ] {
        assert!(is_builtin_value_name(expected), "missing `{expected}`");
    }
}

/// The listed names are exactly the ones the built-in values use, in the
/// order a binary search needs: a value added there must be listed here.
#[test]
fn builtin_value_names_are_exactly_the_names_the_builtin_values_use() {
    use super::values::{BUILTIN_VALUE_NAMES, derived_builtin_value_names};

    let derived = derived_builtin_value_names();
    let listed: Vec<String> = BUILTIN_VALUE_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    assert_eq!(listed, derived);
}
