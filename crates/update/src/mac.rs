//! On a Mac the download is the same disk image that people open by hand, with `Lux.app` in it.
//!
//! Lux fetched it itself, so macOS puts no mark for downloads from the internet on it, and does not ask
//! again as it did after the first download. That it is genuine, the owner's signature has shown before.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tty_lang::{t, tf};

use crate::install::{APP, DISK, beside, folder};
use crate::{Error, Update};

/// The first start of a program takes longer, because macOS looks at it.
const LONGEST_START: Duration = Duration::from_secs(60);

/// Copies the app out of `image` to a place beside `program`, and sees that it runs on this Mac. The image
/// is gone afterwards.
pub fn unpack(update: &Update, image: &Path, program: &Path) -> Result<PathBuf, Error> {
    let app = beside(program, APP);
    let unpacked = copy(image, program, &app).and_then(|()| fits(update, &app));
    let _ = fs::remove_file(image);
    if unpacked.is_err() {
        let _ = fs::remove_dir_all(&app);
    }
    unpacked.map(|()| app)
}

fn copy(image: &Path, program: &Path, app: &Path) -> Result<(), Error> {
    let disk = beside(program, DISK);
    fs::create_dir(&disk).map_err(|e| folder(program, e))?;
    let mut attach = hdiutil(&["attach", "-nobrowse", "-readonly", "-noautoopen"]);
    let copied = run(attach.arg("-mountpoint").arg(&disk).arg(image)).and_then(|()| {
        let copied = run(Command::new("/usr/bin/ditto")
            .arg(disk.join("Lux.app"))
            .arg(app));
        // Whatever still looks at it may do so elsewhere.
        let _ = run(hdiutil(&["detach", "-force"]).arg(&disk));
        copied
    });
    // Only the empty folder. If the image is still open there, `tidy` takes it another day.
    let _ = fs::remove_dir(&disk);
    Ok(copied?)
}

fn hdiutil(words: &[&str]) -> Command {
    let mut command = Command::new("/usr/bin/hdiutil");
    command.args(words);
    command
}

/// Before the old one makes room: the app is whole, and starts here as the version it should be.
fn fits(update: &Update, app: &Path) -> Result<(), Error> {
    run(Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(app))
    .map_err(|e| Error::Unfit(e.to_string()))?;
    let mut lux = Command::new(app.join("Contents/MacOS/Lux"))
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::Unfit(e.to_string()))?;
    let start = Instant::now();
    while lux.try_wait()?.is_none() {
        if start.elapsed() > LONGEST_START {
            let _ = lux.kill();
            let _ = lux.wait();
            return Err(Error::Unfit(t("It does not start").into()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let said = lux.wait_with_output()?;
    match String::from_utf8_lossy(&said.stdout).trim() == update.version.to_string() {
        true => Ok(()),
        false => Err(Error::Unfit(tf!(
            "It ended with {status}",
            status = said.status
        ))),
    }
}

/// As if opened in Finder. Started directly, macOS would take the new one for a part of this one, which is
/// about to end, and ask for its permissions in the wrong name.
pub fn start(app: &Path) -> std::io::Result<()> {
    let mut open = Command::new("/usr/bin/open");
    open.arg("-n").arg(app);
    // `open` passes nothing on by itself.
    if let Some(folder) = std::env::var_os("TTY_CONFIG_DIR") {
        let mut variable = std::ffi::OsString::from("TTY_CONFIG_DIR=");
        variable.push(folder);
        open.arg("--env").arg(variable);
    }
    run(&mut open)
}

fn run(command: &mut Command) -> std::io::Result<()> {
    let done = command.stdin(Stdio::null()).output()?;
    match done.status.success() {
        true => Ok(()),
        false => {
            let why = String::from_utf8_lossy(&done.stderr).trim().to_owned();
            Err(std::io::Error::other(why))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use semver::Version;

    use super::*;
    use crate::release::digest;
    use crate::{install, tidy};

    /// An app that only knows its version, for which a script will do.
    fn app(at: &Path, says: &str) {
        let program = at.join("Contents/MacOS/Lux");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::write(&program, format!("#!/bin/sh\necho {says}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let info = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
            <key>CFBundleIdentifier</key><string>io.github.vib0.lux.test</string>\
            <key>CFBundleExecutable</key><string>Lux</string></dict></plist>";
        fs::write(at.join("Contents/Info.plist"), info).unwrap();
        let mut sign = Command::new("/usr/bin/codesign");
        run(sign.args(["--force", "--sign", "-"]).arg(at)).unwrap();
    }

    /// Installs an image with an app in it that says it is `says`, over one that says 1.0.0.
    fn update(dir: &Path, says: &str, spoil: impl FnOnce(&Path)) -> (PathBuf, Result<(), Error>) {
        let program = dir.join("Lux.app");
        app(&program, "1.0.0");
        let source = dir.join("source");
        app(&source.join("Lux.app"), says);
        spoil(&source.join("Lux.app"));
        let image = dir.join("made.dmg");
        let mut create = Command::new("/usr/bin/hdiutil");
        create.args(["create", "-fs", "HFS+", "-volname", "Lux", "-srcfolder"]);
        run(create.arg(&source).arg(&image)).unwrap();
        let new = crate::install::fresh(&program);
        fs::rename(&image, &new).unwrap();
        let (size, sha256) = digest(&new).unwrap();
        let update = Update {
            version: Version::new(2, 0, 0),
            size,
            sha256,
            asset: 0,
        };
        let result = install(&update, &new, &program);
        (program, result)
    }

    fn says(program: &Path) -> String {
        fs::read_to_string(program.join("Contents/MacOS/Lux")).unwrap()
    }

    /// `Lux.app` and `source`, and nothing that an update makes on its way.
    fn left(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn the_app_in_the_image_takes_the_old_ones_place() {
        let dir = tempfile::tempdir().unwrap();
        let (program, result) = update(dir.path(), "2.0.0", |_| {});
        result.unwrap();
        assert!(says(&program).contains("2.0.0"));
        assert_eq!(left(dir.path()), 3);
        tidy(&program);
        assert_eq!(left(dir.path()), 2);
    }

    #[test]
    fn an_app_that_does_not_run_here_is_not_installed() {
        let refused = |says_so: &str, spoil: fn(&Path)| {
            let dir = tempfile::tempdir().unwrap();
            let (program, result) = update(dir.path(), says_so, spoil);
            assert!(matches!(result, Err(Error::Unfit(_))), "{result:?}");
            assert!(says(&program).contains("1.0.0"));
            assert_eq!(left(dir.path()), 2);
        };
        refused("1.5.0", |_| {});
        refused("2.0.0", |app| {
            fs::write(app.join("Contents/MacOS/Lux"), "#!/bin/sh\necho 2.0.0 \n").unwrap();
        });
    }
}
