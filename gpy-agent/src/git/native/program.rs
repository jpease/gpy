//! Which program the git runner executes.
//!
//! It is `git`, found on `PATH` by the OS, with one exception. On macOS,
//! when that search ends at Apple's `/usr/bin/git`, the runner executes the
//! binary that shim would run. The shim (`xcrun`) spends about 2.75 ms on
//! every call finding the same file.
//!
//! Any doubt about what the shim would run leaves plain `git`, so a wrong
//! guess can only fail to save that time.

use std::path::PathBuf;

/// The program to run as git.
pub(super) fn git() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let path = std::env::var_os("PATH");
        let developer_dir = std::env::var_os("DEVELOPER_DIR");
        let lookup = Lookup {
            path: path.as_deref(),
            developer_dir: developer_dir.as_deref(),
            tool_lookup_overridden: ["TOOLCHAINS", "SDKROOT"]
                .iter()
                .any(|name| std::env::var_os(name).is_some()),
            shim: std::path::Path::new("/usr/bin/git"),
            select_link: std::path::Path::new("/var/db/xcode_select_link"),
        };
        if let Some(real) = lookup.behind_shim() {
            return real;
        }
    }
    PathBuf::from("git")
}

/// What decides which binary Apple's git shim runs.
#[cfg(any(target_os = "macos", all(test, unix)))]
struct Lookup<'a> {
    /// `PATH`.
    path: Option<&'a std::ffi::OsStr>,
    /// `DEVELOPER_DIR`.
    developer_dir: Option<&'a std::ffi::OsStr>,
    /// `TOOLCHAINS` or `SDKROOT` is set. Both feed `xcrun`'s tool lookup, and
    /// a bad `SDKROOT` makes the shim fail.
    tool_lookup_overridden: bool,
    /// The shim, `/usr/bin/git`.
    shim: &'a std::path::Path,
    /// `/var/db/xcode_select_link`, which `xcode-select --switch` points at
    /// the developer directory.
    select_link: &'a std::path::Path,
}

