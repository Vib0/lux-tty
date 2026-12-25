# Moving to another computer

Open Settings, "Backup", and choose "Export…". One file then holds hosts, folders, settings, themes and saved commands.

- **Without identities** the file is readable text with no passwords. It still names your hosts.
- **With identities** the whole file is encrypted with a password you choose. Delete the file when you are done.

Key files and `known_hosts` are never in it. Copy those yourself.

On the other computer, choose "Import…". Lux shows what is new and what differs before anything changes, and replaces nothing of yours unless you switch on "Replace what differs". Read its list of hosts that would type commands, open ports or show graphical programs if the file is not your own.

The other way is to copy the [config folder](settings.md) by hand.
