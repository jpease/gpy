# One palette screenshot for docs/user/gallery.md: a modified repo, then a clean one.
# `just demo-gallery` runs this once per palette. setup.fish replaces @PALETTE@, and
# @TERMINAL@ with the matching terminal theme: VHS reads its theme once per recording.

Require fish

Set Shell "fish"
Set FontFamily "MesloLGS Nerd Font"
Set FontSize 18
Set Width 860
Set Height 200
Set Padding 20
Set Theme "@TERMINAL@"
Set TypingSpeed 5ms

Type "cd ~/src/rust-app; gpy theme use default --force >/dev/null; gpy palette use @PALETTE@ >/dev/null; exec fish"
Enter
Sleep 3s
Type "sleep 1.2; clear"
Enter
Sleep 2500ms
Type "cd ../python-app"
Enter
Sleep 1500ms
Screenshot assets/gallery/palette-@PALETTE@.png
Sleep 500ms