#[cfg(any(target_os = "macos", all(test, unix)))]
impl Lookup<'_> {
    /// The git binary the shim would run, when the shim is the `git` a `PATH`
    /// search finds and its developer directory is certain.
    fn behind_shim(&self) -> Option<PathBuf> {
        if self.tool_lookup_overridden || !self.shim_is_first_git() {
            return None;
        }
        let developer_dir = self.selected_developer_dir()?;
        let git = developer_dir.join("usr/bin/git");
        // The shim loads `libxcrun.dylib` from the developer directory and
        // fails without it.
        (developer_dir.join("usr/lib/libxcrun.dylib").is_file() && is_executable_file(&git))
            .then_some(git)
    }

    /// Whether a `PATH` search for `git` ends at the shim. A relative or
    /// empty entry before it, which is searched from the working directory,
    /// or anything named `git` in an earlier directory, means it may not.
    fn shim_is_first_git(&self) -> bool {
        let (Some(path), Some(shim_dir)) = (self.path, self.shim.parent()) else {
            return false;
        };
        for dir in std::env::split_paths(path) {
            if !dir.is_absolute() {
                return false;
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

    /// The developer directory as `xcode-select` chooses it: an absolute
    /// `DEVELOPER_DIR` (an `.app` directory stands for its
    /// `Contents/Developer`), else the target of the select link. A relative
    /// `DEVELOPER_DIR` or link target is left to the shim.
    fn selected_developer_dir(&self) -> Option<PathBuf> {
        let override_dir = self
            .developer_dir
            .filter(|value| !value.is_empty())
            .map(std::path::Path::new);
        let Some(named) = override_dir else {
            return std::fs::read_link(self.select_link)
                .ok()
                .filter(|target| target.is_absolute());
        };
        if !named.is_absolute() {
            return None;
        }
        Some(if named.extension() == Some(std::ffi::OsStr::new("app")) {
            named.join("Contents/Developer")
        } else {
            named.to_path_buf()
        })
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
    use std::path::{Path, PathBuf};

    /// A stand-in for a Mac: `usr/bin/git` is the shim, `dev` a developer
    /// directory the select link points at, `Other.app` a second one, and
    /// `brew/git` another git.
    struct Mac {
        root: tempfile::TempDir,
    }

    impl Mac {
        fn new() -> Self {
            let mac = Self {
                root: tempfile::tempdir().expect("tempdir"),
            };
            mac.executable("usr/bin/git");
            mac.developer_dir("dev");
            mac.developer_dir("Other.app/Contents/Developer");
            mac.executable("brew/git");
            std::fs::create_dir_all(mac.at("empty")).expect("empty dir");
            std::os::unix::fs::symlink(mac.at("dev"), mac.at("link")).expect("select link");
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

        fn executable(&self, relative: &str) {
            self.file(relative, 0o755);
        }

        fn developer_dir(&self, relative: &str) {
            self.executable(&format!("{relative}/usr/bin/git"));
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

        /// The substitution for `path`, `DEVELOPER_DIR` and the select link.
        fn behind_shim(
            &self,
            path: Option<&OsString>,
            developer_dir: Option<&Path>,
            select_link: &str,
        ) -> Option<PathBuf> {
            Lookup {
                path: path.map(OsString::as_os_str),
                developer_dir: developer_dir.map(Path::as_os_str),
                tool_lookup_overridden: false,
                shim: &self.at("usr/bin/git"),
                select_link: &self.at(select_link),
            }
            .behind_shim()
        }

        /// The substitution when the shim is first on `PATH` and
        /// `DEVELOPER_DIR` is `developer_dir`.
        fn with_developer_dir(&self, developer_dir: &Path) -> Option<PathBuf> {
            self.behind_shim(
                Some(&self.path(&["empty", "usr/bin"])),
                Some(developer_dir),
                "link",
            )
        }
    }

    #[test]
    fn shim_first_on_path_runs_the_selected_developer_directorys_git() {
        let mac = Mac::new();
        let path = mac.path(&["empty", "usr/bin", "brew"]);
        assert_eq!(
            mac.behind_shim(Some(&path), None, "link"),
            Some(mac.at("dev/usr/bin/git"))
        );
    }

    #[test]
    fn another_git_or_a_relative_entry_before_the_shim_leaves_plain_git() {
        let mac = Mac::new();
        let cases: [&[&str]; 6] = [
            &["brew", "usr/bin"],
            &[".", "usr/bin"],
            &["", "usr/bin"],
            &["relative/bin", "usr/bin"],
            &["empty", "brew"],
            &["empty"],
        ];
        for dirs in cases {
            let path = mac.path(dirs);
            assert_eq!(
                mac.behind_shim(Some(&path), None, "link"),
                None,
                "PATH {dirs:?}"
            );
        }
        assert_eq!(mac.behind_shim(None, None, "link"), None, "PATH unset");
    }

    #[test]
    fn developer_dir_overrides_the_select_link_in_both_spellings() {
        let mac = Mac::new();
        let other = mac.at("Other.app/Contents/Developer/usr/bin/git");
        assert_eq!(
            mac.with_developer_dir(&mac.at("Other.app/Contents/Developer")),
            Some(other.clone())
        );
        assert_eq!(mac.with_developer_dir(&mac.at("Other.app")), Some(other));
    }

    #[test]
    fn empty_developer_dir_means_unset_and_a_relative_one_is_left_to_the_shim() {
        let mac = Mac::new();
        assert_eq!(
            mac.with_developer_dir(Path::new("")),
            Some(mac.at("dev/usr/bin/git"))
        );
        assert_eq!(mac.with_developer_dir(Path::new("dev")), None);
    }

    #[test]
    fn a_developer_directory_the_shim_would_reject_leaves_plain_git() {
        let mac = Mac::new();
        let path = mac.path(&["usr/bin"]);

        assert_eq!(mac.behind_shim(Some(&path), None, "no-link"), None);

        std::os::unix::fs::symlink(mac.at("gone"), mac.at("dangling")).expect("dangling link");
        assert_eq!(mac.behind_shim(Some(&path), None, "dangling"), None);

        std::os::unix::fs::symlink("dev", mac.at("relative-link")).expect("relative link");
        assert_eq!(mac.behind_shim(Some(&path), None, "relative-link"), None);

        mac.executable("no-xcrun/usr/bin/git");
        assert_eq!(mac.with_developer_dir(&mac.at("no-xcrun")), None);

        mac.file("no-git/usr/lib/libxcrun.dylib", 0o644);
        assert_eq!(mac.with_developer_dir(&mac.at("no-git")), None);

        mac.developer_dir("not-executable");
        mac.file("not-executable/usr/bin/git", 0o644);
        assert_eq!(mac.with_developer_dir(&mac.at("not-executable")), None);
    }

    #[test]
    fn toolchains_or_sdkroot_leaves_plain_git() {
        let mac = Mac::new();
        let path = mac.path(&["usr/bin"]);
        let lookup = Lookup {
            path: Some(path.as_os_str()),
            developer_dir: None,
            tool_lookup_overridden: true,
            shim: &mac.at("usr/bin/git"),
            select_link: &mac.at("link"),
        };
        assert_eq!(lookup.behind_shim(), None);
    }
}
