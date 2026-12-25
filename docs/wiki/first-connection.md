# First connection

## Without saving anything

Type `me@server` or `me@server:2222` into the search above the host list and press Enter.

## A saved host

Press Ctrl+Shift+N, or right click the host list and choose "New host…". Only the address is required. Kind is SSH, Remote Desktop or VNC. Double click the host to connect.

## The server's key

A server Lux has not seen shows its key before anything is sent. Compare it with the server's if you can. Known keys are kept in `~/.ssh/known_hosts`, which OpenSSH uses too.

If a known server's key has changed, Lux does not connect and sends no user name or password. The page that says so lets you replace the key. Do that only if you know why it changed. The old list is kept as `known_hosts.old`.

## Signing in

Lux tries, in this order:

1. Keys from the SSH agent (Windows' own or Pageant).
2. The host's key file, or else `id_ed25519`, `id_ecdsa` and `id_rsa` in `~/.ssh`. A certificate beside a key (`-cert.pub`) is used too. PuTTY's `.ppk` files work as they are.
3. Whatever the server asks for: a password, or its own questions such as a one-time code.

At most five keys are offered, because servers hang up after about six failures. If you have more, choose the right key file for the host.

When a server asks for a password, choose one of the identities in your [password safe](passwords.md), or type a user name and password. Once you are signed in with what you typed, Lux offers to save it as an identity, and sets up the safe with you the first time. Nothing is saved unless you say so. "Never for this server" stops the offer for that host.

## Going through another host

Fill in "Jump host" with the name of another host in your list, or `user@gateway`.

## Outdated encryption

A server that only offers outdated encryption (SHA-1 signatures, CBC ciphers) is refused. "Allow outdated encryption", under "More…" in the host's dialog, lets it in for that host. Someone between you and the server could break that encryption.
