# Files and editor

## Files

After connecting, the sidebar shows the files of the host or container. "Hosts" and "Files" above the list switch between them (Ctrl+Shift+O). "Show files on connect" in Settings turns this off.

For a local terminal, press "Files". See [Local terminals](#local-terminals).

- Upload: drop files on the list or a folder, or right click, "Upload…".
- Right click a file for "Download…", "Copy path", "Rename…", "Permissions…" and "Delete…".
- Sort by name, date or size.
- Filter with the magnifier or Ctrl+F. Actions apply only to visible files. Escape clears the filter.
- The list follows `cd`, but not inside `tmux` or `screen`. The shield button opens the files as root through `sudo`. After `sudo -i` or `su` it goes to the folder of that shell. While they are open, [containers of root](containers.md#containers-of-root) are listed too.

Below the files are the host's [sessions and containers](containers.md).

### Files follow sudo

With "Files follow sudo" on (Settings, off by default), the list opens as root while the shell in front is root, and goes back to your own files after `exit`. Turned off meanwhile, the list stays root's until you press the shield.

- Lux uses `sudo` without a password, or the password from the open password safe. It never asks by itself.
- If neither works, the shield is highlighted: the shell is root, press to open the files as root. A wrong saved password is sent once per Lux window and safe entry, until it is changed in the safe or Lux restarts.
- After `su` without `sudo`, `sudo` as another user, `sudo bash -i`, or anything typed with Broadcast, no password is sent. The shield is highlighted instead.
- A script run with `sudo`, also `curl … | sudo bash`, changes nothing.
- While the files are root's, the shield is red and "root" stands before the path. Press it to switch by hand. That choice holds until the shell changes user again.
- Once open, root's files stay available until the connection ends, so a typed password is needed once.
- Lux looks after Enter and Ctrl+D, and every few seconds while root's files are in sight because the shell was root. A copy or an open dialog is finished first. Inside `tmux` or `screen`, and on servers that hide other users' processes, it can't tell, and the list goes back to your own files after about 15 seconds.

A replaced file keeps its owner and permissions. During the upload the old content is kept as `name.bak` and restored if the upload fails.

A new file over 256 KB is named `name.part` until complete. If the connection breaks, Lux tells you what was left and removes it when the terminal reconnects, provided the file is still the start of your upload.

## Local terminals

The files of PowerShell, Command Prompt, Git Bash, WSL and the shells on Mac and Linux open with "Files" above the list. They never open by themselves: each new local terminal starts with the hosts, whatever "Show files on connect" says.

Listing, sorting, filter, editing, renaming and deleting work as for a host. Dropped files are copied. Deleted files do not go to the recycle bin or trash. Drives, your home folder and the folders other disks are mounted in can't be deleted or renamed, and deleting a folder leaves them as they are. There is no upload, download or `sudo`, and the `lux` command is not available. On Windows there are no "Permissions…" either.

- Linux and Mac: the list follows `cd` in any shell.
- PowerShell and Command Prompt: followed, also with a prompt of your own. Lux starts them so that they report their folder with each prompt. Your profile is not changed.
- Git Bash and WSL: followed through the window title that Git Bash, Ubuntu and Debian set in Bash, or through OSC 7 or OSC 9;9.
- Network folders (`\\server\share`) are not followed on Windows, and nothing is while `ssh` runs in PowerShell, Command Prompt or Git Bash.
- In every other case the list stays where it is. Any folder can be typed above it.

On Windows, "Up one folder" from a drive shows all drives. A WSL terminal shows the files of its distribution with their Linux paths. Lux reaches them through `\\wsl.localhost`.

## `lux` on the server

`lux name` in a terminal opens the file in Lux's editor. `lux` alone shows the current folder. With "Files follow sudo" on, it opens files as root only from a root shell.

## Editor

Double click a text file of up to 2 MB. Open files are listed under the tabs of their server, and its tab shows a dot when something is unsaved. They stay open if the connection drops, and closing the server asks before unsaved changes are lost.

Editor keys can be normal, [Vim or nano](shortcuts.md). Find and replace is included. Lux warns if the file changed since you opened it.

### External editor

This is a preview. [Report a problem](https://github.com/Vib0/lux-tty/issues/new?template=bug.yml) if something goes wrong.

Choose a program such as VS Code or Notepad++ under "External editor" in Settings, Files. Double click and `lux name` then open files there. The right-click menu has both editors. With "External editor only in context menu" on, double click stays with Lux's editor.

The file opens as a copy on your PC. When you save it there, Lux shows a notice, and "Upload" puts it on the server, as root if it was opened as root. Lux asks first if the file changed on the server meanwhile. Closing the file's tab in Lux deletes the copy, after asking about changes that were not uploaded. To upload every save without the notice, turn on "Expert mode" in Settings, General, then "Auto-upload" under Expert. Turn off autosave in your editor first, or unfinished changes go straight to the server.

New files and files the program can't open use Lux's editor. Files of a local terminal open in place, without a copy.

### Earlier versions

The clock above the text lists the versions your saves replaced. Restore one or save it to your PC. "Earlier file versions…" (Ctrl+Shift+P) lists all files.

Versions are kept in memory only (20 per file, 32 MB in total) and are gone when Lux closes. To keep `name.bak` on the server, turn on "Keep .bak on save" in Settings.

## Containers without SFTP

In containers, Lux uses `stat`, `cat`, `mv` and similar through `pct`, `podman` or `docker`. A container without a shell can't show files. See [Containers](containers.md).
