# Moving to another computer

In Settings, under "Backup", choose "Export…". The file holds hosts, folders, settings, themes and saved commands.

- **Without identities** it is readable text with no passwords. It still names your hosts.
- **With identities** the whole file is encrypted with a password you choose. Delete it when you are done.

Key files and `known_hosts` are not included. Copy them yourself.

On the other computer, choose "Import…". Lux shows what is new and what differs first, and overwrites nothing unless you turn on "Replace what differs". For a file that is not your own, check the listed hosts that would run commands, open ports or show graphical programs.

You can also copy the [config folder](settings.md).
