//! Putting the new program in the place of the running one.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(target_os = "macos")]
use crate::mac;
use crate::release::digest;
use crate::{Error, Update};

const NEW: &str = "new";
const OLD: &str = "old";
/// On a Mac: where the download is opened, and the app out of it.
#[cfg(target_os = "macos")]
pub const DISK: &str = "disk";
#[cfg(target_os = "macos")]
pub const APP: &str = "app";
/// A download that is still going on is younger.
const LEFT_OVER: Duration = Duration::from_secs(24 * 60 * 60);

/// What an update replaces, for the program that runs: `Lux.exe`, or the whole `Lux.app`. Nothing
/// for a program on a Mac that is in no app, as after `cargo run`.
pub fn installed(running: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return Some(running.to_owned());
    }
    let inside = running.parent()?.ends_with("Contents/MacOS");
    let app = running.ancestors().nth(3)?;
    (inside && app.extension()? == "app").then(|| app.to_owned())
}

/// Starts the installed program anew, beside this one.
pub fn start(program: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    return mac::start(program);
    #[cfg(not(target_os = "macos"))]
    std::process::Command::new(program).spawn().map(|_| ())
}

/// A file beside the program, of this process only: `Lux.exe.1234.new`.
pub fn beside(program: &Path, kind: &str) -> PathBuf {
    let mut name = program.as_os_str().to_owned();
    name.push(format!(".{}.{kind}", std::process::id()));
    PathBuf::from(name)
}

pub fn fresh(program: &Path) -> PathBuf {
    beside(program, NEW)
}

/// Replaces `program` with a downloaded one. Windows lets a running program be renamed, not
/// written over, so the old one steps aside and stays until the next start.
pub fn install(update: &Update, new: &Path, program: &Path) -> Result<(), Error> {
    // Looked at again on the disk: this is what will run.
    let (size, sha256) = digest(new)?;
    if size != update.size || sha256 != update.sha256 {
        let _ = fs::remove_file(new);
        return Err(Error::NotGenuine);
    }
    #[cfg(target_os = "macos")]
    return mac::unpack(update, new, program).and_then(|app| {
        swap(&app, program).inspect_err(|_| {
            let _ = fs::remove_dir_all(&app);
        })
    });
    #[cfg(not(target_os = "macos"))]
    swap(new, program)
}

/// Both are files, or both are folders.
fn swap(new: &Path, program: &Path) -> Result<(), Error> {
    swap_by(patient_rename, new, program)
}

fn swap_by(
    rename: impl Fn(&Path, &Path) -> io::Result<()>,
    new: &Path,
    program: &Path,
) -> Result<(), Error> {
    let old = beside(program, OLD);
    // After an update that failed halfway, the old one has stepped aside already.
    let aside = !program.exists() && old.exists();
    if !aside {
        rename(program, &old).map_err(|e| folder(program, e))?;
    }
    if let Err(e) = rename(new, program) {
        // Never leave the user without a program.
        return Err(match rename(&old, program) {
            Ok(()) => e.into(),
            Err(_) => Error::Stranded {
                old,
                program: program.to_owned(),
            },
        });
    }
    Ok(())
}

/// Virus scanners open a new file for a moment, and Windows does not rename it meanwhile.
fn patient_rename(from: &Path, to: &Path) -> io::Result<()> {
    const TRIES: u32 = 10;
    let mut wait = Duration::from_millis(20);
    for _ in 1..TRIES {
        match fs::rename(from, to) {
            Err(e) if is_in_use(&e) => std::thread::sleep(wait),
            result => return result,
        }
        wait = (wait * 2).min(Duration::from_millis(500));
    }
    fs::rename(from, to)
}

