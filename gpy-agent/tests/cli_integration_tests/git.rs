use super::*;

#[test]
fn test_cli_oneshot_git_current_repo() {
    let temp_repo = create_test_git_repo().expect("Failed to create test git repo");
    let temp_path = temp_repo.path();

    let (exit_code, stdout, stderr) = run_gpy_agent(&[
        "oneshot",
        "git",
        "--cwd",
        temp_path.to_string_lossy().as_ref(),
    ]);

    assert_eq!(exit_code, 0_i32, "Command failed with stderr: {stderr}");

    assert!(stdout.starts_with('{'));
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("Invalid JSON");
    assert!(json.get("branch").is_some());
    assert!(json.get("ahead").is_some());
    assert!(json.get("behind").is_some());
}

#[test]
fn test_cli_oneshot_git_with_custom_path() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let temp_path = temp_dir.path();

    git_helpers::git_init(temp_path);

    let (exit_code, stdout, stderr) = run_gpy_agent(&[
        "oneshot",
        "git",
        "--cwd",
        temp_path.to_string_lossy().as_ref(),
    ]);

    assert_eq!(exit_code, 0_i32, "Command failed with stderr: {stderr}");

    assert!(stdout.starts_with('{'));
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("Invalid JSON");
    assert!(json.get("branch").is_some());
}

#[test]
fn test_cli_oneshot_git_ignores_inherited_git_dir() {
    let env = CliTestEnv::new().expect("failed to create CLI test env");
    let a = env.root().join("repoA");
    let b = env.root().join("repoB");
    for (repo, branch) in [(&a, "featureA"), (&b, "main")] {
        fs::create_dir_all(repo).expect("mkdir");
        git_helpers::git(repo, &["init", "-q", "-b", branch]);
        fs::write(repo.join("f"), "x\n").expect("write");
        git_helpers::git_commit_all(repo, "init");
    }
    fs::write(b.join("untracked.txt"), "z\n").expect("write");

    let result = env
        .run_gpy_agent_with_env(
            &["oneshot", "git", "--cwd", &b.to_string_lossy()],
            &[("GIT_DIR", a.join(".git")), ("GIT_WORK_TREE", a.clone())],
        )
        .expect("run gpy-agent");
    result.assert_success("oneshot git");
    let json: serde_json::Value = serde_json::from_str(&result.stdout).expect("Invalid JSON");
    assert_eq!(
        json.get("branch"),
        Some(&serde_json::json!("main")),
        "reported repo A's branch: {json}"
    );
    assert_eq!(
        json.get("untracked"),
        Some(&serde_json::json!(1_i32)),
        "reported repo A's counts: {json}"
    );
}

#[test]
fn test_cli_oneshot_git_non_git_directory() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let temp_path = temp_dir.path();

    let (exit_code, stdout, _stderr) = run_gpy_agent(&[
        "oneshot",
        "git",
        "--cwd",
        temp_path.to_string_lossy().as_ref(),
    ]);

    assert_eq!(exit_code, 0_i32);
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("Invalid JSON");
    assert!(json.get("error").is_some());
}

