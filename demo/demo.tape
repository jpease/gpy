# Idle Fish and Zsh prompts updating while a file changes in another pane.
# Run it with `just demo`: setup.fish builds the fixture home and the tmux
# session this attaches to.

Output "assets/demo.gif"

Require fish
Require tmux
Require zsh

Set Shell "fish"
Set FontFamily "JetBrainsMono Nerd Font Mono"
Set FontSize 17
Set Width 1200
Set Height 400
Set Padding 16
Set Theme "Catppuccin Mocha"
Set TypingSpeed 45ms

Hide
Type "tmux -L gpydemo attach -t demo"
Enter
Sleep 2s
Type "clear"
Enter
Sleep 800ms
Show

Sleep 600ms
Type "echo done >> notes.md"
Enter
Sleep 1800ms
Type "git commit -qam 'Update notes'"
Enter
Sleep 2500ms
