# Building the host list from an inventory

Three ways, from the simplest to the one that runs by itself:

| You have | Do this |
| --- | --- |
| A list you need once | [Import it in Lux](#import-it-in-lux) |
| An inventory that keeps changing | [Run `lux-hosts.py`](#keep-a-folder-in-step) after each change, or on a schedule |
| Something of your own | [Make a CSV file](#from-anything-else) for `lux-hosts.py`, or [follow the rules](#rules-for-scripts) |

## Import it in Lux

Ctrl+Shift+P, "Import file…". Lux finds out itself what the file is, and shows what it found before it adds anything. For lists you
make yourself, these are the easiest:

**A CSV table.** The first line names the columns, in any order: `name`, `address`, `port`, `user`, `folder`, `jump`, `tag`,
`key file`, `protocol`. Lux knows other usual titles too, such as `ip`, `hostname` or `group`. This is
[servers.csv](examples/servers.csv):

```csv
name,address,port,user,folder,jump,tag
gate,gate.example.com,,me,,,
db-1,10.0.0.5,,admin,Databases,gate,prod
db-test,10.0.0.6,2222,admin,Databases,gate,test
```

**A plain list**, with one `[user@]address[:port]` in each line and perhaps a name after it:

```text
192.0.2.11 web-1
deploy@192.0.2.12:2222 web-2
```

**An Ansible inventory in INI form.** Groups become folders. For YAML and inventories that a program makes, use the script below.

```ini
[web]
web-1 ansible_host=192.0.2.11
web-2 ansible_host=192.0.2.12 ansible_port=2222

[web:vars]
ansible_user=deploy
```

An import only adds. It passes over hosts that are there with the same name, folder, user, address and port. Tags get the name they have in Lux: `staging`, `dev` and the like become `test`, and `prd` or `live` become `prod`,
unless you have a tag of exactly that name. One whose
address changed is added a second time, and nothing is ever removed. So it is right for a start, and wrong for
keeping up with an inventory.

## Keep a folder in step

[`lux-hosts.py`](lux-hosts.py) gives one folder in Lux to an inventory, and leaves the rest of your list alone. It needs
Python 3.11 or newer and no packages.

With Ansible, for any kind of inventory it can read. This is [inventory.yml](examples/inventory.yml):

```sh
ansible-inventory -i inventory.yml --list > inventory.json
python lux-hosts.py inventory.json --folder Ansible --dry-run
```

```text
+ gate
+ office
+ web-1
+ web-2
```

Without `--dry-run` it writes. `+` is new, `~` is changed, with the fields that are, `-` is removed. The list as it was before is kept beside it as `hosts.toml.bak`. If Lux is open, click on its window and the
hosts are there.

With a CSV file it is the same:

```sh
python lux-hosts.py servers.csv --folder Servers
```

Ansible itself doesn't run on Windows. Make `inventory.json` in WSL or on the server that has Ansible, and run the script on the PC that
has Lux.

### What it does with your hosts

- **The folder belongs to the inventory.** Hosts that are not in the inventory any more are removed from it, and so are hosts you put
  there by hand. Keep your own in another folder.
- **A host is known by its name.** It keeps its number, and with that its identity.
- **Address, port and protocol always come from the inventory.** User, key file, jump host, tag and `start` are only changed when the inventory says
  something about them, so a host you marked as production stays marked. A `-` takes the value away.
- **Everything else you set in Lux stays**, such as forwarded ports and X11. The exception is a host that gets another address or port: "Detect at every
  start" is switched off for it, and its identity has to be chosen again.
- An inventory without any hosts changes nothing, so one that could not be reached doesn't empty the folder.
- Passwords in an inventory are not read.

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

The `lux_` variables work wherever Ansible has variables. In the example, one group sets them for all its hosts:

```yaml
web:
  vars:
    ansible_user: deploy
    lux_tag: prod
    lux_jump: gate
```

Any tag will do, such as `lux_tag: customer-a`. Its colour is chosen in Lux, or in a [`[[tag]]`](fields.md#tags) of the file, and the
script leaves that alone.

Values with `{{ … }}` are left out, with a warning, because only Ansible can work them out. A jump host that is hidden in
`ansible_ssh_common_args` is not found. Say it with `lux_jump`.

### From anything else

Write a CSV file with the columns `name`, `folder`, `protocol`, `address`, `port`, `user`, `key_file`, `jump`, `tag` and `start`. Only
`address` has to be there. This one asks a Proxmox cluster for its nodes:

```sh
echo "name,address,user" > nodes.csv
pvesh get /cluster/status --output-format json |
  jq -r '.[] | select(.type == "node") | [.name, .ip, "root"] | @csv' >> nodes.csv
```

## Rules for scripts

If you write `hosts.toml` yourself:

1. **Read the file first and change what is there.** Never write it from nothing: the user's other hosts are in it, and so are
   the numbers their identities hang on.
2. Keep every `id`, and every key you don't know. Give a new host no `id`, or the highest one plus 1.
3. Leave `safe` as it is. There is nothing to write for a password, in any field.
   Never switch `look_at_start` on unless the user asked for it: Lux then signs in to that host by itself at every start. If you change the address
   or port of a host that has it, take it away.
4. Stay in one folder of your own, and remove hosts only there.
5. Before you write, check that the file is still as you read it. Lux or another script may have been faster.
6. Write a new file beside it, then rename it over the old one. Lux must never see half a file.
7. Use a TOML library or escape text properly, in UTF-8. PowerShell 5's `>` writes UTF-16, which Lux can't read.
8. Check before you write: `address` is not empty and has no spaces, `port` is a number without quotes, `protocol` is a known
   word. A wrong value [leaves out the host](README.md#when-something-is-wrong-in-it), and a mistake in the TOML stops the whole list.
   Lux doesn't report keys that it doesn't know.
9. Any `tag` works. Describe one in a `[[tag]]` only if its colour or `production` matters, and keep the ones that are there: with
   the first `[[tag]]`, the usual three are no longer a matter of course.
10. Know who writes your source. `start` is typed into a terminal, for a container too, `jump` decides whom a connection goes through, and a
    `key_file` on a network share (`\\server\…`) can give away the user's Windows password when it is opened.
    `lux-hosts.py` refuses such key files. Lux only refuses them on import.

A long list has one more effect: to show which hosts answer, Lux opens a connection to the port of each host in an open folder,
unless it is behind a jump host. In a network that watches for port scans, switch off "Reachability check" in Settings first.

To check your result without touching the real list, set `TTY_CONFIG_DIR` to a folder with your `hosts.toml` in it and start Lux.
