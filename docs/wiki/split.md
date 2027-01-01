# Split view

- Ctrl+Shift+D splits to the right, Ctrl+Shift+E downwards.
- Drag a tab, or a pane by its header, to a side of a terminal. The target area is highlighted. At the outer edge it takes a whole side of the tab.
- Hold it over another tab to switch there.
- Drop a pane on the tab bar to give it its own tab. Drag tabs to reorder them.
- Escape cancels a drag.
- A tab with several sessions shows their number.
- Right click a tab for "Split right with current tab", "Split down with current tab", "Duplicate tab", "Duplicate tab in same folder", "Untile" and "Close tab". The split items put it beside or below the shown tab, each taking half the width or height. A tab with several sessions is not copied, but "Untile" gives each session its own tab. "Duplicate tab in same folder" is for SSH hosts, containers and local terminals, and is grayed out while the folder is not known. It does not run the startup command.

## Several side by side

Select up to 16 hosts, containers, VMs, sessions or local shells, also mixed, and choose "Connect side by side". A tmux, screen or herdr session that is open already moves over from its tab, and what can't be opened is left out. "Tile all sessions" (Ctrl+Shift+P) does the same with open tabs.

## Broadcast input

With sessions side by side, press "Broadcast" or Ctrl+Shift+M to type into all of them. Receiving panes are framed, the others dimmed. The checkbox in a pane's header excludes it. Pasted text and saved commands are broadcast too. The line at the top shows how many sessions receive input and how many are production.

A password typed this way goes to all of them. A session at a command line instead of a password prompt shows it and may keep it in its history.
