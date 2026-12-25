# Troubleshooting

**"Windows protected your PC" at the first start.** The files are not code signed. [Check the download](install.md), then choose "More info" and "Run anyway".

**"Host key mismatch."** The server was reinstalled, the address now belongs to another machine, or someone is in between. Find out which before you replace the key.

**The server refuses my keys.** At most five are offered. Choose the right key file in the host's dialog.

**An old switch or appliance does not connect.** Turn on "Allow outdated encryption" under "More…" for that host.

**I forgot the master password.** It can't be recovered. "Forgotten?" starts an empty safe.

**The file list does not follow `cd`.** Check "Files follow terminal folder" in Settings. It can't follow inside `tmux` or `screen`. After `sudo -i`, open the files with sudo.

**No containers under my host.** Your user needs the right to run `pvesh`, `podman ps` or `docker ps`. Lux does not use sudo for this.

**An X11 program does not open.** The server needs `xauth` and `X11Forwarding yes`, and the host's switch must be on. Connect again after changing it.

**A host shows a ring but works.** Either the last connection to it failed, which goes away with the next one that works, or "Reachability check" is on in Settings. That check only tries the port directly, and a firewall can answer it differently.

**The list of hosts is empty after I edited `hosts.toml`.** The file can't be read. Lux names the line if it can, and saves nothing over the file until it is mended.

**Settings are wrong after a crash or a hand edit.** A settings file that can't be read is put aside with `.bad` at its end.

Anything else: open an [issue](https://github.com/Vib0/lux-tty/issues). Leave out real host names and passwords.
