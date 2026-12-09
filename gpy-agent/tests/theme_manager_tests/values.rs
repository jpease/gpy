use super::*;

#[test]
#[serial]
fn test_theme_manager_values_include_every_builtin_segment() {
    let temp_dir = TempDir::new().unwrap();
    let config_dir = temp_dir.path().join("gpy");

    create_test_theme_toml(&config_dir, "full_values", CUSTOM_THEME);

    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());

    let manager = ThemeManager::new("full_values").unwrap();
    let values = values(&manager);

    for name in [
        "__color_clock_bg",
        "__color_status_ok_bg",
        "__color_status_fail_bg",
        "__segment_delim_first",
        "__segment_delim_start",
        "__segment_delim_end",
        "__segment_delim_last",
    ] {
        assert!(values.contains_key(name), "missing {name}");
    }
}

#[test]
#[serial]
fn values_omit_migrated_color_vars() {
    // Segments render from agent-provided ANSI, so their fg/text colors and
    // format toggles are not prompt values. Only bg colors for directory,
    // duration, git, and language are, for powerline chevrons. Clock and
    // status keep their full `__color_*` values.
    let temp_dir = TempDir::new().unwrap();
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());

    let manager = ThemeManager::builtin("default").expect("builtin theme manager");
    let values = values(&manager);
    let has = |prefix: &str| values.keys().any(|name| name.starts_with(prefix));

    // No fg/text colors for agent-rendered segments.
    for still_migrated in [
        "__color_directory_fg",
        "__color_duration_fg",
        "__color_character",
        "__color_language_fg",
        "__color_language_text",
    ] {
        assert!(
            !has(still_migrated),
            "agent-rendered segment color var {still_migrated} must not be set"
        );
    }

    // No legacy format toggles.
    for toggle in [
        "__gpy_directory_format",
        "__gpy_duration_format",
        "__gpy_character_format",
    ] {
        assert!(
            !has(toggle),
            "legacy format toggle {toggle} must not be set"
        );
    }

    // Bg colors for powerline chevrons.
    for bg_var in [
        "__color_directory_bg",
        "__color_duration_bg",
        "__color_git_clean_bg",
        "__color_git_dirty_bg",
        "__color_language_bg",
    ] {
        assert!(
            values.contains_key(bg_var),
            "powerline bg var {bg_var} must be set"
        );
    }

    assert!(has("__color_clock_"), "clock color vars must be set");
    assert!(has("__color_status_"), "status color vars must be set");
}

#[test]
#[serial]
fn test_theme_values_include_plugin_segment_vars() {
    let temp_dir = TempDir::new().unwrap();
    let config_dir = temp_dir.path().join("gpy");
    create_test_theme_toml(&config_dir, "plugin_values", PLUGIN_SEGMENT_THEME);

    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());

    let manager = ThemeManager::new("plugin_values").unwrap();
    let values = values(&manager);

    for (name, expected) in [
        ("__gpy_segment_k8s_id", "k8s"),
        ("__gpy_segment_k8s_bg_color", "#073642"),
        ("__gpy_segment_k8s_text_color", "white"),
        ("__gpy_segment_k8s_icon", "⎈"),
        ("__gpy_segment_k8s_variant_prod_bg_color", "#326ce5"),
        ("__gpy_segment_k8s_variant_prod_text_color", "#aaaaaa"),
        ("__color_k8s_bg", "#073642"),
        ("__color_k8s_fg", "white"),
        ("__color_k8s_prod_bg", "#326ce5"),
        ("__color_k8s_prod_fg", "#aaaaaa"),
        ("__icon_k8s", "⎈"),
        ("__gpy_segment_my_seg_id", "my-seg"),
        ("__color_my_seg_bg", "cyan"),
        ("__color_clock_bg", "black"),
    ] {
        assert_eq!(
            values.get(name).map(String::as_str),
            Some(expected),
            "{name}"
        );
    }
}
