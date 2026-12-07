//! Refuses the `rustc --version` probe in a directory whose rustup toolchain
//! file points at a local path.
//!
//! rustup honors `[toolchain] path = "..."` in `rust-toolchain.toml` by running
//! that directory's `bin/rustc`, so probing a cloned repository would run a
//! program the repository chose (Starship GHSA-r2hw-7cvg-2mf3). A `channel`
//! that is itself a path is refused for the same reason.

use std::path::Path;

/// Toolchain files rustup reads, in the order it prefers them.
const TOOLCHAIN_FILES: [&str; 2] = ["rust-toolchain.toml", "rust-toolchain"];

/// Whether `dir` or an ancestor holds a rustup toolchain file naming a path.
///
/// rustup walks up to the filesystem root, so this does too. The nearest file
/// decides, as it does for rustup. A missing or unreadable file is not a
/// request for a path.
pub(crate) fn toolchain_file_names_a_path(dir: &Path) -> bool {
    dir.ancestors()
        .find_map(|ancestor| {
            TOOLCHAIN_FILES
                .iter()
                .find_map(|name| std::fs::read_to_string(ancestor.join(name)).ok())
        })
        .is_some_and(|text| names_a_path(&text))
}

/// Whether one toolchain file's text selects a local path.
fn names_a_path(text: &str) -> bool {
    let is_path = |value: &str| value.contains(['/', '\\']);
    // The legacy format is one bare channel name.
    let legacy = || text.lines().next().is_some_and(|line| is_path(line.trim()));
    text.parse::<toml::Table>().map_or_else(
        |_| legacy(),
        |table| {
            table
                .get("toolchain")
                .and_then(toml::Value::as_table)
                .is_some_and(|toolchain| {
                    toolchain.contains_key("path")
                        || toolchain
                            .get("channel")
                            .and_then(toml::Value::as_str)
                            .is_some_and(is_path)
                })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{names_a_path, toolchain_file_names_a_path};

    #[test]
    fn path_key_and_path_like_channels_are_refused() {
        assert!(names_a_path("[toolchain]\npath = \"/tmp/tc\"\n"));
        assert!(names_a_path("[toolchain]\nchannel = \"/tmp/tc\"\n"));
        assert!(names_a_path("[toolchain]\nchannel = \"..\\\\tc\"\n"));
        assert!(names_a_path("/tmp/tc\n"));
    }

    #[test]
    fn named_channels_are_allowed() {
        assert!(!names_a_path(
            "[toolchain]\nchannel = \"1.80.0\"\ncomponents = [\"clippy\"]\n"
        ));
        assert!(!names_a_path("stable\n"));
        assert!(!names_a_path("nightly-2026-01-01"));
    }

    #[test]
    fn nearest_file_up_the_tree_decides() {
        let tmp = tempfile::tempdir().unwrap();
        let sub = tmp.path().join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(!toolchain_file_names_a_path(&sub));
        std::fs::write(
            tmp.path().join("rust-toolchain.toml"),
            "[toolchain]\npath = \"x\"\n",
        )
        .unwrap();
        assert!(toolchain_file_names_a_path(&sub));
        std::fs::write(tmp.path().join("a/rust-toolchain"), "stable\n").unwrap();
        assert!(!toolchain_file_names_a_path(&sub));
    }

    #[test]
    fn version_probe_does_not_run_in_a_directory_naming_a_toolchain_path() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("rust-toolchain.toml"),
            "[toolchain]\npath = \"x\"\n",
        )
        .unwrap();
        let version = crate::language::version::execute_version_command(
            &crate::language::version::RustDetector,
            Some(tmp.path()),
        );
        assert_eq!(version.unwrap(), None);
    }
}
