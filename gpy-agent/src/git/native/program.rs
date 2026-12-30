//! Which program the git runner executes.
//!
//! It is the first `git` in an absolute `PATH` entry: a relative one is
//! searched from a working directory, which a repository can fill. git gets
//! the same `PATH`, so a program a global filter names is not taken from one
//! either. There is one shortcut. On macOS,
//! when that search ends at Apple's `/usr/bin/git`, the runner executes the
//! binary that shim would run. The shim (`xcrun`) spends about 2.75 ms on
//! every call finding the same file, and about a second when its lookup
//! cache is cold.
//!
//! The developer directory is read only from the root-owned
//! `/var/db/xcode_select_link`. `DEVELOPER_DIR`, `TOOLCHAINS` or `SDKROOT` in
//! the environment, a toolchain that ships its own `git`, or a `PATH` search
//! that may not end at the shim all run what the search finds. The shim also
//! checks the Xcode installation and licence; those checks are skipped, so git
//! can run where the shim would refuse.

use std::path::PathBuf;
use std::process::Command;

/// A command for git, or `None` when no absolute `PATH` entry holds one.
pub(super) fn command() -> Option<Command> {
    let path = std::env::var_os("PATH");
    // With no `PATH` at all, the directories the OS would search.
    let mut entries: Vec<PathBuf> = path.as_deref().map_or_else(
        || vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")],
        |value| std::env::split_paths(value).collect(),
    );
    let listed = entries.len();
    entries.retain(|entry| entry.is_absolute());

    let mut command =
        Command::new(behind_shim().or_else(|| crate::process::find_program(&entries, "git"))?);
    if entries.len() != listed {
        command.env("PATH", std::env::join_paths(&entries).ok()?);
    }
    Some(command)
}

/// The binary Apple's git shim would run, when that shortcut applies.
#[cfg(target_os = "macos")]
fn behind_shim() -> Option<PathBuf> {
    Lookup {
        var: &|name| std::env::var_os(name),
        shim: std::path::Path::new("/usr/bin/git"),
        select_link: std::path::Path::new("/var/db/xcode_select_link"),
    }
    .behind_shim()
}

/// There is no git shim to see behind.
#[cfg(not(target_os = "macos"))]
const fn behind_shim() -> Option<PathBuf> {
    None
}

/// Environment variables that change which developer directory or tool the
/// shim picks. With one set, the shim is left to decide.
#[cfg(any(target_os = "macos", all(test, unix)))]
const SHIM_OVERRIDES: [&str; 3] = ["DEVELOPER_DIR", "TOOLCHAINS", "SDKROOT"];

/// Where `xcrun` looks for a tool before the developer directory's own
/// `usr/bin`, relative to the developer directory.
#[cfg(any(target_os = "macos", all(test, unix)))]
const EARLIER_TOOL_DIRS: [&str; 2] = [
    "Toolchains/XcodeDefault.xctoolchain/usr/bin",
    "Platforms/MacOSX.platform/Developer/usr/bin",
];

/// What decides which binary Apple's git shim runs.
#[cfg(any(target_os = "macos", all(test, unix)))]
struct Lookup<'a> {
    /// Reads an environment variable.
    var: &'a dyn Fn(&str) -> Option<std::ffi::OsString>,
    /// The shim, `/usr/bin/git`.
    shim: &'a std::path::Path,
    /// `/var/db/xcode_select_link`, which `xcode-select --switch` points at
    /// the developer directory.
    select_link: &'a std::path::Path,
}

