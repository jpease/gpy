use super::*;

#[test]
#[serial(git_status)]
fn pathspec_status_ignores_inherited_literal_pathspecs() {
    let repo = git::TestRepo::new().with_initial_commit();
    repo.create_file("README.md", "modified\n");
    repo.create_file("new.txt", "new\n");
    let _env = env_guard::EnvGuard::set_one("GIT_LITERAL_PATHSPECS", "1");
    let scan = NativeGitBackend::get_pathspec_status(
        repo.path(),
        &[PathBuf::from("README.md"), PathBuf::from("new.txt")],
        Duration::from_secs(GitTimeout::DEFAULT),
    )
    .expect("pathspec status");
    assert_eq!(scan.files.len(), 2);
    assert!(
        scan.files
            .get(Path::new("README.md"))
            .expect("tracked file")
            .unstaged
    );
    assert!(
        scan.files
            .get(Path::new("new.txt"))
            .expect("new file")
            .untracked
    );

    #[cfg(not(windows))]
    {
        repo.create_file(":colon.txt", "colon\n");
        let colon_scan = NativeGitBackend::get_pathspec_status(
            repo.path(),
            &[PathBuf::from(":colon.txt")],
            Duration::from_secs(GitTimeout::DEFAULT),
        )
        .expect("literal colon path");
        assert!(
            colon_scan
                .files
                .get(Path::new(":colon.txt"))
                .expect("colon file")
                .untracked
        );
    }
}
