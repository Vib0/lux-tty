#!/bin/bash
# Makes the README's pictures again, with made-up hosts. Needs a display, Python with Pillow and pngquant.
set -euo pipefail
cd "$(dirname "$0")/../.."
target=${CARGO_TARGET_DIR:-target}
cargo build --locked -p tty-app --features demo
# Settings of their own, so that nobody's real hosts get into a picture.
TTY_CONFIG_DIR=$(mktemp -d)
export TTY_CONFIG_DIR
whole=$(mktemp -d)
snap() { "$target/debug/tty-app" --scene "readme-$1" --snap "$whole/${3:-$1}.png" --size "$2" --scale 2 --frames 60; }
join() { python3 scripts/demo/collage.py "$@"; }

# Widths and places are in pixels of the result, which GitHub shows about 850 wide.
snap files 920x600
snap editor 860x600
join docs/shots/files.png 1480:1400 "$whole/files.png:0:0" "$whole/editor.png:880:520"

for part in theme light image; do snap $part 820x540; done
join docs/shots/look.png 1180 "$whole/theme.png:0:0" "$whole/light.png:590:230" "$whole/image.png:1180:460"

snap sessions 880x720
snap tiles 940x620
join docs/shots/sessions.png 1280:1420 "$whole/sessions.png:0:0" "$whole/tiles.png:940:520"

# The cover, which also opens the recording, and its two sizes for link previews and posts.
export LUX_DEMO_BUTTONS=1
snap cover 920x640 front
snap files 1000x620 left-low
snap editor 860x580 left
rsvg-convert -h 400 docs/art/logo-on-dark.svg -o "$whole/logo.png"
for size in 2240x1488:docs/shots/cover.png 1600x900:${PACK:-$whole}/cover-1600x900.png 1200x630:${PACK:-$whole}/cover-1200x630.png; do
  python3 scripts/demo/cover.py "${size#*:}" "${size%:*}" "$whole"/{logo,left,left-low,front}.png
done
echo "$whole"
