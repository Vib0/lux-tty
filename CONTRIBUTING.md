# Working on Lux

Bugs and ideas are welcome as issues. Please ask in one before you write something large. A hole in the security
goes the way `SECURITY.md` describes, not into an issue.

What matters here: small, readable code, few and well known dependencies, a quiet interface, and nothing that
could leak what someone signs in with. A change comes with a test, and `cargo clippy` and `cargo fmt` have
nothing to say about it.

The app's name is in `crates/core/src/name.rs` and in the documents, nowhere else.

## Decisions

| Topic | Decision | Why |
| --- | --- | --- |
| UI | Rune, pinned to `080b6271`, with only the features used | Has a terminal grid, native windows, and renders pictures without a display. Its full set adds a web view, media players and developer tools |
| Fallback UI | GPUI | Rune is pre-release and takes no outside pull requests. Everything that is not UI stays out of `crates/app` |
| Terminal | libghostty-vt 1.1.0, own wrapper, built by `scripts/engine.sh` | Stable C ABI |
| SSH, SFTP | `russh` 0.67 and `russh-sftp` 4 | One sign-in for shell and files. Windows OpenSSH can't share a connection |
| RDP | Windows' own control (`mstscax.dll`) in a tab, in a process of its own. `mstsc` as a choice for each host | Windows keeps it up to date, and it knows every way to sign in. What a server sends is read outside of Lux, so a crash there ends one tab |
| VNC | `vnc-rs`, pinned to 0.6.1, in a tab. Only through SSH, except on this PC | Plain VNC can be read by anyone on the way. The library is on crates.io since 2022, runs over any stream and checks sizes. Its Tight encoding is not used, as it gives JPEG pictures to decode |
| Secrets | A password safe in one encrypted file: Argon2id and XChaCha20-Poly1305 from RustCrypto, own plain format | KeePass's format would be nicer to share, but the Rust library calls writing it experimental. DPAPI alone opens to every program of the user, and ties the file to one PC. `SECURITY.md` has the rest |
| X11 on Windows | X.Org's XWin, own small build for Cygwin, inside `Lux.exe` | VcXsrv had its last release in March 2025 and lacks the security fixes since. X410 costs money. yserver (Rust) is months old and lets programs watch each other. Cygwin's own package was a security release behind in December 2026 |
| X11 on Linux | The desktop's own display if it has the SECURITY extension. Else the system's Xwayland, one for each connection, with xwayland-satellite as a library, pinned to a commit | Windows like any other on both. GNOME's Xwayland lacks the extension. Xwayland alone shows all in one window, without a window manager |

## Where to change what

Paths are under `crates/`.

| To change | Open |
| --- | --- |
| A setting | `core/src/settings.rs` (the value), `app/src/settings.rs` (its line in the dialog) |
| A field of a host | `core/src/hosts.rs` (the value), `app/src/hostform.rs` (the dialog) |
| A yes or no question, such as before deleting | `app/src/confirms.rs` |
| The dialog for a name or the sudo password | `app/src/prompts.rs` |
| What a connection asks: new server key, password | `app/src/signin.rs`, `app/src/offer.rs` (the password dialog) |
| How signing in works | `ssh/src/auth.rs`, `app/src/identity.rs` (the choice for a host) |
| A command and its name | `app/src/actions.rs` |
| A hotkey | `app/src/hotkeys.rs` |
| A right-click menu | `app/src/menus.rs` |
| The host list | `app/src/sidebar.rs` |
| The file browser | `app/src/files.rs`, `app/src/here.rs` (local terminals), `ssh/src/files.rs` (what the server is asked) |
| The editor | `app/src/editor.rs`, `app/src/vim.rs`, `app/src/nano.rs`, `app/src/outside.rs` (files open in another program) |
| A terminal pane: header, keys, mouse | `app/src/pane.rs`, `app/src/term.rs` |
| Colours, type and sizes | `app/src/look.rs`; built-in themes in `core/src/theme.rs` |
| Importing hosts | `core/src/import/`, `app/src/imports.rs` |
| A translation | `lang/src/zh.toml` |
| An example picture | `app/src/demo.rs` |

