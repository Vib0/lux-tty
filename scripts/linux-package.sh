#!/bin/bash
# Packs a finished Linux program: linux-package.sh <program> <folder>
#
# Makes a .deb for Debian and Ubuntu, a .tar.gz for everything else, and an AppImage, which starts without installing. All
# run on systems with the glibc of the computer that built the program, or a newer one.
set -euo pipefail
program=$1
folder=$2
here=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$here/Cargo.toml" | head -n 1)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root=$work/root
install -D -m 755 "$program" "$root/usr/bin/lux-tty"
install -D -m 644 "$here/packaging/linux/lux-tty.desktop" "$root/usr/share/applications/lux-tty.desktop"
install -D -m 644 "$here/crates/app/assets/icon.svg" "$root/usr/share/icons/hicolor/scalable/apps/lux-tty.svg"
install -D -m 644 "$here/LICENSE" "$root/usr/share/doc/lux-tty/copyright"
install -D -m 644 "$here/THIRD-PARTY.md" "$root/usr/share/doc/lux-tty/THIRD-PARTY.md"

glibc=$(objdump -T "$program" | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -n 1 | cut -d _ -f 2)
mkdir -p "$root/DEBIAN" "$folder"
# A dash would begin Debian's own part of the version, and ~ sorts before the finished version.
cat >"$root/DEBIAN/control" <<END
Package: lux-tty
Version: ${version/-/\~}
Architecture: amd64
Maintainer: The Lux project <noreply@github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f 1)
Depends: libc6 (>= $glibc), libgcc-s1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libvulkan1, libfontconfig1
Recommends: mesa-vulkan-drivers | vulkan-icd, xdg-desktop-portal, xwayland
Section: net
Priority: optional
Description: Terminals, files and remote desktops in one window
 SSH terminals in tabs and splits, with the server's files beside them.
 A preview: Lux is made for Windows first, and tried far less on Linux.
END
dpkg-deb --root-owner-group -Zxz --build "$root" "$folder/lux-tty_${version}_amd64.deb"
rm -r "$root/DEBIAN"
tar -C "$root/usr" --owner=0 --group=0 --sort=name -czf "$folder/lux-tty-$version-linux-x64.tar.gz" .

# An AppImage is a small program of the AppImage project, which mounts the image behind it and starts AppRun there.
runtime=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
curl -fsSL --retry 3 -o "$work/runtime" "$runtime"
echo "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d  $work/runtime" | sha256sum --check
# Programs that update AppImages read these, and what the runtime has room for: where the newest one is.
cat >>"$root/usr/share/applications/lux-tty.desktop" <<END
X-AppImage-Name=Lux
X-AppImage-Version=$version
X-AppImage-Arch=x86_64
X-AppImage-Homepage=https://github.com/Vib0/lux-tty
X-AppImage-UpdateURL=https://github.com/Vib0/lux-tty
END
place=$(objdump -h "$work/runtime" | awk '$2 == ".upd_info" && $3 == "00000400" { print $6 }')
[[ -n $place ]] || { echo "The runtime has no room for where updates are" >&2; exit 1; }
printf %s 'gh-releases-zsync|Vib0|lux-tty|latest|lux-tty-*-x86_64.AppImage.zsync' |
  dd of="$work/runtime" bs=1 seek="$((16#$place))" conv=notrunc status=none
ln -s usr/bin/lux-tty "$root/AppRun"
ln -s usr/share/applications/lux-tty.desktop "$root/lux-tty.desktop"
ln -s usr/share/icons/hicolor/scalable/apps/lux-tty.svg "$root/lux-tty.svg"
ln -s lux-tty.svg "$root/.DirIcon"
mksquashfs "$root" "$work/image" -root-owned -comp zstd -quiet -no-progress
image=$folder/lux-tty-$version-x86_64.AppImage
cat "$work/runtime" "$work/image" >"$image"
chmod 755 "$image"
# With it, only the parts that changed are downloaded.
(cd "$folder" && zsyncmake -u "${image##*/}" "${image##*/}")
(cd "$folder" && sha256sum lux-tty[-_]"$version"*)
