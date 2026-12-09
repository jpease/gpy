use super::*;

#[test]
fn test_cli_oneshot_lang_current_repo() {
    let temp_project = create_test_rust_project().expect("Failed to create test Rust project");
    let temp_path = temp_project.path();

    let (exit_code, stdout, stderr) = run_gpy_agent(&[
        "oneshot",
        "lang",
        "--cwd",
        temp_path.to_string_lossy().as_ref(),
    ]);

    assert_eq!(exit_code, 0_i32, "Command failed with stderr: {stderr}");

    let json: serde_json::Value = serde_json::from_str(&stdout).expect("Invalid JSON");
    assert!(json.get("languages").is_some());
}

#[test]
fn test_cli_oneshot_lang_rust_project() {
    // The crate root has a Cargo.toml.
    let (exit_code, stdout, stderr) = run_gpy_agent(&["oneshot", "lang", "--cwd", "."]);

    assert_eq!(exit_code, 0_i32, "Command failed with stderr: {stderr}");

    let json: serde_json::Value = serde_json::from_str(&stdout).expect("Invalid JSON");
    let languages = json.get("languages").and_then(|v| v.as_array()).unwrap();
    assert!(
        languages
            .iter()
            .any(|lang| lang.get("name").and_then(|n| n.as_str()) == Some("rust"))
    );
}

#[test]
fn test_oneshot_lang_invalid_format() {
    let (exit_code, _stdout, stderr) =
        run_gpy_agent(&["oneshot", "lang", "--cwd", ".", "--format", "bad-format"]);

    assert_ne!(exit_code, 0_i32, "Invalid format should fail");
    assert!(
        !stderr.is_empty(),
        "Should provide error message for invalid format"
    );
}

#[test]
fn test_oneshot_lang_relative_cwd_matches_absolute_cwd() {
    let rust_project = create_test_rust_project().expect("create rust project for language test");
    let rust_path = rust_project.path().to_string_lossy().into_owned();

    let (rel_code, rel_stdout, rel_stderr) = run_gpy_agent_in(
        rust_project.path(),
        &["oneshot", "lang", "--cwd", ".", "--format", "json"],
    );
    assert_eq!(rel_code, 0_i32, "relative --cwd failed: {rel_stderr}");
    let (abs_code, abs_stdout, abs_stderr) =
        run_gpy_agent(&["oneshot", "lang", "--cwd", &rust_path, "--format", "json"]);
    assert_eq!(abs_code, 0_i32, "absolute --cwd failed: {abs_stderr}");

    let rel: serde_json::Value = serde_json::from_str(&rel_stdout).expect("relative JSON");
    let abs: serde_json::Value = serde_json::from_str(&abs_stdout).expect("absolute JSON");
    let detected: Vec<&str> = rel
        .get("languages")
        .and_then(serde_json::Value::as_array)
        .expect("languages array")
        .iter()
        .filter_map(|lang| lang["name"].as_str())
        .collect();
    assert_eq!(detected, ["rust"], "Cargo project must be detected: {rel}");
    assert_eq!(rel, abs, "`--cwd .` and the absolute path must agree");
}
