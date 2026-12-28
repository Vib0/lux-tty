//! The folder of one running X server. On Windows, the server takes it for the whole disk.
//!
//! Nothing in it but `tmp` can be changed by the server, and no other server gets the same one. A
//! server that was taken over could turn its `tmp` into a link to somewhere else. So a folder is made
//! new for every start, and never used again.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// Where these folders are, next to the unpacked files.
pub const RUNNING: &str = "running";

pub struct Place {
    pub root: PathBuf,
    /// Locked for as long as the folder is in use. It lies beside it, out of the server's reach.
    claim: PathBuf,
    lock: Option<File>,
}

impl Place {
    /// Makes one from the unpacked `files`, if there are any. `name` must be hard to guess.
    pub fn new(files: Option<&Path>, home: &Path, name: &str) -> io::Result<Place> {
        let all = home.join(RUNNING);
        fs::create_dir_all(&all)?;
        clean(&all);
        let claim = all.join(name).with_added_extension("lock");
        let lock = File::create_new(&claim)?;
        lock.lock()?;
        let root = all.join(name);
        // From here on, dropping it cleans up.
        let place = Place {
            root,
            claim,
            lock: Some(lock),
        };
        match files {
            Some(files) => link(files, &place.root)?,
            None => fs::create_dir(&place.root)?,
        }
        fs::create_dir(place.root.join("tmp"))?;
        Ok(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let gone = remove(&self.root);
        self.lock = None;
        if gone {
            let _ = fs::remove_file(&self.claim);
        }
    }
}

/// This doesn't follow links that lead out of the folder.
fn remove(root: &Path) -> bool {
    match fs::remove_dir_all(root) {
        Ok(()) => true,
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

/// Removes what a crash left behind.
pub fn clean(all: &Path) {
    for claim in fs::read_dir(all).into_iter().flatten().flatten() {
        let claim = claim.path();
        if claim.extension().is_none_or(|e| e != "lock") {
            continue;
        }
        let Ok(lock) = File::options().write(true).open(&claim) else {
            continue;
        };
        if lock.try_lock().is_ok() && remove(&claim.with_extension("")) {
            drop(lock);
            let _ = fs::remove_file(claim);
        }
    }
}

/// The same files under another name, which takes no room. Copies them where that isn't possible.
fn link(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    for item in fs::read_dir(from)? {
        let item = item?;
        let (old, new) = (item.path(), to.join(item.file_name()));
        if item.file_type()?.is_dir() {
            link(&old, &new)?;
        } else if fs::hard_link(&old, &new).is_err() {
            fs::copy(&old, &new)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lead_to(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .args([link, target])
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn each_is_new_and_goes_without_following_links() {
        let dir = tempfile::tempdir().unwrap();
        let (files, home) = (dir.path().join("files"), dir.path().join("home"));
        fs::create_dir_all(files.join("bin")).unwrap();
        fs::write(files.join("bin/a"), "a").unwrap();
        let precious = dir.path().join("precious");
        fs::create_dir(&precious).unwrap();
        fs::write(precious.join("file"), "keep").unwrap();

        let one = Place::new(Some(&files), &home, "one").unwrap();
        let two = Place::new(Some(&files), &home, "two").unwrap();
        assert_eq!(fs::read_to_string(one.root.join("bin/a")).unwrap(), "a");
        // The server makes its folder lead elsewhere. Neither the next one nor cleaning falls for it.
        fs::remove_dir(one.root.join("tmp")).unwrap();
        lead_to(&precious, &one.root.join("tmp"));
        assert!(Place::new(Some(&files), &home, "one").is_err());
        let left = one.root.clone();
        drop(one);
        assert!(!left.exists() && two.root.join("tmp").is_dir());
        assert!(precious.join("file").exists() && files.join("bin/a").exists());

        // Left behind by a crash.
        let all = home.join(RUNNING);
        fs::create_dir_all(all.join("old/tmp")).unwrap();
        fs::write(all.join("old.lock"), "").unwrap();
        let three = Place::new(Some(&files), &home, "three").unwrap();
        assert!(!all.join("old").exists() && !all.join("old.lock").exists());
        assert!(two.root.exists());
        drop((two, three));
        assert_eq!(fs::read_dir(all).unwrap().count(), 0);
    }
}
