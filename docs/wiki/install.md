# Installing and updating

## Systems

RDP and X11 are Windows only.

[macOS](mac.md) and [Linux](linux.md) have pages of their own.

## Windows

Lux is for 64-bit Windows 10 and 11. Each [release](https://github.com/Vib0/lux-tty/releases) has two files:

- `Lux-Setup.exe` installs Lux for your account, into `%LOCALAPPDATA%\Programs\Lux`, with an entry in the Start menu, a desktop shortcut if you want one, and an entry under installed apps to remove it.
- `Lux.exe` is the whole program in one file. Put it in a folder of your own and start it.

Neither needs administrator rights, and both update themselves when you say so. An installed and a portable copy share hosts, settings and the safe.

The files are not code signed, so Windows shows "Windows protected your PC" at the first start. Press "More info", then "Run anyway". To check a download, compare its SHA-256 with the one in `SHA256SUMS` of the release:

```powershell
(Get-FileHash .\Lux.exe).Hash.ToLower()
```

With Scoop:

```powershell
scoop bucket add lux https://github.com/Vib0/scoop-lux
scoop install lux-tty
```

## Updating

Once a day Lux asks GitHub for a newer version. To look by hand, press Ctrl+Shift+P and choose "Updates…", or open Settings. Each update is signed, and Lux installs nothing whose signature does not match ([how that works](https://github.com/Vib0/lux-tty/blob/main/SECURITY.md#updates)). "Look for updates every day" in Settings turns the daily question off.

## Removing Lux

Remove an installed Lux under installed apps in Windows, after closing it. For a portable one, delete `Lux.exe`. Either way your hosts, settings and password safe are in `%APPDATA%\Lux`; the unpacked X server is in `%LOCALAPPDATA%\Lux`. The installer's removal also deletes the unpacked X server. Delete those folders too if you want nothing left. Session logs, if you switched them on, are in the folder `Lux logs` in your documents.
