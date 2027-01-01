# Security

This is what Lux protects, how, and what it can't do. **No outside expert has audited Lux.** What is written
here can be checked in the source.

## Reporting a vulnerability

Please don't open a public issue. Use "Report a vulnerability" under this repository's Security tab, which only
the maintainers can read. Say which version it is and how to see it happen.

# Password safe

The safe is one file, `passwords.safe`, beside the host list (`%APPDATA%\Lux\config`). It holds
identities: a name, a user name, a password, and the servers the identity signs in to.

## Encryption

- The master password goes through **Argon2id** (RFC 9106) with 256 MiB of memory, 3 passes, 4 lanes and
  a random salt.
- The result is the key for **XChaCha20-Poly1305**, which seals the whole safe as one block, with a new
  random nonce for every save. The settings of the first step are sealed in too. Changing any byte, or
  asking for a weaker first step, makes the file fail to open.
- Both come from the RustCrypto project. NCC Group audited its ChaCha20-Poly1305 in 2020 without significant
  findings. Its Argon2 has had no audit that we know of. A test compares it with a published result of
  the reference implementation.
- A master password that is easy to guess is refused. Lux can generate one of 20 random characters (120 bits).
  It is not shown, only copied or saved as a text file. That file is not encrypted.
  On Windows it can be read by whoever can read its folder.

## The master password is asked for once

After the master password was typed once on a computer, Lux opens the safe by itself to connect, also after a restart. It
asks again before it shows the safe, copies a password from it, changes or deletes an identity, or exports identities.
"Master password at every start" in Settings turns this off.

- **What is kept is the key of the safe, never the master password.** The key opens this one safe and does not lead back
  to the master password.
- **Windows** encrypts the key for your Windows account (DPAPI). It is in `%LOCALAPPDATA%\Lux\data\safe.key`, apart from
  the safe. Any program running as you can have Windows decrypt it, and then read every password in the safe. With an
  account of a company's domain, its administrators can decrypt it too. Turn the setting on there.
- **A Mac** gets it in two parts: random bytes in the login keychain, and the key combined with them in `safe.key`. Neither
  part is of use alone. The keychain gives its part only to this version of Lux and asks you before any other program
  gets it. After an update Lux asks for the master password once more. The part of the version before stays in the
  keychain as "Lux password safe", because macOS lets no other program remove it. Without its file it opens nothing.
- **Elsewhere** nothing is kept, and Lux asks once per start.
- Whoever has the disk needs your Windows or Mac password instead of the master password, if the disk is not encrypted.
  Guessing that one is much faster. Use BitLocker or FileVault, or the setting.
- The question before passwords are shown is a check in Lux, not a second encryption. Whoever sits at your unlocked PC can
  connect with saved logins, and could get a password by connecting to a server of their own with it.
- "Lock" in the safe removes the kept key, and so does the setting. Changing the master password replaces it.

## Who can get what

| Who has | Gets | Does not get |
| --- | --- | --- |
| The safe file (a backup, a synced folder) | Its size and age, and the chance to guess the master password | Names, user names, servers or passwords, unless the guess is right |
| The host list too | Host names, addresses, and which hosts have an identity in the safe | Which identity that is |
| The disk, not encrypted | The files, and the kept key if they find out your Windows or Mac password | Passwords without either password. With the setting on, nothing without the master password |
| Your unlocked PC, while the safe is **locked** | The files above | Passwords |
| Your unlocked PC, while the safe is **open** or its key is kept | Connections to your hosts, also with a saved password to a server of their own | Passwords on the screen or the clipboard, without the master password |
| A program running as you, without administrator rights | The files. On Windows the kept key too, and with it **every password in the safe**. It can also change the files, record your keys, or put a changed Lux in place of this one | On Windows, Lux's memory: Lux denies other programs the right to read it |
| A program with administrator rights | Everything, once you unlock the safe or its key is kept | |

No password manager can protect you from a PC that is already taken over.

## What Lux does while it runs

- An open safe keeps the key and the names in memory. A password is unsealed when it is needed and wiped
  after. The key's memory is kept out of the page file, and Lux's memory out of Windows' crash reports.
  Hibernation still writes all memory to the disk, so use BitLocker.
- **Earlier versions of edited files** stay in memory until Lux closes, also of files opened as root and when the
  safe locks. Lux never writes them to a file by itself, and they are not in the logs or the exported setup. "Clear"
  in their list wipes them. As with the text in an open editor, Windows may put them into its page file.
