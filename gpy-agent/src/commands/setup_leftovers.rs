//! The old-layout directories `gpy setup` finds, and which of them the user
//! can delete: a tree some shell's GPY startup wiring may still load is kept.
//!
//! Releases before 0.9 kept the Fish tree in `~/.config/fish/gpy` and the Bash,
//! Zsh and bundled-plugin trees in `~/.config/gpy`.
//!
//! Only GPY's own wiring is read (the rc blocks, the Fish loader, the
//! `fish_prompt` link), as text; no startup file is run. What cannot be read
//! or was edited counts as still loading the tree.

use super::output;
use super::rc_block::{BlockState, block_in};
use super::setup::{Environment, rc_file_for};
use super::setup_bash::is_login_loader;
use super::setup_wiring::{pre_0_9_tree, startup_files, unedited_entry};
use crate::shell::Shell;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Directories a release before 0.9 installed that `gpy setup` no longer
/// uses, minus anything inside the current data root, each with the shell
/// that loaded it; `None` for the bundled plugins, which only `gpy` read.
pub(super) fn legacy_trees(
    config_home: &Path,
    data_root: &Path,
) -> impl Iterator<Item = (Option<Shell>, PathBuf)> {
    [Shell::Fish, Shell::Bash, Shell::Zsh]
        .map(|shell| (Some(shell), pre_0_9_tree(config_home, shell)))
        .into_iter()
        .chain([(None, config_home.join("gpy").join("bundled-plugins"))])
        .filter(move |(_, dir)| !dir.starts_with(data_root) && !data_root.starts_with(dir))
}

/// An old-layout directory still on disk.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Leftover {
    dir: PathBuf,
    /// Why it has to stay; `None` when nothing GPY wired loads it.
    kept: Option<String>,
}

/// The [`legacy_trees`] that exist on disk, judged after `chosen` was wired.
pub(super) fn leftover_trees(
    env: &Environment,
    config_home: &Path,
    data_root: &Path,
    chosen: Shell,
) -> Vec<Leftover> {
    legacy_trees(config_home, data_root)
        .filter(|(_, dir)| dir.symlink_metadata().is_ok())
        .map(|(owner, dir)| Leftover {
            kept: owner.and_then(|shell| keep_reason(env, config_home, shell, &dir, chosen)),
            dir,
        })
        .collect()
}

/// Tell the user which old directories to delete, and which to keep and why.
pub(super) fn report_leftovers(leftovers: &[Leftover]) {
    let (kept, unused): (Vec<_>, Vec<_>) = leftovers.iter().partition(|old| old.kept.is_some());
    if !unused.is_empty() {
        output::blank();
        output::plain(
            "These directories belong to an older GPY layout and are no longer used. \
             After restarting your shells, remove them:",
        );
        for old in unused {
            output::plain(format_args!(
                "  rm -rf {}",
                super::utils::shell_quote(&old.dir)
            ));
        }
    }
    if !kept.is_empty() {
        output::blank();
        output::plain("Keep these older GPY directories for now; a shell may still load them:");
        for old in kept {
            output::plain(format_args!(
                "  {}: {}",
                old.dir.display(),
                old.kept.as_deref().unwrap_or_default()
            ));
        }
    }
}

