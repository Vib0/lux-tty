# VNC

VNC hosts open in a tab. Plain VNC is not encrypted, so Lux always takes it through SSH: to the computer itself, or through another host set as "Jump host". This can't be turned off. Only a desktop on your own PC (`localhost`) is reached directly.

With a jump host, the connection from that host to the desktop is unencrypted VNC inside its network.

The VNC server can listen on `localhost` only, with its port closed in the firewall. Still set a password, one that is used nowhere else.

## Keyboard and clipboard

The keyboard button above the desktop has Copy, Paste and Ctrl+Alt+Del. The clipboard is not synced: Copy takes what was last copied in the desktop, Paste types your clipboard into it.

Desktops larger than 3840 x 2160 are not supported.
