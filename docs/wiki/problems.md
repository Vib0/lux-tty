# Troubleshooting

**"Windows protected your PC" at the first start.** The files are not code signed. [Check the download](install.md), then choose "More info" and "Run anyway".

**"Host key mismatch."** The server was reinstalled, the address belongs to another machine, or someone is in between. Find out which before you replace the key.

**The server refuses my keys.** At most five are offered. Set the key file in the host's settings.

**An old switch or appliance does not connect.** Turn on "Allow outdated encryption" under "More…" for that host.

**I forgot the master password.** It can't be recovered. "Forgotten?" starts an empty safe.

**"No monitoring: too many sessions on this connection."** The server limits what runs over one connection (`MaxSessions` in `sshd_config`, 10 by default). Lux tries again every minute.

**The file list does not follow `cd`.** Check "Files follow terminal folder" in Settings. It does not work inside `tmux` or `screen`. After `sudo -i`, open the files with sudo.

**No containers under my host.** Your user needs the right to run `pvesh`, `podman ps` or `docker ps`. For [containers of root](containers.md#containers-of-root), open the files as root.

**An X11 program does not open.** The server needs `xauth` and `X11Forwarding yes`, and "X11 forwarding" must be on for the host. Reconnect after changing it. On a Linux desktop with Wayland, the package `xwayland` must be installed. [More about Linux](x11.md).

**A host shows a ring but works.** The last connection failed (the next successful one clears it), or "Reachability check" is on. It only tries the port directly, and a firewall may answer differently.

**The host list is empty after I edited `hosts.toml`.** The file can't be parsed. Lux names the line if it can and does not overwrite the file.

**Settings are lost after a crash or a manual edit.** An unreadable settings file is renamed with `.bad` at the end.

Anything else: open an [issue](https://github.com/Vib0/lux-tty/issues). Leave out real host names and passwords.
