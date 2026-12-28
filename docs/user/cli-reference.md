# GPY Command-Line Interface Reference

`gpy` manages the GPY prompt for Bash, Fish and Zsh: setup, the background agent, themes, palettes, segments, plugins and configuration. Add `--help` to any command for its flags.

A second binary, `gpy-agent`, is the agent itself. Its own commands are under [The `gpy-agent` binary](#the-gpy-agent-binary).

## Quick Reference

```bash
# Install
gpy setup [--shell <shell>]  # Wire GPY into Fish, Zsh or Bash
gpy setup --check             # Check the shell files and install path; change nothing
gpy setup --redetect-icons   # Re-run Nerd Font detection for ui.show_icons
gpy uninstall [--yes] [--purge-config]  # Remove GPY's integration, rc blocks, cache and binaries

# Agent lifecycle
gpy start                    # Start the background agent
gpy stop                     # Stop the background agent
gpy restart                  # Restart the agent
gpy status                   # Show agent status

# Theme management
gpy theme list               # List available themes
gpy theme use <name>         # Switch to a theme
gpy theme show               # Show current theme
gpy theme new <name> [--from <base>] [--full]  # Create a theme that extends <base> (default: default)
gpy theme save [name] [--full]  # Save the active theme as a theme file that extends it
gpy theme validate [name-or-path]  # Validate active theme, name, or file path
gpy theme diff <name>        # Compare your copy of a builtin theme with the builtin
gpy theme reset <name>       # Move your copy of a builtin theme to .bak
gpy theme migrate <name>     # Rewrite keys removed by breaking changes (backs up first)
gpy theme rebase <name> [--onto <base>] [--write] [--unset-missing]  # Turn a modified full copy into an overlay
gpy theme import <file>      # Import a starship.toml as a palette and theme

# Palette management
gpy palette list                 # List available palettes
gpy palette use <name>           # Switch to a palette
gpy palette show                 # Show current palette
gpy palette validate [name-or-path]  # Validate active palette, name, or file path
gpy palette import <file>        # Import a base16/base24 scheme as a palette

# Plugin management
gpy plugin list                              # List discovered plugins
gpy plugin new <id> [--segment <segment>]    # Create plugin scaffold
gpy plugin install <dir> [--force]           # Copy a plugin into your plugins directory
gpy plugin remove <id>                       # Back up a user plugin and disable its segments
gpy plugin validate <id-or-path>             # Validate plugin files and manifest

# Segment management
gpy enable <segment>         # Enable a segment
gpy disable <segment>        # Disable a segment
gpy segments                 # List all segments

# Configuration
gpy config show [section]    # Show configuration (sections: agent, git, language, ui, plugin)
gpy config list [filter]     # List config keys, optionally by prefix
gpy config get <key>         # Get a config value
gpy config set <key> <value> # Set a config value
gpy config open              # Open the config file in your editor

# Diagnostics
gpy doctor                   # Run health checks
gpy debug paths              # Show every path GPY resolves
gpy debug prompt             # Time the agent's replies for this directory
gpy completions <shell>      # Generate shell completions
```

## Commands

Unless a command says otherwise, it exits `0` on success, `1` on failure (one line starting with `Error:` on stderr) and `2` on a usage error. See [Exit Codes](#exit-codes).

Checks mark each result with a colored ✓, ✗ or !. They print `ok:`, `FAIL:` or `warn:` instead when output is not a terminal, `NO_COLOR` is set, `TERM=dumb`, or `ui.show_icons = false`. Other commands print plain text.

### Shell Setup

Installs GPY's scripts for one shell and wires them into your rc file. Homebrew and source builds need this step; the curl installer does it for you. It is safe to run again.

```bash
gpy setup                # your login shell
gpy setup --shell zsh    # a specific shell
```

```bash
gpy setup [--shell fish|zsh|bash] [--from <dir>] [--non-interactive]
gpy setup --check [--shell fish|zsh|bash] [--from <dir>]
gpy setup --redetect-icons [--non-interactive]
```

| Flag | Effect |
|---|---|
| `--shell <shell>` | `fish`, `zsh` or `bash`. Defaults to `GPY_SHELL`, then `$SHELL`. |
| `--from <dir>` | Directory holding the `fish/`, `zsh/` and `bash/` trees. Symlinks are followed (Nix, stow). |
| `--non-interactive` | Take the detected icon setting without asking. |
| `--check` | Check what setup needs and write nothing. |
| `--redetect-icons` | Run only the icon step and overwrite `ui.show_icons`. Cannot be combined with `--shell`, `--from` or `--check`. |

The scripts and bundled plugins go to the data root, `$XDG_DATA_HOME/gpy` (default `~/.local/share/gpy`). Your config, themes and plugins stay in `~/.config/gpy`. [`gpy setup`](../INSTALL.md#gpy-setup) in the installation guide lists every step.

Without `--from`, setup looks for the trees in `GPY_SHARE_DIR`, then the `share/gpy` beside the binary, then the source checkout it was built in, then the data root.

**Icons.** On a first install, setup detects whether a Nerd Font is installed, shows a sample prompt line and asks whether the icons render. Detection only sets the default answer. An existing config is left alone. After installing or removing a Nerd Font, run `gpy setup --redetect-icons`; it changes `ui.show_icons` and keeps the rest of the file. [`GPY_NERD_FONT`](environment-variables.md#setup) answers the question without a prompt.

**Existing GPY blocks.** The Bash block loads GPY only in interactive shells. Setup prints `Updated the GPY block in <file>` when it does one of these:

- brings an unedited Bash block or login loader up to the current text
- repoints an unedited block, in any shell, that sources a missing tree or another tree `gpy setup` installed (your home directory moved, or `XDG_DATA_HOME` changed)

A block you edited, or one that sources another existing tree such as a checkout, is left as it is, and setup says so. If the file such a block sources is missing, setup warns on stderr: delete the block and run `gpy setup` again.

**Exit code `5`.** The files are installed, but the rc file has a GPY start marker without its end, so the shell does not load GPY. Setup leaves that block alone, warns on stderr and finishes every other step. Delete the lines from `# >>> gpy-init >>>` that GPY added, then run `gpy setup` again. `gpy doctor` fails on such a block. The installers report exit `5` as a warning and finish the install.

**Unedited theme copies.** A theme file in `~/.config/gpy/themes/` named after a builtin theme replaces that builtin. If the file is byte-identical to a builtin released up to 0.7.1, setup moves it to `<name>.toml.bak` and reports it, so the current builtin applies. An edited copy or a symlink is kept and listed. Set `ui.retire_unmodified_themes` to `false` to keep every copy.

**Old directories.** With `--shell fish`, setup retires `~/.config/fish/conf.d/gpy_init.fish`: GPY's own link is removed, and any other file moves to `gpy_init.fish.backup.<stamp>`.

For any shell, setup ends by listing old trees still on disk (`~/.config/fish/gpy`, `~/.config/gpy/{bash,zsh,bundled-plugins}`). It prints one `rm -rf '<dir>'` line for each tree that nothing loads; run them after restarting your shells.

A tree to keep is listed separately with the reason and the next step. Either another shell still loads it (run `gpy setup --shell <shell>`), or a GPY block was edited, is incomplete or could not be read (review that file). Setup reads those files as text and changes only the chosen shell's.

**What `--check` tests.** It prints `ok: <shell> files in <source> can be installed to <dir>` and exits `0`, or prints the error setup would give and exits `1`. The installers run it before replacing any binary. It checks that:

- the source holds the files the shell needs: `fish/conf.d/gpy_init.fish`, `fish/functions/fish_prompt.fish` and `fish/completions/gpy-dynamic.fish` for Fish, `zsh/gpy.zsh` for Zsh, `bash/gpy.bash` for Bash
- the install path is safe to source from an rc file
- the shell's install directory, and Fish's completions directory, are not, do not contain and are not inside the source
- `plugins/` in the data root is not a symlink, and no directory setup replaces is a file

### Uninstall

Removes what `gpy setup` and the installers created, after asking `Uninstall GPY? [y/N]`. Your configuration is kept.

```bash
gpy uninstall
```

```bash
gpy uninstall [--yes] [--purge-config]
```

| Flag | Effect |
|---|---|
| `-y`, `--yes` | Remove without asking. Required when there is no terminal to answer. |
| `--purge-config` | Also delete `~/.config/gpy`. |

It removes the shell scripts and completions, the GPY block in your rc files (restored byte for byte), the Fish prompt link (your previous prompt is restored), the cache and runtime files, the running agent, and the old trees `~/.config/fish/gpy` and `~/.config/gpy/{bash,zsh,bundled-plugins}`.

The binaries are deleted only when this `gpy` lives in `~/.local/bin`, where the installers put it. Otherwise remove them with the tool that installed them, such as `brew uninstall gpy`.

Any `~/.config/fish/conf.d/gpy_init.fish.backup.<stamp>` that setup moved aside stays, and is named on a `Left in place:` line. Fish does not load these files; delete them by hand.

Exits `1` when you decline, when there is no terminal and no `--yes`, when the agent cannot be stopped (nothing is removed in these three cases), or when a path or rc file could not be handled. See [Uninstallation](../INSTALL.md#uninstallation).

### Agent Lifecycle

The agent runs in the background, detects git status and languages, and sends live prompt updates.

#### `gpy start`

Start the agent. The command returns once the agent answers.

```bash
gpy start
```

```
Started agent (pid 4321).
```

Starting twice is safe. When an agent is already there:

| Running agent | What `start` does |
|---|---|
| Same version | Prints `Agent already running.` |
| Older version, or a different protocol (even a newer one) | Replaces it: `Replaced agent <old> with <new> (pid N).` |
| Newer version, same protocol | Leaves it: `Agent <running> already running; it is newer than this gpy-agent (<this>) and was left in place.` |
| Too busy to answer (closes connections without a reply) | Leaves it: `Agent at <socket> is too busy to answer; leaving it running.` on stderr |
| Accepts connections but never answers | Replaces it, with a line on stderr saying so |

**Exit Codes:** `0` an agent is running afterwards, `1` error, `2` usage error, `6` the agent is disabled.

The agent is disabled by `agent.enabled = false` or by `GPY_AGENT_ENABLED`, which overrides the config key either way. `start` then prints `Agent disabled in config (agent.enabled = false); not started.` or `Agent disabled by GPY_AGENT_ENABLED; not started.` on stderr and opens no socket. `agent.enabled = false` works even when other keys in `config.toml` are invalid.

`start` exits `1` in these cases:

- The new agent exits, or does not answer within 5 seconds. If it failed before opening its socket, the `Error:` line carries the agent's own reason, such as a cache directory it could not create.
- `start` cannot tell whether an agent owns the socket, for example because of a permission error. It leaves the socket alone and reports `could not verify whether the GPY agent … is running`.
- The socket's directory is not a real directory you own. A symlink or another user's directory is refused, so a socket directly in `/tmp` does not work.
- You chose the socket path and its directory is writable by your group or others. Run `chmod 700` on it or pick a private directory. GPY's default runtime directory is set to `0700` and used.

The agent runs in `/` and closes the descriptors it was started with, so it never keeps a directory, volume, lock or pipe of the starting shell busy. A relative `--socket` (a `gpy-agent start` flag) resolves against the directory you started it from. [`GPY_AGENT_SOCKET_PATH`](environment-variables.md#gpy_agent_socket_path), `GPY_CONFIG_PATH` and `GPY_DEBUG_LOG` [must be absolute](environment-variables.md#absolute-paths-only).

#### `gpy stop`

Stop the agent.

```bash
gpy stop
```

```
Stopped agent (pid 4321).
```

An agent that reports no PID prints `Stopped agent.`. With no agent running, `stop` prints `Agent not running.` and still exits `0`.

**Exit Codes:** `0` the agent it found has stopped, or none was running; `1` that agent did not stop; `2` usage error. `stop` never exits `6`: a disabled agent that is still running can be stopped.

On exit `1`, one `Error:` line on stderr names the socket, and gives `kill <pid>` when the agent reported its PID.

An agent that another shell starts meanwhile is left running. A socket file that nothing listens on is removed with `Agent not running; removed stale socket <path>.`. If another `start` is in progress on that socket (`<socket>.lock` is held), `stop` waits for it and leaves the new socket alone.

#### `gpy restart`

Stop the agent, then start it.

```bash
gpy restart
```

```
Stopped agent (pid 4321).
Started agent (pid 4388).
```

The first line is `Agent not running.` when nothing ran. A failed stop is a warning on stderr and does not end the restart, because `start` replaces an agent that does not answer.

**Exit Codes:** as [`gpy start`](#gpy-start).

#### `gpy status`

Show whether the agent is running. Scripts can test the exit code and read values with `awk -F': '`.

```bash
gpy status
```

```
state: running
pid: 41235
version: 0.9.0
protocol: 2
socket: /run/user/1000/gpy/gpy.sock
config: /home/user/.config/gpy/config.toml
watched_repos: 1
registered_clients: 1
cache_entries: 2
```

The lines are always lowercase `key: value`, on stdout, in this order. `state` always agrees with the exit code:

| Situation | `state` | Exit |
|---|---|---|
| The agent answered | `running` | `0` |
| The agent dropped the connection unanswered because it is overloaded | `busy` | `0` |
| No socket file, or nothing listens on it | `not-running` | `3` |
| The socket accepts but no valid reply arrives, or the status could not be determined | `not-answering` | `4` |

`config` is the active config file, or `none (built-in defaults)`. `pid`, `version`, `protocol`, `watched_repos`, `registered_clients` and `cache_entries` appear only for a `running` agent, and `pid` only if the agent reported it.

A last `error` line gives the reason when the state is `not-answering` or `busy`, or when it is `not-running` because a socket file refused the connection. A protocol mismatch adds one warning on stderr.

`status` never exits `1`. When it cannot resolve the socket path or run `gpy-agent`, it prints one `Error:` line, no `key: value` lines, and exits `4`. A usage error exits `2`.

### Theme Management

Your themes are the files in `~/.config/gpy/themes/`. A theme that `extends` another one is an overlay: it holds only your changes and gets everything else from its base.

#### `gpy theme list`

List all themes. The [gallery](gallery.md) shows what each built-in one looks like.

```bash
gpy theme list
```

```
Available Themes:
=================

   default * [builtin]
   mine [user, extends builtin starship]
   starship [builtin]
   text [builtin]
```

`*` marks the active theme. The brackets show where a theme comes from: `[builtin]`, `[user]` or `[plugin:<id>]`. An overlay also shows its base.

#### `gpy theme use <name>`

Switch to a theme. `<name>` has no `.toml` extension.

```bash
gpy theme use text
```

```
Switched to 'text' theme
```

| Flag | Effect |
|---|---|
| `--force` | Also apply every setting the theme recommends, overwriting your current values. |

A theme can recommend settings in `[ui.recommended]`: segment order, directory display, language detection and palette. `--force` writes them to `config.toml` and prints each change as `old → new`, for example `ui.palette: nord → starship`. It never changes `ui.show_icons`. Without it, your layout stays as it is and a `Re-run with --force to apply recommended ...` hint lists what would change.

GPY first checks that the theme's segment templates render with the active palette. If one does not (unknown color, unbalanced syntax), the command exits `1` and leaves `config.toml` unchanged.

A running agent reloads the config at once. If it could not, one warning follows, and the config is already saved:

```
! Agent not reloaded: <reason>
```

If the agent refused the new config, the warning reads `Agent rejected the new config and kept its previous one: <reason>`. Every command that edits `config.toml` (`theme use`, `palette use`, `enable`, `disable`, `config set`) ends this way: silent when the reload worked or no agent is running, one warning otherwise.

#### `gpy theme import <file>`

Convert a `starship.toml` into a GPY palette and theme of the same name. See [Migrating from Starship](migrating-from-starship.md).

```bash
gpy theme import ~/.config/starship.toml --name my-prompt --apply-layout
```

| Flag | Effect |
|---|---|
| `--name <name>` | Name of the palette and theme. Defaults to the file name without its extension. |
| `--apply-layout` | Also write the derived `enabled_segments` to your config. A source without a `format` gives an order only when it disables a module GPY draws by default. |
| `--stdout` | Print both files and write nothing. Cannot be combined with `--apply-layout`. |
| `--force` | Overwrite files of the same name, or shadow a builtin or plugin theme or palette. |

Without `--force`, both cases are refused, including a name that differs from a builtin or plugin one only in case.

#### `gpy theme show`

Print the name of the active theme.

```bash
gpy theme show
```

```
default
```

#### `gpy theme new <name> [--from <base>] [--full]`

Create a theme that extends an existing one. Add only the keys you want to change; the rest, including later updates, comes from the base.

```bash
gpy theme new mytheme --from starship
```

```
Created new theme: /home/user/.config/gpy/themes/mytheme.toml
Extends: starship (builtin)
Edit: /home/user/.config/gpy/themes/mytheme.toml
Activate with: gpy theme use mytheme
```

The new `~/.config/gpy/themes/mytheme.toml`:

```toml
extends = "starship"
```

| Flag | Effect |
|---|---|
| `--from <base>` | The builtin, user or plugin theme to extend (default: `default`). |
| `--full` | Write a full, independent copy of the base. It no longer receives changes to the base. |

Without `--from`, a `default.toml` of your own is used if you have one. A `--full` copy of a full theme is its file verbatim, with comments; a `--full` copy of an overlay is the merged result.

The new file is loaded before it is written. If it would not load (an unknown base, an `extends` cycle), nothing is written. When the base is a plugin theme, the output names the plugin; removing or disabling that plugin leaves your theme unable to load.

Names may use only ASCII letters, digits and `.` `_` `+` `@` `-`, and may not start with `.`. The same rule applies to `gpy theme save`, `gpy theme import --name` and `gpy palette import --name`.

A new name may not differ only in case from a builtin or plugin theme or palette (`Default`, `Nord`), because on a case-insensitive filesystem, such as the macOS default, that file would replace it. `theme new` and `theme save` always refuse such a theme name; the two importers accept it with `--force`. The exact name is allowed, for example `gpy theme new starship --from starship` to customize a builtin under its own name.

#### `gpy theme save [name] [--full] [--yes]`

Save the active theme as a file of yours that extends it.

```bash
# Customize the active builtin under its own name
gpy theme save

# Extend the active theme under a new name
gpy theme save mytheme
```

```
Saved theme: /home/user/.config/gpy/themes/mytheme.toml
Extends: starship (builtin)
Edit: /home/user/.config/gpy/themes/mytheme.toml
Activate with: gpy theme use mytheme
```

| Flag | Effect |
|---|---|
| `--full` | Write a full, independent copy of the active theme, as in `gpy theme new --full`. |
| `-y`, `--yes` | Skip the confirmation question. |

With a new `<name>`, the file is created without asking. If a theme file of that name exists, you are asked first and the old file is kept as `.bak`.

Without `<name>`, or with the active theme's own name, the result depends on the active theme:

- A builtin or plugin theme gets an overlay of the same name after a `[y/N]` question, for example `starship.toml` with `extends = "starship"`. It still receives updates to the original.
- A theme that already is your file is left alone, with or without `--full`, and the command says so. Edit it directly or save it under another name.

The new file is loaded before anything is written. If it would not load, nothing is written; for example, `gpy theme save starship` fails while the active theme extends `starship`, because that would be an `extends` cycle. The output names any plugin the file depends on.

Any answer other than `y` or `yes` exits `1` with `theme save cancelled; nothing was written`. If input ends without an answer (`</dev/null`), it exits `1` with `theme save needs confirmation to write <path>; pass --yes`. Piped answers (`echo y | gpy theme save`) work.

#### `gpy theme validate [name-or-path]`

Check a theme and say how to fix what is wrong. Without an argument it checks the active theme.

```bash
gpy theme validate                                      # active theme
gpy theme validate default                              # by name
gpy theme validate ~/.config/gpy/themes/mytheme.toml    # by file
```

```
✓ Theme: 'default' is valid
   Source: active config theme
```

A theme that fails exits `1`:

```
✗ Theme: Invalid
   Reason: Configuration error: Invalid color 'not-a-color' for field ui.root_prompt_color in theme /home/user/.config/gpy/themes/mytheme.toml
   Remediation:
      · Use named colors, ANSI 0-255, or #RRGGBB values.
```

It checks the theme's fields, its icons and the `format` templates of `git`, `language`, `directory`, `duration`, `character`, `clock` and `status`. Every color in a template must be a valid color or a role of the active palette. A theme file in a plugin's `themes/` directory may extend only a builtin theme.

A theme with warnings is still valid. `gpy doctor` prints the same warnings. They cover:

- keys that have no effect (`unknown key ... (ignored)`)
- `[segments.<id>]` sections that no built-in, bundled or installed plugin segment owns
- `[segments.language]` color keys that are not `<lang>_bg_color` or `<lang>_text_color`
- an enabled `directory`, `duration`, `git` or `language` segment with no `format`, which renders nothing
- control characters in a git icon override
- a segment color key (such as `segments.directory.bg_color`) naming a color the active palette lacks; `gpy theme use` and `gpy config set ui.theme` print this one too
- `unset` in a file without `extends`, where it does nothing, and an `unset` path the base theme lacks, which is ignored

#### `gpy theme diff <name>`

Show how your copy of a builtin theme differs from the builtin in this version of GPY. It also works on any of your overlays.

```bash
gpy theme diff starship
```

A file at `~/.config/gpy/themes/<name>.toml` replaces the builtin theme of the same name. If it is a full copy, it no longer receives changes to the builtin and can break after an upgrade.

For a full copy the output is a unified diff: `-` lines exist only in the builtin, `+` lines only in your copy. Line endings and a missing final newline count as differences. For an overlay, the output lists the keys whose effective value it changes.

The command exits `0` for any builtin or overlay, and says so when there is no copy to compare or the two are identical. Any other name is an error.

#### `gpy theme reset <name>`

Move your copy of a builtin theme, or one of your overlays, aside so that the theme below it applies again.

```bash
gpy theme reset starship
```

```
Moved /home/user/.config/gpy/themes/starship.toml to /home/user/.config/gpy/themes/starship.toml.bak
The builtin theme 'starship' is in use again.
```

An existing backup is never overwritten; later resets use `.bak.1`, `.bak.2` and so on. If the active theme uses the file, the running agent reloads.

`reset` fails when there is no file to move. It also fails, and leaves the file in place, when the active theme would no longer load without it; switch to another theme first.

#### `gpy theme migrate <name>`

Fix a theme file that no longer loads because GPY removed or moved some of its keys. Your other changes and comments are kept.

```bash
gpy theme migrate starship
```

`<name>` is any file in `~/.config/gpy/themes/`: an overlay, a full copy or a theme of your own. These keys are rewritten:

| Old key | Rewrite |
|---|---|
| `format`, `user_format` in `[segments.username]`; `format` in `[segments.hostname]` | Removed. |
| `show_always` in `[segments.username]` | Moved to `[plugin.username]` in `config.toml`. |
| `show_always`, `trim_at` in `[segments.hostname]` | Moved to `[plugin.hostname]` in `config.toml`. |

A value already set in `config.toml` is kept. `icon` in `[segments.hostname]` is a current key and is left alone.

The theme file, and `config.toml` if it changes, are first copied to `.bak` (`.bak.1` and so on when a backup exists). Every rewrite is printed, and the result is checked like `gpy theme validate`. If the theme still does not load, the command says why, exits `1` and leaves the backup in place.

Running it twice is safe: a theme with nothing to rewrite prints `Nothing to migrate` and exits `0`.

#### `gpy theme rebase <name> [--onto <base>] [--write] [--unset-missing]`

Turn a modified full copy of a theme into an overlay that holds only the keys you changed, so it receives later fixes to everything else. Without `--write` it only shows the result.

```bash
gpy theme rebase starship           # show the overlay and what it inherits
gpy theme rebase starship --write   # replace the copy, keeping starship.toml.bak
gpy theme rebase mine --onto default --write
```

```
Rebasing /home/user/.config/gpy/themes/starship.toml onto starship (builtin)
   Kept, as different from the base: segments.clock.time_format
   Dropped as equal to the base: 212 keys

extends = "starship"

[segments.clock]
time_format = "24"

Nothing written. Run `gpy theme rebase starship --write` to replace /home/user/.config/gpy/themes/starship.toml (a copy is kept as .bak).
```

| Flag | Effect |
|---|---|
| `--onto <base>` | Theme to extend. Defaults to the plugin or builtin theme of the same name. |
| `--write` | Replace the file, after copying it to `.bak` (`.bak.1` and so on when a backup exists). |
| `--unset-missing` | Unset the keys your copy lacks. By default they are inherited. |

`--onto` is required for a copy with no plugin or builtin theme of the same name; the error names the closest builtin.

Effective values are compared, so spelling a key differently does not count as a change. A key is dropped when it equals the base, and kept with your spelling and comments otherwise. A value that is only the default its segment applies anyway (for example `show_seconds = false`) counts as unset. Keys GPY ignores are dropped and listed.

Keys the base has but your copy lacks are inherited and listed, at the highest level that is missing: a whole `[segments.hostname]` table, or `segments.clock.open`. GPY cannot tell a key added to the base later from one you deleted. If you deleted them on purpose, `--unset-missing` writes one `unset` entry for each.

Before printing, the command checks that the overlay gives the same theme as your copy, apart from the inherited keys. If it does not, the command fails and writes nothing. `--write` replaces the file in one step, so a failed write leaves your copy in place. A running agent picks up the change.

A copy that does not load is refused: run `gpy theme migrate <name>` first. A file that already has `extends` is refused too.

### Palette Management

A palette sets the named colors a theme uses. Your palettes are the files in `~/.config/gpy/palettes/`.

#### `gpy palette list`

List all palettes. The [gallery](gallery.md) shows what each built-in one looks like.

```bash
gpy palette list
```

```
Available Palettes:
===================

   catppuccin-frappe [builtin]
   catppuccin-latte [builtin]
   catppuccin-macchiato * [builtin]
   catppuccin-mocha [builtin]
   default [builtin]
   gruvbox-dark-medium [builtin]
   nord [builtin]
   starship [builtin]
```

`*` marks the active palette. The brackets show where it comes from: `[builtin]`, `[user]` or `[plugin:<id>]`.

#### `gpy palette use <name>`

Switch to a palette. `<name>` has no `.toml` extension. Only the colors change; the theme's segments and layout stay.

```bash
gpy palette use nord
```

```
Switched to 'nord' palette
```

A running agent reloads at once (see [`gpy theme use`](#gpy-theme-use-name) for the warning when it cannot). If a `format` or a color key of the active theme names a color the palette lacks, the command warns once for each segment it cannot draw, and still switches.

#### `gpy palette show`

Print the name of the active palette.

```bash
gpy palette show
```

```
default
```

#### `gpy palette validate [name-or-path]`

Check a palette and say how to fix what is wrong. Without an argument it checks the active palette.

```bash
gpy palette validate                                    # active palette
gpy palette validate nord                               # by name
gpy palette validate ~/.config/gpy/palettes/mine.toml   # by file
```

```
✓ Palette: 'nord' is valid
   Source: named palette
```

A palette that fails exits `1`:

```
✗ Palette: Invalid
   Reason: Configuration error: No palette named 'no-such-palette' found (checked user path and builtins)
   Remediation:
      · Confirm the palette is in ~/.config/gpy/palettes or is a known builtin.
```

#### `gpy palette import <file>`

Import a base16 or base24 scheme (YAML) as a palette, written to `~/.config/gpy/palettes/<name>.toml`.

```bash
gpy palette import ~/Downloads/gruvbox-dark-hard.yaml --name gruvbox-hard
```

```
Imported palette 'gruvbox-hard' → /home/user/.config/gpy/palettes/gruvbox-hard.toml
```

| Flag | Effect |
|---|---|
| `--name <name>` | Palette name. Defaults to a name derived from the scheme. |
| `--force` | Overwrite a palette of the same name, or shadow a builtin or plugin palette. |

Without `--force`, the import fails if the file exists or the name belongs to a builtin or plugin palette, ignoring case.

The default name is the scheme's `slug`, else its `name` or `scheme` field, else `imported`. It is lowercased, accented Latin letters become ASCII (`Rosé Pine` becomes `rose-pine`), and every other run of characters outside ASCII letters and digits becomes one `-`. If nothing is left, pass `--name`. An unsafe `--name`, such as one with a path separator, is an error.

Both scheme layouts work: the nested one (`system:`, `name:`, `variant:` and a `palette:` block of `baseNN: "hex"` entries) and the flat one (`scheme:` or `name:` plus top-level `baseNN:` keys). Base16 uses `base00` to `base0F`; base24 adds `base10` to `base17`.

### Segment Management

The prompt shows the segments listed in `ui.enabled_segments`, in that order.

#### `gpy enable <segment>`

Add a segment to the prompt.

```bash
gpy enable clock
```

```
Enabled clock segment
```

A built-in segment goes back to its default position: before the next built-in that is listed, else at the end. A plugin segment is added at the end.

**Valid Segments:**
- `git` - Git repository status
- `lang` / `language` - Programming language detection
- `clock` - Current time
- `duration` - Command execution time
- `directory` - Current working directory
- `status` - Whether the previous command succeeded (✔/✖)
- `username` - Current user name; a bundled script plugin
- `hostname` - Machine hostname; a bundled script plugin

Segments of your own plugins work too.

The theme colors `status` with `segments.status.ok_*` and `fail_*`, and lays it out with `segments.status.format`.

`username` appears only as root, under sudo or over SSH. Set `plugin.username.show_always` to `true` to show it always. As root it uses the theme's `root_bg_color`, `root_text_color` and `root_icon` (like Starship's `style_root`); otherwise it uses `bg_color` and `text_color`.

`hostname` appears only over SSH. Set `plugin.hostname.show_always` to `true` to show it always. The name is cut at `plugin.hostname.trim_at`. `ssh_icon` in `[segments.hostname]` (Starship's `ssh_symbol`) shows only in SSH sessions.

#### `gpy disable <segment>`

Remove a segment from the prompt. Its other settings are kept.

```bash
gpy disable clock
```

```
Disabled clock segment
```

#### `gpy segments`

List all segments and whether the prompt shows them.

```bash
gpy segments
```

```
Prompt segments:
================

   SEGMENT    ENABLED  ORIGIN              DEFAULT
   clock      yes      builtin             on
   duration   yes      builtin             on
   language   yes      builtin             on
   directory  yes      builtin             on
   git        yes      builtin             on
   status     no       builtin
   hostname   no       hostname (builtin)
   username   no       username (builtin)
```

`ORIGIN` is `builtin`, or the id of the plugin that provides the segment, with `(builtin)` for a bundled plugin and `(user)` for one you installed. `DEFAULT` is `on` for segments a fresh config enables.

### Configuration Management

The [Configuration Reference](configuration-reference.md) gives each key's type, default and range.

#### `gpy config show [section]`

Print the configuration, defaults included, as valid TOML. The sections are `agent`, `git`, `language`, `ui` and `plugin` (`[plugin.<segment>]` overrides for script plugin segments). Any other name is a usage error (exit `2`) that lists the valid ones.

```bash
gpy config show        # everything
gpy config show git    # one section
```

```
# Git Configuration:
# ==================

[git]
ci_enabled = false
ci_hosts = []
icon_set = "unicode"
max_ahead_behind = 100
max_branch_length = 0
show_upstream = true
skip_paths = []
stash_enabled = true
timeout_seconds = 10
watch_worktree = true

[git.icons]
ahead = "↑"
behind = "↓"
ci_failed = "✗"
ci_passed = "✓"
ci_running = "●"
ci_warnings = "!"
conflicts = "✖"
detached = "➦"
in_progress = "↻"
staged = "✚"
stash = "≡"
unstaged = "✱"
untracked = "?"
```

#### `gpy config list [filter]`

List the configuration keys with their access and description. The filter is a plain prefix, so `git.icons` matches every `git.icons.*` key.

```bash
gpy config list              # every key
gpy config list git.icons    # only the git icons
```

```text
Available configuration keys:
=============================

   KEY                    ACCESS      DESCRIPTION
   git.icons.ahead        read-write  Ahead indicator
   git.icons.behind       read-write  Behind indicator
   ...

Total: 13 keys
```

After the core keys come one row for all `language.icons.<lang>` entries (for example `language.icons.rust`) and the `plugin.<segment>.<key>` overrides of installed script plugins: `ttl_secs`, `timeout_ms` and each setting the plugin declares, with its type, limits and default.

A filter that matches nothing prints a notice and exits `0`.

#### `gpy config get <key>`

Print one value. Keys use dots.

```bash
gpy config get git.show_upstream
```

```
true
```

#### `gpy config set <key> <value>`

Change one value. A running agent reloads at once.

```bash
gpy config set git.show_upstream false
gpy config set ui.directory.display truncated
```

```
Set git.show_upstream = false
```

Booleans accept `true`, `false`, `1`, `0`, `yes`, `no`, `on` and `off`. An invalid key or value leaves the file unchanged.

The list-valued keys `git.skip_paths`, `git.ci_hosts`, `language.enabled_languages` and `ui.enabled_segments` can be read (space-separated) but not set. Change `ui.enabled_segments` with `gpy enable` and `gpy disable`, and the others in `config.toml` with `gpy config open`.

`ui.directory.max_length` applies after `ui.directory.display`, so it can shorten the path in any display mode.

#### `gpy config open`

Open the config file in your editor.

```bash
gpy config open
```

It uses `$VISUAL`, then `$EDITOR`, then the platform's opener: `open -t` on macOS, `xdg-open` on Linux (on WSL, `wslview` if installed), `start` on Windows. If the opener cannot be found, the command fails with `no editor found: set $VISUAL or $EDITOR (config file: <path>)`.

The file is [`GPY_CONFIG_PATH`](environment-variables.md#locations) when set, else `gpy/config.toml` under `XDG_CONFIG_HOME` or `~/.config`. If it does not exist, GPY creates it with a few comment lines, without writing out the defaults, and prints `Created config: <path>`.

The command waits for `$VISUAL` or `$EDITOR` to exit. The platform opener returns at once, so GPY then prints `Opened <path> in the default editor (<program>)`.

### Diagnostics

#### `gpy doctor`

Check the installation and say how to fix what is wrong.

```bash
gpy doctor
```

```
GPY Doctor - System Health Report
=================================

[Agent]
   ✓ Process: Running

[Configuration]
   ! Config file: Valid
      Path: ~/.config/gpy/config.toml
      ! 2 unknown keys ignored
         · git.enabled
         · language.enabled
   ✓ Theme: 'default' is active
   ...

Summary:
! No check failed; 1 warning.
   ! Config file: 2 unknown keys ignored
      · git.enabled
      · language.enabled
      → gpy config open
```

| Flag | Effect |
|---|---|
| `--verbose` | List every `GPY_*` variable, including those at their default, and print the full diagnostic and recovery steps for each broken theme override. |

**Exit Codes:** `0` no check failed, `1` a check failed, `2` usage error.

Only these fail the run:

- the agent holds its socket but never answers (`✗ Not answering on <socket>`; run `gpy restart`), or the socket path cannot be resolved
- the config file, active theme, active palette or a segment template is invalid
- `ui.enabled_segments` names an unknown segment
- a plugin does not load
- `gpy-agent` cannot be run
- a shell's rc file holds an incomplete GPY block, or sources a file that does not exist

Everything else is a warning and leaves the exit code at `0`: outdated shell scripts, unknown config keys, a broken theme override that is not active, plugin performance findings. The summary counts the warnings, lists each once and shows the command that clears it where there is one. `✓ All checks passed.` means there were none.

**Agent.** With no agent running, the check reads `! Not running` with a hint to run `gpy start` or just use your prompt. A socket file nothing listens on reads the same, and an overloaded agent reads `! Running but too busy to answer`. All three are warnings. When the agent answers, its version and one git query are checked too.

If you turned the agent off, the check reads `Disabled via config (agent.enabled = false)` or `Disabled via GPY_AGENT_ENABLED` and the agent is not contacted. The variable overrides the config key either way.

**Theme overrides.** Each theme file of yours that replaces a builtin gets one line, `overlay` or `full copy`. A broken one shows its cause and the command that fixes it.

**Variables.** `GPY_*` variables that are set are listed with their effective value, the agent's under "Agent tuning" and the prompt's under "Prompt environment". An ignored value is a warning. Variables at their default are only counted.

**Plugin performance.** Each enabled script plugin segment runs once, as the prompt would run it: in a clean environment, in the plugin's directory (or the current one when it declares `pwd`), and killed after `timeout_ms`. Doctor reports the time it took, what it would show and why it would be hidden. A segment that prints nothing is not a warning, because empty output hides a segment by design.

On a terminal, section headings are bold, fix commands are bold cyan and default values are dim. `NO_COLOR` or `TERM=dumb` turns this off.

#### `gpy debug paths [--format json|kv]`

Print every path GPY uses. Compare the output when a shell and the agent seem to disagree about where something is.

```bash
gpy debug paths --format kv
```

```
runtime_root=/run/user/1000/gpy
socket=/run/user/1000/gpy/gpy.sock
shell_registry_dir=/run/user/1000/gpy/shells
cache_root=/home/user/.cache/gpy
...
```

`--format json` (the default) prints one JSON object; `--format kv` prints `key=value` lines. The remaining keys are `instant_prompts_dir`, `config_path`, `config_candidates` and `theme_dir`. A path that cannot be resolved is `<unresolved>`.

`config_candidates` is a list. JSON prints it as an array (`[]` when empty); `kv` joins the entries with `|`:

```json
"config_candidates": ["/home/user/.config/gpy/config.toml"],
```

#### `gpy debug prompt`

Time the agent's replies for the current directory: a ping, a git status request and a language detection request.

```bash
gpy debug prompt
```

```
Ping (Baseline):      38.67µs
Git Status:           68.58µs
Language Detection:   2.14ms
--------------------------
Git + Language Total: 2.21ms
```

Other segments are not included. The command exits `1` when no agent is running; start one with `gpy start`.

### Plugin Commands

Plugins add script segments that run in Bash, Zsh and Fish. See [Plugin Framework](../dev/plugins.md#script-segments) for how to write one. Only `entry_type = "script"` loads; a manifest with `entry_type = "file"` (Fish segment files) is rejected.

#### `gpy plugin list [--verbose]`

List the plugins GPY found, with version, origin (`first-party`, `bundled` or `user`), state and segments. A plugin that did not load is listed under "Diagnostics" with the reason.

```bash
gpy plugin list
```

`--verbose` prints a block per plugin instead of the table, with its API version, entry type, root path and each script segment's scope, TTL and timeout.

#### `gpy plugin new <id> [--segment <segment>]`

Create a plugin skeleton in `~/.config/gpy/plugins/<id>/`.

```bash
gpy plugin new demo-tools --segment demo_status
```

```
✓ Plugin: demo-tools created
   Path: ~/.config/gpy/plugins/demo-tools
   Manifest: ~/.config/gpy/plugins/demo-tools/plugin.toml
   Segment manifest: ~/.config/gpy/plugins/demo-tools/segments/demo_status.toml
   Script: ~/.config/gpy/plugins/demo-tools/bin/demo_status.sh

Next steps:
   1. Edit the generated files
   2. Keep bin/demo_status.sh and its directories owned by you and not writable by group or others; GPY skips a script segment that fails this check (`gpy plugin validate` says why).
   3. Run `gpy plugin validate /home/user/.config/gpy/plugins/demo-tools`
   4. Run `gpy enable demo_status`
```

The segment manifest holds `inputs`, `env`, `ttl_secs` and `timeout_ms`. The script is a POSIX `sh` script that prints the segment text.

Without `--segment`, the plugin id is also the segment name. The command refuses an id another plugin uses, and a segment name that is reserved or that another plugin already provides. `a-b` and `a_b` count as the same name.

The reserved names are the built-in segments (`clock`, `duration`, `language`, `directory`, `git`, `status`), `lang` and `character`.

#### `gpy plugin install <dir> [--force]`

Copy the plugin in `<dir>` (the directory holding `plugin.toml`) into `~/.config/gpy/plugins/`.

```bash
gpy plugin install ./demo-tools
```

```
Installed plugin demo-tools 0.1.0 into /home/user/.config/gpy/plugins/demo-tools
Enable its segments: gpy enable demo_status
```

| Flag | Effect |
|---|---|
| `--force` | Replace your installed copy of the same plugin, shadow a bundled plugin, or take over a segment name from another plugin. |

No plugin code runs during an install. The source may hold only regular files and directories, and every file its manifests name must exist. The copy gets the permissions GPY requires: directories `0755`, files `0644`, or `0755` when the source file is executable by its owner. It is then loaded, and removed again if it does not load. A running agent reloads.

An install is refused when:

- the plugin provides a reserved segment name (listed under [`gpy plugin new`](#gpy-plugin-new-id---segment-segment)); `--force` does not help
- it would take a segment name from another plugin, unless you pass `--force`; the error names the plugins that would lose it
- `plugins/<id>` holds another plugin or has no valid `plugin.toml`, even with `--force`; move that directory away yourself
- another user plugin with a smaller id already provides one of its segment names

`version` and `min_gpy_version` in the manifest must be `MAJOR.MINOR.PATCH`, optionally followed by `-` or `+` and ASCII letters, digits, `.`, `+` and `-`. To load, `plugin.toml`, `segments/` and every `segments/<name>.toml` must be inside the plugin directory, owned by you or root, and not writable by group or others.

With `--force`, the old directory moves to `~/.config/gpy/plugins.bak/<id>.<timestamp>`, or to `~/.config/gpy/plugins/.bak/` when `plugins` is on another filesystem. Only the newest 3 backups of that plugin are kept. Older ones are deleted for good, and the command prints `Pruned N old backup(s) of <id>`. Other plugins' backups and unknown files are never touched, and a failed cleanup only warns.

On a case-insensitive volume, a `Foo` directory holding plugin `foo` counts as a copy of `foo`.

#### `gpy plugin remove <id>`

Remove a plugin you installed, and disable its segments.

```bash
gpy plugin remove demo-tools
```

The files move to `~/.config/gpy/plugins.bak/<id>.<timestamp>` (`plugins/.bak/` when `plugins` is on another filesystem). As with `gpy plugin install --force`, only the newest 3 backups are kept. A segment that another plugin also provides stays enabled. Plugins that ship with GPY are refused; use `gpy disable` on their segments.

#### `gpy plugin validate <id-or-path>`

Check a plugin's manifests, files and scripts. Pass a plugin id, a plugin directory or a `plugin.toml` path.

```bash
gpy plugin validate ./demo-tools
```

```
✓ Plugin: demo-tools 0.1.0 (api v1)
   Path: ~/.config/gpy/plugins/demo-tools
   Entry: script
   Segments: demo_status
   Requires: gpy 0.14.0 or later
   Segment: demo_status
      Description: Describe what this segment shows
      Command: bin/demo_status.sh
      Inputs: -
      Environment: -
      Cache: session scope, ttl_secs 5, timeout_ms 300
   ✓ Script check: bin/demo_status.sh (segment demo_status): shellcheck found no problems
```

When you pass an id, the first line shows `[builtin]` or `[user]` in place of the API version, and there is no `Entry` line. A plugin that did not load is found by its directory name; the command prints why it does not load and exits `1`.

A plugin passes when:

- `plugin.toml` parses, its API version is supported, and `provided_segments` lists at least one segment
- this GPY meets `compatibility_constraints.min_gpy_version` (a plugin that needs a newer GPY is also skipped at load)
- every segment has a valid `segments/<segment>.toml`, whose `command` and `require_command` are files inside the plugin directory
- each script passes `shellcheck -s sh`, or `dash -n` when ShellCheck is not installed
- each file in `themes/` passes `gpy theme validate`; an overlay there must extend a builtin theme

The report lists each segment's description, command, inputs, environment, cache scope, `ttl_secs`, `timeout_ms` and triggers.

It warns, without failing, when neither linter is installed, and when a script uses a `$VAR` the manifest does not provide: an undeclared `env` name, a `GPY_*` input missing from `inputs`, or an undeclared `GPY_OPT_*` setting.

#### `gpy completions <shell>`

Print a completion script for `bash`, `fish`, `zsh`, `powershell` or `elvish`. You rarely need it for Fish, Zsh or Bash, because `gpy setup` installs their completions.

```bash
gpy completions bash > /etc/bash_completion.d/gpy
gpy completions zsh > ~/.zsh/completions/_gpy
```

On Fish, do not redirect into `~/.config/fish/completions/gpy.fish`. `gpy setup` installs a fuller file there, which also completes theme, palette and segment names, and the redirect would overwrite it. Run `gpy setup` to restore that file.

### Shell Completion

`gpy setup` and the installers set up tab completion for your shell and refresh it on every install or upgrade. `gpy` must be on your `PATH`.

`gpy <TAB>` completes commands and flags in every shell. Names of what you have installed also complete:

| Completes | After |
|---|---|
| Themes | `gpy theme use`, `gpy theme validate`, `gpy theme diff`, `gpy theme reset`, `gpy theme migrate`, `gpy theme rebase` |
| Palettes | `gpy palette use`, `gpy palette validate` |
| Segments | `gpy enable`, `gpy disable` |

## The `gpy-agent` binary

`gpy-agent` is the agent. `gpy start`, `gpy stop`, `gpy restart` and `gpy status` run the `gpy-agent` command of the same name, with the same output and exit codes. Use `gpy-agent` directly for its extra flags.

| Command | What it does |
|---|---|
| `gpy-agent start [--socket <path>] [--quiet]` | Start the agent. See [`gpy start`](#gpy-start). |
| `gpy-agent stop [--socket <path>] [--quiet]` | Stop the agent. See [`gpy stop`](#gpy-stop). |
| `gpy-agent restart [--socket <path>] [--quiet]` | Stop, then start. See [`gpy restart`](#gpy-restart). |
| `gpy-agent status [--socket <path>]` | Show the agent's status. See [`gpy status`](#gpy-status). |
| `gpy-agent config reload [--socket <path>]` | Ask the running agent to reload `config.toml`. |
| `gpy-agent oneshot <segment> [flags]` | Render one segment once, without the agent. |

`--socket` picks the agent's socket path, mainly for tests. `--quiet` (`-q`) prints nothing on success.

`gpy-agent config reload` exits `0` when the agent applied the config, or when no agent is running (the config applies at the next start). It exits `1` with the reason when the agent rejects the config, which keeps the previous one, or when a running agent does not answer.

`gpy-agent oneshot` is the quickest way to see what a segment prints for a directory:

```bash
gpy-agent oneshot git --cwd ~/src/project --format ansi
```

The segments are `git`, `lang`, `directory`, `duration`, `character` and `exit-status`.

| Flag | Segments | Effect |
|---|---|---|
| `-c`, `--cwd <dir>` | `git`, `lang`, `directory` | Directory to render for (default: the current one). |
| `--duration-ms <n>` | `duration` | Command duration in milliseconds (default `0`). |
| `--exit-code <n>` | `character`, `exit-status` | Exit code of the last command (default `0`). |
| `--format <format>` | all | `json` (default), `ansi`, `bash-prompt` or `zsh-prompt`. |
| `--not-last` | all | Another segment follows, so drop the closing cap. |
| `--first` | all | This segment opens the prompt, so drop the opening cap. |

A flag that does not belong to the segment is a usage error. A failure prints one `Error:` line on stderr and exits `1`.

## Shell commands

The shell integrations add no commands of their own. Every prompt reads `config.toml`, so an edit shows at the next prompt without a reload. To debug a prompt in any shell, use `gpy doctor`, `gpy debug prompt` and `gpy debug paths`.

## Exit Codes

These apply to every `gpy` and `gpy-agent` command:

| Code | Meaning |
|---|---|
| `0` | Success |
| `1` | Failure: one line starting with `Error:` on stderr |
| `2` | Usage error: an unknown command, a missing argument or a value that is not allowed |

These commands use further codes, or give the common ones a narrower meaning:

| Command | Code | Meaning |
|---|---|---|
| `status` | `0` | The agent answered, or is running but overloaded |
| `status` | `3` | Not running: no socket, or nothing listens on it |
| `status` | `4` | The agent never replies, or the status could not be determined. `status` never exits `1`. |
| `start`, `restart` | `0` | An agent is running afterwards, even an overloaded or newer one that was left in place |
| `start`, `restart` | `6` | The agent is disabled by `agent.enabled = false` or `GPY_AGENT_ENABLED` |
| `stop` | `0` | The agent it found has stopped, or none was running |
| `stop` | `1` | The agent it found did not stop |
| `gpy-agent config reload` | `0` | Applied, or no agent running |
| `gpy-agent config reload` | `1` | Rejected, or the agent did not answer |
| `gpy doctor` | `0` | No check failed; there may be warnings |
| `gpy doctor` | `1` | A check failed |
| `gpy setup` | `5` | Everything is installed, but an incomplete GPY block in the rc file keeps the shell from loading GPY |
| `gpy uninstall` | `1` | Not confirmed, the agent could not be stopped, or a path or rc file could not be handled |

`status`, `start`, `restart` and `stop` behave the same under `gpy` and `gpy-agent`. Commands with codes of their own list them in `--help`.

Output piped into a reader that stops early (`gpy segments | head -1`) ends quietly with `0`.

## See Also

- [Troubleshooting](troubleshooting.md)
- [Advanced Configuration](advanced-configuration.md)
- [Architecture](../dev/architecture.md)

## Getting Help

Report a problem in [GitHub Issues](https://github.com/jpease/gpy/issues) or ask in [Discussions](https://github.com/jpease/gpy/discussions). `gpy <command> --help` describes any command.
