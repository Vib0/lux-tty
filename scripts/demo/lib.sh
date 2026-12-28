# What the recordings share: a screen of their own, Lux with made-up hosts, and hands. Source it.
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=/tmp/lux-demo
lux=${LUX:-$here/../../target/release/tty-app}
theme=${THEME:-Default dark} # any of Lux's, by its name
case $theme in *light | *Light | *Latte | *Day | *Dawn) appearance=light ;; *) appearance=dark ;; esac
# The window has 1120 x 700 points, each 1.5 pixels wide, so that text stays sharp on the page.
size=1680x1050
export WINIT_X11_SCALE_FACTOR=1.5
export DISPLAY=:23

begin() { # A window without a frame, that fills the screen.
  "$here/servers.sh" start
  Xvfb $DISPLAY -screen 0 "${size}x24" >/dev/null 2>&1 &
  screen=$!
  sleep 1
  cat >$work/openbox.xml <<'END'
<openbox_config xmlns="http://openbox.org/3.4/rc"><applications><application class="*">
<decor>no</decor><maximized>true</maximized></application>
<application class="Xdg-desktop-portal-gtk"><decor>no</decor><maximized>false</maximized>
<position force="yes"><x>center</x><y>center</y></position><size><width>1200</width><height>760</height></size></application>
</applications></openbox_config>
END
  openbox --config-file $work/openbox.xml >/dev/null 2>&1 &
  export HOME=$work/home TTY_CONFIG_DIR=$work/config
  rm -rf $work/config
  mkdir -p $work/config
  cat >$work/config/settings.toml <<END
appearance = "$appearance"
${appearance}_theme = "$theme"
glass = "off"
font_size = 13.0
sidebar_width = 220.0
look_for_updates = false
files_follow_sudo = true
END
  # The picture for behind the terminal: soft waves, made here.
  mkdir -p $work/home
  python3 - $HOME/waves.png $appearance <<'END'
import math, sys
from PIL import Image, ImageDraw, ImageFilter

w, h = 1280, 800
dark = sys.argv[2] == "dark"
top, bottom = ((24, 38, 70), (92, 52, 98)) if dark else ((196, 222, 244), (250, 226, 208))
picture = Image.new("RGB", (w, h))
draw = ImageDraw.Draw(picture)
for y in range(h):
    draw.line((0, y, w, y), fill=tuple(round(a + (b - a) * y / h) for a, b in zip(top, bottom)))
waves = [(64, 66, 120), (44, 92, 122), (32, 112, 108), (22, 70, 78)] if dark else [(188, 196, 232), (168, 208, 222), (150, 204, 190), (120, 178, 168)]
for n, color in enumerate(waves):
    crest = [(x, h * (0.42 + n * 0.14) + math.sin(x / (150 + n * 40) + n * 2) * 55) for x in range(0, w + 8, 8)]
    draw.polygon(crest + [(w, h), (0, h)], fill=color)
picture.filter(ImageFilter.GaussianBlur(3)).save(sys.argv[1])
END
  cat >$work/config/hosts.toml <<'END'
[[host]]
name = "nas"
folder = "Home"
protocol = "ssh"
address = "nas.example"
user = "me"
tag = "home"
[[host]]
name = "workshop"
folder = "Home"
protocol = "vnc"
address = "workshop.example"
port = 5901
user = "me"
tag = "home"
[[host]]
name = "web-01"
folder = "Shop"
protocol = "ssh"
address = "web-01.example"
user = "deploy"
tag = ""
[[host]]
name = "web-02"
folder = "Shop"
protocol = "ssh"
address = "web-02.example"
user = "deploy"
tag = ""
[[host]]
name = "web-03"
folder = "Shop"
protocol = "ssh"
address = "web-03.example"
user = "deploy"
tag = ""
[[host]]
name = "web-04"
folder = "Shop"
protocol = "ssh"
address = "web-04.example"
user = "deploy"
tag = ""
[[host]]
name = "db-01"
folder = "Shop"
protocol = "ssh"
address = "db-01.example"
user = "deploy"
tag = ""
[[host]]
name = "db-02"
folder = "Shop"
protocol = "ssh"
address = "db-02.example"
user = "deploy"
tag = ""
[[host]]
name = "db-live"
folder = "Shop"
protocol = "ssh"
address = "db-live.example"
user = "deploy"
tag = "prod"
[[host]]
name = "bastion"
folder = "Shop"
protocol = "ssh"
address = "bastion.example"
user = "deploy"
END
  # The dialog for the background image is the desktop portal's.
  eval "$(GDK_DPI_SCALE=1.5 GTK_THEME=Adwaita:${appearance/light/light} XDG_CURRENT_DESKTOP=openbox dbus-launch --sh-syntax)"
  "$lux" >$work/lux.log 2>&1 &
  program=$!
  xdotool mousemove 900 700
  sleep 8
}

