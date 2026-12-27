#!/bin/bash
# Installs or updates Lux on Linux:
#   curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-linux.sh | bash
#
# Fetches the .tar.gz of the latest release, compares its checksum, and puts Lux into ~/.local. No administrator
# rights. Lux does not update itself on Linux: run this again.
set -euo pipefail

releases=https://github.com/Vib0/lux-tty/releases

fail() {
    echo "Not installed. $1" >&2
    exit 1
}

fetch() {
    curl --proto '=https' --tlsv1.2 -fL "$@" || fail "The download failed."
}

# Removes only what this script made.
clean() {
    rm -rf "$work"
    test -z "$new" || rm -f "$new"
}

# Libraries the program asks for that this system does not have. The .deb brings them by itself.
missing() {
    local cache library
    cache=$(PATH=$PATH:/sbin:/usr/sbin ldconfig -p 2>/dev/null) || return 0
    for library in libvulkan.so.1 libxkbcommon.so.0 libxkbcommon-x11.so.0 libX11.so.6 libX11-xcb.so.1 libxcb.so.1 \
        libXcursor.so.1 libXi.so.6 libfontconfig.so.1; do
        case $cache in *"$library "*) ;; *) printf ' %s' "$library" ;; esac
    done
}

# In a function, so that half a script does nothing.
main() {
    test "$(uname -s)" = Linux || fail "This is for Linux."
    test "$(uname -m)" = x86_64 || fail "Lux for Linux is x86-64 only."
    local glibc
    glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null) || fail "Lux needs glibc 2.35 or newer. This system has another C library."
    glibc=${glibc##* }
    test "$(printf '%s\n' 2.35 "$glibc" | sort -V | head -n 1)" = 2.35 ||
        fail "Lux needs glibc 2.35 or newer, this system has $glibc."
    test -z "${SUDO_USER:-}" || test "$(id -u)" != 0 || fail "Run it without sudo."
    if dpkg-query -W -f '${Status}' lux-tty 2>/dev/null | grep -q ' installed$'; then
        fail "The .deb is installed. Update it with the new .deb, or remove it first: sudo apt remove lux-tty"
    fi

    new=
    work=$(mktemp -d)
    trap clean EXIT

    # The list of checksums names the file, and with it the latest version.
    local sums line name version
    sums=$(fetch -sS "$releases/latest/download/SHA256SUMS")
    line=$(grep -E '^[0-9a-f]{64}  lux-tty-[0-9A-Za-z.-]+-linux-x64\.tar\.gz$' <<<"$sums") ||
        fail "The latest release has no file for Linux."
    name=${line##* }
    version=${name#lux-tty-}
    version=${version%-linux-x64.tar.gz}

    echo "Fetching $name"
    fetch --progress-bar -o "$work/$name" "$releases/download/v$version/$name"
    (cd "$work" && sha256sum -c - <<<"$line" >/dev/null 2>&1) || fail "The checksum does not match."
    mkdir "$work/files"
    tar -xzf "$work/$name" -C "$work/files" --no-same-owner

    local place=$HOME/.local
    local program=$place/bin/lux-tty
    local entry=share/applications/lux-tty.desktop
    local icon=share/icons/hicolor/scalable/apps/lux-tty.svg
    mkdir -p "$place/bin" "$place/share/applications" "$place/share/icons/hicolor/scalable/apps" "$place/share/doc"
    # Beside its place first, so that there is never half a program, also while Lux is running.
    new=$program.$$.new
    cp "$work/files/bin/lux-tty" "$new"
    chmod 755 "$new"
    mv -f "$new" "$program"
    new=
    cp "$work/files/$icon" "$place/$icon"
    cp -R "$work/files/share/doc/lux-tty" "$place/share/doc/"
    # The full path, because the desktop may not look in ~/.local/bin.
    local line_
    while IFS= read -r line_; do
        case $line_ in
            Exec=*) printf 'Exec="%s"\n' "$program" ;;
            *) printf '%s\n' "$line_" ;;
        esac
    done <"$work/files/$entry" >"$place/$entry"

    echo "Installed: Lux $version in $program"
    case :$PATH: in
        *":$place/bin:"*) ;;
        *) echo "$place/bin is not in PATH. Start Lux from the applications menu, or add it to PATH." ;;
    esac
    local libraries
    libraries=$(missing)
    test -z "$libraries" || echo "Install these libraries before you start Lux:$libraries"
}

main
