# Containers and startup commands

## What runs on a host

Proxmox containers and VMs and Podman and Docker containers are listed under their host. Lux signs in to a new host once for that, right after you save it, and looks again each time you connect. Double click one for a terminal.

Running tmux, GNU screen and herdr sessions of your user are listed there too. Double click one to attach to it in a new tab, or to go to the tab that already is; others stay attached. The tab's files are the host's.

In a terminal of a Proxmox container, the list below the files has what runs inside that container instead: its Docker and Podman containers and its root's sessions. They open like those of a host, with a terminal and files. Lux runs the same commands there with `pct exec`. In a tab of a container inside a Proxmox one, or of a session in it, the list stays that of the Proxmox container.

Select several with Ctrl or Shift, then press Enter for a tab each, or choose "Connect side by side" in the menu for [one tab](split.md#several-side-by-side). From one container to another, Shift leaves out the hosts between them.

The same is below the files of a connected host, in the groups "Sessions" and "Containers". Press a group to fold it. This list has a selection of its own. Stopped containers show there while the list is short, and a low window hides it.

To find them, Lux reads `/etc/os-release` and the Proxmox guest configuration and runs `pveversion`, `pvesh get /cluster/resources`, `podman ps -a`, `docker ps -a`, `tmux list-sessions`, `screen -ls` and `herdr session list`. It changes nothing of yours and uses no sudo, so your user needs the rights for these commands. For containers of root, see below.

The list is kept for the next start. While a host is connected, Lux updates it by itself: after Enter or Ctrl+D in a terminal, when the list comes into sight, when the window comes to the front, and when a session's tab ends. Sessions are checked at most every 5 seconds, or every 15 seconds in a Proxmox container, containers and VMs every 20 seconds. A command that was refused is tried again after 5 minutes, and a server that doesn't answer is left alone for a minute or longer. "Refresh" in the menu of an entry checks at once.

- After you add a host, or change its address, port, user or jump host, Lux signs in without opening a terminal. If the host key is unknown or a password is needed, a card shows at the bottom right: "Continue" opens the question, "Cancel" ends it, and the host stays. Imported hosts are listed once you connect. "Detect when a host is added" in Settings turns this off.
- "Detect containers and VMs" in a host's menu does the same at any time.
- "Detect containers and VMs" in Settings turns all of this off, except for that entry in the menu.
- "Detect containers and VMs" in a host's settings turns it off for that host alone, sessions and containers of root included. Lux then runs none of the commands above there, the entries that were found go, and the menu no longer offers detection. Hosts and startup commands you saved stay.
- "Detect at every start" in a host's menu signs in at each start without opening a terminal. It never prompts: the host key must be known already, and it waits while the password safe is locked.
- "Save to hosts…" saves a guest as a host.

With [Files follow sudo](files.md#files-follow-sudo), the files of a Podman or Docker container open as root once the shell in it is root. Proxmox containers always show them as root.

## Containers of root

Rootful Podman containers, and Docker containers your user may not list, show once the host's files are open as root: press the shield, or use [Files follow sudo](files.md#files-follow-sudo). They are marked "Podman, root" and "Docker, root". What your user can list too stays without the mark.

- Lux runs only `podman ps -a` and `docker ps -a` as root, through the sudo that opened the files. The password is not sent again.
- Double click one for a terminal. It runs `sudo podman exec` or `sudo docker exec`, and sudo asks there if it wants a password.
- They have a terminal only: no list of files and no startup command.
- Once the files are your own again, the entries stay as they were last seen, without the dot for running. They are updated the next time the files are root's.
- Root's tmux, screen and herdr sessions and Proxmox guests are not listed this way. The server needs Linux and OpenSSH's `sftp-server`, and Podman its storage in `/var/lib/containers`.
- After three failed tries in a row, root's list is not updated until you connect again.

## A serial console for a Proxmox VM

Lux opens a VM with `qm terminal`, which needs a serial port. On the Proxmox host:

```sh
qm set 101 -serial0 socket
```

Or in the web interface: Hardware, Add, Serial Port. Then shut the VM down and start it again. The guest has to use the port. With systemd:

```sh
sudo systemctl enable --now serial-getty@ttyS0.service
```

If the screen stays empty, press Enter. Ctrl+O ends `qm terminal`, so nano can't save there. See [Proxmox's wiki](https://pve.proxmox.com/wiki/Serial_Terminal).

## Startup commands

"Startup command" (under "More…" in the host's settings) is one line that Lux types into each new terminal, such as `sudo -i`. For a container, right click it and choose "Startup command…". VMs and containers of root don't have this.

It is stored as plain text in `hosts.toml`, so don't put a password in it.
