#!/bin/bash
set -euo pipefail
# The see-through seconds: AT=<second of the VNC part, or AT_dark, AT_light and so on> glass.sh <folder with off.mov, light.mov, strong.mov>, after
# main.sh has made all five. Nothing blurs what is behind the window on a test screen, so they are filmed on a Mac
# (the demo scene "site-work" over a picture of ours) and put in before the VNC part.
S=$1
cd "$(dirname "$0")/../.."
F=$PWD/crates/app/assets
for t in dark light nord mocha gruvbox; do
  own=AT_$t
  at=${!own:-$AT}
  strip=0x0b0e0d ink=0xe6ebe9 soft=0x8d9994
  [ $t = light ] && strip=0xeef1ef ink=0x16191b soft=0x5d6964
  ffmpeg -v error -y -i docs/shots/demo-$t.mp4 -i $S/off.mov -i $S/light.mov -i $S/strong.mov -filter_complex "
  [0]split[a0][b0];[a0]trim=0:$at,setpts=PTS-STARTPTS[a];[b0]trim=$at,setpts=PTS-STARTPTS[b];
  [1]trim=0:1.3,setpts=PTS-STARTPTS[c1];[2]trim=1.3:2.6,setpts=PTS-STARTPTS[c2];[3]trim=2.6:4,setpts=PTS-STARTPTS[c3];
  [c1][c2][c3]concat=n=3,fps=25,scale=1680:1050,pad=1680:1116:0:0:$strip,drawtext=fontfile=$F/Inter-SemiBold.ttf:fontsize=25:fontcolor=$ink:x=24:y=h-46:text='A see-through window',drawtext=fontfile=$F/Inter-Regular.ttf:fontsize=21:fontcolor=$soft:x=w-tw-24:y=h-43:text='Filmed on a Mac',format=yuv420p,setsar=1[c];
  [a]fps=25,setsar=1[a1];[b]fps=25,setsar=1[b1];[a1][c][b1]concat=n=3[v]" -map "[v]" -c:v libx264 -preset veryslow -crf 23 -tune animation -g 100 -movflags +faststart /tmp/g-$t.mp4
  mv /tmp/g-$t.mp4 docs/shots/demo-$t.mp4
  ffmpeg -v error -y -ss 9 -i docs/shots/demo-$t.mp4 -frames:v 1 -update 1 docs/shots/demo-$t.png
done
for p in dark:demo light:demo-light; do
  ffmpeg -v error -y -i docs/shots/demo-${p%:*}.mp4 -filter_complex "fps=10,scale=1120:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=128:stats_mode=full[p];[b][p]paletteuse=dither=none:diff_mode=rectangle" docs/shots/x.gif
  gifsicle -O3 --lossy=30 docs/shots/x.gif -o docs/shots/${p#*:}.gif
  rm docs/shots/x.gif
done
