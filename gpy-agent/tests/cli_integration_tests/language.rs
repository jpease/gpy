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

/// A `go` that picks a toolchain as Go does: it runs the one the module
/// names when that is installed (a file `installed` stands for it), and
/// otherwise downloads it, which its environment must forbid. A `mise` that
/// runs the command it is given. `$0`'s directory records any download.
#[cfg(unix)]
fn write_toolchain_stubs(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt as _;

    let go = r#"#!/bin/sh
[ "$GOTOOLCHAIN" = auto ] || { echo "go version go1.27.5 stub/stub"; exit 0; }
[ -e installed ] && { echo "go version go1.99.0 stub/stub"; exit 0; }
[ "$GOPROXY" = off ] && [ "$GONOPROXY" = none ] && exit 1
: > "${0%/*}/downloaded"
echo "go version go1.99.0 stub/stub"
"#;
    let mise = "#!/bin/sh\n: > \"${0%/*}/mise-ran\"\nshift 2\nexec \"$@\"\n";
    fs::create_dir_all(dir).expect("create stub dir");
    for (name, script) in [("go", go), ("mise", mise)] {
        let path = dir.join(name);
        fs::write(&path, script).expect("write stub");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod stub");
    }
}

/// A `go.mod` that names another toolchain shows that toolchain's version
/// when it is installed and none when it is not, and never makes the probe
/// download it, however permissive the user's own Go settings are. Both
/// probe paths, direct and through mise, hold to it.
#[test]
#[cfg(unix)]
fn go_probe_follows_the_selected_toolchain_but_never_downloads_it() {
    let env = CliTestEnv::new().expect("create CLI test env");
    let stubs = env.root().join("stubs");
    write_toolchain_stubs(&stubs);
    let path = format!("{}:/usr/bin:/bin", stubs.display());

    for through_mise in [false, true] {
        for (state, expected) in [("installed", Some("1.99.0")), ("missing", None)] {
            let project = env.root().join(format!("{state}-{through_mise}"));
            fs::create_dir_all(&project).expect("create module");
            fs::write(project.join("go.mod"), "module x\n\ngo 1.99.0\n").expect("write go.mod");
            fs::write(project.join(state), "").expect("write toolchain state");
            if through_mise {
                fs::write(project.join(".tool-versions"), "").expect("write .tool-versions");
            }

            let output = env
                .run_gpy_agent_with_env(
                    &["oneshot", "lang", "--cwd", &project.to_string_lossy()],
                    &[
                        ("PATH", path.as_str()),
                        ("GOTOOLCHAIN", "auto"),
                        ("GOPROXY", "https://proxy.golang.org,direct"),
                        ("GONOPROXY", "*"),
                        ("GOPRIVATE", "*"),
                    ],
                )
                .expect("run oneshot lang");
            output.assert_success("oneshot lang");

            let json: serde_json::Value =
                serde_json::from_str(&output.stdout).expect("oneshot JSON");
            let version = json.pointer("/languages/0/version");
            assert_eq!(
                version.and_then(serde_json::Value::as_str),
                expected,
                "{state}, through mise: {through_mise}: {json}"
            );
        }
    }
    assert!(stubs.join("mise-ran").exists(), "mise never ran");
    assert!(
        !stubs.join("downloaded").exists(),
        "a probe could have downloaded a toolchain"
    );
}