- **Files open in an external editor** are copied to this computer, into a folder only your user can read. Lux deletes
  the copy when its tab is closed, and at the next start if it was ended before that. What the other program keeps of a
  file, such as a history or backups, is up to that program. It is started directly, not through a shell, and an
  imported setup can't set it.
- With "Master password at every start", it locks after 15 minutes without use (5 minutes to an hour, in Settings),
  when Windows locks, and when Lux closes. Windows is asked every three seconds. Open terminals stay open. Otherwise
  the safe stays open for connecting, and at the same moments Lux closes the view of the safe, takes a copied
  password out of the clipboard and forgets typed passwords that wait to be saved.
- A password goes only to the server it was given to, by address and port, and only after the server
  has shown the key on record. If the host list is changed to point elsewhere, Lux asks again.
- After you typed a password and the server took it, Lux offers to save it as an identity. Nothing is saved
  without your press, and never a password that was refused. Some servers for Remote Desktop, such as xrdp, never
  say whether a password is right and show their own page to sign in, so there Lux asks once there is a picture, and says to save only if you see your desktop.
  An identity you chose there stays with the server on the same terms. What you type for sudo is never offered. Until you answer, it is in Lux's memory only, and it
  goes when the safe locks, or would lock. "Never for this server" is remembered in `hosts.toml`.
- An identity goes to a server that does not have it yet only when you choose it there. The server keeps it
  once it worked. If what you typed is the login of an identity you have, Lux says so and offers that one.
- If you type another user name than the connection began with, or choose an identity, Lux connects again and
  sends each password you gave for this connection once more, to the server you gave it for.
- A password from the safe is tried once. A wrong one is not repeated, which could lock your account.
- "Reopen with sudo" gives the server's `sudo` the password of the account you signed in with, if the safe is open and
  has it, and asks you otherwise. The password is sent once and never shows in a command line. A saved one that sudo
  refused, or did not answer to, is not sent to that address, port and user again, over any connection, until this
  window sees that password change in the safe, or Lux restarts. The same password in a new entry of the safe, or in a
  second Lux window, is sent once more. "Files follow sudo", below, does this without a press.
- "Forgotten?" does not open a safe. It renames the file to `passwords.safe.old` and starts an empty one. The old
  one still opens with its master password only, so delete it yourself if you don't want it kept.
- A copied password is left out of the clipboard history and removed after 20 seconds.
- Typed text passes through Windows and the interface toolkit. Their fields wipe it, but nobody can promise
  that no copy stays anywhere.
- Typing into several sessions sends keys only to the ticked sessions of the tab in view. One that ends loses
  its tick, also when it connects again. A password typed there goes to all of them, and one that is at a
  command line instead of a password question shows it and may keep it in its history.
- A remote desktop in a tab is shown by Windows' own control for it, in a process of its own for each desktop.
  That process gets the address, the user and the password through a pipe that only it and Lux have, never on its
  command line or in a file. It is given nothing else: not the safe, not the host list. It still runs with your
  rights, so a server that finds a hole in Windows' control could act as you, as with Windows' own Remote Desktop.
  If it crashes or hangs, that tab ends. Windows checks the computer's certificate and asks you when it is in
  doubt: don't go on when it warns about one you don't expect. The password itself is not sent before you answer.
  A proof made from it can be (NTLM), and somebody who poses as the computer could try to guess a weak password
  from that. Lux never shares drives, printers, ports, smart cards, the microphone or your location.
  **The clipboard is shared** while such a desktop is open, unless you switch it off for the host: whoever
  controls that computer can read what you copy, and put something on your clipboard. That includes a password
  you copy from Lux's safe or generate as its master password: it can read it in the 20 seconds it is there, and can keep it. Lux says so when you
  copy one. What one such desktop copies can reach the other open ones.
- Remote Desktop in a window of its own is Windows' own program, and takes a password only from Windows'
  credential store. Lux puts it there when you connect and takes it out when Remote Desktop closes, after 30 seconds at the latest. Windows
  uses it to sign in to that one address, does not show it to programs that ask, and forgets it when you
  sign out. A program that runs as administrator could get at it meanwhile. A password you saved in Windows
  yourself is used as it is, and never replaced. Whether the computer is the right one is checked by
  Remote Desktop, not by Lux: don't go on when it warns about a certificate you don't expect. Whether the clipboard
  is shared follows the setting of that program, not the switch in Lux.
- With keyboard-interactive sign-in, the SSH library frees the password without wiping it.

## On a Mac

The safe's file, its encryption and the rules for passwords are the same as on Windows. Around it:

- **Lux's memory** is kept from other programs by macOS, for programs signed with the hardened runtime, as Lux is. It
  holds while System Integrity Protection is on, as it is on every Mac unless someone turned it off. Lux also refuses
  debuggers and writes no memory to the disk after a crash. On Windows, Lux sets this protection itself.
