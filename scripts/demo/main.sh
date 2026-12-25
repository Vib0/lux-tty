#!/bin/bash
# The GIF at the top of the README: main.sh <gif or mp4>... LUX is the program, if it is not target/release/tty-app.
set -euo pipefail
. "$(dirname "$0")/lib.sh"
trap end EXIT
begin
twice 90 411
at 520 400 # off the list, where it would show what it points at
sleep 2.4
film $work/main.mkv # from the first frame on, a server's terminal

say "Double click a host, and you are in its terminal"
sleep 1.4
write 'cd /srv/app'
press Return
say "Its files follow the terminal"
sleep 1.6
twice 60 200 # config
sleep 1.1
click 19 96 # up
sleep 0.9
twice 60 226 # log
sleep 1.1
click 19 96
sleep 0.9
say "Edit a file in place"
twice 70 278 # app.toml
sleep 1.2
click 420 163 # behind "workers = 2"
press BackSpace
sleep 0.3
write '8'
sleep 0.5
press ctrl+s
sleep 1.2
click 272 57 # the terminal, in the line under the server's tab
write 'grep workers app.toml'
press Return
sleep 1.4
say "Or open it by name, with nothing installed on the server"
write 'lux config/nginx.conf'
press Return
sleep 1.6
click 272 57 # back to the terminal
sleep 0.6
click 35 25 # Hosts
sleep 0.4
say "Pick hosts, connect side by side"
xdotool keydown ctrl
for y in 441 471 501; do click 90 $y; done # web-02 to web-04, beside web-01
xdotool keyup ctrl
at 90 441
xdotool click 3
sleep 0.8
click 188 484 # Connect side by side
at 1000 690
sleep 3
say "And type into all of them at once"
press ctrl+shift+m
sleep 1
write 'uptime -p'
press Return
sleep 1.2
write 'du -sh /srv/app'
press Return
sleep 2.4
press ctrl+shift+m
sleep 0.6
click 350 20 # back to the one terminal
sleep 0.8
say "Production can wear a red frame"
click 35 25
sleep 0.3
twice 90 381 # db-live
sleep 2
press ctrl+shift+w
sleep 1.4
click 722 390 # Close
sleep 0.8
click 350 20 # the one terminal again
sleep 0.6
say "18 themes, or your own"
press ctrl+shift+p
sleep 0.4
write 'theme'
sleep 0.5
press Return
sleep 0.6
for _ in 1 2 3 4 5; do
  press Down
  sleep 0.8
done
press Escape # back to the one it was
sleep 1
say "Desktops over VNC, always through SSH"
click 35 25 # Hosts
sleep 0.5
twice 90 223
sleep 2.4
press ctrl+End
sleep 0.3
write '- Fix the door sensor'
sleep 3
cut "$@"
