# Installing and updating

This page is about Windows. [macOS](mac.md) and [Linux](linux.md) have their own pages.

## Windows

Lux runs on 64-bit Windows 10 and 11. Each [release](https://github.com/Vib0/lux-tty/releases) has:

- `Lux-Setup.exe`: installs for your account into `%LOCALAPPDATA%\Programs\Lux`.
- `Lux.exe`: portable. Put it in a folder and start it.

Neither needs administrator rights. Both use the same hosts, settings and password safe.

With Scoop:

```powershell
scoop bucket add lux https://github.com/Vib0/scoop-lux
scoop install lux-tty
```

The files are not code signed, so Windows shows "Windows protected your PC" at the first start. Press "More info", then "Run anyway". To check a download, compare its SHA-256 with `SHA256SUMS` of the release:

```powershell
(Get-FileHash .\Lux.exe).Hash.ToLower()
```

## Updating

Lux checks GitHub for a new version once a day and installs it when you say so. Updates are signed, and a wrong signature is refused ([details](https://github.com/Vib0/lux-tty/blob/main/SECURITY.md#updates)). To check now, press Ctrl+Shift+P and choose "Updates…". "Look for updates every day" in Settings turns the daily check off.

After an update, "What's new" at the bottom of the sidebar opens the release notes on GitHub, until you open or dismiss it. "Release notes" under Settings, General opens them any time.

"Restart now" opens your tabs again afterwards, except files in the editor and hosts that are not saved, but programs that ran in them have ended.

## Removing Lux

Close Lux, then remove it under installed apps, or delete the portable `Lux.exe`. These stay behind:

- `%APPDATA%\Lux`: hosts, settings and password safe.
- `%LOCALAPPDATA%\Lux`: the unpacked X server (the uninstaller removes it).
- `Lux logs` in your documents, if session logging was on.