end() {
  kill $program $screen $DBUS_SESSION_BUS_PID 2>/dev/null || true
  "$here/servers.sh" stop
}

film() { # film <file>: every frame as it is, so that nothing is lost before the GIF is made.
  film=$1
  : >"$film.txt"
  ffmpeg -hide_banner -nostats -y -f x11grab -framerate 25 -video_size "$size" -i $DISPLAY -c:v libx264rgb -qp 0 \
    -preset ultrafast "$film" </dev/null 2>"$film.log" &
  camera=$!
  # The moment of the first picture, as ffmpeg saw it.
  until began=$(grep -o 'start: [0-9.]*' "$film.log"); do sleep 0.02; done
  began=${began#start: }
}

say() { echo "$(date +%s.%N) $*" >>"$film.txt"; } # say <text>: stands below the window from here on.

cut() { # cut <gif or mp4>...: ends the recording and makes these of it, at the speed it was recorded.
  local out strip=0x0b0e0d ink=0xe6ebe9 soft=0x8d9994 text drawn font="$here/../../crates/app/assets"
  [ $appearance = dark ] || strip=0xeef1ef ink=0x16191b soft=0x5d6964
  sleep 0.2
  kill -INT $camera
  wait $camera || true
  text=$(awk -v began="$began" -v font="$font" -v ink="$ink" '
    { at[NR] = $1 - began; $1 = ""; said[NR] = substr($0, 2) }
    END { at[NR + 1] = 9999
      for (i = 1; i <= NR; i++)
        printf ",drawtext=fontfile=%s/Inter-SemiBold.ttf:fontsize=25:fontcolor=%s:x=24:y=h-46:text=%c%s%c:enable=%cbetween(t,%.2f,%.2f)%c",
          font, ink, 39, said[i], 39, 39, at[i], at[i + 1] - 0.001, 39 }' "$film.txt")
  drawn="pad=iw:ih+66:0:0:$strip$text,drawtext=fontfile=$font/Inter-Regular.ttf:fontsize=21:fontcolor=$soft:x=w-tw-24:y=h-43:text='Real time, with servers 20 ms away'"
  # The cover is shown for a moment before the film starts.
  local cover=${COVER:-$here/../../docs/shots/cover.png} opened
  for out in "$@"; do
    opened="scale=1680:1116,setsar=1[c];[1:v]fps"
    case $out in
    *.gif)
      # The cover has colours of its own, so it gets its own palette: one for both would leave the sky in stripes.
      ffmpeg -loglevel error -y -i "$cover" -vf "scale=1120:744:flags=lanczos,split[a][b];[a]palettegen=stats_mode=full:reserve_transparent=0[p];[b][p]paletteuse=dither=none" \
        -frames:v 1 -update 1 "$work/cover.gif"
      gifsicle -b -d220 "$work/cover.gif"
      ffmpeg -loglevel error -y -i "$film" -filter_complex "fps=${FPS:-12.5},$drawn,scale=1120:744:flags=lanczos,split[a][b];[a]palettegen=max_colors=${COLORS:-160}:stats_mode=full[p];[b][p]paletteuse=dither=none:diff_mode=rectangle" \
        "$film.gif"
      gifsicle -O3 --loopcount=forever "$work/cover.gif" "$film.gif" -o "$out"
      ;;
    *.mp4)
      ffmpeg -loglevel error -y -loop 1 -framerate 25 -t 2.2 -i "$cover" -i "$film" -filter_complex "[0:v]$opened=25,$drawn,setsar=1[m];[c][m]concat=n=2,format=yuv420p" -c:v libx264 -preset veryslow -crf 23 -tune animation \
        -g 100 -movflags +faststart "$out"
      ;;
    esac
    ls -la "$out"
  done
}

at() { # at <x> <y>, in points: goes there like a hand, slower at the end.
  local x y i X=$(($1 * 3 / 2)) Y=$(($2 * 3 / 2))
  eval "$(xdotool getmouselocation --shell | sed -n 's/^X=/x=/p;s/^Y=/y=/p')"
  for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
    xdotool mousemove $((X + (x - X) * (12 - i) ** 2 / 144)) $((Y + (y - Y) * (12 - i) ** 2 / 144))
    sleep 0.025
  done
  sleep 0.15
}
click() { at "$1" "$2"; xdotool click 1; }
twice() { at "$1" "$2"; xdotool click --repeat 2 --delay 90 1; }
drag() { # drag <x> <y> <to x> <to y>: holds it there for a moment before letting go.
  at "$1" "$2"
  xdotool mousedown 1
  sleep 0.15
  at "$3" "$4"
  sleep 0.9
  xdotool mouseup 1
}
write() { xdotool type --delay 55 -- "$1"; }
press() { xdotool key "$@"; }
