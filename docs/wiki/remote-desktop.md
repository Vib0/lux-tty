# Remote Desktop

A host of the kind "Remote Desktop" opens in a tab. The desktop is shown by Windows' own Remote Desktop control, in a separate process for each tab. It can also open in [a window of its own](#in-a-window-of-its-own).

If the host has an Identity, Lux signs in with it. Otherwise it asks for the user and the password. After a wrong password you can try again, three times in all.

- Ctrl+Alt+Left, or a click on the pane's header, brings the keyboard back to Lux.
- The keyboard button in the header has Ctrl+Alt+Del.
- The button with four arrows is full screen. The bar at the top of the screen leads out again.

Certificate warnings come from Windows. Don't continue past one you don't expect.

## Size

The desktop follows the size of the pane. Some servers, such as a Windows older than 8.1, can't change it while connected. Lux then connects again once the window rests, and your programs there normally stay open. The buttons in the pane's header:

- **Fit the desktop to the window now** is for when the size looks wrong. If it still does, press it again: Lux then starts a new connection, which may ask for the password.
- **Dynamic resolution** is on for a new host: the desktop follows the window.
- **Switched off**, Lux only enlarges the picture: it keeps the desktop's size and never connects again for it. Choose it for a server that opens a new session at every size (xrdp can be set up so), or that asks for a code at every sign-in. Lux remembers it for the host.

## What is shared

Drives, printers, ports, smart cards, the microphone and your location are never shared.

The clipboard is shared while the desktop is open. Whoever controls that computer can read what you copy, passwords included, and what one desktop copies can reach the other open ones. To stop that for a host, press the clipboard button in the pane's header, which connects again, or switch off "Clipboard sharing" in the host's dialog.

## In a window of its own

Turn on "Open in separate window" in the host's dialog to use Windows' own Remote Desktop (`mstsc`) in place of a tab. If the host has an Identity, Lux then lends the password to Windows' credential store and removes it when Remote Desktop closes, or after 30 seconds. Without one, Windows asks. A password you saved in Windows yourself for that computer is used instead, and never replaced. That program has its own setting for the clipboard.
