<div align="center">

<p><picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/art/logo-on-dark.svg">
  <img src="docs/art/logo-on-light.svg" height="64" alt="Lux">
</picture></p>

**Modern SSH terminal with SFTP, RDP, VNC and X11 built in.**

Fast and flexible. A session manager for all your servers.

<a href="https://github.com/Vib0/lux-tty/releases/latest/download/Lux-Setup.exe"><img src="docs/art/download-windows.svg" height="52" alt="Download for Windows"></a>
<a href="#mac"><img src="docs/art/download-mac.svg" height="52" alt="Download for macOS"></a>
<a href="#linux"><img src="docs/art/download-linux.svg" height="52" alt="Download for Linux, preview"></a>

[Website](https://lux.vibo.sh) &nbsp;·&nbsp; [Wiki](docs/wiki/index.md) &nbsp;·&nbsp; [Releases](https://github.com/Vib0/lux-tty/releases) &nbsp;·&nbsp; [Security](SECURITY.md)

[![Tests](https://github.com/Vib0/lux-tty/actions/workflows/check.yml/badge.svg?branch=main)](https://github.com/Vib0/lux-tty/actions/workflows/check.yml)
[![MIT license](https://img.shields.io/badge/license-MIT-7fd1bd?labelColor=16191b)](LICENSE)
![Platforms: Windows, macOS, Linux (preview)](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux%20%28preview%29-7fd1bd?labelColor=16191b)
[![Terminal: Ghostty engine](https://img.shields.io/badge/terminal-Ghostty%20engine-7fd1bd?labelColor=16191b&logo=ghostty&logoColor=white)](https://ghostty.org)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/shots/demo-light.gif">
  <img src="docs/shots/demo.gif" alt="Three Lux windows, then a recording: a terminal opens, its files follow, a file is edited, four hosts are briefly typed into at once, a production host shows its red frame, the themes change, and a desktop opens over VNC">
</picture>

</div>

## Files

The sidebar shows the server's files and follows `cd`. Drop files on it to upload, double click one to edit it. The
shield opens the folder as root, through `sudo`. `lux nginx.conf` in the terminal opens that file in Lux's editor.

![The files of a server beside its terminal](docs/shots/work.png)

![A config file of a server in the editor](docs/shots/site-editor-dark.png)

The editor has normal, Vim or nano keys. Versions you saved over stay in memory until Lux closes.

## Containers

Lux finds Proxmox guests and Docker and Podman containers by itself when you connect, and lists them under their host. Double click one for a shell.

![Containers listed under their host](docs/shots/site-guests-dark.png)

## Hosts

Built to manage hundreds of servers, whether you connect over SSH, RDP or VNC. Folders, search, tags and pinned hosts.

Missing a connection type? [Tell us which one](https://github.com/Vib0/lux-tty/issues/new?template=idea.yml&title=Connection+type%3A+).

## Terminals

Drag tabs into tiles, or pick hosts and connect them side by side. With Broadcast on, what you type goes to all of
them.

The terminal is Ghostty's engine, and Ghostty theme files work as they are. The line below it shows the server's CPU,
memory, disks and network. PowerShell, cmd, Git Bash and WSL are in the host list too.

## Also

- RDP\* and VNC in tabs. VNC only through SSH.
- X11\* programs from Linux servers, with an X server for each connection.
- Jump hosts, SSH certificates, port forwarding, SOCKS.
- Signed updates inside the app on Windows and macOS.

\* RDP and X11 are Windows only.

## Coming from MobaXterm

Built as an alternative to MobaXterm, and for admins with too many servers.

- Free and MIT licensed. No paid edition, no account, no telemetry.
- Imports from MobaXterm, PuTTY, SecureCRT, mRemoteNG, RDCMan, WinSCP, Ansible, CSV and `~/.ssh/config`. Passwords are not imported.
- The host list is a text file. [Generate it from your inventory](docs/hosts/README.md) or keep it in git.
- Saved passwords are encrypted on your PC (Argon2id, XChaCha20-Poly1305). The Windows SSH agent and Pageant work too.

## Download

| System | File |
| --- | --- |
| Windows | [`Lux-Setup.exe`](https://github.com/Vib0/lux-tty/releases/latest/download/Lux-Setup.exe) or the portable [`Lux.exe`](https://github.com/Vib0/lux-tty/releases/latest/download/Lux.exe) |
| macOS | the Terminal line below, or the `.dmg` for [Apple silicon](https://github.com/Vib0/lux-tty/releases/latest/download/Lux-mac-apple-silicon.dmg) or [Intel](https://github.com/Vib0/lux-tty/releases/latest/download/Lux-mac-intel.dmg) |
| Linux, preview | the Terminal line below, or the [`.deb` or `.tar.gz`](https://github.com/Vib0/lux-tty/releases/latest), [how](docs/wiki/linux.md) |

<a name="mac"></a>
macOS, recommended ([read the script](https://github.com/Vib0/lux-tty/blob/main/scripts/install-mac.sh) first if you like):

```sh
curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-mac.sh | bash
```

With the `.dmg`, macOS stops the first start: press ["Open Anyway"](docs/wiki/mac.md) in Privacy & Security.

<a name="linux"></a>
Linux, preview, x86-64 ([read the script](https://github.com/Vib0/lux-tty/blob/main/scripts/install-linux.sh)). Run it again to update:

```sh
curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-linux.sh | bash
```

Windows with Scoop:

```powershell
scoop bucket add lux https://github.com/Vib0/scoop-lux
scoop install lux-tty
```

The Windows files are not code signed: at the first start choose "More info", then "Run anyway".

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
