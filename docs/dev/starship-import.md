# Starship Importer

`gpy theme import <starship.toml>` converts a [Starship](https://starship.rs/) configuration
into a GPY palette and prompt theme.

## CLI reference

```
gpy theme import <path/to/starship.toml> [--name <name>] [--force] [--stdout] [--apply-layout]
```

| Flag | Description |
|---|---|
| `<path>` | Required. Path to the source `starship.toml`. |
| `--name <name>` | Base name for the emitted artifacts. Defaults to the file stem (e.g. `starship` from `starship.toml`), then `starship-import` if the stem is empty. |
| `--force` | Overwrite existing files of the same name, or intentionally shadow a builtin/plugin theme or palette of that name. |
| `--stdout` | Print both artifacts to stdout (with `# ---- palette ----` / `# ---- theme ----` headers) instead of writing files. Useful for inspection. Cannot be combined with `--apply-layout`. |
| `--apply-layout` | Also write the derived `enabled_segments` order into the active `config.toml`. Default: print the suggested order only. A source without a top-level `format` has no derived order, so nothing is suggested or written, unless it disables a module GPY draws by default (see [Layout](#layout)); a `format` that names no GPY segment derives an empty list. |

### Output (normal mode)

Two files are written to the user config directories:

```
~/.config/gpy/palettes/<name>.toml
~/.config/gpy/themes/<name>.toml
```

The command then prints how to activate them and the suggested segment order.
Run both commands, palette first: `gpy theme use` validates the theme against
the active palette, so a theme that uses imported colors fails if that palette is
not active yet.

```bash
gpy palette use <name>
gpy theme use <name>
```

To adopt the segment order too, paste the printed `enabled_segments` line into
`~/.config/gpy/config.toml` or re-run with `--apply-layout`.

## Module mapping

The importer translates Starship modules to GPY segments. Modules that have no
GPY equivalent are skipped with a warning.

Every segment starts from the builtin `starship` preset
(`config/themes/starship.toml`), which encodes Starship's default rendering.
A module the source configures replaces what Starship's own keys control (the
`format`, `min_time` for `cmd_duration`, and the `staged`/`modified`/`untracked`/
`conflicted` symbols of `git_status`); everything Starship has no key for
(colors, `show_counts`) keeps the preset's value, so a partial
`[git_branch]`, `[git_status]`, `[directory]` or `[cmd_duration]` table does not
reset the rest of its segment. A module the source leaves out keeps the preset's
look. Where a module sets no `style`, Starship's default applies (`bold cyan`
directory with a `red` read-only marker, `bold yellow` duration, `bold purple`
git branch, `bold red` git status, `bold dimmed green` hostname). For example, a `starship.toml` that only
sets `[character]` still imports the default git, directory, duration,
hostname, username, and language formats. The preset's `[ui]` and
`[ui.recommended]` are not copied.

| Starship module(s) | GPY segment | Notes |
|---|---|---|
| `directory` | `directory` | `format`, `style`, `read_only`, `read_only_style` → GPY `format`. `truncation_symbol` and `truncate_to_repo` → `ui.recommended.directory`. `$style` is inlined with the module's literal style value (default `bold cyan`; `read_only_style` defaults to `red`). `truncation_length` → `ui.recommended.directory.truncation_length` (1–255, else a warning); `0`, which Starship documents as "do not truncate", → `display = "full"` instead of a length. |
| `git_branch` + `git_status` + `git_state` | `git` | One composed `format`; see [Git modules](#git-modules). |
| `cmd_duration` | `duration` | `min_time` (ms) → `show_if_exceeds_ms`; `show_milliseconds`; `format` / `style` → GPY duration `format`. |
| `character` | `character` | `success_symbol` / `error_symbol` (e.g. `[❯](bold green)` or `[➜](bold green) `) → GPY `success_symbol`, `error_symbol`, `success_color`, `error_color`, `format`. Text around the styled group is kept in the symbol (`➜ `); bold maps to `[$symbol](bold $style) `. A symbol that is not exactly one styled group (e.g. two groups with different styles) keeps the default symbol and emits a `LossyMapping` warning naming the raw value. |
| `rust`, `python`, `nodejs`, `golang`, `java`, `ruby`, `php`, `swift`, `elixir`, `c`, `cpp`, `csharp`, `erlang`, … | `language` | Starts from the preset's language theme (format `via [$symbol( v$version)]($attr fg:$color) `, per-language colors, symbols, `enabled_languages`). Per-language `style` → palette entry, `{lang}_bg_color` and `{lang}_style` ([below](#per-language-style-attributes)). GPY has one shared language format, so a style's `bg:` color and a module's own `format` are dropped with a `LossyMapping` warning. A per-language `symbol` is not transferred ([What is lossy](#what-is-lossy)). |
| `time` | `clock` | `format` / `style` → GPY clock `format` (default `at [$time](bold yellow) `). `time_format`, else `%r` with `use_12hr = true`, else `%T`, → `time_format` (`"12"` for `%I`, `%l`, `%p`, `%P`, `%r`; otherwise `"24"`), `show_seconds` (`%S`, `%T`, `%r`, `%X`) and `show_leading_zero` (off for `%k`, `%l`, `%-H`, `%-I`). Only `%T`, `%R`, `%r`, `%H:%M`, `%H:%M:%S`, `%I:%M %p` and `%I:%M:%S %p` (also with `%-H` / `%-I`) are reproduced; any other format warns. Colors keep the preset's value. Starship's `time` is off by default (`disabled = true`), so it is imported, and kept in the layout (also when it comes from `$all`), only when `[time]` sets `disabled = false`; otherwise it is left out with a warning when the source names it. |
| `username` | `username` (script segment) | `style_user` → the pill's `text_color`/`bg_color` (default `bold yellow`); `style_root` → `root_text_color`/`root_bg_color` (default `bold red`). `format` has no equivalent: warning `format is not available to script segments; drawn as a pill`. `show_always = true` warns with the command to run: `gpy config set plugin.username.show_always true`. |
| `hostname` | `hostname` (script segment) | `style` → the pill's `text_color`/`bg_color` (default `bold dimmed green`); `ssh_symbol` → `ssh_icon` (Starship's default `🌐 ` when unset). `format` warns as for `username`. `ssh_only = false` and a `trim_at` other than `.` warn with the `gpy config set plugin.hostname.…` command, since a theme cannot hold them. |
| any module with `disabled = true` | — | Skipped with a warning (`module 'X' is disabled ...`) and left out of the layout. |
| `line_break` | — | Not a segment and never warned about, disabled or not: it sets the theme's `two_line` (see [Layout](#layout)). |
| `kubernetes`, `aws`, `docker_context`, `package`, `memory_usage`, `battery`, custom modules, and everything else | — | Skipped with a warning: `module 'X' has no GPY equivalent; omitted from layout`. |

### Git modules

- The `format` follows Starship's order: branch, state, status. `$all_status`
  and the per-flag variables become GPY `$status`.
- A module contributes only if Starship would draw it: it is not `disabled`, and
  there is no top-level `format`, or the `format` names it or `$all`. With only
  one of `git_branch` and `git_status` present, the other uses Starship's default
  `format` and `style`. A source that draws neither of them nor `git_state` keeps
  the preset's git format. With all three disabled, the layout leaves `git` out.
- `git_branch` `symbol`: Starship's default (glyph plus a space) keeps `$symbol`
  and re-adds the space; any other symbol is inlined as written.
- `git_status` `staged`, `modified`, `untracked` and `conflicted` become
  `staged_icon`, `unstaged_icon`, `untracked_icon` and `conflicts_icon` when they
  are plain text (a symbol with `$count` or styling warns and is skipped).
  `ahead`, `behind`, `diverged`, `up_to_date`, `stashed`, `renamed`, `deleted`,
  `typechanged`, `worktree_*` and `index_*` have no theme slot and produce one
  lossy warning.
- `git_state` (a module table, or `$git_state` in the top-level `format`) becomes
  GPY `$state` (`REBASING 3/5`, drawn only mid-operation) in the module's
  `style`. Its `format` and per-operation labels are not carried over (warning).

## Layout

The top-level keys that shape the prompt as a whole map onto the theme's `[ui]`:

| Starship | GPY | Notes |
|---|---|---|
| `add_newline` | `ui.add_newline` | Defaults to `true` when absent. |
| `format` referencing `$line_break` or `$all`, or no `format` at all | `ui.two_line = true` | Starship's default layout is two-line. `[line_break] disabled = true` makes it `false`. Escaped references (`\$line_break`) do not count; otherwise `two_line = false`. |
| `format` | `enabled_segments` | Printed as a suggestion, or written with `--apply-layout`. Module references are mapped through the table above; modules without a GPY segment are skipped with a warning. A segment is listed only when one of its modules is enabled. |
| no `format`, and `disabled = true` on `directory`, `cmd_duration`, `time`, a Git module or a language module | `enabled_segments` | Derived as for `format = "$all"`, Starship's default. A disabled `username`, `hostname` or `line_break` alone derives nothing, and neither does `time` being off by default. |

`$all` stands for GPY's default order (`clock`, `duration`, `language`,
`directory`, `git`), not Starship's, and, as in Starship, leaves out every module
the `format` names elsewhere. `username` and `hostname` come first when the source
has their tables and does not disable them.

