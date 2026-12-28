//! `gpy plugin install` and `remove` with a plugins directory on another
//! filesystem than the config root, where a rename between the two fails.
#![cfg(unix)]

use super::{CliTestEnv, count_entries, install, listed_row, scaffold};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

/// A fresh directory on another filesystem than `path`; `None` on a machine
/// that offers none.
fn dir_on_another_device(path: &Path) -> Option<tempfile::TempDir> {
    let device = std::fs::metadata(path).expect("stat").dev();
    ["/dev/shm", env!("CARGO_TARGET_TMPDIR")]
        .into_iter()
        .filter(|dir| std::fs::metadata(dir).is_ok_and(|meta| meta.dev() != device))
        .find_map(|dir| tempfile::TempDir::new_in(dir).ok())
}

#[test]
fn install_replace_and_remove_work_when_plugins_is_on_another_device() {
    let (_source_env, dir) = scaffold("foo");
    let env = CliTestEnv::new().expect("create env");
    let Some(elsewhere) = dir_on_another_device(&env.config_dir()) else {
        eprintln!("skipped: no second filesystem to write to");
        return;
    };
    std::fs::remove_dir(env.plugins_dir()).expect("remove plugins dir");
    std::os::unix::fs::symlink(elsewhere.path(), env.plugins_dir()).expect("symlink plugins");

    install(&env, &dir, &[]).assert_success("install");
    let old_copy = env.plugins_dir().join("foo/old-marker");
    std::fs::write(&old_copy, "old").expect("write marker");
    let replaced = install(&env, &dir, &["--force"]);
    replaced.assert_success("forced install");

    assert!(!old_copy.exists());
    let backup = replaced
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("Moved the previous ")?.split_once(" to "))
        .map(|(_, backup)| Path::new(backup))
        .expect("the backup is named");
    assert!(backup.join("old-marker").is_file(), "{replaced:?}");
    assert_eq!(count_entries(&env.plugins_dir().join(".staging")), 0_usize);
    let list = env.run_gpy(&["plugin", "list"]).expect("spawn gpy");
    assert_eq!(
        listed_row(&list.stdout, "foo"),
        Some(vec!["foo", "0.1.0", "user", "ready"]),
        "{list:?}"
    );
    assert!(!list.stdout.contains("Duplicate"), "{list:?}");

    // Backups are named by the second; clear the first to keep this clock-free.
    std::fs::remove_dir_all(backup).expect("clear the first backup");
    let backups = backup.parent().expect("backup directory");
    for day in 1_u8..=3_u8 {
        std::fs::create_dir_all(backups.join(format!("foo.2020010{day}_000000")))
            .expect("seed backup");
    }
    env.run_gpy(&["plugin", "remove", "foo"])
        .expect("spawn gpy")
        .assert_success("remove");
    assert!(!env.plugins_dir().join("foo").exists());
    assert_eq!(count_entries(backups), 3_usize, "old backups are pruned");
}

/// A staged copy a killed install left behind is no plugin, and the next
/// install deletes it.
#[test]
fn a_leftover_stage_is_not_discovered_and_is_cleaned_up() {
    let (_source_env, dir) = scaffold("foo");
    let env = CliTestEnv::new().expect("create env");
    let mut finished = std::process::Command::new("true").spawn().expect("spawn");
    finished.wait().expect("wait");
    let stage = env
        .plugins_dir()
        .join(format!(".staging/foo-{}", finished.id()));
    std::fs::create_dir_all(&stage).expect("create stage");
    std::fs::copy(dir.join("plugin.toml"), stage.join("plugin.toml")).expect("copy manifest");

    let list = env.run_gpy(&["plugin", "list"]).expect("spawn gpy");
    assert_eq!(listed_row(&list.stdout, "foo"), None, "{list:?}");
    assert!(!list.stdout.contains("staging"), "{list:?}");

    install(&env, &dir, &[]).assert_success("install");
    assert!(!stage.exists());
}
