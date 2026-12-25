# Password safe and security

## The safe

Press "Password safe" below the hosts. It holds identities: a name, user name and password, and the servers they sign in to. Choose one as a host's "Identity". To give many hosts the same one, select them, right click, "Identity…".

- After you sign in with a typed password, Lux offers to save it. Until you answer, it is only in memory.
- One user can have several identities, each with a name and password of its own. If the saved password is refused and you type the right one, you can change it in the identity or save a new one.
- Some Remote Desktop servers, such as xrdp, don't tell whether a password was right. There, save it only if you see your desktop.
- What you type for `sudo` is never kept.
- The file is `passwords.safe` beside the host list, encrypted with Argon2id and XChaCha20-Poly1305.
- The master password needs at least 12 characters and must be hard to guess. Lux can suggest six random words.
- **A forgotten master password can't be recovered.** "Forgotten?" puts the old safe aside as `passwords.safe.old` and starts an empty one.
- To back it up, copy the file.
- A password goes only to the address and port it was given to, after the server has shown the key on record.
- A copied password is left out of clipboard history and removed after 20 seconds.

## When Lux asks for the master password

Once on each computer. After that Lux opens the safe by itself to connect, also after a restart. It asks again before it shows the safe, copies a password, changes or deletes an identity, or exports identities.

- The master password itself is never stored. Windows encrypts the key of the safe for your account, and a Mac keeps part of it in the login keychain. On Linux nothing is kept, and Lux asks once per start.
- Any program that runs as you on Windows can get that key, and so can the administrators of a company's domain. "Master password at every start" in Settings turns this off. The safe then also locks after 15 minutes without use (5 minutes or 1 hour in Settings), when Windows locks, and when Lux closes.
- "Lock" in the safe removes the key from the computer until you type the master password again.
- After an update, a Mac asks once more.

## What Lux sends and stores

- No account and no telemetry. Lux talks to your hosts, and to GitHub once a day for updates (you can turn that off).
- Passwords are kept only in the safe, and only if you save them there. Keys stay in the SSH agent or your key files.
- Servers can't open ports on your PC, use your SSH agent or read your clipboard. The exception is [Remote Desktop](remote-desktop.md): while such a desktop is open it can read what you copy, also a password from the safe, unless you switch the shared clipboard off for that host.

The full account is in [SECURITY.md](https://github.com/Vib0/lux-tty/blob/main/SECURITY.md). Found a hole? [Report it privately](https://github.com/Vib0/lux-tty/security/advisories/new).
