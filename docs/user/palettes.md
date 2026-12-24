# Color Palettes

A palette recolors the whole prompt without changing the theme's layout or symbols:

```bash
gpy palette list                   # built-in and your own, the active one marked with *
gpy palette use catppuccin-mocha   # switch
gpy palette show                   # print the active palette name
```

The [gallery](gallery.md) shows every built-in palette. A switch takes effect on the next prompt, with no agent restart. It changes only `ui.palette` in `~/.config/gpy/config.toml`.

To go back, run `gpy palette use default`, or `gpy palette use starship` for Starship's colors with the `starship` theme.

## Builtin scheme palettes

Besides `default` and `starship`, GPY ships six palettes with values copied from their official tinted-theming base16/base24 ports:

| Palette name | Scheme | Variant |
|---|---|---|
| `catppuccin-latte` | Catppuccin | Light |
| `catppuccin-frappe` | Catppuccin | Dark |
| `catppuccin-macchiato` | Catppuccin | Dark |
| `catppuccin-mocha` | Catppuccin | Dark |
| `nord` | Nord | Dark |
| `gruvbox-dark-medium` | Gruvbox | Dark (medium) |

## The dedicated `starship` palette

The `starship` palette reproduces Starship's default colors and pairs with the `starship` theme. To get both at once:

```bash
gpy theme use starship --force
```

`--force` also applies the theme's other recommended settings, such as the segment list. Without it, the theme switches and your current palette stays.

To keep the Starship layout with other colors, switch the palette afterwards, for example `gpy palette use nord`.

## Importing a scheme

Download any base16 or base24 scheme from [tinted-theming](https://github.com/tinted-theming/schemes), then:

```bash
gpy palette import ~/Downloads/base16-ocean.yaml --name base16-ocean
gpy palette use base16-ocean
```

The palette is written to `~/.config/gpy/palettes/<name>.toml`.

| Argument | Description |
|---|---|
| `<file>` | Required. Path to the scheme's YAML file. |
| `--name <name>` | Palette name. Defaults to a name taken from the scheme. |
| `--force` | Overwrite an existing palette of the same name, or replace a built-in one such as `nord`. |

Without `--force`, the import stops when the name is already taken. A name that differs from a built-in palette only in upper or lower case counts as taken.

Without `--name`, the name is the scheme's `slug` field, else its `name` or `scheme` field, else `imported`. It is lowercased and accented Latin letters become their ASCII letter, so `Rosé Pine` becomes `rose-pine`. Every other run of characters outside ASCII letters and digits becomes one `-`. If nothing is left, the import asks for `--name`.

A name given with `--name` may use ASCII letters, digits and `.` `_` `+` `@` `-`, and may not start with `.`. Any other name is refused, including one with a path separator.

Two file layouts work: the current one (`system:`, `name:`, `variant:` and a `palette:` block of `baseNN: "hex"` entries) and the older flat one (`scheme:` or `name:` with top-level `baseNN:` keys).

base16 schemes stop at `base0F` and have no bright colors. The importer fills the bright roles from `base08` to `base0E`, so every role in the [table below](#role-vocabulary) has a color. `base01`, `base02`, `base04`, `base06`, `base10` and `base11` have no GPY role and are ignored.

## Palette file format

To write your own palette, save a TOML file in `~/.config/gpy/palettes/`. The file name without `.toml` is the palette's name:

```toml
name = "nord"
description = "Nord — an arctic, north-bluish color palette"
[colors]
black         = "#2e3440"
bright_black  = "#4c566a"
white         = "#d8dee9"
bright_white  = "#eceff4"
red           = "#bf616a"
orange        = "#d08770"
yellow        = "#ebcb8b"
green         = "#a3be8c"
cyan          = "#88c0d0"
blue          = "#81a1c1"
magenta       = "#b48ead"
brown         = "#5e81ac"
bright_red    = "#bf616a"
bright_yellow = "#ebcb8b"
bright_green  = "#a3be8c"
bright_cyan   = "#88c0d0"
bright_blue   = "#81a1c1"
bright_magenta = "#b48ead"
```

A color value is one of:

- A hex string with exactly one `#`, such as `"#81a1c1"`.
- An ANSI name, such as `"red"`, `"bright_cyan"` or `"brcyan"`, for the terminal's own color.
- A 256-color index, such as `"202"`.

Check the file with `gpy palette validate <name>`.

If `ui.palette` names a palette that is missing or broken, GPY uses the built-in `default` palette. This also applies to a broken `default.toml` of your own.

### Color name aliases

A key answers every spelling of its ANSI color. `bright_magenta = "#b48ead"` also recolors `brmagenta`, `bright-magenta` and `bright-purple`. Likewise `purple` follows `magenta`, and `gray`, `grey`, `brblack` and `bright-black` follow `bright_black`.

This also holds for the colors the shell draws itself: the delimiters, and the plain clock, hostname, username and status pills. A 256-color index in a theme, such as `1`, never goes through the palette and always shows the terminal's own color.

A palette that defines one color under two names, say `magenta` and `purple`, still loads. Each key answers its own exact spelling. Every other spelling uses the key named the way GPY names the color internally (`purple`, `bright-purple`) if it is present, else the alphabetically first key.

`gpy palette validate` and `gpy doctor` warn about such keys, and `gpy theme import` warns when a Starship palette has them.

## Role vocabulary

GPY names palette colors after their ANSI meaning. Each name matches one base24 slot (tinted-theming `base24/styling.md`):

| GPY role | base24 slot | base24 meaning |
|---|---|---|
| `black` | base00 | ANSI 0 / default background |
| `bright_black` | base03 | ANSI 8 |
| `white` | base05 | ANSI 7 / default foreground |
| `bright_white` | base07 | ANSI 15 |
| `red` | base08 | ANSI 1 red |
| `orange` | base09 | ANSI 16 orange |
| `yellow` | base0A | ANSI 3 yellow |
| `green` | base0B | ANSI 2 green |
| `cyan` | base0C | ANSI 6 cyan |
| `blue` | base0D | ANSI 4 blue |
| `magenta` | base0E | ANSI 5 magenta |
| `brown` | base0F | ANSI 17 dark-red / brown |
| `bright_red` | base12 | bright red |
| `bright_yellow` | base13 | bright yellow |
| `bright_green` | base14 | bright green |
| `bright_cyan` | base15 | bright cyan |
| `bright_blue` | base16 | bright blue |
| `bright_magenta` | base17 | bright magenta |

`orange` and `brown` are the only names beyond the 16 standard ANSI colors.

## Off-ANSI language colors

Starship colors four languages with 256-color indices that have no ANSI name. The `starship` theme uses the nearest palette role for each, so they change with the palette like every other language:

| Language | Starship's index | GPY role |
|---|---|---|
| Swift | `202` (orange) | `orange` |
| PHP | `147` (light purple) | `bright_magenta` |
| C and C++ | `149` (yellow-green) | `bright_green` |

The `starship` palette sets those three roles to exactly 202, 147 and 149. The theme's other nine languages (Rust, Python, Node.js, Go, Java, Ruby, Elixir, C# and Erlang) use standard ANSI names, which that palette leaves to your terminal's own colors.
