# Fields of `hosts.toml`

Only `address` is required. See the [overview](README.md) and the [example](examples/hosts.toml).

| Field | Value | Default | |
| --- | --- | --- | --- |
| `address` | text | | Name or IP. IPv6 without brackets. No spaces, `/`, `@` or leading `-` |
| `name` | text | the address | Name in the list |
| `folder` | text | top level | `"Work/Databases"` |
| `user` | text | Lux asks | For VNC: the SSH user |
| `protocol` | `"ssh"`, `"rdp"`, `"vnc"` | `"ssh"` | |
| `port` | 1 to 65535, unquoted | 22, 3389, 5900 | |
| `tag` | text | none | See [tags](#tags) |

## Folders

Folders named by hosts are created. To keep empty ones or fold some, set these before the first `[[host]]`:

```toml
folders = ["Customers", "Customers/New"]
closed = ["Customers"]

[[host]]
name = "nas"
folder = "Home"
address = "192.0.2.20"
```

Hosts and folders are sorted by name until you drag one. Lux then keeps the order of that folder, with folders by name and
hosts by `id`. What isn't in it comes last, and without `folder` it is the top level, where `0` is the group "Local":

```toml
[[order]]
folder = "Customers"
items = [7, "New"]

[[host]]
id = 7
name = "portal"
folder = "Customers"
address = "192.0.2.40"
```

## Tags

One per host. `prod`, `test` and `home` exist from the start, any other name is added. `[[tag]]` sets colour and production:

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

- `name`: up to 32 characters, case doesn't matter. `color`: `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `gray`.
- `production` (red frame, extra questions) defaults to true for names with the word `prod`, `production`, `produktion`,
  `prd` or `live`, unless preceded by `pre`, `test`, `non` or the like. Set it if it matters.
- Once there is a `[[tag]]`, unused built-in tags are gone. `tag = []` before the first `[[host]]` means no tags.
- A list such as `tag = ["web", "prod"]` is cut to one tag, production first.

## Advanced

`id` and `safe` belong to Lux. The rest can also be set in Lux.

| Field | Value | Default | |
| --- | --- | --- | --- |
| `key_file` | path | agent, then `~/.ssh` | Private key. Windows paths in single quotes: `'C:\Users\me\.ssh\work'` |
| `jump` | text | direct | See [jump hosts](#jump-hosts) |
| `start` | text | | Line typed into each new terminal, such as `"sudo -i"` |
| `container` | list | | `start` per container, see [containers](#containers) |
| `ports` | list | | See [forwarded ports](#forwarded-ports) |
| `remote_ports` | list | | The same for ports of the server, see [forwarded ports](#forwarded-ports) |
| `x11` | bool | `false` | Show the host's graphical programs on your PC |
| `clipboard` | bool | `true` | RDP: share the clipboard. The remote computer can then read what you copy |
| `own_window` | bool | `false` | RDP: use Windows' Remote Desktop instead of a tab |
| `outdated` | bool | `false` | Allow old, unsafe encryption |
| `look_at_start` | bool | `false` | SSH: sign in at every start to list containers and VMs. Needs a known server key. Set only on purpose |
| `detect` | bool | `true` | SSH: `false` keeps Lux from ever checking for containers, VMs and sessions, `look_at_start` included |
| `pinned` | bool | `false` | List above everything else |
| `safe` | bool | `false` | The safe has a password for this host |
| `id` | number | assigned | See [ids](#numbers) |

### Jump hosts

A host name from the list or `user@address:port`, several separated by commas, nearest first:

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
name = "partner"
address = "172.16.0.4"
jump = "gate, admin@10.0.0.3:2222"
```

A listed host brings its own user, key and jump hosts. Names are case sensitive, the first match wins and beats an
address. Jump hosts must be SSH, at most 8 levels. Renaming in the file doesn't update `jump`.

### Forwarded ports

`here` is the local port. An empty `host` makes a SOCKS proxy. All three keys are required.
In `remote_ports`, `here` is the port on the server, and `host` is as your PC sees it and can't be empty.

```toml
[[host]]
name = "db-1"
address = "10.0.0.5"
ports = [
  { here = 5432, host = "localhost", port = 5432 },
  { here = 1080, host = "", port = 0 },
]
remote_ports = [{ here = 2222, host = "localhost", port = 22 }]
```

### Containers

Containers are detected, not listed. Only their startup line is stored, after the host's other fields. `kind` is `lxc`,
`docker` or `podman`. `guest` is the Proxmox number or the container name, or both for a container inside a
Proxmox one, such as `102/web`. The host's `start` doesn't apply to them.

```toml
[[host]]
name = "pve"
address = "192.0.2.50"
start = "sudo -i"

[[host.container]]
kind = "lxc"
guest = "101"
start = "su - postgres"
```

### Identities

Identities are in the password safe and can't be set from the file. For many hosts: put them into one folder, select
them in Lux, right click, "Identity…". The safe binds to `id`, address and port. If one changes, choose the identity
again, so a changed file can't send a password to another server.

### Numbers

`id` is unique per host. Keep existing ids: identities and detected containers belong to them. Leave it out for new hosts.
