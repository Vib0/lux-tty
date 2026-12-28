# Mac

Lux needs macOS 13 or newer. The differences from Windows are listed under [What is missing](#what-is-missing).

## Install

Recommended, from Terminal ([read the script](https://github.com/Vib0/lux-tty/blob/main/scripts/install-mac.sh) first if you like):

```
curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-mac.sh | bash
```

The script downloads the latest release, checks its checksum and copies Lux to Applications. macOS then starts it without
a warning ([what this checks](https://github.com/Vib0/lux-tty/blob/main/SECURITY.md#on-a-mac)).

## With the .dmg

Use `Lux-mac-apple-silicon.dmg` for M processors and `Lux-mac-intel.dmg` for Intel. Drag Lux to Applications and start
it from there. Lux is not registered with Apple, so macOS blocks the first start.

1. Open Lux. macOS says it could not check it. Press Done, not "Move to Trash".
2. Open System Settings, Privacy & Security, scroll down, and press "Open Anyway" beside Lux.
3. Confirm with an administrator's password.

A Mac that a company manages may not allow it. To check a download first, compare `shasum -a 256 Lux-mac-*.dmg` with
the `sha256` in the `.toml` file of the same name in the release.

## After installing

Allow access to the local network when macOS asks, or Lux can't reach servers there. To change it later: System
Settings, Privacy & Security, Local Network.

Updates work as on Windows, if Lux is in Applications. After an update macOS may ask about the local network again, and
Lux asks for the master password once.

## What is missing

- Remote Desktop. Hosts of that kind stay in the list, but don't open.
- Graphical programs of a server (X11).
- Importing what PuTTY keeps on the same computer. An exported file works.

## Transparency

You can change the transparency under Settings, Display.

## Keys

| | |
| --- | --- |
| New terminal, new host | ⌘T, ⌘N |
| Split right, split down | ⌘D, ⇧⌘D |
| Close the terminal or file | ⌘W |
| Next and previous tab | ⌃⇥, ⌃⇧⇥ |
| Go to a tab by its number | ⌘1 to ⌘9 |
| Go to the pane beside | ⌥⌘ and an arrow |
| Search hosts and commands | ⇧⌘P |
| Hotkeys | ⇧⌘K |
| Find in the output | ⌘F |
| Copy, paste, select all | ⌘C, ⌘V, ⌘A |
| Files or hosts | ⇧⌘O |
| Open a link in a terminal | ⌘ and a click |
| Delete in a list | ⌘⌫ |

You can [change the hotkeys](shortcuts.md#changing-them). Ctrl goes to the program in the terminal. Option types characters, such as @ on a German keyboard, and does not work as
Alt.

## Files

Hosts, settings and the safe are in `~/Library/Application Support/Lux`. SSH keys, `known_hosts` and the agent are
shared with `ssh`.
