<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Theme Customization

A theme sets the prompt's layout, icons and separators. A palette sets its colors. Browse them all in the [gallery](gallery.md), then switch with one command.

## Quick swaps via CLI

```bash
gpy theme use starship     # change the layout, keep your colors
gpy palette use nord       # change the colors, keep your layout
```

Both commands update `config.toml` and reload the running agent. To see what is installed and what is active:

```bash
gpy theme list             # the active one is marked with *
gpy theme show             # print the active theme name
gpy palette list
gpy palette show
```

The built-in themes are `default`, `starship` and `text`. `text` needs no patched font; see [Switch to Nerd Font icons](configuration-examples.md#switch-to-nerd-font-icons) for the font side.

### Apply a theme's recommended settings

A theme can recommend a segment list, directory display, language detection mode and palette. `gpy theme use <name>` leaves your settings for these alone and tells you what it would change. Add `--force` to apply them:

```bash
gpy theme use starship --force
```

`--force` overwrites your current values and prints each change as `old → new`, for example `ui.palette: nord → starship`. To undo one, set the old value with `gpy config set`, or use `gpy enable`/`gpy disable` for the segment list. It never changes `ui.show_icons`, which `gpy setup` detects.

`gpy theme use` first checks the theme's format templates against the palette that will be active. If one fails, for example because it names a color the palette lacks, the command stops and `config.toml` stays as it was.

`gpy palette use` makes a similar check of the active theme, but only warns about each segment it cannot draw and then switches anyway.

## Precedence and where to start

| You want | Use |
|---|---|
| Different colors, same layout | [A palette](#palettes-as-the-color-layer) |
| A built-in look, complete | [`gpy theme use <name> --force`](#apply-a-themes-recommended-settings) |
| A few changes to an existing theme | [An overlay](#recommended-an-overlay) |
| Your Starship prompt | [`gpy theme import`](#already-using-starship) |
| A theme that GPY upgrades never change | [A full copy](#your-copy-of-a-builtin-theme-after-an-upgrade) |

When several themes share a name, yours in `~/.config/gpy/themes/` wins, then a plugin's, then the built-in one.

## Recommended: an overlay

An overlay is a theme file that extends another theme and holds only your changes. Everything else comes from the base theme, including fixes to it when you upgrade GPY.

### Light hand-editing

Create an overlay of the default theme, or name another base (built-in, plugin, or your own) with `--from`:

```bash
gpy theme new mytheme
gpy theme new mytheme --from starship
```

The command writes `~/.config/gpy/themes/mytheme.toml` and prints its path, the theme it extends and the activation command. The new file holds one line:

```toml
extends = "starship"
```

Open it, add the keys you want to change, then check and activate it:

```bash
$EDITOR ~/.config/gpy/themes/mytheme.toml
gpy theme validate mytheme
gpy theme use mytheme
```

Tables merge key by key, so `[segments.clock]` with one `time_format` line keeps every other clock key of the base. To remove a key of the base, list it in `unset`:

```toml
extends = "starship"
unset = ["segments.character.format"]
```

A theme name may use ASCII letters, digits and `.` `_` `+` `@` `-`, and may not start with `.`. If the base is a plugin's theme, the output names the plugin; your theme stops loading if you remove or disable it.

To customize a theme under its own name, run `gpy theme save` while it is active. With `starship` active this writes `starship.toml` with `extends = "starship"`, after asking you to confirm (`--yes` skips the question). It still receives the built-in theme's updates.

### Common small edits

Each snippet goes in your overlay file, except the `gpy config set` command.

#### Change a segment's icon

```toml
# before
[segments.duration]
icon = "󰑧"

# after
[segments.duration]
icon = "⏱"
```

#### Recolor a segment

```toml
[segments.directory]
bg_color = "#1d3557"
text_color = "#f1faee"
```

[Color values](#what-a-palette-actually-does) lists what a color key accepts.

#### Change the prompt symbol

```toml
[segments.character]
success_symbol = "λ"
success_color = "cyan"
```

`error_symbol` and `error_color` apply after a failed command. Shells that draw the symbol themselves, for example while the agent is down, use the same values. Root has its own symbol: `root_prompt_icon` and `root_prompt_color` under [`[ui]`](#theme-ui-keys).

#### Change the read-only marker

`$read_only` in a directory format shows when you cannot write to the working directory:

```toml
[segments.directory]
format = "[$path]($style)[ $read_only](red)"
read_only_icon = "RO"
```

Without `read_only_icon` the marker is 🔒. With `ui.show_icons = false` it is `ro`, which also replaces a Nerd Font `read_only_icon`.

#### Turn icons on or off

```bash
gpy config set ui.show_icons false
```

This setting lives in `config.toml` and applies to whichever theme is active.

Icons set in a theme (`[segments.git]` `*_icon`, `[segments.language]` `<lang>_symbol`) win over `[git.icons]` and `[language.icons]` in `config.toml`. To change one of those, set it in an overlay.

#### Change the separators

Separators are theme keys: `[ui.segment_open]` and `[ui.segment_close]`, or a segment's own `format`. `config.toml` has no `ui.delimiter_style` or `ui.delimiters` key. See [Build a powerline-style prompt](configuration-examples.md#build-a-powerline-style-prompt) for a worked example.

## Format templates

The agent draws `clock`, `directory`, `duration`, `git`, `language`, `status` and the prompt character from a `format` string in the theme, so they look the same in every shell. This is the `status` format of the `default` theme, with one leading space inside the pill:

```toml
[segments.status]
format = "([$sep_open](fg:$bg bg:default))[ $symbol]($style)([$sep_gap]($style))([$sep_close](fg:$bg bg:default))"
```

- `$symbol` is the segment's icon. For `status` it is `ok_icon` or `fail_icon`, or `✔`/`✖` when unset (`ok`/`err` with `ui.show_icons = false`).
- `$style` and `$bg` come from the segment's `text_color` and `bg_color`. For `status` they come from the `ok_*` or `fail_*` keys, depending on the previous command's exit status.
- `$sep_open`, `$sep_gap` and `$sep_close` are the powerline caps. `$sep_open` is left out on the first pill in the prompt.
- `$duration` is the elapsed time, in a `duration` format only.

An icon is written as it is, so give it its own trailing space (`icon = "🌐 "`) if you want a gap. A missing icon then leaves no gap. The shipped `duration` and `git` formats add that space themselves with `($symbol )`, so a duration `icon` needs none.

### Hide or fall back

A `clock` or `status` format that renders to nothing hides the segment, and its neighbors close up. With `format = "([ $symbol]($style))"` and `ok_icon = ""`, the status pill appears only after a failed command.

Without a `format` for `status`, or when it fails to render, the shell draws a plain pill, so a broken template never hides the exit status. A failure also prints a warning naming the error. The plain pill always puts a space between the icon and the text, so an icon without a trailing space looks different there.

### Style `hostname` and `username`

These two are bundled script plugins. They have no `format` or `user_format` key; style their pills with colors and icons:

```toml
[segments.hostname]
bg_color = "blue"
text_color = "black"
ssh_icon = "🌐 "

[segments.username]
root_bg_color = "red"
root_text_color = "black"
```

`bg_color`, `text_color` and `icon` always apply. The per-variant keys `<variant>_bg_color`, `<variant>_text_color` and `<variant>_icon` apply while the plugin prints that variant: `ssh` for `hostname` over SSH, `root` for `username` as root. A `<variant>_icon` needs its own trailing space too.

`show_always` and `trim_at` are settings in `config.toml`, under `[plugin.hostname]` and `[plugin.username]`. See [Bundled `hostname` and `username`](configuration-reference.md#bundled-hostname-and-username).

## Validate a theme

```bash
gpy theme validate                # the active theme
gpy theme validate mytheme        # a theme by name
gpy theme validate ./mytheme.toml # a file
```

The command reports the failing field, the invalid value and how to fix it. It checks:

- TOML syntax, color values and icons.
- The `format` of `git`, `language`, `directory`, `duration`, `character`, `clock` and `status`, against the active palette.
- Style strings: `<lang>_style` keys and `[segments.git.git_style]` values. The error names the field, such as `segments.language.rust_style`.

Formats and style strings may not contain terminal control characters such as ESC, BEL or carriage return. A newline is allowed in a format. The agent strips any other control character from template text when it draws the prompt.

### Warnings

`gpy theme validate` and `gpy doctor` also warn about parts of a theme that load but do nothing or cannot be drawn. Warnings never fail validation:

- A key GPY does not read, such as a misspelled `segments.clock.time_fromat`.
- A `[segments.<id>]` section that no built-in segment or installed plugin provides, usually a typo such as `[segments.gitt]`.
- A `[segments.language]` color key that is not `<lang>_bg_color` or `<lang>_text_color`, such as `rust_bgcolor`.
- An enabled `directory`, `duration`, `git` or `language` segment with no `format`, which renders nothing. `unset = ["segments.git.format"]` causes this.
- A color key naming a color the active palette lacks, such as `orange`. The segment cannot be drawn with it; for a Git state or language color, only in that state or for that language.
- A control character in `staged_icon`, `unstaged_icon`, `untracked_icon`, `conflicts_icon` or `stash_icon` of `[segments.git]`. It is removed when the segment is drawn.
- An `unset` entry that names a key the base lacks, or `unset` in a file without `extends`.

## Other ways

### Palettes as the color layer

A palette recolors the prompt without touching its layout or format templates.

#### What a palette actually does

A theme's color keys (`bg_color`, `text_color`, `clean_bg_color` and so on) accept:

| Value | Example | Result |
|---|---|---|
| ANSI color name | `"red"`, `"bright_cyan"` | Looked up in the active palette. |
| Palette role | `"orange"`, `"brown"` | Looked up in the active palette. |
| ANSI index | `"0"` to `"255"` | The terminal's own color. |
| Hex | `"#1d3557"` | That color, whatever the palette. |
| `"transparent"` or `"default"` | | The terminal's default color. |
| `"match_bg"`, `"match_text"` | | The neighboring segment's background or text color, for delimiter colors. |

Every ANSI spelling works: `magenta` or `purple`; `bright_cyan`, `bright-cyan` or `brcyan`; and `gray` or `grey` for bright black. A hex value has exactly one `#`; anything else, such as `##112233`, fails validation.

GPY stores each color in one spelling (`bright-magenta` becomes `brmagenta`), so every shell and the agent read the same value.

The `default` theme uses names throughout, so a new palette recolors all of it. See [Apply a color palette to a theme](configuration-examples.md#apply-a-color-palette-to-a-theme) for the `config.toml` form.

#### Built-in palettes

`default`, `starship`, `nord`, `gruvbox-dark-medium`, `catppuccin-latte`, `catppuccin-mocha`, `catppuccin-macchiato` and `catppuccin-frappe`. The [gallery](gallery.md) shows each one. [Color Palettes](palettes.md) describes the color names and the file format for your own.

#### Validating a palette

```bash
gpy palette validate               # the active palette
gpy palette validate nord          # a palette by name
gpy palette validate ~/.config/gpy/palettes/mine.toml   # a file
```

#### Importing a base16/base24 scheme

Any [tinted-theming](https://github.com/tinted-theming) scheme file becomes a palette:

```bash
gpy palette import ~/Downloads/gruvbox-dark-hard.yaml --name gruvbox-hard
gpy palette use gruvbox-hard
```

The palette is written to `~/.config/gpy/palettes/<name>.toml`. [Importing a scheme](palettes.md#importing-a-scheme) covers the accepted file layouts, the default name and `--force`.

### Already using Starship?

`gpy theme import` converts a `starship.toml` into a matching theme and palette:

```bash
gpy theme import ~/.config/starship.toml --name my-prompt --apply-layout
gpy palette use my-prompt
gpy theme use my-prompt
```

[Migrating from Starship](migrating-from-starship.md) walks through the move. [Starship Importer](../dev/starship-import.md) lists the flags and how each module is translated.

### Your copy of a builtin theme after an upgrade

If a theme named `default`, `text` or `starship` stops loading or misses fixes after an upgrade, you may have a full copy of it in `~/.config/gpy/themes/`. A full file (one without `extends`) replaces the built-in theme of the same name and keeps its old keys. GPY 0.14 and earlier wrote such copies.

```bash
gpy theme diff starship             # '-' = only in the built-in, '+' = only in your copy
gpy theme migrate starship          # fix keys that GPY no longer reads
gpy theme rebase starship           # preview an overlay with only your changes
gpy theme rebase starship --write   # replace the copy with that overlay
gpy theme reset starship            # or drop the copy and use the built-in again
```

- Run `migrate` first if the copy does not load. It moves `show_always` and `trim_at` of `username` and `hostname` into `config.toml` (`[plugin.username]`, `[plugin.hostname]`), keeps values already set there, removes the `format` keys of those two segments, and checks that the result loads.
- `rebase` writes nothing without `--write`.
- `reset` moves the file to `starship.toml.bak`. Use it when you have no changes worth keeping.

`migrate`, `rebase --write` and `reset` all keep the original as a `.bak` file.

#### Make a full copy on purpose

Use `--full` for a theme that no longer follows its base and stays the same when you upgrade GPY:

```bash
gpy theme new mytheme --from starship --full
gpy theme save mytheme --full        # the same, from the active theme
```

The file is the base theme verbatim, or the merged result when the base is an overlay.

## Theme `[ui]` keys

These keys go in a theme file. `config.toml` has its own [`[ui]` table](configuration-reference.md#ui) with different keys.

| Key | Type | Default | Effect |
|---|---|---|---|
| `two_line` | bool | `false` | Puts the prompt character on its own line below the other segments. |
| `add_newline` | bool | `true` | Prints a blank line before each prompt. |
| `nerd_font_defaults` | bool | `true` | `false` leaves out the Nerd Font icons GPY adds on its own. |
| `root_prompt_icon` | string | `"!❯!"` | Prompt symbol shown when running as root. |
| `root_prompt_color` | color | `"red"` | Color of the root prompt symbol. |
| `prompt_open`, `prompt_close` | glyph table | none | Delimiters at the start and end of the whole prompt. |
| `segment_open`, `segment_close` | glyph table | none | Default delimiters around each segment. |
| `recommended` | table | none | Settings applied to `config.toml` only by `gpy theme use <name> --force`. |

The default is what a full theme gets when it leaves the key out. An overlay gets its base's value. `default` and `starship` set `two_line = true`, and `text` sets `nerd_font_defaults = false`; see [`config/themes/`](../../config/themes/).

`nerd_font_defaults = false` drops the branch glyph and the built-in language icons, so a language shows its name. Icons set in the theme, `[git.icons]` or `[language.icons]` are still drawn.

A glyph table such as `[ui.segment_open]` holds `icon` (required), `icon_color` (default `"white"`) and `bg_color` (default `"transparent"`).

`[ui.recommended]` accepts `enabled_segments`, `language_detection`, `palette` and a `directory` table with `display`, `truncation_length`, `truncation_symbol` and `truncate_to_repo`.

## Terms

- A **theme** is the prompt's structure: segment icons, separators and format templates (`~/.config/gpy/themes/<name>.toml`). `ui.theme` in `config.toml` is the file name without `.toml`.
- A **palette** is the set of named colors a theme uses (`~/.config/gpy/palettes/<name>.toml`). `ui.palette` is the file name without `.toml`.
- A **segment** is one piece of the prompt. The agent draws `clock`, `directory`, `duration`, `git`, `language` and `status`; `hostname` and `username` are bundled plugins, and you can add more. The prompt character is styled by `[segments.character]`.
- An **overlay** is a theme file that starts with `extends = "<base>"` and sets only the keys it changes.
- **Starship** names three things in GPY: the built-in `starship` theme, the built-in `starship` palette, and the importer (`gpy theme import`) that converts a Starship configuration file.

## Going further

[Create a Theme](../dev/create-theme.md) has the theme-file schema, including plugin segments and per-state `git_style` attributes. The git segment picks its colors from the first state that applies: `Conflicts > InProgress > Modified > UntrackedOnly > AheadBehind > Clean`. `Modified` uses the `dirty_*` colors and `git_style.modified`.

[Configuration Examples](configuration-examples.md) has recipes to copy, such as a powerline-style prompt and per-language colors. [Configuration Reference](configuration-reference.md) lists every `config.toml` key.
