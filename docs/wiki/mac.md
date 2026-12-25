# Mac

Lux for macOS has what the Windows version has, except what is listed under [What is missing](#what-is-missing).

Lux needs macOS 13 or newer.

## Install

Recommended, from Terminal ([read the script](https://github.com/Vib0/lux-tty/blob/main/scripts/install-mac.sh) first if you like):

```
curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-mac.sh | bash
```

It fetches the latest release for your Mac, compares its checksum and copies Lux to Applications. macOS doesn't stop
the first start then ([what this checks](https://github.com/Vib0/lux-tty/blob/main/SECURITY.md#on-a-mac)).

## With the .dmg

Each release has `Lux-mac-apple-silicon.dmg` for Macs with an M processor, and `Lux-mac-intel.dmg` for older ones.
Open the file, drag Lux to Applications and start it from there. Lux is not registered with Apple, so macOS stops it
once. The install window shows the drag to Applications and names "Open Anyway" too.

1. Open Lux. macOS says it could not check it. Press Done, not "Move to Trash".
2. Open System Settings, Privacy & Security, scroll down, and press "Open Anyway" beside Lux.
3. Confirm with an administrator's password.

A Mac that a company manages may not allow it. To check a download first, compare `shasum -a 256 Lux-mac-*.dmg` with
the `.sha256` file of the same release.

## After installing

macOS then asks whether Lux may find devices in your local network. Allow it, or Lux can't reach servers there. If you
said no: System Settings, Privacy & Security, Local Network.

Lux updates itself, as on Windows. macOS stops only the first start of a download, not an update. Lux has to be
in Applications for it. After an update macOS may ask once more about the local network, and Lux asks for the
master password once.

## What is missing

- Remote Desktop. Hosts of that kind stay in the list, but don't open.
- Graphical programs of a server (X11).
- Importing what PuTTY keeps on the same computer. An exported file works.

## Transparency

It is in Settings, Look.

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
| Find in the output | ⌘F |
| Copy, paste, select all | ⌘C, ⌘V, ⌘A |
| Files or hosts | ⇧⌘O |
| Open a link in a terminal | ⌘ and a click |
| Delete in a list | ⌘⌫ |

Ctrl always goes to the program in the terminal. Option types characters, such as @ on a German keyboard, so it is not
Alt for programs.

## Files

Hosts, settings and the safe are in `~/Library/Application Support/Lux`. Keys, `known_hosts` and the SSH agent are the
ones `ssh` uses in Terminal.
