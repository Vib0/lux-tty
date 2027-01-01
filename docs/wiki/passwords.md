# Password safe and security

## The safe

The password safe, below the host list, stores a name, user name, optional domain, password and list of servers for each identity. Set one as a host's "Identity". For several hosts, select them, right click, "Identity…".

For a domain account, enter "alice" in "User name" and either a NetBIOS name like "CORP" or a fully qualified domain name like "corp.example.com" in "Domain (optional)". Lux passes the domain and user name to Remote Desktop. SSH receives the full login, such as `CORP\alice`. Leave the domain blank for a local account or a login like `alice@corp.example.com`.

- After you sign in with a typed password, Lux offers to save it. Until you answer, it is only in memory.
- One user can have several identities. If a saved password is refused, you can update it or save a new identity.
- Some Remote Desktop servers, such as xrdp, don't report a wrong password. Save it only once you see the desktop.
- `sudo` input is never stored.
- The file is `passwords.safe` beside the host list, encrypted with Argon2id and XChaCha20-Poly1305. Back it up by copying it.
- The master password needs at least 12 characters and must be hard to guess. "Generate" makes a random one to copy or save as a text file, which is not encrypted.
- **A forgotten master password can't be recovered.** "Forgotten?" renames the safe to `passwords.safe.old` and starts an empty one.
- A password is only sent to the address and port it was saved for, after the server's key matches.
- A copied password is kept out of clipboard history and cleared after 20 seconds.

## When Lux asks for the master password

You type it once on each computer, and on a Mac again after an update. After that, Lux opens the safe to connect, also after a restart. It asks again before showing the safe, copying a password, changing or deleting an identity, or exporting identities.

- The master password is never stored. Windows encrypts the safe's key for your account, and a Mac keeps part of it in the login keychain. On Linux nothing is stored, so Lux asks once per start.
- Any program running as you on Windows can get that key, as can the administrators of a company domain. To prevent this, turn on "Master password at every start". The safe then also locks after 15 minutes idle (5 minutes or 1 hour in Settings), when Windows locks and when Lux closes.
- "Lock" in the safe removes the key from the computer until you type the master password again.

## What Lux sends and stores

- No account and no telemetry. Lux connects to your hosts, and to GitHub once a day for updates (can be turned off).
- Passwords are stored only in the safe, and only if you save them. Keys stay in the SSH agent or your key files.
- Servers can't open ports on your PC, use your SSH agent or read your clipboard. The exception is [Remote Desktop](remote-desktop.md): while a desktop is open it can read what you copy, including a password from the safe, unless clipboard sharing is off for that host.

Details are in [SECURITY.md](https://github.com/Vib0/lux-tty/blob/main/SECURITY.md). Found a hole? [Report it privately](https://github.com/Vib0/lux-tty/security/advisories/new).
