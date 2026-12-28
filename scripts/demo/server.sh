#!/bin/bash
# One made-up server, in namespaces of its own. servers.sh starts it.
set -euo pipefail
host=$1 user=$2 address=$3
work=/tmp/lux-demo
hostname "$host"
rm -rf "$work/srv-$host"
mkdir -p "$work/srv-$host/app"
mount --bind "$work/srv-$host" /srv
# The disks of this computer are nobody else's business, and would show below the terminal.
findmnt -rno TARGET,SOURCE | awk '$2 ~ "^/dev/" && $1 != "/" && $1 !~ "^/srv" {print $1}' | xargs -r -n 1 umount -l 2>/dev/null || true
# Each system has its own icon.
case $host in
db-* | nas) printf 'NAME="Debian GNU/Linux"\nID=debian\nVERSION_ID="13"\n' ;;
*) printf 'NAME="Ubuntu"\nID=ubuntu\nVERSION_ID="24.04"\n' ;;
esac >"$work/os-$host"
mount --bind "$work/os-$host" /etc/os-release
cd /srv/app
mkdir -p bin config log public/img
cat >app.toml <<'END'
[server]
listen = "127.0.0.1:8080"
workers = 2
timeout = "30s"

[database]
url = "postgres://db-01.example/shop"
pool = 16

[mail]
relay = "mail.example:587"
retry = "30s"
END
cat >config/nginx.conf <<'END'
server {
    listen 443 ssl;
    server_name shop.example;

    location / {
        proxy_pass http://127.0.0.1:8080;
    }
}
END
printf '# Storefront\n\nStart it with `systemctl start app`.\n' >README.md
printf '# Changes\n\n## 2026.12\n\n- Faster search\n' >CHANGELOG.md
for i in $(seq 9 -1 1); do printf '10:21:%02d INFO  GET /item/88%d 200 %dms\n' $((i + 10)) "$i" $((i * 7 % 40 + 5)); done | sort >log/app.log
head -c 48M /dev/zero >release-2026.12.tar.gz
head -c 180K /dev/zero >bin/app
chown -R "$user" /srv/app
if [ "$host" = web-01 ]; then
  # For "Files follow sudo". This and the sessions below are only in this server's view of the files.
  # Root's files are on show there, so root gets a home of its own too.
  mount -t tmpfs -o mode=700 tmpfs /root
  cp "$(dirname "$0")/bashrc" /root/.bashrc
  echo '. ~/.bashrc' >/root/.profile
  { cat /etc/hosts; echo "127.0.0.1 $host"; } >"$work/hosts-$host"
  mount --bind "$work/hosts-$host" /etc/hosts
  mount -t tmpfs -o mode=755 tmpfs /etc/sudoers.d
  echo "$user ALL=(ALL) NOPASSWD: ALL" >/etc/sudoers.d/demo
  chmod 440 /etc/sudoers.d/demo
  sockets=/tmp/tmux-$(id -u "$user")
  mkdir -p "$sockets"
  mount -t tmpfs -o "mode=700,uid=$(id -u "$user")" tmpfs "$sockets"
  in_tmux() { env HOME="/home/$user" LANG=C.UTF-8 SHELL=/bin/bash setpriv --reuid "$user" --regid "$user" --init-groups tmux "$@"; }
  in_tmux new-session -d -s deploy -c /srv/app -x 100 -y 30
  in_tmux send-keys -t deploy 'clear; tail -n 9 -f log/app.log' Enter
  in_tmux new-session -d -s logs -c /srv/app
  in_tmux display-message -p '#{pid}' >>"$work/pids"
fi
if [ "$host" = workshop ]; then
  export HOME=/home/$user
  conf=$HOME/.config/xfce4/xfconf/xfce-perchannel-xml
  rm -rf "$HOME/.config" "$HOME/.cache"
  mkdir -p "$conf" /tmp/.X11-unix
  # One plain colour behind the windows: a picture there would be most of the GIF.
  cat >"$conf/xfce4-desktop.xml" <<'END'
<?xml version="1.0" encoding="UTF-8"?>
<channel name="xfce4-desktop" version="1.0">
  <property name="backdrop" type="empty"><property name="screen0" type="empty"><property name="monitorVNC-0" type="empty">
    <property name="workspace0" type="empty">
      <property name="image-style" type="int" value="0"/>
      <property name="color-style" type="int" value="0"/>
      <property name="rgba1" type="array">
        <value type="double" value="0.17"/><value type="double" value="0.29"/>
        <value type="double" value="0.35"/><value type="double" value="1"/>
      </property>
    </property>
  </property></property></property>
  <property name="desktop-icons" type="empty"><property name="style" type="int" value="0"/></property>
</channel>
END
  printf 'To do\n\n- Order filament\n- Print the new brackets\n- Back up the photos\n' >"$HOME/Notes.txt"
  chown -R "$user" "$HOME"
  as() { setpriv --reuid "$user" --regid "$user" --init-groups "$@" >/dev/null 2>&1 & }
  as Xtigervnc :21 -localhost -rfbport 5901 -SecurityTypes None -geometry 1330x880 -depth 24
  sleep 1
  export DISPLAY=:21
  cd "$HOME"
  as dbus-launch --exit-with-session sh -c 'xfwm4 & xfdesktop & sleep 1; GDK_DPI_SCALE=1.5 mousepad Notes.txt & wait'
fi
exec /usr/sbin/sshd -D -e -f /dev/null -h "$work/hostkey" -o "ListenAddress=$address" -o PidFile=none \
  -o "Subsystem=sftp internal-sftp" -o PasswordAuthentication=no 2>"$work/sshd-$host.log"
