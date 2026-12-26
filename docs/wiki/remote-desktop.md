# Remote Desktop

Remote Desktop hosts open in a tab, like SSH hosts. To use a separate window instead, turn on "Open in separate window" in the host's settings. Remote Desktop works on Windows only.

With an Identity, Lux signs in by itself. Without one it asks for user and password, with three tries.

Certificate warnings come from Windows. Don't continue past one you don't expect.

## Keys and buttons

- Ctrl+Alt+Left, or a click on the pane's header, returns the keyboard to Lux.
- The keyboard button in the header sends Ctrl+Alt+Del.
- The full screen button is in the header too. Leave through the bar at the top of the screen.

## Size

The desktop follows the size of the pane. On servers that can't resize while connected, such as Windows older than 8.1, Lux reconnects. Programs on the server normally keep running.

- **Dynamic resolution** is on by default. Off, Lux scales the picture and never reconnects for size. Use that for servers that start a new session at every size (some xrdp setups) or ask for a code at every sign-in. Lux remembers this for each host.
- **Resize now** fixes a wrong size. Pressed again, it reconnects and may ask for the password.

## Clipboard and devices

The clipboard is shared while the desktop is open. Whoever controls the server can read what you copy, passwords included, and text copied in one desktop can reach other open ones. To stop it, use the clipboard button in the header (reconnects) or switch off "Clipboard sharing" for the host.

Drives, printers, ports, smart cards, microphone and location are never shared.

## In a window of its own

"Open in separate window" uses Windows' Remote Desktop (`mstsc`), which has its own clipboard setting. With an Identity, Lux puts the password into Windows' credential store and removes it when Remote Desktop closes, or after 30 seconds. A password you saved in Windows for that computer is used instead and never replaced.
