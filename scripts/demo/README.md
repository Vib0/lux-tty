# The recording on the page

```sh
cargo build --release --locked -p tty-app
scripts/demo/main.sh docs/shots/demo.gif docs/shots/demo-dark.mp4
THEME="Default light" scripts/demo/main.sh docs/shots/demo-light.gif docs/shots/demo-light.mp4
THEME=Nord scripts/demo/main.sh docs/shots/demo-nord.mp4 # and the website's other themes
AT=33.80 scripts/demo/glass.sh <clips> # AT is where the VNC part begins, in seconds
```

For the opening, run `montage.py open <gif> docs/shots/cover.png <dir>` on each new GIF, with `<dir>` as `collages.sh` prints it.

`main.sh` is what happens in it. It uses the real Lux with a real mouse and keyboard, against SSH servers that
`servers.sh` starts on the same computer. `far.py` puts them 20 ms away, and nothing is sped up.

Run it as root on a computer that is thrown away afterwards, such as a container: it makes two accounts and adds names to
`/etc/hosts`. On Ubuntu 24.04 it needs:

```sh
apt install --no-install-recommends xvfb openbox xdotool ffmpeg gifsicle openssh-server tigervnc-standalone-server \
  xdg-desktop-portal xdg-desktop-portal-gtk python3-pil tmux sudo xfwm4 xfdesktop4 mousepad dbus-x11 mesa-vulkan-drivers libxkbcommon-x11-0 python3
```

Remote Desktop and graphical programs (X11) are not in it, because Lux has them on Windows only.
