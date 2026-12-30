# First connection

## Without saving anything

Type `me@server` or `me@server:2222` into the search above the host list and press Enter.

## A saved host

Press Ctrl+Shift+N, or right click the host list and choose "New host…". Only the address is required. Kind is SSH, Remote Desktop or VNC. Double click the host to connect.

After you save an SSH host, Lux signs in once without a terminal to list its [containers and VMs](containers.md). If it has a question, a card at the bottom right says so. Press "Continue" to answer. "Detect when a host is added" in Settings turns this off.

## The server's key

Lux shows the key of an unknown server before anything is sent. Verify it if you can. Keys are stored in `~/.ssh/known_hosts`, shared with OpenSSH.

If a known key has changed, Lux does not connect and sends no credentials. Replace the key only if you know why it changed. The old list is kept as `known_hosts.old`.

## Signing in

Lux tries, in this order:

1. Keys from the SSH agent (Windows or Pageant).
2. The host's key file, otherwise `id_ed25519`, `id_ecdsa` and `id_rsa` in `~/.ssh`. Certificates (`-cert.pub`) and PuTTY `.ppk` files work.
3. A password or other prompts from the server, such as a one-time code.

If the host's key file is missing, Lux says so and goes on with the password, where the server allows one.

Some servers send a link to sign in with a browser. Lux shows the message while it waits. Click the link and confirm the address to open it, or press Cancel to stop. Only sign in there if you expected it from this server.

At most five keys are offered, because servers hang up after about six failures. If a server hangs up after refusing keys, Lux connects once more without them. With more keys, set the key file for the host.

At a password prompt, pick an identity from the [password safe](passwords.md) or type user and password. After a successful sign-in Lux offers to save them. "Never for this server" stops the offer.

## Going through another host

Set "Jump host" to the name of a saved host, or `user@gateway`.

## Outdated encryption

Servers that only offer SHA-1 signatures or CBC ciphers are refused. "Allow outdated encryption" (under "More…" in the host's settings) permits them for that host. That encryption can be broken by someone in between.