## Style translation

Starship encodes color in `style` fields and inline `($style)` references.
GPY's template grammar accepts the same token vocabulary (`bold`, `fg:`, `bg:`,
named/hex/256-index colors, `prev_bg`, and `prev_fg`, which renders as the terminal default
in the live prompt because only `prev_bg` is transferred), so the importer:

1. Replaces `$style` and `$*_style` references in `format` strings with the
   module's literal style value (e.g. `style = "bold purple"` → `(bold purple)`).
2. Drops Starship format variables not in GPY's vocabulary for that segment,
   with a warning per dropped variable name.
3. Passes all other tokens through unchanged — escapes (`\[`, `\]`) and
   conditional groups `(...)` use the same grammar on both sides.

Palette-alias names inside `format`-inlined styles survive as bare color names;
the emitted palette defines them and the renderer resolves them. Language and
character colors are different: GPY stores them as concrete `ColorSpec` values,
so the importer reads the style with the template engine's own `parse_style`
(`fg:`/`bg:` prefixes, case-insensitive tokens) and resolves an alias through the
selected `[palettes.*]` table at import time (`peach` → `#fab387`). A palette
entry that shadows a builtin color name (`red = "#f38ba8"`) is not applied.
A character style's `bg:` color is carried into the shared character `format`
when the success and error styles agree on it; otherwise it is dropped with a
`LossyMapping` warning.

