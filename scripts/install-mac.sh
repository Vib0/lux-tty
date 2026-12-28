#!/bin/bash
# Installs the latest Lux on a Mac:
#   curl -fsSL https://raw.githubusercontent.com/Vib0/lux-tty/main/scripts/install-mac.sh | bash
#
# Fetches the .dmg of the latest release, compares its checksum, and copies Lux.app into Applications, or into
# the one in your own folder if you may not write there. No administrator rights, and nothing is switched off.
# Lux updates itself afterwards.
set -euo pipefail

releases=https://github.com/Vib0/lux-tty/releases/latest/download

fail() {
    echo "Not installed. $1" >&2
    exit 1
}

fetch() {
    curl --proto '=https' --tlsv1.2 -fL "$@" || fail "The download failed. The file for Intel Macs can come later than the rest of a new release."
}

# Removes only what this script made. A disk that is still open keeps its folder.
clean() {
    hdiutil detach -quiet -force "$work/disk" 2>/dev/null || true
    rm -f "$work/$name.dmg" "$work/$name.toml"
    rmdir "$work/disk" "$work" 2>/dev/null || true
    test -z "$new" || rm -rf "$new"
}

# In a function, so that half a script does nothing.
main() {
    test "$(uname -s)" = Darwin || fail "This is for Macs."
    local major
    major=$(sw_vers -productVersion | cut -d . -f 1)
    test "$major" -ge 13 || fail "Lux needs macOS 13 or newer."
    # The processor itself, also when this shell runs translated for the other one.
    if test "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1; then
        name=Lux-mac-apple-silicon
    else
        name=Lux-mac-intel
    fi

    local place
    for place in /Applications "$HOME/Applications"; do
        test ! -e "$place/Lux.app" || fail "$place/Lux.app is there already. It updates itself: Settings, Updates."
    done
    place=/Applications
    if ! test -w "$place"; then
        place=$HOME/Applications
        mkdir -p "$place"
    fi

    new=
    work=$(mktemp -d)
    trap clean EXIT
    mkdir "$work/disk"
    cd "$work"
    echo "Fetching $name.dmg"
    fetch --progress-bar -o "$name.dmg" "$releases/$name.dmg"
    fetch -sS -o "$name.toml" "$releases/$name.toml"
    local sha256
    sha256=$(sed -n 's/^sha256 = "\([0-9a-f]\{64\}\)"$/\1/p' "$name.toml")
    test -n "$sha256" || fail "The release has no checksum."
    shasum -a 256 -c - <<<"$sha256  $name.dmg" >/dev/null || fail "The checksum does not match."
    hdiutil attach -quiet -nobrowse -readonly -noautoopen -mountpoint "$work/disk" "$name.dmg" ||
        fail "The disk image does not open."
    codesign --verify --strict "$work/disk/Lux.app" || fail "The app in it is damaged."
    # Beside its place first, so that there is never half an app.
    new=$place/Lux.app.$$.new
    ditto "$work/disk/Lux.app" "$new"
    test ! -e "$place/Lux.app" || fail "$place/Lux.app is there already."
    mv "$new" "$place/Lux.app"
    new=
    echo "Installed: $place/Lux.app"
}

main
