#!/bin/bash
# Made-up servers for the recording, on this computer: servers.sh start|stop. Needs root, and is only meant for a
# computer that is thrown away afterwards: it makes accounts and writes to /etc/hosts.
#
# far.py puts them 20 ms away, there and back, about as far as a server in the same country. Without it everything
# would look faster than it is.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=/tmp/lux-demo

stop() {
  [ -f $work/pids ] || return 0
  # Each server is a group of processes of its own.
  while read -r pid; do kill -- "-$pid" 2>/dev/null || true; done <$work/pids
  rm $work/pids
}

start() {
  stop
  mkdir -p $work/home/.ssh /run/sshd
  [ -f $work/home/.ssh/id_ed25519 ] || ssh-keygen -qt ed25519 -N '' -C demo -f $work/home/.ssh/id_ed25519
  [ -f $work/hostkey ] || ssh-keygen -qt ed25519 -N '' -C demo -f $work/hostkey

  : >$work/home/.ssh/known_hosts
  local n=10 host user far=()
  for host in web-01:deploy web-02:deploy nas:me workshop:me web-03:deploy web-04:deploy db-01:deploy db-02:deploy db-live:deploy bastion:deploy; do
    user=${host#*:} host=${host%:*} n=$((n + 1))
    grep -q " $host.example$" /etc/hosts || echo "127.0.7.$n $host.example" >>/etc/hosts
    echo "$host.example $(cut -d ' ' -f 1,2 $work/hostkey.pub)" >>$work/home/.ssh/known_hosts
    id "$user" >/dev/null 2>&1 || useradd --create-home --shell /bin/bash --password '*' "$user"
    install -d -m 700 -o "$user" "/home/$user/.ssh"
    install -m 600 -o "$user" $work/home/.ssh/id_ed25519.pub "/home/$user/.ssh/authorized_keys"
    install -m 644 -o "$user" "$here/bashrc" "/home/$user/.bashrc"
    touch "/home/$user/.hushlogin"
    # Every server has a name and a /srv of its own.
    setsid unshare --uts --mount "$here/server.sh" "$host" "$user" 127.0.8.$n >/dev/null 2>&1 </dev/null &
    echo $! >>$work/pids
    far+=(127.0.7.$n 127.0.8.$n)
  done
  setsid python3 "$here/far.py" 10 "${far[@]}" >$work/far.log 2>&1 </dev/null &
  echo $! >>$work/pids
  sleep 3
}

"$1"
