use super::*;

#[test]
fn test_confidence_single_language() {
    let dir = create_test_repo(&[("main.rs", 1000)]);
    let langs = Detector::detect_directory(dir.path());

    assert_eq!(langs.len(), 1);
    let top = langs.first().expect("one detected language");
    assert_eq!(top.name, "rust");
    assert!((top.confidence - 1.0).abs() < 0.01);
}

#[test]
fn test_confidence_dominant_language() {
    let dir = create_test_repo(&[
        ("main.rs", 9500),    // 95% of bytes
        ("config.json", 500), // 5% of bytes
    ]);
    let langs = Detector::detect_directory(dir.path());

    let rust = langs.iter().find(|l| l.name == "rust").unwrap();
    assert!(rust.confidence > 0.80, "Rust should be dominant");
}

#[test]
fn test_confidence_file_count_matters() {
    // Equal bytes; JS wins on the 30% file-count weight.
    let dir = create_test_repo(&[
        ("main.rs", 1000), // 1 file, 50% of bytes
        ("a.js", 250),     // Combined: 5 files, 50% of bytes
        ("b.js", 250),
        ("c.js", 250),
        ("d.js", 250),
    ]);
    let langs = Detector::detect_directory(dir.path());

    let top = langs.first().expect("a detected language");
    assert_eq!(top.name, "node");
    assert!(top.confidence > 0.5);
}

#[test]
fn test_confidence_sum_approximately_one() {
    let dir = create_test_repo(&[("main.rs", 5000), ("index.js", 3000), ("app.py", 2000)]);
    let langs = Detector::detect_directory(dir.path());

    let sum: f32 = langs.iter().map(|l| l.confidence).sum();
    assert!(
        (sum - 1.0).abs() < 0.01,
        "Confidence scores should sum to ~1.0"
    );
}

#[test]
fn test_filter_mode_primary() {
    let mut config = Config::default();
    config.language.filter = LanguageFilter::Primary;

    let languages = vec![
        DetectedLanguage {
            name: "rust".into(),
            confidence: 0.7,
            file_count: 10,
            total_bytes: 7000,
        },
        DetectedLanguage {
            name: "node".into(),
            confidence: 0.3,
            file_count: 5,
            total_bytes: 3000,
        },
    ];

    let theme = gpy_agent::theme::ThemeConfig::default();
    let display = display_info(
        &DisplayRequest::new(&languages, &theme, &config.language),
        Versions::Probe,
    )
    .expect("probing never reports a cold version");
    assert_eq!(display.len(), 1);
    assert_eq!(display.first().expect("first entry").name, "rust");
}

#[test]
fn test_filter_mode_top_n() {
    let mut config = Config::default();
    config.language.filter = LanguageFilter::Top(2);

    let languages = vec![
        DetectedLanguage {
            name: "rust".into(),
            confidence: 0.5,
            file_count: 10,
            total_bytes: 5000,
        },
        DetectedLanguage {
            name: "node".into(),
            confidence: 0.3,
            file_count: 6,
            total_bytes: 3000,
        },
        DetectedLanguage {
            name: "python".into(),
            confidence: 0.2,
            file_count: 4,
            total_bytes: 2000,
        },
    ];

    let theme = gpy_agent::theme::ThemeConfig::default();
    let display = display_info(
        &DisplayRequest::new(&languages, &theme, &config.language),
        Versions::Probe,
    )
    .expect("probing never reports a cold version");
    assert_eq!(display.len(), 2);
    assert_eq!(display.first().expect("first entry").name, "rust");
    assert_eq!(display.get(1).expect("second entry").name, "node");
}

#[test]
fn test_confidence_threshold() {
    let mut config = Config::default();
    config.language.confidence_threshold =
        gpy_agent::config::types::ConfidenceThreshold::new(0.25).unwrap();

    let languages = vec![
        DetectedLanguage {
            name: "rust".into(),
            confidence: 0.7,
            file_count: 10,
            total_bytes: 7000,
        },
        DetectedLanguage {
            name: "node".into(),
            confidence: 0.2,
            file_count: 3,
            total_bytes: 2000,
        },
        DetectedLanguage {
            name: "python".into(),
            confidence: 0.1,
            file_count: 2,
            total_bytes: 1000,
        },
    ];

    let theme = gpy_agent::theme::ThemeConfig::default();
    let display = display_info(
        &DisplayRequest::new(&languages, &theme, &config.language),
        Versions::Probe,
    )
    .expect("probing never reports a cold version");
    assert_eq!(display.len(), 1, "Only Rust should pass 0.25 threshold");
    assert_eq!(display.first().expect("first entry").name, "rust");
}

#[test]
fn test_combined_threshold_and_filter() {
    let mut config = Config::default();
    config.language.confidence_threshold =
        gpy_agent::config::types::ConfidenceThreshold::new(0.15).unwrap();
    config.language.filter = LanguageFilter::Top(2);

    let languages = vec![
        DetectedLanguage {
            name: "rust".into(),
            confidence: 0.5,
            file_count: 10,
            total_bytes: 5000,
        },
        DetectedLanguage {
            name: "node".into(),
            confidence: 0.3,
            file_count: 6,
            total_bytes: 3000,
        },
        DetectedLanguage {
            name: "python".into(),
            confidence: 0.15,
            file_count: 3,
            total_bytes: 1500,
        },
        DetectedLanguage {
            name: "go".into(),
            confidence: 0.05,
            file_count: 1,
            total_bytes: 500,
        },
    ];

    // Should filter to 3 languages (threshold), then take top 2 (filter)
    let theme = gpy_agent::theme::ThemeConfig::default();
    let display = display_info(
        &DisplayRequest::new(&languages, &theme, &config.language),
        Versions::Probe,
    )
    .expect("probing never reports a cold version");
    assert_eq!(display.len(), 2);
    assert_eq!(display.first().expect("first entry").name, "rust");
    assert_eq!(display.get(1).expect("second entry").name, "node");
}