- **The signature names nobody.** Lux is not registered with Apple, so macOS can't tell you who made it, and Apple has
  not scanned it. That is weaker than for programs from the App Store. Compare the SHA-256 with the release's: that shows a broken
  or swapped download, but doesn't help against somebody who can change the release itself.
- **What Windows' lock does there**, the locked screen or another user taking over does here, as macOS reports it. The
  time without use counts as well. Lux sees a locked screen on a real Mac, but an open safe closing because of it has not been tried yet. Apple
  doesn't document how to ask whether the screen is locked, so a new macOS could break it. The time still
  holds then.
- **The key of an open safe** stays out of the swap file, which macOS encrypts as well. Use FileVault for the rest.
- **A copied password** is marked as secret for clipboard managers, but only those that respect the mark leave it out. It
  is removed after 20 seconds.
- **Updates** work as on Windows, with a signature for each kind of Mac. "Updates" below says how.
- **Installing from a Terminal**: `scripts/install-mac.sh` installs the latest release. It compares the download with
  the checksum from the same release, which shows a broken download but not one by somebody who can change the
  release. It doesn't check Lux's own signature, and macOS doesn't check the app at the first start, because it only
  does so for files that a browser marked as downloaded.

## Taking your setup to another computer

"Backup" in Settings writes one file. What is in it depends on you:

- **Without identities** it is readable text with no password in it, nor which hosts have one in the safe. Anyone
  who has the file can read the names and addresses of your hosts, your saved commands, and what Lux types after
  signing in.
- **With identities** all of it is sealed like the safe, with the same Argon2id and XChaCha20-Poly1305 and a password
  of its own that must be as good as a master password. The file shows its size, not what it has in it. Whoever
  has it can guess at the password for as long as they like, so delete it when you don't need it any more.
- **Never in it**: key files, `known_hosts`, and which shell to start.

Importing one treats the file as if a stranger wrote it:

- Nothing changes before you press Import. Lux shows what is new and what differs, and replaces nothing of
  yours unless you switch that on. It lists the hosts that would type something after signing in, open ports, show
  graphical programs or allow outdated encryption, and hosts of yours that would go another way or lose their
  mark as production. It also lists tags that sound like production but would not count as it.
- An identity you have, but with another password, gets no servers from the file. Otherwise a file could
  name a server of its own to be sent your password. The ones that do come along go only to the address they were
  given to.
- A new host named like the address of a jump host you use is left out unless you switch on "Replace what differs",
  because hosts of yours would go through it. If the way to a VNC desktop changes, its password stays in the safe
  until you choose the identity for it again.
- A key file on a network drive is left out, and so is what no host could have, such as a line end in a command.
- The identities of an opened file stay in Lux's memory until you close the import, also when the safe locks.

## Desktops over VNC

VNC itself protects next to nothing: its password counts only to the eighth character, and what follows is
readable to everyone on the way. So Lux never speaks it over a network by itself.

- **It always goes through SSH**, with the same check of the server's key as a terminal: to the computer itself,
  or to a host you name under "Jump host". Only a desktop on your own PC (`localhost`) is reached without.
  There is no switch to turn this off.
- **After a host you go through**, the last stretch to the desktop is plain VNC inside that network. Anyone
  listening there can see the screen and what you type. To avoid it, connect to the computer itself.
- The server can stay hidden: let it listen on `localhost` only, and close its port in the firewall. Give it a
  password all the same, because other users of that computer can reach it.
- **The password** is sent as an answer to a question, not as it is, but that is the weak part of VNC. Don't use
  one that opens anything else: a hostile server can try passwords on that answer at its leisure, and learn the
  first eight characters. That goes for every identity you pick for a VNC host. The VNC library frees it without
  wiping it. In the safe it is an identity like any other, for that address and port.
- **The clipboard** crosses only when you say so. What is copied in the desktop reaches yours when you press
  Copy, and yours is never sent: Paste types the text, and asks first when it is several lines.
- **A hostile server** can show any picture and any pointer. It can't open anything on your PC, and Lux ends the
  connection when what it sends makes no sense or is too large (more than 3840 x 2160 pixels). Bells, pointers
  and copied text reach the window at most 60 times a second, however many it sends. It can make Lux hold
  up to about 256 MB of data that waits to be read, for each desktop, until you close the tab.
- `vnc-rs` reads what servers send. It is written in Rust and pinned to version 0.6.1, from November 2026. The
  project is on crates.io since 2022. Neither it nor Lux's part has been audited.

