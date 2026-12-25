# Fields of `hosts.toml`

One `[[host]]` for each host. Leave out what you don't need. [The short version](README.md) says where the file is and how Lux
treats it.

| Field | Kind | Left out | |
| --- | --- | --- | --- |
| `address` | text | | Name or IP address. IPv6 without brackets. No spaces, `/` or `@`, and no `-` in front. The only field a host has to have |
| `name` | text | the address is shown | What it is called in the list |
| `folder` | text | top level | Levels separated by `/`, such as `"Work/Databases"` |
| `protocol` | text | `"ssh"` | `"ssh"`, `"rdp"` or `"vnc"`, in small letters |
| `port` | number | 22, 3389 or 5900 | 1 to 65535, without quotes |
| `user` | text | Lux asks | Not used for a VNC desktop's own password. There it is the user for SSH |
| `key_file` | text | the agent, then the usual keys in `~/.ssh` | Path of a private key. `~/` is your own folder |
| `jump` | text | straight there | Hosts to go through, see [below](#jump-hosts) |
| `tag` | text | no tag | The name of one tag, such as `"prod"` or `"customer-a"`, see [below](#tags) |
| `start` | text | nothing | One line that Lux types in each new terminal, such as `"sudo -i"` |
| `container` | list | none | The same for single containers of the host, see [below](#containers) |
| `ports` | list | none | Ports forwarded with every connection, see [below](#forwarded-ports) |
| `x11` | true or false | `false` | Graphical programs of the host may open windows on your PC |
| `clipboard` | true or false | `true` | Only for `rdp`. `false` stops sharing the clipboard with that computer. While it is shared, the computer can read what you copy |
| `own_window` | true or false | `false` | Only for `rdp`: opens in Windows' own Remote Desktop, and not in a tab |
| `outdated` | true or false | `false` | Also takes old encryption that is no longer safe, for equipment that has nothing else |
| `look_at_start` | true or false | `false` | Lux signs in to this host by itself at every start, to see which containers and VMs it has. It never asks anything: the server's key has to be known, and a locked safe is waited for. Set it only on purpose. "Detect at every start" in the host's menu. Only for SSH |
| `pinned` | true or false | `false` | Lists the host above everything else. It keeps its folder. |
| `safe` | true or false | `false` | Lux's own note, see [identities](#identities) |
| `id` | number | Lux gives one | The host's number, see [below](#numbers) |

Write Windows paths in single quotes. In double quotes, TOML reads `\` as the start of a special character:

```toml
[[host]]
address = "192.0.2.10"
key_file = 'C:\Users\me\.ssh\work_ed25519'
```

## Folders

Lux makes the folders that hosts name, and the ones above them. Two lists at the top of the file, before the first `[[host]]`, have
the rest: `folders` for those that should be there even when they are empty, and `closed` for those that are folded.

```toml
folders = ["Customers", "Customers/New"]
closed = ["Customers"]

[[host]]
name = "nas"
folder = "Home"
address = "192.0.2.20"
```

A host can't be in two folders. List it twice if you need that.

## Tags

A host has one tag, or none. Three are there from the start: `prod`, `test` and `home`. Any other name works too: Lux adds
the tag when a host names it.

To choose its colour, or whether it counts as production, describe it in a `[[tag]]`:

```toml
[[tag]]
name = "prod"
color = "red"
production = true

[[tag]]
name = "customer-a"
color = "teal"

[[host]]
name = "web-1"
address = "192.0.2.11"
tag = "prod"

[[host]]
name = "portal"
address = "192.0.2.40"
tag = "customer-a"
```

| Field of a tag | Left out | |
| --- | --- | --- |
| `name` | the tag is passed over | Up to 32 characters. Capitals don't matter: `PROD` and `prod` are the same tag |
| `color` | Lux chooses | `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple` or `gray`. Each theme has its own shade of it. Any other word is gray |
| `production` | depends on the name | `true` brings the red frame and the questions before something risky |

- **What counts as production by its name:** one with the word `prod`, `production`, `produktion`, `prd` or `live` in it, such as
  `eu-prod`. Not if a word before it says otherwise, as in `pre-prod`, `test-prod` or `non-prod`. If it matters, write
  `production` yourself.
- As soon as there is one `[[tag]]`, the three from the start are gone from the menu unless they are described or used. `tag = []` at the top
  of the file, before the first `[[host]]`, means no tags at all.
- The order in the file is the order in Lux.
- If a script writes several, as in `tag = ["web", "prod"]`, Lux keeps one: the first that counts as production, or else the
  first that is described, or else the first that sounds like test or home, or else the first.

## Jump hosts

`jump` is the name of a host in the list, or an address such as `me@gate.example.com:2222`. For several, separate
them by commas, the nearest to you first. A jump host from the list brings its own user, key and jump hosts along.

```toml
[[host]]
name = "gate"
address = "gate.example.com"
user = "me"

[[host]]
name = "inner"
address = "10.0.0.2"
jump = "gate"

[[host]]
name = "deep"
address = "10.9.0.7"
jump = "inner"

[[host]]
name = "partner"
address = "172.16.0.4"
jump = "gate, admin@10.0.0.3:2222"
```

`deep` is reached through `gate` and then `inner`.

- Names are compared exactly, capitals included. If two hosts have the same name, the first in the file counts.
- A name from the list comes before an address. So a host called `gate.example.com` takes the place of that
  address in every `jump`.
- Renaming a host in Lux also changes the `jump` of the others. Renaming it in the file doesn't.
- Jump hosts have to be SSH hosts. More than 8 levels are taken for a circle.

## Forwarded ports

Each one leads from a port on your PC to a place the host can reach:

```toml
[[host]]
name = "db-1"
address = "10.0.0.5"
ports = [
  { here = 5432, host = "localhost", port = 5432 },
  { here = 8080, host = "wiki.internal", port = 80 },
  { here = 1080, host = "", port = 0 },
]
```

The last one, with an empty `host`, is a SOCKS proxy to everything the host can reach. Lux itself writes
the same as `[[host.ports]]` blocks. All three keys are needed.

## Containers

Lux finds the containers of a host by itself, so they are not in this file. What can be here is a line that Lux types in every new terminal of
one of them:

```toml
[[host]]
name = "pve"
address = "192.0.2.50"
start = "sudo -i"

[[host.container]]
kind = "lxc"
guest = "101"
start = "su - postgres"

[[host.container]]
kind = "docker"
guest = "web"
start = "cd /srv"
```

`kind` is `"lxc"`, `"docker"` or `"podman"`. `guest` is the number of a Proxmox container, and the name of a Docker or Podman one. All three keys
are needed. These blocks follow the host they belong to, after its other fields. The host's own `start` is not typed in containers.

## Identities

An identity, which is a user name and a password for many hosts, is in the password safe and never in this file. **You can't choose one
from here.** All the file has is `safe = true`: the safe knows a password for this host, so Lux asks you to unlock it
before connecting. Lux sets that itself.

To give an identity to many hosts from a script, let the script put them into one folder. Then select them in Lux, right click and
choose "Identity…". The safe remembers each by its `id`, address and port. If one of these changes, the
identity has to be chosen again. That is on purpose: a changed file can't send your password to another server.

## Numbers

`id` is a whole number that no other host has. Leave it out for a new host. For a host that is there already, **keep the number it has**:
its identity and the containers found on it belong to that number. A host without a number, or with one that is
taken, gets the next free one, so a file that is written from nothing each time can mix hosts up.
