#!/bin/bash
# Builds X.Org's own server for Windows, with only what Lux needs of it. Runs in Cygwin on GitHub
# (see .github/workflows/x11.yml).
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
out=$(cygpath -u "$1")
. "$here/versions"

work=$(mktemp -d)
cd "$work"
# Any of them will do: what arrives is compared with the sum X.Org announced.
for site in https://www.x.org/releases https://ftp.x.org/pub https://xorg.freedesktop.org/releases \
    https://mirror.csclub.uwaterloo.ca/x.org https://ftp.gwdg.de/pub/x11/x.org/pub; do
    curl -fsSL --connect-timeout 15 --max-time 120 -o server.tar.xz \
        "$site/individual/xserver/xorg-server-$XSERVER.tar.xz" && break
done
echo "$XSERVER_SHA256  server.tar.xz" | sha256sum -c -
tar xf server.tar.xz
cd "xorg-server-$XSERVER"
# The published archive lacks this header of hw/xwin.
[ -e hw/xwin/winauth.h ] || cat > hw/xwin/winauth.h <<'END'
#include <xcb/xcb.h>
#include <X11/Xmd.h>
BOOL winGenerateAuthorization(void);
xcb_auth_info_t *winGetXcbAuthInfo(void);
END

patch -p1 --fuzz=0 < "$here/lux.patch"

# Left out: every way in from the network, OpenGL inside the server, video, and what only a server
# with its own screen and devices needs. What is not in the program can't be attacked.
meson setup build --prefix=/usr --buildtype=release \
    -Dc_args="-fstack-protector-strong -D_FORTIFY_SOURCE=2" \
    -Dxwin=true -Dxorg=false -Dxnest=false -Dxvfb=false -Dxephyr=false -Dglamor=false \
    -Dlisten_tcp=false -Dlisten_unix=true -Dlisten_local=true -Dipv6=false \
    -Dxdmcp=false -Dxdm-auth-1=false -Dsecure-rpc=false \
    -Dglx=false -Ddri1=false -Ddri2=false -Ddri3=false -Dxv=false -Dxvmc=false -Ddga=false \
    -Dmitshm=false -Dxres=false -Dxselinux=false -Dxcsecurity=true \
    -Dudev=false -Dhal=false -Dint10=false -Dpciaccess=false -Dsystemd_logind=false \
    -Dsha1=CryptoAPI -Ddocs=false -Ddevel-docs=false -Ddocs-pdf=false \
    -Dxkb_dir=/usr/share/X11/xkb -Dxkb_bin_dir=/usr/bin -Dxkb_output_dir=/tmp \
    -Ddefault_font_path=built-ins > meson.txt || { grep -E 'ERROR|found: NO' meson.txt; exit 1; }
ninja -C build -k 0 hw/xwin/XWin.exe > ninja.txt || { grep -E -A12 'FAILED|error' ninja.txt; exit 1; }

rm -rf "$out"
mkdir -p "$out/bin" "$out/etc" "$out/tmp" "$out/usr/share/X11"
cp build/hw/xwin/XWin.exe /usr/bin/xkbcomp.exe "$out/bin/"
# The server starts xkbcomp through a shell. This one is small.
cp /usr/bin/dash.exe "$out/bin/sh.exe"
cp -rL /usr/share/X11/xkb "$out/usr/share/X11/xkb"
strip "$out"/bin/*.exe
# The libraries they load, but not Windows' own.
for program in "$out"/bin/*.exe; do ldd "$program"; done |
    sed -n 's/^.* => \(\/usr\/bin\/[^ ]*\) .*/\1/p' | sort -u | tee libraries
xargs -a libraries cp -t "$out/bin/"

# Whose they are, and under which licence.
{ xargs -a libraries -n1 cygcheck -f; cygcheck -f /usr/bin/dash.exe /usr/bin/xkbcomp.exe; } |
    sort -u > packages
mkdir "$out/licenses"
{ echo "xorg-server-$XSERVER"; cat packages; } | tee "$out/licenses/packages.txt"
cp COPYING "$out/licenses/xorg-server"
while read -r package; do
    name=${package%-*-*}
    base=$(cygcheck -l "$name" | grep -iE '/(copying|licen[cs]e|copyright)[^/]*$' || true)
    # Some packages come without. libxcb1 has the one of all libraries from its source.
    case $name in
        libbrotli*) base=$here/licenses/brotli ;;
        libbz2*) base=$here/licenses/bzip2 ;;
        libgcc1) base=$here/licenses/libgcc ;;
        libxcb-icccm4) base=$here/licenses/xcb-util-wm ;;
        zlib0) base=$here/licenses/zlib ;;
        libxcb-composite0 | libxcb-shm0 | libxcb-xfixes0) continue ;;
    esac
    [ -n "$base" ] || { echo "no licence file: $name"; exit 1; }
    for file in $base; do cp "$file" "$out/licenses/$name-$(basename "$file")"; done
done < packages

# The Cygwin library is LGPL and libgcc is GPL, so their source goes with the program. The list it is
# checked against was signed by Cygwin, and its installer checked that.
mkdir -p "$out-source"
list=$(echo /cygdrive/c/cygwin-packages/*/x86_64/setup.ini)
for source in "$(grep '^cygwin-[0-9]' packages)" "$(sed -n 's/^libgcc1-/gcc-/p' packages)"; do
    read -r _ path _ sum < <(grep -m1 "^source: .*/$source-src\.tar" "$list")
    curl -fsSL --retry 3 -o "$out-source/$(basename "$path")" "$CYGWIN_SITE$path"
    echo "$sum  $out-source/$(basename "$path")" | sha512sum -c -
done
cp "$work/server.tar.xz" "$out-source/xorg-server-$XSERVER.tar.xz"
cp -r "$here/build.sh" "$here/lux.patch" "$here/versions" "$here/licenses" "$out-source/"
ls -l "$out-source"

# In a fixed order and without dates, so that the same files give the same archive.
tar -C "$out" --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --hard-dereference \
    -czf "$out.tar.gz" bin etc licenses usr
ls -l "$out.tar.gz"