## Signing in

- **SSH certificates** are used where they lie beside a key (`-cert.pub`) or in the agent. Certificates of servers
  are not: Lux goes by the key on record.
- **A message from the server during sign-in**, such as a link to a login page, is shown with the server's address
  while Lux waits. Lux can't tell whether it is honest: a hostile server can show the real login page of a company with a
  code of its own, and whoever signs in there lets that server in. So nothing opens by itself. Only plain `http` and
  `https` addresses can be clicked, and Lux shows the whole address and its host again and asks before it opens. Invisible
  characters that hide text or turn it around are taken out. "Detect at every start" and automatic reconnecting end there
  and show no such message. A tab reopened at the start can show it, as it can ask for a password.
- **"Allow outdated encryption"** on a host lets in what OpenSSH has given up (SHA-1 signatures and key exchange, CBC
  ciphers), for old equipment that has nothing else. Someone on the way could break it. It is off, per host, and
  Lux still offers the modern kind first. An import from another program never turns it on. One of a whole Lux setup
  keeps it as it was, and lists the hosts that have it before anything is imported.
- **A changed key** can be replaced from the page that says so. Lux asks first, takes the old one out of
  `known_hosts` (a copy stays in `known_hosts.old`), and shows the new one for you to check before it signs in.
- **"Startup command"** is typed into every new terminal of that host as if by you. It is in `hosts.toml`
  as readable text, so don't put a password there. Someone who can change that file can add a line.
- **"Reconnect automatically"** is off at first. It only tries when a connection breaks, not when you end it.

## What Lux does by itself at the start

- **It asks no host whether it is there**, unless you turn on "Reachability check" in Settings. Then, for those in
  open folders, it opens a connection to the port of each, sends nothing
  and closes it again: at most four hosts at once and eight a second. An answer is good for 15 minutes; after that Lux
  asks again when its window comes to the front. Hosts you add or import are asked at once if their folder is open. A host behind another one is not asked. The server's log shows a
  connection that ended before signing in. In a network that watches for port scans, leave it off.
- **It signs in only to hosts where you chose "Detect at every start"**, once for each start, to run the script that lists
  containers, VMs and the user's tmux, screen and herdr sessions, and signs out again. The key on record is checked as always. If the host or one on the way has a
  password in the safe, Lux sends it without a question once the safe is open. That is right at the start if the key
  is kept on this computer. Otherwise Lux waits until you open the safe.
- **It never asks for anything.** An unknown key, a passphrase or a code ends it, and the host's card in the list says why. An
  agent may still ask you to allow the use of a key.
- **An old password is sent once, not to all your hosts**, because a few wrong tries can lock an account. Hosts with
  the same identity are looked at one after the other. If signing in with it fails, Lux switches this off for that host
  and gives the identity to no other host by itself, until you change its password or start Lux again.
- **No import can switch it on.** An exported setup does not have it, and one that says otherwise is not believed. But
  whoever can change `hosts.toml` can, as with everything in it. They get no password that way, as the safe goes by the
  address and Lux by the key on record.

## What Lux looks at on a connected host

"Detect containers and VMs" is on at first. It runs a fixed script with `/bin/sh` as your user, never with
sudo. It uses the connection that is there. Lux opens one for it only in the cases below. It lists the system, Proxmox guests, containers, and the
user's tmux, screen and herdr sessions. While files are open as root, root is asked for containers too, as below. Lux keeps the answer in `found.toml` as readable text, also names and images.

- **A connection of its own**: after you save a new SSH host in the dialog, or another address, port, user or jump host for one,
  and when you choose "Detect containers and VMs" in a host's menu. Lux then signs in without a terminal, to one host at a time, and signs out
  after the look. Keys, passwords and questions are handled as for a terminal: an unknown key is shown first, and "Cancel" ends it.
  A question waits in a card that takes no keys until you press "Continue", so nothing typed into a terminal gets into it.
  "Detect when a host is added" in Settings turns off the first of the two.
  Hosts that were imported or came into `hosts.toml` in another way are not signed in to for this. "Detect at every start" is described above.
- **Switched off for one host**, with "Detect containers and VMs" in its dialog, the script never runs there, not for root and not from
  a menu, and Lux doesn't sign in for it. What `found.toml` had of that host is removed.
- **When**: after signing in, after Enter or Ctrl+D in a terminal, when the list or the window comes into sight, and when
  a terminal closes. One look at a time runs on a host: for sessions at most every 5 seconds, for everything at
  most every 20, and that only if it has Proxmox, Podman or Docker. After a failure Lux waits a minute, then longer, up to
  16 minutes. What you type is not read for this.
