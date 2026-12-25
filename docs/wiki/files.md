# Files and editor

## Files

Once a new connection has them, the files of that host or container show by themselves in place of the host list. "Hosts" and "Files" above the list switch between them (Ctrl+Shift+O). "Hosts" brings the list back until you connect again. To stop the files showing by themselves, turn it off in Settings. "Connect again" shows the folder that was open before. If they don't load, "Try again" asks once more.

- Drop files on the list, or on a folder in it, to upload them. Or right click, "Upload…".
- Right click a file for "Download…", "Copy path", "Rename…", "Permissions…" and "Delete…".
- Sort by name, date or size.
- Filter the folder by name with the magnifier beside its path, or Ctrl+F in the list. Only what is in sight can be selected, copied or deleted, and the list says how many are hidden. Escape shows all again.
- The list follows when you `cd` in the terminal. It can't follow inside `tmux` or `screen`. After `sudo -i` or `su`, open the files with sudo first.
- The shield opens the files as root, through `sudo`.

A file that is replaced keeps its owner and permissions. While it is being replaced, the old content is beside it as `name.bak` and comes back if the upload fails.

A new file larger than 256 KB is called `name.part` until it is whole. If the connection breaks before that, Lux names what stayed on the server and removes it when that terminal connects again. It only does so if the file still is the start of what you uploaded.

## `lux` on the server

Type `lux name` in a terminal and the file opens in Lux's editor. `lux` alone shows the current folder.

## Editor

Double click a text file of up to 2 MB. Open files stay with their server, in a slim line under the tabs, beside its terminal. The server's tab shows that it has files, with a dot when something is not saved. Rest the pointer on another server's tab to see its files and go straight to one. They outlast a lost connection, and closing the server asks before anything unsaved is lost. After `exit`, the connection stays signed in, with its forwarded ports, while files from it are open.

The editor has the usual keys, or [Vim's or nano's](shortcuts.md), and find and replace. If the file changed on the server since you opened it, Lux notices.

### Earlier versions

The clock above the text lists what your saves replaced. You can put a version back or save it on your PC. "Earlier file versions…" (Ctrl+Shift+P) lists all files.

They are in memory only: 20 for each file, 32 MB in total, and gone when Lux closes.

To leave the old file on the server as `name.bak`, turn on "Keep .bak on save" in Settings. Off by default.

## Containers without SFTP

In containers Lux uses `stat`, `cat`, `mv` and similar through `pct`, `podman` or `docker`. A container without a shell can't show its files. See [Containers](containers.md).
