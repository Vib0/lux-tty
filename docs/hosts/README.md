# The host list as a file

Everything in Lux's sidebar comes from one text file, `hosts.toml`. You can write it by hand or let a script build it
from an inventory.

- [Every field, with examples](fields.md)
- [Building the list from Ansible, a CSV file or your own script](generate.md), with rules for scripts

## Where it is

| System | File |
| --- | --- |
| Windows | `%APPDATA%\Lux\config\hosts.toml` |
| Linux | `~/.config/lux/hosts.toml` |
| Mac | `~/Library/Application Support/Lux/hosts.toml` |

If the environment variable `TTY_CONFIG_DIR` is set when Lux starts, the file is in that folder instead. That is the way to try
things out without touching your real list:

```powershell
$env:TTY_CONFIG_DIR = "$env:TEMP\lux-try"
.\Lux.exe
```

## A first list

An address is all a host needs. This list has a gateway, and a database that is reached through it:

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

The file is [TOML](https://toml.io), in UTF-8. Lux makes the folders, gives each host a number, and sorts the list by name, so the order in
the file doesn't matter.

**There are no passwords in it, and no place for one.** They are in the password safe, or you type them. The file does
tell where your servers are and what you call them, so think before you share it.

## Changing it while Lux is open

- Lux reads the file at its start, and again when its window comes to the front. There is nothing to press.
- When you change a host in Lux, it writes the whole file again. **Comments and keys that Lux doesn't know are gone then.**
  Keep notes and templates somewhere else.
- If the file changed after Lux last read it, Lux doesn't write over it. It takes over what is there, and asks you to make
  your last change again.
- Terminals that are open stay open, whatever happens to their host in the file.

## When something is wrong in it

How much a mistake stops depends on what it is:

| Mistake | Examples | What Lux does |
| --- | --- | --- |
| A value that makes no sense | `port = 70000`, `port = "22"` in quotes, `protocol = "SSH"` in capitals, a forwarded port without `host` | Leaves out that host and says why |
| Something that can't work | An address with a space in it, a jump host that doesn't exist, jump hosts that lead in a circle | Shows the host, and says what is wrong when you connect |
| A key it doesn't know | `adress` | Passes over it without a word, and drops it at the next save |
| A tag it doesn't know | `tag = "customer-a"` | Nothing is wrong. [Lux adds the tag](fields.md#tags) |
| A file it can't read | A quote that isn't closed, a key given twice, not UTF-8, `folders` that isn't a list | Stops, and names the line if it can |

**A host that is left out isn't lost.** It stays in the file with everything in it, at the end after Lux has saved. Once the value is
mended, it is back. Until then, hosts that go through it don't connect, and it is missing when you export your hosts.

**If the whole file can't be read**, Lux saves nothing over it. At the start, the list is empty until you mend the
file. If Lux is open already, it goes on with the list it has, and doesn't save your changes until the file is mended.