- **After the last tab of a host closes**, the connection can stay open some seconds for a last look, if a session's tab
  ended or something was just started.
- **Containers of root**: the sudo that opens a server's files as root also starts a shell of root beside its `sftp-server`.
  While a list of files is root's, Lux sends it one fixed script at the times above: `podman ps -a`, `docker ps -a` and
  `docker --version`, with a fixed `PATH` and nothing of your environment. No second sudo runs and no password is sent for
  it. Only root can write to that shell. It ends with the files, and so does what it still runs. Nothing else is listed as
  root. With "Detect containers and VMs" off it is only used when you choose that in a menu.
- **Opening one of them** runs `sudo podman exec` or `sudo docker exec` in the new terminal. If sudo wants a password, it asks
  there. Lux sends none and types nothing into that terminal. A server that lies can make up such an entry, and show a question for
  a password that looks like sudo's, as it can in every terminal of that host. The mark "root" shows before you open it.
- **It writes nothing itself**, but `screen -ls` creates screen's own empty socket folder if there is none, asking Docker
  can start its service where that waits for a first question, and Podman keeps its own files up to date. Podman is not
  asked for a user, or for root, who has no storage of it.
- **Names are the server's text** and are cleaned before they show. Attaching uses the number of a tmux or screen session,
  and a herdr name only of letters, digits, `.`, `_` and `-`.

## Logs of sessions

A log has everything the terminal shows, also secrets, as readable text in `Lux logs` in your documents. What you type
where nothing shows, such as a password, is not in it. Logs are off until you turn them on, and Lux never deletes them.

## Untrusted servers

A server you connect to is not trusted, also after its key was checked.

- **Its key** is compared with `~/.ssh/known_hosts` before anything is sent. A changed or revoked key ends the
  connection. Keys that a server only proves with SHA-1 are refused, as OpenSSH does.
- **It can't open anything on your PC.** What comes from a port of the server is refused unless you added a remote
  forward for that port, and graphical programs unless you switched them on for the host (see below). Lux never forwards your agent, also not to jump hosts.
- **What it prints** goes through Ghostty's terminal engine, which is not written in Rust. It is built with its
  safety checks on, so a mistake in it ends Lux and does not corrupt its memory. `scripts/engine.sh` built the
  one in `vendor/` from its sources. Anyone can run it and compare. The names of two folders of Zig's cache end up in
  the file and are others on another computer. With `sed -E 's#(zig-cache/o/)[0-9a-f]{32}#\1#g'` over both files,
  they were the same.
- **The clipboard**: a program in the terminal you are using can put text on it (OSC 52), and Lux says so. It can't
  read it. Look at what you paste. Several lines are asked about first when they would run at once.
- **File names** can't lead a download out of the folder you chose. Characters that turn text around, to make a
  program look like a document, are replaced. Lux doesn't mark downloads as coming from the internet, so
  Windows gives no warning when you open one. Lux itself never opens them.
- **Endless answers** end after a set amount, except for the content of a file you download, which can fill the disk.
- **Replacing a file** first copies it beside itself, as `name.bak` with the same owner and rights, so that no broken
  connection can lose it. The copy is deleted when the new content is there in full. If the save fails or you stop it, the old
  content comes back first. The copy only stays if the connection breaks in between, and then Lux says so
  and deletes it after the next good save from the same tab.
- **Files as root**: a copy gets its owner and rights through the open file, so nobody on the server can point
  it elsewhere. But when you save a file in a folder that another user of that server can write to, they could put
  a link in its place at that moment, and your text would go where it leads. `vim` as root is no different.
  Putting the old content back after a failed save has the same gap, with the copy beside the file. The copy only gets
  the rights of the old file if it was made from that file, and stays private otherwise.
  In the same way, when you delete a folder over SFTP, they could swap a folder in it for a link while it is being
  emptied, and files elsewhere would be deleted. The same goes for a local folder that other users of your computer can
  write to. In a container one command does it, which can't be led astray so.

## Files that follow sudo

"Files follow sudo" is off until you turn it on. While the shell in front is root's, the list of files is root's too,
and it goes back once a look finds that the shell is not root's any more, or several in a row can't tell, as in `tmux`.

- **What counts** is the server's list of processes, which Lux reads over a channel of its own after you press Enter
  or Ctrl+D, when you turn to a terminal, and every few seconds while a list is in sight that is root's because the
  shell was. Text in the terminal, a title, a reported folder or the name of another user's program can't bring it
  about. A script run with sudo doesn't count, also not one that a shell reads, as in `curl … | sudo bash`: a shell in
  which somebody types is one that ignores the signal SIGTTOU, as the server shows. A script that ignores it too would
  count. Root in a container that was entered from the server's shell doesn't count either.
