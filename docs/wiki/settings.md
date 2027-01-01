# Settings

Press Ctrl+, to open Settings. They are saved in `settings.toml` beside the host list.

| Setting | Default |
| --- | --- |
| Language (System, English or 简体中文) | System: Chinese where the system is in Simplified Chinese, else English |
| Scrollback (memory per new terminal) | 24 MB |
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
| [Detect when a host is added](containers.md) (only with the setting above) | on |
| Show files on connect | on |
| Files follow terminal folder | on |
| [Files follow sudo](files.md#files-follow-sudo) (root's files while the shell is root) | off |
| [External editor](files.md#external-editor) (preview) | none |
| External editor only in context menu | off |
| Auto-upload (every save of the external editor, in expert mode) | off |
| Editor keys | Normal (or Vim, nano) |
| Keep .bak on save (`name.bak` on the server) | off |
| Master password at every start | off |
| Auto-lock password safe (only with the setting above) | 15 minutes |
| Look for updates every day | on |
| Expert mode (unlocks settings that can break things) | off |

For appearance, see [Themes and look](themes.md). [Hotkeys](shortcuts.md#changing-them), tags and backup are in Settings too.

## Where the files are

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\Lux\config` |
| Linux | `~/.config/lux` |
| Mac | `~/Library/Application Support/Lux` |

The environment variable `TTY_CONFIG_DIR` overrides the folder.
