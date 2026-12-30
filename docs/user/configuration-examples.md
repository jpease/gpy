<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Common changes

`gpy config set` changes one setting in `~/.config/gpy/config.toml` and the running
agent picks it up. You can also edit the file by hand (`gpy config open`). Every
setting is in the [configuration reference](configuration-reference.md).

- [Change how the path is shown](#change-how-the-path-is-shown)
- [Hide language versions](#hide-language-versions)
- [Reorder or remove segments](#reorder-or-remove-segments)
- [Apply a color palette to a theme](#apply-a-color-palette-to-a-theme)
- [Switch to Nerd Font icons](#switch-to-nerd-font-icons)
- [Keep the full prompt after Enter](#keep-the-full-prompt-after-enter)
- [Show fewer languages](#show-fewer-languages)
- [Speed up a large repository](#speed-up-a-large-repository)
- [Recolor one language](#recolor-one-language)
- [Build a powerline-style prompt](#build-a-powerline-style-prompt)

## Change how the path is shown

```bash
gpy config set ui.directory.display full
```

| Value | `~/work/client/project/src` shows as |
|---|---|
| `basename` (default) | `src` |
| `abbreviated` | `~/w/c/p/src` |
| `truncated` | `client/project/src` |
| `full` | `~/work/client/project/src` |

`truncated` keeps the last 3 parts; `ui.directory.truncation_length` changes that.

## Hide language versions

```bash
gpy config set language.show_versions false
```

To drop the language segment altogether, run `gpy disable language`.

## Reorder or remove segments

`gpy enable <segment>` and `gpy disable <segment>` turn one on or off, and
`gpy segments` lists them. To choose the order, list the segments from left to right:

```toml
# ~/.config/gpy/config.toml
[ui]
enabled_segments = ["directory", "git"]
```

The default is `["clock", "duration", "language", "directory", "git"]`.

## Apply a color palette to a theme

```bash
gpy palette use nord
```

The [gallery](gallery.md#palettes) shows them all. A palette recolors every color the
theme gives by name, such as `red`. A theme's literal `#RRGGBB` colors stay as they are.

## Switch to Nerd Font icons

First select a [Nerd Font](https://www.nerdfonts.com/) in your terminal, then:

```bash
gpy config set ui.show_icons true
```

The stash, detached HEAD, in-progress and CI markers stay plain Unicode unless you also
ask for Nerd Font versions of those:

```bash
gpy config set git.icon_set nerd_font
```

To set the icon of one language:

```toml
[language.icons]
rust = ""  # replaces the built-in icon
lua = ""   # has none built in
```

An icon set by the theme wins over this one. Languages without an icon show their name;
[`[language.icons]`](configuration-reference.md#languageicons) lists the built-in ones.

## Keep the full prompt after Enter

Fish 4.2+ and Zsh shrink a prompt to one line once you press Enter. To keep it whole:

```bash
gpy config set ui.transient_prompt false
```

## Show fewer languages

Show only the main language of a project:

```bash
gpy config set language.filter primary
```

Or allow only the ones you name:

```toml
# ~/.config/gpy/config.toml
[language]
enabled_languages = ["rust", "python", "node"]
```

GPY normally finds languages by marker files such as `Cargo.toml` and `package.json`.
To rank them by how much of the project they make up, use `hybrid`, which still ignores a
language without a marker file:

```toml
[language]
detection_mode = "hybrid"
confidence_threshold = 0.3   # hide languages below this share; no effect in "markers" mode
```

## Speed up a large repository

Skip git entirely for repositories at or under these paths:

```toml
# ~/.config/gpy/config.toml
[git]
skip_paths = ["~/work/huge-monorepo", "/mnt/network-share"]
```

Or give up sooner when git is slow. The default is 10 seconds:

```bash
gpy config set git.timeout_seconds 3
```

## Recolor one language

Language colors belong to the theme. Make your own on top of the `default` theme with
`gpy theme new mytheme` (`--from <name>` builds on another), then add:

```toml
# ~/.config/gpy/themes/mytheme.toml
[segments.language]
rust_bg_color = "red"
python_bg_color = "blue"
swift_bg_color = "orange"
```

Use `<language>_text_color` for the text. The names are `rust`, `python`, `node`, `go`,
`java`, `ruby`, `swift`, `elixir`, `php`, `csharp`, `cpp`, `c`, `erlang` and `fish`. Turn
the theme on with `gpy theme use mytheme`.

## Build a powerline-style prompt

The `default` theme is one already. To use your own separators and colors, start from
`gpy theme new mytheme` and change these:

```toml
# ~/.config/gpy/themes/mytheme.toml
[ui.prompt_close]
icon = ""
icon_color = "match_bg"
bg_color = "black"

[ui.segment_open]
icon = ""
icon_color = "match_bg"
bg_color = "transparent"

[ui.segment_close]
icon = ""
icon_color = "match_bg"
bg_color = "transparent"

[segments.directory]
format = "([$sep_open](fg:$bg bg:default))[ $path]($style)([$sep_gap]($style))([$sep_close](fg:$bg bg:default))"
bg_color = "blue"
text_color = "black"
```

`match_bg` gives a separator the color of its segment, so the blocks join up.
`transparent` means the terminal's own color. Check the result with
`gpy theme validate mytheme` and turn it on with `gpy theme use mytheme`. [Create a Theme](../dev/create-theme.md) describes every
field.