- **What is sent**: `sudo -n` first, which can leave a line in the server's log. If that needs a password, the one in
  the open safe for this address, port and user, as with the shield button. Both happen at most once for each
  connection, and a password that was refused once is not sent again, as above. Lux doesn't unlock the safe for it and
  doesn't ask: without a password, or with a wrong one, the shield is highlighted and the rest is up to you.
- **No password goes out by itself** after `su` without sudo, for a sudo that another user or root started, after
  `sudo bash -i`, which may read from anything, or once anything was typed or pasted into several sessions, until Lux
  has seen root's shell in that terminal end. Only the terminal in use is looked at. Production hosts are treated like
  others.
- **Root stays open in the background** until the connection ends, also after you left the root shell, so that no
  password is needed twice. The password itself is wiped after it was sent. Whoever sits at your unlocked PC could
  open root's files again without it. Turning the setting off closes what is not in use. A list that is root's then
  stays so until you press the shield.
- **A server that lies** about its processes, or a program there that runs as you and puts its own `sudo` in the way, can
  get the password of the account you signed in with, without your press on the shield. It can't get another account's.
  Leave the setting off for servers where that password is worth more than the account. A backup that would turn it on
  says so before it is imported.
- With `targetpw` or `rootpw` in the server's sudoers, sudo wants another account's password, and yours is tried as that.
- What you began keeps its rights: the list doesn't change hands during a copy or while a dialog is open, and a file
  that was opened as root is saved as root.
- The list can stay root's for a few seconds after a shell that ends by itself. `lux name` asks the server whose shell it
  is, and opens nothing as root from yours.
- In Podman and Docker containers whose commands don't run as root, the files open with `exec -u 0` once the shell is
  root's. That takes no password: whoever may use `exec` there can do the same.

## The program file

- Lux takes Windows' libraries only from Windows' own folder, and needs none that Windows doesn't come with. So a
  file that a web page left in your downloads can't get into it.
- `Lux.exe` has **no Windows code signature** yet. SmartScreen warns about it, and Windows can't tell you who made
  it. `update.toml` in each release has its SHA-256.
- **The installer**, `Lux-Setup.exe`, has no Windows signature either, and Lux's own update signature does not
  cover it. `SHA256SUMS` in each release has its checksum, which shows a broken or swapped download from
  elsewhere, but not one by somebody who can change the release. It installs the same `Lux.exe`, per user,
  without administrator rights, into `%LOCALAPPDATA%\Programs\Lux`, which programs running as you can write to,
  like any folder a portable copy would be in.
- **The Linux files are not signed.** GitHub builds them, and `SHA256SUMS` in each release tells a broken download from a
  whole one. It does not help against someone who can change the release. Lux for Linux does not update itself.
  Programs that update AppImages don't check Lux's signature. They trust the release on GitHub, so whoever can
  change that can give you another program.

## `lux name` in a terminal

The server can't open a file in Lux. Only you can, by pressing Enter: Lux then looks at the line on the screen,
and at the program in front, which has to be a shell. Nothing a server prints counts as a command by itself.
What opens is always a file of that same server, seen with the rights the files are open with, or with "Files follow
sudo" on, as root only if the shell is root's too. It is only ever saved when you save it. A server could show a line
that begins with `lux` and wait for your Enter. All it gets is one of its own files on your screen.

A program in a terminal can move the list of files by reporting a folder, as shells do. That shows another folder of
the same server and opens nothing. While the files are open as root, such reports are ignored, and the list follows only
the folder that the server's system gives for the shell.

The files of a local terminal follow the folder that Linux or macOS gives for the program in front, and nothing that is
printed. Windows gives none, so there a program can move the list as above, also with a title or a line that looks like
a prompt, to another folder on your drives. It opens nothing. A folder on another computer (`\\server\share`) is never
looked at because a program names it, as Windows would send your sign-in there. While `ssh` or something like it runs
in the shell, nothing that is shown moves the list. Lux knows these programs by name, so with others a server could
still move it. The question before deleting names the path and says that it is on this computer.

## Graphical programs (X11)

With X11, a server gets to draw on your screen and hear the keys you type into its windows. In most setups that
means all windows, of all servers. Lux narrows it down:

- **It is off** until you switch it on for a host. A server that tries without that is refused, and so is
  every jump host on the way.
- **The server never learns the real password** of the display. It gets a made-up one for this connection. Lux
  compares it, refuses who doesn't have it, and puts one that the display takes in its place.

