# Importing hosts

Press Ctrl+Shift+P and choose "Import file…". Lux works out from the content which program the file is from. It asks before adding anything, and says what it left out. **Passwords are never read.**

| From | What to give Lux |
| --- | --- |
| MobaXterm | In MobaXterm, right click the sessions folder and choose "Export sessions from this folder". Or give it `MobaXterm.ini`. SSH, Remote Desktop and VNC sessions are taken |
| PuTTY, KiTTY | On Windows, "Import from PuTTY" reads this PC's sessions. Or a `.reg` export |
| WinSCP | `WinSCP.ini`, or a `.reg` export |
| SecureCRT | Its XML export |
| mRemoteNG | Its connections XML |
| Remote Desktop Connection Manager | Its `.rdg` file |
| Devolutions Remote Desktop Manager | An `.rdm` or CSV export, not JSON |
| Remote Desktop | A single `.rdp` file |
| Ansible | An inventory in INI form (not YAML) |
| OpenSSH | "Import SSH config" reads `~/.ssh/config` and the files it includes |
| Anything else | A CSV table, or a list with one `user@host:port` on each line |

In a CSV table, the first line names the columns. Lux knows the usual names, such as name, address, port, user, folder, tag, jump, key and protocol. It passes over any other column, password columns included.

## What is not taken over

- Passwords, encrypted or not. Add them to the [password safe](passwords.md) afterwards. A whole folder of hosts can be given one Identity at once.
- Entries of other kinds, such as Telnet or serial sessions.
- Key files on network drives.
- From SSH config: `Match` blocks, settings Lux has no equivalent for, and forwarded ports that would listen to other computers.
- From `.rdp` files: the Remote Desktop gateway and RemoteApp.

An import never switches on outdated encryption.

## Exporting

"Export hosts as a table…" writes a CSV file that Excel opens and Lux reads again. For everything else as well, see [Moving to another computer](moving.md).
