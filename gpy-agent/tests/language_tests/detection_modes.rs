use super::*;

#[test]
fn test_language_aggregation_js_ts_to_node() {
    use gpy_agent::language::detector::Detector;
    use std::fs;
    use tempfile::tempdir;

    let temp_dir = tempdir().expect("Failed to create temp dir");
    let temp_path = temp_dir.path();

    let js_file = temp_path.join("test.js");
    fs::write(&js_file, "console.log('hello');").expect("Failed to write JS file");

    let ts_file = temp_path.join("test.ts");
    fs::write(&ts_file, "const x: number = 42;").expect("Failed to write TS file");

    let detected = Detector::detect_directory(temp_path);

    let node_entries: Vec<_> = detected.iter().filter(|l| l.name == "node").collect();
    assert_eq!(
        node_entries.len(),
        1,
        "JavaScript and TypeScript should aggregate to single 'node' entry"
    );

    let node_lang = *node_entries.first().expect("one node entry");
    assert_eq!(
        node_lang.file_count, 2,
        "Node entry should have 2 files (JS + TS)"
    );

    assert!(
        node_lang.total_bytes > 0,
        "Node entry should have non-zero total bytes"
    );
}

#[test]
fn test_detection_reports_file_count_and_bytes() {
    use gpy_agent::language::detector::Detector;
    use std::fs;
    use tempfile::tempdir;

    let temp_dir = tempdir().expect("Failed to create temp dir");
    let temp_path = temp_dir.path();

    for i in 0_u32..10 {
        let file_path = temp_path.join(format!("test{i}.js"));
        fs::write(&file_path, "console.log('test');").expect("Failed to write file");
    }

    let detected = Detector::detect_directory(temp_path);

    for lang in &detected {
        assert!(
            lang.file_count > 0,
            "{} should report a file_count",
            lang.name
        );
        assert!(
            lang.total_bytes > 0,
            "{} should report total_bytes",
            lang.name
        );
    }

    let js_lang = detected.iter().find(|l| l.name == "node");
    assert!(js_lang.is_some(), "Should detect JavaScript files");
    assert_eq!(
        js_lang.unwrap().file_count,
        10,
        "Should detect all 10 JavaScript files"
    );
}

#[test]
fn markers_mode_detects_languages_with_markers_present() {
    // A Rust project (Cargo.toml) that also has a stray Python helper script.
    let dir = create_test_repo(&[("Cargo.toml", 50), ("main.rs", 200), ("helper.py", 30)]);
    let detected = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Markers);

    let names: Vec<&str> = detected.iter().map(|lang| lang.name.as_str()).collect();
    assert!(
        names.contains(&"rust"),
        "Cargo.toml/.rs should surface rust: {names:?}"
    );
    assert!(
        names.contains(&"python"),
        "the .py file should surface python: {names:?}"
    );
}

#[test]
fn markers_mode_hides_languages_without_markers() {
    let dir = create_test_repo(&[("README.md", 100), ("LICENSE", 50)]);
    let detected = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Markers);
    assert!(
        detected.is_empty(),
        "marker mode must not surface languages without markers: {detected:?}"
    );
}

#[test]
fn markers_mode_orders_by_evidence_count() {
    // Rust has three signals (Cargo.toml + two .rs files); node has one.
    let dir = create_test_repo(&[
        ("Cargo.toml", 50),
        ("main.rs", 200),
        ("lib.rs", 200),
        ("package.json", 40),
    ]);
    let detected = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Markers);
    assert_eq!(detected.first().map(|l| l.name.as_str()), Some("rust"));
    let rust = detected
        .iter()
        .find(|l| l.name == "rust")
        .expect("rust present");
    assert_eq!(
        rust.file_count, 3,
        "rust should accumulate three marker signals"
    );
}

#[test]
fn detect_for_mode_content_matches_default_detector() {
    let dir = create_test_repo(&[("main.rs", 1000), ("helper.py", 100)]);
    let via_mode = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Content);
    let via_default = Detector::detect_directory(dir.path());
    let mode_names: Vec<&str> = via_mode.iter().map(|l| l.name.as_str()).collect();
    let default_names: Vec<&str> = via_default.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(
        mode_names, default_names,
        "content mode must match the default hyperpolyglot scan"
    );
}

