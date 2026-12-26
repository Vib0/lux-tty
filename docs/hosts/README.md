# hosts.toml

Lux's host list, as a file for scripts, inventories and AI agents. **It is not meant to be written by hand:** add hosts in
Lux, and Lux writes it.

- [Example](examples/hosts.toml)
- [Fields](fields.md)
- [Automation](generate.md): Ansible, CSV, scripts and agents

## Location

| System | File |
| --- | --- |
| Windows | `%APPDATA%\Lux\config\hosts.toml` |
| Linux | `~/.config/lux/hosts.toml` |
| Mac | `~/Library/Application Support/Lux/hosts.toml` |

`TTY_CONFIG_DIR`, set when Lux starts, moves it to that folder. Use it to test without touching the real list:

```powershell
$env:TTY_CONFIG_DIR = "$env:TEMP\lux-try"
.\Lux.exe
```

## Format

[TOML](https://toml.io), UTF-8, one `[[host]]` per host. Only `address` is required:

```toml
[[host]]
name = "gate"
address = "gate.example.com"
user = "me"

[[host]]
name = "db-1"
folder = "Work/Databases"
address = "10.0.0.5"
jump = "gate"
tag = "prod"
```

The file never holds passwords. It does name your servers, so think before you share it.

## While Lux is open

- Lux reads the file at start and when its window comes to the front.
- A change in Lux rewrites the whole file. **Comments and unknown keys are lost.**
- If the file changed since Lux last read it, Lux takes it over instead of writing, and asks you to repeat your change.
- Open terminals stay open.

## When something is wrong in it

| Mistake | Lux |
| --- | --- |
| Invalid value: `port = "22"`, `protocol = "SSH"`, a forwarded port without `host` | Leaves out that host and says why. It stays in the file |
| Unusable value: a space in the address, an unknown or circular jump host | Shows the host, fails on connect |
| Unknown key: `adress` | Ignores it, drops it at the next save |
| Unknown tag | [Adds the tag](fields.md#tags) |
| Unreadable file: TOML error, not UTF-8 | Names the line if it can, and saves nothing over the file |