fn is_in_use(e: &io::Error) -> bool {
    // Access denied, sharing violation, lock violation.
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

pub fn folder(program: &Path, e: std::io::Error) -> Error {
    // What macOS answers when it, and not the rights of the folder, forbids it.
    const EPERM: i32 = 1;
    if cfg!(target_os = "macos") {
        let moved = program
            .components()
            .any(|c| c.as_os_str() == "AppTranslocation");
        if moved || e.kind() == ErrorKind::ReadOnlyFilesystem {
            return Error::Unmoved;
        }
        if e.raw_os_error() == Some(EPERM) {
            return Error::Blocked;
        }
    }
    match (e.kind(), program.parent()) {
        (ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem, Some(dir)) => {
            Error::Folder(dir.to_owned())
        }
        _ => Error::Io(e),
    }
}

/// Removes what earlier updates left beside the program. What is still in use stays.
pub fn tidy(program: &Path) {
    let (Some(dir), Some(name)) = (program.parent(), program.file_name()) else {
        return;
    };
    let Some(name) = name.to_str() else { return };
    // Then the old one is all there is.
    if !program.exists() {
        return;
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = entry.file_name();
        let kind = file
            .to_str()
            .and_then(|f| f.strip_prefix(name)?.strip_prefix('.')?.split_once('.'))
            .filter(|(process, _)| process.parse::<u32>().is_ok())
            .map(|(_, kind)| kind);
        let age = || entry.metadata().ok()?.modified().ok()?.elapsed().ok();
        let old_enough = || age().is_some_and(|a| a > LEFT_OVER);
        let done = match kind {
            Some(OLD) => true,
            Some(NEW) => old_enough(),
            #[cfg(target_os = "macos")]
            Some(DISK | APP) => old_enough(),
            _ => false,
        };
        if done {
            // Links are not followed.
            let _ = match entry.file_type().is_ok_and(|t| t.is_dir()) {
                true => fs::remove_dir_all(entry.path()),
                false => fs::remove_file(entry.path()),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use semver::Version;

    use super::*;

    fn update(new: &Path) -> Update {
        let (size, sha256) = digest(new).unwrap();
        Update {
            version: Version::new(1, 0, 0),
            size,
            sha256,
            asset: 0,
        }
    }

    #[test]
    fn a_whole_folder_takes_the_old_ones_place() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Lux.app");
        let new = beside(&program, "app");
        let elsewhere = dir.path().join("elsewhere");
        for (app, words) in [(&program, "old"), (&new, "new")] {
            fs::create_dir_all(app.join("Contents")).unwrap();
            fs::write(app.join("Contents/Lux"), words).unwrap();
        }
        fs::write(&elsewhere, "mine").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, program.join("link")).unwrap();
        swap(&new, &program).unwrap();
        assert_eq!(fs::read(program.join("Contents/Lux")).unwrap(), b"new");
        tidy(&program);
        assert!(!beside(&program, OLD).exists() && !new.exists());
        assert!(elsewhere.exists() && program.exists());
    }

    #[test]
    fn without_a_new_one_the_old_one_stays() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Lux.app");
        fs::create_dir(&program).unwrap();
        assert!(swap(&dir.path().join("not there"), &program).is_err());
        assert!(program.exists() && !beside(&program, OLD).exists());
    }

    #[test]
    fn an_update_that_failed_halfway_can_be_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Lux.exe");
        let old = beside(&program, OLD);
        let new = fresh(&program);
        fs::write(&program, "old").unwrap();
        fs::write(&new, "new").unwrap();
        let blocked = |from: &Path, to: &Path| match to == program {
            true => Err(ErrorKind::PermissionDenied.into()),
            false => fs::rename(from, to),
        };
        for _ in 0..2 {
            let error = swap_by(blocked, &new, &program).unwrap_err();
            assert!(matches!(&error, Error::Stranded { old: at, .. } if *at == old));
            assert!(error.to_string().contains("to Lux.exe"), "{error}");
            tidy(&program);
            assert_eq!(fs::read(&old).unwrap(), b"old");
        }
        swap(&new, &program).unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"new");
        tidy(&program);
        assert!(!old.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_is_known_by_its_folders() {
        let found = |path: &str| installed(Path::new(path));
        let app = "/Applications/Lux 2.app";
        let inside = format!("{app}/Contents/MacOS/Lux");
        assert_eq!(found(&inside), Some(PathBuf::from(app)));
        assert_eq!(found("/src/target/release/tty-app"), None);
        assert_eq!(found("/src/Contents/MacOS/Lux"), None);
    }

    // On a Mac what is fetched is a disk image, which `mac.rs` tests.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_new_program_takes_the_old_ones_place() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Lux.exe");
        let mine = dir.path().join("Lux.exe.notes.old");
        fs::write(&program, "old").unwrap();
        fs::write(&mine, "mine").unwrap();
        let new = fresh(&program);
        fs::write(&new, "new").unwrap();
        install(&update(&new), &new, &program).unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"new");
        assert!(beside(&program, OLD).exists());
        fs::write(&new, "a download going on").unwrap();
        tidy(&program);
        assert!(!beside(&program, OLD).exists());
        assert!(new.exists() && mine.exists() && program.exists());
    }

    #[test]
    fn a_changed_download_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Lux.exe");
        fs::write(&program, "old").unwrap();
        let new = fresh(&program);
        fs::write(&new, "new").unwrap();
        let update = update(&new);
        fs::write(&new, "bad").unwrap();
        assert!(matches!(
            install(&update, &new, &program),
            Err(Error::NotGenuine)
        ));
        assert_eq!(fs::read(&program).unwrap(), b"old");
        assert!(!new.exists());
    }

    /// As a virus scanner does, just after the download.
    #[cfg(windows)]
    #[test]
    fn a_file_in_use_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Lux.exe");
        let new = fresh(&program);
        fs::write(&program, "old").unwrap();
        fs::write(&new, "new").unwrap();
        let mut alone = fs::OpenOptions::new();
        let held = alone.read(true).share_mode(0).open(&new).unwrap();
        assert!(is_in_use(&fs::rename(&new, &program).unwrap_err()));
        let scan = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        swap(&new, &program).unwrap();
        scan.join().unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"new");
    }

    /// Not a test: what [`a_running_program_is_replaced`] runs.
    #[cfg(windows)]
    #[test]
    #[ignore = "only a stand-in for a program that is running"]
    fn sleeps() {
        std::thread::sleep(Duration::from_secs(20));
    }

    #[cfg(windows)]
    #[test]
    fn a_running_program_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Lux.exe");
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let mut running = std::process::Command::new(&program)
            .args(["--ignored", "sleeps"])
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let new = fresh(&program);
        fs::write(&new, "new").unwrap();
        install(&update(&new), &new, &program).unwrap();
        assert!(running.try_wait().unwrap().is_none());
        assert_eq!(fs::read(&program).unwrap(), b"new");
        tidy(&program);
        assert!(beside(&program, OLD).exists());
        running.kill().unwrap();
        running.wait().unwrap();
        tidy(&program);
        assert!(!beside(&program, OLD).exists());
    }
}
