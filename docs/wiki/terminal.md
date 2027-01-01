# Terminals

The terminal uses Ghostty's engine.

- Local shells: PowerShell, Command Prompt, Git Bash and WSL, where installed. On Linux, `$SHELL`. Their [files](files.md#local-terminals) open with "Files" in the sidebar.
- Font: any installed font, including Nerd Fonts. Choose it under Settings, Terminal, "Font".
- Text size: Ctrl and plus, minus or the mouse wheel. Ctrl+0 resets.
- Find: Ctrl+Shift+F searches the scrollback (24 MB per terminal, "Scrollback" in Settings). Enter goes to older matches, Shift+Enter to newer ones.
- Links: hold Ctrl over a web address to see where it really goes, then click.
- Mouse: programs that use the mouse get all of its buttons. With "Right click to copy and paste" on, right click copies and pastes instead. Hold Shift to select text, paste with the middle button or open the menu instead.
- Saved commands: Ctrl+Shift+S. Lux types the command and you press Enter.
- Clipboard: a program on the server can write to your clipboard, and Lux tells you. It can't read it.

## Command line

A host's name opens it at the start, for shortcuts and scripts. `--dir` sets the folder on an SSH server:

```sh
lux-tty web-01 --dir /var/www
```

- On Windows the program is `Lux.exe`, on a Mac `/Applications/Lux.app/Contents/MacOS/Lux`.
- The host has to be in the list. Write `folder/name` if several have the same name.
- Local shells and saved sessions open by name too, without `--dir`.
- Lux types the `cd` before the host's startup command. `~/` is the home folder there.
- The folder can have ASCII characters only, and no quotes, `\` or any of `! & | < > ^ %`.

## Off by default

You can turn these on in Settings: select to copy, right click to copy and paste, Ctrl+C and Ctrl+V for copy and paste, automatic reconnect, restoring tabs at start and session logging. With select to copy on, a right click set to copy and paste only pastes.

Logs are plain text with everything the terminal showed, secrets included. Lux never deletes them.

## Monitoring

Lux shows the server's CPU, memory, disks and network. A nearly full disk turns yellow, then red. Click the disks to see all of them. Lux runs a small script on the server that reads `/proc` and runs `df`. "Monitoring" in Settings turns it off.

## Ports

Right click a host in the list or an SSH terminal and choose "Forward ports…":

- **Local**: a port on your PC leads to a target the server can reach.
- **Remote**: a port on the server leads to a target your PC can reach.
- **Dynamic**: a SOCKS proxy on your PC, through the server.

Ports of a saved host open with each connection. They close with the last terminal of the connection, unless files from it are still open. Local and dynamic ports listen on your PC only, but every program and user on that PC can use them. Remote ports can be used by everyone on the server, and by its network if it has `GatewayPorts yes`.
