//! Refuses the `rustc --version` probe in a directory whose rustup toolchain
//! file points at a local path.
//!
//! rustup honors `[toolchain] path = "..."` in `rust-toolchain.toml` by running
//! that directory's `bin/rustc`, so probing a cloned repository would run a
//! program the repository chose (Starship GHSA-r2hw-7cvg-2mf3). A `channel`
//! that is itself a path is refused for the same reason.

use std::path::Path;

/// Toolchain files rustup reads. With both in one directory rustup uses the
/// legacy `rust-toolchain`, and reads it as TOML when it has several lines;
/// either file naming a path refuses the probe, so nothing here depends on
/// that order.
const TOOLCHAIN_FILES: [&str; 2] = ["rust-toolchain", "rust-toolchain.toml"];

/// Largest toolchain file read. A real one is a few lines.
const TOOLCHAIN_READ_CAP: usize = 64 * 1024;

/// Whether `dir` or an ancestor holds a rustup toolchain file naming a path.
///
/// rustup walks up to the filesystem root, so this does too, and the nearest
/// directory holding a toolchain file decides, as it does for rustup.
pub(crate) fn toolchain_file_names_a_path(dir: &Path) -> bool {
    dir.ancestors()
        .find_map(directory_names_a_path)
        .unwrap_or(false)
}

/// `None` when `dir` holds no toolchain file, else whether one of them names
/// a path. A file that is there but cannot be vouched for (not a regular
/// file, unreadable, over the cap, not UTF-8) counts as naming one.
fn directory_names_a_path(dir: &Path) -> Option<bool> {
    let mut verdict = None;
    for name in TOOLCHAIN_FILES {
        let file = dir.join(name);
        if std::fs::symlink_metadata(&file).is_err() {
            continue;
        }
        let names_path = read_whole(&file).is_none_or(|text| names_a_path(&text));
        verdict = Some(verdict.unwrap_or(false) || names_path);
    }
    verdict
}

/// The whole of a regular file no larger than [`TOOLCHAIN_READ_CAP`].
fn read_whole(file: &Path) -> Option<String> {
    let limit = TOOLCHAIN_READ_CAP.saturating_add(1);
    let bytes = crate::fs_util::read_regular_file_capped(file, limit).ok()?;
    (bytes.len() <= TOOLCHAIN_READ_CAP)
        .then(|| String::from_utf8(bytes).ok())
        .flatten()
}

/// Whether one toolchain file's text selects a local path.
fn names_a_path(text: &str) -> bool {
    let is_path = |value: &str| value.contains(['/', '\\']);
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let (first, more) = (lines.next(), lines.next().is_some());
    if !more {
        // The legacy format: one bare channel name, which rustup takes whole.
        return first.is_some_and(is_path);
    }
    // rustup reads several lines as TOML. A file this parser rejects cannot be
    // vouched for.
    let Ok(table) = text.parse::<toml::Table>() else {
        return true;
    };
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
    fn a_file_rustup_reads_differently_is_judged_as_rustup_reads_it() {
        // A comment with a URL on the first line of a TOML file names no path.
        assert!(!names_a_path(
            "# https://rust-lang.github.io/rustup/\n[toolchain]\nchannel = \"stable\"\n"
        ));
        // Several lines are TOML to rustup; one line is a channel name, whole.
        assert!(names_a_path("toolchain = { path = \"/tmp/tc\" }\n"));
        assert!(names_a_path("stable\n[toolchain\n"));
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

    /// rustup uses the legacy file when both exist, and reads it as TOML.
    #[test]
    fn either_file_in_a_directory_can_name_the_path() {
        let stable = "[toolchain]\nchannel = \"stable\"\n";
        let path = "[toolchain]\npath = \"x\"\n";
        for (legacy, toml) in [(path, stable), (stable, path)] {
            let tmp = tempfile::tempdir().unwrap();
            std::fs::write(tmp.path().join("rust-toolchain"), legacy).unwrap();
            std::fs::write(tmp.path().join("rust-toolchain.toml"), toml).unwrap();
            assert!(toolchain_file_names_a_path(tmp.path()));
        }
    }

    #[test]
    fn a_toolchain_file_that_cannot_be_read_whole_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("rust-toolchain.toml");
        let padding = "#".repeat(super::TOOLCHAIN_READ_CAP);
        std::fs::write(&file, format!("{padding}\n[toolchain]\npath = \"x\"\n")).unwrap();
        assert!(toolchain_file_names_a_path(tmp.path()));

        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(&file).unwrap();
        assert!(toolchain_file_names_a_path(tmp.path()));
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
            Some(&crate::language::version::VersionPins::read(tmp.path())),
        );
        assert_eq!(version.unwrap(), None);
    }
}
