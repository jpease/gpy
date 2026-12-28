//! `gpy uninstall` where `gpy-agent` cannot be found.

use super::common::cli_harness::{CliTestEnv, lone_gpy};
use super::common::fake_agent::{Behaviour, FakeAgent};
use super::{bash_dir, setup_shell, socket_dir};
use std::time::Duration;

/// `gpy-agent` deleted by hand: with no agent running there is nothing to
/// stop, so uninstall goes on. With one running it still removes nothing.
#[test]
fn uninstall_without_the_agent_binary_goes_on_when_no_agent_runs() {
    let env = CliTestEnv::new().unwrap();
    setup_shell(&env, "bash");
    let gpy = lone_gpy(&env);
    let run = || {
        env.run_program_with_env(
            &gpy,
            &["uninstall", "--yes"],
            &[("ZDOTDIR", ""), ("PATH", "/usr/bin:/bin")],
        )
        .unwrap()
    };

    {
        let socket = socket_dir(&env).join("gpy.sock");
        let _agent = FakeAgent::spawn_with(&socket, Behaviour::Wedged, Duration::ZERO);
        let kept = run();
        assert_eq!(kept.exit_code, 1_i32, "{kept:?}");
        assert!(bash_dir(&env).exists());
    }

    let removed = run();
    assert_eq!(removed.exit_code, 0_i32, "{removed:?}");
    assert!(!bash_dir(&env).exists());
}