#[test]
fn hybrid_mode_counts_every_source_extension_marker_mode_knows() {
    for (files, language) in [
        ([("CMakeLists.txt", 50), ("main.cc", 200)], "cpp"),
        ([("package.json", 50), ("index.mjs", 200)], "node"),
    ] {
        let dir = create_test_repo(&files);
        let detected = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Hybrid);
        let names: Vec<&str> = detected.iter().map(|lang| lang.name.as_str()).collect();
        assert_eq!(names, [language]);
    }
}

#[test]
fn bounded_content_detection_falls_back_to_markers_outside_a_git_repo() {
    // Outside a git repo the bounded scan must fall back to Markers (flat 1.0)
    // instead of the unbounded content scan (~0.95 here).
    let dir = create_test_repo(&[("main.rs", 9500), ("config.json", 500)]);
    let detected = Detector::detect_directory_bounded(dir.path(), DetectionMode::Content);

    let rust = detected
        .iter()
        .find(|l| l.name == "rust")
        .expect("rust should still be detected via its .rs marker extension");
    assert!(
        (rust.confidence - 1.0).abs() < f32::EPSILON,
        "outside a git repo, bounded detection must use Markers' flat confidence, not content-weighted: {}",
        rust.confidence
    );
}

#[test]
fn bounded_content_detection_matches_unbounded_inside_a_git_repo() {
    let dir = create_test_repo(&[("main.rs", 1000), ("helper.py", 100)]);
    fs::create_dir_all(dir.path().join(".git")).expect("create fake .git marker");

    let bounded = Detector::detect_directory_bounded(dir.path(), DetectionMode::Content);
    let unbounded = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Content);

    let bounded_names: Vec<&str> = bounded.iter().map(|l| l.name.as_str()).collect();
    let unbounded_names: Vec<&str> = unbounded.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(
        bounded_names, unbounded_names,
        "inside a real git repo, bounded detection must behave exactly like unbounded content mode"
    );
}

/// Inside a git repo, exceeding the scan budget still falls back to Markers.
#[test]
fn bounded_content_detection_falls_back_when_file_count_exceeds_budget() {
    let dir = create_test_repo(&[("main.rs", 9500), ("config.json", 500)]);
    fs::create_dir_all(dir.path().join(".git")).expect("create fake .git marker");
    fs::write(dir.path().join("extra1.txt"), "x").expect("write extra file");
    fs::write(dir.path().join("extra2.txt"), "x").expect("write extra file");

    // 4 files exceed the budget of 2.
    let detected =
        Detector::detect_directory_bounded_with_budget(dir.path(), DetectionMode::Content, 2);

    let rust = detected
        .iter()
        .find(|l| l.name == "rust")
        .expect("rust should still be detected via its .rs marker extension");
    assert!(
        (rust.confidence - 1.0).abs() < f32::EPSILON,
        "exceeding the file budget inside a real repo must still fall back to \
         Markers' flat confidence, not content-weighted: {}",
        rust.confidence
    );
}

/// Under budget, results match the unbounded content scan.
#[test]
fn bounded_content_detection_stays_content_mode_under_budget() {
    let dir = create_test_repo(&[("main.rs", 9500), ("config.json", 500)]);
    fs::create_dir_all(dir.path().join(".git")).expect("create fake .git marker");

    let bounded =
        Detector::detect_directory_bounded_with_budget(dir.path(), DetectionMode::Content, 100);
    let unbounded = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Content);

    let bounded_names: Vec<&str> = bounded.iter().map(|l| l.name.as_str()).collect();
    let unbounded_names: Vec<&str> = unbounded.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(
        bounded_names, unbounded_names,
        "staying under the file budget must behave exactly like unbounded content mode"
    );
}

