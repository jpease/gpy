# Themes and palettes

A theme sets the layout and shapes. A palette sets the colors. Mix them as you like:

```bash
gpy theme use starship
gpy palette use nord
```

Each picture shows a modified Rust project, then a clean Python one.

## Themes

`--force` also applies the settings the theme recommends, overwriting yours and
printing each change. `starship` recommends segments, path style and palette, and
`default` segments and path style; `text` recommends nothing. To match the `default`
and `text` pictures after using another palette, also run `gpy palette use default`.

### default

```bash
gpy theme use default --force
```

![The default theme: colored blocks joined by slanted edges](../../assets/gallery/theme-default.png)

### starship

Looks like Starship's default prompt.

```bash
gpy theme use starship --force
```

![The starship theme: plain colored text such as "rust-app on main via 🦀 v1.100.1"](../../assets/gallery/theme-starship.png)

### text

On one line, and needs no Nerd Font.

```bash
gpy theme use text --force
```

![The text theme: one line of colored words, with language names in place of icons](../../assets/gallery/theme-text.png)

## Palettes

Shown on the `default` theme, each in a terminal set to the same colors. There are two
more, not pictured: `default` uses your terminal's own colors, and `starship` goes with
the `starship` theme.

### nord

```bash
gpy palette use nord
```

![The default theme in Nord colors](../../assets/gallery/palette-nord.png)

### gruvbox-dark-medium

```bash
gpy palette use gruvbox-dark-medium
```

![The default theme in Gruvbox Dark colors](../../assets/gallery/palette-gruvbox-dark-medium.png)

### catppuccin-mocha

```bash
gpy palette use catppuccin-mocha
```

![The default theme in Catppuccin Mocha colors](../../assets/gallery/palette-catppuccin-mocha.png)

### catppuccin-macchiato

```bash
gpy palette use catppuccin-macchiato
```

![The default theme in Catppuccin Macchiato colors](../../assets/gallery/palette-catppuccin-macchiato.png)

### catppuccin-frappe

```bash
gpy palette use catppuccin-frappe
```

![The default theme in Catppuccin Frappé colors](../../assets/gallery/palette-catppuccin-frappe.png)

### catppuccin-latte

```bash
gpy palette use catppuccin-latte
```

![The default theme in Catppuccin Latte colors](../../assets/gallery/palette-catppuccin-latte.png)

## More

- [Import a base16 or base24 scheme](palettes.md#importing-a-scheme)
- [Import your Starship config](migrating-from-starship.md)
- [Change a theme, or make your own](theme-customization.md)
