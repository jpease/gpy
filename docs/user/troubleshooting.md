<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Troubleshooting

Start with these two:

```bash
gpy doctor     # checks agent, config, theme, plugins and shell files
gpy status     # is the agent running, and on which socket
```

- [Command not found](#command-not-found)
- [Icons show as boxes or question marks](#icons-show-as-boxes-or-question-marks)
- [Colors look wrong](#colors-look-wrong)
- [Git status is out of date](#git-status-is-out-of-date)
- [A segment is missing](#a-segment-is-missing)
- [The language version is missing or wrong](#the-language-version-is-missing-or-wrong)
- [The agent will not start](#the-agent-will-not-start)
- [The prompt is a bare `❯`](#the-prompt-is-a-bare-)
- [The theme fails to load after an upgrade](#the-theme-fails-to-load-after-an-upgrade)
- [macOS blocks the binary](#macos-blocks-the-binary)
- [New shells print "No such file or directory"](#new-shells-print-no-such-file-or-directory)
- [Tab completion does not work](#tab-completion-does-not-work)
- [No usable home directory](#no-usable-home-directory)
- [Logs](#logs)
- [Start over with default settings](#start-over-with-default-settings)

## Command not found

The install script puts `gpy` and `gpy-agent` in `~/.local/bin`. Add it to your
`PATH`:

```bash
fish_add_path ~/.local/bin              # Fish, once
export PATH="$HOME/.local/bin:$PATH"    # Zsh: ~/.zshrc, Bash: ~/.bashrc
```

Put the `export` line above the `# >>> gpy-init >>>` block, then open a new shell.

## Icons show as boxes or question marks

Your terminal is not using a [Nerd Font](https://www.nerdfonts.com). Select one in
the terminal's settings, or use plain characters:

```bash
gpy config set ui.show_icons false
```

## Colors look wrong

Your terminal probably lacks 24-bit color. Set `GPY_COLOR_DEPTH` to `256`, `16` or
`none` in your shell's startup file; the next prompt uses it. GPY already uses 256
colors in Apple Terminal and on the Linux console. See
[`GPY_COLOR_DEPTH`](environment-variables.md#gpy_color_depth).

## Git status is out of date

In Bash this is normal until the next prompt: press Enter. Fish and Zsh update an
idle prompt by themselves.

If they do not:

1. Run `gpy status`. If the agent is not running, see
   [The agent will not start](#the-agent-will-not-start).
2. Press Enter. If the new prompt is right, the agent works but is not hearing
   about file changes. That happens on network drives, on some Docker and VM
   mounts, and now and then on macOS.
3. Make the agent poll for changes:

   ```bash
   GPY_WATCH_FORCE_POLL=1 gpy restart
   ```

If polling helps, export `GPY_WATCH_FORCE_POLL=1` before the GPY block in your
startup file. For theme or config edits that do not show up, use
`GPY_THEME_WATCH_POLL_MS=2000` and `GPY_CONFIG_WATCH_POLL_MS=2000` in the same way.
The [variables](environment-variables.md#agent-tuning-and-diagnostics) and
[how live updates work](../dev/live-updates.md) have more.

If the prompt is wrong even after Enter, look in the [agent log](#logs) for a line
like this, which means git itself failed:

```text
[1731200000000] [git] git status failed in /path/to/repo: Git command failed (exit status: 128): fatal: ...
```

`Operation not permitted` after an upgrade means an old agent lost access to the
directory; `gpy restart` replaces it.

## A Git LFS file shows as modified

GPY never runs a filter driver set in a repository's own config, because an
unpacked folder could use one to run any program. Filters from your global or
system Git config still run. A repository set up only with
`git lfs install --local` therefore may show an LFS file as modified in the
prompt after its timestamp changes, although `git status` does not. Run
`git lfs install` once to set the filter globally.

A repository that configures its own Git LFS extension (`lfs.extension.*`) has
the global LFS filter switched off for it as well.

## A segment is missing

- **Now and then:** the agent answered too late, so the prompt went ahead without
  that segment. It comes back once the agent has the result cached. On a busy
  machine, raise [`GPY_IPC_COLD_TIMEOUT_MS`](environment-variables.md#prompt)
  (default 500).
- **Always:** check that `gpy config get ui.enabled_segments` lists it. `gpy enable
  <segment>` adds it.
- **Nothing at all, in Bash older than 4.4:** GPY says so when the shell starts
  and leaves your prompt alone. See
  [Bash](bash-limitations.md#macos-ships-an-older-bash).
- **`username` or `hostname`:** both are off until `gpy enable`. They appear only
  over SSH, or for `username` also as root or under sudo. Set `plugin.hostname.show_always` or
  `plugin.username.show_always` to `true` to always see them. If `gpy doctor`
  reports them missing, run `gpy setup`.

## The language version is missing or wrong

The agent runs tools such as `node` and `python3` with the `PATH` it was started
with. It follows version files read by mise, pyenv, rbenv, nodenv and asdf shims.
It does not see `nvm use`, `.nvmrc`, or a `PATH` set by direnv.

After changing `PATH`, run `gpy restart`. Without an agent, a tool too slow for the
prompt is skipped for a minute, so its version is missing until then.

## The agent will not start

Read the [agent log](#logs) first, then try:

```bash
gpy restart
```

- **`refusing socket directory`:** the socket must be in a real directory that you
  own, so `/tmp` itself or a symlink will not do. If you set
  `GPY_AGENT_SOCKET_PATH` or `--socket`, run `chmod 700` on its directory or choose
  another.
- **Socket path too long:** the limit is 103 bytes on macOS and 107 on Linux. Use a
  short directory:

  ```bash
  mkdir -m 700 /tmp/gpy-$USER
  export GPY_AGENT_SOCKET_PATH=/tmp/gpy-$USER/gpy.sock
  ```

  Every shell must see the same value.
- **It keeps crashing:** each shell restarts it at most 5 times, checking at most
  every 30 seconds while drawing a prompt. To stop that while you investigate, set
  `agent.supervisor.enabled = false`; to do without the agent, set
  `agent.enabled = false`. See
  [`[agent.supervisor]`](configuration-reference.md#agentsupervisor).
- **It runs but does not answer:** run `gpy stop`. If that fails, end the process
  with `kill <pid>`.

`gpy debug paths` prints the socket path in use.

## The prompt is a bare `❯`

The shell could not run `gpy`, or it failed. Check that `gpy` is on your `PATH`,
then run `gpy doctor`. `gpy setup` restores missing shell files.

`gpy: GPY needs Fish 3.6 or newer` means Fish is too old; you keep Fish's own
prompt until you upgrade it.

## The theme fails to load after an upgrade

You have a full copy of a built-in theme in `~/.config/gpy/themes/`, and it uses
settings that no longer exist. GPY shows the `default` theme until yours loads. For
a copy named `starship.toml`:

```bash
gpy theme diff starship      # compare it with the current built-in
gpy theme migrate starship   # rewrite the old settings, with a backup
gpy theme reset starship     # or set the copy aside and use the built-in
```

To keep only your changes and receive future fixes, turn the copy into an overlay
with `gpy theme rebase starship`. See
[Your copy of a builtin theme after an upgrade](theme-customization.md#your-copy-of-a-builtin-theme-after-an-upgrade).
`gpy doctor` lists every such copy under **Theme overrides**.

## macOS blocks the binary

"Permission denied" or "Operation not permitted" after a manual download is
Gatekeeper: GPY's binaries are
[not notarized](../../SECURITY.md#code-signing-not-done-deliberately).
[Check the checksum](../INSTALL.md#verifying-your-download), then clear the flag:

```bash
xattr -d com.apple.quarantine ~/.local/bin/gpy-agent ~/.local/bin/gpy
```

You can also allow it under System Settings, Privacy & Security.

## New shells print "No such file or directory"

If the path in the message stops at a space, such as `/Users/alice` for
`/Users/alice smith`, the GPY block in your startup file has an unquoted path. Put
quotes around it:

```bash
source "/Users/alice smith/.local/share/gpy/zsh/gpy.zsh"
```

Or delete the block and run `gpy setup`. Setup refuses a data directory whose path
contains `"`, `$`, a backtick, a backslash or a newline.

## Tab completion does not work

Run `gpy setup` to write the completions again, then open a new shell. They also
need `gpy` on your `PATH`.

## No usable home directory

GPY needs an absolute `HOME`, or the matching `XDG_*` variables. It never falls
back to `/tmp` or the current directory. Without them the prompt still draws, but
slowly, and commands fail with:

```text
Error: Configuration error: cannot locate a runtime directory: set XDG_RUNTIME_DIR, XDG_CACHE_HOME or HOME to an absolute path
```

Export `HOME` before the shell starts. `gpy debug paths` shows `<unresolved>` for
each path it cannot find.

| GPY needs | From the first of |
|---|---|
| Runtime directory | `$XDG_RUNTIME_DIR/gpy`, `$XDG_CACHE_HOME/gpy`, `~/.cache/gpy` |
| Config directory | `$XDG_CONFIG_HOME/gpy`, `~/.config/gpy` |
| Data directory | `$XDG_DATA_HOME/gpy`, `~/.local/share/gpy` |

`gpy-agent start` exits 1 and `gpy-agent status` exits 4 in this state, unless you
give a socket with `--socket` or `GPY_AGENT_SOCKET_PATH`.

## Logs

The agent writes warnings to `~/.cache/gpy/agent.log`
(`$XDG_CACHE_HOME/gpy/agent.log`). At 256 KiB it is renamed to `agent.log.1`. A repeated git
failure is logged once a minute, with a count of the repeats.

For a full trace:

```bash
GPY_DEBUG_LOG=/tmp/gpy-debug.log gpy restart
tail -f /tmp/gpy-debug.log
```

Run a plain `gpy restart` to go back.

## Start over with default settings

```bash
mv ~/.config/gpy/config.toml ~/.config/gpy/config.toml.bak
gpy setup --redetect-icons
gpy restart
```

## Still stuck

[Open an issue](https://github.com/jpease/gpy/issues) with the output of
`gpy --version`, `gpy doctor` and `gpy status`, and your shell and terminal.
