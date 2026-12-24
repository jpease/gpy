//! What each shell's rc block sources: the texts `gpy setup` writes there, the
//! tree a block found on disk loads, and whether setup may repoint it.
//!
//! Blocks are read as text; no startup file is ever run.

use super::output;
use super::rc_block::{BlockState, block_state, body_lines_match};
use super::setup::{Environment, SHELLS, rc_file_for, shell_dir_for};
use super::setup_bash::LOGIN_FILES;
use super::setup_refresh::stamped_version;
use crate::shell::Shell;
use std::path::{Path, PathBuf};

/// The file of the shell tree at `tree` that the rc block sources.
fn entry_file(shell: Shell, tree: &Path) -> PathBuf {
    tree.join(match shell {
        Shell::Fish => "conf.d/gpy_init.fish",
        Shell::Zsh => "gpy.zsh",
        Shell::Bash => "gpy.bash",
    })
}

/// Every rc block body `gpy setup` has written for `shell`, sourcing the
/// shell tree at `tree`. The first is the current text.
///
/// Bash blocks were once an unguarded `source`; some Fish blocks carried a
/// `# GPY Prompt Enhancement` comment as their first body line.
fn generated_bodies(shell: Shell, tree: &Path) -> Vec<String> {
    let source = format!("source \"{}\"", entry_file(shell, tree).display());
    match shell {
        Shell::Fish => {
            let body = format!("if status is-interactive\n    {source}\nend");
            let commented = format!("# GPY Prompt Enhancement\n{body}");
            vec![body, commented]
        }
        Shell::Zsh => vec![source],
        Shell::Bash => vec![format!("case $- in\n    *i*) {source} ;;\nesac"), source],
    }
}

/// The rc block body `gpy setup` writes for `shell`, sourcing the tree at
/// `tree`.
pub(super) fn rc_body(shell: Shell, tree: &Path) -> String {
    generated_bodies(shell, tree).swap_remove(0)
}

/// Where releases before 0.9 installed `shell`'s tree.
pub(super) fn pre_0_9_tree(config_home: &Path, shell: Shell) -> PathBuf {
    match shell {
        Shell::Fish => config_home.join("fish").join("gpy"),
        Shell::Zsh | Shell::Bash => config_home.join("gpy").join(shell.as_str()),
    }
}

/// The startup files that can hold a GPY block for `shell`: the one setup
/// wires first, then the others it wrote to at some time or under another
/// environment.
pub(super) fn startup_files(env: &Environment, shell: Shell) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = rc_file_for(env, shell).into_iter().collect();
    if let Some(home) = env.home.as_deref() {
        match shell {
            Shell::Fish => {}
            Shell::Zsh => files.push(home.join(".zshrc")),
            Shell::Bash => files.extend(LOGIN_FILES.map(|name| home.join(name))),
        }
    }
    files.dedup();
    files
}

/// The file an rc block body sources, when the body is exactly a text
/// `gpy setup` wrote. `None` for a body the user edited, including one that
/// spells the path with `$HOME` or relative, which setup never wrote.
pub(super) fn unedited_entry(shell: Shell, body: &str, home: Option<&Path>) -> Option<PathBuf> {
    let entry = sourced_entry(body, home).filter(|path| path.is_absolute())?;
    generated_bodies(shell, &tree_dir_of(shell, &entry))
        .iter()
        .any(|text| body_lines_match(body.as_bytes(), text))
        .then_some(entry)
}

/// The block bodies in `rc` that `gpy setup` replaces with the one sourcing
/// `shell_dir`: every text it has written for that tree and for the pre-0.9
/// one, and for the tree the block sources now when that tree is missing or
/// carries the version stamp only setup writes. A block that sources any
/// other tree, such as a checkout, is the user's choice.
pub(super) fn repointable_bodies(
    shell: Shell,
    rc: &Path,
    shell_dir: &Path,
    env: &Environment,
    config_home: &Path,
) -> Vec<String> {
    let mut bodies = generated_bodies(shell, shell_dir);
    bodies.extend(generated_bodies(shell, &pre_0_9_tree(config_home, shell)));
    if let BlockState::Present(body) = block_state(rc)
        && let Some(entry) = unedited_entry(shell, &body, env.home.as_deref())
    {
        let tree = tree_dir_of(shell, &entry);
        if matches!(entry.try_exists(), Ok(false)) || stamped_version(&tree).is_some() {
            bodies.extend(generated_bodies(shell, &tree));
        }
    }
    bodies
}

