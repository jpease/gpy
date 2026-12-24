//! Ways a user replaces the whole config directory while the agent runs.

#![cfg(unix)]
#![allow(
    clippy::expect_used,
    reason = "a test helper fails the calling test by panicking"
)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

/// One way to put another directory at the config directory's path.
pub struct DirChange {
    pub name: &'static str,
    /// Shapes `dir` before it is watched; `elsewhere` is an empty directory.
    pub prepare: fn(dir: &Path, elsewhere: &Path),
    pub apply: fn(dir: &Path, elsewhere: &Path),
}

pub const DIR_CHANGES: [DirChange; 3] = [
    DirChange {
        name: "moved away and linked back",
        prepare: |_, _| {},
        apply: |dir, elsewhere| {
            let moved = elsewhere.join("gpy");
            fs::rename(dir, &moved).expect("move the directory");
            symlink(&moved, dir).expect("link it back");
        },
    },
    DirChange {
        name: "link switched to another tree",
        prepare: |dir, elsewhere| {
            let one = elsewhere.join("one");
            fs::rename(dir, &one).expect("move the directory");
            copy_dir(&one, &elsewhere.join("two"));
            symlink(&one, dir).expect("link the first tree");
        },
        apply: |dir, elsewhere| {
            let staged = elsewhere.join("staged");
            symlink(elsewhere.join("two"), &staged).expect("stage the link");
            fs::rename(&staged, dir).expect("switch the link");
        },
    },
    DirChange {
        name: "replaced by a copy",
        prepare: |_, _| {},
        apply: |dir, elsewhere| {
            let old = elsewhere.join("old");
            fs::rename(dir, &old).expect("move the directory");
            copy_dir(&old, dir);
        },
    },
];

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("create the copy");
    for entry in fs::read_dir(from).expect("list the directory") {
        let source = entry.expect("directory entry").path();
        let target = to.join(source.file_name().expect("entry name"));
        if source.is_dir() {
            copy_dir(&source, &target);
        } else {
            fs::copy(&source, &target).expect("copy a file");
        }
    }
}
