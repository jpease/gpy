<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Configuration Reference

For ready-made snippets of common changes, see [Configuration Examples](configuration-examples.md).

`config.toml` has four fixed sections, `[agent]`, `[git]`, `[language]` and `[ui]`, plus an optional `[plugin.<segment>]` table per script plugin segment. Segment colors and templates live in theme files (see [Theme Customization](theme-customization.md)).

Every key is optional. A key you leave out uses its default, so an empty `config.toml` is valid.

## File Location

The file is normally `~/.config/gpy/config.toml`. GPY reads one config file, the first of these that applies:

1. `$GPY_CONFIG_PATH`, when set to an absolute path
2. `$XDG_CONFIG_HOME/gpy/config.toml`, when `XDG_CONFIG_HOME` is an absolute path and the file exists
3. `~/.config/gpy/config.toml`, when it exists
4. The built-in defaults

`$GPY_CONFIG_PATH` is used even if the file does not exist yet and a global config does; `gpy config open` creates it there. An empty value is ignored, and a relative one is ignored with a warning (see [Absolute paths only](environment-variables.md#absolute-paths-only)).

GPY has no per-directory config: a `.gpy.toml` in the current directory is not read. Without a usable home directory GPY does not fall back to `./.config/gpy`; see [Troubleshooting](troubleshooting.md#no-usable-home-directory).

## Worked Example

The values here are illustrative; the comments say why you might change them.

```toml
# ~/.config/gpy/config.toml

[agent]
enabled = true
timeout_seconds = 3       # Drop a stuck request sooner (agent side)
live_updates = true

[agent.supervisor]
enabled = true
check_interval_seconds = 15  # Check more often on a flaky machine
max_restart_attempts = 3     # Give up sooner to avoid restart-looping

[git]
show_upstream = true
timeout_seconds = 3          # Lower it in CI containers with fast local repos
skip_paths = ["/mnt/network-share", "/home/me/vendor"]  # Skip git status in slow/irrelevant trees
max_branch_length = 30       # Truncate long branch names instead of showing them whole
max_ahead_behind = 50        # Cap the ahead/behind counter lower
watch_worktree = true
icon_set = "nerd_font"       # Requires a patched Nerd Font
stash_enabled = false        # Hide the stash count

[git.icons]
stash = "$"                  # Override a single glyph independent of icon_set
detached = "@"

[language]
show_versions = true
cache_ttl_hours = 6          # Refresh version info more often
enabled_languages = ["rust", "python", "node"]  # Only show these; an empty list shows all
display = "text"             # Print names instead of icons
filter = "primary"           # Show only the dominant language
detection_mode = "markers"   # Show a language only when project markers exist
confidence_threshold = 0.3   # Hide low-confidence results (content and hybrid modes)

[ui]
show_icons = true
theme = "starship"           # A built-in, plugin or user theme
palette = "nord"
enabled_segments = ["clock", "language", "directory", "git"]  # Drop "duration"

[ui.directory]
display = "truncated"        # Show a trailing slice of the path, not just the directory name
truncation_length = 4        # Keep more trailing path components
truncation_symbol = "…/"
max_length = 60              # Lower for narrow terminals
truncate_to_repo = true      # Anchor at the git repo root instead of the filesystem root
```

## `[agent]`

The background agent that serves git and language data to the prompt.

| Key | Type | Default | Range | Effect |
|---|---|---|---|---|
| `enabled` | bool | `true` | — | Runs the background agent. With `false` every prompt renders without the agent, which is slower. |
| `timeout_seconds` | integer | `5` | `1`–`300` | How long the agent waits for one request before dropping it. See [below](#timeout_seconds). |
| `live_updates` | bool | `true` | — | Repaints the prompt when something changes, such as a git edit in another window. See [below](#live_updates). |

#### `timeout_seconds`

This limit is also the deadline for a language request, version probes included. The agent closes a connection after four times this value.

The prompt has its own, much shorter limit: `gpy prompt` waits [`GPY_IPC_TIMEOUT_MS`](environment-variables.md#prompt) and leaves out a segment whose reply is late.

#### `live_updates`

The agent sends a shell a refresh signal (SIGURG) only when its rendered output has changed.

With `false` no repository is watched and requests never trigger a repaint, so an idle prompt stays as it is. The agent still signals shells to reload the theme or register again.

A git change then takes two prompts to show. The first prompt drawn 5 seconds or more after the last scan still shows the old status and starts a rescan, limited by `git.timeout_seconds`. The first prompt after that rescan shows the change. See [Prompt freshness](environment-variables.md#prompt-freshness).

### `[agent.supervisor]`

Restarts an agent that crashed or stopped answering. Bash, Zsh and Fish all behave the same way.

| Key | Type | Default | Range | Effect |
|---|---|---|---|---|
| `enabled` | bool | `true` | — | Restarts a crashed agent. With `false` it stays down until you run `gpy restart`. |
| `check_interval_seconds` | integer | `30` | `5`–`3600` | Shortest time between two health checks in one shell. |
| `max_restart_attempts` | integer | `5` | `1`–`100` | Consecutive restarts one shell tries before it leaves the agent down. |

A new shell starts the agent in the background if none is reachable, and never waits for it. That start counts as the first check and happens even with `agent.supervisor.enabled = false`. Only `[agent] enabled = false` (or `GPY_AGENT_ENABLED=0`) keeps shells from starting, registering with or supervising an agent.

After that, a prompt checks the agent at most once per `check_interval_seconds`:

- If the agent does not answer, the shell runs `gpy-agent start` in the background, up to `max_restart_attempts` times. A successful check resets that count.
- If an agent of another GPY version answers, the shell runs `gpy-agent start` once per GPY version. That replaces an older agent and keeps a newer one.

Checks run only when a prompt is drawn, so a crashed agent stays down while the shell sits idle. An agent that does not answer can delay the prompt that checks it by up to `GPY_IPC_TIMEOUT_MS`. No shell kills an agent: if one hangs and ignores `gpy-agent stop`, kill it by hand.

Four environment variables override these keys: `GPY_AGENT_ENABLED`, `GPY_AGENT_SUPERVISOR_ENABLED`, `GPY_AGENT_SUPERVISOR_CHECK_INTERVAL_SECONDS` and `GPY_AGENT_SUPERVISOR_MAX_RESTART_ATTEMPTS`. The two numbers accept values outside the ranges above, including `0`. See [Agent variables](environment-variables.md#agent-variables).

## `[git]`

What the git segment shows and how the agent collects it.

| Key | Type | Default | Range | Effect |
|---|---|---|---|---|
| `show_upstream` | bool | `true` | — | Shows how many commits you are ahead of and behind the upstream branch. |
| `timeout_seconds` | integer | `10` | `1`–`600` | Time budget for one git status. See [below](#gittimeout_seconds). |
| `skip_paths` | array of strings | `[]` | absolute (`/...`) or home-relative (`~/...`) paths | Repositories at or under these directories get no git segment. Useful for huge monorepos and slow network mounts. See [below](#skip_paths). |
| `max_branch_length` | integer | `0` | `0`–`500` | Longest branch name shown; longer names end in an ellipsis. `0` means unlimited. |
| `max_ahead_behind` | integer | `100` | `0`–`4294967295` | Largest ahead/behind count shown; larger counts show as `N+`. `0` means no cap. See [below](#max_ahead_behind). |
| `watch_worktree` | bool | `true` | — | Watches the working tree as well as `.git`, so editing a tracked file updates the prompt at once. See [below](#watch_worktree). |
| `icon_set` | string | `"unicode"` | `"unicode"`, `"nerd_font"` | Default glyphs for the stash, detached-HEAD, in-progress and CI icons. See [below](#icon_set). |
| `stash_enabled` | bool | `true` | — | Shows the stash count (`$stash`). `false` skips counting. See [below](#stash_enabled). |
| `ci_enabled` | bool | `false` | — | Shows the CI state of the checked-out commit (`$ci`), asked over the network through `gh` (GitHub) or `glab` (GitLab). See [CI status](#ci-status). |
| `ci_hosts` | array of strings | `[]` | `"<host>=github"`, `"<host>=gitlab"` | Self-hosted servers to ask, for example `["git.example.com=gitlab"]`. See [CI status](#ci-status). |

#### `git.timeout_seconds`

Every git process one status needs (status, stash count, branch fallback, untracked-cache setup) shares this budget. A process still running when it ends is killed.

A request to the agent waits this long, plus a small margin, for a fresh status before it falls back to older cached data.

#### `skip_paths`

A repository is skipped when its root (the directory holding `.git`) is at or under an entry, so an entry can name one repository or a directory of repositories. An entry below a repository's root does not skip that repository, even for prompts in that subdirectory.

Entries match whole path components after `~` and symlinks are resolved. `~/x`, `/tmp/x` and `/private/tmp/x` all work, and `/tmp/foo` does not skip `/tmp/foobar`. The agent resolves entries again every few seconds, so you can create, remove or retarget a skipped directory or symlink without a restart.

A skipped repository gets no git status, no instant-prompt cache and no background refresh, and `gpy-agent oneshot git` returns the disabled error. A running agent stops watching a newly skipped repository at the next config reload or when its shells change directory.

Skipping also slows language updates, because nothing watches the repository. A new or removed language shows within 30 seconds. A changed version in a project file (`.tool-versions`, `rust-toolchain.toml`, `.python-version`) shows only after `language.cache_ttl_hours`.

#### `max_ahead_behind`

The cap only affects display and keeps a stale branch from drawing a five-digit counter; git still counts every commit. A value above `4294967295` in a hand-edited file acts as `4294967295`.

#### `watch_worktree`

The agent watches the whole working tree of every repository you enter and honors `.gitignore`. For a repository rooted at your home directory or `/` it watches only the git directory.

With `false`, a change that touches nothing under `.git` (a new untracked file, an edited or removed tracked file) shows only after the next write to `.git` or the next periodic rescan, 45 seconds by default. Lower `GPY_RECONCILE_INTERVAL_SECS` to shorten that wait at the cost of more rescans.

The [`GPY_WATCH_WORKTREE`](environment-variables.md#gpy_watch_worktree) environment variable overrides this key.

#### `icon_set`

This key does not affect the staged, unstaged, untracked and conflicts icons. The branch glyph and the powerline caps follow `ui.show_icons` and need a patched font with either set. A value in `[git.icons]` always wins over `icon_set`.

#### `stash_enabled`

The agent reads the count from the stash reflog file without running git. Only a repository on git's reftable backend needs one `git stash list` per status refresh.

#### Untracked cache

In a repository where `core.untrackedCache` is unset, the agent adds git's untracked cache to the index, and git keeps it from then on. GPY never writes your git config and respects a value you set. Prompts rendered without the agent (`gpy-agent oneshot`) and the `gpy` CLI do not add the cache.

To opt out, run `git config --global core.untrackedCache keep`, which leaves git's default behavior and stops GPY adding the cache. Setting it to `false` also removes an existing cache.

Git validates the cache by whole-second directory times. A directory that changes twice in one second can leave a stale listing, in your own `git status` too: a deleted untracked file still shown, or a new one missed. The agent checks for this once per index write by comparing the untracked files with an uncached walk.

On a mismatch it shows the correct result and has git discard the stale cache, with one `git update-index` that rewrites the index. It skips that repair while a rebase, merge, cherry-pick or revert is in progress or `index.lock` exists.

#### CI status

With `ci_enabled = true` the git segment shows one icon for the checked-out commit:

| Icon | State | GitHub | GitLab |
|---|---|---|---|
| `ci_passed` | Finished, nothing needs attention | every check succeeded or was skipped | pipeline passed |
| `ci_warnings` | Nothing failed, something needs a look | a check was cancelled, is neutral or stale, or needs action | passed with warnings, cancelled, or waiting for a manual job |
| `ci_running` | Queued or in progress | a check has not completed | pipeline not finished |
| `ci_failed` | At least one check failed | any check failed, optional ones included | pipeline failed |

To set it up:

1. Install [`gh`](https://cli.github.com/) or [`glab`](https://gitlab.com/gitlab-org/cli).
2. Log in with `gh auth login` or `glab auth login`.
3. Run `gpy config set git.ci_enabled true`.

The agent must be running. It uses the environment it was started with, so run `gpy restart` after exporting a new `GH_TOKEN` or `GITLAB_TOKEN`. A theme with its own git `format` needs `$ci` in it; the built-in themes have it.

`github.com` and `gitlab.com` need no `ci_hosts` entry. Any other host is never asked unless you list it, whatever its name. Add the port when the web server uses a non-standard one and the remote URL names it.

Nothing is drawn when there is no result: an unpushed commit, no CI, a host that is not listed, a client that is missing or logged out, or no network.

The agent asks only about repositories a shell is in: every 20 seconds while CI runs, every 5 minutes once it has finished, and at once after a commit, checkout or push. Without a result it asks after 10 seconds, then less often, up to every 5 minutes. After an error it waits 30 seconds, growing to 30 minutes. Fish and Zsh repaint an idle prompt; Bash shows the change at its next prompt.

The remote your branch tracks is asked first, then a remote named `upstream` if the first has no result. GitLab merged-results pipelines run on a different commit and are not shown.

### `[git.icons]`

Each key accepts any string without control characters, including several characters or a Nerd Font glyph. An empty string shows the bare count. A key you leave out uses the default for `git.icon_set`; `gpy config get git.icons.<name>` prints the glyph in effect.

| Key | Default | With `icon_set = "nerd_font"` | Meaning |
|---|---|---|---|
| `ahead` | `"↑"` | `"↑"` | Commits ahead of upstream. Overrides the `icon_set` default when set. |
| `behind` | `"↓"` | `"↓"` | Commits behind upstream. Overrides the `icon_set` default when set. |
| `staged` | `"✚"` | `"✚"` | Staged changes present. Overrides the `icon_set` default when set. |
| `unstaged` | `"✱"` | `"✱"` | Unstaged changes present. Overrides the `icon_set` default when set. |
| `untracked` | `"?"` | `"?"` | Untracked files present. Overrides the `icon_set` default when set. |
| `conflicts` | `"✖"` | `"✖"` | Merge conflicts present. Overrides the `icon_set` default when set. |
| `stash` | `"≡"` | `""` | Stash entries present. Overrides the `icon_set` default when set. |
| `detached` | `"➦"` | `""` | Detached HEAD state. Overrides the `icon_set` default when set. |
| `in_progress` | `"↻"` | `""` | Rebase/merge/cherry-pick in progress. Overrides the `icon_set` default when set. |
| `ci_passed` | `"✓"` | `""` | CI passed. Overrides the `icon_set` default when set. |
| `ci_warnings` | `"!"` | `""` | CI finished, but something needs a look. Overrides the `icon_set` default when set. |
| `ci_failed` | `"✗"` | `""` | CI failed. Overrides the `icon_set` default when set. |
| `ci_running` | `"●"` | `""` | CI queued or in progress. Overrides the `icon_set` default when set. |

#### Icon precedence

Git and language icons both come from the first of these that is set:

1. The theme: `*_icon` in `[segments.git]`, `<lang>_symbol` in `[segments.language]`
2. `config.toml`: `[git.icons]`, `[language.icons]`
3. The built-in default

`ui.show_icons = false` overrides all three: the language segment shows names, and the git segment draws no branch, detached-HEAD or in-progress icon. Its other icons use the `"unicode"` glyph in place of a private-use (Nerd Font) one.

A theme with [`nerd_font_defaults = false`](theme-customization.md#theme-ui-keys), such as `text`, leaves out the built-in branch glyph and language icons. To change an icon a theme sets, use a [theme overlay](theme-customization.md#recommended-an-overlay).

## `[language]`

Which languages and tools the language segment shows, and how.

| Key | Type | Default | Range | Effect |
|---|---|---|---|---|
| `show_versions` | bool | `true` | — | Detects and shows versions (for example `node 20.11.0`) next to the language name or icon. |
| `cache_ttl_hours` | integer | `24` | `1`–`720` | How long language version, mise and virtualenv lookups are cached. A tool upgrade that changes no version file shows after this period. |
| `enabled_languages` | array of strings | `[]` | any known language identifier; aliases such as `golang` or `ts` count | Detects only these languages; empty means all. `gpy config get` prints the list space-separated. |
| `display` | string | `"icon"` | `"icon"`, `"text"` | Shows an icon, or always the plain name. See [below](#display). |
| `filter` | string | `"all"` | `"all"`, `"primary"`, or a number (e.g. `"3"`) | Shows every detected language, only the most confident one, or the top N. See [below](#filter). |
| `detection_mode` | string | `"markers"` | `"markers"`, `"content"`, `"hybrid"` | How languages are found: by project marker files, by scanning all files, or both. See [below](#detection_mode). |
| `confidence_threshold` | float | `0.1` | `0.0`–`1.0` | Lowest confidence a language needs to be shown. Filters nothing in `markers` mode, where every language has confidence 1.0. |

#### `display`

`"icon"` uses the theme's symbol, the `[language.icons]` entry or the built-in icon, and falls back to the name when there is none. Icons are drawn only when `ui.show_icons = true`.

#### `filter`

`"all"` shows every language above `confidence_threshold`. The prompt draws at most three languages; JSON output lists them all. `"0"` in a hand-edited file shows no language, and `gpy config set` rejects it.

In `markers` mode `"primary"` picks the language with the most marker evidence, with ties broken by name.

#### `detection_mode`

- `"markers"` shows a language only when its project marker files or extensions are present. It reads one directory.
- `"content"` scans the files in the project and ranks languages by how common they are. It can be noisy and walks the full tree.
- `"hybrid"` runs the content scan but keeps only languages whose marker file is also present. A lone `.py` helper script in a Rust repository does not show Python.

`"content"` and `"hybrid"` fall back to `"markers"` outside a git repository, and once a scan has visited more than 20,000 files. Files git ignores and vendored or documentation paths are skipped and do not count. The same config can therefore follow different rules in different directories.

#### Where detection runs

Detection runs at the project root, so every subdirectory shows the project's languages. Inside a git repository that is the repository root. Elsewhere it is the nearest ancestor directory with a project marker file (`package.json`, `Cargo.toml`, `go.mod` and so on), searched up to but never including `$HOME`. A directory with no such ancestor is detected on its own.

#### Which version is shown

Version probes run the tool in the project directory with the agent's environment: the `PATH` of the shell or service that started the agent. Your current shell's `PATH` is not used.

Project version files count when the tool or shim on the agent's `PATH` reads them:

- mise: `.tool-versions`, `mise.toml`, `mise.local.toml` and its other project config files such as `.config/mise/config.toml`. Fragments in `conf.d` and `mise.<env>.toml` files are not read.
- pyenv, rbenv, nodenv or asdf shims: `.python-version`, `.ruby-version`, `.node-version`, `.tool-versions`.

Settings that exist only in one shell are not seen: `nvm use` and `.nvmrc` (nvm is a shell function), a `PATH` exported by direnv, `PYENV_VERSION` and `asdf shell`. Python virtualenvs do work, because the shell sends `VIRTUAL_ENV` with each request.

### `[language.icons]`

Maps a language to its icon:

```toml
[language.icons]
rust = "🦀"
python = "🐍"
```

Aliases are read as their canonical language (`rs`/`rust`, `js`/`ts`/`javascript`/`typescript`/`nodejs`/`node`, `golang`/`go` and so on). When two keys name the same language, the canonical spelling wins.

These languages have a built-in Nerd Font icon, drawn when `ui.show_icons = true`: rust, python, node, go, java, ruby, swift, elixir, php, csharp, cpp, c, erlang and fish. Any other language without an entry shows its name. A theme's `<lang>_symbol` wins over an entry here; see [Icon precedence](#icon-precedence).

`gpy config get language.icons.<lang>` reads only what `config.toml` sets, so it reports an unset entry even when a built-in icon applies.

Colors and styles per language (`rust_bg_color`, `java_style` and so on) go in a theme file under `[segments.language]`; see [Advanced Configuration](advanced-configuration.md).

## `[ui]`

The theme, the palette and which segments the prompt shows.

| Key | Type | Default | Range | Effect |
|---|---|---|---|---|
| `show_icons` | bool | `true` | — | Draws icons and powerline shapes. Set `false` for a font without Nerd Font glyphs. See [below](#show_icons). |
| `theme` | string | `"default"` | a built-in, plugin or user theme name (no path separators, no `..`, no control characters) | The theme, which sets segment colors and templates. Your own themes are files in `~/.config/gpy/themes/`. |
| `palette` | string | `"default"` | a built-in or user palette name (same naming rules as `theme`) | The color set a theme's named colors come from, for example `nord`. Your own palettes are files in `~/.config/gpy/palettes/`. |
| `enabled_segments` | array of strings | `["clock", "duration", "language", "directory", "git"]` | segment names: letters, digits, `_` and `-` | The segments to draw, in order. A segment not listed does no work. See [below](#enabled_segments). |
| `transient_prompt` | bool | `true` | — | Collapses the prompt to one short line after Enter. Fish 4.2+ and Zsh only. See [below](#transient_prompt). |
| `retire_unmodified_themes` | bool | `true` | — | Lets `gpy setup` move aside unedited old copies of built-in themes. See [below](#retire_unmodified_themes). |

The [gallery](gallery.md) shows every built-in theme and palette. The icons and colors that open and close the prompt and its segments are theme settings; see [Advanced Configuration](advanced-configuration.md) and [Create a Theme](../dev/create-theme.md).

#### `show_icons`

`false` gives flat colored blocks that render in any font:

- The powerline caps (U+E0BA, U+E0BC, U+E0B4) and any other private-use delimiter glyph in the theme are dropped. Plain-text delimiters such as `[` and `]` stay.
- A private-use status icon (`ok_icon` or `fail_icon` in `[segments.status]`) becomes `ok` or `err`.
- The read-only directory marker becomes `ro` in place of 🔒 or a private-use `read_only_icon`.
- A private-use `icon` on the hostname, username or duration segment is dropped.
- The language and git segments follow [Icon precedence](#icon-precedence).

When it creates the config file, `gpy setup` writes `false` if it detects no Nerd Font. It leaves an existing file alone; `gpy setup --redetect-icons` overwrites `ui.show_icons`. See [Icons and Nerd Fonts](../INSTALL.md#icons-and-nerd-fonts).

#### `enabled_segments`

The built-in segments are `clock`, `duration`, `language`, `directory`, `git` and `status` (`status` is off by default). `hostname` and `username` are bundled plugins, and other plugins can add more names. The prompt character is always drawn and is not listed.

Use `gpy enable <name>` and `gpy disable <name>`, or edit the file; `gpy config set` cannot change this key.

Names are trimmed and lowercased on load, so `"Directory"` and `" git "` mean `directory` and `git`. A name listed twice keeps its first position. Two names that differ only by `-` and `_`, such as `a-b` and `a_b`, may not both appear.

#### `transient_prompt`

After Enter the prompt shrinks to the time (when `clock` is enabled), the prompt symbol and the command, for example ` 12:46 AM ❯ nvim mix.exs`. Root shows `root_prompt_icon`.

With `false`, Fish 4.2+ and Zsh redraw the full prompt at Enter, so the clock still shows when Enter was pressed. The key has no effect in Bash or older Fish, which keep the full prompt.

#### `retire_unmodified_themes`

A full copy of a built-in theme in `~/.config/gpy/themes/` (`default.toml`, `text.toml` or `starship.toml`) replaces the built-in one, so it receives no fixes. Copies made by an older GPY or installer cause this.

When such a file is byte-identical to a version released up to 0.7.1, `gpy setup` moves it to `<name>.toml.bak` and reports it, and the built-in theme applies again. A file with any edit, even whitespace, and a symlink are left alone. Set `false` to keep every copy.

### `[ui.directory]`

How the directory segment shows the current path.

| Key | Type | Default | Range | Effect |
|---|---|---|---|---|
| `display` | string | `"basename"` | `"basename"`, `"abbreviated"`, `"truncated"`, `"full"` | How much of the path is shown. See the list below. |
| `truncation_length` | integer | `3` | `1`–`255` | Trailing path components kept. Applies only to `"truncated"`. |
| `truncation_symbol` | string | `""` | no control characters | Prefix shown before a truncated path (e.g. `"…/"`). Applies only to `"truncated"`. |
| `max_length` | integer | `80` | `1`–`1000` | Longest directory text in characters, in every display mode. See [below](#max_length). |
| `truncate_to_repo` | bool | `false` | — | Starts the path at the git repository root. Applies only to `"truncated"` and `"full"`. See [below](#truncate_to_repo). |

The `display` modes:

- `"basename"` shows only the current directory name.
- `"abbreviated"` shortens the directories in between to their first character. Hidden ones keep the dot and one character, as in `~/.c/fish`.
- `"truncated"` keeps the last `truncation_length` components.
- `"full"` shows the whole path, with your home directory as `~`, as in `~/work/project`.

#### `max_length`

The cap applies after the display mode, so even a `"full"` path can be shortened. The kept tail gets a one-character `…` in front. With `max_length = 1` only the last character is shown.

Characters are counted, and columns are not: a wide character (CJK, emoji) counts once but takes two terminal columns, so a capped CJK path can be up to twice as wide as the cap.

#### `truncate_to_repo`

The repository folder becomes the first component of the path. This happens before `max_length` applies. It has no effect outside a git repository, and a repository rooted at `$HOME` is ignored (paths show as `~/…`). `gpy theme use starship --force` turns it on.

## `[plugin.<segment>]`

Settings for one script plugin segment (`entry_type = "script"`, see [Script Segments](../dev/plugins.md#script-segments)). `<segment>` is the name you list in `ui.enabled_segments`. These settings survive a theme switch.

| Key | Type | Default | Range | Effect |
|---|---|---|---|---|
| `ttl_secs` | integer | the segment manifest's `ttl_secs` (5 unless the author set another) | `0`–`31536000` | Seconds a script result is reused. `0` runs the script on every prompt that needs it. |
| `timeout_ms` | integer | the manifest's `timeout_ms` (at most 500) | `1` up to the manifest's value | Lowers the script's time limit. A value above the manifest's is rejected. |
| any setting the manifest declares | bool, integer or string, as declared | the declared default | the declared `min`/`max` or `choices` | Passed to the script as `GPY_OPT_<key>`. |

```toml
[plugin.k8s]
ttl_secs = 30
style = "dim"
```

```bash
gpy config set plugin.k8s.ttl_secs 30
gpy config get plugin.k8s.style   # the override, or the declared default
```

Run `gpy config list plugin.` to see the keys your installed script segments accept.

Value types are checked when the config loads. Which keys and values are allowed depends on the installed plugin, so `gpy config set` checks them against the segment manifest. Every error names the key (`plugin.k8s.style: "loud" is not one of bold, dim`).

### Bundled `hostname` and `username`

These two segments are script plugins that `gpy setup` installs into `$XDG_DATA_HOME/gpy/plugins` (see [Bundled Plugins](../dev/plugins.md#bundled-plugins)).

| Key | Type | Default | Effect |
|---|---|---|---|
| `plugin.hostname.show_always` | bool | `false` | Shows the host name in every session. By default it shows only over SSH. |
| `plugin.hostname.trim_at` | string | `"."` | Cuts the host name at the first occurrence of this text; empty keeps it whole. |
| `plugin.username.show_always` | bool | `false` | Shows the user name in every session. By default it shows only as root, under sudo or over SSH. |

```toml
[plugin.hostname]
show_always = true
trim_at = ""

[plugin.username]
show_always = true
```

Style them in a theme with `bg_color`, `text_color` and `icon` under `[segments.hostname]` and `[segments.username]`.

A session variant has its own keys: `<variant>_bg_color`, `<variant>_text_color` and `<variant>_icon`. `hostname` uses the variant `ssh` over SSH, and `username` uses `root` as root. So `ssh_icon = "🌐 "` shows an icon only over SSH, and `root_bg_color` colors a root session. `<variant>_icon` replaces `icon` while that variant is shown; add a trailing space if you want a gap.

If an old theme still sets `show_always`, `trim_at`, `format` or `user_format` for these segments, it can fail to load. Run [`gpy theme migrate <theme>`](cli-reference.md#gpy-theme-migrate-name) to fix the theme and move the settings here.

## Applying Changes

The running agent picks up edits to `config.toml`, the active palette and the active theme without a restart. An edit made while the agent is stopped takes effect when it next starts, and shells that stayed open then reload the theme on their own.

If you save an invalid `config.toml`, the agent keeps the last good configuration. If you delete the active file, the next file in the [File Location](#file-location) order applies, or the built-in defaults.

Use the CLI to inspect or edit values:

```bash
gpy config show          # Show the full effective configuration
gpy config show git      # Show only the [git] section
gpy config get ui.theme
gpy config set git.timeout_seconds 5
gpy config open          # Open config.toml in $VISUAL or $EDITOR
```

Commands that change the config (`config set`, `theme use`, `palette use`, `enable`/`disable`, `theme import --apply-layout`) edit only the keys they set. They keep your comments, key order, unknown keys, unset defaults and line endings. A command that changes no value does not write the file. A symlinked `config.toml` stays a symlink and its target is updated. See the [CLI Reference](cli-reference.md#configuration-management).

### Config file and links

Every reload looks up the config file again, so the agent also follows a file you fix after it failed to load or create at a higher-priority location.

The agent watches the whole config directory (`~/.config/gpy`, or `$XDG_CONFIG_HOME/gpy`), also when `$GPY_CONFIG_PATH` names a file elsewhere. `git.watch_worktree` and git ignore rules do not affect this. You can move that directory into a dotfiles repository and link it back, point the link at another tree, or replace the directory with a copy.

A symlinked `config.toml`, active palette or theme file is followed to its target, also after you point the link at another file. If a link names a file that does not exist yet, the last good palette or theme stays until the next change in the config directory.

### Palettes that fail to load

Every config reload also reads the active palette file again. A palette that cannot be read, does not parse or fails validation (for example a color reference cycle) keeps the last good palette and logs a warning. Switching `ui.palette` to such a palette rejects the reload and keeps the previous configuration.

When there is no earlier palette, at startup or in `gpy-agent oneshot`, the built-in `default` palette is used.

### Themes with the same name, and overlays

A theme name is looked up in your themes directory first, then in plugins, then in the built-in themes. Creating `~/.config/gpy/themes/<name>.toml` for the active theme replaces a plugin or built-in theme of that name, and deleting it falls back again, both without a restart.

For an overlay (a theme file with `extends`), the agent watches the overlay and every theme file it extends, plugin themes included. A built-in base changes only with a new GPY version.

If you install a plugin that provides an overlay's base, it takes over at the next theme reload, `gpy theme use` or agent restart. With [`GPY_THEME_WATCH_POLL_MS`](environment-variables.md#agent-tuning-and-diagnostics) set, the next poll picks it up.

A new Fish shell that loaded the old theme at startup reloads it as soon as it registers with the agent.
