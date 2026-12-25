# Terminals

The terminal is Ghostty's engine. Tabs are along the top.

- Local shells: PowerShell, Command Prompt, Git Bash and WSL, where installed. On Linux, the shell in `$SHELL`.
- Fonts: any installed font, Nerd Font icons included. Settings, "Terminal font".
- Text size: Ctrl and plus or minus, or Ctrl and the mouse wheel. Ctrl+0 resets it.
- Find: Ctrl+Shift+F searches all that scrolled by, up to the scrollback limit (24 MB for each terminal). Enter goes to older places, Shift+Enter to newer ones.
- Links: hold Ctrl over a web address to see where it really goes, then click.
- Saved commands: Ctrl+Shift+S. Lux types the command; you press Enter yourself.
- Clipboard: a program on the server can put text on your clipboard, and Lux says so. It can't read it.

## Off by default

In Settings: copy what you select, right click copies or pastes, Ctrl+C copies and Ctrl+V pastes, reconnect automatically, open the last tabs at start, write a log of every session.

A log holds everything the terminal showed, as plain text, secrets included. Lux never deletes logs.

## Monitoring

It shows the server's processor, memory, disks and network. A nearly full disk turns yellow, then red. Click the disks to see all of them. Lux runs one small script on the server for this, which reads files in `/proc` and runs `df`. "Monitoring" in Settings turns it off.

## Ports

Right click a terminal on a host and choose "Forward ports…". A port on your PC then leads to a place the server can reach. `socks` opens a SOCKS proxy instead. The ports of a saved host are kept and opened with each connection. They close with the last terminal of the connection, unless files from it are still open. They listen on your PC only, but every program and user on the PC can use them.