#[test]
fn bounded_hybrid_detection_falls_back_to_markers_outside_a_git_repo() {
    // Hybrid shares Content's repo-boundary fallback to Markers.
    let dir = create_test_repo(&[("main.rs", 9500), ("config.json", 500)]);
    let detected = Detector::detect_directory_bounded(dir.path(), DetectionMode::Hybrid);

    let rust = detected
        .iter()
        .find(|l| l.name == "rust")
        .expect("rust should still be detected via its .rs marker extension");
    assert!(
        (rust.confidence - 1.0).abs() < f32::EPSILON,
        "outside a git repo, bounded hybrid detection must fall back to Markers' flat confidence: {}",
        rust.confidence
    );
}

#[test]
fn markers_mode_is_case_insensitive_for_marker_files() {
    let dir = create_test_repo(&[("cargo.toml", 50)]);
    let detected = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Markers);
    let names: Vec<&str> = detected.iter().map(|lang| lang.name.as_str()).collect();
    assert!(
        names.contains(&"rust"),
        "marker file match should be case-insensitive: {names:?}"
    );
}

#[test]
fn hybrid_mode_gates_content_scan_by_markers() {
    // Python has no marker here, so hybrid keeps only rust.
    let dir = create_test_repo(&[("Cargo.toml", 50), ("main.rs", 900), ("helper.py", 100)]);
    let detected = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Hybrid);
    let names: Vec<&str> = detected.iter().map(|lang| lang.name.as_str()).collect();

    assert!(names.contains(&"rust"), "rust has a marker: {names:?}");
    assert!(
        !names.contains(&"python"),
        "python has no marker here, hybrid must filter it out: {names:?}"
    );
}

#[test]
fn hybrid_mode_surfaces_all_content_languages_that_have_markers() {
    // Both have markers, so hybrid keeps both with content's values.
    let dir = create_test_repo(&[
        ("Cargo.toml", 50),
        ("main.rs", 500),
        ("package.json", 40),
        ("index.js", 500),
    ]);
    let hybrid = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Hybrid);
    let content = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Content);

    for name in ["rust", "node"] {
        let hybrid_lang = hybrid
            .iter()
            .find(|lang| lang.name == name)
            .unwrap_or_else(|| panic!("hybrid should keep {name}, which has a marker: {hybrid:?}"));
        let content_lang = content
            .iter()
            .find(|lang| lang.name == name)
            .unwrap_or_else(|| panic!("sanity check: content should detect {name}"));
        assert!(
            (hybrid_lang.confidence - content_lang.confidence).abs() < f32::EPSILON,
            "hybrid must preserve content's confidence for {name}"
        );
    }
}

#[test]
fn hybrid_mode_hides_everything_when_no_markers_present() {
    // No recognized marker, so hybrid surfaces nothing.
    let dir = create_test_repo(&[("main.rs", 1000)]);
    let content = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Content);
    assert!(
        content.iter().any(|lang| lang.name == "rust"),
        "sanity check: content mode should detect rust from main.rs"
    );

    let hybrid = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Hybrid);
    assert!(
        hybrid.is_empty(),
        "no markers present, hybrid must not surface any language: {hybrid:?}"
    );
}

#[test]
fn hybrid_mode_preserves_content_scan_confidence() {
    // Hybrid keeps content's prevalence-based confidence, not a flat 1.0.
    let dir = create_test_repo(&[("Cargo.toml", 10), ("main.rs", 9500), ("package.json", 10)]);
    let hybrid = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Hybrid);
    let content = Detector::detect_directory_for_mode(dir.path(), DetectionMode::Content);

    let hybrid_rust = hybrid
        .iter()
        .find(|lang| lang.name == "rust")
        .expect("rust should be present");
    let content_rust = content
        .iter()
        .find(|lang| lang.name == "rust")
        .expect("sanity check: content should detect rust");
    assert!(
        (hybrid_rust.confidence - content_rust.confidence).abs() < f32::EPSILON,
        "hybrid should keep content's prevalence-weighted confidence ({}), not markers' flat 1.0",
        content_rust.confidence
    );
    assert!(
        content_rust.confidence > 0.5,
        "sanity check: rust should dominate this repo by bytes: {}",
        content_rust.confidence
    );
}