#### Per-language style attributes

A Starship language `style` carries a color plus optional attributes (e.g.
`[java] style = "red dimmed"`). The importer splits them:

- the **color** token → `{lang}_bg_color` (the `$color` source), and
- the **attribute** tokens → `{lang}_style`, exposed in the language `format` as
  `$attr` (composed as `($attr fg:$color)`). When the attributes are exactly
  `bold` (the renderer default) no `{lang}_style` is emitted; a bare-color style
  emits `{lang}_style = ""` to suppress the default.

Every shell draws all supported attributes: `bold`, `dimmed`, `italic`,
`underline`, `blink`, `inverted`, `hidden` and `strikethrough`.

## Palette emission

The importer determines the active Starship palette from the top-level
`palette = "x"` key and the corresponding `[palettes.x]` table. Each
`name → value` pair is color-validated; invalid values are dropped with a
warning. Colors discovered from module `style` fields (language colors) are
merged into the same palette so the emitted artifacts are self-contained; on a
name collision (a source color called `rust`) the source palette wins.
Palette roles that the preset's language colors reference (`orange`,
`bright_magenta`, `bright_green`, …) are added with the `starship` palette's
values when the source palette does not define them.

If the source defines no palette (no `palette =` key), the importer emits a
palette from discovered colors only and warns:

```
source defined no palette; emitting colors discovered from modules only
```

## Warnings and lossy imports

Warnings are printed grouped to stderr after the import, with a final summary
line. The command exits 0 even on a lossy import.

Warning categories:

| Category | Meaning |
|---|---|
| **Unsupported modules** | Starship module has no GPY equivalent; omitted from layout. |
| **Unrepresentable options** | Option cannot be expressed in a GPY artifact (e.g. no palette defined, palette reference with no matching table). |
| **Invalid colors** | A color value failed validation and was dropped from the palette. |
| **Lossy mappings** | Construct maps only approximately (e.g. per-language symbol overrides, `git_state` integration, fine-grained `time_format`). |

Example stderr output:

```
Unsupported modules:
  - module 'kubernetes' has no GPY equivalent; omitted from layout
Lossy mappings:
  - language rust: per-language symbol is set in [language.icons] config, not the prompt theme; not transferred
imported with 2 warning(s)
```

## What is lossy

These Starship constructs cannot be fully represented in a GPY artifact:

- **Per-language symbols** (`symbol = " "` in `[rust]`, etc.): the importer
  does not transfer yours and drops the preset's symbol for that language, with a
  warning. Set it yourself with `gpy config set language.icons.rust "<glyph>"`,
  or as `rust_symbol` under `[segments.language]` in the theme, which wins over
  the config.
- **`git_state`** — GPY draws its own `$state` text (`REBASING 3/5`); the
  module's `format` and per-operation labels (`rebase`, `merge`, ...) are not
  carried over and produce a lossy warning.
- **`remote_branch` / per-flag git variables** — Starship's fine-grained git
  status variables are collapsed into GPY's `$status` token.
- **Fine-grained `time_format`** — arbitrary strftime strings are reduced to
  hour style, seconds and leading zero; formats GPY cannot reproduce produce a
  warning.
- **Right prompt** — `right_format` is not imported: GPY renders one
  left-aligned prompt, and a non-empty `right_format` produces a warning.
- **Custom modules**, **conditional visibility rules** — out
  of scope; each unsupported module produces an "unsupported" warning.

## Error handling

| Situation | Behavior |
|---|---|
| Source file not found or unreadable | Hard error; non-zero exit. |
| Invalid TOML in source file | Hard error with parse location; non-zero exit. |
| Output files exist without `--force` | Error listing conflicting paths and suggesting `--force`; non-zero exit. |
| Name matches a builtin or plugin theme/palette without `--force` (e.g. the default name `starship` from `starship.toml`) | Error naming the shadowed artifact and suggesting `--name <other>` or `--force`; nothing is written; non-zero exit. |
| Per-construct translation problems | Warning collected; import continues; exit 0. |

## Migrating from Starship

The imported theme approximates your Starship look. Palette-alias colors (e.g.
`mauve`, `frost`) resolve at render time through the active palette, so activate
both. For the full walkthrough, see
[Migrating from Starship](../user/migrating-from-starship.md).
