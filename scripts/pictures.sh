#!/bin/bash
# Makes the pictures in docs/shots again, with made-up hosts. Needs ffmpeg and no display.
# The recordings (demo*.gif and demo-*.mp4) come from scripts/demo.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --locked -p tty-app --features demo
# Settings of their own, so that nobody's real hosts get into a picture.
TTY_CONFIG_DIR=$(mktemp -d)
export TTY_CONFIG_DIR
whole=$(mktemp -d)
snap() { target/debug/tty-app --scene "$1" --snap "$2" --size 1180x760 --scale 2; }
cut() { ffmpeg -v error -y -i "$1" -vf "$2" -frames:v 1 -update 1 "$3"; }

# The website shows parts at their real size, once per theme it offers.
for theme in dark light nord mocha gruvbox; do
  # The editor needs a few frames before all its lines are drawn.
  for part in files editor guests; do
    target/debug/tty-app --scene "site-$part-$theme" --snap "$whole/$part.png" --size 1180x760 --scale 2 --frames 60
    cut "$whole/$part.png" crop=2360:1520:0:0 "docs/shots/site-$part-$theme.png"
  done
cp docs/shots/site-files-dark.png docs/shots/work.png
  snap "site-tiles-$theme" "$whole/tiles.png"
  cut "$whole/tiles.png" crop=2360:1420:0:80 "docs/shots/site-tiles-$theme.png"
  # The picture shown before the recording plays.
  ffmpeg -v error -y -ss 9 -i "docs/shots/demo-$theme.mp4" -frames:v 1 -update 1 "docs/shots/demo-$theme.png"
done
cp docs/shots/site-files-dark.png docs/shots/work.png
