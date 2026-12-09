use super::*;

#[test]
fn test_config_set_filter_mode_validation() {
    let mut config = Config::default();

    set_config_value(&mut config, "language.filter", "all").expect("set filter to all");
    assert_eq!(config.language.filter, LanguageFilter::All);
    set_config_value(&mut config, "language.filter", "primary").expect("set filter to primary");
    assert_eq!(config.language.filter, LanguageFilter::Primary);
    set_config_value(&mut config, "language.filter", "5").expect("set filter to 5");
    assert_eq!(config.language.filter, LanguageFilter::Top(5));

    assert!(set_config_value(&mut config, "language.filter", "invalid").is_err());
}

#[test]
fn test_config_set_threshold_validation() {
    let mut config = Config::default();

    set_config_value(&mut config, "language.confidence_threshold", "0.0")
        .expect("set threshold 0.0");
    assert!((config.language.confidence_threshold.get() - 0.0).abs() < f32::EPSILON);
    set_config_value(&mut config, "language.confidence_threshold", "0.5")
        .expect("set threshold 0.5");
    assert!((config.language.confidence_threshold.get() - 0.5).abs() < f32::EPSILON);
    set_config_value(&mut config, "language.confidence_threshold", "1.0")
        .expect("set threshold 1.0");
    assert!((config.language.confidence_threshold.get() - 1.0).abs() < f32::EPSILON);

    assert!(set_config_value(&mut config, "language.confidence_threshold", "1.5").is_err());
    assert!(set_config_value(&mut config, "language.confidence_threshold", "-0.1").is_err());
    assert!(
        set_config_value(&mut config, "language.confidence_threshold", "not_a_number").is_err()
    );
}

#[test]
fn test_normalize_language_name() {
    assert_eq!(
        normalize_language_name("JavaScript"),
        "node",
        "JavaScript should normalize to 'node' for unified JS/TS handling"
    );
    assert_eq!(
        normalize_language_name("TypeScript"),
        "node",
        "TypeScript should normalize to 'node' for unified JS/TS handling"
    );
    assert_eq!(
        normalize_language_name("Python"),
        "python",
        "Python should normalize to lowercase canonical form"
    );
    assert_eq!(
        normalize_language_name("Rust"),
        "rust",
        "Rust should normalize to lowercase canonical form"
    );
    assert_eq!(
        normalize_language_name("Go"),
        "go",
        "Go should normalize to lowercase canonical form"
    );
    assert_eq!(
        normalize_language_name("Ruby"),
        "ruby",
        "Ruby should normalize to lowercase canonical form"
    );
    assert_eq!(
        normalize_language_name("Java"),
        "java",
        "Java should normalize to lowercase canonical form"
    );
    assert_eq!(
        normalize_language_name("Swift"),
        "swift",
        "Swift should normalize to lowercase canonical form"
    );
    assert_eq!(
        normalize_language_name("Elixir"),
        "elixir",
        "Elixir should normalize to lowercase canonical form"
    );
    assert_eq!(
        normalize_language_name("Unknown"),
        "Unknown",
        "Unknown languages should preserve original casing"
    );
}

#[test]
fn test_language_theme_bg_color() {
    use gpy_agent::config::LanguageTheme;
    use gpy_agent::config::types::ColorSpec;

    let mut theme = LanguageTheme::default();
    let segment_bg = theme.bg_color.as_str().to_owned();
    theme.overrides.insert(
        "rust_bg_color".to_owned(),
        ColorSpec::new("red").expect("valid color"),
    );

    assert_eq!(
        theme.get_bg_color("rust"),
        "red",
        "a per-language override wins"
    );
    for language in ["node", "python", "go", "unknown"] {
        assert_eq!(
            theme.get_bg_color(language),
            segment_bg,
            "{language} without an override inherits the segment background"
        );
    }
}
