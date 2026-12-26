# Linux

The Linux build is a preview.

Each [release](https://github.com/Vib0/lux-tty/releases) has a `.deb` (Ubuntu 22.04, Debian 12 and newer) and a `.tar.gz` (glibc 2.35 or newer), both x86-64. Vulkan is required.

```sh
sudo apt install ./lux-tty_*_amd64.deb
# or
mkdir -p ~/.local && tar -xzf lux-tty-*-linux-x64.tar.gz -C ~/.local    # starts as ~/.local/bin/lux-tty
```

To check a download: `sha256sum -c --ignore-missing SHA256SUMS`.

Not on Linux: [Remote Desktop](remote-desktop.md), [X11](x11.md), in-app updates and "Import from PuTTY" (`.reg` exports still import).

Lux keeps its files in `~/.config/lux`.
