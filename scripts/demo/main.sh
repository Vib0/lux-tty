#!/bin/bash
# The GIF at the top of the README: main.sh <gif or mp4>... LUX is the program, if it is not target/release/tty-app.
# It opens with docs/shots/cover.png, which collages.sh makes.
set -euo pipefail
. "$(dirname "$0")/lib.sh"
trap end EXIT
begin
twice 90 411
at 520 400 # off the list, where it would show what it points at
sleep 1.6
film $work/main.mkv # from the first frame on, a server's terminal

say "Double click a host, and you are in its terminal"
sleep 1
write 'cd /srv/app'
press Return
say "Its files follow the terminal"
sleep 1.4
twice 60 200 # config
sleep 1
click 19 96 # up
sleep 0.9
say "Edit a file in place"
twice 70 278 # app.toml
sleep 1.1
click 420 163 # behind "workers = 2"
press BackSpace
sleep 0.3
write '8'
sleep 0.4
press ctrl+s
sleep 1
click 272 57 # the terminal, in the line under the server's tab
say "Files follow sudo: as root in the shell, as root in the files"
write 'sudo -i'
press Return
sleep 3.2
write 'exit'
press Return
sleep 2
say "tmux sessions are listed under their host: double click attaches"
click 35 25 # Hosts
sleep 1.3
twice 98 441 # its tmux session "deploy"
sleep 2.8
press ctrl+shift+w # its tab; the session stays
sleep 0.6
say "Pick hosts, connect side by side"
click 35 25 # Hosts
sleep 0.6
xdotool keydown ctrl
for y in 411 501 531 561; do click 90 $y; done # web-01 to web-04
xdotool keyup ctrl
at 90 501
xdotool click 3
sleep 0.8
click 190 340 # Connect side by side
at 1000 690
sleep 2.2
say "And type into all of them at once"
press ctrl+shift+m
sleep 0.8
write 'uptime -p'
press Return
sleep 1
write 'du -sh /srv/app'
press Return
sleep 2
press ctrl+shift+m
sleep 0.5
click 328 20 # back to the first terminal
sleep 0.6
say "A background image of your own"
click 1057 21 # Settings
sleep 0.9
click 772 546 # Choose, for the background image
sleep 1.6
write "$HOME/waves.png"
sleep 0.4
press Return
sleep 1.4
press Escape
sleep 2
say "Desktops over VNC, always through SSH"
click 35 25 # Hosts
sleep 0.4
twice 90 223
sleep 2.2
press ctrl+End
sleep 0.3
write '- Fix the door sensor'
sleep 2
cut "$@"
