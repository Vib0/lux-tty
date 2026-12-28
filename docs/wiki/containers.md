# Containers and startup commands

## What runs on a host

After you connect, Proxmox containers and VMs and Podman and Docker containers are listed under the host. Double click one for a terminal.

To find them, Lux reads `/etc/os-release` and the Proxmox guest configuration and runs `pveversion`, `pvesh get /cluster/resources`, `podman ps -a` and `docker ps -a`. It changes nothing and never uses sudo, so your user needs the rights for these commands.

- "Detect containers and VMs" in Settings turns this off. The same entry in a host's menu still runs it once.
- "Detect at every start" in a host's menu signs in at each start without opening a terminal. It never prompts: the host key must be known already, and it waits while the password safe is locked.
- "Save to hosts…" saves a guest as a host.

With [Files follow sudo](files.md#files-follow-sudo), the files of a Podman or Docker container open as root once the shell in it is root. Proxmox containers always show them as root.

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

"Startup command" (under "More…" in the host's settings) is one line that Lux types into each new terminal, such as `sudo -i`. For a container, right click it and choose "Startup command…". VMs don't have this.

It is stored as plain text in `hosts.toml`, so don't put a password in it.