/// Say that `shell` is configured in `rc`, or warn when the file its block
/// sources is missing: setup left that block alone, so the shell cannot load
/// GPY until the user replaces it.
pub(super) fn report_configured(env: &Environment, shell: Shell, rc: &Path) {
    let missing = installed_integrations_in(env)
        .into_iter()
        .find(|found| found.shell == shell)
        .and_then(|found| found.entry)
        .filter(|entry| !entry.is_file());
    match missing {
        None => output::plain(format_args!("GPY already configured in {}", rc.display())),
        Some(entry) => output::warn_stderr(format_args!(
            "the GPY block in {} sources {}, which does not exist, so {shell} does not load \
             GPY. Delete the lines from '# >>> gpy-init >>>' to '# <<< gpy-init <<<', then run \
             `gpy setup --shell {shell}` again",
            rc.display(),
            entry.display()
        )),
    }
}

/// One installed shell integration, as `gpy doctor` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledIntegration {
    /// The shell.
    pub shell: Shell,
    /// Where its scripts are installed: the tree the rc block sources, or the
    /// current data root's when the block names none.
    pub dir: PathBuf,
    /// The data root's tree for this shell, the one `gpy setup` installs into.
    pub setup_dir: PathBuf,
    /// The `gpy` version that installed them; `None` for a tree written
    /// before setup stamped versions.
    pub version: Option<String>,
    /// The rc file holding the GPY block.
    pub rc: PathBuf,
    /// The file the rc block sources; `None` when the block is incomplete or
    /// names no file GPY can resolve without the shell.
    pub entry: Option<PathBuf>,
    /// The block's text is not one `gpy setup` wrote, so setup leaves it alone.
    pub edited: bool,
    /// The rc file has a start marker but no complete block, so the shell is
    /// not wired.
    pub incomplete: bool,
}

/// The shell integrations `gpy setup` has wired for the current user: the
/// shells whose rc file holds the GPY block.
#[must_use]
pub fn installed_integrations() -> Vec<InstalledIntegration> {
    installed_integrations_in(&Environment::from_process())
}

/// [`installed_integrations`] under an explicit environment.
pub(super) fn installed_integrations_in(env: &Environment) -> Vec<InstalledIntegration> {
    let Ok(root) = env.data_root() else {
        return Vec::new();
    };
    SHELLS
        .into_iter()
        .filter_map(|shell| {
            let rc = rc_file_for(env, shell).ok()?;
            let home = env.home.as_deref();
            let (entry, edited, incomplete) = match block_state(&rc) {
                BlockState::Missing => return None,
                BlockState::Incomplete => (None, false, true),
                BlockState::Present(body) => (
                    sourced_entry(&body, home),
                    unedited_entry(shell, &body, home).is_none(),
                    false,
                ),
            };
            let setup_dir = shell_dir_for(&root, shell);
            let dir = entry
                .as_deref()
                .map_or_else(|| setup_dir.clone(), |sourced| tree_dir_of(shell, sourced));
            let version = stamped_version(&dir);
            Some(InstalledIntegration {
                shell,
                dir,
                setup_dir,
                version,
                rc,
                entry,
                edited,
                incomplete,
            })
        })
        .collect()
}

/// The file an rc block body sources: the first `source "<path>"`, with a
/// leading `$HOME/` or `${HOME}/` expanded to `home` as the shell would.
/// `None` when the path holds any other expansion, which only the shell can
/// resolve.
fn sourced_entry(body: &str, home: Option<&Path>) -> Option<PathBuf> {
    let (_, after) = body.split_once("source \"")?;
    let (path, _) = after.split_once('"')?;
    let in_home = ["$HOME/", "${HOME}/"]
        .into_iter()
        .find_map(|prefix| path.strip_prefix(prefix));
    let literal = in_home.unwrap_or(path);
    if literal.contains(['$', '`']) {
        return None;
    }
    in_home.map_or_else(
        || Some(PathBuf::from(path)),
        |rest| home.map(|dir| dir.join(rest)),
    )
}