#[cfg(any(target_os = "macos", all(test, unix)))]
impl Lookup<'_> {
    /// The git binary the shim would run, when the shim is the `git` a `PATH`
    /// search finds and nothing but the select link chooses its developer
    /// directory.
    fn behind_shim(&self) -> Option<PathBuf> {
        if SHIM_OVERRIDES.iter().any(|name| (self.var)(name).is_some()) || !self.shim_is_first_git()
        {
            return None;
        }
        let developer_dir = std::fs::read_link(self.select_link)
            .ok()
            .filter(|target| target.is_absolute())?;
        let named_git = |dir: &str| developer_dir.join(dir).join("git");
        if EARLIER_TOOL_DIRS
            .iter()
            .any(|dir| named_git(dir).symlink_metadata().is_ok())
        {
            return None;
        }
        let git = named_git("usr/bin");
        // The shim loads `libxcrun.dylib` from the developer directory and
        // fails without it.
        (developer_dir.join("usr/lib/libxcrun.dylib").is_file() && is_executable_file(&git))
            .then_some(git)
    }

    /// Whether a search of the absolute `PATH` entries for `git` ends at the
    /// shim. Anything named `git` in an earlier one means it may not.
    fn shim_is_first_git(&self) -> bool {
        let (Some(path), Some(shim_dir)) = ((self.var)("PATH"), self.shim.parent()) else {
            return false;
        };
        for dir in std::env::split_paths(&path) {
            if !dir.is_absolute() {
                continue;
            }
            if dir == shim_dir {
                return self.shim.is_file();
            }
            if dir.join("git").symlink_metadata().is_ok() {
                return false;
            }
        }
        false
    }
}

