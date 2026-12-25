# Containers and startup commands

## What runs on a host

After you connect, Proxmox containers and VMs and Podman and Docker containers are listed under the host. Double click one for a terminal in it.

Lux sends one fixed script to find them. It reads `/etc/os-release`, runs `pveversion`, `pvesh get /cluster/resources`, `podman ps -a` and `docker ps -a` where they exist, and reads two settings from the Proxmox guests' configuration. It never uses sudo and changes nothing. So a user without the rights to run these commands gets no list. The names are kept in `found.toml`.

- "Detect containers and VMs" in Settings switches this off. The same entry in a host's menu still does it once.
- "Detect at every start" in a host's menu makes Lux sign in to that host at each start, without connecting a terminal. It never asks anything: the key must be known already, and a locked safe is waited for.
- "Save to hosts…" on a guest saves it as a host.

## A serial console for a Proxmox VM

Lux opens a VM with `qm terminal`, which needs a serial port. On the Proxmox host, with the VM's number:

```sh
qm set 101 -serial0 socket
```

Or in Proxmox's web page: Hardware, Add, Serial Port. Then shut the VM down and start it again. A Linux in the VM also has to use the port. With systemd:

```sh
sudo systemctl enable --now serial-getty@ttyS0.service
```

If the screen stays empty, press Enter once. Ctrl+O ends `qm terminal`, so nano can't save there. The details are in [Proxmox's wiki](https://pve.proxmox.com/wiki/Serial_Terminal).

## Startup commands

Under "More…" in a host's dialog, "Startup command" is one line that Lux types into each new terminal of that host, such as `sudo -i`. For a container, right click it and choose "Startup command…". Lux types nothing into VMs.

The line is stored as readable text in `hosts.toml`. Don't put a password in it.
