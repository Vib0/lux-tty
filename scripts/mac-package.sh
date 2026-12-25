#!/bin/bash
# Packs a finished Mac program: mac-package.sh <program> <folder> <name>, on a Mac.
#
# Makes Lux.app, <name>.dmg with it, and <name>.toml, which scripts/sign.sh signs for the updates. Without MAC_IDENTITY, the name of a "Developer ID Application"
# certificate, the signature names nobody, and macOS asks people to allow Lux in System Settings.
set -euo pipefail
program=$1
folder=$2
name=$3
here=$(cd "$(dirname "$0")/.." && pwd)
version=$(sed -n 's/^version = "\([0-9.]*\).*"$/\1/p' "$here/Cargo.toml" | head -n 1)
identity=${MAC_IDENTITY:--}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app=$work/disk/Lux.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$folder"
cp "$program" "$app/Contents/MacOS/Lux"
chmod 755 "$app/Contents/MacOS/Lux"
sed "s/VERSION/$version/" "$here/packaging/mac/Info.plist" >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp "$here/packaging/mac/icon.icns" "$here/LICENSE" "$here/THIRD-PARTY.md" "$app/Contents/Resources/"

# The hardened runtime keeps other programs of the user out of Lux's memory, and foreign libraries out of
# Lux. It needs no exceptions, so there is no file with entitlements.
time=--timestamp
test "$identity" != - || time=--timestamp=none
codesign --force --options runtime "$time" --sign "$identity" "$app"
codesign --verify --strict --verbose=2 "$app"
signed=$(codesign --display --verbose=2 "$app" 2>&1)
grep -q 'flags=.*runtime' <<<"$signed"

ln -s /Applications "$work/disk/Applications"
# How the window with the two looks. packaging/mac/disk/make.py made both files.
mkdir "$work/disk/.background"
cp "$here/packaging/mac/disk/background.tiff" "$work/disk/.background/"
cp "$here/packaging/mac/disk/DS_Store" "$work/disk/.DS_Store"
# Now and then something else on the machine still looks at the new disk.
for try in 1 2 3; do
    if hdiutil create -volname Lux -srcfolder "$work/disk" -fs HFS+ -format UDZO -ov "$folder/$name.dmg"; then
        break
    fi
    test "$try" != 3
    sleep 5
done
cd "$folder"
shasum -a 256 "$name.dmg" >"$name.dmg.sha256"
{
    grep -m 1 '^version = ' "$here/Cargo.toml"
    printf 'size = %s\nsha256 = "%s"\n' "$(stat -f %z "$name.dmg")" "$(cut -d ' ' -f 1 "$name.dmg.sha256")"
} >"$name.toml"
