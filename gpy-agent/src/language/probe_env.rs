//! Which program a version probe runs, and with what environment.
//!
//! A probe runs in a repository nobody vouched for, so programs are looked up
//! on absolute `PATH` entries only, and mise is only asked for its environment
//! (`mise env --json`), never to run anything: `mise exec` trusts the
//! directory's config by itself, permanently, and then runs what it names.

use crate::process::find_program;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Variables mise is run with, besides `LC_*`, `XDG_*` and `MISE_*`. An
/// allowlist, because mise trusts every config when it finds any of a long
/// and growing list of CI variables.
const MISE_ENV: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "PATH",
    "SHELL",
    "TERM",
    "TMPDIR",
    "LANG",
    "RUSTUP_HOME",
    "CARGO_HOME",
    // Windows
    "APPDATA",
    "COMSPEC",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "PATHEXT",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "USERPROFILE",
];

/// Variables taken from mise's answer, besides `PATH`. Others, such as
/// `NODE_OPTIONS`, could make the probed tool load project files.
const MISE_ANSWER_HOMES: [&str; 2] = ["RUSTUP_HOME", "CARGO_HOME"];

/// Where a probe finds its program, and what it adds to the environment.
pub(super) struct ProbeEnv {
    /// The absolute `PATH` entries.
    dirs: Vec<PathBuf>,
    vars: Vec<(&'static str, OsString)>,
}

impl ProbeEnv {
    /// This process's `PATH`.
    pub(super) fn inherited() -> Self {
        Self {
            dirs: absolute_entries(&std::env::var_os("PATH").unwrap_or_default()),
            vars: Vec::new(),
        }
    }

    /// The environment `mise env --json` printed, without anything that lies
    /// inside `project`: repository content is never run. `None` when the
    /// output is not such an answer.
    pub(super) fn from_mise(json: &[u8], project: Option<&Path>) -> Option<Self> {
        let answer: HashMap<String, String> = serde_json::from_slice(json).ok()?;
        let outside = |path: &Path| {
            let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
            path.is_absolute() && project.is_none_or(|root| !resolved.starts_with(root))
        };

        let mut dirs = absolute_entries(OsStr::new(answer.get("PATH")?));
        dirs.retain(|dir| outside(dir));

        let mut vars = Vec::new();
        for name in MISE_ANSWER_HOMES {
            if let Some(value) = answer.get(name).filter(|value| outside(Path::new(value))) {
                vars.push((name, OsString::from(value)));
            }
        }
        if let Some(toolchain) = answer.get("RUSTUP_TOOLCHAIN") {
            // rustup runs a toolchain given as a path; see `rustup_guard`.
            if toolchain.contains(['/', '\\']) {
                return None;
            }
            vars.push(("RUSTUP_TOOLCHAIN", OsString::from(toolchain)));
        }
        Some(Self { dirs, vars })
    }

    /// A command for `program`; `None` when it is not found.
    pub(super) fn command(&self, program: &str) -> Option<Command> {
        let found = find_program(&self.dirs, program)?;
        // A mise shim is mise: it gets mise's environment.
        let is_mise = program == "mise"
            || found
                .canonicalize()
                .is_ok_and(|real| real.file_stem() == Some(OsStr::new("mise")));
        let mut command = Command::new(found);
        if is_mise {
            isolate_mise(&mut command);
        }
        // Cannot fail: these entries came from splitting a `PATH`.
        if let Ok(path) = std::env::join_paths(&self.dirs) {
            command.env("PATH", path);
        }
        command.envs(self.vars.iter().map(|(name, value)| (name, value)));
        Some(command)
    }
}

/// Give `command` only the variables mise needs, and refuse its prompts, so
/// that a config the user has not trusted stays untrusted.
fn isolate_mise(command: &mut Command) {
    command.env_clear();
    command
        .envs(std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(is_mise_variable)));
    // Also overrides `yes = true` in the user's mise settings.
    command.env("MISE_YES", "0");
}

/// Whether mise is given the variable `name`.
fn is_mise_variable(name: &str) -> bool {
    MISE_ENV.contains(&name)
        || ["LC_", "XDG_", "MISE_"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// The absolute entries of a `PATH` value: a relative one would be searched
/// from the repository.
fn absolute_entries(path: &OsStr) -> Vec<PathBuf> {
    std::env::split_paths(path)
        .filter(|entry| entry.is_absolute())
        .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::ProbeEnv;
    use std::path::Path;

    #[test]
    fn mise_answer_is_stripped_of_project_content() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project = tmp.path().canonicalize().expect("canonical").join("repo");
        std::fs::create_dir_all(project.join("bin")).expect("create bin");
        let inside = project.join("bin");
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&inside, &link).expect("symlink");
        let json = serde_json::json!({
            "PATH": format!("{}:{}:rel:/usr/bin", inside.display(), link.display()),
            "RUSTUP_HOME": inside,
            "CARGO_HOME": "/opt/cargo",
            "NODE_OPTIONS": "--require ./x.js",
        });

        let env = ProbeEnv::from_mise(json.to_string().as_bytes(), Some(&project))
            .expect("an environment");

        assert_eq!(env.dirs, [Path::new("/usr/bin")]);
        assert_eq!(env.vars, [("CARGO_HOME", "/opt/cargo".into())]);
    }

    #[test]
    fn mise_answer_naming_a_toolchain_path_is_refused() {
        let json = br#"{"PATH":"/usr/bin","RUSTUP_TOOLCHAIN":"/repo/tc"}"#;
        assert!(ProbeEnv::from_mise(json, None).is_none());
    }
}