## The crates

- `ghostty`: safe wrapper around the engine. Its `unsafe` lives here.
- `core`: `written.rs` reads `hosts.toml` and leaves out only the host with a wrong value, which stays in the file; `tags.rs` has the tags hosts can have; what runs on a host (`found.rs`: the script it is asked with, and reading the answer), what a machine says about its load and disks (`usage.rs`), which tabs were open (`open.rs`), hosts in folders, jump host routes, settings, search, atomic saves, imports (`import/`: `any` tells the formats apart, one file for each family), the whole setup as one text (`setup.rs`: what it has, how it compares, what is not taken over).
- `lang`: the languages of the interface: `t`, `tf!` for texts with values, and the Chinese table `zh.toml`.
- `session`: a terminal on its own thread with a local or remote program. `folder.rs` (with `unsafe` for macOS) asks the system for the folder a local shell is in. `admin.rs` (with `unsafe`) opens a shell
  as administrator through UAC, in a window of its own and never in a tab: a tab would need a helper that other
  programs could drive, which is also Microsoft's warning about `sudo` in its inline mode. The window takes a screen
  when it is ready for one, so a flood of output can't pile up.
- `safe`: the password safe. `guard.rs` has `unsafe` for memory and the session, `lend.rs` for Windows' credential
  store, where Remote Desktop gets a password from. `parcel.rs` has the encrypted file for another computer.
