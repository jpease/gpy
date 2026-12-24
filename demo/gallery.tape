# Screenshots for README.md and docs/user/gallery.md.
# Run it with `just demo-gallery`: setup.fish builds the fixture home and repos.
# Each gallery image is a modified repo, then a clean one.

Require fish

Set Shell "fish"
Set FontFamily "JetBrainsMono Nerd Font Mono"
Set FontSize 18
Set Width 860
Set Height 200
Set Padding 20
Set Theme "Catppuccin Mocha"
Set TypingSpeed 5ms

Type "cd ~/src/rust-app; exec fish"
Enter
Sleep 3s

# assets/prompt.png: the default look.
Type "sleep 1.2; clear"
Enter
Sleep 2500ms
Type "cargo test"
Sleep 500ms
Screenshot assets/prompt.png
Sleep 500ms
Ctrl+U

# Themes, each with the layout and palette it recommends.
Type "cd ~/src/rust-app; gpy theme use default --force >/dev/null; sleep 1.2; clear"
Enter
Sleep 3500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/theme-default.png
Sleep 500ms

Type "cd ~/src/rust-app; gpy theme use starship --force >/dev/null; sleep 1.2; clear"
Enter
Sleep 3500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/theme-starship.png
Sleep 500ms

Type "cd ~/src/rust-app; gpy theme use text --force >/dev/null; sleep 1.2; clear"
Enter
Sleep 3500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/theme-text.png
Sleep 500ms

# Palettes, on the default theme.
Type "gpy theme use default --force >/dev/null"
Enter
Sleep 1s

Type "cd ~/src/rust-app; gpy palette use nord >/dev/null; sleep 1.2; clear"
Enter
Sleep 3500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/palette-nord.png
Sleep 500ms

Type "cd ~/src/rust-app; gpy palette use gruvbox-dark-medium >/dev/null; sleep 1.2; clear"
Enter
Sleep 3500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/palette-gruvbox-dark-medium.png
Sleep 500ms

Type "cd ~/src/rust-app; gpy palette use catppuccin-latte >/dev/null; sleep 1.2; clear"
Enter
Sleep 3500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/palette-catppuccin-latte.png
Sleep 500ms

Type "cd ~/src/rust-app; gpy palette use catppuccin-frappe >/dev/null; sleep 1.2; clear"
Enter
Sleep 3500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/palette-catppuccin-frappe.png
Sleep 500ms

Type "cd ~/src/rust-app; gpy palette use catppuccin-macchiato >/dev/null; sleep 1.2; clear"
Enter
Sleep 3500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/palette-catppuccin-macchiato.png
Sleep 500ms

Type "cd ~/src/rust-app; gpy palette use catppuccin-mocha >/dev/null; sleep 1.2; clear"
Enter
Sleep 3500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/palette-catppuccin-mocha.png
Sleep 500ms
