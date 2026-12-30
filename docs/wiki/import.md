# Importing hosts

Press Ctrl+Shift+P and choose "Import file…". Lux detects the format, asks before adding and lists what it skipped. **Passwords are never read.** If your inventory is listed elsewhere, see [Migrate with AI](migrate-with-ai.md).

| From | File |
| --- | --- |
| Lux | `hosts.toml`, or a [backup](moving.md) |
| MobaXterm | "Export sessions from this folder" (right click the sessions folder), or `MobaXterm.ini`. SSH, Remote Desktop and VNC sessions |
| PuTTY, KiTTY | "Import from PuTTY" (Windows), or a `.reg` export |
| WinSCP | `WinSCP.ini` or a `.reg` export |
| SecureCRT | XML export |
| mRemoteNG | Connections XML |
| Remote Desktop Connection Manager | `.rdg` |
| Devolutions Remote Desktop Manager | `.rdm` or CSV export, not JSON |
| Remote Desktop | A single `.rdp` file |
| Ansible | INI inventory, not YAML |
| OpenSSH | "Import SSH config" reads `~/.ssh/config` and its includes |
| Anything else | CSV, or one `user@host:port` per line |

A CSV file needs a header line, with names such as name, address, port, user, folder, tag, jump, key and protocol. Other columns are ignored.

Startup commands and forwarded ports are listed before the import. Hosts with a missing key file or a gateway or key that was not imported get a warning sign in the list; rest the pointer on one for details. Saving the host removes the sign. For several hosts, select them and choose "Clear import warning" from the right-click menu.

## What is not taken over

- Passwords, encrypted or not. Add them to the [password safe](passwords.md). One Identity can be set for a whole folder.
- Other session types, such as Telnet or serial.
- Key files on network drives.
- SSH config: `Match` blocks, unsupported settings, and forwarded ports that listen for other computers.
- `.rdp` files: Remote Desktop gateway and RemoteApp.

An import never enables outdated encryption.

## Exporting

"Export hosts as a table…" writes a CSV file for Excel or for importing again. For a full backup, see [Moving to another computer](moving.md).
