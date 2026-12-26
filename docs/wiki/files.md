# Files and editor

## Files

After connecting, the sidebar shows the files of the host or container. "Hosts" and "Files" above the list switch between them (Ctrl+Shift+O). "Show files on connect" in Settings turns this off.

- Upload: drop files on the list or a folder, or right click, "Upload…".
- Right click a file for "Download…", "Copy path", "Rename…", "Permissions…" and "Delete…".
- Sort by name, date or size.
- Filter with the magnifier or Ctrl+F. Actions apply only to visible files. Escape clears the filter.
- The list follows `cd`, but not inside `tmux` or `screen`. The shield button opens the files as root through `sudo`. Use it after `sudo -i` or `su`.

A replaced file keeps its owner and permissions. During the upload the old content is kept as `name.bak` and restored if the upload fails.

A new file over 256 KB is named `name.part` until complete. If the connection breaks, Lux tells you what was left and removes it when the terminal reconnects, provided the file is still the start of your upload.

## `lux` on the server

`lux name` in a terminal opens the file in Lux's editor. `lux` alone shows the current folder.

## Editor

Double click a text file of up to 2 MB. Open files are listed under the tabs of their server, and its tab shows a dot when something is unsaved. They stay open if the connection drops, and closing the server asks before unsaved changes are lost.

Editor keys can be normal, [Vim or nano](shortcuts.md). Find and replace is included. Lux warns if the file changed on the server since you opened it.

### Earlier versions

The clock above the text lists the versions your saves replaced. Restore one or save it to your PC. "Earlier file versions…" (Ctrl+Shift+P) lists all files.

Versions are kept in memory only (20 per file, 32 MB in total) and are gone when Lux closes. To keep `name.bak` on the server, turn on "Keep .bak on save" in Settings.

## Containers without SFTP

In containers, Lux uses `stat`, `cat`, `mv` and similar through `pct`, `podman` or `docker`. A container without a shell can't show files. See [Containers](containers.md).