/// The shell tree a sourced `entry` file belongs to: Fish's entry sits in
/// `conf.d/`, Zsh's and Bash's at the top.
fn tree_dir_of(shell: Shell, entry: &Path) -> PathBuf {
    let parent = entry.parent().unwrap_or(entry);
    if shell == Shell::Fish {
        parent.parent().unwrap_or(parent).to_path_buf()
    } else {
        parent.to_path_buf()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::commands::setup::{DataRoot, RC_BLOCK_HEADER};
    use std::fs;

    #[test]
    fn installed_integrations_follow_the_path_the_rc_block_sources() {
        let home = tempfile::tempdir().unwrap();
        let elsewhere = home.path().join("elsewhere/zsh");
        fs::write(
            home.path().join(".zshrc"),
            format!(
                "# >>> gpy-init >>>\n# {RC_BLOCK_HEADER}\n{}\n# <<< gpy-init <<<\n",
                rc_body(Shell::Zsh, &elsewhere)
            ),
        )
        .unwrap();
        fs::write(
            home.path().join(".bashrc"),
            "# >>> gpy-init >>>\n# GPY shell integration\n",
        )
        .unwrap();
        let env = Environment {
            home: Some(home.path().to_path_buf()),
            ..Environment::default()
        };

        let found = installed_integrations_in(&env);

        let zsh = found.iter().find(|item| item.shell == Shell::Zsh).unwrap();
        assert_eq!(
            zsh.entry.as_deref(),
            Some(elsewhere.join("gpy.zsh").as_path())
        );
        assert_eq!(zsh.dir, elsewhere);
        assert!(!zsh.incomplete);
        let bash = found.iter().find(|item| item.shell == Shell::Bash).unwrap();
        assert!(bash.incomplete && bash.entry.is_none());
        assert!(found.iter().all(|item| item.shell != Shell::Fish));
    }

    #[test]
    fn installed_integrations_expand_home_in_the_sourced_path() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join(".local/share/gpy");
        for (rc, body) in [
            (".zshrc", "source \"$HOME/.local/share/gpy/zsh/gpy.zsh\""),
            (
                ".bashrc",
                "source \"${HOME}/.local/share/gpy/bash/gpy.bash\"",
            ),
        ] {
            fs::write(
                home.path().join(rc),
                format!("# >>> gpy-init >>>\n# {RC_BLOCK_HEADER}\n{body}\n# <<< gpy-init <<<\n"),
            )
            .unwrap();
        }
        let env = Environment {
            home: Some(home.path().to_path_buf()),
            ..Environment::default()
        };

        let found = installed_integrations_in(&env);

        for (shell, entry) in [(Shell::Zsh, "zsh/gpy.zsh"), (Shell::Bash, "bash/gpy.bash")] {
            let item = found.iter().find(|item| item.shell == shell).unwrap();
            assert_eq!(item.entry, Some(root.join(entry)), "{shell}");
            assert_eq!(item.dir, shell_dir_for(&DataRoot(root.clone()), shell));
        }
    }

    #[test]
    fn a_sourced_path_only_the_shell_can_expand_names_no_entry() {
        let home = Path::new("/home/u");
        for body in [
            "source \"$XDG_DATA_HOME/gpy/zsh/gpy.zsh\"",
            "source \"$HOMEDIR/gpy.zsh\"",
            "source \"$HOME/$(whoami)/gpy.zsh\"",
        ] {
            assert_eq!(sourced_entry(body, Some(home)), None, "{body}");
        }
        assert_eq!(
            sourced_entry("source \"/opt/gpy/zsh/gpy.zsh\"", Some(home)),
            Some(PathBuf::from("/opt/gpy/zsh/gpy.zsh"))
        );
    }
}
