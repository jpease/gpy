# Color Palettes

GPY separates *which colors exist* (the palette) from *which colors are used where*
(the prompt theme). Swapping a palette changes every color in the prompt without
touching the theme's layout, symbols, or structure.

## Role vocabulary

GPY names palette slots after their ANSI semantic meaning. Each name maps 1:1 to a
base24 standard slot (tinted-theming `base24/styling.md`):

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

`orange` (base09) and `brown` (base0F) are the only names that go beyond the 16
standard ANSI names. Every other role is already familiar from terminal color
configuration.

A `ui.palette` that cannot be loaded (an unknown name, or a missing or broken palette file, including a broken user `default.toml`) falls back to the builtin `default` palette, so these two roles keep rendering.

Every spelling of an ANSI color follows the palette role for it: `purple` (SGR 35
when no palette defines it) recolors with the `magenta` role, and `gray`/`grey`,
`brblack` and `bright-black` with `bright_black`. See
[Palette file format](#palette-file-format) for how a key answers its aliases.
This holds for colors the shell draws itself (the local fallback pills for
clock, hostname, username and status, and the delimiters) as well as
agent-rendered segments. A 256-color index such as `1`
never goes through the palette, so it always shows the terminal's own color.

**base16 vs base24.** base16 schemes define slots base00–0F only; the bright slots
(base12–17) are absent. When importing a base16 scheme the importer derives the
bright roles from their base08–0F counterparts so the full role set is always
populated.

## Off-ANSI language colors

The starship theme colors three languages with 256-color indices that have no
direct ANSI equivalent. GPY maps each to the nearest unused standard base24 slot
so the color is consistent, scheme-aware, and named:

| Language | Vanilla 256-index | GPY role | Rationale |
|---|---|---|---|
| Swift | `202` (orange) | `orange` (base09) | Exact semantic match |
| PHP | `147` (light purple) | `bright_magenta` (base17) | 147 ≈ bright magenta/violet |
| C++ / C | `149` (yellow-green) | `bright_green` (base14) | 149 ≈ bright green |

Under the `starship` palette (see below) those slots carry 202/147/149, producing
output byte-identical to vanilla Starship. Under any scheme palette they carry the
scheme's value, so all 13 language indicators recolor when you swap palettes.

## Palette file format

Palettes live in `~/.config/gpy/palettes/` as TOML files:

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

Color values may be:

- Hex strings (`"#rrggbb"`; exactly one leading `#`)
- Standard ANSI names (`"red"`, `"bright_cyan"`, `"brcyan"`, …) — useful in the `starship`
  palette where several slots map to the terminal's own ANSI colors
- 256-color indices (`"202"`, `"147"`, …) — preserved for vanilla Starship parity

These are the same values theme color fields accept. A key that names an ANSI
color answers every spelling of it: `bright_magenta = "#b48ead"` also recolors
`brmagenta`, `bright-magenta` and `bright-purple`.

A palette may define several keys for one ANSI color (say `magenta` and
`purple`); it still loads. Each key answers its own exact spelling, and every
other spelling of that color uses one of them: the key spelled the way GPY
names the color internally (`purple`, `bright-purple`, …) if present, otherwise
the alphabetically first key. `gpy palette validate` and `gpy doctor` warn about
such keys, and `gpy theme import` warns when a Starship palette has them.

## The dedicated `starship` palette

`starship` is a dedicated builtin palette that reproduces vanilla Starship's
colors. It is automatically paired with the `starship` theme: running
`gpy theme use starship --force` activates the theme *and* sets `ui.palette =
"starship"`. Without `--force`, the theme switches and your current palette
stays — Starship structure with your current colors.

The three off-ANSI slots carry Starship's exact 256-indices (`orange = "202"`,
`bright_magenta = "147"`, `bright_green = "149"`). The nine ANSI-name languages
(Rust, Python, Node.js, Go, Java, Ruby, Elixir, C#, Erlang) use standard ANSI
names so the terminal's own colors apply — identical to vanilla Starship.

To swap away from the starship colors while keeping the starship layout:

```bash
gpy palette use catppuccin-mocha   # or nord, gruvbox-dark-medium, …
```

The `ui.palette` field in `~/.config/gpy/config.toml` is all that changes.

## Builtin scheme palettes

GPY ships six palettes generated from their official tinted-theming base16/base24
ports. Values are copied from the source repos.

| Palette name | Scheme | Variant |
|---|---|---|
| `catppuccin-latte` | Catppuccin | Light |
| `catppuccin-frappe` | Catppuccin | Dark |
| `catppuccin-macchiato` | Catppuccin | Dark |
| `catppuccin-mocha` | Catppuccin | Dark |
| `nord` | Nord | Dark |
| `gruvbox-dark-medium` | Gruvbox | Dark (medium) |

List all available palettes (builtin + user) with:

```bash
gpy palette list
```

## Importing a scheme

Any of the ~230+ [tinted-theming](https://github.com/tinted-theming/home)
base16/base24 scheme YAML files can be imported directly:

```bash
gpy palette import ~/path/to/scheme.yaml
```

The importer:

1. Parses the YAML (the constrained base16/base24 subset — no runtime YAML
   dependency; the file is converted to GPY TOML once at import time).
2. Maps the slots in the role table above 1:1 (base01, base02, base04, base06,
   base10 and base11 have no GPY role and are ignored).
3. Writes `~/.config/gpy/palettes/<slug>.toml`, where `<slug>` is the scheme's
   `slug` field when present, else its `name`, lowercased: accented Latin
   letters become their ASCII letter (`Rosé Pine` becomes `rose-pine`), every
   other run of characters outside ASCII letters and digits becomes one `-`,
   and a name with nothing left needs `--name`.

Flags:

| Flag | Description |
|---|---|
| `<file>` | Required. Path to a `.yaml` or `.yml` scheme file. |
| `--name <name>` | Override the palette name (defaults to the scheme's `slug` field, else its `name` field, slugified). |
| `--force` | Overwrite an existing palette of the same name. |

After importing, activate the palette:

```bash
gpy palette use <name>
```

## Swap to a scheme — walkthrough

```bash
# 1. Check what is available
gpy palette list

# 2. Switch to a builtin
gpy palette use catppuccin-mocha

# 3. Or import any tinted-theming scheme
#    (download from https://github.com/tinted-theming/schemes; --name keeps the
#    palette name independent of the scheme's own slug/name fields)
gpy palette import ~/Downloads/base16-ocean.yaml --name base16-ocean
gpy palette use base16-ocean

# 4. Verify
gpy palette show

# 5. Return to default (vanilla Starship colors, if using the starship theme)
gpy palette use starship
```

Swapping a palette takes effect on the next prompt render, with no agent
restart.
