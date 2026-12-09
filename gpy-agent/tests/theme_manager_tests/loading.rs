use super::*;

#[test]
#[serial]
fn test_theme_manager_new_errors_when_missing() {
    // A theme name matching no user theme, plugin theme, or builtin must
    // error rather than silently succeed with a bare default.
    let temp_dir = TempDir::new().unwrap();
    let config_dir = temp_dir.path().to_path_buf();

    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", &config_dir);

    let Err(err) = ThemeManager::new("nonexistent") else {
        panic!("an unresolvable theme name must error, not silently succeed with a default theme");
    };
    assert!(
        err.to_string().contains("nonexistent"),
        "error should name the theme, got: {err}"
    );
}

#[test]
#[serial]
fn test_theme_manager_loads_valid_theme() {
    let temp_dir = TempDir::new().unwrap();
    let config_dir = temp_dir.path().join("gpy");

    create_test_theme_toml(&config_dir, "test", MINIMAL_THEME);

    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());

    // Load the theme
    let manager = ThemeManager::new("test").unwrap();
    let theme = manager.get();

    assert_eq!(theme.segments.character.success_symbol, "❯");
    assert_eq!(theme.ui.root_prompt_icon, "#");
    assert_eq!(theme.segments.clock.bg_color, "blue");
    assert_eq!(theme.segments.directory.bg_color, "cyan");
}

#[test]
#[serial]
fn test_theme_manager_loads_custom_theme() {
    let temp_dir = TempDir::new().unwrap();
    let config_dir = temp_dir.path().join("gpy");

    create_test_theme_toml(&config_dir, "custom", CUSTOM_THEME);

    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());

    // Load the theme
    let manager = ThemeManager::new("custom").unwrap();
    let theme = manager.get();

    assert_eq!(theme.segments.character.success_symbol, "→");
    assert_eq!(theme.ui.root_prompt_icon, "⚡");
    assert_eq!(theme.segments.character.success_color, "cyan");
    assert_eq!(theme.ui.root_prompt_color.as_deref(), Some("red"));
    assert_eq!(theme.segments.clock.bg_color, "magenta");
    assert_eq!(theme.segments.clock.text_color, "yellow");
    assert_eq!(
        theme.segments.clock.time_format,
        Some("%H:%M:%S".to_owned())
    );
    assert_eq!(theme.segments.clock.show_seconds, Some(true));
    assert_eq!(
        theme.segments.duration.icon,
        Some(gpy_agent::config::types::Icon::new("⏱").unwrap())
    );
    assert_eq!(
        theme.segments.status.ok_icon,
        Some(gpy_agent::config::types::Icon::new("✓").unwrap())
    );
}

#[test]
#[serial]
fn test_theme_manager_values() {
    let temp_dir = TempDir::new().unwrap();
    let config_dir = temp_dir.path().join("gpy");

    create_test_theme_toml(&config_dir, "values_test", CUSTOM_THEME);

    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());

    let manager = ThemeManager::new("values_test").unwrap();
    let values = values(&manager);

    for (name, expected) in [
        ("__icon_prompt", "→"),
        ("__icon_root_prompt", "⚡"),
        ("__prompt_color", "cyan"),
        ("__root_prompt_color", "red"),
        ("__color_clock_bg", "magenta"),
        ("__color_clock_fg", "yellow"),
        ("__time_format", "%H:%M:%S"),
        ("__clock_show_seconds", "1"),
    ] {
        assert_eq!(
            values.get(name).map(String::as_str),
            Some(expected),
            "{name}"
        );
    }
    // Duration is agent-rendered: no prompt-side duration icon.
    assert!(!values.contains_key("__icon_duration"));
}

#[test]
#[serial]
fn test_theme_manager_get_returns_arc_clone() {
    let temp_dir = TempDir::new().unwrap();
    let config_dir = temp_dir.path().join("gpy");

    create_test_theme_toml(&config_dir, "arc_test", MINIMAL_THEME);

    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", temp_dir.path());

    // Load the theme
    let manager = ThemeManager::new("arc_test").unwrap();

    // Get theme multiple times
    let theme1 = manager.get();
    let theme2 = manager.get();

    // Both should have same content
    assert_eq!(
        theme1.segments.character.success_symbol,
        theme2.segments.character.success_symbol
    );
    assert_eq!(
        theme1.segments.clock.bg_color,
        theme2.segments.clock.bg_color
    );
}

#[test]
#[serial]
fn test_theme_manager_respects_xdg_config_home() {
    let temp_dir = TempDir::new().unwrap();
    let config_dir = temp_dir.path().join("custom_config").join("gpy");

    create_test_theme_toml(&config_dir, "xdg_test", CUSTOM_THEME);

    // Set custom XDG_CONFIG_HOME
    let xdg_path = temp_dir.path().join("custom_config");
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", &xdg_path);

    // Load the theme - should find it in custom location
    let manager = ThemeManager::new("xdg_test").unwrap();
    let theme = manager.get();

    assert_eq!(theme.segments.character.success_symbol, "→");
    assert_eq!(theme.segments.clock.bg_color, "magenta");
}

/// Linux paths are raw bytes: a user theme under a non-UTF-8 `XDG_CONFIG_HOME`
/// is found where the directory really is, not under a lossy spelling of it.
#[cfg(target_os = "linux")]
#[test]
#[serial]
fn test_theme_manager_loads_from_non_utf8_xdg_config_home() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let temp_dir = TempDir::new().unwrap();
    let xdg_path = temp_dir
        .path()
        .join(PathBuf::from(OsString::from_vec(b"cfg-\xff".to_vec())));
    create_test_theme_toml(&xdg_path.join("gpy"), "odd_bytes", CUSTOM_THEME);
    let _env = EnvGuard::set_one("XDG_CONFIG_HOME", &xdg_path);

    assert_eq!(
        ThemeManager::user_themes_dir().unwrap(),
        xdg_path.join("gpy").join("themes")
    );
    let manager = ThemeManager::new("odd_bytes").unwrap();
    assert_eq!(manager.get().segments.character.success_symbol, "→");
}