#[test]
fn test_cli_oneshot_git_invalid_path() {
    let (exit_code, stdout, _stderr) = run_gpy_agent(&[
        "oneshot",
        "git",
        "--cwd",
        "/nonexistent/path/that/should/not/exist",
    ]);

    // A non-git directory is a JSON error, not a process failure.
    assert_eq!(exit_code, 0_i32);
    assert!(stdout.contains(r#""error":"Not in a git repository""#));
}

/// `git.skip_paths` entries written as `~/...` or through a symlink must
/// suppress `oneshot git` (JSON error, empty ANSI), while an unrelated repo
/// under the same config still reports status.
#[cfg(unix)]
#[test]
fn test_cli_oneshot_git_honors_tilde_and_symlinked_skip_paths() {
    let env = CliTestEnv::new().expect("failed to create CLI test env");
    let root = env.root().to_path_buf();
    let real = root.join("real");
    env.write_config(&format!(
        "[git]\nskip_paths = [\"~/big\", \"{}\"]\n",
        root.join("link").display()
    ))
    .expect("write config");
    std::os::unix::fs::symlink(&real, root.join("link")).expect("symlink");

    let big = root.join("big");
    let linked = real.join("repo");
    let kept = root.join("kept");
    for repo in [&big, &linked, &kept] {
        fs::create_dir_all(repo).expect("mkdir");
        git_helpers::git_init(repo);
    }

    for skipped in [&big, &linked] {
        let cwd = skipped.to_string_lossy();
        let json = env
            .run_gpy_agent(&["oneshot", "git", "--cwd", &cwd, "--format", "json"])
            .expect("run gpy-agent");
        assert!(
            json.stdout.contains("Git segment disabled via config"),
            "{cwd} must be skipped, got: {}",
            json.stdout
        );
        let ansi = env
            .run_gpy_agent(&["oneshot", "git", "--cwd", &cwd, "--format", "ansi"])
            .expect("run gpy-agent");
        assert_eq!(ansi.stdout, "\n", "{cwd} must render an empty segment");
    }

    let cwd = kept.to_string_lossy();
    let json = env
        .run_gpy_agent(&["oneshot", "git", "--cwd", &cwd, "--format", "json"])
        .expect("run gpy-agent");
    assert!(
        json.stdout.contains("\"branch\""),
        "unrelated repo must still report status, got: {}",
        json.stdout
    );
}

/// Outside a repo or with git disabled, prompt formats print only a newline;
/// JSON keeps reporting the error.
#[test]
fn test_cli_oneshot_git_error_renders_empty_prompt_segment() {
    let temp_dir = TempDir::new().expect("temp dir");
    let cwd = temp_dir.path().to_str().expect("utf8 temp path");

    for format in ["ansi", "bash-prompt", "zsh-prompt"] {
        let args = ["oneshot", "git", "--cwd", cwd, "--format", format];
        let outside_repo = run_gpy_agent(&args);
        let git_disabled =
            run_gpy_agent_with_config("[ui]\nenabled_segments = [\"directory\"]\n", &args);

        for (case, (exit_code, stdout, stderr)) in [
            ("outside a repo", outside_repo),
            ("with git disabled", git_disabled),
        ] {
            assert_eq!(exit_code, 0_i32, "{format} {case}: {stderr}");
            assert_eq!(stdout, "\n", "{format} {case} must print only a newline");
        }
    }
}

#[test]
fn test_cli_with_complex_paths() {
    let temp_dir = TempDir::new().expect("create temp dir");
    let temp_path = temp_dir.path();

    let complex_dir = temp_path.join("test dir with spaces & symbols");
    fs::create_dir_all(&complex_dir).expect("create complex dir");
    let args = [
        "oneshot",
        "git",
        "--cwd",
        complex_dir.to_str().expect("utf-8 temp path"),
    ];

    let (exit_code, stdout, stderr) = run_gpy_agent(&args);
    assert_eq!(exit_code, 0_i32, "{stderr}");
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("Invalid JSON");
    assert_eq!(
        json.get("error"),
        Some(&serde_json::json!("Not in a git repository"))
    );

    git_helpers::git_init(&complex_dir);
    let (repo_exit, repo_stdout, repo_stderr) = run_gpy_agent(&args);
    assert_eq!(repo_exit, 0_i32, "{repo_stderr}");
    let repo_json: serde_json::Value = serde_json::from_str(&repo_stdout).expect("Invalid JSON");
    assert!(repo_json.get("error").is_none(), "{repo_stdout}");
    assert!(repo_json.get("branch").is_some(), "{repo_stdout}");
}

#[test]
fn test_cli_git_status_json_format() {
    let temp_repo = create_test_git_repo().expect("Failed to create test git repo");
    let temp_path = temp_repo.path();

    let (exit_code, stdout, stderr) = run_gpy_agent(&[
        "oneshot",
        "git",
        "--cwd",
        temp_path.to_string_lossy().as_ref(),
    ]);

    assert_eq!(exit_code, 0_i32, "Command failed: {stderr}");

    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("Failed to parse JSON output");

    assert!(json.get("branch").is_some());
    assert!(json.get("ahead").is_some());
    assert!(json.get("behind").is_some());
    assert!(json.get("staged").is_some());
    assert!(json.get("unstaged").is_some());
    assert!(json.get("untracked").is_some());
    assert!(json.get("conflicts").is_some());
    assert!(json.get("state").is_some());
}

#[test]
fn test_oneshot_git_invalid_format() {
    let (exit_code, _stdout, stderr) =
        run_gpy_agent(&["oneshot", "git", "--cwd", ".", "--format", "invalid-format"]);

    assert_ne!(exit_code, 0_i32, "Invalid format should fail");
    assert!(
        !stderr.is_empty(),
        "Should provide error message for invalid format"
    );
}

#[test]
fn test_oneshot_git_not_last_changes_ansi_but_not_json() {
    let git_repo = create_test_git_repo().expect("create git repo for test");
    let repo_path = git_repo.path().to_string_lossy().into_owned();
    let run = |extra: &[&str], format: &str| {
        let mut args = vec![
            "oneshot",
            "git",
            "--cwd",
            repo_path.as_str(),
            "--format",
            format,
        ];
        args.extend_from_slice(extra);
        let (exit_code, stdout, stderr) = run_gpy_agent(&args);
        assert_eq!(exit_code, 0_i32, "oneshot git {args:?} failed: {stderr}");
        stdout
    };

    // The raw JSON payload carries no prompt-position styling.
    assert_eq!(run(&[], "json"), run(&["--not-last"], "json"));

    // The rendered segment closes differently when more segments follow it.
    let last = run(&[], "ansi");
    let not_last = run(&["--not-last"], "ansi");
    assert!(!last.is_empty(), "ansi segment for a git repo is empty");
    assert_ne!(last, not_last, "--not-last must change the closing cap");
}

#[test]
fn test_oneshot_git_relative_cwd_matches_absolute_cwd() {
    let git_repo = create_test_git_repo().expect("create git repo for test");
    let repo_path = git_repo.path().to_string_lossy().into_owned();

    let (rel_code, rel_stdout, rel_stderr) = run_gpy_agent_in(
        git_repo.path(),
        &["oneshot", "git", "--cwd", ".", "--format", "json"],
    );
    assert_eq!(rel_code, 0_i32, "relative --cwd failed: {rel_stderr}");
    let (abs_code, abs_stdout, abs_stderr) =
        run_gpy_agent(&["oneshot", "git", "--cwd", &repo_path, "--format", "json"]);
    assert_eq!(abs_code, 0_i32, "absolute --cwd failed: {abs_stderr}");

    let rel: serde_json::Value = serde_json::from_str(&rel_stdout).expect("relative JSON");
    let abs: serde_json::Value = serde_json::from_str(&abs_stdout).expect("absolute JSON");
    assert!(rel.get("branch").is_some(), "no repo status for `.`: {rel}");
    assert_eq!(rel, abs, "`--cwd .` and the absolute path must agree");
}
