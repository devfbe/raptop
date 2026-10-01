# Records docs/demo/raptop.gif for the README.
# Run from the repository root: `just demo` (needs vhs, bubblewrap, python3).

Output docs/demo/raptop.gif

Set Shell "bash"
Set FontSize 14
Set Width 1400
Set Height 820
Set Padding 10
Set Framerate 20
Set TypingSpeed 0ms

Hide
Type "docs/demo/sandbox.sh target/release/raptop && clear"
Enter
Sleep 3.5s
Show

# Dashboard
Sleep 3s
Type "!"
Sleep 3s

# CPU, memory, disks, network
Type "2"
Sleep 2.5s
Type "3"
Sleep 2s
Type "4"
Sleep 2s
Type "5"
Sleep 2s

# Processes
Type "6"
Sleep 1.5s
Down 3
Sleep 2.5s

# Hardware health and system info
Type "7"
Sleep 2.5s
Type "8"
Sleep 2s

# Themes on the dashboard
Type "1"
Sleep 1.5s
Type "t"
Sleep 2s
Type "t"
Sleep 2s
Type "t"
Sleep 2s

# Help
Type "?"
Sleep 2.5s
Escape
Sleep 1s

Hide
Type "q"
Sleep 500ms
