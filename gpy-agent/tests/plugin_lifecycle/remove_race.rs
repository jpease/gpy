//! `gpy plugin remove` must not undo a segment change saved while it runs.

use super::{CliTestEnv, install, scaffold};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// An env with the plugins `one` (enabled) and `two` installed.
fn env_with_two_plugins() -> CliTestEnv {
    let env = CliTestEnv::new().expect("create env");
    for id in ["one", "two"] {
        let (_source_env, dir) = scaffold(id);
        install(&env, &dir, &[]).assert_success("install");
    }
    enable(&env, "one");
    env
}

fn enable(env: &CliTestEnv, segment: &str) {
    env.run_gpy(&["enable", segment])
        .expect("spawn gpy")
        .assert_success("gpy enable");
}

fn enabled_segments(env: &CliTestEnv) -> Vec<String> {
    let config = std::fs::read_to_string(env.config_path()).expect("read config");
    let table: toml::Table = config.parse().expect("config parses");
    table
        .get("ui")
        .and_then(|ui| ui.get("enabled_segments")?.as_array())
        .expect("ui.enabled_segments")
        .iter()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect()
}

/// Run `plugin remove one` while another writer holds the config save lock,
/// and apply `edit` to the file once the command is past its first read.
fn remove_one_while_saving(env: &CliTestEnv, edit: impl FnOnce(&str) -> String) {
    let mut lock_path = env.config_path().into_os_string();
    lock_path.push(".lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .expect("open config lock");
    lock.try_lock().expect("take config lock");

    let remove = env
        .gpy_command()
        .args(["plugin", "remove", "one"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn gpy plugin remove");
    let moved = env.plugins_dir().join("one");
    let started = Instant::now();
    while moved.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "the plugin was never moved"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let config = std::fs::read_to_string(env.config_path()).expect("read config");
    std::fs::write(env.config_path(), edit(&config)).expect("write config");
    lock.unlock().expect("release config lock");

    let output = remove.wait_with_output().expect("wait for plugin remove");
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn remove_keeps_a_segment_enabled_while_it_waits() {
    let env = env_with_two_plugins();

    remove_one_while_saving(&env, |config| config.replace("\"one\"", "\"one\", \"two\""));

    let segments = enabled_segments(&env);
    assert!(segments.iter().any(|name| name == "two"), "{segments:?}");
    assert!(!segments.iter().any(|name| name == "one"), "{segments:?}");
}

#[test]
fn remove_keeps_a_segment_disabled_while_it_waits() {
    let env = env_with_two_plugins();
    enable(&env, "two");

    remove_one_while_saving(&env, |config| config.replace(", \"two\"", ""));

    let segments = enabled_segments(&env);
    assert!(
        !segments.iter().any(|name| name == "one" || name == "two"),
        "{segments:?}"
    );
}

#[test]
fn remove_without_enabled_segments_leaves_the_config_alone() {
    let (_source_env, dir) = scaffold("one");
    let env = CliTestEnv::new().expect("create env");
    install(&env, &dir, &[]).assert_success("install");
    let config = "# mine\n[ui]\nenabled_segments = [ \"git\" ] # keep\n";
    std::fs::write(env.config_path(), config).expect("write config");

    env.run_gpy(&["plugin", "remove", "one"])
        .expect("spawn gpy")
        .assert_success("gpy plugin remove");

    assert_eq!(
        std::fs::read_to_string(env.config_path()).expect("read config"),
        config
    );
    let mut lock_path = env.config_path().into_os_string();
    lock_path.push(".lock");
    assert!(!std::path::Path::new(&lock_path).exists(), "lock created");
}
