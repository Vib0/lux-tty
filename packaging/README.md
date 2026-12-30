# Packages

Nothing here publishes anything by itself. The pages in the README and in `docs/index.html` name the public
repository `Vib0/lux-tty`. If it gets another name:

```sh
grep -rl 'Vib0/lux-tty' README.md docs/index.html .github packaging | xargs sed -i 's#Vib0/lux-tty#owner/name#g'
```

## Files for Scoop, winget and Chocolatey

After a release is out, get its files and run:

```sh
gh release download v0.1.0 --dir release
scripts/packages.sh Vib0/lux-tty release
```

`release/packages` then has one folder for each:

| For | Where it goes | Who checks it |
| --- | --- | --- |
| `scoop` | A public repository of your own, `Vib0/scoop-lux`, in a folder `bucket` | Nobody. It works at once |
| `winget` | A pull request to `microsoft/winget-pkgs`, in `manifests/v/Vib0/Lux/<version>` | Microsoft: a scan, then a person |
| `chocolatey` | `choco pack`, then `choco push` with the key of an account on chocolatey.org | Chocolatey: a scan, then a person |

- The package is called `lux-tty` because `lux` is a video downloader in Scoop's main bucket.
- Scoop and Chocolatey fetch `Lux.exe` from the release, winget the installer `Lux-Setup.exe`
  (`installer/lux.iss`), which releases from 0.1.4 on don't have. All compare the SHA-256.
- **Lux also updates itself.** The installer's entry under installed apps gets the new version then, so winget knows
  it. Chocolatey's folder is closed to people without administrator rights, so there Lux says that it can't update, and `choco upgrade`
  does it.

### Chocolatey, step by step

The workflow "Chocolatey" makes the package of a release that is out, and installs, checks and removes it on a Windows of
GitHub's. Nothing is needed on your PC. Only the owner can do the first three:

1. Make an account on [community.chocolatey.org](https://community.chocolatey.org). Its name shows as the maintainer.
2. Copy the API key from the account's page there.
3. In the repository on GitHub: Settings, Environments, New environment, `chocolatey`. In it, limit the branches to
   `main`, and add the secret `CHOCOLATEY_KEY` with the key.
4. Actions, Chocolatey, Run workflow, with the version, such as `0.1.0`. Leave "Submit" off first, and look at
   the result.
5. Run it again with "Submit" on.
6. Chocolatey checks it by program and then by a person, and writes to the account's address. A question left without an
   answer for about five weeks ends it.
7. Once it is accepted, add `choco install lux-tty` to the README and `docs/index.html`.

Each later version needs steps 4 and 5 again.

The README and the website name only what works. Once winget or Chocolatey has accepted Lux, add its line there:
`winget install Vib0.Lux`, `choco install lux-tty`.

## A Windows code signature

There is none yet, so SmartScreen warns about `Lux-Setup.exe` and `Lux.exe`. The plan is
[SignPath Foundation](https://signpath.org/terms), free for open source, once a version is out. Before applying:

- Two-factor sign-in for everyone who can write to the repository.
- A section "Code signing policy" on the README and the website, with who writes, who reviews and who approves a
  signature, and what Lux sends to whom. The sentence that credits SignPath comes in once they have accepted Lux.

Then, in `release.yml`, `Lux.exe` is signed first. The checksum and signature for updates (`update.toml`, `update.sig`) and
the installer are made from the signed file, and the installer is signed last. In any other order updates break.

They look at a program's reputation once, at the start, so a new project may have to wait. Every signed file has to name the
product and the same version, `Lux-Setup.exe` too. Read the terms again before applying.

## Linux

Every release builds the packages by itself (`linux-package` in `.github/workflows/release.yml`) and attaches them, with
`SHA256SUMS`. By hand:

```sh
cargo build --release --locked -p tty-app
scripts/linux-package.sh target/release/tty-app release
```

It makes a `.deb`, a `.tar.gz` and an AppImage, and needs `squashfs-tools` and `zsync`. Build on the oldest system that should run it: glibc is the limit.
Remote Desktop works on Windows only. Updates inside Lux work on Windows and macOS.

## macOS

A release has a `.dmg` for each kind of Mac. The one for Apple silicon is there from the start, the one for Intel can come
later (`.github/workflows/release.yml`, `mac-build.yml` and `mac-intel.yml`). `packaging/mac` has what goes into `Lux.app`.
`packaging/mac/disk` has the look of the window that the `.dmg` opens; `make.py` there makes it anew after a change.
`scripts/install-mac.sh` installs the latest release from a Terminal. macOS doesn't stop what `curl` fetched, only what a
browser did.

Without an Apple developer account (99 dollars a year) the program can't be notarized, so macOS stops it at the first
start. CONTRIBUTING.md says what to do once there is one.