On Windows:

- **Every connection has an X server of its own.** Programs that share one can read each other's keys and
  windows. So a server can watch its own programs, which it can anyway, but not those of another server.
  It can't see your Windows programs.
- **The clipboard is not shared**, in either direction. Otherwise a server could read what you copy, such as
  passwords. Copy and paste works between programs of the same server.
- **Nothing listens on the network.** The X server takes connections from this PC only, and only with a secret
  from a file that is yours.
- **It is small and current.** It is X.Org's own server, built on GitHub from the published source, whose SHA-256 is in
  `x11/versions`. `x11/lux.patch` is what Lux changes. The original falls back to trusting every program on this
  PC if there is no password; this one never does. OpenGL, video, shared memory, remote login and byte-swapped programs, where many holes were,
  are not in it. X.Org published fixes for 20 holes in October and November 2026, so this part has to
  be kept up to date like the rest.
- **Its windows say whose they are.** Every title begins with the host's name in Lux, such as `[web-01]`. No window
  can stay above all others, none with a frame goes without a button in the taskbar, and none moves the mouse
  pointer while you work in another program. Menus and other windows without a frame show no title.
- **A hole in it is expected.** So it runs with few rights: low integrity, no privileges, no administrator rights even
  if Lux has them, a folder of its own that is new every time, and in a job. It can't change your files or
  settings, control other programs, use the clipboard, or go on after Lux closes. Windows enforces this, not
  the X server.

On Linux it depends on the desktop. Lux asks the desktop's X display whether it has the X SECURITY extension.

With the extension, as Xorg in Ubuntu has it, programs show on the desktop's own display:

- **They are untrusted there.** Lux asks the display for a password of the extension, as `ssh -X` does. With it a
  program can't take pictures of your screen or other windows, hear keys typed into them, or type into them. Lux
  checks that the display really treats it so, for every program. If it can't, nothing opens. Lux never uses the
  display's real password for a server's program.
- **Lux closes gaps of that extension.** By itself it lets such programs read your clipboard, and the titles of all windows.
  Lux filters what they send: they have a clipboard of their own, get properties of their own windows and the
  background only, and can't stop the display for everyone else.
- **Only one connection shows programs at a time.** The extension does not keep the programs of two servers
  apart. So Lux refuses those of a second one until the last program of the first has ended, and then takes the
  password back, which ends all that is left of them. This holds for all windows of Lux, but not for `ssh -X` in a terminal.
- **Local displays only.** Lux ignores a `DISPLAY` that leads over the network. The password that Lux
  gets is in memory only, not in files, logs or command lines.

Without the extension, as on Ubuntu's Wayland desktop, a program could watch all others on that display. So Lux never lets
one on it, and starts an X server instead:

- **Every connection has an X server of its own**, the system's Xwayland. A server's program sees the windows and keys of
  programs from the same connection, and nothing of your other windows, not even where they are. Wayland keeps those apart.
- **The clipboard is not shared**, in either direction, also not while a program's window is in front. The desktop would hand it over
  then, but Lux gives programs another one, which is only theirs.
- **Nothing listens on the network** or in `/tmp`. The X server has one socket, in a folder that only you can open, and takes
  only who shows a random password. That is in a file in the same folder. Other programs that you run can read it.
- **It can do less than usual.** Shared memory, OpenGL, the graphics driver, and recording or making up keys are off.
- **It ends with the connection**, and also when Lux crashes. The folder goes with it.
- **It runs with your rights.** Xwayland, and xwayland-satellite, the part of Lux that makes desktop windows of its
  windows, are processes apart from Lux, but not locked in as on Windows. A hole in them would reach your files. Your system
  updates Xwayland, Lux updates the other.

If neither way works, nothing opens.

What stays possible, so switch X11 on only for servers you would trust with it:

- **A window can look like anything**, also like Lux or a Windows password prompt. A program can leave out the title
  and frame, as menus do, and fill the screen. Don't type a password into a window you didn't expect.
- **A new window can come to the front** and get what you are typing.
- **A program can hold the mouse pointer** in its window while you work in it.
- **On Linux, titles don't say which host a window belongs to.**
- **On the desktop's own X display, a program sees where your windows are**, how large they are, and where the mouse pointer
  is. It can also take the whole keyboard for itself. Then nothing you type arrives elsewhere. A hole in the display's X server
  would reach everything on that display.
- **On Windows, after a hole in the X server**, it could read files that you can read, use the network, and most likely take
  pictures of the screen. The separation of servers from each other would not hold either: it keeps X11
  programs apart, not two X servers that were taken over or attack each other.

