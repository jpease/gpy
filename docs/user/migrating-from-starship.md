<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Migrating from Starship

`gpy theme import` turns your `starship.toml` into a GPY theme and palette. It only reads the file, so you can go back at any time.

## The short version

[Install GPY](../INSTALL.md) first, then:

```bash
# 1. Convert your starship.toml into a GPY palette and theme
gpy theme import ~/.config/starship.toml --name my-prompt --apply-layout

# 2. Activate both, palette first
gpy palette use my-prompt
gpy theme use my-prompt
```

Then remove Starship's init line from your shell's startup file and open a new shell.

The import prints a warning for everything it could not translate exactly. Read these before you delete your old `starship.toml`.

If you never changed Starship's defaults, skip the import. The built-in `starship` theme reproduces that look:

```bash
gpy theme use starship --force
```

## What carries over automatically

| Starship | In GPY |
|---|---|
| Active `[palettes.x]` table and language colors | The new palette. |
| `directory`, `git_branch`, `git_status`, `cmd_duration`, `character` | The matching segment, with its `format` and styles. |
| Language modules | One `language` segment that keeps each language's color and attributes. |
| `time` | The `clock` segment, if you enabled the module. |
| `username`, `hostname` | The bundled plugins of the same name, with your colors and SSH symbol. |
| `add_newline`, `$line_break` | `add_newline` and `two_line` under the [theme's `[ui]` keys](theme-customization.md#theme-ui-keys). |
| Module order in `format` | `enabled_segments` in `config.toml`, written by `--apply-layout`. |

A module you did not configure gets Starship's default look.

### Formats and styles

Conditional groups (`(...)`) and style tokens (`bold`, `fg:`, `bg:`, `prev_fg`, `prev_bg`) carry over. `prev_fg` is accepted but draws the terminal's default color.

### Directory truncation

`truncation_length`, `truncation_symbol` and `truncate_to_repo` become recommended settings of the new theme. Apply them to `config.toml` with:

```bash
gpy theme use my-prompt --force
```

### Languages

The importer knows `rust`, `python`, `nodejs`, `golang`, `java`, `ruby`, `php`, `swift`, `elixir`, `c`, `cpp`, `csharp` and `erlang`.

### Clock

Starship hides `time` unless `[time]` sets `disabled = false`, so the clock is imported only in that case, even when `format` contains `$all`. `time_format` or `use_12hr` sets the hour style (`"12"` or `"24"`), seconds and leading zero. Without either you get Starship's 24-hour clock with seconds.

### Username and hostname

`style_user` and `style` become `text_color` and `bg_color`, `style_root` becomes `root_text_color` and `root_bg_color`, and `ssh_symbol` becomes `ssh_icon` (`🌐 ` when unset). `format` is not carried over.

As in Starship, the username shows as root, under sudo or over SSH, and the hostname only over SSH. The import warns if you changed that, because these are `config.toml` settings:

| Starship | Run |
|---|---|
| `[username]` `show_always = true` | `gpy config set plugin.username.show_always true` |
| `[hostname]` `ssh_only = false` | `gpy config set plugin.hostname.show_always true` |
| `[hostname]` `trim_at = "x"` | `gpy config set plugin.hostname.trim_at x` |

### Segment order

Without `--apply-layout`, the command prints the suggested `enabled_segments` line and leaves `config.toml` alone. If your `starship.toml` has no top-level `format`, you get an order only when it disables a module GPY draws by default.

No `format` at all, or one that contains `$line_break` or `$all`, gives a two-line prompt, unless `[line_break]` is disabled.

## What does not carry over

The import prints a warning for each of these, grouped by kind. It still exits `0`, so read the output.

| Starship feature | What happens in GPY |
|---|---|
| `kubernetes`, `aws`, `docker_context`, `package`, `memory_usage`, `battery`, `[custom.x]` | Left out. GPY has no matching segment. |
| `git_state` with a custom `format` or labels | GPY draws its own text, such as `REBASING 3/5`, in the module's `style`. |
| `$conflicted`, `$ahead`, `$behind` and other git status variables | Combined into GPY's `$status`. |
| A language module's `symbol` | Not transferred. [Set the icon yourself](#missing-language-icons). |
| A language module's `format` or background color | Dropped. All languages share one format. |
| `right_format` | Not supported. GPY draws one left-aligned prompt. |
| Other `time_format` strings | Reduced to hour style, seconds and leading zero. Dates and lowercase `am`/`pm` are lost. |

[Starship Importer](../dev/starship-import.md) has the full module table and style rules.

## Config layout differences

| | Starship | GPY |
|---|---|---|
| Files | `~/.config/starship.toml`, or `$STARSHIP_CONFIG` | `~/.config/gpy/config.toml` for settings, `themes/<name>.toml` for structure and `palettes/<name>.toml` for colors |
| Changing colors | Edit the palette table in the same file | `gpy palette use <name>`; the theme stays as it is |
| Rendering | Runs on every prompt | A background agent keeps the state ready. Without the agent, the shell renders each prompt from scratch. |
| Updates | At the next prompt | The agent watches the repository. Fish and Zsh also repaint an idle prompt. |

[Theme Customization](theme-customization.md) shows how to change the theme and palette after the import.

## Common pitfalls

### Two prompts at once

Starship and GPY both set the shell's prompt, so do not keep both init lines in the same startup file. After activating the imported theme, remove `eval "$(starship init <shell>)"` (Fish: `starship init fish | source`) from `config.fish`, `.zshrc` or `.bashrc`. [`gpy setup`](../INSTALL.md#gpy-setup) shows where GPY's own block goes.

### The import refuses the name

Without `--name`, the name comes from the file, so `starship.toml` gives `starship`. That is a [built-in theme](theme-customization.md#quick-swaps-via-cli), and the import will not replace it. Pick another name with `--name`.

The same happens with the name of any built-in or plugin theme or palette, and with a theme or palette you already have. `--force` overwrites your own files, or replaces the built-in one on purpose.

### Missing language icons

For a language whose `symbol` you had changed, GPY shows its built-in icon after the import. Set your own:

```bash
gpy config set language.icons.rust "🦀"
```

The other languages keep Starship's default symbol, which is stored in the theme and wins over `language.icons`. To change one of those, edit `~/.config/gpy/themes/my-prompt.toml`:

```toml
[segments.language.symbols]
python_symbol = "py"
```

The table already exists in the imported file, so change the line there.

### The prompt does not update by itself

Fish and Zsh need the background agent for this. Run `gpy status` to check it, and see [Troubleshooting](troubleshooting.md) if it is not running.

### Bash differences

Bash shows the same segments and themes as Fish and Zsh, with three differences:

- An idle prompt does not repaint. It shows changes at the next prompt.
- There is no transient prompt, so earlier prompts stay whole in the scrollback.
- Duration precision depends on the Bash version: milliseconds on Bash 5, whole seconds on Bash 4 with the macOS or BSD `date`, and no duration segment on Bash 3.

[Bash Limitations](bash-limitations.md) has the details.

## Uninstalling Starship

Once you are happy with the GPY prompt:

1. Check that Starship's init line is gone from your shell's startup file.
2. Uninstall the `starship` binary the way you installed it, if you want to.
3. Keep `starship.toml` for a while in case you want to run the import again. `--stdout` prints the result without writing files; it cannot be combined with `--apply-layout`.
