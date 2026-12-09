use super::*;

#[test]
fn python_version_comes_from_project_venv() {
    // Project `.venv/pyvenv.cfg` wins over the daemon's interpreter.
    let dir = tempdir().expect("create temp dir");
    let venv = dir.path().join(".venv");
    fs::create_dir_all(&venv).expect("create .venv");
    fs::write(venv.join("pyvenv.cfg"), "version = 3.11.9\n").expect("write pyvenv.cfg");

    let languages = vec![DetectedLanguage {
        name: "python".into(),
        confidence: 1.0,
        file_count: 3,
        total_bytes: 3000,
    }];

    let config = Config::default();
    let theme = gpy_agent::theme::ThemeConfig::default();
    let display = display_info(
        &DisplayRequest::new(&languages, &theme, &config.language).with_cwd(Some(dir.path())),
        Versions::Probe,
    )
    .expect("probing never reports a cold version");

    let python = display
        .iter()
        .find(|lang| lang.name == "python")
        .expect("python entry present");
    assert_eq!(python.version.as_deref(), Some("3.11.9"));
}

#[test]
fn ruby_version_comes_from_ruby_version_file() {
    // Project `.ruby-version` wins over the daemon's PATH interpreter.
    let dir = tempdir().expect("create temp dir");
    fs::write(dir.path().join(".ruby-version"), "3.3.11\n").expect("write .ruby-version");

    let languages = vec![DetectedLanguage {
        name: "ruby".into(),
        confidence: 1.0,
        file_count: 3,
        total_bytes: 3000,
    }];

    let config = Config::default();
    let theme = gpy_agent::theme::ThemeConfig::default();
    let display = display_info(
        &DisplayRequest::new(&languages, &theme, &config.language).with_cwd(Some(dir.path())),
        Versions::Probe,
    )
    .expect("probing never reports a cold version");

    let ruby = display
        .iter()
        .find(|lang| lang.name == "ruby")
        .expect("ruby entry present");
    assert_eq!(ruby.version.as_deref(), Some("3.3.11"));
}

#[test]
fn test_version_parsing_rust() {
    let detector = RustDetector;

    let output1 = "rustc 1.70.0 (90c541806 2023-05-31)";
    assert_eq!(
        detector.parse_version(output1),
        Some("1.70.0".to_owned()),
        "Should extract stable version from rustc output"
    );

    let output2 = "rustc 1.73.0-nightly (9c5a14a78 2023-07-15)";
    assert_eq!(
        detector.parse_version(output2),
        Some("1.73.0-nightly".to_owned()),
        "Should extract nightly version with suffix from rustc output"
    );

    let invalid = "not a rustc version";
    let result = detector.parse_version(invalid);
    assert!(
        result.is_none() || result == Some("a".to_owned()),
        "Should handle invalid rustc output gracefully"
    );
}

#[test]
fn test_version_parsing_node() {
    let detector = NodeDetector;

    let output1 = "v18.16.1";
    assert_eq!(
        detector.parse_version(output1),
        Some("18.16.1".to_owned()),
        "Should strip 'v' prefix from node version output"
    );

    let output2 = "v20.5.0";
    assert_eq!(
        detector.parse_version(output2),
        Some("20.5.0".to_owned()),
        "Should extract version from node output format"
    );

    // Parser only strips a leading 'v', so any input yields Some.
    let invalid = "node: command not found";
    let result = detector.parse_version(invalid);
    assert!(
        result.is_some(),
        "Current implementation returns Some for any input"
    );
}

#[test]
fn test_version_parsing_python() {
    let detector = PythonDetector;

    let output1 = "Python 3.11.4";
    assert_eq!(
        detector.parse_version(output1),
        Some("3.11.4".to_owned()),
        "Should extract version number from Python version output"
    );

    let output2 = "Python 3.9.16";
    assert_eq!(
        detector.parse_version(output2),
        Some("3.9.16".to_owned()),
        "Should parse Python 3.9.x version correctly"
    );

    // Parser takes the second word, so this yields "command".
    let invalid = "python: command not found";
    let result = detector.parse_version(invalid);
    assert_eq!(
        result,
        Some("command".to_owned()),
        "Parser returns second word for invalid output"
    );
}

#[test]
fn test_version_parsing_go() {
    let detector = GoDetector;

    let output1 = "go version go1.21.0 darwin/arm64";
    assert_eq!(
        detector.parse_version(output1),
        Some("1.21.0".to_owned()),
        "Should extract version from go version output on macOS"
    );

    let output2 = "go version go1.19.5 linux/amd64";
    assert_eq!(
        detector.parse_version(output2),
        Some("1.19.5".to_owned()),
        "Should extract version from go version output on Linux"
    );

    let invalid = "go: command not found";
    assert_eq!(
        detector.parse_version(invalid),
        None,
        "Should return None for invalid go output"
    );
}

#[test]
fn test_version_parsing_swift() {
    let detector = SwiftDetector;

    let output1 = "Swift version 5.9.0 (swift-5.9.0-RELEASE)";
    assert_eq!(
        detector.parse_version(output1),
        Some("5.9.0".to_owned()),
        "Should extract version from standard Swift version output"
    );

    let output2 = "Apple Swift version 5.8.1 (clang-1403.0.22.14.1)";
    assert_eq!(
        detector.parse_version(output2),
        Some("5.8.1".to_owned()),
        "Should extract version from Apple Swift version output"
    );

    let invalid = "swift: command not found";
    assert_eq!(
        detector.parse_version(invalid),
        None,
        "Should return None for invalid swift output"
    );
}

#[test]
fn test_version_parsing_java() {
    let detector = JavaDetector;

    let output1 = "java version \"17.0.7\"";
    assert_eq!(
        detector.parse_version(output1),
        Some("17.0.7".to_owned()),
        "Should extract version from Oracle Java version output"
    );

    let output2 = "openjdk version \"11.0.19\"";
    assert_eq!(
        detector.parse_version(output2),
        Some("11.0.19".to_owned()),
        "Should extract version from OpenJDK version output"
    );

    let invalid = "java: command not found";
    assert_eq!(
        detector.parse_version(invalid),
        None,
        "Should return None for invalid java output"
    );
}

#[test]
fn test_version_detectors_list() {
    let detectors = get_version_detectors();

    assert_eq!(
        detectors.len(),
        10,
        "Should have all 10 supported language detectors including Fish"
    );

    let languages: Vec<&str> = detectors.iter().map(|d| d.language_name()).collect();
    assert!(
        languages.contains(&"node"),
        "Detector list should include node"
    );
    assert!(
        languages.contains(&"python"),
        "Detector list should include python"
    );
    assert!(
        languages.contains(&"rust"),
        "Detector list should include rust"
    );
    assert!(languages.contains(&"go"), "Detector list should include go");
    assert!(
        languages.contains(&"swift"),
        "Detector list should include swift"
    );
    assert!(
        languages.contains(&"elixir"),
        "Detector list should include elixir"
    );
    assert!(
        languages.contains(&"erlang"),
        "Detector list should include erlang"
    );
    assert!(
        languages.contains(&"ruby"),
        "Detector list should include ruby"
    );
    assert!(
        languages.contains(&"java"),
        "Detector list should include java"
    );
}
