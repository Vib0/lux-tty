# Linux

The Linux build is a preview.

Paste this into a terminal ([read the script](https://github.com/Vib0/lux-tty/blob/main/scripts/install-linux.sh) first if you like):

```sh
curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-linux.sh | bash
```

It puts the latest release into `~/.local`, checks its checksum and adds Lux to the applications menu, without `sudo`. Run it again to update. x86-64, glibc 2.35 or newer and Vulkan are required.

To remove it:

```sh
rm -r ~/.local/bin/lux-tty ~/.local/share/applications/lux-tty.desktop ~/.local/share/icons/hicolor/scalable/apps/lux-tty.svg ~/.local/share/doc/lux-tty
```

## By hand

Each [release](https://github.com/Vib0/lux-tty/releases) has a `.deb` (Ubuntu 22.04, Debian 12 and newer), a `.tar.gz` and an `.AppImage`, which runs without installing.

```sh
sudo apt install ./lux-tty_*_amd64.deb
# or
mkdir -p ~/.local && tar -xzf lux-tty-*-linux-x64.tar.gz -C ~/.local    # starts as ~/.local/bin/lux-tty
# or
chmod +x lux-tty-*.AppImage && ./lux-tty-*.AppImage
```

The AppImage uses the libraries of your desktop, as the others do, and needs `fusermount3` (package `fuse3`). Without that, start it with `--appimage-extract-and-run`. From 0.1.4 on, programs such as AppImageUpdate can update it.

To check a download: `sha256sum -c --ignore-missing SHA256SUMS`.

Not on Linux: [Remote Desktop](remote-desktop.md), in-app updates and "Import from PuTTY" (`.reg` exports still import).

[X11 forwarding](x11.md) needs the package `xwayland` on a Wayland desktop. Ubuntu's desktop has it, and the `.deb` brings it along.

Lux keeps its files in `~/.config/lux`.