/// Whether `path` is a regular file with an execute bit set.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn is_executable_file(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::Lookup;
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;

    /// A stand-in for a Mac: `usr/bin/git` is the shim, `dev` the developer
    /// directory the select link `link` points at, and `brew/git` another
    /// git. `empty` holds nothing.
    struct Mac {
        root: tempfile::TempDir,
    }

    impl Mac {
        fn new() -> Self {
            let mac = Self {
                root: tempfile::tempdir().expect("tempdir"),
            };
            mac.file("usr/bin/git", 0o755);
            mac.developer_dir("dev");
            mac.file("brew/git", 0o755);
            std::fs::create_dir_all(mac.at("empty")).expect("empty dir");
            mac.link(&mac.at("dev"), "link");
            mac
        }

        fn at(&self, relative: &str) -> PathBuf {
            self.root.path().join(relative)
        }

        fn file(&self, relative: &str, mode: u32) {
            let path = self.at(relative);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("parent dir");
            std::fs::write(&path, "").expect("write file");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                .expect("set mode");
        }

        fn link(&self, target: &std::path::Path, relative: &str) {
            std::os::unix::fs::symlink(target, self.at(relative)).expect("symlink");
        }

        fn developer_dir(&self, relative: &str) {
            self.file(&format!("{relative}/usr/bin/git"), 0o755);
            self.file(&format!("{relative}/usr/lib/libxcrun.dylib"), 0o644);
        }

        /// `PATH` of `dirs` under the root; `.`, the empty string and a name
        /// that is no directory there are kept as written.
        fn path(&self, dirs: &[&str]) -> OsString {
            let entries = dirs.iter().map(|dir| {
                let absolute = self.at(dir);
                if !matches!(*dir, "" | ".") && absolute.is_dir() {
                    absolute
                } else {
                    PathBuf::from(dir)
                }
            });
            std::env::join_paths(entries).expect("join PATH")
        }

        /// The substitution in the environment `vars`, with the select link
        /// at `select_link`.
        fn behind_shim(&self, vars: &[(&str, OsString)], select_link: &str) -> Option<PathBuf> {
            Lookup {
                var: &|name| {
                    vars.iter()
                        .find(|(key, _)| *key == name)
                        .map(|(_, value)| value.clone())
                },
                shim: &self.at("usr/bin/git"),
                select_link: &self.at(select_link),
            }
            .behind_shim()
        }

        /// The substitution when `PATH` is `dirs` and nothing else is set.
        fn with_path(&self, dirs: &[&str]) -> Option<PathBuf> {
            self.behind_shim(&[("PATH", self.path(dirs))], "link")
        }

        /// The substitution when the shim is first on `PATH` and the select
        /// link is `select_link`.
        fn with_link(&self, select_link: &str) -> Option<PathBuf> {
            self.behind_shim(&[("PATH", self.path(&["usr/bin"]))], select_link)
        }
    }

    #[test]
    fn shim_first_on_path_runs_the_selected_developer_directorys_git() {
        let mac = Mac::new();
        let real = Some(mac.at("dev/usr/bin/git"));
        assert_eq!(mac.with_path(&["empty", "usr/bin", "brew"]), real);

        // The same directory spelled with a trailing slash.
        let spelled = OsString::from(format!("{}/", mac.at("usr/bin").display()));
        assert_eq!(mac.behind_shim(&[("PATH", spelled)], "link"), real);

        // Relative entries are not searched.
        for dirs in [
            &[".", "usr/bin"][..],
            &["", "usr/bin"],
            &["relative/bin", "usr/bin"],
        ] {
            assert_eq!(mac.with_path(dirs), real, "PATH {dirs:?}");
        }
    }

    #[test]
    fn a_path_search_that_may_not_end_at_the_shim_leaves_plain_git() {
        let mac = Mac::new();
        // Anything named `git` earlier: `posix_spawnp` skips some of these,
        // but then it reaches the shim, which plain `git` reaches too.
        std::fs::create_dir_all(mac.at("dir-named-git/git")).expect("git directory");
        mac.file("not-executable/git", 0o644);
        std::fs::create_dir_all(mac.at("dangling")).expect("dangling dir");
        mac.link(&mac.at("gone"), "dangling/git");
        mac.link(&mac.at("usr/bin"), "alias-of-usr-bin");

        let cases: [&[&str]; 7] = [
            &["brew", "usr/bin"],
            &["dir-named-git", "usr/bin"],
            &["not-executable", "usr/bin"],
            &["dangling", "usr/bin"],
            &["alias-of-usr-bin"],
            &["empty", "brew"],
            &["empty"],
        ];
        for dirs in cases {
            assert_eq!(mac.with_path(dirs), None, "PATH {dirs:?}");
        }
        assert_eq!(mac.behind_shim(&[], "link"), None, "PATH unset");

        std::fs::remove_file(mac.at("usr/bin/git")).expect("remove shim");
        assert_eq!(
            mac.with_path(&["usr/bin"]),
            None,
            "no shim in its directory"
        );
    }

    #[test]
    fn an_environment_that_steers_the_shim_leaves_plain_git() {
        let mac = Mac::new();
        for name in ["DEVELOPER_DIR", "TOOLCHAINS", "SDKROOT"] {
            for value in [mac.at("dev").into_os_string(), OsString::new()] {
                let vars = [("PATH", mac.path(&["usr/bin"])), (name, value.clone())];
                assert_eq!(mac.behind_shim(&vars, "link"), None, "{name}={value:?}");
            }
        }
    }

    #[test]
    fn a_select_link_that_names_no_usable_developer_directory_leaves_plain_git() {
        let mac = Mac::new();
        assert_eq!(mac.with_link("no-link"), None);

        mac.link(&mac.at("gone"), "dangling");
        assert_eq!(mac.with_link("dangling"), None);

        mac.link(std::path::Path::new("dev"), "relative-link");
        assert_eq!(mac.with_link("relative-link"), None);

        mac.file("no-xcrun/usr/bin/git", 0o755);
        mac.link(&mac.at("no-xcrun"), "to-no-xcrun");
        assert_eq!(mac.with_link("to-no-xcrun"), None);

        mac.file("no-git/usr/lib/libxcrun.dylib", 0o644);
        mac.link(&mac.at("no-git"), "to-no-git");
        assert_eq!(mac.with_link("to-no-git"), None);

        mac.developer_dir("not-executable");
        mac.file("not-executable/usr/bin/git", 0o644);
        mac.link(&mac.at("not-executable"), "to-not-executable");
        assert_eq!(mac.with_link("to-not-executable"), None);
    }

    #[test]
    fn a_git_where_xcrun_looks_first_leaves_plain_git() {
        for earlier in [
            "Toolchains/XcodeDefault.xctoolchain/usr/bin",
            "Platforms/MacOSX.platform/Developer/usr/bin",
        ] {
            let mac = Mac::new();
            mac.file(&format!("dev/{earlier}/git"), 0o755);
            assert_eq!(mac.with_link("link"), None, "{earlier}");
        }
    }
}
