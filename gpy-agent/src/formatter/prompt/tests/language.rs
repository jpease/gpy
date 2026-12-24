use super::super::*;
use super::{Config, SegmentPosition, ThemeConfig, ctx, rust_response};
use crate::formatter::language_resolver::select_languages;

#[test]
fn language_without_format_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, theme) = ctx();
    assert!(theme.segments.language.format.is_none());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
    let got = formatter.render(&rust_response(), &rc).expect("render");
    assert_eq!(got, "", "no format → empty");
}

#[test]
fn language_malformed_format_emits_empty() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.language.format = Some("[$symbol(green)".to_owned()); // unbalanced
    let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
    let got = formatter.render(&rust_response(), &rc).expect("render");
    assert_eq!(got, "", "broken format → silent empty");
}

#[test]
fn language_format_some_renders_via_engine() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.language.format = Some("[$symbol $version](bold green)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
    let got = formatter.render(&rust_response(), &rc).expect("render");
    // Bold green wraps the styled group; one trailing reset.
    assert!(got.contains("1.75.0"), "expected version, got {got:?}");
    assert!(
        got.contains("\x1b[1;32m"),
        "expected bold green, got {got:?}"
    );
    assert!(
        got.ends_with("\x1b[0m"),
        "expected trailing reset, got {got:?}"
    );
}

#[test]
fn language_format_caps_at_three() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.language.format = Some("[$version ](green)".to_owned());
    let rc = RenderContext::new(&config, &theme, SegmentPosition::LAST);
    let mk = |name: &str, ver: &str| LanguageInfo {
        name: name.to_owned(),
        version: Some(ver.to_owned()),
        color: crate::config::types::ColorSpec::new("#dea584").unwrap(),
    };
    let response = Response::Language {
        languages: vec![
            mk("Rust", "1.0.0"),
            mk("Go", "2.0.0"),
            mk("Python", "3.0.0"),
            mk("Node", "4.0.0"),
        ],
    };
    let got = formatter.render(&response, &rc).expect("render");
    assert!(got.contains("1.0.0") && got.contains("3.0.0"));
    assert!(
        !got.contains("4.0.0"),
        "fourth language must be dropped: {got:?}"
    );
}

/// Only the first pill inherits `is_first`, only the last `is_last`.
#[test]
fn language_pills_chain_positions_within_segment() {
    let formatter = PromptFormatter::default();
    let (config, mut theme) = ctx();
    theme.segments.language.format = Some(
        "([$sep_open](fg:$bg bg:default))[ $symbol]($style)([ $version]($style))([$sep_gap]($style))([$sep_close](fg:$bg bg:default))"
            .to_owned(),
    );
    let mk = |name: &str, ver: &str| LanguageInfo {
        name: name.to_owned(),
        version: Some(ver.to_owned()),
        color: crate::config::types::ColorSpec::new("#dea584").unwrap(),
    };
    let response = Response::Language {
        languages: vec![
            mk("Rust", "1.0.0"),
            mk("Go", "2.0.0"),
            mk("Python", "3.0.0"),
        ],
    };
    let counts = |pos: SegmentPosition| {
        let rc = RenderContext::new(&config, &theme, pos);
        let got = formatter.render(&response, &rc).expect("render");
        (
            got.matches('\u{e0ba}').count(),
            got.matches('\u{e0bc}').count(),
            got.matches('\u{e0b4}').count(),
        )
    };
    assert_eq!(counts(SegmentPosition::FIRST), (2, 3, 0), "first");
    assert_eq!(counts(SegmentPosition::MIDDLE), (3, 3, 0), "middle");
    assert_eq!(counts(SegmentPosition::LAST), (3, 2, 1), "last");
    assert_eq!(counts(SegmentPosition::ONLY), (2, 2, 1), "only");
}

fn make_lang(name: &str, version: Option<&str>, color: &str) -> crate::ipc::LanguageInfo {
    crate::ipc::LanguageInfo {
        name: name.to_owned(),
        version: version.map(str::to_owned),
        color: crate::config::types::ColorSpec::new(color).expect("valid color spec"),
    }
}

#[test]
fn a_language_with_an_unknown_color_loses_only_its_own_pill() {
    let theme = super::bundled_default_theme();
    let config = Config::default();
    let draw = |languages, position| {
        let rc = RenderContext::new(&config, &theme, position);
        PromptFormatter::default()
            .render(&Response::Language { languages }, &rc)
            .expect("render")
    };
    let rust = || make_lang("Rust", Some("1.0.0"), "red");
    let go = || make_lang("Go", Some("2.0.0"), "cyan");
    let swift = || make_lang("Swift", Some("3.0.0"), "orange");
    for position in [
        SegmentPosition::FIRST,
        SegmentPosition::MIDDLE,
        SegmentPosition::LAST,
        SegmentPosition::ONLY,
    ] {
        let rust_alone = draw(vec![rust()], position);
        assert!(rust_alone.contains("1.0.0"));
        assert_eq!(draw(vec![rust(), swift()], position), rust_alone);
        assert_eq!(draw(vec![swift(), rust()], position), rust_alone);
        assert_eq!(
            draw(vec![rust(), swift(), go()], position),
            draw(vec![rust(), go()], position)
        );
        assert_eq!(draw(vec![swift()], position), "");
    }
}

#[test]
fn select_languages_show_versions_true_filters_versionless() {
    let mut config = Config::default();
    config.language.show_versions = true;
    let theme = ThemeConfig::default();

    let langs = vec![
        make_lang("Rust", Some("1.75.0"), "red"),
        make_lang("Nix", None, "blue"), // no version — filtered out when show_versions=true
        make_lang("Python", Some("3.12.0"), "yellow"),
    ];

    let selected = select_languages(&config, &theme, &langs);
    assert_eq!(selected.len(), 2_usize, "only versioned languages selected");
    assert_eq!(selected.first().map(|l| l.name.as_str()), Some("Rust"));
    assert_eq!(selected.get(1).map(|l| l.name.as_str()), Some("Python"));
}

#[test]
fn select_languages_show_versions_false_includes_all() {
    let mut config = Config::default();
    config.language.show_versions = false;
    let theme = ThemeConfig::default();

    let langs = vec![
        make_lang("Rust", Some("1.75.0"), "red"),
        make_lang("Nix", None, "blue"),
    ];

    let selected = select_languages(&config, &theme, &langs);
    assert_eq!(
        selected.len(),
        2_usize,
        "all languages selected regardless of version"
    );
}

#[test]
fn select_languages_theme_show_symbol_without_version_keeps_versionless() {
    // show_symbol_without_version keeps versionless languages despite show_versions.
    let mut config = Config::default();
    config.language.show_versions = true;
    let mut theme = ThemeConfig::default();
    theme.segments.language.show_symbol_without_version = Some(true);

    let langs = vec![
        make_lang("Rust", Some("1.75.0"), "red"),
        make_lang("Fish", None, "green"),
    ];

    let selected = select_languages(&config, &theme, &langs);
    assert_eq!(
        selected.len(),
        2_usize,
        "versionless language kept when theme shows symbol without version"
    );
}
