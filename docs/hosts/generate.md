# Automating the host list

| Source | Use |
| --- | --- |
| A one-off list | [Import](#import-it-in-lux) |
| An inventory that changes | [`lux-hosts.py`](#keep-a-folder-in-step) |
| Another system | [CSV](#from-anything-else) into `lux-hosts.py` |
| Your own tool or an AI agent | [Rules for scripts](#rules-for-scripts) |

## Import it in Lux

Ctrl+Shift+P, "Import file…". The format is detected and shown before anything is added.

**CSV** with a header line: `name`, `address`, `port`, `user`, `folder`, `jump`, `tag`, `key file`, `protocol`. Common
alternatives such as `ip`, `hostname` or `group` work too. This is [servers.csv](examples/servers.csv):

```csv
name,address,port,user,folder,jump,tag
gate,gate.example.com,,me,,,
db-1,10.0.0.5,,admin,Databases,gate,prod
db-test,10.0.0.6,2222,admin,Databases,gate,test
```

**Plain list**, `[user@]address[:port]` and an optional name:

```text
192.0.2.11 web-1
deploy@192.0.2.12:2222 web-2
```

**Ansible INI.** Groups become folders.

```ini
[web]
web-1 ansible_host=192.0.2.11
web-2 ansible_host=192.0.2.12 ansible_port=2222

[web:vars]
ansible_user=deploy
```

An import only adds. A changed address is added as a second host. `staging` and `dev` become `test`, `prd` and `live`
become `prod`, unless that exact tag exists.

## Keep a folder in step

[`lux-hosts.py`](lux-hosts.py) (Python 3.11+, no packages) syncs one folder with an inventory. With
[inventory.yml](examples/inventory.yml):

```sh
ansible-inventory -i inventory.yml --list > inventory.json
python lux-hosts.py inventory.json --folder Ansible --dry-run
python lux-hosts.py servers.csv --folder Servers
```

`--dry-run` shows `+` new, `~` changed and `-` removed. Without it the script writes and keeps `hosts.toml.bak`. Ansible
doesn't run on Windows: make `inventory.json` in WSL or on the Ansible server.

- **The folder belongs to the inventory.** Anything else in it is removed. An empty inventory changes nothing.
- Hosts are matched by name and keep their `id`.
- Address, port and protocol come from the inventory. User, key file, jump host, tag and `start` change only if it sets
  them, `-` clears them. Other settings stay.
- A new address or port switches off "Detect at every start" and needs the identity again.
- Passwords are not read.

### What comes from Ansible

| In Ansible | In Lux |
| --- | --- |
| Groups | Folders. A host in several groups goes to the first that Ansible lists |
| `ansible_host`, or the host's name | `address` |
| `ansible_port`, `ansible_user` | `port`, `user` |
| `ansible_ssh_private_key_file` | `key_file` |
| `ansible_connection: winrm` or `psrp` | A Remote Desktop host |
| `ansible_connection: local` | Left out |
| `lux_tag`, `lux_jump`, `lux_start`, `lux_user`, … | The [field](fields.md) of that name. It wins over the ones above |

`lux_` variables work wherever Ansible has variables:

```yaml
web:
  vars:
    ansible_user: deploy
    lux_tag: prod
    lux_jump: gate
```

Values with `{{ … }}` are skipped with a warning. Jump hosts inside `ansible_ssh_common_args` are not found: use `lux_jump`.

### From anything else

Columns: `name`, `folder`, `protocol`, `address`, `port`, `user`, `key_file`, `jump`, `tag`, `start`. Only `address` is
required. Proxmox nodes, for example:

```sh
echo "name,address,user" > nodes.csv
pvesh get /cluster/status --output-format json |
  jq -r '.[] | select(.type == "node") | [.name, .ip, "root"] | @csv' >> nodes.csv
```

## Rules for scripts

To write `hosts.toml` directly, or to tell an agent how:

1. Change the existing file, never write it from nothing.
2. Keep every `id` and unknown key. New hosts get no `id`.
3. Never write passwords. Leave `safe` alone. Set `look_at_start` only if the user asks, and remove it when the address or
   port changes.
4. Remove hosts only in your own folder.
5. Check that the file is unchanged since you read it, write a new file beside it, then rename it over the old one.
6. Use a TOML library and UTF-8. PowerShell 5's `>` writes UTF-16.
7. [Invalid values](README.md#when-something-is-wrong-in-it) drop a host, a TOML error drops the whole list, unknown keys
   pass silently.
8. Keep existing `[[tag]]` blocks. Adding the first one removes unused built-in tags.
9. Trust your source: `start` is typed into terminals, `jump` routes the connection, and a `key_file` on a network share
   (`\\server\…`) can leak the Windows password. `lux-hosts.py` refuses those, Lux only on import.
10. Test with `TTY_CONFIG_DIR`.

With "Reachability check" on, Lux connects to the port of each listed host in open folders. Switch it off where port scans
are watched.
