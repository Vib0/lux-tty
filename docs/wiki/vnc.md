# VNC

A host of the kind "VNC" opens in a tab. Plain VNC is not encrypted, so Lux always takes it through SSH: to the computer itself, or through another host named under "Jump host". Only a desktop on your own PC (`localhost`) is reached directly. This can't be turned off.

With a jump host, the last stretch from that host to the desktop is plain VNC inside its network.

The server can listen on `localhost` only, with its port closed in the firewall. Give it a password anyway, and use one that opens nothing else.

## Keyboard and clipboard

The keyboard button above the desktop has Copy, Paste and Ctrl+Alt+Del. The clipboard is not shared by itself: Copy takes what was last copied in the desktop, and Paste types your clipboard into it.

Desktops larger than 3840 x 2160 are refused.