On Windows, the X server starts when the first graphical program does, from `%LOCALAPPDATA%\Lux\cache\x11`. Its files are
part of `Lux.exe`, covered by the same signature, and compared with it at every start.

## Links in a terminal

What looks like a link comes from the server, so it can be a trap. Nothing opens without Ctrl and your click. Lux
opens only `http` and `https` addresses in plain letters, and none with a name before the server
(`https://bank.example@other.example`), a known trick. While you hold Ctrl over a link, Lux shows the whole address it
goes to, and a click opens only an address that was shown. If the text says something else than that, Lux shows the address and asks first. It does not judge
whether the page is a good one: that is up to you and your browser.

## Forwarded ports

- A local or dynamic forward is open to your PC only (`127.0.0.1`), never to your network. Nothing opens unless you set
  it up, or import hosts that have such ports: the question before an import names each of them.
- **Every program on your PC can use it, and every other person signed in to that PC.** What they reach sees them
  as coming from the server, so it should still ask for its own password. Web pages in your browser can send
  requests to it too.
- A remote forward opens a port on the server that leads to its one target, on your PC or in your network. **Every
  program and user on the server can use it.** Lux asks the server to listen on `localhost`, but one with
  `GatewayPorts yes` opens it to its network.
- The port closes when the last terminal on that connection closes, or when you close it in the dialog.
- After `exit`, the connection stays signed in, with its forwarded ports, while files opened from that terminal
  are open or being copied, so that they can still be saved. It ends with the last of them.
- A dynamic forward is a proxy to everything the server can reach, on the same terms: only this PC, no password of its own.
- The ports of a saved host are in `hosts.toml`. Someone who can change that file can add one.
- The server can't open a port on your PC, and can't choose where a remote forward leads.

## Updates

Lux updates itself from the releases of its public GitHub repository. Nothing is installed without a click.

- **Looking for a new version** asks api.github.com for the list of releases, once a day. GitHub sees your
  internet address and the name `lux-updater`. Lux sends no sign-in, no number that could tell you apart, and not
  which version you have. Settings has a switch that turns it off.
- **Every version is signed** (Ed25519). Lux has the public half of the key in it. The signature covers the
  version, the size and the SHA-256 of the program. Lux reads the finished file again and installs nothing that
  differs, and nothing that is not newer than itself. So a program that was changed on its way, or put into a
  release by someone without the key, is not installed. What is signed names the system too, so the files for
  one kind of computer are refused by the others.
- **GitHub builds and signs**, without a cache and from pinned sources. The key is there as a secret, and on the
  owner's PC, encrypted by Windows. Only the signing step gets it, which runs none of the libraries Lux is built
  from. But whoever takes over the owner's GitHub account, or can push to the repository, can have a program of
  their own signed. They can also **copy the key**, with a workflow that reads it, and sign with it for good, even
  after they lose access. Only a new key in Lux ends that. Two-factor sign-in and few people with access are what
  protects you there.
- **Changing over**: the old program is renamed and the new one takes its place. Only if the PC fails in the
  instant between the two is there no `Lux.exe`; rename `Lux.exe.<number>.old` back then. The old
  one is deleted once the new one has run for 5 seconds. Hosts, settings and the safe are not touched.
- **Tabs open again after "Restart now"**, from `reopen.toml`, which is deleted before anything in it opens. With "Restore
  tabs at start" on, `open.toml` has the same for every start. They are readable text with the numbers or names
  of hosts, containers, sessions and local shells, and how tabs are split: no passwords, nothing you typed and nothing a
  terminal showed. Lux looks each up in its own lists and leaves out what it doesn't find, so these files can't bring a
  command of their own.
- **On a Mac** the signature covers the whole `.dmg`. Lux copies the app out of it, checks that it is whole, and asks
  it for its version: one that doesn't start on this Mac is not installed. Then `Lux.app` changes places the same
  way, and the old one is `Lux.app.<number>.old` until the new one has run. macOS asks nothing about the new one,
  because it only does so for files that a browser marked as downloaded. So after the first start, Lux's own
  signature is what keeps a foreign version out.
- **If the signing key is lost**, installed versions accept no more updates. A new key goes into the source, and
  that version is downloaded by hand once. If it is **stolen**, do the same at once.

## Limits

- **A forgotten master password can't be recovered.** Write it down and keep it away from the PC.
- Lux makes no backup. Copy `passwords.safe` somewhere yourself; it is as safe as its master password.
- After you change the master password, older copies still open with the old one.
- Someone who can write to your files can put an older copy of the safe back. Lux does not notice.
