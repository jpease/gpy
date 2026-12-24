//! `gpy plugin validate <id>` for a plugin that did not load.

use super::common::cli_harness::{CliCommandResult, CliTestEnv};
use std::fs;

/// Scaffold plugin `id` providing `segment` into `env`'s user plugins.
fn new_plugin(env: &CliTestEnv, id: &str, segment: &str) {
    env.run_gpy(&["plugin", "new", id, "--segment", segment])
        .expect("spawn gpy")
        .assert_success("gpy plugin new");
}

fn validate(env: &CliTestEnv, id: &str) -> CliCommandResult {
    env.run_gpy(&["plugin", "validate", id]).expect("spawn gpy")
}

#[test]
fn validate_by_id_explains_a_plugin_that_does_not_load() {
    let env = CliTestEnv::new().expect("create env");
    new_plugin(&env, "acme", "acme");
    let path = env.plugins_dir().join("acme/plugin.toml");
    let manifest = fs::read_to_string(&path).expect("read manifest");
    fs::write(
        &path,
        manifest.replace("api_version = \"v1\"", "api_version = \"v9\""),
    )
    .expect("write manifest");

    let result = validate(&env, "acme");
    assert_eq!(result.exit_code, 1_i32, "{result:?}");
    assert!(result.stderr.contains("unknown variant `v9`"), "{result:?}");
    assert!(
        !result.stderr.contains("no discovered plugin"),
        "{result:?}"
    );
}

#[test]
fn validate_by_id_explains_a_dropped_plugin() {
    let env = CliTestEnv::new().expect("create env");
    new_plugin(&env, "aaa", "demo");
    new_plugin(&env, "zzz", "other");
    // `plugin new` refuses a taken segment name, so take it by hand.
    let dir = env.plugins_dir().join("zzz");
    fs::rename(
        dir.join("segments/other.toml"),
        dir.join("segments/demo.toml"),
    )
    .expect("rename segment manifest");
    let manifest = fs::read_to_string(dir.join("plugin.toml")).expect("read manifest");
    fs::write(
        dir.join("plugin.toml"),
        manifest.replace("[\"other\"]", "[\"demo\"]"),
    )
    .expect("write manifest");

    let result = validate(&env, "zzz");
    assert_eq!(result.exit_code, 1_i32, "{result:?}");
    assert!(result.stderr.contains("plugin 'aaa'"), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");

    validate(&env, "aaa").assert_success("validate the loaded plugin");
    let unknown = validate(&env, "nosuch");
    assert_eq!(unknown.exit_code, 1_i32, "{unknown:?}");
    assert!(
        unknown
            .stderr
            .contains("no discovered plugin with id 'nosuch'"),
        "{unknown:?}"
    );
}