- `ssh`: host key check, signing in, jump hosts, shells and files over one connection. `way.rs` has the three
  ways to files: SFTP (also the server's own `sftp-server` under sudo), shell commands for containers, and
  `disk.rs` for the files of this computer, those of WSL included.
  `sftp.rs` speaks SFTP over russh-sftp's raw session, with many questions on their way at once: a folder takes
  2 or 3 trips to the server instead of one for every 100 names.
  `root.rs` has root's files, and the look for root's containers beside them.
  `talk.rs` keeps a shell open there, so that not every folder or small file starts one. `place.rs` finds the folder of a
  terminal from outside. `forward.rs` has the forwarded ports. russh never closes a channel whose opening was given
  up, so that runs as a task of its own. `room.rs` has what tabs share, as OpenSSH lets only 10 sessions run over a
  connection, and what ends when one more is needed.
- `vnc`: a desktop over a stream that is already safe: picture, keys, mouse, pace. `tests/fake.rs` has servers
  that lie, `tests/real.rs` needs `Xtigervnc`, `xterm`, `xsetroot` and `xrandr` and is skipped without the first.
- `rdp`: remote desktops. `lib.rs` says how the two processes share the work. `link.rs` is Lux's side, `window.rs` and
  `control.rs` (both with `unsafe`) the other one, `wire.rs` what they tell each other. `tests/windows.rs` tries
  Windows' control without a server. After an update without a restart, the old Lux starts the new file as the other
  process, so a change in `wire.rs` breaks desktops until Lux is restarted.
- `x11`: where graphical programs show. On Linux, `private.rs` starts an X server for a connection: Lux starts itself again, as for RDP, and that process is the server's window manager. `tests/wayland.rs` needs `Xwayland` and `weston` and is skipped without. On a display that can keep programs apart, `desktop.rs` asks the desktop's display for a password whose programs are not trusted, `sieve.rs` closes what that leaves open, `talk.rs` has the few requests Lux makes itself, and `address.rs` reads `DISPLAY` and `.Xauthority`. On Windows it is the X server that comes with Lux: `bundle.rs` unpacks it, `place.rs` makes a folder for each
  server, `start.rs` (with `unsafe`) starts it with few rights, `socket.rs` speaks to Cygwin's kind of Unix socket. One server for each connection there. The gate that checks what a
  host's programs show is `x11.rs` in `ssh`.
- `cursor`: takes the place of the crate `xcb-util-cursor` for xwayland-satellite, so that Lux needs no `libxcb-cursor`.
- `update`: finding a newer release on GitHub, checking its signature, changing over. `keep.rs` has
  `unsafe` for Windows' data protection. Tested against a stand-in; `cargo test -p tty-update -- --ignored
  github` asks the real GitHub.
- `release`: the tool that makes `update.toml`, and signs on the owner's PC if GitHub can't. Not part of the app.
- `app`: the window. `state.rs` has the state and what happens, `view.rs`, `sidebar.rs` (with `picks.rs`: what is selected, and `shells.rs`: local shells), `pane.rs`,
  `files.rs`, `editor.rs`, `guests.rs`, `below.rs` (what runs on a host, below its files), `pace.rs` (when a host is asked again), `usage.rs`, `checks.rs` (which hosts answer, and looking at the chosen ones at the start), `safe.rs`, `identity.rs` (how a host signs in), `offer.rs` (who signs in to a host without an identity, and the offer to save what worked), `place.rs` (files that follow the terminal, and `lux name`), `here.rs` (the files of local terminals, and what a shell on Windows shows of its folder), `root.rs` (files that follow the shell to root and back), `vim.rs` and `nano.rs` (their keys, tested without a window), `arrange.rs` (dragging tabs and panes; only layouts change, never the panes), `attached.rs` (the open files of a server, in a line under the tabs; which server a tab with files belongs to is worked out from where the file came from, never stored), `together.rs` (typing into several sessions, "Broadcast"), `find.rs` (searching a terminal), `replace.rs` (searching the editor, and replacing), `versions.rs` (what saves in the editor replaced, only in memory), `links.rs` (what counts as a link, and what a click may open), `ports.rs` (forwarded ports), `tags.rs` (the dialog for tags), `setup.rs` (exporting and importing the whole setup), `sessions.rs` (reopening tabs, connecting again, logs, replacing a changed key), `desktop.rs` (VNC), `rdp.rs` (Remote Desktop), `mark.rs` (the logo, and how it comes in at the start; `assets/icon.svg` has the same shape), `dialogs.rs` (which dialogs there are and what they share; `settings.rs`, `hostform.rs`, `signin.rs`, `confirms.rs`, `prompts.rs` and `imports.rs` have the dialogs and what they do), `menus.rs`, `palette.rs` and `themes.rs` show it. `look.rs` mixes the window's colours from a theme. `background.rs` prepares the background image, and `most_image` in `look.rs` keeps text readable on it. All systems have the same shapes (tabs, choices and the switch between hosts and files in capsules, folders and buttons as pills; the kit's part is set in `look.rs`, `kit`). Behind them a Mac has a blur of the app's own, Windows has its Acrylic while the window is in front, and Linux nothing. `peek.rs` is the card with more about a host beside the list. `demo.rs` has example pictures.

## Checking a change

```sh
cargo test
TTY_TEST_USER=name TTY_TEST_PASSWORD=pass cargo test -p tty-ssh   # also signs in to a real sshd
cargo clippy --workspace --all-targets
cargo run -p tty-app --features demo -- --scene work --snap work.png --size 1180x760 --scale 1.5
```

The password tests need a local account with that name and password, and run as root. With
`TTY_TEST_SUDO=1` they also open files with sudo, which that account must be allowed to use. With `TTY_TEST_SUDO=free`
it must need no password for that. `TTY_TEST_ROOT_CONTAINER` names a running container that only root sees. `cargo test -p tty-app --features demo` has more of these.

`cargo test -p tty-ssh -- --ignored how_long --nocapture` prints how long files take over a slow line. Without
a delay every way is fast, so measure with it before and after a change. `sleep 0.6` stands in for `pct exec`.

`fuzz/README.md` has how to feed broken input to the terminal and the imports. After a change to
`scripts/engine.sh`, `scripts/engine-same.sh` compares what it built with what was there.

## Translations

The English text in the code is the key: write `t("Close tab")`, or `tf!("Delete {name}?", name)` with a value. To
add or correct the Chinese one, change its line in `crates/lang/src/zh.toml`. A text without a line shows in English;
`cargo test -p tty-lang -- --nocapture` lists those, and fails for lines that no longer fit the code.

## Building on Windows

`cargo build --release` works as it is with Rust's usual Windows toolchain (`x86_64-pc-windows-msvc`) and the
"Desktop development with C++" build tools of Visual Studio 2022. The program is `target/release/tty-app.exe`.
The first build takes 5 minutes on 8 cores.

- `.cargo/config.toml` links with `rust-lld`, which comes with Rust. Microsoft's `link.exe` stops at
  `compiler_rt.obj` in the vendored libghostty-vt with LNK1143.
- `rust-toolchain.toml` makes rustup fetch that exact version. `RUSTUP_TOOLCHAIN=stable` builds with the
  installed one instead.
- Before starting a test build, set `TTY_CONFIG_DIR` to an empty folder. Without it the program opens the
  real hosts, settings and password safe.
- Example pictures (`--snap`) need a debug build. A release build ignores the flag and opens a window.
- The tests in `session/tests/session.rs` and `ssh/tests/server.rs` need Unix and are skipped.
  `session/tests/windows.rs` tries a real console program.

## Building on a Mac

`scripts/mac-build.sh` does all of it on a Mac with Apple's command line tools: builds, packs `Lux.app` and a `.dmg`, starts
it, runs the tests and draws pictures. All it makes is in `target`.

- What differs in the keyboard is in `crates/app/src/keys.rs`, the menu bar in `mac.rs`, the safe's part in `guard.rs`.
  Rune's `mods.cmd` is Cmd on a Mac and Ctrl elsewhere; `keys::main` asks for it.
- From Linux, `cargo clippy --target aarch64-apple-darwin` checks everything, with Zig as the C compiler
  (`CC_aarch64_apple_darwin` a script that calls `zig cc -target aarch64-macos` without the `--target`, `-arch` and
  `-mmacosx-version-min` that it gets). It can't link: that takes Apple's SDK.
- "Mac" (`.github/workflows/mac.yml`), started by hand without a tag, builds and tries both kinds of Mac and publishes
  nothing. "Building on GitHub" says how a release does it.
- With an Apple Developer Program membership: put the certificate's name in `MAC_IDENTITY` for `scripts/mac-package.sh`,
  then `xcrun notarytool submit` and `xcrun stapler staple` the `.dmg`, before its size and SHA-256 go into the `.toml`.
- Not there yet: Remote Desktop, X11 (XQuartz could do it). The see-through window is
  `mac_backdrop` in `themes.rs`.

## Building on GitHub

- `.github/workflows/check.yml` runs the tests on Windows and Linux for every push to `main` or `check/…`, and
  Clippy on Windows, and `cargo deny`: known holes in dependencies, and licences (`deny.toml`).
  Text files alone don't start it, and a newer push stops the older run.
- `.github/workflows/release.yml` needs a commit that `check.yml` has passed, tests it on Linux with a real
  SSH server, and builds all systems at the same time, without a cache. Once Windows, Linux and Apple silicon are
  ready, it signs, makes a draft with all files, compares them with what was built, and publishes it as the latest.
  `scripts/publish.sh` does that. Before that nothing is public.
- Intel Macs hold nothing back. Their `.dmg`, `.toml` and `.sig` are added to the release when they are ready. `SHA256SUMS`
  is not changed after that, so the SHA-256 for Intel is only in `Lux-mac-intel.toml`.
- GitHub cancels a job that got no Mac within 15 minutes. `mac-build.yml` tries up to four times, about an hour. Without
  Apple silicon after that, the job `sign` fails and nothing is public. "Re-run failed jobs" on the run's page tries again and
  goes on from there. The built files are kept for 7 days; after that, "Re-run all jobs".
- If Intel needs a fix after the release is out, start "Mac" by hand on the branch `release`, with the tag. It builds what
  that branch holds, which must have the tag's version. Files that a release has already are not replaced.
- Only one run at a time may write to releases, so the next release waits until the run before has ended, Intel included.
- All use only GitHub's own actions, pinned to a commit. Only the jobs `publish` may write to the repository, and they run
  nothing that was built. The signing key is the secret `UPDATE_KEY`, which only the jobs `sign` get, in `release.yml` and
  for Intel Macs in `mac-intel.yml`.

## The installer

`installer/lux.iss` (Inno Setup 6) makes `Lux-Setup.exe` from the `Lux.exe` of the release, and
`scripts/installer.ps1` builds it and installs and removes it once. It installs per user, so updates inside Lux
work as for the portable file, and `crates/update/src/installed.rs` keeps the version in Windows' list of
installed apps. Its `AppId` never changes. It refuses to install or remove while the installed Lux runs, as
closing it would end sessions. Under Wine it can be built and tried too: Inno Setup needs `wine32` there.

## Making a release

1. Raise `version` in `Cargo.toml` and push to `main`.
2. When its check has passed: `git push origin main:release`. The rest happens by itself.
   If the run fails, its page says why, and "Re-run failed jobs" is safe at any point.

By hand, if GitHub can't: `tty-release prepare <program> <folder>` and `tty-release sign <folder>` on the owner's
PC, which has the key too (`%LOCALAPPDATA%\Lux release\update.key`), in a normal terminal: an app from the Store
has its own copy of that folder, and so has everything it starts. Then make a release with the tag `v` and the
version, from `Lux.exe`, `update.toml` and `update.sig`. For the installer too, run `scripts/installer.ps1` on the
folder first (it installs and removes it, so not on a PC that has Lux installed).

`tty-release backup <file>` copies the key to a file with a password the owner types, and `tty-release restore
<file>` brings it back on another PC. The key is never shown and never replaced. `SECURITY.md` says what happens
without it.

## Pitfalls

- Rune leaves things out quietly: without `native-file-dialog` every file dialog only gives an error.
- A Rune button takes Enter only with `press_on_return`. A wheel event says how far the content moves.
- A tokio timer has to be made inside the runtime (`Link::run` with an `async` block).
- The engine gives everything that is not plain text as pinned cells, box characters too.
- The display's scale is not known until the first layout, so rows drawn before it are drawn again.
- On Windows, AltGr arrives as Ctrl+Alt. Send the typed character without modifiers.
- Building libghostty-vt from a Git checkout fetches packages from places that some networks block.
  `scripts/engine.sh` gets them from GitHub instead, and checks them against Ghostty's own hashes.
- The program is linked with Microsoft's C runtime inside, and `scripts/check-program.ps1` looks that it stays so.
- Under Wine: `env -i HOME=$HOME PATH=$PATH DISPLAY=:9 /usr/lib/wine/wine64 app.exe`, and set
  `HKCU\Software\Wine\X11 Driver`, `Decorated=N`, or the top of the window is cut off. Local
  shells end at once there (portable-pty and Wine's ConPTY don't get along), so test them on Windows.
  A busy core while idle is Wine too: its queue keeps reporting a repaint for the toolkit's hidden
  helper window. A 20-line Win32 program does the same.
- The interface font has to be in the program. Asking the system for a missing one crashed under Wine.
- Windows draws the blur (Acrylic) only while the window is in front. Behind other windows it paints gray, so
  `Look.pane` and `Look.bg` are solid then.
- Font hinting squeezes Inter at small sizes and `partial-damage` flashed old frames; both are off.

- `on_window_focus` works only on the outermost element, so around `rune_kit::root` and not inside it.
- Two windows share `hosts.toml` and `settings.toml`. Read and write them through `Shared` in `store.rs`, which
  refuses to write over what someone else wrote. A window reads them again when it comes to the front.
- A terminal outlives its program: connecting again calls `Session::again`, so the old output stays.
- Whether a host is production depends on its tag, which the list describes: ask `Library::is_prod`, or
  `Window::is_prod` for a pane, and never compare the tag's name.
- A copy or delete of a folder goes on past what fails. What was left out comes as `Error::Partly`.
- QEMU's VNC loses keys when more than about 340 come at once, also the one that lets go of Shift. So pasted
  text is typed at 80 keys a second there. `CopyText` of `vnc-rs` sends UTF-8 where VNC wants Latin-1.
- `vnc-rs` does not tell when a picture is complete. Lux asks for the next one 16 ms after the last question if
  something came, and after a second if nothing did.

Much of the code was written with an AI assistant.