/// Why `shell` may still load its old tree at `tree`, with what to do about
/// it; `None` when its wiring is known not to.
fn keep_reason(
    env: &Environment,
    config_home: &Path,
    shell: Shell,
    tree: &Path,
    chosen: Shell,
) -> Option<String> {
    let migrate = format!("run `gpy setup --shell {shell}` to move {shell} to the current files");
    let mut found_block = false;
    for file in startup_files(env, shell) {
        let shown = file.display();
        match block_use(shell, &file, tree, env.home.as_deref()) {
            BlockUse::NoBlock => {}
            BlockUse::Elsewhere => found_block = true,
            // Setup wires one file per shell, and has just done so for `chosen`.
            BlockUse::Loads
                if shell != chosen && rc_file_for(env, shell).is_ok_and(|rc| rc == file) =>
            {
                return Some(format!("the GPY block in {shown} loads it; {migrate}"));
            }
            BlockUse::Loads => {
                return Some(format!(
                    "the GPY block in {shown} loads it; review that block"
                ));
            }
            BlockUse::Unclear(problem) => {
                return Some(format!(
                    "the GPY block in {shown} {problem} and may load it; review that block"
                ));
            }
            BlockUse::Unreadable(err) => {
                return Some(format!(
                    "{shown} could not be read ({err}) and may load it; review that file"
                ));
            }
        }
    }
    match shell {
        Shell::Fish => fish_autoload(config_home, tree)
            .map(|file| format!("{} loads it; {migrate}", file.display())),
        // `~/.zshenv` can set a ZDOTDIR that only Zsh sees.
        Shell::Zsh if !found_block && env.zdotdir.is_none() => Some(format!(
            "no GPY block was found in ~/.zshrc, but zsh reads another file when ZDOTDIR is \
             set; if you use GPY in zsh, run `gpy setup --shell {shell}` from zsh"
        )),
        Shell::Zsh | Shell::Bash => None,
    }
}

/// What the GPY block in one startup file has to do with an old tree.
enum BlockUse {
    /// No block, or no file.
    NoBlock,
    /// GPY's own text, which does not lead into the tree.
    Elsewhere,
    /// GPY's own text, sourcing a file of the tree.
    Loads,
    /// A block whose effect only the shell can tell.
    Unclear(&'static str),
    Unreadable(std::io::Error),
}

fn block_use(shell: Shell, file: &Path, tree: &Path, home: Option<&Path>) -> BlockUse {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => return BlockUse::NoBlock,
        Err(err) => return BlockUse::Unreadable(err),
    };
    match block_in(&bytes) {
        BlockState::Missing => BlockUse::NoBlock,
        BlockState::Incomplete => BlockUse::Unclear("is incomplete"),
        BlockState::Present(body) if is_login_loader(&body) => BlockUse::Elsewhere,
        BlockState::Present(body) => match unedited_entry(shell, &body, home) {
            None => BlockUse::Unclear("was edited"),
            Some(entry) if leads_into(&entry, tree) => BlockUse::Loads,
            Some(_) => BlockUse::Elsewhere,
        },
    }
}

/// The file through which Fish loads `tree` without a `config.fish` block: the
/// old `conf.d` loader, which names the tree itself, or a `fish_prompt` link.
fn fish_autoload(config_home: &Path, tree: &Path) -> Option<PathBuf> {
    let loader = super::setup_fish::old_loader(config_home);
    if loader.symlink_metadata().is_ok() {
        return Some(loader);
    }
    let prompt = config_home.join("fish/functions/fish_prompt.fish");
    leads_into(&prompt, tree).then_some(prompt)
}

/// Whether `path` lies in `tree`, as written or once symlinks are resolved.
fn leads_into(path: &Path, tree: &Path) -> bool {
    path.starts_with(tree)
        || matches!(
            (fs::canonicalize(path), fs::canonicalize(tree)),
            (Ok(real), Ok(real_tree)) if real.starts_with(&real_tree)
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftover_trees_lists_only_existing_old_directories_outside_the_data_root() {
        let dir = tempfile::tempdir().unwrap();
        let config_home = dir.path().join("config");
        let data_root = dir.path().join("data/gpy");
        fs::create_dir_all(config_home.join("fish/gpy")).unwrap();
        fs::create_dir_all(config_home.join("gpy/bash")).unwrap();
        let env = Environment {
            home: Some(dir.path().to_path_buf()),
            xdg_config_home: Some(config_home.clone()),
            ..Environment::default()
        };
        let unused = |relative: &str| Leftover {
            dir: config_home.join(relative),
            kept: None,
        };
        assert_eq!(
            leftover_trees(&env, &config_home, &data_root, Shell::Fish),
            [unused("fish/gpy"), unused("gpy/bash")]
        );
        // A data root that is the old config directory owns those trees.
        assert_eq!(
            leftover_trees(&env, &config_home, &config_home.join("gpy"), Shell::Fish),
            [unused("fish/gpy")]
        );
    }
}
