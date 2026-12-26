# Hosts and tags

## The list

Hosts are in folders in the sidebar. The search above the list finds them. Select several with Ctrl or Shift, then drag them to a folder, or right click to connect, move, tag or delete them. Ctrl+Z in the list takes the last move or delete back.

Right click a host for Connect, "Edit…", "Duplicate…", "Move to…", "Identity…", "Tag" and "Copy address".

"Identity…" on a folder sets the identity for the hosts that are in it now. A host you add later needs it set again.

## Reachability

Rest on a host to see its address, tag and system. A red ring marks one that Lux could not reach when you last connected, or whose connection was lost.

Lux doesn't ask hosts by itself. If you turn on "Reachability check" in Settings, a dot marks a host that answers and a red ring one that does not, for the folders that are open. Lux opens a connection to the port, sends nothing and closes it. In a network that watches for port scans, leave it off.

## Tags and production

A host has one tag or none. `prod`, `test` and `home` exist from the start, and you can add your own with a name and a colour. Each tag can count as production.

On a production host, terminals and open files get a red frame. In the list and the tabs, production has no colour of its own. Closing a terminal there that still runs something asks first ("Confirm closing on production hosts" in Settings). On any host, Lux asks before several lines are pasted where they would run at once.

## Automation

The host list is a text file, `hosts.toml`, meant for scripts, inventories and AI agents. You don't write it by hand: Lux does when you add hosts.

With an Ansible inventory or a CSV file, [`lux-hosts.py`](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/lux-hosts.py) keeps one folder in step:

```sh
ansible-inventory -i inventory.yml --list > inventory.json
python lux-hosts.py inventory.json --folder Ansible --dry-run
```

Leave out `--dry-run` to write. It needs Python 3.11 or newer.

- [Automation guide](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/generate.md), with rules for scripts and agents
- [Fields](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/fields.md) and [an example](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/examples/hosts.toml)
- [Location and how Lux reads it](https://github.com/Vib0/lux-tty/blob/main/docs/hosts/README.md)

## Local shells

The group "Local" lists this computer's shells and each WSL distribution, with its logo. Right click one to remove it, and add it again with New host, "Local". The + button asks what to open. Ctrl+Shift+T (Cmd+T on a Mac) opens the usual shell at once. PowerShell and Command Prompt also open as administrator, through the Windows prompt, in a window of their own.

## Pinned hosts

"Pin to top" in a host's menu keeps it above everything else. It stays in its folder. It works for several selected hosts too.
