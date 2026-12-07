//! A directory named after a terminal escape sequence cannot reach the
//! terminal through `gpy prompt` (Starship GHSA-xx2g-fvcw-25r5): the ESC and
//! BEL of an OSC 52 clipboard write are stripped from the drawn path.

use crate::harness::Shell;
use serial_test::serial;

#[test]
#[serial]
fn control_characters_in_a_directory_name_never_reach_the_prompt() {
    let shell = Shell::new(r#""directory""#);
    let evil = shell.root().join("a\u{1b}]52;c;ZXZpbA==\u{7}b\u{9b}31mc");
    std::fs::create_dir_all(&evil).expect("create the hostile directory");

    let run = shell.prompt(&evil, &[("GPY_AGENT_ENABLED", "0")]);

    assert!(
        run.stdout.contains("52;c;ZXZpbA==b"),
        "the visible text of the name is kept: {:?}",
        run.stdout
    );
    assert!(
        !run.stdout.contains("\u{1b}]") && !run.stdout.contains(['\u{7}', '\u{9b}']),
        "an OSC or C1 sequence reached the prompt: {:?}",
        run.stdout
    );
}
