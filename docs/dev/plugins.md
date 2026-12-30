# Plugin Framework

This document defines the v1 plugin contract for community segments.

For an end-to-end contributor workflow (plugin + theme), see:
- [Build a Segment Plugin](build-segment-plugin.md)
- [Create a Theme](create-theme.md)
- [Plugin Manifest Template](templates/plugin.toml)
- [Theme Template with Plugin Segment Styling](templates/theme.plugin-segment.toml)

## Manifest (plugin.toml)

Plugins are discovered from:
- User root: `$XDG_CONFIG_HOME/gpy/plugins/<plugin-id>/plugin.toml`
- Bundled root: `$GPY_BUNDLED_PLUGIN_DIR/<plugin-id>/plugin.toml`, default
  `$XDG_DATA_HOME/gpy/plugins`, `~/.local/share/gpy/plugins` when it is unset
  (see [Bundled Plugins](#bundled-plugins))

Required fields:
- `id`
- `name`
- `version`: `MAJOR.MINOR.PATCH`, optionally followed by `-` or `+` and only
  ASCII letters, digits, `.`, `+` and `-` (`min_gpy_version` takes the same form)
- `api_version`
- `entry_type`:
  - `script`: one POSIX `sh` script per segment, declared in
    `segments/<segment>.toml`, run by Bash, Zsh and Fish (see
    [Script Segments](#script-segments)).
  - `command` is reserved and is rejected by `gpy plugin validate` and plugin
    discovery (reported as an "unsupported entry_type" diagnostic).
  - `file` (Fish `.fish` segment files) is rejected by discovery,
    `gpy plugin validate` and `gpy plugin install`. Rewrite each
    `segments/<name>.fish` as a `segments/<name>.toml` manifest plus a POSIX `sh`
    script.
- `provided_segments` (array)

Optional fields:
- `description`
- `compatibility_constraints.min_gpy_version`: enforced. `gpy plugin validate`
  fails, and discovery skips the plugin with a diagnostic, when the running GPY
  is older.

Identifier normalization/validation:
- `id`: lowercase, `[a-z0-9-]+`
- `provided_segments`: lowercase, `[a-z0-9_-]+`
- Each segment name maps to one shell variable token: the name with `-` turned
  into `_` (no other change, so `my--seg` → `my__seg`, `seg_` → `seg_`). Two
  distinct names with the same token (`a-b` and `a_b`) are rejected: in one
  manifest, across discovered plugins (one is dropped with a diagnostic, in the
  order given under [Registry Behavior](#registry-behavior)), in
  `ui.enabled_segments`, and among a theme's `[segments.<name>]` sections.

Implementation: `gpy-agent/src/plugin/manifest.rs`. JSON schema:
[`gpy-agent/schemas/plugin-manifest.json`](../../gpy-agent/schemas/plugin-manifest.json),
generated from the Rust types (a test fails when they drift).

An unknown key in any table of `plugin.toml` is an error that names the key, so
a misspelled key does not pass `gpy plugin validate` and the plugin does not
load.

## What Is Stable in v1

The plugin contract is versioned by `api_version`, separately from GPY's own
version. `api_version = "v1"` guarantees:

- the manifest file name and location (`plugin.toml` under a plugin root), and
  the fields and validation rules documented here
- plugin discovery precedence
- the script segment contract (see [Script Segments](#script-segments))
- enabling through `ui.enabled_segments` and styling through
  `[segments.<segment-id>]`

Private variable names, theme variable naming and registry internals are not part
of it. No GPY release breaks a `v1` plugin without introducing a new
`api_version`; releases may add capabilities. An incompatible or invalid plugin
produces a diagnostic, does not crash the agent and does not block other plugins.
A plugin that needs newer GPY behaviour sets
`compatibility_constraints.min_gpy_version`.

## Registry Behavior

Discovery is deterministic and isolated:
- First-party metadata entries are always included (`gpy-core`)
- User plugins override bundled plugins by plugin id
- A segment name, and its shell variable token, is provided by one plugin: a user plugin wins over a bundled one; within a source the lexically smaller plugin id wins. The other plugin is dropped with a diagnostic (`gpy doctor`, `gpy plugin list`) and claims nothing, so it cannot cause a third plugin to be dropped; `gpy plugin install` needs `--force` when the new plugin would take a segment name or token from another plugin (it names the plugins it would displace), and reloads a running agent
- A plugin providing a reserved segment name (a built-in: `clock`, `duration`, `language`, `directory`, `git`, `status`; the `lang` shorthand of `language`; or the `character` theme table) is rejected by discovery, `gpy plugin validate` and `gpy plugin install`; `gpy plugin new` also refuses reserved names, taken ids and taken segment names or tokens
- Invalid plugins become diagnostics and do not block healthy plugins
- Output ordering is stable (sorted by plugin id)

Implementation: `gpy-agent/src/plugin/registry.rs`.

## Bundled Plugins

The `username` and `hostname` segments are ordinary script plugins that ship
with GPY. Their sources are `plugins/username` and `plugins/hostname` in the
repository.

- **Where they live.** Discovery reads the bundled root from
  `$GPY_BUNDLED_PLUGIN_DIR`, default `$XDG_DATA_HOME/gpy/plugins`
  (`~/.local/share/gpy/plugins`). A user plugin with the same id in `plugins/`
  overrides a bundled one.
- **How they get there.** Release archives (`gpy-release.tar.gz`,
  `gpy-release.zip`) and `gpy-shell-files.tar.gz` carry `plugins/`, and the
  Homebrew formula installs it under `share/gpy/plugins`. `gpy setup` (run by
  `install.sh`, `install-oneline.sh`, `install-dev.fish` and by hand after a
  Homebrew install) replaces `plugins` in the data root, the default bundled
  root, with the source's `plugins/` tree and clears the group and world write
  bits, because script segments refuse a script that others can write (see
  [Trust](#trust)). When the source already is the data root (the installers'
  layout), setup only clears the write bits. `gpy uninstall` removes that
  directory. Neither writes to `$GPY_BUNDLED_PLUGIN_DIR`: it must point at a
  directory that already holds the plugins, and `gpy doctor` says so when they
  are missing there.
- **Settings.** Both are configured under `config.toml`
  `[plugin.hostname]` (`show_always`, `trim_at`) and `[plugin.username]`
  (`show_always`), not in the theme.
- **Styling.** Theme `[segments.hostname]` / `[segments.username]` take the
  usual style keys plus per-variant keys: `<variant>_bg_color`,
  `<variant>_text_color` and `<variant>_icon` (for example `ssh_icon` for the
  hostname's `ssh` variant, `root_icon` for the username's `root` variant).
  They take no `format`.

## Script Segments

A plugin with `entry_type = "script"` provides, for each segment in
`provided_segments`, a manifest at `<plugin-root>/segments/<segment>.toml` and
a POSIX `sh` script it names. No `.fish` file is needed.

`gpy prompt` resolves every enabled script segment (see
[Resolution](#resolution)) and runs it with the [runner](#runner), for Bash, Zsh
and Fish alike. JSON schema:
[`gpy-agent/schemas/script-segment-manifest.json`](../../gpy-agent/schemas/script-segment-manifest.json).
Implementation: `gpy-agent/src/plugin/script.rs`, `settings.rs` and
`gpy-agent/src/theme/export/script_segments.rs`.

```toml
# segments/k8s.toml
description = "Kubernetes context"
command = "bin/k8s.sh"           # inside the plugin root, run by /bin/sh
inputs = ["is_ssh"]              # GPY_IS_SSH; no `pwd`, so session scope
env = ["KUBECONFIG"]             # forwarded and part of the cache key
ttl_secs = 5                     # default 5; 0 runs on every due prompt
timeout_ms = 300                 # default and maximum 500
require_env = ["KUBECONFIG"]

[settings.style]
type = "string"
default = "bold"
choices = ["bold", "dim"]
description = "Text weight"
```

### Fields

| Field | Type | Default | Rule |
|---|---|---|---|
| `command` | string | required | Path relative to the plugin root, without `..`; must be a regular file inside the root after symlinks, at a UTF-8 path without control characters, and pass the [ownership rule](#resolution). Run by `/bin/sh`. |
| `description` | string | none | Shown by `gpy plugin validate`. |
| `inputs` | array | `[]` | Public shell values, below. Only declared inputs are set and keyed. |
| `env` | array | `[]` | Extra variables forwarded to the script and keyed in the cache. Names match `^[A-Za-z_][A-Za-z0-9_]*$` (ASCII); `GPY_*` is reserved. |
| `ttl_secs` | integer | `5` | `0`–`31536000`. Seconds a result is reused; `0` runs the script on every due prompt. |
| `timeout_ms` | integer | `500` | `1`–`500`: an author may only lower it. |
| `require_files` | array | `[]` | Every name must exist as a file in the working directory or an ancestor. On Linux the search stops at the mount that holds the working directory; on macOS it goes up to `/`. |
| `require_folders` | array | `[]` | Every name must exist as a folder in the working directory or an ancestor, with the same stop as `require_files`. |
| `require_extensions` | array | `[]` | Every extension (no leading dot) must match a file in the working directory itself. A dotfile never matches. |
| `require_env` | array | `[]` | Every variable must be set and non-empty. |
| `require_command` | string | none | A script, like `command`, that must exit 0. It runs last, only after the other conditions hold, under the same runner and deadline. |
| `settings` | table | `{}` | Typed settings, below. |

Every `require_*` condition must hold (all of them, unlike Starship's
`detect_*`, where any one is enough). The file, folder and extension
conditions are checked in a child process with a 30 ms deadline; a timeout
hides the segment for that prompt. Unknown keys, duplicate list entries and
invalid names are load errors that name the file and key.

### Inputs: public shell state

| Input | Variable | Value |
|---|---|---|
| `pwd` | `GPY_PWD` | The shell's working directory. Declaring it also runs the script there and makes the cache per folder. |
| `is_root` | `GPY_IS_ROOT` | `1` as root, else `0`. |
| `is_sudo` | `GPY_IS_SUDO` | `1` inside a `sudo` session, else `0`. |
| `is_ssh` | `GPY_IS_SSH` | `1` over SSH, else `0`. |
| `cmd_duration` | `GPY_CMD_DURATION` | The last command's duration in milliseconds; empty before the first command. |
| `prompt_icons` | `GPY_PROMPT_ICONS` | The glyph mode: `nerd` (Nerd Font icons) or `ascii`. |

The names are the shells' own state variables (`__gpy_is_root`,
`__gpy_is_sudo`, `__gpy_is_ssh`, `__gpy_cmd_duration`, `__prompt_icons`)
without their private prefix.

**Cache scope** follows from `inputs`: without `pwd` a result is reused for
the whole shell session (while the declared inputs, `env` values and settings
are unchanged, and for at most `ttl_secs`); with `pwd` it is reused per
folder. There is no device-wide scope and no cache file. A segment runs at
most once per command: on the first prompt, after a command, or when the
working directory changed, and never on a repaint.

### Settings

`[settings.<key>]` declares a typed setting. Keys match `^[a-z_][a-z0-9_]*$`
(at most 64 bytes); `ttl_secs` and `timeout_ms` are reserved.

| `type` | Fields | Script sees |
|---|---|---|
| `bool` | `default` | `true` / `false` |
| `int` | `default`, optional `min`, `max` (inclusive) | the decimal number |
| `string` | `default`, optional `choices` | the string (no control characters) |

Each declaration may have a `description`. A default outside the range or
choices, `min` above `max`, or a repeated choice is a load error naming
`settings.<key>`. The value reaches the script as `GPY_OPT_<key>`. Users
override `ttl_secs`, `timeout_ms` (lower only) and any declared setting in
`config.toml` under `[plugin.<segment>]`, with the same checks; `gpy config
get/set/list` reach them as `plugin.<segment>.<key>` (see the
[configuration reference](../user/configuration-reference.md#pluginsegment)).
Settings never go in the theme.

### Output protocol

- Line 1 is the segment text. Empty output hides the segment.
- Line 2, optional, names a colour variant matching `^[a-z0-9_]{1,32}$`. The
  theme styles it with `<variant>_bg_color` and `<variant>_text_color` in
  `[segments.<segment>]`; an unknown or unstyled variant uses the segment's
  colours.
- More than 4096 bytes of output hides the segment.
- NUL is unsupported: output after the first NUL is undefined.
- C0 controls and DEL are stripped. Output that still holds a C1 control
  (U+0080 to U+009F) hides the segment. The cache holds this text unescaped;
  it is escaped for the shell each time it is drawn.
- stderr is discarded. A non-zero exit hides the segment.

GPY draws the colours, caps and separators: a script segment is a pill styled
by `[segments.<segment>]` (`icon`, `bg_color`, `text_color`, `open`, `close`
and the variant colours). A segment uses only the styles in its own section,
even when another section or a built-in's colours name the same value below.
The theme's `format` templates are not available to script segments.

Segment and variant names both allow `_`, so two theme sections can set the same
internal variable (segment `a` with an `open` cap and segment `a_open` with an
`icon`). Theme validation rejects such a theme and names both fields, and the
prompt skips the section that comes later in sorted order.

### Environment and process rules

- **Environment.** The script starts from a clean environment: `PATH`
  (without empty, `.` or other relative entries), `HOME`, `USER`, `LOGNAME`,
  `LANG`, every set `LC_*`, `TERM`, `TZ` and
  `TMPDIR` (each only when set), plus each declared `env` name that is
  exported by the interactive shell (an empty value is passed, an unset or
  unexported name is not), plus the `GPY_*` inputs and `GPY_OPT_*`
  settings the runner sets. Nothing else is
  passed: no credentials, `SSH_AUTH_SOCK` or exported shell functions unless
  declared, and a `GPY_OPT_*` exported by the user never reaches it. `/bin/sh`
  itself adds `PWD`, `SHLVL` and `_`. A `require_command` script gets the same
  environment and the same process rules as `command`.
- **How it starts.** The interpreter runs as `sh -c PROLOGUE SCRIPT` with an
  empty environment (`exec -c`): the prologue reads the `export NAME='value'`
  lines on descriptor 3, closes it, and sources the script, so `$0` is the
  script path as with `sh SCRIPT`. Values are never in any argv; only the
  names travel as arguments of the runner.
- **Working directory**: the plugin root, or the shell's directory when `pwd`
  is declared (folder scope). For folder scope the runner gets an empty
  directory argument and keeps the working directory it inherited, so `$PWD`
  never appears in an argv.
- **stdin** is `/dev/null`; the script never gets the terminal.
- **Process group.** `require_command` and `command` run one after the other
  in one process group, under one deadline. On timeout or Ctrl-C the group
  gets TERM, then CONT, then KILL after a 50 ms grace (or as soon as the
  script exits). Processes the script leaves behind after a normal exit get
  TERM and CONT, then KILL within the grace. A `setsid` or daemonizing
  escapee is outside this guarantee; do not start background jobs.
- **Timeout.** All due segments of one prompt start together and each is
  killed `timeout_ms` (at most 500) after that shared start, so the run takes
  at most 500 ms plus the grace. A timed-out segment is hidden for that
  prompt. The runner takes at most 40 due segments per prompt; the rest stay
  hidden.
- **Results.** A non-zero exit, a failed `require_command` and output holding
  a C1 control hide the segment, and that empty result is cached for
  `ttl_secs` like a success. A timeout, over-cap output or Ctrl-C hides it
  without caching. A failed trigger hides it and drops its cache entry.
- **Circuit breaker.** Each segment has two counters: consecutive scan
  timeouts and consecutive run failures (timeout or over-cap output). When
  either reaches two, the segment is disabled for that shell, with one line
  on stderr (`gpy: script segment <name> disabled for this shell after <N>
  failures (timeout or output over 4096 bytes)`, the same in every shell). A completed scan resets the scan counter, a successful run the
  run counter; the reload doorbell or a new shell resets both, and so does a
  replaced or edited script (`command` or `require_command`), which the next
  command runs again. Ctrl-C, a non-zero exit and a failed `require_command`
  do not count.

### Resolution

Before it runs anything, `gpy prompt` resolves each script segment named in
`ui.enabled_segments`, in that order. A built-in name, a name no script plugin
provides and a second spelling of a resolved token are skipped. Resolution
repeats the containment and ownership checks and applies `[plugin.<segment>]`. A
segment that fails either, or has a control character in a path, version or
setting, is left out (one debug log line) and never runs.

**Ownership rule.** `plugin.toml`, `segments/`, every `segments/<name>.toml`,
the script and every directory from it up to the plugin root must be owned by you
or root and not be group- or world-writable (fix with `chmod go-w`). No ancestor
of the root may let another user replace it, since that user could then run
code as you on every command; the error names the ancestor. A symlinked plugin
root is judged by the location it points to. Discovery, `gpy plugin validate` and
resolution all apply the rule. The exact ancestor and macOS ACL rules are in the
[security model](security-model.md#script-segment-mechanism).

The interpreter is `/bin/sh`, or on macOS the shell that
`/private/var/select/sh` links to when it passes the same ownership checks.

### Trust

A script runs as you, once per command that passes its triggers, including in
untrusted directories whose names and files it receives through `pwd`.
Install a script plugin only if you would trust it as a shell startup file.

Containment is enforced at [resolution](#resolution), and the runner runs the
resolved path as is. See
[SECURITY.md](../../SECURITY.md#script-segment-trust-model) for the full model.

### Runner

There is one runner, `gpy-agent/src/prompt/g_runner.bash`, embedded in the
`gpy` binary. `gpy prompt` runs it for every shell in one Bash child per due
prompt (the combined scan-and-batch entry point `__gpy_g_scan_batch`, so the
trigger scan and the batch run share that child): the first Bash 4 or later
on `PATH`, else `/bin/bash`, resolved once per shell. `gpy doctor`'s trial
run applies the same rules, and
`tests/bash/script_runner_conformance.test.bash` holds the two to the same
verdicts and environment. With no Bash at all, script segments are disabled
(one warning, shown only with `GPY_DEBUG`).

- **Order.** `require_env` (no fork), then
  `require_files`/`require_folders`/`require_extensions` in one scan child,
  then the cache, then `require_command` in the run itself. A repaint (Fish
  SIGURG, Zsh `reset-prompt`, a Bash redraw) reuses the stored text.
- **Trigger scan.** Names are matched literally, never as globs. Files and
  folders are looked up in the working directory and its parents through
  `../` paths, so the search follows physical parents (not a symlinked
  `$PWD`'s logical ones); on Linux it stops at the mount holding the
  directory. Extensions must match a regular file in the working directory.
  The scan child has 30 ms, then SIGKILL.
- **Cache in the session file.** `gpy prompt` keeps each shell's results,
  trigger state and breaker counters in
  `<runtime>/refresh-throttle/<pid>.scripts`, removed when the shell exits.
  A new shell at the same PID (`exec`, a recycled PID) draws another instance
  token when the integration loads and starts empty, and a shell's first
  prompt removes the files of shells that are gone without running their exit
  hook.
  A result is keyed by the segment's static cache key plus the current values
  of the declared inputs and `env` names and expires after `ttl_secs` (`0` =
  no cache). Ages come from the `gpy` binary's wall clock (seconds since the
  epoch); a result stamped in the future, after the clock stepped back,
  expires. A replaced or edited script also drops the cached result, so a
  reinstall of the same version shows on the next command. A helper file the
  script sources is not watched: reinstall the plugin after editing one.
- **Ctrl-C** ends a run at once with a Bash 4 or later runner. `gpy prompt`
  gives the runner child the terminal as stdin, so the child is in the
  foreground group and gets the INT (the scripts still get `/dev/null`). With only `/bin/bash`
  3.2 (stock macOS), Ctrl-C ends the run at the script's timeout; the run
  still ends and the group is killed. Ctrl-C never counts toward the breaker.

## Segment Ordering Semantics

`ui.enabled_segments` is authoritative.

Behavior:
- Built-in segments keep their canonical order when toggled
- Plugin segments are appended and preserve user-config order

## First-Party vs Community Plugins

`gpy-core` lists the built-in segments for `gpy plugin list`; it runs no plugin
code. `username` and `hostname` are not part of it: they are
[bundled script plugins](#bundled-plugins).

## Guidance for Community Authors

Recommended:

- always set `min_gpy_version`
- keep plugin ids and segment ids stable once released
- treat segment ids as user-facing configuration API
- document the colour variants your script prints, so themes can style `<variant>_bg_color` and `<variant>_text_color`

Avoid:

- depending on undocumented shell variables
- assuming bundled first-party metadata implies an external plugin package exists
- overloading one plugin with unrelated segment ids unless they clearly belong together

## Example Plugins

[`docs/dev/examples/plugins/`](examples/plugins/) holds script plugins you can
install with `gpy plugin install <dir>` (it fixes ownership and modes for the
script trust check); each passes `gpy plugin validate`:

| Plugin | Segment | Teaches |
|---|---|---|
| [`k8s-context`](examples/plugins/k8s-context/) | `k8s` | A segment that is not built in. `env = ["KUBECONFIG"]` and no `pwd`, so the result is cached once per session; reads the kubeconfig instead of running `kubectl`; prints the variant `prod`. |
| [`username-example`](examples/plugins/username-example/) | `whoami-user` | The `is_root` input and the `root` variant. |
| [`hostname-example`](examples/plugins/hostname-example/) | `host-name` | A typed setting (`trim_at` as `GPY_OPT_trim_at`) and the `is_ssh` input. |

All use a `ttl_secs` of 5. A long TTL hides changes (a context switch shows up
only after the TTL), so raise it only for a value that really is static.

## Authoring Script Plugins

`gpy plugin new <id> [--segment <segment>]` writes `plugin.toml`,
`segments/<segment>.toml` and `bin/<segment>.sh`. The script is POSIX `sh`: it
declares what it reads in `inputs` and `env`, starts no background jobs,
prints at most 4 KiB and exits fast.

`gpy plugin validate <path-or-id>`:

- parses each segment manifest against the published schema and checks that
  `command` and `require_command` stay inside the plugin root;
- lints each script with `shellcheck -s sh`, else `dash -n`; macOS `sh -n` is
  not used because it is Bash 3.2 and accepts bashisms. A failure fails the
  validation. When neither tool is installed, a warning says the script was
  not linted;
- prints each segment's description, command, inputs, env, cache scope and
  times;
- warns about `$VAR` uses the manifest does not provide. The scan is
  heuristic (quoting is tracked, `eval` and indirect expansion are not) and
  never fails validation.

`gpy plugin list` shows each script segment's cache scope, `ttl_secs`,
`timeout_ms` and description. `gpy doctor` runs each enabled script segment
once with the runner's rules (clean environment, working directory, the
`timeout_ms` kill) and prints the run time and result; it does not evaluate
the `require_*` triggers or use the cache. Check a theme with
`gpy theme validate [theme-name-or-path]`.
