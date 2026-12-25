# Settings

Press Ctrl+, to open them. They are in six groups, and stored in `settings.toml` beside the host list.

| Setting | Default |
| --- | --- |
| Select to copy | off |
| Confirm multi-line paste (where the lines would run at once) | on |
| Right click to copy and paste | off |
| Force Ctrl+C copy (and Ctrl+V paste; not on a Mac) | off |
| Reconnect automatically | off |
| Restore tabs at start | off |
| Session logging | off |
| Production frame | on |
| Confirm closing on production hosts | on |
| Monitoring | on |
| Reachability check | off |
| Detect containers and VMs | on |
| Show files on connect | on |
| Files follow terminal folder | on |
| Editor keys | Normal (or Vim, nano) |
| Keep .bak on save (`name.bak` on the server) | off |
| Master password at every start | off |
| Auto-lock password safe (only with the setting above) | 15 minutes |
| Look for updates every day | on |

Look and theme are on [their own page](themes.md). Tags and the backup are in Settings too.

## Where the files are

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\Lux\config` |
| Linux | `~/.config/lux` |
| Mac | `~/Library/Application Support/Lux` |

If the environment variable `TTY_CONFIG_DIR` is set, Lux uses that folder instead.
