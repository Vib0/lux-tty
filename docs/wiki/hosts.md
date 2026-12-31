# Hosts and tags

## The list

Folders in the sidebar hold the hosts, and the search above finds them. Select several with Ctrl or Shift to drag, connect, move, tag or delete them. Ctrl+Z undoes a move or delete.

Drag hosts and folders to any place in the list, or onto a folder to put them in. Held over a closed folder, they open it. **Sort by name** in the menu of a folder or of the empty space below the list restores the order by name.

Containers, VMs, sessions and local shells can be selected with them, or by themselves. Enter opens all, up to 16. Moving, tagging and deleting are only offered while hosts and folders alone are selected.

Right click a host for "Connect", "Edit…", "Duplicate…", "Move to…", "Identity…", "Tag" and "Copy address". Rest the pointer on it to see address, tag and system.

"Identity…" on a folder applies to the hosts in it now, not to ones added later.

## Reachability

A red ring marks a host whose last connection failed or was lost.

"Reachability check" in Settings is off by default. It marks hosts in open folders with a dot (answers) or a red ring (does not) by opening their port and closing it again, sending nothing. Leave it off in networks that watch for port scans.

## Tags and production

A host has one tag or none. `prod`, `test` and `home` are built in. You can add your own with a name and colour, and mark any tag as production.

On a production host, terminals and open files get a red frame, and closing a terminal that still runs something asks first ("Confirm closing on production hosts"). On every host, Lux asks before pasting several lines that would run at once.

## Automation

The host list is a text file, `hosts.toml`, meant for scripts, inventories and AI agents. You don't write it by hand: Lux does when you add hosts.

With an Ansible inventory or a CSV file, [`lux-hosts.py`](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/lux-hosts.py) keeps one folder in step:

```sh
ansible-inventory -i inventory.yml --list > inventory.json
python lux-hosts.py inventory.json --folder Ansible --dry-run
```

Leave out `--dry-run` to write. It needs Python 3.11 or newer.

- [Migrate with AI](migrate-with-ai.md), with prompts to copy
- [Automation guide](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/generate.md), with rules for scripts and agents
- [Fields](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/fields.md) and [an example](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/examples/hosts.toml)
- [Location and how Lux reads it](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/README.md)

## Local shells

The "Local" group lists this computer's shells and WSL distributions. Right click one to remove it. Add it again with "New host…", "Local". The + button asks what to open, and Ctrl+Shift+T (⌘T on a Mac) opens the default shell. PowerShell and Command Prompt can also open as administrator, in their own window.

"New local session…" (right click "Local", or "New host…", "Local") saves a shell with a name, a start folder and a startup command. Sessions are not part of an exported setup.

## Pinned hosts

"Pin to top" in a host's menu keeps it above everything else, while it also stays in its folder. This works for several selected hosts too.
