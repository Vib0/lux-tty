<div align="center">

<p><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/art/logo-on-dark.svg">
  <img src="docs/art/logo-on-light.svg" height="64" alt="Lux">
</picture></p>

**Modern SSH terminal with SFTP, RDP, VNC and X11 built in.**

Fast and flexible. A session manager for all your servers.

<a href="https://github.com/Vib0/lux-tty/releases/latest/download/Lux-Setup.exe"><img src="docs/art/download-windows.svg" height="52" alt="Download for Windows"></a>
<a href="https://github.com/Vib0/lux-tty/releases/latest/download/Lux.exe"><img src="docs/art/download-windows-portable.svg" height="52" alt="Download for Windows, portable"></a>
<a href="#mac"><img src="docs/art/download-mac.svg" height="52" alt="Download for macOS"></a>
<a href="#linux"><img src="docs/art/download-linux.svg" height="52" alt="Download for Linux, preview"></a>

[Website](https://lux.vibo.sh) &nbsp;·&nbsp; [Wiki](docs/wiki/index.md) &nbsp;·&nbsp; [Releases](https://github.com/Vib0/lux-tty/releases) &nbsp;·&nbsp; [Security](SECURITY.md)

[![Tests](https://github.com/Vib0/lux-tty/actions/workflows/check.yml/badge.svg?branch=main)](https://github.com/Vib0/lux-tty/actions/workflows/check.yml)
[![MIT license](https://img.shields.io/badge/license-MIT-7fd1bd?labelColor=16191b)](LICENSE)
![Platforms: Windows, macOS, Linux (preview)](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux%20%28preview%29-7fd1bd?labelColor=16191b)
[![Terminal: Ghostty engine](https://img.shields.io/badge/terminal-Ghostty%20engine-7fd1bd?labelColor=16191b&logo=ghostty&logoColor=white)](https://ghostty.org)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/shots/demo-light.gif">
  <img src="docs/shots/demo.gif" alt="Lux windows in several themes, then a recording: a terminal opens, its files follow, a file is edited, the files open as root after sudo, a tmux session is attached, four hosts are typed into at once, a background image is shown and a desktop opens over VNC">
</picture>

</div>

## About

Lux is an SSH terminal and session manager, built as a faster and simpler alternative to MobaXterm. It stays quick with hundreds of servers.

- Built for speed: written in Rust, based on [libghostty](https://ghostty.org)
- Files follow `cd` and open in a built-in editor, also as root through `sudo`
- Finds Proxmox guests, Docker and Podman containers, and tmux, screen and herdr sessions by itself
- Broadcast: type into several servers at once
- RDP\*, VNC and X11\* built in
- Imports from MobaXterm, PuTTY, mRemoteNG and more

Free and MIT licensed. No paid edition, no account, no telemetry.

\* RDP is Windows only, X11 Windows and Linux.

## Files

The sidebar shows the server's files, or those of a local shell, and follows `cd`. Drop files on it to upload,
double click one to edit it. The shield opens the folder as root, through `sudo`. With "Files follow sudo" on, the
list opens as root while the shell is root. `lux nginx.conf` in the terminal opens that file in Lux's editor.

![Two Lux windows: the files of a server beside its terminal, and a config file of that server in the editor](docs/shots/files.png)

The editor has normal, Vim or nano keys. Versions you saved over stay in memory until Lux closes.

## Containers and sessions

Lux finds Proxmox guests and Docker and Podman containers by itself when you connect, and lists them under their host.
Double click one for a shell. Running tmux, screen and herdr sessions of your user are listed there too: double click one to
attach to it in a new tab.

![Hosts with system icons, containers and sessions listed under them, and four terminals in tiles with Broadcast on](docs/shots/sessions.png)

## Hosts

Built to manage hundreds of servers, whether you connect over SSH, RDP or VNC. Folders, search, tags and pinned hosts.

Missing a connection type? [Tell us which one](https://github.com/Vib0/lux-tty/issues/new?template=idea.yml&title=Connection+type%3A+).

## Terminals

Drag tabs into tiles, or pick hosts and connect them side by side. With Broadcast on, what you type goes to all of
them.

The terminal is Ghostty's engine, and Ghostty theme files work as they are. The line below it shows the server's CPU,
memory, disks and network. PowerShell, cmd, Git Bash and WSL are in the host list too.

## Looks

Support for many customizable themes, transparency, custom background images, blur and more

[Take a look at some themes](docs/wiki/themes.md#some-examples)

![Three Lux windows: a Nord theme, a light theme, and a background image with blur](docs/shots/look.png)

## Also

- RDP\* and VNC in tabs. VNC only through SSH.
- X11\* programs from Linux servers, kept apart from those of other servers.
- Jump hosts, SSH certificates, port forwarding, SOCKS.
- Signed updates inside the app on Windows and macOS.
- Interface in English and [简体中文](README.zh-CN.md).

\* RDP is Windows only, X11 Windows and Linux.

## Coming from MobaXterm

- Imports from MobaXterm, PuTTY, SecureCRT, mRemoteNG, RDCMan, WinSCP, Ansible, CSV and `~/.ssh/config`. Passwords are not imported.
- The host list is a text file. [Generate it from your inventory](docs/hosts/README.md) or keep it in git.
- Saved passwords are encrypted on your PC (Argon2id, XChaCha20-Poly1305). The Windows SSH agent and Pageant work too.

## Install

### Windows

Download [**Lux-Setup.exe**](https://github.com/Vib0/lux-tty/releases/latest/download/Lux-Setup.exe), or the portable [**Lux.exe**](https://github.com/Vib0/lux-tty/releases/latest/download/Lux.exe).
The files are not code signed: at the first start choose "More info", then "Run anyway".

Or with Scoop:

```powershell
scoop bucket add lux https://github.com/Vib0/scoop-lux
scoop install lux-tty
```

<a name="mac"></a>
### macOS

Paste into Terminal ([read the script](https://github.com/Vib0/lux-tty/blob/main/scripts/install-mac.sh)):

```sh
curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-mac.sh | bash
```

Or download the `.dmg` for [Apple silicon](https://github.com/Vib0/lux-tty/releases/latest/download/Lux-mac-apple-silicon.dmg) or [Intel](https://github.com/Vib0/lux-tty/releases/latest/download/Lux-mac-intel.dmg), and press ["Open Anyway"](docs/wiki/mac.md) in Privacy & Security at the first start.

<a name="linux"></a>
### Linux (preview)

Paste into a terminal ([read the script](https://github.com/Vib0/lux-tty/blob/main/scripts/install-linux.sh)). Run it again to update:

```sh
curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-linux.sh | bash
```

Or take the [`.deb`, `.tar.gz` or AppImage](https://github.com/Vib0/lux-tty/releases/latest) and see [how](docs/wiki/linux.md). x86-64 only.

[Keyboard shortcuts](docs/wiki/shortcuts.md) &nbsp;·&nbsp; [Not supported](docs/wiki/limits.md)

## Build

```sh
git clone https://github.com/Vib0/lux-tty.git && cd lux-tty
cargo run --release -p tty-app
```

[CONTRIBUTING.md](CONTRIBUTING.md) &nbsp;·&nbsp; [Issues](https://github.com/Vib0/lux-tty/issues)

Written in Rust, built on [Ghostty](https://ghostty.org)'s terminal engine, [Rune](https://github.com/anomalyco/rune),
[russh](https://github.com/Eugeny/russh) and [RustCrypto](https://github.com/RustCrypto). [Third-party code](THIRD-PARTY.md).

<sub>MobaXterm is a product of Mobatek. Lux is not affiliated with them. The hosts in the pictures are made up. [MIT](LICENSE)</sub>
